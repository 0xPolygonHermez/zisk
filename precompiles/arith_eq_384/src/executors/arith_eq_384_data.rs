use crate::{ARITH_EQ_384_CHUNKS, ARITH_EQ_384_CHUNKS_DOUBLE, ARITH_EQ_384_MAX_CEQS};

#[derive(Debug)]
pub struct ArithEq384Data {
    pub x1: [i64; ARITH_EQ_384_CHUNKS],
    pub y1: [i64; ARITH_EQ_384_CHUNKS],
    pub x2: [i64; ARITH_EQ_384_CHUNKS],
    pub y2: [i64; ARITH_EQ_384_CHUNKS],
    pub x3: [i64; ARITH_EQ_384_CHUNKS],
    pub y3: [i64; ARITH_EQ_384_CHUNKS],
    pub s: [i64; ARITH_EQ_384_CHUNKS],
    pub q0: [i64; ARITH_EQ_384_CHUNKS],
    pub q1: [i64; ARITH_EQ_384_CHUNKS],
    pub q2: [i64; ARITH_EQ_384_CHUNKS],
    pub eq: [[i64; ARITH_EQ_384_MAX_CEQS]; ARITH_EQ_384_CHUNKS_DOUBLE],
    pub cout: [[i64; ARITH_EQ_384_MAX_CEQS]; ARITH_EQ_384_CHUNKS_DOUBLE - 1],
}

impl Default for ArithEq384Data {
    fn default() -> Self {
        Self {
            x1: [0; ARITH_EQ_384_CHUNKS],
            y1: [0; ARITH_EQ_384_CHUNKS],
            x2: [0; ARITH_EQ_384_CHUNKS],
            y2: [0; ARITH_EQ_384_CHUNKS],
            x3: [0; ARITH_EQ_384_CHUNKS],
            y3: [0; ARITH_EQ_384_CHUNKS],
            s: [0; ARITH_EQ_384_CHUNKS],
            q0: [0; ARITH_EQ_384_CHUNKS],
            q1: [0; ARITH_EQ_384_CHUNKS],
            q2: [0; ARITH_EQ_384_CHUNKS],
            eq: [[0; ARITH_EQ_384_MAX_CEQS]; ARITH_EQ_384_CHUNKS_DOUBLE],
            cout: [[0; ARITH_EQ_384_MAX_CEQS]; ARITH_EQ_384_CHUNKS_DOUBLE - 1],
        }
    }
}

impl ArithEq384Data {
    /// Checks every value of the witness against the range the PIL enforces on its column: 16
    /// bits for the chunks of the operands, the results and `s`, 16 bits for the chunks of the
    /// quotients except the last one (the high safe chunk), and the shared carry range for every
    /// carry of every equation.
    #[cfg(any(test, feature = "test_data"))]
    pub fn check_ranges(&self) {
        const MAX_16_BITS: i64 = 0xFFFF;
        const MIN_CARRY: i64 = crate::ARITH_EQ_384_CARRY_MIN;
        const MAX_CARRY: i64 = crate::ARITH_EQ_384_CARRY_MAX;
        for i in 0..ARITH_EQ_384_CHUNKS {
            let chunks = [
                ("x1", self.x1[i]),
                ("y1", self.y1[i]),
                ("x2", self.x2[i]),
                ("y2", self.y2[i]),
                ("x3", self.x3[i]),
                ("y3", self.y3[i]),
                ("s", self.s[i]),
            ];
            for (name, value) in chunks {
                assert!((0..=MAX_16_BITS).contains(&value), "{name}[{i}]:{value} not in 16 bits");
            }
            let q_max = if i == ARITH_EQ_384_CHUNKS - 1 {
                crate::ARITH_EQ_384_Q_HSC_MAX
            } else {
                MAX_16_BITS
            };
            for (name, value) in [("q0", self.q0[i]), ("q1", self.q1[i]), ("q2", self.q2[i])] {
                assert!((0..=q_max).contains(&value), "{name}[{i}]:{value} not in [0,{q_max}]");
            }
        }
        for (i, couts) in self.cout.iter().enumerate() {
            for (j, &cout) in couts.iter().enumerate() {
                assert!(
                    (MIN_CARRY..=MAX_CARRY).contains(&cout),
                    "cout[{i}][{j}]:{cout} not in [{MIN_CARRY},{MAX_CARRY}]"
                );
            }
        }
    }
}
