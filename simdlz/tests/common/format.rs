//! FORMAT.md §1 (block v1) in plain, slow Rust: a block builder for hand-made vectors, a parser
//! and a reference decoder ("the model") that applies every MUST-reject rule of §1 literally.
//! Shared, through `#[path]`, with the golden generator; no dependency on simdlz.
//!
//! The model is the spec oracle of the hostile and differential tests: for any bytes, the crate
//! must return `Ok` exactly when the model does, with the same output. Error *classes* are only
//! compared where the format names one (golden D2 vectors), because the order of checks is
//! not specified. `format_model.rs` checks the model itself.
//!
//! ```text
//! 0  u8   tag     0x80 raw; 0x81 / 0x82 / 0x83 = sequences with u8 / u16 / 12-bit offsets;
//!                 + 4 = RLE literals (0x85..=0x87)
//! 1  u8   check   of the header bytes and the block length (`hdr_check`)
//! raw block: the raw_len bytes follow
//! 2  u32  counts  bits 0..14 n_seq, bits 14..31 n_lit, bit 31 = 0
//! 6  u16  lit_comp   only with RLE literals
//! -- literals     n_lit bytes, or lit_comp bytes of runs
//! -- extras       varints in sequence order; their length is what the other sections leave
//! -- groups       4 tokens, then their 4 values offset - 1 (4, 8 or 6 bytes); the last group
//!                 holds the remaining 1..=3 the same way, spare bits 0
//! ```

pub const MAX_BLOCK: usize = 65_536;
pub const MAX_DICT: usize = 65_535;
/// Bytes a block may be longer than its content.
pub const MAX_OVERHEAD: usize = 2;
const G: u64 = 0x9E37_79B9_7F4A_7C15;

pub const RAW: u8 = 0x80;
/// Added to a sequence tag when the literals are runs.
pub const RLE: u8 = 4;

/// How a sequence block stores `offset - 1`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Width {
    U8,
    U16,
    B12,
}

pub const WIDTHS: [Width; 3] = [Width::U8, Width::B12, Width::U16];

impl Width {
    /// The largest offset the width holds.
    pub fn max_offset(self) -> usize {
        match self {
            Width::U8 => 256,
            Width::B12 => 4096,
            Width::U16 => 65_536,
        }
    }
    /// The narrowest width that holds `max_off`: the encoder's choice for a block whose largest
    /// offset it is.
    pub fn narrowest(max_off: usize) -> Width {
        WIDTHS
            .into_iter()
            .find(|w| max_off <= w.max_offset())
            .expect("offset above 65,536")
    }
    /// The tag of a sequence block of this width.
    pub fn tag(self, rle: bool) -> u8 {
        let t = match self {
            Width::U8 => 0x81,
            Width::U16 => 0x82,
            Width::B12 => 0x83,
        };
        t + if rle { RLE } else { 0 }
    }
    /// The bytes of `r` packed values.
    pub fn packed_len(self, r: usize) -> usize {
        match self {
            Width::U8 => r,
            Width::U16 => 2 * r,
            Width::B12 => (3 * r).div_ceil(2),
        }
    }
}

/// The width and literal encoding a sequence tag names; `None` for a raw or reserved tag.
fn seq_tag(tag: u8) -> Option<(Width, bool)> {
    WIDTHS
        .into_iter()
        .flat_map(|w| [(w, false), (w, true)])
        .find(|&(w, rle)| w.tag(rle) == tag)
}

/// Header bytes of a block with this tag: 2 raw, 6 sequences, 8 with RLE literals. For reserved
/// tags (whose header is not specified) the length the low three bits suggest, so that a
/// decoder which ignores the other bits is given a header whose check passes.
pub fn header_len(tag: u8) -> usize {
    match tag & 7 {
        0 => 2,
        1..=3 => 6,
        _ => 8,
    }
}

/// The check byte of a block of `total` bytes: the header (2, 6 or 8 bytes) as a little-endian
/// u64 `w` with byte 1 and the missing bytes 0, then `((((w ^ G) * G) ^ total) * G) >> 56`,
/// wrapping.
pub fn hdr_check(header: &[u8], total: usize) -> u8 {
    let mut b = [0u8; 8];
    b[..header.len()].copy_from_slice(header);
    b[1] = 0;
    let h = (u64::from_le_bytes(b) ^ G).wrapping_mul(G) ^ total as u64;
    (h.wrapping_mul(G) >> 56) as u8
}

/// Recomputes the check byte for the tag's header and the current length (no-op on blocks
/// shorter than 2 bytes).
pub fn seal(b: &mut [u8]) {
    if let Some(&tag) = b.first() {
        seal_as(b, header_len(tag));
    }
}

/// [`seal`] for a header of `hl` bytes.
pub fn seal_as(b: &mut [u8], hl: usize) {
    if b.len() >= 2 {
        b[1] = hdr_check(&b[..hl.min(b.len())], b.len());
    }
}

/// Whether a block of this length is within the limit for `raw_len`.
pub fn fits(block: &[u8], raw_len: usize) -> bool {
    block.len() <= raw_len + MAX_OVERHEAD
}

/// The model's error classes (`Error` variant names).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MErr {
    EmptyInput,
    InputTooLarge,
    BadHeader,
    /// A reserved tag.
    Unsupported,
    Corrupt,
    BadOffset,
    LengthMismatch,
}

/// Shortest varint (§1.6), value < 2^21.
pub fn put_varint(out: &mut Vec<u8>, v: usize) {
    assert!(v < 1 << 21);
    if v < 0x80 {
        out.push(v as u8);
    } else if v < 0x4000 {
        out.push(0x80 | (v & 0x3F) as u8);
        out.push((v >> 6) as u8);
    } else {
        out.push(0xC0 | (v & 0x1F) as u8);
        out.push((v >> 5) as u8);
        out.push((v >> 13) as u8);
    }
}

fn varint(ext: &[u8], e: &mut usize) -> Result<usize, MErr> {
    let i = *e;
    let b0 = *ext.get(i).ok_or(MErr::Corrupt)? as usize;
    let (v, n) = if b0 < 0x80 {
        (b0, 1)
    } else if b0 < 0xC0 {
        let b1 = *ext.get(i + 1).ok_or(MErr::Corrupt)? as usize;
        ((b0 & 0x3F) | (b1 << 6), 2)
    } else if b0 < 0xE0 {
        let b1 = *ext.get(i + 1).ok_or(MErr::Corrupt)? as usize;
        let b2 = *ext.get(i + 2).ok_or(MErr::Corrupt)? as usize;
        ((b0 & 0x1F) | (b1 << 5) | (b2 << 13), 3)
    } else {
        return Err(MErr::Corrupt);
    };
    *e = i + n;
    Ok(v)
}

/// RLE literal section (§1.5): must consume exactly `sec` and produce exactly `n_lit` bytes.
fn rle_decode(sec: &[u8], n_lit: usize) -> Result<Vec<u8>, MErr> {
    let mut out = Vec::with_capacity(n_lit);
    let mut r = 0;
    while r < sec.len() {
        let t = sec[r];
        r += 1;
        if t < 0x80 {
            let len = t as usize + 1;
            if r + len > sec.len() || out.len() + len > n_lit {
                return Err(MErr::Corrupt);
            }
            out.extend_from_slice(&sec[r..r + len]);
            r += len;
        } else {
            let len = (t & 0x7F) as usize + 4;
            if r >= sec.len() || out.len() + len > n_lit {
                return Err(MErr::Corrupt);
            }
            let v = sec[r];
            r += 1;
            out.extend(std::iter::repeat_n(v, len));
        }
    }
    if out.len() != n_lit {
        return Err(MErr::Corrupt);
    }
    Ok(out)
}

/// Greedy RLE literal encoding (any valid §1.5 encoding will do for hand-built vectors).
pub fn rle_encode(lits: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut pending: Vec<u8> = Vec::new();
    let flush = |pending: &mut Vec<u8>, out: &mut Vec<u8>| {
        for c in pending.chunks(128) {
            out.push((c.len() - 1) as u8);
            out.extend_from_slice(c);
        }
        pending.clear();
    };
    let mut i = 0;
    while i < lits.len() {
        let b = lits[i];
        let mut run = 1;
        while i + run < lits.len() && lits[i + run] == b && run < 131 {
            run += 1;
        }
        if run >= 4 {
            flush(&mut pending, &mut out);
            out.push(0x80 | (run - 4) as u8);
            out.push(b);
            i += run;
        } else {
            pending.push(b);
            i += 1;
        }
    }
    flush(&mut pending, &mut out);
    out
}

/// Packs one group's values (`offset - 1`); `spare` fills the bits left over in the last byte of
/// an odd number of 12-bit values.
fn pack(vals: &[u16], width: Width, spare: u8) -> Vec<u8> {
    match width {
        Width::U8 => vals
            .iter()
            .map(|&v| u8::try_from(v).expect("builder: u8 offset"))
            .collect(),
        Width::U16 => vals.iter().flat_map(|v| v.to_le_bytes()).collect(),
        Width::B12 => {
            let mut x = 0u64;
            for (i, &v) in vals.iter().enumerate() {
                assert!(v < 4096, "builder: 12-bit offset");
                x |= (v as u64) << (12 * i);
            }
            if vals.len() % 2 == 1 {
                x |= (spare as u64 & 15) << (12 * vals.len());
            }
            x.to_le_bytes()[..width.packed_len(vals.len())].to_vec()
        }
    }
}

/// The inverse of [`pack`]: `r` values and the spare bits.
fn unpack(b: &[u8], width: Width, r: usize) -> (Vec<u16>, u8) {
    let mut x = [0u8; 8];
    x[..b.len()].copy_from_slice(b);
    let x = u64::from_le_bytes(x);
    let bits = match width {
        Width::U8 => 8,
        Width::U16 => 16,
        Width::B12 => 12,
    };
    let vals = (0..r)
        .map(|i| (x >> (bits * i) & ((1 << bits) - 1)) as u16)
        .collect();
    let used = bits * r;
    let spare = if used < 8 * b.len() {
        (x >> used) as u8
    } else {
        0
    };
    (vals, spare)
}

/// Bytes of the groups of `n_seq` sequences.
pub fn groups_len(n_seq: usize, width: Width) -> usize {
    n_seq + n_seq / 4 * width.packed_len(4) + width.packed_len(n_seq % 4)
}

/// A block whose structure is valid.
#[derive(Clone, Debug)]
pub enum Block {
    Raw(Vec<u8>),
    Seq(Parts),
}

/// Splits a block into its sections: the header rules, the limits and the section sizes. The
/// contents of the literal runs and the sequences are checked by [`model_decode`].
pub fn parse(src: &[u8], raw_len: usize) -> Result<Block, MErr> {
    if raw_len == 0 {
        return Err(MErr::EmptyInput);
    }
    if raw_len > MAX_BLOCK {
        return Err(MErr::InputTooLarge);
    }
    if src.len() < 2 {
        return Err(MErr::BadHeader);
    }
    let tag = src[0];
    let seq = seq_tag(tag);
    if tag != RAW && seq.is_none() {
        return Err(MErr::Unsupported);
    }
    let hl = header_len(tag);
    if src.len() < hl || src[1] != hdr_check(&src[..hl], src.len()) {
        return Err(MErr::BadHeader);
    }
    if src.len() > raw_len + MAX_OVERHEAD {
        return Err(MErr::InputTooLarge);
    }
    let Some((width, rle)) = seq else {
        if src.len() != raw_len + 2 {
            return Err(MErr::LengthMismatch);
        }
        return Ok(Block::Raw(src[2..].to_vec()));
    };
    let counts = u32::from_le_bytes([src[2], src[3], src[4], src[5]]);
    let n_seq = (counts & 0x3FFF) as usize;
    let n_lit = (counts >> 14 & 0x1_FFFF) as usize;
    if counts >> 31 != 0 || n_seq > raw_len / 5 || n_lit > raw_len {
        return Err(MErr::Corrupt);
    }
    let lit_comp = rle.then(|| u16::from_le_bytes([src[6], src[7]]));
    let lit_len = lit_comp.map_or(n_lit, usize::from);
    let groups = groups_len(n_seq, width);
    let body = &src[hl..];
    if lit_len + groups > body.len() {
        return Err(MErr::Corrupt);
    }
    let (lit_sec, rest) = body.split_at(lit_len);
    let (ext, mut g) = rest.split_at(rest.len() - groups);
    let (mut toks, mut offs, mut spare) = (Vec::new(), Vec::new(), 0);
    while toks.len() < n_seq {
        let r = (n_seq - toks.len()).min(4);
        toks.extend_from_slice(&g[..r]);
        let end = r + width.packed_len(r);
        let (vals, s) = unpack(&g[r..end], width, r);
        offs.extend(vals);
        spare |= s;
        g = &g[end..];
    }
    if spare != 0 {
        return Err(MErr::Corrupt);
    }
    Ok(Block::Seq(Parts {
        tag,
        n_seq: n_seq as u32,
        n_lit: n_lit as u32,
        bit31: false,
        lit_comp,
        lit_sec: lit_sec.to_vec(),
        ext: ext.to_vec(),
        toks,
        offs,
        width,
        spare,
    }))
}

/// The reference decoder: FORMAT.md §1 for one block of `raw_len` bytes against `dict`.
pub fn model_decode(src: &[u8], dict: &[u8], raw_len: usize) -> Result<Vec<u8>, MErr> {
    assert!(dict.len() <= MAX_DICT, "model: dictionary too large");
    let p = match parse(src, raw_len)? {
        Block::Raw(b) => return Ok(b),
        Block::Seq(p) => p,
    };
    let n_lit = p.n_lit as usize;
    let lits = if p.lit_comp.is_some() {
        rle_decode(&p.lit_sec, n_lit)?
    } else {
        p.lit_sec.clone()
    };
    let mut out: Vec<u8> = Vec::with_capacity(raw_len);
    let mut l = 0usize; // literal cursor
    let mut e = 0usize; // extras cursor
    for (&t, &v) in p.toks.iter().zip(&p.offs) {
        let mut ll = (t >> 4) as usize;
        if ll == 15 {
            ll += varint(&p.ext, &mut e)?;
        }
        let mut mlc = (t & 15) as usize;
        if mlc == 15 {
            mlc += varint(&p.ext, &mut e)?;
        }
        let ml = mlc + 5;
        let off = v as usize + 1;
        if l + ll > n_lit || out.len() + ll > raw_len {
            return Err(MErr::Corrupt);
        }
        out.extend_from_slice(&lits[l..l + ll]);
        l += ll;
        if off > out.len() + dict.len() {
            return Err(MErr::BadOffset);
        }
        if out.len() + ml > raw_len {
            return Err(MErr::Corrupt);
        }
        copy_match(&mut out, dict, off, ml);
    }
    if e != p.ext.len() {
        return Err(MErr::Corrupt);
    }
    if n_lit - l != raw_len - out.len() {
        return Err(MErr::LengthMismatch);
    }
    out.extend_from_slice(&lits[l..]);
    Ok(out)
}

/// Appends `ml` bytes from `off` back, byte by byte, reaching into `dict` before the output.
fn copy_match(out: &mut Vec<u8>, dict: &[u8], off: usize, ml: usize) {
    for _ in 0..ml {
        let d = out.len();
        let b = if off <= d {
            out[d - off]
        } else {
            dict[dict.len() - (off - d)]
        };
        out.push(b);
    }
}

// ------------------------------------------------------------------ builder

/// One sequence: `lits` literal bytes, then a match of `ml` (>= 5) bytes at `off` (1..=65,536).
#[derive(Clone, Debug)]
pub struct Op {
    pub lits: Vec<u8>,
    pub off: usize,
    pub ml: usize,
}

pub fn op(lits: &[u8], off: usize, ml: usize) -> Op {
    Op {
        lits: lits.to_vec(),
        off,
        ml,
    }
}

/// The fields of a sequence block, editable before [`Parts::assemble`] (for reject vectors) and
/// written as given: nothing here checks that counts and sections agree.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Parts {
    pub tag: u8,
    pub n_seq: u32,
    pub n_lit: u32,
    /// The reserved top bit of the counts.
    pub bit31: bool,
    /// `Some` with RLE literals: the stored `lit_comp`.
    pub lit_comp: Option<u16>,
    pub lit_sec: Vec<u8>,
    pub ext: Vec<u8>,
    pub toks: Vec<u8>,
    /// `offset - 1` of each token.
    pub offs: Vec<u16>,
    /// How `offs` are packed (the tag is independent of it).
    pub width: Width,
    /// The spare bits of a last group with an odd number of 12-bit values.
    pub spare: u8,
}

impl Parts {
    /// The parts of a block with these sections; the counts, the tag and `lit_comp` follow from
    /// them, except `n_lit` (which RLE literals do not show).
    pub fn new(
        width: Width,
        rle: bool,
        n_lit: usize,
        lit_sec: Vec<u8>,
        ext: Vec<u8>,
        toks: Vec<u8>,
        offs: Vec<u16>,
    ) -> Parts {
        Parts {
            tag: width.tag(rle),
            n_seq: toks.len() as u32,
            n_lit: n_lit as u32,
            bit31: false,
            lit_comp: rle.then(|| u16::try_from(lit_sec.len()).expect("builder: lit_comp")),
            lit_sec,
            ext,
            toks,
            offs,
            width,
            spare: 0,
        }
    }

    /// The sealed block.
    pub fn assemble(&self) -> Vec<u8> {
        assert_eq!(
            self.toks.len(),
            self.offs.len(),
            "builder: a value per token"
        );
        assert!(self.n_seq < 1 << 14 && self.n_lit < 1 << 17);
        let counts = self.n_seq | self.n_lit << 14 | (self.bit31 as u32) << 31;
        let mut b = vec![self.tag, 0];
        b.extend_from_slice(&counts.to_le_bytes());
        if let Some(c) = self.lit_comp {
            b.extend_from_slice(&c.to_le_bytes());
        }
        b.extend_from_slice(&self.lit_sec);
        b.extend_from_slice(&self.ext);
        for (t, v) in self.toks.chunks(4).zip(self.offs.chunks(4)) {
            b.extend_from_slice(t);
            b.extend(pack(v, self.width, self.spare));
        }
        seal(&mut b);
        b
    }

    /// The largest offset (0 without sequences).
    pub fn max_offset(&self) -> usize {
        self.offs.iter().map(|&v| v as usize + 1).max().unwrap_or(0)
    }

    /// The extras of a valid block with every varint in its shortest form.
    pub fn shortest_extras(&self) -> Vec<u8> {
        let (mut out, mut e) = (Vec::new(), 0);
        for t in &self.toks {
            for nibble in [t >> 4, t & 15] {
                if nibble == 15 {
                    put_varint(&mut out, varint(&self.ext, &mut e).expect("valid extras"));
                }
            }
        }
        out
    }
}

/// Runs `ops` + `tail` against `dict` (the decode semantics) and returns the output.
pub fn execute(dict: &[u8], ops: &[Op], tail: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    for o in ops {
        out.extend_from_slice(&o.lits);
        assert!(
            o.ml >= 5 && o.off >= 1 && o.off <= out.len() + dict.len(),
            "builder: bad op {o:?} at {}",
            out.len()
        );
        copy_match(&mut out, dict, o.off, o.ml);
    }
    out.extend_from_slice(tail);
    out
}

/// A canonical sequence block for `ops` + `tail`. `width`: `None` picks the narrowest that holds
/// every offset. Returns the parts and the expected output. The block may be longer than the
/// format allows for that output ([`fits`]).
pub fn plan(
    dict: &[u8],
    ops: &[Op],
    tail: &[u8],
    width: Option<Width>,
    rle: bool,
) -> (Parts, Vec<u8>) {
    let expected = execute(dict, ops, tail);
    let max_off = ops.iter().map(|o| o.off).max().unwrap_or(1);
    let width = width.unwrap_or_else(|| Width::narrowest(max_off));
    let mut lits = Vec::new();
    let (mut toks, mut offs, mut ext) = (Vec::new(), Vec::new(), Vec::new());
    for o in ops {
        lits.extend_from_slice(&o.lits);
        let ll = o.lits.len();
        let mlc = o.ml - 5;
        toks.push(((ll.min(15) as u8) << 4) | mlc.min(15) as u8);
        if ll >= 15 {
            put_varint(&mut ext, ll - 15);
        }
        if mlc >= 15 {
            put_varint(&mut ext, mlc - 15);
        }
        offs.push((o.off - 1) as u16);
    }
    lits.extend_from_slice(tail);
    let n_lit = lits.len();
    let lit_sec = if rle { rle_encode(&lits) } else { lits };
    (
        Parts::new(width, rle, n_lit, lit_sec, ext, toks, offs),
        expected,
    )
}

/// A raw block.
pub fn raw_block(data: &[u8]) -> Vec<u8> {
    let mut b = vec![RAW, 0];
    b.extend_from_slice(data);
    seal(&mut b);
    b
}
