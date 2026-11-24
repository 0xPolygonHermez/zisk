use crate::{
    mem_module_collector::MemModuleCollector, MemInputs, MemModule, MemOps, MemPreviousSegment,
};
use proofman_common::{ProofCtx, SetupCtx};
use proofman_fields::PrimeField64;
use std::sync::Arc;
use zisk_common::StatsType;
// `phase_ms` is only ever read inside a `phase_log!`, which vanishes without the
// `witness_timers` feature -- and takes the only use of the import with it.
#[allow(unused_imports)]
use zisk_common::{phase_end, phase_log, phase_ms, phase_start};
use zisk_common::{
    BusDevice, CheckPoint, ChunkId, CollectorBytes, Instance, InstanceCtx, InstanceType,
    PayloadType,
};
use zisk_sm_mem_common::MemModuleSegmentCheckPoint;

#[cfg(feature = "legacy_mem_count_and_plan")]
use crate::MemInput;
#[cfg(feature = "legacy_mem_count_and_plan")]
use proofman_util::{timer_start_debug, timer_stop_and_log_debug};
#[cfg(feature = "legacy_mem_count_and_plan")]
use rayon::prelude::*;
#[cfg(feature = "legacy_mem_count_and_plan")]
use zisk_pil::MemTrace;

pub struct MemModuleInstance<F: PrimeField64> {
    /// Instance context
    ictx: InstanceCtx,

    module: Arc<dyn MemModule<F>>,

    check_point: MemModuleSegmentCheckPoint,
    min_addr: u32,
    #[allow(dead_code)]
    max_addr: u32,
    init: bool,
}

impl<F: PrimeField64> MemModuleInstance<F> {
    pub fn new(module: Arc<dyn MemModule<F>>, ictx: InstanceCtx) -> Self {
        let meta = ictx.plan.meta.as_ref().unwrap();
        let mem_check_point = meta.downcast_ref::<MemModuleSegmentCheckPoint>().unwrap().clone();

        let (min_addr, max_addr) = module.get_addr_range();
        let init = module.is_initializable();

        Self {
            ictx,
            module: module.clone(),
            check_point: mem_check_point,
            min_addr,
            max_addr,
            init,
        }
    }

    #[cfg(feature = "legacy_mem_count_and_plan")]
    fn prepare_inputs(&self, inputs: &mut [MemInput], parallelize: bool) {
        // sort all instance inputs
        timer_start_debug!(MEM_SORT);
        if parallelize {
            inputs.par_sort_by_key(|input| (input.addr, input.step));
        } else {
            inputs.sort_by_key(|input| (input.addr, input.step));
        }
        timer_stop_and_log_debug!(MEM_SORT);
    }

    pub fn build_mem_collector(
        &self,
        chunk_id: ChunkId,
        mem_sections: &dyn zisk_core::MemDataSection,
    ) -> MemModuleCollector {
        let chunk_check_point = self.check_point.chunks.get(&chunk_id).unwrap();
        let mut collector = MemModuleCollector::new(
            chunk_check_point,
            self.min_addr,
            self.ictx.plan.segment_id.unwrap(),
            Some(chunk_id) == self.check_point.first_chunk_id,
            self.module.is_dual(),
            !self.module.derives_read_values(),
            #[cfg(feature = "save_addr_action")]
            self.module.get_mem_name(),
            #[cfg(feature = "save_addr_action")]
            chunk_id.0,
        );

        if self.init && chunk_id == ChunkId(0) {
            collector.init_with_mem_sections(mem_sections);
        }
        collector
    }

    /// Bytes of each buffer its collectors reserve: one collector per chunk, with a buffer of
    /// packed accesses and one of values ([`MemModuleCollector::reserved_buffers`]).
    fn buffer_sizes(&self) -> Vec<usize> {
        let is_dual = self.module.is_dual();
        let keep_read_values = !self.module.derives_read_values();
        self.check_point
            .chunks
            .values()
            .flat_map(|cp| MemModuleCollector::reserved_buffers(cp, is_dual, keep_read_values))
            .collect()
    }
}

impl<F: PrimeField64> Instance<F> for MemModuleInstance<F> {
    fn compute_witness(
        &self,
        _pctx: &ProofCtx<F>,
        _sctx: &SetupCtx<F>,
        collectors: Vec<(usize, Box<dyn BusDevice<PayloadType>>)>,
        trace_buffer: Vec<F>,
        packed: bool,
    ) -> zisk_common::WitnessResult<F> {
        // Collect inputs from all collectors. At most, one of them has `prev_last_value` non zero,
        // we take this `prev_last_value`, which represents the last value of the previous segment.

        // let mut last_value = MemLastValue::new(SegmentId(0), 0, 0);
        // Timed apart: flattening the per-chunk input vectors into one is a full copy of every
        // operation, and `Iterator::flatten` gives `collect` no usable size hint, so the
        // destination is grown and recopied as it goes.
        // No collectors: the executor left the rows to the device (a device failure here makes
        // it collect the instance and come back with collectors for the CPU witness).
        if collectors.is_empty() {
            let segment_id = self.ictx.plan.segment_id.unwrap();
            return self.module.compute_witness_gpu_arena(
                segment_id,
                self.check_point.is_last_segment,
                trace_buffer,
                packed,
            );
        }
        phase_start!(t_gather);
        #[cfg(feature = "witness_timers")]
        let n_collectors = collectors.len();
        let mut prev_segment: Option<MemPreviousSegment> = None;
        let inputs: Vec<MemInputs> = collectors
            .into_iter()
            .map(|(_, collector)| {
                let mem_module_collector =
                    collector.as_any().downcast::<MemModuleCollector>().unwrap();

                if mem_module_collector.prev_segment.is_some() {
                    assert!(prev_segment.is_none());
                    prev_segment = mem_module_collector.prev_segment;
                }
                mem_module_collector.inputs
            })
            .collect();
        // No flatten on the offsets path: the fill only ever walks the operations in order, so the
        // per-chunk vectors are handed over as they are and `MemOps` chains them lazily. Copying
        // them into one contiguous vector was the largest single cost of the witness computation.
        // The legacy path still needs them sorted, and sorting needs one contiguous run, so there
        // it is flattened into a single chunk.
        #[cfg(feature = "legacy_mem_count_and_plan")]
        let inputs = {
            let keep_read_values = inputs.iter().all(|c| c.keeps_read_values());
            let mut flat = inputs.iter().flat_map(|c| c.iter()).collect::<Vec<MemInput>>();
            drop(inputs);
            let parallelize = self.ictx.plan.air_id == MemTrace::<F>::AIR_ID
                && self.ictx.plan.airgroup_id == MemTrace::<F>::AIRGROUP_ID;
            self.prepare_inputs(&mut flat, parallelize);
            vec![MemInputs::from_inputs(flat, keep_read_values)]
        };
        let mem_ops = MemOps::new(&inputs);

        phase_end!(d_gather, t_gather);

        if mem_ops.is_empty() {
            return Ok(None);
        }

        // This method calculates intermediate accesses without adding inputs and trims
        // the inputs while considering skipped rows for this instance.
        // Additionally, it computes the necessary information for memory continuations.
        let prev_segment =
            prev_segment.unwrap_or(MemPreviousSegment { addr: self.min_addr, step: 0, value: 0 });

        // Extract segment id from instance context
        let segment_id = self.ictx.plan.segment_id.unwrap();

        let is_last_segment = self.check_point.is_last_segment;
        phase_log!(
            "{}[{}] gather: {} ops from {} chunks in {:.0}ms",
            self.module.get_mem_name(),
            usize::from(segment_id),
            mem_ops.len(),
            n_collectors,
            phase_ms!(d_gather)
        );
        Ok(Some(self.module.compute_witness(
            mem_ops,
            segment_id,
            is_last_segment,
            &prev_segment,
            trace_buffer,
            packed,
            &self.check_point,
        )?))
    }

    /// Builds an input collector for the instance.
    ///
    /// # Arguments
    /// * `chunk_id` - The chunk ID associated with the input collector.
    ///
    /// # Returns
    /// An `Option` containing the input collector for the instance.
    fn build_inputs_collector(&self, chunk_id: ChunkId) -> Option<Box<dyn BusDevice<PayloadType>>> {
        // The device built this block's rows of this memory from the planner's retained accesses:
        // nothing to collect from the replay.
        if crate::mem_device_rows::rows_on_device() {
            return None;
        }
        let chunk_check_point = self.check_point.chunks.get(&chunk_id).unwrap();
        let collector = MemModuleCollector::new(
            chunk_check_point,
            self.min_addr,
            self.ictx.plan.segment_id.unwrap(),
            Some(chunk_id) == self.check_point.first_chunk_id,
            self.module.is_dual(),
            !self.module.derives_read_values(),
            #[cfg(feature = "save_addr_action")]
            self.module.get_mem_name(),
            #[cfg(feature = "save_addr_action")]
            chunk_id.0,
        );

        assert!(!self.init, "mem module instance should not build collector with init because method don't has mem_sections as argument");
        // if self.init && chunk_id == ChunkId(0) {
        //     collector.init_with_mem_sections(mem_sections);
        // }
        Some(Box::new(collector))
    }

    /// The buffers of [`buffer_sizes`](Self::buffer_sizes).
    fn collector_capacity_bytes(&self) -> CollectorBytes {
        CollectorBytes::of_buffers(self.buffer_sizes())
    }

    fn lendable_buffers(&self) -> Vec<usize> {
        zisk_common::lent_memory::lendable(self.buffer_sizes())
    }

    fn check_point(&self) -> &CheckPoint {
        &self.ictx.plan.check_point
    }

    fn instance_type(&self) -> InstanceType {
        InstanceType::Instance
    }

    fn stats_type(&self) -> StatsType {
        StatsType::Memory
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
}
