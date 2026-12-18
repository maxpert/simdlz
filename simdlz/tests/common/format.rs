//! FORMAT.md §1 (block v1) in plain, slow Rust: a block builder for hand-made vectors and a
//! reference decoder ("the model") that applies every MUST-reject rule of §1 literally.
//! Shared, through `#[path]`, with the golden generator; no dependency on simdlz.
//!
//! The model is the spec oracle of the hostile and differential tests: for any bytes, the crate
//! must return `Ok` exactly when the model does, with the same output. Error *classes* are only
//! compared where FORMAT/DESIGN name one (golden D2 vectors), because the order of checks is
//! not specified.

pub const MAX_BLOCK: usize = 65_536;
pub const MAX_DICT: usize = 65_535;
pub const MAX_BLOCK_BYTES: usize = MAX_BLOCK + 8;
const G: u64 = 0x9E37_79B9_7F4A_7C15;

/// §1.2: `((x ^ G) * G) >> 56`, x = header as LE u64 with byte 7 taken as 0.
pub fn hdr_check(h: &[u8]) -> u8 {
    let mut b = [0u8; 8];
    b.copy_from_slice(&h[..8]);
    b[7] = 0;
    ((u64::from_le_bytes(b) ^ G).wrapping_mul(G) >> 56) as u8
}

/// Recomputes byte 7 (no-op on blocks shorter than 8 bytes).
pub fn seal(b: &mut [u8]) {
    if b.len() >= 8 {
        b[7] = hdr_check(b);
    }
}

/// Sets `comp_len` to `len - 8` and reseals (for truncated or extended mutants).
pub fn reseal_len(b: &mut [u8]) {
    if b.len() >= 8 {
        let c = (b.len() - 8) as u32;
        b[3..7].copy_from_slice(&c.to_le_bytes());
        seal(b);
    }
}

/// The model's error classes (DESIGN.md §2 names).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MErr {
    EmptyInput,
    InputTooLarge,
    BadHeader,
    /// A reserved block type, literal encoding or offset width (review round 2, R2).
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

/// The reference decoder: FORMAT.md §1 for one block of `raw_len` bytes against `dict`.
pub fn model_decode(src: &[u8], dict: &[u8], raw_len: usize) -> Result<Vec<u8>, MErr> {
    if raw_len == 0 {
        return Err(MErr::EmptyInput);
    }
    if raw_len > MAX_BLOCK {
        return Err(MErr::InputTooLarge);
    }
    assert!(dict.len() <= MAX_DICT, "model: dictionary too large");
    // §1.2 header
    if src.len() < 8 || src[1] != 0 || src[2] != 0 || src[7] != hdr_check(src) {
        return Err(MErr::BadHeader);
    }
    let comp = u32::from_le_bytes([src[3], src[4], src[5], src[6]]) as usize;
    if src.len() != 8 + comp {
        return Err(MErr::BadHeader);
    }
    if src.len() > MAX_BLOCK_BYTES {
        return Err(MErr::InputTooLarge);
    }
    let p = &src[8..];
    match src[0] {
        0 => {
            // §1.3 raw
            if p.len() != raw_len {
                return Err(MErr::LengthMismatch);
            }
            return Ok(p.to_vec());
        }
        1 => {}
        _ => return Err(MErr::Unsupported),
    }
    // §1.4 sequence block
    if p.len() < 12 {
        return Err(MErr::Corrupt);
    }
    let rd32 = |i: usize| u32::from_le_bytes([p[i], p[i + 1], p[i + 2], p[i + 3]]) as usize;
    let n_seq = rd32(0);
    let n_lit = rd32(4);
    let (lit_enc, b9, b10, ow) = (p[8], p[9], p[10], p[11]);
    if lit_enc > 1 || ow > 1 {
        return Err(MErr::Unsupported);
    }
    if b9 != 0 || b10 != 0 {
        return Err(MErr::Corrupt);
    }
    if n_seq > raw_len / 5 || n_lit > raw_len {
        return Err(MErr::Corrupt);
    }
    let (q, lit_sec_len) = if lit_enc == 1 {
        if p.len() < 16 {
            return Err(MErr::Corrupt);
        }
        (16, rd32(12))
    } else {
        (12, n_lit)
    };
    let w = if ow == 1 { 1usize } else { 2 };
    let after = p.len() - q; // bytes after the fixed part
    if lit_sec_len > after || after - lit_sec_len < 32 || n_seq * (1 + w) > after - lit_sec_len {
        return Err(MErr::Corrupt);
    }
    let lit_sec = &p[q..q + lit_sec_len];
    let lits: Vec<u8> = if lit_enc == 1 {
        rle_decode(lit_sec, n_lit)?
    } else {
        lit_sec.to_vec()
    };
    let rest = &p[q + lit_sec_len..];
    let tok = &rest[..n_seq];
    let offs = &rest[n_seq..n_seq + n_seq * w];
    let ext = &rest[n_seq + n_seq * w..];

    let mut out: Vec<u8> = Vec::with_capacity(raw_len);
    let mut l = 0usize; // literal cursor
    let mut e = 0usize; // extras cursor
    for i in 0..n_seq {
        let t = tok[i];
        let mut ll = (t >> 4) as usize;
        if ll == 15 {
            ll += varint(ext, &mut e)?;
        }
        let mut mlc = (t & 15) as usize;
        if mlc == 15 {
            mlc += varint(ext, &mut e)?;
        }
        let ml = mlc + 5;
        let off = if w == 1 {
            offs[i] as usize + 1
        } else {
            u16::from_le_bytes([offs[2 * i], offs[2 * i + 1]]) as usize + 1
        };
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
    if n_lit - l != raw_len - out.len() {
        return Err(MErr::LengthMismatch);
    }
    out.extend_from_slice(&lits[l..n_lit]);
    // §1.6 / §1.7: extras fully consumed, then exactly pad_len zero bytes.
    let pad_len = 32usize.saturating_sub(n_seq * (1 + w) + e);
    if ext.len() - e != pad_len || ext[e..].iter().any(|&b| b != 0) {
        return Err(MErr::Corrupt);
    }
    Ok(out)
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

/// The fields of a sequence block, editable before [`Parts::assemble`] (for reject vectors).
#[derive(Clone, Debug)]
pub struct Parts {
    pub typ: u8,
    pub hdr_reserved: [u8; 2],
    pub n_seq: u32,
    pub n_lit: u32,
    pub lit_enc: u8,
    pub b9: u8,
    pub b10: u8,
    pub ow: u8,
    /// `Some` for lit_enc 1: the stored `lit_comp`.
    pub lit_comp: Option<u32>,
    pub lit_sec: Vec<u8>,
    pub toks: Vec<u8>,
    pub offs: Vec<u8>,
    pub ext: Vec<u8>,
    pub pad: Vec<u8>,
}

impl Parts {
    pub fn payload(&self) -> Vec<u8> {
        let mut p = Vec::new();
        p.extend_from_slice(&self.n_seq.to_le_bytes());
        p.extend_from_slice(&self.n_lit.to_le_bytes());
        p.extend_from_slice(&[self.lit_enc, self.b9, self.b10, self.ow]);
        if let Some(c) = self.lit_comp {
            p.extend_from_slice(&c.to_le_bytes());
        }
        p.extend_from_slice(&self.lit_sec);
        p.extend_from_slice(&self.toks);
        p.extend_from_slice(&self.offs);
        p.extend_from_slice(&self.ext);
        p.extend_from_slice(&self.pad);
        p
    }
    /// Header (comp_len from the payload, sealed) + payload.
    pub fn assemble(&self) -> Vec<u8> {
        let p = self.payload();
        let mut b = vec![self.typ, self.hdr_reserved[0], self.hdr_reserved[1]];
        b.extend_from_slice(&(p.len() as u32).to_le_bytes());
        b.push(0);
        b.extend_from_slice(&p);
        seal(&mut b);
        b
    }
    /// The canonical pad for the current tokens, offsets and extras.
    pub fn canonical_pad(&self) -> Vec<u8> {
        vec![0u8; 32usize.saturating_sub(self.toks.len() + self.offs.len() + self.ext.len())]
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
        for _ in 0..o.ml {
            let d = out.len();
            let b = if o.off <= d {
                out[d - o.off]
            } else {
                dict[dict.len() - (o.off - d)]
            };
            out.push(b);
        }
    }
    out.extend_from_slice(tail);
    out
}

/// A canonical sequence block for `ops` + `tail`. `off8`: `None` picks u8 offsets when every
/// offset is <= 256. Returns the parts and the expected output.
pub fn plan(
    dict: &[u8],
    ops: &[Op],
    tail: &[u8],
    off8: Option<bool>,
    rle: bool,
) -> (Parts, Vec<u8>) {
    let expected = execute(dict, ops, tail);
    let off8 = off8.unwrap_or_else(|| ops.iter().all(|o| o.off <= 256));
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
        if off8 {
            assert!(o.off <= 256);
            offs.push((o.off - 1) as u8);
        } else {
            offs.extend_from_slice(&((o.off - 1) as u16).to_le_bytes());
        }
    }
    lits.extend_from_slice(tail);
    let (lit_enc, lit_comp, lit_sec) = if rle {
        let s = rle_encode(&lits);
        (1, Some(s.len() as u32), s)
    } else {
        (0, None, lits.clone())
    };
    let mut parts = Parts {
        typ: 1,
        hdr_reserved: [0, 0],
        n_seq: ops.len() as u32,
        n_lit: lits.len() as u32,
        lit_enc,
        b9: 0,
        b10: 0,
        ow: off8 as u8,
        lit_comp,
        lit_sec,
        toks,
        offs,
        ext,
        pad: vec![],
    };
    parts.pad = parts.canonical_pad();
    (parts, expected)
}

/// A raw block (§1.3).
pub fn raw_block(data: &[u8]) -> Vec<u8> {
    let mut b = vec![0u8, 0, 0];
    b.extend_from_slice(&(data.len() as u32).to_le_bytes());
    b.push(0);
    b.extend_from_slice(data);
    seal(&mut b);
    b
}
