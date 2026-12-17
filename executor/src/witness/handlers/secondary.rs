//! [`SecondaryWitnessHandler`] — witness compute for non-ROM `InstanceType::Instance`
//! secondary state machines.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use proofman_common::{BufferPool, ProofCtx, SetupCtx};
use proofman_fields::PrimeField64;

use super::SecnInstanceMap;
use crate::error::{ExecutorError, ExecutorResult, MutexExt, RwLockExt};
use crate::state::ExecutionState;
use crate::{AirClassifier, ChunkDataCollector, WitnessGenerator};
use zisk_common::{BusDevice, Instance, PayloadType};

/// The collectors of one instance, as `collect_instance` returns them.
type Collectors = Vec<(usize, Box<dyn BusDevice<PayloadType>>)>;

/// The memory instances collected on the CPU after the device dropped the block: one collection
/// pass at a time, over every memory instance that still needs collectors, so an instance failing
/// or coming up meanwhile finds its collectors ready. A pass fills its store entries chunk by
/// chunk, so a memory instance reads the store only under this lock, once the pass is complete.
/// `on_device` holds the instances a witness hook is computing from the device rows right now: a
/// pass collects them too, as they may fail next.
struct MemFallback {
    on_device: Vec<usize>,
}
static MEM_FALLBACK: Mutex<MemFallback> = Mutex::new(MemFallback { on_device: Vec::new() });

/// Secondary handler witness computation for non-ROM `InstanceType::Instance` secondaries.
pub struct SecondaryWitnessHandler;

impl SecondaryWitnessHandler {
    /// Compute the witness for `global_id` (assumed to be a non-ROM `InstanceType::Instance`).
    #[allow(clippy::too_many_arguments)]
    pub fn dispatch<F: PrimeField64>(
        generator: &WitnessGenerator,
        collector: &ChunkDataCollector<F>,
        state: &ExecutionState<F>,
        pctx: &ProofCtx<F>,
        sctx: &SetupCtx<F>,
        global_id: usize,
        buffer_pool: &dyn BufferPool<F>,
        stats_scope_id: u64,
        collect: bool,
    ) -> ExecutorResult<()> {
        // Cloned out so the guard drops before the collect and the witness: held across them, it
        // kept the second registration round's write waiting for every secondary witness in flight.
        let secn_instance = state
            .instance_set
            .secn_instances
            .read_or_poison("secn_instances")?
            .get(&global_id)
            .cloned()
            .ok_or(ExecutorError::InstanceNotFound { global_id })?;

        let instance = &*secn_instance;
        let has_collectors = |global_id: usize| -> ExecutorResult<bool> {
            Ok(state
                .collector_store
                .inner
                .read_or_poison("collector_store")?
                .contains_key(&global_id))
        };
        // An instance whose rows come from the GPU planner gets no collectors; should the device
        // fail it after all, it is collected here and computed on the CPU like any other, on the
        // buffer the failure handed back (a second `take_buffer` would lose that one).
        let mut trace_buffer = None;
        if !collect {
            MEM_FALLBACK.lock_or_poison("mem_fallback")?.on_device.push(global_id);
            let computed = generator.compute_secn_witness(
                pctx,
                sctx,
                state,
                global_id,
                instance,
                Vec::new(),
                buffer_pool.take_buffer(),
                stats_scope_id,
            );
            MEM_FALLBACK.lock_or_poison("mem_fallback")?.on_device.retain(|&g| g != global_id);
            match computed {
                Ok(()) => return Ok(()),
                Err((e, buffer)) => {
                    zisk_asm_runner::device_mem_witness_failed(&e.to_string());
                    trace_buffer = buffer;
                }
            }
        }
        // From here a failure gives the buffer it holds back to the pool, which never replaces one
        // it lost: its next reset, and every one after, would report the job as short of a buffer.
        let collect_inputs = || -> ExecutorResult<Collectors> {
            let (_, air_id) = pctx.dctx_get_instance_info(global_id)?;
            if AirClassifier::is_memory_related(air_id) || AirClassifier::is_mem_align(air_id) {
                Self::collect_mem_pass(collector, state, pctx, global_id, instance)?;
            } else if !has_collectors(global_id)? {
                collector.collect_single(pctx, state, global_id, instance)?;
            }
            state.take_collectors_for_instance(global_id, instance.instance_type())
        };
        let collectors = match collect_inputs() {
            Ok(collectors) => collectors,
            Err(e) => {
                Self::give_back(buffer_pool, trace_buffer, global_id);
                return Err(e);
            }
        };
        let trace_buffer = trace_buffer.unwrap_or_else(|| buffer_pool.take_buffer());

        generator
            .compute_secn_witness(
                pctx,
                sctx,
                state,
                global_id,
                instance,
                collectors,
                trace_buffer,
                stats_scope_id,
            )
            .map_err(|(e, buffer)| {
                Self::give_back(buffer_pool, buffer, global_id);
                e
            })
    }

    /// Returns to the pool the trace buffer a failed computation handed back, if it did.
    fn give_back<F: PrimeField64>(
        buffer_pool: &dyn BufferPool<F>,
        buffer: Option<Vec<F>>,
        global_id: usize,
    ) {
        if let Some(buffer) = buffer {
            if let Err(e) = buffer_pool.release_buffer(buffer) {
                tracing::error!("instance {global_id}: its trace buffer was not returned: {e}");
            }
        }
    }

    /// Collects, when `global_id` has no collectors yet, every memory instance of the block this
    /// process proves that still needs them in one pass: `global_id`, the ones not computed yet
    /// and without collectors in the store, and the ones running on the device rows. Falls back
    /// to collecting `global_id` alone when that set cannot be listed.
    fn collect_mem_pass<F: PrimeField64>(
        collector: &ChunkDataCollector<F>,
        state: &ExecutionState<F>,
        pctx: &ProofCtx<F>,
        global_id: usize,
        instance: &dyn Instance<F>,
    ) -> ExecutorResult<()> {
        // Before `MEM_FALLBACK`, as the dispatch took it until now: the lock order stays the same.
        let secn_instances = state.instance_set.secn_instances.read_or_poison("secn_instances")?;
        let fallback = MEM_FALLBACK.lock_or_poison("mem_fallback")?;
        if state.collector_store.inner.read_or_poison("collector_store")?.contains_key(&global_id) {
            return Ok(());
        }
        let pending = (|| -> ExecutorResult<SecnInstanceMap<F>> {
            let store = state.collector_store.inner.read_or_poison("collector_store")?;
            let mut pending = HashMap::new();
            for (&gid, instance) in secn_instances.iter() {
                let (_, air_id) = pctx.dctx_get_instance_info(gid)?;
                if !(AirClassifier::is_memory_related(air_id)
                    || AirClassifier::is_mem_align(air_id))
                {
                    continue;
                }
                let needed = gid == global_id
                    || fallback.on_device.contains(&gid)
                    || !pctx.dctx_is_instance_calculated(gid);
                if !needed || store.contains_key(&gid) || !pctx.dctx_is_my_process_instance(gid)? {
                    continue;
                }
                pending.insert(gid, Arc::clone(instance));
            }
            Ok(pending)
        })();
        // The pass holds `MEM_FALLBACK` throughout, not the instances: they are cloned out.
        drop(secn_instances);
        match pending {
            Ok(pending) => {
                tracing::info!(
                    "collecting {} memory instances on the CPU in one pass",
                    pending.len()
                );
                let pending = pending.iter().map(|(&gid, instance)| (gid, &**instance)).collect();
                collector.collect(pctx, state, pending)
            }
            Err(e) => {
                tracing::warn!(
                    "the memory instances still to compute could not be listed ({e}); each is collected as it comes up"
                );
                collector.collect_single(pctx, state, global_id, instance)
            }
        }
    }
}
