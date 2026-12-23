# simdlz

[![CI](https://github.com/maxpert/simdlz/actions/workflows/ci.yml/badge.svg)](https://github.com/maxpert/simdlz/actions/workflows/ci.yml)

Fast, SIMD-first compression for small blocks, in Rust.

`simdlz` is for data that is stored in small pieces and read back one piece at a time, such as database pages, cache
entries and messages. Each block holds 1 byte to 64 KiB and is decompressed on its own. In the benchmarks below, it is on
average faster than LZ4, with smaller output.

The format is its own: `simdlz` can't read or write LZ4 or zstd data. If size matters more than speed, use zstd.

- Shared dictionaries for small blocks, with a built-in trainer
- NEON, SSE4.2 and AVX2, selected at run time, with a portable fallback
- The same output on every CPU
- Optional frame format with checksums, for data of any size (`frame` feature)
- No C code

**Status:** beta. The API and the formats can change before 0.1.0, so don't use it for data you need to keep.

## Benchmarks

4 KiB blocks on one thread, on an Apple M3 Pro (NEON) and an Intel i7-3667U, a 2012 laptop CPU (SSE4.2). Speeds are in
MB/s. Each figure is the geometric mean over six data sets: five files from the
[Silesia corpus](https://sun.aei.polsl.pl/~sdeor/index.php?page=silesia) and JSON from
[GH Archive](https://www.gharchive.org/).

Without a dictionary:

| Compressor | Size | M3 Pro compress | M3 Pro decompress | i7-3667U compress | i7-3667U decompress |
|---|---:|---:|---:|---:|---:|
| **simdlz** | **51.5%** | **1,162** | **12,723** | **493** | **2,900** |
| LZ4 1.10 -1 | 53.2% | 904 | 4,952 | 451 | 2,694 |
| ZXC 1.1 -3 | 58.9% | 778 | 11,262 | 323 | 3,654 |
| zstd 1.6 -1 | 38.6% | 436 | 1,048 | 172 | 462 |

With a 64 KiB dictionary, not counted in the size:

| Compressor | Size | M3 Pro compress | M3 Pro decompress | i7-3667U compress | i7-3667U decompress |
|---|---:|---:|---:|---:|---:|
| **simdlz** | **37.2%** | **1,034** | **13,138** | **431** | **3,148** |
| LZ4 1.10 -1 | 39.5% | 876 | 5,320 | 392 | 2,970 |
| ZXC 1.1 -3 | 39.0% | 212 | 8,238 | 86 | 2,610 |
| zstd 1.6 -1 | 29.1% | 482 | 1,615 | 188 | 720 |

- At every block size tested (1 to 64 KiB), `simdlz` is on average faster than LZ4 and its output is smaller. Some leads
  are 3% or less: in size, and in speed on the Intel CPU.
- LZ4 wins on [some files](https://github.com/maxpert/simdlz/blob/main/BENCHMARKS.md#single-files): by up to
  12% in compression speed, 21% in decompression speed and 5% in size.
- In these tables, zstd makes the smallest blocks, and without a dictionary ZXC decompresses faster on the Intel CPU.
- Blocks are read in file order.
  [Random access](https://github.com/maxpert/simdlz/blob/main/BENCHMARKS.md#random-order-and-buffers-of-the-exact-size)
  is slower, and the lead over LZ4 is smaller. AVX2 speed has not been measured.
- Method, other block sizes and each data set: [BENCHMARKS.md](https://github.com/maxpert/simdlz/blob/main/BENCHMARKS.md)

## Installation

Requires Rust 1.95 or later. `no_std` and big-endian targets are not supported. CI tests Linux (x86-64, 32-bit x86 and
ARM64) and macOS (ARM64). Not on crates.io yet, so add it from Git:

```toml
[dependencies]
simdlz = { git = "https://github.com/maxpert/simdlz" }
```

## Usage

```rust
fn main() -> Result<(), simdlz::Error> {
    let data = b"hello hello hello hello hello hello hello hello hello hello";

    let block = simdlz::block::compress(data)?;
    // A block stores neither its compressed nor its decompressed length: keep both.
    let back = simdlz::block::decompress(&block, data.len())?;

    assert_eq!(back, data);
    Ok(())
}
```

To process many blocks, reuse a `Compressor` and a `Decompressor`:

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

Larger blocks compress better, but a block must be decompressed whole. Choose the size you usually read at once.

### Dictionaries

Small blocks compress much better with a dictionary trained on similar data. Store the dictionary: blocks compressed
with it can't be decompressed without it.

```rust
use simdlz::{Compressor, Dict, DictDecompressor};

fn with_dictionary(samples: &[&[u8]], data: &[u8]) -> Result<(), simdlz::Error> {
    // To compress: train on samples that look like your data.
    let encoder_dict = simdlz::train_encoder_dictionary(samples, simdlz::MAX_DICT_SIZE)?;
    let mut block = Vec::new();
    Compressor::new().compress_block_append(data, Some(&encoder_dict), &mut block)?;

    // To decompress: only the dictionary bytes are needed.
    let dict = Dict::new(encoder_dict.as_bytes())?;
    let mut decompressor = DictDecompressor::new(&dict);
    let back = decompressor.decompress_block_ref(&block, data.len())?; // borrowed, no copy
    assert_eq!(back, data);
    Ok(())
}
```

### Frames

Frames hold data of any size and store the lengths for you. By default, each block has a checksum that detects
accidental damage, but not deliberate changes. Compression and decompression work in memory; there is no streaming API
yet. Enable the `frame` feature:

```toml
simdlz = { git = "https://github.com/maxpert/simdlz", features = ["frame"] }
```

```rust
use simdlz::frame::{self, FrameOptions};

fn main() -> Result<(), simdlz::Error> {
    let data = b"content of any size ".repeat(10_000);
    let packed = frame::compress(&data, None, &FrameOptions::new())?;
    // The last argument is the most output you accept: larger content is an error.
    let back = frame::decompress(&packed, None, 1 << 20)?;
    assert_eq!(back, data);
    Ok(())
}
```

## Safety

Invalid input never causes a panic or an out-of-bounds memory access. However, a damaged block, a wrong length or the
wrong dictionary can give wrong data without an error. Use frames or your own checksum to detect corruption. The crate
uses `unsafe` for SIMD and copying; the tests cover truncated, corrupted and random input. Report vulnerabilities as
described in [SECURITY.md](https://github.com/maxpert/simdlz/blob/main/SECURITY.md).

## Documentation and contributing

- API reference: run `cargo doc -p simdlz --all-features --open` in a clone of the repository
- [FORMAT.md](https://github.com/maxpert/simdlz/blob/main/FORMAT.md): block and frame format
- [DESIGN.md](https://github.com/maxpert/simdlz/blob/main/DESIGN.md): how it works
- [CHANGELOG.md](https://github.com/maxpert/simdlz/blob/main/CHANGELOG.md): what changed, including format changes
- [CONTRIBUTING.md](https://github.com/maxpert/simdlz/blob/main/CONTRIBUTING.md): reporting bugs and sending changes

## License

[MIT](https://github.com/maxpert/simdlz/blob/main/LICENSE). The block and decoder structure was inspired by
[ZXC](https://github.com/hellobertrand/zxc) by Bertrand Lebonnois and contributors. The dictionary trainer is derived from the one in
[zstd](https://github.com/facebook/zstd). Both are under BSD licences: see
[LICENSE-THIRD-PARTY](https://github.com/maxpert/simdlz/blob/main/LICENSE-THIRD-PARTY).
