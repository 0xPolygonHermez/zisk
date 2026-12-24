use crate::{
    coordinator::ActiveSetup,
    coordinator_errors::{CoordinatorError, CoordinatorResult},
    job_events::{CoordinatorJobEvent, CoordinatorJobResult},
    Coordinator,
};
use chrono::Utc;
use std::sync::{atomic::Ordering, Arc};
use tokio::sync::RwLock;
use tracing::{debug, error, info, warn};
use zisk_cluster_common::JobState;
use zisk_cluster_common::{
    CoordinatorMessageDto, ExecuteTaskResponseDto, ExecuteTaskResponseResultDataDto,
    HeartbeatAckDto, Job, JobId, JobPhase, ReconnectionDirectiveDto, RunAggregateProofsAckDto,
    SetupAggregationProgramAckDto, SetupProgramAckDto, SetupProgramDto, WorkerErrorDto, WorkerId,
    WorkerReconnectRequestDto, WorkerRegisterRequestDto, WorkerState,
};
use zisk_common::{Proof, SetupKey};

/// Trait for sending messages to workers through various communication channels.
///
/// This trait abstracts the message delivery mechanism, allowing different implementations
/// for various communication protocols (WebSocket, gRPC, etc.). Implementations should
/// be thread-safe (`Send + Sync`).
pub trait MessageSender {
    /// Sends a coordinator message to the connected worker.
    ///
    /// # Parameters
    ///
    /// * `msg` - The message to send, containing task assignments or control commands
    fn send(&self, msg: CoordinatorMessageDto) -> CoordinatorResult<()>;
}

impl Coordinator {
    /// Handles a setup program acknowledgement from a worker.
    ///
    /// Called when a worker reports that it has completed (or failed) a setup operation.
    pub(crate) async fn handle_stream_setup_program_ack(
        &self,
        mut ack: SetupProgramAckDto,
    ) -> CoordinatorResult<()> {
        let job_id = JobId::from(ack.job_id.clone());

        if ack.success && self.differs_from_cluster(&ack).await {
            ack.success = false;
            ack.error_message = Some("its VK differs from the cluster's".into());
        }

        if ack.success {
            info!(
                "[Setup] Worker {} completed setup for job_id {} hash_id {}",
                ack.worker_id, ack.job_id, ack.hash_id
            );
        } else {
            error!(
                "[Setup] Worker {} failed setup for job_id {} hash_id {}: {}",
                ack.worker_id,
                ack.job_id,
                ack.hash_id,
                ack.error_message.as_deref().unwrap_or("unknown error")
            );
        }
        // How long this worker took, if the setup was sent to it.
        let setup_seconds = self.take_setup_sent(&ack.worker_id, &ack.job_id).await;
        crate::metrics::record_setup_ack(
            &ack.worker_id,
            &ack.hash_id,
            ack.success,
            ack.error_message.as_deref(),
            setup_seconds,
        );

        // A successful SetupProgramAck proves the prover is healthy; any
        // lingering pending_recovery entry is stale (WRC will never arrive).
        // A failure proves the opposite — no artifacts for this program — so the
        // worker goes back to `Idle` (out of dispatch, still back-fillable) and
        // keeps any pending_recovery entry. While it owes other setups (a connecting worker is
        // sent them all) it stays `SettingUp`, since any of them may still fail.
        let worker_id = ack.worker_id.clone();
        if self.workers_pool.worker_state(&worker_id).await == Some(WorkerState::SettingUp) {
            if ack.success && self.owes_setup(&worker_id).await {
                debug!("[Setup] Worker {} has more setups to finish", worker_id);
            } else if ack.success {
                if self.pending_recovery.write().await.remove(&worker_id).is_some() {
                    warn!(
                        "[Recovery] Dropped stale pending_recovery for {} on SetupProgramAck",
                        worker_id
                    );
                }
                let _ =
                    self.workers_pool.mark_worker_with_state(&worker_id, WorkerState::Ready).await;
                info!("[Setup] Worker {} finished setup, now Ready", ack.worker_id);
            } else {
                self.workers_pool.release_settingup_to_idle(std::slice::from_ref(&worker_id)).await;
                warn!(
                    "[Setup] Worker {} failed setup, parked Idle and withheld from job dispatch",
                    ack.worker_id
                );
            }
        }

        // Remove this worker from the pending set and accumulate its VK.
        // Only count the VK if the worker was actually pending for this
        // setup — stray acks from unrelated workers must not poison the VK
        // validation.
        let outcome = {
            let mut pending = self.setup_pending.write().await;
            if let Some(state) = pending.get_mut(&job_id) {
                let was_pending = state.pending.remove(&ack.worker_id);
                if was_pending && ack.success {
                    state.vks.push((ack.worker_id.clone(), ack.vk, ack.hash_mode));
                }
                if state.pending.is_empty() {
                    let vks = std::mem::take(&mut state.vks);
                    let key =
                        SetupKey::new(state.hash_id.clone(), state.with_hints, state.emulator_only);
                    let program_name = state.program_name.clone();
                    pending.remove(&job_id);
                    Some((vks, key, program_name))
                } else {
                    None
                }
            } else {
                // Job already completed or unknown — nothing to do.
                return Ok(());
            }
        };

        if let Some((vks, key, program_name)) = outcome {
            self.finalize_setup(&job_id, vks, key, program_name, /* backfill */ true).await;
            info!("[Setup] All workers acknowledged setup for job_id {}", ack.job_id);
        }

        Ok(())
    }

    /// Whether a successful ack disagrees with the recorded setup of its program, in any mode:
    /// the VK does not depend on it.
    ///
    /// With no other worker in service the record is of workers since replaced (an upgrade):
    /// it is dropped instead, so that the program can be set up again.
    async fn differs_from_cluster(&self, ack: &SetupProgramAckDto) -> bool {
        let in_service = self.workers_pool.worker_states().await.iter().any(|(id, state)| {
            *id != ack.worker_id && matches!(state, WorkerState::Ready | WorkerState::Computing(_))
        });
        let differs = |key: &SetupKey, s: &ActiveSetup| {
            key.hash_id == ack.hash_id && (s.vk != ack.vk || s.hash_mode != ack.hash_mode)
        };
        let mut setups = self.active_setups.write().await;
        let mismatch = setups.iter().any(|(key, s)| differs(key, s));
        if in_service || !mismatch {
            return mismatch;
        }
        setups.retain(|key, s| !differs(key, s));
        warn!(
            "[Setup] The workers that set up hash_id {} are gone and worker {} has another VK: \
             set the program up again to prove it",
            ack.hash_id, ack.worker_id
        );
        false
    }

    /// Fires the terminal event for a completed `setup_pending` entry —
    /// success (with a single agreed VK) or failure (VKs disagreed or none
    /// arrived). Shared by `handle_stream_setup_program_ack` (normal path)
    /// and `prune_setup_pending_for_lost_worker` (worker disappeared mid-
    /// setup).
    ///
    /// `backfill` is `true` only on the clean ack path, where a successful
    /// finalize also reserves still-`Idle` workers for this program. A finalize
    /// forced by a worker disconnect passes `false` — cleanup must not fan out a
    /// fresh broadcast while the fleet is shedding workers.
    async fn finalize_setup(
        &self,
        job_id: &JobId,
        vks: Vec<(WorkerId, Vec<u8>, String)>,
        key: SetupKey,
        program_name: String,
        backfill: bool,
    ) {
        let event = match validate_setup_vks(job_id.as_str(), vks) {
            Ok((vk, hash_mode)) => {
                self.active_setups.write().await.insert(
                    key.clone(),
                    ActiveSetup {
                        program_name: program_name.clone(),
                        vk: vk.clone(),
                        hash_mode: hash_mode.clone(),
                    },
                );
                // Catch workers that registered Idle during this setup's window.
                if backfill {
                    self.backfill_setup_to_idle(&key, &program_name).await;
                }
                CoordinatorJobEvent::Completed(CoordinatorJobResult::Setup { vk, hash_mode })
            }
            Err(e) => {
                error!("[Setup] VK mismatch for job_id {}: {}", job_id, e);
                CoordinatorJobEvent::Failed(e)
            }
        };
        self.fire_job_event(job_id, event).await;
    }

    /// Removes `worker_id` from any in-flight `setup_pending` entries; for
    /// each entry whose pending set becomes empty as a result, finalizes
    /// the setup with whatever VKs have arrived so far. Called when a
    /// worker is conclusively lost (gRPC stream dead and either evicted by
    /// `unregister_worker` or transitioned `Disconnected` after the
    /// reconnect grace period). Without this prune, the setup would hang
    /// until process restart: the worker's eventual `SetupProgramAck` for
    /// this `job_id` is permanently lost (a fresh stream gets a new
    /// `job_id` from `read_all_setup_dtos`), and there is no setup-phase
    /// timeout in the monitor sweep.
    async fn prune_setup_pending_for_lost_worker(&self, worker_id: &WorkerId) {
        let completions = {
            let mut pending = self.setup_pending.write().await;
            let mut completions = Vec::new();
            pending.retain(|job_id, state| {
                if !state.pending.remove(worker_id) {
                    return true;
                }
                if state.pending.is_empty() {
                    let vks = std::mem::take(&mut state.vks);
                    let key =
                        SetupKey::new(state.hash_id.clone(), state.with_hints, state.emulator_only);
                    completions.push((job_id.clone(), vks, key, state.program_name.clone()));
                    false
                } else {
                    true
                }
            });
            completions
        };

        for (job_id, vks, key, program_name) in completions {
            info!(
                "[Setup] Worker {} lost; finalizing in-flight setup {} with collected acks",
                worker_id, job_id
            );
            // Worker lost: cleanup only, no back-fill (see `finalize_setup`).
            self.finalize_setup(&job_id, vks, key, program_name, /* backfill */ false).await;
        }
    }

    async fn finalize_recurser_setup(
        &self,
        job_id: &JobId,
        vks: Vec<(WorkerId, Vec<u8>, String)>,
        recurser_id: String,
    ) {
        let event = match validate_setup_vks(job_id.as_str(), vks) {
            Ok((vk, hash_mode)) => {
                self.active_recurser_setups.write().await.insert(recurser_id);
                CoordinatorJobEvent::Completed(
                    crate::job_events::CoordinatorJobResult::SetupAggregationProgram {
                        vk,
                        hash_mode,
                    },
                )
            }
            Err(e) => {
                error!("[Recurser] VK mismatch for job_id {}: {}", job_id, e);
                CoordinatorJobEvent::Failed(e)
            }
        };
        self.fire_job_event(job_id, event).await;
    }

    async fn prune_recurser_setup_pending_for_lost_worker(&self, worker_id: &WorkerId) {
        let completions = {
            let mut pending = self.recurser_setup_pending.write().await;
            let mut completions = Vec::new();
            pending.retain(|job_id, state| {
                if !state.pending.remove(worker_id) {
                    return true;
                }
                if state.pending.is_empty() {
                    let vks = std::mem::take(&mut state.vks);
                    completions.push((job_id.clone(), vks, state.recurser_id.clone()));
                    false
                } else {
                    true
                }
            });
            completions
        };

        for (job_id, vks, recurser_id) in completions {
            info!(
                "[Recurser] Worker {} lost; finalizing in-flight recurser setup {} with collected acks",
                worker_id, job_id
            );
            self.finalize_recurser_setup(&job_id, vks, recurser_id).await;
        }
    }

    /// Recurser-setup ack counterpart of [`Self::handle_stream_setup_program_ack`].
    pub(crate) async fn handle_stream_setup_aggregation_program_ack(
        &self,
        ack: SetupAggregationProgramAckDto,
    ) -> CoordinatorResult<()> {
        let job_id = JobId::from(ack.job_id.clone());

        if ack.success {
            info!(
                "[Recurser] Worker {} completed recurser setup for job_id {} recurser_id {}",
                ack.worker_id, ack.job_id, ack.recurser_id
            );
        } else {
            error!(
                "[Recurser] Worker {} failed recurser setup for job_id {} recurser_id {}: {}",
                ack.worker_id,
                ack.job_id,
                ack.recurser_id,
                ack.error_message.as_deref().unwrap_or("unknown error")
            );
        }

        // Same rules as setup-program ack: recovery owns the flip back to Ready
        // when one is pending, and a failed ack never promotes to Ready.
        let worker_id = ack.worker_id.clone();
        if self.workers_pool.worker_state(&worker_id).await == Some(WorkerState::SettingUp) {
            if ack.success
                && !self.pending_recovery.read().await.contains_key(&worker_id)
                && !self.owes_setup(&worker_id).await
            {
                let _ =
                    self.workers_pool.mark_worker_with_state(&worker_id, WorkerState::Ready).await;
            } else if !ack.success {
                self.workers_pool.release_settingup_to_idle(std::slice::from_ref(&worker_id)).await;
                warn!(
                    "[Recurser] Worker {} failed recurser setup, parked Idle and withheld from job dispatch",
                    ack.worker_id
                );
            }
        }

        let outcome = {
            let mut pending = self.recurser_setup_pending.write().await;
            if let Some(state) = pending.get_mut(&job_id) {
                state.pending.remove(&ack.worker_id);
                if ack.success {
                    state.vks.push((ack.worker_id.clone(), ack.vk, ack.hash_mode));
                }
                if state.pending.is_empty() {
                    let vks = std::mem::take(&mut state.vks);
                    let recurser_id = state.recurser_id.clone();
                    pending.remove(&job_id);
                    Some((vks, recurser_id))
                } else {
                    None
                }
            } else {
                // Unknown / already-completed job — drop silently.
                return Ok(());
            }
        };

        if let Some((vks, recurser_id)) = outcome {
            self.finalize_recurser_setup(&job_id, vks, recurser_id.clone()).await;
            info!(
                "[Recurser] All workers acknowledged recurser setup for job_id {} (recurser_id {})",
                ack.job_id, recurser_id
            );
        }

        Ok(())
    }

    /// Recurser-prove ack counterpart of [`crate::coordinator::wrap::handle_wrap_completion`].
    pub(crate) async fn handle_stream_run_aggregate_proofs_ack(
        &self,
        ack: RunAggregateProofsAckDto,
    ) -> CoordinatorResult<()> {
        let job_id = JobId::from(ack.job_id.clone());
        let worker_id = ack.worker_id.clone();

        let job_entry = {
            let jobs_map = self.jobs.read().await;
            jobs_map.get(&job_id).cloned()
        };
        let Some(job_entry) = job_entry else {
            warn!(
                "[Recurser] Received RunAggregateProofsAck for unknown job {} from worker {}",
                ack.job_id, worker_id
            );
            // Park Ready so the worker doesn't stay Computing forever.
            let _ = self.workers_pool.mark_worker_with_state(&worker_id, WorkerState::Ready).await;
            return Ok(());
        };

        // Check the job and change its state under one write lock: a cancel landing between a
        // separate check and the change would otherwise be followed by a terminal event of ours,
        // and turned into a failure by a failed ack (Failed is reachable from any state).
        let outcome = {
            let mut job = job_entry.write().await;
            if job.state().is_resolved() {
                None
            } else if !ack.success {
                job.change_state(JobState::Failed);
                Some(Err(ack.error_message.unwrap_or_else(|| "(no detail)".to_string())))
            } else {
                // The ack carries `Proof::to_bincode` (see the worker's handle_run_aggregate_proofs).
                // A proof that does not decode, or cannot be saved, fails the job like a failed ack:
                // a completed job must own its proof, as on every other completion path.
                match Proof::from_bincode(&ack.proof).and_then(|p| p.ensure_saveable().map(|()| p))
                {
                    Ok(proof) => {
                        job.change_state(JobState::Completed);
                        job.proof = Some(proof);
                        Some(Ok(Self::format_job_metadata(job.metadata.as_ref())))
                    }
                    Err(e) => {
                        job.change_state(JobState::Failed);
                        Some(Err(format!("its aggregate proof is malformed: {e}")))
                    }
                }
            }
        };

        let _ = self.workers_pool.mark_worker_with_state(&worker_id, WorkerState::Ready).await;

        match outcome {
            // Late ack for an already-resolved job (mirrors execute-task path).
            None => info!(
                "[Recurser] Ignoring late RunAggregateProofsAck from worker {} for resolved job {}",
                worker_id, ack.job_id
            ),
            Some(Err(reason)) => {
                self.fire_job_event(
                    &job_id,
                    CoordinatorJobEvent::Failed(format!(
                        "Recurser prove failed on worker {worker_id}: {reason}"
                    )),
                )
                .await;
            }
            Some(Ok(metadata_str)) => {
                self.fire_job_event(
                    &job_id,
                    CoordinatorJobEvent::Completed(
                        crate::job_events::CoordinatorJobResult::AggregateProofs {
                            proof_bytes: ack.proof,
                        },
                    ),
                )
                .await;
                info!(
                    "[Recurser] Job {} completed successfully on worker {}{}",
                    job_id, worker_id, metadata_str
                );
            }
        }
        Ok(())
    }

    pub(crate) async fn handle_stream_recovery_complete(
        &self,
        worker_id: &WorkerId,
    ) -> CoordinatorResult<()> {
        let parked_at = self.pending_recovery.write().await.remove(worker_id);
        let was_pending = parked_at.is_some();
        if let Some(parked_at) = parked_at {
            let seconds = (Utc::now() - parked_at).num_milliseconds().max(0) as f64 / 1000.0;
            crate::metrics::record_worker_recovered(worker_id, seconds);
        }
        let state = self.workers_pool.worker_state(worker_id).await;
        let parked = state == Some(WorkerState::SettingUp);

        let should_flip = parked && (was_pending || !self.is_setup_in_flight(worker_id).await);

        if should_flip {
            let _ = self.workers_pool.mark_worker_with_state(worker_id, WorkerState::Ready).await;
            if was_pending {
                debug!("[Recovery] Worker {} finished recovery, now Ready", worker_id);
            } else {
                info!(
                    "[Recovery] Worker {} RecoveryComplete with no pending-recovery record but parked SettingUp; flipping Ready (cross-stream race)",
                    worker_id
                );
            }
        } else if was_pending {
            warn!(
                "[Recovery] Worker {} consumed pending-recovery entry but state was {:?} (not SettingUp); leaving worker state unchanged (likely re-dispatched)",
                worker_id, state
            );
        } else {
            debug!(
                "[Recovery] Worker {} sent RecoveryComplete with no pending-recovery record (state={:?}); ignoring",
                worker_id, state
            );
        }
        Ok(())
    }

    async fn is_setup_in_flight(&self, worker_id: &WorkerId) -> bool {
        let pending = self.setup_pending.read().await;
        pending.values().any(|s| s.pending.contains(worker_id))
    }

    /// Sends cancellation messages to all workers assigned to a job.
    /// Best-effort: logs warnings on failure but continues.
    pub(crate) async fn cancel_job_workers(
        &self,
        worker_ids: &[WorkerId],
        job_id: &JobId,
        reason: &str,
    ) {
        for worker_id in worker_ids {
            let msg = CoordinatorMessageDto::JobCancelled(zisk_cluster_common::JobCancelledDto {
                job_id: job_id.clone(),
                reason: reason.to_string(),
            });
            if let Err(e) = self.workers_pool.send_message(worker_id, msg).await {
                warn!("Failed to send cancellation to worker {}: {}", worker_id, e);
            }
        }
    }

    /// Handles new worker registration. Returns `(accepted, message, setup, generation)`: the
    /// connection generation of an accepted registration, which its stream keeps to tell itself
    /// from a later connection of the same worker.
    pub async fn handle_stream_registration(
        &self,
        req: WorkerRegisterRequestDto,
        msg_sender: Box<dyn MessageSender + Send + Sync>,
    ) -> (bool, String, Option<SetupProgramDto>, Option<u64>) {
        self.registrations.fetch_add(1, Ordering::Relaxed);

        let registering = self.registration.lock().await;
        // The limit counts the other live workers: a worker with no job comes back with
        // `Register`, and its own disconnected entry, or another's, holds no connection. Checked
        // before the arity and SNARK checks, so a refused worker does not set the cluster's key.
        let max_connections = self.config.coordinator.max_total_workers as usize;
        if self.workers_pool.live_workers_other_than(&req.worker_id).await >= max_connections {
            return (
                false,
                format!("Maximum concurrent connections reached: ({})", max_connections),
                None,
                None,
            );
        }

        if let Err(e) = self.observe_agg_arity(&req.worker_id, req.aggregation_arity).await {
            return (false, e.to_string(), None, None);
        }
        if let Err(e) = self.observe_snark_protocol(&req.worker_id, req.snark_protocol).await {
            return (false, e.to_string(), None, None);
        }

        // Read all known setups before registering so the initial state is set atomically —
        // no window where the worker is Idle without having a guest program.
        let mut setups = self.read_all_setup_dtos().await;
        let first_setup = if setups.is_empty() { None } else { Some(setups.remove(0)) };
        let initial_state =
            if first_setup.is_some() { WorkerState::SettingUp } else { WorkerState::Idle };

        let worker_id = req.worker_id.clone();

        // A fresh `Register` (as opposed to `Reconnect`) means the worker
        // process has lost its in-flight state. Any leftover
        // `pending_recovery` entry from its previous incarnation is now
        // unanswerable — the new worker won't send
        // `WorkerRecoveryComplete` for a recovery it doesn't know about.
        // Leaving the entry would block dispatch (via the `setup_ack`
        // pending-recovery guard) until the stuck-recovery sweep evicts.
        let cleared = self.pending_recovery.write().await.remove(&worker_id).is_some();
        if cleared {
            info!(
                "[Recovery] Cleared stale pending_recovery entry for worker {} on fresh register",
                worker_id
            );
        }

        let registered = self
            .workers_pool
            .register_worker(req.worker_id, req.compute_capacity, msg_sender, initial_state)
            .await;
        drop(registering);

        match registered {
            Ok(generation) => {
                if let Some(exit) = req.previous_exit {
                    self.record_worker_exit(&worker_id, exit);
                }
                self.replay_setups(&worker_id, first_setup.as_ref(), setups).await;
                // Rehydrate recurser setups so this worker can serve recurser-prove jobs.
                for agg in self.read_all_recurser_setup_dtos().await {
                    let recurser_id = agg.recurser_id.clone();
                    let msg = CoordinatorMessageDto::SetupAggregationProgram(agg);
                    if let Err(e) = self.workers_pool.send_message(&worker_id, msg).await {
                        warn!(
                            "[Recurser] Failed to resend recurser setup '{}' to {}: {}",
                            recurser_id, worker_id, e
                        );
                    }
                }
                (true, "Registration successful".to_string(), first_setup, Some(generation))
            }
            Err(e) => (false, format!("Registration failed: {e}"), None, None),
        }
    }

    /// Sends a worker that just connected the known setups: `first` goes with the response to
    /// its connection, the `rest` as messages.
    async fn replay_setups(
        &self,
        worker_id: &WorkerId,
        first: Option<&SetupProgramDto>,
        rest: Vec<SetupProgramDto>,
    ) {
        // What it was sent on its previous connection will not be acked on this one.
        self.setups_sent.write().await.retain(|(owing, _), _| owing != worker_id);
        if let Some(setup) = first {
            self.note_setup_sent(worker_id, &setup.job_id).await;
        }
        for setup in rest {
            self.note_setup_sent(worker_id, &setup.job_id).await;
            let msg = CoordinatorMessageDto::SetupProgram(setup);
            if let Err(e) = self.workers_pool.send_message(worker_id, msg).await {
                warn!("[Setup] Failed to send additional setup to {}: {}", worker_id, e);
            }
        }
    }

    /// Handles worker reconnection with state reconciliation.
    ///
    /// When a worker reconnects (process survived a disconnect), it may hold stale
    /// `current_job` state. The coordinator reconciles by checking the claimed job
    /// against its own state and returning a directive:
    ///
    /// | Worker claims job X | Coordinator state          | Directive                |
    /// |---------------------|----------------------------|--------------------------|
    /// | None                | —                          | None (idle)              |
    /// | Some(X)             | Job X unknown              | CancelStaleJob           |
    /// | Some(X)             | Job X terminal             | CancelStaleJob           |
    /// | Some(X)             | Job X active, not assigned | CancelStaleJob           |
    /// | Some(X)             | Job X active, assigned     | ResumeComputing          |
    ///
    /// Also returns the connection generation of an accepted reconnection, as
    /// [`Self::handle_stream_registration`] does.
    pub async fn handle_stream_reconnection(
        &self,
        req: WorkerReconnectRequestDto,
        msg_sender: Box<dyn MessageSender + Send + Sync>,
    ) -> (bool, String, Option<ReconnectionDirectiveDto>, Option<SetupProgramDto>, Option<u64>)
    {
        self.reconnections.fetch_add(1, Ordering::Relaxed);

        let registering = self.registration.lock().await;
        // Check max connections over the other live workers, as for a registration — but allow
        // a worker that already exists, to resume its job. Checked before the arity and SNARK
        // checks, so a refused worker does not set the cluster's key.
        let max_connections = self.config.coordinator.max_total_workers as usize;
        if self.workers_pool.live_workers_other_than(&req.worker_id).await >= max_connections
            && self.workers_pool.worker_state(&req.worker_id).await.is_none()
        {
            return (
                false,
                format!("Maximum concurrent connections reached: ({})", max_connections),
                None,
                None,
                None,
            );
        }

        if let Err(e) = self.observe_agg_arity(&req.worker_id, req.aggregation_arity).await {
            return (false, e.to_string(), None, None, None);
        }
        if let Err(e) = self.observe_snark_protocol(&req.worker_id, req.snark_protocol).await {
            return (false, e.to_string(), None, None, None);
        }

        let worker_id = req.worker_id.clone();
        let last_known_job_id = req.last_known_job_id.clone();

        // Compute the directive first so we know whether to preserve the worker's
        // Computing state. Doing this before register_worker avoids a window where
        // the worker briefly appears Idle and becomes eligible for new job dispatch.
        let (directive, keep_phase) = match self
            .compute_reconnection_directive(&worker_id, last_known_job_id.clone())
            .await
        {
            Some((d, phase)) => (Some(d), phase),
            None => (None, None),
        };

        // Non-KeepComputing reconnects won't produce a matching WRC, so any
        // leftover pending_recovery entry is stale and would wedge the worker
        // SettingUp via the SetupProgramAck guard.
        if !matches!(directive, Some(ReconnectionDirectiveDto::KeepComputing))
            && self.pending_recovery.write().await.remove(&worker_id).is_some()
        {
            info!("[Recovery] Cleared stale pending_recovery for {}", worker_id);
        }

        let mut setups = self.read_all_setup_dtos().await;
        let first_setup = if setups.is_empty() { None } else { Some(setups.remove(0)) };
        let default_state =
            if first_setup.is_some() { WorkerState::SettingUp } else { WorkerState::Idle };

        // `do_disconnect` overwrote the stored state, so it is rebuilt from the job.
        let initial_state = match (keep_phase, last_known_job_id.as_ref()) {
            (Some(phase), Some(job_id)) => WorkerState::Computing((job_id.clone(), phase)),
            _ => default_state,
        };

        let generation = match self
            .workers_pool
            .register_worker(req.worker_id, req.compute_capacity, msg_sender, initial_state)
            .await
        {
            Ok(generation) => generation,
            Err(e) => return (false, format!("Reconnection failed: {e}"), None, None, None),
        };
        drop(registering);

        if let Some(ref d) = directive {
            match d {
                ReconnectionDirectiveDto::CancelStaleJob => {
                    info!("Reconnection of {worker_id}: directing cancellation of stale job");
                }
                ReconnectionDirectiveDto::KeepComputing => {
                    info!("Reconnection of {worker_id}: job still active, keep computing");
                    // If this worker is the aggregator and has an in-flight task, re-send it.
                    // The previous channel may have dropped while the AggParams was in the TCP
                    // send buffer, so the worker never received it.
                    if let Some(job_id) = last_known_job_id.as_ref() {
                        if let Err(e) =
                            self.replay_inflight_agg_task_if_recurser(&worker_id, job_id).await
                        {
                            warn!(
                                "Failed to replay in-flight agg task for {worker_id} on reconnect: {e}"
                            );
                        }
                    }
                }
                ReconnectionDirectiveDto::Idle => {}
            }
        }

        self.replay_setups(&worker_id, first_setup.as_ref(), setups).await;
        // Rehydrate recurser setups (symmetric with the registration path).
        for agg in self.read_all_recurser_setup_dtos().await {
            let recurser_id = agg.recurser_id.clone();
            let msg = CoordinatorMessageDto::SetupAggregationProgram(agg);
            if let Err(e) = self.workers_pool.send_message(&worker_id, msg).await {
                warn!(
                    "[Recurser] Failed to resend recurser setup '{}' on reconnect to {}: {}",
                    recurser_id, worker_id, e
                );
            }
        }

        (true, "Reconnection successful".to_string(), directive, first_setup, Some(generation))
    }

    /// Computes the reconciliation directive for a reconnecting worker based on
    /// its claimed `last_known_job_id` vs the coordinator's current job state.
    async fn compute_reconnection_directive(
        &self,
        worker_id: &WorkerId,
        last_known_job_id: Option<JobId>,
    ) -> Option<(ReconnectionDirectiveDto, Option<JobPhase>)> {
        let claimed_job_id = last_known_job_id?;

        let job_entry = {
            let jobs_map = self.jobs.read().await;
            match jobs_map.get(&claimed_job_id) {
                None => {
                    // Coordinator has no record (restarted or job expired)
                    return Some((ReconnectionDirectiveDto::CancelStaleJob, None));
                }
                Some(entry) => entry.clone(),
            }
        };

        let job = job_entry.read().await;

        if job.state.is_resolved() {
            return Some((ReconnectionDirectiveDto::CancelStaleJob, None));
        }

        if !job.workers.contains(worker_id) {
            return Some((ReconnectionDirectiveDto::CancelStaleJob, None));
        }

        // Still assigned: keep computing in the phase it was in. A donor already
        // released (leaf in, nothing held) is done with the job.
        let submitted =
            job.results.get(&JobPhase::Prove).is_some_and(|r| r.contains_key(worker_id));
        let phase = match &job.state {
            JobState::Running(JobPhase::Recurse) if !submitted => JobPhase::Prove,
            JobState::Running(phase) => phase.clone(),
            _ => JobPhase::Contributions,
        };
        if submitted && !job.agg.as_ref().is_some_and(|a| a.holds_work(worker_id)) {
            return Some((ReconnectionDirectiveDto::CancelStaleJob, None));
        }
        Some((ReconnectionDirectiveDto::KeepComputing, Some(phase)))
    }

    /// If the worker was Computing, fail its job via `fail_job` so every
    /// assigned worker (including this one) is parked in `pending_recovery`
    /// and awaits `WorkerRecoveryComplete` before the dispatcher can re-task
    /// them.
    async fn fail_job_if_computing(
        &self,
        worker_id: &WorkerId,
        worker_state: Option<WorkerState>,
        reason: &str,
    ) -> CoordinatorResult<()> {
        if let Some(WorkerState::Computing((job_id, phase))) = worker_state {
            error!(
                "Worker {} {} while computing for job {} in phase {:?}",
                worker_id, reason, job_id, phase
            );
            self.fail_job(&job_id, format!("Worker {} {}", worker_id, reason)).await?;
        }
        Ok(())
    }

    /// Removes a worker entirely from the pool and clears any
    /// `pending_recovery` entry. The worker's stream is dropped; a still-alive
    /// worker process sees a broken stream and can re-enter the pool via
    /// fresh registration (the previous entry is gone, including any
    /// `pending_recovery` bookkeeping). Used both for explicit unregister
    /// requests and for evicting workers that the stuck-recovery sweep gave
    /// up on; unlike `disconnect_worker`, no state is preserved for an
    /// in-flight reconnect.
    pub async fn unregister_worker(&self, worker_id: &WorkerId) -> CoordinatorResult<()> {
        let worker_state = self.workers_pool.worker_state(worker_id).await;
        self.fail_job_if_computing(worker_id, worker_state, "unregistered").await?;
        self.pending_recovery.write().await.remove(worker_id);
        // Drain any in-flight setups; on permanent eviction the worker
        // will never ACK this job_id (a re-registered process gets a
        // fresh setup id from active_setups).
        self.prune_setup_pending_for_lost_worker(worker_id).await;
        self.prune_recurser_setup_pending_for_lost_worker(worker_id).await;
        self.workers_pool.unregister_worker(worker_id).await
    }

    /// Transient disconnect — preserves `pending_recovery` so a reconnect
    /// re-parks the worker `SettingUp` until recovery completes.
    pub async fn disconnect_worker(&self, worker_id: &WorkerId) -> CoordinatorResult<()> {
        // Held from the first look at the worker until the setups are pruned: a reconnection in
        // between would be pruned with them.
        let _registering = self.registration.lock().await;
        let worker_state = self.workers_pool.worker_state(worker_id).await;
        self.fail_job_if_computing(worker_id, worker_state, "disconnected").await?;
        let disconnected = self.workers_pool.disconnect_worker(worker_id).await?;
        if disconnected {
            // Even on a "transient" disconnect the worker's gRPC stream is
            // dead; any SetupProgramAck for this job_id is lost (the
            // worker, on reconnect, gets a fresh job_id from
            // active_setups). Without this prune the in-flight setup
            // hangs forever — there is no setup-phase monitor timeout.
            self.prune_setup_pending_for_lost_worker(worker_id).await;
            self.prune_recurser_setup_pending_for_lost_worker(worker_id).await;
        }
        Ok(())
    }

    /// Disconnects the workers that stopped heartbeating, closing their streams
    /// (see [`crate::workers_pool::WorkersPool::disconnect_stale_workers`]),
    /// and drops the setups they owe. Returns the workers disconnected.
    ///
    /// Holds `registration` until the setups are pruned, so a worker that
    /// connects again meanwhile is registered after the prune rather than pruned
    /// from a setup it was never sent.
    pub(crate) async fn disconnect_stale_workers(
        &self,
        threshold: chrono::Duration,
    ) -> Vec<WorkerId> {
        let _registering = self.registration.lock().await;
        let disconnected = self.workers_pool.disconnect_stale_workers(threshold).await;
        for worker_id in &disconnected {
            self.prune_setup_pending_for_lost_worker(worker_id).await;
            self.prune_recurser_setup_pending_for_lost_worker(worker_id).await;
        }
        disconnected
    }

    /// Generation-aware disconnect for [`ConnectionDropGuard`].
    ///
    /// Checks if the worker's current connection generation matches the expected
    /// generation. If it does, checks if the worker was computing and fails the
    /// associated job, then disconnects the worker. If the generation doesn't match,
    /// this is a stale guard and the call is a no-op.
    pub(crate) async fn disconnect_worker_if_generation(
        &self,
        worker_id: &WorkerId,
        expected_generation: u64,
    ) -> CoordinatorResult<()> {
        // Held from the generation check until the setups are pruned: a worker that reconnects
        // meanwhile, to resume its job, registers once this is done, so its job is not failed,
        // nor its setups pruned, on the old connection's account.
        let _registering = self.registration.lock().await;

        // Read the worker state + generation atomically under one lock
        let (generation_matches, worker_state) = {
            match self.workers_pool.worker_state_and_generation(worker_id).await {
                Some((state, gen)) if gen == expected_generation => (true, Some(state)),
                _ => (false, None),
            }
        };

        if !generation_matches {
            return Ok(());
        }

        // If the worker was computing, fail the associated job
        if let Err(e) =
            self.fail_job_if_computing(worker_id, worker_state, "connection dropped").await
        {
            warn!("Failed to fail job on worker {} disconnect: {}", worker_id, e);
        }

        // Disconnect with generation check (re-validates under write lock).
        // Only prune in-flight setups if the disconnect actually landed —
        // otherwise the worker reconnected between the check above and
        // this call, and we'd be pruning a still-live worker.
        let disconnected = self
            .workers_pool
            .disconnect_worker_if_generation(worker_id, expected_generation)
            .await?;
        if disconnected {
            self.prune_setup_pending_for_lost_worker(worker_id).await;
            self.prune_recurser_setup_pending_for_lost_worker(worker_id).await;
        }
        Ok(())
    }

    /// Handles heartbeat acknowledgments from workers to maintain liveness tracking.
    ///
    /// Updates the last known heartbeat timestamp for the worker.
    ///
    /// # Parameters
    ///
    /// * `message` - Heartbeat acknowledgment message containing worker ID
    pub(crate) async fn handle_stream_heartbeat_ack(
        &self,
        message: HeartbeatAckDto,
    ) -> CoordinatorResult<()> {
        if let Some(telemetry) = message.telemetry {
            self.store_worker_telemetry(&message.worker_id, telemetry).await;
        }
        self.workers_pool.update_last_heartbeat(&message.worker_id).await
    }

    /// Handles error reports from workers and marks associated jobs as failed.
    ///
    /// # Parameters
    ///
    /// * `message` - Worker error message containing job ID, worker ID, and error details
    pub async fn handle_stream_error(&self, message: WorkerErrorDto) -> CoordinatorResult<()> {
        self.workers_pool.update_last_heartbeat(&message.worker_id).await?;

        error!("Worker {} error: {}", message.worker_id, message.error_message);

        // Only a worker assigned to the job may fail it.
        let assigned = {
            let jobs_map = self.jobs.read().await;
            match jobs_map.get(&message.job_id) {
                Some(job_arc) => job_arc.read().await.workers.contains(&message.worker_id),
                None => false,
            }
        };
        if !assigned {
            warn!(
                "Worker {} reported error for job {} it is not assigned to; ignoring",
                message.worker_id, message.job_id
            );
            return Err(CoordinatorError::InvalidRequest(format!(
                "Worker {} not assigned to job {}",
                message.worker_id, message.job_id
            )));
        }

        self.fail_job(&message.job_id, message.error_message).await.map_err(|e| {
            error!("Failed to mark job {} as failed after worker error: {}", message.job_id, e);
            e
        })?;

        Ok(())
    }

    pub(crate) async fn handle_stream_job_cancelled_ack(
        &self,
        worker_id: &WorkerId,
        job_id: &JobId,
    ) -> CoordinatorResult<()> {
        self.workers_pool.update_last_heartbeat(worker_id).await?;
        debug!("Worker {} acknowledged cancellation of job {}", worker_id, job_id);
        Ok(())
    }

    /// Handles task execution responses from workers and orchestrates job progression.
    ///
    /// # Parameters
    ///
    /// * `message` - Task execution response containing results or failure details
    pub(crate) async fn handle_stream_execute_task_response(
        &self,
        message: ExecuteTaskResponseDto,
    ) -> CoordinatorResult<()> {
        // Validate and update heartbeat. Hands back the job it resolved to
        // prove existence and assignment, so the checks below reuse that handle
        // instead of looking the job up again.
        let job_entry = self.validate_and_update_heartbeat(&message).await?;

        // Late arrival for a resolved job (e.g. `spawn_blocking` finished
        // after `JobCancelled`). The worker is — or shortly will be — parked
        // `SettingUp` and tracked in `pending_recovery` by `fail_job` /
        // `cancel_job`; `WorkerRecoveryComplete` owns the flip back to
        // `Ready`. This branch is non-state-mutating: log, optionally
        // register recovery intent for a self-reporting worker, and
        // defensive-guard against stomping a `Computing(other_live_job, _)`
        // state (which should be unreachable under the parking discipline
        // but is cheap insurance).
        {
            let job = job_entry.read().await;
            if job.state().is_resolved() {
                drop(job);
                drop(job_entry);

                let current = self.workers_pool.worker_state(&message.worker_id).await;

                if let Some(WorkerState::Computing((ref other_job_id, _))) = current {
                    if other_job_id != &message.job_id {
                        // Should be unreachable: the worker shouldn't have
                        // been re-tasked while owing a `WorkerRecoveryComplete`.
                        // If it ever happens, refuse to stomp the live state.
                        warn!(
                            "Late ExecuteTaskResponse for resolved job {} from worker {} \
                             dropped: worker is Computing on live job {} — refusing to stomp",
                            message.job_id, message.worker_id, other_job_id
                        );
                        return Ok(());
                    }
                }

                if message.worker_in_recovery {
                    // Self-reporting recovery — make sure the eventual
                    // `WorkerRecoveryComplete` is honored even if the
                    // failure was detected via this response (and not via
                    // `WorkerError`). Idempotent: `or_insert` preserves the
                    // original park timestamp set by `fail_job`.
                    self.pending_recovery
                        .write()
                        .await
                        .entry(message.worker_id.clone())
                        .or_insert_with(Utc::now);
                }

                debug!(
                    "Late ExecuteTaskResponse from worker {} for resolved job {} \
                     (worker_in_recovery={}, state={:?}); awaiting WorkerRecoveryComplete",
                    message.worker_id, message.job_id, message.worker_in_recovery, current
                );
                return Ok(());
            }
        }

        // Handle task failure if needed
        if !message.success {
            return self.handle_task_failure(message).await;
        }

        let result_data = Self::require_result_data(&message)?;

        // No payload/phase binding here: this function holds no job lock at
        // dispatch, so a phase read could go stale before the handler mutates.
        // Each handler calls `validate_response_phase` under the write lock it
        // acts with.
        match result_data {
            ExecuteTaskResponseResultDataDto::Execution(_) => {
                self.handle_execution_completion(message).await
            }
            ExecuteTaskResponseResultDataDto::Challenges(_) => {
                self.handle_contributions_completion(message).await
            }
            ExecuteTaskResponseResultDataDto::Proofs(_) => {
                self.handle_proofs_completion(message).await
            }
            ExecuteTaskResponseResultDataDto::FinalProof(_)
            | ExecuteTaskResponseResultDataDto::PartialAggProofs(_) => {
                self.handle_recurser_completion(message).await
            }
            ExecuteTaskResponseResultDataDto::WrapResult(_) => {
                self.handle_wrap_completion(message).await
            }
        }
    }

    /// Validates incoming task response and updates worker heartbeat.
    ///
    /// Returns the job the response is for, so callers can go straight to it
    /// rather than repeating the lookup this already did.
    ///
    /// # Parameters
    ///
    /// * `message` - The task response message from a worker
    async fn validate_and_update_heartbeat(
        &self,
        message: &ExecuteTaskResponseDto,
    ) -> CoordinatorResult<Arc<RwLock<Job>>> {
        self.workers_pool.update_last_heartbeat(&message.worker_id).await?;

        // Job must exist AND the worker must be assigned to it. Prevents a
        // worker from injecting / failing a job it is not part of.
        let job_arc = {
            let jobs_map = self.jobs.read().await;
            jobs_map.get(&message.job_id).cloned()
        };
        let Some(job_arc) = job_arc else {
            warn!(
                "Received ExecuteTaskResponse for unknown job {} from worker {}",
                message.job_id, message.worker_id
            );
            return Err(CoordinatorError::NotFoundOrInaccessible);
        };
        if !job_arc.read().await.workers.contains(&message.worker_id) {
            warn!(
                "Worker {} sent ExecuteTaskResponse for job {} it is not assigned to; refusing",
                message.worker_id, message.job_id
            );
            return Err(CoordinatorError::InvalidRequest(format!(
                "Worker {} not assigned to job {}",
                message.worker_id, message.job_id
            )));
        }
        Ok(job_arc)
    }

    /// Binds a task response to the phase of the job as observed under the
    /// caller's lock.
    ///
    /// Handlers call this immediately after taking their job write lock and
    /// checking `is_resolved`, so the phase they validate against is the phase
    /// they then mutate. Validating before dispatch instead would read the phase
    /// through a lock already released — responses from other workers run
    /// concurrently and can advance the job in between.
    pub(super) fn validate_response_phase(
        job: &Job,
        message: &ExecuteTaskResponseDto,
    ) -> CoordinatorResult<()> {
        Self::require_result_data(message).and_then(|result_data| {
            Self::validate_payload_phase(
                job.state(),
                job.execution_only,
                result_data,
                &message.job_id,
                &message.worker_id,
            )
        })
    }

    /// The `result_data` of a success response, or the error for its absence.
    fn require_result_data(
        message: &ExecuteTaskResponseDto,
    ) -> CoordinatorResult<&ExecuteTaskResponseResultDataDto> {
        message.result_data.as_ref().ok_or_else(|| {
            CoordinatorError::InvalidRequest(format!(
                "Worker {} reported success for job {} without result_data",
                message.worker_id, message.job_id
            ))
        })
    }

    /// Rejects a task response whose payload variant does not belong to the
    /// job's current phase.
    ///
    /// `validate_and_update_heartbeat` only proves the sender is assigned to the
    /// job; the response is then routed on the payload variant alone. Since
    /// workers are untrusted, that lets any assigned worker act out of turn —
    /// most damagingly by completing a job with a `FinalProof` while it is still
    /// gathering contributions.
    ///
    /// Two deliberate asymmetries in the mapping:
    ///
    /// * `Proofs` is accepted in `Recurse` as well as `Prove`.
    ///   the aggregation scheduler flips the job to `Recurse` as soon as the
    ///   *first* worker finishes Phase 2, so the remaining workers legitimately
    ///   report in while the job is already recursing.
    /// * Execution-only jobs run in `Running(Contributions)` — `JobPhase::Execution`
    ///   exists only as a `phase_timings` key and is never a job state — so the
    ///   two Phase-1 variants are told apart by `execution_only`, not by phase.
    pub(super) fn validate_payload_phase(
        state: &JobState,
        execution_only: bool,
        result_data: &ExecuteTaskResponseResultDataDto,
        job_id: &JobId,
        worker_id: &WorkerId,
    ) -> CoordinatorResult<()> {
        use ExecuteTaskResponseResultDataDto as Payload;

        let JobState::Running(phase) = state else {
            let msg = format!(
                "Worker {worker_id} sent a task response for job {job_id} in state {state}; \
                 expected a running job"
            );
            warn!("{msg}");
            return Err(CoordinatorError::InvalidRequest(msg));
        };

        let (variant, accepted, expected) = match result_data {
            Payload::Execution(_) => (
                "Execution",
                execution_only && *phase == JobPhase::Contributions,
                "Contributions on an execution-only job",
            ),
            Payload::Challenges(_) => (
                "Challenges",
                !execution_only && *phase == JobPhase::Contributions,
                "Contributions",
            ),
            Payload::Proofs(_) => {
                ("Proofs", matches!(phase, JobPhase::Prove | JobPhase::Recurse), "Prove or Recurse")
            }
            Payload::FinalProof(_) => ("FinalProof", *phase == JobPhase::Recurse, "Recurse"),
            Payload::PartialAggProofs(_) => {
                ("PartialAggProofs", *phase == JobPhase::Recurse, "Recurse")
            }
            Payload::WrapResult(_) => ("WrapResult", *phase == JobPhase::Recurse, "Recurse"),
        };

        if !accepted {
            let msg = format!(
                "Worker {worker_id} sent {variant} for job {job_id} in phase {phase:?} \
                 (execution_only={execution_only}); expected {expected}"
            );
            warn!("{msg}");
            return Err(CoordinatorError::InvalidRequest(msg));
        }

        Ok(())
    }

    /// Handles task execution failures by failing the job and generating appropriate errors.
    ///
    /// # Parameters
    ///
    /// * `message` - Task response containing failure details and context
    async fn handle_task_failure(&self, message: ExecuteTaskResponseDto) -> CoordinatorResult<()> {
        // Surface the worker's own error_message so it propagates verbatim
        // through JobState::Failed to the prove-client.
        let worker_err = message.error_message.as_deref().map(str::trim).filter(|s| !s.is_empty());
        let reason = match worker_err {
            Some(detail) => {
                format!("Task execution failed on worker {}: {}", message.worker_id, detail)
            }
            None => format!("Task execution failed on worker {} (no detail)", message.worker_id),
        };

        self.fail_job(&message.job_id, &reason).await?;

        // `fail_job` parked every worker of the job to wait for its `WorkerRecoveryComplete`. One
        // that failed without starting any work (`worker_in_recovery` false) is Ready again on its
        // side and sends none: release it now rather than at the stuck-recovery sweep.
        if !message.worker_in_recovery {
            self.handle_stream_recovery_complete(&message.worker_id).await?;
        }

        Err(CoordinatorError::WorkerError(format!(
            "Worker {} failed task for job {}: {}",
            message.worker_id,
            message.job_id,
            worker_err.unwrap_or("(no detail)")
        )))
    }
}

/// Validates that all workers produced the same VK and hash mode, and returns them.
/// Returns an error string if there are no VKs (all workers failed) or if either the
/// VK bytes or the reported hash mode disagree across workers.
fn validate_setup_vks(
    job_id: &str,
    vks: Vec<(WorkerId, Vec<u8>, String)>,
) -> Result<(Vec<u8>, String), String> {
    let mut iter = vks.into_iter();
    let (_, first_vk, first_hash_mode) = iter
        .next()
        .ok_or_else(|| format!("job {job_id}: all workers failed setup, no VK received"))?;
    for (worker_id, vk, hash_mode) in iter {
        if vk != first_vk {
            return Err(format!(
                "job {job_id}: worker {worker_id} returned a different VK than the first worker"
            ));
        }
        if hash_mode != first_hash_mode {
            return Err(format!(
                "job {job_id}: worker {worker_id} reported hash mode {hash_mode:?} \
                 but the first worker reported {first_hash_mode:?}"
            ));
        }
    }
    Ok((first_vk, first_hash_mode))
}
