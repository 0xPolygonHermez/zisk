#!/usr/bin/env python3
"""Runs every workload on the wasm and RISC-V guests with `ziskemu -X` and prints a markdown
table: steps and variable cost at n = 0 (the fixed overhead) and per unit of work (the slope
between n = 0 and n = N), with the wasm / RISC-V ratio.

    ./compare.py [--ziskemu PATH] [--json results.json] [--only NAME,...] [--opcodes]

The guests must be built first (see README.md). Both public outputs are compared on every run.
ziskemu must be built with the `float` feature: the float and json workloads use f64 in the
wasm guest.
"""

import argparse
import json
import re
import struct
import subprocess
import sys
import tempfile
from pathlib import Path

HERE = Path(__file__).resolve().parent
WASM = HERE / "wasm-guest/target/wasm32-wasip1/release/wasm-guest.wasm"
RISCV = HERE / "riscv-guest/target/elf/riscv64ima-zisk-zkvm-elf/release/riscv-guest"

# (id, name, N, what one unit of work is)
WORKLOADS = [
    (0, "fib", 100_000, "loop iteration"),
    (1, "sort", 10_000, "element sorted"),
    (2, "btree", 2_000, "insert + lookup"),
    (3, "calls", 100, "1,023 calls"),
    (4, "memcpy", 200, "4 KiB copy"),
    (5, "bigint", 1_000, "256 × 256-bit product"),
    (6, "keccak_sw", 100, "Keccak-f, software"),
    (7, "keccak_pc", 1_000, "Keccak-f, precompile"),
    (8, "float", 1_000, "f64 step"),
    (9, "json", 200, "JSON record"),
    (10, "compute", 10_000, "round, no calls"),
    (11, "call_leaf", 10_000, "8 direct calls"),
    (12, "call_chain", 10_000, "8 nested calls"),
    (13, "call_args", 10_000, "8 calls, 6 args"),
    (14, "call_indirect", 10_000, "8 indirect calls"),
]

FIELDS = {
    "steps": r"^STEPS\s+([\d,]+)",
    "main": r"^MAIN\s+([\d,]+)",
    "opcodes": r"^OPCODES\s+([\d,]+)",
    "precompiles": r"^PRECOMPILES\s+([\d,]+)",
    "memory": r"^MEMORY\s+([\d,]+)",
    "variable": r"^VARIABLE\s+([\d,]+)",
    "rom": r"^ROM USAGE\s+([\d,]+)",
    # From the "MEM COST BY TYPE" section (`--mem-stats`): count and cost of the aligned and
    # unaligned memory accesses (an unaligned one crosses an 8-byte word and costs more)
    "mem_aligned_count": r"^TOTAL ALIGNED\s+([\d,]+)",
    "mem_aligned": r"^TOTAL ALIGNED\s+[\d,]+\s+\S+\s+([\d,]+)",
    "mem_unaligned_count": r"^TOTAL UNALIGNED\s+([\d,]+)",
    "mem_unaligned": r"^TOTAL UNALIGNED\s+[\d,]+\s+\S+\s+([\d,]+)",
}

# One row per opcode of the "COST BY BASE OPCODE" and "COST BY PRECOMPILED OPCODE" tables
OPCODE = re.compile(r"^OP (\S+)\s+([\d,]+)", re.M)


def run(ziskemu, guest, wid, n):
    with tempfile.NamedTemporaryFile(suffix=".bin") as f:
        f.write(struct.pack("<QQQ", 16, wid, n))
        f.flush()
        report = subprocess.run(
            [ziskemu, "-e", str(guest), "-i", f.name, "-X", "--mem-stats"],
            check=True, capture_output=True, text=True).stdout
        output = subprocess.run(
            [ziskemu, "-e", str(guest), "-i", f.name, "-c"],
            check=True, capture_output=True, text=True).stdout
    values = {}
    for key, pattern in FIELDS.items():
        m = re.search(pattern, report, re.M)
        values[key] = int(m.group(1).replace(",", "")) if m else 0
    values["ops"] = {}
    for name, count in OPCODE.findall(report):
        values["ops"][name] = values["ops"].get(name, 0) + int(count.replace(",", ""))
    return values, output


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--ziskemu", default="ziskemu")
    parser.add_argument("--json", help="also write the raw numbers here")
    parser.add_argument("--only", help="comma-separated workload names (default: all)")
    parser.add_argument("--opcodes", action="store_true",
                        help="also print the opcode counts per unit of work")
    args = parser.parse_args()

    workloads = WORKLOADS
    if args.only:
        names = args.only.split(",")
        unknown = set(names) - {w[1] for w in WORKLOADS}
        if unknown:
            sys.exit(f"unknown workloads: {', '.join(sorted(unknown))}")
        workloads = [w for w in WORKLOADS if w[1] in names]

    results = []
    for wid, name, n, unit in workloads:
        row = {"name": name, "n": n, "unit": unit}
        for size in (0, n):
            outputs = {}
            for arch, guest in (("wasm", WASM), ("riscv", RISCV)):
                values, outputs[arch] = run(args.ziskemu, guest, wid, size)
                row[f"{arch}_{size and 'n' or '0'}"] = values
            if outputs["wasm"] != outputs["riscv"]:
                sys.exit(f"{name} n={size}: the public outputs differ")
        results.append(row)
        print(f"{name}: done", file=sys.stderr)

    if args.json:
        Path(args.json).write_text(json.dumps(results, indent=1))

    def ratio(a, b):
        return f"{a / b:.1f}×" if b else "–"

    print("Fixed overhead (n = 0):\n")
    print("| Workload | wasm steps | RISC-V steps | ratio | wasm cost | RISC-V cost | ratio |")
    print("|---|---:|---:|---:|---:|---:|---:|")
    for r in results[:1]:
        w, v = r["wasm_0"], r["riscv_0"]
        print(f"| any | {w['steps']:,} | {v['steps']:,} | {ratio(w['steps'], v['steps'])} "
              f"| {w['variable']:,} | {v['variable']:,} | {ratio(w['variable'], v['variable'])} |")

    print("\nPer unit of work (slope between n = 0 and n = N):\n")
    print("| Workload | Unit | N | wasm steps | RISC-V steps | ratio "
          "| wasm cost | RISC-V cost | ratio |")
    print("|---|---|---:|---:|---:|---:|---:|---:|---:|")
    for r in results:
        n = r["n"]
        slope = {
            arch: {k: (r[f"{arch}_n"][k] - r[f"{arch}_0"][k]) / n for k in FIELDS}
            for arch in ("wasm", "riscv")
        }
        w, v = slope["wasm"], slope["riscv"]
        print(f"| {r['name']} | {r['unit']} | {n:,} | {w['steps']:,.0f} | {v['steps']:,.0f} "
              f"| {ratio(w['steps'], v['steps'])} | {w['variable']:,.0f} | {v['variable']:,.0f} "
              f"| {ratio(w['variable'], v['variable'])} |")

    # The variable cost is main (the steps) + opcodes + precompiles + memory, and memory is
    # aligned + unaligned accesses.
    split = ("main", "opcodes", "precompiles", "mem_aligned", "mem_unaligned", "variable")
    header = ("| Workload | steps (main) | opcodes | precompiles | memory, aligned "
              "| memory, unaligned | total |")

    def per_unit(r, arch, k):
        """Slope per unit of work. A small negative slope is noise from the n = 0 run (a
        slightly different path through startup), so it reads as 0."""
        return max(0.0, (r[f"{arch}_n"][k] - r[f"{arch}_0"][k]) / r["n"])

    def significant(x, total):
        """Above the noise level of a slope: at least 20 cost units and 0.1% of the total."""
        return x >= 20 and x >= total / 1000

    def split_ratio(r, k):
        w, v = per_unit(r, "wasm", k), per_unit(r, "riscv", k)
        sw = significant(w, per_unit(r, "wasm", "variable"))
        sv = significant(v, per_unit(r, "riscv", "variable"))
        if not sw and not sv:
            return "–"
        if not sv:
            return "wasm only"
        if not sw:
            return "RISC-V only"
        return ratio(w, v)

    print("\nCost split per unit of work (wasm / RISC-V):\n")
    print(header)
    print("|---|---:|---:|---:|---:|---:|---:|")
    for r in results:
        cells = [f"{round(per_unit(r, 'wasm', k)) + 0:,} / {round(per_unit(r, 'riscv', k)) + 0:,}"
                 for k in split]
        print(f"| {r['name']} | " + " | ".join(cells) + " |")

    print("\nCost split per unit of work, wasm / RISC-V ratio:\n")
    print(header)
    print("|---|---:|---:|---:|---:|---:|---:|")
    for r in results:
        cells = [split_ratio(r, k) for k in split]
        print(f"| {r['name']} | " + " | ".join(cells) + " |")

    print("\nMemory accesses per unit of work (wasm / RISC-V):\n")
    print("| Workload | aligned | unaligned | unaligned share |")
    print("|---|---:|---:|---:|")
    for r in results:
        cells = []
        for k in ("mem_aligned_count", "mem_unaligned_count"):
            cells.append(f"{per_unit(r, 'wasm', k):,.1f} / {per_unit(r, 'riscv', k):,.1f}")
        shares = []
        for arch in ("wasm", "riscv"):
            a, u = per_unit(r, arch, "mem_aligned_count"), per_unit(r, arch, "mem_unaligned_count")
            shares.append(f"{100 * u / (a + u):.1f}%" if a + u >= 0.5 else "–")
        print(f"| {r['name']} | " + " | ".join(cells) + " | " + " / ".join(shares) + " |")

    if args.opcodes:
        for r in results:
            n = r["n"]
            slope = {}
            for arch in ("wasm", "riscv"):
                ops0, opsn = r[f"{arch}_0"]["ops"], r[f"{arch}_n"]["ops"]
                slope[arch] = {op: (opsn.get(op, 0) - ops0.get(op, 0)) / n
                               for op in set(ops0) | set(opsn)}
            ops = sorted(set(slope["wasm"]) | set(slope["riscv"]),
                         key=lambda op: -(slope["wasm"].get(op, 0) + slope["riscv"].get(op, 0)))
            print(f"\nOpcodes per unit of work, {r['name']} ({r['unit']}):\n")
            print("| Opcode | wasm | RISC-V |")
            print("|---|---:|---:|")
            for op in ops:
                # + 0.0 turns the -0.0 of a rounded tiny negative slope into 0.0
                w = round(slope["wasm"].get(op, 0), 1) + 0.0
                v = round(slope["riscv"].get(op, 0), 1) + 0.0
                if w or v:
                    print(f"| {op} | {w:,.1f} | {v:,.1f} |")

    print("\nROM usage (instructions): wasm {:,}, RISC-V {:,}".format(
        results[0]["wasm_0"]["rom"], results[0]["riscv_0"]["rom"]))


if __name__ == "__main__":
    main()
