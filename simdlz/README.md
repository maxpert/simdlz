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
| Scalar | any little-endian target with `std` | yes, on the platforms below | yes |
| NEON | AArch64 | yes, on Linux and macOS | yes |
| SSE4.2 | x86-64 | yes, on Linux | yes |
| AVX2 (with BMI1, BMI2 and LZCNT) | x86-64 | yes, on Linux | no |

The best instruction set is detected when a context is created; `with_isa` selects one explicitly. The tests check
that every instruction set the CPU supports produces the same output as the scalar code.

## Performance

### Compared with LZ4

4 KiB blocks, one thread, against the LZ4 C library 1.10 at level 1. Speeds are in MB/s of uncompressed data. Averages
are geometric means over six data sets. The Intel laptop is an Ivy Bridge from 2012 and uses SSE4.2.

**With a 64 KiB dictionary**, `simdlz` is faster in both directions and its output is 7% smaller:

| Average | simdlz | LZ4 |
|---|---:|---:|
| Apple M3 Pro, compress | 791 MB/s | 633 MB/s |
| Apple M3 Pro, decompress | 8,165 MB/s | 2,311 MB/s |
| Intel i7-3667U, compress | 330 MB/s | 304 MB/s |
| Intel i7-3667U, decompress | 2,770 MB/s | 1,748 MB/s |
| Compressed size | 37.0% | 39.7% |

**Without a dictionary**, `simdlz` decompresses faster, but its output is 6% larger. It compresses as fast as LZ4 on the
M3 Pro and more slowly on the Intel laptop:

| Average | simdlz | LZ4 |
|---|---:|---:|
| Apple M3 Pro, compress | 926 MB/s | 933 MB/s |
| Apple M3 Pro, decompress | 8,580 MB/s | 5,054 MB/s |
| Intel i7-3667U, compress | 322 MB/s | 467 MB/s |
| Intel i7-3667U, decompress | 3,023 MB/s | 2,715 MB/s |
| Compressed size | 56.4% | 53.2% |

The sizes do not include the dictionary, which is stored once and shared by all blocks. It is the same size for both.

<details>
<summary>Results for each data set</summary>

Apple M3 Pro, with a dictionary (MB/s):

| Data | Compress: simdlz | LZ4 | Decompress: simdlz | LZ4 | Size: simdlz | LZ4 |
|---|---:|---:|---:|---:|---:|---:|
| English text (dickens) | 430 | 349 | 9,168 | 1,142 | 56.3% | 64.3% |
| XML (xml) | 622 | 443 | 6,621 | 3,250 | 49.7% | 49.7% |
| Chemical database (nci) | 1,124 | 1,005 | 8,717 | 2,372 | 17.3% | 19.4% |
| Database pages (osdb) | 774 | 515 | 7,855 | 1,877 | 41.9% | 45.6% |
| Source code (samba) | 827 | 712 | 9,412 | 2,995 | 61.2% | 62.0% |
| JSON logs (GH Archive) | 1,275 | 1,133 | 7,574 | 3,075 | 20.6% | 22.4% |

Apple M3 Pro, without a dictionary (MB/s):

| Data | Compress: simdlz | LZ4 | Decompress: simdlz | LZ4 | Size: simdlz | LZ4 |
|---|---:|---:|---:|---:|---:|---:|
| English text (dickens) | 620 | 559 | 6,881 | 3,886 | 81.0% | 75.6% |
| XML (xml) | 656 | 713 | 6,661 | 4,238 | 53.5% | 51.2% |
| Chemical database (nci) | 1,070 | 1,306 | 10,293 | 6,093 | 28.5% | 27.1% |
| Database pages (osdb) | 1,588 | 980 | 13,202 | 4,757 | 94.5% | 84.8% |
| Source code (samba) | 886 | 1,089 | 8,679 | 6,286 | 68.6% | 66.2% |
| JSON logs (GH Archive) | 1,030 | 1,186 | 7,380 | 5,552 | 40.3% | 38.5% |

Intel i7-3667U, with a dictionary (MB/s):

| Data | Compress: simdlz | LZ4 | Decompress: simdlz | LZ4 | Size: simdlz | LZ4 |
|---|---:|---:|---:|---:|---:|---:|
| English text (dickens) | 185 | 172 | 2,398 | 1,006 | 56.3% | 64.3% |
| XML (xml) | 248 | 224 | 2,312 | 1,997 | 49.7% | 49.7% |
| Chemical database (nci) | 532 | 513 | 3,306 | 1,943 | 17.3% | 19.4% |
| Database pages (osdb) | 300 | 239 | 2,731 | 1,548 | 41.9% | 45.6% |
| Source code (samba) | 337 | 329 | 3,126 | 2,133 | 61.2% | 62.0% |
| JSON logs (GH Archive) | 523 | 504 | 2,886 | 2,214 | 20.6% | 22.4% |

Intel i7-3667U, without a dictionary (MB/s):

| Data | Compress: simdlz | LZ4 | Decompress: simdlz | LZ4 | Size: simdlz | LZ4 |
|---|---:|---:|---:|---:|---:|---:|
| English text (dickens) | 205 | 300 | 2,333 | 2,222 | 81.0% | 75.6% |
| XML (xml) | 254 | 389 | 2,353 | 2,289 | 53.5% | 51.2% |
| Chemical database (nci) | 427 | 684 | 3,664 | 3,202 | 28.5% | 27.1% |
| Database pages (osdb) | 442 | 414 | 4,524 | 2,600 | 94.5% | 84.8% |
| Source code (samba) | 316 | 555 | 3,123 | 3,242 | 68.6% | 66.2% |
| JSON logs (GH Archive) | 362 | 568 | 2,684 | 2,916 | 40.3% | 38.5% |

</details>

LZ4's dictionaries come from zstd's dictionary builder and `simdlz`'s from its own, both trained on data that is not part
of the test. LZ4 decompresses more slowly with a dictionary than without one.

### Compared with ZXC

`simdlz`'s decompression time divided by that of the ZXC C library on the same blocks. **Lower is better, and below 1.00
`simdlz` is faster.** Each range runs from the best to the worst of the six data sets and, where a dictionary is used,
over 16 KiB and 64 KiB dictionaries.

| Decompression time relative to ZXC | Apple M-series (NEON) | Intel Ivy Bridge (SSE4.2) |
|---|---|---|
| With a dictionary | 0.91 – 1.00 | 0.97 – 1.09 |
| Without a dictionary (padded buffer) | 0.77 – 0.92 | 0.98 – 1.05 |

### Notes

Decompressing into a buffer smaller than `decompressed_buffer_len` is slower than these tables show, by about 1.06–1.12x
on Intel and 1.5x on Apple.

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
