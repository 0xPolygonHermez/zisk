# wasm vs RISC-V in ZisK

The same Rust code, built as a `wasm32-wasip1` guest and as a ZisK RISC-V guest, measured on the
same inputs. Everything here is deterministic emulator output (steps, cost, instances), so the
numbers do not depend on the machine.

```text
wasm-vs-riscv/
├── workloads/     # the code being measured, shared by both guests
├── wasm-guest/    # plain wasm32-wasip1 program (stdin → stdout)
├── riscv-guest/   # ZisK RISC-V program (ziskos)
└── compare.py     # runs both with `ziskemu -X` and prints the tables below
```

Each workload does `n` units of one kind of work and returns a checksum. Both guests read the
workload id and `n` from the input, and publish the same text, which `compare.py` checks on
every run. The precompile workload calls the Keccak-f precompile through `ziskos` on RISC-V and
through the `env::keccak_f` import on wasm; both become the same ZisK instruction.

## Running it

```bash
(cd wasm-guest && cargo build --release --target wasm32-wasip1)
(cd riscv-guest && cargo-zisk build --release)
./compare.py --ziskemu <ziskemu built with the float feature>
```

The wasm guest needs a `float` build of ZisK (the `float` and `json` workloads use `f64`, and
they are in the same binary), see [the float limitation](../../transpilers/wasm/README.md#current-limitations).
The RISC-V numbers are the same with either build (steps identical, cost within 0.01%).

## Results

ZisK 1.4.0-alpha, with the transpiler changes listed in
[Transpiler changes](#transpiler-changes) (which also gives the numbers before them); wasm guest built with Rust 1.97.1, RISC-V guest with the
ZisK toolchain (Rust 1.99-dev, the only one with the RISC-V target; the ZisK toolchain has no
wasm target), both `opt-level = 3`, `panic = "abort"`.

**Fixed overhead** (`n = 0`: startup, reading the input, writing the output):

| | wasm | RISC-V | ratio |
|---|---:|---:|---:|
| Steps | 9,442 | 2,631 | 3.6× |
| Variable cost | 972,179 | 269,966 | 3.6× |
| ROM size (instructions) | 100,010 | 47,881 | 2.1× |

**Per unit of work** (the slope between `n = 0` and `n = N`):

| Workload | Unit | wasm steps | RISC-V steps | ratio | wasm cost | RISC-V cost | ratio |
|---|---|---:|---:|---:|---:|---:|---:|
| fib | loop iteration | 3 | 5 | 0.5× | 208 | 397 | 0.5× |
| calls | 1,023 calls | 18,431 | 14,845 | 1.2× | 1,465,500 | 1,211,724 | 1.2× |
| sort | element sorted | 294 | 126 | 2.3× | 34,226 | 18,410 | 1.9× |
| btree | insert + lookup | 1,009 | 489 | 2.1× | 92,254 | 39,845 | 2.3× |
| json | JSON record | 21,029 | 6,352 | 3.3× | 2,038,862 | 523,855 | 3.9× |
| float | `f64` step | 5,546 | 506 | 11.0× | 517,276 | 48,998 | 10.6× |
| keccak_sw | Keccak-f in Rust | 18,779 | 4,056 | 4.6× | 1,955,506 | 438,078 | 4.5× |
| bigint | 256 × 256-bit product | 399 | 118 | 3.4× | 36,487 | 13,338 | 2.7× |
| memcpy | 4 KiB copy | 56 | 19 | 2.9× | 40,185 | 35,722 | 1.1× |
| keccak_pc | Keccak-f precompile | 33 | 7 | 5.1× | 44,887 | 42,774 | 1.0× |

**Proving** (the `json` workload, emulator backend, measured before the transpiler changes,
which take 59% of its steps away, so these ratios are now lower; instance counts from the prover's plan, proving time on
one 128-core machine, which is noisy):

| `n = 2,000` | wasm | RISC-V | ratio |
|---|---:|---:|---:|
| Steps | 104,843,055 | 12,750,990 | 8.2× |
| Main instances | 7 | 1 | 7× |
| Total instances | 20 | 14 | 1.4× |
| Proof generation | 480 s | 237 s | 2.0× |
| Peak memory | 47 GB | 46 GB | 1.0× |

| `n = 6,000` (plan only) | wasm | RISC-V | ratio |
|---|---:|---:|---:|
| Steps | 314,429,524 | 38,121,735 | 8.2× |
| Main instances | 19 | 3 | 6.3× |
| Total instances | 42 | 16 | 2.6× |

Proving time grows much slower than steps at this size: every program pays for a base set of
instances (ROM, tables, one of each state machine it touches) and for the final recursion,
whatever its length. RISC-V even uses more kinds of state machine here (the four DMA ones,
for its `memcpy`). The ratio rises towards the cost ratio as programs grow and the main and
memory instances dominate.

### Computation without calls, calls without computation

Five workloads, each isolating one property:

- **`compute`**: all the work in one function, with no calls. Each round runs 8 BLAKE2b-style
  G mixes over a 16-word state kept in registers, does two 64-bit multiplications, one load and
  one store in a 2 KiB table, and takes a data-dependent branch. Indices are masked, so there
  are no bounds checks that could call the panic handler. There is also no `u128` and no
  floating point. The kernel has no `call` (wasm) and no `jal`/`jalr` (RISC-V) in its
  disassembly.
- **`call_leaf`, `call_chain`, `call_args`, `call_indirect`**: 8 calls per unit, with callee
  bodies of one or two operations, so the cost is almost all call and return. The callees are,
  in order: a 1-argument leaf; a chain of 7 non-leaf functions ending in that leaf, 8 deep and
  without tail calls; a leaf with 6 arguments; and 8 leaves called through a function-pointer
  table, with the target chosen at run time. Every callee is `#[inline(never)]` and takes the
  previous call's result.

`workloads` has a host test (`cargo test`) that pins the checksums of these five, computed
natively, so both guests are also checked against a third build. To run only these:

```bash
./compare.py --ziskemu <ziskemu> --only compute,call_leaf,call_chain,call_args,call_indirect --opcodes
```

`--opcodes` adds the opcode counts per unit of work, from `ziskemu -X`. Results on ZisK
1.5.0-alpha, same toolchains as above, `N = 10,000`:

| Workload | Unit | wasm steps | RISC-V steps | ratio | wasm cost | RISC-V cost | ratio |
|---|---|---:|---:|---:|---:|---:|---:|
| compute | round, no calls | 155 | 116 | 1.3× | 15,372 | 12,051 | 1.3× |
| call_leaf | 8 direct calls | 83 | 44 | 1.9× | 6,394 | 3,847 | 1.7× |
| call_chain | 8 nested calls | 83 | 58 | 1.4× | 6,575 | 4,687 | 1.4× |
| call_args | 8 calls, 6 args | 235 | 109 | 2.2× | 19,352 | 8,859 | 2.2× |
| call_indirect | 8 indirect calls | 231 | 60 | 3.8× | 20,313 | 5,464 | 3.7× |

- **`compute`, 1.3×.** The two builds run almost the same arithmetic per round: about 36
  `xor`, 34–37 `add` and 32 rotations each (`rol` on wasm, `ror` on RISC-V). The opcodes wasm
  adds are the table accesses' bounds checks and address arithmetic: 2 `leu`, 2 `signextend_w`,
  2 `add_w` and 2 `and`, where RISC-V uses 2 `sh3add`. That accounts for only a few of the 39
  extra steps. The rest are internal operations, such as copies and jumps, which the opcode
  table does not list. wasm's memory cost is 10× RISC-V's (425 against 40), which suggests that
  part of the 16-word state is spilled from the registers that locals get.
- **A direct call costs about 10 steps on wasm and 5.5 on RISC-V** (`call_leaf`). Per call,
  wasm runs one `ltu` (the stack check) and three more `add`s, where RISC-V runs two `and`s
  (the return-address mask of `jalr`).
- **Non-leaf functions are cheaper on wasm than on RISC-V, relative to a leaf.** wasm's
  `call_chain` costs the same steps as `call_leaf`. RISC-V's costs 14 steps more, because each
  non-leaf function saves and reloads `ra`, so the ratio drops to 1.4×.
- **Arguments go through memory on wasm** (`call_args`, 2.2×): memory cost is 2,544 per unit,
  against 0 on RISC-V, where all six arguments travel in registers.
- **Indirect calls are the most expensive** (`call_indirect`, 3.8×, about 29 steps per call
  on wasm against 7.5 on RISC-V). Each `call_indirect` adds a table bounds check (`leu`), a
  signature check (`eq`), and `signextend_w` and `add_w` to convert the 32-bit table index into
  an address. RISC-V masks the index, loads the pointer (`sh3add`) and jumps.

## Reading the results

Cost is what proving pays for, so it is the column to compare; steps alone understate the gap
where wasm moves more memory per step and overstate it where one RISC-V step is a precompile.

- **About 0.5–1.2× for register-bound code** (`fib`, `calls`). A function's most used locals
  live in registers, so a short chain of operations on a few of them, like `fib`'s loop, beats
  the RISC-V build; every call still writes its arguments to memory, saves those registers and
  checks the stack.
- **About 2–4× for typical code** (`sort`, `btree`, `json`): on top of the slots, every
  linear-memory access is bounds-checked (one compare, less when the same pointer local was
  checked just before), which shows as extra `leu`/`and` in the opcode breakdown
  (`ziskemu -X`) and as memory cost.
- **3–11× for arithmetic that keeps many values live, and for floating point:**
  - `keccak_sw`: 25 lanes and their temporaries are more than the 17 registers locals get, and
    the state lives in linear memory, so many XOR, AND-NOT and rotation operations load their
    operands or store their result, with bounds checks; RISC-V keeps more in registers and has
    `andn`.
  - `bigint` (now 2.7×): wasm32 has no 64 × 64 → 128-bit multiply, so each product is a
    `__multi3` call, which the transpiler lowers inline to `mul` + `muluh`; but its result still
    goes through memory (the call's `ret` pointer) and is loaded back, with bounds checks, where
    RISC-V keeps both halves in registers.
  - `float`: RISC-V uses the compiler's software floating point inline; wasm traps each `f64`
    operation into the float handler, which saves and restores the registers and decodes a
    RISC-V instruction before running the soft-float routine.
- **About 1× when a precompile does the work** (`keccak_pc`, and `memcpy` on the DMA): the
  precompile cost is identical and dominates.
- **Fixed overhead about 3.5×**: Rust's `std` startup and WASI I/O on wasm, against `ziskos`
  reading the input in place.

## Transpiler changes

This comparison found three places where the transpiler did not use a ZisK operation RISC-V
guests get, and then showed that most steps were moves between frame slots. The changes made
since changed the per-unit cost (wasm / RISC-V) as follows, each row measured on top of the ones
above it:

| Change | Workload | Before | After |
|---|---|---:|---:|
| `i32`/`i64` rotations on ZisK's `rol`/`ror`, not two shifts and an `or` | keccak_sw | 15.1× | 14.3× |
| `memory.copy` / `memory.fill` on the DMA `memcpy` / `memset` precompiles, not word loops | memcpy | 10.7× | 1.3× |
| `__multi3` replaced by a body on 64-bit products (`i64.mul_wide_u`) | bigint | 23.1× | 12.5× |
| Operands read from wherever they are (a local, a constant, the last result in the accumulator), compares fused with `br_if`/`if` | json | 8.4× | 5.6× |
| Bounds checks in one compare, and addresses reused across accesses through the same local | keccak_sw | 8.6× | 6.4× |
| `br_table` through a jump table, not a chain of compares | json | 4.9× | 4.8× |
| Arguments written straight to the callee, one-instruction returns, `x1` kept by leaf functions, results left in the return register | calls | 1.7× | 1.3× |
| The most used locals of each function in registers | keccak_sw | 6.4× | 4.5× |
| `__multi3` inlined at its direct calls, and the wide-arithmetic operators reading their operands in place | bigint | 6.6× | 2.9× |
| An access through `local + constant` uses the local's checked address when there is one | sort | 2.0× | 1.9× |

`sort`, `btree` and `json` gained 1–2% from the DMA copies. The operand change applies to all
code; in steps per unit it saved 50% on `fib`, 41–49% on `calls`, `sort`, `btree` and
`keccak_sw`, 36% on `json`, 27% on `bigint` and 37% of the fixed overhead, nothing on `float`
(the float handler dominates it), and it made the ROM 29% smaller. The bounds-check change
saved 28% on `keccak_sw` and `memcpy`, 12–13% on `json`, `sort` and `bigint`, and 7% on
`btree`. The call change saved 28% on `keccak_pc` (a call to the precompile's import), 22% on
`calls`, 19% on `bigint` (its `__multi3` calls), 9% on `json` and 11% of the fixed overhead.
Locals in registers saved 33–36% on `sort`, `btree` and `keccak_sw`, 28% on `fib`, 17% on
`memcpy`, 14% on `json`, 6% on `calls`, 2% on `bigint` and 11% of the fixed overhead.
Inlining `__multi3` saved 58% on `bigint` and changed nothing else. Taking a comparison widened
to `i64` (the carries of `bigint`) as the 0 or 1 it already is, without masking it, saved another
6% there. Using a local's checked address for accesses through `local + constant` saved 7% on
`sort` and 0.5% on `json`; `keccak_sw` lost 0.1%.

Support for the wide-arithmetic proposal came with the third change. A guest built with
`RUSTFLAGS="-C target-feature=+wide-arithmetic"` (an unstable flag; stable Rust accepts it with a
warning) multiplies inline instead of calling `__multi3`, which brings `bigint` to 241 steps and
22,037 cost per product: 1.7× RISC-V, against 2.7× through `__multi3`.
