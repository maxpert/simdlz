//! FORMAT.md §2 in plain, slow Rust: a reference reader and a writer for hand-made frames. Shared,
//! through `#[path]`, with the golden generator; no dependency on simdlz.
//!
//! The reader takes the bytes strictly in order and checks each field as soon as it has it, as a
//! streaming reader does. The writer writes what it is told, valid or not, with the right hashes:
//! a frame that breaks one rule is a [`Header`] or a [`Record`] with one wrong field.

use std::ops::Range;

use xxhash_rust::xxh3::xxh3_64;

use super::format::{model_decode, MErr};

pub const MAGIC: [u8; 4] = *b"SDLZ";
pub const VERSION: u8 = 2;

// The flags.
pub const DICT: u8 = 1;
pub const CHECKS: u8 = 2;
pub const SIZE: u8 = 4;
pub const TRAILER: u8 = 8;

/// Bits 0..17 of a record's word: the length of the block.
pub const TOTAL: u32 = (1 << 17) - 1;
/// Bit 17 of a record's word.
pub const LAST: u32 = 1 << 17;
/// Bit 18 of a record's word.
pub const SHORT: u32 = 1 << 18;

pub fn low32(b: &[u8]) -> u32 {
    xxh3_64(b) as u32
}

// ------------------------------------------------------------------ writer

/// The fields of a header. `content_size` and `dict_id` are written if their flag is set.
#[derive(Clone, Debug)]
pub struct Header {
    pub version: u8,
    pub flags: u8,
    pub block_log2: u8,
    pub content_size: u64,
    pub dict_id: u32,
}

impl Header {
    pub fn new(block_size: usize, checks: bool) -> Header {
        assert!(block_size.is_power_of_two());
        Header {
            version: VERSION,
            flags: if checks { CHECKS } else { 0 },
            block_log2: block_size.trailing_zeros() as u8,
            content_size: 0,
            dict_id: 0,
        }
    }
    pub fn size(mut self, n: u64) -> Header {
        self.flags |= SIZE;
        self.content_size = n;
        self
    }
    pub fn dict(mut self, d: &[u8]) -> Header {
        self.flags |= DICT;
        self.dict_id = low32(d);
        self
    }
    pub fn flag(mut self, bits: u8) -> Header {
        self.flags |= bits;
        self
    }
    /// The bytes that `H` covers.
    fn hashed(&self) -> Vec<u8> {
        let mut b = MAGIC.to_vec();
        b.extend([self.version, self.flags, self.block_log2]);
        if self.flags & SIZE != 0 {
            b.extend(self.content_size.to_le_bytes());
        }
        if self.flags & DICT != 0 {
            b.extend(self.dict_id.to_le_bytes());
        }
        b
    }
    fn h(&self) -> u32 {
        low32(&self.hashed())
    }
    pub fn bytes(&self) -> Vec<u8> {
        let mut b = self.hashed();
        b.push(self.h() as u8);
        b
    }
}

/// A record without its check, which depends on the records before it.
#[derive(Clone, Debug)]
pub struct Record {
    pub word: u32,
    pub raw_len: Option<usize>,
    pub block: Vec<u8>,
}

impl Record {
    pub fn full(block: Vec<u8>) -> Record {
        Record {
            word: block.len() as u32,
            raw_len: None,
            block,
        }
    }
    /// A record before the last one that need not be full.
    pub fn short(block: Vec<u8>, raw_len: usize) -> Record {
        Record {
            word: SHORT | block.len() as u32,
            raw_len: Some(raw_len),
            block,
        }
    }
    pub fn last(block: Vec<u8>, raw_len: usize) -> Record {
        Record {
            word: LAST | block.len() as u32,
            raw_len: Some(raw_len),
            block,
        }
    }
    /// The last record of a frame whose content has ended before it.
    pub fn end() -> Record {
        Record {
            word: LAST,
            raw_len: None,
            block: vec![],
        }
    }
    fn bytes(&self) -> Vec<u8> {
        let mut b = self.word.to_le_bytes()[..3].to_vec();
        if let Some(n) = self.raw_len {
            b.extend(((n - 1) as u16).to_le_bytes());
        }
        b.extend(&self.block);
        b
    }
}

/// The header and the records, with their checks if the header has that flag.
pub fn write(h: &Header, records: &[Record]) -> Vec<u8> {
    let mut f = h.bytes();
    let mut check = 0u32;
    for (i, r) in records.iter().enumerate() {
        let b = r.bytes();
        f.extend(&b);
        if h.flags & CHECKS != 0 {
            check = next_check(&b, h.h(), i as u32, check);
            f.extend(check.to_le_bytes());
        }
    }
    f
}

/// The check of record `i` with the bytes `record`, after one with the check `before`.
fn next_check(record: &[u8], h: u32, i: u32, before: u32) -> u32 {
    low32(record)
        .wrapping_add(h)
        .wrapping_add(i)
        .wrapping_add(before)
}

/// The first 12 bytes of a trailer, for `n` more.
pub fn trailer_head(h: &Header, tag: u32, n: u32) -> Vec<u8> {
    let b = [tag.to_le_bytes(), n.to_le_bytes()].concat();
    let n_check = low32(&b).wrapping_add(h.h());
    [&b[..], &n_check.to_le_bytes()].concat()
}

pub fn trailer(h: &Header, tag: u32, opaque: &[u8]) -> Vec<u8> {
    [&trailer_head(h, tag, opaque.len() as u32), opaque].concat()
}

// ------------------------------------------------------------------ reader

/// The errors of §2.6, by the names of the crate's `Error` variants.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FErr {
    BadMagic,
    UnsupportedVersion(u8),
    BadHeader,
    Unsupported,
    DictRequired,
    DictMismatch,
    LimitExceeded,
    Corrupt,
    ChecksumMismatch,
    Truncated,
    Block(MErr),
}

impl FErr {
    /// As the crate's `Error` prints with `{:?}`.
    pub fn class(&self) -> String {
        match self {
            FErr::Block(e) => format!("{e:?}"),
            e => format!("{e:?}"),
        }
    }
}

/// A frame that was read. The ranges are positions in the input.
#[derive(Clone, Debug)]
pub struct Frame {
    pub flags: u8,
    pub content_size: Option<u64>,
    pub content: Vec<u8>,
    /// With their checks.
    pub records: Vec<Range<usize>>,
    /// The opaque bytes of the trailer.
    pub opaque: Range<usize>,
    /// Where the frame ends.
    pub end: usize,
}

/// The input that is left.
struct Input<'a> {
    src: &'a [u8],
    at: usize,
}

impl<'a> Input<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], FErr> {
        let b = self.src[self.at..].get(..n).ok_or(FErr::Truncated)?;
        self.at += n;
        Ok(b)
    }
    /// A little-endian integer of `n` bytes.
    fn int(&mut self, n: usize) -> Result<u64, FErr> {
        let b = self.take(n)?;
        Ok(b.iter().rev().fold(0, |v, &x| v << 8 | x as u64))
    }
}

/// Reads one or more joined frames that end where `src` does. `limit` holds for their content
/// together.
pub fn read(src: &[u8], dict: Option<&[u8]>, limit: u64) -> Result<Vec<u8>, FErr> {
    let mut out = Vec::new();
    let mut at = 0;
    loop {
        let f = read_frame(src, at, dict, limit - out.len() as u64)?;
        out.extend(f.content);
        at = f.end;
        if at == src.len() {
            return Ok(out);
        }
    }
}

/// Reads the frame that starts at `at`.
pub fn read_frame(src: &[u8], at: usize, dict: Option<&[u8]>, limit: u64) -> Result<Frame, FErr> {
    let mut r = Input { src, at };
    // Header.
    let there = &src[at..src.len().min(at + 4)];
    if *there != MAGIC[..there.len()] {
        return Err(FErr::BadMagic);
    }
    r.take(4)?;
    let version = r.take(1)?[0];
    if version != VERSION {
        return Err(FErr::UnsupportedVersion(version));
    }
    let flags = r.take(1)?[0];
    let block_log2 = r.take(1)?[0];
    let content_size = match flags & SIZE {
        0 => None,
        _ => Some(r.int(8)?),
    };
    let dict_id = match flags & DICT {
        0 => None,
        _ => Some(r.int(4)? as u32),
    };
    let h = low32(&src[at..r.at]);
    if r.take(1)?[0] != h as u8 {
        return Err(FErr::BadHeader);
    }
    if flags & !(DICT | CHECKS | SIZE | TRAILER) != 0 {
        return Err(FErr::Unsupported);
    }
    if !(8..=16).contains(&block_log2) {
        return Err(FErr::BadHeader);
    }
    let dict = match (dict_id, dict) {
        (None, _) => &[],
        (Some(_), None) => return Err(FErr::DictRequired),
        (Some(id), Some(d)) if id != low32(d) => return Err(FErr::DictMismatch),
        (Some(_), Some(d)) => d,
    };
    if content_size.is_some_and(|n| n > limit) {
        return Err(FErr::LimitExceeded);
    }
    // Records.
    let block_size = 1usize << block_log2;
    let mut content = Vec::new();
    let mut records = Vec::new();
    let mut check = 0u32;
    loop {
        let start = r.at;
        let word = r.int(3)? as u32;
        let total = (word & TOTAL) as usize;
        let last = word & LAST != 0;
        let short = word & SHORT != 0;
        if word & !(TOTAL | LAST | SHORT) != 0 || (last && short) || (total == 0 && !last) {
            return Err(FErr::Corrupt);
        }
        let raw_len = match (last || short, total) {
            (false, _) => block_size,
            (true, 0) => 0,
            (true, _) => r.int(2)? as usize + 1,
        };
        if raw_len > block_size || total > raw_len {
            return Err(FErr::Corrupt);
        }
        let so_far = (content.len() + raw_len) as u64;
        if content_size.is_some_and(|n| so_far > n || (last && so_far != n)) {
            return Err(FErr::Corrupt);
        }
        if so_far > limit {
            return Err(FErr::LimitExceeded);
        }
        let block = r.take(total)?;
        if flags & CHECKS != 0 {
            check = next_check(&src[start..r.at], h, records.len() as u32, check);
            if r.int(4)? as u32 != check {
                return Err(FErr::ChecksumMismatch);
            }
        }
        if total > 0 {
            content.extend(model_decode(block, dict, raw_len).map_err(FErr::Block)?);
        }
        records.push(start..r.at);
        if last {
            break;
        }
    }
    // Trailer.
    let mut n = 0;
    if flags & TRAILER != 0 {
        // The tag, then n. No tag is known, so all are skipped.
        let b = r.take(8)?;
        n = u32::from_le_bytes([b[4], b[5], b[6], b[7]]) as usize;
        if r.int(4)? as u32 != low32(b).wrapping_add(h) {
            return Err(FErr::ChecksumMismatch);
        }
        r.take(n)?;
    }
    Ok(Frame {
        flags,
        content_size,
        content,
        records,
        opaque: r.at - n..r.at,
        end: r.at,
    })
}
