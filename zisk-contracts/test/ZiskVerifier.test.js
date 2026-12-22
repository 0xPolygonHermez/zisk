const { expect } = require("chai");
const { ethers } = require("hardhat");
const fs = require("fs");
const path = require("path");

// BLS12-381's scalar field, which the proof's evaluations must be below.
const R = 52435875175126190479447740508185965837690552500527637822603658699938581184513n;

describe("ZiskVerifier", function () {
  // ZISK_SOLIDITY_CONTRACT picks the pilfflonk verifier the fixture is for.
  const contract = process.env.ZISK_SOLIDITY_CONTRACT || "blake3/ZiskVerifier.sol:ZiskVerifier";
  const fxPath =
    process.env.ZISK_SOLIDITY_FIXTURE || path.join(__dirname, "..", "fixtures", "blake3.json");

  let verifier, f, words;

  before(async function () {
    if (!fs.existsSync(fxPath)) {
      throw new Error(
        `Fixture not found at ${fxPath}. ` +
          `Generate one with: cargo-zisk-dev export-solidity-calldata -p <proof.bin> -o ${fxPath}`
      );
    }
    f = JSON.parse(fs.readFileSync(fxPath, "utf8"));
    for (const k of ["programVK", "rootCVadcopFinal", "publicValues", "proofBytes"]) {
      if (typeof f[k] !== "string" || !f[k].startsWith("0x")) {
        throw new Error(`Fixture field ${k} must be a 0x-prefixed hex string`);
      }
    }

    const Verifier = await ethers.getContractFactory(contract);
    verifier = await Verifier.deploy();
    await verifier.waitForDeployment();

    // A fixture of another key (a stale one, another curve) would otherwise fail every test
    // below with no hint why.
    const n = Verifier.interface.getFunction("verifyProof").inputs[0].arrayLength;
    words = (f.proofBytes.length - 2) / 64;
    if (words !== n) {
      throw new Error(`${fxPath} has a proof of ${words} words, ${contract} takes ${n}: regenerate it`);
    }
  });

  const verify = (o = {}) =>
    verifier.verifySnarkProof(
      o.programVK ?? f.programVK,
      o.rootC ?? f.rootCVadcopFinal,
      o.publicValues ?? f.publicValues,
      o.proofBytes ?? f.proofBytes
    );

  // The proof with word i (32 bytes, big-endian) replaced by g(its value).
  const withWord = (i, g) => {
    const hex = f.proofBytes.slice(2);
    const w = BigInt("0x" + hex.slice(64 * i, 64 * (i + 1)));
    return "0x" + hex.slice(0, 64 * i) + g(w).toString(16).padStart(64, "0") + hex.slice(64 * (i + 1));
  };
  // The 0x-prefixed hex s with its last nibble changed.
  const flipLast = (s) => s.slice(0, -1) + (s.endsWith("0") ? "1" : "0");

  it(`verifies a final SNARK proof on-chain (${contract})`, async function () {
    // Catch the most common failure mode early: a proof wrapped against a different
    // SNARK proving key than the one the verifier was generated for. The fixture is
    // a leaf, so its root must be the contract's; a mismatch would otherwise surface only
    // as a confusing InvalidProof.
    const onchainRootC = await verifier.getRootCVadcopFinal();
    expect(onchainRootC.toLowerCase()).to.equal(
      f.rootCVadcopFinal.toLowerCase(),
      "rootCVadcopFinal in the fixture does not match the value hardcoded in ZiskVerifier.sol"
    );

    // A real integration passes a constant of its own contract here, not a value read
    // off the proof -- the leaf root above, or its recurser's verkey for an aggregate.
    await expect(verify({ rootC: onchainRootC })).to.not.be.reverted;
  });

  describe("rejects", function () {
    const invalid = (o) => expect(verify(o)).to.be.revertedWithCustomError(verifier, "InvalidProof");

    it("a statement it was not proven for", async function () {
      await invalid({ publicValues: flipLast(f.publicValues) });
      await invalid({ programVK: flipLast(f.programVK) });
      await invalid({ rootC: flipLast(f.rootCVadcopFinal) });
    });

    it("proofBytes of another length", async function () {
      await invalid({ proofBytes: f.proofBytes + "00" });
      await invalid({ proofBytes: f.proofBytes + "00".repeat(32) });
      await invalid({ proofBytes: f.proofBytes.slice(0, -64) });
    });

    // The proof ends with the evaluations, then inv and invZh.
    it("a changed evaluation, inv or invZh", async function () {
      for (const i of [words - 10, words - 2, words - 1]) {
        await invalid({ proofBytes: withWord(i, (w) => (w + 1n) % R) });
      }
    });

    it("an evaluation not below r", async function () {
      await invalid({ proofBytes: withWord(words - 10, (w) => w + R) });
    });

    it("a commitment off the curve", async function () {
      // The last byte of the first point's y: a precompile refuses it, or the transcript differs.
      await expect(verify({ proofBytes: withWord(2, (w) => w ^ 1n) })).to.be.reverted;
    });
  });
});
