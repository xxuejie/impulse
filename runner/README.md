# impulse-runner

OpenVM 2.0 host runner for `impulse` RISC-V guests: executes, proves
(CPU or CUDA GPU), persists, and verifies continuation STARK proofs.

## Build features

Select **exactly one** ISA feature (mutually exclusive, enforced at
compile time), optionally combined with `cuda`:

| Feature | Guest ISA | Notes |
|---|---|---|
| `softfloat` (default) | `rv32im` + SHA-2 | compiler-rt softfloat |
| `zfinx` | `rv32im_zfinx` + SHA-2 | native f32 in integer registers (used by `arena_guest` / `VM=zfinx`) |
| `f` | `rv32imf` + SHA-2 | native f32 in FP register file (AS 5) |
| `cuda` | *(modifier)* | enables OpenVM's CUDA GPU prover (`openvm-cuda-backend`) |

```sh
# CPU build (zfinx)
cargo build --release --no-default-features --features zfinx

# Native CUDA GPU build (on a host with CUDA toolkit installed)
CUDA_ARCH=89 cargo build --release --no-default-features --features zfinx,cuda
```

## CLI modes & options

```sh
# Execute only (fast interpreter; prints verdict, 0 = VALID)
impulse-runner [--input SESSION.bin] [GUEST_ELF]

# Execute, prove, persist <GUEST_ELF>.proof, and re-verify via standalone path
impulse-runner prove [--input SESSION.bin] [--max-memory-gib 10] [GUEST_ELF]

# Standalone verification (no ELF, no execution, always runs on CPU)
impulse-runner verify <GUEST_ELF>.proof
```

Environment variables:

- `OPENVM_MAX_MEMORY_GIB`: overrides `SystemConfig::segmentation_max_memory`
  (in GiB) if `--max-memory-gib` is not passed.
- `PROFILE_FILE=/path/to/folded.txt`: writes a flamegraph-compatible
  folded instruction profile during execution.
- `RUST_LOG`: defaults to `warn`; set e.g. `RUST_LOG=info` or
  `RUST_LOG=warn,openvm_cuda_common::memory_manager=info` to inspect
  per-segment proving spans and GPU VPMM usage.

---

## CUDA GPU Prover

### Architecture

Under `--features ...,cuda`, proving runs on `BabyBearPoseidon2GpuEngine`:

- **System, RV32IM, and SHA-2** use OpenVM 2.0's native CUDA tracegen and
  STARK kernels (`SystemGpuBuilder`, `Rv32ImGpuProverExt`,
  `Sha2GpuProverExt`).
- **`Rv32F` (`openvm-floating`)** uses a hybrid bridge
  (`DenseHybridChip` in `src/config.rs`): records are unpacked from
  `DenseRecordArena` to `MatrixRecordArena`, filled in parallel on CPU
  (`rayon`) into OpenVM's hybrid `VariableRangeCheckerChipGPU`, then
  uploaded and transposed on GPU via `transport_matrix_h2d_row`.
- **Proof compatibility**: GPU proofs use the exact same
  `BabyBearPoseidon2Config`, `MultiStarkVerifyingKey`, and `ProofFile`
  format as CPU proofs. `impulse-runner verify` always runs on CPU and
  verifies GPU-generated proofs directly (~0.9 s for an 80-segment proof).

### Building in Docker (no local CUDA required)

To build a CUDA binary on a machine without a GPU/CUDA toolkit and
deploy it to an Ubuntu 24.04 + CUDA 13.2 GPU box, build inside
`nvidia/cuda:13.2.0-devel-ubuntu24.04` (matching the target glibc 2.39
and `libcudart.so.13`). Link against the driver stub in
`/usr/local/cuda/lib64/stubs` (`libcuda.so.1` resolves to the real
NVIDIA driver at runtime on the GPU host).

Set `CUDA_ARCH` to your GPU's compute capability (`89` for Ada Lovelace
RTX 4060 Ti / 4090 / L4; `86` for RTX 30xx; `80` for A100; `90` for
H100). `openvm-cuda-builder` also embeds PTX for the highest specified
arch for forward compatibility.

```sh
# 1. Pre-fetch crates/git deps on the host (reuses host ~/.cargo and ~/.rustup)
cargo fetch --manifest-path runner/Cargo.toml

# 2. Build inside the Ubuntu 24.04 + CUDA 13.2 container
mkdir -p /tmp/impulse-cuda-target
docker run --rm \
  -u "$(id -u):$(id -g)" \
  -v "$(pwd):/work" \
  -v /tmp/impulse-cuda-target:/target \
  -v "$HOME/.cargo:/cargo" \
  -v "$HOME/.rustup:/rustup" \
  -w /work/runner \
  -e CARGO_HOME=/cargo \
  -e RUSTUP_HOME=/rustup \
  -e CARGO_TARGET_DIR=/target \
  -e CUDA_ARCH=89 \
  -e CUDA_PATH=/usr/local/cuda \
  -e RUSTFLAGS="-L native=/usr/local/cuda/lib64/stubs" \
  -e CARGO_PROFILE_RELEASE_LTO=thin \
  -e CARGO_PROFILE_RELEASE_CODEGEN_UNITS=16 \
  -e PATH="/cargo/bin:/usr/local/cuda/bin:/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin" \
  nvidia/cuda:13.2.0-devel-ubuntu24.04 \
  cargo build --release --offline --no-default-features --features zfinx,cuda
```

> Note: `runner/Cargo.toml` sets `lto = "fat"` and `codegen-units = 1`
> for release builds; overriding with `CARGO_PROFILE_RELEASE_LTO=thin`
> and `CARGO_PROFILE_RELEASE_CODEGEN_UNITS=16` cuts build time and
> linker RAM substantially with negligible impact on GPU proving speed.

### Deploying & Running on the GPU Host

Copy only the compiled `impulse-runner`, guest ELF, and session input
file to the GPU host:

```sh
scp /tmp/impulse-cuda-target/release/impulse-runner \
    /path/to/arena_guest \
    /path/to/arena_session.bin \
    ubuntu@<gpu-host>:~/impulse-gpu/

ssh ubuntu@<gpu-host> '
  cd ~/impulse-gpu
  LD_LIBRARY_PATH=/usr/local/cuda/lib64 \
    ./impulse-runner prove --max-memory-gib 10 \
      --input arena_session.bin arena_guest
'
```

If `/usr/local/cuda/lib64` is already in `/etc/ld.so.conf.d/`,
`LD_LIBRARY_PATH` can be omitted.

---

## VRAM Tuning & `--max-memory-gib`

OpenVM's default `segmentation_max_memory` is **15 GiB**, which targets
**24 GB GPUs**: under the GPU backend (`cache_rs_code_matrix = false`),
a 15 GiB budget packs ~7.5M instructions/segment and peaks around
~16–18 GiB VRAM once persistent buffers and VPMM overhead are included,
which OOMs on 16 GB cards.

`impulse-runner` exposes this directly via `--max-memory-gib` (or
`OPENVM_MAX_MEMORY_GIB`) and **defaults to `10.0 GiB` when compiled
with `cuda`**:

- **Persistent baseline**: < 1 GiB (CUDA context + proving key + cached
  program trace).
- **Memory Merkle tree phase (~4.8 GiB hard VRAM floor)**: ~4.6 GiB
  (512 MiB `initial_memory` + 4.0 GiB `MemoryMerkleSubTree`) plus
  ~0.2 GiB CUDA context/PK, dropped immediately before executor
  tracegen and STARK proving so VPMM reuses those physical pages.
  Because of this floor, setting `--max-memory-gib` below `4` will not
  reduce peak VRAM further without shrinking `RV32_MEMORY_AS` (and
  `GUEST_STACK_TOP`, currently 400 MiB).
- **STARK proving phase**: bounded cleanly by `--max-memory-gib`;
  above the ~4.8 GiB floor, actual `nvidia-smi` peak tracks the
  configured GiB budget very closely (`6.0` → `6.19 GiB`, `8.0` →
  `7.86 GiB`, `10.0` → `9.74 GiB`, `13.0` → `13.00 GiB`).

### Benchmark: RTX 4060 Ti 16 GB

Measured on `arena_guest` (`zfinx`, `tbo-arena-core 0.2.0`) with
`arena_20261203-052739_Player1Wins.bin` (**2,050 ticks @ 60 Hz, 4,100
commands, 405,503,412 guest instructions**):

| Backend | `--max-memory-gib` | Segments | Proving Time | Throughput | Peak VRAM | Host RSS | Proof Size | CPU Verify |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| CPU (i5-11500, 6c/12t) | 15.0 | 77 | ~4 h | ~28k instr/s | — | ~50 GB | 15.6 MB | 0.87 s |
| RTX 4060 Ti 16 GB | 4.0 | 191 | 276.4 s (4m 36s) | ~1.47M instr/s | 4.79 GiB | 0.9 GB | 26.1 MB | 2.24 s |
| RTX 4060 Ti 16 GB | 6.0 | 129 | 264.1 s (4m 24s) | ~1.54M instr/s | 6.19 GiB | 1.0 GB | 20.6 MB | 1.59 s |
| RTX 4060 Ti 16 GB | 8.0 | 96 | 240.3 s (4m 00s) | ~1.69M instr/s | 7.86 GiB | 1.1 GB | 17.2 MB | 1.25 s |
| **RTX 4060 Ti 16 GB** | **10.0** | **80** | **238.0 s (3m 58s)** | **~1.70M instr/s** | **9.74 GiB** | **~1.1 GB** | **15.9 MB** | **0.90 s** |
| RTX 4060 Ti 16 GB | 13.0 | 64 | 248.0 s (4m 08s) | ~1.63M instr/s | 13.00 GiB | ~1.2 GB | 14.6 MB | 0.92 s |

Per-segment breakdown on a representative physics segment (segment 5,
`2.82 s` total at `10.0 GiB`):

- GPU STARK proving (`stark_prove_excluding_trace`): **`1.88 s`** (67%)
  — `commit` 377 ms, `LogUp GKR + zerocheck` 1.15 s,
  `stacked_reduction + WHIR` 356 ms.
- Memory H2D + preflight + all tracegen (including all 14 hybrid CPU
  `Rv32F` chips + GPU transpose): **`0.94 s`** (33%).

### Recommendations by GPU VRAM

- **6 GB GPU**: `--max-memory-gib 4` — peaks at **4.79 GiB** (right at
  the ~4.8 GiB Merkle-tree floor, ~1.2 GiB headroom), only +16% slower
  than `10 GiB` (best run headless or with minimal desktop VRAM usage).
- **8 GB GPU**: `--max-memory-gib 6` — peaks at **6.19 GiB** (~1.8 GiB
  headroom), only +11% slower than `10 GiB`.
- **10–12 GB GPU**: `--max-memory-gib 8` — peaks at **7.86 GiB**,
  within 1% of peak speed (`240.3 s` vs `238.0 s`).
- **RTX 4060 Ti 16 GB** (and 16–24 GB GPUs): **`--max-memory-gib 10`**
  (the default for `cuda` builds) — peaks at **9.74 GiB** (>6 GiB
  headroom on 16 GB) and is the fastest overall (`238.0 s`, ~60× faster
  than CPU). At `10 GiB`, the dominant RV32IM chips sit cleanly below
  the `2^21` trace-height boundary instead of spilling into `2^22` with
  extra power-of-two padding (which is why `13 GiB` is slightly slower
  at `248.0 s`). Only raise to `12`–`13 GiB` if minimizing segment
  count / proof size (`14.6 MB` vs `15.9 MB`) matters more than wall
  time.
