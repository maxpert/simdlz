//! The codecs under test, each behind [`Codec`] and each writing its own block format.

use std::ffi::{c_char, c_int, c_void, CStr};

use simdlz::{
    train_encoder_dictionary, Compressor, Decompressor, Dict, DictDecompressor, EncoderDict,
    MAX_BLOCK_SIZE_WITH_DICT, MAX_DICT_SIZE,
};
use zstd::zstd_safe::{zstd_sys, CParameter};
use zxc_sys as zxc;

// The LZ4 library is the one that `lzzzz` builds and links.
use lzzzz as _;

/// Size of the samples that the C dictionary builders are given.
const SAMPLE: usize = 4096;

/// One codec, with or without a dictionary. Failures of the libraries are bugs here and panic.
pub trait Codec {
    /// Compresses `src` into `dst` and returns the length of the block.
    fn compress(&mut self, src: &[u8], dst: &mut [u8]) -> usize;
    /// Decompresses `block`, which holds `raw_len` bytes, and returns them: in `out`, or in a buffer
    /// of the codec, which with a dictionary is directly behind its copy of the dictionary.
    fn decompress<'a>(&'a mut self, block: &[u8], raw_len: usize, out: &'a mut [u8]) -> &'a [u8];
}

type Make<'a> = Box<dyn Fn() -> Box<dyn Codec> + 'a>;

/// Makes the codecs that `wanted` accepts by their names.
fn make(list: Vec<(&'static str, Make)>, wanted: &dyn Fn(&str) -> bool) -> Vec<Named> {
    list.into_iter()
        .filter(|(name, _)| wanted(name))
        .map(|(name, make)| (name, make()))
        .collect()
}

/// A codec with its name in the report.
pub type Named = (&'static str, Box<dyn Codec>);

/// The wanted codecs in the order of the report. Each dictionary is trained on `training`. simdlz takes
/// none for blocks of more than 64 KiB, so there are no codecs with a dictionary then.
pub fn all(training: &[u8], block: usize, wanted: &dyn Fn(&str) -> bool) -> Vec<Named> {
    let list: Vec<(_, Make)> = vec![
        (
            "simdlz+dict",
            Box::new(|| Box::new(SimdlzDict::new(training))),
        ),
        (
            "lz4+dict",
            Box::new(|| Box::new(Lz4Dict::new(training, block))),
        ),
        ("simdlz", Box::new(|| Box::new(Simdlz::new()))),
        ("lz4", Box::new(|| Box::new(Lz4::new()))),
        (
            "zstd+dict",
            Box::new(|| Box::new(ZstdDict::new(training, block))),
        ),
        ("zstd", Box::new(|| Box::new(Zstd::new()))),
        (
            "zxc+dict",
            Box::new(|| Box::new(Zxc::new(block, train_zxc(training)))),
        ),
        ("zxc", Box::new(|| Box::new(Zxc::new(block, Vec::new())))),
    ];
    let dict = block <= MAX_BLOCK_SIZE_WITH_DICT;
    make(list, &|name| {
        wanted(name) && (dict || !name.ends_with("+dict"))
    })
}

/// The wanted codecs without a dictionary, as [`all`] has them, except that simdlz writes to `out`. For
/// destinations of exactly the length of a block.
pub fn exact(block: usize, wanted: &dyn Fn(&str) -> bool) -> Vec<Named> {
    let list: Vec<(_, Make)> = vec![
        ("simdlz", Box::new(|| Box::new(SimdlzSlice(Simdlz::new())))),
        ("lz4", Box::new(|| Box::new(Lz4::new()))),
        ("zstd", Box::new(|| Box::new(Zstd::new()))),
        ("zxc", Box::new(|| Box::new(Zxc::new(block, Vec::new())))),
    ];
    make(list, wanted)
}

/// Bytes a destination needs for every codec to decompress a block of `raw_len` bytes into it.
pub fn output_len(raw_len: usize) -> usize {
    // SAFETY: a pure function of its argument.
    let zxc = unsafe { zxc::zxc_decompress_block_bound(raw_len) };
    simdlz::decompressed_buffer_len(raw_len).max(zxc)
}

/// The versions of the C libraries.
pub fn versions() -> String {
    // SAFETY: both functions return a pointer to a static NUL-terminated string.
    let (lz4, zxc) = unsafe {
        (
            CStr::from_ptr(LZ4_versionString()),
            CStr::from_ptr(zxc::zxc_version_string()),
        )
    };
    format!(
        "lz4 {} zstd {} zxc {}",
        lz4.to_string_lossy(),
        zstd::zstd_safe::version_string(),
        zxc.to_string_lossy()
    )
}

/// A copy of a dictionary with room behind it. The room starts at 32 modulo 64, the place that
/// simdlz chooses for the blocks in its own buffer.
struct Prefix {
    buf: Vec<u8>,
    dict_at: usize,
    room_at: usize,
}

impl Prefix {
    fn new(dict: &[u8], room: usize) -> Self {
        let mut buf = vec![0; 64 + dict.len() + room];
        let unaligned = buf.as_ptr() as usize + dict.len();
        let dict_at = (32 + 64 - unaligned % 64) % 64;
        let room_at = dict_at + dict.len();
        buf[dict_at..room_at].copy_from_slice(dict);
        Prefix {
            buf,
            dict_at,
            room_at,
        }
    }
    fn dict(&self) -> &[u8] {
        &self.buf[self.dict_at..self.room_at]
    }
}

// ------------------------------------------------------------------ simdlz

struct Simdlz {
    c: Compressor,
    d: Decompressor,
    /// The decompressed block.
    plain: Vec<u8>,
}

impl Simdlz {
    fn new() -> Self {
        Simdlz {
            c: Compressor::new(),
            d: Decompressor::new(),
            plain: Vec::new(),
        }
    }
}

impl Codec for Simdlz {
    fn compress(&mut self, src: &[u8], dst: &mut [u8]) -> usize {
        self.c.compress_block_into(src, None, dst).expect("simdlz")
    }
    fn decompress<'a>(&'a mut self, block: &[u8], raw_len: usize, _: &'a mut [u8]) -> &'a [u8] {
        self.plain.clear();
        self.d
            .decompress_block_append(block, raw_len, &mut self.plain)
            .expect("simdlz");
        &self.plain
    }
}

/// simdlz without a dictionary, decompressing into a slice.
struct SimdlzSlice(Simdlz);

impl Codec for SimdlzSlice {
    fn compress(&mut self, src: &[u8], dst: &mut [u8]) -> usize {
        self.0.compress(src, dst)
    }
    fn decompress<'a>(&'a mut self, block: &[u8], raw_len: usize, out: &'a mut [u8]) -> &'a [u8] {
        let n = self.0.d.decompress_block_into(block, raw_len, out);
        &out[..n.expect("simdlz")]
    }
}

struct SimdlzDict {
    c: Compressor,
    dict: EncoderDict,
    d: DictDecompressor,
}

impl SimdlzDict {
    fn new(training: &[u8]) -> Self {
        let dict = train_encoder_dictionary(&[training], MAX_DICT_SIZE).expect("simdlz training");
        let decoder = Dict::new(dict.as_bytes()).expect("simdlz dictionary");
        SimdlzDict {
            c: Compressor::new(),
            d: DictDecompressor::new(&decoder),
            dict,
        }
    }
}

impl Codec for SimdlzDict {
    fn compress(&mut self, src: &[u8], dst: &mut [u8]) -> usize {
        self.c
            .compress_block_into(src, Some(&self.dict), dst)
            .expect("simdlz")
    }
    fn decompress<'a>(&'a mut self, block: &[u8], raw_len: usize, _: &'a mut [u8]) -> &'a [u8] {
        self.d.decompress_block_ref(block, raw_len).expect("simdlz")
    }
}

// ------------------------------------------------------------------ LZ4

extern "C" {
    fn LZ4_createStream() -> *mut c_void;
    fn LZ4_freeStream(stream: *mut c_void) -> c_int;
    fn LZ4_sizeofState() -> c_int;
    fn LZ4_loadDictSlow(stream: *mut c_void, dict: *const c_char, len: c_int) -> c_int;
    fn LZ4_compress_fast_continue(
        stream: *mut c_void,
        src: *const c_char,
        dst: *mut c_char,
        src_len: c_int,
        capacity: c_int,
        acceleration: c_int,
    ) -> c_int;
    fn LZ4_compress_fast_extState(
        state: *mut c_void,
        src: *const c_char,
        dst: *mut c_char,
        src_len: c_int,
        capacity: c_int,
        acceleration: c_int,
    ) -> c_int;
    fn LZ4_compress_fast_extState_fastReset(
        state: *mut c_void,
        src: *const c_char,
        dst: *mut c_char,
        src_len: c_int,
        capacity: c_int,
        acceleration: c_int,
    ) -> c_int;
    fn LZ4_decompress_safe(
        src: *const c_char,
        dst: *mut c_char,
        src_len: c_int,
        capacity: c_int,
    ) -> c_int;
    fn LZ4_decompress_safe_usingDict(
        src: *const c_char,
        dst: *mut c_char,
        src_len: c_int,
        capacity: c_int,
        dict: *const c_char,
        dict_len: c_int,
    ) -> c_int;
    fn LZ4_versionString() -> *const c_char;
}

fn c_len(len: usize) -> c_int {
    c_int::try_from(len).expect("length fits a C int")
}

/// An `LZ4_stream_t`, freed on drop.
struct Lz4Stream(*mut c_void);

impl Lz4Stream {
    fn new() -> Self {
        // SAFETY: no arguments; the result is checked.
        let stream = unsafe { LZ4_createStream() };
        assert!(!stream.is_null(), "LZ4_createStream failed");
        Lz4Stream(stream)
    }
}

impl Drop for Lz4Stream {
    fn drop(&mut self) {
        // SAFETY: created by LZ4_createStream and freed only here.
        unsafe { LZ4_freeStream(self.0) };
    }
}

/// The longest input for which `LZ4_compress_fast_extState_fastReset` is used. It clears the
/// 16 KiB hash table only once in about 64 KiB of input, but the entries of earlier blocks cost
/// time too: it is slightly faster at 1 KiB and slower at 2 KiB. From 4 KiB on it clears the table
/// for every block, like `LZ4_compress_fast_extState`.
const LZ4_FAST_RESET_MAX: usize = 1024;

/// LZ4 level 1 without a dictionary.
struct Lz4 {
    state: Lz4Stream,
}

impl Lz4 {
    fn new() -> Self {
        Lz4 {
            state: Lz4Stream::new(),
        }
    }
}

impl Codec for Lz4 {
    fn compress(&mut self, src: &[u8], dst: &mut [u8]) -> usize {
        let compress = if src.len() <= LZ4_FAST_RESET_MAX {
            LZ4_compress_fast_extState_fastReset
        } else {
            LZ4_compress_fast_extState
        };
        // SAFETY: a stream object is a valid, aligned and initialised state, and stays one after
        // each call; both buffers are passed with their lengths.
        let n = unsafe {
            compress(
                self.state.0,
                src.as_ptr().cast(),
                dst.as_mut_ptr().cast(),
                c_len(src.len()),
                c_len(dst.len()),
                1,
            )
        };
        assert!(n > 0, "LZ4 compression failed");
        n as usize
    }
    fn decompress<'a>(&'a mut self, block: &[u8], raw_len: usize, out: &'a mut [u8]) -> &'a [u8] {
        assert!(raw_len <= out.len());
        // LZ4 is told the size of the whole buffer: it is faster while the end is far away.
        // SAFETY: LZ4 reads `block.len()` bytes and writes at most `out.len()`.
        let n = unsafe {
            LZ4_decompress_safe(
                block.as_ptr().cast(),
                out.as_mut_ptr().cast(),
                c_len(block.len()),
                c_len(out.len()),
            )
        };
        &out[..usize::try_from(n).expect("LZ4 decompression failed")]
    }
}

/// LZ4 level 1 with a dictionary (the stream interface).
///
/// Each block is copied behind the dictionary and compressed there, with a copy of a stream that
/// has the dictionary loaded. LZ4 then sees one contiguous input and one hash table. At every
/// block size from 1 to 64 KiB this is as fast as or faster than `LZ4_attach_dictionary`, and than
/// a copied stream with the block left in place. The time includes both copies.
struct Lz4Dict {
    working: Lz4Stream,
    /// Holds pointers into `plain`.
    loaded: Lz4Stream,
    /// The dictionary and the block to compress.
    plain: Prefix,
    /// The dictionary and the decompressed block. Not `plain`, where a block that was just
    /// compressed would hide a decompressor that writes nothing.
    decoded: Prefix,
}

impl Lz4Dict {
    /// LZ4 has no trainer of its own: this takes the content of a dictionary from zstd's builder.
    ///
    /// It keeps 65,536 bytes, one more than simdlz's limit. No match reaches the first one, but
    /// LZ4 has a faster loop for a full 64 KiB. `LZ4_loadDictSlow` is slower only here, where it is
    /// not timed; its fuller table makes compression faster and the blocks smaller.
    fn new(training: &[u8], block: usize) -> Self {
        const DICT_SIZE: usize = 1 << 16;
        let trained = train_zstd(training, DICT_SIZE + 1024);
        // SAFETY: the pointer and length are those of `trained`.
        let header = unsafe {
            zstd_sys::ZDICT_getDictHeaderSize(trained.as_ptr().cast(), trained.len() as _)
        };
        let content = &trained[header..];
        let dict = &content[content.len().saturating_sub(DICT_SIZE)..];
        let plain = Prefix::new(dict, block);
        let loaded = Lz4Stream::new();
        // SAFETY: `plain` lives as long as `loaded`, its heap buffer never moves, and the
        // dictionary in it is never written again.
        unsafe { LZ4_loadDictSlow(loaded.0, plain.dict().as_ptr().cast(), c_len(dict.len())) };
        Lz4Dict {
            working: Lz4Stream::new(),
            loaded,
            plain,
            decoded: Prefix::new(dict, output_len(block)),
        }
    }
}

impl Codec for Lz4Dict {
    fn compress(&mut self, src: &[u8], dst: &mut [u8]) -> usize {
        let input = &mut self.plain.buf[self.plain.room_at..][..src.len()];
        input.copy_from_slice(src);
        // SAFETY: both streams are live, distinct and of the size that LZ4 reports. The dictionary
        // behind `loaded` is owned by `self`, and both buffers are passed with their lengths.
        let n = unsafe {
            std::ptr::copy_nonoverlapping(
                self.loaded.0.cast::<u8>(),
                self.working.0.cast::<u8>(),
                LZ4_sizeofState() as usize,
            );
            LZ4_compress_fast_continue(
                self.working.0,
                input.as_ptr().cast(),
                dst.as_mut_ptr().cast(),
                c_len(input.len()),
                c_len(dst.len()),
                1,
            )
        };
        assert!(n > 0, "LZ4 compression failed");
        n as usize
    }
    fn decompress<'a>(&'a mut self, block: &[u8], raw_len: usize, _: &'a mut [u8]) -> &'a [u8] {
        let Prefix {
            buf,
            dict_at,
            room_at,
        } = &mut self.decoded;
        let (dict_len, room) = (*room_at - *dict_at, buf.len() - *room_at);
        assert!(raw_len <= room);
        // SAFETY: LZ4 reads `block` within its length and the dictionary in `buf`, and writes at
        // most `room` bytes directly behind the dictionary, up to the end of `buf`.
        let n = unsafe {
            let dict = buf.as_mut_ptr().add(*dict_at);
            LZ4_decompress_safe_usingDict(
                block.as_ptr().cast(),
                dict.add(dict_len).cast(),
                c_len(block.len()),
                c_len(room),
                dict.cast(),
                c_len(dict_len),
            )
        };
        let n = usize::try_from(n).expect("LZ4 decompression failed");
        &buf[*room_at..][..n]
    }
}

// ------------------------------------------------------------------ zstd

fn train_zstd(training: &[u8], size: usize) -> Vec<u8> {
    let samples: Vec<&[u8]> = training.chunks(SAMPLE).collect();
    zstd::dict::from_samples(&samples, size).expect("zstd training")
}

/// A zstd level 1 compressor that writes one frame per block. The frames omit the content size and
/// the dictionary ID, which the blocks of the other codecs do not store either.
fn zstd_compressor(dict: &[u8]) -> zstd::bulk::Compressor<'static> {
    let mut c = zstd::bulk::Compressor::with_dictionary(1, dict).expect("zstd dictionary");
    for p in [
        CParameter::ContentSizeFlag(false),
        CParameter::DictIdFlag(false),
    ] {
        c.set_parameter(p).expect("zstd parameter");
    }
    c
}

/// zstd without a dictionary.
struct Zstd {
    c: zstd::bulk::Compressor<'static>,
    d: zstd::bulk::Decompressor<'static>,
}

impl Zstd {
    fn new() -> Self {
        Zstd {
            c: zstd_compressor(&[]),
            d: zstd::bulk::Decompressor::new().expect("zstd"),
        }
    }
}

impl Codec for Zstd {
    fn compress(&mut self, src: &[u8], dst: &mut [u8]) -> usize {
        self.c.compress_to_buffer(src, dst).expect("zstd")
    }
    fn decompress<'a>(&'a mut self, block: &[u8], _: usize, out: &'a mut [u8]) -> &'a [u8] {
        // Like LZ4, zstd is told the size of the whole buffer.
        let n = self.d.decompress_to_buffer(block, out).expect("zstd");
        &out[..n]
    }
}

extern "C" {
    // Part of zstd's static interface, which `zstd_sys` declares only with a feature.
    fn ZSTD_createDDict_byReference(dict: *const c_void, len: usize) -> *mut zstd_sys::ZSTD_DDict;
}

/// zstd with a dictionary.
///
/// The decompressor refers to the dictionary in `decoded` and writes directly behind it. zstd then
/// treats both as one piece of memory, which is faster than a separate output buffer.
struct ZstdDict {
    c: zstd::bulk::Compressor<'static>,
    d: *mut zstd_sys::ZSTD_DCtx,
    /// Holds pointers into `decoded`.
    prepared: *mut zstd_sys::ZSTD_DDict,
    /// The dictionary and the decompressed block.
    decoded: Prefix,
}

impl ZstdDict {
    fn new(training: &[u8], block: usize) -> Self {
        let dict = train_zstd(training, MAX_DICT_SIZE);
        let decoded = Prefix::new(&dict, output_len(block));
        // SAFETY: the dictionary in `decoded` is passed with its length. It lives as long as
        // `prepared`, its heap buffer never moves, and it is never written again.
        let (d, prepared) = unsafe {
            (
                zstd_sys::ZSTD_createDCtx(),
                ZSTD_createDDict_byReference(decoded.dict().as_ptr().cast(), dict.len()),
            )
        };
        assert!(!d.is_null() && !prepared.is_null(), "zstd context");
        ZstdDict {
            c: zstd_compressor(&dict),
            d,
            prepared,
            decoded,
        }
    }
}

impl Codec for ZstdDict {
    fn compress(&mut self, src: &[u8], dst: &mut [u8]) -> usize {
        self.c.compress_to_buffer(src, dst).expect("zstd")
    }
    fn decompress<'a>(&'a mut self, block: &[u8], raw_len: usize, _: &'a mut [u8]) -> &'a [u8] {
        let Prefix { buf, room_at, .. } = &mut self.decoded;
        let room = buf.len() - *room_at;
        assert!(raw_len <= room);
        // SAFETY: both objects are live. zstd reads `block` within its length and the dictionary
        // in `buf`, and writes at most `room` bytes behind the dictionary, up to the end of `buf`.
        let n = unsafe {
            zstd_sys::ZSTD_decompress_usingDDict(
                self.d,
                buf.as_mut_ptr().add(*room_at).cast(),
                room as _,
                block.as_ptr().cast(),
                block.len() as _,
                self.prepared,
            )
        };
        // SAFETY: a pure function of its argument.
        assert!(
            unsafe { zstd_sys::ZSTD_isError(n) } == 0,
            "zstd decompression failed"
        );
        &buf[*room_at..][..n as usize]
    }
}

impl Drop for ZstdDict {
    fn drop(&mut self) {
        // SAFETY: created in `new` and freed only here.
        unsafe {
            zstd_sys::ZSTD_freeDCtx(self.d);
            zstd_sys::ZSTD_freeDDict(self.prepared);
        }
    }
}

// ------------------------------------------------------------------ ZXC

/// The content of a dictionary from ZXC's trainer. Its shared Huffman table is used only by
/// levels 6 and 7.
fn train_zxc(training: &[u8]) -> Vec<u8> {
    let samples: Vec<*const c_void> = training.chunks(SAMPLE).map(|s| s.as_ptr().cast()).collect();
    let sizes: Vec<usize> = training.chunks(SAMPLE).map(<[u8]>::len).collect();
    let mut dict = vec![0u8; zxc::ZXC_DICT_SIZE_MAX];
    // SAFETY: `samples` and `sizes` describe the same chunks of `training`, and `dict` is
    // writable for its length.
    let n = unsafe {
        zxc::zxc_dict_train_content(
            samples.as_ptr(),
            sizes.as_ptr(),
            samples.len(),
            dict.as_mut_ptr().cast(),
            dict.len(),
        )
    };
    assert!(n > 0, "ZXC training failed: {n}");
    dict.truncate(n as usize);
    dict
}

/// ZXC level 3 through its block interface, without checksums.
struct Zxc {
    c: *mut zxc::zxc_cctx,
    d: *mut zxc::zxc_dctx,
    /// Both contexts hold pointers into it. Empty: no dictionary.
    _dict: Vec<u8>,
}

impl Zxc {
    fn new(block: usize, dict: Vec<u8>) -> Self {
        // ZXC's block sizes are powers of two from 4 KiB.
        let block_size = block.next_power_of_two().max(4096) as i64;
        // SAFETY: the contexts are checked before use. `dict` moves into the returned value
        // without moving its heap buffer, so it outlives them.
        unsafe {
            let c = zxc::zxc_create_cctx();
            let d = zxc::zxc_create_dctx();
            assert!(!c.is_null() && !d.is_null(), "ZXC context");
            for (param, value) in [
                (zxc::ZXC_C_LEVEL, i64::from(zxc::ZXC_LEVEL_DEFAULT)),
                (zxc::ZXC_C_BLOCK_SIZE, block_size),
            ] {
                assert_eq!(zxc::zxc_cctx_set_param(c, param, value), zxc::ZXC_OK);
            }
            if !dict.is_empty() {
                let (p, n) = (dict.as_ptr().cast(), dict.len());
                assert_eq!(
                    zxc::zxc_cctx_set_dict(c, p, n, std::ptr::null()),
                    zxc::ZXC_OK
                );
                assert_eq!(
                    zxc::zxc_dctx_set_dict(d, p, n, std::ptr::null()),
                    zxc::ZXC_OK
                );
            }
            Zxc { c, d, _dict: dict }
        }
    }
}

impl Codec for Zxc {
    fn compress(&mut self, src: &[u8], dst: &mut [u8]) -> usize {
        // SAFETY: a live context, and both buffers passed with their lengths.
        let n = unsafe {
            zxc::zxc_compress_block(
                self.c,
                src.as_ptr().cast(),
                src.len(),
                dst.as_mut_ptr().cast(),
                dst.len(),
            )
        };
        assert!(n > 0, "ZXC compression failed: {n}");
        n as usize
    }
    fn decompress<'a>(&'a mut self, block: &[u8], raw_len: usize, out: &'a mut [u8]) -> &'a [u8] {
        // SAFETY: a pure function of its argument.
        let capacity = unsafe { zxc::zxc_decompress_block_bound(raw_len) }.min(out.len());
        // SAFETY: a live context; `capacity` is at most `out.len()`.
        let n = unsafe {
            zxc::zxc_decompress_block(
                self.d,
                block.as_ptr().cast(),
                block.len(),
                out.as_mut_ptr().cast(),
                capacity,
            )
        };
        &out[..usize::try_from(n).expect("ZXC decompression failed")]
    }
}

impl Drop for Zxc {
    fn drop(&mut self) {
        // SAFETY: created in `new` and freed only here.
        unsafe {
            zxc::zxc_free_cctx(self.c);
            zxc::zxc_free_dctx(self.d);
        }
    }
}
