//! FORMAT.md §1 in plain, slow Rust: a reference decoder ("the model") that applies every rule
//! literally, a parser, and a builder for hand-made blocks. Shared, through `#[path]`, with the
//! golden generator; no dependency on simdlz.
//!
//! The model is the oracle of the hostile and differential tests: for any bytes, the crate must
//! return `Ok` exactly when the model does, with the same output. The kind of error is compared
//! only for the blocks of set D2, which break one rule each. `format_model.rs` checks the model
//! itself.
//!
//! ```text
//! raw block      the raw_len bytes, nothing else
//! coded block    u16  bits 0..15 (0..16 if raw_len > 4096) n_ops; bit 15 = narrow
//!                --   literals
//!                --   offsets, last first: u16 each, or 12 bits each if narrow
//!                --   n_ops tokens
//! ```

use std::ops::RangeInclusive;

pub const MAX_BLOCK: usize = 65_536;
pub const MAX_DICT: usize = 65_535;
/// The largest `raw_len` whose block can be narrow.
pub const NARROW_MAX: usize = 4096;
/// Bit 15 of the header of a narrow block.
pub const NARROW: u16 = 0x8000;
/// The first token without a match, and the number of tokens that have one.
pub const FIRST_LITERAL_TOKEN: u8 = 238;

/// FORMAT.md §1.4, one row per line of its table: whether the match repeats the last offset, the
/// literals, and the match lengths, which take the tokens from 0 up in this order.
#[rustfmt::skip]
#[allow(clippy::single_range_in_vec_init)]
pub const ROWS: [(bool, u8, &[RangeInclusive<u8>]); 20] = [
    (false, 0, &[5..=32]),
    (false, 1, &[5..=19, 30..=32]),
    (false, 2, &[5..=18, 30..=30, 32..=32]),
    (false, 3, &[5..=20, 22..=22, 28..=28, 30..=32]),
    (false, 4, &[5..=16, 18..=19, 21..=21, 30..=32]),
    (false, 5, &[5..=18, 20..=20, 25..=25, 29..=29, 32..=32]),
    (false, 6, &[5..=17, 19..=19, 25..=25, 28..=28]),
    (false, 7, &[5..=14, 16..=16]),
    (false, 8, &[5..=15]),
    (false, 9, &[5..=11]),
    (false, 10, &[5..=11]),
    (false, 11, &[5..=10]),
    (false, 12, &[5..=10]),
    (false, 13, &[5..=9]),
    (false, 14, &[5..=10]),
    (false, 15, &[5..=9]),
    (true, 0, &[1..=32]),
    (true, 1, &[5..=7, 15..=15, 32..=32]),
    (true, 2, &[6..=6]),
    (true, 9, &[7..=7]),
];

/// What a token stands for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Shape {
    /// Literals to copy: 0..=16, 32 or 48.
    pub ll: usize,
    /// Match bytes to copy after them: 0..=32.
    pub ml: usize,
    /// The match is at the offset of the match before it. `false` without a match.
    pub rep: bool,
}

impl Shape {
    /// The op takes the next offset of the block.
    pub fn takes_offset(self) -> bool {
        self.ml > 0 && !self.rep
    }
}

/// The meaning of every token.
pub fn shapes() -> [Shape; 256] {
    let lits = |ll| Shape {
        ll,
        ml: 0,
        rep: false,
    };
    let mut t = [lits(0); 256];
    let mut i = 0;
    for (rep, ll, lengths) in ROWS {
        for ml in lengths.iter().cloned().flatten() {
            t[i] = Shape {
                ll: ll as usize,
                ml: ml as usize,
                rep,
            };
            i += 1;
        }
    }
    assert_eq!(i, FIRST_LITERAL_TOKEN as usize);
    t[238] = lits(32);
    t[239] = lits(48);
    for k in 1..=16 {
        t[239 + k] = lits(k);
    }
    t
}

/// The model's error classes (`Error` variant names).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MErr {
    EmptyInput,
    InputTooLarge,
    BadHeader,
    /// An op count of 0.
    Unsupported,
    Corrupt,
    BadOffset,
    LengthMismatch,
}

/// Bytes of `n` stored offsets.
pub fn offsets_len(n: usize, narrow: bool) -> usize {
    if narrow {
        (3 * n).div_ceil(2)
    } else {
        2 * n
    }
}

/// A block whose sections are where they should be.
#[derive(Clone, Debug)]
pub enum Block {
    Raw(Vec<u8>),
    Coded(Parts),
}

/// Splits a block into its sections (FORMAT.md §1.3). What the ops do is checked by
/// [`model_decode`].
pub fn parse(src: &[u8], raw_len: usize) -> Result<Block, MErr> {
    if raw_len == 0 {
        return Err(MErr::EmptyInput);
    }
    if raw_len > MAX_BLOCK || src.len() > raw_len {
        return Err(MErr::InputTooLarge);
    }
    if src.len() == raw_len {
        return Ok(Block::Raw(src.to_vec()));
    }
    if src.len() < 3 {
        return Err(MErr::BadHeader);
    }
    let head = u16::from_le_bytes([src[0], src[1]]);
    let narrow = raw_len <= NARROW_MAX && head & NARROW != 0;
    let n_ops = if narrow { head & !NARROW } else { head };
    if n_ops == 0 {
        return Err(MErr::Unsupported);
    }
    let body = &src[2..];
    if n_ops as usize > body.len() {
        return Err(MErr::Corrupt);
    }
    let (rest, toks) = body.split_at(body.len() - n_ops as usize);
    let shapes = shapes();
    let n_off = toks
        .iter()
        .filter(|&&t| shapes[t as usize].takes_offset())
        .count();
    let off_len = offsets_len(n_off, narrow);
    if off_len > rest.len() {
        return Err(MErr::Corrupt);
    }
    let (lits, stored) = rest.split_at(rest.len() - off_len);
    let (offs, spare) = unpack(stored, n_off, narrow);
    Ok(Block::Coded(Parts {
        narrow,
        n_ops,
        lits: lits.to_vec(),
        offs,
        toks: toks.to_vec(),
        spare,
    }))
}

/// Reads `n` offsets from the end of `stored` towards its start.
fn unpack(stored: &[u8], n: usize, narrow: bool) -> (Vec<u16>, u8) {
    let mut offs = Vec::new();
    let mut spare = 0;
    let mut at = stored.len();
    while offs.len() < n {
        if !narrow {
            at -= 2;
            offs.push(u16::from_le_bytes([stored[at], stored[at + 1]]));
        } else if n - offs.len() >= 2 {
            at -= 3;
            let v =
                stored[at] as u32 | (stored[at + 1] as u32) << 8 | (stored[at + 2] as u32) << 16;
            offs.push((v >> 12) as u16);
            offs.push((v & 0xFFF) as u16);
        } else {
            at -= 2;
            let v = u16::from_le_bytes([stored[at], stored[at + 1]]);
            offs.push(v >> 4);
            spare = (v & 15) as u8;
        }
    }
    assert_eq!(at, 0);
    (offs, spare)
}

/// The inverse of [`unpack`].
fn pack(offs: &[u16], narrow: bool, spare: u8) -> Vec<u8> {
    let mut chunks: Vec<Vec<u8>> = Vec::new();
    if narrow {
        for p in offs.chunks(2) {
            assert!(p.iter().all(|&o| o < 4096), "builder: 12-bit offset");
            chunks.push(match *p {
                [first, second] => {
                    let v = (first as u32) << 12 | second as u32;
                    v.to_le_bytes()[..3].to_vec()
                }
                [last] => (last << 4 | spare as u16 & 15).to_le_bytes().to_vec(),
                _ => unreachable!(),
            });
        }
    } else {
        chunks.extend(offs.iter().map(|o| o.to_le_bytes().to_vec()));
    }
    chunks.reverse();
    chunks.concat()
}

/// The reference decoder: FORMAT.md §1 for one block of `raw_len` bytes against `dict`.
pub fn model_decode(src: &[u8], dict: &[u8], raw_len: usize) -> Result<Vec<u8>, MErr> {
    assert!(dict.len() <= MAX_DICT, "model: dictionary too large");
    let p = match parse(src, raw_len)? {
        Block::Raw(b) => return Ok(b),
        Block::Coded(p) => p,
    };
    // A narrow block has no dictionary, even if the decoder has one.
    let dict = if p.narrow { &[][..] } else { dict };
    let shapes = shapes();
    let mut out: Vec<u8> = Vec::with_capacity(raw_len);
    let mut lits = p.lits.iter();
    let mut offs = p.offs.iter();
    let mut off = None;
    for &t in &p.toks {
        let s = shapes[t as usize];
        for _ in 0..s.ll {
            out.push(*lits.next().ok_or(MErr::Corrupt)?);
        }
        if s.ml == 0 {
            continue;
        }
        if s.takes_offset() {
            off = offs.next().map(|&o| o as usize);
        }
        let off = off.ok_or(MErr::Corrupt)?;
        if off < s.ml {
            return Err(MErr::Corrupt);
        }
        if off > out.len() + dict.len() {
            return Err(MErr::BadOffset);
        }
        if out.len() + s.ml > raw_len {
            return Err(MErr::LengthMismatch);
        }
        copy_match(&mut out, dict, off, s.ml);
    }
    out.extend(lits);
    if out.len() != raw_len {
        return Err(MErr::LengthMismatch);
    }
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

/// One op: `lits`, then `ml` bytes (0: no match) from `off` back. With `rep` the token says
/// "the last offset", and `off` must be that one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Op {
    pub lits: Vec<u8>,
    pub off: usize,
    pub ml: usize,
    pub rep: bool,
}

/// An op that takes a new offset.
pub fn op(lits: &[u8], off: usize, ml: usize) -> Op {
    Op {
        lits: lits.to_vec(),
        off,
        ml,
        rep: false,
    }
}

/// `ml` more bytes at `off`, the offset of the op before.
pub fn rep(off: usize, ml: usize) -> Op {
    Op {
        rep: true,
        ..op(b"", off, ml)
    }
}

/// An op of literals only: 1..=16, 32 or 48.
pub fn lits(l: &[u8]) -> Op {
    op(l, 0, 0)
}

/// The token of a shape, if there is one.
pub fn token(s: Shape) -> Option<u8> {
    shapes().iter().position(|&x| x == s).map(|t| t as u8)
}

/// Any number of literals and a match of any length >= 5 as ops: literals in ops of 48, 32 and
/// up to 16, the match in pieces of up to 32 bytes that are not longer than `off` (>= 5).
pub fn seq(l: &[u8], off: usize, ml: usize) -> Vec<Op> {
    assert!(
        off >= 5 && ml >= 5,
        "no token for offset {off}, length {ml}"
    );
    let mut v = literal_ops(l);
    let first = ml.min(off).min(32);
    v.push(op(b"", off, first));
    let mut rest = ml - first;
    while rest > 0 {
        let k = rest.min(off).min(32);
        v.push(rep(off, k));
        rest -= k;
    }
    v
}

/// `l` as ops without a match.
pub fn literal_ops(mut l: &[u8]) -> Vec<Op> {
    let mut v = Vec::new();
    while !l.is_empty() {
        let k = match l.len() {
            48.. => 48,
            32.. => 32,
            n => n.min(16),
        };
        v.push(lits(&l[..k]));
        l = &l[k..];
    }
    v
}

/// The fields of a coded block, editable before [`Parts::assemble`] (for invalid blocks) and
/// written as given: nothing here checks that they agree.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Parts {
    pub narrow: bool,
    /// Without the narrow bit.
    pub n_ops: u16,
    pub lits: Vec<u8>,
    /// In the order in which the ops use them.
    pub offs: Vec<u16>,
    pub toks: Vec<u8>,
    /// The 4 bits next to an odd last 12-bit offset.
    pub spare: u8,
}

impl Parts {
    pub fn assemble(&self) -> Vec<u8> {
        let head = if self.narrow {
            assert!(self.n_ops < NARROW, "builder: op count of a narrow block");
            self.n_ops | NARROW
        } else {
            self.n_ops
        };
        [
            &head.to_le_bytes()[..],
            &self.lits,
            &pack(&self.offs, self.narrow, self.spare),
            &self.toks,
        ]
        .concat()
    }

    pub fn max_offset(&self) -> usize {
        self.offs.iter().copied().max().unwrap_or(0).into()
    }
}

/// Runs `ops` and `tail` against `dict` and returns the output.
pub fn execute(dict: &[u8], ops: &[Op], tail: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut last = 0;
    for o in ops {
        out.extend_from_slice(&o.lits);
        if o.ml == 0 {
            continue;
        }
        let at = out.len();
        assert!(
            o.off >= o.ml && o.off <= at + dict.len() && (!o.rep || o.off == last),
            "builder: bad op {o:?} at {at}"
        );
        last = o.off;
        copy_match(&mut out, dict, o.off, o.ml);
    }
    out.extend_from_slice(tail);
    out
}

/// The parts of the block for `ops` and `tail`, and its expected output. The block may be too
/// long for that output to be valid ([`fits`]).
pub fn plan(dict: &[u8], ops: &[Op], tail: &[u8], narrow: bool) -> (Parts, Vec<u8>) {
    let expected = execute(dict, ops, tail);
    let offs: Vec<u16> = ops
        .iter()
        .filter(|o| o.ml > 0 && !o.rep)
        .map(|o| u16::try_from(o.off).expect("builder: offset"))
        .collect();
    let toks: Vec<u8> = ops
        .iter()
        .map(|o| {
            let shape = Shape {
                ll: o.lits.len(),
                ml: o.ml,
                rep: o.rep,
            };
            token(shape).unwrap_or_else(|| panic!("builder: no token for {shape:?}"))
        })
        .collect();
    let mut lits: Vec<u8> = ops.iter().flat_map(|o| o.lits.iter().copied()).collect();
    lits.extend_from_slice(tail);
    let p = Parts {
        narrow,
        n_ops: u16::try_from(toks.len()).expect("builder: op count"),
        lits,
        offs,
        toks,
        spare: 0,
    };
    (p, expected)
}

/// Whether a coded block is short enough for `raw_len`: one of that length is a raw block.
pub fn fits(block: &[u8], raw_len: usize) -> bool {
    block.len() < raw_len
}
