use path_clean::PathClean;
use std::path::Path;

use zisk_precomp_arith_eq::generator::{Equation, EquationConfig};

mod arith_eq_384_constants;
use arith_eq_384_constants::{
    ARITH_EQ_384_CHUNKS, ARITH_EQ_384_CHUNK_BITS, ARITH_EQ_384_ROWS_BY_OP,
};

// cargo run --release --bin arith_eq_384_generator

fn main() {
    let current_file_path = Path::new(file!());
    let current_dir = current_file_path.parent().expect("Error getting parent directory");
    let rust_code_path = current_dir.join("equations/");
    let pil_code_path = current_dir.join("../pil/equations/").clean();

    let config = EquationConfig {
        chunks: ARITH_EQ_384_CHUNKS,
        chunk_bits: ARITH_EQ_384_CHUNK_BITS,
        terms_by_clock: 2,
        clocks: ARITH_EQ_384_ROWS_BY_OP,
        ..Default::default()
    };

    // ARITH_384_MOD

    let arith_384_mod_config = EquationConfig { force_extra_clocks_zero: true, ..config };
    let mut eq = Equation::new(&arith_384_mod_config);
    eq.parse(
        "x1*y1+x2-x3-q0*y2-q1*y2*p2_384",
        &[("p2_384", "0x1000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000")],
    );

    let rust_file = rust_code_path.join("arith384_mod.rs");
    eq.generate_rust_code_to_file(
        "Arith384Mod",
        "x1,y1,x2,y2,x3,q0,q1",
        rust_file.to_str().unwrap(),
    );

    let pil_file = pil_code_path.join("arith384_mod.pil");
    eq.generate_pil_code_to_file("eq_arith384_mod", pil_file.to_str().unwrap());

    // BLS12_381

    // s - different points

    let mut eq = Equation::new(&config);
    eq.parse(
        "s*x2-s*x1-y2+y1-p*q0+p*offset",
        &[
            ("p", "0x1a0111ea397fe69a4b1ba7b6434bacd764774b84f38512bf6730d2a0f6b0f6241eabfffeb153ffffb9feffffffffaaab"),
            ("offset", "0x400000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000"),
        ],
    );

    let rust_file = rust_code_path.join("bls12_381_curve_add.rs");
    eq.generate_rust_code_to_file(
        "Bls12_381CurveAdd",
        "x1,y1,x2,y2,s,q0",
        rust_file.to_str().unwrap(),
    );

    let pil_file = pil_code_path.join("bls12_381_curve_add.pil");
    eq.generate_pil_code_to_file("eq_bls12_381_curve_add", pil_file.to_str().unwrap());

    // s - duplicate points

    let mut eq = Equation::new(&config);
    eq.parse(
        "2*s*y1-3*x1*x1+p*q0-p*offset",
        &[
            ("p", "0x1a0111ea397fe69a4b1ba7b6434bacd764774b84f38512bf6730d2a0f6b0f6241eabfffeb153ffffb9feffffffffaaab"),
            ("offset", "0x800000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000"),
        ],
    );

    let rust_file = rust_code_path.join("bls12_381_curve_dbl.rs");
    eq.generate_rust_code_to_file("Bls12_381CurveDbl", "x1,y1,s,q0", rust_file.to_str().unwrap());

    let pil_file = pil_code_path.join("bls12_381_curve_dbl.pil");
    eq.generate_pil_code_to_file("eq_bls12_381_curve_dbl", pil_file.to_str().unwrap());

    // x3

    let mut eq = Equation::new(&config);
    eq.parse(
        "s*s-x1-x2-x3-p*q1+p*offset",
        &[
            ("p", "0x1a0111ea397fe69a4b1ba7b6434bacd764774b84f38512bf6730d2a0f6b0f6241eabfffeb153ffffb9feffffffffaaab"),
            ("offset", "0x4"),
        ],
    );

    let rust_file = rust_code_path.join("bls12_381_curve_x3.rs");
    eq.generate_rust_code_to_file("Bls12_381CurveX3", "x1,x2,x3,s,q1", rust_file.to_str().unwrap());

    let pil_file = pil_code_path.join("bls12_381_curve_x3.pil");
    eq.generate_pil_code_to_file("eq_bls12_381_curve_x3", pil_file.to_str().unwrap());

    // y3

    let mut eq = Equation::new(&config);
    eq.parse(
        "s*x1-s*x3-y1-y3+p*q2-p*offset",
        &[
            ("p", "0x1a0111ea397fe69a4b1ba7b6434bacd764774b84f38512bf6730d2a0f6b0f6241eabfffeb153ffffb9feffffffffaaab"),
            ("offset", "0x400000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000"),
        ],
    );

    let rust_file = rust_code_path.join("bls12_381_curve_y3.rs");
    eq.generate_rust_code_to_file(
        "Bls12_381CurveY3",
        "x1,y1,x3,y3,s,q2",
        rust_file.to_str().unwrap(),
    );

    let pil_file = pil_code_path.join("bls12_381_curve_y3.pil");
    eq.generate_pil_code_to_file("eq_bls12_381_curve_y3", pil_file.to_str().unwrap());

    // x3 - complex addition

    let mut eq = Equation::new(&config);
    // The operands are any 384-bit values, not only canonical ones (< p), and x3, y3 are checked
    // to be canonical. The quotient q = (operands - result)/p is then never negative: it is a
    // multiple of p greater than -p, so no offset is needed. Its maximum is (2*(2^384-1))/p = 19.
    eq.parse(
        "x1+x2-x3-p*q1",
        &[
            ("p", "0x1a0111ea397fe69a4b1ba7b6434bacd764774b84f38512bf6730d2a0f6b0f6241eabfffeb153ffffb9feffffffffaaab"),
        ],
    );

    let rust_file = rust_code_path.join("bls12_381_complex_add_x3.rs");
    eq.generate_rust_code_to_file(
        "Bls12_381ComplexAddX3",
        "x1,x2,x3,q1",
        rust_file.to_str().unwrap(),
    );

    let pil_file = pil_code_path.join("bls12_381_complex_add_x3.pil");
    eq.generate_pil_code_to_file("eq_bls12_381_complex_add_x3", pil_file.to_str().unwrap());

    // y3 - complex addition

    let mut eq = Equation::new(&config);
    // The operands are any 384-bit values, not only canonical ones (< p), and x3, y3 are checked
    // to be canonical. The quotient q = (operands - result)/p is then never negative: it is a
    // multiple of p greater than -p, so no offset is needed. Its maximum is ⌊(2*(2^384-1))/p⌋ = 19.
    eq.parse(
        "y1+y2-y3-p*q2",
        &[
            ("p", "0x1a0111ea397fe69a4b1ba7b6434bacd764774b84f38512bf6730d2a0f6b0f6241eabfffeb153ffffb9feffffffffaaab"),
        ],
    );

    let rust_file = rust_code_path.join("bls12_381_complex_add_y3.rs");
    eq.generate_rust_code_to_file(
        "Bls12_381ComplexAddY3",
        "y1,y2,y3,q2",
        rust_file.to_str().unwrap(),
    );

    let pil_file = pil_code_path.join("bls12_381_complex_add_y3.pil");
    eq.generate_pil_code_to_file("eq_bls12_381_complex_add_y3", pil_file.to_str().unwrap());

    // x3 - complex subtraction

    let mut eq = Equation::new(&config);
    // The operands are any 384-bit values, not only canonical ones (< p), and x3, y3 are checked
    // to be canonical, so (x1-x2-x3)/p is in [-10, 9], because (2^384-1)/p = 9.84. The offset 9
    // keeps q = offset - (x1-x2-x3)/p in [0, 19].
    eq.parse(
        "x1-x2-x3+p*q1-p*offset",
        &[
            ("p", "0x1a0111ea397fe69a4b1ba7b6434bacd764774b84f38512bf6730d2a0f6b0f6241eabfffeb153ffffb9feffffffffaaab"),
            ("offset", "0x9"),
        ],
    );

    let rust_file = rust_code_path.join("bls12_381_complex_sub_x3.rs");
    eq.generate_rust_code_to_file(
        "Bls12_381ComplexSubX3",
        "x1,x2,x3,q1",
        rust_file.to_str().unwrap(),
    );

    let pil_file = pil_code_path.join("bls12_381_complex_sub_x3.pil");
    eq.generate_pil_code_to_file("eq_bls12_381_complex_sub_x3", pil_file.to_str().unwrap());

    // y3 - complex subtraction

    let mut eq = Equation::new(&config);
    // The operands are any 384-bit values, not only canonical ones (< p), and x3, y3 are checked
    // to be canonical, so (y1-y2-y3)/p is in [-10, 9], because (2^384-1)/p = 9.79. The offset 9
    // keeps q = offset - (y1-y2-y3)/p in [0, 19].
    eq.parse(
        "y1-y2-y3+p*q2-p*offset",
        &[
            ("p", "0x1a0111ea397fe69a4b1ba7b6434bacd764774b84f38512bf6730d2a0f6b0f6241eabfffeb153ffffb9feffffffffaaab"),
            ("offset", "0x9"),
        ],
    );

    let rust_file = rust_code_path.join("bls12_381_complex_sub_y3.rs");
    eq.generate_rust_code_to_file(
        "Bls12_381ComplexSubY3",
        "y1,y2,y3,q2",
        rust_file.to_str().unwrap(),
    );

    let pil_file = pil_code_path.join("bls12_381_complex_sub_y3.pil");
    eq.generate_pil_code_to_file("eq_bls12_381_complex_sub_y3", pil_file.to_str().unwrap());

    // x3 - complex multiplication

    let mut eq = Equation::new(&config);
    // The operands are any 384-bit values, not only canonical ones (< p), and x3 is checked to be
    // canonical, so (x1*x2-y1*y2-x3)/p is in (-2^387.3 - 1, 2^387.3], because (2^384-1)^2/p is
    // 2^387.3. The offset 2^388 keeps q = offset - (x1*x2-y1*y2-x3)/p in [0, 2^388.7), below the
    // 2^390 bound of the q range check.
    eq.parse(
        "x1*x2-y1*y2-x3+p*q1-p*offset",
        &[
            ("p", "0x1a0111ea397fe69a4b1ba7b6434bacd764774b84f38512bf6730d2a0f6b0f6241eabfffeb153ffffb9feffffffffaaab"),
            ("offset", "0x10000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000"),
        ],
    );

    let rust_file = rust_code_path.join("bls12_381_complex_mul_x3.rs");
    eq.generate_rust_code_to_file(
        "Bls12_381ComplexMulX3",
        "x1,y1,x2,y2,x3,q1",
        rust_file.to_str().unwrap(),
    );

    let pil_file = pil_code_path.join("bls12_381_complex_mul_x3.pil");
    eq.generate_pil_code_to_file("eq_bls12_381_complex_mul_x3", pil_file.to_str().unwrap());

    // y3 - complex multiplication

    let mut eq = Equation::new(&config);
    // The operands are any 384-bit values, not only canonical ones (< p), and y3 is checked to be
    // canonical. The quotient q = (y1*x2+x1*y2-y3)/p is then never negative: it is a multiple of p
    // greater than -p, so no offset is needed. Its maximum is 2*(2^384-1)^2/p = 2^388.3, below the
    // 2^390 bound of the q range check.
    eq.parse(
        "y1*x2+x1*y2-y3-p*q2",
        &[
            ("p", "0x1a0111ea397fe69a4b1ba7b6434bacd764774b84f38512bf6730d2a0f6b0f6241eabfffeb153ffffb9feffffffffaaab"),
        ],
    );

    let rust_file = rust_code_path.join("bls12_381_complex_mul_y3.rs");
    eq.generate_rust_code_to_file(
        "Bls12_381ComplexMulY3",
        "x1,y1,x2,y2,y3,q2",
        rust_file.to_str().unwrap(),
    );

    let pil_file = pil_code_path.join("bls12_381_complex_mul_y3.pil");
    eq.generate_pil_code_to_file("eq_bls12_381_complex_mul_y3", pil_file.to_str().unwrap());
}
