# Changelog

All notable changes to this project are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and this project follows
[Semantic Versioning](https://semver.org/spec/v2.0.0.html). Changes to the formats, and to the bytes that the compressor
writes, are listed too.

## [Unreleased]

No version has been released yet. Until 0.1.0, the API and the formats can change, and one commit may not be able to
read data written by another.

### Added

- Compression and decompression of independent blocks of up to 65,536 bytes.
- Dictionaries of up to 65,535 bytes that many blocks can share, and training of dictionaries from samples.
- Saving and loading of dictionaries that are prepared for compression.
- SIMD code for NEON, SSE4.2 and AVX2, selected at run time, with a portable fallback. The output is the same on every
  CPU.
- Frames, with the `frame` feature: a container for data of any length, with an optional check of each block. Joined
  frames are read as one.

### Changed

- **Blocks have a new layout, and earlier ones can no longer be read.** Every token is now one operation of a fixed
  form, so the decoder does the same for each and does not branch on lengths. A block that does not compress is stored
  as it is, without a header, so `max_compressed_len(n)` is `n`, and `compressed_buffer_len(n)` is `n + 16`.
- **Frames have a new layout, version 2, and earlier ones can no longer be read.** It can be written and read as a
  stream, although the crate has no functions for that yet. The content size is optional. Instead of one checksum of the
  content there is a check of each block as it is stored, so damage is found before a block is decompressed. A writer
  can flush: a block before the last one may be short. A trailer has a tag that says what it holds, and readers skip
  tags that they do not know.
- `frame::decompress` also reads joined frames, with one limit for all of them. For a content size that a frame claims,
  it first reserves at most 32 times the length of the input. If the output has to grow, its capacity doubles, up to the
  limit of the caller.
- A frame that is cut short gives the new error `Truncated`. `ChecksumMismatch` and `LimitExceeded` have new texts.
- `Decompressor::decompress_block_append` decodes directly into the spare capacity of the `Vec`. The decoder may copy
  bytes there that nothing has written, but they never influence the result.
- Decompression into a slice of the exact size goes through a buffer of the `Decompressor` for blocks of up to 4 KiB.
- The compressor is faster with a dictionary: it now searches the dictionary and the block as one input. On average,
  blocks of 1, 4 and 16 KiB with a dictionary are 2 to 4% larger for it, and those of 64 KiB have the same size. It
  stores a block uncompressed unless that costs more than 1/64 of its size, because a smaller saving is not worth
  decompressing.
- Dictionaries are indexed more evenly, so data that is like the start of a dictionary is found as well as data that is
  like its end. This changes the blocks and the saved encoder dictionaries, but not their formats.
- Blocks of up to 1 KiB are compressed faster with a dictionary. A `Compressor` that uses one needs 20 KiB more memory.
- Blocks without a dictionary are compressed faster on x86-64.
- Blocks with a dictionary are decompressed faster.
- Saved encoder dictionaries have version 2. Version 1 can no longer be loaded with `EncoderDict::from_bytes`; use
  `Dict::from_encoder_blob` and `EncoderDict::new`, or train again. The new ones are 16 KiB smaller.
- `Compressor::reserve` no longer allocates memory for a dictionary. The first block that uses one does.

- The [benchmarks](BENCHMARKS.md) are measured again. They now decompress with `decompress_block_append`, and have new
  results for blocks in a random order and for buffers of the exact size.

### Known limitations

- The crate needs the standard library: it does not build without the default `std` feature.
- Big-endian targets are not supported.
- There are no functions to compress or decompress a stream.
- The speed of the AVX2 code has not been measured.

[Unreleased]: https://github.com/maxpert/simdlz/commits/main
