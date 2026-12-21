#[derive(Debug, Default)]
pub struct ArithEqData {
    pub x1: [i64; 16],
    pub y1: [i64; 16],
    pub x2: [i64; 16],
    pub y2: [i64; 16],
    pub x3: [i64; 16],
    pub y3: [i64; 16],
    pub s: [i64; 16],
    pub q0: [i64; 16],
    pub q1: [i64; 16],
    pub q2: [i64; 16],
    pub eq: [[i64; 3]; 32],
    pub cout: [[i64; 3]; 31],
}

impl ArithEqData {
    /// Checks every value of the witness against the range the PIL enforces on its column: 16
    /// bits for the chunks of the operands, the results and `s`, 16 bits for the chunks of the
    /// quotients except the last one (the high safe chunk), and the shared carry range for every
    /// carry of every equation.
    #[cfg(any(test, feature = "test_data"))]
    pub fn check_ranges(&self) {
        const MAX_16_BITS: i64 = 0xFFFF;
        const MIN_CARRY: i64 = crate::ARITH_EQ_CARRY_MIN;
        const MAX_CARRY: i64 = crate::ARITH_EQ_CARRY_MAX;
        for i in 0..16 {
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
            let q_max = if i == 15 { crate::ARITH_EQ_Q_HSC_MAX } else { MAX_16_BITS };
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
