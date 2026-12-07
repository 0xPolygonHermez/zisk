//! The calls of the precompiles and of the fcall functions, timed by the emulator itself.
//!
//! The assembly emulators can time their own calls (`ASM_CALL_METRICS`, emulator-asm/src/emu.c):
//! generated with `metrics=1` in the environment, they add up, per kind, the calls of an
//! emulation and the cycles of the time-stamp counter spent in them (what the timing itself
//! costs taken off), and append them to the file `ZISK_ASM_CALL_METRICS_CSV` names. Timing
//! makes an emulator slower, so the measured jobs must not run on such emulators.
//!
//! `measure` therefore runs this tool again as a child process, with those two variables and a
//! cache directory of its own, in a scratch directory next to the measurements that is removed
//! at the end. The child (`emulate`) generates the emulators that time their calls and executes
//! every input once: no witness, no proof, no proving key, no GPU. It then sums what the
//! emulators wrote, checks it against the operation counts of each input, which the op-counts
//! emulator gives (`asm_op_counts`), and turns the cycles into nanoseconds.

use anyhow::{Context, Result};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::Command;
use tracing::{info, warn};
use zisk_common::io::ZiskStdin;
use zisk_estimator::asm_op_counts::{
    default_emulators, AsmOpCountsPool, CALL_METRICS_CSV_VARIABLE, DEFAULT_EMULATION_TIMEOUT,
};
use zisk_estimator::files::{read_json, write_json};
use zisk_estimator::measurement::TimedCalls;
use zisk_prover_backend::{
    AsmOptions, BackendProverOpts, ExecuteClient, GuestProgram, ProverClientBuilder,
};

/// The name the emulator gives each precompile it times (`asm_call_names`) and the name of its
/// count. `poseidon1` and `poseidon2` share one count: its price is the mean over the calls of
/// both in the inputs timed.
const COUNT_OF_CALL: [(&str, &str); 28] = [
    ("keccak", "keccakf"),
    ("sha256", "sha256f"),
    ("poseidon1", "poseidon"),
    ("poseidon2", "poseidon"),
    ("blake2b", "blake2b"),
    ("blake3", "blake3"),
    ("blake2s", "blake2s"),
    ("poseidon2_koalabear", "poseidon2_koala_bear"),
    ("arith256", "arith_eq_arith256"),
    ("arith256_mod", "arith_eq_arith256_mod"),
    ("secp256k1_add", "arith_eq_secp256k1_add"),
    ("secp256k1_dbl", "arith_eq_secp256k1_dbl"),
    ("secp256r1_add", "arith_eq_secp256r1_add"),
    ("secp256r1_dbl", "arith_eq_secp256r1_dbl"),
    ("bn254_curve_add", "arith_eq_bn254_curve_add"),
    ("bn254_curve_dbl", "arith_eq_bn254_curve_dbl"),
    ("bn254_complex_add", "arith_eq_bn254_complex_add"),
    ("bn254_complex_sub", "arith_eq_bn254_complex_sub"),
    ("bn254_complex_mul", "arith_eq_bn254_complex_mul"),
    ("add256", "add256"),
    ("arith384_mod", "arith_eq_384_arith384_mod"),
    ("bls12_381_curve_add", "arith_eq_384_bls12_381_curve_add"),
    ("bls12_381_curve_dbl", "arith_eq_384_bls12_381_curve_dbl"),
    ("bls12_381_complex_add", "arith_eq_384_bls12_381_complex_add"),
    ("bls12_381_complex_sub", "arith_eq_384_bls12_381_complex_sub"),
    ("bls12_381_complex_mul", "arith_eq_384_bls12_381_complex_mul"),
    ("babyjubjub_add", "twisted_edwards_babyjubjub_add"),
    ("ed25519_add", "twisted_edwards_ed25519_add"),
];

/// Counted and never timed: the generated assembly waits for the input in line, with no call.
const NOT_TIMED: &[&str] = &["fcall_input_ready"];

/// A directory that is removed with its contents when the value goes.
struct ScratchDir(PathBuf);

impl Drop for ScratchDir {
    fn drop(&mut self) {
        if let Err(e) = std::fs::remove_dir_all(&self.0) {
            eprintln!("could not remove {}: {e}", self.0.display());
        }
    }
}

/// The timed calls of one execution of every input of this run of the tool, by the name of
/// their count. `out` is the measurements file: the scratch directory goes next to it. `stage`
/// heads the line that announces it.
pub fn measure(out: &Path, stage: &str) -> Result<BTreeMap<String, TimedCalls>> {
    let mut name = out.file_name().context("--out names no file")?.to_os_string();
    name.push(".timed-calls");
    let dir = ScratchDir(out.with_file_name(name));
    if dir.0.exists() {
        // what a run that was killed left behind
        std::fs::remove_dir_all(&dir.0).with_context(|| format!("removing {}", dir.0.display()))?;
    }
    std::fs::create_dir_all(dir.0.join("cache"))
        .with_context(|| format!("creating {}", dir.0.display()))?;
    let totals = dir.0.join("timed_calls.json");
    println!(
        "{stage} timing the calls of every input (emulators generated in {})",
        dir.0.display()
    );
    // the same inputs: the child is given the arguments of this process
    let status = Command::new(std::env::current_exe()?)
        .args(std::env::args_os().skip(1))
        .arg("--timed-calls-to")
        .arg(&totals)
        .env("metrics", "1")
        .env("ZISK_CACHE_DIR", dir.0.join("cache"))
        .env(CALL_METRICS_CSV_VARIABLE, dir.0.join("calls.csv"))
        .status()
        .context("running the tool again to time the calls")?;
    anyhow::ensure!(status.success(), "timing the calls failed: {status}");
    read_json(&totals)
}

/// What the child process does: executes every file once on emulators that time their calls and
/// writes the timed calls of all of them, by the name of their count, to `out`.
pub fn emulate(elf: &Path, files: &[PathBuf], verbose: u8, out: &Path) -> Result<()> {
    let csv = std::env::var_os(CALL_METRICS_CSV_VARIABLE).with_context(|| {
        format!("--timed-calls-to is the tool's own: {CALL_METRICS_CSV_VARIABLE} is not set")
    })?;
    let ns_per_cycle = ns_per_tsc_cycle()?;

    let opts = BackendProverOpts::default().verbose(verbose);
    let client: Box<dyn ExecuteClient> = Box::new(
        ProverClientBuilder::new()
            .asm()
            .with_prover_options(opts.with_asm_options(AsmOptions::default()))
            .execute_only()
            .build()?,
    );
    let guest = GuestProgram::from_uri(elf.to_str().context("the ELF path is not UTF-8")?)?;
    client.setup(&guest, false)?;
    for file in files {
        let uri = file.display().to_string();
        client.execute(&guest, ZiskStdin::from_uri(Some(&uri))?, None, None)?;
    }
    // an emulator writes after it answers: once they have all stopped, the file is whole
    drop(client);

    // what each of those executions counted, from the op-counts emulator on the same input
    let mut executions = Vec::with_capacity(files.len());
    {
        let pool = AsmOpCountsPool::new(
            elf,
            default_emulators().min(files.len()),
            DEFAULT_EMULATION_TIMEOUT,
            verbose > 1,
        )?;
        for (file, execution) in files.iter().zip(pool.execute_all(files)) {
            let name =
                file.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            let execution =
                execution.with_context(|| format!("counting the operations of {name}"))?;
            executions.push((name, execution.op_counts));
        }
    }

    let text = std::fs::read_to_string(&csv).with_context(|| {
        format!("reading {}: the emulators wrote no timed calls", Path::new(&csv).display())
    })?;
    let (cycles, unnamed, untimed) = sum_reports(&text, &executions)?;
    if !untimed.is_empty() {
        let untimed: Vec<&str> = untimed.iter().map(String::as_str).collect();
        warn!("the executions count {}, which the emulator did not time", untimed.join(", "));
    }
    if !unnamed.is_empty() {
        let unnamed: Vec<&str> = unnamed.iter().map(String::as_str).collect();
        warn!("the emulator times {}, which have no count: left out", unnamed.join(", "));
    }
    let timed: BTreeMap<String, TimedCalls> = cycles
        .into_iter()
        .map(|(kind, (calls, cycles))| {
            (kind, TimedCalls { calls, total_ns: ns_per_cycle * cycles as f64 })
        })
        .collect();
    info!(
        "{} kinds of call timed over {} inputs, {:.4} ns per cycle",
        timed.len(),
        files.len(),
        ns_per_cycle
    );
    write_json(out, &timed)
}

/// Nanoseconds per cycle of the time-stamp counter, the unit the emulator times its calls in:
/// the counter against the clock over 200 ms.
#[cfg(target_arch = "x86_64")]
fn ns_per_tsc_cycle() -> Result<f64> {
    use std::time::{Duration, Instant};
    // SAFETY: RDTSC reads a register and touches no memory; every x86_64 processor has it, and
    // the emulators this pass depends on execute it in user mode as well.
    let cycles = || unsafe { core::arch::x86_64::_rdtsc() };
    let (start, first) = (Instant::now(), cycles());
    std::thread::sleep(Duration::from_millis(200));
    let (ns, last) = (start.elapsed().as_nanos(), cycles());
    anyhow::ensure!(last > first, "the time-stamp counter does not advance");
    Ok(ns as f64 / (last - first) as f64)
}

#[cfg(not(target_arch = "x86_64"))]
fn ns_per_tsc_cycle() -> Result<f64> {
    anyhow::bail!("the assembly emulators, which time the calls, exist on x86_64 only")
}

/// The calls and the cycles of each kind, by the name of its count, summed over every report
/// of the file the emulators wrote (`run,kind,name,calls,cycles,instructions`, where `run`
/// counts the emulations of the emulator that writes; each emulator of an execution reports
/// it). `executions` are the inputs in the order they ran, with their operation counts: every
/// report must give, of each kind it times, the calls its execution counted. Also returns the
/// kinds the emulator names that have no count, and the kinds counted that no emulator timed.
#[allow(clippy::type_complexity)]
fn sum_reports(
    csv: &str,
    executions: &[(String, BTreeMap<String, u64>)],
) -> Result<(BTreeMap<String, (u64, u64)>, BTreeSet<String>, BTreeSet<String>)> {
    let mut reports = vec![0u64; executions.len()];
    let mut calls_of: Vec<BTreeMap<String, u64>> = vec![BTreeMap::new(); executions.len()];
    let mut totals: BTreeMap<String, (u64, u64)> = BTreeMap::new();
    let mut unnamed = BTreeSet::new();
    let mut untimed = BTreeSet::new();
    for line in csv.lines() {
        let row: Vec<&str> = line.split(',').collect();
        let number = |i: usize| -> Result<u64> {
            row.get(i)
                .and_then(|t| t.parse().ok())
                .with_context(|| format!("a line of timed calls that does not parse: {line}"))
        };
        let (run, calls, cycles) = (number(0)? as usize, number(3)?, number(4)?);
        anyhow::ensure!(
            run < executions.len(),
            "the emulators report emulation {run}, of {} inputs",
            executions.len()
        );
        let name = row[2].trim();
        let kind = match row[1] {
            "run" => {
                reports[run] += 1;
                continue;
            }
            // the sum of the precompiles of a report, and of its fcall functions
            "total" => continue,
            "call" if name == "fcall" => continue,
            "call" => match COUNT_OF_CALL.iter().find(|(call, _)| *call == name) {
                Some((_, count)) => count.to_string(),
                None => {
                    unnamed.insert(name.to_string());
                    continue;
                }
            },
            // `<function id> <name>`
            "fcall" => format!("fcall_{}", name.split_once(' ').map_or(name, |(_, n)| n)),
            other => anyhow::bail!("a line of timed calls of kind {other}: {line}"),
        };
        *calls_of[run].entry(kind.clone()).or_default() += calls;
        let total = totals.entry(kind).or_default();
        *total = (total.0 + calls, total.1 + cycles);
    }
    let emulators = reports.first().copied().unwrap_or(0);
    for (((input, op_counts), reports), calls_of) in executions.iter().zip(&reports).zip(&calls_of)
    {
        anyhow::ensure!(
            *reports >= 1 && *reports == emulators,
            "{input}: {reports} emulators reported its timed calls, {emulators} those of the \
             first input"
        );
        // the kinds timed and the kinds counted
        let counted_kinds = op_counts.iter().filter(|(kind, calls)| {
            **calls > 0
                && !NOT_TIMED.contains(&kind.as_str())
                && (kind.starts_with("fcall_")
                    || COUNT_OF_CALL.iter().any(|(_, count)| count == kind))
        });
        let kinds: BTreeSet<&String> =
            calls_of.keys().chain(counted_kinds.map(|(kind, _)| kind)).collect();
        for kind in kinds {
            let calls = calls_of.get(kind).copied().unwrap_or(0);
            let counted = op_counts.get(kind).copied().unwrap_or(0);
            if calls == 0 && counted > 0 {
                untimed.insert(kind.clone());
                continue;
            }
            anyhow::ensure!(
                calls == reports * counted,
                "{input}: {reports} emulators timed {calls} calls of {kind} in all, and the \
                 execution counted {counted}"
            );
        }
    }
    Ok((totals, unnamed, untimed))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn execution(input: &str, counts: &[(&str, u64)]) -> (String, BTreeMap<String, u64>) {
        (input.to_string(), counts.iter().map(|(kind, n)| (kind.to_string(), *n)).collect())
    }

    // two emulators report each of two emulations; the fcall functions follow the `run` line
    const CSV: &str = "\
0,call,keccak,10,1000,5\n0,call,fcall,3,900,5\n0,call,dot_f8,1,50,5\n\
0,total,TOTAL precompiles,14,1950,15\n0,run,RUN (whole emulation),1,99999,7\n\
0,fcall, 3 secp256k1_fp_sqrt,3,900,5\n\
0,call,keccak,10,1200,5\n0,call,fcall,3,700,5\n0,call,dot_f8,1,50,5\n\
0,total,TOTAL precompiles,14,1950,15\n0,run,RUN (whole emulation),1,99999,7\n\
0,fcall, 3 secp256k1_fp_sqrt,3,700,5\n\
1,call,keccak,4,400,5\n1,run,RUN (whole emulation),1,99999,7\n\
1,call,keccak,4,600,5\n1,run,RUN (whole emulation),1,99999,7\n";

    #[test]
    fn reports_are_summed_by_the_name_of_the_count() {
        let executions = [
            execution("a", &[("keccakf", 10), ("fcall_secp256k1_fp_sqrt", 3), ("steps", 77)]),
            execution("b", &[("keccakf", 4)]),
        ];
        let (totals, unnamed, _) = sum_reports(CSV, &executions).unwrap();
        assert_eq!(totals["keccakf"], (28, 3200));
        assert_eq!(totals["fcall_secp256k1_fp_sqrt"], (6, 1600));
        assert_eq!(totals.len(), 2, "neither the sums nor the kinds without a count");
        assert_eq!(unnamed.into_iter().collect::<Vec<_>>(), ["dot_f8"]);
    }

    #[test]
    fn both_poseidons_go_to_their_one_count() {
        let csv = "0,call,poseidon1,2,300,5\n0,call,poseidon2,3,200,5\n0,run,RUN,1,9,7\n";
        let (totals, unnamed, _) = sum_reports(csv, &[execution("a", &[("poseidon", 5)])]).unwrap();
        assert_eq!(totals["poseidon"], (5, 500));
        assert!(unnamed.is_empty());
    }

    #[test]
    fn reports_must_agree_with_the_executions() {
        let a = execution("a", &[("keccakf", 10), ("fcall_secp256k1_fp_sqrt", 3)]);
        // calls the execution did not count
        let other_count = [a.clone(), execution("b", &[("keccakf", 5)])];
        assert!(sum_reports(CSV, &other_count).is_err());
        // an emulation without an input
        assert!(sum_reports(CSV, std::slice::from_ref(&a)).is_err());
        // an input one emulator did not report
        let b = execution("b", &[("keccakf", 4)]);
        let one_report_less = CSV.rsplitn(3, '\n').last().unwrap();
        assert!(sum_reports(one_report_less, &[a.clone(), b.clone()]).is_err());
        // calls the execution counted and no emulator timed are named, the wait for the input
        // apart
        let untimed = execution(
            "b",
            &[
                ("keccakf", 4),
                ("sha256f", 1),
                ("fcall_secp256k1_fn_inv", 1),
                ("fcall_input_ready", 2),
            ],
        );
        let (_, _, untimed) = sum_reports(CSV, &[a.clone(), untimed]).unwrap();
        assert_eq!(untimed.into_iter().collect::<Vec<_>>(), ["fcall_secp256k1_fn_inv", "sha256f"]);
        // an input no emulator reported
        assert!(sum_reports(CSV, &[a, b, execution("c", &[])]).is_err());
    }

    #[test]
    fn every_timed_precompile_has_one_count() {
        let mut calls: Vec<&str> = COUNT_OF_CALL.iter().map(|(call, _)| *call).collect();
        calls.sort_unstable();
        calls.dedup();
        assert_eq!(calls.len(), COUNT_OF_CALL.len());
    }
}
