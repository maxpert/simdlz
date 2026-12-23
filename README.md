# simdlz

[![CI](https://github.com/maxpert/simdlz/actions/workflows/ci.yml/badge.svg)](https://github.com/maxpert/simdlz/actions/workflows/ci.yml)

Fast, SIMD-first compression for small blocks, in Rust.

`simdlz` is for data that is stored in small pieces and read back one piece at a time, such as database pages, cache
entries and messages. Each block is up to 64 KiB and is decompressed on its own. On average it is faster than LZ4 in
the benchmarks below, and its output is smaller.

- Shared dictionaries for small blocks, with a built-in trainer
- NEON, SSE4.2 and AVX2, selected at run time, with a portable fallback
- The same output on every CPU
- Optional frame format with checksums, for data of any size
- No C code

**Status:** beta. The API and the format can change before 0.1.0, so don't use it for data you need to keep.

## Benchmarks

4 KiB blocks on one thread, on an Apple M3 Pro (NEON) and an Intel i7-3667U, a 2012 laptop CPU (SSE4.2). Speeds are in
MB/s. Each figure is the geometric mean over six data sets: five files from the
[Silesia corpus](https://sun.aei.polsl.pl/~sdeor/index.php?page=silesia) and JSON from
[GH Archive](https://www.gharchive.org/).

Without a dictionary:

| Compressor | Size | M3 Pro compress | M3 Pro decompress | i7-3667U compress | i7-3667U decompress |
|---|---:|---:|---:|---:|---:|
| **simdlz** | **51.3%** | **1,166** | **8,468** | **532** | **2,926** |
| LZ4 1.10 -1 | 53.2% | 939 | 5,165 | 460 | 2,721 |
| ZXC 1.1 -3 | 58.9% | 801 | 12,003 | 330 | 3,781 |
| zstd 1.6 -1 | 38.6% | 452 | 1,090 | 173 | 466 |

With a 64 KiB dictionary, not counted in the size:

| Compressor | Size | M3 Pro compress | M3 Pro decompress | i7-3667U compress | i7-3667U decompress |
|---|---:|---:|---:|---:|---:|
| **simdlz** | **37.4%** | **1,050** | **9,344** | **446** | **3,401** |
| LZ4 1.10 -1 | 39.5% | 910 | 5,550 | 402 | 3,021 |
| ZXC 1.1 -3 | 39.0% | 220 | 8,534 | 89 | 2,612 |
| zstd 1.6 -1 | 29.1% | 500 | 1,675 | 190 | 727 |

- We measured blocks of 1, 4, 16 and 64 KiB on these six data sets and on
  [seven more files](https://github.com/maxpert/simdlz/blob/main/BENCHMARKS.md#seven-more-files). In every average,
  `simdlz` compresses faster than LZ4 and its output is smaller. It also decompresses faster in every average except
  one: 1 KiB blocks without a dictionary on the Intel laptop, where LZ4 is 2.5% faster. We count up to 3% as level.
- On [single files](https://github.com/maxpert/simdlz/blob/main/BENCHMARKS.md#single-files), LZ4 is still ahead in some
  cases: by up to 10% in compression, up to 34% in decompression (`osdb`, 1 KiB blocks, Intel laptop) and up to 4% in
  size.
- Without a dictionary, blocks are decompressed into a buffer with some spare room, as `decompress_block_append` does.
  Into a buffer of exactly the right size, LZ4 is faster for small blocks: by about 25 to 50% at 1 KiB on the two
  machines, and by about 25% at 4 KiB on the Intel laptop.
- Without a dictionary, ZXC decompresses faster than `simdlz`. zstd makes the smallest blocks.
- With a dictionary, `simdlz`, LZ4 and zstd decode in place, directly behind the dictionary. ZXC does not.
- Speeds are means of two runs. Both machines were shared with other work: on the Intel laptop, the averages at 1 KiB
  varied by up to 16% between the runs. AVX2 has not been measured.
- Method, other block sizes and each data set: [BENCHMARKS.md](https://github.com/maxpert/simdlz/blob/main/BENCHMARKS.md)

## Installation

Requires Rust 1.95 or later and a little-endian target with `std`. Not on crates.io yet, so add it from Git:

```toml
[dependencies]
simdlz = { git = "https://github.com/maxpert/simdlz" }
```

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

### Dictionaries

Small blocks compress much better with a dictionary trained on similar data. The same dictionary is needed to
decompress, so keep it for as long as the data.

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

Frames hold data of any size. They store the lengths and a check of each block, which finds accidental damage but is no
protection against an attacker. Without checks, damage may go unnoticed. Enable frames with `features = ["frame"]`.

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

Decompressing invalid input never panics or writes out of bounds, but a damaged block can decode to wrong data without an
error. Use frames or your own checksum if you need to detect corruption. The crate uses `unsafe` for SIMD and copying;
the tests cover truncated, corrupted and random input.

## Documentation and contributing

- API reference: run `cargo doc -p simdlz --all-features --open` in a clone of the repository
- [FORMAT.md](https://github.com/maxpert/simdlz/blob/main/FORMAT.md): block and frame format
- [DESIGN.md](https://github.com/maxpert/simdlz/blob/main/DESIGN.md): how it works
- [CHANGELOG.md](https://github.com/maxpert/simdlz/blob/main/CHANGELOG.md): changes
- [CONTRIBUTING.md](https://github.com/maxpert/simdlz/blob/main/CONTRIBUTING.md): reporting bugs and sending changes

## License

[MIT](https://github.com/maxpert/simdlz/blob/main/LICENSE). The structure of the blocks and
of the decoder was inspired by [ZXC](https://github.com/hellobertrand/zxc) by Bertrand Lebonnois and contributors, and
earlier versions of simdlz were a port of it. The dictionary trainer is derived from the one in
[zstd](https://github.com/facebook/zstd). Both are under BSD licences: see
[LICENSE-THIRD-PARTY](https://github.com/maxpert/simdlz/blob/main/LICENSE-THIRD-PARTY).
