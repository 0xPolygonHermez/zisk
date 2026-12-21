//! The fit: from the measurements of `zisk-estimate-measure` to the coefficients of the model.
//!
//! A row is one measured worker of a job of W workers: when both its emulators were done and its
//! phase-1 and phase-2 durations, joined with what `zisk-estimate` reported of the block (its
//! operation counts and its instances) and with the instances the worker owned, n(a), as
//! `partition` places them. The execution and each phase are linear least-squares problems:
//!
//!   execution x = const + call_scale sum_kinds calls(kind) call_ns(kind)
//!                       + sum_ops count(op) operation_ns(op)
//!   phase 1   d1 = c1 + rho x - kappa [W >= 2, owns a Keccakf] - eta e + sum_a n(a) t1(a)
//!   phase 2   d2 = c2 + pi [lacks a Keccakf or a Main] + sum_a n(a) t2(a) + ceil(n(a) / k(a)) r(a)
//!
//! The price of a call of each kind (`call_ns`) is not fitted: it is the time the measurement
//! files give for the calls of the kind, by their number. A kind they did not time keeps its
//! starting price.
//!
//! The execution comes first: the measured moment against the counts of the block, for the
//! constant, the scale of the calls and the price of each operation the starting coefficient
//! file prices. The scale and the prices cannot go below 0; an operation no row has keeps its
//! starting price. The x of phase 1 is the fitted one, as the estimator will compute it, not
//! the measured moment.
//!
//! A cost is pulled towards its value in the starting coefficient file, so that an AIR few blocks
//! exercise keeps it, and cannot go below 0. kappa and pi are fitted when their condition tells
//! the rows apart; when it holds for all of them or for none, they keep their starting values.
//! eta likewise, when every row computes as many Mains during the emulation (e).
//! r is the recursive1 proof of an AIR the proving key batches (k instances per proof, k > 1). It
//! is fitted, without a pull, when some row owns two or more instances of the AIR: until then a
//! proof holds one instance and r cannot be told from t2, so it keeps its starting value.
//! A measurement whose worker's memory fell back to the CPU is left out: it is not what a worker
//! takes. Every row weighs the same, whatever measurement file it comes from. The noise of a
//! phase is the spread of the error between the workers of one job.
//!
//! An AIR of the proving key that the starting coefficient file lacks starts from the costs its
//! distribution weight gives: proofman's weight of an instance grows with the size of the AIR,
//! and so do its costs. t1 and the t2 of a lone instance are straight lines on the weight,
//! fitted on the AIRs the starting file has. The AIR is then fitted as any other. An AIR whose
//! weight is not the starting file's has changed in the proving key: it keeps its starting
//! costs, and is reported.
//!
//! The measurement files carry what the coefficient file takes from the proving key: the
//! distribution weights, the recursive1 batch sizes, the aggregation arity and the size of a
//! recursive2 proof; and, of the
//! measured jobs, the std tables proofman adds to a plan and the compute units of a worker. The
//! weights, the std tables and the compute units place the instances of the measured jobs here.
//! All of them are written out as they are.
//!
//! The one-worker jobs also give the final proof of each type (their phase 3) and, against the
//! same jobs proved through a coordinator, what a coordinator adds to each phase. That overhead
//! is written into c1, c2 and the final proofs: the coefficient file describes jobs as a
//! coordinator times them. The recursive2 proof of two inputs is the median of the folds the
//! measurement files timed.

use anyhow::{Context, Result};
use std::collections::BTreeMap;

use crate::coeffs::{AirCost, Coeffs, ProofType};
use crate::measurement::{InputExecution, Measurements, WorkerMeasurement};
use crate::partition::{cost_plan, partition, sort_by_planning_order};

/// A measured worker joined with its input: one row of the three regressions.
#[derive(Clone, Debug)]
struct Row {
    input: String,
    workers: usize,
    /// When both emulators of the worker were done, from the start of the execution.
    exec_s: f64,
    op_counts: BTreeMap<String, u64>,
    instances_per_air: BTreeMap<String, usize>,
    /// ceil(n(a) / k(a)): recursive1 proofs of the worker, for each AIR it owns that the proving
    /// key batches (k(a) > 1).
    recursive1_batches: BTreeMap<String, usize>,
    /// e: Mains the worker computed during the emulation.
    mains_during_emulation: f64,
    phase1_duration_s: f64,
    phase2_duration_s: f64,
}

impl Row {
    fn owns(&self, air: &str) -> bool {
        self.instances_per_air.get(air).copied().unwrap_or(0) >= 1
    }
}

/// The rows of one measurement file: its measurements, those whose worker's memory fell back to
/// the CPU aside. Fails on a measurement whose input the file has no execution of.
fn rows(
    measurements: &[WorkerMeasurement],
    executions: &[InputExecution],
    start: &Coeffs,
) -> Result<Vec<Row>> {
    let executions: BTreeMap<&str, &InputExecution> =
        executions.iter().map(|e| (e.input.as_str(), e)).collect();
    let mut out = Vec::new();
    for m in measurements.iter().filter(|m| !m.mem_cpu_fallback) {
        let input = executions.get(m.input.as_str()).with_context(|| {
            format!("{} was measured but its file has no execution of it", m.input)
        })?;
        let mut plan: Vec<(String, usize)> =
            input.plan.iter().map(|a| (a.air.clone(), a.count)).collect();
        sort_by_planning_order(&mut plan)?;
        let airs = cost_plan(&plan, start)?;
        let mut loads = partition(&airs, m.workers, start.compute_units_per_worker);
        anyhow::ensure!(
            m.worker < loads.len(),
            "{}: worker {} of a job of {} workers",
            m.input,
            m.worker,
            m.workers
        );
        let load = loads.swap_remove(m.worker);
        let mut recursive1_batches = BTreeMap::new();
        for (air, owned) in &load.instances_per_air {
            let batch_size = start.air_cost(air)?.recursive1_batch_size;
            if batch_size > 1 {
                recursive1_batches.insert(air.clone(), owned.div_ceil(batch_size));
            }
        }
        out.push(Row {
            input: m.input.clone(),
            workers: m.workers,
            exec_s: m.exec_s,
            op_counts: input.op_counts.clone(),
            instances_per_air: load.instances_per_air,
            recursive1_batches,
            mains_during_emulation: load.mains_during_emulation as f64,
            phase1_duration_s: m.phase1_duration_s,
            phase2_duration_s: m.phase2_duration_s,
        });
    }
    Ok(out)
}

/// Whether every point is on one line: then the second coordinate is a constant plus a multiple
/// of the first, and a regression with both and a constant cannot tell them apart.
fn on_one_line(points: &[(f64, f64)]) -> bool {
    let Some(&(x0, y0)) = points.first() else { return true };
    let Some(&(x1, y1)) = points.iter().find(|p| **p != (x0, y0)) else { return true };
    points.iter().all(|&(x, y)| (x1 - x0) * (y - y0) == (y1 - y0) * (x - x0))
}

/// Least squares where the columns from `free` on (the costs) are pulled towards `start`
/// (penalty `lam n / (1000 scale^2) (t - start)^2`) and must come out >= 0: a column that comes
/// out negative is dropped and the fit repeated. Returns one coefficient per column.
fn ridge_nonneg(
    x: &[Vec<f64>],
    y: &[f64],
    free: usize,
    start: &[f64],
    scale: &[f64],
    lam: f64,
) -> Vec<f64> {
    let n = x.first().map_or(0, Vec::len);
    let rows = x.len() as f64;
    let mut active: Vec<usize> = (0..n).collect();
    loop {
        let m = active.len();
        let mut a = vec![vec![0.0; m]; m];
        let mut b = vec![0.0; m];
        for (row, t) in x.iter().zip(y) {
            let v: Vec<f64> = active.iter().map(|&i| row[i]).collect();
            for i in 0..m {
                if v[i] == 0.0 {
                    continue;
                }
                for j in 0..m {
                    a[i][j] += v[i] * v[j];
                }
                b[i] += v[i] * t;
            }
        }
        for (q, &i) in active.iter().enumerate() {
            if i >= free {
                let pen = lam * rows / (scale[i - free] * scale[i - free]) / 1e3;
                a[q][q] += pen;
                b[q] += pen * start[i - free];
            } else {
                a[q][q] += 1e-9;
            }
        }
        for i in 0..m {
            let pivot = a[i].clone();
            for j in i + 1..m {
                let f = a[j][i] / pivot[i];
                if f == 0.0 {
                    continue;
                }
                for (t, p) in a[j].iter_mut().zip(&pivot) {
                    *t -= f * p;
                }
                b[j] -= f * b[i];
            }
        }
        let mut c = vec![0.0; m];
        for i in (0..m).rev() {
            let s: f64 = (i + 1..m).map(|k| a[i][k] * c[k]).sum();
            c[i] = (b[i] - s) / a[i][i];
        }
        let negative: Vec<usize> =
            (0..m).filter(|&q| active[q] >= free && c[q] < 0.0).map(|q| active[q]).collect();
        if negative.is_empty() {
            let mut full = vec![0.0; n];
            for (q, &i) in active.iter().enumerate() {
                full[i] = c[q];
            }
            return full;
        }
        active.retain(|i| !negative.contains(i));
    }
}

/// The error of the fit on the rows of one measurement file and one job size, model - measured,
/// ms.
#[derive(Clone, Debug)]
pub struct FitError {
    /// Index of the measurement file.
    pub corpus: usize,
    pub workers: usize,
    pub rows: usize,
    pub exec_median_ms: f64,
    pub exec_median_abs_ms: f64,
    pub phase1_median_ms: f64,
    pub phase1_median_abs_ms: f64,
    pub phase2_median_ms: f64,
    pub phase2_median_abs_ms: f64,
}

/// The fitted numbers, in seconds.
#[derive(Clone, Debug)]
pub struct Fit {
    /// The price of a call of every kind the measurement files timed, ns.
    pub call_ns: BTreeMap<String, f64>,
    /// The constant of the execution.
    pub exec_const_s: f64,
    /// The terms of the execution keep their starting values: the rows have fewer different
    /// executions than terms.
    pub execution_kept: bool,
    /// The scale on the time of the calls; None when no row has a call with a price.
    pub call_scale: Option<f64>,
    /// The price of every operation of the starting file the rows have, ns.
    pub operation_ns: BTreeMap<String, f64>,
    /// c1, as the regression gives it: without the coordinator's overhead.
    pub phase1_const_s: f64,
    /// rho.
    pub exec_ratio: f64,
    /// kappa; None when the rows cannot tell it from c1 (no job of several workers, or every
    /// worker of them owns a Keccakf).
    pub keccakf_saving_s: Option<f64>,
    /// eta; None when the rows cannot tell it from c1 (every row computes as many Mains during
    /// the emulation: blocks of one Main only).
    pub main_during_emulation_saving_s: Option<f64>,
    /// t1 of every AIR the rows own.
    pub phase1_cost_s: BTreeMap<String, f64>,
    /// c2, as the regression gives it: without the coordinator's overhead.
    pub phase2_const_s: f64,
    /// pi; None when the rows cannot tell it from c2 (every worker owns a Keccakf and a Main,
    /// or none does).
    pub lacks_keccakf_or_main_s: Option<f64>,
    /// t2 of every AIR the rows own.
    pub phase2_cost_s: BTreeMap<String, f64>,
    /// r of every batched AIR of which some row owns two or more instances.
    pub recursive_batch_s: BTreeMap<String, f64>,
    /// sigma1 and sigma2; None when the rows have no job of `Options::sigma_workers`.
    pub phase1_sigma_s: Option<f64>,
    pub phase2_sigma_s: Option<f64>,
    /// Median phase 3 of the one-worker jobs on the tool's own prover, per proof type measured.
    pub final_proof_s: Vec<(ProofType, f64)>,
    /// rec2: median of the recursive2 proofs of two inputs the measurement files timed, and how
    /// many they are. None when they timed none.
    pub recursive2_s: Option<(f64, usize)>,
    /// What a coordinator adds to phases 1, 2 and 3 of a one-worker job: the median, over the
    /// jobs measured both ways, of coordinator - own prover. None without such jobs.
    pub coordinator_overhead_s: Option<[f64; 3]>,
    pub errors: Vec<FitError>,
    /// Inputs the rows come from.
    pub inputs: usize,
    /// Terms each regression fitted: the execution's, phase 1's and phase 2's. A regression of
    /// fewer rows than terms returns numbers that mean nothing.
    pub fitted_terms: [usize; 3],
    /// Measurements left out: the memory of their worker fell back to the CPU.
    pub cpu_fallback_measurements: usize,
    /// From the measured jobs, as their files carry them: the std tables proofman adds to a
    /// plan and the compute units of a worker.
    pub std_instances: BTreeMap<String, usize>,
    pub compute_units_per_worker: usize,
    /// From the proving key of the measurements, as their files carry them.
    pub aggregation_arity: usize,
    pub distribution_weights: BTreeMap<String, u64>,
    pub recursive1_batch_sizes: BTreeMap<String, usize>,
    pub recursive2_mb: f64,
    /// The AIRs of the proving key the starting file lacks, with the starting costs their
    /// distribution weights give.
    pub weight_costs: BTreeMap<String, AirCost>,
    /// The AIRs whose distribution weight is not the starting file's, and how many rows own one.
    pub reweighted: Vec<(String, usize)>,
    /// Where the measurements were taken, as their files carry it: the proving key, the
    /// processor and the GPUs.
    pub setup: String,
    pub cpu: String,
    pub gpu: String,
}

/// The median of a non-empty slice.
fn median(v: &mut [f64]) -> f64 {
    v.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let n = v.len();
    if n % 2 == 1 {
        v[n / 2]
    } else {
        0.5 * (v[n / 2 - 1] + v[n / 2])
    }
}

/// Spread of the error between the workers of one job, over the jobs of `workers` workers: the
/// mean of the standard deviation and of 1.4826 x the median absolute deviation. `error` holds
/// the errors of the rows of the corpora, one corpus after the other. None when no such job has
/// two measured workers.
fn within_job_sigma(corpora: &[Vec<Row>], error: &[f64], workers: usize) -> Option<f64> {
    // a job is an input of one measurement file
    let mut jobs: BTreeMap<(usize, &str), Vec<f64>> = BTreeMap::new();
    let rows =
        corpora.iter().enumerate().flat_map(|(corpus, rows)| rows.iter().map(move |r| (corpus, r)));
    for ((corpus, r), e) in rows.zip(error).filter(|((_, r), _)| r.workers == workers) {
        jobs.entry((corpus, r.input.as_str())).or_default().push(*e);
    }
    let (mut ss, mut dof, mut dev) = (0.0, 0usize, Vec::new());
    for v in jobs.values().filter(|v| v.len() >= 2) {
        let n = v.len() as f64;
        let mean = v.iter().sum::<f64>() / n;
        for t in v {
            let d = t - mean;
            ss += d * d;
            dev.push((d * (n / (n - 1.0)).sqrt()).abs());
        }
        dof += v.len() - 1;
    }
    (dof > 0).then(|| 0.5 * ((ss / dof as f64).sqrt() + 1.4826 * median(&mut dev)))
}

/// How to fit.
#[derive(Clone, Copy, Debug)]
pub struct Options {
    /// Strength of the pull towards the starting costs.
    pub ridge: f64,
    /// Job size whose jobs give the noise of each phase.
    pub sigma_workers: usize,
}

impl Default for Options {
    fn default() -> Self {
        Options { ridge: 1.0, sigma_workers: 4 }
    }
}

/// The regressions of the execution and of both phases on the rows of the corpora (one per
/// measurement file).
fn fit_rows(corpora: &[Vec<Row>], start: &Coeffs, options: Options) -> Result<Fit> {
    let all: Vec<&Row> = corpora.iter().flatten().collect();
    anyhow::ensure!(!all.is_empty(), "no measurement to fit");

    // the execution: the constant, the scale of the calls, then the price of each operation, ns.
    // A term no row has is not a column: it keeps its starting value. No pull.
    let mut execution_costs = start.execution_costs.clone();
    let calls: Vec<f64> = all.iter().map(|r| execution_costs.calls_s(&r.op_counts)).collect();
    let fit_call_scale = calls.iter().any(|t| *t != 0.0);
    let count = |r: &Row, op: &str| r.op_counts.get(op).copied().unwrap_or(0) as f64;
    let operations: Vec<String> = execution_costs
        .operation_ns
        .keys()
        .filter(|op| all.iter().any(|r| count(r, op) != 0.0))
        .cloned()
        .collect();
    let xe: Vec<Vec<f64>> = all
        .iter()
        .zip(&calls)
        .map(|(r, calls)| {
            let operations = operations.iter().map(|op| count(r, op) / 1e9);
            [1.0].into_iter().chain(fit_call_scale.then_some(*calls)).chain(operations).collect()
        })
        .collect();
    let ye: Vec<f64> = all.iter().map(|r| r.exec_s).collect();
    let unpulled = vec![1.0; xe[0].len() - 1];
    // without a pull, fewer different executions than terms leave the terms undetermined:
    // they keep their starting values
    let mut different: Vec<Vec<u64>> =
        xe.iter().map(|x| x.iter().map(|v| v.to_bits()).collect()).collect();
    different.sort_unstable();
    different.dedup();
    let execution_kept = different.len() < xe[0].len();
    let ce = if execution_kept {
        let operation = |op: &String| execution_costs.operation_ns[op];
        [execution_costs.const_s]
            .into_iter()
            .chain(fit_call_scale.then_some(execution_costs.call_scale))
            .chain(operations.iter().map(operation))
            .collect()
    } else {
        ridge_nonneg(&xe, &ye, 1, &unpulled, &unpulled, 0.0)
    };
    let first_operation = if fit_call_scale { 2 } else { 1 };
    let call_scale = fit_call_scale.then(|| ce[1]);
    let operation_ns: BTreeMap<String, f64> =
        operations.into_iter().zip(ce[first_operation..].iter().copied()).collect();
    execution_costs.const_s = ce[0];
    execution_costs.call_scale = call_scale.unwrap_or(execution_costs.call_scale);
    execution_costs.operation_ns.extend(operation_ns.clone());
    // x: the execution as the estimator will compute it
    let x: Vec<f64> = all.iter().map(|r| execution_costs.exec_s(&r.op_counts)).collect();
    let ee: Vec<f64> = x.iter().zip(&ye).map(|(x, y)| x - y).collect();

    let mut airs: Vec<&str> =
        all.iter().flat_map(|r| r.instances_per_air.keys().map(String::as_str)).collect();
    airs.sort_unstable();
    airs.dedup();
    let counts = |r: &Row| -> Vec<f64> {
        airs.iter().map(|a| r.instances_per_air.get(*a).copied().unwrap_or(0) as f64).collect()
    };
    let start_costs = airs.iter().map(|a| start.air_cost(a)).collect::<Result<Vec<_>>>()?;

    // A term on a condition is fitted when the condition tells the rows apart. When it holds for
    // all of them or for none, the term is the constant's or nobody's: it keeps its starting
    // value, which is taken off the durations, and its column is left at 0 (it comes out 0).
    let condition = |holds: &dyn Fn(&Row) -> bool| -> (Vec<f64>, bool) {
        let v: Vec<f64> = all.iter().map(|r| if holds(r) { 1.0 } else { 0.0 }).collect();
        let fitted = v.iter().any(|t| *t != v[0]);
        (v, fitted)
    };

    // phase 1: c1, rho, -kappa, -eta, then the costs
    let start1: Vec<f64> = start_costs.iter().map(|c| c.phase1_ms / 1e3).collect();
    let scale1: Vec<f64> = start1.iter().map(|t| t.max(0.020)).collect();
    // the saving exists with several workers only, as in the model
    let (saves, fit_kappa) = condition(&|r| r.workers >= 2 && r.owns("Keccakf"));
    let kappa = start.constants.keccakf_saving_s;
    // the same for a count: fitted when it varies over the rows
    let fit_eta = all.iter().any(|r| r.mains_during_emulation != all[0].mains_during_emulation);
    let eta = start.constants.main_during_emulation_saving_s;
    let x1: Vec<Vec<f64>> = all
        .iter()
        .zip(&saves)
        .zip(&x)
        .map(|((r, saves), x)| {
            let saving = if fit_kappa { -saves } else { 0.0 };
            let mains = if fit_eta { -r.mains_during_emulation } else { 0.0 };
            [1.0, *x, saving, mains].into_iter().chain(counts(r)).collect()
        })
        .collect();
    let y1: Vec<f64> = all
        .iter()
        .zip(&saves)
        .map(|(r, saves)| {
            r.phase1_duration_s
                + if fit_kappa { 0.0 } else { kappa * saves }
                + if fit_eta { 0.0 } else { eta * r.mains_during_emulation }
        })
        .collect();
    let c1 = ridge_nonneg(&x1, &y1, 4, &start1, &scale1, options.ridge);

    // phase 2: c2, pi, r of the batched AIRs, then the costs
    let start2: Vec<f64> = start_costs.iter().map(|c| c.phase2_ms / 1e3).collect();
    let scale2: Vec<f64> = start2.iter().map(|t| t.max(1e-3)).collect();
    let (lacks, fit_pi) = condition(&|r| !(r.owns("Keccakf") && r.owns("Main")));
    let pi = start.constants.lacks_keccakf_or_main_s;
    // r is a column when the rows tell the batches of the AIR from 1 and from its instances;
    // otherwise it keeps its starting value, which is taken off the durations
    let batches = |r: &Row, air: &str| r.recursive1_batches.get(air).copied().unwrap_or(0) as f64;
    let mut batched: Vec<&str> =
        all.iter().flat_map(|r| r.recursive1_batches.keys().map(String::as_str)).collect();
    batched.sort_unstable();
    batched.dedup();
    let (fitted_batched, kept_batched): (Vec<&str>, Vec<&str>) =
        batched.into_iter().partition(|a| {
            let points: Vec<(f64, f64)> = all
                .iter()
                .map(|r| (r.instances_per_air.get(*a).copied().unwrap_or(0) as f64, batches(r, a)))
                .collect();
            !on_one_line(&points)
        });
    let kept_batches_s = |r: &Row| -> Result<f64> {
        let mut sum = 0.0;
        for air in &kept_batched {
            sum += batches(r, air) * start.air_cost(air)?.recursive_batch_ms / 1e3;
        }
        Ok(sum)
    };
    let free2 = 2 + fitted_batched.len();
    let x2: Vec<Vec<f64>> = all
        .iter()
        .zip(&lacks)
        .map(|(r, lacks)| {
            [1.0, if fit_pi { *lacks } else { 0.0 }]
                .into_iter()
                .chain(fitted_batched.iter().map(|a| batches(r, a)))
                .chain(counts(r))
                .collect()
        })
        .collect();
    let y2: Vec<f64> = all
        .iter()
        .zip(&lacks)
        .map(|(r, lacks)| {
            Ok(r.phase2_duration_s - if fit_pi { 0.0 } else { pi * lacks } - kept_batches_s(r)?)
        })
        .collect::<Result<_>>()?;
    let c2 = ridge_nonneg(&x2, &y2, free2, &start2, &scale2, options.ridge);

    // model - measured, per row, in the order of `all`
    let dot = |c: &[f64], x: &[f64]| c.iter().zip(x).map(|(a, b)| a * b).sum::<f64>();
    let e1: Vec<f64> = x1.iter().zip(&y1).map(|(x, y)| dot(&c1, x) - y).collect();
    let e2: Vec<f64> = x2.iter().zip(&y2).map(|(x, y)| dot(&c2, x) - y).collect();

    let mut errors = Vec::new();
    let mut first_row = 0;
    for (corpus, corpus_rows) in corpora.iter().enumerate() {
        let mut sizes: Vec<usize> = corpus_rows.iter().map(|r| r.workers).collect();
        sizes.sort_unstable();
        sizes.dedup();
        for workers in sizes {
            let of = |e: &[f64]| -> Vec<f64> {
                corpus_rows
                    .iter()
                    .zip(&e[first_row..])
                    .filter(|(r, _)| r.workers == workers)
                    .map(|(_, t)| 1e3 * t)
                    .collect()
            };
            let (mut x, mut a, mut b) = (of(&ee), of(&e1), of(&e2));
            let rows = a.len();
            let exec_median_ms = median(&mut x);
            let (phase1_median_ms, phase2_median_ms) = (median(&mut a), median(&mut b));
            let mut abs_exec: Vec<f64> = x.iter().map(|t| t.abs()).collect();
            let mut abs1: Vec<f64> = a.iter().map(|t| t.abs()).collect();
            let mut abs2: Vec<f64> = b.iter().map(|t| t.abs()).collect();
            errors.push(FitError {
                corpus,
                workers,
                rows,
                exec_median_ms,
                exec_median_abs_ms: median(&mut abs_exec),
                phase1_median_ms,
                phase1_median_abs_ms: median(&mut abs1),
                phase2_median_ms,
                phase2_median_abs_ms: median(&mut abs2),
            });
        }
        first_row += corpus_rows.len();
    }

    let mut inputs: Vec<&str> = all.iter().map(|r| r.input.as_str()).collect();
    inputs.sort_unstable();
    inputs.dedup();

    let named = |c: &[f64]| airs.iter().map(|a| a.to_string()).zip(c.iter().copied()).collect();
    Ok(Fit {
        call_ns: BTreeMap::new(),
        exec_const_s: ce[0],
        execution_kept,
        call_scale,
        operation_ns,
        phase1_const_s: c1[0],
        exec_ratio: c1[1],
        keccakf_saving_s: fit_kappa.then_some(c1[2]),
        main_during_emulation_saving_s: fit_eta.then_some(c1[3]),
        phase1_cost_s: named(&c1[4..]),
        phase2_const_s: c2[0],
        lacks_keccakf_or_main_s: fit_pi.then_some(c2[1]),
        recursive_batch_s: fitted_batched
            .iter()
            .map(|a| a.to_string())
            .zip(c2[2..free2].iter().copied())
            .collect(),
        phase2_cost_s: named(&c2[free2..]),
        phase1_sigma_s: within_job_sigma(corpora, &e1, options.sigma_workers),
        phase2_sigma_s: within_job_sigma(corpora, &e2, options.sigma_workers),
        final_proof_s: Vec::new(),
        recursive2_s: None,
        coordinator_overhead_s: None,
        errors,
        inputs: inputs.len(),
        fitted_terms: [
            xe[0].len(),
            2 + fit_kappa as usize + fit_eta as usize + airs.len(),
            1 + fit_pi as usize + fitted_batched.len() + airs.len(),
        ],
        cpu_fallback_measurements: 0,
        std_instances: BTreeMap::new(),
        compute_units_per_worker: 0,
        aggregation_arity: 0,
        distribution_weights: BTreeMap::new(),
        recursive1_batch_sizes: BTreeMap::new(),
        recursive2_mb: 0.0,
        weight_costs: BTreeMap::new(),
        reweighted: Vec::new(),
        setup: String::new(),
        cpu: String::new(),
        gpu: String::new(),
    })
}

/// The price of a call of each kind, ns: over the corpora, the time of the timed calls of the
/// kind by their number.
fn call_prices(corpora: &[Measurements]) -> BTreeMap<String, f64> {
    let mut timed: BTreeMap<&str, (u64, f64)> = BTreeMap::new();
    for (kind, t) in corpora.iter().flat_map(|c| &c.timed_calls) {
        let total = timed.entry(kind).or_default();
        *total = (total.0 + t.calls, total.1 + t.total_ns);
    }
    timed
        .into_iter()
        .filter(|(_, (calls, _))| *calls > 0)
        .map(|(kind, (calls, ns))| (kind.to_string(), ns / calls as f64))
        .collect()
}

/// The straight line through (distribution weight, cost) of the AIRs of `costs`, by least
/// squares, evaluated at `weight`; never below 0. `cost` picks the cost, ms. With fewer than two
/// distinct weights there is no line: the mean cost.
fn cost_by_weight(
    costs: &BTreeMap<String, AirCost>,
    cost: &dyn Fn(&AirCost) -> f64,
    weight: u64,
) -> f64 {
    let n = costs.len() as f64;
    let weights: Vec<f64> = costs.values().map(|c| c.distribution_weight as f64).collect();
    let values: Vec<f64> = costs.values().map(cost).collect();
    let (mean_w, mean_v) = (weights.iter().sum::<f64>() / n, values.iter().sum::<f64>() / n);
    let spread: f64 = weights.iter().map(|w| (w - mean_w) * (w - mean_w)).sum();
    if spread == 0.0 {
        return mean_v.max(0.0);
    }
    let slope =
        weights.iter().zip(&values).map(|(w, v)| (w - mean_w) * (v - mean_v)).sum::<f64>() / spread;
    (mean_v + slope * (weight as f64 - mean_w)).max(0.0)
}

/// Fits the model on the corpora (one measurement file each, with the executions of its
/// inputs); `start` gives the starting costs and what is not fitted.
pub fn fit(corpora: &[Measurements], start: &Coeffs, options: Options) -> Result<Fit> {
    let key = corpora.first().context("no measurement file")?;
    anyhow::ensure!(
        key.aggregation_arity >= 2
            && !key.distribution_weights.is_empty()
            && !key.recursive1_batch_sizes.is_empty()
            && key.compute_units_per_worker >= 1
            && key.recursive2_mb > 0.0
            && !(key.setup.is_empty() || key.cpu.is_empty() || key.gpu.is_empty()),
        "a measurement file lacks the aggregation arity, the distribution weights, the recursive1 \
         batch sizes, the compute units of a worker, the size of a recursive2 proof or where it \
         was measured (proving key, processor, GPUs): it is not a complete zisk-estimate-measure \
         output"
    );
    anyhow::ensure!(
        corpora.iter().all(|c| {
            c.aggregation_arity == key.aggregation_arity
                && c.distribution_weights == key.distribution_weights
                && c.recursive1_batch_sizes == key.recursive1_batch_sizes
                && c.recursive2_mb == key.recursive2_mb
                && c.std_instances == key.std_instances
                && c.compute_units_per_worker == key.compute_units_per_worker
                && (&c.setup, &c.cpu, &c.gpu) == (&key.setup, &key.cpu, &key.gpu)
        }),
        "the measurement files were not taken with the same proving key, on the same processor \
         and GPUs and with the same compute units"
    );
    if let Some((air, _)) = key.recursive1_batch_sizes.iter().find(|(_, size)| **size == 0) {
        anyhow::bail!("the measurement files give {air} a recursive1 batch size of 0");
    }
    // The measured jobs were placed with the weights of their key, their std tables and their
    // compute units, and proved in the recursive1 batches of their key, not the starting file's;
    // and the calls take the prices just measured.
    let call_ns = call_prices(corpora);
    let reweighted: Vec<&String> = start
        .air_costs
        .iter()
        .filter(|(air, cost)| {
            key.distribution_weights.get(*air).is_some_and(|w| *w != cost.distribution_weight)
        })
        .map(|(air, _)| air)
        .collect();
    let mut start = start.clone();
    start.execution_costs.call_ns.extend(call_ns.clone());
    start.std_instances = key.std_instances.clone();
    start.compute_units_per_worker = key.compute_units_per_worker;
    for (air, cost) in start.air_costs.iter_mut() {
        if let Some(weight) = key.distribution_weights.get(air) {
            cost.distribution_weight = *weight;
        }
        if let Some(batch_size) = key.recursive1_batch_sizes.get(air) {
            cost.recursive1_batch_size = *batch_size;
        }
    }
    // an AIR of the key the starting file lacks: the costs its weight gives, a lone instance
    // carrying its recursion
    let mut weight_costs = BTreeMap::new();
    for (air, weight) in &key.distribution_weights {
        if !start.air_costs.contains_key(air) {
            let cost = AirCost {
                phase1_ms: cost_by_weight(&start.air_costs, &|c| c.phase1_ms, *weight),
                phase2_ms: cost_by_weight(&start.air_costs, &|c| 1e3 * c.phase2_cost_s(1), *weight),
                recursive1_batch_size: key.recursive1_batch_sizes.get(air).copied().unwrap_or(1),
                recursive_batch_ms: 0.0,
                distribution_weight: *weight,
            };
            weight_costs.insert(air.clone(), cost);
        }
    }
    start.air_costs.extend(weight_costs.clone());
    let start = &start;

    let corpora_rows: Vec<Vec<Row>> = corpora
        .iter()
        .map(|corpus| rows(&corpus.worker_measurements, &corpus.executions, start))
        .collect::<Result<_>>()?;
    let mut fit = fit_rows(&corpora_rows, start, options)?;
    fit.call_ns = call_ns;
    fit.cpu_fallback_measurements =
        corpora.iter().flat_map(|c| &c.worker_measurements).filter(|m| m.mem_cpu_fallback).count();
    fit.aggregation_arity = key.aggregation_arity;
    fit.std_instances = key.std_instances.clone();
    fit.compute_units_per_worker = key.compute_units_per_worker;
    fit.distribution_weights = key.distribution_weights.clone();
    fit.recursive1_batch_sizes = key.recursive1_batch_sizes.clone();
    fit.reweighted = reweighted
        .into_iter()
        .map(|air| (air.clone(), corpora_rows.iter().flatten().filter(|r| r.owns(air)).count()))
        .collect();
    fit.weight_costs = weight_costs;
    fit.recursive2_mb = key.recursive2_mb;
    (fit.setup, fit.cpu, fit.gpu) = (key.setup.clone(), key.cpu.clone(), key.gpu.clone());

    // the one-worker jobs: their phase 3 is the final proof of their type
    let one_worker: Vec<&WorkerMeasurement> = corpora
        .iter()
        .flat_map(|c| &c.worker_measurements)
        .filter(|m| m.workers == 1 && m.phase3_duration_s.is_some() && !m.mem_cpu_fallback)
        .collect();
    for proof_type in [ProofType::Stark, ProofType::StarkMinimal] {
        let mut phase3: Vec<f64> = one_worker
            .iter()
            .filter(|m| m.proof_type == Some(proof_type))
            .filter_map(|m| m.phase3_duration_s)
            .collect();
        if !phase3.is_empty() {
            fit.final_proof_s.push((proof_type, median(&mut phase3)));
        }
    }

    let mut folds: Vec<f64> =
        corpora.iter().flat_map(|c| &c.recursive2_durations_s).copied().collect();
    if !folds.is_empty() {
        fit.recursive2_s = Some((median(&mut folds), folds.len()));
    }

    // the same jobs through a coordinator: coordinator - own prover, phase by phase
    let mut overhead: [Vec<f64>; 3] = Default::default();
    // of the same measurements: two of them may name an input alike
    for corpus in corpora {
        for job in &corpus.coordinator_jobs {
            let own = corpus.worker_measurements.iter().find(|m| {
                m.workers == 1
                    && !m.mem_cpu_fallback
                    && m.input == job.input
                    && m.proof_type == Some(job.proof_type)
            });
            if let Some((own, phase3)) = own.and_then(|m| Some((m, m.phase3_duration_s?))) {
                overhead[0].push(job.phase1_duration_s - own.phase1_duration_s);
                overhead[1].push(job.phase2_duration_s - own.phase2_duration_s);
                overhead[2].push(job.phase3_duration_s - phase3);
            }
        }
    }
    if !overhead[0].is_empty() {
        fit.coordinator_overhead_s = Some(overhead.map(|mut d| median(&mut d)));
    }
    Ok(fit)
}

impl Fit {
    /// The starting file with the fitted numbers and those of the proving key written in, the
    /// coordinator's overhead added to c1, c2 and the final proofs. What the fit did not
    /// determine keeps its starting value: the price of a call no file timed, the price of an
    /// operation and the cost of an AIR no row has, kappa, eta or pi when the rows cannot tell
    /// them from a constant, the recursive1 proof of a batched AIR no row owns twice, the costs
    /// of an AIR the starting file lacks and no row has (those its weight gives), a noise without jobs to read it from, a final proof no one-worker
    /// job produced, the recursive2 proof when no fold was timed.
    pub fn apply(&self, start: &Coeffs) -> Coeffs {
        let mut out = start.clone();
        (out.setup, out.cpu, out.gpu) = (self.setup.clone(), self.cpu.clone(), self.gpu.clone());
        out.std_instances = self.std_instances.clone();
        out.compute_units_per_worker = self.compute_units_per_worker;
        for (air, cost) in &self.weight_costs {
            out.air_costs.entry(air.clone()).or_insert_with(|| cost.clone());
        }
        for (air, cost) in out.air_costs.iter_mut() {
            if let Some(weight) = self.distribution_weights.get(air) {
                cost.distribution_weight = *weight;
            }
            if let Some(t1) = self.phase1_cost_s.get(air) {
                cost.phase1_ms = 1e3 * t1;
            }
            if let Some(t2) = self.phase2_cost_s.get(air) {
                cost.phase2_ms = 1e3 * t2;
            }
            if let Some(batch_size) = self.recursive1_batch_sizes.get(air) {
                cost.recursive1_batch_size = *batch_size;
            }
            if let Some(r) = self.recursive_batch_s.get(air) {
                cost.recursive_batch_ms = 1e3 * r;
            }
        }
        let ec = &mut out.execution_costs;
        ec.call_ns.extend(self.call_ns.clone());
        ec.const_s = self.exec_const_s;
        if let Some(call_scale) = self.call_scale {
            ec.call_scale = call_scale;
        }
        ec.operation_ns.extend(self.operation_ns.clone());
        let [overhead1, overhead2, overhead3] = self.coordinator_overhead_s.unwrap_or([0.0; 3]);
        let mc = &mut out.constants;
        mc.exec_ratio = self.exec_ratio;
        mc.phase1_const_s = self.phase1_const_s + overhead1;
        if let Some(kappa) = self.keccakf_saving_s {
            mc.keccakf_saving_s = kappa;
        }
        if let Some(eta) = self.main_during_emulation_saving_s {
            mc.main_during_emulation_saving_s = eta;
        }
        mc.phase2_const_s = self.phase2_const_s + overhead2;
        if let Some(pi) = self.lacks_keccakf_or_main_s {
            mc.lacks_keccakf_or_main_s = pi;
        }
        mc.aggregation_arity = self.aggregation_arity;
        mc.recursive2_mb = self.recursive2_mb;
        if let Some((recursive2_s, _)) = self.recursive2_s {
            mc.recursive2_s = recursive2_s;
        }
        if let Some(sigma) = self.phase1_sigma_s {
            mc.phase1_sigma_s = sigma;
        }
        if let Some(sigma) = self.phase2_sigma_s {
            mc.phase2_sigma_s = sigma;
        }
        for (proof_type, phase3) in &self.final_proof_s {
            match proof_type {
                ProofType::Stark => mc.final_stark_s = phase3 + overhead3,
                ProofType::StarkMinimal => mc.final_stark_minimal_s = phase3 + overhead3,
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::coeffs::AirCost;
    use crate::measurement::{CoordinatorJob, PlannedAir, TimedCalls};
    use crate::partition::is_std_table;

    #[test]
    fn recovers_the_numbers_that_made_the_rows() {
        // recursive1 takes two Keccakf per proof
        let mut start = Coeffs::embedded().unwrap();
        start.air_costs.get_mut("Keccakf").unwrap().recursive1_batch_size = 2;
        let (c1, rho, kappa, c2, pi) = (0.070, 1.03, 0.024, -0.050, 0.021);
        let (eta, keccakf_batch) = (0.018, 0.130);
        // the execution: a constant, the calls at 0.9 of their price, two operations (ns)
        let (exec_const, call_scale, step_ns, word_ns) = (0.050, 0.9, 0.4, 2.0);
        let truth1 = |a: &str| 1.1 * start.air_costs[a].phase1_ms / 1e3;
        let truth2 = |a: &str| 0.9 * start.air_costs[a].phase2_ms / 1e3;
        let mut rows = Vec::new();
        for i in 0..40usize {
            let plan: Vec<(String, usize)> = [
                ("Rom", 1),
                ("Main", 2 + i % 7),
                ("Keccakf", 1 + i % 4),
                ("BinaryAdd", 1 + i % 3),
                ("Arith", i % 2),
                ("Mem", 1 + i % 5),
            ]
            .iter()
            .map(|(a, n)| (a.to_string(), *n))
            .collect();
            let op_counts: BTreeMap<String, u64> = [
                ("steps", 100_000_000 + 10_000_000 * i as u64),
                ("mem_ops_words", 1_000_000 * (1 + i as u64 % 5)),
                ("keccakf", 10_000 * (i as u64 % 4)),
            ]
            .iter()
            .map(|(op, n)| (op.to_string(), *n))
            .collect();
            let exec_s = exec_const
                + call_scale * start.execution_costs.calls_s(&op_counts)
                + (step_ns * op_counts["steps"] as f64
                    + word_ns * op_counts["mem_ops_words"] as f64)
                    / 1e9;
            let airs = cost_plan(&plan, &start).unwrap();
            for workers in [1, 2, 4] {
                for load in partition(&airs, workers, 1) {
                    let mains_during_emulation = load.mains_during_emulation as f64;
                    // without the std tables: one per worker, which no fit tells from a constant
                    let instances_per_air: BTreeMap<String, usize> = load
                        .instances_per_air
                        .into_iter()
                        .filter(|(a, _)| !is_std_table(a))
                        .collect();
                    let owns = |a: &str| instances_per_air.contains_key(a);
                    let sum = |t: &dyn Fn(&str) -> f64| -> f64 {
                        instances_per_air.iter().map(|(a, n)| *n as f64 * t(a)).sum()
                    };
                    let saving = if workers >= 2 && owns("Keccakf") { kappa } else { 0.0 };
                    let lacks = if owns("Keccakf") && owns("Main") { 0.0 } else { pi };
                    let recursive1_batches: BTreeMap<String, usize> = instances_per_air
                        .get("Keccakf")
                        .map(|n| ("Keccakf".to_string(), n.div_ceil(2)))
                        .into_iter()
                        .collect();
                    let batches_s =
                        keccakf_batch * recursive1_batches.values().sum::<usize>() as f64;
                    rows.push(Row {
                        input: format!("b{i}"),
                        workers,
                        exec_s,
                        op_counts: op_counts.clone(),
                        phase1_duration_s: c1 + rho * exec_s
                            - saving
                            - eta * mains_during_emulation
                            + sum(&truth1),
                        phase2_duration_s: c2 + lacks + sum(&truth2) + batches_s,
                        instances_per_air,
                        recursive1_batches,
                        mains_during_emulation,
                    });
                }
            }
        }
        // no ridge: the rows are exact
        let exact = Options { ridge: 0.0, ..Default::default() };
        let f = fit_rows(&[rows], &start, exact).unwrap();
        let near = |a: f64, b: f64, what: &str| assert!((a - b).abs() < 1e-6, "{what}: {a} vs {b}");
        near(f.exec_const_s, exec_const, "constant of the execution");
        near(f.call_scale.unwrap(), call_scale, "scale of the calls");
        near(f.operation_ns["steps"], step_ns, "a step");
        near(f.operation_ns["mem_ops_words"], word_ns, "a word of the memory operations");
        assert_eq!(f.operation_ns.len(), 2, "the operations no row has are not fitted");
        near(f.phase1_const_s, c1, "c1");
        near(f.exec_ratio, rho, "rho");
        near(f.keccakf_saving_s.unwrap(), kappa, "kappa");
        near(f.main_during_emulation_saving_s.unwrap(), eta, "eta");
        near(f.phase2_const_s, c2, "c2");
        near(f.lacks_keccakf_or_main_s.unwrap(), pi, "pi");
        near(f.phase1_cost_s["Main"], truth1("Main"), "t1 of Main");
        near(f.phase2_cost_s["Keccakf"], truth2("Keccakf"), "t2 of Keccakf");
        near(f.recursive_batch_s["Keccakf"], keccakf_batch, "r of Keccakf");
        assert_eq!(f.recursive_batch_s.len(), 1, "only the batched AIR has a recursion cost");
        near(f.phase1_sigma_s.unwrap(), 0.0, "noise of exact rows");
        assert_eq!(f.inputs, 40);
    }

    #[test]
    fn a_cost_by_weight_is_on_the_line_of_the_others() {
        let cost = |phase2_ms: f64, distribution_weight: u64| AirCost {
            phase1_ms: 0.0,
            phase2_ms,
            recursive1_batch_size: 1,
            recursive_batch_ms: 0.0,
            distribution_weight,
        };
        // 150 ms + 10 ms per unit of weight
        let costs: BTreeMap<String, AirCost> =
            [("a", cost(170.0, 2)), ("b", cost(190.0, 4)), ("c", cost(250.0, 10))]
                .map(|(a, c)| (a.to_string(), c))
                .into();
        let at = |weight| cost_by_weight(&costs, &|c| c.phase2_ms, weight);
        assert!((at(7) - 220.0).abs() < 1e-9 && (at(0) - 150.0).abs() < 1e-9);
        // a line that would go below 0 stops there
        assert_eq!(cost_by_weight(&costs, &|c| 10.0 - c.phase2_ms, 10), 0.0);
        // one weight only: no line, the mean
        let alike: BTreeMap<String, AirCost> =
            [("a", cost(170.0, 3)), ("b", cost(190.0, 3))].map(|(a, c)| (a.to_string(), c)).into();
        assert_eq!(cost_by_weight(&alike, &|c| c.phase2_ms, 9), 180.0);
    }

    #[test]
    fn batches_on_one_line_with_the_instances_are_not_told_apart() {
        // every worker owns two instances in one batch; or none and two
        assert!(on_one_line(&[(2.0, 1.0), (2.0, 1.0)]));
        assert!(on_one_line(&[(0.0, 0.0), (2.0, 1.0), (2.0, 1.0)]));
        // batches of three: 1, 1, 2 proofs of 2, 3, 4 instances
        assert!(!on_one_line(&[(2.0, 1.0), (3.0, 1.0), (4.0, 2.0)]));
    }

    #[test]
    fn costs_follow_the_pull_and_never_come_out_negative() {
        // y = 1 + slope x: a constant and one cost, of starting value 5
        let x: Vec<Vec<f64>> = (0..10).map(|i| vec![1.0, i as f64]).collect();
        let cost = |slope: f64, lam: f64| {
            let y: Vec<f64> = x.iter().map(|r| 1.0 + slope * r[1]).collect();
            ridge_nonneg(&x, &y, 1, &[5.0], &[5.0], lam)[1]
        };
        assert!((cost(2.0, 0.0) - 2.0).abs() < 1e-6, "no pull: the cost of the rows");
        assert!((cost(2.0, 1e12) - 5.0).abs() < 1e-6, "all pull: the starting cost");
        assert!(2.0 < cost(2.0, 1.0) && cost(2.0, 1.0) < 5.0);
        assert_eq!(cost(-2.0, 0.0), 0.0);
    }

    #[test]
    fn a_term_whose_condition_holds_for_every_row_keeps_its_starting_value() {
        // one-worker jobs without a Keccakf: every row pays pi, none saves kappa; and every
        // worker computed two Mains during the emulation
        let start = Coeffs::embedded().unwrap();
        let (c1, c2, pi) = (0.070, -0.050, start.constants.lacks_keccakf_or_main_s);
        let mut start = start;
        start.constants.main_during_emulation_saving_s = 0.018;
        let eta = start.constants.main_during_emulation_saving_s;
        let rows: Vec<Row> = (0..20usize)
            .map(|i| {
                let instances_per_air: BTreeMap<String, usize> =
                    [("Rom", 1), ("Main", 2 + i % 7), ("Mem", 1 + i % 5), ("BinaryAdd", 1 + i % 3)]
                        .iter()
                        .map(|(a, n)| (a.to_string(), *n))
                        .collect();
                let sum = |phase: &dyn Fn(&AirCost) -> f64| -> f64 {
                    instances_per_air
                        .iter()
                        .map(|(a, n)| *n as f64 * phase(&start.air_costs[a]) / 1e3)
                        .sum()
                };
                Row {
                    input: format!("b{i}"),
                    workers: 1,
                    exec_s: 0.2 + 0.01 * i as f64,
                    op_counts: [("steps".to_string(), 100_000_000 + 10_000_000 * i as u64)].into(),
                    phase1_duration_s: c1 - eta * 2.0 + sum(&|c| c.phase1_ms),
                    phase2_duration_s: c2 + pi + sum(&|c| c.phase2_ms),
                    instances_per_air,
                    recursive1_batches: BTreeMap::new(),
                    mains_during_emulation: 2.0,
                }
            })
            .collect();
        let f = fit_rows(&[rows], &start, Options::default()).unwrap();
        assert!(f.keccakf_saving_s.is_none() && f.lacks_keccakf_or_main_s.is_none());
        assert!(f.main_during_emulation_saving_s.is_none());
        assert!(f.call_scale.is_none(), "no row has a call");
        assert!(f.recursive_batch_s.is_empty(), "no row owns a batched AIR");
        // eta went off the durations, not into c1
        assert!((f.phase1_const_s - c1).abs() < 1e-6, "c1: {}", f.phase1_const_s);
        // pi went off the durations, not into c2
        assert!((f.phase2_const_s - c2).abs() < 1e-6, "c2: {}", f.phase2_const_s);
        assert!(f.phase1_sigma_s.is_none(), "no job of four workers");
    }

    #[test]
    fn the_order_of_a_stored_plan_does_not_change_the_rows() {
        let start = Coeffs::embedded().unwrap();
        // two AIRs of equal weight: the planning order decides which worker gets which
        let (first, second) = ("BinaryAddLarge", "DmaPrePost");
        let weight = |air: &str| start.air_costs[air].distribution_weight;
        assert_eq!(weight(first), weight(second));
        let plan: Vec<PlannedAir> = ["Rom", "Main", first, second]
            .iter()
            .map(|a| PlannedAir { air: a.to_string(), count: 1 })
            .collect();
        let execution = |plan: Vec<PlannedAir>| InputExecution {
            input: "a".to_string(),
            op_counts: [("steps".to_string(), 1)].into(),
            plan,
        };
        let measured: Vec<WorkerMeasurement> = (0..2)
            .map(|worker| WorkerMeasurement {
                input: "a".to_string(),
                workers: 2,
                worker,
                exec_s: 0.1,
                phase1_duration_s: 1.0,
                phase2_duration_s: 2.0,
                phase3_duration_s: None,
                proof_type: None,
                mem_cpu_fallback: false,
            })
            .collect();
        let owned = |plan: Vec<PlannedAir>| -> Vec<BTreeMap<String, usize>> {
            rows(&measured, &[execution(plan)], &start)
                .unwrap()
                .into_iter()
                .map(|r| r.instances_per_air)
                .collect()
        };
        let reversed: Vec<PlannedAir> = plan.iter().rev().cloned().collect();
        let in_order = owned(plan);
        assert_ne!(in_order[0].contains_key(first), in_order[0].contains_key(second));
        assert_eq!(in_order, owned(reversed));
    }

    #[test]
    fn the_file_written_has_the_measured_the_keys_and_the_kept() {
        let start = Coeffs::embedded().unwrap();
        // a and b are fitted; the memory of c's worker fell back to the CPU; d was not measured
        let input = |name: &str, main: usize| {
            let air = |air: &str, count: usize| PlannedAir { air: air.to_string(), count };
            let plan =
                vec![air("Rom", 1), air("Main", main), air("Keccakf", 2), air("Mem", main + 1)];
            let op_counts = [("steps".to_string(), 100_000_000 * main as u64)].into();
            let input = name.to_string();
            (name.to_string(), InputExecution { input, op_counts, plan })
        };
        let inputs: BTreeMap<String, InputExecution> =
            [input("a", 2), input("b", 5), input("c", 3), input("d", 4)].into();
        // one-worker `stark` jobs; the coordinator adds 20 ms to phase 1 and 10 ms to phase 3.
        // The emulators are done at 100 ms + 0.5 ns per step
        let own = |input: &str, phase3: f64| WorkerMeasurement {
            input: input.to_string(),
            workers: 1,
            worker: 0,
            exec_s: 0.1 + 0.5 * inputs[input].op_counts["steps"] as f64 / 1e9,
            phase1_duration_s: 1.0,
            phase2_duration_s: 2.0,
            phase3_duration_s: Some(phase3),
            proof_type: Some(ProofType::Stark),
            mem_cpu_fallback: false,
        };
        let through_a_coordinator = |input: &str, phase3: f64| CoordinatorJob {
            input: input.to_string(),
            proof_type: ProofType::Stark,
            phase1_duration_s: 1.0 + 0.020,
            phase2_duration_s: 2.0,
            phase3_duration_s: phase3 + 0.010,
        };
        let mut distribution_weights: BTreeMap<String, u64> =
            start.air_costs.iter().map(|(a, c)| (a.clone(), c.distribution_weight)).collect();
        *distribution_weights.get_mut("Main").unwrap() += 1;
        // the key batches Mem in threes; the starting file does not
        let mut recursive1_batch_sizes: BTreeMap<String, usize> =
            start.air_costs.iter().map(|(a, c)| (a.clone(), c.recursive1_batch_size)).collect();
        recursive1_batch_sizes.insert("Mem".to_string(), 3);
        // the key has an AIR the starting file lacks, twice as heavy as a Main
        let main_weight = start.air_costs["Main"].distribution_weight;
        distribution_weights.insert("WideMain".to_string(), 2 * main_weight);
        let measured = Measurements {
            setup: "a key".to_string(),
            cpu: "a processor".to_string(),
            gpu: "a GPU".to_string(),
            aggregation_arity: start.constants.aggregation_arity + 1,
            distribution_weights,
            recursive1_batch_sizes,
            compute_units_per_worker: 1,
            std_instances: start.std_instances.clone(),
            recursive2_mb: 0.5,
            recursive2_durations_s: vec![0.10, 0.12, 0.11],
            executions: inputs.values().cloned().collect(),
            // a kind the starting file prices and one it does not
            timed_calls: [
                ("keccakf".to_string(), TimedCalls { calls: 1000, total_ns: 200_000.0 }),
                ("blake3".to_string(), TimedCalls { calls: 10, total_ns: 500.0 }),
            ]
            .into(),
            coordinator_jobs: vec![
                through_a_coordinator("a", 0.30),
                through_a_coordinator("b", 0.34),
            ],
            worker_measurements: vec![
                own("a", 0.30),
                own("b", 0.34),
                WorkerMeasurement { mem_cpu_fallback: true, ..own("c", 0.9) },
            ],
        };
        let f = fit(std::slice::from_ref(&measured), &start, Options::default()).unwrap();
        assert_eq!((f.inputs, f.cpu_fallback_measurements), (2, 1));

        let out = f.apply(&start);
        let (mc, kept) = (&out.constants, &start.constants);
        let near = |a: f64, b: f64, what: &str| assert!((a - b).abs() < 1e-9, "{what}: {a} vs {b}");
        let (ec, kept_ec) = (&out.execution_costs, &start.execution_costs);
        assert!((ec.const_s - 0.1).abs() < 1e-6 && (ec.operation_ns["steps"] - 0.5).abs() < 1e-6);
        near(mc.phase1_const_s, f.phase1_const_s + 0.020, "c1 with the coordinator's overhead");
        near(mc.phase2_const_s, f.phase2_const_s, "c2: the coordinator adds nothing");
        near(mc.final_stark_s, 0.32 + 0.010, "median final proof with the overhead");
        near(mc.recursive2_s, 0.11, "median of the folds");
        // the key's
        assert_eq!(mc.aggregation_arity, kept.aggregation_arity + 1);
        assert_eq!(mc.recursive2_mb, 0.5);
        let weight = |c: &Coeffs| c.air_costs["Main"].distribution_weight;
        assert_eq!(weight(&out), weight(&start) + 1);
        assert_eq!(out.air_costs["Mem"].recursive1_batch_size, 3);
        assert_eq!(out.air_costs["Main"].recursive1_batch_size, 1);
        // the AIR the starting file lacks: the costs of its weight, above those of a Main
        let (wide, main) = (&out.air_costs["WideMain"], &start.air_costs["Main"]);
        assert_eq!((wide.distribution_weight, wide.recursive1_batch_size), (2 * main_weight, 1));
        assert!(wide.phase2_ms > main.phase2_ms && wide.recursive_batch_ms == 0.0);
        assert_eq!(f.weight_costs.keys().collect::<Vec<_>>(), ["WideMain"]);
        // the AIR whose weight changed: reported, with the rows that own one (both inputs)
        assert_eq!(f.reweighted, [("Main".to_string(), 2)]);
        // not determined: the starting file's
        assert_eq!(mc.final_stark_minimal_s, kept.final_stark_minimal_s);
        assert_eq!(mc.keccakf_saving_s, kept.keccakf_saving_s);
        assert_eq!(mc.phase1_sigma_s, kept.phase1_sigma_s);
        assert_eq!(mc.send_s, kept.send_s);
        assert_eq!((ec.call_ns["keccakf"], ec.call_ns["blake3"]), (200.0, 50.0));
        assert_eq!(ec.call_ns["sha256f"], kept_ec.call_ns["sha256f"], "not timed");
        assert_eq!(ec.call_ns.len(), kept_ec.call_ns.len() + 1);
        assert_eq!(ec.call_scale, kept_ec.call_scale);
        assert_eq!(ec.operation_ns["mem_ops_words"], kept_ec.operation_ns["mem_ops_words"]);

        // one input does not determine the constant and the price of a step: both are kept
        let mut one = measured.clone();
        one.executions.retain(|e| e.input == "a");
        one.worker_measurements.retain(|m| m.input == "a");
        let kept_execution = fit(&[one], &start, Options::default()).unwrap();
        assert!(kept_execution.execution_kept && !f.execution_kept);
        assert_eq!(kept_execution.apply(&start).execution_costs.const_s, kept_ec.const_s);

        // other measurements that name their inputs alike: a job is compared with the prover
        // of its own measurements
        let mut other = measured.clone();
        other.coordinator_jobs.clear();
        other.worker_measurements.iter_mut().for_each(|m| m.phase1_duration_s += 0.5);
        let both = fit(&[other, measured.clone()], &start, Options::default()).unwrap();
        assert_eq!(both.coordinator_overhead_s, f.coordinator_overhead_s);

        // where it was measured
        assert_eq!(
            (out.setup.as_str(), out.cpu.as_str(), out.gpu.as_str()),
            ("a key", "a processor", "a GPU")
        );

        // two files: the time of the calls of both by their number
        let more = TimedCalls { calls: 3000, total_ns: 1_000_000.0 };
        let other = Measurements {
            timed_calls: [("keccakf".to_string(), more)].into(),
            ..measured.clone()
        };
        assert_eq!(call_prices(&[measured.clone(), other])["keccakf"], 300.0);

        // an incomplete file, files of two keys, files of two machines
        assert!(fit(&[Measurements::default()], &start, Options::default()).is_err());
        let other_key = Measurements { recursive2_mb: 0.6, ..measured.clone() };
        assert!(fit(&[measured.clone(), other_key], &start, Options::default()).is_err());
        let other_cpu = Measurements { cpu: "another".to_string(), ..measured.clone() };
        assert!(fit(&[measured, other_cpu], &start, Options::default()).is_err());
    }
}
