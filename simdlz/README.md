# simdlz

An LZ77-family block compressor for small blocks (1 B to 64 KiB) with an optional shared dictionary (up to
65,535 B), SIMD kernels chosen at run time (NEON, SSE4.2, AVX2, with a scalar path that defines the bytes), and
the same output on every CPU.

- Pure Rust, one dependency (`xxhash-rust`, for the checksums of the optional frame and of saved encoder
  dictionaries). No I/O, no threads, no environment variables, no global state.
- No panics: bad arguments and corrupt input return `Err`.
- Decoding yields exactly the length you ask for, and never writes outside the buffer you pass. You never provide
  padding.
- Deterministic: for one crate version the encoder writes the same bytes on every ISA and platform.

```rust
// No dictionary
let block = simdlz::block::compress(data)?;
let back = simdlz::block::decompress(&block, data.len())?;

// With a dictionary, reusing contexts (one per thread)
let dict_bytes = simdlz::train_dictionary(&samples, simdlz::MAX_DICT_SIZE)?;
let enc_dict = simdlz::EncoderDict::new(&dict_bytes)?; // share between threads with Arc
let mut c = simdlz::Compressor::new();
let mut out = vec![0u8; simdlz::max_compressed_len(data.len())];
let n = c.compress_block_into(data, Some(&enc_dict), &mut out)?;

let dict = simdlz::Dict::new(&dict_bytes)?;
let mut d = simdlz::DictDecompressor::new(&dict);
let bytes: &[u8] = d.decompress_block_ref(&out[..n], data.len())?; // zero-copy
```

A block stores neither its decoded length nor a checksum: keep the length yourself, or enable the `frame` feature
(magic, version, content size, dictionary id, content checksum).

## Dictionaries

`train_dictionary` builds a dictionary from samples. `EncoderDict::new` builds the encoder's match index from the
dictionary bytes alone; `train_encoder_dictionary` builds a better one for data like the samples, and
`EncoderDict::to_bytes` / `from_bytes` save and reload it. The saved blob is an encoder cache: keep the dictionary
bytes too (or recover them with `Dict::from_encoder_blob`), and rebuild with `EncoderDict::new` if a later release
cannot load the blob. Decoders need only the dictionary bytes (`Dict`).

## API at a glance

| Type | Role |
|---|---|
| `Compressor` | Encode context (per thread): `compress_block_into`, `compress_block_append`, `with_level`, `with_isa` |
| `Decompressor` | Decode context without a dictionary: `decompress_block_into` (exact slice), `decompress_block_append` |
| `DictDecompressor` | Decode context bound to a dictionary: `decompress_block_into`, zero-copy `decompress_block_ref`, `rebind` |
| `Dict`, `EncoderDict` | Immutable dictionaries for decoding and encoding (`Send + Sync`) |
| `block` | One-call helpers (a context per call) |
| `frame` | Feature `frame`: a self-describing container of blocks |
| `Isa` | `detect`, `is_available`; contexts pick the best level unless told otherwise with `with_isa` |

Every object reports the heap it holds with `memory_bytes()`; contexts grow their scratch to the largest block seen
or `reserve`d and do not allocate afterwards.

## Formats

The block format, the frame and the encoder-dictionary blob are specified in
[FORMAT.md](https://github.com/OWNER/simdlz/blob/main/FORMAT.md). Blocks and frames of version 1 will be readable by
every later release.

## Licence

MIT (`LICENSE`). The block format is derived from [ZXC](https://github.com/hellobertrand/zxc) 1.1.0 (BSD-3-Clause)
and the decoder ports the structure of its decode loop; see `LICENSE-THIRD-PARTY`. No ZXC code is included.
