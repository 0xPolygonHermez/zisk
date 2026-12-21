//! Range of the `carry` columns of the arith-eq machines (ArithEq, ArithEq384 and
//! TwistedEdwards), computed from their equations.
//!
//! The tests of this module check that the shared carry range (`ARITH_EQ_CARRY_MIN` and
//! `ARITH_EQ_CARRY_MAX`, here and in `pil/arith_eq_carry_range.pil`) is exactly this range, and
//! `cargo run --release --bin zisk-arith-eq-carry-range` prints it equation by equation.
//!
//! # Method
//!
//! Every machine evaluates its equations in 16-bit chunks, `eq[0..2*CHUNKS]`, and chains them:
//!
//! ```text
//! eq[0]              === carry[1] * 2^16
//! eq[k] + carry[k]   === carry[k+1] * 2^16
//! eq[last] + carry[last] === 0
//! ```
//!
//! Unrolling the chain from below and from above gives two closed forms of the same carry:
//!
//! ```text
//! carry[k+1] =  (sum_{j<=k} eq[j] * 2^(16j)) / 2^(16(k+1))
//!            = -(sum_{j>k}  eq[j] * 2^(16j)) / 2^(16(k+1))
//! ```
//!
//! Every monomial of an equation has a fixed sign and its factors (chunks and constants) are not
//! negative, so each sum is monotone in every chunk: its minimum takes the negative monomials at
//! the upper bound of their chunks and the positive ones at zero, and the other way round for the
//! maximum. Those extremes are exact over the box of chunk values, and the carry lies in the
//! intersection of the two intervals. The first form is the tight one for the low chunks and the
//! second one for the high chunks.
//!
//! # Domain
//!
//! The box is the set of witnesses the executors produce, not everything the constraints accept:
//!
//! * In the equations with a prime `p` (curve and field operations), operands, results,
//!   intermediate values and `s` are lower than `p`: the top chunk is bounded by the top chunk of
//!   `p - 1` and the others by `0xFFFF`. Alias free operands are the precondition of these
//!   operations, and the executors always produce canonical values.
//! * Their quotient is the one the offset implies, `q = offset -+ rest / p`: the top chunk (the
//!   "high safe chunk", which holds everything above the last 16-bit chunk) is bounded by the top
//!   chunk of the largest quotient those values can produce.
//! * In `arith256`, `arith256_mod` and `arith384_mod` every chunk is a free 16-bit value.
//!
//! # Keeping this in sync
//!
//! The equations, primes and offsets are read from the headers of the generated
//! `pil/equations/*.pil` of the three machines, so the result follows the generators. If the
//! required range changes, update `ARITH_EQ_CARRY_MIN`/`ARITH_EQ_CARRY_MAX` in
//! `arith_eq_constants.rs` and in `pil/arith_eq_carry_range.pil`. The three machines share the
//! range on purpose: std_range_check keeps one table per distinct range.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use num_bigint::BigInt;
use num_traits::{One, ToPrimitive, Zero};
use regex::Regex;

/// Bits of a chunk, `CHUNK_BITS` in the PIL.
const CHUNK_BITS: usize = 16;
/// Maximum value of a 16-bit chunk.
const CHUNK_MAX: u32 = 0xFFFF;
/// Maximum value of the high safe chunk of a quotient, `Q_HSC_MAX` in the PIL.
const Q_HSC_MAX: u32 = (1 << 22) - 1;

/// Machines that share the carry range, as directories of `precompiles/`.
pub const MACHINES: [&str; 3] = ["arith_eq", "arith_eq_384", "twisted_edwards"];

/// One term of an equation: `sign * constant * vars[0] * vars[1]`.
struct Monomial {
    sign: i32,
    constant: BigInt,
    vars: Vec<String>,
}

/// An equation as described by the header of its generated PIL file.
struct Equation {
    text: String,
    chunks: usize,
    monomials: Vec<Monomial>,
    prime: Option<BigInt>,
    offset: Option<BigInt>,
}

/// Carry range of an equation and the carries where it is reached.
pub struct CarryRange {
    /// Name of the equation (the stem of its generated PIL file).
    pub name: String,
    /// The equation, as its generator received it.
    pub equation: String,
    pub min: i64,
    /// Chunk the minimum carry enters.
    pub min_at: usize,
    pub max: i64,
    /// Chunk the maximum carry enters.
    pub max_at: usize,
}

fn parse_int(text: &str) -> BigInt {
    match text.strip_prefix("0x") {
        Some(hex) => BigInt::parse_bytes(hex.as_bytes(), 16),
        None => BigInt::parse_bytes(text.as_bytes(), 10),
    }
    .unwrap_or_else(|| panic!("invalid number {text}"))
}

fn parse_equation(path: &Path) -> Equation {
    let content = std::fs::read_to_string(path)
        .unwrap_or_else(|e| panic!("cannot read {}: {e}", path.display()));
    let re_equation = Regex::new(r"^// equation: (\S+)$").unwrap();
    let re_constant = Regex::new(r"^// ([A-Za-z0-9_]+): (0x[0-9A-Fa-f]+|\d+)$").unwrap();
    let re_chunks = Regex::new(r"^// chunks:(\d+)$").unwrap();
    let re_term = Regex::new(r"([+-]?)([^+-]+)").unwrap();

    let mut text = None;
    let mut chunks = None;
    let mut constants: HashMap<String, BigInt> = HashMap::new();
    // The header ends at the first line that is not a comment.
    for line in content.lines().take_while(|line| line.starts_with("//")) {
        if let Some(c) = re_equation.captures(line) {
            text = Some(c[1].to_string());
        } else if let Some(c) = re_constant.captures(line) {
            constants.insert(c[1].to_string(), parse_int(&c[2]));
        } else if let Some(c) = re_chunks.captures(line) {
            chunks = Some(c[1].parse().unwrap());
        }
    }
    let text = text.unwrap_or_else(|| panic!("no equation in {}", path.display()));
    let chunks = chunks.unwrap_or_else(|| panic!("no chunks in {}", path.display()));

    let monomials = re_term
        .captures_iter(&text)
        .map(|term| {
            let mut constant = BigInt::one();
            let mut vars = Vec::new();
            for factor in term[2].split('*') {
                if let Some(value) = constants.get(factor) {
                    constant *= value;
                } else if factor.chars().all(|c| c.is_ascii_digit()) {
                    constant *= parse_int(factor);
                } else {
                    vars.push(factor.to_string());
                }
            }
            assert!(vars.len() <= 2, "more than two variables in a term of {text}");
            Monomial { sign: if &term[1] == "-" { -1 } else { 1 }, constant, vars }
        })
        .collect();

    Equation {
        text,
        chunks,
        monomials,
        prime: constants.get("p").cloned(),
        offset: constants.get("offset").cloned(),
    }
}

/// 16-bit chunks of a constant, least significant first.
fn constant_chunks(value: &BigInt) -> Vec<u32> {
    let mask = BigInt::from(CHUNK_MAX);
    let mut value = value.clone();
    let mut chunks = Vec::new();
    while !value.is_zero() {
        chunks.push((&value & &mask).to_u32().unwrap());
        value >>= CHUNK_BITS;
    }
    chunks
}

/// Upper bound of every chunk of every variable of the equation (the lower bound is zero).
fn chunk_bounds(eq: &Equation) -> HashMap<&str, Vec<u32>> {
    let n = eq.chunks;
    let top_shift = CHUNK_BITS * (n - 1);
    let top_chunk = |value: &BigInt| (value >> top_shift).to_u32().unwrap();

    // Largest value of a variable: p - 1 in the prime equations, any n-chunk value in the others.
    let var_max = match &eq.prime {
        Some(p) => p - 1,
        None => (BigInt::one() << (CHUNK_BITS * n)) - 1,
    };
    let mut bounds: HashMap<&str, Vec<u32>> = HashMap::new();
    for var in eq.monomials.iter().flat_map(|m| m.vars.iter()) {
        let mut chunks = vec![CHUNK_MAX; n];
        chunks[n - 1] = top_chunk(&var_max);
        bounds.insert(var.as_str(), chunks);
    }

    // The quotient of a prime equation: sign * p * q + rest - sign * p * offset = 0, so
    // q = offset - sign * rest / p. Its top chunk is the high safe chunk.
    if let (Some(p), Some(offset)) = (&eq.prime, &eq.offset) {
        let is_quotient = |m: &Monomial| &m.constant == p && m.vars.len() == 1;
        let quotients: Vec<&Monomial> = eq.monomials.iter().filter(|m| is_quotient(m)).collect();
        assert!(quotients.len() == 1, "expected one p*q term in {}", eq.text);
        let quotient = quotients[0];
        let p_offset = p * offset;
        let mut rest_max = BigInt::zero();
        for m in &eq.monomials {
            let is_offset = m.vars.is_empty() && m.constant == p_offset;
            if is_quotient(m) || is_offset || m.sign == quotient.sign {
                continue;
            }
            rest_max += &m.constant * var_max.pow(m.vars.len() as u32);
        }
        let q_max: BigInt = offset + rest_max / p;
        let q_top = (q_max >> top_shift).min(BigInt::from(Q_HSC_MAX)).to_u32().unwrap();
        bounds.get_mut(quotient.vars[0].as_str()).unwrap()[n - 1] = q_top;
    }
    bounds
}

/// Range of the carries of an equation over the box of chunk values.
fn carry_range(name: String, eq: &Equation) -> CarryRange {
    let n = eq.chunks;
    // Chunks of the carry chain. The terms above it (only in the modular equations) are not part
    // of the chain: the PIL constrains them to zero one by one.
    let positions = 2 * n;
    let bounds = chunk_bounds(eq);

    // Extremes of eq[j] for every chunk j.
    let mut eq_min = vec![BigInt::zero(); positions];
    let mut eq_max = vec![BigInt::zero(); positions];
    for m in &eq.monomials {
        for (ic, &c) in constant_chunks(&m.constant).iter().enumerate() {
            if c == 0 {
                continue;
            }
            let c = BigInt::from(c);
            let mut add = |position: usize, value: BigInt, is_constant: bool| {
                if position >= positions {
                    return;
                }
                if is_constant {
                    eq_min[position] += m.sign * &value;
                    eq_max[position] += m.sign * &value;
                } else if m.sign > 0 {
                    eq_max[position] += value;
                } else {
                    eq_min[position] -= value;
                }
            };
            match m.vars.as_slice() {
                [] => add(ic, c, true),
                [a] => {
                    for (i, &ai) in bounds[a.as_str()].iter().enumerate() {
                        add(ic + i, &c * ai, false);
                    }
                }
                [a, b] => {
                    for (i, &ai) in bounds[a.as_str()].iter().enumerate() {
                        for (j, &bj) in bounds[b.as_str()].iter().enumerate() {
                            add(ic + i + j, &c * ai * bj, false);
                        }
                    }
                }
                _ => unreachable!(),
            }
        }
    }

    let weighted_sum = |values: &[BigInt], from: usize, to: usize| {
        (from..to).fold(BigInt::zero(), |acc, j| acc + (&values[j] << (CHUNK_BITS * j)))
    };
    // A shift of a BigInt rounds towards minus infinity, so `x >> s` is floor(x / 2^s) and
    // `-(-x >> s)` is ceil(x / 2^s). A carry is an integer inside the real interval.
    // Only the intersection of the two intervals is small enough for an i64.
    let floor = |value: BigInt, shift: usize| value >> shift;
    let ceil = |value: BigInt, shift: usize| -((-value) >> shift);

    let mut range =
        CarryRange { name, equation: eq.text.clone(), min: 0, min_at: 0, max: 0, max_at: 0 };
    for k in 0..positions - 1 {
        let shift = CHUNK_BITS * (k + 1);
        let low_min = weighted_sum(&eq_min, 0, k + 1);
        let low_max = weighted_sum(&eq_max, 0, k + 1);
        let high_min = weighted_sum(&eq_min, k + 1, positions);
        let high_max = weighted_sum(&eq_max, k + 1, positions);
        let min = ceil(low_min, shift).max(ceil(-high_max, shift)).to_i64().unwrap();
        let max = floor(low_max, shift).min(floor(-high_min, shift)).to_i64().unwrap();
        if min < range.min {
            (range.min, range.min_at) = (min, k + 1);
        }
        if max > range.max {
            (range.max, range.max_at) = (max, k + 1);
        }
    }
    range
}

fn precompiles_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("..")
}

/// Carry range of every equation of a machine, in the order of their file names.
pub fn machine_carry_ranges(machine: &str) -> Vec<CarryRange> {
    let dir = precompiles_dir().join(machine).join("pil/equations");
    let mut files: Vec<PathBuf> = std::fs::read_dir(&dir)
        .unwrap_or_else(|e| panic!("cannot read {}: {e}", dir.display()))
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "pil"))
        .collect();
    files.sort();
    files
        .iter()
        .map(|file| {
            let name = file.file_stem().unwrap().to_string_lossy().into_owned();
            carry_range(name, &parse_equation(file))
        })
        .collect()
}

/// Carry range the three machines need: the union of the ranges of all their equations.
pub fn required_carry_range() -> (i64, i64) {
    MACHINES
        .iter()
        .flat_map(|machine| machine_carry_ranges(machine))
        .fold((0, 0), |(min, max), range| (min.min(range.min), max.max(range.max)))
}

/// Carry range declared in `pil/arith_eq_carry_range.pil`.
pub fn pil_carry_range() -> (i64, i64) {
    let path = precompiles_dir().join("arith_eq/pil/arith_eq_carry_range.pil");
    let content = std::fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("cannot read {}: {e}", path.display()));
    let constant = |name: &str| -> i64 {
        let re = Regex::new(&format!(r"(?m)^const int {name} = (-?\d+);")).unwrap();
        let captures =
            re.captures(&content).unwrap_or_else(|| panic!("{name} not in {}", path.display()));
        captures[1].parse().unwrap()
    };
    (constant("ARITH_EQ_CARRY_MIN"), constant("ARITH_EQ_CARRY_MAX"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ARITH_EQ_CARRY_MAX, ARITH_EQ_CARRY_MIN};

    // The carry range is neither narrower than what the equations need (a valid operation could
    // not be proven) nor wider (the range check table would have rows nobody uses). If this
    // fails after changing an equation, a prime or an offset, update the constants.
    #[test]
    fn carry_range_is_the_one_the_equations_need() {
        assert_eq!(
            (ARITH_EQ_CARRY_MIN, ARITH_EQ_CARRY_MAX),
            required_carry_range(),
            "ARITH_EQ_CARRY_MIN/MAX do not match the range of the equations \
             (cargo run --release --bin zisk-arith-eq-carry-range)"
        );
    }

    #[test]
    fn pil_carry_range_matches_rust() {
        assert_eq!((ARITH_EQ_CARRY_MIN, ARITH_EQ_CARRY_MAX), pil_carry_range());
    }

    // The doubling of a 384-bit curve is the binding equation; the 256-bit machines and the
    // twisted Edwards curves stay well inside the shared range.
    #[test]
    fn bls12_381_doubling_is_the_binding_equation() {
        let ranges = machine_carry_ranges("arith_eq_384");
        let dbl = ranges.iter().find(|r| r.name == "bls12_381_curve_dbl").unwrap();
        assert_eq!((dbl.min, dbl.max), (ARITH_EQ_CARRY_MIN, ARITH_EQ_CARRY_MAX));
        assert_eq!((dbl.min_at, dbl.max_at), (23, 23));
    }
}
