//! FORMAT.md §2 in plain, slow Rust: a reference reader and a writer for hand-made frames. Shared,
//! through `#[path]`, with the golden generator; no dependency on simdlz.
//!
//! The reader takes the bytes strictly in order and checks each field as soon as it has it, as a
//! streaming reader does. The writer writes what it is told, valid or not, with the right hashes:
//! a frame that breaks one rule is a [`Header`] or a [`Record`] with one wrong field.

use std::ops::Range;

use xxhash_rust::xxh3::xxh3_64;

use super::format::{model_decode, model_part, MErr};

pub const MAGIC: [u8; 4] = *b"SDLZ";
pub const VERSION: u8 = 3;

// The flags.
pub const DICT: u8 = 1;
pub const CHECKS: u8 = 2;
pub const SIZE: u8 = 4;
pub const TRAILER: u8 = 8;

/// Bit 31 of a trailer's tag: another trailer follows.
pub const MORE: u32 = 1 << 31;

/// Bits 0..17 of a record's word: the length of the block.
pub const TOTAL: u32 = (1 << 17) - 1;
/// Bit 17 of a record's word.
pub const LAST: u32 = 1 << 17;
/// Bit 18 of a record's word.
pub const SHORT: u32 = 1 << 18;
/// Bit 19 of a record's word.
pub const JOINED: u32 = 1 << 19;
/// The most content of a record. Records end at each multiple of it in their block.
pub const PART: usize = 65_536;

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
    pub fn h(&self) -> u32 {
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
    /// The same record, going on in the block of the one before.
    pub fn joined(mut self) -> Record {
        self.word |= JOINED;
        self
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
    let (mut check, mut content) = (0u32, 0usize);
    for r in records {
        let b = r.bytes();
        f.extend(&b);
        if h.flags & CHECKS != 0 {
            check = next_check(&b, h.h(), content as u64, check);
            f.extend(check.to_le_bytes());
        }
        let full = 1usize
            .checked_shl(h.block_log2 as u32)
            .unwrap_or(0)
            .min(PART);
        content += match r.raw_len {
            Some(n) => n,
            None if r.word & LAST != 0 => 0,
            None => full,
        };
    }
    f
}

/// The check of a record with the bytes `record` that starts at `content` in the content, after one
/// with the check `before`.
pub fn next_check(record: &[u8], h: u32, content: u64, before: u32) -> u32 {
    low32(record)
        .wrapping_add(h)
        .wrapping_add(content as u32)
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

/// A trailer with data of an application, and its check.
pub fn own_trailer(h: &Header, tag: u32, data: &[u8]) -> Vec<u8> {
    let check = low32(data).wrapping_add(h.h());
    trailer(h, tag, &[data, &check.to_le_bytes()].concat())
}

/// What the opaque bytes of a trailer with this tag hold for an application. None if the tag is not for
/// applications.
pub fn own_data(h: u32, tag: u32, opaque: &[u8]) -> Option<Result<&[u8], FErr>> {
    if tag != 0 && tag < 0x1_0000 {
        return None;
    }
    let n = opaque.len();
    if n < 4 {
        return Some(Err(FErr::Corrupt));
    }
    let check = u32::from_le_bytes([opaque[n - 4], opaque[n - 3], opaque[n - 2], opaque[n - 1]]);
    let data = &opaque[..n - 4];
    Some(match check == low32(data).wrapping_add(h) {
        true => Ok(data),
        false => Err(FErr::ChecksumMismatch),
    })
}

/// What an index says, right or wrong. Positions count from the start of the frame.
#[derive(Clone, Debug, PartialEq)]
pub struct Index {
    /// Position in the content and in the frame, without the first record.
    pub points: Vec<(u64, u64)>,
    pub content: u64,
    /// The header and all records.
    pub stored: u64,
    pub others: u64,
}

impl Index {
    /// The points of the frame `f`, which starts at 0, one for each block.
    pub fn of(f: &[u8], frame: &Frame) -> Index {
        let (mut points, mut content) = (vec![], 0);
        for r in &frame.records {
            let word = u32::from_le_bytes([f[r.start], f[r.start + 1], f[r.start + 2], 0]);
            let n = match (word & (LAST | SHORT) != 0, word & TOTAL) {
                (false, _) => (1u64 << f[6]).min(PART as u64),
                (true, 0) => 0,
                (true, _) => u16::from_le_bytes([f[r.start + 3], f[r.start + 4]]) as u64 + 1,
            };
            if n > 0 && content > 0 && word & JOINED == 0 {
                points.push((content, r.start as u64));
            }
            content += n;
        }
        Index {
            points,
            content,
            stored: frame.records.last().unwrap().end as u64,
            others: 0,
        }
    }
    /// The trailer. `first` is the length of the header, and `last_check` the check of the last
    /// record, or 0. All hashes fit, whatever the numbers are.
    pub fn trailer(&self, h: &Header, first: u64, last_check: u32) -> Vec<u8> {
        let mut b = Vec::new();
        let mut before = (0, first);
        for p in &self.points {
            for mut v in [p.0.wrapping_sub(before.0), p.1.wrapping_sub(before.1)] {
                while v >= 128 {
                    b.push((v % 128) as u8 + 128);
                    v /= 128;
                }
                b.push(v as u8);
            }
            before = *p;
        }
        b.extend((self.points.len() as u32).to_le_bytes());
        b.extend(self.content.to_le_bytes());
        b.extend(self.stored.to_le_bytes());
        b.extend(self.others.to_le_bytes());
        b.extend((b.len() as u32 + 12).to_le_bytes());
        let check = low32(&b).wrapping_add(h.h()).wrapping_add(last_check);
        b.extend(check.to_le_bytes());
        b.extend(b"SDLX");
        trailer(h, 1, &b)
    }
}

/// The trailers before the index in the golden frame that has several: private data and a tag of an
/// application, without data. Each has its check. `m` is the frame that gets them.
pub fn golden_trailers(m: &Frame) -> [(u32, Vec<u8>); 2] {
    [(0, &b"private data"[..]), (0x1_0000, b"")].map(|(tag, data)| {
        let check = low32(data).wrapping_add(m.h);
        (tag, [data, &check.to_le_bytes()].concat())
    })
}

/// The frame `f`, which starts at 0, has an index and was read as `m`, with these trailers and then an
/// index of its own, with a point after each 64 KiB of content or more, as the crate chooses them.
pub fn with_trailers(f: &[u8], m: &Frame, others: &[(u32, impl AsRef<[u8]>)]) -> Vec<u8> {
    let mut last = 0;
    with_index(f, m, others, |content| {
        let keep = content - last >= 65_536;
        if keep {
            last = content;
        }
        keep
    })
}

/// The same with other points: `keep` is called with the position in the content of each record, in order.
pub fn with_index(
    f: &[u8],
    m: &Frame,
    others: &[(u32, impl AsRef<[u8]>)],
    mut keep: impl FnMut(u64) -> bool,
) -> Vec<u8> {
    let first = m.records[0].start;
    let h = Header {
        version: f[4],
        flags: f[5],
        block_log2: f[6],
        content_size: m.content_size.unwrap_or(0),
        dict_id: match f[5] & DICT {
            0 => 0,
            _ => u32::from_le_bytes(f[first - 5..first - 1].try_into().unwrap()),
        },
    };
    let mut index = Index::of(f, m);
    index.points.retain(|p| keep(p.0));
    let stored = index.stored as usize;
    let check = match h.flags & CHECKS {
        0 => 0,
        _ => u32::from_le_bytes(f[stored - 4..stored].try_into().unwrap()),
    };
    let mut out = f[..stored].to_vec();
    for (tag, data) in others {
        out.extend(trailer(&h, MORE | tag, data.as_ref()));
    }
    index.others = (out.len() - stored) as u64;
    out.extend(index.trailer(&h, first as u64, check));
    out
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
    /// `H`.
    pub h: u32,
    pub content_size: Option<u64>,
    pub content: Vec<u8>,
    /// With their checks.
    pub records: Vec<Range<usize>>,
    /// The tag, without [`MORE`], and the opaque bytes of each trailer.
    pub trailers: Vec<(u32, Range<usize>)>,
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
    // Blocks of a frame with a dictionary have at most 64 KiB.
    let most = if flags & DICT != 0 { 16 } else { 20 };
    if !(8..=most).contains(&block_log2) {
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
    // Where the block of the last record starts in the content, if there is one.
    let mut block_start = None;
    loop {
        let start = r.at;
        let word = r.int(3)? as u32;
        let total = (word & TOTAL) as usize;
        let last = word & LAST != 0;
        let short = word & SHORT != 0;
        let joined = word & JOINED != 0;
        if word & !(TOTAL | LAST | SHORT | JOINED) != 0
            || (last && short)
            || (total == 0 && (!last || joined))
        {
            return Err(FErr::Corrupt);
        }
        // A record can go on in a block only if there is one, and without a dictionary.
        if joined && (block_start.is_none() || dict_id.is_some()) {
            return Err(FErr::Corrupt);
        }
        if !joined {
            block_start = Some(content.len());
        }
        let in_block = content.len() - block_start.unwrap();
        let raw_len = match (last || short, total) {
            (false, _) => block_size.min(PART),
            (true, 0) => 0,
            (true, _) => r.int(2)? as usize + 1,
        };
        // A record ends before its block does, and before the next multiple of 64 KiB in it.
        if in_block + raw_len > block_size || in_block % PART + raw_len > PART || total > raw_len {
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
            check = next_check(&src[start..r.at], h, content.len() as u64, check);
            if r.int(4)? as u32 != check {
                return Err(FErr::ChecksumMismatch);
            }
        }
        if total > 0 {
            let part = if joined {
                let before = &content[content.len() - in_block.min(PART - 1)..];
                model_part(block, before, raw_len, true)
            } else {
                model_decode(block, dict, raw_len)
            };
            content.extend(part.map_err(FErr::Block)?);
        }
        records.push(start..r.at);
        if last {
            break;
        }
    }
    // Trailers. All tags are skipped.
    let mut trailers = Vec::new();
    let mut more = flags & TRAILER != 0;
    while more {
        let b = r.take(8)?;
        let tag = u32::from_le_bytes([b[0], b[1], b[2], b[3]]);
        let n = u32::from_le_bytes([b[4], b[5], b[6], b[7]]) as usize;
        if r.int(4)? as u32 != low32(b).wrapping_add(h) {
            return Err(FErr::ChecksumMismatch);
        }
        r.take(n)?;
        trailers.push((tag & !MORE, r.at - n..r.at));
        more = tag & MORE != 0;
    }
    Ok(Frame {
        flags,
        h,
        content_size,
        content,
        records,
        trailers,
        end: r.at,
    })
}

/// The bytes of the frames that FORMAT.md §2.7 spells out: at the start of each line of its listings, up to
/// two spaces.
pub fn examples() -> Vec<Vec<u8>> {
    let text = std::fs::read_to_string("../FORMAT.md").unwrap();
    let from = text.find("### 2.7").unwrap();
    let to = from + text[from..].find("### 2.8").unwrap();
    let bytes = |l: &str| -> Vec<u8> {
        let hex = l.split("  ").next().unwrap().split_whitespace();
        hex.map(|b| u8::from_str_radix(b, 16).unwrap()).collect()
    };
    let listings = text[from..to].split("```").skip(1).step_by(2);
    listings
        .map(|x| x.lines().flat_map(bytes).collect())
        .collect()
}
