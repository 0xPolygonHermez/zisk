//! The Rust emulator gives the counters of the op-counts assembly emulator, word for word: the
//! steps, the executions of every ROM instruction, the 416 counters and the MemAlign operations
//! of every chunk, for every input of a directory.
//!
//! Not run by default, as it needs a guest and its inputs:
//! `ZISK_OP_COUNTS_ELF=<elf> ZISK_OP_COUNTS_INPUTS=<dir> cargo test --release -p zisk-estimator
//! --test op_counts_producers -- --ignored --nocapture` (`ZISK_OP_COUNTS_THREADS` inputs at
//! once, one per CPU by default).
#![cfg(all(target_os = "linux", target_arch = "x86_64"))]

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use zisk_common::io::ZiskStdin;
use zisk_common::RandomSeed;
use zisk_estimator::asm_op_counts::AsmOpCountsPool;
use zisk_estimator::files::input_files;
use zisk_estimator::rust_op_counts::RustOpCountsPool;
use zisk_executor::asm_op_counts::AsmOpCounters;

/// The words of `rust` that differ from those of `asm`, the first few of each kind.
fn differences(asm: &AsmOpCounters, rust: &AsmOpCounters) -> Vec<String> {
    const SHOWN: usize = 8;
    let mut found = Vec::new();
    if asm.steps != rust.steps {
        found.push(format!("steps: asm {} rust {}", asm.steps, rust.steps));
    }
    let mut compare = |name: &str, asm: &[u64], rust: &[u64]| {
        if asm.len() != rust.len() {
            found.push(format!("{name}: asm has {} words, rust {}", asm.len(), rust.len()));
        }
        let differ: Vec<_> =
            asm.iter().zip(rust).enumerate().filter(|(_, (a, r))| a != r).collect();
        for (i, (a, r)) in differ.iter().take(SHOWN) {
            found.push(format!("{name}[{i}]: asm {a} rust {r}"));
        }
        if differ.len() > SHOWN {
            found.push(format!("{name}: {} words differ", differ.len()));
        }
    };
    compare("rom", &asm.rom, &rust.rom);
    compare("counts", &asm.counts, &rust.counts);
    compare("align", asm.align.as_flattened(), rust.align.as_flattened());
    found
}

#[test]
#[ignore = "needs ZISK_OP_COUNTS_ELF and ZISK_OP_COUNTS_INPUTS"]
fn the_rust_emulator_gives_the_counters_of_the_assembly_emulator() {
    let variable = |name: &str| std::env::var(name).unwrap_or_else(|_| panic!("{name} is not set"));
    let elf = PathBuf::from(variable("ZISK_OP_COUNTS_ELF"));
    let files = input_files(&PathBuf::from(variable("ZISK_OP_COUNTS_INPUTS"))).unwrap();
    let threads = std::env::var("ZISK_OP_COUNTS_THREADS").map_or_else(
        |_| std::thread::available_parallelism().map_or(1, |cpus| cpus.get()),
        |threads| threads.parse().expect("ZISK_OP_COUNTS_THREADS"),
    );
    assert!(threads >= 1 && !files.is_empty(), "no input to compare, or no thread");
    let timeout = Duration::from_secs(3600);

    let rust = RustOpCountsPool::new(&elf, 1, timeout).unwrap();
    let next = AtomicUsize::new(0);
    let failed = Mutex::new(Vec::new());
    let (steps, asm_ns, rust_ns) = (AtomicU64::new(0), AtomicU64::new(0), AtomicU64::new(0));
    let start = Instant::now();
    std::thread::scope(|scope| {
        for _ in 0..threads.min(files.len()) {
            scope.spawn(|| {
                // An assembly emulator of this thread alone
                let asm = AsmOpCountsPool::new(&elf, 1, timeout, false).unwrap();
                while let Some(file) = files.get(next.fetch_add(1, Ordering::Relaxed)) {
                    let name = file.file_name().unwrap().to_string_lossy().into_owned();
                    let seed = RandomSeed::random().unwrap();
                    let input = ZiskStdin::from_file(file).unwrap();
                    let t = Instant::now();
                    let of_asm = asm.counters(&input, seed);
                    asm_ns.fetch_add(t.elapsed().as_nanos() as u64, Ordering::Relaxed);
                    let t = Instant::now();
                    let of_rust = rust.counters(input, seed);
                    rust_ns.fetch_add(t.elapsed().as_nanos() as u64, Ordering::Relaxed);
                    let found = match (of_asm, of_rust) {
                        (Ok(of_asm), Ok(of_rust)) => {
                            steps.fetch_add(of_asm.steps, Ordering::Relaxed);
                            differences(&of_asm, &of_rust)
                        }
                        (of_asm, of_rust) => vec![format!(
                            "asm {:?}, rust {:?}",
                            of_asm.map(|c| c.steps).map_err(|e| format!("{e:#}")),
                            of_rust.map(|c| c.steps).map_err(|e| format!("{e:#}"))
                        )],
                    };
                    if !found.is_empty() {
                        println!("{name}:\n  {}", found.join("\n  "));
                        failed.lock().unwrap().push(name);
                    }
                }
            });
        }
    });
    let (steps, failed) = (steps.into_inner(), failed.into_inner().unwrap());
    let (asm_ns, rust_ns) = (asm_ns.into_inner() as f64, rust_ns.into_inner() as f64);
    println!(
        "{} inputs, {} differ; {steps} steps in {:.1} s on {threads} threads; emulation, summed \
         over the threads: asm {:.1} s ({:.2} ns/step), rust {:.1} s ({:.2} ns/step)",
        files.len(),
        failed.len(),
        start.elapsed().as_secs_f64(),
        asm_ns / 1e9,
        asm_ns / steps.max(1) as f64,
        rust_ns / 1e9,
        rust_ns / steps.max(1) as f64,
    );
    assert!(failed.is_empty(), "{} inputs differ: {}", failed.len(), failed.join(", "));
}
