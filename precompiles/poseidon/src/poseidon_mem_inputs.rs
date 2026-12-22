use proofman_fields::{Goldilocks, PrimeField64};
use zisk_precomp_common::{MemBusHelpers, MemProcessor, PrecompileMemInputs};
use zisk_precomp_helpers::poseidon_goldilocks::{
    poseidon1_hash, poseidon2_hash, Poseidon1_16, Poseidon2_16,
};

use zisk_common::{OP, OPERATION_PRECOMPILED_BUS_DATA_SIZE};
use zisk_core::zisk_ops::ZiskOp;

use crate::PoseidonSM;

impl<F: PrimeField64> PrecompileMemInputs for PoseidonSM<F> {
    fn generate<P: MemProcessor>(
        addr_main: u64,
        step_main: u64,
        data: &[u64],
        only_counters: bool,
        mem_processors: &mut P,
    ) {
        // Get the basic data from the input
        // op,op_type,a,b,...
        let state: &mut [u64; 16] = &mut data[5..21].try_into().unwrap();

        // Apply the poseidon hash function for the family selected by the op field
        let state_gl = state.map(Goldilocks::new);
        let res_gl = if data[OP] == ZiskOp::Poseidon1 as u64 {
            poseidon1_hash::<Goldilocks, Poseidon1_16, 16>(&state_gl)
        } else {
            poseidon2_hash::<Goldilocks, Poseidon2_16, 16>(&state_gl)
        };
        for (i, d) in state.iter_mut().enumerate() {
            *d = res_gl[i].as_canonical_u64();
        }

        let read_params = 1;
        let write_params = 1;
        let chunks_per_param = 16;
        let params_count = read_params + write_params;
        let params_offset = OPERATION_PRECOMPILED_BUS_DATA_SIZE;
        for iparam in 0..params_count {
            let is_write = iparam >= read_params;
            let param_index = if is_write { iparam - read_params } else { iparam };
            let param_addr = addr_main + (param_index * 8 * chunks_per_param) as u64;

            // read/write all chunks of the iparam parameter
            let current_param_offset = if is_write {
                // if write calculate index over write_data
                chunks_per_param * (iparam - read_params)
            } else {
                params_offset + chunks_per_param * iparam
            };
            for ichunk in 0..chunks_per_param {
                let chunk_data = if only_counters && is_write {
                    0
                } else if is_write {
                    state[current_param_offset + ichunk]
                } else {
                    data[current_param_offset + ichunk]
                };
                MemBusHelpers::mem_aligned_op(
                    param_addr + ichunk as u64 * 8,
                    step_main,
                    chunk_data,
                    is_write,
                    mem_processors,
                );
            }
        }
    }

    fn should_skip<P: MemProcessor>(addr_main: u64, _data: &[u64], mem_processors: &mut P) -> bool {
        let write_params = 1;
        let chunks_per_param = 16;
        for param_index in 0..write_params {
            let param_addr = addr_main + (param_index * 8 * chunks_per_param) as u64;
            for ichunk in 0..chunks_per_param {
                let addr = param_addr + ichunk as u64 * 8;
                if !mem_processors.skip_addr(addr) {
                    return false;
                }
            }
        }
        true
    }
}
