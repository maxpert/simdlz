# simdlz

[![CI](https://github.com/maxpert/simdlz/actions/workflows/ci.yml/badge.svg)](https://github.com/maxpert/simdlz/actions/workflows/ci.yml)

A fast LZ77 compressor for small blocks, in Rust. `simdlz` compresses independent blocks of 1 byte to 64 KiB, with an
optional shared dictionary that lets small blocks compress well on their own.

- **Fast on small blocks.** NEON, SSE4.2 and AVX2 kernels are chosen at run time, with a portable scalar fallback.
- **Shared dictionaries.** Train one from sample data, or use any bytes you like, up to 65,535 of them.
- **Safe on untrusted input.** Corrupt data returns an error; it never panics or writes outside your buffer.
- **Deterministic.** A given version of the crate writes the same bytes on every CPU.
- **Self-contained.** No C code, threads, I/O or global state, and one dependency (`xxhash-rust`).

## When to use it

`simdlz` fits data that is stored in small pieces and read back one piece at a time: database pages, cache entries,
log records, messages.

Consider something else if you need:

- **Large files or streams.** Matches never cross a block boundary, and there is no streaming API.
- **The best compression ratio.** There is no entropy coding stage; zstd compresses further.
- **An established format.** `simdlz` has its own format, which LZ4 and zstd tools cannot read.
- **`no_std` or big-endian targets.** The crate needs the standard library, so it does not build for bare-metal
  targets. Big-endian CPUs such as IBM s390x are untested.

## Installation

The crate is not on crates.io yet. Add it from Git:

```toml
[dependencies]
simdlz = { git = "https://github.com/maxpert/simdlz" }
```

The API and the formats may still change before 0.1.0 is released.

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

## Dictionaries

A dictionary holds content that your blocks have in common. Both sides need the same dictionary bytes.

```rust
use simdlz::{Compressor, Dict, DictDecompressor};

fn with_dictionary(samples: &[&[u8]], data: &[u8]) -> Result<(), simdlz::Error> {
    // Encoder side: train on samples that look like your data.
    let encoder_dict = simdlz::train_encoder_dictionary(samples, simdlz::MAX_DICT_SIZE)?;
    let mut block = Vec::new();
    Compressor::new().compress_block_append(data, Some(&encoder_dict), &mut block)?;

    // Decoder side: only the dictionary bytes are needed. Store them with your data.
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

## API overview

| Item | Purpose |
|---|---|
| `block` | One-call helpers without a dictionary |
| `Compressor` | Reusable compression context, with or without a dictionary |
| `Decompressor` | Reusable decompression context for blocks without a dictionary |
| `DictDecompressor` | Reusable decompression context bound to a dictionary |
| `EncoderDict`, `Dict` | Dictionaries for compression and decompression |
| `train_dictionary`, `train_encoder_dictionary` | Dictionary training; `TrainParams` adjusts it |
| `frame` | Self-describing container (feature `frame`) |
| `Isa` | Detect or choose the instruction set |

For the full reference, run `cargo doc --open`.

### Buffer sizes

The `_append` methods write to a `Vec<u8>` and handle sizing for you. The `_into` methods write to a slice:

| Destination size | Use |
|---|---|
| `max_compressed_len(n)` | Always large enough to compress `n` bytes |
| `compressed_buffer_len(n)` | Slightly larger; avoids an internal copy when compressing |
| `raw_len` | Large enough to decompress a block of `raw_len` bytes |
| `decompressed_buffer_len(raw_len)` | Slightly larger; selects the faster decoder when there is no dictionary |

When you pass a slice longer than the output, treat the bytes after the output as overwritten.

### Frames

A bare block carries no length, checksum or dictionary identifier. If you have no container of your own, enable the
`frame` feature:

```toml
[dependencies]
simdlz = { git = "https://github.com/maxpert/simdlz", features = ["frame"] }
```

`frame::compress` splits content of any size into blocks and records its length, the dictionary's identifier and,
by default, a checksum. `frame::decompress` takes a maximum output size, which limits what a hostile header can make
it allocate.

## Platform support

| Instruction set | Platform | Tested in CI | Speed measured |
|---|---|---|---|
| Scalar | any little-endian target with `std` | yes, on the platforms below and 32-bit x86 Linux | against NEON |
| NEON | AArch64 | yes, on Linux and macOS | against scalar and LZ4 |
| SSE4.2 | x86-64 | yes, on Linux | against LZ4 |
| AVX2 (with BMI1, BMI2 and LZCNT) | x86-64 | yes, on Linux | no |

The best instruction set is detected when a context is created; `with_isa` selects one explicitly. The tests check
that every instruction set the CPU supports produces the same output as the scalar code.

## Performance

### Compared with LZ4

4 KiB blocks, one thread, against the LZ4 C library 1.10 at level 1. Speeds are in MB/s of uncompressed data. Averages
are geometric means over six data sets. The Apple M3 Pro uses NEON. The Intel i7-3667U (Ivy Bridge) is a laptop CPU from
2012 and uses SSE4.2.

**With a 64 KiB dictionary**, `simdlz` is faster in both directions and its output is 9% smaller:

| Average | simdlz | LZ4 |
|---|---:|---:|
| Apple M3 Pro, compress | 850 MB/s | 640 MB/s |
| Apple M3 Pro, decompress | 8,516 MB/s | 2,376 MB/s |
| Intel i7-3667U, compress | 361 MB/s | 296 MB/s |
| Intel i7-3667U, decompress | 3,006 MB/s | 1,704 MB/s |
| Compressed size | 36.1% | 39.7% |

**Without a dictionary**, its output is 4% smaller, and it is faster in both directions, except that compression on the
Intel laptop is level with LZ4:

| Average | simdlz | LZ4 |
|---|---:|---:|
| Apple M3 Pro, compress | 1,140 MB/s | 946 MB/s |
| Apple M3 Pro, decompress | 8,798 MB/s | 5,141 MB/s |
| Intel i7-3667U, compress | 451 MB/s | 454 MB/s |
| Intel i7-3667U, decompress | 2,891 MB/s | 2,652 MB/s |
| Compressed size | 51.3% | 53.2% |

The sizes do not include the dictionary, which is stored once and shared by all blocks. It is the same size for both.

**Other block sizes.** Averages as above, each as `simdlz` / LZ4, with speeds in MB/s:

| Block | Dictionary | M3 Pro: compress | decompress | i7-3667U: compress | decompress | Size |
|---|---|---:|---:|---:|---:|---:|
| 1 KiB | 64 KiB | 837 / 686 | 6,858 / 2,033 | 349 / 302 | 2,473 / 1,564 | 39.3% / 43.3% |
| 16 KiB | 64 KiB | 824 / 818 | 9,201 / 3,020 | 378 / 329 | 3,342 / 2,167 | 33.5% / 37.2% |
| 64 KiB | 64 KiB | 784 / 869 | 9,239 / 4,355 | 366 / 387 | 3,325 / 2,737 | 32.5% / 36.2% |
| 1 KiB | none | 1,215 / 945 | 6,669 / 5,145 | 434 / 412 | 2,501 / 2,544 | 62.3% / 62.9% |
| 16 KiB | none | 1,077 / 910 | 9,608 / 5,057 | 494 / 509 | 3,222 / 2,875 | 44.0% / 44.5% |
| 64 KiB | none | 1,054 / 920 | 9,593 / 5,016 | 501 / 528 | 3,168 / 2,837 | 37.1% / 38.3% |

LZ4 is faster in these cases:

- compressing 64 KiB blocks with a dictionary, on both machines;
- compressing 16 KiB and 64 KiB blocks without a dictionary, on the Intel laptop;
- decompressing 1 KiB blocks without a dictionary, on the Intel laptop.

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

LZ4's dictionaries come from zstd's dictionary builder and `simdlz`'s from its own, both trained on data that is not part
of the test. LZ4 decompresses more slowly with a dictionary than without one.

### Compared with zstd and ZXC

The same six data sets in 4 KiB blocks on the Apple M3 Pro, from a separate run of the
[benchmark](https://github.com/maxpert/simdlz/blob/main/DESIGN.md#4-benchmarks) with 11 passes. Speeds are in MB/s:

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

`simdlz` compresses fastest. zstd makes the smallest output and decompresses about 7 to 8 times more slowly than
`simdlz`. ZXC decompresses fastest, by a third without a dictionary, but its output is larger.

### Notes

Decompressing into a buffer smaller than `decompressed_buffer_len` is slower than these tables show, by about 1.5x on the
M3 Pro. It has not been measured on Intel with the current format.

The laptops were shared with other work, so treat differences of a few percent as noise. The raw data is not published,
and AVX2 speed has not been measured. To measure on your own machine, see
[Benchmarks](https://github.com/maxpert/simdlz/blob/main/DESIGN.md#4-benchmarks).

## Safety

- Decompression returns an error for input that is not a valid block of the requested length. It does not panic, loop
  forever or write outside the destination.
- **A successful decompression does not prove that the data is intact.** A damaged block can decode to wrong bytes
  without an error. Use the checksum in `frame`, or your own.
- `unsafe` code is limited to the encoder, the decoder, the SIMD kernels and the code that calls them. Every `unsafe`
  block has a `// SAFETY:` comment.
- The test suite runs the decoders on truncated and corrupted input, with guard bytes around the output buffers.

## Minimum supported Rust version

Rust 1.95. It is raised only in a minor release.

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

The block format is derived from [ZXC](https://github.com/hellobertrand/zxc) 1.1.0 by Bertrand Lebonnois and
contributors, and the decoder for blocks with a dictionary follows the structure of ZXC's decode loop. ZXC is licensed
under the BSD 3-Clause license; its notice is in
[LICENSE-THIRD-PARTY](https://github.com/maxpert/simdlz/blob/main/LICENSE-THIRD-PARTY). `simdlz` contains no ZXC
source code.
