//! Combined VM configuration: Rv32F (from openvm-floating) + SHA-2 (from
//! OpenVM core). Defined here in the runner rather than in openvm-floating
//! to keep openvm-floating a pure F-extension crate.
//!
//! Only compiled when the `zfinx` or `f` feature is enabled. The softfloat
//! config uses `Sha2Rv32Config` from openvm-sha2-circuit directly.

#![allow(unexpected_cfgs)]

use openvm_circuit::arch::{
    AirInventory, ChipInventoryError, InitFileGenerator, MatrixRecordArena, SystemConfig, VmBuilder,
    VmChipComplex, VmField, VmProverExtension,
};
use openvm_circuit::system::{SystemChipInventory, SystemCpuBuilder, SystemExecutor};
use openvm_circuit_derive::VmConfig;
use openvm_cpu_backend::{CpuBackend, CpuDevice};
use openvm_rv32f_circuit::{Rv32F, Rv32FCpuProverExt, Rv32FExecutor};
use openvm_rv32im_circuit::{
    Rv32I, Rv32IExecutor, Rv32ImCpuProverExt, Rv32Io, Rv32IoExecutor, Rv32M, Rv32MExecutor,
};
use openvm_sha2_circuit::{Sha2, Sha2CpuProverExt, Sha2Executor};
use openvm_stark_backend::{StarkEngine, StarkProtocolConfig, Val};
use serde::{Deserialize, Serialize};

/// VM config combining RV32I + RV32M + RV32Io + RV32F + SHA-2.
#[derive(Clone, Debug, VmConfig, Serialize, Deserialize)]
pub struct Rv32FSha2Config {
    #[config(executor = "SystemExecutor<F>")]
    pub system: SystemConfig,
    #[extension]
    pub base: Rv32I,
    #[extension]
    pub io: Rv32Io,
    #[extension]
    pub mul: Rv32M,
    #[extension]
    pub f: Rv32F,
    #[extension]
    pub sha2: Sha2,
}

impl InitFileGenerator for Rv32FSha2Config {}

impl Rv32FSha2Config {
    /// Construct for Zfinx mode (floats in integer registers, AS 1).
    #[cfg(feature = "zfinx")]
    pub fn new_zfinx() -> Self {
        Self {
            // openvm-floating's fsub binade-boundary fix (rev 115c21e)
            // raises FsubCoreAir's max constraint degree to 5; the
            // default budget is lower and keygen rejects it.
            system: SystemConfig::default().with_max_constraint_degree(5),
            base: Default::default(),
            io: Default::default(),
            mul: Default::default(),
            f: Rv32F::default(),
            sha2: Sha2,
        }
    }

    /// Construct for F-extension mode (separate FP register file, AS 5).
    #[cfg(feature = "f")]
    pub fn new_f() -> Self {
        use openvm_circuit::arch::MemoryCellType;
        let f = Rv32F {
            fp_register_as: 5,
            ..Default::default()
        };
        let mut system = SystemConfig::default();
        system.memory_config.addr_spaces[5].num_cells = 32 * 4;
        system.memory_config.addr_spaces[5].layout = MemoryCellType::U8;
        Self {
            system,
            base: Default::default(),
            io: Default::default(),
            mul: Default::default(),
            f,
            sha2: Sha2,
        }
    }
}

/// CPU builder for Rv32FSha2Config — chains system + base + io + mul + F + SHA-2
/// prover extensions. Used by `air_test` for proving.
#[derive(Clone)]
#[allow(dead_code)]
pub struct Rv32FSha2CpuBuilder;

impl<SC, E> VmBuilder<E> for Rv32FSha2CpuBuilder
where
    SC: StarkProtocolConfig,
    E: StarkEngine<SC = SC, PB = CpuBackend<SC>, PD = CpuDevice<SC>>,
    Val<SC>: VmField,
    SC::EF: Ord,
{
    type VmConfig = Rv32FSha2Config;
    type SystemChipInventory = SystemChipInventory<SC>;
    type RecordArena = MatrixRecordArena<Val<SC>>;

    fn create_chip_complex(
        &self,
        config: &Rv32FSha2Config,
        circuit: AirInventory<SC>,
        device_ctx: &openvm_stark_backend::EngineDeviceCtx<E>,
    ) -> Result<
        VmChipComplex<SC, Self::RecordArena, E::PB, Self::SystemChipInventory>,
        ChipInventoryError,
    > {
        let mut chip_complex = VmBuilder::<E>::create_chip_complex(
            &SystemCpuBuilder,
            &config.system,
            circuit,
            device_ctx,
        )?;
        let inventory = &mut chip_complex.inventory;
        VmProverExtension::<E, _, _>::extend_prover(&Rv32ImCpuProverExt, &config.base, inventory)?;
        VmProverExtension::<E, _, _>::extend_prover(&Rv32ImCpuProverExt, &config.io, inventory)?;
        VmProverExtension::<E, _, _>::extend_prover(&Rv32ImCpuProverExt, &config.mul, inventory)?;
        VmProverExtension::<E, _, _>::extend_prover(&Rv32FCpuProverExt, &config.f, inventory)?;
        VmProverExtension::<E, _, _>::extend_prover(&Sha2CpuProverExt, &config.sha2, inventory)?;
        Ok(chip_complex)
    }
}

#[cfg(feature = "cuda")]
mod gpu {
    use std::{borrow::BorrowMut, marker::PhantomData, sync::Arc};

    use openvm_circuit::arch::{
        AdapterTraceExecutor, AirInventory, Arena, ChipInventory, ChipInventoryError,
        DenseRecordArena, EmptyAdapterCoreLayout, MatrixRecordArena, RecordSeeker, TraceFiller,
        VmBuilder, VmChipComplex, VmChipWrapper, VmProverExtension,
    };
    use openvm_circuit::system::{
        cuda::{
            extensions::{get_inventory_range_checker, SystemGpuBuilder},
            SystemChipInventoryGPU,
        },
        memory::SharedMemoryHelper,
    };
    use openvm_circuit_primitives::{
        hybrid_chip::get_empty_air_proving_ctx,
        range_tuple::{RangeTupleCheckerAir, RangeTupleCheckerChip, RangeTupleCheckerChipGPU},
        Chip,
    };
    use openvm_cpu_backend::CpuBackend;
    use openvm_cuda_backend::{
        data_transporter::transport_matrix_h2d_row, prelude::F, BabyBearPoseidon2GpuEngine,
        GpuBackend,
    };
    use openvm_cuda_common::stream::GpuDeviceCtx;
    use openvm_instructions::LocalOpcode;
    use openvm_rv32f_circuit::{
        adapters::*, fadd::*, fclass::*, fcmp::*, fcvt_f2i::*, fcvt_i2f::*, fdiv::*, fma::*,
        fmem::*, fminmax::*, fmul::*, fsgnj::*, fsqrt::*, fsub::*, fxfer::*, Rv32F,
    };
    use openvm_rv32f_transpiler::FpOpcode;
    use openvm_rv32im_circuit::Rv32ImGpuProverExt;
    use openvm_sha2_circuit::Sha2GpuProverExt;
    use openvm_stark_backend::{p3_air::BaseAir, prover::AirProvingContext, StarkEngine};
    use openvm_stark_sdk::config::baby_bear_poseidon2::BabyBearPoseidon2Config;

    use super::Rv32FSha2Config;

    /// Bridges a CPU `VmChipWrapper<F, FILLER>` (which operates on `MatrixRecordArena<F>`)
    /// into OpenVM's GPU backend (which records into `DenseRecordArena` and proves on `GpuBackend`).
    ///
    /// Trace generation runs in parallel on CPU via the existing `TraceFiller` (updating the
    /// hybrid `VariableRangeCheckerChipGPU`'s CPU counter), then uploads the filled row-major
    /// matrix and transposes it on GPU into `DeviceMatrix<F>`.
    struct DenseHybridChip<A, AdapterRec, CoreRec, FILLER> {
        cpu_chip: VmChipWrapper<F, FILLER>,
        trace_width: usize,
        device_ctx: GpuDeviceCtx,
        _marker: PhantomData<fn() -> (A, AdapterRec, CoreRec)>,
    }

    impl<A, AdapterRec, CoreRec, FILLER> DenseHybridChip<A, AdapterRec, CoreRec, FILLER> {
        fn new(
            cpu_chip: VmChipWrapper<F, FILLER>,
            trace_width: usize,
            device_ctx: GpuDeviceCtx,
        ) -> Self {
            Self {
                cpu_chip,
                trace_width,
                device_ctx,
                _marker: PhantomData,
            }
        }
    }

    impl<A, AdapterRec, CoreRec, FILLER> Chip<DenseRecordArena, GpuBackend>
        for DenseHybridChip<A, AdapterRec, CoreRec, FILLER>
    where
        A: AdapterTraceExecutor<F> + 'static,
        AdapterRec: Sized + 'static,
        CoreRec: Sized + 'static,
        [u8]: BorrowMut<AdapterRec> + BorrowMut<CoreRec>,
        FILLER: TraceFiller<F> + 'static,
    {
        fn generate_proving_ctx(&self, mut arena: DenseRecordArena) -> AirProvingContext<GpuBackend> {
            let bytes_len = arena.allocated().len();
            if bytes_len == 0 {
                return get_empty_air_proving_ctx();
            }
            let layout = EmptyAdapterCoreLayout::<F, A>::new();
            let record_size = RecordSeeker::<
                DenseRecordArena,
                (&mut AdapterRec, &mut CoreRec),
                EmptyAdapterCoreLayout<F, A>,
            >::get_aligned_record_size(&layout);
            debug_assert_eq!(bytes_len % record_size, 0);
            let num_records = bytes_len / record_size;

            let mut matrix_arena =
                MatrixRecordArena::<F>::with_capacity(num_records, self.trace_width);
            arena
                .get_record_seeker::<(&mut AdapterRec, &mut CoreRec), EmptyAdapterCoreLayout<F, A>>()
                .transfer_to_matrix_arena(&mut matrix_arena, layout);
            drop(arena);

            let cpu_ctx = Chip::<
                MatrixRecordArena<F>,
                CpuBackend<BabyBearPoseidon2Config>,
            >::generate_proving_ctx(&self.cpu_chip, matrix_arena);
            let trace = transport_matrix_h2d_row(&cpu_ctx.common_main, &self.device_ctx)
                .expect("H2D row-major trace transfer failed");
            AirProvingContext {
                cached_mains: vec![],
                common_main: trace,
                public_values: cpu_ctx.public_values,
            }
        }
    }

    /// Hybrid GPU prover extension for `Rv32F` (CPU parallel tracegen + GPU STARK proving).
    pub struct Rv32FGpuProverExt;

    impl VmProverExtension<BabyBearPoseidon2GpuEngine, DenseRecordArena, Rv32F>
        for Rv32FGpuProverExt
    {
        fn extend_prover(
            &self,
            extension: &Rv32F,
            inventory: &mut ChipInventory<BabyBearPoseidon2Config, DenseRecordArena, GpuBackend>,
        ) -> Result<(), ChipInventoryError> {
            let range_checker_gpu = get_inventory_range_checker(inventory);
            let device_ctx = range_checker_gpu.device_ctx.clone();
            let cpu_range_checker = range_checker_gpu
                .cpu_chip
                .clone()
                .expect("SystemGpuBuilder must create hybrid VariableRangeCheckerChipGPU");
            let timestamp_max_bits = inventory.timestamp_max_bits();
            let pointer_max_bits = inventory.airs().pointer_max_bits();
            let mem_helper = SharedMemoryHelper::new(cpu_range_checker.clone(), timestamp_max_bits);

            let _range_tuple_checker = {
                let existing_chip = inventory
                    .find_chip::<Arc<RangeTupleCheckerChipGPU<2>>>()
                    .find(|c| {
                        c.sizes[0] >= extension.range_tuple_checker_sizes[0]
                            && c.sizes[1] >= extension.range_tuple_checker_sizes[1]
                    });
                if let Some(chip) = existing_chip {
                    chip.clone()
                } else {
                    let air: &RangeTupleCheckerAir<2> = inventory.next_air()?;
                    let chip = Arc::new(RangeTupleCheckerChipGPU::hybrid(
                        Arc::new(RangeTupleCheckerChip::new(air.bus)),
                        device_ctx.clone(),
                    ));
                    inventory.add_periphery_chip(chip.clone());
                    chip
                }
            };

            let width = BaseAir::<F>::width(inventory.next_air::<Rv32FmulAir>()?);
            inventory.add_executor_chip(DenseHybridChip::<
                Rv32FpAdapterExecutor,
                Rv32FpAdapterRecord,
                FmulCoreRecord,
                _,
            >::new(
                Rv32FmulChip::new(
                    FmulFiller::new(
                        Rv32FpAdapterFiller,
                        cpu_range_checker.clone(),
                        FpOpcode::CLASS_OFFSET,
                    ),
                    mem_helper.clone(),
                ),
                width,
                device_ctx.clone(),
            ));

            let width = BaseAir::<F>::width(inventory.next_air::<Rv32FaddAir>()?);
            inventory.add_executor_chip(DenseHybridChip::<
                Rv32FpAdapterExecutor,
                Rv32FpAdapterRecord,
                FaddCoreRecord,
                _,
            >::new(
                Rv32FaddChip::new(
                    FaddFiller::new(
                        Rv32FpAdapterFiller,
                        cpu_range_checker.clone(),
                        FpOpcode::CLASS_OFFSET,
                    ),
                    mem_helper.clone(),
                ),
                width,
                device_ctx.clone(),
            ));

            let width = BaseAir::<F>::width(inventory.next_air::<Rv32FdivAir>()?);
            inventory.add_executor_chip(DenseHybridChip::<
                Rv32FpAdapterExecutor,
                Rv32FpAdapterRecord,
                FdivCoreRecord,
                _,
            >::new(
                Rv32FdivChip::new(
                    FdivFiller::new(
                        Rv32FpAdapterFiller,
                        cpu_range_checker.clone(),
                        FpOpcode::CLASS_OFFSET,
                    ),
                    mem_helper.clone(),
                ),
                width,
                device_ctx.clone(),
            ));

            let width = BaseAir::<F>::width(inventory.next_air::<Rv32FsqrtAir>()?);
            inventory.add_executor_chip(DenseHybridChip::<
                Rv32FpUnaryAdapterExecutor,
                Rv32FpUnaryAdapterRecord,
                FsqrtCoreRecord,
                _,
            >::new(
                Rv32FsqrtChip::new(
                    FsqrtFiller::new(
                        Rv32FpUnaryAdapterFiller,
                        cpu_range_checker.clone(),
                        FpOpcode::CLASS_OFFSET,
                    ),
                    mem_helper.clone(),
                ),
                width,
                device_ctx.clone(),
            ));

            let width = BaseAir::<F>::width(inventory.next_air::<Rv32FxferAir>()?);
            inventory.add_executor_chip(DenseHybridChip::<
                Rv32FpMoveAdapterExecutor,
                Rv32FpMoveAdapterRecord,
                FxferCoreRecord,
                _,
            >::new(
                Rv32FxferChip::new(
                    FxferFiller::new(Rv32FpMoveAdapterFiller, FpOpcode::CLASS_OFFSET),
                    mem_helper.clone(),
                ),
                width,
                device_ctx.clone(),
            ));

            let width = BaseAir::<F>::width(inventory.next_air::<Rv32FmemAir>()?);
            inventory.add_executor_chip(DenseHybridChip::<
                Rv32FpMemAdapterExecutor,
                Rv32FpMemAdapterRecord,
                FmemCoreRecord,
                _,
            >::new(
                Rv32FmemChip::new(
                    FmemFiller::new(
                        Rv32FpMemAdapterFiller::new(
                            cpu_range_checker.clone(),
                            extension.fp_register_as,
                            pointer_max_bits,
                        ),
                        FpOpcode::CLASS_OFFSET,
                    ),
                    mem_helper.clone(),
                ),
                width,
                device_ctx.clone(),
            ));

            let width = BaseAir::<F>::width(inventory.next_air::<Rv32FsubAir>()?);
            inventory.add_executor_chip(DenseHybridChip::<
                Rv32FpAdapterExecutor,
                Rv32FpAdapterRecord,
                FsubCoreRecord,
                _,
            >::new(
                Rv32FsubChip::new(
                    FsubFiller::new(
                        Rv32FpAdapterFiller,
                        cpu_range_checker.clone(),
                        FpOpcode::CLASS_OFFSET,
                    ),
                    mem_helper.clone(),
                ),
                width,
                device_ctx.clone(),
            ));

            let width = BaseAir::<F>::width(inventory.next_air::<Rv32FsgnjAir>()?);
            inventory.add_executor_chip(DenseHybridChip::<
                Rv32FpAdapterExecutor,
                Rv32FpAdapterRecord,
                FsgnjCoreRecord,
                _,
            >::new(
                Rv32FsgnjChip::new(
                    FsgnjFiller::new(
                        Rv32FpAdapterFiller,
                        cpu_range_checker.clone(),
                        FpOpcode::CLASS_OFFSET,
                    ),
                    mem_helper.clone(),
                ),
                width,
                device_ctx.clone(),
            ));

            let width = BaseAir::<F>::width(inventory.next_air::<Rv32FminmaxAir>()?);
            inventory.add_executor_chip(DenseHybridChip::<
                Rv32FpAdapterExecutor,
                Rv32FpAdapterRecord,
                FminmaxCoreRecord,
                _,
            >::new(
                Rv32FminmaxChip::new(
                    FminmaxFiller::new(
                        Rv32FpAdapterFiller,
                        cpu_range_checker.clone(),
                        FpOpcode::CLASS_OFFSET,
                    ),
                    mem_helper.clone(),
                ),
                width,
                device_ctx.clone(),
            ));

            let width = BaseAir::<F>::width(inventory.next_air::<Rv32FcmpAir>()?);
            inventory.add_executor_chip(DenseHybridChip::<
                Rv32FcmpAdapterExecutor,
                Rv32FpAdapterRecord,
                FcmpCoreRecord,
                _,
            >::new(
                Rv32FcmpChip::new(
                    FcmpFiller::new(
                        Rv32FcmpAdapterFiller,
                        cpu_range_checker.clone(),
                        FpOpcode::CLASS_OFFSET,
                    ),
                    mem_helper.clone(),
                ),
                width,
                device_ctx.clone(),
            ));

            let width = BaseAir::<F>::width(inventory.next_air::<Rv32FclassAir>()?);
            inventory.add_executor_chip(DenseHybridChip::<
                Rv32FpUnaryAdapterExecutor,
                Rv32FpUnaryAdapterRecord,
                FclassCoreRecord,
                _,
            >::new(
                Rv32FclassChip::new(
                    FclassFiller::new(
                        Rv32FpUnaryAdapterFiller,
                        cpu_range_checker.clone(),
                        FpOpcode::CLASS_OFFSET,
                    ),
                    mem_helper.clone(),
                ),
                width,
                device_ctx.clone(),
            ));

            let width = BaseAir::<F>::width(inventory.next_air::<Rv32FcvtF2IAir>()?);
            inventory.add_executor_chip(DenseHybridChip::<
                Rv32FpUnaryAdapterExecutor,
                Rv32FpUnaryAdapterRecord,
                FcvtF2ICoreRecord,
                _,
            >::new(
                Rv32FcvtF2IChip::new(
                    FcvtF2IFiller::new(
                        Rv32FpUnaryAdapterFiller,
                        cpu_range_checker.clone(),
                        FpOpcode::CLASS_OFFSET,
                    ),
                    mem_helper.clone(),
                ),
                width,
                device_ctx.clone(),
            ));

            let width = BaseAir::<F>::width(inventory.next_air::<Rv32FcvtI2FAir>()?);
            inventory.add_executor_chip(DenseHybridChip::<
                Rv32FpUnaryAdapterExecutor,
                Rv32FpUnaryAdapterRecord,
                FcvtI2FCoreRecord,
                _,
            >::new(
                Rv32FcvtI2FChip::new(
                    FcvtI2FFiller::new(
                        Rv32FpUnaryAdapterFiller,
                        cpu_range_checker.clone(),
                        FpOpcode::CLASS_OFFSET,
                    ),
                    mem_helper.clone(),
                ),
                width,
                device_ctx.clone(),
            ));

            let width = BaseAir::<F>::width(inventory.next_air::<Rv32FmaAir>()?);
            inventory.add_executor_chip(DenseHybridChip::<
                Rv32Fp3AdapterExecutor,
                Rv32Fp3AdapterRecord,
                FmaCoreRecord,
                _,
            >::new(
                Rv32FmaChip::new(
                    FmaFiller::new(
                        Rv32Fp3AdapterFiller,
                        cpu_range_checker,
                        FpOpcode::CLASS_OFFSET,
                    ),
                    mem_helper,
                ),
                width,
                device_ctx,
            ));

            Ok(())
        }
    }

    /// GPU builder for `Rv32FSha2Config`: CUDA system + RV32IM + SHA-2, hybrid CPU→GPU Rv32F.
    #[derive(Clone)]
    pub struct Rv32FSha2GpuBuilder;

    type E = BabyBearPoseidon2GpuEngine;

    impl VmBuilder<E> for Rv32FSha2GpuBuilder {
        type VmConfig = Rv32FSha2Config;
        type SystemChipInventory = SystemChipInventoryGPU;
        type RecordArena = DenseRecordArena;

        fn create_chip_complex(
            &self,
            config: &Rv32FSha2Config,
            circuit: AirInventory<<E as StarkEngine>::SC>,
            device_ctx: &openvm_stark_backend::EngineDeviceCtx<E>,
        ) -> Result<
            VmChipComplex<
                <E as StarkEngine>::SC,
                Self::RecordArena,
                <E as StarkEngine>::PB,
                Self::SystemChipInventory,
            >,
            ChipInventoryError,
        > {
            let mut chip_complex = VmBuilder::<E>::create_chip_complex(
                &SystemGpuBuilder,
                &config.system,
                circuit,
                device_ctx,
            )?;
            let inventory = &mut chip_complex.inventory;
            VmProverExtension::<E, _, _>::extend_prover(&Rv32ImGpuProverExt, &config.base, inventory)?;
            VmProverExtension::<E, _, _>::extend_prover(&Rv32ImGpuProverExt, &config.io, inventory)?;
            VmProverExtension::<E, _, _>::extend_prover(&Rv32ImGpuProverExt, &config.mul, inventory)?;
            VmProverExtension::<E, _, _>::extend_prover(&Rv32FGpuProverExt, &config.f, inventory)?;
            VmProverExtension::<E, _, _>::extend_prover(&Sha2GpuProverExt, &config.sha2, inventory)?;
            Ok(chip_complex)
        }
    }
}

#[cfg(feature = "cuda")]
pub use gpu::Rv32FSha2GpuBuilder;
