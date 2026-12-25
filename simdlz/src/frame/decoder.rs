use core::fmt;

use super::buffer::Buffer;
use super::{
    head_bytes, head_len, header_len, low32, read_word, trailer_len, Header, Kind, Progress,
    Records, Status, CHECK, HEADER_FIXED, HEAD_MAX, TRAILER_HEAD, WORD,
};
use crate::{Decompressor, Dict, Error, APPEND_ROOM, MAX_BLOCK_SIZE};

/// Decompresses one frame piece by piece. It does no input or output of its own: the caller passes
/// slices, of any size.
///
/// Use a [`Reader`](super::Reader) to read from a file or a socket. A `Decoder` is for everything
/// else, such as asynchronous code: it never waits, has no lifetime, and can move between threads.
/// The [module documentation](super#asynchronous-code) has an example.
///
/// ```
/// use simdlz::frame::{self, Decoder, FrameOptions, Status};
///
/// let data = b"abcdefgh".repeat(50_000);
/// let packed = frame::compress(&data, None, &FrameOptions::new())?;
/// let mut parts = packed.chunks(1000); // This could be a socket.
///
/// let mut decoder = Decoder::new();
/// let mut out = vec![0; simdlz::decompressed_buffer_len(64 * 1024)];
/// let mut content = Vec::new();
/// let mut part: &[u8] = &[];
/// loop {
///     let p = decoder.decode(part, &mut out)?;
///     content.extend_from_slice(&out[..p.written]);
///     part = &part[p.read..];
///     match p.status {
///         Status::Done => break, // `part` is what follows the frame.
///         Status::NeedInput => match parts.next() {
///             Some(next) => part = next,
///             None => decoder.finish()?, // Here always an error: the frame is cut short.
///         },
///         _ => {}
///     }
/// }
/// assert_eq!(content, data);
/// # Ok::<(), simdlz::Error>(())
/// ```
///
/// # What to rely on
///
/// - Content counts as soon as [`Progress::written`] covers it: its check was right. The rest of
///   `output` is unspecified, because the decompressor works in it. But a frame can still turn out
///   to be damaged or cut short further on. **Only [`Status::Done`] means that the content is
///   complete.**
/// - If a call has taken input or written content before it finds an error, it returns that
///   progress, and the next call returns the error. So a call that returns an error took no input
///   and wrote no content.
/// - An error stays until [`Decoder::reset`]: every call returns it again. The exceptions are
///   [`Error::DictRequired`] and [`Error::DictMismatch`], which end with the right
///   [`Decoder::set_dict`].
///
/// # Copies
///
/// A block is decompressed straight from `input` to `output` if `input` has the whole block and
/// `output` has room for it. An `output` of
/// [`decompressed_buffer_len`](crate::decompressed_buffer_len) of the block size is always enough.
/// Otherwise the block is copied once on that side.
///
/// # Memory
///
/// It depends on the block size, and not on the length of the content or on what a frame claims:
/// 9 KiB with blocks of 4 KiB, and 129 KiB with blocks of 64 KiB. [`Decoder::max_memory`] gives it
/// for any block size. It is one compressed and one decompressed block, allocated when first needed,
/// and kept. A [`Dict`] is shared, and not copied.
///
/// The block size is the choice of who wrote the frame. To use less memory than the largest blocks
/// need, refuse them: see [`Decoder::set_max_block_size`].
pub struct Decoder {
    blocks: Decompressor,
    /// The dictionary and its identifier.
    dict: Option<(Dict, u32)>,
    max_content: u64,
    max_block_size: usize,
    /// The content of earlier frames that counts for `max_content`.
    before: u64,
    state: State,
    /// The header of this frame, its hash, and where its records are. They mean something behind
    /// `State::Header` only.
    header: Header,
    h: u32,
    records: Records,
    /// The start of a header, a record or the head of a trailer that was not complete so far.
    input: Buffer,
    /// Content that did not fit in the caller's output.
    content: Buffer,
    /// The last call returned `NeedOutput`.
    more: bool,
    error: Option<Error>,
}

/// What comes next in the input.
#[derive(Debug, Clone, Copy, PartialEq)]
enum State {
    Header,
    /// The header was read. Before the first record: is the dictionary there, and are the sizes within
    /// the limits?
    Begin,
    Record,
    TrailerHead,
    /// The opaque bytes of the trailer that are left.
    Skip(u32),
    Done,
}

/// What a header says, from [`Decoder::info`] and [`Reader::info`](super::Reader::info).
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FrameInfo {
    /// The length of the content, if the frame stores it. A damaged or hostile frame can claim any
    /// size; if the content has another length, decompression fails.
    pub content_size: Option<u64>,
    /// The largest number of content bytes in a block.
    pub block_size: usize,
    /// The identifier of the dictionary that the frame needs: the low 32 bits of the XXH3-64 of its
    /// bytes.
    pub dict_id: Option<u32>,
    /// Whether each block has a check.
    pub checksum: bool,
}

/// The largest record, and what is asked for behind it. It is more than the head of a trailer.
const fn most_input(block_size: usize) -> usize {
    HEAD_MAX + block_size + CHECK + WORD
}

impl Decoder {
    /// Creates a decoder without a dictionary. Allocates nothing until the first input.
    #[allow(clippy::new_without_default)]
    pub fn new() -> Decoder {
        let header = Header {
            block_log2: 0,
            checks: false,
            trailer: false,
            content_size: None,
            dict_id: None,
        };
        Decoder {
            blocks: Decompressor::new(),
            dict: None,
            max_content: u64::MAX,
            max_block_size: MAX_BLOCK_SIZE,
            before: 0,
            state: State::Header,
            header,
            h: 0,
            records: Records::new(&header, 0),
            input: Buffer::new(),
            content: Buffer::new(),
            more: false,
            error: None,
        }
    }
    /// Sets the dictionary for frames that need one. It is shared, not copied. Other frames ignore
    /// it.
    ///
    /// This is possible before a frame, and also when [`Decoder::decode`] has returned
    /// [`Error::DictRequired`] or [`Error::DictMismatch`]. Then [`Decoder::info`] tells which
    /// dictionary to look up. Afterwards call [`Decoder::decode`] again with the same input.
    ///
    /// # Errors
    ///
    /// - [`Error::DictMismatch`] if a frame waits for another dictionary. It goes on waiting.
    /// - [`Error::InvalidState`] in the middle of a frame.
    ///
    /// ```
    /// use simdlz::frame::{self, Decoder, FrameOptions};
    /// use simdlz::{Dict, EncoderDict, Error};
    ///
    /// let dictionary = b"the quick brown fox";
    /// let options = FrameOptions::new();
    /// let packed = frame::compress(b"a quick brown fox", Some(&EncoderDict::new(dictionary)?), &options)?;
    ///
    /// let mut decoder = Decoder::new();
    /// let mut out = [0; 1000];
    /// let header = decoder.decode(&packed, &mut out)?;
    /// let rest = &packed[header.read..];
    /// assert_eq!(decoder.decode(rest, &mut out), Err(Error::DictRequired));
    /// assert!(decoder.info().unwrap().dict_id.is_some());
    ///
    /// decoder.set_dict(&Dict::new(dictionary)?)?;
    /// let p = decoder.decode(rest, &mut out)?;
    /// assert_eq!(&out[..p.written], b"a quick brown fox");
    /// # Ok::<(), Error>(())
    /// ```
    pub fn set_dict(&mut self, dict: &Dict) -> Result<(), Error> {
        let id = low32(dict.as_bytes());
        match self.state {
            State::Header | State::Done => {}
            State::Begin if self.header.dict_id == Some(id) => {}
            State::Begin => return Err(Error::DictMismatch),
            _ => return Err(Error::InvalidState),
        }
        self.dict = Some((dict.clone(), id));
        Ok(())
    }
    /// Sets the largest content of a frame to accept, in bytes. The default is no limit.
    ///
    /// This does not change the memory of the decoder. Set it for input that you do not trust: a short
    /// frame can decompress to a very large content.
    ///
    /// Content over the limit is [`Error::LimitExceeded`]. If the frame declares a size over the limit,
    /// the error comes before any content. Otherwise it comes at the first block that would pass the
    /// limit.
    pub fn set_max_content(&mut self, max: u64) {
        self.max_content = max;
    }
    /// Sets the largest block size to accept, in bytes, and with it the most memory that the decoder
    /// uses: [`Decoder::max_memory`] of this size. The default is 65,536, which accepts every frame.
    ///
    /// A frame with larger blocks is [`Error::LimitExceeded`] at its header, before any memory for
    /// blocks is allocated. [`Decoder::info`] tells its block size. The size of a frame's blocks is
    /// the one from [`FrameOptions::block_size`](super::FrameOptions::block_size), also if its content
    /// is shorter than one block.
    ///
    /// ```
    /// use simdlz::frame::{self, Decoder, FrameOptions, Reader};
    /// use std::io::Read;
    ///
    /// let mut decoder = Decoder::new();
    /// decoder.set_max_block_size(16 * 1024); // 33 KiB of memory at most.
    /// assert!(Decoder::max_memory(16 * 1024) <= 33 * 1024);
    ///
    /// let options = FrameOptions::new().block_size(64 * 1024)?;
    /// let packed = frame::compress(b"content", None, &options)?;
    /// let mut reader = Reader::with_decoder(&packed[..], decoder);
    /// assert!(reader.read(&mut [0; 100]).is_err());
    /// # Ok::<(), simdlz::Error>(())
    /// ```
    pub fn set_max_block_size(&mut self, max: usize) {
        self.max_block_size = max;
    }
    /// The most heap memory, in bytes, that a decoder uses at any time for frames of up to this block
    /// size. It can be computed before there is a decoder, also at compile time.
    ///
    /// It is the same with a dictionary, but the [`Dict`] comes on top: see [`Dict::memory_bytes`].
    /// All decoders that use it share it.
    pub const fn max_memory(block_size: usize) -> usize {
        let bs = if block_size < MAX_BLOCK_SIZE {
            block_size
        } else {
            MAX_BLOCK_SIZE
        };
        most_input(bs) + bs + APPEND_ROOM
    }
    /// Takes a part of the frame from `input` and writes content to `output`, as far as both allow.
    ///
    /// - [`Status::NeedInput`]: all of `input` was taken. Go on with more. At the end of the input,
    ///   call [`Decoder::finish`].
    /// - [`Status::NeedOutput`]: there is more to do. Call again with the input that is left, also
    ///   if that is nothing, and with room for content. This does not mean that `output` is full: a
    ///   block that does not fit behind others is left for the next call, which can write it to the
    ///   start of an empty `output`.
    /// - [`Status::Done`]: the frame is complete. What follows it in `input` was not taken. For
    ///   another frame, call [`Decoder::reset`].
    ///
    /// # Errors
    ///
    /// The ones of [`decompress`](super::decompress), but not [`Error::Truncated`], which comes from
    /// [`Decoder::finish`].
    pub fn decode(&mut self, input: &[u8], output: &mut [u8]) -> Result<Progress, Error> {
        let (mut read, mut written) = (0, 0);
        let status = match self.run(input, &mut read, output, &mut written) {
            Ok(status) => status,
            Err(e) => {
                if !matches!(e, Error::DictRequired | Error::DictMismatch) {
                    self.error = Some(e);
                }
                if read == 0 && written == 0 {
                    return Err(e);
                }
                // The next call returns the error.
                Status::NeedOutput
            }
        };
        self.more = status == Status::NeedOutput;
        Ok(Progress::new(read, written, status))
    }
    /// Checks that the frame is complete. Call it when the input has ended.
    ///
    /// # Errors
    ///
    /// - [`Error::Truncated`] if the frame is not complete, or there was no input at all.
    /// - The error that [`Decoder::decode`] returned, or would return next.
    /// - [`Error::InvalidState`] if the last [`Decoder::decode`] returned [`Status::NeedOutput`], so
    ///   there may be more content. Call that first.
    pub fn finish(&self) -> Result<(), Error> {
        match (self.error, self.state) {
            (Some(e), _) => Err(e),
            (None, State::Begin) => self.check_header().and(Err(Error::Truncated)),
            _ if self.more => Err(Error::InvalidState),
            (None, State::Done) => Ok(()),
            _ => Err(Error::Truncated),
        }
    }
    /// Returns what the header says, once it was read. It is there before the dictionary is needed.
    pub fn info(&self) -> Option<FrameInfo> {
        (self.state != State::Header).then(|| FrameInfo {
            content_size: self.header.content_size,
            block_size: self.header.block_size(),
            dict_id: self.header.dict_id,
            checksum: self.header.checks,
        })
    }
    /// Prepares for a new frame. Keeps the dictionary, the limits and the memory. What is left of the
    /// current frame is dropped.
    pub fn reset(&mut self) {
        self.next_frame();
        self.before = 0;
    }
    /// Returns the heap memory in use, in bytes. The dictionary, which is shared, is not part of it.
    pub fn memory_bytes(&self) -> usize {
        self.blocks.memory_bytes() + self.input.capacity() + self.content.capacity()
    }

    /// Like `reset`, but the content so far still counts for the limit.
    pub(super) fn next_frame(&mut self) {
        self.before = self.before.saturating_add(self.records.content);
        self.records.content = 0;
        self.state = State::Header;
        self.input.clear();
        self.content.clear();
        self.more = false;
        self.error = None;
    }
    /// How much more content the limit allows.
    fn allowed(&self) -> u64 {
        let so_far = self.before.saturating_add(self.records.content);
        self.max_content.saturating_sub(so_far)
    }
    /// Whether the frame can begin: the block size, the dictionary, then the size of the content.
    fn check_header(&self) -> Result<(), Error> {
        if self.header.block_size() > self.max_block_size {
            return Err(Error::LimitExceeded);
        }
        if let Some(id) = self.header.dict_id {
            match &self.dict {
                None => return Err(Error::DictRequired),
                Some(d) if d.1 != id => return Err(Error::DictMismatch),
                _ => {}
            }
        }
        if self.header.content_size > Some(self.allowed()) {
            return Err(Error::LimitExceeded);
        }
        Ok(())
    }
    /// [`Decoder::decode`]. Counts in `read` and `written`, which are right after an error too.
    #[inline]
    fn run(
        &mut self,
        input: &[u8],
        read: &mut usize,
        output: &mut [u8],
        written: &mut usize,
    ) -> Result<Status, Error> {
        loop {
            *written += self.content.give(&mut output[*written..]);
            if !self.content.is_empty() {
                return Ok(Status::NeedOutput);
            }
            if let Some(e) = self.error {
                return Err(e);
            }
            // Each part is used where it is: in `input`, or if its start came with an earlier call,
            // in `self.input`. `need` is its length, as far as the bytes that are there tell. If
            // they are enough, the part is dealt with here and dropped below.
            let rest = &input[*read..];
            let kept = !self.input.is_empty();
            let there = if kept { self.input.bytes() } else { rest };
            let need = match self.state {
                State::Done => return Ok(Status::Done),
                State::Begin => {
                    self.check_header()?;
                    self.state = State::Record;
                    continue;
                }
                State::Header => {
                    let need = header_len(there)?;
                    if there.len() >= need {
                        (self.header, self.h) = Header::parse(&there[..need])?;
                        self.records = Records::new(&self.header, self.h);
                        self.state = State::Begin;
                    }
                    need
                }
                State::Record => {
                    let head = head_len(there)?;
                    if there.len() < head {
                        head
                    } else {
                        let allowed = usize::try_from(self.allowed()).unwrap_or(usize::MAX);
                        let r = self.records.read(&there[..head], allowed)?;
                        let end = r.head + r.total;
                        let need = end + self.records.check_len();
                        if there.len() >= need {
                            let dst = &mut output[*written..];
                            if r.raw_len > dst.len() && *written > 0 {
                                // It fits in an empty output, perhaps.
                                return Ok(Status::NeedOutput);
                            }
                            self.records.verify(&there[..end], &there[end..need])?;
                            if r.total > 0 {
                                let block = &there[r.head..end];
                                let dict = self.dict.as_ref().map(|d| &d.0);
                                let dict = dict.filter(|_| self.header.dict_id.is_some());
                                if Decompressor::fits(block, r.raw_len, dst.len()) {
                                    self.blocks.decompress_to(block, r.raw_len, dict, dst)?;
                                    *written += r.raw_len;
                                } else {
                                    let most = self.records.block_size + APPEND_ROOM;
                                    let dst = self.content.room(r.raw_len + APPEND_ROOM, most);
                                    self.blocks.decompress_to(block, r.raw_len, dict, dst)?;
                                    self.content.add(r.raw_len);
                                }
                            }
                            self.records.content += r.raw_len as u64;
                            if r.kind == Kind::Last {
                                self.state = if self.header.trailer {
                                    State::TrailerHead
                                } else {
                                    State::Done
                                };
                            }
                        }
                        need
                    }
                }
                State::TrailerHead => {
                    if there.len() >= TRAILER_HEAD {
                        let n = trailer_len(&there[..TRAILER_HEAD], self.h)?;
                        self.state = State::Skip(n);
                    }
                    TRAILER_HEAD
                }
                State::Skip(0) => {
                    self.state = State::Done;
                    continue;
                }
                State::Skip(left) => {
                    // Whatever is there is enough.
                    let n = there.len().min(left as usize);
                    self.state = State::Skip(left - n as u32);
                    n.max(1)
                }
            };
            if there.len() >= need {
                if kept {
                    self.input.take(need);
                } else {
                    *read += need;
                }
            } else if rest.is_empty() {
                return Ok(Status::NeedInput);
            } else {
                let n = rest.len().min(need - self.input.len());
                self.input
                    .push(&rest[..n], need, most_input(self.records.block_size));
                *read += n;
            }
        }
    }

    // ---------------------------------------------------------------- for Reader

    /// Memory for the next bytes of the input: no more than are sure to belong to this frame, and
    /// at least one if `decode` asked for input. [`Decoder::add_input`] adds what was read.
    pub(super) fn input_room(&mut self) -> &mut [u8] {
        let there = self.input.bytes();
        let most = most_input(self.records.block_size);
        let check = self.records.check_len();
        let need = match self.state {
            State::Header => {
                let header = header_len(there).unwrap_or(0).max(HEADER_FIXED + 1);
                header + WORD
            }
            State::Record => match there.first_chunk::<WORD>().map(|w| read_word(w)) {
                Some(Ok((total, kind))) => {
                    let behind = match kind {
                        Kind::Last if self.header.trailer => TRAILER_HEAD,
                        Kind::Last => 0,
                        _ => WORD,
                    };
                    let total = total.min(self.records.block_size);
                    head_bytes(total, kind) + total + check + behind
                }
                _ => WORD + check,
            },
            State::TrailerHead => TRAILER_HEAD,
            State::Skip(left) => most.min(left as usize),
            State::Begin | State::Done => 0,
        };
        let n = need.saturating_sub(there.len()).max(1);
        self.input.room(n, most)
    }
    pub(super) fn add_input(&mut self, n: usize) {
        self.input.add(n);
    }
    /// Whether no byte of a frame was read since the last one.
    pub(super) fn between_frames(&self) -> bool {
        self.state == State::Header && self.input.is_empty()
    }
    /// Content that was decompressed and waits.
    pub(super) fn waiting(&mut self) -> &mut Buffer {
        &mut self.content
    }
}

impl fmt::Debug for Decoder {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Decoder")
            .field("info", &self.info())
            .field("content", &self.records.content)
            .field("memory_bytes", &self.memory_bytes())
            .finish_non_exhaustive()
    }
}
