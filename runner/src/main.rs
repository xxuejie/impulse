//! OpenVM host runner for impulse (JoltPhysics on OpenVM).
//!
//! Three build configurations, selected at compile time via cargo features:
//!   * `softfloat` (default): rv32im only, no FPU. compiler-rt's softfloat.
//!   * `zfinx`:           rv32im_zfinx, native FPU in integer registers.
//!   * `f`:               rv32imf, native FPU in FP register file (AS 5).
//!
//! Pick exactly one via `--features`. Mutually-exclusive combinations are
//! caught by compile_error! below.
//!
//! Modes:
//!   impulse-runner [--input FILE] [elf]      execute (guests that read the
//!                                             input stream get the file's
//!                                             bytes, one field element per
//!                                             byte, as a single chunk)
//!   impulse-runner prove [--input FILE] [elf]
//!                                          execute + prove; the proof
//!                                          artifact (verifying key +
//!                                          continuation proof, bincode) is
//!                                          persisted to <elf>.proof and
//!                                          verified again via the
//!                                          standalone path
//!   impulse-runner verify <proof>           standalone verification of a
//!                                          persisted proof artifact — no
//!                                          ELF, no execution; prints the
//!                                          guest's verdict value
//!                                          (0 = validation success)

#![allow(unexpected_cfgs)]

#[cfg(not(any(feature = "softfloat", feature = "zfinx", feature = "f")))]
compile_error!("Enable exactly one feature: --features softfloat|zfinx|f");
#[cfg(all(feature = "softfloat", any(feature = "zfinx", feature = "f")))]
compile_error!("`softfloat` is mutually exclusive with `zfinx`/`f`");
#[cfg(all(feature = "zfinx", feature = "f"))]
compile_error!("`zfinx` and `f` are mutually exclusive");

use eyre::Context;
use openvm_circuit::arch::hasher::poseidon2::vm_poseidon2_hasher;
use openvm_circuit::arch::vm::{
    verify_segments, ContinuationVmProof, VirtualMachine, VmInstance,
};
use openvm_circuit::arch::{execution_mode::InstructionInfo, Streams, VmExecutor};
use openvm_instructions::exe::VmExe;
use openvm_rv32im_transpiler::{
    Rv32ITranspilerExtension, Rv32IoTranspilerExtension, Rv32MTranspilerExtension,
};
use openvm_sha2_transpiler::Sha2TranspilerExtension;
use openvm_stark_backend::keygen::types::MultiStarkVerifyingKey;
use openvm_stark_backend::p3_field::{PrimeCharacteristicRing, PrimeField32};
use openvm_stark_backend::{StarkEngine, SystemParams};
use openvm_stark_sdk::config::baby_bear_poseidon2::{
    BabyBearPoseidon2Config, BabyBearPoseidon2CpuEngine,
};
#[cfg(feature = "cuda")]
use openvm_cuda_backend::BabyBearPoseidon2GpuEngine;
use openvm_stark_sdk::p3_baby_bear::BabyBear;
use openvm_transpiler::{elf::Elf, openvm_platform::memory::MEM_SIZE, transpiler::Transpiler, FromElf};
use serde::{Deserialize, Serialize};
use std::time::Instant;

#[cfg(all(feature = "softfloat", not(feature = "cuda")))]
use openvm_sha2_circuit::{Sha2Rv32Config, Sha2Rv32CpuBuilder};
#[cfg(all(feature = "softfloat", feature = "cuda"))]
use openvm_sha2_circuit::{Sha2Rv32Config, Sha2Rv32GpuBuilder};

#[cfg(any(feature = "zfinx", feature = "f"))]
mod config;
#[cfg(all(any(feature = "zfinx", feature = "f"), not(feature = "cuda")))]
use config::{Rv32FSha2Config, Rv32FSha2CpuBuilder};
#[cfg(all(any(feature = "zfinx", feature = "f"), feature = "cuda"))]
use config::{Rv32FSha2Config, Rv32FSha2GpuBuilder};
#[cfg(any(feature = "zfinx", feature = "f"))]
use openvm_rv32f_transpiler::Rv32FTranspilerExtension;

type F = BabyBear;

#[cfg(feature = "softfloat")]
const DEFAULT_ELF_PATH: &str = "./build/hello";
#[cfg(feature = "zfinx")]
const DEFAULT_ELF_PATH: &str = "./build/hello";
#[cfg(feature = "f")]
const DEFAULT_ELF_PATH: &str = "./build/hello";

/// The guest's single public output: a verdict value at public-values
/// byte 0 (0 = validation success; guest-specific codes otherwise).
const PV_VERDICT_OFF: usize = 0;
const NUM_PUBLIC_VALUES: usize = 64;

// ---------------------------------------------------------------------------
// Proof artifact
// ---------------------------------------------------------------------------

const PROOF_MAGIC: &[u8; 8] = b"IMPPRF01";

/// The persisted proof artifact: everything needed to verify the execution
/// later, anywhere, without the ELF or the guest. The verifying key pins the
/// circuit (and carries its SystemParams); the continuation proof carries the
/// per-segment proofs plus the user public values (revealed ptr/size/hash)
/// with their Merkle proof against the final memory root.
#[derive(Serialize, Deserialize)]
struct ProofFile {
    magic: [u8; 8],
    vk: MultiStarkVerifyingKey<BabyBearPoseidon2Config>,
    proof: ContinuationVmProof<BabyBearPoseidon2Config>,
}

/// openvm's `air_test` hardcodes SystemParams::new_for_testing(22) whose
/// max_constraint_degree is 4; openvm-floating's fsub binade-boundary fix
/// (rev 115c21e) raises FsubCoreAir to degree 5.
fn vm_system_params() -> SystemParams {
    let mut params = SystemParams::new_for_testing(22);
    params.max_constraint_degree = 5;
    params
}

fn enlarge_public_values(system: &mut SystemConfig2) {
    system.num_public_values = NUM_PUBLIC_VALUES;
    system.memory_config.addr_spaces[3].num_cells = NUM_PUBLIC_VALUES;
}

// Alias to keep the fn signature readable.
use openvm_circuit::arch::SystemConfig as SystemConfig2;

/// Build the VM (keygen) and prove the program; returns the artifact.
fn prove_guest(
    exe: VmExe<F>,
    streams: Streams<F>,
    max_memory_gib: Option<f64>,
) -> eyre::Result<ProofFile> {
    #[cfg(not(feature = "cuda"))]
    let engine: BabyBearPoseidon2CpuEngine = BabyBearPoseidon2CpuEngine::new(vm_system_params());
    #[cfg(feature = "cuda")]
    let engine = BabyBearPoseidon2GpuEngine::new(vm_system_params());

    #[cfg(feature = "softfloat")]
    let mut config = Sha2Rv32Config::default();
    #[cfg(feature = "zfinx")]
    let mut config = Rv32FSha2Config::new_zfinx();
    #[cfg(feature = "f")]
    let mut config = Rv32FSha2Config::new_f();
    enlarge_public_values(&mut config.system);

    let effective_max_memory_gib = max_memory_gib.or_else(|| {
        std::env::var("OPENVM_MAX_MEMORY_GIB")
            .ok()
            .and_then(|s| s.parse::<f64>().ok())
    });
    if let Some(gib) = effective_max_memory_gib {
        config.system.segmentation_max_memory = (gib * (1u64 << 30) as f64) as usize;
    } else if cfg!(feature = "cuda") {
        // Default 10 GiB segment budget for 16 GB GPUs (OpenVM's default 15 GiB targets 24 GB).
        config.system.segmentation_max_memory = 10 << 30;
    }

    #[cfg(feature = "cuda")]
    println!(
        "[backend] CUDA GPU (segmentation_max_memory = {:.2} GiB)",
        config.system.segmentation_max_memory as f64 / (1u64 << 30) as f64
    );
    #[cfg(not(feature = "cuda"))]
    println!(
        "[backend] CPU (segmentation_max_memory = {:.2} GiB)",
        config.system.segmentation_max_memory as f64 / (1u64 << 30) as f64
    );

    #[cfg(all(feature = "softfloat", not(feature = "cuda")))]
    let builder = Sha2Rv32CpuBuilder;
    #[cfg(all(feature = "softfloat", feature = "cuda"))]
    let builder = Sha2Rv32GpuBuilder;
    #[cfg(all(any(feature = "zfinx", feature = "f"), not(feature = "cuda")))]
    let builder = Rv32FSha2CpuBuilder;
    #[cfg(all(any(feature = "zfinx", feature = "f"), feature = "cuda"))]
    let builder = Rv32FSha2GpuBuilder;

    let (vm, pk) = VirtualMachine::new_with_keygen(engine, builder, config)
        .with_context(|| "VM keygen failed")?;
    let vk = pk.get_vk().clone();

    let exe = std::sync::Arc::new(exe);
    let cached_program_trace = vm.commit_program_on_device(&exe.program);
    let mut instance = VmInstance::new(vm, exe.clone(), cached_program_trace)
        .with_context(|| "failed to create proving instance")?;

    // The metered pass is the plain interpreter (seconds): it cuts the run into
    // segments and counts instructions, so the job size is known before the long part.
    let (segments, _) = {
        let metered_ctx = instance.vm.build_metered_ctx(&exe);
        let metered = instance
            .vm
            .metered_interpreter(&exe)
            .with_context(|| "metered interpreter failed")?;
        metered
            .execute_metered(streams.clone(), metered_ctx)
            .with_context(|| "metered execution failed")?
    };
    let total_insns: u64 = segments.iter().map(|segment| segment.num_insns).sum();
    let segment_count = segments.len();
    println!(
        "prove:      {segment_count} segment{s}, {total_insns} instructions",
        s = if segment_count == 1 { "" } else { "s" }
    );
    let mut last = std::time::Instant::now();
    let started = last;
    let proof = instance
        .prove_continuations(streams, |seg_idx, _ctx| {
            // Called before each segment is proven: the previous one just finished.
            if seg_idx > 0 {
                println!(
                    "prove:      segment {}/{segment_count} proven in {:.1}s (cumulative {:.1}s)",
                    seg_idx,
                    last.elapsed().as_secs_f64(),
                    started.elapsed().as_secs_f64()
                );
            }
            last = std::time::Instant::now();
        })
        .with_context(|| "proving failed")?;
    println!(
        "prove:      segment {segment_count}/{segment_count} proven in {:.1}s (cumulative {:.1}s)",
        last.elapsed().as_secs_f64(),
        started.elapsed().as_secs_f64()
    );

    Ok(ProofFile {
        magic: *PROOF_MAGIC,
        vk,
        proof,
    })
}

/// Standalone verification of a proof artifact. Returns the guest's
/// verdict value (0 = validation success).
fn verify_proof_artifact(file: &ProofFile) -> eyre::Result<u32> {
    if &file.magic != PROOF_MAGIC {
        return Err(eyre::eyre!("bad proof artifact magic"));
    }
    // The engine is rebuilt from the params carried in the verifying key, so
    // the artifact is self-describing (no hardcoded system params needed).
    let engine: BabyBearPoseidon2CpuEngine = BabyBearPoseidon2CpuEngine::new(file.vk.inner.params.clone());
    let payload = verify_segments(&engine, &file.vk, &file.proof.per_segment)
        .with_context(|| "segment proof verification failed")?;

    // Memory dimensions must match the guest configuration.
    #[cfg(feature = "softfloat")]
    let mut config = Sha2Rv32Config::default();
    #[cfg(feature = "zfinx")]
    let mut config = Rv32FSha2Config::new_zfinx();
    #[cfg(feature = "f")]
    let mut config = Rv32FSha2Config::new_f();
    enlarge_public_values(&mut config.system);

    file.proof
        .user_public_values
        .verify(
            &vm_poseidon2_hasher(),
            config.system.memory_config.memory_dimensions(),
            payload.final_memory_root,
        )
        .with_context(|| "user public values verification failed")?;

    // The verdict value: public values are byte-per-element, verdict is a
    // little-endian u32 at byte 0.
    let pvs = &file.proof.user_public_values.public_values;
    if pvs.len() < PV_VERDICT_OFF + 4 {
        return Err(eyre::eyre!("public values too short"));
    }
    let bytes: Vec<u8> = pvs.iter().map(|e| e.as_canonical_u32() as u8).collect();
    Ok(u32::from_le_bytes(bytes[PV_VERDICT_OFF..PV_VERDICT_OFF + 4].try_into().unwrap()))
}

// ---------------------------------------------------------------------------

fn main() -> eyre::Result<()> {
    // Default to warnings; RUST_LOG=info adds openvm's own per-segment spans
    // (prove_segment / total_proof) to the runner's progress lines.
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("warn")),
        )
        .with_span_events(tracing_subscriber::fmt::format::FmtSpan::CLOSE)
        .init();

    let args: Vec<String> = std::env::args().collect();

    // Standalone artifact verification: no ELF, no execution.
    if args.get(1).map(String::as_str) == Some("verify") {
        let proof_path = args
            .get(2)
            .cloned()
            .ok_or_else(|| eyre::eyre!("usage: impulse-runner verify <proof-file>"))?;

        #[cfg(feature = "softfloat")]
        println!("[config] softfloat (rv32im)");
        #[cfg(feature = "zfinx")]
        println!("[config] zfinx (rv32im_zfinx)");
        #[cfg(feature = "f")]
        println!("[config] F extension (rv32imf)");
        println!("proof:    {proof_path}");
        let bytes = std::fs::read(&proof_path)
            .with_context(|| format!("failed to read proof at {proof_path}"))?;
        let t = Instant::now();
        let file: ProofFile =
            bincode::deserialize(&bytes).with_context(|| "failed to decode proof artifact")?;
        let verdict = verify_proof_artifact(&file)?;
        let secs = t.elapsed().as_secs_f64();

        println!("verified:  {secs:.2}s");
        if verdict == 0 {
            println!("verdict:   0 (VALID — session verified by the proof)");
            println!("✓ proof verified");
            Ok(())
        } else {
            eprintln!("verdict:   {verdict} (INVALID — the proof proves a REJECTED session)");
            Err(eyre::eyre!("proof verdict = {verdict}"))
        }
    } else {

    let mut input_path: Option<String> = None;
    let mut max_memory_gib: Option<f64> = None;
    let mut rest: Vec<String> = Vec::new();
    let mut expect_flag: Option<&str> = None;
    for a in args.iter().skip(1) {
        if let Some(flag) = expect_flag.take() {
            match flag {
                "--input" => input_path = Some(a.clone()),
                "--max-memory-gib" => {
                    let v: f64 = a
                        .parse()
                        .with_context(|| format!("invalid --max-memory-gib value: {a}"))?;
                    if v <= 0.0 {
                        return Err(eyre::eyre!("--max-memory-gib must be positive"));
                    }
                    max_memory_gib = Some(v);
                }
                _ => unreachable!(),
            }
        } else if a == "--input" {
            expect_flag = Some("--input");
        } else if a == "--max-memory-gib" {
            expect_flag = Some("--max-memory-gib");
        } else {
            rest.push(a.clone());
        }
    }
    if let Some(flag) = expect_flag {
        return Err(eyre::eyre!("{flag} requires an argument"));
    }
    let prove = rest.iter().any(|a| a == "prove");
    let elf_path = rest
        .iter()
        .find(|a| *a != "prove")
        .cloned()
        .unwrap_or_else(|| DEFAULT_ELF_PATH.to_string());
    if let Some(p) = &input_path {
        println!("input:    {p}");
    }
    let make_streams = || -> eyre::Result<Streams<F>> {
        match &input_path {
            Some(p) => {
                let bytes = std::fs::read(p)
                    .with_context(|| format!("failed to read input at {p}"))?;
                Ok(Streams::new(vec![
                    bytes.iter().map(|&b| F::from_u8(b)).collect::<Vec<_>>(),
                ]))
            }
            None => Ok(Streams::<F>::default()),
        }
    };

    #[cfg(feature = "softfloat")]
    println!("[config] softfloat (rv32im)");
    #[cfg(feature = "zfinx")]
    println!("[config] zfinx (rv32im_zfinx)");
    #[cfg(feature = "f")]
    println!("[config] F extension (rv32imf, FP regs in AS 5)");
    println!("ELF: {elf_path}");

    // 1. Load and decode the ELF.
    let elf_bytes = std::fs::read(&elf_path)
        .with_context(|| format!("failed to read ELF at {elf_path}"))?;
    let elf = Elf::decode(&elf_bytes, MEM_SIZE as u32)
        .with_context(|| "failed to decode ELF")?;

    // 2. Build the transpiler chain (feature-selected).
    let exe = VmExe::from_elf(elf, build_transpiler())
        .with_context(|| "failed to transpile ELF")?;

    // 3. Build config (feature-selected).
    #[cfg(feature = "softfloat")]
    let mut config = Sha2Rv32Config::default();
    #[cfg(feature = "zfinx")]
    let mut config = Rv32FSha2Config::new_zfinx();
    #[cfg(feature = "f")]
    let mut config = Rv32FSha2Config::new_f();
    enlarge_public_values(&mut config.system);

    // 4. Execute. Use profiling hook when PROFILE_FILE is set.
    let executor = VmExecutor::new(config)?;
    let instance = executor.instance(&exe)?;
    let profile_path = std::env::var("PROFILE_FILE").ok();
    let t = Instant::now();
    let state = if let Some(path) = &profile_path {
        let prof = std::sync::Arc::new(std::sync::Mutex::new(
            openvm_profiler::FoldedProfile::new(&elf_bytes)
                .map_err(|e| eyre::eyre!("failed to parse ELF for profiling: {e}"))?,
        ));
        let prof_hook = prof.clone();
        let state = instance
            .execute_with_hook(
                make_streams()?,
                Box::new(move |info: InstructionInfo| {
                    prof_hook.lock().unwrap().on_instruction(info.pc)
                }),
            )
            .with_context(|| "execution failed")?;
        let prof = prof.lock().unwrap();
        let mut f = std::fs::File::create(path)
            .with_context(|| format!("failed to create profile file {path}"))?;
        prof.write(&mut f)
            .map_err(|e| eyre::eyre!("failed to write folded profile: {e}"))?;
        println!("profile:    wrote {path}");
        state
    } else {
        instance
            .execute(make_streams()?, None)
            .with_context(|| "execution failed")?
    };
    let exec_secs = t.elapsed().as_secs_f64();
    println!("execution:   {exec_secs:.2}s");

    // 5. Read the guest's verdict: the single public output value.
    let pvs: &[u8] =
        unsafe { state.memory.get_slice::<u8>(3, 0, NUM_PUBLIC_VALUES) };
    let verdict = u32::from_le_bytes(
        pvs[PV_VERDICT_OFF..PV_VERDICT_OFF + 4].try_into().expect("verdict"),
    );
    if verdict == 0 {
        println!("guest:      verdict = 0 (VALID)");
    } else {
        eprintln!("guest:      verdict = {verdict} (INVALID)");
        return Err(eyre::eyre!("guest verdict = {verdict}"));
    }

    // 8. Prove, persist the artifact, and verify it via the standalone path.
    if prove {
        println!("\n=== Proving (this may take a while) ===");
        let t = Instant::now();

        let file = prove_guest(exe.clone(), make_streams()?, max_memory_gib)?;
        let prove_secs = t.elapsed().as_secs_f64();

        let artifact_path = format!("{elf_path}.proof");
        let bytes = bincode::serialize(&file)
            .with_context(|| "failed to serialize proof artifact")?;
        std::fs::write(&artifact_path, &bytes)
            .with_context(|| format!("failed to write {artifact_path}"))?;
        println!(
            "artifact:   {artifact_path} ({} bytes, {} segment proof(s))",
            bytes.len(),
            file.proof.per_segment.len()
        );

        // Verify through the exact standalone path a third party would use.
        let t = Instant::now();
        let reloaded: ProofFile = bincode::deserialize(&bytes)
            .with_context(|| "failed to reload proof artifact")?;
        let proof_verdict = verify_proof_artifact(&reloaded)?;
        let verify_secs = t.elapsed().as_secs_f64();
        if proof_verdict != verdict {
            return Err(eyre::eyre!(
                "standalone verification verdict differs from execution"
            ));
        }

        // Peak physical RSS: VmHWM from /proc (Linux — avoids CUDA VPMM's 8 TB virtual
        // reservation in VmPeak) or getrusage's maxrss (macOS, in bytes there).
        let vm_peak_kb: u64 = std::fs::read_to_string("/proc/self/status")
            .ok()
            .and_then(|s| {
                s.lines()
                    .find(|l| l.starts_with("VmHWM:"))
                    .and_then(|l| l.split_whitespace().nth(1).and_then(|n| n.parse().ok()))
            })
            .unwrap_or_else(|| {
                let mut usage = libc::rusage { ..unsafe { std::mem::zeroed() } };
                // SAFETY: getrusage writes into the provided rusage struct.
                unsafe {
                    libc::getrusage(libc::RUSAGE_SELF, &mut usage);
                }
                if cfg!(target_os = "macos") {
                    (usage.ru_maxrss as u64) / 1024
                } else {
                    usage.ru_maxrss as u64
                }
            });
        let vm_peak_gb = vm_peak_kb as f64 / 1_048_576.0;
        println!(
            "prove:      {prove_secs:.2}s (peak memory: {vm_peak_gb:.1} GB)"
        );
        println!("reverify:   {verify_secs:.2}s (standalone path, artifact reloaded)");
        println!("✓ proof verified and persisted: {artifact_path}");
        println!(
            "  anyone can check it later: impulse-runner verify {artifact_path}"
        );
    }

        Ok(())
    }
}

/// Build the transpiler with extensions appropriate for the active feature.
#[cfg(feature = "softfloat")]
fn build_transpiler() -> Transpiler<F> {
    Transpiler::<F>::default()
        .with_extension(Rv32ITranspilerExtension)
        .with_extension(Rv32MTranspilerExtension)
        .with_extension(Rv32IoTranspilerExtension)
        .with_extension(Sha2TranspilerExtension)
}

#[cfg(feature = "zfinx")]
fn build_transpiler() -> Transpiler<F> {
    Transpiler::<F>::default()
        .with_extension(Rv32ITranspilerExtension)
        .with_extension(Rv32MTranspilerExtension)
        .with_extension(Rv32IoTranspilerExtension)
        .with_extension(Rv32FTranspilerExtension::default())
        .with_extension(Sha2TranspilerExtension)
}

#[cfg(feature = "f")]
fn build_transpiler() -> Transpiler<F> {
    Transpiler::<F>::default()
        .with_extension(Rv32ITranspilerExtension)
        .with_extension(Rv32MTranspilerExtension)
        .with_extension(Rv32IoTranspilerExtension)
        .with_extension(Rv32FTranspilerExtension::new_f())
        .with_extension(Sha2TranspilerExtension)
}
