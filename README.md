# simdlz

[![CI](https://github.com/maxpert/simdlz/actions/workflows/ci.yml/badge.svg)](https://github.com/maxpert/simdlz/actions/workflows/ci.yml)

Fast, SIMD-first compression for small blocks, in Rust.

`simdlz` compresses blocks of up to 64 KiB that can each be decompressed on their own, such as database pages, cache
entries and messages. It is in the same speed class as LZ4, with smaller output.

- Shared dictionaries for small blocks, with a built-in trainer
- NEON, SSE4.2 and AVX2, selected at run time, with a portable fallback
- The same output on every CPU
- Optional frame format with checksums
- One small dependency and no C code

**Status:** beta. The API and the format can change before 0.1.0, so don't use it for data you need to keep.

## Benchmarks

4 KiB blocks, one thread, averaged over six data sets (five files from the [Silesia corpus] and [GH Archive] JSON).
Speeds are in MB/s.

Without a dictionary:

| Compressor | Size | M3 Pro compress | M3 Pro decompress | i7-3667U compress | i7-3667U decompress |
|---|---:|---:|---:|---:|---:|
| **simdlz** | **51.3%** | **1,106** | **8,418** | **424** | **2,759** |
| LZ4 1.10 -1 | 53.2% | 916 | 4,990 | 433 | 2,630 |
| ZXC 1.1 -3 | 58.9% | 785 | 11,471 | 301 | 3,593 |
| zstd 1.6 -1 | 38.6% | 441 | 1,054 | 161 | 417 |

With a 64 KiB dictionary (`simdlz` and LZ4 decode in place):

| Compressor | Size | M3 Pro compress | M3 Pro decompress | i7-3667U compress | i7-3667U decompress |
|---|---:|---:|---:|---:|---:|
| **simdlz** | **36.1%** | **827** | **8,715** | **339** | **3,080** |
| LZ4 1.10 -1 | 39.7% | 619 | 5,371 | 283 | 2,763 |
| ZXC 1.1 -3 | 39.0% | 214 | 8,393 | 81 | 2,487 |
| zstd 1.6 -1 | 29.1% | 491 | 919 | 175 | 566 |

LZ4 is faster in some cases, mainly when compressing 64 KiB blocks. See [BENCHMARKS.md](https://github.com/maxpert/simdlz/blob/main/BENCHMARKS.md) for the method,
other block sizes and each data set.

[Silesia corpus]: https://sun.aei.polsl.pl/~sdeor/index.php?page=silesia
[GH Archive]: https://www.gharchive.org/

## Installation

```toml
[dependencies]
simdlz = { git = "https://github.com/maxpert/simdlz" }
```

Requires Rust 1.95 or later and a little-endian target with `std`.

## Usage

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

For more than a few blocks, reuse a `Compressor` and a `Decompressor`:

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

### Dictionaries

Small blocks compress much better with a dictionary trained on similar data. The same dictionary is needed to
decompress, so store it with your data.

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

### Frames

Blocks don't store their length or a checksum. The `frame` feature adds a container that does, for data of any size:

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

## Safety

Invalid input returns an error; it never panics or writes out of bounds. A damaged block can still decode to wrong data
without an error, so use frames or your own checksum if you need to detect corruption.

The crate uses `unsafe` for its SIMD and copy loops. They are tested on truncated and corrupted input.

## Documentation

- API reference: `cargo doc -p simdlz --all-features --open`
- [FORMAT.md](https://github.com/maxpert/simdlz/blob/main/FORMAT.md): block and frame format
- [DESIGN.md](https://github.com/maxpert/simdlz/blob/main/DESIGN.md): how it works
- [BENCHMARKS.md](https://github.com/maxpert/simdlz/blob/main/BENCHMARKS.md): full results
- [CHANGELOG.md](https://github.com/maxpert/simdlz/blob/main/CHANGELOG.md)

## License

[MIT](https://github.com/maxpert/simdlz/blob/main/LICENSE). The block format is derived from [ZXC](https://github.com/hellobertrand/zxc) by Bertrand Lebonnois and
contributors (BSD 3-Clause, see [LICENSE-THIRD-PARTY](https://github.com/maxpert/simdlz/blob/main/LICENSE-THIRD-PARTY)).
