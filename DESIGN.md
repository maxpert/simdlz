# simdlz design

This document explains how simdlz works and why it is built this way. It is meant for contributors and for users who
want to know what the crate guarantees. The [README](README.md) shows how to use the crate, and
[FORMAT.md](FORMAT.md) specifies the bytes it writes.

1. [Scope](#1-scope)
2. [Public API](#2-public-api)
3. [Guarantees](#3-guarantees)
4. [Benchmarks](#4-benchmarks)
5. [Instruction sets](#5-instruction-sets)
6. [Memory](#6-memory)
7. [Dictionaries](#7-dictionaries)
8. [Repository layout and tests](#8-repository-layout-and-tests)
9. [What the caller provides](#9-what-the-caller-provides)
10. [Versioning](#10-versioning)
11. [Encoder and decoder](#11-encoder-and-decoder)

## 1. Scope

simdlz compresses independent blocks of 1 to 65,536 bytes, optionally against a shared dictionary of up to 65,535
bytes. It targets data that is stored and read back in small pieces, where each piece must be readable on its own.

The following are out of scope for 0.1:

- blocks over 65,536 bytes, and matches that cross a block boundary;
- streaming. The frame header holds the content size, so a streaming encoder needs a new frame version;
- entropy coding, and the ZXC block types that use it;
- byte compatibility with ZXC, LZ4 or any other format;
- `no_std`, big-endian targets, AVX-512 and SVE.

## 2. Public API

Everything public is in this section. The signatures are in the API documentation (`cargo doc --open`).

| Item | Role |
|---|---|
| `Compressor` | Compresses blocks, with or without a dictionary |
| `Decompressor` | Decompresses blocks written without a dictionary |
| `DictDecompressor` | Decompresses blocks written with the dictionary it is bound to |
| `EncoderDict` | Dictionary bytes with a match index, for compression |
| `Dict` | Dictionary bytes, for decompression |
| `train_dictionary`, `train_dictionary_with`, `train_encoder_dictionary`, `train_encoder_dictionary_with`, `TrainParams` | Dictionary training |
| `block` | One-call functions without a dictionary |
| `frame` | Container of blocks (feature `frame`) |
| `Isa` | Instruction-set detection and selection |
| `Level` | Encoder configuration. `Default` is the only variant in 0.1 |
| `Error` | Every error the crate returns |
| `MAX_BLOCK_SIZE`, `MAX_DICT_SIZE` | Limits |
| `max_compressed_len`, `compressed_buffer_len`, `decompressed_buffer_len` | Buffer sizes |

**Contexts.** The three compressor and decompressor types own their scratch memory, so repeated calls do not allocate.
Use one per thread. The functions in `block` create a context on every call, which is simpler but slower.

**Two kinds of output.** `_into` methods write to a slice. `_append` methods append to a `Vec<u8>` without clearing
it, and reserve the memory they need. `DictDecompressor::decompress_block_ref` returns a reference to the context's
own buffer and so avoids a copy.

**The caller supplies both lengths.** A block stores neither its compressed nor its decompressed length, because
containers usually know them already. Passing a wrong one is an error.

**Buffer sizes.** The functions return the following values today. Call them instead of relying on the numbers, which
may change.

| Function | Value | Meaning |
|---|---|---|
| `max_compressed_len(n)` | `n + 2` | The longest block for `n` input bytes |
| `compressed_buffer_len(n)` | `n + 136` | The encoder can work directly in the destination |
| `decompressed_buffer_len(n)` | `n + 192` | The decoder can work directly in the destination at full speed |

Smaller destinations also work, as long as the result fits. Padding only affects speed.

**Argument checks.** Decompression checks `raw_len` first (`EmptyInput`, `InputTooLarge`), then the size of the
destination (`OutputTooSmall`). Empty input is an error for a block; a frame represents empty content with no blocks.

## 3. Guarantees

The tests refer to these guarantees by number.

| # | Guarantee | Details |
|---|---|---|
| G1 | **No panics** | No public call panics, for any arguments and any input. Invalid sizes, parameters and data are returned as errors |
| G2 | **No hidden state** | The crate reads no environment variables, starts no threads, does no I/O and keeps no mutable global state |
| G3 | **Exact output** | Decompression yields exactly the requested number of bytes, or an error. It never writes outside the destination. Bytes of the destination past the output, and the whole destination after an error, are unspecified. The `_append` methods leave the contents of the `Vec` unchanged on error |
| G4 | **Deterministic output** | For one version of the crate, a block depends only on the input, the dictionary (its bytes and match index) and the level. It does not depend on the CPU, the platform, the thread or earlier calls |
| G5 | **Compatible decoding** | Every release decodes every version 1 block and frame written by an earlier release. This starts with 0.1.0 (§10) |
| G6 | **Bounded memory** | `memory_bytes()` reports the heap memory of each context and dictionary. Scratch memory grows to the largest block seen and is limited by `MAX_BLOCK_SIZE`. After `reserve(n)`, calls for blocks of up to `n` bytes do not allocate, except that `_append` may grow the caller's `Vec` |
| G7 | **Decoding is not an integrity check** | A damaged block can decode to wrong bytes without an error. Use the frame's checksum, or your own |
| G8 | **Documented `unsafe`** | `unsafe` code is limited to the encoder, the decoder, the SIMD kernels and the code that calls them. Every `unsafe` block has a `// SAFETY:` comment |

## 4. Benchmarks

`simdlz-bench` compares simdlz with three C libraries: LZ4 1.10 at level 1, zstd at level 1 and ZXC at level 3, each
writing its own format. It uses only the public API of simdlz. It needs a C compiler and is not published.

**Data.** It reads six files from the directory named by `SIMDLZ_DATA`:

- `silesia/dickens`, `silesia/xml`, `silesia/nci`, `silesia/osdb` and `silesia/samba`, from the
  [Silesia corpus](https://sun.aei.polsl.pl/~sdeor/index.php?page=silesia);
- `gh.jsonl`, the first 8 MiB of the uncompressed [GH Archive](https://www.gharchive.org/) file for the hour
  `2024-01-01-12`.

```sh
mkdir -p data/silesia
curl -fL -o silesia.zip https://sun.aei.polsl.pl/~sdeor/corpus/silesia.zip
unzip silesia.zip dickens nci osdb samba xml -d data/silesia
curl -fL https://data.gharchive.org/2024-01-01-12.json.gz | gunzip | head -c 8388608 > data/gh.jsonl
```

**Running it.**

```sh
SIMDLZ_DATA=data cargo run -p simdlz-bench --release                  # 4 KiB blocks, 31 passes
SIMDLZ_DATA=data cargo run -p simdlz-bench --release -- 65536 11      # block size, passes
```

The workspace's release profile uses fat LTO and one codegen unit. For each data set and codec, and then as a geometric
mean over the data sets, it prints the compressed size as a fraction of the input and the speed of compression and
decompression in MB/s. The figures in [BENCHMARKS.md](BENCHMARKS.md) come from one run of each block size on each
machine, with 31 passes for 4 KiB blocks and 11 for 1, 16 and 64 KiB.

**Method.** Of the first 8 MiB of each file, 4 MiB train the dictionaries and the rest is the test data, cut into
independent blocks. Every block of every codec is first decompressed and compared with its input. Then come the timed
passes. Each one compresses and then decompresses all blocks with each codec in turn, starting with a different codec
every time. The first pass is discarded, and each figure is the median of the others. Everything runs on one thread.

**Codecs.** Dictionaries hold at most 65,535 bytes.

| Rows | Library calls | Dictionary |
|---|---|---|
| `simdlz` | `Compressor`, `Decompressor::decompress_block_into` | none |
| `simdlz+dict` | `Compressor`, `DictDecompressor::decompress_block_ref` | simdlz's trainer |
| `lz4` | `LZ4_compress_fast_extState`, `LZ4_decompress_safe` | none |
| `lz4+dict` | The stream interface with an attached dictionary; `LZ4_decompress_safe_usingDict`, writing directly behind a copy of the dictionary | The content of one from zstd's builder, since LZ4 has no trainer |
| `zstd`, `zstd+dict` | Contexts that are reused, one frame per block, without the content size and dictionary ID | zstd's builder |
| `zxc`, `zxc+dict` | The block interface, without checksums | ZXC's trainer |

**With a dictionary, both decode in place.** `simdlz+dict` and `lz4+dict` write each block directly behind a copy of the
dictionary and do not copy it out. This is the layout that `lz4.h` recommends for speed and the one that
`DictDecompressor` keeps (§6). A caller who needs the bytes elsewhere pays for a copy with either. Every other row writes
to the caller's buffer.

## 5. Instruction sets

| Level | Target | Required CPU features |
|---|---|---|
| `Scalar` | all | none |
| `Neon` | AArch64 | Advanced SIMD |
| `Sse42` | x86-64 | SSE4.2, POPCNT |
| `Avx2` | x86-64 | AVX2, BMI1, BMI2, LZCNT |

The level is chosen once, when a context is created: `new` picks the best one available, and `with_isa` takes the
caller's choice.

**One algorithm for all levels.** The encoder and decoder are generic Rust code over a small set of primitives, such
as a 32-byte copy or a comparison of two byte strings. The code is compiled once per level, with that level's CPU
features enabled, so the primitives are inlined. A context calls it through one function pointer per block.

**The scalar code defines the output.** All levels make the same decisions, so they write the same bytes. A few loops
are arranged differently on AArch64 and x86-64, because the compiler does better with one form or the other; this does
not affect the output either.

**Testing.** CI runs the test suite on x86-64 Linux with AVX2, AArch64 Linux and AArch64 macOS, and most of it on 32-bit
x86 Linux, which uses the scalar code. The tests compare every level that the CPU supports with the scalar code.

**Measured speed.** NEON (Apple M3 Pro) and SSE4.2 (Intel i7-3667U, Ivy Bridge) have been measured against LZ4; the
[BENCHMARKS.md](BENCHMARKS.md) has the results. The speed of the AVX2 kernels has not been measured.

**What SIMD contributes.** Vector instructions matter most in decompression without a dictionary, where one shuffle adds
the extras of a group to its four tokens and so gives eight lengths (§11). Elsewhere, most of the speed comes from the
algorithm and the memory layout. This is the speed of the NEON level relative to the scalar code on an Apple M3 Pro, for
4 KiB blocks. SSE4.2 has not been compared with the scalar code in the current block format.

| | Compression | Decompression |
|---|---|---|
| Without a dictionary | 0.98x | 2.1x |
| With a 64 KiB dictionary | 0.95x | 1.1x |

## 6. Memory

| Object | Holds | Size |
|---|---|---|
| `Compressor` | Hash table of 2, 8 or 16 KiB (§11), and buffers sized for the largest block | 15,210 bytes for 4 KiB blocks; 125,802 bytes for 64 KiB blocks |
| `EncoderDict` | Dictionary bytes, and a match index of 64 KiB | 131,135 bytes for a 65,535-byte dictionary |
| `Dict` | Dictionary bytes | The dictionary's length |
| `Decompressor` | Buffer for run-length encoded literals | Empty until needed, then about the length of the largest block |
| `DictDecompressor` | Dictionary bytes, one block and working room | 74,207 bytes for 4 KiB blocks and a 65,535-byte dictionary; 197,087 bytes for 64 KiB blocks |

These are the values of `memory_bytes()` after `reserve`. `DictDecompressor` includes the buffer for run-length encoded
literals.

**`DictDecompressor` copies the dictionary.** The decoder is fastest when the dictionary sits directly before the
output in memory, because a match can then be copied without checking which of the two it starts in. Each context
therefore owns a buffer laid out as `[dictionary | block | working room]`. The copy happens in `new` and `rebind`, and
never while decoding a block.

**Alignment.** The block starts 32 bytes after a 64-byte boundary, so a 32-byte copy that begins in the last 32 bytes
of the dictionary never crosses a cache line. On Apple M-series CPUs, copies that cross one at this point were about
ten times slower. The placement makes no difference on Intel Ivy Bridge.

## 7. Dictionaries

```
samples ── train_dictionary ──> dictionary bytes ──┬── EncoderDict::new ──> compress
                                                   └── Dict::new ─────────> decompress
```

A dictionary is plain bytes, and any bytes are valid. The crate does not assign identifiers to dictionaries. The frame
format stores one, derived from a hash of the bytes.

`EncoderDict` and `Dict` are immutable and can be shared between threads.

**Training.** The trainer splits the samples into segments and selects those with the most frequently repeated byte
sequences. By default, segments are 1,024 bytes long, sequences are 7 bytes long, and every second position is
counted; `TrainParams` changes these values. On the benchmark data, compression with these dictionaries is within 0.2%
of the ratio achieved with zstd's dictionary builder, and training takes about a tenth of the time (13 ms instead of
136 ms for 4 MiB of samples).

**Two ways to build the match index.** The encoder finds matches in the dictionary through an index with one entry
per hash value. When several positions in the dictionary share a hash value, one of them has to be chosen:

| Function | How it chooses | Compressed size on the benchmark data |
|---|---|---|
| `train_encoder_dictionary` | Replays the samples and keeps the position that gives the longest matches | 0.361 of the original |
| `EncoderDict::new` | Uses the dictionary bytes alone and keeps the position whose content is repeated most often | 0.364 of the original |

The first gives slightly smaller output but needs the samples. The second takes about 2 ms and needs only the
dictionary. The choice affects only which matches the encoder finds: a decoder needs just the dictionary bytes, however
the index was built.

**Saving an index.** `EncoderDict::to_bytes` stores the dictionary with its index, so that an index built from samples
can be reloaded without them. The stored form has a version and a checksum. Loading also validates every index entry,
so damaged or hostile data results in an error and cannot make the encoder read out of bounds.

## 8. Repository layout and tests

| Path | Contents |
|---|---|
| `simdlz/src/lib.rs` | Public API: contexts, errors, `Isa` |
| `simdlz/src/dict.rs`, `simdlz/src/train.rs` | Dictionaries, their index and their saved form; training |
| `simdlz/src/format.rs` | Block layout: constants, header and section parsing |
| `simdlz/src/enc/`, `simdlz/src/dec/` | Encoder and decoder |
| `simdlz/src/simd/` | Primitives for each instruction set, detection and dispatch |
| `simdlz/src/frame.rs` | Frame format (feature `frame`) |
| `simdlz/tests/` | Integration tests and [golden vectors](simdlz/tests/golden/README.md) |
| `simdlz-bench/` | Benchmarks; not published |
| `tools/golden-gen/` | Generator for the golden vectors, which it takes from the crate and checks with the model decoder; not published |

The crate depends only on `xxhash-rust`, for the checksums of frames and saved encoder dictionaries. The C libraries
are dependencies of `simdlz-bench` alone.

The tests cover:

- round trips, and golden vectors that pin the format and the encoder's output;
- identical results on every instruction set;
- truncated and corrupted input to every decoder, with guard bytes around the output;
- a comparison of the decoders with a simple model decoder;
- memory use, buffer sizes and the public API.

```sh
cargo test -p simdlz --release --features frame
```

Some tests need access to internals, which a compiler flag exposes. It is a flag and not a Cargo feature so that a
dependent crate cannot turn it on. What it exposes is not covered by semantic versioning.

```sh
RUSTFLAGS="--cfg simdlz_internal" cargo test -p simdlz --release --features frame
```

## 9. What the caller provides

simdlz only encodes and decodes blocks. Unless you use the frame format, your application is responsible for:

- storing the compressed and decompressed length of each block;
- detecting damaged data, for example with a checksum;
- recording which dictionary a block was written with.

A block that would not shrink is stored uncompressed with a 2-byte header. If your container can mark data as
uncompressed itself, it can avoid that overhead.

## 10. Versioning

| Item | Policy |
|---|---|
| API | Semantic versioning. Before 1.0, a breaking change raises the minor version. `Isa`, `Level` and `Error` are `#[non_exhaustive]`, so new variants are not breaking changes |
| Block and frame formats | Until 0.1.0 is released, the formats can change without a new version number, and data written by one commit may be unreadable to another. Version 1 is frozen from that release on. Any change to the bytes gets a new block tag or frame version, which older decoders reject |
| Encoder output | May change between releases, and the [changelog](CHANGELOG.md) says when it does. The new output is still valid version 1 data |
| Saved encoder dictionaries | They have their own version. A release either loads an older version or returns an error. The dictionary bytes can be recovered from any version |
| Minimum Rust version | 1.95, raised only in a minor release. The decoder uses `core::hint::cold_path`, which that version stabilised |

## 11. Encoder and decoder

A *sequence* is a run of literals (bytes copied from the block) followed by a match (a copy of earlier output or of the
dictionary, at a given offset). A *token* is a byte that holds both lengths of a sequence. Lengths that do not fit are
continued in the *extras*. [FORMAT.md](FORMAT.md#14-sequence-block) defines the layout.

**Why the sections are separate.** An LZ4 sequence holds its token, literals, offset and any extra length bytes in one
piece of variable size, so the position of the next token depends on the lengths of this one. In a simdlz block, tokens
and offsets are in groups of a fixed size behind the literals and the extras. The next group is always at a known
position, and the four tokens of a group can be loaded together.

**Finding matches.** The encoder makes one pass over the block, in one of two loops. Without a dictionary, it hashes 5
bytes at each position and looks in a table of earlier positions in the block. With a dictionary, it also looks in the
dictionary's index, by a hash of 6 bytes, and takes the longer of the two matches; one multiplication gives both hashes.
Index entries hold 16 more bits of the hash, so most false candidates are rejected without reading the dictionary. After
repeated misses the encoder starts to skip positions, which keeps it fast on data that does not compress. It skips
sooner without a dictionary.

**Small state.** The table for positions in the block is cleared for every block, so it is small for short ones: 1,024
entries of 2 bytes for blocks of up to 1 KiB, 4,096 up to 4 KiB, and 8,192 above. The dictionary index is read-only and
shared by all threads.

**Short distances.** Matches may start at any distance from 1, so a run or a short repeating pattern becomes one match.
The decoder builds the pattern in a register before it copies.

**Writing the block.** Literals are written as the encoder finds them, directly into the destination if it is large
enough. Literals with many repeated bytes are run-length encoded when that saves enough space. Offsets take 8, 12 or 16
bits each, the least that holds every offset of the block. If the result is not smaller than the input, the block is
stored uncompressed.

**Decoding without a dictionary** takes two steps. The first turns the tokens and extras of up to 128 groups (512
sequences) into lengths and adds them up. One shuffle per group moves the extras to the lengths that need them, so there
is no branch for each length. The step stops at a group with an extra of more than one byte, and that group is decoded
one sequence at a time. One comparison of the sums with the room left covers the whole batch. The second step copies.
All lengths are known by then, so a mispredicted branch in a copy does not hold up the parsing.

**Decoding with a dictionary** takes one step. A loop loads the four tokens of a group, then parses and copies its
sequences one after the other, with a branch for lengths that have extras. One check of the room covers all four
sequences, unless one of them has extras. Matches in the dictionary and in the block are copied in the same way, because
the dictionary lies directly before the output (§6).

Both copy in chunks of 16 or 32 bytes, which can run past the end of the data they are meant for. Instead of checking
each copy, the decoder checks that a batch has enough room behind it. The working room after the output exists for this
reason. At the end of the literals the over-read lands in the block's other sections; where those are too short, the
decoder copies exactly.

The room after the output depends on the call:

| Room | Used by | Behaviour |
|---|---|---|
| Own buffer | `DictDecompressor` with a dictionary | Decodes behind the dictionary in the context's buffer; `decompress_block_into` then copies the result out |
| Padded | `_append` methods, and destinations of at least `decompressed_buffer_len` | Decodes directly into the destination. It never reads memory it has not written, so the memory may be uninitialised |
| Exact | Shorter destinations | The same loop while there is room, then exact copies up to the end |

The exact form is slower than the padded one: it takes about 1.5x the time on an Apple M-series CPU, for 4 KiB blocks. A
`DictDecompressor` bound to an empty dictionary behaves like a `Decompressor`.
