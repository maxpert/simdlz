# simdlz design

This document describes what simdlz guarantees, how the code is organised and why the main choices were made. It is
meant for contributors and for users who want to know more than the API documentation says. The [README](README.md)
shows how to use the crate, and [FORMAT.md](FORMAT.md) specifies the bytes it writes.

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
- functions to compress or decompress a stream in pieces. The frame format is ready for them: a writer does not need the
  content size and can flush, and a reader needs one record at a time
  ([FORMAT.md](FORMAT.md#2-frame-v2-optional-crate-feature-frame) §2). `frame::compress` and `frame::decompress` work in
  memory;
- entropy coding, which makes blocks smaller but slower to decompress;
- compatibility with the formats of LZ4, zstd, ZXC or any other library;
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
containers usually know them already. If either is wrong, the sections of a coded block do not add up, which is an
error, except by chance. A block whose two lengths are equal is raw, and nothing in it can be checked.

**Buffer sizes.** These are the values in this version. Call the functions instead of relying on the numbers, which may
change.

| Function | Value | Meaning |
|---|---|---|
| `max_compressed_len(n)` | `n` | The longest block for `n` input bytes |
| `compressed_buffer_len(n)` | `n + 16` | The encoder can work directly in the destination |
| `decompressed_buffer_len(n)` | `n + 192` | The decoder can work directly in the destination at full speed |

Smaller destinations also work, as long as the result fits. Padding only affects speed.

**Argument checks.** Decompression checks `raw_len` first (`EmptyInput`, `InputTooLarge`), then the size of the
destination (`OutputTooSmall`). Empty input is an error for a block; a frame represents empty content with no blocks.

## 3. Guarantees

| # | Guarantee | Details |
|---|---|---|
| G1 | **No panics** | No public call panics, for any arguments and any input. Invalid sizes, parameters and data are returned as errors |
| G2 | **No hidden state** | The crate reads no environment variables, starts no threads, does no I/O and keeps no mutable global state |
| G3 | **Exact output** | Decompression yields exactly the requested number of bytes, or an error. It never writes outside the destination. Bytes of the destination past the output, and the whole destination after an error, are unspecified. The `_append` methods leave the contents of the `Vec` unchanged on error |
| G4 | **Deterministic output** | For one version of the crate, a block depends only on the input, the dictionary (its bytes and match index) and the level. It does not depend on the CPU, the platform, the thread or earlier calls |
| G5 | **Compatible decoding** | Every release decodes every block and frame written by an earlier release. This starts with 0.1.0 (§10) |
| G6 | **Bounded memory** | `memory_bytes()` reports the heap memory of each context and dictionary. Scratch memory grows to the largest block seen and is limited by `MAX_BLOCK_SIZE`. After `reserve(n)`, calls for blocks of up to `n` bytes do not allocate, with two exceptions: `_append` may grow the caller's `Vec`, and a `Compressor` allocates its window (§6) for the first block with a dictionary, or with a longer one than before |
| G7 | **Decoding is not an integrity check** | A damaged block can decode to wrong bytes without an error. Use a frame with checks, or a checksum of your own. The checks of a frame cover each block as it is stored. Without them, damage in a frame may go unnoticed too. They are XXH3 hashes, so they are no protection against an attacker |
| G8 | **Documented `unsafe`** | `unsafe` code is limited to the encoder, the decoder, the dictionary index, the SIMD kernels and the code that calls them. Training and the frame have none. Every `unsafe` block has a `// SAFETY:` comment |

## 4. Benchmarks

`simdlz-bench` compares simdlz with three C libraries: LZ4 1.10 at level 1, zstd 1.6 at level 1 and ZXC 1.1 at level 3,
each writing its own format. It uses only the public API of simdlz. Building it needs a C compiler.

**Data.** It reads thirteen files from the directory named by `SIMDLZ_DATA`, in two groups that each have their own
geometric means. The first group, on which the compressor's first
settings were chosen:

- `silesia/dickens`, `silesia/xml`, `silesia/nci`, `silesia/osdb` and `silesia/samba`, from the
  [Silesia corpus](https://sun.aei.polsl.pl/~sdeor/index.php?page=silesia);
- `gh.jsonl`, the first 8 MiB of the uncompressed [GH Archive](https://www.gharchive.org/) file for the hour
  `2024-01-01-12`.

The second group, added later:

- `silesia/mozilla`, `silesia/mr`, `silesia/ooffice`, `silesia/reymont`, `silesia/sao`, `silesia/webster` and
  `silesia/x-ray`, from the same corpus.

At most the first 8 MiB of each file are read; some files are shorter. Later changes to the compressor were measured on
all thirteen files.

```sh
mkdir -p data/silesia
curl -fL -o silesia.zip https://sun.aei.polsl.pl/~sdeor/corpus/silesia.zip
unzip silesia.zip -d data/silesia
curl -fL https://data.gharchive.org/2024-01-01-12.json.gz | gunzip | head -c 8388608 > data/gh.jsonl
```

**Running it.**

```sh
SIMDLZ_DATA=data cargo run -p simdlz-bench --release                  # 4 KiB blocks, 31 passes
SIMDLZ_DATA=data cargo run -p simdlz-bench --release -- 65536 11      # block size, passes
SIMDLZ_DATA=data cargo run -p simdlz-bench --release -- 1024 7 random # block size, passes, mode
```

For each data set and codec, and then as a geometric mean over each group (`MEAN-6` and `MEAN-7`), the benchmark prints
the compressed size as a fraction of the input and the speed of compression and decompression in MB/s. The workspace's
release profile uses fat LTO and one codegen unit.

**Modes.** They differ in decompression only:

| Mode | Order of the blocks | Output |
|---|---|---|
| `in-order`, the default | That of the file | With spare room behind the block |
| `random` | Random: another one in every pass, the same one for every codec and in every run | The same |
| `exact` | That of the file | A slice of exactly the block's length. Only codecs without a dictionary |

The figures in [BENCHMARKS.md](BENCHMARKS.md) are the means of two
runs of each block size on each machine, with 15 passes for 4 KiB blocks and 7 for 1, 16 and 64 KiB.

**Method.** Of the bytes read from each file, the first 4 MiB train the dictionaries and the rest is the test data, cut
into independent blocks. Every block of every codec is first decompressed and compared with its input. Then come the timed
passes. Each one goes through all thirteen files, and for each file compresses and then decompresses all blocks with each
codec in turn, starting with a different codec every time. Repeating one file at a time instead leaves part of its data in
the CPU caches, which made the fastest decompressors look up to 5% faster on the M3 Pro and LZ4 about 1%. One extra pass
comes first and is discarded, and each figure is the median of the others. Everything runs on one thread.

**Codecs.** Each library is called in the fastest way we found. Dictionaries hold at most 65,535 bytes, except that the
one for LZ4 has 65,536, because LZ4 has a faster loop for exactly that size.

| Rows | Library calls | Dictionary |
|---|---|---|
| `simdlz` | `Compressor`, `Decompressor::decompress_block_append` to a `Vec` that is cleared for each block; in the mode `exact`, `Decompressor::decompress_block_into` | none |
| `simdlz+dict` | `Compressor`, `DictDecompressor::decompress_block_ref` | simdlz's trainer |
| `lz4` | `LZ4_compress_fast_extState`, or `LZ4_compress_fast_extState_fastReset` for blocks of up to 1 KiB; `LZ4_decompress_safe` | none |
| `lz4+dict` | `LZ4_loadDictSlow` once; then, for each block, `LZ4_compress_fast_continue` with a copy of that stream, on a copy of the block directly behind the dictionary; `LZ4_decompress_safe_usingDict` | The content of one from zstd's builder, since LZ4 has no trainer |
| `zstd` | Contexts that are reused, one frame per block, without the content size and dictionary ID | none |
| `zstd+dict` | The same, with the dictionary loaded once; `ZSTD_decompress_usingDDict` with a dictionary made by `ZSTD_createDDict_byReference` | zstd's builder |
| `zxc`, `zxc+dict` | The block interface, without checksums | none; ZXC's trainer |

**Where the output goes.** `simdlz+dict`, `lz4+dict` and `zstd+dict` write each block directly behind a copy of the
dictionary, which is the fastest layout for all three (§6), and the time does not include copying it anywhere else.
Every other row writes to a separate output buffer, which is a `Vec` of its own for `simdlz` and one slice for the
others. `zxc+dict` does too, but ZXC first decodes into a buffer of its own and then copies the block, and it has no
call that avoids this.

**Copies when compressing.** The time of `lz4+dict` includes copying the 16 KiB hash table and the block. This is faster
than `LZ4_attach_dictionary`, which avoids both copies but has to look in two tables.

## 5. Instruction sets

| Level | Target | Required CPU features |
|---|---|---|
| `Scalar` | all | none |
| `Neon` | AArch64 | Advanced SIMD |
| `Sse42` | x86-64 | SSE4.2, POPCNT |
| `Avx2` | x86-64 | AVX2, BMI1, BMI2, LZCNT |

The level is chosen once, when a context is created: `new` picks the best one available, and `with_isa` takes the
caller's choice.

**One algorithm for all levels.** The encoder and decoder are generic Rust code over a small set of primitives:
copies of 16 and 32 bytes, and the unpacking of 12-bit offsets. The code is compiled once per level, with that level's CPU
features enabled, so the primitives are inlined. A context calls it through one function pointer per block.

**The scalar code defines the output.** All levels make the same decisions, so they write the same bytes. A few loops
are arranged differently on AArch64 and x86-64, because the compiler produces faster code for one form or the other.
This does not affect the output.

**Testing.** CI runs the test suite on x86-64 Linux with AVX2, AArch64 Linux and AArch64 macOS, and most of it on 32-bit
x86 Linux, which uses the scalar code. The tests compare every level that the CPU supports with the scalar code. The
tests of damaged blocks and of single ops also run with AddressSanitizer, and a small set of tests runs in Miri.

**Measured speed.** [BENCHMARKS.md](BENCHMARKS.md) has results for NEON (Apple M3 Pro) and SSE4.2 (Intel i7-3667U, Ivy
Bridge). The speed of the AVX2 kernels has not been measured.

**What SIMD contributes.** The decoder copies 16 and 32 bytes at a time, and the vector levels also unpack eight 12-bit
offsets with one shuffle. The scalar code makes the same copies in pieces of 8 bytes. Compression has no vector code
other than copies. The table gives the speed of the NEON level relative to the scalar code on an Apple M3 Pro, for
4 KiB blocks of the first six data sets (§4). There is no such measurement for SSE4.2 or AVX2.

| | Compression | Decompression |
|---|---|---|
| Without a dictionary | 1.0x | 1.4x |
| With a 64 KiB dictionary | 1.0x | 1.4x |

## 6. Memory

| Object | Holds | Size |
|---|---|---|
| `Compressor`, without a dictionary | Hash table of 2, 8 or 16 KiB, and buffers sized for the largest block | 18,056 bytes for 4 KiB blocks; 173,704 bytes for 64 KiB blocks |
| `Compressor`, with a dictionary | Hash table of 2, 16 or 32 KiB, the same buffers, a window (a copy of the dictionary, and room for one block), and 20 KiB for blocks of up to 1 KiB: a table and a log | 116,359 bytes for 4 KiB blocks and a 65,535-byte dictionary; 341,639 bytes for 64 KiB blocks |
| `EncoderDict` | Dictionary bytes, and match indexes of 16 and 32 KiB | 114,703 bytes for a 65,535-byte dictionary |
| `Dict` | Dictionary bytes | The dictionary's length |
| `Decompressor` | One block of up to 4 KiB and working room, for destinations without that room (§11) | Empty until needed, then at most 4,288 bytes |
| `DictDecompressor` | Dictionary bytes, one block and working room | 69,951 bytes for 4 KiB blocks and a 65,535-byte dictionary; 131,391 bytes for 64 KiB blocks |

These are the values of `memory_bytes()` after `reserve`, and with a dictionary after the first block that uses it.

**The window of a `Compressor`** (§11) is allocated for the first block with a dictionary, because `reserve` does not
know whether there will be one. It is replaced by a larger one if a longer dictionary or a larger block needs that. The
room for a block is rounded up to a power of two, so slowly growing blocks do not allocate each time. The table is
shared by blocks with and without a dictionary. With a dictionary it has 32 KiB if blocks of 16 KiB or more have been
seen or reserved, 16 KiB if the largest is over 1 KiB, and 2 KiB otherwise: blocks of up to 1 KiB with a dictionary have
a table of their own (§11).

The dictionary is copied when it differs from that of the last block that had one, and not for every block. To tell,
the `Compressor` keeps a reference to a small shared allocation of the `EncoderDict`, which identifies it. It does not
keep the dictionary alive.

**`DictDecompressor` copies the dictionary.** The decoder is fastest when the dictionary sits directly before the
output in memory: it is then output that came earlier, and a match is copied without asking which of the two it starts
in. Each context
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
counted; `TrainParams` changes these values. On the first six data sets of the benchmark, with 4 KiB blocks and indexes
from `EncoderDict::new`, the compressed size is within 0.3% of that with a dictionary from zstd's builder. Training takes
about an eighth of the time: 14 ms instead of 114 ms for 4 MiB of samples, on an Apple M3 Pro.

**Two ways to build the match indexes.** The encoder finds matches in the dictionary through an index with one entry per
hash value. There are two, of 2^14 entries for blocks of 16 KiB or more and of 2^13 for shorter ones (§11). When several
positions in the dictionary share a hash value, one of them has to be chosen:

| Function | How it chooses | Compressed size, same data and blocks |
|---|---|---|
| `train_encoder_dictionary` | Replays the samples and keeps the position that gives the longest matches | 0.372 of the original |
| `EncoderDict::new` | Uses the dictionary bytes alone and keeps the position whose content is repeated most often | 0.377 of the original |

The first gives slightly smaller output but needs the samples. The second needs only the dictionary, and takes about
3 to 7 ms on an Apple M3 Pro, depending on the data. The choice affects only which matches the encoder finds: a decoder
needs just the dictionary bytes, however the index was built.

Often neither gives a reason to prefer one position: nothing in the dictionary repeats, or no sample used it. Then a hash
of the slot number picks one of them. Taking the newest instead would leave the start of the dictionary without entries,
because most positions there have a newer one with the same hash value. The hash is fixed, so the same input gives the
same indexes on every platform.

**Saving the indexes.** `EncoderDict::to_bytes` stores the dictionary with both indexes, so that indexes built from
samples can be reloaded without them, and give the same blocks. The stored form has a version and a checksum. Loading
also validates every index entry, so damaged or hostile data results in an error and cannot make the encoder read out
of bounds.

## 8. Repository layout and tests

| Path | Contents |
|---|---|
| `simdlz/src/lib.rs` | Public API: contexts, errors, `Isa` |
| `simdlz/src/dict.rs`, `simdlz/src/train.rs` | Dictionaries, their index and their saved form; training |
| `simdlz/src/format.rs` | Block layout: header, tokens and their tables |
| `simdlz/src/enc/`, `simdlz/src/dec/` | Encoder and decoder |
| `simdlz/src/simd/` | Primitives for each instruction set, detection and dispatch |
| `simdlz/src/frame.rs` | Frame format (feature `frame`) |
| `simdlz/tests/` | Integration tests and [golden vectors](simdlz/tests/golden/README.md) |
| `simdlz-bench/` | Benchmarks (§4) |
| `tools/golden-gen/` | Generator for the golden vectors |

Only `simdlz` is published. It depends on `xxhash-rust` alone, for the hashes in frames and saved encoder dictionaries.
The C libraries are dependencies of `simdlz-bench`.

The tests cover:

- round trips, and golden vectors that pin the format and the encoder's output;
- identical results on every instruction set that the CPU supports;
- truncated and corrupted input to every decoder, with guard bytes around the output;
- agreement with a model decoder, a slow and simple one written from FORMAT.md that shares no code with the crate;
- memory use, buffer sizes and the public API.

Some tests need access to internals, which the compiler flag `--cfg simdlz_internal` exposes. It is a flag and not a
Cargo feature so that a dependent crate cannot turn it on. What it exposes is not covered by semantic versioning.

[CONTRIBUTING.md](CONTRIBUTING.md) has the commands for building and testing.

## 9. What the caller provides

simdlz only encodes and decodes blocks. Unless you use the frame format, your application is responsible for:

- storing the compressed and decompressed length of each block;
- detecting damaged data, for example with a checksum;
- recording which dictionary a block was written with.

A block that would shrink by 1/64 or less is stored uncompressed, without a header, so no block is longer than its
input.

## 10. Versioning

| Item | Policy |
|---|---|
| API | Semantic versioning. Before 1.0, a breaking change raises the minor version. `Isa`, `Level` and `Error` are `#[non_exhaustive]`, so new variants are not breaking changes |
| Block and frame formats | Until 0.1.0 is released, the formats can change without a new version number, and data written by one commit may be unreadable to another. They are frozen from that release on. Later kinds of blocks use an op count of 0, and any other change gets a new frame version. Older decoders reject both |
| Encoder output | May change between releases, and the [changelog](CHANGELOG.md) says when it does. Every release can read the new output |
| Saved encoder dictionaries | They have their own version. A release either loads an older version or returns an error. The dictionary bytes can be recovered from any version |
| Minimum Rust version | 1.95, for `core::hint::cold_path`. Raised only in a minor release |

## 11. Encoder and decoder

A coded block is a list of *ops*. An op copies up to 48 literals (bytes stored in the block) or up to 15 literals and
then a *match* of up to 32 bytes: a copy of earlier output or of the dictionary, at a given offset. A *token* is one byte
that stands for one op: how many literals, how long the match, and whether it has a new offset or the last one again.
[FORMAT.md](FORMAT.md#14-tokens) has the table. Longer runs and matches take several ops.

**Why this layout.** In LZ4, the lengths of a sequence decide where the next one starts, and long ones have extra
bytes. Decoders branch on both, and the branches are hard to predict. Here, every op is one byte, and the decoder does
the same for all of them, so the only branches are those of its loops and of checks that never fail in a valid block.
Tokens, literals and offsets are in sections of their own, so each is read in sequence. The offsets are stored backwards
from the tokens, so that the decoder finds the start of all sections from the op count.

**Why a match is not longer than its offset.** One 32-byte copy, which loads everything before it stores anything, is
then right for every match. A run or a short repeating pattern takes several ops, which mostly repeat the last offset
and cost one byte each.

**Finding matches.** The encoder makes one pass over the block, with one lookup at each position, in one of two loops:

- Without a dictionary, it hashes 5 bytes at each position and looks in a table of earlier positions in the block.
- With a dictionary, it copies the block directly behind the dictionary and searches both as one input, the *window*.
  The table starts as a copy of the dictionary's index. Positions in the block are entered there too, and replace those
  of the dictionary. The hash is of 6 bytes.

After repeated misses the encoder starts to skip positions, which keeps it fast on data that does not compress.

**Why one window.** With the dictionary elsewhere in memory, each candidate needs a test of which side it is on, and a
match can run from one into the other. Behind each other, the dictionary is only earlier input. Copying the block costs
less than that. The price of one table is a slightly larger result on some data, because a position in
the block can replace one in the dictionary that would have given a longer match.

**Positions of 16 bits.** The window has up to 131,071 bytes, but a table entry keeps only the low 16 bits of a
position, so that the table is small and quick to copy. Taken from the current position modulo 65,536, an entry always
gives a distance that an offset can hold. If the real distance is larger, the entry names a wrong position, which is
still inside the window; the bytes there are compared like those of any other candidate.

**Small state.** The table is filled again for every block, so it is small for short ones. Without a dictionary it has
1,024 entries of 2 bytes for blocks of up to 1 KiB, 4,096 up to 4 KiB, and 8,192 above. With one it has 8,192 for
blocks below 16 KiB, and 16,384 from there. The dictionary's indexes are read-only and shared by all threads; the
tables and the window belong to the `Compressor`.

**Undoing instead of copying.** For a block of up to 1 KiB, copying the index of 16 KiB takes a large part of the time. Such
blocks use a second table, which holds a copy of the small index all the time. The encoder logs each entry that it
replaces there, and puts the old ones back, newest first, when the search is over. The loop has one exit, and the block is
only written after that, so the table is restored whether the block fits its destination or not, and whether it is stored
compressed or not. No other kind of block uses this table, and it is filled anew when the dictionary changes. A block
enters each of its positions at most once, so the log needs one entry for each byte of the longest such block.

**Match lengths.** Bytes are compared eight at a time in ordinary registers, on every instruction set. Most matches are
short, and it takes longer to find the first difference in a vector register. A candidate is first tested for 4 equal
bytes. The next compare starts behind those, so that more matches end in it. On ARM, that was slower without a
dictionary, so there it starts at the first byte; the lengths found are the same. Before a match is extended backwards,
a test of one byte sorts out the many that do not extend.

**After a match.** With a dictionary, matches often follow directly on each other. The first position behind a match is
therefore looked up apart from the loop, with a branch of its own, which the CPU predicts better.

**Short distances.** When a match is longer than its distance, the encoder writes it in pieces. The first ones may be
literals, until the pattern is at least 5 bytes long, which is the shortest match that can have a new offset. Later pieces
can use a multiple of the distance.

**Writing the block.** The encoder writes literals as it finds them, directly into the destination if that has 16 bytes
more than the input. Tokens and offsets go to the scratch and are put behind the literals at the end. A table gives the
token for the literals and the length of a match. If there is none for both together, the literals get an op of their own.
Blocks of up to 4 KiB without a dictionary store their offsets in 12 bits, all others in 16. The block is stored
uncompressed unless that costs more than 1/64 of its size: a smaller saving is not worth the time to decode it.

**Decoding.** For each op, the decoder looks up the token in a table of 256 entries, copies 16 bytes of literals, then 32
bytes from the match, or from the literals if the op has more than 16, and advances by the real lengths. The next op
overwrites what was copied too much. The source of the second copy is chosen without a branch. The loop does four ops for
each check of the room that is left, and then single ops. Offsets of 12 bits are unpacked to 16 before the loop starts, so
both widths use the same one. A dictionary makes no difference to it either (§6).

**Checks.** An offset that reaches before the output or the dictionary is found before the copy. With a dictionary of
65,535 bytes no offset can, so the loop leaves that check out. An offset less than the length of its match only gives wrong
bytes, so the loop collects these errors and looks at them once, at the end. That the first match has a new offset is
tested before the loop. That the sections meet, and that they give exactly the length asked for, is one comparison at the
end. When any check fails, a slow pass over the ops finds out which error to return.

**Copying in chunks.** The copies can run up to 48 bytes past the start of an op. After the output, that room is the
working room of the buffer. After the literals, it is the rest of the block. Where there is too little of either, the
last ops are copied exactly, one by one.

The room after the output depends on the call:

| Room | Used by | Behaviour |
|---|---|---|
| Own buffer | `DictDecompressor` with a dictionary | Decodes behind the dictionary in the context's buffer; `decompress_block_into` then copies the result out |
| Padded | `Decompressor::decompress_block_append`, and destinations of at least `decompressed_buffer_len` | Decodes directly into the destination, which for `decompress_block_append` is the spare capacity of the `Vec`, as it is |
| Exact | Shorter destinations | Blocks of up to 4 KiB are decoded in the context's buffer and copied out. For longer ones, the same loop while there is room, then exact copies up to the end |

**Uninitialised memory.** The spare capacity of a `Vec` may never have been written. A copy of 32 bytes from a match
closer than that can then read uninitialised bytes, and write them behind the match. They are copied, but never influence
the result: the copies move them as `MaybeUninit`, which allows any bytes, and no branch, comparison or arithmetic
depends on a byte of the output. They are not in the result either. A match is not longer than its offset, so its own
bytes come from output that is complete, and each op writes all of its bytes, over what earlier copies left there. The
length of the `Vec` changes only when the whole block has been decoded and checked. A block that is stored uncompressed is
copied directly.

On an Apple M3 Pro, for 4 KiB blocks of the first six data sets, `decompress_block_append` is as fast as a padded slice.
The exact form takes about 1.2 times as long. A `DictDecompressor` bound to an empty dictionary uses the
padded or exact form, like a `Decompressor`.
