//! What `zisk-estimate-measure` reads of where it measures, so that nobody has to type it: the
//! proving key as it describes itself, and the processor and the GPUs of the machine.

use anyhow::{Context, Result};
use std::collections::BTreeMap;
use std::path::Path;
use zisk_estimate::files::read_json;

/// The proving key at `proving_key`: `<name> <setup version> <hash>, verkey <key>`. The version
/// and the hash name a family of keys; the verification key of the final proof tells one key
/// from another.
pub fn setup(proving_key: &Path) -> Result<String> {
    let info_path = proving_key.join("pilout.globalInfo.json");
    let info: serde_json::Value = read_json(&info_path)?;
    let field = |name: &str| {
        info[name].as_str().with_context(|| format!("{} has no `{name}`", info_path.display()))
    };
    let (name, version, hash) = (field("name")?, field("setupVersion")?, field("hash")?);
    let verkey: [u64; 4] =
        read_json(&proving_key.join(name).join("vadcop_final").join("vadcop_final.verkey.json"))?;
    Ok(format!("{name} {version} {hash}, verkey {}", verkey.map(|w| format!("{w:016x}")).join("")))
}

/// The processor of this machine, as `/proc/cpuinfo` names it.
pub fn cpu() -> Result<String> {
    let cpuinfo = std::fs::read_to_string("/proc/cpuinfo").context("reading /proc/cpuinfo")?;
    let models = counted(cpuinfo.lines().filter_map(|line| value_of(line, "model name")));
    anyhow::ensure!(!models.is_empty(), "/proc/cpuinfo names no processor");
    // one line per logical processor: the models, not how many threads each has
    Ok(models.into_keys().collect::<Vec<_>>().join(" + "))
}

/// The GPUs of this machine, as the NVIDIA driver names them: `2 x <model>` for two alike.
pub fn gpus() -> Result<String> {
    let dir = Path::new("/proc/driver/nvidia/gpus");
    let entries = std::fs::read_dir(dir).with_context(|| format!("reading {}", dir.display()))?;
    let mut models = Vec::new();
    for entry in entries {
        let path = entry.with_context(|| format!("reading {}", dir.display()))?.path();
        let information = std::fs::read_to_string(path.join("information"))
            .with_context(|| format!("reading {}", path.display()))?;
        models.extend(information.lines().find_map(|line| value_of(line, "Model")));
    }
    anyhow::ensure!(!models.is_empty(), "{} names no GPU", dir.display());
    Ok(counted(models.into_iter())
        .into_iter()
        .map(|(model, n)| if n == 1 { model } else { format!("{n} x {model}") })
        .collect::<Vec<_>>()
        .join(" + "))
}

/// The value of a `<key> : <value>` line of a /proc file, if `line` is the one of `key`.
fn value_of(line: &str, key: &str) -> Option<String> {
    let (name, value) = line.split_once(':')?;
    (name.trim() == key).then(|| value.trim().to_string())
}

/// How many times each name appears.
fn counted(names: impl Iterator<Item = String>) -> BTreeMap<String, usize> {
    let mut count = BTreeMap::new();
    for name in names {
        *count.entry(name).or_default() += 1;
    }
    count
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn proc_lines_give_their_value() {
        let cpuinfo = "processor\t: 0\nmodel name\t: Intel(R) Core(TM) i9-14900K\nstepping\t: 1\n";
        let models: Vec<String> =
            cpuinfo.lines().filter_map(|line| value_of(line, "model name")).collect();
        assert_eq!(models, ["Intel(R) Core(TM) i9-14900K"]);
        // the NVIDIA driver pads with tabs and spaces
        assert_eq!(
            value_of("Model: \t\t NVIDIA GeForce RTX 5090", "Model").as_deref(),
            Some("NVIDIA GeForce RTX 5090")
        );
        assert_eq!(value_of("GPU UUID: \t GPU-92af", "Model"), None);
    }

    #[test]
    fn equal_names_are_counted() {
        let names = ["b", "a", "b"].map(String::from);
        let count: Vec<(String, usize)> = counted(names.into_iter()).into_iter().collect();
        assert_eq!(count, [("a".to_string(), 1), ("b".to_string(), 2)]);
    }
}
