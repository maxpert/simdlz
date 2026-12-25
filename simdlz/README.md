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
- Optional frame format with checksums, for data of any size, in memory or as a stream (`frame` feature)
- No C code

**Status:** beta. The API and the formats can change before 0.1.0, so don't use it for data you need to keep.

## Benchmarks

Geometric mean over 13 files: the 12 of the [Silesia corpus](https://sun.aei.polsl.pl/~sdeor/index.php?page=silesia) and
JSON from [GH Archive](https://www.gharchive.org/), in 4 KiB blocks on one core of an Apple M3 Pro:

| Compressor | Ratio | Compression | Decompression |
|---|---:|---:|---:|
| **simdlz** | **1.67** | **1,313 MB/s** | **13,953 MB/s** |
| LZ4 1.10 -1 | 1.62 | 904 MB/s | 5,015 MB/s |
| ZXC 1.1 -3 | 1.49 | 818 MB/s | 12,431 MB/s |
| zstd 1.6 -1 | 2.18 | 398 MB/s | 954 MB/s |

With a 64 KiB dictionary, which is not counted in the ratio:

| Compressor | Ratio | Compression | Decompression |
|---|---:|---:|---:|
| **simdlz** | **2.01** | **1,082 MB/s** | **13,658 MB/s** |
| LZ4 1.10 -1 | 1.94 | 893 MB/s | 5,604 MB/s |
| ZXC 1.1 -3 | 2.01 | 177 MB/s | 8,088 MB/s |
| zstd 1.6 -1 | 2.52 | 399 MB/s | 1,310 MB/s |

Results depend on the data and the CPU. The blocks are read in file order; in random order, decompression is slower. On
the Intel CPU we tested, the lead over LZ4 is smaller, and ZXC decompresses faster without a dictionary. See
[BENCHMARKS.md](https://github.com/maxpert/simdlz/blob/main/BENCHMARKS.md) for Intel, random order, other block
sizes and each file.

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
accidental damage, but not deliberate changes. Enable the `frame` feature:

```toml
simdlz = { git = "https://github.com/maxpert/simdlz", features = ["frame"] }
```

```rust
use simdlz::frame::{self, FrameOptions};

fn main() -> Result<(), simdlz::Error> {
    let data = b"content of any size ".repeat(10_000);
    // `None`: no dictionary.
    let packed = frame::compress(&data, None, &FrameOptions::new())?;
    // The last argument is the most output you accept: larger content is an error.
    let back = frame::decompress(&packed, None, 1 << 20)?;
    assert_eq!(back, data);
    Ok(())
}
```

### Streaming

Streams are for limited memory. Use one when the data is larger than memory, on devices with little memory, when you
serve many connections at once, or when the length is not known in advance:

```rust
use std::fs::File;
use std::io::{self, BufReader};

use simdlz::frame::{FrameOptions, Reader, Writer};

fn pack(from: &str, to: &str) -> io::Result<()> {
    // Smaller blocks need less memory.
    let options = FrameOptions::new().block_size(16 * 1024)?;
    let mut writer = Writer::new(File::create(to)?, &options);
    io::copy(&mut File::open(from)?, &mut writer)?;
    writer.finish()?; // Without this, the frame is incomplete.
    Ok(())
}

fn unpack(from: &str, to: &str) -> io::Result<()> {
    let mut reader = Reader::new(BufReader::new(File::open(from)?));
    io::copy(&mut reader, &mut File::create(to)?)?;
    Ok(())
}
```

The memory is small and fixed, however long the data is. You choose it with the block size:

| Block size | To compress | To decompress |
|---:|---:|---:|
| 256 bytes | 4 KiB | 1 KiB |
| 4 KiB | 26 KiB | 9 KiB |
| 16 KiB | 87 KiB | 33 KiB |
| 64 KiB (default) | 298 KiB | 129 KiB |

- `Encoder::max_memory` and `Decoder::max_memory` compute these numbers for any block size, also at compile time.
- With a dictionary, compression needs more: the length of the dictionary and 20 to 100 KiB. Decompression does not. The
  dictionary itself comes on top. Clones of a `Dict` or an `EncoderDict` share their memory, so many streams can use
  the same one.
- Content can be read as soon as its block has arrived.
- On a connection, call `flush` after a message to send it at once. The reader gets the bytes, but not where the message
  ends: send its length too. Or make each message a frame of its own and read it with `Reader::single_frame`, which does
  not wait for more.
- `Encoder` and `Decoder` work on slices and do no I/O, for async code and other uses that `Read` and `Write` don't fit.
  The crate depends on no async runtime; the documentation of `simdlz::frame` has an example.

The content is complete only when the reader returns 0 bytes; `io::copy` and `read_to_end` wait for that. If the data is
damaged or cut short, you get the good blocks first and then an error. The blocks you got were checked, unless the frame
was written without checksums, but the rest is missing. So if `unpack` fails, delete the output file.

For input that you don't trust, set two limits: one for memory, one for the length of the content. By default, the
content has no limit.

```rust
use simdlz::frame::{Decoder, Reader};

fn limited<R: std::io::Read>(input: R) -> Reader<R> {
    let mut decoder = Decoder::new();
    decoder.set_max_block_size(16 * 1024); // At most 33 KiB of memory. Larger blocks are an error.
    decoder.set_max_content(100 << 20); // At most 100 MiB of content.
    Reader::with_decoder(input, decoder)
}
```

To use a dictionary, give it to the `Encoder` and the `Decoder`:

```rust
use std::io::{self, Read, Write};

use simdlz::frame::{Decoder, Encoder, FrameOptions, Reader, Writer};
use simdlz::{Dict, EncoderDict};

fn writer<W: Write>(to: W, dict: &EncoderDict) -> Writer<W> {
    Writer::with_encoder(to, Encoder::with_dict(&FrameOptions::new(), dict))
}

fn reader<R: Read>(from: R, dict: &Dict) -> io::Result<Reader<R>> {
    let mut decoder = Decoder::new();
    decoder.set_dict(dict)?;
    Ok(Reader::with_decoder(from, decoder))
}
```

The frame stores an identifier of the dictionary, not the dictionary. Without the dictionary, or with another one,
reading is an error.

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
