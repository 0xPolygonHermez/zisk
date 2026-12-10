//! `zisk-estimate-fit`: the coefficients of the model from measurements.
//!
//!   zisk-estimate-measure -e <elf> -i <dir> -k <key> -g --out measured.json
//!   zisk-estimate-fit --measurements measured.json --out coeffs.json
//!
//! A measurement file is all the fit reads of the measured jobs: what a worker took and the
//! execution of each input on the op-counts emulator. The rows of every `--measurements` file
//! weigh the same. Each number of the
//! file written is fitted, measured, read from the proving key (the measurement files carry it)
//! or given here; what is none of them keeps its starting value and is listed.

use anyhow::Result;
use clap::Parser;
use std::path::PathBuf;
use zisk_estimator::coeffs::Coeffs;
use zisk_estimator::files::{read_json, write_json};
use zisk_estimator::fit::{fit, Options};
use zisk_estimator::measurement::Measurements;

#[derive(Parser)]
#[command(
    name = "zisk-estimate-fit",
    version,
    about = "Fit the coefficients of the proof-time model from measurements"
)]
struct Args {
    /// `zisk-estimate-measure --out` files
    #[arg(long, required = true)]
    measurements: Vec<PathBuf>,

    /// Starting coefficient file: the costs the fit is pulled towards and everything it does
    /// not fit. Defaults to the embedded one.
    #[arg(long)]
    coeffs: Option<PathBuf>,

    /// Strength of the pull towards the starting costs, above 0: without it a cost the rows do
    /// not determine has no value
    #[arg(long, default_value_t = 1.0, value_parser = positive)]
    ridge: f64,

    /// Job size whose workers give the noise of each phase
    #[arg(long, default_value_t = 4)]
    sigma_workers: usize,

    /// Link between the coordinator and the workers of the cluster the file is for, MB/s; 0 = no
    /// delivery and no hop. Defaults to the starting coefficient file's
    #[arg(long)]
    link_mb_per_s: Option<f64>,

    /// Replays of the fold scheduler the estimator averages into phase 3 (W >= 3). Defaults to
    /// the starting coefficient file's
    #[arg(long)]
    fold_replays: Option<usize>,

    /// Where the fitted coefficient file goes
    #[arg(long)]
    out: PathBuf,
}

/// Rows below which the pull decides the cost of an AIR more than the measurements do.
const THIN_ROWS: usize = 50;

/// Inputs the execution needs beyond its fitted terms before its regression is worth reading.
const EXECUTION_INPUTS_MARGIN: usize = 3;

/// A number above 0, as `--ridge` takes it.
fn positive(value: &str) -> Result<f64, String> {
    match value.parse::<f64>() {
        Ok(number) if number > 0.0 && number.is_finite() => Ok(number),
        _ => Err("not a number above 0".to_string()),
    }
}

fn main() -> Result<()> {
    let args = Args::parse();
    let start = match &args.coeffs {
        Some(p) => Coeffs::from_file(p)?,
        None => Coeffs::embedded()?,
    };
    let corpora: Vec<Measurements> =
        args.measurements.iter().map(|p| read_json(p)).collect::<Result<_>>()?;

    let options = Options { ridge: args.ridge, sigma_workers: args.sigma_workers };
    let f = fit(&corpora, &start, options)?;
    let mut coeffs = f.apply(&start);
    // the starting table as the fit completed it: with the AIRs the file lacks
    let mut start = start;
    start.air_costs.extend(f.weight_costs.clone());
    if let Some(link) = args.link_mb_per_s {
        anyhow::ensure!(link >= 0.0, "--link-mb-per-s is negative");
        coeffs.constants.link_mb_per_s = link;
    }
    if let Some(fold_replays) = args.fold_replays {
        coeffs.constants.fold_replays = fold_replays;
    }
    let rows: usize = f.errors.iter().map(|e| e.rows).sum();
    coeffs.note = format!(
        "Fitted by zisk-estimate-fit on {rows} measured workers of {} inputs; what the fit does \
         not determine comes from its starting coefficient file ({}).",
        f.inputs, start.setup
    );

    let sigma = |s: Option<f64>| match s {
        Some(s) => format!("{:.1} ms", 1e3 * s),
        None => format!("kept (no job of {} workers)", args.sigma_workers),
    };
    let on_condition = |fitted: Option<f64>, starting: f64| match fitted {
        Some(t) => format!("{:.1} ms", 1e3 * t),
        None => {
            format!("{:.1} ms (kept: the rows do not tell it apart)", 1e3 * starting)
        }
    };
    // The report, by where each number comes from: fitted, measured, read, given or kept
    let ec = &coeffs.execution_costs;
    println!("FITTED on {rows} measured workers of {} inputs", f.inputs);
    println!(
        "  execution: constant {:.1} ms, call scale {}",
        1e3 * f.exec_const_s,
        match f.call_scale {
            Some(scale) => format!("{scale:.4}"),
            None => format!("{:.4} (kept: no row has a call with a price)", ec.call_scale),
        }
    );
    let prices: Vec<String> =
        f.operation_ns.iter().map(|(op, ns)| format!("{op} {ns:.4}")).collect();
    println!("    ns per operation: {}", prices.join(", "));
    // The regressions of the execution have no pull, and c1, rho and c2 have none either
    if f.execution_kept {
        println!(
            "    (kept: {} measured inputs do not determine its {} terms)",
            f.inputs, f.fitted_terms[0]
        );
    } else if f.inputs < f.fitted_terms[0] + EXECUTION_INPUTS_MARGIN {
        println!(
            "    WARNING: {} measured inputs for its {} terms: not to be trusted",
            f.inputs, f.fitted_terms[0]
        );
    }
    let few_rows = |terms: usize| {
        if rows <= terms {
            println!(
                "    WARNING: {rows} measured workers for its {terms} terms: its constants are \
                 not to be trusted"
            );
        }
    };
    println!(
        "  phase 1: c1 {:.1} ms, rho {:.4}, kappa {}, eta {}, sigma1 {}",
        1e3 * f.phase1_const_s,
        f.exec_ratio,
        on_condition(f.keccakf_saving_s, start.constants.keccakf_saving_s),
        on_condition(
            f.main_during_emulation_saving_s,
            start.constants.main_during_emulation_saving_s
        ),
        sigma(f.phase1_sigma_s)
    );
    few_rows(f.fitted_terms[1]);
    println!(
        "  phase 2: c2 {:.1} ms, pi {}, sigma2 {}",
        1e3 * f.phase2_const_s,
        on_condition(f.lacks_keccakf_or_main_s, start.constants.lacks_keccakf_or_main_s),
        sigma(f.phase2_sigma_s)
    );
    for (air, r) in &f.recursive_batch_s {
        println!(
            "    recursive1 proof of a batch of {air} ({} instances per proof): {:.1} ms",
            coeffs.air_costs[air].recursive1_batch_size,
            1e3 * r
        );
    }
    few_rows(f.fitted_terms[2]);
    println!(
        "  costs of an AIR that moved 3 ms or more (starting -> fitted, ms; blank where it moved \
         less):"
    );
    for (air, new) in &coeffs.air_costs {
        let old = &start.air_costs[air];
        let moved = |name: &str, old: f64, new: f64| {
            if (new - old).abs() >= 3.0 {
                format!("{name} {old:7.1} -> {new:7.1}")
            } else {
                " ".repeat(name.len() + 19)
            }
        };
        let (t1, t2) =
            (moved("t1", old.phase1_ms, new.phase1_ms), moved("t2", old.phase2_ms, new.phase2_ms));
        if !(t1.trim().is_empty() && t2.trim().is_empty()) {
            println!("{}", format!("    {air:<24} {t1}   {t2}").trim_end());
        }
    }
    let names = |airs: Vec<&String>| airs.into_iter().cloned().collect::<Vec<_>>().join(", ");
    let unmeasured: Vec<&String> =
        coeffs.air_costs.keys().filter(|air| !f.phase1_cost_s.contains_key(*air)).collect();
    if !unmeasured.is_empty() {
        println!(
            "  WARNING: no measured worker owns {}: their costs are the starting file's",
            names(unmeasured)
        );
    }
    if f.cpu_fallback_measurements > 0 {
        println!(
            "  {} measurements left out: the memory of their worker fell back to the CPU",
            f.cpu_fallback_measurements
        );
    }

    println!("MEASURED");
    if !f.call_ns.is_empty() {
        println!("  price of a call: {} kinds, timed by the emulator", f.call_ns.len());
    }
    if f.final_proof_s.is_empty() {
        println!("  final proofs: no one-worker job measured, they keep their starting values");
    }
    for (proof_type, phase3) in &f.final_proof_s {
        println!("  final proof {proof_type}: {:.1} ms", 1e3 * phase3);
    }
    match f.recursive2_s {
        Some((recursive2_s, folds)) => println!(
            "  recursive2 proof of two inputs: {:.1} ms (median of {folds} folds)",
            1e3 * recursive2_s
        ),
        None => println!(
            "  recursive2 proof of two inputs: no fold timed, it keeps its starting value, {:.1} ms",
            1e3 * start.constants.recursive2_s
        ),
    }
    match f.coordinator_overhead_s {
        Some(o) => println!(
            "  coordinator overhead: phase 1 {:+.1} ms, phase 2 {:+.1} ms, final proof {:+.1} ms \
             (inside c1, c2 and the final proofs)",
            1e3 * o[0],
            1e3 * o[1],
            1e3 * o[2]
        ),
        None => {
            println!("  coordinator overhead: no job measured through a coordinator, none added")
        }
    }

    println!("READ FROM THE PROVING KEY AND THE MEASURED JOBS");
    println!("  proving key: {}", f.setup);
    println!("  machine: {} | {}", f.cpu, f.gpu);
    println!("  aggregation arity: {}", f.aggregation_arity);
    println!("  recursive2 proof: {:.3} MB", f.recursive2_mb);
    let reweighted = coeffs
        .air_costs
        .iter()
        .filter(|(air, cost)| cost.distribution_weight != start.air_costs[*air].distribution_weight)
        .count();
    println!(
        "  distribution weights: {} AIRs ({reweighted} differ from the starting file's)",
        f.distribution_weights.len()
    );
    for (air, cost) in &f.weight_costs {
        println!(
            "    {air} is not in the starting file: it starts from the costs its weight gives, \
             t1 {:.1} ms, t2 {:.1} ms",
            cost.phase1_ms, cost.phase2_ms
        );
    }
    for (air, rows) in &f.reweighted {
        println!(
            "    the weight of {air} is not the starting file's: the AIR changed ({rows} \
             measured workers own one{})",
            if *rows < THIN_ROWS {
                "; WARNING: its costs are mostly the starting file's, fitted for the AIR as it was"
            } else {
                ""
            }
        );
    }
    let not_in_key: Vec<&String> =
        coeffs.air_costs.keys().filter(|air| !f.distribution_weights.contains_key(*air)).collect();
    if !not_in_key.is_empty() {
        println!(
            "    WARNING: the proving key has no {}: kept as in the starting file, weight included",
            names(not_in_key)
        );
    }
    let no_cost: Vec<&String> =
        f.distribution_weights.keys().filter(|air| !coeffs.air_costs.contains_key(*air)).collect();
    if !no_cost.is_empty() {
        println!(
            "    WARNING: no cost for {} of the proving key: neither measured nor in the starting \
             file; an input that plans one cannot be estimated",
            names(no_cost)
        );
    }
    println!("  compute units per worker: {}", f.compute_units_per_worker);
    let std: Vec<String> = f.std_instances.iter().map(|(air, n)| format!("{air} x{n}")).collect();
    println!(
        "  instances proofman adds to the executor's plan: {}",
        if std.is_empty() { "none".to_string() } else { std.join(", ") }
    );

    println!("GIVEN OR KEPT FROM THE STARTING FILE");
    let origin = |given: bool| if given { "given" } else { "kept" };
    println!(
        "  link: {:.1} MB/s ({})",
        coeffs.constants.link_mb_per_s,
        origin(args.link_mb_per_s.is_some())
    );
    println!(
        "  fold replays: {} ({})",
        coeffs.constants.fold_replays,
        origin(args.fold_replays.is_some())
    );
    println!(
        "  send: {:.1} ms (kept; to revise if the cluster or the size of a recursive2 proof \
         changed)",
        1e3 * coeffs.constants.send_s
    );
    let not_timed: Vec<&str> =
        ec.call_ns.keys().filter(|k| !f.call_ns.contains_key(*k)).map(String::as_str).collect();
    if f.call_ns.is_empty() {
        println!("  price of a call: kept for every kind (no measurement file timed them)");
    } else if !not_timed.is_empty() {
        println!("  price of a call, kept where not timed: {}", not_timed.join(", "));
    }
    let no_row_has: Vec<&str> = ec
        .operation_ns
        .keys()
        .filter(|op| !f.operation_ns.contains_key(*op))
        .map(String::as_str)
        .collect();
    if !no_row_has.is_empty() {
        println!("  ns per operation, kept where no row has it: {}", no_row_has.join(", "));
    }

    println!(
        "RESIDUALS ON THE FIT'S OWN ROWS (model - measured, ms: the median, then the median of \
         the absolute value)"
    );
    for e in &f.errors {
        println!(
            "  {:<28} W={:<2} rows: {:<5} execution: {:+6.1} {:5.1}   phase 1: {:+6.1} {:5.1}   \
             phase 2: {:+6.1} {:5.1}",
            args.measurements[e.corpus]
                .file_name()
                .map(|s| s.to_string_lossy())
                .unwrap_or_default(),
            e.workers,
            e.rows,
            e.exec_median_ms,
            e.exec_median_abs_ms,
            e.phase1_median_ms,
            e.phase1_median_abs_ms,
            e.phase2_median_ms,
            e.phase2_median_abs_ms
        );
    }
    write_json(&args.out, &coeffs)?;
    println!("coefficients written to: {}", args.out.display());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_ridge_that_is_not_above_zero_is_refused() {
        let args = |ridge: &str| {
            let files = ["--measurements", "m", "--out", "o"];
            Args::try_parse_from(["fit"].into_iter().chain(files).chain(["--ridge", ridge]))
        };
        assert!(args("0").is_err() && args("-1").is_err() && args("nan").is_err());
        assert_eq!(args("0.5").map(|args| args.ridge).ok(), Some(0.5));
    }
}
