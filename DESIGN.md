# simdlz: design of the standalone crate

Status: **draft for slices S1 and S2** (2026-12-17). User decision 2026-12-17: *"make it generic and reusable by
people then use it as library, no cross leaking"*, and *"no perf degradation"*. This document and `FORMAT.md` are
what the slices build against. Measured figures cite the POC write-ups under
`research/compression-2026-12-17/` (relative to `design/`); anything else is labelled **model** or **pending**.
The tuned POC crate is `pocx86tune/simdlz` (results: `pocx86tune/README.md` and `pocx86tune/timed/SUMMARY.md`); it
replaces `pocfinal/simdlz` as the code S1 and S2 start from and as the baseline of every gate. The parse loop and
copy-out are selected per architecture (`EV_DEFAULT`/`DV_DEFAULT`: v15/v5 on aarch64, v14/v0 on x86_64), with
identical bytes. The crate keeps only the selected defaults, with no variant plumbing. `Simd::prefetch_w` is unused,
so it is dropped.

## 1. Scope

| In | Out (§11) |
|---|---|
| LZ77-family block compressor for blocks of 1 to 65,536 bytes, with an optional shared dictionary of up to 65,535 bytes | Any caller's storage concepts: pages, codec ids, dictionary ids or bindings, compress-or-not policy, verify-after-encode, checksums in the block API |
| Scalar, NEON, SSE4.2 and AVX2 code paths, chosen at run time, identical bytes | Other codecs (LZ4, zstd, ZXC) in the library |
| Dictionary training | Streaming, threads, I/O, `no_std` (0.1) |
| A block format with its own versioned spec (`FORMAT.md`), and an optional frame (feature `frame`) | Environment variables, global state |

One consumer today is the Gluon storage engine; it uses the public API below and nothing else.

## 2. Public API

Everything public is in this section. `#[non_exhaustive]` enums; no public fields; no `pub` module besides
`block` and `frame`.

```rust
// ---- limits
pub const MAX_BLOCK_SIZE: usize = 65_536;
pub const MAX_DICT_SIZE: usize = 65_535;
/// The longest block for raw_len input bytes: raw_len + 8 (R4, S1 round 2). Encoder working room is internal.
pub const fn max_compressed_len(raw_len: usize) -> usize;
/// The dst capacity at which compress_block_into encodes straight into dst (no internal copy):
/// >= max_compressed_len(src_len); today src_len + 136. Monotonic, saturating (cf. ZXC zxc_compress_block_bound).
pub const fn compressed_buffer_len(src_len: usize) -> usize;
/// The dst capacity at which the slice decode entries decode straight into dst at full speed: raw_len plus the
/// decoder's working room; today raw_len + 192. Monotonic, saturating (cf. ZXC zxc_decompress_block_bound).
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
    Unsupported,                // reserved block type, literal encoding or offset width (R2)
    Corrupt,                    // any other malformed section
    BadOffset,                  // a match before the start of the dictionary
    LengthMismatch,             // the block does not decode to exactly raw_len bytes
    UnsupportedVersion(u8),     // frame or encoder-dictionary blob version, unconditional (R2)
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
pub enum Level { #[default] Default }      // one measured configuration in 0.1 (§12, D2); a Compressor setting (R6)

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
    pub fn from_encoder_blob(blob: &[u8]) -> Result<Dict, Error>;   // the dictionary of a blob of any version (R3)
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
    pub fn with_level(self, level: Level) -> Compressor;     // builder (R6)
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
    /// dst[raw_len..] as working room (the fast path; ZXC's zxc_decompress_block); a shorter dst takes the exact
    /// path, which touches only dst[..raw_len] (ZXC's zxc_decompress_block_safe). dst past raw_len, and all of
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
| G1 | **No panic from any public call**, for any arguments and any input bytes | Every size and parameter is checked and returned as `Err` (empty input, oversize input or dictionary, small `dst`, bad `TrainParams`, unavailable ISA). Internal arithmetic on untrusted lengths is checked or widened. Fuzz target per entry point; debug-build (overflow checks) runs of the hostile and golden sets |
| G2 | **No environment, no global state** | No `std::env`, no statics that change, no process-wide counters, no thread-locals. The ISA is fixed when a context is built (`new` = `Isa::detect()`, `with_isa` = the caller's choice) and never changes |
| G3 | **Exact-length decode** | Every decode entry yields exactly the requested bytes or an error. `&mut [u8]` entries never write outside `dst`; `append` writes past `out.len()` only inside capacity the crate itself reserved; `ref` lends exactly `raw_len` bytes. Caller padding is never required: a decode `dst` of exactly `raw_len` bytes always works, and `decompressed_buffer_len(raw_len)` bytes (an optional size, as ZXC's block bound) only select the faster path |
| G4 | **Determinism** | For one crate version, the block is a pure function of (input, dictionary bytes, level): the same on every ISA, platform, thread and context history. The scalar path defines the bytes; SIMD paths are differential-tested against it. Pending §7 for what "dictionary bytes" means on the encode side |
| G5 | **Decoder compatibility** | Every release decodes every block v1 and frame v1 ever written by a release (§10) |
| G6 | **Memory is reported and bounded** | Each object has `memory_bytes()`; scratch is grow-only up to a bound fixed by `MAX_BLOCK_SIZE` (§6). After `reserve(n)`, calls with `raw_len ≤ n` do not allocate (`append` excepted: it may grow the caller's `Vec`) |
| G7 | **A decoder is not an integrity check** | A damaged block may decode without error to wrong bytes (FORMAT §1.2). Callers needing integrity use the frame checksum or their own |
| G8 | **`unsafe` is confined** | To the kernels and the two decode loops; each block has a `// SAFETY:` comment naming the bound that covers it |

## 4. Speed gates (binding: "no perf degradation")

The API must not be slower than the measured POC code paths. Each gate is a **same-run, paired** comparison in
`simdlz-bench`, which compiles the frozen `pocx86tune/simdlz` sources as its baseline (`orig/`): 31 passes, the
first dropped, per-pass ratio, median; the POC corpora and cells (6 corpora, 4 KiB blocks, dictionary 0 / 16 KiB /
64 KiB; hot and fresh for decode). A gate passes when the median ratio meets the bar; when the interquartile range
straddles 1.00, instructions per block from the same harness (`icount`) decide. A slice does not merge with a failed
gate.

| Gate | Public entry | Baseline (POC) | Bar | Slice |
|---|---|---|---|---|
| P1 | `DictDecompressor::decompress_block_into` (16 KiB, 64 KiB dictionary) | `zport+pad` = `pocx86tune` `decode_into` (decode in the context's `[dict \| block]` buffer, copy out) | ≤ 1.00× ns/block | S1 |
| P2 | `DictDecompressor::decompress_block_ref` | `zport+pad+ref` = `pocx86tune` `decode_ref` | ≤ 1.00× | S1 |
| P3 | `Decompressor::decompress_block_append` (no dictionary) | `zport+pad` at d0 (decodes in place with working room past the end) | ≤ 1.00× | S1 |
| P4 | `Decompressor::decompress_block_into` (no dictionary, `dst` of `decompressed_buffer_len`) | `zport+pad` at d0 (its padded buffer) | ≤ 1.00× | S1, api-buflen. `P4-exact` (exact slice) is measured beside it against its own earlier numbers |
| P5 | `block::decompress`, `block::decompress_into` (`dst` of `decompressed_buffer_len`) | As P3, P4 | ≤ 1.00× | S1 |
| P6 | `Compressor::compress_block_into` with `dst.len() ≥ compressed_buffer_len`, and `compress_block_append`, with an `EncoderDict` | S3e combined config + `pg` + shared index (`pocx86tune` `Encoder::encode`) | ≥ 1.00× MB/s, and **identical bytes** | S2 |
| P7 | The same without a dictionary; `block::compress*` | The same encoder with an empty index | ≥ 1.00×, identical bytes | S2 |
| P8 | `EncoderDict::new(bytes, level)` (index from bytes alone) | Replay-built index (`pocs3e` #7) | Settled by the §7 Decision (option A, both paths). Bars: the replay path matches the baseline bytes and speed; freq3 is the fallback at 0.3718 | POC dictidx, before S2 |

How each default path reaches POC speed without exposing padding:

| Entry | Mechanism | Evidence |
|---|---|---|
| Dictionary decode into a slice | The context owns one contiguous `[dictionary \| block \| working room]` buffer; the fast loop runs there and exactly `dst.len()` bytes are copied out. This **is** `zport+pad` with a dictionary; the working room was always the decoder's, not the caller's | `pocx86tune` timed, 64 KiB dictionary: 512 ns per 4 KiB block on the M3 (0.973× zxc-C), 1,848 ns on Ivy Bridge SSE4.2 (0.944×). `pocs4d`'s harness had measured 0.93–1.01× zxc-C; the two harnesses disagree, which is why the gates compare against the POC path in the same run, not against a stored figure |
| `decompress_block_ref` | Same, without the copy-out | `pocx86tune` timed: 417 ns (0.793× zxc-C) on the M3, 1,555 ns (0.794×) on Ivy Bridge |
| No-dictionary `append` | `out.reserve(raw_len + internal room)`, fast loop into spare capacity, `set_len(len + raw_len)` | Same loop as `pocx86tune` `decode_into` with an empty dictionary, which decodes straight into a padded caller buffer (model: only the reserve differs) |
| No-dictionary exact slice (P4) | Fast loop while the batch's worst case stays inside `dst`, then a careful tail for the last ≤ 192 bytes, with no per-batch rollback state | **Unproven.** The POC's strict decoder, built this way plus rollback, measured **1.05–1.13× zxc-C** (`pocs4d`), about 3 instructions per sequence over `zport+pad`. S1 must close that or P4 fails |
| Encode into a slice | `dst.len() ≥ max_compressed_len(src.len())`: the encoder writes literals straight into `dst` as the POC does into its `Vec`. A smaller `dst`: encode into context scratch, copy if it fits, else `OutputTooSmall` (one extra copy; documented, outside P6) | POC emitter (`enc.rs`); `pocx86tune` timed encode: 804 MB/s (1.256× LZ4) on the M3, 286 MB/s (1.029×) on Ivy Bridge SSE4.2 |
| `Result`, `Option<&EncoderDict>`, ISA fixed per context, format checks of FORMAT §1.9 | One indirect call and a constant number of checks per block, none per sequence | Covered by P1–P7 |

**If P4 or P5's exact-slice half fails after the tail work**, the exact-slice no-dictionary entries are not shipped
slower: the maintainer rules between (a) leaving them out of 0.1 (`append`, `ref` and the dictionary entries are
then the decode API) and (b) asking the user. Gluon does not depend on them (it decodes with a dictionary or into its
own buffers through `append`/`ref`).

## 5. ISA dispatch

| Aspect | Design |
|---|---|
| Levels | `Scalar` (everywhere, defines the bytes), `Neon` (aarch64), `Sse42` (x86-64-v2: `sse4.2,popcnt`; the kernels use SSE2 + SSSE3), `Avx2` (`avx2,bmi1,bmi2,lzcnt`). No AVX-512 variant until it has its own kernels |
| Choice | Once, at context construction. No environment override; a caller that wants one maps its own setting to `with_isa` |
| Granularity | One entry point per (operation, ISA): the generic plain-Rust codec is monomorphised over the level's primitive set inside a `#[target_feature]` function, so leaf kernels inline. One indirect call per block (`pocx86` §2: all intrinsics inlined, no `core_arch` calls) |
| Primitives | `mismatch_w`, `copy16`, `copy32`, `fill16`, `narrow_u16`, `run4_count` for the encoder; `copy16`, `copy32`, `fill16`, `overlap_short`, `overlap_run32` for the decoder (`pocfinal` `zdec.rs`). Everything else is shared plain Rust |
| Status | NEON and SSE4.2 measured (`pocfinal`: M3 and a real Ivy Bridge host; byte-identical across levels and hosts, 0 decode failures). SIMD against scalar, same bytes: encode 1.01× / decode 1.01–1.02× on the M3, 1.05× / 1.06–1.11× on Ivy Bridge. **AVX2 has never executed** (no hardware): compiled, reviewed, control flow covered by `scalar_w32`; no AVX2 timing |
| Big-endian | Not built or tested in 0.1. The scalar path uses explicit little-endian loads wherever bytes are stored, **including the index hash** (the POC's native-endian probe is a bug to fix in S2) |

## 6. Memory

| Object | Holds | Size | Source |
|---|---|---|---|
| `Compressor` | In-block hash table (fixed) + token, offset and extras scratch sized to the largest `raw_len` seen or reserved (+ RLE scratch, grown only by RLE blocks) | 21.1–25.1 KiB at 4 KiB blocks (25,744 B in `pocfinal`, RLE scratch included); about 97 KiB at 64 KiB blocks | `pocmem`, `pocfinal` (measured at 4 KiB); 64 KiB is a model from the sizing formula |
| `EncoderDict` | Dictionary bytes with read slack + 2^14 × 4 B index | 131,135 B for a 65,535 B dictionary | `pocfinal` |
| `Dict` | Dictionary bytes | ≤ 65,535 B | — |
| `Decompressor` | RLE literal scratch, grow-only, ≤ `raw_len` + slack | 0 until the first RLE block; then ≤ `raw_len` + slack | `pocfinal` (`Decoder::new` = 0 B) |
| `DictDecompressor` | `[dictionary \| block \| working room]` + RLE scratch | dictionary length + largest `raw_len` seen or reserved + working room: **72,273 B at 4 KiB blocks** with a 65,535 B dictionary; about 132 KiB at 64 KiB blocks | `pocfinal` (measured at 4 KiB); 64 KiB is a model |

- Scratch never depends on anything but `raw_len`, so its size cannot change the output (G4): the in-block table is a
  fixed size and the other buffers are bounds, as in the POC.
- A `DictDecompressor` holds its own copy of the dictionary because the fast loop needs the dictionary contiguous
  with the output (`pocs4d` §2: a separate dictionary cost about 6 instructions per sequence). The copy is made in
  `new`/`rebind`, where the caller can see it; nothing is copied behind a decode call.
- **Alignment requirement (S1, binding).** Decoder scratch places the block start at 32 mod 64 within its
  `[dict | block | slack]` buffer (64 B extra); a 32-byte copy that straddles the dict/block boundary must not cross a
  cache line (measured ~10x slowdown on Apple M3 at offsets 63 and 0..6; `pocregress`). On the Ivy Bridge laptop (Ivy Bridge) the fix
  changed decode_into 1.051x to 1.054x and decode_ref 0.904x to 0.873x of zxc-C, i.e. no loss.
- **Required S1 input:** `research/compression-2026-12-17/pocregress/zdec-fix.diff` (the decoder buffer placement, against `pocfinal`).
- Trainer: peak about 591 KB per 4 MiB of samples (`pocmem`, recomputed-hash variant, +7–9% build time).

## 7. Dictionary lifecycle

```
samples ──train_dictionary──▶ Vec<u8> (plain bytes; the only thing a caller must store)
                                 ├─ Dict::new(bytes)                ──▶ DictDecompressor::new(&dict)   (per thread)
                                 └─ EncoderDict::new(bytes, level)  ──▶ compress_block_*(.., Some(&ed), ..)  (shared, Arc or &)
```

| Topic | Design |
|---|---|
| Training | `train_dictionary(samples, max_size)`: the crate's own builder (segment 1024, k-mer 7, step 2: 0.3711 vs ZDICT 0.3716, about 13 ms vs 136 ms per 4 MiB, `matrix`). `max_size` in 1..=`MAX_DICT_SIZE`. Samples of any length, in any number; total size is the caller's cost. Deterministic. Any bytes are a valid dictionary; training is optional |
| `TrainParams` | Validated ranges (segment ≥ k-mer, step ≥ 1, products checked) so no value can overflow or allocate without bound. The POC's `frac` (a 4 KiB block assumption) is not a parameter: the trainer takes samples, not blocks |
| Identity | The crate assigns no ids. A caller that needs one hashes the bytes itself; the frame defines one for frames only |
| Sharing | `Dict` and `EncoderDict` are immutable and `Send + Sync`; the caller wraps them in `Arc` or borrows them. Contexts are per thread |
| No hidden copies | One padded copy in `EncoderDict`, one in each `DictDecompressor`; `Dict` is the validated bytes. No copy on a decode or encode call, no id counter, no cache |

**Decision (2026-12-18): encoder dictionary index, option A.** The measured encoder ratio (0.3699) uses an index built
by *replaying the training data* and keeping the longest-matching copy per slot (`pocs3e` #7). POC dictidx
(`../research/compression-2026-12-17/pocdictidx/`) measured the index built from the dictionary bytes alone (freq3) at
0.3718, build time 1.9 ms. The user chose option A: both build paths exist.

| Path | When | Ratio |
|---|---|---|
| **Replay** | The training samples are available. The trainer builds the index by replay and returns the encoder dictionary; the built 64 KiB index is saved alongside the dictionary so it can be reloaded | 0.3699 |
| **freq3** | No saved index exists. `EncoderDict::new(bytes, level)` builds the index from the dictionary bytes alone | 0.3718 |

API: `train_encoder_dictionary(samples, max_size, level) -> Result<EncoderDict, Error>`; `EncoderDict::to_bytes() -> Vec<u8>` and `EncoderDict::from_bytes(&[u8]) -> Result<EncoderDict, Error>` carry the saved index. `as_bytes()` still yields the plain dictionary for decoders. G4 then reads "(input, encoder-dictionary blob, level)".

Requirements:
- The saved index is **versioned and checksummed** (magic, blob version, level, dictionary bytes, index, checksum).
- A corrupt index is an **error, never a panic**: validated on load, so a damaged blob is an error and a hostile one cannot cause an out-of-bounds probe.
- **Decode does not depend on which path built the index.** The index affects only which matches the encoder finds; the stream format and decoders are unchanged, and any dictionary bytes decode the same.
- **Both build paths get differential tests** (replay and freq3 each against the scalar oracle and against decode of their own output; the saved and reloaded index produces identical bytes to the freshly built one).

## 8. Crate layout and repository

Repository `/path/to/source` (created at S1; local commits only), a workspace of two crates:

| Path | Holds | Dependencies |
|---|---|---|
| `simdlz/src/lib.rs` | The API of §2, re-exports | One pure-Rust crate, `xxhash-rust` (feature `xxh3`): the encoder-dictionary blob checksum (FORMAT §4) and the frame hashes. Unconditional since S1 (ruling) |
| `simdlz/src/lib.rs`, `simdlz/src/{dict,train}.rs` | Errors, `Isa` and the contexts (in `lib.rs`); `Dict`, `EncoderDict`, both index builds and the blob; trainer | |
| `simdlz/src/format.rs` | Block header, limits, section parsing (private) | |
| `simdlz/src/enc/`, `simdlz/src/dec/` | Encoder; decode loops (in-buffer fast loop, exact-slice loop) | `unsafe` |
| `simdlz/src/simd/{mod,scalar,neon,x86,selftest}.rs` | The private kernel tables and detection; primitives per ISA; the primitive self-test | `unsafe` |
| `simdlz/src/frame.rs` | Feature `frame` | |
| `simdlz/tests/` | Golden vectors (FORMAT §3), round trip, hostile, API no-panic tests | Public API only |
| `simdlz/fuzz/` | `cargo-fuzz` targets: each decode entry with arbitrary block and dictionary; `decode(encode(x)) == x`; frame. **Deferred at S1**: needs `cargo-fuzz`, a nightly toolchain and the `libfuzzer-sys` dependency, none available without host installs | |
| `simdlz-bench/` (`publish = false`) | Speed gates of §4 with the frozen `pocx86tune` sources (`orig/`); C oracles and baselines: `zxc-compress-sys`, `lzzzz` (LZ4), `zstd`; mutation harness | The only place C code is built |
| `README.md`, `FORMAT.md`, `DESIGN.md`, `CHANGELOG.md`, `LICENSE` (MIT), `LICENSE-THIRD-PARTY` | | |

Features of `simdlz`:

| Feature | Default | Effect |
|---|---|---|
| `std` | on | Required in 0.1 (ISA detection, `std::error::Error`) |
| `frame` | off | `simdlz::frame` |
| (`--cfg simdlz_internal`, not a feature) | off | `#[doc(hidden)] pub mod __internal`: per-ISA entry points, `scalar_w32`, primitive self-test, for `simdlz-bench` and the differential tests. A compiler flag, so no dependent crate can enable it (R9). **No semver promise; not for users** |

Tests: differential (each ISA against scalar: same bytes, same error, over valid blocks and mutants), cross-platform
digests (`pocx86` §3), oracle (zxc-C decodes our blocks; decoded bytes compared), 12,000+ mutants per decode entry with
a canary around every buffer, debug-build runs. Miri on the scalar path and changed kernels when asked.

## 9. Use by Gluon (the only Gluon text in this document)

`gluon-storage` depends on the crate by path or git revision and calls §2 only. Codec ids, dictionary ids and
slots, the compress-or-not gate, verify-after-encode, `raw_len` framing, checksums, the `GLUON_SIMD` → `Isa` mapping
and any second codec live in `gluon-storage` (`06-value-compression.md` §6).

## 10. Versioning

| Thing | Rule |
|---|---|
| Crate | Semver. 0.x until the API has had one outside user; breaking API changes bump the minor in 0.x |
| Block v1, frame v1 | Frozen from the first tagged release: later releases always decode them. A change to the bytes is a new block `type` or frame version, described in `FORMAT.md`, and old decoders reject it |
| Encoder output | May change between releases (better parse, new level). A release that changes it says so in `CHANGELOG.md` and regenerates the E1 golden digests. Within one release it is fixed (G4) |
| Encoder-dictionary blob (§7's fallback) | Own version byte; a release either loads an old blob or returns an error, never misreads it |
| `Isa`, `Level`, `Error` | `#[non_exhaustive]`: variants may be added in a minor release |
| MSRV | **Rust 1.95** (fixed at S1: `core::hint::cold_path`, stable since 1.95, marks the decoder's escape and skip paths as the POC does; `Cargo.toml` `rust-version`). Raised only in a minor release |
| Licence | MIT for simdlz. Carry ZXC's BSD-3-Clause notice in `LICENSE-THIRD-PARTY` (or `NOTICE`) for the derived format and decode loop; MIT and BSD-3 are compatible. The C baselines (zxc-compress-sys, lzzzz, zstd) are dev and bench dependencies only, in the `publish = false` `simdlz-bench` crate, so they never ship in `simdlz` |

## 11. Out of scope

| Item | Note |
|---|---|
| Blocks over 65,536 bytes, windows across blocks | The frame splits content into independent blocks |
| Streaming encoder/decoder | Needs frame v2 |
| A second level (`High`) | Added when a configuration is measured; `Level` is non-exhaustive |
| Entropy stages, ZXC's other block types | Reserved values in FORMAT §1 |
| Byte compatibility with ZXC | Forked. zxc-C stays a test oracle in `simdlz-bench` |
| `no_std`, big-endian, AVX-512, SVE | Not in 0.1 |
| Batch or interleaved multi-block decode | Not measured to gain anything; callers loop |
| Publication to crates.io, pushing the repository | crates.io publication is planned later; pushing stays a user decision |

## 12. Decisions made here that the rulings did not settle

| # | Decision | Why |
|---|---|---|
| D1 | `DictDecompressor` **owns** its dictionary copy and has no lifetime parameter (the proposal had `DictDecompressor<'d>`); `rebind` switches dictionaries | The fast loop needs `[dictionary \| block]` contiguous, so a borrow of `Dict` would not avoid the copy; owning makes the context storable anywhere |
| D2 | `Level` has only `Default` in 0.1 (the proposal had `High`) | No `High` configuration has been measured; a variant without its own code is the `Avx512` leak again |
| D3 | `append` entries for `Vec<u8>` output on both sides, never clearing the caller's `Vec`; `raw_len` is a parameter only where no slice gives it | Gate P3; review findings on cleared `Vec`s and the redundant `n` |
| D4 | `compress_block_into` needs `dst.len() ≥ max_compressed_len` for the direct path; `max_compressed_len` includes encoder working room | Gate P6: the POC writes literals straight into its output |
| D5 | Empty input is `Err(EmptyInput)`; the frame represents empty content with zero blocks | Ruling R5; FORMAT §1.1 has no empty block |
| D6 | FORMAT v1 tightenings: reserved payload byte 10, canonical zero tail pad, extras fully consumed, explicit `n_seq`/`n_lit`/length limits. Non-shortest varints are accepted | Canonical blocks at a per-block cost; the varint check would sit in the escape path |
| D7 | The tail pad stays in the format | FORMAT §1.7 |
| D8 | Frame v1: one-shot, content size mandatory, 32-bit XXH3-derived `dict_id` and checksum, header check byte | Smallest frame that binds a dictionary and detects damage |
| D9 | Gate method: median of paired per-pass ratios; `icount` decides when the IQR straddles 1.00 | `pocs4d`'s KEEP run showed ±1% noise at parity |
| D10 | `internal-test` feature (hidden, unstable) instead of `cfg(test)` only | `simdlz-bench` is a separate crate and needs the per-ISA entries |

### Decisions made in S1 (implementation)

| # | Decision | Why |
|---|---|---|
| S1-1 | `max_compressed_len(n) = n + 136` (saturating): the block's `n + 8` plus 128 bytes of literal over-copy room | The direct encode path writes literals at offset 20 with 16-byte copies, as the POC into its `Vec` (`len + 128` reserved) |
| S1-2 | Encoder scratch: tokens and offsets `n/5 + 16`, extras `n/15 + 16`, one `n + 128` buffer shared by the small-`dst` path (the block under construction) and the RLE literal section; with a small `dst` the RLE section is encoded straight into `dst` by a writer that counts exactly and writes only inside it | Keeps the compressor at 64 KiB blocks under the §6 bound (125,802 B reported) with no allocation after `reserve` |
| S1-3 | The decode loop has three modes chosen per entry: own buffer with 192 B working room (P1, P2: the POC loop unchanged); exact slice (P4: the 4x loop runs while a batch's worst case fits; a failed escape reserve finishes that one sequence with exact copies, rewinds the token and offset cursors by the batch's remaining sequences, and hands the rest of the block to the 1x and exact loops; no rollback state); append into spare capacity (P3: same as the own-buffer loop, but in-output offsets 2..31 are copied byte by byte, so no byte the decoder has not written is read) | G3 without caller padding; the crate's encoder never emits in-block offsets below 32, so the append path keeps the POC's speed on its own blocks |
| S1-4 | New end-of-block checks (FORMAT §1.6, §1.7 "new in v1"): output past `raw_len` is `Corrupt`, leftover literals that do not fill exactly the rest is `LengthMismatch`, extras not fully consumed or a non-zero/too-long pad is `Corrupt` | The reference model in `tests/common/format.rs` |
| S1-5 | `DictDecompressor` buffer: `64 + dict_len + n_max + 256` zeroed bytes, the dictionary copied so the block starts at 32 mod 64; it grows (a new buffer and one dictionary copy) when a larger `raw_len` arrives; `rebind` reuses it when the new dictionary and `n_max` fit | §6 "seen or reserved"; no allocation on `rebind` to a dictionary no longer than the bound one |
| S1-6 | `DictDecompressor::decompress_block_into` with an empty dictionary uses the exact-slice loop (no buffer, no copy-out) | Same as `Decompressor::decompress_block_into` |
| S1-7 | Trainer window counters are `u32` (the POC's `u16` overflows for a 65,536-byte segment) and frequency counters saturate; neither changes a result the POC can produce | G1 for every valid `TrainParams` |
| S1-8 | `TrainParams` ranges: segment `k-mer..=65,536`, k-mer `1..=8` and `≤ segment`, step `1..=65,536`; `max_size` 0 is `InvalidParams`, above 65,535 `DictTooLarge` | Bounded work and memory; the k-mer hash reads 8 bytes |
| S1-9 | Encoder-dictionary blob layout and checks: FORMAT §4 | Ruling (blob layout is the implementer's) |
| S1-10 | Frame header check failures, reserved flags or bytes, and a bad `block_log2` are `BadHeader`; a block that runs past the frame is `BadHeader`; bytes after the last field are `Corrupt` | FORMAT §2 leaves the classes open |
| S1-11 | `block::compress`/`block::decompress*` build a context per call (scratch allocated per call) | One-call convenience; reuse a context for speed |

### Decisions made in S1 review round 2 (implementation)

| # | Decision | Why |
|---|---|---|
| S1-R2-1 | `max_compressed_len(n) = n + 8` (R4; supersedes S1-1 and D4). The direct encode path needs `dst.len() ≥ n + 136` (internal `DIRECT_ROOM`); a smaller `dst` (including exactly `n + 8`) takes the scratch-and-copy path, which writes into `dst` only after the block is assembled. `compress_block_append` reserves `n + 136` itself. The rustdoc of `compress_block_into` says that 128 more bytes save one internal copy | The bound is the format's; the working room is the encoder's |
| S1-R2-2 | The scratch path no longer zeroes `dst` before encoding RLE literals into it: that path is reached only from `compress_block_into`, whose `dst` is an initialised slice (`append` always has the direct room) | One `memset` of `dst` per RLE-candidate block saved; the contract is written on `encode_impl` |
| S1-R2-3 | Encoder-dictionary blob byte 5 is the "index configuration" (0); a valid blob with another value, or `index_bits ≠ 14`, is `UnsupportedVersion(1)` (the version byte). `UnsupportedVersion(v)` for any version byte other than 1 is returned before the checksum. `Dict::from_encoder_blob` verifies the checksum of a version-1 blob only | R2, R3; FORMAT §4 |
| S1-R2-4 | `EncoderDict::level()` is removed; `Level` lives on `Compressor` (`with_level`, shown in its `Debug`) | R6 |
| S1-R2-5 | `Debug` of contexts and dictionaries: type name, ISA, level, lengths and `memory_bytes`, `finish_non_exhaustive` | R7: opaque |
| S1-R2-6 | Trainer segment clamped to `max(max_size, k-mer)`; a `max_size` below the k-mer length still returns the samples' first `max_size` bytes | R5; the T1 digests (segment ≤ `max_size`) are unchanged |
| S1-R2-7 | `simdlz-bench` builds with `RUSTFLAGS="--cfg simdlz_internal"`; without it `simdlz-gate` compiles to a stub that prints the command (so `cargo build/clippy --workspace` works without the flag) | R9; a `.cargo/config.toml` scoped to `simdlz-bench/` would not apply to `cargo build -p simdlz-bench` run from the workspace root |
| S1-R2-8 | `simdlz/README.md` is a crate-level README (crates.io); the repository `README.md` stays the project write-up. `repository` is a placeholder (`https://github.com/OWNER/simdlz`), `documentation` is `https://docs.rs/simdlz` | R12; no public URL exists yet |

### Decisions made in api-buflen (buffer-size API)

| # | Decision | Why |
|---|---|---|
| B-1 | `decompressed_buffer_len(n) = n + 192` and `compressed_buffer_len(n) = n + 136`, both `saturating_add`; the slice decode entries take `raw_len` and accept any `dst.len() >= raw_len` | ZXC 1.1.0's block API (`zxc_decompress_block_bound` for the padded fast path, `zxc_decompress_block_safe` for the exact one): the caller may size `dst` for speed, never must |
| B-2 | Order of argument errors: `raw_len` 0 or above `MAX_BLOCK_SIZE` first (`EmptyInput`, `InputTooLarge`), then `dst.len() < raw_len` (`OutputTooSmall`) | One check order for every slice entry; matches the `append` entries |
| B-3 | A padded no-dictionary `dst` is decoded with the `append` loop (`MODE_UNINIT`, the decoder's `n + 192` working room), not the own-buffer loop (`MODE_PAD`) | Measured (`simdlz-gate counters`, M3, 4 KiB): on NEON `MODE_UNINIT` runs 5-6% fewer instructions per block than `MODE_PAD` without a dictionary (dickens 7,278 vs 7,713); the two give identical bytes; only blocks with in-output offsets 2..31, which this encoder never writes without a dictionary, take its byte loop |
| B-4 | `DictDecompressor::decompress_block_into` with a dictionary keeps decode-then-copy whatever `dst.len()`; with an empty dictionary it takes the `Decompressor` paths | The dictionary must sit right before the block (S1-5); a padded `dst` cannot hold it |
| B-5 | Both `decompress_block_into` methods are `#[inline]` | Measured: without it the larger dictionary entry stopped being inlined into the caller and P1 cost 33 more instructions per block (NEON) |
