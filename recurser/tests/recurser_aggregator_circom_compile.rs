//! Circom **compile** smoke test for the generated aggregator.
//!
//! The snapshot tests only string-match the rendered output; they cannot catch a
//! declared-but-unassigned (T3001) or double-assigned (T2001) signal. This test
//! invokes `circom` on the aggregator's own body, substituting stub includes and
//! a stub verifier for the pil2 STARK tree (unavailable in a unit test) so the
//! flag/allow-list/mux/output-slot constraints compile for real.
//!
//! Skipped (not failed) when the `circom` binary is absent.

use std::fs;
use std::process::Command;

use zisk_recurser::templates::{RECURSER_AGGREGATOR_CIRCOM, RECURSER_AGGREGATOR_FILENAME};
use zisk_recurser::{gen_recurser, CircomTemplates, NormalizeCircuit};

mod common;
use common::{
    AGGREGATE_0_FREE, AGGREGATE_1_FREE, NORMALIZE_0_FREE_INDEXED, NORMALIZE_1_FREE,
    NORMALIZE_1_FREE_INDEXED,
};

/// The include filename the aggregator emits (`include "<verifier_filename>"`).
const STUB_VERIFIER_FILENAME: &str = "stub_verifier.circom";

/// One branch combination: (label, normalize, aggregate body, n_free, allow-list).
type BranchCase = (&'static str, Option<NormalizeCircuit>, &'static str, usize, Vec<[String; 4]>);

/// Stub STARK verifier with the key data the aggregator reads: `StarkVerifierGL(0)` with
/// `publics[key_nPublics(0)]`, a one-word `proof` and a `rootCIn[4]` driven by its rootC mux.
const STUB_VERIFIER: &str = r#"pragma circom 2.1.0;
function key_nPublics(k) { return 69; }
function key_proofSize(k) { return 1; }
template StarkVerifierGL(k) {
    signal input proof[key_proofSize(k)];
    signal input publics[key_nPublics(k)];
    signal input rootCIn[4];
    // Consume inputs so circom does not warn/error on unused signals.
    signal sink;
    var acc = 0;
    for (var i = 0; i < 69; i++) { acc += publics[i]; }
    for (var i = 0; i < 4; i++) { acc += rootCIn[i]; }
    sink <== acc;
    _ <== proof[0];
}"#;

/// Stub `mux1.circom`: a real, sound linear MultiMux1 (sel in {0,1}).
const STUB_MUX1: &str = r#"pragma circom 2.1.0;
// Matches the aggregator's call `MultiMux1(n)([choice0, choice1], s)`:
// two n-wide choices, selector s in {0,1}. Linear and genuinely sound.
template MultiMux1(n) {
    signal input c[2][n];
    signal input s;
    signal output out[n];
    for (var i = 0; i < n; i++) {
        out[i] <== (c[1][i] - c[0][i]) * s + c[0][i];
    }
}"#;

/// Stub `iszero.circom` (the allow-list membership).
const STUB_ISZERO: &str = r#"pragma circom 2.1.0;
template IsZero() {
    signal input in;
    signal output out;
    signal inv;
    inv <-- in != 0 ? 1 / in : 0;
    out <== -in * inv + 1;
    in * out === 0;
}"#;

/// Empty stub: the aggregator body calls none of its templates.
const STUB_PUBLICS_HELPERS: &str = r#"pragma circom 2.1.0;"#;

fn zisk_vk() -> [String; 4] {
    ["1".into(), "2".into(), "3".into(), "4".into()]
}

fn program_vks() -> Vec<[String; 4]> {
    vec![
        ["10".into(), "11".into(), "12".into(), "13".into()],
        ["20".into(), "21".into(), "22".into(), "23".into()],
    ]
}

/// True if a `circom` binary is on PATH.
fn circom_available() -> bool {
    Command::new("circom").arg("--version").output().map(|o| o.status.success()).unwrap_or(false)
}

/// Render the aggregator, drop it plus stub includes into a fresh temp dir, and
/// run `circom --r1cs`. Panics with circom's stderr on a compile error.
fn assert_compiles(label: &str, templates: &CircomTemplates) {
    let out = gen_recurser(STUB_VERIFIER_FILENAME, &zisk_vk(), templates)
        .unwrap_or_else(|e| panic!("[{label}] gen_recurser failed: {e}"));

    let dir = std::env::temp_dir().join(format!("recurser_circom_compile_{label}"));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();

    fs::write(dir.join("recurser_aggregator.circom"), &out).unwrap();
    fs::write(dir.join(STUB_VERIFIER_FILENAME), STUB_VERIFIER).unwrap();
    fs::write(dir.join(RECURSER_AGGREGATOR_FILENAME), RECURSER_AGGREGATOR_CIRCOM).unwrap();
    fs::write(dir.join("mux1.circom"), STUB_MUX1).unwrap();
    fs::write(dir.join("iszero.circom"), STUB_ISZERO).unwrap();
    fs::write(dir.join("publics_helpers.circom"), STUB_PUBLICS_HELPERS).unwrap();

    let output = Command::new("circom")
        .args(["--r1cs", "--prime", "goldilocks", "-l"])
        .arg(&dir)
        .arg(dir.join("recurser_aggregator.circom"))
        .arg("-o")
        .arg(&dir)
        .output()
        .expect("failed to spawn circom");

    let _ = fs::remove_dir_all(&dir);

    assert!(
        output.status.success(),
        "[{label}] circom compilation failed:\n{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );
}

/// Compile every structural branch combination of the template, guarding each
/// against unassigned / double-assigned signals.
#[test]
fn aggregator_circom_compiles_all_branches() {
    if !circom_available() {
        eprintln!("skipping: circom binary not found on PATH");
        return;
    }

    let cases: Vec<BranchCase> = vec![
        ("plain", None, AGGREGATE_0_FREE, 0, vec![]),
        ("nfree1", None, AGGREGATE_1_FREE, 1, vec![]),
        (
            "normalize_nfree1",
            Some(NormalizeCircuit { body: NORMALIZE_1_FREE.to_string() }),
            AGGREGATE_1_FREE,
            1,
            vec![],
        ),
        ("allowlist", None, AGGREGATE_0_FREE, 0, program_vks()),
        (
            "allowlist_normalize_nfree1",
            Some(NormalizeCircuit { body: NORMALIZE_1_FREE_INDEXED.to_string() }),
            AGGREGATE_1_FREE,
            1,
            program_vks(),
        ),
        (
            "allowlist1_indexed_normalize_nfree1",
            Some(NormalizeCircuit { body: NORMALIZE_1_FREE_INDEXED.to_string() }),
            AGGREGATE_1_FREE,
            1,
            program_vks()[..1].to_vec(),
        ),
        (
            "allowlist_normalize_nfree0",
            Some(NormalizeCircuit { body: NORMALIZE_0_FREE_INDEXED.to_string() }),
            AGGREGATE_0_FREE,
            0,
            program_vks(),
        ),
    ];

    for (label, normalize, aggregate, n_free, vks) in cases {
        let templates = CircomTemplates {
            normalize,
            aggregate_publics: aggregate.to_string(),
            n_free,
            n_publics_agg: zisk_recurser::templates::ZISK_PUBLICS,
            program_vks: vks,
        };
        assert_compiles(label, &templates);
    }
}

/// True if `cmd` can be spawned (snarkjs exits non-zero on `--version`).
fn tool_available(cmd: &str) -> bool {
    Command::new(cmd).arg("--version").output().is_ok()
}

/// The leaf's allow-list position reaches NormalizePublics: the indexed normalize adds it to
/// user public 0, and AggregatePublics passes A's normalized publics to the output.
#[test]
fn program_index_is_the_leafs_allow_list_position() {
    if !circom_available() || !tool_available("node") || !tool_available("snarkjs") {
        eprintln!("skipping: circom, node or snarkjs not found on PATH");
        return;
    }
    let vks: Vec<[String; 4]> = (0..3)
        .map(|k| {
            [10 * (k + 1), 10 * (k + 1) + 1, 10 * (k + 1) + 2, 10 * (k + 1) + 3]
                .map(|v| v.to_string())
        })
        .collect();
    let templates = CircomTemplates {
        normalize: Some(NormalizeCircuit { body: NORMALIZE_0_FREE_INDEXED.to_string() }),
        aggregate_publics: AGGREGATE_0_FREE.to_string(),
        n_free: 0,
        n_publics_agg: zisk_recurser::templates::ZISK_PUBLICS,
        program_vks: vks.clone(),
    };
    let out = gen_recurser(STUB_VERIFIER_FILENAME, &zisk_vk(), &templates).unwrap();

    let dir = std::env::temp_dir().join(format!("recurser_program_index_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("agg.circom"), &out).unwrap();
    fs::write(dir.join(STUB_VERIFIER_FILENAME), STUB_VERIFIER).unwrap();
    fs::write(dir.join(RECURSER_AGGREGATOR_FILENAME), RECURSER_AGGREGATOR_CIRCOM).unwrap();
    fs::write(dir.join("mux1.circom"), STUB_MUX1).unwrap();
    fs::write(dir.join("iszero.circom"), STUB_ISZERO).unwrap();
    fs::write(dir.join("publics_helpers.circom"), STUB_PUBLICS_HELPERS).unwrap();
    let compiled = Command::new("circom")
        .args(["--wasm", "--sym", "--prime", "goldilocks", "-l"])
        .arg(&dir)
        .arg(dir.join("agg.circom"))
        .arg("-o")
        .arg(&dir)
        .output()
        .unwrap();
    assert!(compiled.status.success(), "{}", String::from_utf8_lossy(&compiled.stderr));
    // The witness index of each named signal of the main component.
    let sym = fs::read_to_string(dir.join("agg.sym")).unwrap();
    let signal = |name: &str| -> usize {
        sym.lines()
            .find_map(|l| {
                let f: Vec<&str> = l.split(',').collect();
                (f.get(3) == Some(&format!("main.{name}").as_str())).then(|| f[1].parse().unwrap())
            })
            .unwrap_or_else(|| panic!("no signal main.{name}"))
    };
    let witness_of = |input: serde_json::Value| -> Vec<String> {
        fs::write(dir.join("in.json"), input.to_string()).unwrap();
        let witness = Command::new("node")
            .arg(dir.join("agg_js/generate_witness.js"))
            .arg(dir.join("agg_js/agg.wasm"))
            .arg(dir.join("in.json"))
            .arg(dir.join("w.wtns"))
            .output()
            .unwrap();
        assert!(witness.status.success(), "{}", String::from_utf8_lossy(&witness.stderr));
        let export = Command::new("snarkjs")
            .arg("wej")
            .arg(dir.join("w.wtns"))
            .arg(dir.join("w.json"))
            .output()
            .unwrap();
        assert!(export.status.success());
        serde_json::from_str(&fs::read_to_string(dir.join("w.json")).unwrap()).unwrap()
    };

    // A leaf's publics: flag 1, its program VK, user public 0 = 1000.
    let leaf = |k: usize| -> Vec<String> {
        let mut p = vec!["0".to_string(); 69];
        p[0] = "1".into();
        p[1..5].clone_from_slice(&vks[k]);
        p[5] = "1000".into();
        p
    };
    for k in 0..3 {
        let w = witness_of(
            serde_json::json!({ "a_sv_publics": leaf(k), "b_sv_publics": leaf(1), "rootCRecurserAgg": ["9", "9", "9", "9"], "a_proof": ["0"], "b_proof": ["0"] }),
        );
        // Witness 0 is the constant 1; the main outputs follow, aggregatedPublics[5] is user public 0.
        assert_eq!(w[1 + 5], (1000 + k).to_string(), "leaf of allow-list program {k}");
    }

    // An aggregate's programVK is its recursion domain. Even one equal to a listed program's
    // VK gets index 0, as the builder documents: its normalize output is discarded.
    let mut aggregate = leaf(2);
    aggregate[0] = "0".into();
    let w = witness_of(
        serde_json::json!({ "a_sv_publics": aggregate, "b_sv_publics": leaf(1), "rootCRecurserAgg": ["9", "9", "9", "9"], "a_proof": ["0"], "b_proof": ["0"] }),
    );
    assert_eq!(w[signal("programIndexA[0]")], "0", "an aggregate's program index");
    assert_eq!(w[signal("programIndexB[0]")], "1", "the leaf's program index");
    let _ = fs::remove_dir_all(&dir);
}
