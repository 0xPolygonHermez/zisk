//! The Rust emulator counts an execution on any platform: the guest and the input of the
//! emulator benches. Word for word against the assembly emulator: `op_counts_producers`.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use zisk_common::RandomSeed;
use zisk_estimate::rust_op_counts::RustOpCountsPool;
use zisk_executor::rust_op_counts::RustOpCounts;
use zisk_transpiler_common::ZiskTranspiler;
use ziskemu::{Emu, EmuOptions};

#[test]
fn the_rust_emulator_counts_an_execution() {
    let data = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../emulator/benches/data");
    let elf = data.join("my.elf");
    let rom = ZiskTranspiler::new(&std::fs::read(&elf).unwrap()).run().unwrap();
    let input = std::fs::read(data.join("input.bin")).unwrap();

    // The steps of the emulator by itself
    let steps = {
        let options = EmuOptions::default();
        let mut emu = Emu::new(&rom);
        emu.ctx = emu.create_emu_context(input.clone(), &options);
        emu.run_fast(&options);
        assert!(emu.ctx.inst_ctx.end && !emu.ctx.inst_ctx.error);
        emu.ctx.inst_ctx.step
    };
    let deadline = Instant::now() + Duration::from_secs(600);
    let counters = RustOpCounts::new(rom)
        .unwrap()
        .execute(input, RandomSeed::random().unwrap(), deadline)
        .unwrap();
    // One instruction of the ROM per step
    assert_eq!(counters.steps, steps);
    assert_eq!(counters.rom.iter().sum::<u64>(), steps);

    // The counters give a plan
    let pool = RustOpCountsPool::new(&elf, 1, Duration::from_secs(600)).unwrap();
    let execution = pool.execute(data.join("input.bin").to_str()).unwrap();
    assert_eq!(execution.steps, steps);
    assert!(!execution.plan.is_empty());
}
