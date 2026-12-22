# simdlz

[![CI](https://github.com/maxpert/simdlz/actions/workflows/ci.yml/badge.svg)](https://github.com/maxpert/simdlz/actions/workflows/ci.yml)

`simdlz` is a Rust library that compresses small pieces of data, from 1 byte to 64 KiB, so that each piece can be read
back on its own. It is for programs that keep many such pieces and read them far more often than they write them:
database pages, cache entries, log records, messages.

Like LZ4, it favours speed over the smallest output. In the benchmark below it decompresses faster than LZ4 and its
output is smaller, both with and without a [shared dictionary](#shared-dictionaries). That means less time spent on
every read, and less memory or disk for the same data.

**4 KiB blocks, one thread, average of six data sets.** Speeds are MB/s of uncompressed data; higher is better. Size is
the compressed size as a share of the original; lower is better.

| | Apple M3 Pro: compress | decompress | Intel i7-3667U: compress | decompress | Size |
|---|---:|---:|---:|---:|---:|
| **With a 64 KiB dictionary** | | | | | |
| simdlz | 850 | 8,516 | 361 | 3,006 | 36.1% |
| LZ4 | 640 | 2,376 | 296 | 1,704 | 39.7% |
| simdlz against LZ4 | **1.33x** | **3.58x** | **1.22x** | **1.76x** | **9% smaller** |
| **Without a dictionary** | | | | | |
| simdlz | 1,140 | 8,798 | 451 | 2,891 | 51.3% |
| LZ4 | 946 | 5,141 | 454 | 2,652 | 53.2% |
| simdlz against LZ4 | **1.21x** | **1.71x** | 0.99x | **1.09x** | **4% smaller** |

The LZ4 dictionary figures are for a dictionary in a buffer of its own. LZ4's documentation says that decompression can
be substantially faster when the dictionary lies directly before the output. That case has not been measured, and the
lead of `simdlz` may be smaller there.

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
- **The fastest decompression.** ZXC is faster, but its output is larger.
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

The faster decoder is the one in the benchmarks. The other takes about 1.5 times as long on the M3 Pro and has not been
measured on Intel. When you pass a slice longer than the output, treat the bytes after the output as overwritten.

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
with zstd's dictionary builder, as LZ4 has none, and `simdlz`'s with its own.

Both machines were shared with other work, so treat differences of a few percent as noise. The raw results are not
published. To measure on your own machine, see
[Benchmarks](https://github.com/maxpert/simdlz/blob/main/DESIGN.md#4-benchmarks).

### Where LZ4 is faster

On average over the data sets, LZ4 is faster at:

- compressing 64 KiB blocks with a dictionary, on both machines;
- compressing 16 KiB and 64 KiB blocks without a dictionary, on the Intel laptop;
- decompressing 1 KiB blocks without a dictionary, on the Intel laptop.

When compressing 4 KiB blocks without a dictionary on the Intel laptop, the two are level on average, and LZ4 is faster
on four of the six data sets.

<details>
<summary>Results for other block sizes</summary>

Each cell is `simdlz` / LZ4, with speeds in MB/s:

| Block | Dictionary | M3 Pro: compress | decompress | i7-3667U: compress | decompress | Size |
|---|---|---:|---:|---:|---:|---:|
| 1 KiB | 64 KiB | 837 / 686 | 6,858 / 2,033 | 349 / 302 | 2,473 / 1,564 | 39.3% / 43.3% |
| 16 KiB | 64 KiB | 824 / 818 | 9,201 / 3,020 | 378 / 329 | 3,342 / 2,167 | 33.5% / 37.2% |
| 64 KiB | 64 KiB | 784 / 869 | 9,239 / 4,355 | 366 / 387 | 3,325 / 2,737 | 32.5% / 36.2% |
| 1 KiB | none | 1,215 / 945 | 6,669 / 5,145 | 434 / 412 | 2,501 / 2,544 | 62.3% / 62.9% |
| 16 KiB | none | 1,077 / 910 | 9,608 / 5,057 | 494 / 509 | 3,222 / 2,875 | 44.0% / 44.5% |
| 64 KiB | none | 1,054 / 920 | 9,593 / 5,016 | 501 / 528 | 3,168 / 2,837 | 37.1% / 38.3% |

</details>

<details>
<summary>Results for each data set (4 KiB blocks)</summary>

Apple M3 Pro, with a dictionary (MB/s):

| Data | Compress: simdlz | LZ4 | Decompress: simdlz | LZ4 | Size: simdlz | LZ4 |
|---|---:|---:|---:|---:|---:|---:|
| English text (dickens) | 464 | 353 | 8,907 | 1,157 | 55.8% | 64.3% |
| XML (xml) | 712 | 448 | 6,712 | 3,262 | 47.9% | 49.7% |
| Chemical database (nci) | 1,112 | 1,016 | 9,668 | 2,502 | 17.0% | 19.4% |
| Database pages (osdb) | 829 | 519 | 8,258 | 1,938 | 41.5% | 45.6% |
| Source code (samba) | 935 | 717 | 9,383 | 3,045 | 58.6% | 62.0% |
| JSON logs (GH Archive) | 1,322 | 1,143 | 8,515 | 3,230 | 20.1% | 22.4% |

Apple M3 Pro, without a dictionary (MB/s):

| Data | Compress: simdlz | LZ4 | Decompress: simdlz | LZ4 | Size: simdlz | LZ4 |
|---|---:|---:|---:|---:|---:|---:|
| English text (dickens) | 850 | 567 | 8,824 | 3,961 | 75.3% | 75.6% |
| XML (xml) | 824 | 723 | 8,417 | 4,325 | 48.5% | 51.2% |
| Chemical database (nci) | 1,391 | 1,349 | 10,321 | 6,203 | 24.5% | 27.1% |
| Database pages (osdb) | 1,280 | 983 | 7,097 | 4,805 | 84.9% | 84.8% |
| Source code (samba) | 1,314 | 1,102 | 9,512 | 6,381 | 65.0% | 66.2% |
| JSON logs (GH Archive) | 1,337 | 1,195 | 8,963 | 5,665 | 36.8% | 38.5% |

Intel i7-3667U, with a dictionary (MB/s):

| Data | Compress: simdlz | LZ4 | Decompress: simdlz | LZ4 | Size: simdlz | LZ4 |
|---|---:|---:|---:|---:|---:|---:|
| English text (dickens) | 207 | 168 | 2,588 | 989 | 55.8% | 64.3% |
| XML (xml) | 290 | 221 | 2,447 | 1,979 | 47.9% | 49.7% |
| Chemical database (nci) | 534 | 499 | 3,628 | 1,918 | 17.0% | 19.4% |
| Database pages (osdb) | 341 | 230 | 3,047 | 1,498 | 41.5% | 45.6% |
| Source code (samba) | 374 | 323 | 3,217 | 2,089 | 58.6% | 62.0% |
| JSON logs (GH Archive) | 540 | 489 | 3,275 | 2,083 | 20.1% | 22.4% |

Intel i7-3667U, without a dictionary (MB/s):

| Data | Compress: simdlz | LZ4 | Decompress: simdlz | LZ4 | Size: simdlz | LZ4 |
|---|---:|---:|---:|---:|---:|---:|
| English text (dickens) | 331 | 296 | 2,545 | 2,165 | 75.3% | 75.6% |
| XML (xml) | 362 | 379 | 2,561 | 2,260 | 48.5% | 51.2% |
| Chemical database (nci) | 611 | 668 | 3,413 | 3,151 | 24.5% | 27.1% |
| Database pages (osdb) | 424 | 398 | 2,700 | 2,536 | 84.9% | 84.8% |
| Source code (samba) | 528 | 544 | 3,182 | 3,182 | 65.0% | 66.2% |
| JSON logs (GH Archive) | 515 | 539 | 3,055 | 2,793 | 36.8% | 38.5% |

</details>

### Compared with zstd and ZXC

The same data in 4 KiB blocks on the Apple M3 Pro, with speeds in MB/s. This is a separate measurement, so the figures
for `simdlz` and LZ4 differ slightly from those at the top:

| | Dictionary | Compress | Decompress | Size |
|---|---|---:|---:|---:|
| simdlz | 64 KiB | 888 | 8,721 | 36.1% |
| LZ4 level 1 | 64 KiB | 670 | 2,503 | 39.7% |
| zstd level 1 | 64 KiB | 514 | 1,213 | 29.1% |
| ZXC level 3 | 64 KiB | 235 | 9,042 | 39.0% |
| simdlz | none | 1,181 | 8,949 | 51.3% |
| LZ4 level 1 | none | 956 | 5,377 | 53.2% |
| zstd level 1 | none | 468 | 1,130 | 38.6% |
| ZXC level 3 | none | 822 | 12,093 | 58.9% |

`simdlz` compresses fastest. zstd makes by far the smallest output, and `simdlz` decompresses about 7 to 8 times as fast
as zstd. ZXC decompresses fastest, by about a third without a dictionary and by 4% with one, but its output is larger.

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
