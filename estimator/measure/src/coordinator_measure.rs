//! The part of `zisk-estimate-measure` that measures the one-worker jobs through a real
//! coordinator and worker. Both are started here and stopped before the tool sets up its own
//! prover: two provers do not fit on one GPU.
//!
//! A job's result carries its total duration only; the coordinator logs the three phases. They are
//! read from its line `Finished JobId(..) successfully .. Duration: Ts (As+Bs+Cs)`, and a job
//! whose line is not found is an error.

use anyhow::{Context, Result};
use clap::ValueEnum;
use std::fs::File;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::time::{Duration, Instant};
use zisk_coordinator_api::dto::{
    DomainInputChunk, DomainInputKind, DomainJobKind, DomainProofKind, DomainProveRequest,
    DomainSetupRequest, TerminalStatus,
};
use zisk_coordinator_client::CoordinatorClient;
use zisk_estimator::coeffs::ProofType;
use zisk_estimator::files::remove_shm_names;
use zisk_estimator::measurement::CoordinatorJob;

// Ports of the coordinator started here; not the defaults, which a real coordinator may hold.
const API_PORT: u16 = 17001;
const CLUSTER_PORT: u16 = 17052;
const METRICS_PORT: u16 = 17091;

/// The coordinator and the worker; dropping it stops both.
struct Services {
    coordinator: Child,
    worker: Child,
}

impl Drop for Services {
    fn drop(&mut self) {
        stop(&mut self.worker);
        stop(&mut self.coordinator);
        // what a worker that did not end cleanly leaves in shared memory
        let owned = format!("ZISK_{}_", self.worker.id());
        remove_shm_names(|name| name.strip_prefix("sem.").unwrap_or(name).starts_with(&owned));
    }
}

/// Asks `child` to end (SIGTERM, so that a worker stops its ASM services) and kills it if it has
/// not ended 20 s later.
fn stop(child: &mut Child) {
    let _ = Command::new("kill").arg("-TERM").arg(child.id().to_string()).status();
    let asked = Instant::now();
    while asked.elapsed() < Duration::from_secs(20) {
        if matches!(child.try_wait(), Ok(Some(_))) {
            return;
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    let _ = child.kill();
    let _ = child.wait();
}

/// A binary that sits next to this one.
fn sibling(name: &str) -> Result<PathBuf> {
    let dir = std::env::current_exe()?;
    let path = dir.parent().context("the tool's own path has no directory")?.join(name);
    anyhow::ensure!(
        path.is_file(),
        "{} not found: build it (cargo build --release -p zisk-coordinator-server -p zisk-worker)",
        path.display()
    );
    Ok(path)
}

/// Starts `program` with its output in `log`.
fn start(program: &Path, args: &[String], log: &Path) -> Result<Child> {
    let out = File::create(log).with_context(|| format!("creating {}", log.display()))?;
    Command::new(program)
        .args(args)
        .stdout(out.try_clone()?)
        .stderr(out)
        .spawn()
        .with_context(|| format!("starting {}", program.display()))
}

/// Waits until `log` holds `text`; fails if `services` end first or `timeout` passes.
fn wait_for(log: &Path, text: &str, services: &mut Services, timeout: Duration) -> Result<()> {
    let start = Instant::now();
    loop {
        if std::fs::read_to_string(log).unwrap_or_default().contains(text) {
            return Ok(());
        }
        for (name, child) in
            [("coordinator", &mut services.coordinator), ("worker", &mut services.worker)]
        {
            if let Some(status) = child.try_wait()? {
                anyhow::bail!("the {name} ended ({status}) before \"{text}\": see its log");
            }
        }
        anyhow::ensure!(
            start.elapsed() < timeout,
            "no \"{text}\" in {} after {timeout:?}",
            log.display()
        );
        std::thread::sleep(Duration::from_millis(500));
    }
}

/// The three phase durations of job `job_id`, seconds, from the coordinator's log.
fn logged_phases(log: &Path, job_id: &str) -> Result<[f64; 3]> {
    // the coordinator prints the first 8 characters of a job id
    let finished = format!("Finished JobId({}", &job_id[..8]);
    let start = Instant::now();
    loop {
        let text =
            std::fs::read_to_string(log).with_context(|| format!("reading {}", log.display()))?;
        if let Some(line) = text.lines().find(|l| l.contains(&finished)) {
            return parse_phases(line).with_context(|| {
                format!("the coordinator's line of job {job_id} has no phase durations: {line}")
            });
        }
        // the line is written as the job ends, just before or after its result reaches the client
        anyhow::ensure!(
            start.elapsed() < Duration::from_secs(10),
            "the coordinator's log ({}) has no \"Finished\" line for job {job_id}",
            log.display()
        );
        std::thread::sleep(Duration::from_millis(200));
    }
}

/// `.. Duration: 2.917s (0.670s+1.968s+0.279s) ..` -> the three numbers in the parentheses.
fn parse_phases(line: &str) -> Option<[f64; 3]> {
    let after = &line[line.find("Duration: ")?..];
    let inside = &after[after.find('(')? + 1..after.find(')')?];
    let mut phases = inside.split('+').map(|p| p.trim().trim_end_matches('s').parse::<f64>());
    let found = [phases.next()?.ok()?, phases.next()?.ok()?, phases.next()?.ok()?];
    phases.next().is_none().then_some(found)
}

/// Measures `jobs` (an input and its final proof each) as one-worker jobs through a coordinator
/// and a worker started for it, after `warmup` unrecorded jobs on the first one. The services'
/// logs go next to `out`. `stage` heads the lines that announce what is being done.
pub fn measure(
    elf: &Path,
    proving_key: &Path,
    gpu: bool,
    jobs: &[(PathBuf, ProofType)],
    warmup: usize,
    out: &Path,
    stage: &str,
) -> Result<Vec<CoordinatorJob>> {
    let log = |name: &str| PathBuf::from(format!("{}.{name}.log", out.display()));
    let (coordinator_log, worker_log) = (log("coordinator"), log("worker"));
    // its API and its metrics on this machine only; the port of the workers has no such setting
    let config = PathBuf::from(format!("{}.coordinator.toml", out.display()));
    std::fs::write(&config, "[server]\nhost = \"127.0.0.1\"\n\n[metrics]\nhost = \"127.0.0.1\"\n")
        .with_context(|| format!("writing {}", config.display()))?;
    let coordinator = start(
        &sibling("zisk-coordinator")?,
        &[
            "--config".into(),
            config.display().to_string(),
            "--api-port".into(),
            API_PORT.to_string(),
            "--cluster-port".into(),
            CLUSTER_PORT.to_string(),
            "--metrics-port".into(),
            METRICS_PORT.to_string(),
            "--log-level".into(),
            "info".into(),
        ],
        &coordinator_log,
    )?;
    let mut worker_args: Vec<String> = vec![
        "--coordinator-url".into(),
        format!("http://127.0.0.1:{CLUSTER_PORT}"),
        "--proving-key".into(),
        proving_key.display().to_string(),
        "--worker-id".into(),
        "measure".into(),
        "--compute-capacity".into(),
        crate::COMPUTE_UNITS_PER_WORKER.to_string(),
    ];
    if gpu {
        worker_args.push("--gpu".into());
    }
    // a coordinator that failed to start is seen by `wait_for`, as is a worker
    let worker = start(&sibling("zisk-worker")?, &worker_args, &worker_log)?;
    let mut services = Services { coordinator, worker };
    wait_for(&coordinator_log, "registered successfully", &mut services, Duration::from_secs(600))?;
    println!(
        "{stage} coordinator and worker up (logs {}, {}); the worker prepares the program, then \
         {warmup} warm-up job(s)",
        coordinator_log.display(),
        worker_log.display()
    );

    // the client's blocking calls need a multi-thread runtime in scope
    let runtime = tokio::runtime::Builder::new_multi_thread().enable_all().build()?;
    let _in_runtime = runtime.enter();
    let client = CoordinatorClient::connect(
        format!("http://127.0.0.1:{API_PORT}"),
        Duration::from_secs(10),
        Duration::from_secs(3600),
    )?;
    let hash_id = client.register_program(
        std::fs::read(elf).with_context(|| format!("reading {}", elf.display()))?,
    )?;
    let program_name =
        elf.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let setup = client.submit_job(DomainJobKind::Setup(DomainSetupRequest {
        hash_id: hash_id.clone(),
        program_name,
        with_hints: false,
        emulator_only: false,
    }))?;
    match setup.wait(None)? {
        TerminalStatus::Completed(_) => {}
        other => anyhow::bail!("the setup job of the program did not complete: {other:?}"),
    }

    let prove = |file: &Path, proof_type: ProofType| -> Result<CoordinatorJob> {
        let input_data =
            std::fs::read(file).with_context(|| format!("reading {}", file.display()))?;
        let job = client.submit_job(DomainJobKind::Prove(DomainProveRequest {
            hash_id: hash_id.clone(),
            input: DomainInputKind::Inline(DomainInputChunk { data: input_data }),
            hints: None,
            random_seed: None,
            proof_dest: match proof_type {
                ProofType::Stark => DomainProofKind::Stark,
                ProofType::StarkMinimal => DomainProofKind::StarkMinimal,
            },
            snark_protocol: None,
            proof_timeout: None,
        }))?;
        let job_id = job.job_id().to_string();
        match job.wait(None)? {
            TerminalStatus::Completed(_) => {}
            other => {
                anyhow::bail!("job {job_id} on {} did not complete: {other:?}", file.display())
            }
        }
        let [phase1_duration_s, phase2_duration_s, phase3_duration_s] =
            logged_phases(&coordinator_log, &job_id)?;
        let input = file.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        Ok(CoordinatorJob {
            input,
            proof_type,
            phase1_duration_s,
            phase2_duration_s,
            phase3_duration_s,
        })
    };

    if let Some((file, proof_type)) = jobs.first() {
        for _ in 0..warmup {
            prove(file, *proof_type)?;
        }
    }
    println!(
        "{stage} {} one-worker jobs through the coordinator, their final proofs in turn ({})",
        jobs.len(),
        ProofType::value_variants().iter().map(ToString::to_string).collect::<Vec<_>>().join(", ")
    );
    let mut measured = Vec::with_capacity(jobs.len());
    for (file, proof_type) in jobs {
        let job = prove(file, *proof_type)?;
        println!(
            "{:<44} coordinator  phase 1 {:.3}s  phase 2 {:.3}s  phase 3 {:.3}s ({})",
            job.input,
            job.phase1_duration_s,
            job.phase2_duration_s,
            job.phase3_duration_s,
            job.proof_type
        );
        measured.push(job);
    }
    Ok(measured)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn phases_come_from_the_coordinators_line() {
        let line = "INFO: [Job] Finished JobId(7deecf70…) successfully ✔ Duration: 2.917s (0.670s+1.968s+0.279s) Steps: 43.791.062 Instances: 28";
        assert_eq!(parse_phases(line), Some([0.670, 1.968, 0.279]));
        assert_eq!(parse_phases("Finished JobId(7deecf70…) successfully"), None);
        assert_eq!(parse_phases("Duration: 2.9s (0.6s+1.9s)"), None);
    }
}
