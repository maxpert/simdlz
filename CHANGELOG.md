# Changelog

All notable changes to this project are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and this project follows
[Semantic Versioning](https://semver.org/spec/v2.0.0.html). Releases that change the encoder's output say so here.

## [Unreleased]

### Added

- Compression and decompression of independent blocks of 1 to 65,536 bytes.
- Shared dictionaries of up to 65,535 bytes, dictionary training, and saving and loading of encoder dictionaries.
- NEON, SSE4.2 and AVX2 kernels selected at run time, with a scalar fallback. All of them produce the same output.
- A compact block format: headers of 2 to 8 bytes, tokens and offsets in groups of four, and offsets of 8, 12 or 16 bits.
- Optional `frame` feature: a self-describing container with a content length, a dictionary identifier and a checksum.

### Known limitations

- The API and the formats can change until 0.1.0 is released, and data written by one commit may not be readable by
  another.
- The standard library is required: the crate does not build without the default `std` feature.
- Big-endian targets are not supported or tested.
- The speed of the AVX2 kernels has not been measured.

[Unreleased]: https://github.com/maxpert/simdlz/commits/main
