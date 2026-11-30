use crate::{mem_align_byte_sm::MemAlignByteSM, MemAlignCollector};
use zisk_sm_mem_common::MemAlignCheckPoint;

use proofman_common::{AirInstance, FromTrace, ProofCtx, SetupCtx};
use proofman_fields::PrimeField64;
use std::{collections::HashMap, sync::Arc};
use zisk_common::StatsType;
use zisk_common::{
    BusDevice, CheckPoint, ChunkId, CollectorBytes, Instance, InstanceCtx, InstanceType,
    PayloadType,
};
use zisk_pil::{
    MemAlignReadByteAirValues, MemAlignReadByteLargeAirValues, MemAlignReadByteLargeTrace,
    MemAlignReadByteTrace, MemAlignReadByteTraceRow, MemAlignReadByteTraceRowPacked,
};

const ROWS: usize = MemAlignReadByteTrace::<()>::NUM_ROWS;
const AIR_ID: usize = MemAlignReadByteTrace::<()>::AIR_ID;
const LARGE_ROWS: usize = MemAlignReadByteLargeTrace::<()>::NUM_ROWS;
const LARGE_AIR_ID: usize = MemAlignReadByteLargeTrace::<()>::AIR_ID;

pub struct MemAlignReadByteInstance<F: PrimeField64> {
    /// Instance context
    ictx: InstanceCtx,

    /// Checkpoint data for this memory align instance.
    checkpoint: HashMap<ChunkId, MemAlignCheckPoint>,

    mem_align_byte_sm: Arc<MemAlignByteSM<F>>,
}

impl<F: PrimeField64> MemAlignReadByteInstance<F> {
    pub fn new(mem_align_sm: Arc<MemAlignByteSM<F>>, mut ictx: InstanceCtx) -> Self {
        let meta = ictx.plan.meta.take().expect("Expected metadata in ictx.plan.meta");

        let checkpoint = *meta
            .downcast::<HashMap<ChunkId, MemAlignCheckPoint>>()
            .expect("Failed to downcast ictx.plan.meta to expected type");

        Self { ictx, checkpoint, mem_align_byte_sm: mem_align_sm }
    }

    /// `true` when this instance is the tall air. The two commit the same columns, so the row type
    /// is shared and only the trace — and with it the height and air id — differs.
    fn is_large(&self) -> bool {
        self.ictx.plan.air_id == MemAlignReadByteLargeTrace::<()>::AIR_ID
    }

    pub fn build_mem_align_read_byte_collector(&self, chunk_id: ChunkId) -> MemAlignCollector {
        MemAlignCollector::new(&self.checkpoint[&chunk_id])
    }

    /// The instance from the rows the GPU planner built (`ZISK_MEM_GPU_FILL`).
    fn device_witness(
        &self,
        air_id: usize,
        segment: usize,
        trace_buffer: Vec<F>,
        packed: bool,
    ) -> Result<AirInstance<F>, zisk_common::WitnessError<F>> {
        use crate::mem_device_rows::align_device_instance;
        if self.is_large() {
            align_device_instance::<F, MemAlignReadByteTraceRowPacked<F>, LARGE_ROWS, LARGE_AIR_ID>(
                air_id,
                segment,
                trace_buffer,
                packed,
                |t, used| {
                    let mut v = MemAlignReadByteLargeAirValues::<F>::new();
                    v.padding_size = F::from_usize(t.num_rows() - used);
                    AirInstance::new_from_trace(FromTrace::new(t).with_air_values(&mut v))
                },
            )
        } else {
            align_device_instance::<F, MemAlignReadByteTraceRowPacked<F>, ROWS, AIR_ID>(
                air_id,
                segment,
                trace_buffer,
                packed,
                |t, used| {
                    let mut v = MemAlignReadByteAirValues::<F>::new();
                    v.padding_size = F::from_usize(t.num_rows() - used);
                    AirInstance::new_from_trace(FromTrace::new(t).with_air_values(&mut v))
                },
            )
        }
    }
}

impl<F: PrimeField64> Instance<F> for MemAlignReadByteInstance<F> {
    fn compute_witness(
        &self,
        _pctx: &ProofCtx<F>,
        _sctx: &SetupCtx<F>,
        collectors: Vec<(usize, Box<dyn BusDevice<PayloadType>>)>,
        trace_buffer: Vec<F>,
        packed: bool,
    ) -> zisk_common::WitnessResult<F> {
        let air_id = self.ictx.plan.air_id;
        let segment =
            usize::from(self.ictx.plan.segment_id.expect("MemAlign plan without segment"));
        // No collectors: the executor left the rows to the device (a device failure here makes
        // it collect the instance and come back with collectors for the CPU witness).
        if collectors.is_empty() {
            return self.device_witness(air_id, segment, trace_buffer, packed).map(Some);
        }
        let mut total_rows = 0;
        let inputs: Vec<_> = collectors
            .into_iter()
            .map(|(_, collector)| {
                let collector = collector.as_any().downcast::<MemAlignCollector>().unwrap();

                total_rows += collector.count();

                collector.inputs
            })
            .collect();
        let sm = &self.mem_align_byte_sm;
        let used_rows = total_rows as usize;
        let instance = match (self.is_large(), packed) {
            (false, true) => sm.compute_witness::<
                MemAlignReadByteTrace<MemAlignReadByteTraceRowPacked<F>>,
                MemAlignReadByteTraceRowPacked<F>,
            >(&inputs, used_rows, trace_buffer)?,
            (false, false) => sm.compute_witness::<
                MemAlignReadByteTrace<MemAlignReadByteTraceRow<F>>,
                MemAlignReadByteTraceRow<F>,
            >(&inputs, used_rows, trace_buffer)?,
            (true, true) => sm.compute_witness::<
                MemAlignReadByteLargeTrace<MemAlignReadByteTraceRowPacked<F>>,
                MemAlignReadByteTraceRowPacked<F>,
            >(&inputs, used_rows, trace_buffer)?,
            (true, false) => sm.compute_witness::<
                MemAlignReadByteLargeTrace<MemAlignReadByteTraceRow<F>>,
                MemAlignReadByteTraceRow<F>,
            >(&inputs, used_rows, trace_buffer)?,
        };
        #[cfg(feature = "mem-witness-test")]
        if packed {
            let words = MemAlignReadByteTraceRowPacked::<F>::PACKED_WORDS;
            crate::mem_device_rows::align_dump(
                air_id,
                segment,
                &crate::mem_gpu_fill::rows_as_words(&instance.trace)[..instance.num_rows * words],
                words,
            );
        }
        Ok(Some(instance))
    }

    fn collector_capacity_bytes(&self) -> CollectorBytes {
        MemAlignCollector::capacity_bytes(self.checkpoint.values())
    }

    fn lendable_buffers(&self) -> Vec<usize> {
        zisk_common::lent_memory::lendable(MemAlignCollector::buffer_sizes(
            self.checkpoint.values(),
        ))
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

    /// Builds an input collector for the instance.
    ///
    /// # Arguments
    /// * `chunk_id` - The chunk ID associated with the input collector.
    ///
    /// # Returns
    /// An `Option` containing the input collector for the instance.
    fn build_inputs_collector(&self, chunk_id: ChunkId) -> Option<Box<dyn BusDevice<PayloadType>>> {
        Some(Box::new(MemAlignCollector::new(&self.checkpoint[&chunk_id])))
    }
}
