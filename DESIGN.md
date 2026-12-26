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
12. [Reading at any position](#12-reading-at-any-position)
13. [Compression on several threads](#13-compression-on-several-threads)
14. [Going on after damage](#14-going-on-after-damage)
15. [User data](#15-user-data)

## 1. Scope

simdlz compresses independent blocks of 1 byte to 1 MiB. Blocks of up to 65,536 bytes can use a shared dictionary of up
to 65,535 bytes. It targets data that is stored and read back in small pieces, where each piece must be readable on its
own.

The following are out of scope for 0.1:

- blocks over 1 MiB, blocks over 65,536 bytes with a dictionary, and matches that cross a block boundary, also in frames;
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
| `MultiDictDecompressor` | Decompresses blocks written with any dictionary, which is given with each block |
| `EncoderDict` | Dictionary bytes with a match index, for compression |
| `Dict` | Dictionary bytes, for decompression |
| `train_dictionary`, `train_dictionary_with`, `train_encoder_dictionary`, `train_encoder_dictionary_with`, `TrainParams` | Dictionary training |
| `block` | One-call functions without a dictionary |
| `frame` | Container of blocks (feature `frame`): `compress` and `decompress` in memory, with `FrameOptions` |
| `frame::Encoder`, `frame::Decoder` | Write and read a frame piece by piece, from slice to slice. `Progress`, `Status` and `FrameInfo` are what they return |
| `frame::Writer`, `frame::Reader` | The same, around a `std::io::Write` and a `std::io::Read` |
| `frame::ThreadedWriter`, `frame::Job` | A `Writer` on several threads, with the same output for the same block size. A `Job` is work for a thread of the caller (§13) |
| `frame::compress_into`, `frame::max_frame_len`, `frame::ParCompress` | `compress` on several threads, to a slice, with the same output for the same block size. `ParCompress` is for threads of the caller (§13) |
| `frame::Seekable`, `frame::SeekOptions` | Open frames: `open` with an index, `scan` without. `decompress_into` uses several threads, and `pieces` divides the content for threads of the caller (§12) |
| `frame::Cursor`, `frame::Piece` | Reads an open `Seekable` at any position. Also a `Read`, `BufRead` and `Seek`. One for each thread |
| `frame::ReadAt` | Where the frames are: memory, a `File`, or a type of the caller |
| `frame::Gap` | What is missing at a damaged part, from `Cursor::skip_damage` (§14) |
| `frame::UserData` | Data of the application in a frame. `add_user_data` of an `Encoder`, a `Writer` or a `ThreadedWriter` writes it; `Decoder::keep_user_data` with `take_user_data`, and `Seekable::user_data`, read it (§15) |
| `Isa` | Instruction-set detection and selection |
| `Level` | Encoder configuration. `Default` is the only variant in 0.1 |
| `Error` | Every error the crate returns |
| `MAX_BLOCK_SIZE`, `MAX_BLOCK_SIZE_WITH_DICT`, `MAX_DICT_SIZE` | Limits: 1 MiB, 65,536 and 65,535 bytes |
| `max_compressed_len`, `compressed_buffer_len`, `decompressed_buffer_len` | Buffer sizes |

**Contexts.** The compressor and decompressor types own their scratch memory, so repeated calls do not allocate.
Use one per thread. The functions in `block` create a context on every call, which is simpler but slower.

**Two kinds of output.** `_into` methods write to a slice. `_append` methods append to a `Vec<u8>` without clearing
it, and reserve the memory they need. The `decompress_block_ref` methods of `DictDecompressor` and
`MultiDictDecompressor` return a reference to the context's own buffer and so avoid a copy.

**The caller supplies both lengths.** A block stores neither its compressed nor its decompressed length, because
containers usually know them already. A wrong length is not always an error: it can change how the block is read, and
then give wrong bytes. A block whose two lengths are equal is raw, and nothing in it can be checked.

**Buffer sizes.** These are the values in this version. Call the functions instead of relying on the numbers, which may
change.

| Function | Value | Meaning |
|---|---|---|
| `max_compressed_len(n)` | `n`, and over 65,536 bytes 3 more for each part of 65,536 bytes | The longest block for `n` input bytes |
| `compressed_buffer_len(n)` | `max_compressed_len(n) + 16` | The encoder can work directly in the destination |
| `decompressed_buffer_len(n)` | `n + 192` | The decoder can work directly in the destination at full speed |
| `frame::Encoder::recommended_output_size(n)` | `n + 45` | The stream encoder writes blocks of `n` bytes, or parts of 65,536 bytes of longer ones, directly to the output |

Smaller destinations also work, as long as the result fits. Padding only affects speed.

**Argument checks.** Decompression checks `raw_len` first (`EmptyInput`, `InputTooLarge`), then the size of the
destination (`OutputTooSmall`). Empty input is an error for a block; a frame represents empty content with no blocks.

## 3. Guarantees

| # | Guarantee | Details |
|---|---|---|
| G1 | **No panics** | No public call panics, for any arguments and any input. Invalid sizes, parameters and data are returned as errors. A panic in code of the caller, such as a `ReadAt`, is passed on |
| G2 | **No hidden state** | The crate reads no environment variables, and keeps no mutable global state. `Seekable::decompress_into`, `frame::compress_into` and `ThreadedWriter` start threads, no more than the caller allows. They end before the function returns, or when the writer is finished or dropped. Nothing else starts any. The crate does no I/O, except through the reader, writer or `ReadAt` that the caller gives to a type of `frame` |
| G3 | **Exact output** | Decompression yields exactly the requested number of bytes, or an error. It never writes outside the destination. Bytes of the destination past the output, and the whole destination after an error, are unspecified. The `_append` methods leave the contents of the `Vec` unchanged on error |
| G4 | **Deterministic output** | For one version of the crate, a block depends only on the input, the dictionary (its bytes and match index) and the level. It does not depend on the CPU, the platform, the thread or earlier calls. A frame depends on the content, the options, the flushes and the dictionary, and not on the number of threads or on how the input is cut |
| G5 | **Compatible decoding** | Every release decodes every block and frame written by an earlier release. This starts with 0.1.0 (§10) |
| G6 | **Bounded memory** | `memory_bytes()` reports the heap memory of each context and dictionary. Scratch memory grows to the largest block seen, up to one of 65,536 bytes: a longer one needs no more. After `reserve(n)`, calls for blocks of up to `n` bytes do not allocate, with two exceptions: `_append` may grow the caller's `Vec`, and a `Compressor` allocates a larger table for the first block with a dictionary, and 20 KiB for the first of up to 1 KiB (§6). An `Encoder` or a `Decoder` holds at most `max_memory(block size)` bytes at any time, whatever the length of the content and whatever a frame claims. The same goes for `ThreadedWriter` and `ParCompress`, whose `max_memory` also takes the number of threads. An index adds at most `Encoder::INDEX_MEMORY` to each of them. `SeekOptions::max_points` limits a `Seekable` (§12). User data has a limit that the caller sets, for writing and for reading (§15) |
| G7 | **Decoding is not an integrity check** | A damaged block can decode to wrong bytes without an error. Use a frame with checks, or a checksum of your own. The checks of a frame cover each record as it is stored. Without them, damage in a frame may go unnoticed too. They are XXH3 hashes, so they are no protection against an attacker |
| G8 | **Documented `unsafe`** | `unsafe` code is limited to the encoder, the decoder, the dictionary index, the SIMD kernels and the code that calls them. Training has none. The frame has it in one place, which gives each piece of the output to one thread. Every `unsafe` block has a `// SAFETY:` comment |

## 4. Benchmarks

See [BENCHMARKS.md](BENCHMARKS.md#running-the-benchmark).

## 5. Instruction sets

| Level | Target | Required CPU features |
|---|---|---|
| `Scalar` | all | none |
| `Neon` | AArch64 | Advanced SIMD |
| `Sse42` | x86-64 | SSE4.2, POPCNT |
| `Avx2` | x86-64 | AVX2, BMI1, BMI2, LZCNT |

The level is chosen once, when a context is created: `new` picks the best one available, and `with_isa` takes the
caller's choice.

**One algorithm for all levels.** The encoder and decoder are generic Rust code over a small set of primitives: copies
of 16 and 32 bytes, and the unpacking of 12-bit offsets. The code is compiled once per level, with that level's CPU
features enabled, so the primitives are inlined. A context calls it through one function pointer per block.

**The scalar code defines the output.** All levels make the same decisions, so they write the same bytes. A few loops
are arranged differently on AArch64 and x86-64, because the compiler produces faster code for one form or the other.
This does not affect the output.

**Testing.** CI runs the test suite on x86-64 Linux with AVX2, AArch64 Linux and AArch64 macOS, and most of it on 32-bit
x86 Linux, which uses the scalar code. The tests compare every level that the CPU supports with the scalar code. The
tests of damaged blocks and of single ops, and most tests of frames, also run with AddressSanitizer. A small set of
tests runs in Miri.

**What SIMD contributes.** The decoder copies 16 and 32 bytes at a time, and the vector levels also unpack eight 12-bit
offsets with one shuffle. The scalar code makes the same copies in pieces of 8 bytes. Compression has no vector code
other than copies. The speed of the vector levels relative to the scalar code has not been measured for the present format.

## 6. Memory

| Object | Holds | Size |
|---|---|---|
| `Compressor`, without a dictionary | Hash table of 2, 8 or 16 KiB, room for the tokens of the largest block (3/8 of its length), and for destinations without working room (§11) one block | 9,744 bytes for 4 KiB blocks, and 4,112 more with that block; 40,976 bytes for blocks of 64 KiB and more, and 65,552 more |
| `Compressor`, with a dictionary | Hash table of 2, 16 or 32 KiB, the same room, and once there was a block of up to 1 KiB, 20 KiB for those: a table and a log. No dictionary | 17,936 bytes for 4 KiB blocks, whatever the dictionary is; 57,360 bytes for 64 KiB blocks; 20,480 more for short blocks, and one block as above |
| `EncoderDict` | Dictionary bytes with 32 bytes behind them, and match indexes of 16 and 32 KiB | 114,735 bytes for a 65,535-byte dictionary |
| `Dict` | Dictionary bytes | The dictionary's length and two counters |
| `Decompressor` | One block of up to 4 KiB and working room, for destinations without that room (§11) | Empty until needed, then at most 4,288 bytes |
| `DictDecompressor` | Dictionary bytes, one block and working room | 69,951 bytes for 4 KiB blocks and a 65,535-byte dictionary; 131,391 bytes for 64 KiB blocks |
| `MultiDictDecompressor` | One block and working room. No dictionary | 4,448 bytes for 4 KiB blocks; 65,888 bytes for 64 KiB blocks |
| `frame::Encoder` | A `Compressor`, one compressed record, and one block of content or 128 KiB: what waits, and the 64 KiB before it in the block | 17,981 bytes for 4 KiB blocks; 172,093 bytes for 64 KiB blocks; 237,629 bytes for all longer ones. With a dictionary 46,653 and 208,957 bytes. The record needs no memory if each call has room for `recommended_output_size` |
| `frame::Decoder` | One record, and one decompressed block or 128 KiB of it, with working room. No dictionary | 8,428 bytes for 4 KiB blocks; 131,308 bytes for 64 KiB blocks; 196,844 bytes for all longer ones |
| `frame::Encoder` with an index | Its table of points, on top | 1,024 bytes for up to 4 MiB of content, then up to twice what the points need, and at most 65,536 bytes |
| `frame::ThreadedWriter` | A `Compressor` for each thread, and two batches: one block, or 64 KiB of content if that is more, and its records (§13) | For 4 threads 1,231,600 bytes with 64 KiB blocks, 4,377,496 with 256 KiB and 16,961,080 with 1 MiB. With a dictionary 1,379,056 bytes for 64 KiB blocks |
| `frame::ParCompress` | The same, without the content | For 4 threads 705,872 bytes with 64 KiB blocks, 2,278,904 with 256 KiB and 8,571,032 with 1 MiB. With a dictionary 853,328 bytes for 64 KiB blocks |
| `frame::Seekable` | 24 bytes for each point, 64 for each joined frame, and 24 for each frame with user data | 98,560 bytes for 256 MiB in one frame |
| `frame::Cursor` | One decompressed block, or 128 KiB of it, with working room. For a file also one record, or 32 KiB if that is more. No dictionary: it is read where it is | In memory 65,760 bytes for 64 KiB blocks and 131,296 bytes for longer ones, and up to 65,549 more for a file |
| User data that waits in an `Encoder` or a `ThreadedWriter` | On top, from the first entry on | The limit in `FrameOptions::user_data` |
| User data that waits in a `Decoder` | The data, and 132 bytes for each entry, on top | Up to the limit in `keep_user_data` |

These are the values of `memory_bytes()`. `reserve` allocates the block for short destinations too; without `reserve`,
the first such destination does. Of the frames, only `compress_into` on one thread can need it, for an `out` that is
hardly longer than the frame. For streams they are the values of `max_memory`, which is the most that is allocated at
any time: when a buffer grows, the old one is freed first. `Writer` and `Reader` add nothing. `EncoderDict` and `Dict`
are shared by their clones, so streams with the same dictionary have one copy of it.

**Why a stream needs no more than this for a block of 1 MiB.** A match goes back 65,535 bytes at most. So an encoder
keeps the 64 KiB before the part that it collects, and a decoder the 64 KiB before the part that it returns. Neither
holds a block. The table has the size for the block, also if flushes divide it.

**A `Compressor` has no copy of the dictionary.** It reads it in the `EncoderDict` (§11), so a change of dictionary
costs nothing. The table is shared by blocks with and without a dictionary. With a dictionary it has 32 KiB if blocks of
16 KiB or more have been seen or reserved, 16 KiB if the largest is over 1 KiB, and 2 KiB otherwise: blocks of up to 1
KiB with a dictionary have a table of their own (§11). It is allocated for the first block with a dictionary, because
`reserve` does not know whether there will be one.

**`DictDecompressor` copies the dictionary.** The decoder is fastest when the dictionary sits directly before the output
in memory: it is then output that came earlier, and a match is copied without asking which of the two it starts in. Each
context therefore owns a buffer laid out as `[dictionary | block | working room]`. The copy happens in `new` and
`rebind`, and again when a block is larger than any before it. Call `reserve` first to avoid that.

**`MultiDictDecompressor` reads the dictionary where it is.** An offset that reaches before the output is turned into a
place in the dictionary, which costs an addition, a comparison and a selection for each op, and no branch. A copy of 32
bytes that starts in the last 31 bytes of the dictionary reads past its end. It is made from a place that has the last
32 bytes of the dictionary directly before the start of the output:

- In the context's own buffer, `[last 32 bytes of the dictionary | block | working room]`, that is the buffer itself.
- `decompress_block_append` writes into a `Vec`, where nothing can be put before the output. It keeps a second copy of
  the first 32 bytes of the output on the stack, behind the last 32 bytes of the dictionary. That costs one more
  comparison and selection for each op.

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
sequences. By default, segments are 1,024 bytes long, sequences are 7 bytes long, and every second position is counted;
`TrainParams` changes these values. On the first six files of the benchmark, with 4 KiB blocks and indexes from
`EncoderDict::new`, the compressed size was within 0.3% of that with a dictionary from zstd's builder. The block format has
changed slightly since. Training takes
about an eighth of the time: 14 ms instead of 114 ms for 4 MiB of samples, on an Apple M3 Pro.

**Two ways to build the match indexes.** The encoder finds matches in the dictionary through an index with one entry per
hash value. There are two, of 2^14 entries for blocks of 16 KiB or more and of 2^13 for shorter ones (§11). When several
positions in the dictionary share a hash value, one of them has to be chosen:

| Function | How it chooses |
|---|---|
| `train_encoder_dictionary` | Replays the samples and keeps the position that gives the longest matches |
| `EncoderDict::new` | Uses the dictionary bytes alone and keeps the position whose content is repeated most often |

The first gives slightly smaller output but needs the samples. The second needs only the dictionary, and takes about
3 to 7 ms on an Apple M3 Pro, depending on the data. The choice affects only which matches the encoder finds: a decoder
needs just the dictionary bytes, however the index was built.

Often neither gives a reason to prefer one position: nothing in the dictionary repeats, or no sample used it. Then a
hash of the slot number picks one of them. Taking the newest instead would leave the start of the dictionary without
entries, because most positions there have a newer one with the same hash value. The hash is fixed, so the same input
gives the same indexes on every platform.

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
| `simdlz/src/frame.rs` | Frame format, and the functions that work in memory (feature `frame`) |
| `simdlz/src/frame/` | Streams: `Encoder`, `Decoder`, `Writer` and `Reader`. The index, `Seekable`, `Cursor` and `ReadAt`. `ThreadedWriter` and `ParCompress`. User data (`own.rs`), and going on after damage (`skip.rs`) |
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

A block that would shrink by 1/64 or less is stored uncompressed, without a header, so no block of up to 65,536 bytes is
longer than its input. In a longer one this goes for each part, which has 3 bytes in front.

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
then a *match* of up to 32 bytes, or up to 65,536 with a second byte: a copy of earlier output or of the dictionary, at
a given offset. A *token* is one byte that stands for one op: how many literals, how long the match, and whether it has
a new offset or the last one again. [FORMAT.md](FORMAT.md#14-tokens) has the table. Longer runs of literals, and most
matches of 33 to 96 bytes, take several ops.

**Why this layout.** In LZ4, the lengths of a sequence decide where the next one starts, and long ones have extra bytes.
Decoders branch on both, and the branches are hard to predict. Here, nearly every op is one byte, and the decoder does
the same for all of them, so the only branches are those of its loops, of long matches, and of checks that never fail in
a valid block. Tokens, literals and offsets are in sections of their own, so each is read in sequence. The offsets are
stored backwards from the tokens, so that the decoder finds the start of all sections from the op count.

**Why a match is not longer than its offset.** One 32-byte copy, which loads everything before it stores anything, is
then right for every match. A run or a short repeating pattern takes several ops, which mostly repeat the last offset
and cost one byte each.

**Long matches.** Three of the 256 tokens have a byte with the length behind them. The encoder uses them from 97 bytes
on, where a match would take four ops or more. The decoder leaves its loop of four ops for them, and copies 32 bytes at
a time. Their offset is at least 32, so that this is right also if the match repeats itself.

**Finding matches.** The encoder makes one pass over the block, with one lookup at each position, in one of three loops:

- Without a dictionary, it hashes 5 bytes at each position and looks in a table of earlier positions in the block.
- For blocks over 65,536 bytes, it does the same for one part after another, and also finds matches in the parts before.
- With a dictionary, the table starts as a copy of the dictionary's index. Positions in the block are entered there too,
  and replace those of the dictionary. The hash is of 6 bytes.

After repeated misses the encoder starts to skip positions, which keeps it fast on data that does not compress.

**The dictionary stays where it is.** A match that starts in the dictionary ends there, and one in the block does not
extend back into the dictionary. So each of the two is compared with one piece of memory, and no block has to be copied
behind the dictionary. The price of one table is a slightly larger result on some data, because a position in the block
can replace one in the dictionary that would have given a longer match.

**Positions of 16 bits.** A table entry has 16 bits, so that the table is small and quick to copy. In a block they are
the position itself. Those of the dictionary count so that it ends at 65,536. An entry that is not less than the current
position is in the dictionary. One that is less is taken for a position in the block: if it was meant for the
dictionary, the distance would be more than an offset can hold. The bytes there are compared like those of any other
candidate.

**Blocks over 65,536 bytes** are a row of parts of that size, and each part is written like a block of its own
([FORMAT.md](FORMAT.md#110-long-blocks) §1.10). So the encoder needs no more memory for them, and `n_ops` and the
positions keep their 16 bits. The positions count from the start of a window of 64 KiB. When the search comes to its
end, the window moves on by 16 KiB, and that is subtracted from all entries of the table. So the encoder finds matches
48 to 64 KiB back.

**Parts of any length.** A flush in a stream ends a part early. The next part goes on with the same table, window and
steps, as if there had been no flush, but no match goes over it. This works for blocks of any size. In one of up to
65,536 bytes the window never moves, and the table has the size for the whole block. No part goes over a multiple of
65,536 in its block, and the window starts at a multiple of 16 KiB. So the window never has to move behind the start of
a part, and the encoder checks that.

**Parts without matches.** Behind a part that saves less than 1/32, the search does not go back to small steps for every
match, only for one with few literals before it or of 12 bytes and more. Other matches make the steps a little smaller.
Behind a part that is stored raw, the search also starts with the steps that it ended with, up to a limit. This keeps
the speed on data that does not compress, and the first good match ends it.

**Small state.** The table is filled again for every block, so it is small for short ones. Without a dictionary it has
1,024 entries of 2 bytes for blocks of up to 1 KiB, 4,096 up to 4 KiB, and 8,192 above. With one it has 8,192 for
blocks below 16 KiB, and 16,384 from there. The dictionary's indexes are read-only and shared by all threads; the
tables belong to the `Compressor`.

**Undoing instead of copying.** For a block of up to 1 KiB, copying the index of 16 KiB takes a large part of the time.
Such blocks use a second table, which holds a copy of the small index all the time. The encoder logs each entry that it
replaces there, and puts the old ones back, newest first, when the search is over. The loop has one exit, and the block
is only written after that, so the table is restored whether the block fits its destination or not, and whether it is
stored compressed or not. No other kind of block uses this table, and it is filled by the first such block with a
dictionary. A block enters each of its positions at most once, so the log needs one entry for each byte of the longest
such block.

**Match lengths.** Bytes are compared eight at a time in ordinary registers, on every instruction set. Most matches are
short, and it takes longer to find the first difference in a vector register. A candidate is first tested for 4 equal
bytes. The next compare starts behind those, so that more matches end in it. On ARM, that was slower without a
dictionary, so there it starts at the first byte; the lengths found are the same. Before a match is extended backwards,
a test of one byte sorts out the many that do not extend.

**After a match.** With a dictionary, matches often follow directly on each other. The first position behind a match is
therefore looked up apart from the loop, with a branch of its own, which the CPU predicts better.

**Short distances.** When a match is longer than its distance, the encoder writes it in pieces. The first ones may be
literals, until the pattern is at least 5 bytes long, which is the shortest match that can have a new offset. Later
pieces can use a multiple of the distance.

**Writing the block.** The encoder writes literals as it finds them, directly into the destination if that has 16 bytes
more than the input. Offsets go to the end of that room, downwards, and are moved behind the literals when the block is
complete. The two cannot meet, because an offset has 2 bytes and its match replaces 5 bytes or more. Tokens go to the
scratch, which has room for 3 tokens for 8 bytes of input: no block has more. A table gives the token for the literals
and the length of a match. If there is none for both together, the literals get an op of their own. Blocks of up to 4
KiB without a dictionary store their offsets in 12 bits, all others in 16. The block is stored uncompressed unless that
costs more than 1/64 of its size: a smaller saving is not worth the time to decode it.

**Decoding.** For each op, the decoder looks up the token in a table of 256 entries, copies 16 bytes of literals, then
32 bytes from the match, or from the literals if the op has more than 16, and advances by the real lengths. The next op
overwrites the excess. The source of the second copy is chosen without a branch. The loop does four ops for each check
of the room that is left, and then single ops. Offsets of 12 bits are unpacked to 16 before the loop starts, so both
widths use the same one. A dictionary directly before the output makes no difference to it either. For one in
another place there are two more versions of the loop (§6).

**Checks.** An offset that reaches before the output or the dictionary is found before the copy. With a dictionary of
65,535 bytes no offset can, so the loop leaves that check out. An offset less than the length of its match only gives
wrong bytes, so the loop collects these errors and looks at them once, at the end. That the first match has a new offset
is tested before the loop. That the sections meet, and that they give exactly the length asked for, is one comparison at
the end. When any check fails, a slow pass over the ops finds out which error to return. A match that runs over the end
of the dictionary is not valid, but no check looks for it: it would cost time in each op. Such a match gives any bytes,
and the types of decompressor can differ in them.

**Copying in chunks.** The copies can run up to 48 bytes past the start of an op. After the output, that room is the
working room of the buffer. After the literals, it is the rest of the block. Where there is too little of either, the
last ops are copied exactly, one by one.

The room after the output depends on the call:

| Room | Used by | Behaviour |
|---|---|---|
| Own buffer | `DictDecompressor` with a dictionary | Decodes behind the dictionary in the context's buffer; `decompress_block_into` then copies the result out |
| Own buffer | `MultiDictDecompressor`, except `decompress_block_append` | The same, with only the last bytes of the dictionary in the buffer (§6) |
| Padded | `decompress_block_append` of `Decompressor` and `MultiDictDecompressor`, and destinations of a `Decompressor` of at least `decompressed_buffer_len` | Decodes directly into the destination, which for `decompress_block_append` is the spare capacity of the `Vec`, as it is |
| Exact | Shorter destinations | Blocks of up to 4 KiB are decoded in the context's buffer and copied out. For longer ones, the same loop while there is room, then exact copies up to the end |

**Uninitialised memory.** The spare capacity of a `Vec` may never have been written. A copy of 32 bytes from a match
closer than that can then read uninitialised bytes, and write them behind the match. They are copied, but never
influence the result: the copies move them as `MaybeUninit`, which allows any bytes, and no branch, comparison or
arithmetic depends on a byte of the output. They are not in the result either. A match, or each 32 bytes of a long one,
is not longer than its offset, so its own bytes come from output that is complete, and each op writes all of its bytes,
over what earlier copies left there. The length of the `Vec` changes only when the whole block has been decoded and
checked. A block that is stored uncompressed is copied directly.

On an Apple M3 Pro, for 4 KiB blocks of the first six files of the benchmark, `decompress_block_append` is as fast as a
padded slice. The exact form is slower: see [BENCHMARKS.md](BENCHMARKS.md#random-order-and-buffers-of-the-exact-size). A
`DictDecompressor` bound to an empty dictionary uses the padded or exact form, like a `Decompressor`.

**Records of frames.** A block of more than 64 KiB is stored in a frame as one record for each part, so a part can be
sent as soon as it is full. The encoder goes on with the table that it has, as in a block in memory, and writes the same
parts. A record also ends at each multiple of 64 KiB in its block, so after a flush the next record is shorter, and full
parts follow again. The table stays over a flush too (see "Parts of any length" above). To fill a new one from the 64
KiB before each record took over 100 times as long as a message of 100 bytes itself. The decoder needs nothing for all
this but the output before the record.

## 12. Reading at any position

Blocks do not depend on each other, so reading can start at any of them. What is missing is where they are. The index at
the end of a frame ([FORMAT.md](FORMAT.md#2-frame-v3-optional-crate-feature-frame) §2.4) has points: the positions of
some blocks in the content and in the frame.

**Fixed memory for writing.** The encoder has a table of up to 4,096 points, which it allocates in parts. The points are
at least 64 KiB of content apart. When the table is full, points are dropped and the distance doubles. So the memory and
the index have a limit for any length of content. In very long frames the points are far apart; `split_frames` avoids
that.

**No lock for reading.** `Seekable` holds the points, the headers and the source, behind an `Arc`. The crate changes
nothing in it after opening. What changes while reading is in the `Cursor`: the buffers, the position and the
decompressor. So a read does no atomic write, and in the crate threads do not wait for each other. The source can still
make them wait (see "Files").

**A point is always the start of a block,** because that is where decompression can start. The table is offered every
record, and takes only those.

**A read.** The cursor finds the last point at or before the position with a binary search. From there, it goes over
the heads of the records, without decompressing anything, to the start of the block with the position. It decompresses
that block part by part, and stops behind the part with the last wanted byte. So a read in a block of 1 MiB decompresses
half a block on average, and one that goes on where the last one ended decompresses only what follows. A part goes
directly to the output if all of it is wanted and all that it can refer to is there too. Otherwise it goes to the
cursor's own buffer, which holds two parts, and where the next small read may find it. Nothing outside of the block is
read, except the 4 bytes of the check before it. If there is a point for each block, no head outside of it is read
either.

**Several threads.** `decompress_into` divides the content at points into pieces of about 1 MiB. The threads take the
next piece from one atomic counter, so a slow thread does not hold up the others. Each piece has its own part of the
output. After an error, the threads stop, and the first error in the order of the content is returned.

**Checks.** The index is not trusted. The check of a record includes its position in the content, so a point that leads
to another record is noticed when that record is read, unless it is wrong by a multiple of 4 GiB. When reading gets from
one point to the next, both positions have to be those of the index. A reader that has read everything has therefore
seen every record once and in order.

**Files.** Reads give the position with each call, so threads can share one `File`. On Unix the position of the file
does not change. On Windows the system moves it, so do not use the same open file for reads that depend on it. Windows
also does the reads of one open file one after another, so threads that share it wait for each other. A file must not
change while it is open: a read takes the check before a record from the same file, so it can return the new content
without an error.

## 13. Compression on several threads

Blocks do not depend on each other, so threads can compress them at the same time, and nothing is lost by it. The output
is that of one thread because the threads decide nothing: where blocks end, and which record is the last, follows from
the content, the flushes and the options.

**Batches.** A thread takes one block at a time, or 64 KiB of content if that is more. So blocks are never divided
between threads, and the lock is taken a few times for each 64 KiB or less often, which costs nothing. A larger block
needs more memory in each batch. That is why the default is 256 KiB here and not 1 MiB. There are two batches for each
thread. The next one is then ready while the caller writes the last.

**Checks and index.** The check of a record is a running sum over the hashes and positions of all records before it
([FORMAT.md](FORMAT.md#2-frame-v3-optional-crate-feature-frame) §2.3). The threads compute the hashes, which is nearly
all of the work. Whoever puts the batches in order adds them up, and offers the records to the table of the index.

**Flushes.** A flush can end a batch in the middle of a block. Then the compressor that has written the start of the
block belongs to the block and no longer to its thread. Whoever takes the next batch takes it too, and leaves its own
for the others. So the bytes do not depend on which thread goes on, and there is still one compressor for each thread.
Nothing is copied or shared: a flush waits for all batches, so there is one open block at most, and the compressor moves
under the lock that is taken for the batch anyway. The next batch uses the memory of the last one, which has the start of
the block.

**`ThreadedWriter`.** The caller's thread fills batches, puts them in order and writes them. So the inner writer never
leaves that thread, and its errors come from the call that wrote. Content is copied once, to the batch. Compressed bytes
are not copied: they go from the batch to the inner writer.

**Nothing hangs.** The caller waits only for a batch that a thread is compressing at that moment. What no thread has
taken, it compresses itself. So it does not matter whether a thread could be started, or when a pool runs a job, or
whether it does. A panic in a thread wakes the caller, and every later call is an error. The same goes for a panic in
the inner writer: nobody knows what it has written. A full batch is handed over only when more content follows it, so a
frame of one batch wakes no thread.

**Threads of the caller.** The spawner is set before the first content. Later it is refused, because the writer may have
started its own threads by then, and they have the compressors. A job that is running when the writer is dropped keeps
its batch and its compressor until the batch is done.

**Content in memory.** The threads read the content where it is, and compress each batch to a buffer. Its place in the
output is known when all batches before it are done. The thread that finishes the last missing one gives places to all
that wait. Then the threads copy them at the same time and complete the checks. The last check of a batch follows from
the sum that its thread has computed, so giving a place takes a few additions. Content is not copied, and compressed
bytes are copied once. With one thread they are not copied either. A pool may call `work` more often than there are
threads. Each call needs a compressor, so while the limit is reached a further call returns at once, and the memory
stays within its limit. The output is divided with `split_at_mut`, so none of this needs `unsafe` code.

**Memory.** Each thread has a `Compressor`, and what §6 says of its memory holds here too: a thread allocates it for its
first blocks, and the part for short blocks with a dictionary when one comes. The buffer for the records of a batch has
working room, so no thread needs a block for short destinations. In a `ThreadedWriter`, only the caller's thread uses
the table of the index. `ParCompress` knows how many points there can be, and allocates their memory before the threads
start, so none of them allocates under the lock.

**Tests.** Unit tests run the threads by hand, one step at a time, in every order in which they can take turns with the
caller. In each order the output has to be right, and there must be someone who wakes a thread that sleeps. The caller
does what no thread does, so an error that keeps the threads idle would only cost speed. Other tests therefore count the
batches that the threads have compressed.

## 14. Going on after damage

A reader stops at the first error. `Cursor::skip_damage` goes on behind it, and needs the index. What counts as good is
in [FORMAT.md](FORMAT.md#29-going-on-after-damage) §2.9.

**There is no search.** Without an index, a reader could only look for something that has the form of a good record. A
file that is stored inside of another one has that form, with checks that are right. So the crate would now and then
return content of the wrong file. `Reader` and `Decoder` therefore only stop, and a cursor from `Seekable::scan` returns
`Error::NoIndex`.

**What it costs.** Damage always costs the rest of its block, because a record refers to those before it. It can cost all
content up to the next point. A writer that wants to lose little chooses smaller blocks, and in long content calls
`split_frames`, so that there stays a point for each block, or for each 64 KiB if blocks are smaller.

**The work is linear.** The cursor goes over a part from its point to the damage, and from there to the next point, to
prove what follows. It keeps the place and the result for the next call. A test counts the bytes that are read, with
damage in every second block and with an index without points.

**The memory is that of a cursor.** Nothing is kept but the current two parts.

## 15. User data

Data of an application is in trailers, behind the content. It has a check of its own, because the caller asks for
exactly these bytes, also in a frame without checks. The encoder keeps the entries until the frame ends, and the decoder
keeps those with the tags that the caller wants until they are taken. Both have a limit that the caller sets, and by
default there is no room for any. Entries with other tags are skipped and not stored.

The header says that trailers follow, and it is written first. So `FrameOptions::user_data` announces the data, and a
frame that then gets none has a trailer with tag 2, which says nothing. With an index it needs none, because the index
is a trailer. `compress`, `compress_into` and `ParCompress` cannot be given data, so they announce none.

**With several threads,** the threads never see the data. The caller's thread writes it behind the last batch of its
frame, so the bytes are those of a `Writer`. `split_frames` can end a frame and take data for the next one before the
first is written. So there is one buffer with the limit as its size, and it holds the trailers of all these frames in
order. If an entry does not fit, the caller writes frames until it does. One frame alone always fits, so this ends.
