use core::fmt;
use std::io::{self, BufRead, ErrorKind, Read, Write};

use super::{Decoder, Encoder, FrameInfo, FrameOptions, Status};
use crate::Error;

impl From<Error> for io::Error {
    /// The [`Error`] is the inner error: get it with `e.get_ref()` and
    /// `downcast_ref::<simdlz::Error>()`. The kind is:
    ///
    /// - `UnexpectedEof` for [`Error::Truncated`];
    /// - `InvalidInput` for errors that only a wrong call can cause: [`Error::InvalidParams`],
    ///   [`Error::InvalidState`], [`Error::ContentSizeMismatch`], [`Error::EmptyInput`],
    ///   [`Error::OutputTooSmall`] and [`Error::IsaUnavailable`];
    /// - `InvalidInput` also for [`Error::DictRequired`] and [`Error::DictMismatch`];
    /// - `InvalidData` for all others. Damaged data can cause each of them.
    fn from(e: Error) -> io::Error {
        let kind = match e {
            Error::Truncated => ErrorKind::UnexpectedEof,
            Error::InvalidParams
            | Error::InvalidState
            | Error::EmptyInput
            | Error::OutputTooSmall
            | Error::IsaUnavailable(_)
            | Error::ContentSizeMismatch
            | Error::DictRequired
            | Error::DictMismatch => ErrorKind::InvalidInput,
            _ => ErrorKind::InvalidData,
        };
        io::Error::new(kind, e)
    }
}

/// Compresses what is written to it into one frame, and writes that to `inner`.
///
/// **Call [`Writer::finish`] at the end.** A writer that is only dropped leaves a frame that is not
/// complete, which readers report as [`Error::Truncated`].
///
/// ```
/// use std::io::{Read, Write};
/// use simdlz::frame::{FrameOptions, Reader, Writer};
///
/// let mut file = Vec::new(); // Or a `File`, a `TcpStream`, ...
/// let mut writer = Writer::new(&mut file, &FrameOptions::new());
/// for i in 0..1000 {
///     writeln!(writer, "line {i}")?;
/// }
/// writer.finish()?;
///
/// let mut text = String::new();
/// Reader::new(&file[..]).read_to_string(&mut text)?;
/// assert_eq!(text.lines().count(), 1000);
/// # Ok::<(), std::io::Error>(())
/// ```
///
/// - The memory is that of the [`Encoder`], for any length of content. The block size decides it.
/// - Content is collected until a block is full, so many small writes are fine. `inner` gets one
///   write for each block and needs no buffer, unless the blocks are small.
/// - [`flush`](Write::flush) sends all content so far, in a block of its own if it does not fill one,
///   and flushes `inner`. Short blocks compress less well, so flush only where a reader waits. The
///   reader gets the bytes, but not where a message ends: send its length too, or make each message a
///   frame of its own, as [`Reader`](Reader#messages) shows.
/// - If `inner` fails, the writer keeps what was not written. Repeat the call to go on: no byte is
///   lost or written twice. `write` passes on [`ErrorKind::Interrupted`], as usual, and then has
///   taken nothing. The other calls repeat what was interrupted.
/// - Dropping the writer writes nothing. To finish there could hide an error, or make incomplete
///   content look complete.
#[must_use = "a frame is not complete without `finish`"]
pub struct Writer<W: Write> {
    inner: W,
    encoder: Encoder,
}

impl<W: Write> Writer<W> {
    /// Creates a writer for a frame with these options.
    pub fn new(inner: W, opts: &FrameOptions) -> Writer<W> {
        Writer::with_encoder(inner, Encoder::new(opts))
    }
    /// Creates a writer with an encoder that was set up before, for a dictionary or a declared size.
    pub fn with_encoder(inner: W, encoder: Encoder) -> Writer<W> {
        Writer { inner, encoder }
    }
    /// Ends the frame like [`Writer::finish`], but can be repeated after an error of `inner`, and
    /// does nothing once it was successful. From the first call on, writing more is an error, also if
    /// that call failed.
    ///
    /// # Errors
    ///
    /// As [`Writer::finish`].
    pub fn try_finish(&mut self) -> io::Result<()> {
        // First, so that the encoder knows of the end whatever `inner` does.
        while self.encoder.finish(&mut [])?.status != Status::Done {
            uninterrupted(|| self.send())?;
        }
        Ok(())
    }
    /// Ends the frame: writes the content that is left and the end mark, and returns `inner`. Does
    /// not flush `inner`.
    ///
    /// # Errors
    ///
    /// - The error of `inner`. This drops `inner`; [`Writer::try_finish`] keeps it.
    /// - [`Error::ContentSizeMismatch`] if the content is shorter than the declared size.
    pub fn finish(mut self) -> io::Result<W> {
        self.try_finish()?;
        Ok(self.inner)
    }
    /// Returns the inner writer.
    pub fn get_ref(&self) -> &W {
        &self.inner
    }
    /// Returns the inner writer. Writing to it damages the frame.
    pub fn get_mut(&mut self) -> &mut W {
        &mut self.inner
    }
    /// Writes what waits in the encoder to `inner`.
    fn send(&mut self) -> io::Result<()> {
        let waiting = self.encoder.waiting();
        while !waiting.is_empty() {
            match self.inner.write(waiting.bytes())? {
                0 => return Err(ErrorKind::WriteZero.into()),
                // A writer that claims more than it got is broken; no reason to panic.
                n => waiting.take(n.min(waiting.len())),
            }
        }
        Ok(())
    }
}

impl<W: Write> Write for Writer<W> {
    /// Takes content, at most up to the end of a block. If this returns an error, it has taken
    /// nothing.
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.send()?;
        // Without output, the encoder keeps the block that this call completes.
        Ok(self.encoder.encode(buf, &mut [])?.read)
    }
    /// Sends all content so far and flushes the inner writer. The frame goes on, unless
    /// [`Writer::try_finish`] was called: then this sends the rest of the frame.
    fn flush(&mut self) -> io::Result<()> {
        if self.encoder.finishing() {
            self.try_finish()?;
        } else {
            while self.encoder.flush(&mut [])?.status == Status::NeedOutput {
                uninterrupted(|| self.send())?;
            }
        }
        uninterrupted(|| self.inner.flush())
    }
}

/// Repeats `call` for as long as it is interrupted.
fn uninterrupted(mut call: impl FnMut() -> io::Result<()>) -> io::Result<()> {
    loop {
        match call() {
            Err(e) if e.kind() == ErrorKind::Interrupted => {}
            r => return r,
        }
    }
}

impl<W: Write> fmt::Debug for Writer<W> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Writer")
            .field("encoder", &self.encoder)
            .finish_non_exhaustive()
    }
}

/// Reads frames from `inner` and returns their content.
///
/// ```
/// use std::io::{BufRead, Read};
/// use simdlz::frame::{self, FrameOptions, Reader};
///
/// let mut file = frame::compress(b"one\ntwo\n", None, &FrameOptions::new())?;
/// file.extend(frame::compress(b"three\n", None, &FrameOptions::new())?);
///
/// let lines: Vec<String> = Reader::new(&file[..]).lines().collect::<Result<_, _>>()?;
/// assert_eq!(lines, ["one", "two", "three"]);
/// # Ok::<(), std::io::Error>(())
/// ```
///
/// - **The content is complete only when `read` returns 0.** A frame that is damaged or cut short
///   gives its good blocks first, and then an error.
/// - Joined frames are read as one, up to the end of `inner`; other bytes behind a frame are an
///   error. After each frame, `read` waits for `inner`, because another frame may follow. If `inner`
///   stays open, such as a socket, use [`Reader::single_frame`].
/// - It never asks `inner` for bytes behind the end of a frame, except to see whether another
///   follows. It asks once for each block, and up to four times for a small frame. If the frames or
///   blocks are small, put a [`BufReader`](std::io::BufReader) around a file.
/// - Errors of `inner` are passed on, [`ErrorKind::Interrupted`] and [`ErrorKind::WouldBlock`] too.
///   Repeat the call to go on.
/// - The memory is that of the [`Decoder`]: 129 KiB at most, or less with
///   [`Decoder::set_max_block_size`]. To limit the content, for all frames together, use
///   [`Decoder::set_max_content`].
///
/// The reader also implements [`BufRead`], which gives access to a block without a copy.
///
/// # Messages
///
/// To send messages on a connection, make each one a frame:
///
/// ```
/// use std::io::{self, Read, Write};
/// use simdlz::frame::{Decoder, FrameOptions, Reader, Writer};
///
/// fn send(socket: &mut impl Write, message: &[u8]) -> io::Result<()> {
///     let mut writer = Writer::new(socket, &FrameOptions::new());
///     writer.write_all(message)?;
///     writer.finish()?.flush()
/// }
/// fn receive(socket: &mut impl Read) -> io::Result<Vec<u8>> {
///     let mut decoder = Decoder::new();
///     decoder.set_max_content(1 << 20); // The largest message to accept.
///     let mut message = Vec::new();
///     // Reads exactly this frame, and does not wait for more.
///     Reader::with_decoder(socket, decoder).single_frame().read_to_end(&mut message)?;
///     Ok(message)
/// }
/// # let mut wire = Vec::new();
/// # send(&mut wire, b"question")?;
/// # send(&mut wire, b"answer")?;
/// # let mut wire = &wire[..];
/// # assert_eq!(receive(&mut wire)?, b"question");
/// # assert_eq!(receive(&mut wire)?, b"answer");
/// # Ok::<(), io::Error>(())
/// ```
pub struct Reader<R> {
    inner: R,
    decoder: Decoder,
    single: bool,
    /// A frame was complete, so the input may end where the next one would start.
    had_frame: bool,
    ended: bool,
}

impl<R: Read> Reader<R> {
    /// Creates a reader.
    pub fn new(inner: R) -> Reader<R> {
        Reader::with_decoder(inner, Decoder::new())
    }
    /// Creates a reader with a decoder that was set up before, for a dictionary or a limit. It must
    /// be at the start of a frame: new, or after [`Decoder::reset`].
    pub fn with_decoder(inner: R, decoder: Decoder) -> Reader<R> {
        Reader {
            inner,
            decoder,
            single: false,
            had_frame: false,
            ended: false,
        }
    }
    /// Stops at the end of the first frame. Then `inner` is exactly behind it, once `read` has
    /// returned 0.
    pub fn single_frame(mut self) -> Reader<R> {
        self.single = true;
        self
    }
    /// Returns what the header of the current frame says. Reads the header first, if necessary.
    ///
    /// If the frame needs a dictionary, this is the place to find out which:
    ///
    /// ```
    /// # use std::io::Read;
    /// # use simdlz::frame::{self, FrameOptions, Reader};
    /// # use simdlz::{Dict, EncoderDict};
    /// # let encoder_dict = EncoderDict::new(b"the quick brown fox")?;
    /// # let file = frame::compress(b"a quick brown fox", Some(&encoder_dict), &FrameOptions::new())?;
    /// # let look_up = |_: u32| Dict::new(b"the quick brown fox");
    /// let mut reader = Reader::new(&file[..]);
    /// if let Some(id) = reader.info()?.dict_id {
    ///     reader.decoder_mut().set_dict(&look_up(id)?)?;
    /// }
    /// let mut content = Vec::new();
    /// reader.read_to_end(&mut content)?;
    /// # assert_eq!(content, b"a quick brown fox");
    /// # Ok::<(), std::io::Error>(())
    /// ```
    ///
    /// # Errors
    ///
    /// Those of `inner`, and those of [`decompress`](super::decompress) for a header. At the end of
    /// the input the error is [`Error::Truncated`].
    pub fn info(&mut self) -> io::Result<FrameInfo> {
        loop {
            if let Some(info) = self.decoder.info() {
                return Ok(info);
            }
            if !self.read_input()? {
                return Err(Error::Truncated.into());
            }
            if let Err(e) = self.decoder.decode(&[], &mut []) {
                // What comes behind the header, such as a missing dictionary, is for `read` to say.
                if self.decoder.info().is_none() {
                    return Err(e.into());
                }
            }
        }
    }
    /// Returns the decoder, to set a dictionary or a limit. Do not reset it or give it input here:
    /// the reader would lose its place.
    pub fn decoder_mut(&mut self) -> &mut Decoder {
        &mut self.decoder
    }
    /// Returns the inner reader.
    pub fn get_ref(&self) -> &R {
        &self.inner
    }
    /// Returns the inner reader and the decoder. After [`Decoder::reset`], the decoder can be used
    /// for another frame. In the middle of a frame, bytes that were read from `inner` can be lost.
    pub fn into_parts(self) -> (R, Decoder) {
        (self.inner, self.decoder)
    }

    /// Reads once from `inner`. Returns false if the input has ended where it may.
    fn read_input(&mut self) -> io::Result<bool> {
        let room = self.decoder.input_room();
        let most = room.len();
        match self.inner.read(room)? {
            0 if self.had_frame && self.decoder.between_frames() => {
                self.ended = true;
                Ok(false)
            }
            0 => Err(Error::Truncated.into()),
            // A reader that claims more than it was asked for is broken; no reason to panic.
            n => {
                self.decoder.add_input(n.min(most));
                Ok(true)
            }
        }
    }
    /// Reads content to `buf`, which may be empty: then until content waits in the decoder. Returns
    /// 0 if there is none any more.
    fn fill(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        while !self.ended {
            let p = self.decoder.decode(&[], buf)?;
            if p.written > 0 {
                return Ok(p.written);
            }
            match p.status {
                Status::NeedOutput => return Ok(0),
                Status::NeedInput => {
                    self.read_input()?;
                }
                Status::Done if self.single => self.ended = true,
                Status::Done => {
                    self.had_frame = true;
                    self.decoder.next_frame();
                }
            }
        }
        Ok(0)
    }
}

impl<R: Read> Read for Reader<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        self.fill(buf)
    }
}

impl<R: Read> BufRead for Reader<R> {
    fn fill_buf(&mut self) -> io::Result<&[u8]> {
        if self.decoder.waiting().is_empty() {
            self.fill(&mut [])?;
        }
        Ok(self.decoder.waiting().bytes())
    }
    fn consume(&mut self, n: usize) {
        let waiting = self.decoder.waiting();
        waiting.take(n.min(waiting.len()));
    }
}

impl<R> fmt::Debug for Reader<R> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Reader")
            .field("decoder", &self.decoder)
            .field("single_frame", &self.single)
            .finish_non_exhaustive()
    }
}
