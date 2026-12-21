use proofman_fields::PrimeField64;

use super::{pow7, Poseidon1Constants};

fn matmul<F: PrimeField64, const W: usize>(mat: &[u64], state: &mut [F; W]) {
    let old = *state;
    for i in 0..W {
        let mut sum = old[0] * F::from_u64(mat[i]);
        for j in 1..W {
            sum += old[j] * F::from_u64(mat[j * W + i]);
        }
        state[i] = sum;
    }
}

pub fn poseidon1_hash<F: PrimeField64, P: Poseidon1Constants<W>, const W: usize>(
    input: &[F; W],
) -> [F; W] {
    let mut state = *input;

    // Initial ARC: state += C[0..W]
    for (i, s) in state.iter_mut().enumerate() {
        *s += F::from_u64(P::C[i]);
    }

    // First HALF_FULL_ROUNDS-1 full rounds with M matrix.
    for r in 0..(P::HALF_FULL_ROUNDS - 1) {
        for (i, s) in state.iter_mut().enumerate() {
            *s = pow7(*s) + F::from_u64(P::C[(r + 1) * W + i]);
        }
        matmul::<F, W>(P::M, &mut state);
    }

    // Transition full round with P matrix.
    for (i, s) in state.iter_mut().enumerate() {
        *s = pow7(*s) + F::from_u64(P::C[P::HALF_FULL_ROUNDS * W + i]);
    }
    matmul::<F, W>(P::P, &mut state);

    // 22 partial rounds with sparse S matrices.
    let partial_c_base = (P::HALF_FULL_ROUNDS + 1) * W;
    let stride = 2 * W - 1;
    for r in 0..P::N_PARTIAL_ROUNDS {
        // state[0] = pow7(state[0]) + C[partial_c_base + r]
        state[0] = pow7(state[0]) + F::from_u64(P::C[partial_c_base + r]);

        let s_base = stride * r;

        // s0 = sum_j state[j] * S[s_base + j]
        let mut s0 = state[0] * F::from_u64(P::S[s_base]);
        for (j, s) in state.iter().enumerate().skip(1) {
            s0 += *s * F::from_u64(P::S[s_base + j]);
        }

        // state[t] += state[0] * S[s_base + (W - 1) + t] for t in 1..W
        let s0_active = state[0];
        for (t, s) in state.iter_mut().enumerate().skip(1) {
            *s += s0_active * F::from_u64(P::S[s_base + (W - 1) + t]);
        }

        state[0] = s0;
    }

    // Last HALF_FULL_ROUNDS-1 full rounds with M matrix.
    let post_partial_base = (P::HALF_FULL_ROUNDS + 1) * W + P::N_PARTIAL_ROUNDS;
    for r in 0..(P::HALF_FULL_ROUNDS - 1) {
        for (i, s) in state.iter_mut().enumerate() {
            *s = pow7(*s) + F::from_u64(P::C[post_partial_base + r * W + i]);
        }
        matmul::<F, W>(P::M, &mut state);
    }

    // Final round: pow7 + M (no ARC).
    for s in state.iter_mut() {
        *s = pow7(*s);
    }
    matmul::<F, W>(P::M, &mut state);

    state
}

#[cfg(test)]
mod tests {
    use proofman_fields::Goldilocks;

    use super::*;
    use crate::poseidon_goldilocks::Poseidon1_16;

    // Ground-truth values of the C++ reference Poseidon1_seq.

    #[test]
    fn poseidon1_16_zero_input() {
        let input = [Goldilocks::new(0); 16];
        let out = poseidon1_hash::<Goldilocks, Poseidon1_16, 16>(&input);
        let expected = [
            Goldilocks::new(543339775275048841),
            Goldilocks::new(13406197515273506800),
            Goldilocks::new(16355280640120539189),
            Goldilocks::new(15188646379150690726),
            Goldilocks::new(9354230821846213963),
            Goldilocks::new(2346697939566408112),
            Goldilocks::new(7619017200564581325),
            Goldilocks::new(228656875195661331),
            Goldilocks::new(17072924943878933846),
            Goldilocks::new(9274179898046949852),
            Goldilocks::new(17957639320403343698),
            Goldilocks::new(2237659060219097400),
            Goldilocks::new(10040284204272520954),
            Goldilocks::new(14389846334735599737),
            Goldilocks::new(17768004018560868840),
            Goldilocks::new(14237542884911959017),
        ];
        assert_eq!(out, expected);
    }

    #[test]
    fn poseidon1_16_sequence_input() {
        let input: [Goldilocks; 16] = core::array::from_fn(|i| Goldilocks::new(i as u64));
        let out = poseidon1_hash::<Goldilocks, Poseidon1_16, 16>(&input);
        let expected = [
            Goldilocks::new(9350316517402464675),
            Goldilocks::new(12030202759022745826),
            Goldilocks::new(4859973758198429733),
            Goldilocks::new(15185438940901174775),
            Goldilocks::new(367739838966239011),
            Goldilocks::new(4276588024047887050),
            Goldilocks::new(1856543552381299387),
            Goldilocks::new(9084938887562314446),
            Goldilocks::new(6457218870141715263),
            Goldilocks::new(9574990127189291069),
            Goldilocks::new(13211544215836788163),
            Goldilocks::new(12635059628010643534),
            Goldilocks::new(8076414907562360476),
            Goldilocks::new(16536794806098064096),
            Goldilocks::new(6270191904161927611),
            Goldilocks::new(7308253070792633232),
        ];
        assert_eq!(out, expected);
    }
}
