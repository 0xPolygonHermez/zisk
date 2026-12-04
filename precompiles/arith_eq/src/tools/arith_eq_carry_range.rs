//! Prints the range of the `carry` columns of the arith-eq machines (ArithEq, ArithEq384 and
//! TwistedEdwards), equation by equation, and checks that the shared carry range covers it.
//!
//! cargo run --release --bin zisk-arith-eq-carry-range
//!
//! The method and the domain are described in `src/carry_range.rs`.

use std::process::ExitCode;

use zisk_precomp_arith_eq::carry_range::{machine_carry_ranges, pil_carry_range, MACHINES};
use zisk_precomp_arith_eq::{ARITH_EQ_CARRY_MAX, ARITH_EQ_CARRY_MIN};

fn main() -> ExitCode {
    println!("Arith-eq carry range");
    let (mut required_min, mut required_max) = (0i64, 0i64);
    for machine in MACHINES {
        println!("\n=== {machine} ===");
        let (mut machine_min, mut machine_max) = (0i64, 0i64);
        for range in machine_carry_ranges(machine) {
            println!(
                "  {:<26} [{:>8}, {:>8}]  at carry {:>2}/{:<2}  {}",
                range.name, range.min, range.max, range.min_at, range.max_at, range.equation
            );
            machine_min = machine_min.min(range.min);
            machine_max = machine_max.max(range.max);
        }
        println!("  {:<26} [{machine_min:>8}, {machine_max:>8}]", "machine");
        required_min = required_min.min(machine_min);
        required_max = required_max.max(machine_max);
    }

    let (pil_min, pil_max) = pil_carry_range();
    println!("\n=== shared carry range check ===");
    println!("  required : [{required_min:>8}, {required_max:>8}]");
    println!("  rust     : [{ARITH_EQ_CARRY_MIN:>8}, {ARITH_EQ_CARRY_MAX:>8}]");
    println!("  pil      : [{pil_min:>8}, {pil_max:>8}]");
    if (pil_min, pil_max) != (ARITH_EQ_CARRY_MIN, ARITH_EQ_CARRY_MAX) {
        println!("  FAIL: the PIL and Rust carry ranges differ");
        return ExitCode::FAILURE;
    }
    if required_min < ARITH_EQ_CARRY_MIN || required_max > ARITH_EQ_CARRY_MAX {
        println!("  FAIL: the carry range does not cover the required range");
        return ExitCode::FAILURE;
    }
    let rows = ARITH_EQ_CARRY_MAX - ARITH_EQ_CARRY_MIN + 1;
    let slack = rows - (required_max - required_min + 1);
    let verdict =
        if slack == 0 { "exactly tight".to_string() } else { format!("{slack} rows of slack") };
    println!("  OK, {verdict} ({rows} rows in the range check table)");
    ExitCode::SUCCESS
}
