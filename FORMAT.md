# simdlz format specification

This document specifies version 1 of the three formats that simdlz 0.1 reads and writes:

- the [block](#1-block-v1), the unit of compression;
- the [frame](#2-frame-v1-optional-crate-feature-frame), an optional container of blocks;
- the [encoder-dictionary blob](#4-encoder-dictionary-blob-v1), a saved dictionary with its match index.

It is meant for anyone who writes a compatible encoder or decoder. A decoder needs §1, and §2 if it reads frames.
[§1.9](#19-worked-example) decodes two real blocks by hand, and [§3](#3-test-vectors) lists the test vectors.

**Status:** until simdlz 0.1.0 is released, these formats can change without a new tag or version. From that release on,
version 1 is frozen: any change to the bytes takes a new block tag, frame version or blob version, which a version 1
decoder rejects ([DESIGN.md](DESIGN.md#10-versioning) §10).

**Conventions**

- MUST, MUST NOT and MAY have the meaning of [RFC 2119](https://www.rfc-editor.org/rfc/rfc2119).
- Every multi-byte integer is **little-endian**. Bit 0 is the least significant bit. `a..b` includes `a` and excludes
  `b`; `a..=b` includes both.
- `raw_len` is the decoded length of a block, and `total` its encoded length, header included. The block stores neither:
  the caller, or the frame, supplies both, and both MUST be exact.
- "MUST reject" means that the decoder returns an error. It never panics, loops without progress, or reads or writes
  outside its buffers.
- Names such as `Corrupt` are the errors that this crate returns. Another decoder can report errors differently. If
  input breaks several rules, any of their errors can be returned.

## 1. Block v1

A block is an LZ77 encoding of 1 to 65,536 bytes. It is a list of *sequences*, each of which copies some *literals*
(bytes stored in the block) and then a *match* (bytes that already occurred, at a given offset back). Literals, lengths
and offsets are stored in separate sections. A block that would not shrink is stored raw.

### 1.1 Limits

| Name | Value | Rule |
|---|---|---|
| `MAX_BLOCK_SIZE` | 65,536 | `1 ≤ raw_len ≤ 65,536`. There is no empty block. MUST reject 0 (`EmptyInput`) and more (`InputTooLarge`) |
| `MAX_DICT_SIZE` | 65,535 | `0 ≤ dict_len ≤ 65,535` (0 = no dictionary) |
| Block length | 3 ≤ `total` ≤ `raw_len + 2` | A decoder MUST reject a longer block |
| Match length | ≥ 5 | |
| Offset | 1..=65,536 | Stored as `offset − 1` |
| `n_seq` | ≤ `raw_len / 5`, rounded down | Every sequence produces at least 5 bytes. At most 13,107, which fits in 14 bits |
| `n_lit` | ≤ `raw_len` | At most 65,536, which fits in 17 bits |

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

**Every other value is reserved**: MUST reject (`Unsupported`).

The check byte covers the header and the length of the block:

```
G     = 0x9E3779B97F4A7C15
w     = the header as a u64, with byte 1 and the bytes past the header's end taken as 0
check = ((((w ^ G) * G) ^ total) * G) >> 56        multiplications modulo 2^64
```

A decoder MUST reject a block that is shorter than its header, or whose check byte does not match (`BadHeader`).

The check byte does not cover the body: a block with a damaged body can decode without error to wrong bytes. **A block
carries no magic, version, dictionary id or content checksum.** Integrity and dictionary binding belong to the container
(the frame of §2, or the caller's own).

### 1.3 Raw block

The header is followed by the `raw_len` bytes. MUST reject `total ≠ raw_len + 2` (`LengthMismatch`).

An encoder MUST write a raw block when the sequence block would not be shorter than `raw_len` bytes in total. A block is
therefore never longer than `max_compressed_len(raw_len) = raw_len + 2`. A decoder MUST still accept a valid sequence
block of `raw_len` to `raw_len + 2` bytes, and MUST reject a longer one (`InputTooLarge`). An encoder may write a raw
block in other cases too. This crate does so unless a sequence block saves more than 1/64 of `raw_len`.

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

The groups end with the block. Their length follows from `n_seq` and the offset width, so the length of the extras is
what the other sections leave:

```
full        = n_seq / 4, rounded down          r = n_seq % 4
groups_len  = full * (4 + bytes for four) + r + bytes for r        (table below)
groups      start at total − groups_len
extras_len  = total − header − literal section − groups_len
```

A block without sequences has no groups.

Each **group** holds four sequences: their four tokens, one byte each, then their four offsets, each stored as
`offset − 1`:

| Offset width | Largest offset | Bytes for four | Bytes for `r` in the last group | Value `i` of a group |
|---|---|---|---|---|
| 8 bits | 256 | 4 | `r` | Byte `i` |
| 12 bits | 4,096 | 6 | `1.5 r`, rounded up | Bits `12 i .. 12 i + 12` of the bytes read as one little-endian integer |
| 16 bits | 65,536 | 8 | `2 r` | Bytes `2 i` and `2 i + 1` |

If `n_seq` is not a multiple of 4, the last group holds the remaining `r` = 1 to 3 sequences: `r` tokens, then their
offsets. With 12-bit offsets and an odd `r`, the 4 highest bits of the last byte are spare and MUST be 0.

MUST reject (`Corrupt`): `n_seq` or `n_lit` over the limits of §1.1; bit 31 of `counts` set; sections that do not fit in
`total` (a negative `extras_len`); spare bits that are not 0.

An encoder can use any width that holds every offset of the block. The one in this crate uses the narrowest.

### 1.5 Literal section

- **Plain** (tags `0x81` to `0x83`): the `n_lit` literal bytes.
- **Run-length encoded** (tags `0x85` to `0x87`): a list of runs that MUST consume exactly `lit_comp` bytes
  and produce exactly `n_lit` bytes. A decoder MUST reject any other list (`Corrupt`).

| First byte `t` | Meaning |
|---|---|
| `t < 0x80` | The next `t + 1` bytes are literals (1..=128) |
| `t ≥ 0x80` | The next byte repeated `(t & 0x7F) + 4` times (4..=131) |

### 1.6 Sequences

Sequence `i` is token `i % 4` and offset `i % 4` of group `i / 4`, and 0, 1 or 2 varints from the extras.

| Field | Value |
|---|---|
| Literal length `ll` | `token >> 4`; if 15, add the next varint |
| Match length `ml` | `token & 15`; if 15, add the next varint (after the one for `ll`); then add 5 |
| Offset | Stored value + 1 |

To decode a sequence, copy the next `ll` literals to the output, then copy `ml` bytes from `offset` bytes back. The
match is copied as if byte by byte: it may overlap its own output, so offset 1 repeats the last byte. After the last
sequence, copy the remaining literals to the output.

Varint (1 to 3 bytes; value < 2^21):

| First byte `b0` | Bytes | Value |
|---|---|---|
| `< 0x80` | 1 | `b0` |
| `0x80..=0xBF` | 2 | `(b0 & 0x3F) \| b1 << 6` |
| `0xC0..=0xDF` | 3 | `(b0 & 0x1F) \| b1 << 5 \| b2 << 13` |
| `≥ 0xE0` | n/a | MUST reject |

An encoder MUST write the shortest form. A decoder does not check this: the decoder of this crate accepts a longer form,
and one of the valid test vectors (`varint-non-shortest`) has one.

MUST reject:

| Condition | Error |
|---|---|
| A literal copy that would pass `n_lit`, or output that would pass `raw_len` | `Corrupt` |
| An offset greater than (output bytes so far, this sequence's literals included) + `dict_len` | `BadOffset` |
| A varint that starts with a byte `≥ 0xE0` or runs past the extras | `Corrupt` |
| Extras left over after the last sequence | `Corrupt` |
| After the last sequence, a number of remaining literals that is not the number of output bytes still missing | `LengthMismatch` |

**Implementation note.** The literals are not at the end of the block, so a decoder can copy them in chunks of 16 or 32
bytes and read past their end while staying inside the block. This holds only if the extras and groups are long enough,
which the format does not promise: a decoder has to check it.

### 1.7 Determinism

The format does not fix the encoder's choices: different encoders may write different valid blocks for the same input.
For one version of this crate, the encoder's output depends only on the input, the dictionary (its bytes and match
index) and the level ([DESIGN.md](DESIGN.md#3-guarantees) §3). A decoder that conforms to this document decodes every
version 1 block from any release of the crate.

### 1.8 Differences from ZXC

The block format is derived from that of [ZXC](https://github.com/hellobertrand/zxc) 1.1.0 (format v9). It keeps the
tokens, varints and run-length encoding of ZXC's SPL block. The two are not compatible:

| | simdlz | ZXC SPL block |
|---|---|---|
| Header | 2, 6 or 8 bytes | 20 to 28 bytes |
| Padding | None: every byte of a block is used | Short blocks are padded |
| Tokens and offsets | In groups of four, after the extras | In two sections, before the extras |
| Offset widths | 8, 12 or 16 bits | 8 or 16 bits |
| Entropy coding | None | Optional |
| Checksum of the content | None in a block; optional in the frame (§2) | Optional for each block |

### 1.9 Worked example

Both blocks are encoder output from the golden test vectors (§3), written without a dictionary. All bytes are in
hexadecimal.

**A block of 16 bytes** that decodes to 31 bytes (vector `runs-1-31`):

```
81 19 01 C0 01 00 EE 2F 10 BE 0E 91 70 04 3F 00
```

| Position | Bytes | Field | Meaning |
|---|---|---|---|
| 0 | `81` | tag | Sequences, 8-bit offsets, plain literals: the header has 6 bytes |
| 1 | `19` | check | See below |
| 2 | `01 C0 01 00` | counts | `0x0001C001`: `n_seq` = `0x0001C001 & 0x3FFF` = 1, `n_lit` = `0x0001C001 >> 14` = 7 |
| 6 | `EE 2F 10 BE 0E 91 70` | literals | 7 bytes |
| 13 | `04` | extras | 16 − 6 − 7 − 2 = 1 byte |
| 14 | `3F 00` | groups | One group with `r` = 1: a token and an offset, 2 bytes |

The check byte, with `total` = 16:

```
w                           = 0x00000001C0010081
(w ^ G) * G                 = 0xB70B3263B050E824
(0xB70B3263B050E824 ^ 16) * G = 0x1900E7BD92243C44, and its top byte is 0x19
```

The only sequence has the token `3F` and the stored offset `00`:

- `ll` = 3.
- The low half of the token is 15, so `ml` = 15 + the varint `04` + 5 = 24.
- The offset is 0 + 1 = 1.

| Step | Output | Length so far |
|---|---|---|
| Copy 3 literals | `EE 2F 10` | 3 |
| Copy 24 bytes from 1 back | `10`, 24 times | 27 |
| Copy the remaining 4 literals | `BE 0E 91 70` | 31 |

The extras are used up and the output has `raw_len` = 31 bytes, so the block is valid.

**A block with run-length encoded literals**, 47 bytes that decode to 100 (vector `runs-1-100`):

```
85 84 03 C0 08 00 1F 00
0B EE 2F 10 BE 0E 91 70 7A 7D E3 C0 7C 80 EA 0C DA 94 E7 62 5F 03 81 11 E5 98 9B 8C 7B 82 EC
04 0C
3F 64 EF 00 00 00
```

- Header: 8-bit offsets and run-length encoded literals; `counts` = `0x0008C003`, so `n_seq` = 3 and `n_lit` = 35;
  `lit_comp` = `0x001F` = 31.
- Literals, 31 bytes in four runs: `0B`, the next 12 bytes; `80`, `EA` 4 times; `0C`, the next 13 bytes; `82`, `EC` 6
  times. That makes 12 + 4 + 13 + 6 = 35 literals.
- Extras: the varints `04` and `0C`, 47 − 8 − 31 − 6 = 2 bytes.
- Groups: one group with `r` = 3, the tokens `3F 64 EF` and the stored offsets `00 00 00`.

| Token | `ll` | `ml` | Offset | Length so far |
|---|---|---|---|---|
| `3F` | 3 | 15 + 4 + 5 = 24 | 1 | 27 |
| `64` | 6 | 4 + 5 = 9 | 1 | 42 |
| `EF` | 14 | 15 + 12 + 5 = 32 | 1 | 88 |

The sequences use 3 + 6 + 14 = 23 literals. The remaining 12 bring the output to 100 bytes.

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
--  1   header_check     low byte of XXH3-64 of all header bytes before it
--      blocks           content_size / block size, rounded up: that many blocks of §1, each after its length:
                         u16, total − 3
--  4   content_check    u32, only if flags bit 1: low 32 bits of XXH3-64 of the decoded content
```

XXH3-64 is the 64-bit XXH3 hash with seed 0, as defined in the
[xxHash specification](https://github.com/Cyan4973/xxHash/blob/dev/doc/xxhash_spec.md). The frame and the
encoder-dictionary blob (§4) use no other hash function for their checksums.

| Rule | |
|---|---|
| Decoded lengths | The `raw_len` of every block is the block size, except that the last block has the remainder. They are not stored |
| Encoded lengths | A block has 3 to 65,538 bytes, so `total − 3` always fits in a u16. MUST reject a block that extends past the end of the block section |
| `dict_id` | Low 32 bits of XXH3-64 of the dictionary bytes. With bit 0 set, the decoder MUST reject the frame unless it is given a dictionary with this id. With bit 0 clear, blocks use no dictionary, and one that the decoder is given is ignored |
| Dictionary scope | Every block of the frame uses the same dictionary; blocks stay independent |
| Trailing bytes | MUST reject bytes after the last field. Concatenated frames are not a frame |
| Limits | A block with its length takes at least 5 bytes, so `content_size ≤ (bytes of the block section / 5, rounded down) × block size`. A decoder MUST check that, and the caller's limit, before it allocates from `content_size` |
| Reserved | A new use of flags bits 2..=7, for example an unknown content size for streaming, takes a new version |

| Condition | Error |
|---|---|
| Fewer than 4 bytes, or another magic | `BadMagic` |
| Another version | `UnsupportedVersion(version)` |
| A truncated header, a wrong `header_check`, a reserved bit or byte that is not 0, `block_log2` out of range, a block past the end of the block section | `BadHeader` |
| A dictionary is needed and none was given; its id does not match | `DictRequired`; `DictMismatch` |
| `content_size` over one of the limits | `LimitExceeded` |
| An invalid block | The error of the block (§1) |
| Bytes after the last field | `Corrupt` |
| A wrong `content_check` | `ChecksumMismatch` |

**Example.** An empty frame with a content checksum and 4 KiB blocks has 21 bytes (vector `frame-empty-checksum`):

```
53 44 4C 5A              magic
01                       version 1
02                       flags: content checksum, no dictionary
0C                       block_log2 = 12: blocks of 4,096 bytes
00                       reserved
00 00 00 00 00 00 00 00  content_size = 0, so there are no blocks
1F                       header_check: low byte of the XXH3-64 of the 16 bytes above
C2 94 D3 38              content_check: 0x38D394C2; the XXH3-64 of no bytes is 0x2D06800538D394C2
```

## 3. Test vectors

The repository holds test vectors for these formats in [`simdlz/tests/golden/`](simdlz/tests/golden/README.md).
`manifest.txt` lists every vector with the digest of its bytes and the expected result. Encoded blocks for inputs of up
to 4,096 bytes (`blocks.bin`) and all frames (`frames.bin`) are also stored as bytes. The blocks of D1 and D2 are built
by [`vectors.rs`](simdlz/tests/common/vectors.rs) and stored as digests only.

| Set | Contents |
|---|---|
| D1: valid blocks | Raw blocks; sequence blocks with offsets of 8, 12 and 16 bits, last groups of 1 to 3 sequences, plain and run-length encoded literals, varints of 1, 2 and 3 bytes, matches that overlap their own output, matches that reach the first byte of the dictionary; the smallest and largest block and dictionary sizes |
| D2: invalid blocks | Blocks that break the rules of §1: reserved tags, exceeded limits, spare bits, unconsumed extras, offsets out of range, truncated sections |
| D3: encoded blocks | The stored blocks of E1, for testing a decoder |
| E1: encoder output | Inputs with and without a dictionary, with the digest of the block that the crate writes. The format does not require other encoders to match them |
| F1: frames | Frames of zero, one and several blocks, with and without a dictionary and a checksum |
| T1: training | Digests of trained dictionaries. They pin the crate's trainer, which is not part of a format |

[`format.rs`](simdlz/tests/common/format.rs) is a simple decoder for §1 that was written from this document and shares
no code with the crate. The tests check both decoders against each other.

## 4. Encoder-dictionary blob v2

`EncoderDict::to_bytes` writes, and `EncoderDict::from_bytes` reads, the encoder side of a dictionary: its bytes and two
match indexes, of 2^14 slots for blocks of 16 KiB or more and of 2^13 slots for shorter ones
([DESIGN.md](DESIGN.md#7-dictionaries) §7). A reloaded `EncoderDict` writes the same blocks as the one that was saved,
which is why both are stored: an index built from samples cannot be derived from the dictionary or from the other
index. Only encoders use the indexes. A decoder needs just the dictionary bytes, whichever index a
block was written with.

**The blob is a cache for the encoder; do not keep it as the only copy of a dictionary.** A later release may write a
new blob version and stop reading this one (`UnsupportedVersion`); when `from_bytes` fails, rebuild the indexes with
`EncoderDict::new` from the dictionary bytes. Keep those bytes (`as_bytes()`) separately, or recover them with
`Dict::from_encoder_blob`.

```
0   4   magic           53 44 4C 44 ("SDLD")
4   1   version         2
5   1   index config    0 (the only pair of indexes that this version defines)
6   1   index_bits      14 (of the large index; the small one has one bit less)
7   1   reserved        MUST be 0
8   4   dict_len        u32, 0..=65,535
12  n   dictionary      dict_len bytes
--  2×2^14  large index u16 each: a position in the dictionary, or 0
--  2×2^13  small index the same
--  8   checksum        u64, XXH3-64 (seed 0) of every byte before it
```

Version 1 had one index, of 2^14 slots of 4 bytes, and is no longer loaded.

**Frozen prefix.** The first `12 + dict_len` bytes (magic, version, three configuration bytes, `dict_len`, the
dictionary) have this layout in **every** blob version; only what follows the dictionary may change.
`Dict::from_encoder_blob` reads the dictionary of a blob of any version (and verifies the checksum of versions 1 and 2),
so data compressed with a saved blob stays readable.

| Rule | |
|---|---|
| Length | A version 2 blob is exactly `12 + dict_len + 32,768 + 16,384 + 8` bytes; MUST reject trailing bytes and truncation |
| Slot hash | For a position `p`, `x` = the 6 bytes at `p` as a little-endian integer, `h = (x << 16) × 0x9E3779B185EBCA87` modulo 2^64. The slot number is `h >> 50` in the large index and `h >> 51` in the small one |
| Slot validity | Every slot MUST be 0, or a position `p ≤ dict_len − 6` whose slot number is that of the slot. A 0 is an empty slot or position 0; an encoder need not tell which, because it compares the bytes at a position before it uses them. In a dictionary shorter than 6 bytes, every slot is 0. A blob that breaks this is an error even when its checksum is valid, so no blob can make the encoder read outside the dictionary |
| Versioning | A release either loads an old blob version or returns an error; it never misreads one ([DESIGN.md](DESIGN.md#10-versioning) §10) |

`EncoderDict::from_bytes` makes these checks, in this order:

| Check | Error |
|---|---|
| At least 5 bytes, and the magic | `BadHeader` |
| Version 2. It comes before the checksum, because another version may have another layout | `UnsupportedVersion(version)` |
| At least 20 bytes | `BadHeader` |
| Checksum over all bytes but the last 8. A truncated blob normally fails here | `Corrupt` |
| Index config 0 and `index_bits` 14 | `UnsupportedVersion(2)` |
| Reserved byte 0 | `Corrupt` |
| `dict_len` at most 65,535 | `DictTooLarge` |
| Exact length | `Corrupt` |
| Every slot | `Corrupt` |

`Dict::from_encoder_blob` makes these:

| Check | Error |
|---|---|
| At least 12 bytes, and the magic | `BadHeader` |
| `dict_len` at most 65,535 | `DictTooLarge` |
| The dictionary ends inside the blob | `Corrupt` |
| Versions 1 and 2 only: the checksum | `Corrupt` |
