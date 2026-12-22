# simdlz

[![CI](https://github.com/maxpert/simdlz/actions/workflows/ci.yml/badge.svg)](https://github.com/maxpert/simdlz/actions/workflows/ci.yml)

`simdlz` is a Rust library that compresses small pieces of data, from 1 byte to 64 KiB, so that each piece can be read
back on its own. It is for programs that keep many such pieces and read them far more often than they write them:
database pages, cache entries, log records, messages.

LZ4 is the usual choice when speed matters more than the smallest output. `simdlz` aims at the same place, with a format
and loops designed for SIMD from the start. On 4 KiB blocks, averaged over six data sets:

- **Smaller output than LZ4**: by 9% with a [shared dictionary](#shared-dictionaries) and 4% without one.
- **Faster decompression**: 1.6 to 1.7 times as fast on an Apple M3 Pro, and 5% to 11% faster on a 2012 Intel laptop.
- **Faster compression**: by 21% to 34% on the M3 Pro. On the Intel laptop, by 20% with a dictionary and about level
  without one.

So the same data takes less memory or disk, and each read costs less CPU time.

**4 KiB blocks, one thread, average of six data sets.** Speeds are MB/s of uncompressed data; higher is better. Size is
the compressed size as a share of the original; lower is better.

| | Apple M3 Pro: compress | decompress | Intel i7-3667U: compress | decompress | Size |
|---|---:|---:|---:|---:|---:|
| **With a 64 KiB dictionary** | | | | | |
| simdlz | 827 | 8,715 | 339 | 3,080 | 36.1% |
| LZ4 | 619 | 5,371 | 283 | 2,763 | 39.7% |
| simdlz against LZ4 | **1.34x** | **1.62x** | **1.20x** | **1.11x** | **9% smaller** |
| **Without a dictionary** | | | | | |
| simdlz | 1,106 | 8,418 | 424 | 2,759 | 51.3% |
| LZ4 | 916 | 4,990 | 433 | 2,630 | 53.2% |
| simdlz against LZ4 | **1.21x** | **1.69x** | 0.98x | **1.05x** | **4% smaller** |

[Performance](#performance) has the method, the cases where LZ4 is faster, and a comparison with zstd and ZXC.

> **This is a beta.** The API and the formats can change until 0.1.0 is released, and one commit may not read data
> written by another. Do not store important data with it yet.

## Why it is faster

A compressed block is a list of steps such as "take the next 5 new bytes, then repeat 12 bytes from 300 bytes back".
To decompress is to follow the steps.

**LZ4 stores each step in one piece**: its lengths, its new bytes, then the distance to go back. The pieces differ in
size, so the CPU has to work out one step before it knows where the next one starts. Long lengths also take extra bytes.
The CPU guesses whether there are any, and a wrong guess throws away work it had already begun.

**`simdlz` stores the parts in separate sections**: the new bytes, the extra bytes of long lengths, and then the lengths
and distances in groups of four steps. All full groups in a block have the same size, so the decoder always knows where
the next one is.

- **Without a dictionary**, one SIMD shuffle brings the extra bytes to the lengths that need them, which gives all eight
  lengths of a group without a branch for each. The decoder does this for up to 512 steps and only then copies the data,
  so a wrong guess during a copy does not hold up the lengths. Very long lengths take a slower path.
- **With a dictionary**, the decoder works out and copies one step after another, without that shuffle. One check of the
  remaining space usually covers a group of four. The decoder keeps its own copy of the dictionary directly before the
  output, so data from either place is copied in the same way.

The output is smaller partly because distances take 8, 12 or 16 bits, whichever is enough for the block. LZ4 always
uses 16.

The block format is derived from [ZXC](https://github.com/hellobertrand/zxc), which already kept these parts in separate
sections. [DESIGN.md](https://github.com/maxpert/simdlz/blob/main/DESIGN.md#11-encoder-and-decoder) describes the encoder
and the decoder in more detail.

## Shared dictionaries

A compressor saves space by replacing data with a reference to an earlier copy of it. A small block holds little earlier
data to refer to, so it compresses poorly on its own.

A shared dictionary fills that gap. It is up to 64 KiB (65,535 bytes) of content that is typical of your data, such as
common field names and phrases. Blocks can refer to it as if it came just before them, and each block can still be read
without the others. `simdlz` can build a dictionary from samples of your data, or you can supply the bytes.

- **It is stored once**, however many blocks use it. The sizes in this document do not include it.
- **You must keep it.** A block can only be decompressed with the dictionary it was compressed with. If you lose the
  dictionary, you lose the data.

## When to use something else

- **Large files or streams.** Blocks are independent, and there is no streaming API.
- **The smallest output.** zstd compresses much further, but decompresses more slowly.
- **The fastest decompression without a dictionary.** ZXC is faster there, but its output is larger.
- **An established format.** LZ4 and zstd tools cannot read the format of `simdlz`.
- **`no_std` or big-endian targets.** The crate needs the standard library, and big-endian CPUs are not supported or
  tested.

## Installation

The crate is not on crates.io yet. Add it from Git:

```toml
[dependencies]
simdlz = { git = "https://github.com/maxpert/simdlz" }
```

It needs Rust 1.95 or later. It has one dependency, `xxhash-rust`, and contains no C code.

## Quick start

```rust
fn main() -> Result<(), simdlz::Error> {
    let data = b"hello hello hello hello hello hello hello hello hello hello";

    let block = simdlz::block::compress(data)?;
    // A block does not store its decompressed length, so keep it alongside.
    let back = simdlz::block::decompress(&block, data.len())?;

    assert_eq!(back, data);
    Ok(())
}
```

The `block` functions build a new context on every call. To process many blocks, reuse a `Compressor` and a
`Decompressor`, one of each per thread:

```rust
use simdlz::{Compressor, Decompressor};

fn round_trip(blocks: &[&[u8]]) -> Result<(), simdlz::Error> {
    let mut compressor = Compressor::new();
    let mut decompressor = Decompressor::new();
    let (mut packed, mut unpacked) = (Vec::new(), Vec::new());

    for data in blocks {
        packed.clear();
        unpacked.clear();
        compressor.compress_block_append(data, None, &mut packed)?;
        decompressor.decompress_block_append(&packed, data.len(), &mut unpacked)?;
        assert_eq!(&unpacked, data);
    }
    Ok(())
}
```

### With a dictionary

```rust
use simdlz::{Compressor, Dict, DictDecompressor};

fn with_dictionary(samples: &[&[u8]], data: &[u8]) -> Result<(), simdlz::Error> {
    // To compress: train on samples that look like your data.
    let encoder_dict = simdlz::train_encoder_dictionary(samples, simdlz::MAX_DICT_SIZE)?;
    let mut block = Vec::new();
    Compressor::new().compress_block_append(data, Some(&encoder_dict), &mut block)?;

    // To decompress: only the dictionary bytes are needed. Store them with your data.
    let dict = Dict::new(encoder_dict.as_bytes())?;
    let mut decompressor = DictDecompressor::new(&dict);
    let back = decompressor.decompress_block_ref(&block, data.len())?; // borrowed, no copy
    assert_eq!(back, data);
    Ok(())
}
```

- `EncoderDict` and `Dict` are immutable; share them between threads with `Arc` or a reference.
- `EncoderDict::new(bytes)` builds an encoder dictionary from existing bytes, without samples.
- `EncoderDict::to_bytes` and `from_bytes` save and reload a trained encoder dictionary. Treat the result as a cache
  and keep the plain dictionary bytes too: a later release may not load an old one.
- Each `DictDecompressor` holds a copy of the dictionary, so create one per thread and reuse it.

### Frames

A bare block carries no length, checksum or dictionary identifier. If you have no container of your own, enable the
`frame` feature:

```toml
[dependencies]
simdlz = { git = "https://github.com/maxpert/simdlz", features = ["frame"] }
```

```rust
use simdlz::frame::{self, FrameOptions};

fn main() -> Result<(), simdlz::Error> {
    let data = b"content of any size ".repeat(10_000);

    let packed = frame::compress(&data, None, &FrameOptions::new())?;
    // The last argument is the most output you accept: a hostile header cannot make it allocate more.
    let back = frame::decompress(&packed, None, 1 << 20)?;

    assert_eq!(back, data);
    Ok(())
}
```

A frame splits the content into blocks and records its length, the identifier of the dictionary if there is one, and
by default a checksum.

## API overview

| Item | Purpose |
|---|---|
| `block` | One-call helpers without a dictionary |
| `Compressor` | Reusable compression context, with or without a dictionary |
| `Decompressor` | Reusable decompression context for blocks without a dictionary |
| `DictDecompressor` | Reusable decompression context bound to a dictionary |
| `EncoderDict`, `Dict` | Dictionaries for compression and decompression |
| `train_dictionary`, `train_encoder_dictionary` | Dictionary training; the `_with` variants take `TrainParams` |
| `frame` | Self-describing container (feature `frame`) |
| `Isa` | Detect or choose the instruction set |

For the full reference, run `cargo doc -p simdlz --all-features --open` in a checkout.

### Buffer sizes

The `_append` methods write to a `Vec<u8>` and handle sizing for you. The `_into` methods write to a slice:

| Destination size | Use |
|---|---|
| `max_compressed_len(n)` | Always large enough to compress `n` bytes |
| `compressed_buffer_len(n)` | Slightly larger; avoids an internal copy when compressing |
| `raw_len` | Large enough to decompress a block of `raw_len` bytes |
| `decompressed_buffer_len(raw_len)` | Slightly larger; selects the faster decoder when there is no dictionary |

Without a dictionary, the benchmarks use the faster decoder; the other is noticeably slower. When you pass a slice
longer than the output, treat the bytes after the output as overwritten.

## Platform support

| Instruction set | Platform | Tested in CI | Speed measured |
|---|---|---|---|
| Scalar | any little-endian target with `std` | yes, on the platforms below and 32-bit x86 Linux | against NEON |
| NEON | AArch64 | yes, on Linux and macOS | against scalar and LZ4 |
| SSE4.2 | x86-64 | yes, on Linux | against LZ4 |
| AVX2 (with BMI1, BMI2 and LZCNT) | x86-64 | yes, on Linux | no |

The best instruction set is detected when a context is created; `with_isa` selects one explicitly. Every one of them
writes the same bytes, which the tests check against the scalar code.

## Performance

The comparison is with the LZ4 C library 1.10 at level 1. Averages are geometric means over six data sets: English text,
XML, a chemical database, database pages, source code and JSON logs. The Apple M3 Pro uses NEON. The Intel i7-3667U (Ivy
Bridge) is a laptop CPU from 2012 and uses SSE4.2. Dictionaries are trained on data that is not part of the test: LZ4's
with zstd's dictionary builder, as LZ4 has none, and `simdlz`'s with its own. With a dictionary both decode in place,
directly behind it, which is the fastest way to use either. zstd and ZXC write to a buffer of the caller.

Every figure comes from one run of each block size on each machine. Both machines were shared with other work, which can
move a speed by 10% or more, and by much more on a single data set. The codecs take turns within a run, so compare codecs
with each other, not speeds across block sizes. A difference of up to 3% is called "about level". The raw results are
not published. To measure on your own machine, see
[Benchmarks](https://github.com/maxpert/simdlz/blob/main/DESIGN.md#4-benchmarks).

### Where LZ4 is faster

These are all the averages over the data sets where LZ4 is ahead:

| What | Block | Dictionary | Machine | LZ4 ahead by |
|---|---|---|---|---:|
| Compression | 64 KiB | 64 KiB | Apple M3 Pro | 8% |
| Compression | 64 KiB | 64 KiB | Intel i7-3667U | 10% |
| Compression | 4 KiB | none | Intel i7-3667U | 2%, about level |
| Compression | 16 KiB | none | Intel i7-3667U | 4% |
| Compression | 64 KiB | none | Intel i7-3667U | 4% |
| Decompression | 1 KiB | none | Intel i7-3667U | 4% |

On single data sets with 4 KiB blocks and no dictionary, on the Intel laptop, LZ4 compresses the chemical database and
the JSON logs faster, and decompresses the chemical database faster.

<details>
<summary>Results for other block sizes</summary>

Each cell is `simdlz` / LZ4, with speeds in MB/s:

| Block | Dictionary | M3 Pro: compress | decompress | i7-3667U: compress | decompress | Size |
|---|---|---:|---:|---:|---:|---:|
| 1 KiB | 64 KiB | 837 / 684 | 7,279 / 4,836 | 358 / 324 | 2,795 / 2,675 | 39.3% / 43.3% |
| 16 KiB | 64 KiB | 804 / 803 | 9,473 / 5,583 | 343 / 294 | 3,509 / 2,800 | 33.5% / 37.2% |
| 64 KiB | 64 KiB | 801 / 863 | 9,948 / 5,762 | 315 / 346 | 3,191 / 2,924 | 32.5% / 36.2% |
| 1 KiB | none | 1,210 / 944 | 6,592 / 5,112 | 463 / 431 | 2,539 / 2,641 | 62.3% / 62.9% |
| 16 KiB | none | 1,051 / 886 | 9,013 / 4,974 | 436 / 454 | 2,939 / 2,494 | 44.0% / 44.5% |
| 64 KiB | none | 1,048 / 914 | 9,398 / 4,988 | 446 / 464 | 2,805 / 2,454 | 37.1% / 38.3% |

</details>

<details>
<summary>Results for each data set (4 KiB blocks)</summary>

Apple M3 Pro, with a dictionary (MB/s):

| Data | Compress: simdlz | LZ4 | Decompress: simdlz | LZ4 | Size: simdlz | LZ4 |
|---|---:|---:|---:|---:|---:|---:|
| English text (dickens) | 456 | 344 | 9,524 | 4,268 | 55.8% | 64.3% |
| XML (xml) | 681 | 419 | 6,277 | 4,457 | 47.9% | 49.7% |
| Chemical database (nci) | 1,055 | 961 | 9,787 | 5,969 | 17.0% | 19.4% |
| Database pages (osdb) | 815 | 508 | 8,737 | 5,107 | 41.5% | 45.6% |
| Source code (samba) | 921 | 703 | 9,380 | 6,643 | 58.6% | 62.0% |
| JSON logs (GH Archive) | 1,303 | 1,135 | 9,140 | 6,235 | 20.1% | 22.4% |

Apple M3 Pro, without a dictionary (MB/s):

| Data | Compress: simdlz | LZ4 | Decompress: simdlz | LZ4 | Size: simdlz | LZ4 |
|---|---:|---:|---:|---:|---:|---:|
| English text (dickens) | 829 | 549 | 8,802 | 3,940 | 75.3% | 75.6% |
| XML (xml) | 783 | 692 | 7,882 | 4,125 | 48.5% | 51.2% |
| Chemical database (nci) | 1,303 | 1,258 | 9,639 | 5,796 | 24.5% | 27.1% |
| Database pages (osdb) | 1,254 | 969 | 6,860 | 4,689 | 84.9% | 84.8% |
| Source code (samba) | 1,293 | 1,083 | 9,048 | 6,238 | 65.0% | 66.2% |
| JSON logs (GH Archive) | 1,336 | 1,178 | 8,571 | 5,599 | 36.8% | 38.5% |

Intel i7-3667U, with a dictionary (MB/s):

| Data | Compress: simdlz | LZ4 | Decompress: simdlz | LZ4 | Size: simdlz | LZ4 |
|---|---:|---:|---:|---:|---:|---:|
| English text (dickens) | 203 | 169 | 2,798 | 2,539 | 55.8% | 64.3% |
| XML (xml) | 263 | 205 | 2,615 | 2,394 | 47.9% | 49.7% |
| Chemical database (nci) | 445 | 453 | 3,177 | 2,724 | 17.0% | 19.4% |
| Database pages (osdb) | 317 | 206 | 2,891 | 2,482 | 41.5% | 45.6% |
| Source code (samba) | 369 | 317 | 3,540 | 3,320 | 58.6% | 62.0% |
| JSON logs (GH Archive) | 544 | 499 | 3,583 | 3,260 | 20.1% | 22.4% |

Intel i7-3667U, without a dictionary (MB/s):

| Data | Compress: simdlz | LZ4 | Decompress: simdlz | LZ4 | Size: simdlz | LZ4 |
|---|---:|---:|---:|---:|---:|---:|
| English text (dickens) | 331 | 289 | 2,495 | 2,176 | 75.3% | 75.6% |
| XML (xml) | 342 | 344 | 2,531 | 2,246 | 48.5% | 51.2% |
| Chemical database (nci) | 508 | 616 | 2,785 | 3,071 | 24.5% | 27.1% |
| Database pages (osdb) | 384 | 375 | 2,484 | 2,469 | 84.9% | 84.8% |
| Source code (samba) | 510 | 525 | 3,191 | 3,157 | 65.0% | 66.2% |
| JSON logs (GH Archive) | 516 | 551 | 3,167 | 2,827 | 36.8% | 38.5% |

</details>

### Compared with zstd and ZXC

The same runs also time zstd and ZXC. These are the averages for 4 KiB blocks, with speeds in MB/s:

| | Dictionary | M3 Pro: compress | decompress | i7-3667U: compress | decompress | Size |
|---|---|---:|---:|---:|---:|---:|
| simdlz | 64 KiB | 827 | 8,715 | 339 | 3,080 | 36.1% |
| LZ4 level 1 | 64 KiB | 619 | 5,371 | 283 | 2,763 | 39.7% |
| zstd level 1 | 64 KiB | 491 | 919 | 175 | 566 | 29.1% |
| ZXC level 3 | 64 KiB | 214 | 8,393 | 81 | 2,487 | 39.0% |
| simdlz | none | 1,106 | 8,418 | 424 | 2,759 | 51.3% |
| LZ4 level 1 | none | 916 | 4,990 | 433 | 2,630 | 53.2% |
| zstd level 1 | none | 441 | 1,054 | 161 | 417 | 38.6% |
| ZXC level 3 | none | 785 | 11,471 | 301 | 3,593 | 58.9% |

`simdlz` compresses fastest, except on the Intel laptop without a dictionary, where it is about level with LZ4. zstd
makes by far the smallest output, and `simdlz` decompresses 8.0 to 9.5 times as fast as zstd on the M3 Pro and 5.4 to 6.6
times as fast on the Intel laptop.

ZXC's output is larger than that of `simdlz`. Without a dictionary ZXC decompresses faster, by 36% on the M3 Pro and 30%
on Intel. With one, `simdlz` measures 4% and 24% faster, but part of that is because it decodes in place here and ZXC
does not. Treat the two as about level on the M3 Pro.

## Safety

- Decompression returns an error for input that is not a valid block of the requested length. It does not panic, loop
  forever or write outside the destination.
- **A successful decompression does not prove that the data is intact.** A damaged block, or the wrong dictionary, can
  give wrong bytes without an error. Use the checksum in `frame`, or your own.
- `unsafe` code is limited to the encoder, the decoder, the SIMD kernels and the code that calls them. Every `unsafe`
  block has a `// SAFETY:` comment.
- The test suite runs the decoders on truncated and corrupted input, with guard bytes around the output buffers.

## Documentation

- [FORMAT.md](https://github.com/maxpert/simdlz/blob/main/FORMAT.md): the specification of the block, frame and saved
  dictionary formats.
- [DESIGN.md](https://github.com/maxpert/simdlz/blob/main/DESIGN.md): how the crate works and why.
- [CHANGELOG.md](https://github.com/maxpert/simdlz/blob/main/CHANGELOG.md): changes in each release.

To run the tests from a checkout:

```sh
cargo test -p simdlz --release --features frame
```

## License and credits

`simdlz` is available under the [MIT license](https://github.com/maxpert/simdlz/blob/main/LICENSE).

The block format is derived from ZXC 1.1.0 by Bertrand Lebonnois and contributors, and the decoder for blocks with a
dictionary follows the structure of ZXC's decode loop. ZXC is licensed under the BSD 3-Clause license; its notice is in
[LICENSE-THIRD-PARTY](https://github.com/maxpert/simdlz/blob/main/LICENSE-THIRD-PARTY). `simdlz` contains no ZXC
source code.
