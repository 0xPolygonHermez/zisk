# ZisK Estimator

> This crate is part of **[ZisK](https://github.com/0xPolygonHermez/zisk)**. See the [ZisK documentation](https://0xpolygonhermez.github.io/zisk-docs/) for an overview of the system.

The proof-time estimator of ZisK. It answers one question: how long will the execution of a guest program
on a given input take to prove on a cluster, as a coordinator job on W workers? To answer, it executes the
program once. It needs no GPU and no proving key, and it estimates many inputs in parallel.

## Quick start

From the root of a ZisK source tree:

```bash
cargo build --release -p zisk-estimator
target/release/zisk-estimate -e guest.elf -i input.bin
```

It prints the estimated proof time of that execution as a job on one worker, and the time of each of its
three phases. `--workers 1,2,4` gives one estimate per number of workers, and `-i` also takes a directory
of inputs.

The estimate is for workers like the machine the embedded coefficient table was measured on, with its
proving key: the tool prints both when it starts. For other hardware or another key, see
[Coefficients](#coefficients-one-table-per-hardware).

## Overview

It estimates the time of the whole proof and of its parts:

- the execution of the program;
- each of the three phases of the job (contributions, prove, aggregation);
- each worker of the job: the instances it proves and how long its phases 1 and 2 take;
- each AIR: what its instances cost in phases 1 and 2;
- all of it for each worker count asked for (`--workers 1,2,4`), from the same execution.

It has three binaries:

| Binary | What it does | Needs | Crate |
|---|---|---|---|
| `zisk-estimate` | ELF + input -> the estimated time of the proof and of its parts | any machine (CPU only) | `zisk-estimator` |
| `zisk-estimate-measure` | prepares the input of the fit: proves a set of inputs on the real prover and writes everything it measured to one measurement file | one worker, with the proving key | `zisk-estimator-measure` |
| `zisk-estimate-fit` | measurement files -> a coefficient file for `zisk-estimate` | any machine (CPU only) | `zisk-estimator` |

The crate `zisk-estimator` is this directory: the library, and the two binaries that need no GPU.
The third binary has a crate of its own, `zisk-estimator-measure` in `measure/`, because it is the only one
that depends on the prover backend.

Here a *worker* means one server of the proving cluster, with its CPU(s) and its GPU(s), running the
`zisk-worker` process. A proof is produced by W workers together, driven by a coordinator
(`zisk-coordinator`): that is a *job on W workers*.

## Coefficients: one table per hardware

Every estimate is computed from a *coefficient table*: the coefficients of the model for one type of machine
(its CPUs and its GPUs) with one proving key. Some are fitted, by least squares on proofs measured on that
machine: the execution model, the constants of the phases, the cost of one instance of each AIR. The others
are taken as measured (one call of each precompile, the final proof, a fold), read from the proving key and
from the measured jobs, or given (the rate of the network between the coordinator and the workers). The
estimate is only as good as the match between that table and the workers of your cluster.

- `zisk-estimate` embeds one table (`src/coeffs.json`) and prints the machine and the key it is for when it
  starts. If your workers are that machine with that key, there is nothing else to do.
- For any other hardware you generate your own table, and all you need is access to **one** worker of that
  hardware. Measurements on one worker are enough to estimate jobs of many workers: `zisk-estimate-measure`
  proves a set of inputs there, playing every worker of a job of 1, 2 and 4 in turn, and `zisk-estimate-fit`
  turns what it measured into a table (see [Your own table](#your-own-table-measure-fit-estimate)). The same
  applies when the proving key or the prover version changes.
- The tools have been used with workers of one GPU. A worker of several GPUs has not been tried.

Requirements: the tools are built and run from a ZisK source tree. On Linux x86-64 `zisk-estimate` executes
the program on an assembly emulator: the first time it sees an ELF, it compiles an emulator for it from the
tree's `emulator-asm` sources. On any other platform, or with `--no-asm`, it executes the program on the Rust
emulator: nothing is built for an ELF, the counts and so the estimate are the same, and the execution takes
about four times longer. `zisk-estimate-measure` runs the prover and its assembly emulators, so it needs
Linux x86-64. Every binary lists its options with `-h` (`--help` for the long form).

## How it works

1. **One execution.** The program runs once on the *op-counts emulator*, an assembly emulator of the guest
   that produces no trace and no witness. It only counts: how many operations of each kind it executes
   (steps, calls of each precompile, words of memory operations...) and how many instances of each AIR the
   executor plans for it. Where there is no assembly emulator, or with `--no-asm`, the Rust emulator counts
   the same.
2. **Placement.** The instances are placed on the W workers of the job as the prover places them.
3. **Model.** A fitted model turns the operation counts into the execution time, and the instances each
   worker owns into the time of the three phases. Its coefficients are the coefficient table.

The three phases are those the coordinator reports when a job finishes (`Duration: 9.197s
(1.770s+7.286s+0.142s)` in its log):

| Phase | What happens | How it is estimated |
|---|---|---|
| 1, contributions | every worker executes the whole program and computes the contribution of its instances to the challenge of the job | the execution, plus a cost per owned instance; the phase lasts as long as its slowest worker |
| 2, prove | every worker proves its instances and aggregates them into one proof (the recursion) | a cost per owned instance; again the slowest worker |
| 3, aggregation | the proofs of the workers are folded into one and the final proof is made; with one worker, the final proof alone | a replay of the coordinator's scheduling of the folds |

The estimated proof time is the sum of the three. The execution is inside phase 1, not added to it.

## Build

From the root of the tree:

```bash
# to estimate or to fit
cargo build --release -p zisk-estimator
# to measure as well (Linux x86-64, on a worker)
cargo build --release -p zisk-estimator-measure -p zisk-coordinator-server -p zisk-worker
B=$PWD/target/release
```

`zisk-estimate-measure` starts the `zisk-coordinator` and `zisk-worker` binaries that sit next to its own
(`$B`), so the three have to be built into the same target directory; nothing else needs them.
`zisk-coordinator` is the binary of the package `zisk-coordinator-server`.

## Estimate

```bash
$B/zisk-estimate -e guest.elf -i inputs/ --workers 1,2,4 --proof-type stark --coordinator-on-worker
```

`-i` takes one input file or a directory, in which case every file of it is estimated.

With the assembly emulator, the first run for an ELF builds its op-counts emulator into the cache, once; the
Rust emulator builds nothing. After that the cost is one execution per input, and the inputs of a directory
are executed in parallel, one emulator per logical CPU unless `--emulators` says otherwise: the 7,200
Ethereum mainnet blocks of one day were estimated in under two minutes on one machine with 32 assembly
emulators.

The examples in this document are Ethereum blocks (the guest validates a block and each input is one block),
but nothing in the tools is specific to them. This is what the command above prints for a directory of five
inputs, without the timestamp of each line and with one of the five shown:

```
      Coeffs embedded
Coeffs setup zisk 1.5.0-alpha blake3, verkey 95ae4ebf4cf0cba12010bda3084d73523a8da2acff3cfe0aec13f21c2440a0ea
  Coeffs CPU Intel(R) Core(TM) i9-14900K
  Coeffs GPU NVIDIA GeForce RTX 5090
...
--- ESTIMATE mainnet_25740736_660_35_zec_ziskethone.bin ---
Instances: 32  steps: 58224030
Execution 0.36s (model terms, ms: fixed 35 + calls 225 + dma_64_aligned_memcpy 14 + dma_64_aligned_memset 5 + mem_ops_words 45 + min_trace_words 10 + steps 31)
--- 1 worker ---
phase 1 (contributions)      1.56s
phase 2 (prove)              7.37s
phase 3 (aggregation)        0.11s
Estimated proof time: 9.04s
--- 2 workers ---
...
--- 4 workers ---
Instances per worker: [8+2] [7+1] [7+1] [8+1] (balanced + std tables)
phase 1 (contributions)      0.84s
phase 2 (prove)              2.10s
phase 3 (aggregation)        0.34s
Estimated proof time: 3.27s
...
--- ESTIMATES OF inputs/ ---
input                                         inst     exec       W=1       W=2       W=4
mainnet_25740736_660_35_zec_ziskethone.bin      32    0.36s     9.04s     5.00s     3.27s
mainnet_25742254_50_1_zec_ziskethone.bin        21    0.05s     4.67s     2.72s     1.77s
...
Tool time: 5 inputs on 5 emulators; first emulator start 686ms, per input median 349ms (min 28, max 438), total 1158ms
```

How to read it:

- `Coeffs setup`, `Coeffs CPU`, `Coeffs GPU`: the proving key and the machine of the coefficient table.
- `Instances`, `steps`: the instances the execution is proved with and its steps.
- `Execution`: the estimated time a worker takes to execute the program (not what the tool took). The terms in
  parentheses are those of the fitted model, not a profile: only their sum is meaningful.
- `--- N workers ---`: the three phases of the job on N workers, and their sum.
- `Instances per worker`: per worker, the instances balanced onto it plus the std tables it proves. Every
  worker proves std tables of its own, so the numbers add up to more than `Instances`.
- `ESTIMATES OF` (directories only): one line per input. `Tool time`: what the tool itself took.

Options worth knowing:

| Option | Meaning |
|---|---|
| `--workers 1,2,4` | one estimate per worker count, from the same execution (default `1`) |
| `--proof-type stark` or `stark-minimal` | the final proof the job asks for, named as `zisk-prove-client prove --proof` names it. Default `stark-minimal`, the compressed one, while that client's default is `stark`; with the embedded table `stark-minimal` takes 0.12 s more than `stark` |
| `--coordinator-on-worker` | the coordinator runs on the machine of worker 0, which gets the input without the network. Without it, with two or more workers, the input travels to every worker and phase 1 includes that |
| `--compute-capacity N` | compute units of each worker (the `--compute-capacity` of `zisk-worker`, which defaults to 10): they change how the instances are placed. Defaults to the coefficient file's; the embedded table was measured with 1 |
| `--coeffs mine.json` | your own coefficient file instead of the embedded table |
| `--json-out est.json` | also write the estimates as JSON |
| `--emulators N` | how many inputs of a directory are executed at once (default: one per logical CPU, as memory allows) |
| `--no-asm` | execute on the Rust emulator where the assembly emulator is the default: the same estimate, from a slower execution |
| `-v` | adds, for each input, the cost of each AIR, the count and price of each operation, the size of the input and the time of phases 1 and 2 on each worker |
| `-h`, `--help` | every option, in short or in full |

An input that fails is reported and the others are still estimated; the tool then ends with an error.

### The JSON output

`--json-out` writes an array with one entry per input and worker count. Times are in seconds.

| Field | Meaning |
|---|---|
| `input`, `workers` | which input, on how many workers |
| `phase1_s`, `phase2_s`, `phase3_s`, `total_s` | the three phases and the estimated proof time |
| `exec_s`, `steps`, `input_mb`, `instances` | the estimated execution, its steps, the size of the input, the instances |
| `op_counts` | the count of each kind of operation |
| `air_instances` | per AIR: `air`, `count` and `cost`, what one instance costs in each phase |
| `worker_loads` | per worker: `instances_per_air`, and `phase1_duration_s` and `phase2_duration_s`, its own time in phases 1 and 2 |
| `mem_align_overflow` | true when the MemAlign warning below applies |

## Your own table: measure, fit, estimate

You need one worker of your cluster's hardware, with the proving key, and a set of inputs
of your guest that covers what you want to estimate: short and long executions, and executions that use the
precompiles you care about. Five inputs are enough to learn the flow (step 1 then takes about six minutes on
one RTX 5090) but not for a table to rely on, and the fit says so. The embedded table was fitted on 325
inputs, all of them Ethereum blocks.

**0. A cache of your own.** The tools and the prover keep the emulators they generate for an ELF in a cache,
`~/.zisk/cache` unless `ZISK_CACHE_DIR` names another. The prover's emulators are named there by the ELF
alone, so emulators of the same ELF left by another version of the code are taken as they are. Start from
an empty cache:

```bash
export ZISK_CACHE_DIR=$PWD/cache
```

**1. Measure** (uses the GPUs of the worker: make sure nothing else does).

```bash
$B/zisk-estimate-measure -e guest.elf -i inputs/ -k /path/to/provingKey -g --out m.json
```

`zisk-estimate-measure` proves every input on the real prover and writes one measurement file, `m.json`,
which is all the fit needs. It announces its five stages as it goes:

| Stage | What it does |
|---|---|
| `[1/5]` | executes every input on the op-counts emulator: its operation counts and its instances |
| `[2/5]` | executes every input again on emulators that time their own calls: the price of a call of each precompile |
| `[3/5]` | starts a coordinator and a worker on this machine and proves each input through them as a one-worker job, after one warm-up job: the three phases as a coordinator times them |
| `[4/5]` | for each input and each worker count (1, 2 and 4; `--workers` changes them), one prover plays every worker of the job in turn: one row per (input, worker count, worker), 7 rows per input with the default counts |
| `[5/5]` | ten two-worker jobs on the first input, each to time one fold of two proofs |

A row of stage 4 reads `<input> W=4 worker 2  execution 0.353s  phase 1 0.712s  phase 2 1.847s`. The run ends
with `done: 35 rows, 5 coordinator jobs, 10 recursive2 proofs -> m.json` (here for five inputs). The
coordinator and the worker of stage 3 write their logs to `m.json.coordinator.log` and `m.json.worker.log`,
the configuration of that coordinator goes to `m.json.coordinator.toml`, and it listens on ports 17001, 17052
and 17091 while the stage runs.

**2. Fit.**

```bash
$B/zisk-estimate-fit --measurements m.json --out mine.json
```

For several measurement files, repeat the option (`--measurements a.json --measurements b.json`). The fit
starts from the embedded table (`--coeffs` gives another starting file): a number the measurements do not
determine keeps its starting value. Its report is grouped by where each number of the new table comes from:

```
FITTED on 35 measured workers of 5 inputs
  execution: constant 11.5 ms, call scale 0.7248
    ...
    WARNING: 5 measured inputs for its 7 terms: not to be trusted
  phase 1: c1 90.0 ms, rho 0.9182, kappa 21.1 ms, eta 2.2 ms, sigma1 29.7 ms
    WARNING: 35 measured workers for its 37 terms: its constants are not to be trusted
  ...
  costs of an AIR that moved 3 ms or more (starting -> fitted, ms; blank where it moved less):
    Keccakf                  t1    93.1 ->    78.5   t2   391.2 ->   353.0
  WARNING: no measured worker owns Arith256XLarge, ...: their costs are the starting file's
MEASURED ...
READ FROM THE PROVING KEY AND THE MEASURED JOBS ...
GIVEN OR KEPT FROM THE STARTING FILE ...
RESIDUALS ON THE FIT'S OWN ROWS (model - measured, ms: the median, then the median of the absolute value)
  m.json                       W=1  rows: 5     execution:  -20.7  20.7   phase 1:   +6.8   8.2   phase 2:   -4.3  13.6
  ...
coefficients written to: mine.json
```

- `FITTED`: the execution model, the constants of phases 1 and 2, and the cost of one instance of each AIR
  in phase 1 (`t1`) and in phase 2 (`t2`).
- `MEASURED`: taken as measured, not fitted: the price of a call, the final proofs, the fold.
- `READ FROM THE PROVING KEY AND THE MEASURED JOBS`: what the table copies as it is.
- `GIVEN OR KEPT FROM THE STARTING FILE`: what the measurements cannot tell. One machine cannot measure the
  network between the coordinator and the workers: give its rate with `--link-mb-per-s`.
- `RESIDUALS`: estimate minus measurement on the rows the fit used, per worker count.

The warnings above are what a sample of five inputs gives: too few inputs for the terms of the execution,
too few measured workers for those of each phase, and AIRs that no measured worker owned, which keep their
starting costs. A larger and more varied sample removes them.

**3. Estimate with your table:** add `--coeffs mine.json` to the `zisk-estimate` command.

### Checking a table

The residuals of step 2 are on the fit's own rows, so they flatter the table. To score it, measure a second
set of inputs that the fit did not see, estimate them, and compare. The one-worker jobs of stage 3 are the
direct comparison, since they are timed by a coordinator as the estimate assumes:

```bash
$B/zisk-estimate-measure -e guest.elf -i test-inputs/ -k /path/to/provingKey -g --out test.json
$B/zisk-estimate -e guest.elf -i test-inputs/ --coeffs mine.json --json-out est.json
python3 - <<'EOF'
import json
jobs = {j['input']: j for j in json.load(open('test.json'))['coordinator_jobs']}
for e in json.load(open('est.json')):
    j = jobs.get(e['input'])
    if e['workers'] == 1 and j:
        measured = j['phase1_duration_s'] + j['phase2_duration_s']
        print(f"{e['input']:<44} measured {measured:6.2f}s  estimated {e['phase1_s'] + e['phase2_s']:6.2f}s")
EOF
```

Phases 1 and 2 are compared because phase 3 depends on the final proof each measured job asked for.

## Things that go wrong

- **A job fails** in stage 3 of `zisk-estimate-measure`: the reason is in `m.json.worker.log` and
  `m.json.coordinator.log`, not in the output of the tool. Emulators of the same ELF left in the cache by
  another version of the prover are one cause; step 0 avoids it.
- **`WARN ... MemAlign records, over the 67108864 the MemAlign region of the device memory witness holds`**:
  the workers are expected to build the memory witness of that execution on the CPU, which the model does
  not represent. Its phase 1 is underestimated. This is the only such fallback the tool detects.
- **`WARN ... calls of <kind>, which has no price in the coefficient file`**: the program calls a precompile
  the table has no price for. The time of those calls is missing from the estimate.
