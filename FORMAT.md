# simdlz format specification

This document specifies version 1 of the three formats that simdlz 0.1 reads and writes:

- the [block](#1-block-v1), the unit of compression;
- the [frame](#2-frame-v1-optional-crate-feature-frame), an optional container of blocks;
- the [encoder-dictionary blob](#4-encoder-dictionary-blob-v1), a saved dictionary with its match index.

The block format started from that of [ZXC](https://github.com/hellobertrand/zxc) 1.1.0 (format v9). It keeps ZXC's
tokens, varints and run-length encoding, and arranges them differently. This document defines it, not ZXC; §1.8 lists
the differences.

**Status:** until simdlz 0.1.0 is released, these formats can change without a new tag or version. From that release on,
version 1 is frozen ([DESIGN.md](DESIGN.md#10-versioning) §10).

Conventions: every multi-byte integer is **little-endian**. "MUST reject" means the decoder returns an error; it
never panics, loops without progress, or reads or writes outside its buffers. `raw_len` is the decoded length of a
block, and `total` its encoded length. The block stores neither: the caller, or the frame, supplies both, and `total`
MUST be exact.

## 1. Block v1

### 1.1 Limits

| Name | Value | Rule |
|---|---|---|
| `MAX_BLOCK_SIZE` | 65,536 | `1 ≤ raw_len ≤ 65,536`. There is no empty block |
| `MAX_DICT_SIZE` | 65,535 | `0 ≤ dict_len ≤ 65,535` (0 = no dictionary). Positions in the encoder's dictionary index are `u16` with `0xFFFF` reserved |
| Block length | 3 ≤ `total` ≤ `raw_len + 2` | A decoder MUST reject a longer block |
| Match length | ≥ 5 | |
| Offset | 1..=65,536 | Stored as `offset − 1` |
| `n_seq` | ≤ `raw_len / 5` (floor) | Every sequence produces at least 5 bytes. At most 13,107, which fits in 14 bits |
| `n_lit` | ≤ `raw_len` | |

A block is decoded against at most one dictionary, placed logically immediately before the block's first byte: offset
`k` at output position `d` addresses output byte `d − k` when `k ≤ d`, else dictionary byte `dict_len − (k − d)`.
Blocks are independent: no block refers to another block's bytes.

### 1.2 Tag and check byte

Every block starts with a tag and a check byte.

| Tag | Block | Header |
|---|---|---|
| `0x80` | Raw | 2 bytes |
| `0x81` | Sequences, offsets of 8 bits | 6 bytes |
| `0x82` | Sequences, offsets of 16 bits | 6 bytes |
| `0x83` | Sequences, offsets of 12 bits | 6 bytes |
| `0x85`, `0x86`, `0x87` | As `0x81`, `0x82`, `0x83`, with run-length encoded literals | 8 bytes |

**Every other value is reserved**: MUST reject.

The check byte is `((((w ^ G) * G) ^ total) * G) >> 56`, where `w` is the header read as a u64 with byte 1 and the bytes
past the header's end taken as 0, `G` = `0x9E37_79B9_7F4A_7C15`, and the multiplications wrap at 64 bits. A decoder MUST
reject a mismatch. The byte covers the header and the block's length only: a block with a damaged body can decode
without error to wrong bytes. **A block carries no magic, version, dictionary id or content checksum.** Integrity and
dictionary binding belong to the container (the frame of §2, or the caller's own).

### 1.3 Raw block

The header is followed by the `raw_len` bytes. MUST reject `total ≠ raw_len + 2`. An encoder MUST write a raw block when
the sequence block would not be shorter than `raw_len` bytes in total, so a block is at most `raw_len + 2` bytes long:
`max_compressed_len(raw_len) = raw_len + 2` (any working room the encoder needs is internal to it).

### 1.4 Sequence block

```
0   u8   tag
1   u8   check
2   u32  counts        bits 0..14 n_seq, the number of sequences;
                       bits 14..31 n_lit, the number of literal bytes after literal decoding;
                       bit 31 MUST be 0
6   u16  lit_comp      only with run-length encoded literals: bytes of the literal section
--  literals           n_lit bytes, or lit_comp bytes (§1.5)
--  extras             varints, in sequence order (§1.6)
--  groups             tokens and offsets (below)
```

The groups end with the block and their length follows from `n_seq` and the offset width, so the extras are what the
other sections leave. A block without sequences has no groups.

Each **group** holds four sequences: their four tokens, one byte each, then their four offsets, each stored as
`offset − 1`:

| Offset width | Largest offset | Bytes for four | Bytes for `r` in the last group | Value `i` of a group |
|---|---|---|---|---|
| 8 bits | 256 | 4 | `r` | Byte `i` |
| 12 bits | 4,096 | 6 | `ceil(1.5 r)` | Bits `12 i .. 12 i + 12` of the bytes read as one little-endian integer |
| 16 bits | 65,536 | 8 | `2 r` | Bytes `2 i` and `2 i + 1` |

If `n_seq` is not a multiple of 4, the last group holds the remaining `r` = 1 to 3 sequences: `r` tokens, then their
offsets. With 12-bit offsets and an odd `r`, the 4 highest bits of the last byte are spare and MUST be 0.

MUST reject: `n_seq` or `n_lit` over §1.1's limits; bit 31 of `counts` set; a block shorter than its header; sections
that do not fit in `total`; spare bits that are not 0.

An encoder can use any width that holds every offset of the block. The one in this crate uses the narrowest.

### 1.5 Literal section

- **Plain** (tags `0x81` to `0x83`): the `n_lit` literal bytes.
- **Run-length encoded** (tags `0x85` to `0x87`): a list of runs that MUST consume exactly `lit_comp` bytes
  and produce exactly `n_lit` bytes.

| First byte `t` | Meaning |
|---|---|
| `t < 0x80` | The next `t + 1` bytes are literals (1..=128) |
| `t ≥ 0x80` | The next byte repeated `(t & 0x7F) + 4` times (4..=131) |

### 1.6 Sequences

Sequence `i` is token `i % 4` and offset `i % 4` of group `i / 4`, and 0, 1 or 2 varints from the extras.

| Field | Value |
|---|---|
| Literal length `ll` | `token >> 4`; if 15, add the next varint |
| Match length `ml` | `(token & 15)`; if 15, add the next varint (after `ll`'s); then add 5 |
| Offset | stored value + 1 |

Decode of one sequence: copy `ll` bytes from the literal stream to the output, then copy `ml` bytes from `offset`
back (byte by byte semantics: a match may overlap its own output). After the last sequence the remaining literals are
copied to the output.

Varint (1 to 3 bytes; value < 2^21):

| First byte `b0` | Bytes | Value |
|---|---|---|
| `< 0x80` | 1 | `b0` |
| `0x80..=0xBF` | 2 | `(b0 & 0x3F) \| b1 << 6` |
| `0xC0..=0xDF` | 3 | `(b0 & 0x1F) \| b1 << 5 \| b2 << 13` |
| `≥ 0xE0` | — | MUST reject |

An encoder MUST write the shortest form. A v1 decoder MAY accept a longer form of a value.

MUST reject:

| Condition | Error class |
|---|---|
| A literal copy that would pass `n_lit`, or output that would pass `raw_len` | corrupt |
| An offset greater than (output bytes so far, this sequence's literals included) + `dict_len` | bad offset |
| A varint that runs past the extras | corrupt |
| After the last sequence: remaining literals ≠ remaining output (`n_lit − l ≠ raw_len − d`) | length mismatch |
| Extras not fully consumed | corrupt |

The order of the sections lets a decoder copy literals in chunks of 16 or 32 bytes: what it reads past the end of the
literals is still inside the block, unless the block is short on extras and groups. A decoder has to check for that.

### 1.7 Determinism

The format does not fix the encoder's choices: different encoders may write different valid blocks for the same input.
For one version of the simdlz crate, the encoder's output is a pure function of (input bytes, dictionary bytes and
match index, level), on every ISA, thread count and platform ([DESIGN.md](DESIGN.md) §3). Every conforming decoder of
v1 decodes every v1 block from any release of the crate.

### 1.8 Differences from ZXC

| simdlz | Note |
|---|---|
| Header of 2, 6 or 8 bytes | 20 or 24 bytes in ZXC, which also pads short blocks |
| Tokens and offsets in groups of four, behind the extras | ZXC has one section for all tokens and one for all offsets |
| 12-bit offsets | ZXC has 8 and 16 bits |
| Extras fully consumed, explicit limits for `n_seq`, `n_lit` and `total` | A block has to use every byte |
| No entropy coding, file header or block checksum | See §2 for the optional frame |

After 0.1.0, any change to these bytes takes a new tag or a new frame version; a v1 decoder rejects it.

## 2. Frame v1 (optional, crate feature `frame`)

A frame is a self-describing container of blocks for callers with no framing of their own. The content size is
part of the header, so it must be known before the frame is written.

```
0   4   magic            53 44 4C 5A  ("SDLZ")
4   1   version          1; MUST reject any other value
5   1   flags            bit 0 = dict_id present, bit 1 = content checksum present; bits 2..=7 reserved, MUST be 0
6   1   block_log2       8..=16: every block but the last decodes to 1 << block_log2 bytes; MUST reject others
7   1   reserved         MUST be 0
8   8   content_size     u64, decoded bytes of the whole frame (0 is valid: no blocks follow)
16  4   dict_id          u32, only if flags bit 0
--  1   header_check     low byte of XXH3-64(seed 0) of all header bytes before it
--      blocks           ceil(content_size / block size) blocks of §1, each preceded by its length:
                         u16, total − 3
--  4   content_check    u32, only if flags bit 1: low 32 bits of XXH3-64(seed 0) of the decoded content
```

| Rule | |
|---|---|
| Decoded lengths | Block `i`'s `raw_len` = block size, except the last = the remainder. They are not stored |
| Encoded lengths | A block has 3 to 65,538 bytes, so `total − 3` always fits in a u16. MUST reject a block that ends behind the block section |
| `dict_id` | Low 32 bits of XXH3-64(seed 0) of the dictionary bytes. With bit 0 set, the decoder MUST be given a dictionary whose id matches; with bit 0 clear, blocks use no dictionary |
| Dictionary scope | Every block of the frame uses the same dictionary; blocks stay independent |
| Trailing bytes | MUST reject bytes after the last field |
| Limits | A block with its length is at least 5 bytes, so `content_size ≤ (bytes of the block section / 5, rounded down) × block size`. A decoder MUST check that, and the caller's limit, before it allocates from `content_size` |
| Reserved | Flags bits 2..=7 (for example an unknown content size for streaming) need a new version |

XXH3-64 is the only hash function used by the frame and by the encoder-dictionary blob (§4).

## 3. Test vectors

The repository holds test vectors for these formats in [`simdlz/tests/golden/`](simdlz/tests/golden/README.md). The
encoded blocks (D3) and frames (F1) are stored as bytes; the hand-built blocks (D1 and D2) are produced by
[`vectors.rs`](simdlz/tests/common/vectors.rs) and stored as digests.

| Set | Contents |
|---|---|
| D1: valid blocks | Raw blocks; sequence blocks with offsets of 8, 12 and 16 bits, last groups of 1 to 3 sequences, plain and run-length encoded literals, varints of 1, 2 and 3 bytes, matches that overlap their own output, matches that reach the first byte of the dictionary; the smallest and largest block and dictionary sizes |
| D2: invalid blocks | Blocks that break the rules of §1: reserved tags, exceeded limits, spare bits, unconsumed extras, offsets out of range, truncated sections |
| D3: encoded blocks | Blocks written by the crate, with digests of the decoded bytes. A simple model decoder, written from this document, decodes them too |
| E1: encoder output | Inputs with and without a dictionary, with the digest of the block that the crate writes. The format does not require other encoders to match them |
| F1: frames | Frames of zero, one and several blocks, with and without a dictionary and a checksum |

## 4. Encoder-dictionary blob v1

`EncoderDict::to_bytes` writes, and `EncoderDict::from_bytes` reads, the encoder side of a dictionary: the dictionary
bytes and the 2^14-slot match index exactly as built ([DESIGN.md](DESIGN.md) §7), so a reloaded `EncoderDict` encodes
byte for byte like the one that wrote it. The blob is an encoder input only; decoders never see it, and blocks written
with any index decode the same.

**The blob is a cache for the encoder; do not keep it as the only copy of a dictionary.** A later release may write a
new blob version and stop reading this one (`UnsupportedVersion`); when `from_bytes` fails, rebuild the index with
`EncoderDict::new` from the dictionary bytes. Keep those bytes (`as_bytes()`) separately, or recover them with
`Dict::from_encoder_blob`.

```
0   4   magic           53 44 4C 44 ("SDLD")
4   1   version         1
5   1   index config    0 (the index this release builds)
6   1   index_bits      14
7   1   reserved        MUST be 0
8   4   dict_len        u32, 0..=65,535
12  n   dictionary      dict_len bytes
--  4×2^14  slots       u32 each: (tag << 16) | position, or 0xFFFFFFFF (empty)
--  8   checksum        u64, XXH3-64 (seed 0) of every byte before it
```

**Frozen prefix.** Bytes 0..12 + `dict_len` (magic, version, three configuration bytes, `dict_len`, the dictionary) have
this layout in **every** blob version; only what follows the dictionary may change. `Dict::from_encoder_blob` reads
the dictionary of a blob of any version (and verifies the checksum of a version-1 blob), so data compressed with a
saved blob stays readable.

| Rule | |
|---|---|
| Length | A version-1 blob is exactly `12 + dict_len + 65,536 + 8` bytes; MUST reject trailing bytes and truncation |
| Order of checks (`from_bytes`) | Magic, then version (before the checksum: another version may have another layout), then length, then the checksum, then the configuration bytes, the reserved byte, `dict_len` and the slots |
| Slot hash | For a position `p`, `x` = the 8 bytes at `p` as a little-endian u64 (the dictionary is followed by zero bytes), `h = (x << 16) × 0x9E3779B185EBCA87` (wrapping), bucket = `h >> 50`, tag = `(h >> 34) & 0xFFFF` |
| Slot validity (load) | Every slot MUST be empty, or hold a position `p ≤ dict_len − 6` whose bucket is the slot's index and whose tag is the slot's high 16 bits. A dictionary shorter than 6 bytes has only empty slots. A blob that breaks this is an error even when its checksum is valid, so no blob can make the encoder probe outside the dictionary |
| Errors (`from_bytes`) | Wrong magic, shorter than 5 bytes, or a version-1 blob shorter than 20 bytes: `BadHeader`. Version other than 1: `UnsupportedVersion(version)`. Checksum mismatch: `Corrupt`. Index config other than 0 or `index_bits` other than 14 under a valid checksum (an index from another release): `UnsupportedVersion(1)`. `dict_len` above 65,535: `DictTooLarge`. Anything else: `Corrupt` |
| Errors (`Dict::from_encoder_blob`) | Wrong magic or shorter than 12 bytes: `BadHeader`. `dict_len` above 65,535: `DictTooLarge`. Dictionary past the end of the blob, or a version-1 checksum mismatch: `Corrupt` |
| Versioning | A release either loads an old blob version or returns an error; it never misreads one ([DESIGN.md](DESIGN.md) §10). The prefix above never changes |
