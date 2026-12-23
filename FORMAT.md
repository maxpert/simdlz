# simdlz format specification

This document specifies the three formats that simdlz 0.1 reads and writes:

- the [block](#1-block), the unit of compression;
- the [frame](#2-frame-v2-optional-crate-feature-frame), an optional container of blocks;
- the [encoder-dictionary blob](#4-encoder-dictionary-blob-v2), a saved dictionary with its match indexes.

It is meant for anyone who writes a compatible encoder or decoder. A decoder needs §1, and §2 if it reads frames.
[§1.7](#17-worked-example) decodes a block by hand and [§2.7](#27-worked-example) a frame. [§3](#3-test-vectors) lists
the test vectors.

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
  input breaks several rules, any of their errors can be returned; for frames, §2.6 is stricter.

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

A frame holds content of any length. It is a header and a list of *records*, with one block of §1 in each. It stores all
that §1.9 asks of a container.

A frame can be written and read as a stream:

- A writer does not need to know the content size. It can write each record as soon as it has the content of one block.
- A writer can send what it has at any time (*flush*), in a short record, and go on with the same frame.
- A reader takes the bytes in order. It needs memory for one record and one decoded block, however long the frame is.
- Each record has a check of its stored bytes, so a reader finds damage before it decodes the block.

```
header | record 0 | record 1 | .. | last record | trailer (optional)
```

`low32(x)` is the low 32 bits of XXH3-64 of the bytes `x`, with seed 0. XXH3-64 is defined in the
[xxHash specification](https://github.com/Cyan4973/xxHash/blob/dev/doc/xxhash_spec.md). The frame and the
encoder-dictionary blob (§4) use no other hash function.

### 2.1 Header

The header has 8 to 20 bytes:

```
0   4   magic            53 44 4C 5A  ("SDLZ")
4   1   version          2
5   1   flags            bit 0      dict_id is present
                         bit 1      every record has a check
                         bit 2      content_size is present
                         bit 3      a trailer follows the last record
                         bit 4      reserved for a checksum of the content; MUST be 0
                         bits 5..8  reserved; MUST be 0
6   1   block_log2       8..=16. The block size BS is 1 << block_log2: 256 to 65,536 bytes
--  8   content_size     u64, only if flags bit 2 is set: the length of the content of this frame
--  4   dict_id          u32, only if flags bit 0 is set: low32(the bytes of the dictionary)
--  1   header_check     the low byte of H
```

**`H`** is `low32(all bytes of the header before header_check)`. The checks of the records use all 32 bits of it.

The first 6 bytes tell how long the header is: 8 bytes, 8 more with bit 2 and 4 more with bit 0. The reserved bits do
not change that, and never will in version 2. So a reader can verify `header_check` first, and then report a reserved bit
as `Unsupported` and not as damage.

**The dictionary.** With flags bit 0, all blocks of the frame use the same dictionary, and a reader needs one with this
`dict_id`. Without it, no block uses one, and a reader ignores one that it is given.

Version 1 had another layout. This crate no longer reads it.

### 2.2 Records

```
0   3   word             u24: bits 0..17   total, the length of the block in bytes
                              bit 17       last: this is the last record
                              bit 18       short: this is not the last record, and raw_len is stored
                              bits 19..24  reserved; MUST be 0
3   2   raw_len − 1      u16, only if short is 1, or last is 1 and total is not 0
--  n   block            total bytes: a block of §1
--  4   check            u32, only if flags bit 1 is set
```

There are four kinds:

| Record | `last` | `short` | `total` | `raw_len` | Bytes before the block |
|---|---|---|---|---|---|
| Full block | 0 | 0 | 1..=BS | BS. It is not stored | 3 |
| Short block | 0 | 1 | 1..=`raw_len` | 1..=BS. It is stored, less 1 | 5 |
| Last block | 1 | 0 | 1..=`raw_len` | 1..=BS. It is stored, less 1 | 5 |
| Empty end | 1 | 0 | 0 | 0. There is no block | 3 |

- Exactly one record has `last` = 1. It ends the list.
- The content is the decoded blocks, one after another. If `content_size` is present, it MUST be their length.
- As in §1.2, `total = raw_len` means that the block is raw.
- `last` and `short` are never both 1, and a short block is never empty: `total` = 0 needs `last`.
- Short blocks can be anywhere before the last record, in any number. **So a block does not always start at a multiple of
  BS in the content.** An index of the blocks has to store where each starts in the content, as well as where its record
  starts in the frame.

A frame can end its content in two ways: with a last block, which can be a full one, or with an empty end behind another
block. A writer that has just filled a block and does not know whether more follows writes a full block. If nothing
follows, it writes an empty end. Both ways are valid with and without `content_size`.

### 2.3 Checks

The check of record `i`, counted from 0:

```
check(i)  = low32(record i without its check) + H + i + check(i − 1)      modulo 2^32
check(−1) = 0
```

The hash covers the word, the stored `raw_len` and the block. The checks form a chain: each depends on all records before
it, and on the header. So a record that is damaged, missing, repeated, moved or from another frame does not fit.

This holds for a reader that starts at record 0 and uses the check that it has computed for the record before. A reader
that jumps to record `i` > 0 takes the 4 bytes before that record, which are `check(i − 1)`, as they are. It notices
damage in these bytes and in the record, and a wrong `i`. It does not notice that both come from another frame with the
same header, or that something is wrong further ahead.

### 2.4 Trailer

If flags bit 3 is set, this follows the last record:

```
0   4   tag              u32: what the opaque bytes are
4   4   n                u32: how many there are
8   4   n_check          low32(the 8 bytes of tag and n) + H, modulo 2^32
12  n   opaque bytes
```

| `tag` | Meaning |
|---|---|
| 0 | Private data of the application |
| 1..=0xFFFF | Reserved for this specification, for example for an index of the blocks. None is defined yet, and others MUST NOT write them |
| 0x10000 and up | Free for others, who choose a tag of their own. There is no register of them, so two may choose the same |

A reader MUST verify `n_check`, also if the records have no checks. It MUST skip the `n` bytes of every tag that it does
not know: an unknown tag is not an error. It does not have to store the bytes. Damage in them is not noticed, so what is
stored there needs a checksum of its own.

The length is in front, so a reader that starts at the end of a file does not find it there. Data that is to be found
from the end can close with a footer of its own, inside the `n` bytes: for example its length and a magic number.

This crate does not write a trailer, and skips every tag.

### 2.5 Joined frames

Frames can be joined: the content of the whole is the contents of the frames, one after another. `frame::decompress`
reads one frame or more, up to the end of its input. Any other bytes behind a frame are an error, zeros included. Each
frame has its own options. The checks do not show that a whole frame is missing or in the wrong place.

### 2.6 Rules for readers

The rules are in the order in which a reader checks them. It MUST check each as soon as it has the bytes for it, so it
does not wait for a block that it will reject. The first rule that is broken gives the error.

| Where | MUST reject | Error |
|---|---|---|
| Anywhere | The input ends before the field, the block or the trailer is complete. Also an input without any bytes | `Truncated` |
| Header | A byte of the magic is wrong, also if fewer than 4 bytes are there | `BadMagic` |
| | Another version | `UnsupportedVersion(version)` |
| | A wrong `header_check` | `BadHeader` |
| | A reserved flag is set, whatever `block_log2` is | `Unsupported` |
| | `block_log2` is out of range | `BadHeader` |
| | A dictionary is needed: none is given; one with another id is given | `DictRequired`; `DictMismatch` |
| | `content_size` is over the caller's limit | `LimitExceeded` |
| Record | A reserved bit of the word is set | `Corrupt` |
| | `last` and `short` are both set | `Corrupt` |
| | `total` is 0 without `last` | `Corrupt` |
| | `raw_len` is over BS, or `total` is over `raw_len` | `Corrupt` |
| | With this record, the content is longer than `content_size`. Or it is the last one, and the content is shorter | `Corrupt` |
| | With this record, the content is longer than the caller's limit | `LimitExceeded` |
| | A wrong `check` | `ChecksumMismatch` |
| | An invalid block | The error of the block (§1.6) |
| Trailer | A wrong `n_check` | `ChecksumMismatch` |

- A reader needs no look-ahead. The first 3 bytes of a record tell whether `raw_len` follows, and then where it ends.
- The caller's limit holds for the content of all joined frames together.
- **A few bytes can claim a large `content_size`.** A reader MUST check the caller's limit first. It MUST NOT allocate
  memory from `content_size` alone. The coded blocks of §1 decode to less than 32 times their length, so the content is
  less than 32 times as long as the frame. This is not a rule for frames: later kinds of blocks may be shorter.

**What is noticed.** With checks, a reader that starts at record 0 misses damaged, missing, repeated or moved records
once in 2^32 times. **Without checks, damage may go unnoticed:** in a raw block all of it, and in a coded one much of
it. A truncated frame is always noticed, because it has no last record. Joined frames that are cut exactly between two
frames are not. A damaged header passes `header_check` once in 256 times. Then the first check of a record fails, if
there are checks.

**What is not noticed.** The checks cover the stored bytes. They do not find an error of the encoder or decoder. **They
are no protection against an attacker:** XXH3 is not a cryptographic hash. Anyone can make a frame with valid checks.

### 2.7 Worked example

An empty frame with checks and blocks of 4 KiB has 15 bytes:

```
53 44 4C 5A              magic
02                       version 2
02                       flags: checks
0C                       block_log2 = 12: BS = 4,096
CA                       header_check: H = 0xCE6E74CA
00 00 02                 word 0x020000: last, total = 0
FA D3 14 64              check: low32(00 00 02) = 0x95A65F30, + H + 0 + 0 = 0x6414D3FA
```

The second frame has checks, BS = 256 and no `content_size`. Its content has 259 bytes: `abcdefgh` 32 times, then `123`.

```
53 44 4C 5A 02 02 08     magic, version 2, flags: checks, block_log2 = 8
1F                       header_check: H = 0xBF70FE1F

18 00 00                 word 0x000018: not last, total = 24. So raw_len = BS = 256
09 80 61 62 63 64 65 66  the block of 24 bytes, a narrow one
67 68 00 02 10 80 00 95
0B 1B E6 E6 E6 E6 E6 E6
17 61 76 F0              check(0) = low32(the 27 bytes) + H + 0 + 0
                                  = 0x310562F8 + 0xBF70FE1F = 0xF0766117

03 00 02                 word 0x020003: last, total = 3
02 00                    raw_len − 1 = 2, so raw_len = 3 = total: the block is raw
31 32 33                 the block: 123
21 5C 4B 8C              check(1) = low32(the 8 bytes) + H + 1 + check(0)
                                  = 0xDC63FCEA + 0xBF70FE1F + 1 + 0xF0766117
                                  = 0x8C4B5C21 modulo 2^32
```

It has 8 + 31 + 12 = 51 bytes.

The third frame has checks, BS = 256 and a trailer. Its writer flushed after `abc`, and then the content was over.

```
53 44 4C 5A 02 0A 08     magic, version 2, flags: checks and trailer, block_log2 = 8
CC                       header_check: H = 0xE7637BCC

03 00 04                 word 0x040003: short, total = 3
02 00                    raw_len − 1 = 2, so raw_len = 3 = total: the block is raw
61 62 63                 the block: abc
2A 27 C5 E2              check(0) = low32(the 8 bytes) + H + 0 + 0
                                  = 0xFB61AB5E + 0xE7637BCC = 0xE2C5272A modulo 2^32

00 00 02                 word 0x020000: last, total = 0
27 02 CF 5F              check(1) = low32(00 00 02) + H + 1 + check(0)
                                  = 0x95A65F30 + 0xE7637BCC + 1 + 0xE2C5272A
                                  = 0x5FCF0227 modulo 2^32

00 00 00 00              tag 0: private data
02 00 00 00              n = 2
8C EB 1D 7A              n_check = low32(the 8 bytes) + H
                                 = 0x92BA6FC0 + 0xE7637BCC = 0x7A1DEB8C modulo 2^32
68 69                    the opaque bytes: hi
```

It has 8 + 12 + 7 + 14 = 41 bytes.

### 2.8 Rules for writers

- A writer writes a dictionary's id if it was given a dictionary, and then uses it for every block. A block that does not
  need it can still be raw.
- A block that is neither short nor the last one has exactly BS bytes of content. A full block can also be written as a
  short one, but that takes 2 bytes more.
- One content has several valid frames. They differ in the block size, the checks, `content_size`, the short blocks, the
  end, the trailer and the blocks (§1.8). Compare contents and not frames.

`frame::compress` has the whole content, so it never writes a short block. It writes `content_size` only if the content
is longer than one block, and ends with the last block, never with an empty end behind a full block. Empty content is a
header and an empty end. So content in one block takes 17 bytes more than the block, with checks and without a
dictionary. Longer content takes 18 bytes more than its blocks, and 7 for each of them.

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
| F1: frames | Frames of `frame::compress`: zero, one and several blocks, with and without a dictionary and checks |
| T1: training | Digests of trained dictionaries. They pin the crate's trainer, which is not part of a format |

[`format.rs`](simdlz/tests/common/format.rs) is a simple decoder for §1 that was written from this document and shares
no code with the crate. [`frame.rs`](simdlz/tests/common/frame.rs) is a reader and writer for §2, made in the same way.
The tests check them and the crate against each other.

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
