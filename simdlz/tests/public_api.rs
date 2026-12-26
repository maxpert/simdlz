//! No leakage (DESIGN.md §2 "Everything public is in this section", G2, G8).
//!
//! 1. Compile-level: every public item of §2 and §7, coerced to its exact signature. A changed
//!    signature fails to compile.
//! 2. Source-level: the crate root must `deny(missing_docs)` and `deny(unreachable_pub)` (so every
//!    `pub` item is reachable, i.e. public API); then every `pub` declaration in `src/` must be an
//!    allow-listed name, `pub mod` only `block`, `frame` and `__internal`, no public fields
//!    but those of two plain structs, no glob re-exports, `Error`/`Isa`/`Level` `#[non_exhaustive]`.
//! 3. G2: no `std::env`, no I/O, threads or clocks, no `static mut`, no `thread_local!`, no
//!    statics with interior mutability, no printing. G8: every `unsafe` block or impl carries a
//!    `// SAFETY:` comment.
//!
//! 4. Source scans: shared errors display neutral texts and `Unsupported` has no payload
//!    (`UnsupportedVersion` is unconditional); every context and dictionary has an opaque
//!    `Debug` and `Dict` is `Clone`; building without `std` is a `compile_error!`; the hidden
//!    test API is `--cfg simdlz_internal`, not a Cargo feature; rustdoc text carries no
//!    design-history labels.
//!
//! Known gap: the allow-list is by name, so an allow-listed method name on a new public type is
//! caught only through the new type's name.

#![allow(clippy::type_complexity)]

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use simdlz::{
    block, Compressor, Decompressor, Dict, DictDecompressor, EncoderDict, Error, Isa, Level,
    MultiDictDecompressor, TrainParams,
};

// ------------------------------------------------------------------ 1. signatures

#[test]
fn every_public_item_has_its_specified_signature() {
    let _: usize = simdlz::MAX_BLOCK_SIZE;
    let _: usize = simdlz::MAX_DICT_SIZE;
    let _: usize = simdlz::MAX_BLOCK_SIZE_WITH_DICT;
    assert_eq!(simdlz::MAX_BLOCK_SIZE, 1 << 20);
    assert_eq!(simdlz::MAX_BLOCK_SIZE_WITH_DICT, 65_536);
    assert_eq!(simdlz::MAX_DICT_SIZE, 65_535);
    let _: fn(usize) -> usize = simdlz::max_compressed_len;
    let _: fn(usize) -> usize = simdlz::compressed_buffer_len;
    let _: fn(usize) -> usize = simdlz::decompressed_buffer_len;

    let _: fn() -> Isa = Isa::detect;
    let _: fn(Isa) -> bool = Isa::is_available;
    let _: fn(Isa) -> &'static str = Isa::name;

    let _: fn(&[&[u8]], usize) -> Result<Vec<u8>, Error> = simdlz::train_dictionary;
    let _: fn(&[&[u8]], &TrainParams) -> Result<Vec<u8>, Error> = simdlz::train_dictionary_with;
    let _: fn(&[&[u8]], usize) -> Result<EncoderDict, Error> = simdlz::train_encoder_dictionary;
    let _: fn(&[&[u8]], &TrainParams) -> Result<EncoderDict, Error> =
        simdlz::train_encoder_dictionary_with;
    let _: fn(usize) -> Result<TrainParams, Error> = TrainParams::new;
    let _: fn(TrainParams, usize) -> Result<TrainParams, Error> = TrainParams::segment;
    let _: fn(TrainParams, usize) -> Result<TrainParams, Error> = TrainParams::kmer;
    let _: fn(TrainParams, usize) -> Result<TrainParams, Error> = TrainParams::step;

    let _: fn(&[u8]) -> Result<Dict, Error> = Dict::new;
    let _: for<'a> fn(&'a Dict) -> &'a [u8] = Dict::as_bytes;
    let _: fn(&Dict) -> usize = Dict::memory_bytes;
    let _: fn(&[u8]) -> Result<Dict, Error> = Dict::from_encoder_blob;
    let _: fn(&Dict) -> Dict = <Dict as Clone>::clone;

    let _: fn(&[u8]) -> Result<EncoderDict, Error> = EncoderDict::new;
    let _: for<'a> fn(&'a EncoderDict) -> &'a [u8] = EncoderDict::as_bytes;
    let _: fn(&EncoderDict) -> usize = EncoderDict::memory_bytes;
    let _: fn(&EncoderDict) -> Vec<u8> = EncoderDict::to_bytes;
    let _: fn(&[u8]) -> Result<EncoderDict, Error> = EncoderDict::from_bytes;

    let _: fn() -> Compressor = Compressor::new;
    let _: fn(Isa) -> Result<Compressor, Error> = Compressor::with_isa;
    let _: fn(Compressor, Level) -> Compressor = Compressor::with_level;
    let _: fn(&mut Compressor, usize) -> Result<(), Error> = Compressor::reserve;
    let _: fn(&mut Compressor, &[u8], Option<&EncoderDict>, &mut [u8]) -> Result<usize, Error> =
        Compressor::compress_block_into;
    let _: fn(&mut Compressor, &[u8], Option<&EncoderDict>, &mut Vec<u8>) -> Result<usize, Error> =
        Compressor::compress_block_append;
    let _: fn(&Compressor) -> Isa = Compressor::isa;
    let _: fn(&Compressor) -> usize = Compressor::memory_bytes;

    let _: fn() -> Decompressor = Decompressor::new;
    let _: fn(Isa) -> Result<Decompressor, Error> = Decompressor::with_isa;
    let _: fn(&mut Decompressor, usize) -> Result<(), Error> = Decompressor::reserve;
    let _: fn(&mut Decompressor, &[u8], usize, &mut [u8]) -> Result<usize, Error> =
        Decompressor::decompress_block_into;
    let _: fn(&mut Decompressor, &[u8], usize, &mut Vec<u8>) -> Result<(), Error> =
        Decompressor::decompress_block_append;
    let _: fn(Decompressor, &Dict) -> DictDecompressor = Decompressor::with_dict;
    let _: fn(&Decompressor) -> Isa = Decompressor::isa;
    let _: fn(&Decompressor) -> usize = Decompressor::memory_bytes;

    let _: fn(&Dict) -> DictDecompressor = DictDecompressor::new;
    let _: fn(&Dict, Isa) -> Result<DictDecompressor, Error> = DictDecompressor::with_isa;
    let _: fn(&mut DictDecompressor, usize) -> Result<(), Error> = DictDecompressor::reserve;
    let _: fn(&mut DictDecompressor, &Dict) = DictDecompressor::rebind;
    let _: fn(&mut DictDecompressor, &[u8], usize, &mut [u8]) -> Result<usize, Error> =
        DictDecompressor::decompress_block_into;
    let _: for<'a, 'b> fn(&'a mut DictDecompressor, &'b [u8], usize) -> Result<&'a [u8], Error> =
        DictDecompressor::decompress_block_ref;
    let _: fn(&DictDecompressor) -> Isa = DictDecompressor::isa;
    let _: fn(&DictDecompressor) -> usize = DictDecompressor::memory_bytes;

    let _: fn() -> MultiDictDecompressor = MultiDictDecompressor::new;
    let _: fn(Isa) -> Result<MultiDictDecompressor, Error> = MultiDictDecompressor::with_isa;
    let _: fn(&mut MultiDictDecompressor, usize) -> Result<(), Error> =
        MultiDictDecompressor::reserve;
    let _: fn(&mut MultiDictDecompressor, &[u8], usize, &Dict, &mut [u8]) -> Result<usize, Error> =
        MultiDictDecompressor::decompress_block_into;
    let _: for<'a, 'b, 'c> fn(
        &'a mut MultiDictDecompressor,
        &'b [u8],
        usize,
        &'c Dict,
    ) -> Result<&'a [u8], Error> = MultiDictDecompressor::decompress_block_ref;
    let _: fn(&mut MultiDictDecompressor, &[u8], usize, &Dict, &mut Vec<u8>) -> Result<(), Error> =
        MultiDictDecompressor::decompress_block_append;
    let _: fn(&MultiDictDecompressor) -> Isa = MultiDictDecompressor::isa;
    let _: fn(&MultiDictDecompressor) -> usize = MultiDictDecompressor::memory_bytes;

    let _: fn(&[u8]) -> Result<Vec<u8>, Error> = block::compress;
    let _: fn(&[u8], &mut [u8]) -> Result<usize, Error> = block::compress_into;
    let _: fn(&[u8], usize) -> Result<Vec<u8>, Error> = block::decompress;
    let _: fn(&[u8], usize, &mut [u8]) -> Result<usize, Error> = block::decompress_into;

    #[cfg(feature = "frame")]
    {
        use simdlz::frame::{self, FrameOptions};
        let _: fn() -> FrameOptions = FrameOptions::new;
        let _: fn() -> FrameOptions = <FrameOptions as Default>::default;
        let _: fn(FrameOptions, bool) -> FrameOptions = FrameOptions::checksum;
        let _: fn(FrameOptions, usize) -> Result<FrameOptions, Error> = FrameOptions::block_size;
        let _: fn(FrameOptions, bool) -> FrameOptions = FrameOptions::index;
        let _: fn(FrameOptions, usize) -> FrameOptions = FrameOptions::user_data;
        let _: fn(&[u8], Option<&EncoderDict>, &FrameOptions) -> Result<Vec<u8>, Error> =
            frame::compress;
        let _: fn(&[u8], Option<&Dict>, usize) -> Result<Vec<u8>, Error> = frame::decompress;
    }
}

#[cfg(feature = "frame")]
#[test]
fn every_public_item_for_streams_has_its_specified_signature() {
    use simdlz::frame::{
        Decoder, Encoder, FrameInfo, FrameOptions, Progress, Reader, Status, Writer,
    };
    use std::io;
    type W = Vec<u8>;
    type R = io::Empty;
    let _: fn(&EncoderDict) -> EncoderDict = <EncoderDict as Clone>::clone;

    let _: fn(&FrameOptions) -> Encoder = Encoder::new;
    let _: fn(&FrameOptions, &EncoderDict) -> Result<Encoder, Error> = Encoder::with_dict;
    let _: fn(&mut Encoder, Option<u64>) -> Result<(), Error> = Encoder::set_content_size;
    let _: fn(&mut Encoder, &[u8], &mut [u8]) -> Result<Progress, Error> = Encoder::encode;
    let _: fn(&mut Encoder, &mut [u8]) -> Result<Progress, Error> = Encoder::flush;
    let _: fn(&mut Encoder, &mut [u8]) -> Result<Progress, Error> = Encoder::finish;
    let _: fn(&mut Encoder) = Encoder::reset;
    let _: fn(&Encoder) -> usize = Encoder::memory_bytes;

    let _: fn() -> Decoder = Decoder::new;
    let _: fn(&mut Decoder, &Dict) -> Result<(), Error> = Decoder::set_dict;
    let _: fn(&mut Decoder, u64) = Decoder::set_max_content;
    let _: fn(&mut Decoder, usize) = Decoder::set_max_block_size;
    const _: usize = Decoder::max_memory(4096);
    const _: usize = Encoder::max_memory(4096, 1000) + Encoder::INDEX_MEMORY;
    const _: usize = Encoder::recommended_output_size(4096);
    let _: fn(&mut Decoder, &[u8], &mut [u8]) -> Result<Progress, Error> = Decoder::decode;
    let _: fn(&Decoder) -> Result<(), Error> = Decoder::finish;
    let _: fn(&Decoder) -> Option<FrameInfo> = Decoder::info;
    let _: fn(&mut Decoder) = Decoder::reset;
    let _: fn(&Decoder) -> usize = Decoder::memory_bytes;

    let _: fn(W, &FrameOptions) -> Writer<W> = Writer::new;
    let _: fn(W, &FrameOptions, &EncoderDict) -> Result<Writer<W>, Error> = Writer::with_dict;
    let _: fn(W, Encoder) -> Writer<W> = Writer::with_encoder;
    let _: fn(&mut Writer<W>, Option<u64>) -> Result<(), Error> = Writer::set_content_size;
    let _: fn(&mut Writer<W>) -> io::Result<()> = Writer::end_frame;
    let _: fn(Writer<W>, u64) -> Writer<W> = Writer::split_frames;
    let _: fn(&mut Writer<W>) -> io::Result<()> = Writer::try_finish;
    let _: fn(Writer<W>) -> io::Result<W> = Writer::finish;
    let _: for<'a> fn(&'a Writer<W>) -> &'a W = Writer::get_ref;
    let _: for<'a> fn(&'a mut Writer<W>) -> &'a mut W = Writer::get_mut;

    let _: fn(R) -> Reader<R> = Reader::new;
    let _: fn(R, Decoder) -> Reader<R> = Reader::with_decoder;
    let _: fn(Reader<R>) -> Reader<R> = Reader::single_frame;
    let _: fn(&mut Reader<R>) -> io::Result<FrameInfo> = Reader::info;
    let _: for<'a> fn(&'a mut Reader<R>) -> &'a mut Decoder = Reader::decoder_mut;
    let _: for<'a> fn(&'a Reader<R>) -> &'a R = Reader::get_ref;
    let _: for<'a> fn(&'a mut Reader<R>) -> &'a mut R = Reader::get_mut;
    let _: fn(Reader<R>) -> R = Reader::into_inner;
    let _: for<'a> fn(&'a mut Reader<R>, R) -> R = Reader::restart;
    let _: fn(Reader<R>) -> (R, Decoder) = Reader::into_parts;
    let _: fn(Error) -> io::Error = io::Error::from;

    fn value<T: std::fmt::Debug + Copy + Eq + Send + Sync + 'static>() {}
    // The state objects can move into a task.
    fn object<T: std::fmt::Debug + Send + 'static>() {}
    value::<Progress>();
    value::<Status>();
    value::<FrameInfo>();
    object::<Encoder>();
    object::<Decoder>();
    object::<Writer<W>>();
    object::<Reader<R>>();
    fn write<T: io::Write>() {}
    fn read<T: io::BufRead>() {}
    write::<Writer<W>>();
    read::<Reader<R>>();
}

#[cfg(feature = "frame")]
#[test]
fn every_public_item_for_user_data_and_damage_has_its_specified_signature() {
    use simdlz::frame::{
        Cursor, Decoder, Encoder, Gap, Seekable, ThreadedWriter, UserData, Writer,
    };
    use std::io;
    type S = Vec<u8>;
    let _: fn(&mut Encoder, u32, &[u8]) -> Result<(), Error> = Encoder::add_user_data;
    let _: fn(&mut Writer<S>, u32, &[u8]) -> io::Result<()> = Writer::add_user_data;
    let _: fn(&mut ThreadedWriter<S>, u32, &[u8]) -> io::Result<()> = ThreadedWriter::add_user_data;
    let _: fn(&mut Decoder, &[u32], usize) = Decoder::keep_user_data;
    let _: fn(&mut Decoder) -> Option<UserData> = Decoder::take_user_data;
    let _: fn(&Seekable<S>, u32, usize) -> io::Result<Vec<UserData>> = Seekable::user_data;
    let _ = |d: UserData| -> (u32, u64, Vec<u8>) { (d.tag, d.at, d.bytes) };

    let _: fn(&mut Cursor<S>) -> io::Result<Option<Gap>> = Cursor::skip_damage;
    let _ = |g: Gap| -> (u64, u64) { (g.at, g.len) };

    fn value<T: std::fmt::Debug + Clone + Eq + Send + Sync + 'static>() {}
    value::<UserData>();
    value::<Gap>();
}

#[cfg(feature = "frame")]
#[test]
fn every_public_item_for_seeking_has_its_specified_signature() {
    use simdlz::frame::{Cursor, Piece, ReadAt, SeekOptions, Seekable};
    use std::fs::File;
    use std::io;
    use std::ops::Range;
    use std::sync::Arc;
    type S = Vec<u8>;
    let _: fn() -> SeekOptions = SeekOptions::new;
    let _: fn() -> SeekOptions = <SeekOptions as Default>::default;
    let _: fn(SeekOptions, &Dict) -> SeekOptions = SeekOptions::dict;
    let _: fn(SeekOptions, u64) -> SeekOptions = SeekOptions::max_content;
    let _: fn(SeekOptions, usize) -> SeekOptions = SeekOptions::max_block_size;
    let _: fn(SeekOptions, usize) -> SeekOptions = SeekOptions::max_points;

    let _: fn(S, &SeekOptions) -> io::Result<Seekable<S>> = Seekable::open;
    let _: fn(S, &SeekOptions) -> io::Result<Seekable<S>> = Seekable::scan;
    let _: fn(&Seekable<S>) -> u64 = Seekable::content_len;
    let _: fn(&Seekable<S>) -> usize = Seekable::memory_bytes;
    let _: fn(&Seekable<S>) -> Cursor<S> = Seekable::cursor;
    let _: fn(&Seekable<S>, &mut [u8], usize) -> io::Result<()> = Seekable::decompress_into;
    fn _pieces(s: &Seekable<S>) -> impl Iterator<Item = Piece> + '_ {
        s.pieces(1)
    }

    let _: fn(&mut Cursor<S>, &mut [u8], u64) -> io::Result<usize> = Cursor::read_at;
    let _: fn(&mut Cursor<S>, &mut [u8], &Piece) -> io::Result<()> = Cursor::decompress_piece;
    let _: fn(&Cursor<S>) -> usize = Cursor::memory_bytes;
    let _: fn(&Piece) -> Range<u64> = Piece::content;
    let _: fn(&Piece) -> usize = Piece::content_len;

    fn source<T: ReadAt + ?Sized>() {}
    source::<[u8]>();
    source::<&[u8]>();
    source::<Vec<u8>>();
    source::<File>();
    source::<&File>();
    source::<Arc<File>>();
    source::<Box<dyn ReadAt>>();
    fn cursor<T: io::Read + io::BufRead + io::Seek>() {}
    cursor::<Cursor<&File>>();
    fn shared<T: std::fmt::Debug + Send + Sync + Clone + 'static>() {}
    shared::<Seekable<S>>();
    shared::<Seekable<File>>();
    shared::<Seekable<&'static [u8]>>();
    shared::<Piece>();
    shared::<SeekOptions>();
    fn object<T: std::fmt::Debug + Send + 'static>() {}
    object::<Cursor<File>>();
}

#[cfg(feature = "frame")]
#[test]
fn every_public_item_for_threads_has_its_specified_signature() {
    use simdlz::frame::{self, FrameOptions, Job, ParCompress, ThreadedWriter};
    use std::io;
    type W = Vec<u8>;
    type T = ThreadedWriter<W>;
    let _: fn(W, &FrameOptions, usize) -> T = ThreadedWriter::new;
    let _: fn(W, &FrameOptions, &EncoderDict, usize) -> Result<T, Error> =
        ThreadedWriter::with_dict;
    let _: fn(&mut T, fn(Job)) -> Result<(), Error> = ThreadedWriter::set_spawner;
    let _: fn(T, u64) -> T = ThreadedWriter::split_frames;
    let _: fn(&mut T, Option<u64>) -> Result<(), Error> = ThreadedWriter::set_content_size;
    let _: fn(&mut T) -> io::Result<()> = ThreadedWriter::try_finish;
    let _: fn(T) -> io::Result<W> = ThreadedWriter::finish;
    let _: fn(&mut T) -> io::Result<()> = ThreadedWriter::end_frame;
    let _: for<'a> fn(&'a T) -> &'a W = ThreadedWriter::get_ref;
    let _: for<'a> fn(&'a mut T) -> &'a mut W = ThreadedWriter::get_mut;
    const _: usize = ThreadedWriter::max_memory(4096, 1000, 4);
    let _: fn(Job) = Job::run;

    type Into =
        fn(&[u8], Option<&EncoderDict>, &FrameOptions, &mut [u8], usize) -> Result<usize, Error>;
    let _: Into = frame::compress_into;
    let _: fn(usize, &FrameOptions) -> usize = frame::max_frame_len;
    fn _new<'a>(
        src: &'a [u8],
        o: &FrameOptions,
        out: &'a mut [u8],
    ) -> Result<ParCompress<'a>, Error> {
        ParCompress::new(src, None, o, out, 4)
    }
    let _: fn(&ParCompress<'static>) = ParCompress::work;
    let _: fn(ParCompress<'static>) -> Result<usize, Error> = ParCompress::finish;
    const _: usize = ParCompress::max_memory(4096, 1000, 4);

    fn object<T: std::fmt::Debug + Send + 'static>() {}
    object::<T>();
    object::<Job>();
    fn shared<T: std::fmt::Debug + Send + Sync>() {}
    shared::<ParCompress<'_>>();
    // The inner writer stays on the thread of the caller.
    fn write<T: io::Write>() {}
    write::<ThreadedWriter<LocalWriter>>();
}

/// A writer that is not `Send`.
#[cfg(feature = "frame")]
struct LocalWriter(std::rc::Rc<Vec<u8>>);
#[cfg(feature = "frame")]
impl std::io::Write for LocalWriter {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        Ok(b.len().min(self.0.len()))
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[test]
fn trait_bounds() {
    fn error<
        T: std::error::Error + std::fmt::Display + std::fmt::Debug + Copy + Eq + Send + Sync + 'static,
    >() {
    }
    fn value<T: std::fmt::Debug + Copy + Eq + Send + Sync + 'static>() {}
    fn send_sync<T: Send + Sync>() {}
    fn send<T: Send>() {}
    error::<Error>();
    value::<Isa>();
    value::<Level>();
    send_sync::<Dict>();
    send_sync::<EncoderDict>();
    send::<Compressor>();
    send::<Decompressor>();
    send::<DictDecompressor>();
    send::<MultiDictDecompressor>();
    send::<TrainParams>();
    assert_eq!(Level::default(), Level::Default);
    // Every context and dictionary is Debug; Dict is Clone.
    fn debug<T: std::fmt::Debug>() {}
    fn clone<T: Clone>() {}
    debug::<Compressor>();
    debug::<Decompressor>();
    debug::<DictDecompressor>();
    debug::<MultiDictDecompressor>();
    debug::<Dict>();
    debug::<EncoderDict>();
    debug::<TrainParams>();
    clone::<Dict>();
}

/// `Debug` is opaque: it names the type and shows sizes and the ISA at most, never the
/// dictionary bytes, the index or the scratch buffers.
#[test]
fn debug_is_opaque_and_dict_clones() {
    let bytes = vec![b'Z'; simdlz::MAX_DICT_SIZE];
    let d = Dict::new(&bytes).unwrap();
    let ed = EncoderDict::new(&bytes).unwrap();
    let mut c = Compressor::new();
    c.reserve(simdlz::MAX_BLOCK_SIZE).unwrap();
    let mut dec = Decompressor::new();
    dec.reserve(simdlz::MAX_BLOCK_SIZE).unwrap();
    let mut dd = DictDecompressor::new(&d);
    dd.reserve(simdlz::MAX_BLOCK_SIZE_WITH_DICT).unwrap();
    let mut md = MultiDictDecompressor::new();
    md.decompress_block_ref(&[1; 40], 40, &d).unwrap();
    let cases = [
        ("Dict", format!("{d:?}")),
        ("EncoderDict", format!("{ed:?}")),
        ("Compressor", format!("{c:?}")),
        ("Decompressor", format!("{dec:?}")),
        ("DictDecompressor", format!("{dd:?}")),
        ("DictDecompressor", format!("{dd:#?}")),
        ("MultiDictDecompressor", format!("{md:?}")),
    ];
    #[cfg(feature = "frame")]
    let cases = {
        use simdlz::frame::{compress, FrameOptions, SeekOptions, Seekable};
        let f = compress(&bytes, None, &FrameOptions::new().index(true)).unwrap();
        let s = Seekable::open(f, &SeekOptions::new()).unwrap();
        let mut v = cases.to_vec();
        v.push(("Seekable", format!("{s:?}")));
        v.push(("Cursor", format!("{:?}", s.cursor())));
        v.push(("SeekOptions", format!("{:?}", SeekOptions::new().dict(&d))));
        v
    };
    for (name, s) in &cases {
        assert!(
            s.contains(name),
            "{name}: Debug `{s}` does not name the type"
        );
        assert!(
            s.len() <= 256,
            "{name}: Debug is {} characters long: not opaque (sizes and ISA at most)",
            s.len()
        );
        // Dictionary bytes (b'Z' = 90), a kernel table, function pointers, raw pointers.
        for leak in ["ZZZZ", "90, 90", "[90", "Kernels", "fn(", "0x"] {
            assert!(
                !s.contains(leak),
                "{name}: Debug `{s}` shows internals (`{leak}`)"
            );
        }
    }
    let d2 = d.clone();
    assert!(d2.as_bytes() == d.as_bytes());
    assert_eq!(d2.memory_bytes(), d.memory_bytes());
    let small = Dict::new(b"abc").unwrap();
    assert_eq!(small.clone().as_bytes(), b"abc");
}

fn all_errors() -> Vec<Error> {
    #[allow(unused_mut)]
    let mut v = vec![
        Error::EmptyInput,
        Error::InputTooLarge,
        Error::DictTooLarge,
        Error::OutputTooSmall,
        Error::InvalidParams,
        Error::IsaUnavailable(Isa::Avx2),
        Error::BadHeader,
        Error::Unsupported,
        Error::Corrupt,
        Error::BadOffset,
        Error::LengthMismatch,
        Error::UnsupportedVersion(2),
    ];
    #[cfg(feature = "frame")]
    v.extend([
        Error::BadMagic,
        Error::DictRequired,
        Error::DictMismatch,
        Error::ChecksumMismatch,
        Error::LimitExceeded,
        Error::Truncated,
        Error::ContentSizeMismatch,
        Error::InvalidState,
        Error::NoIndex,
    ]);
    v
}

/// The kinds that the documentation of the conversion gives.
#[cfg(feature = "frame")]
#[test]
fn errors_have_the_documented_io_kind() {
    use std::io::{self, ErrorKind};
    for e in all_errors() {
        let want = match e {
            Error::Truncated => ErrorKind::UnexpectedEof,
            // Only a wrong call causes these.
            Error::InvalidParams
            | Error::InvalidState
            | Error::ContentSizeMismatch
            | Error::EmptyInput
            | Error::OutputTooSmall
            | Error::IsaUnavailable(_) => ErrorKind::InvalidInput,
            Error::DictRequired | Error::DictMismatch => ErrorKind::InvalidInput,
            _ => ErrorKind::InvalidData,
        };
        let io = io::Error::from(e);
        assert_eq!(io.kind(), want, "{e:?}");
        let inner = io.get_ref().and_then(|x| x.downcast_ref::<Error>());
        assert_eq!(inner, Some(&e));
    }
    // As with `?` in a function that returns an `io::Result`.
    let e = simdlz::frame::FrameOptions::new().block_size(1000);
    assert_eq!(
        io::Error::from(e.unwrap_err()).kind(),
        ErrorKind::InvalidInput
    );
}

#[test]
fn errors_display_distinct_messages() {
    let msgs: Vec<String> = all_errors().iter().map(|e| e.to_string()).collect();
    for (e, m) in all_errors().iter().zip(&msgs) {
        assert!(!m.is_empty(), "{e:?}: empty Display");
    }
    let set: BTreeSet<&String> = msgs.iter().collect();
    assert_eq!(
        set.len(),
        msgs.len(),
        "two errors share a Display message: {msgs:?}"
    );
    let src: &dyn std::error::Error = &Error::Corrupt;
    assert!(src.source().is_none());
}

/// The errors shared by blocks, the encoder-dictionary blob and the frame display neutral
/// texts (no "block", "frame", "blob" or "dictionary"); `Unsupported` carries no payload and
/// `UnsupportedVersion` exists without the `frame` feature.
#[test]
fn shared_errors_display_neutral_texts() {
    for e in [
        Error::BadHeader,
        Error::Corrupt,
        Error::UnsupportedVersion(2),
    ] {
        let m = e.to_string().to_lowercase();
        for w in ["block", "frame", "blob", "dictionary"] {
            assert!(
                !m.contains(w),
                "{e:?} displays `{m}`: it is also returned for non-{w} input (R2: neutral text)"
            );
        }
    }
    assert!(matches!(Error::Unsupported, Error::Unsupported));
    let lib =
        std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("src/lib.rs")).unwrap();
    assert!(
        !strip(&lib).contains("UnsupportedBlockType"),
        "R2: UnsupportedBlockType(u8) is replaced by the payload-free Unsupported"
    );
}

// ------------------------------------------------------------------ 2. source scan

fn src_files() -> Vec<(PathBuf, String)> {
    fn walk(d: &Path, out: &mut Vec<(PathBuf, String)>) {
        for e in std::fs::read_dir(d).unwrap() {
            let p = e.unwrap().path();
            if p.is_dir() {
                walk(&p, out);
            } else if p.extension().is_some_and(|x| x == "rs") {
                let s = std::fs::read_to_string(&p).unwrap();
                out.push((p, s));
            }
        }
    }
    let mut v = Vec::new();
    walk(&Path::new(env!("CARGO_MANIFEST_DIR")).join("src"), &mut v);
    assert!(!v.is_empty());
    v.sort();
    v
}

/// Source with comments removed and string/char literal contents blanked (lifetimes kept).
fn strip(s: &str) -> String {
    let b: Vec<char> = s.chars().collect();
    let mut o = String::with_capacity(s.len());
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        let n = b.get(i + 1).copied();
        if c == '/' && n == Some('/') {
            while i < b.len() && b[i] != '\n' {
                i += 1;
            }
        } else if c == '/' && n == Some('*') {
            let mut depth = 0;
            while i < b.len() {
                if b[i] == '/' && b.get(i + 1) == Some(&'*') {
                    depth += 1;
                    i += 2;
                } else if b[i] == '*' && b.get(i + 1) == Some(&'/') {
                    depth -= 1;
                    i += 2;
                    if depth == 0 {
                        break;
                    }
                } else {
                    i += 1;
                }
            }
            o.push(' ');
        } else if c == 'r'
            && (n == Some('"')
                || (n == Some('#') && b.get(i + 2).is_some_and(|&x| x == '"' || x == '#')))
            && (i == 0 || !(b[i - 1].is_alphanumeric() || b[i - 1] == '_'))
        {
            // Raw string r"..." / r#"..."#.
            let mut j = i + 1;
            let mut hashes = 0;
            while b[j] == '#' {
                hashes += 1;
                j += 1;
            }
            j += 1;
            loop {
                if j >= b.len() {
                    break;
                }
                if b[j] == '"' && (0..hashes).all(|k| b.get(j + 1 + k) == Some(&'#')) {
                    j += 1 + hashes;
                    break;
                }
                j += 1;
            }
            o.push_str("\"\"");
            i = j;
        } else if c == '"' {
            i += 1;
            while i < b.len() && b[i] != '"' {
                if b[i] == '\\' {
                    i += 1;
                }
                i += 1;
            }
            i += 1;
            o.push_str("\"\"");
        } else if c == '\'' && (n == Some('\\') || b.get(i + 2) == Some(&'\'')) {
            // Char literal (a lifetime has no closing quote two characters on).
            i += 1;
            while i < b.len() && b[i] != '\'' {
                if b[i] == '\\' {
                    i += 1;
                }
                i += 1;
            }
            i += 1;
            o.push_str("' '");
        } else {
            o.push(c);
            i += 1;
        }
    }
    o
}

fn tokens(s: &str) -> Vec<String> {
    let mut t = Vec::new();
    let mut cur = String::new();
    for c in s.chars() {
        if c.is_alphanumeric() || c == '_' {
            cur.push(c);
        } else {
            if !cur.is_empty() {
                t.push(std::mem::take(&mut cur));
            }
            if !c.is_whitespace() {
                t.push(c.to_string());
            }
        }
    }
    if !cur.is_empty() {
        t.push(cur);
    }
    t
}

const ALLOWED: &[&str] = &[
    // crate root (§2, §7)
    "MAX_BLOCK_SIZE",
    "MAX_BLOCK_SIZE_WITH_DICT",
    "MAX_DICT_SIZE",
    "max_compressed_len",
    "compressed_buffer_len",
    "decompressed_buffer_len",
    "Error",
    "Isa",
    "Level",
    "train_dictionary",
    "train_dictionary_with",
    "train_encoder_dictionary",
    "train_encoder_dictionary_with",
    "TrainParams",
    "Dict",
    "EncoderDict",
    "Compressor",
    "Decompressor",
    "DictDecompressor",
    "MultiDictDecompressor",
    "block",
    "frame",
    // methods
    "detect",
    "is_available",
    "name",
    "new",
    "segment",
    "kmer",
    "step",
    "as_bytes",
    "memory_bytes",
    "level",
    "with_level",
    "to_bytes",
    "from_bytes",
    "from_encoder_blob",
    "with_isa",
    "reserve",
    "compress_block_into",
    "compress_block_append",
    "isa",
    "decompress_block_into",
    "decompress_block_append",
    "with_dict",
    "rebind",
    "decompress_block_ref",
    // block, frame
    "compress",
    "compress_into",
    "decompress",
    "decompress_into",
    "FrameOptions",
    "checksum",
    "block_size",
    "Encoder",
    "Decoder",
    "Writer",
    "Reader",
    "Progress",
    "Status",
    "FrameInfo",
    "set_content_size",
    "encode",
    "flush",
    "finish",
    "reset",
    "set_dict",
    "set_max_content",
    "set_max_block_size",
    "max_memory",
    "decode",
    "info",
    "with_encoder",
    "try_finish",
    "get_ref",
    "get_mut",
    "with_decoder",
    "single_frame",
    "restart",
    "decoder_mut",
    "into_inner",
    "into_parts",
    "recommended_output_size",
    "index",
    "INDEX_MEMORY",
    "split_frames",
    "ReadAt",
    "SeekOptions",
    "dict",
    "max_content",
    "max_points",
    "max_block_size",
    "Seekable",
    "open",
    "scan",
    "content_len",
    "cursor",
    "pieces",
    "Cursor",
    "read_at",
    "decompress_piece",
    "Piece",
    "content",
    "ThreadedWriter",
    "set_spawner",
    "end_frame",
    "Job",
    "run",
    "max_frame_len",
    "ParCompress",
    "work",
    "user_data",
    "add_user_data",
    "keep_user_data",
    "take_user_data",
    "UserData",
    "Gap",
    "skip_damage",
    // cfg(simdlz_internal) (#[doc(hidden)], not a Cargo feature)
    "__internal",
    "KernelSet",
    "kernel_sets",
    "compressor",
    "decompressor",
    "dict_decompressor",
    "encoder_dict",
    "selftest",
    "DecodePath",
    "decompress_block_into_traced",
    "dict_decompress_block_into_traced",
    "decompress_in_place",
];

/// Public fields: those of `frame::Progress` and `frame::FrameInfo`, which are plain data.
const ALLOWED_FIELDS: &[(&str, &str)] = &[
    ("src/frame.rs", "read"),
    ("src/frame.rs", "written"),
    ("src/frame.rs", "status"),
    ("src/frame/decoder.rs", "content_size"),
    ("src/frame/decoder.rs", "block_size"),
    ("src/frame/decoder.rs", "dict_id"),
    ("src/frame/decoder.rs", "checksum"),
    ("src/frame/own.rs", "tag"),
    ("src/frame/own.rs", "at"),
    ("src/frame/own.rs", "bytes"),
    ("src/frame/skip.rs", "at"),
    ("src/frame/skip.rs", "len"),
];

#[derive(Debug, Default)]
struct Scan {
    items: Vec<(String, String, String)>, // file, kind, name
    fields: Vec<(String, String)>,
    globs: Vec<String>,
}

fn scan() -> Scan {
    let mut sc = Scan::default();
    for (p, src) in src_files() {
        let file = p
            .strip_prefix(env!("CARGO_MANIFEST_DIR"))
            .unwrap()
            .display()
            .to_string();
        let t = tokens(&strip(&src));
        let mut i = 0;
        while i < t.len() {
            if t[i] != "pub" || (i > 0 && t[i - 1] == "$") {
                i += 1;
                continue;
            }
            let mut j = i + 1;
            if t.get(j).map(String::as_str) == Some("(")
                || t.get(j).map(String::as_str) == Some("$")
            {
                i += 1;
                continue; // pub(crate), pub(super), pub(in ..), macro `pub $vis`
            }
            while j < t.len()
                && ["unsafe", "async", "extern", "default", "\"", "C"].contains(&t[j].as_str())
            {
                j += 1;
            }
            let Some(kind) = t.get(j).cloned() else { break };
            let mut kind = kind;
            if kind == "const" && t.get(j + 1).is_some_and(|x| x == "fn" || x == "unsafe") {
                kind = "fn".into();
                while t.get(j + 1).is_some_and(|x| x != "fn") {
                    j += 1;
                }
                j += 1;
            }
            match kind.as_str() {
                "use" => {
                    let mut last: Option<String> = None;
                    let mut k = j + 1;
                    while k < t.len() && t[k] != ";" {
                        let x = t[k].as_str();
                        match x {
                            "," | "}" => {
                                if let Some(n) = last.take() {
                                    sc.items.push((file.clone(), "use".into(), n));
                                }
                            }
                            "*" => sc.globs.push(format!("{file}: pub use ...::*")),
                            "as" => {
                                last = t.get(k + 1).cloned();
                                k += 1;
                            }
                            _ if x.chars().all(|c| c.is_alphanumeric() || c == '_')
                                && x != "self"
                                && x != "crate"
                                && x != "super" =>
                            {
                                last = Some(x.to_string())
                            }
                            _ => {}
                        }
                        k += 1;
                    }
                    if let Some(n) = last {
                        sc.items.push((file.clone(), "use".into(), n));
                    }
                    i = k;
                }
                "fn" | "struct" | "enum" | "const" | "static" | "mod" | "trait" | "type"
                | "union" | "macro" => {
                    let name = t.get(j + 1).cloned().unwrap_or_default();
                    sc.items.push((file.clone(), kind.clone(), name));
                    i = j + 1;
                }
                other => {
                    if t.get(j + 1).is_some_and(|x| x == ":") {
                        sc.fields.push((file.clone(), other.to_string()));
                    } else {
                        sc.items.push((
                            file.clone(),
                            format!("unknown `pub {other}`"),
                            other.to_string(),
                        ));
                    }
                    i = j + 1;
                }
            }
        }
    }
    sc
}

#[test]
fn crate_root_denies_missing_docs_and_unreachable_pub() {
    let lib =
        std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("src/lib.rs")).unwrap();
    let s: String = strip(&lib).split_whitespace().collect();
    for lint in ["missing_docs", "unreachable_pub"] {
        assert!(
            s.contains(&format!("#![deny({lint}")) || s.contains(&format!("#![forbid({lint}")) || (s.contains("#![deny(") && s.contains(lint)),
            "src/lib.rs must #![deny({lint})]: with it every `pub` item is public API and documented"
        );
    }
}

#[test]
fn only_the_specified_items_are_public() {
    let sc = scan();
    let allowed: BTreeSet<&str> = ALLOWED.iter().copied().collect();
    let unexpected: Vec<String> = sc
        .items
        .iter()
        .filter(|(_, _, n)| !allowed.contains(n.as_str()))
        .map(|(f, k, n)| format!("{f}: pub {k} {n}"))
        .collect();
    assert!(
        unexpected.is_empty(),
        "public items outside DESIGN.md §2/§7 (make them pub(crate) or private):\n{}",
        unexpected.join("\n")
    );
    let mods: Vec<String> = sc
        .items
        .iter()
        .filter(|(_, k, n)| k == "mod" && !["block", "frame", "__internal"].contains(&n.as_str()))
        .map(|(f, _, n)| format!("{f}: pub mod {n}"))
        .collect();
    assert!(
        mods.is_empty(),
        "no pub module besides block and frame (DESIGN.md §2): {mods:?}"
    );
    let fields: Vec<_> = sc
        .fields
        .iter()
        .filter(|(f, n)| !ALLOWED_FIELDS.contains(&(f.as_str(), n.as_str())))
        .collect();
    assert!(
        fields.is_empty(),
        "public fields outside the allowed ones (DESIGN.md §2): {fields:?}"
    );
    assert!(sc.globs.is_empty(), "glob re-exports: {:?}", sc.globs);
    // The scan sees the API it is supposed to see.
    for must in [
        "Compressor",
        "decompress_block_ref",
        "train_encoder_dictionary",
        "block",
    ] {
        assert!(
            sc.items.iter().any(|(_, _, n)| n == must),
            "the scan did not find `pub` {must}: scanner broken?"
        );
    }
}

#[test]
fn error_isa_level_are_non_exhaustive() {
    for (p, src) in src_files() {
        let s = strip(&src);
        for name in ["Error", "Isa", "Level"] {
            let pat = format!("pub enum {name} ");
            let pat2 = format!("pub enum {name}{{");
            let at = s.find(&pat).or_else(|| s.find(&pat2));
            if let Some(at) = at {
                let before = &s[..at];
                let start = before.rfind(['}', ';']).map(|x| x + 1).unwrap_or(0);
                assert!(
                    before[start..].contains("non_exhaustive"),
                    "{}: enum {name} is not #[non_exhaustive]",
                    p.display()
                );
            }
        }
    }
}

#[test]
fn no_environment_global_state_or_io() {
    const BANNED: &[(&str, &str)] = &[
        ("std::env", "environment (G2)"),
        ("env::var", "environment (G2)"),
        ("env::args", "environment (G2)"),
        ("static mut", "mutable static (G2)"),
        ("thread_local!", "thread-local state (G2)"),
        ("macro_export", "exported macro (API leak)"),
        ("std::fs", "I/O"),
        ("std::net", "I/O"),
        ("std::process", "process control"),
        ("std::thread", "threads"),
        ("thread::spawn", "threads"),
        ("std::time", "clock"),
        ("Instant::now", "clock"),
        ("SystemTime", "clock"),
        ("println!", "printing"),
        ("eprintln!", "printing"),
        ("print!(", "printing"),
        ("eprint!(", "printing"),
        ("dbg!(", "printing"),
    ];
    const INTERIOR: &[&str] = &[
        "Atomic",
        "Mutex",
        "RwLock",
        "Cell",
        "OnceLock",
        "OnceCell",
        "LazyLock",
        "LazyCell",
        "Lazy<",
        "UnsafeCell",
        "Condvar",
    ];
    // What the caller asks for: files that it has opened, and threads that end with the call or with
    // the writer.
    const EXCEPT: &[(&str, &str)] = &[
        ("src/frame/source.rs", "std::fs"),
        ("src/frame/seek.rs", "std::fs"),
        ("src/frame/seek.rs", "std::thread"),
        ("src/frame/parallel.rs", "std::thread"),
        ("src/frame/threaded.rs", "std::thread"),
    ];
    let mut bad = Vec::new();
    for (p, src) in src_files() {
        let s = strip(&src);
        for (pat, why) in BANNED {
            if EXCEPT.iter().any(|(f, x)| p.ends_with(f) && x == pat) {
                continue;
            }
            if s.contains(pat) {
                bad.push(format!("{}: `{pat}` ({why})", p.display()));
            }
        }
        // Statics: no interior mutability (no process-wide counters, caches or ids).
        let mut from = 0;
        while let Some(k) = s[from..].find("static") {
            let at = from + k;
            from = at + 6;
            let prev = s[..at].chars().next_back();
            let next = s[at + 6..].chars().next();
            if prev.is_some_and(|c| c == '\'' || c.is_alphanumeric() || c == '_')
                || next.is_some_and(|c| c.is_alphanumeric() || c == '_')
            {
                continue; // 'static, or part of an identifier
            }
            let decl_end = s[at..].find(['=', ';']).map(|e| at + e).unwrap_or(s.len());
            let decl = &s[at..decl_end];
            if let Some(ty) = INTERIOR.iter().find(|t| decl.contains(*t)) {
                bad.push(format!(
                    "{}: static with interior mutability ({ty}): `{}`",
                    p.display(),
                    decl.trim()
                ));
            }
        }
    }
    assert!(
        bad.is_empty(),
        "G2: no environment, no global state, no I/O:\n{}",
        bad.join("\n")
    );
}

#[test]
fn every_unsafe_block_has_a_safety_comment() {
    let mut bad = Vec::new();
    for (p, src) in src_files() {
        let lines: Vec<&str> = src.lines().collect();
        let stripped: Vec<String> = strip(&src).lines().map(str::to_string).collect();
        for (i, l) in stripped.iter().enumerate() {
            let t = l.trim_start();
            let is_block = l.contains("unsafe {") || l.trim_end().ends_with("unsafe");
            let is_impl = t.starts_with("unsafe impl");
            if !(is_block || is_impl) || l.contains("unsafe fn") {
                continue;
            }
            let lo = i.saturating_sub(6);
            if !lines[lo..=i.min(lines.len() - 1)]
                .iter()
                .any(|x| x.contains("SAFETY:"))
            {
                bad.push(format!(
                    "{}:{}: {}",
                    p.display(),
                    i + 1,
                    lines.get(i).unwrap_or(&"").trim()
                ));
            }
        }
    }
    assert!(
        bad.is_empty(),
        "G8: unsafe without a `// SAFETY:` comment:\n{}",
        bad.join("\n")
    );
}

// ------------------------------------------------------------------ 4. source scans

fn crate_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

/// Source with `//` comment lines dropped and all whitespace removed (string literals kept).
fn flat_code(src: &str) -> String {
    src.lines()
        .filter(|l| !l.trim_start().starts_with("//"))
        .flat_map(|l| l.split_whitespace())
        .collect()
}

/// The `std` feature stays (default on) for a future `no_std` build; building without it
/// is a `compile_error!` with a message that names the feature.
#[test]
fn building_without_std_is_a_clear_compile_error() {
    let lib = std::fs::read_to_string(crate_dir().join("src/lib.rs")).unwrap();
    let flat = flat_code(&lib);
    let pat = "#[cfg(not(feature=\"std\"))]compile_error!(";
    let at = flat.find(pat).unwrap_or_else(|| {
        panic!("src/lib.rs: no `#[cfg(not(feature = \"std\"))] compile_error!(\"...\")` (R8)")
    });
    let rest = &flat[at + pat.len()..];
    let msg = rest
        .strip_prefix('"')
        .and_then(|r| r.split('"').next())
        .unwrap_or("");
    assert!(
        msg.contains("std") && msg.len() >= 20,
        "R8: the compile_error! message must say that the `std` feature is required: `{msg}`"
    );
    let toml = std::fs::read_to_string(crate_dir().join("Cargo.toml")).unwrap();
    let t: String = toml.split_whitespace().collect();
    assert!(
        t.contains("default=[\"std\"") && t.contains("std=[]"),
        "Cargo.toml: the `std` feature exists and is on by default"
    );
}

/// The hidden test API is `--cfg simdlz_internal` (a crates.io user cannot enable it), not
/// the `internal-test` Cargo feature; the cfg is declared for `unexpected_cfgs`; the tests that
/// use it say how to run them.
#[test]
fn hidden_test_api_is_a_cfg_not_a_feature() {
    let mut bad = Vec::new();
    let toml = std::fs::read_to_string(crate_dir().join("Cargo.toml")).unwrap();
    if toml.contains("internal-test") {
        bad.push("simdlz/Cargo.toml still has the `internal-test` feature".to_string());
    }
    let t: String = toml
        .lines()
        .filter(|l| !l.trim_start().starts_with('#'))
        .flat_map(|l| l.split_whitespace())
        .collect();
    if !((t.contains("[lints.rust]") || t.contains("[lints]"))
        && t.contains("unexpected_cfgs")
        && t.contains("cfg(simdlz_internal)"))
    {
        bad.push(
            "simdlz/Cargo.toml: no `[lints.rust] unexpected_cfgs = { check-cfg = \
             ['cfg(simdlz_internal)'] }`"
                .to_string(),
        );
    }
    let bench = crate_dir().join("../simdlz-bench/Cargo.toml");
    if let Ok(b) = std::fs::read_to_string(&bench) {
        if b.contains("internal-test") {
            bad.push("simdlz-bench/Cargo.toml still enables `internal-test`".to_string());
        }
    }
    for (p, src) in src_files() {
        if flat_code(&src).contains("internal-test") {
            bad.push(format!("{}: `feature = \"internal-test\"`", p.display()));
        }
    }
    let lib = flat_code(&std::fs::read_to_string(crate_dir().join("src/lib.rs")).unwrap());
    if !(lib.contains("#[cfg(simdlz_internal)]#[doc(hidden)]pubmod__internal")
        || lib.contains("#[doc(hidden)]#[cfg(simdlz_internal)]pubmod__internal"))
    {
        bad.push("src/lib.rs: `pub mod __internal` is not behind #[cfg(simdlz_internal)]".into());
    }
    let readme = std::fs::read_to_string(crate_dir().join("tests/README.md")).unwrap_or_default();
    let cmd = "RUSTFLAGS=\"--cfg simdlz_internal\"";
    let mut users = 0;
    for dir in ["tests", "tests/common"] {
        for e in std::fs::read_dir(crate_dir().join(dir)).unwrap() {
            let p = e.unwrap().path();
            if p.extension().is_none_or(|x| x != "rs")
                || p.file_name().is_some_and(|f| f == "public_api.rs")
            {
                continue;
            }
            let s = std::fs::read_to_string(&p).unwrap();
            if flat_code(&s).contains("feature=\"internal-test\"") {
                bad.push(format!("{}: cfg(feature = \"internal-test\")", p.display()));
            }
            if s.contains("cfg(simdlz_internal)") {
                users += 1;
                let header: String = s
                    .lines()
                    .take_while(|l| l.starts_with("//!") || l.trim().is_empty())
                    .collect::<Vec<_>>()
                    .join("\n");
                if !header.contains(cmd) && !readme.contains(cmd) {
                    bad.push(format!(
                        "{}: uses cfg(simdlz_internal) but neither its header nor \
                         tests/README.md gives `{cmd} cargo test ...`",
                        p.display()
                    ));
                }
            }
        }
    }
    assert!(users > 0, "no test uses cfg(simdlz_internal): scan broken?");
    assert!(bad.is_empty(), "R9:\n{}", bad.join("\n"));
}

/// The `///` and `//!` text of every source file, one entry per run of consecutive doc lines:
/// (file, first line, text joined with spaces).
fn doc_blocks() -> Vec<(String, usize, String)> {
    let mut out = Vec::new();
    for (p, src) in src_files() {
        let file = p
            .strip_prefix(env!("CARGO_MANIFEST_DIR"))
            .unwrap()
            .display()
            .to_string();
        let mut cur: Option<(usize, String)> = None;
        for (i, l) in src.lines().enumerate() {
            let t = l.trim_start();
            let doc = t
                .strip_prefix("//!")
                .or_else(|| t.strip_prefix("///").filter(|_| !t.starts_with("////")));
            match (doc, cur.as_mut()) {
                (Some(d), Some((_, text))) => {
                    text.push(' ');
                    text.push_str(d.trim());
                }
                (Some(d), None) => cur = Some((i + 1, d.trim().to_string())),
                (None, _) => {
                    if let Some((at, text)) = cur.take() {
                        out.push((file.clone(), at, text));
                    }
                }
            }
        }
        if let Some((at, text)) = cur.take() {
            out.push((file.clone(), at, text));
        }
    }
    out
}

/// Removes the one allowed mention of FORMAT.md: "the block format is specified in FORMAT.md",
/// optionally as a Markdown link (`[FORMAT.md](<relative path>)`), any case.
fn drop_allowed_format_phrase(text: &str) -> String {
    let lower = text.to_lowercase();
    let key = "block format is specified in";
    let mut out = String::new();
    let mut from = 0;
    while let Some(k) = lower[from..].find(key) {
        let at = from + k;
        let Some(f) = lower[at..].find("format.md") else {
            break;
        };
        let mut end = at + f + "format.md".len();
        if lower[end..].starts_with("`") {
            end += 1;
        }
        if lower[end..].starts_with("](") {
            if let Some(c) = lower[end..].find(')') {
                end += c + 1;
            }
        }
        out.push_str(&text[from..at]);
        from = end;
    }
    out.push_str(&text[from..]);
    out
}

fn word_at(s: &str, at: usize, len: usize) -> bool {
    let b = s.as_bytes();
    let before = at == 0 || !(b[at - 1].is_ascii_alphanumeric() || b[at - 1] == b'_');
    let after = at + len >= b.len() || !(b[at + len].is_ascii_alphanumeric());
    before && after
}

/// Rustdoc text describes the crate, not its history: no DESIGN.md, no FORMAT.md section
/// labels (`§`), no "freq3", no "page" (the crate has blocks) and no word that starts with `poc`. One
/// phrase is allowed: "the block format is specified in FORMAT.md" (optionally a
/// repository-relative link).
#[test]
fn rustdoc_has_no_design_history_labels() {
    const SUBSTR: &[&str] = &["design.md", "format.md", "§", "freq3", "page"];
    let mut bad = Vec::new();
    let blocks = doc_blocks();
    assert!(
        blocks.len() > 20,
        "doc scan found {} doc blocks: broken?",
        blocks.len()
    );
    for (file, line, text) in blocks {
        let t = drop_allowed_format_phrase(&text).to_lowercase();
        let mut hits: Vec<String> = Vec::new();
        for n in SUBSTR {
            if t.contains(n) {
                hits.push(n.to_string());
            }
        }
        for (i, _) in t.match_indices("poc") {
            let b = t.as_bytes();
            if i == 0 || !(b[i - 1].is_ascii_alphanumeric() || b[i - 1] == b'_') {
                hits.push("poc…".into());
                break;
            }
        }
        if !hits.is_empty() {
            let snippet: String = text.chars().take(100).collect();
            bad.push(format!("{file}:{line}: {hits:?} in `{snippet}`"));
        }
    }
    assert!(
        bad.is_empty(),
        "R10: rustdoc text with design-history labels ({} doc blocks):\n{}",
        bad.len(),
        bad.join("\n")
    );
}

/// The rustdoc scan's allowance works and its words match.
#[test]
fn rustdoc_scan_self_check() {
    assert_eq!(
        drop_allowed_format_phrase(
            "x The block format is specified in [FORMAT.md](../FORMAT.md). y"
        ),
        "x The . y"
    );
    assert_eq!(
        drop_allowed_format_phrase("the block format is specified in `FORMAT.md`"),
        "the "
    );
    assert!(drop_allowed_format_phrase("see FORMAT.md §4").contains("FORMAT.md"));
    assert!(word_at("use option a here", 4, 8));
    assert!(!word_at("option and", 0, 8));
}

/// The text of every comment (`//`, `///`, `//!`, `/* */`) and every string literal's contents
/// in `s`, one entry per comment or literal: (1-based line, text). Char literals are skipped.
fn comments_and_strings(s: &str) -> Vec<(usize, String)> {
    let b: Vec<char> = s.chars().collect();
    let mut out = Vec::new();
    let mut line = 1;
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        let n = b.get(i + 1).copied();
        let start_line = line;
        if c == '\n' {
            line += 1;
            i += 1;
        } else if c == '/' && n == Some('/') {
            let from = i;
            while i < b.len() && b[i] != '\n' {
                i += 1;
            }
            out.push((start_line, b[from..i].iter().collect()));
        } else if c == '/' && n == Some('*') {
            let from = i;
            let mut depth = 0;
            while i < b.len() {
                if b[i] == '\n' {
                    line += 1;
                }
                if b[i] == '/' && b.get(i + 1) == Some(&'*') {
                    depth += 1;
                    i += 2;
                } else if b[i] == '*' && b.get(i + 1) == Some(&'/') {
                    depth -= 1;
                    i += 2;
                    if depth == 0 {
                        break;
                    }
                } else {
                    i += 1;
                }
            }
            out.push((start_line, b[from..i.min(b.len())].iter().collect()));
        } else if c == 'r'
            && (n == Some('"')
                || (n == Some('#') && b.get(i + 2).is_some_and(|&x| x == '"' || x == '#')))
            && (i == 0 || !(b[i - 1].is_alphanumeric() || b[i - 1] == '_'))
        {
            let mut j = i + 1;
            let mut hashes = 0;
            while b[j] == '#' {
                hashes += 1;
                j += 1;
            }
            j += 1;
            let from = j;
            let mut end = b.len();
            while j < b.len() {
                if b[j] == '\n' {
                    line += 1;
                }
                if b[j] == '"' && (0..hashes).all(|k| b.get(j + 1 + k) == Some(&'#')) {
                    end = j;
                    j += 1 + hashes;
                    break;
                }
                j += 1;
            }
            out.push((start_line, b[from..end].iter().collect()));
            i = j;
        } else if c == '"' {
            i += 1;
            let from = i;
            while i < b.len() && b[i] != '"' {
                if b[i] == '\\' {
                    i += 1;
                }
                if b.get(i) == Some(&'\n') {
                    line += 1;
                }
                i += 1;
            }
            out.push((start_line, b[from..i.min(b.len())].iter().collect()));
            i += 1;
        } else if c == '\'' && (n == Some('\\') || b.get(i + 2) == Some(&'\'')) {
            i += 1;
            while i < b.len() && b[i] != '\'' {
                if b[i] == '\\' {
                    i += 1;
                }
                i += 1;
            }
            i += 1;
        } else {
            i += 1;
        }
    }
    out
}

/// Whether `text` holds something shaped like an email address (`name@host.tld`).
fn has_email(text: &str) -> bool {
    text.match_indices('@').any(|(at, _)| {
        let name = text[..at].chars().next_back();
        let host: String = text[at + 1..]
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-'))
            .collect();
        let Some((domain, tld)) = host.trim_end_matches('.').rsplit_once('.') else {
            return false;
        };
        name.is_some_and(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | '+'))
            && !domain.is_empty()
            && tld.len() >= 2
            && tld.chars().all(|c| c.is_ascii_alphabetic())
    })
}

/// Words that no published file may hold: home-directory paths, email addresses, `POC` as a
/// whole word (it must not match "epochs") and `TODO(owner)`. Case-insensitive.
fn leak_words(text: &str) -> Vec<String> {
    let t = text.to_lowercase();
    let mut hits = Vec::new();
    for n in ["/users/", "/home/", "todo(owner)"] {
        if t.contains(n) {
            hits.push(n.to_string());
        }
    }
    if t.match_indices("poc")
        .any(|(at, n)| word_at(&t, at, n.len()))
    {
        hits.push("poc".to_string());
    }
    if has_email(&t) {
        hits.push("email".to_string());
    }
    hits
}

/// The rustdoc scan reads doc comments only. Every comment and string literal in `src/**/*.rs` is
/// scanned too: no [`leak_words`], and no DESIGN.md or section labels (FORMAT.md may be named).
#[test]
fn shipped_sources_have_no_leak_words_in_comments_or_strings() {
    let mut bad = Vec::new();
    let mut scanned = 0;
    for (p, src) in src_files() {
        let file = p
            .strip_prefix(env!("CARGO_MANIFEST_DIR"))
            .unwrap()
            .display()
            .to_string();
        for (line, text) in comments_and_strings(&src) {
            scanned += 1;
            let mut hits = leak_words(&text);
            for n in ["design.md", "§"] {
                if text.to_lowercase().contains(n) {
                    hits.push(n.to_string());
                }
            }
            if !hits.is_empty() {
                let snippet: String = text.chars().take(100).collect();
                bad.push(format!("{file}:{line}: {hits:?} in `{snippet}`"));
            }
        }
    }
    assert!(scanned > 200, "scanned {scanned} comments: scan broken?");
    assert!(
        bad.is_empty(),
        "leak words in comments or strings ({}):\n{}",
        bad.len(),
        bad.join("\n")
    );
}

/// Every text file of the repository (documents, manifests, sources, tests, tools), line by line:
/// no [`leak_words`]. `TODO(owner)` is allowed in a `Cargo.toml`. This file holds the words
/// themselves and is skipped.
#[test]
fn repository_text_has_no_leak_words() {
    fn walk(p: &Path, out: &mut Vec<PathBuf>) {
        if p.is_dir() {
            // Build output and the generator's temporary copy.
            if p.file_name()
                .is_some_and(|f| f == "target" || f == "reference")
            {
                return;
            }
            for e in std::fs::read_dir(p).unwrap() {
                walk(&e.unwrap().path(), out);
            }
        } else if p.extension().is_none_or(|x| x != "bin")
            && p.file_name().is_some_and(|f| f != "public_api.rs")
        {
            out.push(p.to_path_buf());
        }
    }
    let root = crate_dir().join("..");
    let mut files = Vec::new();
    for f in [
        "README.md",
        "FORMAT.md",
        "DESIGN.md",
        "LICENSE",
        "LICENSE-THIRD-PARTY",
        "Cargo.toml",
        "simdlz",
        "simdlz-bench",
        "tools",
    ] {
        walk(&root.join(f), &mut files);
    }
    assert!(files.len() > 50, "{} files: scan broken?", files.len());
    let mut bad = Vec::new();
    for p in files {
        let text = String::from_utf8_lossy(&std::fs::read(&p).unwrap()).into_owned();
        let manifest = p.file_name().is_some_and(|f| f == "Cargo.toml");
        for (i, l) in text.lines().enumerate() {
            let mut hits = leak_words(l);
            hits.retain(|h| !(manifest && h == "todo(owner)"));
            if !hits.is_empty() {
                bad.push(format!("{}:{}: {hits:?}", p.display(), i + 1));
            }
        }
    }
    assert!(bad.is_empty(), "leak words:\n{}", bad.join("\n"));
}

/// The leak scan's extractor and word matching work.
#[test]
fn leak_scan_self_check() {
    let src =
        "let a = 1; // POC here\n/* two\n x */ let s = \"/Users/x\"; let r = r#\"raw\"#;\n'a';";
    let got = comments_and_strings(src);
    assert_eq!(got.len(), 4, "{got:?}");
    assert_eq!(got[0].0, 1);
    assert_eq!(got[1].0, 2);
    assert_eq!(got[2].0, 3);
    assert_eq!(leak_words("// crate / POC cycles"), ["poc"]);
    assert_eq!(leak_words("// Poc."), ["poc"]);
    assert_eq!(leak_words("built in /Users/x or /home/x").len(), 2);
    assert_eq!(leak_words("write to first.last@example.com."), ["email"]);
    assert_eq!(leak_words("// TODO(owner): x"), ["todo(owner)"]);
    for ok in [
        "// epochs and pocket",
        "// the block format is specified in FORMAT.md",
        "@<offset>+<len>",
        "the `@offset+len` of a line",
        "a@b",
    ] {
        assert!(leak_words(ok).is_empty(), "{ok}");
    }
}
