use core::fmt;

use super::buffer::Buffer;
use super::{
    head_bytes, low32, write_head, Chain, FrameOptions, Header, Kind, Progress, Status, CHECK,
    HEADER_MAX, HEAD_MAX,
};
use crate::enc::EncScratch;
use crate::{compressed_buffer_len, Compressor, EncoderDict, Error, MAX_BLOCK_SIZE, MAX_DICT_SIZE};

/// Compresses one frame piece by piece. It does no input or output of its own: the caller passes
/// slices, of any size.
///
/// Use a [`Writer`](super::Writer) to write to a file or a socket. An `Encoder` is for everything
/// else, such as asynchronous code: it never waits, has no lifetime, and can move between threads.
///
/// ```
/// use simdlz::frame::{self, Encoder, FrameOptions, Status};
///
/// let parts = [&b"one, "[..], b"two, ", b"three"];
/// let mut encoder = Encoder::new(&FrameOptions::new());
/// let mut out = vec![0; 64 * 1024];
/// let mut packed = Vec::new(); // This could be a socket.
///
/// for mut part in parts {
///     loop {
///         let p = encoder.encode(part, &mut out)?;
///         packed.extend_from_slice(&out[..p.written]);
///         part = &part[p.read..];
///         if p.status == Status::NeedInput {
///             break;
///         }
///     }
/// }
/// loop {
///     let p = encoder.finish(&mut out)?;
///     packed.extend_from_slice(&out[..p.written]);
///     if p.status == Status::Done {
///         break;
///     }
/// }
///
/// assert_eq!(frame::decompress(&packed, None, 1000)?, b"one, two, three");
/// # Ok::<(), simdlz::Error>(())
/// ```
///
/// # How it works
///
/// The encoder collects the content of one block, compresses it and passes it on. So nothing comes
/// out until a block is full, or until [`Encoder::flush`] or [`Encoder::finish`]. The blocks do not
/// depend on how the input is cut.
///
/// A block that lies whole in `input` is compressed from there, without a copy. A block goes
/// straight to `output` if there is enough room for it: [`compressed_buffer_len`] of the block size,
/// and 32 bytes. Otherwise the encoder keeps it and copies it out in pieces.
///
/// # Memory
///
/// You choose it with the [block size](FrameOptions::block_size), and it does not depend on the
/// length of the content: 26 KiB with blocks of 4 KiB, and 298 KiB with blocks of 64 KiB.
/// [`Encoder::max_memory`] gives it for any block size. It is one block of content, one compressed
/// block and the working memory of a [`Compressor`], allocated when first needed, and kept.
///
/// # Errors
///
/// An error stays until [`Encoder::reset`]: every call returns it again. The exception is
/// [`Error::InvalidState`], which only means that this call came at the wrong time. After an error,
/// `input` was not used, and nothing in `output` counts.
pub struct Encoder {
    records: RecordWriter,
    /// The start of a block that is not complete, or a last block that waits for `finish`.
    block: Buffer,
    /// How much content was taken.
    taken: u64,
    /// `finish` was called: no more content.
    finishing: bool,
    /// The last record was written, perhaps not yet passed on.
    ended: bool,
    error: Option<Error>,
}

/// What turns blocks of content into the bytes of a frame.
struct RecordWriter {
    compressor: Compressor,
    /// The dictionary and its identifier.
    dict: Option<(EncoderDict, u32)>,
    opts: FrameOptions,
    content_size: Option<u64>,
    /// The header was written, in front of the first record.
    begun: bool,
    chain: Option<Chain>,
    /// Bytes of the frame that did not fit in the caller's output.
    out: Buffer,
}

/// What the first record of a frame needs, and the header.
const fn most_out(block_size: usize) -> usize {
    HEADER_MAX + HEAD_MAX + compressed_buffer_len(block_size) + CHECK
}

impl RecordWriter {
    fn block_size(&self) -> usize {
        1 << self.opts.block_log2
    }
    /// Writes a record, and before the first one the header, to `output` if there is room to work in
    /// it, and returns the length; or to `self.out`, which must be empty, and returns 0.
    fn write(&mut self, content: &[u8], kind: Kind, output: &mut [u8]) -> Result<usize, Error> {
        let mut header = [0; HEADER_MAX];
        let mut at = 0;
        if !self.begun {
            let fields = Header {
                block_log2: self.opts.block_log2,
                checks: self.opts.checksum,
                trailer: false,
                content_size: self.content_size,
                dict_id: self.dict.as_ref().map(|d| d.1),
            };
            let (n, h) = fields.write(&mut header);
            at = n;
            self.chain = self.opts.checksum.then(|| Chain::new(h));
            self.begun = true;
        }
        let block = at + head_bytes(content.len(), kind);
        let room = block + compressed_buffer_len(content.len());
        let direct = output.len() >= room + CHECK;
        let dst = if direct {
            output
        } else {
            self.out.room(room + CHECK, most_out(self.block_size()))
        };
        dst[..at].copy_from_slice(&header[..at]);
        let total = if content.is_empty() {
            0
        } else {
            let dict = self.dict.as_ref().map(|d| &d.0);
            self.compressor
                .compress_block_into(content, dict, &mut dst[block..room])?
        };
        write_head(&mut dst[at..block], total, content.len(), kind);
        let mut end = block + total;
        if let Some(chain) = &mut self.chain {
            let check = chain.next(&dst[at..end]);
            dst[end..end + CHECK].copy_from_slice(&check.to_le_bytes());
            end += CHECK;
        }
        if direct {
            return Ok(end);
        }
        self.out.add(end);
        Ok(0)
    }
}

impl Encoder {
    /// Creates an encoder for a frame with these options. Allocates nothing until the first input.
    pub fn new(opts: &FrameOptions) -> Encoder {
        Encoder {
            records: RecordWriter {
                compressor: Compressor::new(),
                dict: None,
                opts: opts.clone(),
                content_size: None,
                begun: false,
                chain: None,
                out: Buffer::new(),
            },
            block: Buffer::new(),
            taken: 0,
            finishing: false,
            ended: false,
            error: None,
        }
    }
    /// Creates an encoder that compresses with `dict`. It shares the dictionary and does not copy it.
    pub fn with_dict(opts: &FrameOptions, dict: &EncoderDict) -> Encoder {
        let mut e = Encoder::new(opts);
        e.records.dict = Some((dict.clone(), low32(dict.as_bytes())));
        e
    }
    /// The most heap memory, in bytes, that an encoder uses at any time for this
    /// [block size](FrameOptions::block_size), with a dictionary of `dict_len` bytes, or 0 for none. It
    /// can be computed before there is an encoder, also at compile time.
    ///
    /// The [`EncoderDict`] comes on top: see [`EncoderDict::memory_bytes`]. All encoders that use it
    /// share it.
    ///
    /// ```
    /// use simdlz::frame::Encoder;
    ///
    /// const LIMIT: usize = 32 * 1024;
    /// const { assert!(Encoder::max_memory(4096, 0) <= LIMIT) };
    /// ```
    pub const fn max_memory(block_size: usize, dict_len: usize) -> usize {
        let bs = if block_size < MAX_BLOCK_SIZE {
            block_size
        } else {
            MAX_BLOCK_SIZE
        };
        let dict = if dict_len < MAX_DICT_SIZE {
            dict_len
        } else {
            MAX_DICT_SIZE
        };
        bs + most_out(bs) + EncScratch::most_bytes(bs, dict)
    }
    /// Declares the length of the content, which is then stored in the frame. The default is `None`:
    /// not known.
    ///
    /// A reader can compare a declared size with its limit before it reads any content. The encoder
    /// holds it against the content: more or less is [`Error::ContentSizeMismatch`].
    ///
    /// # Errors
    ///
    /// [`Error::InvalidState`] if the frame has input already, or [`Encoder::finish`] was called.
    pub fn set_content_size(&mut self, size: Option<u64>) -> Result<(), Error> {
        if self.records.begun || self.taken > 0 || self.error.is_some() {
            return Err(Error::InvalidState);
        }
        self.records.content_size = size;
        Ok(())
    }
    /// Takes content from `input` and writes the frame to `output`, as far as both allow.
    ///
    /// - [`Status::NeedInput`]: all of `input` was taken. Go on with more, or with
    ///   [`Encoder::finish`].
    /// - [`Status::NeedOutput`]: `output` is full. Call again with the input that is left, also if
    ///   that is nothing.
    ///
    /// # Errors
    ///
    /// - [`Error::ContentSizeMismatch`] if the content is longer than the declared size.
    /// - [`Error::InvalidState`] after the first call of [`Encoder::finish`], until
    ///   [`Encoder::reset`].
    pub fn encode(&mut self, input: &[u8], output: &mut [u8]) -> Result<Progress, Error> {
        self.check_open()?;
        if let Some(size) = self.records.content_size {
            if input.len() as u64 > size - self.taken {
                return Err(self.fail(Error::ContentSizeMismatch));
            }
        }
        let bs = self.records.block_size();
        let (mut read, mut written) = (0, 0);
        loop {
            written += self.records.out.give(&mut output[written..]);
            if !self.records.out.is_empty() {
                return Ok(Progress::new(read, written, Status::NeedOutput));
            }
            let rest = &input[read..];
            if rest.is_empty() {
                return Ok(Progress::new(read, written, Status::NeedInput));
            }
            let n = rest.len().min(bs - self.block.len());
            let part = &rest[..n];
            read += n;
            self.taken += n as u64;
            // The last block of a known size waits for `finish`.
            let whole = self.block.len() + n == bs && self.records.content_size != Some(self.taken);
            let output = &mut output[written..];
            let wrote = if whole && self.block.is_empty() {
                self.records.write(part, Kind::Full, output)
            } else {
                // All of a block at once, so that the memory is known.
                let size = self.records.content_size.unwrap_or(u64::MAX);
                self.block.push(part, size.min(bs as u64) as usize, bs);
                if !whole {
                    continue;
                }
                let wrote = self.records.write(self.block.bytes(), Kind::Full, output);
                self.block.clear();
                wrote
            };
            written += wrote.map_err(|e| self.fail(e))?;
        }
    }
    /// Writes all content so far to `output`, so that a reader can have it. The frame goes on.
    ///
    /// Repeat it until the status is [`Status::NeedInput`]. Without content that waits, it writes
    /// nothing.
    ///
    /// The content that waits becomes a block of its own, shorter than the others. Short blocks
    /// compress less well and take up to 9 bytes more each, so flush only where a reader waits for
    /// the content.
    ///
    /// # Errors
    ///
    /// [`Error::InvalidState`] after the first call of [`Encoder::finish`], until
    /// [`Encoder::reset`].
    pub fn flush(&mut self, output: &mut [u8]) -> Result<Progress, Error> {
        self.check_open()?;
        let mut written = 0;
        loop {
            written += self.records.out.give(&mut output[written..]);
            if !self.records.out.is_empty() {
                return Ok(Progress::new(0, written, Status::NeedOutput));
            }
            if self.block.is_empty() {
                return Ok(Progress::new(0, written, Status::NeedInput));
            }
            let kind = if self.block.len() == self.records.block_size() {
                Kind::Full
            } else {
                Kind::Short
            };
            written += self.write_waiting(kind, &mut output[written..])?;
        }
    }
    /// Ends the frame: writes what is left to `output`.
    ///
    /// Repeat it until the status is [`Status::Done`]. Without that, the frame is not complete, and a
    /// reader reports it as [`Error::Truncated`]. From the first call on, the frame takes no more
    /// content.
    ///
    /// # Errors
    ///
    /// [`Error::ContentSizeMismatch`] if the content is shorter than the declared size.
    pub fn finish(&mut self, output: &mut [u8]) -> Result<Progress, Error> {
        if let Some(e) = self.error {
            return Err(e);
        }
        self.finishing = true;
        if self.records.content_size.is_some_and(|n| n != self.taken) {
            return Err(self.fail(Error::ContentSizeMismatch));
        }
        let mut written = 0;
        loop {
            written += self.records.out.give(&mut output[written..]);
            if !self.records.out.is_empty() {
                return Ok(Progress::new(0, written, Status::NeedOutput));
            }
            if self.ended {
                return Ok(Progress::new(0, written, Status::Done));
            }
            written += self.write_waiting(Kind::Last, &mut output[written..])?;
            self.ended = true;
        }
    }
    /// Starts a new frame. Keeps the options, the dictionary and the memory, but not the declared
    /// size. A frame that is not finished is dropped.
    pub fn reset(&mut self) {
        self.records.content_size = None;
        self.records.begun = false;
        self.records.out.clear();
        self.block.clear();
        self.taken = 0;
        self.finishing = false;
        self.ended = false;
        self.error = None;
    }
    /// Returns the heap memory in use, in bytes. The dictionary, which is shared, is not part of it.
    pub fn memory_bytes(&self) -> usize {
        self.records.compressor.memory_bytes() + self.records.out.capacity() + self.block.capacity()
    }

    fn check_open(&self) -> Result<(), Error> {
        match self.error {
            Some(e) => Err(e),
            None if self.finishing => Err(Error::InvalidState),
            None => Ok(()),
        }
    }
    fn fail(&mut self, e: Error) -> Error {
        self.error = Some(e);
        e
    }
    /// Writes the content that waits, which may be none, as a record.
    fn write_waiting(&mut self, kind: Kind, output: &mut [u8]) -> Result<usize, Error> {
        let wrote = self.records.write(self.block.bytes(), kind, output);
        self.block.clear();
        wrote.map_err(|e| self.fail(e))
    }
    /// The bytes of the frame that wait for the caller to take them.
    pub(super) fn waiting(&mut self) -> &mut Buffer {
        &mut self.records.out
    }
    pub(super) fn finishing(&self) -> bool {
        self.finishing
    }
}

impl fmt::Debug for Encoder {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Encoder")
            .field("options", &self.records.opts)
            .field("content", &self.taken)
            .field("memory_bytes", &self.memory_bytes())
            .finish_non_exhaustive()
    }
}
