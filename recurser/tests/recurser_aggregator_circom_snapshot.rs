//! The generated recurser main: includes, the setup's data functions, the user-circuit adapters and
//! the `RecurserAggregator` instantiation. The circuit itself is static (circom/recurser_aggregator_lib.circom);
//! its behaviour is exercised by `recurser_aggregator_circom_compile.rs`.

use zisk_recurser::{gen_recurser, CircomTemplates, NormalizeCircuit};

mod common;
use common::{
    AGGREGATE_0_FREE, AGGREGATE_1_FREE, NORMALIZE_0_FREE, NORMALIZE_0_FREE_INDEXED,
    NORMALIZE_1_FREE, NORMALIZE_1_FREE_INDEXED, NORMALIZE_1_FREE_NO_OUTPUTS,
};

fn templates() -> CircomTemplates {
    CircomTemplates {
        normalize: None,
        aggregate_publics: AGGREGATE_0_FREE.to_string(),
        n_free: 0,
        n_publics_agg: 6,
        program_vks: vec![],
    }
}

/// Two distinct 4-limb program VKs for allow-list tests.
fn program_vks() -> Vec<[String; 4]> {
    vec![
        ["10".into(), "11".into(), "12".into(), "13".into()],
        ["20".into(), "21".into(), "22".into(), "23".into()],
    ]
}

fn zisk_vk() -> [String; 4] {
    ["1".to_string(), "2".to_string(), "3".to_string(), "4".to_string()]
}

/// The main line: `RecurserAggregator(ZISK_PUBLICS(), nFree, nPrograms, normalize, programIndex, nPublicsAgg)`.
fn main_line(out: &str) -> &str {
    out.lines().find(|l| l.starts_with("component main = ")).expect("no main component")
}

// --- Test 1: the file around the user circuits ---

#[test]
fn main_includes_the_verifier_the_library_and_the_data() {
    let out = gen_recurser("zisk_final.verifier.circom", &zisk_vk(), &templates()).unwrap();
    assert!(out.starts_with("pragma circom 2.1.0;\npragma custom_templates;"), "{out}");
    let verifier = out.find("include \"zisk_final.verifier.circom\";").expect("verifier include");
    let library = out.find("include \"recurser_aggregator_lib.circom\";").expect("library include");
    assert!(verifier < library, "the verifier (StarkVerifierGL, key_*) comes first");
    assert!(out.contains("include \"publics_helpers.circom\";"));
    assert!(out.contains("function ZISK_PUBLICS() { return 64; }"));
    assert!(out.contains("function rec_rootCVadcopFinalZisk() { return [1,2,3,4]; }"));
    assert_eq!(
        main_line(&out),
        "component main = RecurserAggregator(ZISK_PUBLICS(), 0, 0, 0, 0, 6);"
    );
}

/// circom types dead branches: an empty allow-list still returns one 4-limb row.
#[test]
fn empty_allowlist_returns_one_unused_row() {
    let out = gen_recurser("v.circom", &zisk_vk(), &templates()).unwrap();
    assert!(out.contains("function rec_programVKs() { return [[0,0,0,0]]; }"), "{out}");
}

#[test]
fn allowlist_vks_are_baked_in_order() {
    let mut t = templates();
    t.program_vks = program_vks();
    let out = gen_recurser("v.circom", &zisk_vk(), &t).unwrap();
    assert!(
        out.contains("function rec_programVKs() { return [[10,11,12,13],[20,21,22,23]]; }"),
        "{out}"
    );
    assert_eq!(
        main_line(&out),
        "component main = RecurserAggregator(ZISK_PUBLICS(), 0, 2, 0, 0, 6);"
    );
}

/// A circuit's includes move to the header: circom only accepts them before any definition.
#[test]
fn body_includes_go_to_the_header() {
    let mut t = templates();
    t.aggregate_publics =
        format!("include \"hash/poseidon1/poseidon.circom\";\n{AGGREGATE_0_FREE}");
    let out = gen_recurser("v.circom", &zisk_vk(), &t).unwrap();
    let include = out.find("include \"hash/poseidon1/poseidon.circom\";").expect("include kept");
    assert!(include < out.find("function ZISK_PUBLICS()").unwrap(), "{out}");
    assert_eq!(out.matches("include \"hash/poseidon1/poseidon.circom\"").count(), 1);
}

// --- Test 2: the adapters ---

/// No normalize: the adapter passes through (it is never instantiated) and the user circuit is absent.
#[test]
fn no_normalize_adapter_passes_through() {
    let out = gen_recurser("v.circom", &zisk_vk(), &templates()).unwrap();
    assert!(out.contains("template NormalizeAdapter(nFree, hasIndex)"), "{out}");
    assert!(out.contains("recurser_publics <== publics;"), "{out}");
    assert!(!out.contains("NormalizePublics("), "{out}");
}

#[test]
fn aggregate_adapter_matches_the_free_width() {
    let out = gen_recurser("v.circom", &zisk_vk(), &templates()).unwrap();
    assert!(out.contains("out <== AggregatePublics(nPublicsAgg)(a_publics, b_publics);"), "{out}");

    let mut t = templates();
    t.aggregate_publics = AGGREGATE_1_FREE.to_string();
    t.n_free = 1;
    let out = gen_recurser("v.circom", &zisk_vk(), &t).unwrap();
    assert!(
        out.contains(
            "out <== AggregatePublics(nFree, nPublicsAgg)(a_publics, b_publics, free_a, free_b);"
        ),
        "{out}"
    );
    assert_eq!(
        main_line(&out),
        "component main = RecurserAggregator(ZISK_PUBLICS(), 1, 0, 0, 0, 6);"
    );
}

#[test]
fn normalize_adapter_matches_the_free_width() {
    let mut t = templates();
    t.normalize = Some(NormalizeCircuit { body: NORMALIZE_0_FREE.to_string() });
    let out = gen_recurser("v.circom", &zisk_vk(), &t).unwrap();
    assert!(out.contains("template NormalizePublics()"), "the user circuit is spliced in");
    assert!(out.contains("component n = NormalizePublics();"), "{out}");
    assert!(!out.contains("n.free_inputs"), "{out}");
    assert_eq!(
        main_line(&out),
        "component main = RecurserAggregator(ZISK_PUBLICS(), 0, 0, 1, 0, 6);"
    );

    t.normalize = Some(NormalizeCircuit { body: NORMALIZE_1_FREE.to_string() });
    t.aggregate_publics = AGGREGATE_1_FREE.to_string();
    t.n_free = 1;
    let out = gen_recurser("v.circom", &zisk_vk(), &t).unwrap();
    assert!(out.contains("component n = NormalizePublics(nFree);"), "{out}");
    assert!(out.contains("n.free_inputs <== free_inputs;"), "{out}");
    assert!(out.contains("free_outputs <== n.free_outputs;"), "{out}");
}

// --- Test 5: arity-mismatch and contract errors ---

/// A NormalizePublics body with 0 params but n_free=1 (requires 1 param) must error.
#[test]
fn normalize_arity_mismatch_1param_but_nfree1() {
    let templates = CircomTemplates {
        normalize: Some(NormalizeCircuit {
            body: NORMALIZE_0_FREE.to_string(), // 0-param body; n_free=1 needs NormalizePublics(nFreeInputs)
        }),
        aggregate_publics: AGGREGATE_1_FREE.to_string(), // valid: 2-param AggregatePublics(nFreeInputs, nPublicsAgg)
        n_free: 1,
        n_publics_agg: 6,
        program_vks: vec![],
    };
    let result = gen_recurser("v.circom", &zisk_vk(), &templates);
    assert!(result.is_err(), "arity mismatch (1-param body, n_free=1) must return Err");
    assert!(
        matches!(result.unwrap_err(), zisk_recurser::RecurserError::InvalidTemplates(_)),
        "error must be InvalidTemplates variant"
    );
}

/// A NormalizePublics body with 1 param but n_free=0 (requires 0 params) must error.
#[test]
fn normalize_arity_mismatch_2param_but_nfree0() {
    let templates = CircomTemplates {
        normalize: Some(NormalizeCircuit {
            body: NORMALIZE_1_FREE.to_string(), // 1-param body; n_free=0 needs NormalizePublics()
        }),
        aggregate_publics: AGGREGATE_0_FREE.to_string(), // valid: 1-param AggregatePublics(nPublicsAgg)
        n_free: 0,
        n_publics_agg: 6,
        program_vks: vec![],
    };
    let result = gen_recurser("v.circom", &zisk_vk(), &templates);
    assert!(result.is_err(), "arity mismatch (2-param body, n_free=0) must return Err");
    assert!(
        matches!(result.unwrap_err(), zisk_recurser::RecurserError::InvalidTemplates(_)),
        "error must be InvalidTemplates variant"
    );
}

/// A NormalizePublics body with correct 2-param arity but MISSING `free_outputs`
/// when n_free>0 must error (the `expect_template_arity` free_outputs contract check).
#[test]
fn normalize_missing_free_outputs_but_nfree_gt0() {
    let templates = CircomTemplates {
        normalize: Some(NormalizeCircuit {
            body: NORMALIZE_1_FREE_NO_OUTPUTS.to_string(), // 2 params, no free_outputs
        }),
        aggregate_publics: AGGREGATE_1_FREE.to_string(),
        n_free: 1,
        n_publics_agg: 6,
        program_vks: vec![],
    };
    let result = gen_recurser("v.circom", &zisk_vk(), &templates);
    assert!(result.is_err(), "NormalizePublics missing free_outputs with n_free>0 must return Err");
    assert!(
        matches!(result.unwrap_err(), zisk_recurser::RecurserError::InvalidTemplates(_)),
        "error must be InvalidTemplates variant"
    );
}

/// An AggregatePublics body with 1 param (nPublicsAgg) but n_free=1 (requires 2:
/// nFreeInputs + nPublicsAgg) must error. AggregatePublics carries a leading
/// nPublicsAgg param, so n_free=1 needs exactly two params; the 1-param body is a mismatch.
#[test]
fn aggregate_arity_mismatch_0param_but_nfree1() {
    let templates = CircomTemplates {
        normalize: None,
        aggregate_publics: AGGREGATE_0_FREE.to_string(), // 1-param body (nPublicsAgg only)
        n_free: 1,                                       // requires 2 params
        n_publics_agg: 6,
        program_vks: vec![],
    };
    let result = gen_recurser("v.circom", &zisk_vk(), &templates);
    assert!(result.is_err(), "arity mismatch (aggregate 0-param body, n_free=1) must return Err");
    assert!(
        matches!(result.unwrap_err(), zisk_recurser::RecurserError::InvalidTemplates(_)),
        "error must be InvalidTemplates variant"
    );
}

// --- Test 6: optional `programs` allow-list (in-circuit access control) ---

fn allowlist_templates(normalize: Option<&str>, n_free: usize) -> CircomTemplates {
    CircomTemplates {
        normalize: normalize.map(|body| NormalizeCircuit { body: body.to_string() }),
        aggregate_publics: if n_free > 0 { AGGREGATE_1_FREE } else { AGGREGATE_0_FREE }.to_string(),
        n_free,
        n_publics_agg: 6,
        program_vks: program_vks(),
    }
}

/// Several allowed programs: NormalizePublics learns which one produced the leaf.
#[test]
fn allowlist_with_normalize_feeds_the_program_index() {
    for (body, n_free) in [(NORMALIZE_1_FREE_INDEXED, 1), (NORMALIZE_0_FREE_INDEXED, 0)] {
        let out =
            gen_recurser("v.circom", &zisk_vk(), &allowlist_templates(Some(body), n_free)).unwrap();
        assert!(out.contains("n.programIndex <== programIndex;"), "n_free={n_free}\n{out}");
        assert!(main_line(&out).ends_with(", 2, 1, 1, 6);"), "n_free={n_free}\n{out}");
    }
}

#[test]
fn allowlist_without_normalize_has_no_program_index() {
    let out = gen_recurser("v.circom", &zisk_vk(), &allowlist_templates(None, 0)).unwrap();
    assert!(!out.contains("n.programIndex"), "{out}");
    assert!(main_line(&out).ends_with(", 2, 0, 0, 6);"), "{out}");
}

#[test]
fn allowlist_normalize_must_declare_the_program_index() {
    let err = gen_recurser("v.circom", &zisk_vk(), &allowlist_templates(Some(NORMALIZE_1_FREE), 1))
        .unwrap_err();
    assert!(err.to_string().contains("programIndex"), "{err}");
}

/// The index is a sum over the matches, so it is only well defined if every VK appears once.
#[test]
fn duplicate_program_vks_are_rejected() {
    let mut templates = allowlist_templates(None, 0);
    templates.program_vks.push(templates.program_vks[0].clone());
    let err = gen_recurser("v.circom", &zisk_vk(), &templates).unwrap_err();
    assert!(err.to_string().contains("duplicate"), "{err}");
}

/// One allowed program leaves nothing to tell apart: its normalize keeps the plain interface.
#[test]
fn single_program_allowlist_needs_no_program_index() {
    let mut templates = allowlist_templates(Some(NORMALIZE_1_FREE), 1);
    templates.program_vks.truncate(1);
    let out = gen_recurser("v.circom", &zisk_vk(), &templates).unwrap();
    assert!(!out.contains("n.programIndex"), "{out}");
    assert!(main_line(&out).ends_with(", 1, 1, 0, 6);"), "{out}");
}

/// A normalize written for an allow-list keeps working when it shrinks to one program: index 0.
#[test]
fn indexed_normalize_with_one_program_gets_index_zero() {
    let mut templates = allowlist_templates(Some(NORMALIZE_1_FREE_INDEXED), 1);
    templates.program_vks.truncate(1);
    let out = gen_recurser("v.circom", &zisk_vk(), &templates).unwrap();
    assert!(out.contains("n.programIndex <== programIndex;"), "{out}");
    assert!(main_line(&out).ends_with(", 1, 1, 1, 6);"), "{out}");
}

/// Without an allow-list there is no position to feed, so declaring one is a setup error, not a circom one.
#[test]
fn indexed_normalize_without_allowlist_is_rejected() {
    let mut templates = allowlist_templates(Some(NORMALIZE_1_FREE_INDEXED), 1);
    templates.program_vks.clear();
    let err = templates.validate().unwrap_err();
    assert!(err.to_string().contains("programIndex"), "{err}");
}

#[test]
fn validate_rejects_a_plain_normalize_with_several_programs() {
    let err = allowlist_templates(Some(NORMALIZE_1_FREE), 1).validate().unwrap_err();
    assert!(err.to_string().contains("programIndex"), "{err}");
}

/// Limbs are compared as values: "01" and "1" are the same key.
#[test]
fn duplicate_program_vks_are_compared_as_values() {
    let mut templates = allowlist_templates(None, 0);
    let mut dup = templates.program_vks[0].clone();
    dup[0] = format!("0{}", dup[0]);
    templates.program_vks.push(dup);
    let err = templates.validate().unwrap_err();
    assert!(err.to_string().contains("duplicate"), "{err}");
}
