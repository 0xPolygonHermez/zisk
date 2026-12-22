//! `ziskbin` — compact binary (de)serialization of a [`ZiskRom`].
//!
//! Encodes a fully-built ROM into a small variable-length blob that is embedded
//! in a minimal ELF container (`e_machine = EM_ZISK`, a `.ziskrom` section), so a
//! `.zisk` program can be fed to the existing ELF-based toolchain without RISC-V
//! transpilation. The format is specified in `ziskasm/ziskbin.md`.
//!
//! Only information-bearing fields are stored: fields derived from the opcode are
//! reconstructed on decode via [`ZiskOp::try_from_code`], the instruction address
//! comes from a delta-encoded stream, and the ROM lookup vectors are rebuilt with
//! [`ZiskRom::optimize_instruction_lookup`].

use std::collections::BTreeMap;

use elf::{endian::LittleEndian, ElfBytes};

use crate::{
    zisk_ops::{OpType, ZiskOp},
    DataSection64, ZiskInst, ZiskInstBuilder, ZiskRom,
};

/// Canonical fall-through pc advance (`jmp_offset1`/`jmp_offset2` default). Matches
/// `INST_SIZE` in the ziskasm assembler.
const INST_SIZE: i64 = 4;

/// Container magic tag.
const MAGIC: &[u8; 4] = b"ZKRM";
/// Container format version. 2: r32..r39 are main-trace registers (`SRC_REG` /
/// `STORE_REG`), where version 1 ROMs address them as RAM. 3: the IDs of the zkvmcalls
/// the guest uses follow the data sections, and nothing may follow them. 4: flag f23
/// marks a write_log call site. 5 (`sp` feature only): flags f24 (`set_sp`) and f25
/// (`inc_sp`) carry the sp register update; a build without the feature stays at 4, whose
/// format is version 5 minus those two flags. See ziskbin.md §8.
#[cfg(feature = "sp")]
const VERSION: u8 = 5;
#[cfg(not(feature = "sp"))]
const VERSION: u8 = 4;
/// Private ELF machine id marking a ziskbin ELF ("ZK").
pub const EM_ZISK: u16 = 0x5a4b;
/// Section name holding the ROM container blob.
const SECTION_NAME: &str = ".ziskrom";

// ---------------------------------------------------------------------------
// Varint primitives
// ---------------------------------------------------------------------------

fn put_uvarint(out: &mut Vec<u8>, mut v: u64) {
    loop {
        let byte = (v & 0x7f) as u8;
        v >>= 7;
        if v != 0 {
            out.push(byte | 0x80);
        } else {
            out.push(byte);
            break;
        }
    }
}

fn put_svarint(out: &mut Vec<u8>, v: i64) {
    // zig-zag then LEB128
    put_uvarint(out, ((v << 1) ^ (v >> 63)) as u64);
}

fn put_str(out: &mut Vec<u8>, s: &str) {
    put_uvarint(out, s.len() as u64);
    out.extend_from_slice(s.as_bytes());
}

/// Cursor over a byte slice used by the decoder.
/// LEB128 bytes needed to hold a `u64`: `ceil(64 / 7)` = 10. The final byte contributes
/// only bit 63, so its payload is limited to 0 or 1 (see `Reader::uvarint`).
const UVARINT_MAX_BYTES: usize = 10;

struct Reader<'a> {
    buf: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    fn new(buf: &'a [u8]) -> Self {
        Reader { buf, pos: 0 }
    }

    fn u8(&mut self) -> Result<u8, String> {
        let b = *self.buf.get(self.pos).ok_or("ziskbin: unexpected end of data")?;
        self.pos += 1;
        Ok(b)
    }

    /// Reads an LEB128 unsigned varint (ziskbin.md §5.2), rejecting anything that does
    /// not fit a `u64`.
    ///
    /// A `u64` needs at most `UVARINT_MAX_BYTES` bytes, and the last of those carries
    /// only bit 63 — so its payload must be 0 or 1. A larger payload there would shift
    /// straight out of the `u64` and be discarded, silently decoding a malformed stream
    /// to a *different, plausible* value. Since this data comes from an ELF the decoder
    /// did not produce, that has to be an error rather than a truncation.
    fn uvarint(&mut self) -> Result<u64, String> {
        let mut result: u64 = 0;
        for k in 0..UVARINT_MAX_BYTES {
            let b = self.u8()?;
            let payload = (b & 0x7f) as u64;
            if k == UVARINT_MAX_BYTES - 1 && payload > 1 {
                return Err("ziskbin: uvarint does not fit in u64".to_string());
            }
            result |= payload << (7 * k);
            if b & 0x80 == 0 {
                return Ok(result);
            }
        }
        Err(format!("ziskbin: uvarint longer than {UVARINT_MAX_BYTES} bytes"))
    }

    fn svarint(&mut self) -> Result<i64, String> {
        let u = self.uvarint()?;
        Ok(((u >> 1) as i64) ^ -((u & 1) as i64))
    }

    fn take(&mut self, n: usize) -> Result<&'a [u8], String> {
        let end = self.pos.checked_add(n).ok_or("ziskbin: length overflow")?;
        let slice = self.buf.get(self.pos..end).ok_or("ziskbin: unexpected end of data")?;
        self.pos = end;
        Ok(slice)
    }

    fn string(&mut self) -> Result<String, String> {
        let len = self.uvarint()? as usize;
        let bytes = self.take(len)?;
        String::from_utf8(bytes.to_vec()).map_err(|_| "ziskbin: invalid utf-8".to_string())
    }
}

// ---------------------------------------------------------------------------
// Instruction codec
// ---------------------------------------------------------------------------

/// Flag-bitmap width in bytes. The format defines f0..f27 (ziskbin.md §5.4) at
/// 7 flags per byte, so the bitmap is at most 4 bytes; there is no fifth flag byte.
const FLAG_BYTES: u32 = 4;
/// Flags the format assigns a meaning: f0..f25 (f0..f23 without the `sp` feature). The
/// rest, up to f27, are reserved (ziskbin.md §5.4) and, being unassigned, carry no payload
/// -- see `read_flags`.
#[cfg(feature = "sp")]
const FLAG_DEFINED_MASK: u32 = (1 << 26) - 1;
#[cfg(not(feature = "sp"))]
const FLAG_DEFINED_MASK: u32 = (1 << 24) - 1;
/// The first reserved flag, for error messages.
const FIRST_RESERVED_FLAG: u32 = FLAG_DEFINED_MASK.count_ones();

/// Writes the 7-bits-per-byte flag bitmap (bit 7 = continuation).
fn put_flags(out: &mut Vec<u8>, flags: u32) {
    debug_assert_eq!(flags & !FLAG_DEFINED_MASK, 0, "encoding an undefined flag bit");
    let mut k = 0;
    loop {
        let byte = ((flags >> (7 * k)) & 0x7f) as u8;
        let more = (flags >> (7 * (k + 1))) != 0;
        out.push(byte | if more { 0x80 } else { 0 });
        if !more {
            break;
        }
        k += 1;
    }
}

/// Reads the flag bitmap, rejecting anything the format does not define.
///
/// Both checks matter because the payload stream is positional: payloads follow in
/// ascending flag order, so a flag the decoder does not consume a payload for
/// desynchronizes every later field *and* every later instruction. Silently
/// ignoring an unknown flag is therefore worse than refusing the blob -- new fields
/// arrive with a `VERSION` bump, not by squatting on a reserved bit.
fn read_flags(r: &mut Reader) -> Result<u32, String> {
    let mut flags: u32 = 0;
    let mut terminated = false;
    for k in 0..FLAG_BYTES {
        let b = r.u8()?;
        // Max shift is 7*3 = 21, so the 7 payload bits land in 21..27 and nothing is
        // truncated away -- unlike a 5th byte, whose bits 32..34 a `u32` would drop.
        flags |= ((b & 0x7f) as u32) << (7 * k);
        if b & 0x80 == 0 {
            terminated = true;
            break;
        }
    }
    if !terminated {
        return Err(format!("ziskbin: flag bitmap longer than {FLAG_BYTES} bytes (f0..f27)"));
    }
    let undefined = flags & !FLAG_DEFINED_MASK;
    if undefined != 0 {
        return Err(format!(
            "ziskbin: reserved flag bits set (0x{undefined:08x}); f{FIRST_RESERVED_FLAG}..f27 are \
             reserved"
        ));
    }
    Ok(flags)
}

/// Encodes a single [`ZiskInst`] (opcode + flag bitmap + non-default payloads).
/// `paddr` is supplied by the container's address stream and is not stored here.
fn encode_inst(i: &ZiskInst, out: &mut Vec<u8>) {
    out.push(i.op);

    let mut flags: u32 = 0;
    let mut pay: Vec<u8> = Vec::new();
    macro_rules! bit {
        ($n:expr) => {
            flags |= 1u32 << $n
        };
    }

    if i.a_src != 0 {
        bit!(0);
        put_uvarint(&mut pay, i.a_src);
    }
    if i.a_offset_imm0 != 0 {
        bit!(1);
        put_uvarint(&mut pay, i.a_offset_imm0);
    }
    if i.a_use_sp_imm1 != 0 {
        bit!(2);
        put_uvarint(&mut pay, i.a_use_sp_imm1);
    }
    if i.b_src != 0 {
        bit!(3);
        put_uvarint(&mut pay, i.b_src);
    }
    if i.b_offset_imm0 != 0 {
        bit!(4);
        put_uvarint(&mut pay, i.b_offset_imm0);
    }
    if i.b_use_sp_imm1 != 0 {
        bit!(5);
        put_uvarint(&mut pay, i.b_use_sp_imm1);
    }
    if i.store != 0 {
        bit!(6);
        put_uvarint(&mut pay, i.store);
    }
    if i.store_offset != 0 {
        bit!(7);
        put_svarint(&mut pay, i.store_offset);
    }
    if i.store_pc {
        bit!(8);
    }
    if i.store_use_sp {
        bit!(9);
    }
    if i.set_pc {
        bit!(10);
    }
    if i.end {
        bit!(11);
    }
    if i.ind_width != 0 {
        bit!(12);
        put_uvarint(&mut pay, i.ind_width);
    }
    if i.jmp_offset1 != INST_SIZE {
        bit!(13);
        put_svarint(&mut pay, i.jmp_offset1);
    }
    if i.jmp_offset2 != INST_SIZE {
        bit!(14);
        put_svarint(&mut pay, i.jmp_offset2);
    }
    if !i.verbose.is_empty() {
        bit!(15);
        put_str(&mut pay, &i.verbose);
    }
    if let Some(s) = &i.riscv_inst {
        bit!(16);
        put_str(&mut pay, s);
    }
    if i.index != 0 {
        bit!(17);
        put_uvarint(&mut pay, i.index);
    }
    // f18 (sorted_pc_list_index) is intentionally never encoded: it is ROM layout,
    // re-derived by `optimize_instruction_lookup` on decode (see ziskbin.md §6).
    if let Some(v) = i.next_internal_inst {
        bit!(19);
        put_uvarint(&mut pay, v);
    }
    if let Some(v) = i.external_ref_addr {
        bit!(20);
        put_uvarint(&mut pay, v);
    }
    if let Some(v) = i.meta_rs1 {
        bit!(21);
        pay.push(v);
    }
    if let Some(v) = i.meta_rd {
        bit!(22);
        pay.push(v);
    }
    if i.write_log {
        bit!(23);
    }
    #[cfg(feature = "sp")]
    if i.set_sp {
        bit!(24);
    }
    #[cfg(feature = "sp")]
    if i.inc_sp != 0 {
        bit!(25);
        put_svarint(&mut pay, i.inc_sp);
    }

    put_flags(out, flags);
    out.extend_from_slice(&pay);
}

fn decode_inst(r: &mut Reader, paddr: u64) -> Result<ZiskInst, String> {
    let op = r.u8()?;
    let flags = read_flags(r)?;
    let has = |n: u32| flags & (1u32 << n) != 0;

    let mut i = ZiskInst { paddr, op, ..Default::default() };

    // (1) reconstruct opcode-derived fields
    let z = ZiskOp::try_from_code(op).map_err(|_| format!("ziskbin: invalid opcode 0x{op:02x}"))?;
    i.func = z.get_call_function();
    i.op_str = z.name();
    let ot = z.op_type();
    i.op_type = ot.into();
    i.input_size = z.input_size();
    i.is_precompiled = i.input_size > 0;
    i.is_external_op = ot != OpType::Internal && ot != OpType::Fcall;
    i.m32 = z.name().contains("_w");

    // (2) non-zero canonical defaults
    i.jmp_offset1 = INST_SIZE;
    i.jmp_offset2 = INST_SIZE;

    // (3) overlay present fields, in ascending flag order
    if has(0) {
        i.a_src = r.uvarint()?;
    }
    if has(1) {
        i.a_offset_imm0 = r.uvarint()?;
    }
    if has(2) {
        i.a_use_sp_imm1 = r.uvarint()?;
    }
    if has(3) {
        i.b_src = r.uvarint()?;
    }
    if has(4) {
        i.b_offset_imm0 = r.uvarint()?;
    }
    if has(5) {
        i.b_use_sp_imm1 = r.uvarint()?;
    }
    if has(6) {
        i.store = r.uvarint()?;
    }
    if has(7) {
        i.store_offset = r.svarint()?;
    }
    i.store_pc = has(8);
    i.store_use_sp = has(9);
    i.set_pc = has(10);
    i.end = has(11);
    if has(12) {
        i.ind_width = r.uvarint()?;
    }
    if has(13) {
        i.jmp_offset1 = r.svarint()?;
    }
    if has(14) {
        i.jmp_offset2 = r.svarint()?;
    }
    if has(15) {
        i.verbose = r.string()?;
    }
    if has(16) {
        i.riscv_inst = Some(r.string()?);
    }
    if has(17) {
        i.index = r.uvarint()?;
    }
    if has(18) {
        i.sorted_pc_list_index = r.uvarint()? as usize;
    }
    if has(19) {
        i.next_internal_inst = Some(r.uvarint()?);
    }
    if has(20) {
        i.external_ref_addr = Some(r.uvarint()?);
    }
    if has(21) {
        i.meta_rs1 = Some(r.u8()?);
    }
    if has(22) {
        i.meta_rd = Some(r.u8()?);
    }
    // A write_log call site: the opcode is a plain flag, so its `func` is not derived
    if has(23) {
        if z != ZiskOp::Flag {
            return Err(format!("ziskbin: write_log marks a {}, not a flag", z.name()));
        }
        i.write_log = true;
        i.func = crate::opc_write_log;
    }
    #[cfg(feature = "sp")]
    {
        i.set_sp = has(24);
        if has(25) {
            i.inc_sp = r.svarint()?;
        }
    }

    Ok(i)
}

// ---------------------------------------------------------------------------
// Data section codec
// ---------------------------------------------------------------------------

fn encode_section(s: &DataSection64, out: &mut Vec<u8>) {
    put_uvarint(out, s.addr);
    put_uvarint(out, s.data.len() as u64);
    for w in &s.data {
        out.extend_from_slice(&w.to_le_bytes());
    }
}

fn decode_section(r: &mut Reader) -> Result<DataSection64, String> {
    let addr = r.uvarint()?;
    let n = r.uvarint()? as usize;
    // Take the whole payload first: `n` comes from the blob, so reserving on it before
    // checking what is actually there would let a few bytes request a huge allocation.
    let len = n.checked_mul(8).ok_or("ziskbin: section length overflow")?;
    let data =
        r.take(len)?.chunks_exact(8).map(|c| u64::from_le_bytes(c.try_into().unwrap())).collect();
    Ok(DataSection64 { addr, data })
}

// ---------------------------------------------------------------------------
// ROM container
// ---------------------------------------------------------------------------

/// Serializes a fully-built [`ZiskRom`] into the ziskbin container blob.
pub fn encode_rom(rom: &ZiskRom) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(MAGIC);
    out.push(VERSION);
    out.push(0); // profile: faithful
    put_uvarint(&mut out, rom.insts.len() as u64);
    put_uvarint(&mut out, rom.ro_data_64.len() as u64);
    put_uvarint(&mut out, rom.rw_data_64.len() as u64);

    // Instruction stream: ascending addresses (BTreeMap order), delta-encoded.
    let mut prev = 0u64;
    for (addr, zib) in &rom.insts {
        put_uvarint(&mut out, addr - prev);
        prev = *addr;
        encode_inst(&zib.i, &mut out);
    }

    for s in &rom.ro_data_64 {
        encode_section(s, &mut out);
    }
    for s in &rom.rw_data_64 {
        encode_section(s, &mut out);
    }

    // zkvmcalls the guest uses, ascending (BTreeSet order)
    put_uvarint(&mut out, rom.zkvmcalls.len() as u64);
    for id in &rom.zkvmcalls {
        put_uvarint(&mut out, *id as u64);
    }

    out
}

/// Decodes a ziskbin container blob into a finalized [`ZiskRom`] (with lookup
/// vectors rebuilt via [`ZiskRom::optimize_instruction_lookup`]).
pub fn decode_rom(blob: &[u8]) -> Result<ZiskRom, String> {
    let mut r = Reader::new(blob);
    if r.take(4)? != MAGIC {
        return Err("ziskbin: bad magic".to_string());
    }
    let version = r.u8()?;
    if version != VERSION {
        // Version 5 is version 4 plus the sp flags, which only a build with `sp` reads.
        let hint = match (version, cfg!(feature = "sp")) {
            (5, false) => {
                "; it uses the sp register, so read it with a build that enables \
                           the `sp` feature"
            }
            (4, true) => "; or read it with a build without the `sp` feature",
            _ => "",
        };
        return Err(format!(
            "ziskbin: unsupported version {version} (this build reads version {VERSION}); \
             rebuild the program with `zisk2zisk --elf`{hint}"
        ));
    }
    let _profile = r.u8()?;
    let inst_count = r.uvarint()?;
    let ro_count = r.uvarint()?;
    let rw_count = r.uvarint()?;

    let mut rom = ZiskRom::default();

    let mut prev = 0u64;
    let mut insts = BTreeMap::new();
    for _ in 0..inst_count {
        // Addresses are unique and ascending, so every delta is >= 1 (see ziskbin.md
        // §3.2). A zero delta would silently overwrite the previous instruction.
        let delta = r.uvarint()?;
        if delta == 0 {
            return Err("ziskbin: zero instruction address delta".to_string());
        }
        let addr = prev.checked_add(delta).ok_or("ziskbin: instruction address overflow")?;
        prev = addr;
        let inst = decode_inst(&mut r, addr)?;
        insts.insert(addr, ZiskInstBuilder { i: inst });
    }
    rom.insts = insts;

    for _ in 0..ro_count {
        rom.ro_data_64.push(decode_section(&mut r)?);
    }
    for _ in 0..rw_count {
        rom.rw_data_64.push(decode_section(&mut r)?);
    }
    // Unlike the producers, nothing here has normalized the sections: reject any that would
    // initialize an address twice, or that the ROM trace could not hold
    rom.check_data_sections().map_err(|e| format!("ziskbin: {e}"))?;

    // zkvmcalls the guest uses: strictly ascending 16-bit IDs, so each appears once
    let zkvmcall_count = r.uvarint()?;
    let mut prev_id = None;
    for _ in 0..zkvmcall_count {
        let id = r.uvarint()?;
        let id =
            u16::try_from(id).map_err(|_| format!("ziskbin: zkvmcall ID {id} out of range"))?;
        if prev_id.is_some_and(|prev| id <= prev) {
            return Err("ziskbin: zkvmcall IDs not strictly ascending".to_string());
        }
        prev_id = Some(id);
        rom.zkvmcalls.insert(id);
    }

    // Nothing follows: a decoder must not silently drop data it does not understand
    if r.pos < blob.len() {
        return Err(format!("ziskbin: {} trailing bytes", blob.len() - r.pos));
    }

    rom.optimize_instruction_lookup().map_err(|e| format!("ziskbin: {e}"))?;
    Ok(rom)
}

// ---------------------------------------------------------------------------
// ELF container
// ---------------------------------------------------------------------------

fn w16(out: &mut Vec<u8>, v: u16) {
    out.extend_from_slice(&v.to_le_bytes());
}
fn w32(out: &mut Vec<u8>, v: u32) {
    out.extend_from_slice(&v.to_le_bytes());
}
fn w64(out: &mut Vec<u8>, v: u64) {
    out.extend_from_slice(&v.to_le_bytes());
}

/// Wraps a built [`ZiskRom`] in a minimal ELF64 carrying the ziskbin blob in a
/// `.ziskrom` section, marked with `e_machine = EM_ZISK`.
pub fn rom_to_elf(rom: &ZiskRom) -> Vec<u8> {
    let blob = encode_rom(rom);

    // Section-header string table: "\0.ziskrom\0.shstrtab\0"
    let mut shstrtab = vec![0u8];
    let name_ziskrom = shstrtab.len() as u32;
    shstrtab.extend_from_slice(SECTION_NAME.as_bytes());
    shstrtab.push(0);
    let name_shstrtab = shstrtab.len() as u32;
    shstrtab.extend_from_slice(b".shstrtab");
    shstrtab.push(0);

    const EHSIZE: u64 = 64;
    const SHENTSIZE: u64 = 64;
    let off_blob = EHSIZE;
    let off_shstr = off_blob + blob.len() as u64;
    let off_sh = off_shstr + shstrtab.len() as u64;

    let mut out = Vec::new();

    // ELF header (Elf64, little-endian)
    out.extend_from_slice(&[0x7f, b'E', b'L', b'F', 2, 1, 1, 0]); // magic, ELF64, LE, v1, SysV
    out.extend_from_slice(&[0; 8]); // e_ident padding
    w16(&mut out, 2); // e_type = ET_EXEC
    w16(&mut out, EM_ZISK); // e_machine
    w32(&mut out, 1); // e_version
    w64(&mut out, crate::mem::ROM_ENTRY); // e_entry (nonzero; real entry is in the stream)
    w64(&mut out, 0); // e_phoff
    w64(&mut out, off_sh); // e_shoff
    w32(&mut out, 0); // e_flags
    w16(&mut out, EHSIZE as u16); // e_ehsize
    w16(&mut out, 0); // e_phentsize
    w16(&mut out, 0); // e_phnum
    w16(&mut out, SHENTSIZE as u16); // e_shentsize
    w16(&mut out, 3); // e_shnum (null, .ziskrom, .shstrtab)
    w16(&mut out, 2); // e_shstrndx

    // Section data
    out.extend_from_slice(&blob);
    out.extend_from_slice(&shstrtab);

    // Section headers
    let shdr = |out: &mut Vec<u8>, name, typ, off, size| {
        w32(out, name); // sh_name
        w32(out, typ); // sh_type
        w64(out, 0); // sh_flags
        w64(out, 0); // sh_addr
        w64(out, off); // sh_offset
        w64(out, size); // sh_size
        w32(out, 0); // sh_link
        w32(out, 0); // sh_info
        w64(out, 1); // sh_addralign
        w64(out, 0); // sh_entsize
    };
    shdr(&mut out, 0, 0, 0, 0); // [0] null
    shdr(&mut out, name_ziskrom, 1 /* SHT_PROGBITS */, off_blob, blob.len() as u64);
    shdr(&mut out, name_shstrtab, 3 /* SHT_STRTAB */, off_shstr, shstrtab.len() as u64);

    out
}

/// If `elf` is a ziskbin ELF (`e_machine == EM_ZISK`), extracts and decodes the
/// `.ziskrom` section into a [`ZiskRom`]. Returns `Ok(None)` for a non-ziskbin
/// input, so a caller can fall through to RISC-V transpilation.
pub fn ziskbin2rom(elf: &[u8]) -> Result<Option<ZiskRom>, String> {
    if elf.len() < 20 || elf[0..4] != [0x7f, b'E', b'L', b'F'] {
        return Ok(None);
    }
    if u16::from_le_bytes([elf[18], elf[19]]) != EM_ZISK {
        return Ok(None);
    }

    let file = ElfBytes::<LittleEndian>::minimal_parse(elf)
        .map_err(|e| format!("ziskbin: ELF parse error: {e}"))?;
    let shdr = file
        .section_header_by_name(SECTION_NAME)
        .map_err(|e| format!("ziskbin: section lookup error: {e}"))?
        .ok_or_else(|| format!("ziskbin: missing `{SECTION_NAME}` section"))?;
    let (data, _) =
        file.section_data(&shdr).map_err(|e| format!("ziskbin: section data error: {e}"))?;

    Ok(Some(decode_rom(data)?))
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    /// Signed fields (offsets, `incsp(N)`) take any i64, the extremes included. `v << 1` only
    /// panics for a shift amount of 64 or more, never for bits shifted out, so the zig-zag
    /// encoding is exact for `i64::MIN` even in debug builds.
    #[test]
    fn svarint_round_trips_the_i64_extremes() {
        for v in [i64::MIN, i64::MIN + 1, -1, 0, 1, i64::MAX - 1, i64::MAX] {
            let mut out = Vec::new();
            put_svarint(&mut out, v);
            let mut r = Reader::new(&out);
            assert_eq!(r.svarint().unwrap(), v);
            assert_eq!(r.pos, out.len());
        }
    }

    /// Populates the opcode-derived fields, mirroring what the builder/decoder do,
    /// so a hand-built sample matches a real assembled ROM.
    fn derive(i: &mut ZiskInst) {
        let z = ZiskOp::try_from_code(i.op).unwrap();
        i.func = z.get_call_function();
        i.op_str = z.name();
        let ot = z.op_type();
        i.op_type = ot.into();
        i.input_size = z.input_size();
        i.is_precompiled = i.input_size > 0;
        i.is_external_op = ot != OpType::Internal && ot != OpType::Fcall;
        i.m32 = z.name().contains("_w");
    }

    /// Builds a small ROM by hand using real opcodes.
    fn sample_rom() -> ZiskRom {
        let code = ZiskOp::try_from_name("copyb").unwrap().code();
        let add = ZiskOp::try_from_name("add").unwrap().code();
        let mut rom = ZiskRom::default();

        // instruction at ROM_ENTRY: copyb(imm) -> reg, fall-through
        let mut a = ZiskInst { paddr: crate::mem::ROM_ENTRY, op: code, ..Default::default() };
        a.b_src = crate::SRC_IMM;
        a.b_offset_imm0 = 0x1234;
        a.store = crate::STORE_REG;
        a.store_offset = 80;
        a.jmp_offset1 = INST_SIZE;
        a.jmp_offset2 = INST_SIZE;
        a.index = 0;
        derive(&mut a);
        rom.insts.insert(a.paddr, ZiskInstBuilder { i: a });

        // instruction at ROM_ADDR: add(reg, imm) -> reg with a real branch target
        let mut b = ZiskInst { paddr: crate::mem::ROM_ADDR, op: add, ..Default::default() };
        b.a_src = crate::SRC_REG;
        b.a_offset_imm0 = 40;
        b.b_src = crate::SRC_IMM;
        b.b_offset_imm0 = 8;
        b.store = crate::STORE_REG;
        b.store_offset = 80;
        b.jmp_offset1 = 0x40; // non-default
        b.jmp_offset2 = INST_SIZE;
        b.index = 1;
        derive(&mut b);
        rom.insts.insert(b.paddr, ZiskInstBuilder { i: b });

        rom.ro_data_64.push(DataSection64 { addr: 0xA800_0000, data: vec![0xdead, 0xbeef, 0, 0] });
        rom.rw_data_64.push(DataSection64 { addr: 0xC043_0000, data: vec![0, 1, 2, 0] });
        rom.zkvmcalls = [0x850, 0x8B3].into();
        rom
    }

    fn assert_inst_eq(a: &ZiskInst, b: &ZiskInst) {
        assert_eq!(a.op, b.op);
        assert_eq!(a.paddr, b.paddr);
        assert_eq!(a.a_src, b.a_src);
        assert_eq!(a.a_offset_imm0, b.a_offset_imm0);
        assert_eq!(a.a_use_sp_imm1, b.a_use_sp_imm1);
        assert_eq!(a.b_src, b.b_src);
        assert_eq!(a.b_offset_imm0, b.b_offset_imm0);
        assert_eq!(a.b_use_sp_imm1, b.b_use_sp_imm1);
        assert_eq!(a.store, b.store);
        assert_eq!(a.store_offset, b.store_offset);
        assert_eq!(a.store_pc, b.store_pc);
        assert_eq!(a.store_use_sp, b.store_use_sp);
        assert_eq!(a.set_pc, b.set_pc);
        #[cfg(feature = "sp")]
        assert_eq!(a.set_sp, b.set_sp);
        #[cfg(feature = "sp")]
        assert_eq!(a.inc_sp, b.inc_sp);
        assert_eq!(a.ind_width, b.ind_width);
        assert_eq!(a.end, b.end);
        assert_eq!(a.jmp_offset1, b.jmp_offset1);
        assert_eq!(a.jmp_offset2, b.jmp_offset2);
        assert_eq!(a.index, b.index);
        assert_eq!(a.op_str, b.op_str);
        assert_eq!(a.input_size, b.input_size);
        assert_eq!(a.is_external_op, b.is_external_op);
        assert_eq!(a.m32, b.m32);
        assert_eq!(a.write_log, b.write_log);
        assert_eq!(a.func as usize, b.func as usize);
    }

    #[test]
    fn rom_round_trip() {
        let rom = sample_rom();
        let decoded = decode_rom(&encode_rom(&rom)).unwrap();

        assert_eq!(decoded.insts.len(), rom.insts.len());
        for (addr, zib) in &rom.insts {
            assert_inst_eq(&decoded.insts[addr].i, &zib.i);
        }
        assert_eq!(decoded.ro_data_64.len(), 1);
        assert_eq!(decoded.ro_data_64[0].addr, 0xA800_0000);
        assert_eq!(decoded.ro_data_64[0].data, vec![0xdead, 0xbeef, 0, 0]);
        assert_eq!(decoded.rw_data_64[0].data, vec![0, 1, 2, 0]);
        assert_eq!(decoded.zkvmcalls, rom.zkvmcalls);
    }

    #[test]
    fn encode_is_stable() {
        let rom = sample_rom();
        let first = encode_rom(&rom);
        let second = encode_rom(&decode_rom(&first).unwrap());
        assert_eq!(first, second, "re-encoding a decoded ROM must be byte-identical");
    }

    /// Decodes `sample_rom` with its data sections replaced, and returns the error
    fn decode_with_sections(ro: Vec<DataSection64>, rw: Vec<DataSection64>) -> Result<(), String> {
        let mut rom = sample_rom();
        rom.ro_data_64 = ro;
        rom.rw_data_64 = rw;
        decode_rom(&encode_rom(&rom)).map(|_| ())
    }

    fn section(addr: u64, words: usize) -> DataSection64 {
        DataSection64 { addr, data: (1..=words as u64).collect() }
    }

    /// Two sections that initialize the same address would put two INIT claims for it in the
    /// ROM trace, and rom_data.pil would let the prover serve each load from either one
    #[test]
    fn rejects_overlapping_data_sections() {
        use crate::mem::{RAM_ADDR, ROM_ADDR};
        let rom_data = ROM_ADDR + 0x1000;
        for (ro, rw) in [
            // The issue's reproducer: two RO sections at the same address
            (vec![section(rom_data, 4), section(rom_data, 4)], vec![]),
            // A partial overlap, and one that only shows once the sections are sorted
            (vec![section(rom_data, 8), section(rom_data + 32, 4)], vec![]),
            (vec![section(rom_data + 64, 4), section(rom_data, 12)], vec![]),
            // RW against RW, and an RO section in RAM against an RW one
            (vec![], vec![section(RAM_ADDR, 4), section(RAM_ADDR + 24, 4)]),
            (vec![section(RAM_ADDR + 0x100, 4)], vec![section(RAM_ADDR + 0x100, 4)]),
            // Empty sections inside another one, which broke the Rust emulator's section search
            (
                vec![section(rom_data, 4), section(rom_data + 16, 0), section(rom_data + 24, 0)],
                vec![],
            ),
        ] {
            let err = decode_with_sections(ro.clone(), rw.clone()).unwrap_err();
            assert!(err.contains("overlapping data sections"), "{ro:x?} {rw:x?}: {err}");
        }

        // Adjacent sections, in any order, are fine, and so are empty ones outside the others or
        // at their ends
        let ro = vec![
            section(rom_data + 32, 4),
            section(rom_data, 4),
            section(rom_data, 0),
            section(rom_data + 32, 0),
            section(rom_data + 0x100, 0),
        ];
        let rw = vec![section(RAM_ADDR, 4), section(RAM_ADDR + 32, 4)];
        decode_with_sections(ro, rw).unwrap();
    }

    #[test]
    fn rejects_malformed_data_sections() {
        use crate::mem::{RAM_ADDR, RAM_SIZE, ROM_ADDR, ROM_ADDR_MAX};
        for (ro, rw, expected) in [
            (vec![section(ROM_ADDR + 4, 4)], vec![], "not aligned to 8 bytes"),
            (vec![], vec![section(RAM_ADDR + 1, 4)], "not aligned to 8 bytes"),
            (vec![section(ROM_ADDR, 3)], vec![], "not a multiple of 4"),
            (vec![], vec![section(RAM_ADDR, 5)], "not a multiple of 4"),
            (vec![section(ROM_ADDR - 32, 4)], vec![], "outside ROM and RAM"),
            (vec![section(ROM_ADDR_MAX + 1 - 16, 4)], vec![], "outside ROM and RAM"),
            (vec![], vec![section(ROM_ADDR, 4)], "outside RAM"),
            (vec![], vec![section(RAM_ADDR + RAM_SIZE - 16, 4)], "outside RAM"),
            (vec![section(u64::MAX - 7, 4)], vec![], "overflows"),
        ] {
            let err = decode_with_sections(ro.clone(), rw.clone()).unwrap_err();
            assert!(err.contains(expected), "{ro:x?} {rw:x?}: expected {expected:?}, got {err}");
        }

        // Read-only data in RAM is what elf2rom makes of a read-only, non-executable segment there
        decode_with_sections(vec![section(RAM_ADDR, 4)], vec![section(RAM_ADDR + 32, 4)]).unwrap();
    }

    /// A blob of an older version is refused (version 1 addressed r32..r39 as RAM;
    /// version 2 had no zkvmcall IDs, so a ROM that uses zkvm_random_u64 would lose them;
    /// version 3 had no write_log marker, so its call sites would stop printing).
    #[test]
    fn rejects_other_versions() {
        for version in [1, 2, 3] {
            let mut blob = encode_rom(&sample_rom());
            blob[MAGIC.len()] = version;
            let err = decode_rom(&blob).unwrap_err();
            assert!(err.contains(&format!("unsupported version {version}")), "{err}");
        }
    }

    #[test]
    fn rejects_unordered_or_out_of_range_zkvmcall_ids() {
        for ids in [vec![0x8B3, 0x850], vec![0x850, 0x850], vec![1 << 16]] {
            let mut blob = blob_header(0, 0, 0);
            put_uvarint(&mut blob, ids.len() as u64);
            for id in &ids {
                put_uvarint(&mut blob, *id);
            }
            assert!(decode_rom(&blob).is_err(), "{ids:x?}");
        }
    }

    #[test]
    fn rejects_trailing_bytes() {
        let mut blob = encode_rom(&sample_rom());
        blob.push(0);
        let err = decode_rom(&blob).unwrap_err();
        assert!(err.contains("1 trailing bytes"), "{err}");
    }

    /// Header for a hand-built blob with the given section/instruction counts.
    fn blob_header(inst_count: u64, ro_count: u64, rw_count: u64) -> Vec<u8> {
        let mut blob = Vec::new();
        blob.extend_from_slice(MAGIC);
        blob.push(VERSION);
        blob.push(0); // profile
        put_uvarint(&mut blob, inst_count);
        put_uvarint(&mut blob, ro_count);
        put_uvarint(&mut blob, rw_count);
        blob
    }

    #[test]
    fn rejects_zero_address_delta() {
        // Two records for the same address: the second must be rejected rather than
        // silently replacing the first in the BTreeMap.
        let rom = sample_rom();
        let (addr, zib) = rom.insts.iter().next().unwrap();
        let mut blob = blob_header(2, 0, 0);
        put_uvarint(&mut blob, *addr);
        encode_inst(&zib.i, &mut blob);
        put_uvarint(&mut blob, 0);
        encode_inst(&zib.i, &mut blob);
        put_uvarint(&mut blob, 0); // no zkvmcalls

        let err = decode_rom(&blob).unwrap_err();
        assert!(err.contains("zero instruction address delta"), "{err}");
    }

    #[test]
    fn rejects_oversized_section_length() {
        // A word count with no payload behind it must error out, not reserve on it.
        let mut blob = blob_header(0, 1, 0);
        put_uvarint(&mut blob, 0xA800_0000); // section addr
        put_uvarint(&mut blob, 1 << 40); // 8 TiB of words, payload absent
        let err = decode_rom(&blob).unwrap_err();
        assert!(err.contains("unexpected end of data"), "{err}");

        // A count whose byte length overflows usize is caught before the read.
        let mut blob = blob_header(0, 1, 0);
        put_uvarint(&mut blob, 0xA800_0000);
        put_uvarint(&mut blob, u64::MAX);
        let err = decode_rom(&blob).unwrap_err();
        assert!(err.contains("section length overflow"), "{err}");
    }

    #[test]
    fn rejects_overlong_flag_bitmap() {
        // The bitmap is 4 bytes (f0..f27); a 5th byte is not part of the format. Its
        // low bits would land at 28..31 and its top three at 32..34, which a u32 drops
        // silently -- so it must be refused rather than truncated.
        let mut blob = blob_header(1, 0, 0);
        put_uvarint(&mut blob, 0x1000); // address
        blob.push(0); // opcode
        blob.extend_from_slice(&[0x80, 0x80, 0x80, 0x80, 0x7f]); // 5 flag bytes

        let err = decode_rom(&blob).unwrap_err();
        assert!(err.contains("flag bitmap longer than"), "{err}");
    }

    #[test]
    fn rejects_reserved_flag_bits() {
        // Reserved flags carry no payload, so a decoder that ignored them would read the
        // next instruction's bytes as this one's fields. The first reserved flag is f26
        // (bit 5 of flag byte 3) with the `sp` feature, f24 (bit 3) without it.
        let mut blob = blob_header(1, 0, 0);
        put_uvarint(&mut blob, 0x1000);
        blob.push(0);
        let first_reserved = 1u8 << (FIRST_RESERVED_FLAG - 21);
        blob.extend_from_slice(&[0x80, 0x80, 0x80, first_reserved]); // terminated

        let err = decode_rom(&blob).unwrap_err();
        assert!(err.contains("reserved flag bits set"), "{err}");
    }

    /// An instruction using every sp field: sp-relative a, b (indirect) and store, plus
    /// set_sp and a negative inc_sp (f24, f25)
    #[cfg(feature = "sp")]
    fn sp_inst() -> ZiskInst {
        let mut i = ZiskInst {
            paddr: crate::mem::ROM_ADDR + 8,
            op: ZiskOp::Add.code(),
            ..Default::default()
        };
        derive(&mut i);
        i.a_src = crate::SRC_MEM;
        i.a_offset_imm0 = (-16_i64) as u64;
        i.a_use_sp_imm1 = 1;
        i.b_src = crate::SRC_IND;
        i.b_offset_imm0 = 8;
        i.b_use_sp_imm1 = 1;
        i.ind_width = 4;
        i.store = crate::STORE_MEM;
        i.store_offset = -24;
        i.store_use_sp = true;
        i.set_sp = true;
        i.inc_sp = -32;
        i
    }

    #[cfg(feature = "sp")]
    #[test]
    fn sp_fields_round_trip() {
        let mut rom = sample_rom();
        let i = sp_inst();
        let addr = i.paddr;
        rom.insts.insert(addr, ZiskInstBuilder { i });
        let decoded = decode_rom(&encode_rom(&rom)).unwrap();
        assert_inst_eq(&decoded.insts[&addr].i, &rom.insts[&addr].i);
        assert!(decoded.insts[&addr].i.uses_sp());
    }

    /// A write_log call site: a `flag` marked write_log, whose `func` prints
    fn write_log_site() -> ZiskInst {
        let flag = ZiskOp::Flag.code();
        let mut i = ZiskInst { paddr: crate::mem::ROM_ADDR + 4, op: flag, ..Default::default() };
        derive(&mut i);
        i.a_src = crate::SRC_REG;
        i.a_offset_imm0 = 10;
        i.b_src = crate::SRC_REG;
        i.b_offset_imm0 = 11;
        i.meta_rd = Some(7); // f22, so f23 shares the 4th flag byte with another flag
        i.write_log = true;
        i.func = crate::opc_write_log;
        i
    }

    #[test]
    fn accepts_the_full_defined_flag_range() {
        // f23 (f25 with `sp`) is the highest assigned flag and sits in the 4th byte, so a legitimate
        // 4-byte bitmap must still decode.
        let mut rom = sample_rom();
        let site = write_log_site();
        rom.insts.insert(site.paddr, ZiskInstBuilder { i: site });
        #[cfg(feature = "sp")]
        rom.insts.insert(crate::mem::ROM_ADDR + 8, ZiskInstBuilder { i: sp_inst() });
        let decoded = decode_rom(&encode_rom(&rom)).unwrap();
        for (addr, zib) in &rom.insts {
            assert_inst_eq(&decoded.insts[addr].i, &zib.i);
        }
    }

    /// The marker is all that tells a write_log site from a plain flag, whose `func` the
    /// decoder would otherwise derive from the opcode
    #[test]
    fn write_log_sites_keep_their_func() {
        let mut rom = sample_rom();
        let site = write_log_site();
        let addr = site.paddr;
        rom.insts.insert(addr, ZiskInstBuilder { i: site });
        let decoded = decode_rom(&encode_rom(&rom)).unwrap();
        let i = &decoded.insts[&addr].i;
        assert!(i.write_log);
        assert_eq!(i.func as usize, crate::opc_write_log as *const () as usize);
        assert_eq!(i.op_str, "flag");
    }

    #[test]
    fn rejects_write_log_on_other_ops() {
        let mut rom = sample_rom();
        let (_, zib) = rom.insts.iter_mut().next().unwrap();
        zib.i.write_log = true;
        let err = decode_rom(&encode_rom(&rom)).unwrap_err();
        assert!(err.contains("not a flag"), "{err}");
    }

    #[test]
    fn uvarint_round_trips_u64_max() {
        // 10 bytes with a final payload of exactly 1 is the largest legal encoding.
        let mut buf = Vec::new();
        put_uvarint(&mut buf, u64::MAX);
        assert_eq!(buf.len(), UVARINT_MAX_BYTES);
        assert_eq!(Reader::new(&buf).uvarint().unwrap(), u64::MAX);
    }

    #[test]
    fn rejects_uvarint_exceeding_u64() {
        // Same 10 bytes, but the final payload is 2: bit 64. Shifting it into a u64
        // discards it, so the blob would decode to a *different* value than it encodes
        // (here: 0 in the top bit instead of overflow). It must be refused.
        let mut buf = vec![0xffu8; UVARINT_MAX_BYTES - 1];
        buf.push(0x02);
        let err = Reader::new(&buf).uvarint().unwrap_err();
        assert!(err.contains("does not fit in u64"), "{err}");

        // A full 7-bit payload in the last byte is the same bug, one step louder.
        let mut buf = vec![0xffu8; UVARINT_MAX_BYTES - 1];
        buf.push(0x7f);
        assert!(Reader::new(&buf).uvarint().unwrap_err().contains("does not fit in u64"));
    }

    #[test]
    fn rejects_uvarint_longer_than_u64() {
        // Continuation set on every byte: an 11th byte would be needed.
        let buf = vec![0x80u8; UVARINT_MAX_BYTES];
        let err = Reader::new(&buf).uvarint().unwrap_err();
        assert!(err.contains("longer than"), "{err}");
    }

    #[test]
    fn elf_round_trip() {
        let rom = sample_rom();
        let elf = rom_to_elf(&rom);
        assert_eq!(&elf[0..4], b"\x7fELF");
        assert_eq!(u16::from_le_bytes([elf[18], elf[19]]), EM_ZISK);

        let decoded = ziskbin2rom(&elf).unwrap().expect("should be a ziskbin ELF");
        assert_eq!(decoded.insts.len(), rom.insts.len());
        assert_eq!(decoded.zkvmcalls, rom.zkvmcalls);

        // A non-ziskbin buffer yields None (fall through to RISC-V).
        assert!(ziskbin2rom(b"not an elf").unwrap().is_none());
    }
}
