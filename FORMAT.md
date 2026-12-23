# simdlz format specification

This document specifies the three formats that simdlz 0.1 reads and writes:

- the [block](#1-block), the unit of compression;
- the [frame](#2-frame-v2-optional-crate-feature-frame), an optional container of blocks;
- the [encoder-dictionary blob](#4-encoder-dictionary-blob-v2), a saved dictionary with its match indexes.

It is meant for anyone who writes a compatible encoder or decoder. A decoder needs §1, and §2 if it reads frames.
[§1.7](#17-worked-example) decodes a block by hand, and [§3](#3-test-vectors) lists the test vectors.

**Status:** until simdlz 0.1.0 is released, these formats can change without a new version. From that release on they are
frozen. Later kinds of blocks use an op count of 0 (§1.3), which today's decoder rejects. Any other change takes a new
frame version or blob version, which older decoders reject as well ([DESIGN.md](DESIGN.md#10-versioning) §10).

**Conventions**

- MUST, MUST NOT and MAY have the meaning of [RFC 2119](https://www.rfc-editor.org/rfc/rfc2119).
- Every multi-byte integer is **little-endian**. Bit 0 is the least significant bit. `a..b` includes `a` and excludes
  `b`; `a..=b` includes both.
- `raw_len` is the decoded length of a block, and `total` its encoded length. The block stores neither:
  the caller, or the frame, supplies both, and both MUST be exact.
- "MUST reject" means that the decoder returns an error. It never panics, loops without progress, or reads or writes
  outside its buffers.
- Names such as `Corrupt` are the errors that this crate returns. Another decoder can report errors differently. If
  input breaks several rules, any of their errors can be returned.

## 1. Block

A block holds 1 to 65,536 bytes of content. It is raw or coded.

- A **raw** block is the content itself.
- A **coded** block is a list of *ops*. An op copies some *literals* (bytes stored in the block), and then a *match*
  (bytes that came earlier, at a given *offset* back). Either can be missing. A coded block has four sections: a header
  of 2 bytes, the literals, the offsets and the tokens. A *token* is one byte that says what one op does.

A block does not store its own length or that of its content. The caller has to know `total` and `raw_len`.

### 1.1 Limits

| Name | Value | Rule |
|---|---|---|
| `raw_len` | 1..=65,536 | There is no empty block |
| `dict_len` | 0..=65,535 | 0 means no dictionary |
| `total` | 1..=`raw_len` | A block is never longer than its content. A coded block has at least 5 bytes |
| Offset | 5..=65,535 | 1 to 4 cannot occur: this follows from the rules, and needs no check of its own |

A block uses at most one dictionary. It lies directly before the content: offset `k` at output position `d` means output
byte `d − k` if `k ≤ d`, else dictionary byte `dict_len − (k − d)`.

### 1.2 Raw or coded

- `total = raw_len`: the block is raw. The content is the block.
- `total < raw_len`: the block is coded.
- `total > raw_len`: MUST reject.

A raw block has no header, so nothing in it can be checked.

### 1.3 Sections of a coded block

```
0   u16  header       the number of ops, and for short blocks a flag
2   --   literals     n_lit bytes: what the other sections leave
--  --   offsets      the last one first
--  --   tokens       n_ops bytes, the first one first; they end the block
```

**The header** is a little-endian integer.

| `raw_len` | Bits 0..15 | Bit 15 |
|---|---|---|
| Up to 4,096 | `n_ops`, the number of ops | 1: the block is *narrow*. 0: it is *wide* |
| More than 4,096 | The low 15 bits of `n_ops` | The top bit of `n_ops`. The block is wide |

A **narrow** block stores its offsets in 12 bits. It has no dictionary: a decoder that has one decodes the block as if
`dict_len` were 0. A **wide** block stores its offsets in 16 bits. It can be used with or without a dictionary.

**`n_ops` = 0 is reserved** for later kinds of blocks. In those, a byte that names the kind follows the header. A decoder
of this version MUST reject `n_ops` = 0, whatever bit 15 is.

To find the sections:

1. The tokens start at `total − n_ops`.
2. `n_off` is the number of tokens that take a new offset (§1.4).
3. The offsets take `2 × n_off` bytes in a wide block, and `1.5 × n_off` bytes, rounded up, in a narrow one. They end
   where the tokens start.
4. The literals are the bytes from 2 to the start of the offsets.

A decoder does not need `n_off` in advance. It can read the offsets from the start of the tokens downwards, one whenever
a token takes one, and check at the end that the sections meet.

### 1.4 Tokens

Tokens 0 to 237 have a match. The table is part of the format. Within a row, the tokens count up with the match length.
"New" means that the op takes the next offset of the block. "Last" means that it uses the same offset as the match
before it.

| Tokens | Offset | Literals | Match length |
|---|---|---|---|
| 0..=27 | new | 0 | 5..=32 |
| 28..=45 | new | 1 | 5..=19, 30..=32 |
| 46..=61 | new | 2 | 5..=18, 30, 32 |
| 62..=82 | new | 3 | 5..=20, 22, 28, 30..=32 |
| 83..=100 | new | 4 | 5..=16, 18..=19, 21, 30..=32 |
| 101..=118 | new | 5 | 5..=18, 20, 25, 29, 32 |
| 119..=134 | new | 6 | 5..=17, 19, 25, 28 |
| 135..=145 | new | 7 | 5..=14, 16 |
| 146..=156 | new | 8 | 5..=15 |
| 157..=163 | new | 9 | 5..=11 |
| 164..=170 | new | 10 | 5..=11 |
| 171..=176 | new | 11 | 5..=10 |
| 177..=182 | new | 12 | 5..=10 |
| 183..=187 | new | 13 | 5..=9 |
| 188..=193 | new | 14 | 5..=10 |
| 194..=198 | new | 15 | 5..=9 |
| 199..=230 | last | 0 | 1..=32 |
| 231..=235 | last | 1 | 5..=7, 15, 32 |
| 236 | last | 2 | 6 |
| 237 | last | 9 | 7 |

Tokens 238 to 255 have no match and no offset:

| Token | Literals |
|---|---|
| 238 | 32 |
| 239 | 48 |
| 240 to 255 | `token − 239`, so 1 to 16 |

Two examples: token 28 is a new offset, 1 literal and a match of 5 bytes. Token 43 is the same with a match of 30 bytes.

To check a copy of the table, write tokens 0 to 237 as triples of bytes, in order: 0 for new or 1 for last, the literals,
the match length. The XXH3-64 (seed 0) of these 714 bytes is `68226743475187b0`.

**How the table was made.** 60 of the tokens are there so that an encoder can write any literals and any match of 5 bytes
or more: a new offset without literals for matches of 5 to 32 bytes, and the last offset without literals for matches of
1 to 32 bytes. The other 178 are the ops that were used most often in a set of files compressed in blocks of 4 KiB, with
and without a dictionary. The files are generated JSON, CSV, key-value lines and binary records, source code in Rust, C
and Python, and a program file. None of them is in the benchmark. The tokens are sorted by offset, literals and length.

### 1.5 Offsets

The offsets are stored from the end to the start: the first offset that the ops take is right before the tokens. Each is
stored as it is, without subtracting 1.

- **Wide:** offset `i` (from 0) is the little-endian u16 that starts `2 × (i + 1)` bytes before the tokens.
- **Narrow:** two offsets take 3 bytes. Read as a little-endian integer of 24 bits, the first of the two is in the
  **high** 12 bits and the second in the low 12 bits. The first pair is in the 3 bytes right before the tokens, the next
  pair in the 3 bytes before those.
- **Narrow, with an odd number of offsets:** the last offset has 2 bytes, right after the literals. Read as a
  little-endian u16, the offset is in the high 12 bits. The low 4 bits are spare. An encoder MUST write 0 there. A
  decoder ignores them.

### 1.6 Decoding

Start with no output and no last offset. For each token, in order:

1. Copy the literals of the op to the output. They are the next ones of the literal section.
2. If the op has a match and takes a new offset, read it. It becomes the last offset.
3. If the op has a match, copy its bytes from that offset back to the output.

After the last op, copy the literals that are left to the output. There may be none.

The match of an op is never longer than its offset, so it does not overlap the bytes that it writes. A longer match, or
one that repeats a short pattern, is written as several ops with the last offset.

MUST reject:

| Rule that is broken | Error |
|---|---|
| `raw_len` is 0 | `EmptyInput` |
| `raw_len` is more than 65,536, or `total > raw_len` | `InputTooLarge` |
| `total < raw_len`, and `total` is less than 3 | `BadHeader` |
| `n_ops` is 0 | `Unsupported` |
| The tokens or the offsets do not fit between the header and the end of the block | `Corrupt` |
| The first op with a match does not take a new offset | `Corrupt` |
| An offset is less than the match length of an op that uses it, new or last | `Corrupt` |
| An offset is more than the bytes before the match: the output so far, with the literals of this op, and `dict_len` | `BadOffset` |
| The ops use more literals than there are | `Corrupt` |
| `n_lit` and the match lengths of all ops do not add up to `raw_len` | `LengthMismatch` |

An offset of 0 is less than any match length, so it is rejected too.

These checks do not find all damage: a damaged block can decode without error to wrong bytes. **A block carries no
magic, version, dictionary id or checksum.** They belong to the container (§1.9).

**Implementation notes**

- The lengths of an op are small, so a decoder can copy a fixed number of bytes for each op and advance by the real
  length. This is right only while there is enough room behind the op, in the block and in the output. A decoder has to
  check both.
- An offset can be less than 32 when the match is short. A copy of 32 bytes in one piece then also reads bytes that have
  not been written yet. The same holds for a copy of 16 bytes at an offset under 16. What it writes past the match is
  overwritten later, and in a valid block no such byte gets into the output. But the output may be memory that was
  never initialised, and in many languages reading that is undefined behaviour. A decoder then has to copy with
  operations that allow it, and must not branch on such bytes or compute with them.

### 1.7 Worked example

Both blocks decode to these 40 bytes, without a dictionary:

```
abcdefghabcdefghabcdefgh123abcde-123abc!
```

**The narrow block**, 25 bytes in hexadecimal:

```
05 80 61 62 63 64 65 66 67 68 31 32 33 2D 21 90 00 13 80 00 95 CE F2 00 1D
```

| Position | Bytes | Section | Meaning |
|---|---|---|---|
| 0 | `05 80` | header | `0x8005`. `raw_len` is at most 4,096, so bit 15 is the flag: narrow, and `n_ops` = 5 |
| 20 | `95 CE F2 00 1D` | tokens | The last 5 bytes: 25 − 5 = 20 |
| 15 | `90 00 13 80 00` | offsets | Tokens `95`, `00` and `1D` take a new offset. 3 offsets have 4.5 bytes, rounded up to 5 |
| 2 | `61 .. 68 31 32 33 2D 21` | literals | The 13 bytes that are left: `abcdefgh123-!` |

The offsets, from the tokens downwards:

- `13 80 00` is `0x008013`. The high 12 bits are `0x008` = 8, the first offset. The low 12 bits are `0x013` = 19, the
  second.
- `90 00` is `0x0090`. The high 12 bits are `0x009` = 9, the third offset. The spare bits are 0.

The ops:

| Token | Literals | Match | Offset | Output of the op | Length so far |
|---|---|---|---|---|---|
| `95` = 149 | 8 | 8 | 8, new | `abcdefgh` `abcdefgh` | 16 |
| `CE` = 206 | 0 | 8 | 8, last | `abcdefgh` | 24 |
| `F2` = 242 | 3 | none | | `123` | 27 |
| `00` = 0 | 0 | 5 | 19, new | `abcde` | 32 |
| `1D` = 29 | 1 | 6 | 9, new | `-` `123abc` | 39 |

One literal is left, `!`. It brings the output to 40 bytes, which is `raw_len`. The sums agree: 13 literals and
8 + 8 + 5 + 6 = 27 match bytes are 40.

**The same block, wide**, 26 bytes:

```
05 00 61 62 63 64 65 66 67 68 31 32 33 2D 21 09 00 13 00 08 00 95 CE F2 00 1D
```

Only the header and the offsets differ: `08 00` is the first offset, then downwards `13 00` and `09 00`.

### 1.8 Rules for encoders

- A coded block MUST be shorter than its content. Otherwise the encoder writes a raw block. This crate does so unless a
  coded block saves more than 1/64 of `raw_len` (rounded down).
- An encoder never needs `n_ops` = 0. A block without a match would not be shorter than its content, so it is raw.
- The header holds every op count that can occur. An op takes at least one byte of the block, so in a block that is
  shorter than its content `n_ops` is less than `raw_len`: at most 65,535, and at most 4,095 when bit 15 is the flag.
- An encoder MUST NOT write a narrow block if it was given a dictionary with at least one byte. This crate writes a
  narrow block whenever there is none and `raw_len` is at most 4,096.
- Any match of 5 bytes or more, at an offset of 5 or more, can be written. Take the literals in ops of 48, 32 and up to
  16. Then write the match in pieces that are not longer than 32 bytes or than the offset: the first with the new offset,
  and at least 5 bytes long, the others with the last one.
- To write a pattern that repeats at an offset under 5, use a multiple of that offset.

The format does not fix the encoder's choices: different encoders may write different valid blocks for the same input.
For one version of this crate, the encoder's output depends only on the input, the dictionary (its bytes and match
index) and the level ([DESIGN.md](DESIGN.md#3-guarantees) §3). It is the same on every CPU.

### 1.9 What a container can rely on

A container stores blocks one after another, for example in a file or a stream. Later kinds of blocks will keep to these
rules as well:

- **A block needs three things to be decoded:** its own bytes, `raw_len` and the dictionary, if it was written with one.
- **Blocks are independent.** Nothing carries over from the block before: no output, no last offset, no table. Blocks can
  be decoded in any order, and at the same time.
- **`total` is 1 to `raw_len`,** and `total = raw_len` means that the block is stored raw.
- **The first two bytes of a coded block show a later kind:** `n_ops` is 0, and the next byte names the kind.

A container has to store or imply `total` and `raw_len`, and which dictionary was used. A wrong `raw_len` can change how
the block is read (raw or coded, narrow or wide), so a checksum of the container should cover the two lengths as well as
the block.

## 2. Frame v2 (optional, crate feature `frame`)

A frame is a self-describing container of blocks for callers with no framing of their own. The content size is
part of the header, so it must be known before the frame is written.

```
0   4   magic            53 44 4C 5A  ("SDLZ")
4   1   version          2; MUST reject any other value
5   1   flags            bit 0 = dict_id present, bit 1 = content checksum present; bits 2..=7 reserved, MUST be 0
6   1   block_log2       8..=16: every block but the last decodes to 1 << block_log2 bytes; MUST reject others
7   1   reserved         MUST be 0
8   8   content_size     u64, decoded bytes of the whole frame (0 is valid: no blocks follow)
16  4   dict_id          u32, only if flags bit 0
--  1   header_check     low byte of XXH3-64 of all header bytes before it
--      blocks           content_size / block size, rounded up: that many blocks of §1, each after its length:
                         u16, total − 1
--  4   content_check    u32, only if flags bit 1: low 32 bits of XXH3-64 of the decoded content
```

XXH3-64 is the 64-bit XXH3 hash with seed 0, as defined in the
[xxHash specification](https://github.com/Cyan4973/xxHash/blob/dev/doc/xxhash_spec.md). The frame and the
encoder-dictionary blob (§4) use no other hash function for their checksums.

| Rule | |
|---|---|
| Decoded lengths | The `raw_len` of every block is the block size, except that the last block has the remainder. They are not stored |
| Encoded lengths | A block has 1 to 65,536 bytes, so `total − 1` always fits in a u16. MUST reject a block that extends past the end of the block section |
| `dict_id` | Low 32 bits of XXH3-64 of the dictionary bytes. With bit 0 set, the decoder MUST reject the frame unless it is given a dictionary with this id. With bit 0 clear, blocks use no dictionary, and one that the decoder is given is ignored |
| Dictionary scope | Every block of the frame uses the same dictionary; blocks stay independent |
| Trailing bytes | MUST reject bytes after the last field. Concatenated frames are not a frame |
| Limits | A block with its length takes at least 3 bytes, so `content_size ≤ (bytes of the block section / 3, rounded down) × block size`. A decoder MUST check that, and the caller's limit, before it allocates from `content_size` |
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
02                       version 2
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
| D1: valid blocks | Raw blocks; the example of §1.7; narrow and wide blocks with even and odd numbers of offsets, with and without a dictionary; the shortest and longest coded blocks; the most ops; the largest offsets; matches that reach the first byte of the dictionary; random ops |
| D2: invalid blocks | One block or more for each rule of §1.6, narrow, wide and with a dictionary |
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
