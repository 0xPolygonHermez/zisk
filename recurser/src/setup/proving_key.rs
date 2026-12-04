use std::fs;
use std::path::PathBuf;

use anyhow::{bail, Context, Result};
use serde_json::Value;

use pil2_pilout::pilout_proxy::PilOutProxy;
use pil2_stark_recurser::plonk2pil::r1cs::types::PlonkOptions;
use pil2_stark_recurser::plonk2pil::{self, PlonkResult, SetupKind};
use pil2_stark_recurser::stark2circom::{gen_stark_verifier, key_dispatch, StarkVerifierOptions};
use proofman_common::hash_family::HashFamily;
use proofman_common::proof_inputs::{proof_inputs, Origin};
use proofman_common::StarkInfo;
use pil2_stark_setup::io::fixed_cols;
use pil2_stark_setup::output::witness_gen::WitnessTracker;
use pil2_stark_setup::commands::compile_pil::{run_compile_pil, CompilePilOptions};
use pil2_stark_setup::proving_key::bctree;

use crate::artifacts::RecurserArtifacts;
use crate::templates::StarkInputBlocks;
use crate::{gen_recurser, CircomTemplates};

pub struct RecurserConfig<'a> {
    /// Where artifacts land (must differ from the proving key dir).
    pub output_dir: &'a str,
    /// Content-addressed setup id. Artifacts land under
    /// `<output_dir>/provingKey/recurser/<recurser_id>/`.
    pub recurser_id: &'a str,

    /// Hash family the recurser recurses over. Must match vadcop_final's family; read from the
    /// proving key's `globalInfo.json`.
    pub hash: HashFamily,

    /// Inner ZisK verifier's verkey (4 Goldilocks limbs). Baked into the
    /// recurser as `rootCVadcopFinalZisk`.
    pub zisk_vk: &'a [String; 4],
    pub stark_info: &'a Value,
    pub verifier_info: &'a Value,

    pub circom_templates: &'a CircomTemplates,

    pub circom_exec: &'a str,
    pub circuits_gl_path: &'a str,
    pub recurser_circuits_path: &'a str,
    pub circom_helpers_dir: &'a str,

    /// `pil2-components/lib/std/pil` (or env override). Passed to `pil2com`.
    pub std_pil_path: &'a str,
    /// PIL include path for recurser-side helpers. Passed to `pil2com`.
    pub recurser_pil_path: &'a str,
    /// vadcop_final's starkinfo.json — borrowed by `compute_const_tree`
    /// (recurser shares vadcop_final's STARK shape).
    pub vadcop_final_starkinfo_path: &'a str,
}

pub fn gen_recurser_setup(
    config: &RecurserConfig<'_>,
    witness_tracker: &WitnessTracker,
) -> Result<()> {
    let template = "recurser_aggregator";
    let verifier_name = "vadcop_final_stark.verifier.circom";
    let output_dir = PathBuf::from(config.output_dir);

    let artifacts = RecurserArtifacts::new(config.output_dir, config.recurser_id);
    let files_dir = artifacts.dir().to_path_buf();
    fs::create_dir_all(&files_dir)?;

    let circom_dir = output_dir.join("circom");
    let build_path = output_dir.join("build");
    let pil_dir = output_dir.join("pil");
    fs::create_dir_all(&circom_dir)?;
    fs::create_dir_all(&build_path)?;
    fs::create_dir_all(&pil_dir)?;

    // verkey_input=true so rootC is a signal driven by the recurser mux. The key's data and
    // ConstraintRootsAt go into the verifier file the main includes.
    {
        let rust_opts = StarkVerifierOptions {
            verkey_input: true,
            enable_input: false,
            input_challenges: false,
            fri_queries_batch_size: None,
            hash: config.hash,
        };
        let key = gen_stark_verifier(None, config.stark_info, config.verifier_info, &rust_opts)
            .context("gen_stark_verifier failed in recurser setup")?;
        let circom_src = key.circom + "\n" + &key_dispatch(&[key.data], true);
        fs::write(circom_dir.join(verifier_name), &circom_src)
            .context("Failed to write inner verifier circom")?;
    }

    fs::write(
        circom_dir.join(crate::templates::PUBLICS_HELPERS_FILENAME),
        crate::templates::PUBLICS_HELPERS_CIRCOM,
    )
    .context("Failed to write publics_helpers circom")?;

    // The two proofs are unrelated: each verifier reads its own publics and proof.
    let info = StarkInfo::try_from_value(config.stark_info)
        .context("Failed to parse vadcop_final stark_info")?;
    let (define_a, assign_a) = stark_inputs(&info, "a_sv", "vA")?;
    let (define_b, assign_b) = stark_inputs(&info, "b_sv", "vB")?;

    let stark_inputs = StarkInputBlocks {
        define_a: define_a.as_str(),
        define_b: define_b.as_str(),
        assign_a: assign_a.as_str(),
        assign_b: assign_b.as_str(),
    };

    let circom_out = circom_dir.join(format!("{}.circom", template));
    {
        let circom_src = gen_recurser(
            verifier_name,
            &config.zisk_vk[..],
            &stark_inputs,
            config.circom_templates,
        )
        .map_err(anyhow::Error::new)
        .context("gen_recurser failed")?;
        fs::write(&circom_out, &circom_src).context("Failed to write recurser circom")?;
    }

    tracing::info!("Compiling {}...", template);
    let compile_output = std::process::Command::new(config.circom_exec)
        .args([
            "--O2",
            "--r1cs",
            "--prime",
            "goldilocks",
            "--c",
            "--verbose",
            "-l",
            config.recurser_circuits_path,
            "-l",
            config.circuits_gl_path,
        ])
        .arg(circom_out.to_str().unwrap())
        .arg("-o")
        .arg(build_path.to_str().unwrap())
        .output()
        .context("Failed to execute circom for recurser setup")?;

    if !compile_output.status.success() {
        let stderr = String::from_utf8_lossy(&compile_output.stderr);
        bail!("Circom compilation failed for {}: {}", template, stderr);
    }

    tracing::info!("Copying circom files...");
    let dat_src = build_path.join(format!("{}_cpp", template)).join(format!("{}.dat", template));
    let dat_dst = files_dir.join(format!("{}.dat", template));
    if dat_src.exists() {
        fs::copy(&dat_src, &dat_dst)?;
    }

    // Fail loudly on a non-UTF-8 artifacts dir rather than passing "" (which
    // would silently misdirect the witness-library build to the cwd).
    let files_dir_str =
        files_dir.to_str().context("recurser artifacts dir path is not valid UTF-8")?;
    witness_tracker.run_witness_library_generation(
        config.output_dir,
        files_dir_str,
        template,
        template,
        config.circom_helpers_dir,
    );

    let r1cs_path = build_path.join(format!("{}.r1cs", template));
    let r1cs_data = fs::read(&r1cs_path)
        .with_context(|| format!("Failed to read R1CS: {}", r1cs_path.display()))?;

    let plonk_opts = PlonkOptions {
        airgroup_name: Some("RecurserAggregator".to_string()),
        max_constraint_degree: None,
        hash: config.hash,
        merge_copies: true,
        blake3_lanes: None,
        min_n_bits: None,
    };
    let plonk_result: PlonkResult = plonk2pil::plonk2pil(&r1cs_data, SetupKind::Aggregation, &plonk_opts)
        .context("plonk2pil failed in recurser setup")?;

    // The recurser's output proof must share vadcop_final's STARK domain so
    // it can be fed back into the next fold level (same circuit).
    let vadcop_n_bits = config
        .stark_info
        .get("starkStruct")
        .and_then(|s| s.get("nBits"))
        .and_then(|v| v.as_u64())
        .map(|n| n as usize)
        .context("vadcop_final stark_info is missing starkStruct.nBits")?;
    if plonk_result.n_bits != vadcop_n_bits {
        bail!(
            "Recurser n_bits ({}) does not match vadcop_final starkStruct.nBits ({}). \
             Reduce circuit size (fewer publics ops, smaller templates) or rebuild \
             vadcop_final with a larger nBits.",
            plonk_result.n_bits,
            vadcop_n_bits,
        );
    }

    let fixed_bin_path = build_path.join(format!("{}.fixed.bin", template));
    let fixed_info: Vec<(String, Vec<u32>, Vec<u64>)> = plonk_result
        .fixed_pols
        .iter()
        .map(|fp| (fp.name.clone(), vec![fp.index as u32], fp.values.clone()))
        .collect();
    fixed_cols::write_fixed_pols_bin(
        fixed_bin_path.to_str().unwrap(),
        &plonk_result.airgroup_name,
        &plonk_result.air_name,
        1u64 << plonk_result.n_bits,
        &fixed_info,
    )?;

    let pil_path = pil_dir.join(format!("{}.pil", template));
    fs::write(&pil_path, &plonk_result.pil_str)?;

    let exec_path = artifacts.exec_path();
    let exec_bytes: Vec<u8> = plonk_result.exec.iter().flat_map(|v| v.to_le_bytes()).collect();
    fs::write(&exec_path, &exec_bytes)?;

    // .starkinfo.json / .bin are borrowed from vadcop_final at register time;
    // only .const + .verkey.{json,bin} need to land at the recurser stem.
    let pilout_path = build_path.join(format!("{}.pilout", template));
    run_compile_pil(&CompilePilOptions {
        pil_path: pil_path.to_str().unwrap().to_string(),
        output_path: pilout_path.to_str().unwrap().to_string(),
        include_paths: vec![config.std_pil_path.to_string(), config.recurser_pil_path.to_string()],
        ..Default::default()
    })
    .context("compile_pil failed for recurser")?;

    let pilout_proxy = PilOutProxy::new(pilout_path.to_str().unwrap())
        .map_err(anyhow::Error::from_boxed)
        .context("Failed to load recurser pilout")?;
    let pilout = &pilout_proxy.pilout;
    if pilout.air_groups.is_empty() || pilout.air_groups[0].airs.is_empty() {
        bail!("recurser pilout has no AIR groups: {:?}", pilout_path);
    }
    let air = &pilout.air_groups[0].airs[0];

    let const_path = artifacts.const_path();
    let plonk_values =
        fixed_cols::reorder_plonk_pols_for_pilout(&plonk_result.fixed_pols, &pilout.symbols, 0, 0);
    fixed_cols::write_const_file(const_path.to_str().unwrap(), air, &plonk_values)
        .context("write_const_file failed for recurser_aggregator")?;

    // Compute the verkey. proofman generates the `.consttree` itself at register
    // time (its `calculate_fixed_tree` writes-or-loads the tree), so setup only
    // needs to land the verkey here.
    let verkey_json_path = artifacts.verkey_json_path();
    let const_root = bctree::compute_const_tree(
        const_path.to_str().unwrap(),
        config.vadcop_final_starkinfo_path,
        verkey_json_path.to_str().unwrap(),
    )
    .context("compute_const_tree failed for recurser_aggregator")?;
    let verkey_bin: Vec<u8> = const_root.iter().flat_map(|v| v.to_le_bytes()).collect();
    fs::write(artifacts.verkey_bin_path(), &verkey_bin)?;

    witness_tracker.await_all()?;
    Ok(())
}

/// One proof's inputs in zkin order (`<prefix>_<name>`, as proofman fills them positionally) and
/// their wiring into `component <v> = StarkVerifierGL(0)`: the publics to `.publics`, the rest
/// flattened into `.proof`.
fn stark_inputs(info: &StarkInfo, prefix: &str, v: &str) -> Result<(String, String)> {
    let (mut decl, mut wire, mut at) = (String::new(), String::new(), 0u64);
    wire += &format!("    component {v} = StarkVerifierGL(0);\n");
    for i in proof_inputs(info).map_err(anyhow::Error::msg)? {
        let shape: String = i.dims.iter().map(|d| format!("[{d}]")).collect();
        let name = format!("{prefix}_{}", i.name);
        decl += &format!("    signal input {name}{shape};\n");
        match i.origin {
            Origin::Publics => wire += &format!("    {v}.publics <== {name};\n"),
            Origin::ProofValues => bail!("the recurser verifies proofs without proof values"),
            Origin::Proof | Origin::Unread => {
                let vars: Vec<String> = (0..i.dims.len()).map(|d| format!("i{d}")).collect();
                let mut flat = String::from("0");
                for (var, d) in vars.iter().zip(&i.dims) {
                    flat = format!("({flat}) * {d} + {var}");
                }
                let idx: String = vars.iter().map(|var| format!("[{var}]")).collect();
                let mut line = format!("{v}.proof[{at} + {flat}] <== {name}{idx};");
                for (var, d) in vars.iter().zip(&i.dims).rev() {
                    line = format!("for (var {var} = 0; {var} < {d}; {var}++) {{ {line} }}");
                }
                wire += &format!("    {line}\n");
                at += i.words();
            }
        }
    }
    Ok((decl, wire))
}
