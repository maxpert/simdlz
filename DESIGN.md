# simdlz: design

This document describes what the `simdlz` crate promises, how it is built and why. [`FORMAT.md`](FORMAT.md) defines
the bytes. Figures cite measurements against the original C ZXC implementation, LZ4 or an earlier version of this
code on the machines named in the README; anything not measured is labelled **model**.

The parse loop and copy-out are selected per architecture at compile time (different loop variants on aarch64 and
x86_64), with identical bytes. The crate keeps only the selected defaults, with no variant plumbing.

## 1. Scope

| In | Out (§11) |
|---|---|
| LZ77-family block compressor for blocks of 1 to 65,536 bytes, with an optional shared dictionary of up to 65,535 bytes | Any caller's storage concepts: pages, codec ids, dictionary ids or bindings, compress-or-not policy, verify-after-encode, checksums in the block API |
| Scalar, NEON, SSE4.2 and AVX2 code paths, chosen at run time, identical bytes | Other codecs (LZ4, zstd, ZXC) in the library |
| Dictionary training | Streaming, threads, I/O, `no_std` (0.1) |
| A block format with its own versioned spec (`FORMAT.md`), and an optional frame (feature `frame`) | Environment variables, global state |

## 2. Public API

Everything public is in this section. `#[non_exhaustive]` enums; no public fields; no `pub` module besides
`block` and `frame`.

```rust
// ---- limits
pub const MAX_BLOCK_SIZE: usize = 65_536;
pub const MAX_DICT_SIZE: usize = 65_535;
/// The longest block for raw_len input bytes: raw_len + 8. Encoder working room is internal.
pub const fn max_compressed_len(raw_len: usize) -> usize;
/// The dst capacity at which compress_block_into encodes straight into dst (no internal copy):
/// >= max_compressed_len(src_len); today src_len + 136. Monotonic, saturating.
pub const fn compressed_buffer_len(src_len: usize) -> usize;
/// The dst capacity at which the slice decode entries decode straight into dst at full speed: raw_len plus the
/// decoder's working room; today raw_len + 192. Monotonic, saturating.
pub const fn decompressed_buffer_len(raw_len: usize) -> usize;

// ---- errors
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    EmptyInput,                 // compress: src is empty; decompress: raw_len is 0
    InputTooLarge,              // raw_len > MAX_BLOCK_SIZE, or a block longer than the format allows
    DictTooLarge,               // > MAX_DICT_SIZE
    OutputTooSmall,             // compress: dst cannot hold the block; decompress into a slice: dst.len() < raw_len
    InvalidParams,              // TrainParams, frame options
    IsaUnavailable(Isa),        // with_isa on a CPU without it
    BadHeader,                  // header check, reserved bytes, lengths that do not add up
    Unsupported,                // reserved block type, literal encoding or offset width
    Corrupt,                    // any other malformed section
    BadOffset,                  // a match before the start of the dictionary
    LengthMismatch,             // the block does not decode to exactly raw_len bytes
    UnsupportedVersion(u8),     // frame or encoder-dictionary blob version
    // feature "frame": BadMagic, DictRequired, DictMismatch, ChecksumMismatch, LimitExceeded
}
impl core::fmt::Display for Error { .. }
impl std::error::Error for Error {}

// ---- instruction sets
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Isa { Scalar, Neon, Sse42, Avx2 }
impl Isa {
    pub fn detect() -> Isa;                 // best available on this CPU
    pub fn is_available(self) -> bool;
    pub fn name(self) -> &'static str;      // "scalar", "neon", "sse4.2", "avx2"
}

#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Level { #[default] Default }      // one measured configuration in 0.1 (§12, D2); a Compressor setting

// ---- dictionaries
pub fn train_dictionary(samples: &[&[u8]], max_size: usize) -> Result<Vec<u8>, Error>;
pub fn train_dictionary_with(samples: &[&[u8]], params: &TrainParams) -> Result<Vec<u8>, Error>;
pub struct TrainParams { .. }               // builder; every setter validates; no public fields
impl TrainParams {
    pub fn new(max_size: usize) -> Result<TrainParams, Error>;
    pub fn segment(self, bytes: usize) -> Result<TrainParams, Error>;    // default 1024
    pub fn kmer(self, d: usize) -> Result<TrainParams, Error>;           // default 7
    pub fn step(self, c: usize) -> Result<TrainParams, Error>;           // default 2
}

pub fn train_encoder_dictionary(samples: &[&[u8]], max_size: usize) -> Result<EncoderDict, Error>;   // replay index (§7)
pub fn train_encoder_dictionary_with(samples: &[&[u8]], params: &TrainParams) -> Result<EncoderDict, Error>;

pub struct Dict { .. }                      // decode side: validated dictionary bytes. Send + Sync + Clone; opaque Debug
impl Dict {
    pub fn new(bytes: &[u8]) -> Result<Dict, Error>;      // copies; Err(DictTooLarge)
    pub fn from_encoder_blob(blob: &[u8]) -> Result<Dict, Error>;   // the dictionary of a blob of any version
    pub fn as_bytes(&self) -> &[u8];
    pub fn memory_bytes(&self) -> usize;
}

pub struct EncoderDict { .. }               // encode side: dictionary bytes + match index. Send + Sync, read-only
impl EncoderDict {
    pub fn new(bytes: &[u8]) -> Result<EncoderDict, Error>;   // index from the bytes alone (§7)
    pub fn as_bytes(&self) -> &[u8];        // the dictionary a decoder needs
    pub fn to_bytes(&self) -> Vec<u8>;      // encoder-dictionary blob (FORMAT §4): an encoder cache
    pub fn from_bytes(blob: &[u8]) -> Result<EncoderDict, Error>;
    pub fn memory_bytes(&self) -> usize;
}

// ---- contexts (one per thread; reusable; not Sync)
pub struct Compressor { .. }
impl Compressor {
    pub fn new() -> Compressor;                               // Isa::detect()
    pub fn with_isa(isa: Isa) -> Result<Compressor, Error>;
    pub fn with_level(self, level: Level) -> Compressor;     // builder
    pub fn reserve(&mut self, max_raw_len: usize) -> Result<(), Error>;   // preallocate scratch
    /// Writes one block to dst[..n] and returns n. Bytes of dst past n are unspecified. Any dst that holds the
    /// block works; dst.len() >= compressed_buffer_len(src.len()) encodes in dst directly (one copy fewer).
    pub fn compress_block_into(&mut self, src: &[u8], dict: Option<&EncoderDict>, dst: &mut [u8]) -> Result<usize, Error>;
    /// Appends one block to `out` (never clears it) and returns its length.
    pub fn compress_block_append(&mut self, src: &[u8], dict: Option<&EncoderDict>, out: &mut Vec<u8>) -> Result<usize, Error>;
    pub fn isa(&self) -> Isa;
    pub fn memory_bytes(&self) -> usize;
}

pub struct Decompressor { .. }              // blocks without a dictionary
impl Decompressor {
    pub fn new() -> Decompressor;
    pub fn with_isa(isa: Isa) -> Result<Decompressor, Error>;
    pub fn reserve(&mut self, max_raw_len: usize) -> Result<(), Error>;
    /// Decodes a block of exactly raw_len bytes into dst[..raw_len] and returns raw_len. Any dst.len() >= raw_len
    /// (else OutputTooSmall). dst.len() >= decompressed_buffer_len(raw_len): decodes straight into dst, using
    /// dst[raw_len..] as working room (the fast path); a shorter dst takes the exact
    /// path, which touches only dst[..raw_len]. dst past raw_len, and all of
    /// dst on error, are unspecified; never writes outside dst.
    pub fn decompress_block_into(&mut self, src: &[u8], raw_len: usize, dst: &mut [u8]) -> Result<usize, Error>;
    /// Appends exactly raw_len decoded bytes to `out`. The crate reserves its own working room in
    /// `out`'s spare capacity; `out.len()` grows by raw_len and nothing else is visible.
    pub fn decompress_block_append(&mut self, src: &[u8], raw_len: usize, out: &mut Vec<u8>) -> Result<(), Error>;
    pub fn with_dict(self, dict: &Dict) -> DictDecompressor;
    pub fn isa(&self) -> Isa;
    pub fn memory_bytes(&self) -> usize;
}

pub struct DictDecompressor { .. }          // bound to one dictionary; owns [dictionary | block | working room]
impl DictDecompressor {
    pub fn new(dict: &Dict) -> DictDecompressor;
    pub fn with_isa(dict: &Dict, isa: Isa) -> Result<DictDecompressor, Error>;
    pub fn rebind(&mut self, dict: &Dict);                    // explicit dictionary switch: one copy of dict, no allocation
    /// As Decompressor::decompress_block_into (same arguments and dst contract). With a dictionary the block is
    /// decoded in the context's own buffer and copied to dst[..raw_len] whatever dst.len() is.
    pub fn decompress_block_into(&mut self, src: &[u8], raw_len: usize, dst: &mut [u8]) -> Result<usize, Error>;
    /// Zero-copy: decodes into the context's own buffer and lends exactly raw_len bytes until the next call.
    pub fn decompress_block_ref(&mut self, src: &[u8], raw_len: usize) -> Result<&[u8], Error>;
    pub fn isa(&self) -> Isa;
    pub fn memory_bytes(&self) -> usize;
}

// ---- one-call convenience, no dictionary (lz4_flex / snap style)
pub mod block {
    pub fn compress(src: &[u8]) -> Result<Vec<u8>, Error>;
    pub fn compress_into(src: &[u8], dst: &mut [u8]) -> Result<usize, Error>;
    pub fn decompress(src: &[u8], raw_len: usize) -> Result<Vec<u8>, Error>;
    pub fn decompress_into(src: &[u8], raw_len: usize, dst: &mut [u8]) -> Result<usize, Error>;   // as Decompressor
}

// ---- feature "frame" (FORMAT.md §2)
pub mod frame {
    pub struct FrameOptions { .. }          // builder: checksum(bool), block_size(usize) -> Result
    pub fn compress(src: &[u8], dict: Option<&EncoderDict>, opts: &FrameOptions) -> Result<Vec<u8>, Error>;
    pub fn decompress(src: &[u8], dict: Option<&Dict>, max_size: usize) -> Result<Vec<u8>, Error>;
    // FrameEncoder / FrameDecoder (streaming): later, needs frame v2 (unknown content size)
}
```

Not public: the block header helpers, the hash, the index table, per-ISA entry points, the kernel table, the
self-test, the scalar-with-AVX2-control-flow test path (`scalar_w32`), any padding constant.

## 3. Guarantees

| # | Guarantee | How it is held |
|---|---|---|
| G1 | **No panic from any public call**, for any arguments and any input bytes | Every size and parameter is checked and returned as `Err` (empty input, oversize input or dictionary, small `dst`, bad `TrainParams`, unavailable ISA). Internal arithmetic on untrusted lengths is checked or widened. Debug-build (overflow checks) runs of the hostile and golden test sets |
| G2 | **No environment, no global state** | No `std::env`, no statics that change, no process-wide counters, no thread-locals. The ISA is fixed when a context is built (`new` = `Isa::detect()`, `with_isa` = the caller's choice) and never changes |
| G3 | **Exact-length decode** | Every decode entry yields exactly the requested bytes or an error. `&mut [u8]` entries never write outside `dst`; `append` writes past `out.len()` only inside capacity the crate itself reserved; `ref` lends exactly `raw_len` bytes. Caller padding is never required: a decode `dst` of exactly `raw_len` bytes always works, and `decompressed_buffer_len(raw_len)` bytes (an optional size) only select the faster path |
| G4 | **Determinism** | For one crate version, the block is a pure function of (input, dictionary bytes or encoder-dictionary blob, level): the same on every ISA, platform, thread and context history. The scalar path defines the bytes; SIMD paths are differential-tested against it |
| G5 | **Decoder compatibility** | Every release decodes every block v1 and frame v1 ever written by a release (§10) |
| G6 | **Memory is reported and bounded** | Each object has `memory_bytes()`; scratch is grow-only up to a bound fixed by `MAX_BLOCK_SIZE` (§6). After `reserve(n)`, calls with `raw_len ≤ n` do not allocate (`append` excepted: it may grow the caller's `Vec`) |
| G7 | **A decoder is not an integrity check** | A damaged block may decode without error to wrong bytes (FORMAT §1.2). Callers needing integrity use the frame checksum or their own |
| G8 | **`unsafe` is confined** | To the SIMD kernels, the encoder and decode loops that call them, and the dispatch glue; each block has a `// SAFETY:` comment naming the bound that covers it |

## 4. Speed regression gates

The API must not be slower than the code paths it was derived from. Each gate is a **same-run, paired** comparison in
`simdlz-bench`, which compiles a frozen copy of the earlier implementation as its baseline (`orig/`): 31 passes, the
first dropped, per-pass ratio, median; 6 corpora, 4 KiB blocks, dictionary 0 / 16 KiB / 64 KiB; hot and fresh buffers
for decode. A gate passes when the median ratio meets the bar; when the interquartile range straddles 1.00,
instructions per block from the same harness decide. The same harness reports ratios against the C ZXC decoder and
LZ4 (the README's Performance table).

| Gate | Public entry | Baseline | Bar |
|---|---|---|---|
| P1 | `DictDecompressor::decompress_block_into` (16 KiB, 64 KiB dictionary) | Decode in the context's `[dict \| block]` buffer, copy out | ≤ 1.00× ns/block |
| P2 | `DictDecompressor::decompress_block_ref` | The same without the copy-out | ≤ 1.00× |
| P3 | `Decompressor::decompress_block_append` (no dictionary) | Decode in place with working room past the end | ≤ 1.00× |
| P4 | `Decompressor::decompress_block_into` (no dictionary, `dst` of `decompressed_buffer_len`) | The padded-buffer decode | ≤ 1.00×. `P4-exact` (exact slice) is reported beside it with no bar |
| P5 | `block::decompress`, `block::decompress_into` (`dst` of `decompressed_buffer_len`) | As P3, P4 | ≤ 1.00× |
| P6 | `Compressor::compress_block_into` with `dst.len() ≥ compressed_buffer_len`, and `compress_block_append`, with an `EncoderDict` | The reference encoder with a shared index | ≥ 1.00× MB/s, and **identical bytes** |
| P7 | The same without a dictionary; `block::compress*` | The same encoder with an empty index | ≥ 1.00×, identical bytes |
| P8 | `train_encoder_dictionary` | The reference trainer | ≤ 1.00×, identical output |

How each default path reaches that speed without requiring padding from the caller:

| Entry | Mechanism |
|---|---|
| Dictionary decode into a slice | The context owns one contiguous `[dictionary \| block \| working room]` buffer; the fast loop runs there and exactly `raw_len` bytes are copied out. The working room is the decoder's, not the caller's |
| `decompress_block_ref` | Same, without the copy-out |
| No-dictionary `append` | `out.reserve(raw_len + internal room)`, fast loop into spare capacity, `set_len(len + raw_len)` |
| No-dictionary `dst` of `decompressed_buffer_len` | The same loop, writing straight into `dst` and using its tail as working room |
| No-dictionary exact slice | The fast loop while a batch's worst case stays inside `dst`, then a careful tail for the last ≤ 192 bytes. Slower than the padded path by design (measured about 1.06–1.12× its time on Ivy Bridge and about 1.5× on Apple M-series), which is why the padded size exists |
| Encode into a slice | `dst.len() ≥ compressed_buffer_len(src.len())`: the encoder writes literals straight into `dst`. A smaller `dst` (down to `max_compressed_len`): encode into context scratch, copy if it fits, else `OutputTooSmall` (one extra copy) |
| `Result`, `Option<&EncoderDict>`, ISA fixed per context, the format checks of FORMAT §1.9 | One indirect call and a constant number of checks per block, none per sequence |

## 5. ISA dispatch

| Aspect | Design |
|---|---|
| Levels | `Scalar` (everywhere, defines the bytes), `Neon` (aarch64), `Sse42` (x86-64-v2: `sse4.2,popcnt`; the kernels use SSE2 + SSSE3), `Avx2` (`avx2,bmi1,bmi2,lzcnt`). No AVX-512 variant until it has its own kernels |
| Choice | Once, at context construction. No environment override; a caller that wants one maps its own setting to `with_isa` |
| Granularity | One entry point per (operation, ISA): the generic plain-Rust codec is monomorphised over the level's primitive set inside a `#[target_feature]` function, so leaf kernels inline. One indirect call per block |
| Primitives | `mismatch_w`, `copy16`, `copy32`, `fill16`, `narrow_u16`, `run4_count` for the encoder; `copy16`, `copy32`, `fill16`, `overlap_short`, `overlap_run32` for the decoder. Everything else is shared plain Rust |
| Status | NEON and SSE4.2 measured on real hardware, byte-identical across levels and hosts. SIMD against scalar, same bytes: encode 1.01× / decode 1.01–1.02× on Apple M-series, 1.05× / 1.06–1.11× on Ivy Bridge. **AVX2 has not been run on real hardware**: it is compiled, reviewed and its control flow is covered by the scalar test path `scalar_w32` |
| Big-endian | Not built or tested in 0.1. The scalar path uses explicit little-endian loads wherever bytes are stored, including the index hash |

## 6. Memory

| Object | Holds | Size |
|---|---|---|
| `Compressor` | In-block hash table (fixed) + token, offset and extras scratch sized to the largest `raw_len` seen or reserved (+ RLE scratch, grown only by RLE blocks) | 21.1–25.1 KiB at 4 KiB blocks (measured); about 97 KiB at 64 KiB blocks (**model**, from the sizing formula) |
| `EncoderDict` | Dictionary bytes with read slack + 2^14 × 4 B index | 131,135 B for a 65,535 B dictionary |
| `Dict` | Dictionary bytes | ≤ 65,535 B |
| `Decompressor` | RLE literal scratch, grow-only, ≤ `raw_len` + slack | 0 until the first RLE block |
| `DictDecompressor` | `[dictionary \| block \| working room]` + RLE scratch | dictionary length + largest `raw_len` seen or reserved + working room: **72,273 B at 4 KiB blocks** with a 65,535 B dictionary (measured); about 132 KiB at 64 KiB blocks (**model**) |

- Scratch depends on nothing but `raw_len`, so its size cannot change the output (G4): the in-block table is a fixed
  size and the other buffers are bounds.
- A `DictDecompressor` holds its own copy of the dictionary because the fast loop needs the dictionary contiguous
  with the output (a separate dictionary cost about 6 instructions per sequence). The copy is made in
  `new`/`rebind`, where the caller can see it; nothing is copied behind a decode call.
- **Alignment.** Decoder scratch places the block start at 32 mod 64 within its `[dict | block | slack]` buffer
  (64 B extra): a 32-byte copy that straddles the dictionary/block boundary must not cross a cache line (measured
  about 10× slower on Apple M-series at offsets 63 and 0..6). On Ivy Bridge the placement made no difference.
- Trainer: peak about 591 KB per 4 MiB of samples (recomputed-hash variant, +7–9% build time).

## 7. Dictionary lifecycle

```
samples ──train_dictionary──▶ Vec<u8> (plain bytes; the only thing a caller must store)
                                 ├─ Dict::new(bytes)           ──▶ DictDecompressor::new(&dict)   (per thread)
                                 └─ EncoderDict::new(bytes)    ──▶ compress_block_*(.., Some(&ed), ..)  (shared, Arc or &)
```

| Topic | Design |
|---|---|
| Training | `train_dictionary(samples, max_size)`: the crate's own builder (segment 1024, k-mer 7, step 2). On the measured corpora it gives a ratio within 0.2% of ZDICT's at about a tenth of the build time (about 13 ms against 136 ms per 4 MiB of samples). `max_size` in 1..=`MAX_DICT_SIZE`. Samples of any length, in any number; total size is the caller's cost. Deterministic. Any bytes are a valid dictionary; training is optional |
| `TrainParams` | Validated ranges (segment ≥ k-mer, step ≥ 1, products checked) so no value can overflow or allocate without bound. The trainer takes samples, not blocks |
| Identity | The crate assigns no ids. A caller that needs one hashes the bytes itself; the frame defines one for frames only |
| Sharing | `Dict` and `EncoderDict` are immutable and `Send + Sync`; the caller wraps them in `Arc` or borrows them. Contexts are per thread |
| No hidden copies | One padded copy in `EncoderDict`, one in each `DictDecompressor`; `Dict` is the validated bytes. No copy on a decode or encode call, no id counter, no cache |

**Encoder index: two build paths.** The best measured encoder ratio uses an index built by *replaying the training
data* and keeping the longest-matching copy per slot. An index built from the dictionary bytes alone (a frequency
rule, "freq3") is slightly worse (ratio 0.3718 against 0.3699 on the measured corpora) and builds in about 2 ms. Both
paths exist:

| Path | When | Ratio |
|---|---|---|
| **Replay** | The training samples are available. `train_encoder_dictionary` builds the index by replay; `to_bytes` saves the built 64 KiB index alongside the dictionary so it can be reloaded | 0.3699 |
| **freq3** | No saved index exists. `EncoderDict::new(bytes)` builds the index from the dictionary bytes alone | 0.3718 |

`as_bytes()` yields the plain dictionary for decoders. Requirements:

- The saved index is **versioned and checksummed** (magic, blob version, index configuration, dictionary bytes,
  index, checksum; FORMAT §4).
- A corrupt index is an **error, never a panic**: it is validated on load, so a damaged blob is an error and a hostile
  one cannot cause an out-of-bounds probe.
- **Decode does not depend on which path built the index.** The index affects only which matches the encoder finds;
  the stream format and decoders are unchanged, and any dictionary bytes decode the same.
- **Both build paths have differential tests** (replay and freq3 each against the scalar oracle and against decode of
  their own output; the saved and reloaded index produces identical bytes to the freshly built one).

## 8. Crate layout and repository

A workspace of two crates:

| Path | Holds |
|---|---|
| `simdlz/src/lib.rs` | The API of §2, re-exports, errors, `Isa` and the contexts |
| `simdlz/src/{dict,train}.rs` | `Dict`, `EncoderDict`, both index builds and the blob; the trainer |
| `simdlz/src/format.rs` | Block header, limits, section parsing (private) |
| `simdlz/src/enc/`, `simdlz/src/dec/` | Encoder; decode loops (in-buffer fast loop, exact-slice loop). `unsafe` |
| `simdlz/src/simd/{mod,scalar,neon,x86,selftest}.rs` | The private kernel tables and detection; primitives per ISA; the primitive self-test. `unsafe` |
| `simdlz/src/frame.rs` | Feature `frame` |
| `simdlz/tests/` | Golden vectors (FORMAT §3), round trip, hostile, API no-panic tests; public API only |
| `simdlz-bench/` (`publish = false`) | Speed gates of §4 against the frozen baseline (`orig/`); C oracles and baselines `zxc-compress-sys`, `lzzzz` (LZ4) and `zstd`. The only place C code is built |
| `tools/golden-gen/` | Regenerates the golden vectors from a frozen reference crate; not part of the workspace |
| `README.md`, `FORMAT.md`, `DESIGN.md`, `LICENSE` (MIT), `LICENSE-THIRD-PARTY` | |

Dependencies: one pure-Rust crate, `xxhash-rust` (feature `xxh3`), for the encoder-dictionary blob checksum
(FORMAT §4) and the frame hashes.

Features of `simdlz`:

| Feature | Default | Effect |
|---|---|---|
| `std` | on | Required in 0.1 (ISA detection, `std::error::Error`) |
| `frame` | off | `simdlz::frame` |
| (`--cfg simdlz_internal`, not a feature) | off | `#[doc(hidden)] pub mod __internal`: per-ISA entry points, `scalar_w32`, primitive self-test, for `simdlz-bench` and the differential tests. A compiler flag, so no dependent crate can enable it. **No semver promise; not for users** |

Tests: differential (each ISA against scalar: same bytes, same error, over valid blocks and mutants), cross-platform
digests, an oracle (the C ZXC decoder decodes our blocks; decoded bytes compared), thousands of mutants per decode
entry with a canary around every buffer, and debug-build runs. Miri is run by hand, on the scalar path and
changed kernels. `cargo-fuzz` targets are not in the tree yet.

## 9. What the caller owns

The crate is a block codec. These stay with the caller: codec and dictionary ids and bindings, the decision to store
a block uncompressed, verify-after-encode, storing `raw_len` next to each block, checksums (or use the `frame`
feature), choosing an `Isa` from its own configuration, and any second codec.

## 10. Versioning

| Thing | Rule |
|---|---|
| Crate | Semver. 0.x until the API has had one outside user; breaking API changes bump the minor in 0.x |
| Block v1, frame v1 | Frozen from the first tagged release: later releases always decode them. A change to the bytes is a new block `type` or frame version, described in `FORMAT.md`, and old decoders reject it |
| Encoder output | May change between releases (better parse, new level). A release that changes it says so in its changelog and regenerates the E1 golden digests. Within one release it is fixed (G4) |
| Encoder-dictionary blob | Own version byte; a release either loads an old blob or returns an error, never misreads it |
| `Isa`, `Level`, `Error` | `#[non_exhaustive]`: variants may be added in a minor release |
| MSRV | **Rust 1.95** (`core::hint::cold_path`, stable since 1.95, marks the decoder's escape and skip paths; `Cargo.toml` `rust-version`). Raised only in a minor release |
| Licence | MIT for simdlz. ZXC's BSD-3-Clause notice is carried in `LICENSE-THIRD-PARTY` for the derived format and decode loop; MIT and BSD-3 are compatible. The C baselines (zxc-compress-sys, lzzzz, zstd) are dev and bench dependencies only, in the `publish = false` `simdlz-bench` crate, so they never ship in `simdlz` |

## 11. Out of scope

| Item | Note |
|---|---|
| Blocks over 65,536 bytes, windows across blocks | The frame splits content into independent blocks |
| Streaming encoder/decoder | Needs frame v2 |
| A second level (`High`) | Added when a configuration is measured; `Level` is non-exhaustive |
| Entropy stages, ZXC's other block types | Reserved values in FORMAT §1 |
| Byte compatibility with ZXC | Forked. The C ZXC library stays a test oracle in `simdlz-bench` |
| `no_std`, big-endian, AVX-512, SVE | Not in 0.1 |
| Batch or interleaved multi-block decode | Not measured to gain anything; callers loop |

## 12. Design decisions

| # | Decision | Why |
|---|---|---|
| D1 | `DictDecompressor` **owns** its dictionary copy and has no lifetime parameter; `rebind` switches dictionaries | The fast loop needs `[dictionary \| block]` contiguous, so a borrow of `Dict` would not avoid the copy; owning makes the context storable anywhere |
| D2 | `Level` has only `Default` in 0.1 | No `High` configuration has been measured; a variant without its own code would be a lie in the API |
| D3 | `append` entries for `Vec<u8>` output on both sides, never clearing the caller's `Vec`; `raw_len` is a parameter only where no slice gives it | Speed of the no-dictionary path (gate P3); no surprise clears |
| D4 | `max_compressed_len(n) = n + 8` is the format's bound; the direct encode path needs `dst.len() ≥ compressed_buffer_len(n)` (`n + 136`, the encoder's working room: literals are written with 16-byte copies at offset 20). A smaller `dst`, including exactly `n + 8`, takes the scratch-and-copy path, which writes into `dst` only after the block is assembled; `compress_block_append` reserves the room itself | The bound is the format's; the working room is the encoder's |
| D5 | Empty input is `Err(EmptyInput)`; the frame represents empty content with zero blocks | FORMAT §1.1 has no empty block |
| D6 | FORMAT v1 tightenings: reserved payload byte 10, canonical zero tail pad, extras fully consumed, explicit `n_seq`/`n_lit`/length limits. Non-shortest varints are accepted | Canonical blocks at a per-block cost; the varint check would sit in the escape path |
| D7 | The tail pad stays in the format | The decoder's wide loads may over-read into it (FORMAT §1.7) |
| D8 | Frame v1: one-shot, content size mandatory, 32-bit XXH3-derived `dict_id` and checksum, header check byte | Smallest frame that binds a dictionary and detects damage |
| D9 | Gate method: median of paired per-pass ratios; instruction counts decide when the IQR straddles 1.00 | Timing noise of about ±1% at parity |
| D10 | Per-ISA entry points for the benchmark crate and differential tests sit behind `--cfg simdlz_internal`, not a Cargo feature | `simdlz-bench` is a separate crate and needs them; a cfg cannot be enabled by a dependent crate |
| D11 | The decode loop has three modes chosen per entry: own buffer with 192 B working room (dictionary decode); exact slice (the 4x loop runs while a batch's worst case fits; a failed escape reserve finishes that one sequence with exact copies, rewinds the token and offset cursors by the batch's remaining sequences and hands the rest of the block to the 1x and exact loops; no rollback state); append into spare capacity (as the own-buffer loop, but in-output offsets 2..31 are copied byte by byte, so no byte the decoder has not written is read) | G3 without caller padding. The crate's encoder never emits in-block offsets below 32, so the append path keeps its speed on the crate's own blocks |
| D12 | End-of-block checks (FORMAT §1.6, §1.7 "new in v1"): output past `raw_len` is `Corrupt`, leftover literals that do not fill exactly the rest is `LengthMismatch`, extras not fully consumed or a non-zero/too-long pad is `Corrupt` | Canonical blocks; checked against a reference model in the tests |
| D13 | `DictDecompressor` buffer: `64 + dict_len + n_max + 256` zeroed bytes, the dictionary copied so the block starts at 32 mod 64; it grows (a new buffer and one dictionary copy) when a larger `raw_len` arrives; `rebind` reuses it when the new dictionary and `n_max` fit | No allocation on `rebind` to a dictionary no longer than the bound one |
| D14 | `DictDecompressor::decompress_block_into` with an empty dictionary takes the `Decompressor` paths (exact-slice loop or padded in-`dst` loop); with a dictionary it keeps decode-then-copy whatever `dst.len()` | The dictionary must sit right before the block; a padded `dst` cannot hold it |
| D15 | Trainer window counters are `u32` and frequency counters saturate. `TrainParams` ranges: segment `k-mer..=65,536`, k-mer `1..=8` and `≤ segment`, step `1..=65,536`; `max_size` 0 is `InvalidParams`, above 65,535 `DictTooLarge`; the segment is clamped to `max(max_size, k-mer)` | Bounded work and memory for every valid parameter set; the k-mer hash reads 8 bytes |
| D16 | Encoder scratch: tokens and offsets `n/5 + 16`, extras `n/15 + 16`, one `n + 128` buffer shared by the small-`dst` path and the RLE literal section; with a small `dst` the RLE section is encoded straight into `dst` by a writer that counts exactly and writes only inside it. The scratch path does not zero `dst` first (it is only reached from `compress_block_into`, whose `dst` is initialised) | Keeps the compressor at 64 KiB blocks under the §6 bound with no allocation after `reserve` |
| D17 | Frame header check failures, reserved flags or bytes, and a bad `block_log2` are `BadHeader`; a block that runs past the frame is `BadHeader`; bytes after the last field are `Corrupt`. Encoder-dictionary blob error classes: FORMAT §4 | FORMAT §2 leaves the classes open |
| D18 | `block::compress`/`block::decompress*` build a context per call (scratch allocated per call) | One-call convenience; reuse a context for speed |
| D19 | `Debug` of contexts and dictionaries: type name, ISA, level, lengths and `memory_bytes`, `finish_non_exhaustive`. `Level` lives on `Compressor` (`with_level`), not on `EncoderDict` | Opaque types; one place for the setting |
| D20 | `simdlz-bench` builds with `RUSTFLAGS="--cfg simdlz_internal"`; without it `simdlz-gate` compiles to a stub that prints the command | So `cargo build/clippy --workspace` works without the flag |
| D21 | `decompressed_buffer_len(n) = n + 192` and `compressed_buffer_len(n) = n + 136`, both `saturating_add`; the slice decode entries take `raw_len` and accept any `dst.len() >= raw_len` | Mirrors the C ZXC block API (a padded fast path and an exact safe one): the caller may size `dst` for speed, never must |
| D22 | Argument errors are checked in one order for every slice entry: `raw_len` 0 or above `MAX_BLOCK_SIZE` first (`EmptyInput`, `InputTooLarge`), then `dst.len() < raw_len` (`OutputTooSmall`) | One order everywhere; matches the `append` entries |
| D23 | A padded no-dictionary `dst` is decoded with the `append` loop and its `n + 192` working room, not the own-buffer loop | Measured on NEON at 4 KiB: 5–6% fewer instructions per block than the own-buffer loop without a dictionary; identical bytes |
| D24 | Both `decompress_block_into` methods are `#[inline]` | Measured: without it the larger dictionary entry stopped being inlined into the caller and cost 33 more instructions per block (NEON) |
