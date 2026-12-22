# simdlz format specification

This document specifies version 1 of the three formats that simdlz 0.1 reads and writes:

- the [block](#1-block-v1), the unit of compression;
- the [frame](#2-frame-v1-optional-crate-feature-frame), an optional container of blocks;
- the [encoder-dictionary blob](#4-encoder-dictionary-blob-v1), a saved dictionary with its match index.

The block format is derived from [ZXC](https://github.com/hellobertrand/zxc) 1.1.0 (format v9), but it is a separate
format: this document defines it, not ZXC. Rules marked **(stricter than ZXC)** reject blocks that ZXC's layout alone
would allow; §1.9 lists the differences.

Conventions: every multi-byte integer is **little-endian**. "MUST reject" means the decoder returns an error; it
never panics, loops without progress, or reads or writes outside its buffers. `raw_len` is the decoded length of a
block; the block does not store it (the caller, or the frame, supplies it).

## 1. Block v1

### 1.1 Limits

| Name | Value | Rule |
|---|---|---|
| `MAX_BLOCK_SIZE` | 65,536 | `1 ≤ raw_len ≤ 65,536`. There is no empty block |
| `MAX_DICT_SIZE` | 65,535 | `0 ≤ dict_len ≤ 65,535` (0 = no dictionary). Positions in the encoder's dictionary index are `u16` with `0xFFFF` reserved |
| Largest block | `raw_len + 8` from a conforming encoder | A decoder MUST reject a block longer than 65,544 bytes |
| Match length | ≥ 5 | |
| Offset | 1..=65,536 | Stored as `offset − 1` |
| `n_seq` | ≤ `raw_len / 5` (floor) | Every sequence produces at least 5 bytes |
| `n_lit` | ≤ `raw_len` | |

A block is decoded against at most one dictionary, placed logically immediately before the block's first byte: offset
`k` at output position `d` addresses output byte `d − k` when `k ≤ d`, else dictionary byte `dict_len − (k − d)`.
Blocks are independent: no block refers to another block's bytes.

### 1.2 Block header (8 bytes)

| Offset | Size | Field | Rule |
|---|---|---|---|
| 0 | 1 | `type` | 0 = raw, 1 = sequences. **2..=255 reserved**: MUST reject |
| 1 | 2 | reserved | MUST be 0; MUST reject otherwise |
| 3 | 4 | `comp_len` (u32) | Payload bytes after the header. The block's total length MUST equal `8 + comp_len` |
| 7 | 1 | `hdr_check` | See below. MUST reject a mismatch |

`hdr_check` = `((x ^ G) * G) >> 56`, where `x` is the header read as a u64 with byte 7 taken as 0, `G` =
`0x9E37_79B9_7F4A_7C15`, and the multiply wraps at 64 bits. It covers the header only: a block with a damaged payload
can decode without error to wrong bytes. **A block carries no magic, version, dictionary id or content checksum.**
Integrity and dictionary binding belong to the container (the frame of §2, or the caller's own).

### 1.3 Raw block (`type` 0)

Payload = the `raw_len` bytes. MUST reject `comp_len ≠ raw_len`. An encoder emits a raw block whenever the sequence
block would not be shorter than `raw_len` bytes in total, so a block is at most `raw_len + 8` bytes:
`max_compressed_len(raw_len) = raw_len + 8` (any working room the encoder needs is internal to it).

### 1.4 Sequence block (`type` 1)

```
payload:
  0   u32  n_seq         number of sequences
  4   u32  n_lit         number of literal bytes after literal decoding
  8   u8   lit_enc       0 = raw literals, 1 = RLE literals; 2..=255 reserved: MUST reject
  9   u8   reserved      MUST be 0 (the token encoding in ZXC); MUST reject otherwise
  10  u8   reserved      MUST be 0; MUST reject otherwise                                  (stricter than ZXC)
  11  u8   off_width     1 = offsets are u8, 0 = offsets are u16; 2..=255: MUST reject
  12  u32  lit_comp      present only when lit_enc = 1: bytes of the RLE literal section
  --  literal section    n_lit bytes (lit_enc 0) or lit_comp bytes (lit_enc 1)
  --  tokens             n_seq bytes
  --  offsets            n_seq × 1 byte (off_width 1) or n_seq × u16 LE (off_width 0)
  --  extras             varints, in sequence order (§1.6)
  --  tail pad           zero bytes (§1.7)
```

MUST reject: a payload shorter than its fixed part (12 or 16 bytes); `n_seq` or `n_lit` over §1.1's limits; sections
that do not fit in `comp_len`.

### 1.5 Literal section

- **Raw** (`lit_enc` 0): the `n_lit` literal bytes.
- **RLE** (`lit_enc` 1): a list of runs that MUST consume exactly `lit_comp` bytes and produce exactly `n_lit` bytes.

| First byte `t` | Meaning |
|---|---|
| `t < 0x80` | The next `t + 1` bytes are literals (1..=128) |
| `t ≥ 0x80` | The next byte repeated `(t & 0x7F) + 4` times (4..=131) |

### 1.6 Sequences

Sequence `i` is token `i`, offset `i`, and 0, 1 or 2 varints from the extras.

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
| Extras not fully consumed, apart from the tail pad (§1.7) **(stricter than ZXC)** | corrupt |

### 1.7 Tail pad

At least **32 bytes MUST follow the literal section** inside the payload (tokens + offsets + extras + pad ≥ 32). The
encoder appends `pad_len = max(0, 32 − (n_seq × (1 + w) + extras_len))` zero bytes, `w` = offset width in bytes.

| | |
|---|---|
| Purpose | A decoder can copy literals with 16 and 32-byte loads and no bounds check on each copy, because any over-read lands inside the block |
| Cost | Up to 32 bytes, only in blocks with fewer than 32 bytes of tokens, offsets and extras; such a block falls back to raw when it is not shorter |
| Decoder | MUST reject a payload with fewer than 32 bytes after the literal section. MUST reject a pad that is not exactly `pad_len` zero bytes **(stricter than ZXC)** |

### 1.8 Determinism

The format does not fix the encoder's choices: different encoders may write different valid blocks for the same input.
For one version of the simdlz crate, the encoder's output is a pure function of (input bytes, dictionary bytes and
match index, level), on every ISA, thread count and platform ([DESIGN.md](DESIGN.md) §3). Every conforming decoder of
v1 decodes every v1 block from any crate version.

### 1.9 Differences from ZXC

| Rule in simdlz | Note |
|---|---|
| Payload byte 10 MUST be 0 | **(stricter than ZXC)** Reserved. A decoder that only follows ZXC's layout would ignore it |
| Canonical tail pad; extras fully consumed | **(stricter than ZXC)** The pad must be exactly `pad_len` zero bytes (§1.7) and the extras must end where the pad starts (§1.6) |
| `n_seq ≤ raw_len / 5`, `n_lit ≤ raw_len`, total ≤ 65,544 | Explicit limits |
| `type` 2, `lit_enc` 2 and 3, token encoding 2 | ZXC block types and entropy encodings that simdlz does not implement: reserved here and rejected as unsupported |
| No file header, no block checksum | ZXC's file framing is not used; see §2 for the optional frame |

Any future change to these bytes takes a new `type` value or a new frame version; a v1 decoder rejects it.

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
--      blocks           ceil(content_size / block size) blocks of §1, each self-delimiting through comp_len
--  4   content_check    u32, only if flags bit 1: low 32 bits of XXH3-64(seed 0) of the decoded content
```

| Rule | |
|---|---|
| Block lengths | Block `i`'s `raw_len` = block size, except the last = the remainder. Nothing else is stored per block |
| `dict_id` | Low 32 bits of XXH3-64(seed 0) of the dictionary bytes. With bit 0 set, the decoder MUST be given a dictionary whose id matches; with bit 0 clear, blocks use no dictionary |
| Dictionary scope | Every block of the frame uses the same dictionary; blocks stay independent |
| Trailing bytes | MUST reject bytes after the last field |
| Limits | A block is at least 9 bytes, so `content_size ≤ (input length / 9) × block size`. A decoder MUST check that, and the caller's limit, before it allocates from `content_size` |
| Reserved | Flags bits 2..=7 (for example an unknown content size for streaming) need a new version |

XXH3-64 is the only hash function used by the frame and by the encoder-dictionary blob (§4).

## 3. Test vectors

The repository holds test vectors for these formats in [`simdlz/tests/golden/`](simdlz/tests/golden/README.md). The
encoded blocks (D3) and frames (F1) are stored as bytes; the hand-built blocks (D1 and D2) are produced by
[`vectors.rs`](simdlz/tests/common/vectors.rs) and stored as digests.

| Set | Contents |
|---|---|
| D1: valid blocks | Raw blocks; sequence blocks with 1 and 2-byte offsets, raw and RLE literals, varints of 1, 2 and 3 bytes, matches that overlap their own output, matches that reach the first byte of the dictionary; the smallest and largest block and dictionary sizes |
| D2: invalid blocks | Blocks that break the rules of §1: reserved values, exceeded limits, bad padding, unconsumed extras, offsets out of range, truncated sections |
| D3: encoded blocks | Blocks written by a reference encoder, with digests of the decoded bytes |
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
