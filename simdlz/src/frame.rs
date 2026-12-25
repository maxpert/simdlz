//! Frames: a container for data of any length (feature `frame`).
//!
//! A frame splits its content into blocks. It stores their lengths, a check of each block (optional)
//! and an identifier of the dictionary, if there is one.
//!
//! - [`compress`] and [`decompress`] work in memory, on the whole content at once.
//! - [`Writer`] and [`Reader`] work on streams, such as files, pipes and sockets.
//! - [`Encoder`] and [`Decoder`] are what is inside: they take and give slices of any size, and do no
//!   input or output. Use them where [`std::io`] does not fit, as in asynchronous code.
//!
//! All of them write and read the same format.
//!
//! ```
//! use simdlz::frame::{self, FrameOptions};
//!
//! let data = b"abcdefgh".repeat(50_000);
//! let packed = frame::compress(&data, None, &FrameOptions::new())?;
//!
//! // The last argument is the largest content to accept.
//! let back = frame::decompress(&packed, None, 1 << 20)?;
//! assert_eq!(back, data);
//! # Ok::<(), simdlz::Error>(())
//! ```
//!
//! # Streams
//!
//! ```
//! use std::io::{Read, Write};
//! use simdlz::frame::{FrameOptions, Reader, Writer};
//!
//! let mut writer = Writer::new(Vec::new(), &FrameOptions::new());
//! writer.write_all(b"content of ")?;
//! writer.write_all(b"any length")?;
//! let packed = writer.finish()?;
//!
//! let mut back = String::new();
//! Reader::new(&packed[..]).read_to_string(&mut back)?;
//! assert_eq!(back, "content of any length");
//! # Ok::<(), std::io::Error>(())
//! ```
//!
//! Streams work with limited memory. They are for:
//!
//! - **data that is larger than memory**, or whose length is not known in advance;
//! - **systems with little memory, or many connections at once.** A stream needs a small, fixed
//!   amount, for any length of content. You choose it with the block size:
//!
//!   | Block size | [`Encoder`], [`Writer`] | [`Decoder`], [`Reader`] |
//!   |---:|---:|---:|
//!   | 256 bytes | 4 KiB | 1 KiB |
//!   | 4 KiB | 26 KiB | 9 KiB |
//!   | 16 KiB | 87 KiB | 33 KiB |
//!   | 64 KiB (default) | 298 KiB | 129 KiB |
//!
//!   With a dictionary, an encoder needs more: the length of the dictionary and 20 to 100 KiB. A
//!   decoder does not. [`Encoder::max_memory`] and [`Decoder::max_memory`] compute it;
//! - **pipes and networks.** Content comes out as soon as its block is there, and a
//!   [flush](std::io::Write::flush) sends what there is so far.
//!
//! Each block is checked before a stream returns it, unless the frame has no checks. But the content
//! is complete only at the end of the frame: when [`Reader`] returns 0, or [`Decoder`] says
//! [`Status::Done`].
//!
//! For input that you do not trust, set two limits: [`Decoder::set_max_block_size`] for the memory,
//! and [`Decoder::set_max_content`] for the length of the content, which has no limit by default.
//! [`Reader::with_decoder`] takes a decoder with these limits.
//!
//! # Dictionaries
//!
//! [`compress`] and [`decompress`] take a dictionary as their second argument. For a stream, give it
//! to the [`Encoder`] or the [`Decoder`]:
//!
//! ```
//! use std::io::{Read, Write};
//! use simdlz::frame::{Decoder, Encoder, FrameOptions, Reader, Writer};
//! use simdlz::{Dict, EncoderDict};
//!
//! let encoder_dict = EncoderDict::new(b"the quick brown fox")?;
//! let encoder = Encoder::with_dict(&FrameOptions::new(), &encoder_dict);
//! let mut writer = Writer::with_encoder(Vec::new(), encoder);
//! writer.write_all(b"a quick brown fox")?;
//! let packed = writer.finish()?;
//!
//! let mut decoder = Decoder::new();
//! decoder.set_dict(&Dict::new(b"the quick brown fox")?)?;
//! let mut back = String::new();
//! Reader::with_decoder(&packed[..], decoder).read_to_string(&mut back)?;
//! assert_eq!(back, "a quick brown fox");
//! # Ok::<(), std::io::Error>(())
//! ```
//!
//! The frame stores an identifier of the dictionary, not the dictionary. Without the dictionary, or
//! with another one, reading is an error. [`Reader::info`] tells which one a frame needs. Streams
//! that use the same dictionary share its memory.
//!
//! # Asynchronous code
//!
//! The crate does not depend on an asynchronous runtime. An [`Encoder`] or a [`Decoder`] never
//! waits: the caller does that, between two calls. `Socket` stands for the type of your runtime:
//!
//! ```
//! use simdlz::frame::{Decoder, Status};
//! # use std::{future::Future, io, pin::pin, task::{Context, Poll, Waker}};
//! # struct Socket(Vec<u8>);
//! # impl Socket {
//! #     async fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
//! #         let n = buf.len().min(self.0.len());
//! #         buf[..n].copy_from_slice(&self.0[..n]);
//! #         self.0.drain(..n);
//! #         Ok(n)
//! #     }
//! # }
//!
//! async fn receive(socket: &mut Socket) -> io::Result<Vec<u8>> {
//!     let mut decoder = Decoder::new();
//!     decoder.set_max_content(1 << 20);
//!     let mut input = vec![0; 16 * 1024];
//!     let mut output = vec![0; simdlz::decompressed_buffer_len(64 * 1024)];
//!     let (mut at, mut end) = (0, 0);
//!     let mut content = Vec::new();
//!     loop {
//!         let p = decoder.decode(&input[at..end], &mut output)?;
//!         at += p.read;
//!         content.extend_from_slice(&output[..p.written]);
//!         match p.status {
//!             Status::Done => return Ok(content), // `input[at..end]` is what follows the frame.
//!             Status::NeedInput => {
//!                 (at, end) = (0, socket.read(&mut input).await?);
//!                 if end == 0 {
//!                     decoder.finish()?; // Here always an error: the frame is cut short.
//!                 }
//!             }
//!             _ => {}
//!         }
//!     }
//! }
//! # let packed = simdlz::frame::compress(&[7; 100_000], None, &Default::default())?;
//! # let mut socket = Socket(packed);
//! # let mut future = pin!(receive(&mut socket));
//! # let Poll::Ready(content) = future.as_mut().poll(&mut Context::from_waker(Waker::noop())) else { unreachable!() };
//! # assert_eq!(content?, [7; 100_000]);
//! # Ok::<(), io::Error>(())
//! ```
//!
//! # What the checks find
//!
//! With checks (the default), a block that is damaged, missing, repeated or in the wrong place is an
//! error, except once in 2^32 times. The checks cover the stored bytes. They do not find a mistake
//! made while compressing or decompressing. Two more things are not found:
//!
//! - whole frames that are missing or in the wrong place where several are joined, so also a cut
//!   exactly between two frames;
//! - damage in the data that a trailer holds. This crate skips it.
//!
//! **Without checks, damage may go unnoticed.** Blocks that do not compress are stored as they are,
//! and no damage in them is noticed.
//!
//! **The checks are no protection against an attacker.** They are XXH3 hashes without a key: anyone
//! can change a frame and make the checks fit.

// The layout is in FORMAT.md, section 2. This file has the parts of it and the functions that work in
// memory; the encoder and the decoder for streams are in files of their own. Each part has functions
// that take the bytes that are there and say how many the part needs, so they work for input that
// arrives in pieces: `header_len` and `Header::parse`, `head_len` and `Records::read`,
// `Records::verify`, `trailer_len`. None of them needs more than one record in memory.

use xxhash_rust::xxh3::xxh3_64;

mod buffer;
mod decoder;
mod encoder;
mod io;

pub use decoder::{Decoder, FrameInfo};
pub use encoder::Encoder;
pub use io::{Reader, Writer};

use crate::enc::DIRECT_ROOM;
use crate::{Compressor, Decompressor, Dict, DictDecompressor, EncoderDict, Error, APPEND_ROOM};

const MAGIC: [u8; 4] = *b"SDLZ";
const VERSION: u8 = 2;

// The flags of the header. The other bits are reserved.
const DICT: u8 = 1;
const CHECKS: u8 = 2;
const SIZE: u8 = 4;
const TRAILER: u8 = 8;

/// Magic, version, flags and block_log2: what every header starts with.
const HEADER_FIXED: usize = 7;
const HEADER_MAX: usize = HEADER_FIXED + 8 + 4 + 1;

/// Bytes of a record's word, and of the word with `raw_len` behind it.
const WORD: usize = 3;
const HEAD_MAX: usize = WORD + 2;
/// Bits 0..17 of the word: the length of the block.
const TOTAL: u32 = (1 << 17) - 1;
/// Bit 17 of the word: the record is the last one.
const LAST: u32 = 1 << 17;
/// Bit 18 of the word: the record is not the last one, and its block need not be full.
const SHORT: u32 = 1 << 18;
const CHECK: usize = 4;

/// The bytes of a trailer before the opaque ones: tag, length and check.
const TRAILER_HEAD: usize = 12;

/// A coded block decodes to less than this many times its length.
const MAX_EXPANSION: usize = 32;

/// Options for [`compress`], [`Writer`] and [`Encoder`]: the checks and the block size.
///
/// ```
/// use simdlz::frame::FrameOptions;
///
/// let options = FrameOptions::new().checksum(false).block_size(4096)?;
/// # let packed = simdlz::frame::compress(&[1; 10_000], None, &options)?;
/// # assert_eq!(simdlz::frame::decompress(&packed, None, 10_000)?, [1; 10_000]);
/// # Ok::<(), simdlz::Error>(())
/// ```
#[derive(Debug, Clone)]
pub struct FrameOptions {
    checksum: bool,
    block_log2: u8,
}

impl FrameOptions {
    /// The default options: checks, and blocks of 65,536 bytes.
    pub fn new() -> FrameOptions {
        FrameOptions {
            checksum: true,
            block_log2: 16,
        }
    }
    /// Sets whether the frame stores a check of each block. The default is `true`.
    ///
    /// A check takes 4 bytes and covers the bytes as they are stored, so damage is found before a
    /// block is decompressed. Without checks, damage may go unnoticed; in a block that is stored
    /// uncompressed, it always does.
    pub fn checksum(mut self, on: bool) -> FrameOptions {
        self.checksum = on;
        self
    }
    /// Sets the number of content bytes per block. The default is 65,536, which usually gives the
    /// smallest frame.
    ///
    /// # Errors
    ///
    /// [`Error::InvalidParams`] if `bytes` is not a power of two from 256 to 65,536.
    pub fn block_size(mut self, bytes: usize) -> Result<FrameOptions, Error> {
        if !bytes.is_power_of_two() || !(256..=65_536).contains(&bytes) {
            return Err(Error::InvalidParams);
        }
        self.block_log2 = bytes.trailing_zeros() as u8;
        Ok(self)
    }
}

impl Default for FrameOptions {
    fn default() -> FrameOptions {
        FrameOptions::new()
    }
}

/// What a call of an [`Encoder`] or a [`Decoder`] did.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Progress {
    /// How many bytes of the input it took, from the start.
    pub read: usize,
    /// How many bytes it wrote to the start of the output. The rest of the output is unspecified.
    pub written: usize,
    /// What to do next.
    pub status: Status,
}

impl Progress {
    fn new(read: usize, written: usize, status: Status) -> Progress {
        Progress {
            read,
            written,
            status,
        }
    }
}

/// What an [`Encoder`] or a [`Decoder`] needs next. A loop that does what it says
/// always makes progress.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    /// All of the input was taken, and nothing waits to be written. Pass more input, or finish.
    NeedInput,
    /// Call again with room in the output, and with the input that is left.
    NeedOutput,
    /// The frame is complete, and all of it was delivered.
    Done,
}

fn low32(b: &[u8]) -> u32 {
    xxh3_64(b) as u32
}

/// The little-endian integer in `b`, of at most 8 bytes.
fn int(b: &[u8]) -> u64 {
    b.iter().rev().fold(0, |v, &x| v << 8 | x as u64)
}

/// The first `n` bytes of `b`, and the rest.
fn split(b: &[u8], n: usize) -> Result<(&[u8], &[u8]), Error> {
    b.split_at_checked(n).ok_or(Error::Truncated)
}

// ------------------------------------------------------------------ header

/// The fields of a header.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Header {
    block_log2: u8,
    checks: bool,
    trailer: bool,
    content_size: Option<u64>,
    dict_id: Option<u32>,
}

/// The length of the header that starts with `b`, as far as `b` tells: if it is more than there is,
/// more may be needed once that many bytes are there. Checks the magic and the version.
fn header_len(b: &[u8]) -> Result<usize, Error> {
    let there = b.len().min(MAGIC.len());
    if b[..there] != MAGIC[..there] {
        return Err(Error::BadMagic);
    }
    match b.get(4) {
        Some(&v) if v != VERSION => return Err(Error::UnsupportedVersion(v)),
        _ => {}
    }
    if b.len() < HEADER_FIXED {
        return Ok(HEADER_FIXED);
    }
    let size = if b[5] & SIZE != 0 { 8 } else { 0 };
    let dict = if b[5] & DICT != 0 { 4 } else { 0 };
    Ok(HEADER_FIXED + size + dict + 1)
}

impl Header {
    /// Reads the header `b`, of [`header_len`] bytes. Also returns H, the hash that the checks use.
    fn parse(b: &[u8]) -> Result<(Header, u32), Error> {
        let (hashed, header_check) = b.split_at(b.len() - 1);
        let h = low32(hashed);
        let (flags, block_log2) = (b[5], b[6]);
        if header_check[0] != h as u8 {
            return Err(Error::BadHeader);
        }
        // Before the fields: with a flag of a later version they may mean something else.
        if flags & !(DICT | CHECKS | SIZE | TRAILER) != 0 {
            return Err(Error::Unsupported);
        }
        if !(8..=16).contains(&block_log2) {
            return Err(Error::BadHeader);
        }
        let fields = &hashed[HEADER_FIXED..];
        let (size, id) = fields.split_at(if flags & SIZE != 0 { 8 } else { 0 });
        let header = Header {
            block_log2,
            checks: flags & CHECKS != 0,
            trailer: flags & TRAILER != 0,
            content_size: (flags & SIZE != 0).then(|| int(size)),
            dict_id: (flags & DICT != 0).then(|| int(id) as u32),
        };
        Ok((header, h))
    }
    /// Writes the header to `dst`. Returns its length and H.
    fn write(&self, dst: &mut [u8; HEADER_MAX]) -> (usize, u32) {
        let flag = |on: bool, bit: u8| if on { bit } else { 0 };
        dst[..4].copy_from_slice(&MAGIC);
        dst[4] = VERSION;
        dst[5] = flag(self.dict_id.is_some(), DICT)
            | flag(self.checks, CHECKS)
            | flag(self.content_size.is_some(), SIZE)
            | flag(self.trailer, TRAILER);
        dst[6] = self.block_log2;
        let mut n = HEADER_FIXED;
        if let Some(size) = self.content_size {
            dst[n..n + 8].copy_from_slice(&size.to_le_bytes());
            n += 8;
        }
        if let Some(id) = self.dict_id {
            dst[n..n + 4].copy_from_slice(&id.to_le_bytes());
            n += 4;
        }
        let h = low32(&dst[..n]);
        dst[n] = h as u8;
        (n + 1, h)
    }
    fn block_size(&self) -> usize {
        1 << self.block_log2
    }
}

// ------------------------------------------------------------------ records

#[derive(Debug, Clone, Copy, PartialEq)]
enum Kind {
    /// The block has the frame's block size.
    Full,
    /// Any block before the last record. An [`Encoder`] writes it to flush, [`compress`] never.
    Short,
    /// The last block, or the end behind it.
    Last,
}

/// The lengths in the head of a record: its word and, unless the block is full, `raw_len`.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Record {
    /// The length of the head.
    head: usize,
    /// The length of the block, or 0 if there is none.
    total: usize,
    raw_len: usize,
    kind: Kind,
}

/// The length of the head of a record whose block has `total` bytes.
fn head_bytes(total: usize, kind: Kind) -> usize {
    if kind != Kind::Full && total > 0 {
        HEAD_MAX
    } else {
        WORD
    }
}

/// The length of the block and the kind of the record whose head starts with `word`.
fn read_word(word: &[u8]) -> Result<(usize, Kind), Error> {
    let word = int(&word[..WORD]) as u32;
    let total = (word & TOTAL) as usize;
    let kind = match word & !TOTAL {
        0 => Kind::Full,
        SHORT => Kind::Short,
        LAST => Kind::Last,
        // A reserved bit, or both.
        _ => return Err(Error::Corrupt),
    };
    if total == 0 && kind != Kind::Last {
        return Err(Error::Corrupt);
    }
    Ok((total, kind))
}

/// The length of the record head that starts with `b`, as far as `b` tells, like [`header_len`].
/// Checks the word.
fn head_len(b: &[u8]) -> Result<usize, Error> {
    if b.len() < WORD {
        return Ok(WORD);
    }
    let (total, kind) = read_word(b)?;
    Ok(head_bytes(total, kind))
}

/// Writes the head of a record to `dst`, which has [`head_bytes`] bytes.
fn write_head(dst: &mut [u8], total: usize, raw_len: usize, kind: Kind) {
    let flag = match kind {
        Kind::Full => 0,
        Kind::Short => SHORT,
        Kind::Last => LAST,
    };
    let word = total as u32 | flag;
    dst[..WORD].copy_from_slice(&word.to_le_bytes()[..WORD]);
    if dst.len() == HEAD_MAX {
        // 1 <= raw_len <= 65,536.
        dst[WORD..].copy_from_slice(&((raw_len - 1) as u16).to_le_bytes());
    }
}

/// The checks of a frame's records. Each depends on the ones before it.
#[derive(Debug, Clone, Copy)]
struct Chain {
    h: u32,
    index: u32,
    before: u32,
}

impl Chain {
    fn new(h: u32) -> Chain {
        Chain {
            h,
            index: 0,
            before: 0,
        }
    }
    /// The check of the next record. `record` is all of it but the check.
    fn next(&mut self, record: &[u8]) -> u32 {
        self.before = low32(record)
            .wrapping_add(self.h)
            .wrapping_add(self.index)
            .wrapping_add(self.before);
        self.index = self.index.wrapping_add(1);
        self.before
    }
}

/// What a reader keeps between the records of one frame.
struct Records {
    block_size: usize,
    content_size: Option<u64>,
    /// The content of the records so far.
    content: u64,
    /// None if the records have no checks.
    chain: Option<Chain>,
}

impl Records {
    fn new(header: &Header, h: u32) -> Records {
        Records {
            block_size: header.block_size(),
            content_size: header.content_size,
            content: 0,
            chain: header.checks.then(|| Chain::new(h)),
        }
    }
    /// [`Records::read`], and goes on to the next record.
    fn next(&mut self, head: &[u8], room: usize) -> Result<Record, Error> {
        let r = self.read(head, room)?;
        self.content += r.raw_len as u64;
        Ok(r)
    }
    /// Reads `head`, of [`head_len`] bytes, and checks its lengths. `room` is how much content the
    /// caller's limit still allows.
    fn read(&self, head: &[u8], room: usize) -> Result<Record, Error> {
        let (word, raw_len) = head.split_at(WORD);
        let (total, kind) = read_word(word)?;
        let raw_len = match (kind, total) {
            (Kind::Full, _) => self.block_size,
            (_, 0) => 0,
            _ => int(raw_len) as usize + 1,
        };
        if raw_len > self.block_size || total > raw_len {
            return Err(Error::Corrupt);
        }
        let content = self.content.saturating_add(raw_len as u64);
        if let Some(n) = self.content_size {
            if content > n || (kind == Kind::Last && content != n) {
                return Err(Error::Corrupt);
            }
        }
        if raw_len > room {
            return Err(Error::LimitExceeded);
        }
        Ok(Record {
            head: head.len(),
            total,
            raw_len,
            kind,
        })
    }
    /// The length of the check behind each record.
    fn check_len(&self) -> usize {
        if self.chain.is_some() {
            CHECK
        } else {
            0
        }
    }
    /// Compares `check`, of [`Records::check_len`] bytes, with the bytes of the record before it.
    fn verify(&mut self, record: &[u8], check: &[u8]) -> Result<(), Error> {
        if let Some(chain) = &mut self.chain {
            if chain.next(record).to_le_bytes() != *check {
                return Err(Error::ChecksumMismatch);
            }
        }
        Ok(())
    }
}

// ------------------------------------------------------------------ trailer

/// The number of opaque bytes behind `head`, the first [`TRAILER_HEAD`] bytes of a trailer. Whatever
/// their tag is, this version skips them.
fn trailer_len(head: &[u8], h: u32) -> Result<u32, Error> {
    let (hashed, n_check) = head.split_at(TRAILER_HEAD - CHECK);
    if low32(hashed).wrapping_add(h).to_le_bytes() != *n_check {
        return Err(Error::ChecksumMismatch);
    }
    Ok(int(&hashed[4..]) as u32)
}

// ------------------------------------------------------------------ compression

/// Compresses `src` into one frame, with `dict` if one is given. `src` may be empty.
///
/// # Errors
///
/// None at present.
pub fn compress(
    src: &[u8],
    dict: Option<&EncoderDict>,
    opts: &FrameOptions,
) -> Result<Vec<u8>, Error> {
    let bs = 1usize << opts.block_log2;
    let header = Header {
        block_log2: opts.block_log2,
        checks: opts.checksum,
        trailer: false,
        content_size: (src.len() > bs).then_some(src.len() as u64),
        dict_id: dict.map(|d| low32(d.as_bytes())),
    };
    let blocks = src.len().div_ceil(bs).max(1);
    let most = HEADER_MAX + blocks * (WORD + CHECK) + HEAD_MAX - WORD + src.len() + DIRECT_ROOM;
    let mut out = Vec::with_capacity(most);
    let mut head = [0; HEADER_MAX];
    let (n, h) = header.write(&mut head);
    out.extend_from_slice(&head[..n]);

    let mut chain = opts.checksum.then(|| Chain::new(h));
    let mut c = Compressor::new();
    let mut rest = src;
    loop {
        let (content, behind) = rest.split_at(rest.len().min(bs));
        let last = behind.is_empty();
        let at = out.len();
        let kind = if last { Kind::Last } else { Kind::Full };
        let head = head_bytes(content.len(), kind);
        out.resize(at + head, 0);
        let total = if content.is_empty() {
            0
        } else {
            c.compress_block_append(content, dict, &mut out)?
        };
        write_head(&mut out[at..at + head], total, content.len(), kind);
        if let Some(chain) = &mut chain {
            let check = chain.next(&out[at..]);
            out.extend_from_slice(&check.to_le_bytes());
        }
        if last {
            return Ok(out);
        }
        rest = behind;
    }
}

// ------------------------------------------------------------------ decompression

/// The block decoders of joined frames. The one for a dictionary holds a copy of it, so it is made
/// when a frame first needs it, and kept for the next ones.
struct Blocks<'a> {
    dict: Option<&'a Dict>,
    dict_id: Option<u32>,
    plain: Decompressor,
    with_dict: Option<DictDecompressor>,
}

impl<'a> Blocks<'a> {
    fn new(dict: Option<&'a Dict>) -> Blocks<'a> {
        Blocks {
            dict,
            dict_id: None,
            plain: Decompressor::new(),
            with_dict: None,
        }
    }
    /// The dictionary for a frame with this header, or None if it does not use one.
    fn dict_for(&mut self, header: &Header) -> Result<Option<&'a Dict>, Error> {
        let Some(id) = header.dict_id else {
            return Ok(None);
        };
        let d = self.dict.ok_or(Error::DictRequired)?;
        if *self.dict_id.get_or_insert_with(|| low32(d.as_bytes())) != id {
            return Err(Error::DictMismatch);
        }
        Ok(Some(d))
    }
    /// Decodes `block` to the end of `out`.
    fn append(
        &mut self,
        dict: Option<&Dict>,
        block: &[u8],
        raw_len: usize,
        out: &mut Vec<u8>,
    ) -> Result<(), Error> {
        let Some(d) = dict else {
            return self.plain.decompress_block_append(block, raw_len, out);
        };
        if block.len() == raw_len {
            out.extend_from_slice(block);
            return Ok(());
        }
        let dec = self
            .with_dict
            .get_or_insert_with(|| DictDecompressor::new(d));
        out.extend_from_slice(dec.decompress_block_ref(block, raw_len)?);
        Ok(())
    }
}

/// Makes room for `more` bytes in `out` and the working room of the decoder. If `out`
/// has to grow, its capacity at least doubles, so that many small steps cost little, but not past
/// what `limit` bytes of content need. `out.len() + more` must be at most `limit`.
fn make_room(out: &mut Vec<u8>, more: usize, limit: usize) -> Result<(), Error> {
    let need = out.len() + more + APPEND_ROOM;
    if need > out.capacity() {
        let twice = out.capacity().saturating_mul(2);
        let to = twice.min(limit + APPEND_ROOM).max(need);
        out.try_reserve_exact(to - out.len())
            .map_err(|_| Error::LimitExceeded)?;
    }
    Ok(())
}

/// Decompresses the frame that `src` starts with to the end of `out`, which will hold at most
/// `limit` bytes. Returns what is behind the frame.
fn decompress_one<'s>(
    src: &'s [u8],
    blocks: &mut Blocks<'_>,
    limit: usize,
    out: &mut Vec<u8>,
) -> Result<&'s [u8], Error> {
    let (header, mut rest) = split(src, header_len(src)?)?;
    let (header, h) = Header::parse(header)?;
    let dict = blocks.dict_for(&header)?;
    if let Some(n) = header.content_size {
        let room = limit - out.len();
        if n > room as u64 {
            return Err(Error::LimitExceeded);
        }
        // The size is only a claim: reserve no more than the input can hold.
        let first = (n as usize).min(rest.len().saturating_mul(MAX_EXPANSION));
        if first > 0 {
            make_room(out, first, limit)?;
        }
    }
    let mut records = Records::new(&header, h);
    loop {
        let (head, _) = split(rest, head_len(rest)?)?;
        let r = records.next(head, limit - out.len())?;
        let (record, behind) = split(rest, r.head + r.total)?;
        let (check, behind) = split(behind, records.check_len())?;
        records.verify(record, check)?;
        rest = behind;
        if r.total > 0 {
            make_room(out, r.raw_len, limit)?;
            blocks.append(dict, &record[r.head..], r.raw_len, out)?;
        }
        if r.kind == Kind::Last {
            break;
        }
    }
    if header.trailer {
        let (head, behind) = split(rest, TRAILER_HEAD)?;
        rest = split(behind, trailer_len(head, h)? as usize)?.1;
    }
    Ok(rest)
}

/// Decompresses one frame, or several that are joined, and returns the content.
///
/// `src` must be one or more whole frames and nothing else. The contents of joined frames are
/// returned one after another. If a frame was compressed with a dictionary, `dict` must be the same
/// one; for other frames `dict` is ignored.
///
/// `max_size` is the largest content to accept, in bytes, **for all frames in `src` together**. A
/// short frame can decompress to a large content, so set a limit that suits your data if the frame
/// comes from an untrusted source. The content size that a frame claims is compared with the limit
/// before memory is allocated. A claim within the limit is not trusted either: at first, at most
/// 32 times the length of the input is reserved.
///
/// See the [module documentation](self) for what the checks find.
///
/// ```
/// use simdlz::frame::{self, FrameOptions};
///
/// let mut packed = frame::compress(b"one, ", None, &FrameOptions::new())?;
/// packed.extend(frame::compress(b"two", None, &FrameOptions::new())?);
///
/// assert_eq!(frame::decompress(&packed, None, 8)?, b"one, two");
/// assert_eq!(frame::decompress(&packed, None, 7), Err(simdlz::Error::LimitExceeded));
/// # Ok::<(), simdlz::Error>(())
/// ```
///
/// # Errors
///
/// The first problem in the order of the input decides:
///
/// - [`Error::Truncated`] if `src` ends before a frame does, or is empty.
/// - [`Error::BadMagic`] if `src`, or what follows a frame in it, is not a frame.
/// - [`Error::UnsupportedVersion`] or [`Error::Unsupported`] if this release cannot read the frame.
/// - [`Error::DictRequired`] or [`Error::DictMismatch`] if the dictionary is missing or is not the
///   right one.
/// - [`Error::LimitExceeded`] if the content is larger than `max_size`, or cannot be allocated.
/// - [`Error::ChecksumMismatch`] if a block or a trailer does not match its check.
/// - Another [`Error`] if the frame is damaged.
pub fn decompress(src: &[u8], dict: Option<&Dict>, max_size: usize) -> Result<Vec<u8>, Error> {
    // The content and the working room of the decoder have to fit in one allocation.
    let limit = max_size.min(isize::MAX as usize - APPEND_ROOM);
    let mut blocks = Blocks::new(dict);
    let mut out = Vec::new();
    let mut rest = src;
    loop {
        rest = decompress_one(rest, &mut blocks, limit, &mut out)?;
        if rest.is_empty() {
            return Ok(out);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn header(content_size: Option<u64>, dict_id: Option<u32>) -> Header {
        Header {
            block_log2: 8,
            checks: true,
            trailer: content_size.is_none(),
            content_size,
            dict_id,
        }
    }

    /// What is written is read back, and a reader that has the first bytes only is told a length
    /// that is right or too short, but never too long.
    #[test]
    fn headers_say_how_long_they_are() {
        for size in [None, Some(0), Some(u64::MAX - 1)] {
            for id in [None, Some(0x89AB_CDEF)] {
                let want = header(size, id);
                let mut b = [0; HEADER_MAX];
                let (n, h) = want.write(&mut b);
                for k in 0..=HEADER_MAX {
                    let need = header_len(&b[..k]).unwrap();
                    assert_eq!(need, if k < HEADER_FIXED { HEADER_FIXED } else { n });
                }
                assert_eq!(Header::parse(&b[..n]), Ok((want, h)));
            }
        }
    }

    #[test]
    fn record_heads_say_how_long_they_are() {
        for (total, raw_len, kind, len) in [
            (1, 256, Kind::Full, 3),
            (256, 256, Kind::Full, 3),
            (1, 1, Kind::Short, 5),
            (200, 256, Kind::Short, 5),
            (1, 1, Kind::Last, 5),
            (200, 256, Kind::Last, 5),
            (0, 0, Kind::Last, 3),
        ] {
            let mut b = [0; HEAD_MAX];
            assert_eq!(head_bytes(total, kind), len);
            write_head(&mut b[..len], total, raw_len, kind);
            for k in 0..=HEAD_MAX {
                assert_eq!(head_len(&b[..k]), Ok(if k < WORD { WORD } else { len }));
            }
            let mut records = Records::new(&header(None, None), 0);
            let want = Record {
                head: len,
                total,
                raw_len,
                kind,
            };
            assert_eq!(records.next(&b[..len], raw_len), Ok(want));
            assert_eq!(records.content, raw_len as u64);
            if raw_len > 0 {
                let r = records.next(&b[..len], raw_len - 1);
                assert_eq!(r, Err(Error::LimitExceeded));
            }
        }
    }

    /// A buffer grows to twice its size, but never past the limit and the working room.
    #[test]
    fn room_grows_up_to_the_limit() {
        let mut out = Vec::new();
        make_room(&mut out, 1000, 5000).unwrap();
        assert_eq!(out.capacity(), 1000 + APPEND_ROOM);
        out.resize(1000, 0);
        make_room(&mut out, 1, 5000).unwrap();
        assert_eq!(out.capacity(), 2 * (1000 + APPEND_ROOM));
        out.resize(out.capacity(), 0);
        make_room(&mut out, 1, 3000).unwrap();
        assert_eq!(out.capacity(), 3000 + APPEND_ROOM);
    }

    /// A content that no allocation can hold is refused, whatever limit the caller gives.
    #[test]
    fn content_sizes_past_the_largest_allocation() {
        let most = (isize::MAX as usize - APPEND_ROOM) as u64;
        for (size, want) in [
            (most, Error::Truncated),
            (most + 1, Error::LimitExceeded),
            (usize::MAX as u64, Error::LimitExceeded),
            (u64::MAX, Error::LimitExceeded),
        ] {
            let mut b = [0; HEADER_MAX];
            let (n, _) = header(Some(size), None).write(&mut b);
            assert_eq!(decompress(&b[..n], None, usize::MAX), Err(want), "{size}");
        }
    }
}
