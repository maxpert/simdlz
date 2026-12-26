# Changelog

All notable changes to this project are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and this project follows
[Semantic Versioning](https://semver.org/spec/v2.0.0.html). Changes to the formats, and to the bytes that the compressor
writes, are listed too.

## [Unreleased]

No version has been released yet. Until 0.1.0, the API and the formats can change, and one commit may not be able to
read data written by another.

### Added

- Compression and decompression of independent blocks of up to 1 MiB.
- Dictionaries of up to 65,535 bytes that many blocks of up to 65,536 bytes can share, and training of dictionaries from
  samples.
- `MultiDictDecompressor`: decompression with another dictionary for each block. It reads the dictionary where it is, so
  a change of dictionary copies nothing.
- Saving and loading of dictionaries that are prepared for compression.
- SIMD code for NEON, SSE4.2 and AVX2, selected at run time, with a portable fallback. The output is the same on every
  CPU.
- Frames, with the `frame` feature: a container for data of any length, in blocks of up to 1 MiB, with an optional check
  of each part of up to 64 KiB. Joined frames are read as one.
- Streams of frames, for data larger than memory, little memory, pipes and networks: `frame::Writer` and `frame::Reader`
  for `std::io`, and `frame::Encoder` and `frame::Decoder`, which work on slices and do no I/O. The block size decides
  how much memory they use, `max_memory` tells how much, and `Decoder::set_max_block_size` limits it.
  `Decoder::set_max_content` limits the length of the content.
- Reading at any position, with the `frame` feature. `FrameOptions::index` writes an index at the end of a frame; it is
  off by default. `frame::Seekable` opens frames with an index (`open`) or without (`scan`), from memory, a file or
  another `frame::ReadAt`. Threads share it without a lock, and each reads with a `frame::Cursor`. `frame::SeekOptions`
  has the dictionary and the limits.
- Decompression on several threads: `Seekable::decompress_into`, or `Seekable::pieces` with `Cursor::decompress_piece`
  for threads of your own.
- Compression on several threads. For the same block size, `frame::ThreadedWriter` writes the same bytes as
  `frame::Writer`, and `frame::compress_into` the same as `frame::compress`. Both start as many threads as you say, or
  use those of a pool
  (`ThreadedWriter::set_spawner` with `frame::Job`, and `frame::ParCompress`). Their memory has a limit, and
  `max_memory` computes it. `frame::max_frame_len` tells how much room `compress_into` needs at most.
- `split_frames` of `Writer` and `ThreadedWriter` starts a new frame after a number of bytes, and `end_frame` starts
  one now.
- `Writer::with_dict` and `Writer::set_content_size`, which need no `Encoder`, and `Reader::get_mut` and
  `Reader::into_inner`.
- `Reader::restart` goes on with another inner reader, for many short inputs.
- `Encoder::recommended_output_size`: with this much room for the output, an `Encoder` writes straight to it and
  allocates no buffer for it.
- `Cursor::skip_damage` goes on after a damaged part of a frame with an index and checks. It returns a `frame::Gap` that
  says how much is missing. Without that call, reading stops at the first error.
- Data of an application in a frame. `FrameOptions::user_data` and `add_user_data` of `Encoder`, `Writer` and
  `ThreadedWriter` write it. `Decoder::keep_user_data` with `take_user_data`, and `Seekable::user_data`, read it as
  `frame::UserData`. Each entry has a tag and a check.
- `Encoder::INDEX_MEMORY`: how much memory the index needs at most, besides `max_memory`.
- Errors for frames: `Error::ContentSizeMismatch`, `Error::InvalidState` and `Error::NoIndex`. `Error::LimitExceeded` is
  also returned for blocks over the limit. With the `frame` feature, `Error` converts to `std::io::Error`.
- `EncoderDict` can be cloned. Clones of it and of `Dict` share their memory.

### Changed

- **Frame version 3. Frames of version 2 are `Error::UnsupportedVersion`.** Blocks in frames can have up to 1 MiB. Each is
  stored in records of up to 64 KiB of content, and one bit of a record says that it goes on in the block of the one
  before. An index points only at starts of blocks.
- The default block size of frames is 1 MiB instead of 64 KiB. For `ThreadedWriter`, `compress_into` and `ParCompress` it
  is 256 KiB, because each thread holds whole blocks. So their output differs from that of `Writer` and `compress`, unless
  you set the block size. With a dictionary, the default is still 64 KiB, and that is also the limit.
- **A reader with a limit for the block size under 1 MiB refuses the frames that `Writer`, `Encoder` and `compress` write
  by default, also short ones.** Raise the limit, or write with `block_size`.
- `Encoder::with_dict` returns a `Result`. With a dictionary, a larger block size than
  64 KiB is `Error::InvalidParams`, also from `compress`, `compress_into` and `ParCompress::new`.
- **Memory of streams by default:** a `Writer` needs at most 233 KiB instead of 298, and a `Reader` 193 KiB instead of 129.
  With `block_size(64 * 1024)` it is 169 and 129 KiB. `max_memory` returns these numbers.
- A flush no longer ends the block, unless there is a dictionary. Content behind it can refer to content before it, so
  frames with many flushes are smaller. A flush costs hardly any time by itself, but the search for matches in the
  content before it does: messages of 100 bytes take up to 2.4 times as long as with blocks that end at each flush.
- `Decoder::set_max_block_size` and `SeekOptions::max_block_size` are 1 MiB by default.
- `Reader::read_exact` decompresses straight to a large buffer. `Writer::write` takes the whole buffer, unless the inner
  writer fails.
- **Blocks, frames and golden files that were written before can no longer be read.** Three tokens now have a length
  behind them, for matches of 33 to 65,536 bytes, and the numbers of most other tokens have moved.
- `MAX_BLOCK_SIZE` is 1 MiB instead of 65,536 bytes. Longer blocks than 65,536 bytes are written in parts, which find
  matches in the parts before. `max_compressed_len` has 3 bytes more for each part of them.
- With a dictionary, the limit is `MAX_BLOCK_SIZE_WITH_DICT`, still 65,536 bytes. Over it, the error is
  `Error::InputTooLarge`.
- A `Compressor` no longer copies the dictionary, and needs up to 131,071 bytes less. `frame::Encoder::max_memory` and
  the like are smaller with a dictionary. No match runs from the dictionary into the block any more.
- The check of a record in a frame depends on its position in the content, and no longer on its number. So a reader that
  jumps into a frame can prove that it is in the right place.
- Frame format: more than one trailer can follow the last record. Bit 31 of the tag says that another one follows, so
  tags of applications end at 0x7FFFFFFF. Tag 1 is the index. Tag 2 is a trailer that says nothing. Data of an
  application now ends with a check.

### Fixed

- Earlier published figures for compression with a dictionary called LZ4 in a slower way than necessary and were wrong.
  The [benchmarks](BENCHMARKS.md) now use its fastest calls.

### Known limitations

- The crate needs the standard library: it does not build without the default `std` feature.
- Big-endian targets are not supported.
- `Reader` and `Decoder` read from the start. Use `Seekable` to read from another position.
- The code that reads files on Windows has not been tested.
- The speed of the AVX2 code has not been measured.

[Unreleased]: https://github.com/maxpert/simdlz/commits/main
