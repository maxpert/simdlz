//! simdlz: an LZ77-family block compressor for blocks of 1 to 65,536 bytes, with an optional
//! shared dictionary of up to 65,535 bytes, SIMD kernels chosen at run time (scalar, NEON,
//! SSE4.2, AVX2) and identical bytes on every level.
//!
//! SKELETON (slice S1, red commit): every body is `unimplemented!()`. The signatures are those
//! of DESIGN.md §2 and §7; the bodies are the implementer's.
#![deny(missing_docs)]
#![deny(unreachable_pub)]
// Skeleton only: the parameters are unused until the bodies exist.
#![allow(unused_variables)]

use core::fmt;

// ------------------------------------------------------------------ limits

/// Largest block: `raw_len` is in `1..=MAX_BLOCK_SIZE`.
pub const MAX_BLOCK_SIZE: usize = 65_536;

/// Largest dictionary, in bytes.
pub const MAX_DICT_SIZE: usize = 65_535;

/// Size of a destination that [`Compressor::compress_block_into`] can always fill directly
/// (stored bytes are at most `raw_len + 8`; the rest is encoder working room).
pub const fn max_compressed_len(raw_len: usize) -> usize {
    unimplemented!()
}

// ------------------------------------------------------------------ errors

/// Every error a public call can return. No public call panics.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    /// Compress: `src` is empty. Decompress: `raw_len` is 0.
    EmptyInput,
    /// `raw_len > MAX_BLOCK_SIZE`, or a block longer than the format allows.
    InputTooLarge,
    /// A dictionary longer than [`MAX_DICT_SIZE`].
    DictTooLarge,
    /// Compress: `dst` cannot hold the block.
    OutputTooSmall,
    /// Bad training parameters or frame options.
    InvalidParams,
    /// The instruction set is not available on this CPU.
    IsaUnavailable(Isa),
    /// Header check, reserved bytes, or lengths that do not add up.
    BadHeader,
    /// A reserved block type or encoding.
    UnsupportedBlockType(u8),
    /// Any other malformed section.
    Corrupt,
    /// A match before the start of the dictionary.
    BadOffset,
    /// The block does not decode to exactly `raw_len` bytes.
    LengthMismatch,
    /// Frame: the magic bytes are wrong.
    #[cfg(feature = "frame")]
    BadMagic,
    /// Frame: an unknown frame version.
    #[cfg(feature = "frame")]
    UnsupportedVersion(u8),
    /// Frame: the frame names a dictionary and none was given.
    #[cfg(feature = "frame")]
    DictRequired,
    /// Frame: the given dictionary is not the one the frame names.
    #[cfg(feature = "frame")]
    DictMismatch,
    /// Frame: the content checksum does not match.
    #[cfg(feature = "frame")]
    ChecksumMismatch,
    /// Frame: the content is larger than the caller's limit or than the input can hold.
    #[cfg(feature = "frame")]
    LimitExceeded,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        unimplemented!()
    }
}

impl std::error::Error for Error {}

// ------------------------------------------------------------------ instruction sets

/// An instruction-set level. Every level produces the same bytes.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Isa {
    /// Portable code; defines the bytes.
    Scalar,
    /// AArch64 Advanced SIMD.
    Neon,
    /// x86-64-v2 (SSE4.2, POPCNT).
    Sse42,
    /// x86-64-v3 (AVX2, BMI1, BMI2, LZCNT).
    Avx2,
}

impl Isa {
    /// The best level available on this CPU.
    pub fn detect() -> Isa {
        unimplemented!()
    }
    /// Whether this CPU can run the level.
    pub fn is_available(self) -> bool {
        unimplemented!()
    }
    /// `"scalar"`, `"neon"`, `"sse4.2"` or `"avx2"`.
    pub fn name(self) -> &'static str {
        unimplemented!()
    }
}

/// Encoder configuration. One measured configuration in 0.1.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Level {
    /// The measured default configuration.
    #[default]
    Default,
}

// ------------------------------------------------------------------ dictionaries

/// Trains a dictionary of at most `max_size` bytes from `samples`.
pub fn train_dictionary(samples: &[&[u8]], max_size: usize) -> Result<Vec<u8>, Error> {
    unimplemented!()
}

/// Trains a dictionary with explicit parameters.
pub fn train_dictionary_with(samples: &[&[u8]], params: &TrainParams) -> Result<Vec<u8>, Error> {
    unimplemented!()
}

/// Trains a dictionary and builds its encoder index by replaying `samples` (DESIGN.md §7,
/// option A, replay path).
pub fn train_encoder_dictionary(
    samples: &[&[u8]],
    max_size: usize,
    level: Level,
) -> Result<EncoderDict, Error> {
    unimplemented!()
}

/// Dictionary-training parameters. Every setter validates.
pub struct TrainParams {
    _private: (),
}

impl TrainParams {
    /// Parameters for a dictionary of at most `max_size` bytes, with the defaults.
    pub fn new(max_size: usize) -> Result<TrainParams, Error> {
        unimplemented!()
    }
    /// Segment size in bytes (default 1024).
    pub fn segment(self, bytes: usize) -> Result<TrainParams, Error> {
        unimplemented!()
    }
    /// k-mer length (default 7).
    pub fn kmer(self, d: usize) -> Result<TrainParams, Error> {
        unimplemented!()
    }
    /// Counting step (default 2).
    pub fn step(self, c: usize) -> Result<TrainParams, Error> {
        unimplemented!()
    }
}

/// Decode-side dictionary: validated dictionary bytes.
pub struct Dict {
    _private: (),
}

impl Dict {
    /// Copies and validates `bytes`.
    pub fn new(bytes: &[u8]) -> Result<Dict, Error> {
        unimplemented!()
    }
    /// The dictionary bytes.
    pub fn as_bytes(&self) -> &[u8] {
        unimplemented!()
    }
    /// Heap bytes held.
    pub fn memory_bytes(&self) -> usize {
        unimplemented!()
    }
}

/// Encode-side dictionary: dictionary bytes and the match index. Read-only, shareable.
pub struct EncoderDict {
    _private: (),
}

impl EncoderDict {
    /// Builds the index from the dictionary bytes alone (freq3, DESIGN.md §7).
    pub fn new(bytes: &[u8], level: Level) -> Result<EncoderDict, Error> {
        unimplemented!()
    }
    /// The dictionary a decoder needs.
    pub fn as_bytes(&self) -> &[u8] {
        unimplemented!()
    }
    /// The level the index was built for.
    pub fn level(&self) -> Level {
        unimplemented!()
    }
    /// Heap bytes held.
    pub fn memory_bytes(&self) -> usize {
        unimplemented!()
    }
    /// The versioned, checksummed encoder-dictionary blob (dictionary bytes and index).
    pub fn to_bytes(&self) -> Vec<u8> {
        unimplemented!()
    }
    /// Loads a blob written by [`EncoderDict::to_bytes`]; any damage is an error.
    pub fn from_bytes(blob: &[u8]) -> Result<EncoderDict, Error> {
        unimplemented!()
    }
}

// ------------------------------------------------------------------ contexts

/// Compression context: one per thread, reusable.
pub struct Compressor {
    _private: (),
}

impl Compressor {
    /// A context on [`Isa::detect`].
    #[allow(clippy::new_without_default)]
    pub fn new() -> Compressor {
        unimplemented!()
    }
    /// A context on `isa`.
    pub fn with_isa(isa: Isa) -> Result<Compressor, Error> {
        unimplemented!()
    }
    /// Preallocates scratch for blocks of up to `max_raw_len` bytes.
    pub fn reserve(&mut self, max_raw_len: usize) -> Result<(), Error> {
        unimplemented!()
    }
    /// Writes one block to `dst[..n]` and returns `n`. Bytes of `dst` past `n` are unspecified.
    pub fn compress_block_into(
        &mut self,
        src: &[u8],
        dict: Option<&EncoderDict>,
        dst: &mut [u8],
    ) -> Result<usize, Error> {
        unimplemented!()
    }
    /// Appends one block to `out` (never clears it) and returns its length.
    pub fn compress_block_append(
        &mut self,
        src: &[u8],
        dict: Option<&EncoderDict>,
        out: &mut Vec<u8>,
    ) -> Result<usize, Error> {
        unimplemented!()
    }
    /// The context's instruction set.
    pub fn isa(&self) -> Isa {
        unimplemented!()
    }
    /// Heap bytes held.
    pub fn memory_bytes(&self) -> usize {
        unimplemented!()
    }
}

/// Decompression context for blocks without a dictionary.
pub struct Decompressor {
    _private: (),
}

impl Decompressor {
    /// A context on [`Isa::detect`].
    #[allow(clippy::new_without_default)]
    pub fn new() -> Decompressor {
        unimplemented!()
    }
    /// A context on `isa`.
    pub fn with_isa(isa: Isa) -> Result<Decompressor, Error> {
        unimplemented!()
    }
    /// Preallocates scratch for blocks of up to `max_raw_len` bytes.
    pub fn reserve(&mut self, max_raw_len: usize) -> Result<(), Error> {
        unimplemented!()
    }
    /// Decodes exactly `dst.len()` bytes into `dst`, or fails. Never writes outside `dst`.
    pub fn decompress_block_into(&mut self, src: &[u8], dst: &mut [u8]) -> Result<(), Error> {
        unimplemented!()
    }
    /// Appends exactly `raw_len` decoded bytes to `out`.
    pub fn decompress_block_append(
        &mut self,
        src: &[u8],
        raw_len: usize,
        out: &mut Vec<u8>,
    ) -> Result<(), Error> {
        unimplemented!()
    }
    /// Binds this context to a dictionary.
    pub fn with_dict(self, dict: &Dict) -> DictDecompressor {
        unimplemented!()
    }
    /// The context's instruction set.
    pub fn isa(&self) -> Isa {
        unimplemented!()
    }
    /// Heap bytes held.
    pub fn memory_bytes(&self) -> usize {
        unimplemented!()
    }
}

/// Decompression context bound to one dictionary; owns `[dictionary | block | working room]`.
pub struct DictDecompressor {
    _private: (),
}

impl DictDecompressor {
    /// A context on [`Isa::detect`] bound to `dict` (one copy of the dictionary).
    pub fn new(dict: &Dict) -> DictDecompressor {
        unimplemented!()
    }
    /// A context on `isa` bound to `dict`.
    pub fn with_isa(dict: &Dict, isa: Isa) -> Result<DictDecompressor, Error> {
        unimplemented!()
    }
    /// Preallocates the buffer for blocks of up to `max_raw_len` bytes (DESIGN.md §6, "seen or
    /// reserved").
    pub fn reserve(&mut self, max_raw_len: usize) -> Result<(), Error> {
        unimplemented!()
    }
    /// Switches to another dictionary: one copy of it.
    pub fn rebind(&mut self, dict: &Dict) {
        unimplemented!()
    }
    /// Decodes exactly `dst.len()` bytes into `dst`, or fails. Never writes outside `dst`.
    pub fn decompress_block_into(&mut self, src: &[u8], dst: &mut [u8]) -> Result<(), Error> {
        unimplemented!()
    }
    /// Decodes into the context's own buffer and lends exactly `raw_len` bytes until the next call.
    pub fn decompress_block_ref(&mut self, src: &[u8], raw_len: usize) -> Result<&[u8], Error> {
        unimplemented!()
    }
    /// The context's instruction set.
    pub fn isa(&self) -> Isa {
        unimplemented!()
    }
    /// Heap bytes held.
    pub fn memory_bytes(&self) -> usize {
        unimplemented!()
    }
}

// ------------------------------------------------------------------ one-call convenience

/// One-call compression and decompression without a dictionary.
pub mod block {
    use crate::Error;

    /// Compresses one block.
    pub fn compress(src: &[u8]) -> Result<Vec<u8>, Error> {
        unimplemented!()
    }
    /// Compresses one block into `dst` and returns its length.
    pub fn compress_into(src: &[u8], dst: &mut [u8]) -> Result<usize, Error> {
        unimplemented!()
    }
    /// Decompresses one block of exactly `raw_len` bytes.
    pub fn decompress(src: &[u8], raw_len: usize) -> Result<Vec<u8>, Error> {
        unimplemented!()
    }
    /// Decompresses one block of exactly `dst.len()` bytes into `dst`.
    pub fn decompress_into(src: &[u8], dst: &mut [u8]) -> Result<(), Error> {
        unimplemented!()
    }
}

// ------------------------------------------------------------------ frame

/// Frame v1 (FORMAT.md §2): magic, version, content size, optional dictionary id and checksum.
#[cfg(feature = "frame")]
pub mod frame {
    use crate::{Dict, EncoderDict, Error};

    /// Frame options (builder).
    pub struct FrameOptions {
        _private: (),
    }

    impl FrameOptions {
        /// The default options.
        pub fn new() -> FrameOptions {
            unimplemented!()
        }
        /// Whether the frame carries a content checksum.
        pub fn checksum(self, on: bool) -> FrameOptions {
            unimplemented!()
        }
        /// Block size: a power of two in 256..=65,536.
        pub fn block_size(self, bytes: usize) -> Result<FrameOptions, Error> {
            unimplemented!()
        }
    }

    impl Default for FrameOptions {
        fn default() -> FrameOptions {
            FrameOptions::new()
        }
    }

    /// Compresses `src` into one frame.
    pub fn compress(
        src: &[u8],
        dict: Option<&EncoderDict>,
        opts: &FrameOptions,
    ) -> Result<Vec<u8>, Error> {
        unimplemented!()
    }

    /// Decompresses one frame of at most `max_size` content bytes.
    pub fn decompress(src: &[u8], dict: Option<&Dict>, max_size: usize) -> Result<Vec<u8>, Error> {
        unimplemented!()
    }
}

// ------------------------------------------------------------------ internal-test

/// Per-kernel-set entry points for `simdlz-bench` and the differential tests. No semver
/// promise; not for users.
#[cfg(feature = "internal-test")]
#[doc(hidden)]
pub mod __internal {
    use crate::{Compressor, Decompressor, Dict, DictDecompressor, EncoderDict, Error, Isa, Level};

    /// A kernel set: one ISA's primitives, or the scalar primitives driven through the AVX2
    /// level's control flow (`scalar_w32`).
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum KernelSet {
        /// The tables of one ISA.
        Isa(Isa),
        /// Scalar primitives, AVX2 control flow (32-byte compare width).
        ScalarW32,
    }

    /// Every kernel set this CPU can run, scalar first.
    pub fn kernel_sets() -> Vec<KernelSet> {
        unimplemented!()
    }
    /// A compressor on `k`.
    pub fn compressor(k: KernelSet) -> Result<Compressor, Error> {
        unimplemented!()
    }
    /// A decompressor on `k`.
    pub fn decompressor(k: KernelSet) -> Result<Decompressor, Error> {
        unimplemented!()
    }
    /// A dictionary decompressor on `k`.
    pub fn dict_decompressor(dict: &Dict, k: KernelSet) -> Result<DictDecompressor, Error> {
        unimplemented!()
    }
    /// [`EncoderDict::new`] with the index built on `k`.
    pub fn encoder_dict(bytes: &[u8], level: Level, k: KernelSet) -> Result<EncoderDict, Error> {
        unimplemented!()
    }
    /// [`crate::train_encoder_dictionary`] with the replay index built on `k`.
    pub fn train_encoder_dictionary(
        samples: &[&[u8]],
        max_size: usize,
        level: Level,
        k: KernelSet,
    ) -> Result<EncoderDict, Error> {
        unimplemented!()
    }
    /// Primitive self-test of `k` against scalar; the number of cases checked.
    pub fn selftest(k: KernelSet) -> Result<u64, String> {
        unimplemented!()
    }
}
