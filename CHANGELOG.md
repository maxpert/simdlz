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
- `MultiDictDecompressor`: decompression with another dictionary for each block. It reads the dictionary where it is, so
  a change of dictionary copies nothing.
- Saving and loading of dictionaries that are prepared for compression.
- SIMD code for NEON, SSE4.2 and AVX2, selected at run time, with a portable fallback. The output is the same on every
  CPU.
- Frames, with the `frame` feature: a container for data of any length, with an optional check of each block. Joined
  frames are read as one.
- Streams of frames, for data larger than memory, little memory, pipes and networks: `frame::Writer` and `frame::Reader`
  for `std::io`, and `frame::Encoder` and `frame::Decoder`, which work on slices and do no I/O. The block size decides
  how much memory they use, `max_memory` tells how much, and `Decoder::set_max_block_size` limits it.
  `Decoder::set_max_content` limits the length of the content.
- Errors for streams: `Error::ContentSizeMismatch` and `Error::InvalidState`. `Error::LimitExceeded` is also returned
  for blocks over the limit. With the `frame` feature, `Error` converts to `std::io::Error`.
- `EncoderDict` can be cloned. Clones of it and of `Dict` share their memory.

### Fixed

- Earlier published figures for compression with a dictionary called LZ4 in a slower way than necessary and were wrong.
  The [benchmarks](BENCHMARKS.md) now use its fastest calls.

### Known limitations

- The crate needs the standard library: it does not build without the default `std` feature.
- Big-endian targets are not supported.
- A stream can only be read from the start: there is no way to skip to a position in it.
- The speed of the AVX2 code has not been measured.

[Unreleased]: https://github.com/maxpert/simdlz/commits/main
