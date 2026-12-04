pragma circom 2.1.0;

// The recurser aggregator: verifies two proofs of key 0 (leaves or aggregates) and folds their publics.
// Per-setup data and the user circuits come from the generated main (templates.rs):
//   ZISK_PUBLICS(), rec_rootCVadcopFinalZisk(), rec_programVKs() (one dummy row when empty),
//   NormalizeAdapter(nFree, hasIndex) and AggregateAdapter(nFree, nPublicsAgg).
// Slot 0 = is_vadcop_final_proof (1 = raw leaf, 0 = aggregator output); stripped later.

include "mux1.circom";
include "iszero.circom";

// 1 iff the two 4-limb VKs are equal (allow-list membership).
template IsEqualVK() {
    signal input a[4];
    signal input b[4];
    signal output {binary} out;

    signal {binary} eq[4];
    for (var i = 0; i < 4; i++) {
        eq[i] <== IsZero()(a[i] - b[i]);
    }
    signal {binary} eq01 <== eq[0] * eq[1];
    signal {binary} eq23 <== eq[2] * eq[3];
    out <== eq01 * eq23;
}

template RecurserAggregator(nPublics, nFree, nPrograms, normalize, programIndex, nPublicsAgg) {
    // Fold-layer publics: [0]=flag, VK at [VK_BASE..), user inputs at
    // [PUBLICS_BASE..). The output re-emits the same layout so it re-verifies
    // one fold up.
    var PROGRAM_VK_LEN = 4;
    var VK_BASE = 1;
    var PUBLICS_BASE = VK_BASE + PROGRAM_VK_LEN;  // = 5
    var OUTPUT_LEN = PUBLICS_BASE + nPublics;

    signal output aggregatedPublics[OUTPUT_LEN];

    // WARNING: proofman fills the zkin witness positionally, so declaration
    // order is a hard contract (reordering silently shears the witness).
    signal input a_sv_publics[key_nPublics(0)];
    signal input a_proof[key_proofSize(0)];
    component vA = StarkVerifierGL(0);

    signal input b_sv_publics[key_nPublics(0)];
    signal input b_proof[key_proofSize(0)];
    component vB = StarkVerifierGL(0);

    signal input freeInputsA[nFree];
    signal input freeInputsB[nFree];

    signal input rootCRecurserAgg[4];

    var rootCVadcopFinalZisk[4] = rec_rootCVadcopFinalZisk();

    // -- Extract each proof's programVK.
    signal programVK_A[4];
    signal programVK_B[4];
    for (var i = 0; i < 4; i++) {
        programVK_A[i] <== a_sv_publics[VK_BASE + i];
        programVK_B[i] <== b_sv_publics[VK_BASE + i];
    }

    // -- is_vadcop_final_proof selector (reserved slot 0).
    signal {binary} isFinalA <== a_sv_publics[0];
    signal {binary} isFinalB <== b_sv_publics[0];
    // Self-defending: enforce boolean, don't merely trust the {binary} tag.
    isFinalA * (1 - isFinalA) === 0;
    isFinalB * (1 - isFinalB) === 0;

    // -- Allow-list position of each leaf's program, for an indexed NormalizePublics
    //    (circom scopes signals to their block, hence the 0/1-wide arrays).
    var hasIndex = nPrograms > 0 && programIndex ? 1 : 0;
    signal programIndexA[hasIndex];
    signal programIndexB[hasIndex];
    if (nPrograms > 0) {
        // -- Optional leaf allow-list: a leaf whose programVK is absent makes the
        //    circuit unsatisfiable. Aggregated proofs (isFinal=0) are unaffected.
        var programVKs[nPrograms][4] = rec_programVKs();

        // Membership: isRegistered = 1 - ∏(1 - eq[k]). Product form (not Σ eq[k])
        // preserves circom 2.1's {binary} tag (addition strips it). Correct with
        // duplicates; only the allow-list index below needs unique entries (validate()).
        signal {binary} eqA[nPrograms];
        signal {binary} eqB[nPrograms];
        signal {binary} noMatchA[nPrograms];
        signal {binary} noMatchB[nPrograms];
        for (var k = 0; k < nPrograms; k++) {
            eqA[k] <== IsEqualVK()(programVK_A, programVKs[k]);
            eqB[k] <== IsEqualVK()(programVK_B, programVKs[k]);
        }
        noMatchA[0] <== 1 - eqA[0];
        noMatchB[0] <== 1 - eqB[0];
        for (var k = 1; k < nPrograms; k++) {
            noMatchA[k] <== noMatchA[k - 1] * (1 - eqA[k]);
            noMatchB[k] <== noMatchB[k - 1] * (1 - eqB[k]);
        }
        signal {binary} isRegisteredProgramA <== 1 - noMatchA[nPrograms - 1];
        signal {binary} isRegisteredProgramB <== 1 - noMatchB[nPrograms - 1];

        // Claimed leaf must be registered (else unsatisfiable).
        isFinalA * (1 - isRegisteredProgramA) === 0;
        isFinalB * (1 - isRegisteredProgramB) === 0;

        if (hasIndex) {
            // VKs are unique; 0 on an aggregate, whose programVK is its recursion domain.
            var indexA = 0;
            var indexB = 0;
            for (var k = 1; k < nPrograms; k++) {
                indexA += k * eqA[k];
                indexB += k * eqB[k];
            }
            programIndexA[0] <== isFinalA * indexA;
            programIndexB[0] <== isFinalB * indexB;
        }
    }

    vA.proof <== a_proof;
    vA.publics <== a_sv_publics;
    vB.proof <== b_proof;
    vB.publics <== b_sv_publics;

    // -- rootC: leaf (isFinal=1) -> rootCVadcopFinalZisk; aggregated (isFinal=0) -> programVK.
    vA.rootCIn <== MultiMux1(4)([programVK_A, rootCVadcopFinalZisk], isFinalA);
    vB.rootCIn <== MultiMux1(4)([programVK_B, rootCVadcopFinalZisk], isFinalB);

    // -- User publics live at [PUBLICS_BASE..).
    signal aPublics[nPublics];
    signal bPublics[nPublics];
    for (var i = 0; i < nPublics; i++) {
        aPublics[i] <== a_sv_publics[PUBLICS_BASE + i];
        bPublics[i] <== b_sv_publics[PUBLICS_BASE + i];
    }

    signal ziskPublicsA[nPublics];
    signal ziskPublicsB[nPublics];
    signal aggFreeA[nFree];
    signal aggFreeB[nFree];
    if (normalize) {
        // -- NormalizePublics runs on every leaf; aggregated proofs pass raw.
        //    ziskPublicsX = isFinalX * normX + (1 - isFinalX) * rawX.
        component normACmp = NormalizeAdapter(nFree, hasIndex);
        normACmp.publics <== aPublics;
        normACmp.free_inputs <== freeInputsA;
        if (hasIndex) { normACmp.programIndex <== programIndexA[0]; }
        signal normA[nPublics] <== normACmp.recurser_publics;
        signal normFreeOutA[nFree] <== normACmp.free_outputs;

        component normBCmp = NormalizeAdapter(nFree, hasIndex);
        normBCmp.publics <== bPublics;
        normBCmp.free_inputs <== freeInputsB;
        if (hasIndex) { normBCmp.programIndex <== programIndexB[0]; }
        signal normB[nPublics] <== normBCmp.recurser_publics;
        signal normFreeOutB[nFree] <== normBCmp.free_outputs;

        signal selNormA[nPublics];
        signal selNormB[nPublics];
        signal selRawA[nPublics];
        signal selRawB[nPublics];
        for (var i = 0; i < nPublics; i++) {
            selNormA[i] <== isFinalA * normA[i];
            selNormB[i] <== isFinalB * normB[i];
            selRawA[i] <== (1 - isFinalA) * aPublics[i];
            selRawB[i] <== (1 - isFinalB) * bPublics[i];
            ziskPublicsA[i] <== selNormA[i] + selRawA[i];
            ziskPublicsB[i] <== selNormB[i] + selRawB[i];
        }
        // -- Free-value mux, parallel to the publics mux.
        signal selFreeNormA[nFree];
        signal selFreeNormB[nFree];
        signal selFreeRawA[nFree];
        signal selFreeRawB[nFree];
        for (var i = 0; i < nFree; i++) {
            selFreeNormA[i] <== isFinalA * normFreeOutA[i];
            selFreeNormB[i] <== isFinalB * normFreeOutB[i];
            selFreeRawA[i] <== (1 - isFinalA) * freeInputsA[i];
            selFreeRawB[i] <== (1 - isFinalB) * freeInputsB[i];
            aggFreeA[i] <== selFreeNormA[i] + selFreeRawA[i];
            aggFreeB[i] <== selFreeNormB[i] + selFreeRawB[i];
        }
    } else {
        // -- No normalize configured: every proof's publics and free values pass through raw.
        ziskPublicsA <== aPublics;
        ziskPublicsB <== bPublics;
        aggFreeA <== freeInputsA;
        aggFreeB <== freeInputsB;
    }

    // -- Consistency + aggregation. AggregatePublics outputs only the used
    //    slots; the [nPublicsAgg, nPublics) tail is zero.
    signal aggPublics[nPublicsAgg] <== AggregateAdapter(nFree, nPublicsAgg)(
        ziskPublicsA, ziskPublicsB, aggFreeA, aggFreeB);

    for (var i = 0; i < nPublicsAgg; i++) {
        aggregatedPublics[PUBLICS_BASE + i] <== aggPublics[i];
    }
    for (var i = nPublicsAgg; i < nPublics; i++) {
        aggregatedPublics[PUBLICS_BASE + i] <== 0;
    }

    // -- When both proofs are aggregated, their programVKs must match.
    signal bothAggregated <== (1 - isFinalA) * (1 - isFinalB);
    for (var i = 0; i < 4; i++) {
        bothAggregated * (programVK_A[i] - programVK_B[i]) === 0;
    }

    // -- Output programVK selection (selectors mutually exclusive, sum to 1):
    //      both leaves          -> rootCRecurserAgg
    //      A aggregated         -> programVK_A
    //      A leaf, B aggregated -> programVK_B
    signal selectAgg <== isFinalA * isFinalB;
    signal selectAVK <== 1 - isFinalA;
    signal selectBVK <== isFinalA * (1 - isFinalB);

    signal aggTerm[4];
    signal aTerm[4];
    signal bTerm[4];
    for (var i = 0; i < 4; i++) {
        aggTerm[i] <== selectAgg * rootCRecurserAgg[i];
        aTerm[i]   <== selectAVK * programVK_A[i];
        bTerm[i]   <== selectBVK * programVK_B[i];
        aggregatedPublics[VK_BASE + i] <== aggTerm[i] + aTerm[i] + bTerm[i];
    }

    // -- Slot 0 = 0: an aggregator output is never a raw leaf. Must be `<==`
    //    (assign), not `===`: the signal is otherwise undriven.
    aggregatedPublics[0] <== 0;
}
