# simdlz format specification

This document specifies the three formats that simdlz 0.1 reads and writes:

- the [block](#1-block), the unit of compression;
- the [frame](#2-frame-v3-optional-crate-feature-frame), an optional container of blocks;
- the [encoder-dictionary blob](#4-encoder-dictionary-blob-v2), a saved dictionary with its match indexes.

It is meant for anyone who writes a compatible encoder or decoder. A decoder needs §1, and §2 if it reads frames.
[§1.7](#17-worked-example) decodes a block by hand and [§2.7](#27-worked-example) a frame. [§3](#3-test-vectors) lists
the test vectors.

**Status:** until simdlz 0.1.0 is released, these formats can change without a new version. From that release on they
are frozen. Later kinds of blocks use an op count of 0 (§1.3), which today's decoder rejects. Any other change takes a
new frame version or blob version, which older decoders reject as well ([DESIGN.md](DESIGN.md#10-versioning) §10).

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

A block holds 1 to 1,048,576 bytes of content. With up to 65,536 bytes, it is raw or coded. A **long** block, with
more, is a row of *parts*, each of which is raw or coded (§1.10). Up to there, this section describes blocks of up to
65,536 bytes.

- A **raw** block is the content itself.
- A **coded** block is a list of *ops*. An op copies some *literals* (bytes stored in the block), and then a *match*
  (bytes that came earlier, at a given *offset* back). Either can be missing. A coded block has four sections: a header
  of 2 bytes, the literals, the offsets and the tokens. A *token* is one byte that says what one op does.

A block does not store its own length or that of its content. The caller has to know `total` and `raw_len`.

### 1.1 Limits

| Name | Value | Rule |
|---|---|---|
| `raw_len` | 1..=1,048,576 | There is no empty block. With a dictionary, also an empty one that the caller gives, this crate takes at most 65,536 |
| `dict_len` | 0..=65,535 | 0 means no dictionary |
| `total` | 1..=`raw_len` | A block of up to 65,536 bytes is never longer than its content. A longer one can have 3 bytes more for each part. A coded block has at least 5 bytes |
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
0   u16  header       the length of the tokens, and for short blocks a flag
2   --   literals     n_lit bytes: what the other sections leave
--  --   offsets      the last one first
--  --   tokens       n_ops bytes, the first one first; they end the block. One op
                      has one byte, or two if its match is long (§1.4)
```

**The header** is a little-endian integer.

| `raw_len` | Bits 0..15 | Bit 15 |
|---|---|---|
| Up to 4,096 | `n_ops`, the number of bytes in the token section | 1: the block is *narrow*. 0: it is *wide* |
| More than 4,096 | The low 15 bits of `n_ops` | The top bit of `n_ops`. The block is wide |

A **narrow** block stores its offsets in 12 bits. It has no dictionary: a decoder that has one decodes the block as if
`dict_len` were 0. A **wide** block stores its offsets in 16 bits. It can be used with or without a dictionary.

**`n_ops` = 0 is reserved** for later kinds of blocks. In those, a byte that names the kind follows the header. A
decoder of this version MUST reject `n_ops` = 0, whatever bit 15 is.

To find the sections:

1. The tokens start at `total − n_ops`.
2. `n_off` is the number of tokens that take a new offset (§1.4). The byte behind a long token is not a token.
3. The offsets take `2 × n_off` bytes in a wide block, and `1.5 × n_off` bytes, rounded up, in a narrow one. They end
   where the tokens start.
4. The literals are the bytes from 2 to the start of the offsets.

A decoder does not need `n_off` in advance. It can read the offsets from the start of the tokens downwards, one whenever
a token takes one, and check at the end that the sections meet.

### 1.4 Tokens

Tokens 0 to 234 have a match of up to 32 bytes. The table is part of the format. Within a row, the tokens count up with
the match length. "New" means that the op takes the next offset of the block. "Last" means that it uses the same offset
as the match before it.

| Tokens | Offset | Literals | Match length |
|---|---|---|---|
| 0..=27 | new | 0 | 5..=32 |
| 28..=45 | new | 1 | 5..=19, 30..=32 |
| 46..=61 | new | 2 | 5..=18, 30, 32 |
| 62..=81 | new | 3 | 5..=20, 22, 28, 31..=32 |
| 82..=97 | new | 4 | 5..=16, 18..=19, 21, 32 |
| 98..=115 | new | 5 | 5..=18, 20, 25, 29, 32 |
| 116..=131 | new | 6 | 5..=17, 19, 25, 28 |
| 132..=142 | new | 7 | 5..=14, 16 |
| 143..=153 | new | 8 | 5..=15 |
| 154..=160 | new | 9 | 5..=11 |
| 161..=167 | new | 10 | 5..=11 |
| 168..=173 | new | 11 | 5..=10 |
| 174..=179 | new | 12 | 5..=10 |
| 180..=184 | new | 13 | 5..=9 |
| 185..=190 | new | 14 | 5..=10 |
| 191..=195 | new | 15 | 5..=9 |
| 196..=227 | last | 0 | 1..=32 |
| 228..=232 | last | 1 | 5..=7, 15, 32 |
| 233 | last | 2 | 6 |
| 234 | last | 9 | 7 |

Tokens 235 to 252 have no match and no offset:

| Token | Literals |
|---|---|
| 235 | 32 |
| 236 | 48 |
| 237 to 252 | `token − 236`, so 1 to 16 |

Tokens 253 to 255 are *long*. The byte `b` right behind such a token, 0 to 255, belongs to it: it says how long the
match is. It counts in `n_ops`, so `n_ops` is the number of bytes in the token section. A long token has no literals.

| Token | Offset | Match length |
|---|---|---|
| 253 | new | 33 + `b`, so 33 to 288 |
| 254 | last | 33 + `b`, so 33 to 288 |
| 255 | last | 256 × (1 + `b`), so 256 to 65,536 |

Two examples: token 28 is a new offset, 1 literal and a match of 5 bytes. Token 43 is the same with a match of 30 bytes.

To check a copy of the table, write tokens 0 to 234 as triples of bytes, in order: 0 for new or 1 for last, the
literals, the match length. The XXH3-64 (seed 0) of these 705 bytes is `35dce43498adcc91`.

**What an encoder needs.** It can write any literals and any match of 5 bytes or more with tokens 0 to 27, 196 to 227
and 235 to 252. Long tokens make long matches smaller, and the other tokens combine common pairs.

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

The match of an op with a token below 253 is never longer than its offset, so it does not overlap the bytes that it
writes. A longer match, or one that repeats a short pattern, is written as several ops with the last offset.

The match of a long token needs an offset of at least 32, and can be longer than its offset. Then it repeats the bytes
that it has written: the result is that of a copy byte by byte.

**The end of the dictionary.** A match that starts in the dictionary MUST end there. It cannot go on in the output: an
encoder writes a match of its own, or literals, for what follows. A decoder need not find a match that breaks this rule.
It MAY reject the block, or give any bytes for that match. This does not apply to parts (§1.10), where the bytes before
the part are output as well.

MUST reject:

| Rule that is broken | Error |
|---|---|
| `raw_len` is 0 | `EmptyInput` |
| `raw_len` is more than 1,048,576, or more than 65,536 with a dictionary; or `total > raw_len` for a block of up to 65,536 bytes or a part | `InputTooLarge` |
| `total < raw_len`, and `total` is less than 3 | `BadHeader` |
| `n_ops` is 0 | `Unsupported` |
| The tokens or the offsets do not fit between the header and the end of the block | `Corrupt` |
| The first op with a match does not take a new offset | `Corrupt` |
| The last token is long and has no byte behind it | `Corrupt` |
| An offset is less than the match length of an op that uses it, new or last. For a long token: less than 32 | `Corrupt` |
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
05 80 61 62 63 64 65 66 67 68 31 32 33 2D 21 90 00 13 80 00 92 CB EF 00 1D
```

| Position | Bytes | Section | Meaning |
|---|---|---|---|
| 0 | `05 80` | header | `0x8005`. `raw_len` is at most 4,096, so bit 15 is the flag: narrow, and `n_ops` = 5 |
| 20 | `92 CB EF 00 1D` | tokens | The last 5 bytes: 25 − 5 = 20 |
| 15 | `90 00 13 80 00` | offsets | Tokens `92`, `00` and `1D` take a new offset. 3 offsets have 4.5 bytes, rounded up to 5 |
| 2 | `61 .. 68 31 32 33 2D 21` | literals | The 13 bytes that are left: `abcdefgh123-!` |

The offsets, from the tokens downwards:

- `13 80 00` is `0x008013`. The high 12 bits are `0x008` = 8, the first offset. The low 12 bits are `0x013` = 19, the
  second.
- `90 00` is `0x0090`. The high 12 bits are `0x009` = 9, the third offset. The spare bits are 0.

The ops:

| Token | Literals | Match | Offset | Output of the op | Length so far |
|---|---|---|---|---|---|
| `92` = 146 | 8 | 8 | 8, new | `abcdefgh` `abcdefgh` | 16 |
| `CB` = 203 | 0 | 8 | 8, last | `abcdefgh` | 24 |
| `EF` = 239 | 3 | none | | `123` | 27 |
| `00` = 0 | 0 | 5 | 19, new | `abcde` | 32 |
| `1D` = 29 | 1 | 6 | 9, new | `-` `123abc` | 39 |

One literal is left, `!`. It brings the output to 40 bytes, which is `raw_len`. The sums agree: 13 literals and
8 + 8 + 5 + 6 = 27 match bytes are 40.

**The same block, wide**, 26 bytes:

```
05 00 61 62 63 64 65 66 67 68 31 32 33 2D 21 09 00 13 00 08 00 92 CB EF 00 1D
```

Only the header and the offsets differ: `08 00` is the first offset, then downwards `13 00` and `09 00`.

### 1.8 Rules for encoders

- A coded block MUST be shorter than its content. Otherwise the encoder writes a raw block. This crate does so unless a
  coded block saves more than 1/64 of `raw_len` (rounded down).
- A match that starts in the dictionary MUST end there (§1.6).
- An encoder never needs `n_ops` = 0. A block without a match would not be shorter than its content, so it is raw.
- The header holds every `n_ops` that can occur. It counts bytes of the block, so in a block that is
  shorter than its content `n_ops` is less than `raw_len`: at most 65,535, and at most 4,095 when bit 15 is the flag.
- An encoder MUST NOT write a narrow block if it was given a dictionary with at least one byte. This crate writes a
  narrow block whenever there is none and `raw_len` is at most 4,096.
- Any match of 5 bytes or more, at an offset of 5 or more, can be written. Take the literals in ops of 48, 32 and up to
  16. Then write the match in pieces with tokens below 253, not longer than 32 bytes or than the offset: the first with
  the new offset, and at least 5 bytes long, the others with the last one.
- This crate writes long tokens for matches of 97 bytes or more at an offset of 32 or more.
- To write a pattern that repeats at an offset under 5, use a multiple of that offset.

The format does not fix the encoder's choices: different encoders may write different valid blocks for the same input.
For one version of this crate, the encoder's output depends only on the input, the dictionary (its bytes and match
index) and the level ([DESIGN.md](DESIGN.md#3-guarantees) §3). It is the same on every CPU.

### 1.9 What a container can rely on

A container stores blocks one after another, for example in a file or a stream. Later kinds of blocks will keep to these
rules as well:

- **A block needs three things to be decoded:** its own bytes, `raw_len` and the dictionary, if it was written with one.
- **Blocks are independent.** Nothing carries over from the block before: no output, no last offset, no table. Blocks
  can be decoded in any order, and at the same time.
- **For blocks of up to 65,536 bytes, `total` is 1 to `raw_len`,** and `total = raw_len` means that the block is stored
  raw. A longer block has at most 3 bytes more than its content for each part.
- **The first two bytes of a coded block or part show a later kind:** `n_ops` is 0, and the next byte names the kind.

A container has to store or imply `total` and `raw_len`, and which dictionary was used. A wrong `raw_len` can change how
the block is read (raw or coded, narrow or wide), so a checksum of the container should cover the two lengths as well as
the block.

### 1.10 Long blocks

A block with `raw_len` over 65,536 is a row of parts. Each part has 65,536 bytes of the content, and the last one what
is left, 1 to 65,536 bytes.

```
0   u24  part_total   the length of part 0 in bytes
3   --   part 0
--  u24  part_total   the length of part 1
--  --   part 1
..
```

`raw_len` alone tells that a block is long. It has parts also if none of them can be compressed: there is no raw form
for all of it.

**A part is a block** as in §1.2 to §1.6, with `part_total` for `total` and the length of its content for `raw_len`. It
is raw if both are equal. Each part has its own ops, and no last offset at its start. There is one difference: the
output of the parts before it takes the place of the dictionary.

- An offset can go back into earlier parts, up to 65,535 bytes. Offset `k` at position `d` of the whole output means
  output byte `d − k`. It MUST NOT go to before the start of the block.
- A match can run from an earlier part into this one: the bytes are next to each other in the output.
- A last part of up to 4,096 bytes can be narrow. Then its offsets do not reach the parts before it. This crate writes
  it wide.

So parts are decoded in order. To decode one, a decoder needs the last 65,535 bytes of output. It can stop after any
part. Two long blocks are independent, like all blocks.

MUST reject, in addition to §1.6 for each part:

| Rule that is broken | Error |
|---|---|
| A `part_total` or the bytes of a part are not all there | `Corrupt` |
| Bytes are left behind the last part | `LengthMismatch` |

A `part_total` of 0 is less than 3, so it is a `BadHeader`.

## 2. Frame v3 (optional, crate feature `frame`)

A frame holds content of any length. The content is cut into blocks of up to 1 MiB. No block refers to another one. The
frame is a header and a list of *records*. A record holds up to 65,536 bytes of content, so a longer block takes several
records, one for each part of it (§1.10). The frame stores all that §1.9 asks of a container.

A frame can be written and read as a stream:

- A writer does not need to know the content size. It can write each record as soon as it has the content of it. It
  never has to hold a whole block.
- A writer can send what it has at any time (*flush*), in a short record, and go on with the same block.
- A reader takes the bytes in order. It needs memory for one record, and for what the record gives and can refer to: one
  decoded block, or 128 KiB if that is less. It does not matter how long the frame is.
- Each record has a check of its stored bytes, so a reader finds damage before it decodes the record.

```
header | record 0 | record 1 | .. | last record | trailers (optional)
```

`low32(x)` is the low 32 bits of XXH3-64 of the bytes `x`, with seed 0. XXH3-64 is defined in the
[xxHash specification](https://github.com/Cyan4973/xxHash/blob/dev/doc/xxhash_spec.md). The frame and the
encoder-dictionary blob (§4) use no other hash function.

### 2.1 Header

The header has 8 to 20 bytes:

```
0   4   magic            53 44 4C 5A  ("SDLZ")
4   1   version          3
5   1   flags            bit 0      dict_id is present
                         bit 1      every record has a check
                         bit 2      content_size is present
                         bit 3      one or more trailers follow the last record
                         bit 4      reserved for a checksum of the content; MUST be 0
                         bits 5..8  reserved; MUST be 0
6   1   block_log2       8..=20. The block size BS is 1 << block_log2: 256 bytes to 1 MiB.
                         With a dictionary at most 16: 65,536 bytes
--  8   content_size     u64, only if flags bit 2 is set: the length of the content of this frame
--  4   dict_id          u32, only if flags bit 0 is set: low32(the bytes of the dictionary)
--  1   header_check     the low byte of H
```

**`H`** is `low32(all bytes of the header before header_check)`. The checks of the records use all 32 bits of it.

The first 6 bytes tell how long the header is: 8 bytes, 8 more with bit 2 and 4 more with bit 0. The reserved bits do
not change that, and never will in version 3. So a reader can verify `header_check` first, and then report a reserved
bit as `Unsupported` and not as damage.

**The dictionary.** With flags bit 0, all blocks of the frame use the same dictionary, and a reader needs one with this
`dict_id`. Without it, no block uses one, and a reader ignores one that it is given.

### 2.2 Records

```
0   3   word             u24: bits 0..17   total, the length of the part in bytes
                              bit 17       last: this is the last record
                              bit 18       short: this is not the last record, and raw_len is stored
                              bit 19       joined: this record goes on in the block of the record before
                              bits 20..24  reserved; MUST be 0
3   2   raw_len − 1      u16, only if short is 1, or last is 1 and total is not 0
--  n   part             total bytes, raw or coded
--  4   check            u32, only if flags bit 1 is set
```

A record that is full has `R` bytes of content: BS, or 65,536 if BS is more. There are four kinds:

| Record | `last` | `short` | `total` | `raw_len` | Bytes before the part |
|---|---|---|---|---|---|
| Full | 0 | 0 | 1..=R | R. It is not stored | 3 |
| Short | 0 | 1 | 1..=`raw_len` | 1..=R. It is stored, less 1 | 5 |
| Last | 1 | 0 | 1..=`raw_len` | 1..=R. It is stored, less 1 | 5 |
| Empty end | 1 | 0 | 0 | 0. There is no part | 3 |

- Exactly one record has `last` = 1. It ends the list.
- The content is the decoded records, one after another. If `content_size` is present, it MUST be their length.
- As in §1.2, `total = raw_len` means that the part is raw.
- `last` and `short` are never both 1, and a short record is never empty: `total` = 0 needs `last`.

**Blocks.** A record with `joined` = 0 that has content starts a block. One with `joined` = 1 goes on in the block of the
record before it. Its content is a part as in §1.10: its offsets can go back up to 65,535 bytes in the same block, and
MUST NOT go to before the start of the block. So a record that starts a block needs nothing from before it. These rules
hold in a block:

- It has at most BS bytes. The next record after that starts a new block.
- **A record MUST NOT run past a multiple of 65,536 bytes of its block.** So a full record in a block of more than
  65,536 bytes starts at such a multiple. A short one can end anywhere before the next multiple, or at it.
- With a dictionary, `joined` is always 0: each record is a block of its own.
- The first record of a frame, a record at a point of the index (§2.4) and an empty end have `joined` = 0.

There is no `part_total` as in §1.10, because `total` says it. A narrow part (§1.10) can stand at any place in the
block. It refers only to itself.

Short records can be anywhere before the last one, in any number, and a block can end after any record. **So a block does
not always start at a multiple of BS in the content.** The index stores where each starts in the content, as well as
where its record starts in the frame.

A frame can end its content in two ways: with a last record, which can have R bytes, or with an empty end behind another
record. A writer that has just filled a record and does not know whether more follows writes a full one. If nothing
follows, it writes an empty end. Both ways are valid with and without `content_size`.

### 2.3 Checks

The check of record `i`, counted from 0:

```
check(i)    = low32(record i without its check) + H + position(i) + check(i − 1)      modulo 2^32
check(−1)   = 0
position(i) = the length of the content of all records before record i, in this frame
```

The hash covers the word, the stored `raw_len` and the part. The checks form a chain: each depends on all records
before it, and on the header. So a record that is damaged, missing, repeated or moved does not fit. A record of another
frame fits only if that frame has the same header and the same records before it. **Record 0 has none before it, so
record 0 of any frame with the same header fits.** The error comes with the record behind it, if there is one.

This holds for a reader that starts at record 0 and uses the check that it has computed for the record before. A reader
that jumps to a later record takes the 4 bytes before that record, which are `check(i − 1)`, as they are. It notices
damage in these bytes and in the record. It also notices if the record is not at the position in the content where the
reader believes it to be, unless the difference is a multiple of 2^32. It does not notice that both come from the same
position of another frame with the same header, or that something is wrong elsewhere in the frame.

### 2.4 Trailer

If flags bit 3 is set, a trailer follows the last record:

```
0   4   tag              u32: bits 0..31  what the opaque bytes are
                              bit 31      another trailer follows this one
4   4   n                u32: how many there are
8   4   n_check          low32(the 8 bytes of tag and n) + H, modulo 2^32
12  n   opaque bytes
```

So a frame can have any number of trailers, one behind the other. All but the last one have bit 31 set.

| Bits 0..31 of `tag` | Meaning |
|---|---|
| 0 | Private data of the application |
| 1 | The index of the frame, below |
| 2 | Nothing, with `n` = 0. A writer that has announced a trailer and then has none writes this |
| 3..=0xFFFF | Reserved for this specification. Others MUST NOT write them |
| 0x10000..=0x7FFFFFFF | Free for others, who choose a tag of their own. There is no register of them, so two may choose the same. A random one is best |

A reader MUST verify `n_check`, also if the records have no checks. It MUST skip the `n` bytes of every trailer that it
does not use, whatever the tag is: an unknown tag is not an error. It does not have to store these bytes, and damage in
them is not noticed. A reader that starts at record 0 needs no index, and skips it like the others. Bit 31 does not
belong to the tag, and is read whatever the tag is.

**Data of an application** has the tag 0 or one from 0x10000. Its opaque bytes are:

```
0     n − 4   the data
n − 4   4     data_check       low32(the data) + H, modulo 2^32
```

- The check is always there, also if the records have no checks. So `n` is at least 4. A reader that uses the data MUST
  verify `data_check`. One that skips it does not.
- `data_check` covers neither the tag nor the place. If the opaque bytes were overwritten with those of another entry
  that has the same length and the same `H`, a reader does not notice it.
- **`n` can claim almost 4 GiB.** A reader that uses the data needs a limit of its own, and MUST check it before it
  allocates memory.

The length is in front, so a reader that starts at the end of a file does not find it there. With an index, a reader can
find all trailers from the end.

A frame without content that has trailers can stand anywhere between other frames. That is how data is stored at the
start or in the middle of a file.

**The index** (tag 1) is for readers that start somewhere in the content. It is optional. If there is one, it MUST be
the last trailer, so that it can be found from the end of the frame. It is a list of *points*. A point is the start of a
block: a record with content and with `joined` = 0. The first record is not stored. The points are in order, and there
are at most 65,536. A writer chooses how many there are and how far apart. The opaque bytes are:

```
for each point:
--  --  content          LEB128: how much content is between the point before and this one
--  --  stored           LEB128: how many bytes of the frame are between them

then the footer:
0   4   points           u32: how many points are stored
4   8   content          u64: the length of the content of this frame
12  8   records          u64: the length of the header and all records
20  8   others           u64: the length of the other trailers, which are before this one
28  4   n                u32: the same as in the head of this trailer
32  4   index_check      low32(all opaque bytes before index_check) + H + the check of the last record,
                         modulo 2^32. Without checks, that check is 0
36  4   magic            53 44 4C 58  ("SDLX")
```

"The point before" the first one is the start of record 0. LEB128 has 7 bits of the number in each byte, the low ones
first. The top bit of a byte is set if another one follows. A number MUST have its shortest form, and MUST fit in 64
bits.

To open a file, a reader reads the footer from its end. If the frame ends at `e`, it starts at `e − (12 + n) − others −
records`. If that is not the start of the file, another frame ends there. A reader that uses the index MUST reject it
unless all of this is true:

- the header is valid and announces a trailer. `content_size` is equal to `content`, if it is there;
- the other trailers are valid, take exactly `others` bytes, and have bit 31 of their tags set. The one with the index
  does not;
- `n`, `n_check` and `index_check` are right. There are at most 65,536 points, and they fill the opaque bytes before the
  footer exactly;
- each point has content before it and behind it, and room for the shortest record before it and behind it: 4 bytes, or
  8 with checks;
- if `content` is 0, there are no points, and `records` is the length of the header and an empty end.

The index can still lie, because anyone can compute these checks. So a reader that jumps to a point MUST check each
record that it uses, as §2.3 says. The record at the point MUST have `joined` = 0. And when it gets to the next point,
or to the end of the records, both its position in the content and its position in the frame MUST be the ones of the
index. Then a reader that has read everything has
the same content as one that has not used the index.

To read at a position, a reader looks up the last point that is not behind it, and decodes from there. It can stop
behind the record that holds the position. A block without a point is found by reading the heads of the records.

This crate writes an index if it is asked to. The points are at least 64 KiB of content apart. It keeps at most 4,096 of
them. When it needs room for more, it doubles the distance and drops about every second one.

### 2.5 Joined frames

Frames can be joined: the content of the whole is the contents of the frames, one after another. `frame::decompress`
reads one frame or more, up to the end of its input. Any other bytes behind a frame are an error, zeros included. Each
frame has its own options. The checks do not show that a whole frame is missing or in the wrong place.

### 2.6 Rules for readers

The rules are in the order in which a reader checks them. It MUST check each as soon as it has the bytes for it, so it
does not wait for a part that it will reject. The first rule that is broken gives the error.

| Where | MUST reject | Error |
|---|---|---|
| Anywhere | The input ends before the field, the part or a trailer is complete. Also an input without any bytes | `Truncated` |
| Header | A byte of the magic is wrong, also if fewer than 4 bytes are there | `BadMagic` |
| | Another version | `UnsupportedVersion(version)` |
| | A wrong `header_check` | `BadHeader` |
| | A reserved flag is set, whatever `block_log2` is | `Unsupported` |
| | `block_log2` is out of range, or over 16 with a dictionary | `BadHeader` |
| | A dictionary is needed: none is given; one with another id is given | `DictRequired`; `DictMismatch` |
| | `content_size` is over the caller's limit | `LimitExceeded` |
| Record | A reserved bit of the word is set | `Corrupt` |
| | `last` and `short` are both set | `Corrupt` |
| | `total` is 0 without `last` | `Corrupt` |
| | `joined` is set: in the first record, at a point of the index that the reader uses, in an empty end, in a frame with a dictionary, or behind a block that is full | `Corrupt` |
| | `raw_len` is over R, or `total` is over `raw_len` | `Corrupt` |
| | With this record, the block is longer than BS, or the record runs past a multiple of 65,536 bytes of its block | `Corrupt` |
| | With this record, the content is longer than `content_size`. Or it is the last one, and the content is shorter | `Corrupt` |
| | With this record, the content is longer than the caller's limit | `LimitExceeded` |
| | A wrong `check` | `ChecksumMismatch` |
| | An invalid part, also one that refers to before the start of its block | The error of the part (§1.6) |
| Each trailer | A wrong `n_check` | `ChecksumMismatch` |
| | Only if the reader uses the data of an application: `n` is under 4 | `Corrupt` |
| | Only then: the data is longer than the caller's limit for it | `LimitExceeded` |
| | Only then: a wrong `data_check` | `ChecksumMismatch` |

- A reader needs no look-ahead. The first 3 bytes of a record tell whether `raw_len` follows, and then where it ends.
- The caller's limit holds for the content of all joined frames together.
- A reader can also have a limit for its memory, and so for BS. It reports a larger BS as `LimitExceeded`, when the
  header is valid and before it asks for a dictionary. It does so also if the content is short. `frame::Decoder` has such
  a limit, by default 1 MiB, which accepts every frame.
- **A few bytes can claim a large `content_size`.** A reader MUST check the caller's limit first. It MUST NOT allocate
  memory from `content_size` alone.
- **The length of the frame is no useful limit for the content.** One long token makes up to 65,536 bytes of content out
  of 2, so a record of a few bytes can have 65,536 bytes of content. It never has more. A reader SHOULD let its output
  grow record by record, up to the caller's limit. It can reserve some multiple of the input at first, which is only
  a guess: this crate takes 32 times the input, or `content_size` if that is less.

**What is noticed.** With checks, a reader that starts at record 0 misses damaged, missing, repeated or moved records
once in 2^32 times. §2.3 says which records of other frames it misses. **Without checks, damage may go unnoticed:** in a
raw block all of it, and in a coded one much of it. A truncated frame is always noticed, because it has no last record.
Joined frames that are cut exactly between two frames are not. A damaged header passes `header_check` once in 256 times.
Then the first check of a record fails, if there are checks.

**What is not noticed.** The checks cover the stored bytes. They do not find an error of the encoder or decoder. **They
are no protection against an attacker:** XXH3 is not a cryptographic hash. Anyone can make a frame with valid checks.

### 2.7 Worked example

An empty frame with checks and blocks of 4 KiB has 15 bytes:

```
53 44 4C 5A              magic
03                       version 3
02                       flags: checks
0C                       block_log2 = 12: BS = 4,096
39                       header_check: H = 0x94D80939
00 00 02                 word 0x020000: last, total = 0
69 68 7E 2A              check: low32(00 00 02) = 0x95A65F30, + H + 0 + 0 = 0x2A7E6869
```

The second frame has checks, BS = 256 and no `content_size`. Its content has 259 bytes: `abcdefgh` 32 times, then `123`.
So it has two blocks.

```
53 44 4C 5A 03 02 08     magic, version 3, flags: checks, block_log2 = 8
B7                       header_check: H = 0x60941FB7

13 00 00                 word 0x000013: not last, total = 19. So raw_len = R = 256
04 80 61 62 63 64 65 66  the part of 19 bytes, a narrow one
67 68 00 02 10 80 00 92
0B FD BF
DE FD 65 A4              check(0) = low32(the 22 bytes) + H + 0 + 0
                                  = 0x43D1DE27 + 0x60941FB7 = 0xA465FDDE

03 00 02                 word 0x020003: last, not joined, total = 3
02 00                    raw_len − 1 = 2, so raw_len = 3 = total: the part is raw
31 32 33                 the part: 123
7F 1B 5E E1              check(1) = low32(the 8 bytes) + H + 256 + check(0)
                                  = 0xDC63FCEA + 0x60941FB7 + 0x100 + 0xA465FDDE
                                  = 0xE15E1B7F modulo 2^32
```

It has 8 + 26 + 12 = 46 bytes.

The third frame has checks, BS = 256 and a trailer. Its writer flushed after `abc`, and then the content was over.

```
53 44 4C 5A 03 0A 08     magic, version 3, flags: checks and trailer, block_log2 = 8
54                       header_check: H = 0xB5BD7954

03 00 04                 word 0x040003: short, total = 3
02 00                    raw_len − 1 = 2, so raw_len = 3 = total: the part is raw
61 62 63                 the part: abc
B2 24 1F B1              check(0) = low32(the 8 bytes) + H + 0 + 0
                                  = 0xFB61AB5E + 0xB5BD7954 = 0xB11F24B2 modulo 2^32

00 00 02                 word 0x020000: last, total = 0
39 FD 82 FC              check(1) = low32(00 00 02) + H + 3 + check(0)
                                  = 0x95A65F30 + 0xB5BD7954 + 3 + 0xB11F24B2
                                  = 0xFC82FD39 modulo 2^32

00 00 00 00              tag 0: private data
06 00 00 00              n = 6
38 EF B1 B6              n_check = low32(the 8 bytes) + H
                                 = 0x00F475E4 + 0xB5BD7954 = 0xB6B1EF38
68 69                    the data: hi
EE E7 A7 8D              data_check = low32(68 69) + H
                                    = 0xD7EA6E9A + 0xB5BD7954 = 0x8DA7E7EE modulo 2^32
```

It has 8 + 12 + 7 + 18 = 45 bytes.

The fourth frame is the second one with an index, which has one point: the second record. That one is not joined, so it
starts a block.

```
53 44 4C 5A 03 0A 08     magic, version 3, flags: checks and trailer, block_log2 = 8
54                       header_check: H = 0xB5BD7954

13 00 00                 record 0, as in the second frame
04 80 61 62 63 64 65 66
67 68 00 02 10 80 00 92
0B FD BF
7B 57 8F F9              check(0) = 0x43D1DE27 + 0xB5BD7954 + 0 + 0 = 0xF98F577B

03 00 02                 record 1, as in the second frame. It starts at 34 = 8 + 26 in the frame
02 00
31 32 33
B9 CE B0 8B              check(1) = 0xDC63FCEA + 0xB5BD7954 + 0x100 + 0xF98F577B
                                  = 0x8BB0CEB9 modulo 2^32

01 00 00 00              tag 1: the index, and no trailer behind it
2B 00 00 00              n = 43
D7 89 0C 1D              n_check = low32(the 8 bytes) + H
                                 = 0x674F1083 + 0xB5BD7954 = 0x1D0C89D7 modulo 2^32

80 02                    point 1: 256 bytes of content after record 0 starts
1A                                and 26 bytes of the frame
01 00 00 00              points = 1
03 01 00 00 00 00 00 00  content = 259
2E 00 00 00 00 00 00 00  records = 46
00 00 00 00 00 00 00 00  others = 0
2B 00 00 00              n = 43
4B 4C 13 EA              index_check = low32(the 35 bytes) + H + check(1)
                                     = 0xA8A5043E + 0xB5BD7954 + 0x8BB0CEB9
                                     = 0xEA134C4B modulo 2^32
53 44 4C 58              magic
```

It has 8 + 26 + 12 + 12 + 43 = 101 bytes.

The fifth frame has checks and BS = 256. Its writer flushed after the first line, and the second record goes on in the
same block. The content is `The first message of this stream` and `The second message of this stream`, each with a line
feed (0A) behind it: 33 and 34 bytes.

```
53 44 4C 5A 03 02 08     magic, version 3, flags: checks, block_log2 = 8
B7                       header_check: H = 0x60941FB7

21 00 04                 word 0x040021: short, total = 33
20 00                    raw_len − 1 = 32, so raw_len = 33 = total: the part is raw
54 68 65 20 66 69 72 73  the part: the first line
74 20 6D 65 73 73 61 67
65 20 6F 66 20 74 68 69
73 20 73 74 72 65 61 6D
0A
79 70 6C 73              check(0) = low32(the 38 bytes) + H + 0 + 0
                                  = 0x12D850C2 + 0x60941FB7 = 0x736C7079

10 00 0A                 word 0x0A0010: last, joined, total = 16
21 00                    raw_len − 1 = 33, so raw_len = 34
02 00                    the part of 16 bytes, a wide one: n_ops = 2, wide
54 68 65 20 73 65 63 6F  the literals: The second
6E 64
22 00                    an offset of 34: a match that starts in the first line
A7 D0                    the tokens
7F 64 E7 73              check(1) = low32(the 21 bytes) + H + 33 + check(0)
                                  = 0x9FE6D42E + 0x60941FB7 + 0x21 + 0x736C7079
                                  = 0x73E7647F modulo 2^32
```

It has 8 + 42 + 25 = 75 bytes. In a block of its own, the second line would be raw: 34 bytes and not 16.

### 2.8 Rules for writers

- A writer writes a dictionary's id if it was given a dictionary, and then uses it for every block. A block that does
  not need it can still be raw.
- A record that is neither short nor the last one has exactly R bytes of content. A full one can also be written as a
  short one, but that takes 2 bytes more.
- A writer can start a new block at any record. A larger block gives more to refer to. A smaller one gives readers more
  places to start.
- One content has several valid frames. They differ in the block size, the checks, `content_size`, the short records, the
  end, the trailers and the blocks (§1.8). Compare contents and not frames.

`frame::compress` has the whole content, so it never writes a short record. Every block but the last one has BS bytes. It
writes `content_size` only if the content is longer than one record, and ends with the last record, never with an empty
end behind a full one. Empty content is a header and an empty end. So content in one record takes 17 bytes more than the
part, with checks and without a dictionary. Longer content takes 18 bytes more than its parts, and 7 for each of them.

### 2.9 Going on after damage

A reader MUST stop at the first error, unless its caller asks it to go on. Then it needs the index (§2.4), and the
frame needs checks. This section says what a reader can take as good.

A record that is good can only be decoded if all records before it in its block are good too. So damage always costs the
rest of its block, from the damaged record on, as far as records that go on in the block follow. What is said below about
records comes on top of that.

**Records prove nothing by themselves.** A frame can be stored inside of another one, in raw blocks. If both have the
same header, `H` is the same, and the records of the inner frame have the right checks. Its headers and trailers are
also right. So a reader that searches for the next good record can find content that does not belong there. That is why
there is no way to go on without an index.

**What the index proves.** A *stretch* is the records from one point up to the next one, or up to the end of the
records. `index_check` covers the header, all points and the last check. So where each stretch starts and
ends is known, in the content and in the frame. Behind damage, a reader takes only these records as good:

- **Records that lead to the next point.** The lengths of the damaged record say where the next one should be. From
  there on, all records follow each other with the right checks, and the last one ends exactly where the stretch ends, in
  the content and in the frame. The check before the first of them can be damaged too. Then the one that the reader
  computes from the record before can take its place, if the rest of that record is good.
- **Records from a point on,** one after another, up to the next damage.

Everything else is lost, and its length is known:

- **One damaged record costs itself and the rest of its block,** if its lengths, its check and the check before it are
  right, and nothing else is damaged between the two points.
- **Other damage can cost everything up to the next point.** One case is a record that is damaged together with its own
  check, for example by one overwritten sector across the end of the record. The stored check is wrong, and so is the
  one that the reader computes. Then nothing proves the next record.
- **It can cost the first record behind the next point too, and so its block.** That is so if the last check before the
  point is damaged: the record at the next point depends on it. A reader that starts at that point does not know what
  the check was.

**What this does not cover.**

- If the index, a header, the head of a trailer or the last check of a frame is damaged, or if bytes are missing or
  added, the index cannot be used (§2.4).
- Records of another frame with the same header are not noticed if they are at exactly the same positions in the content
  and in the frame. The same goes for record 0 of such a frame, also if it is shorter. §2.3 says why. It holds for every
  reader that starts there.
- In a frame without checks, a reader cannot tell what is good.

## 3. Test vectors

The repository holds test vectors for these formats in [`simdlz/tests/golden/`](simdlz/tests/golden/README.md).
`manifest.txt` lists every vector with the digest of its bytes and the expected result. Encoded blocks for inputs of up
to 4,096 bytes (`blocks.bin`) and all frames (`frames.bin`) are also stored as bytes. The blocks of D1 and D2 are built
by [`vectors.rs`](simdlz/tests/common/vectors.rs) and stored as digests only.

| Set | Contents |
|---|---|
| D1: valid blocks | Raw blocks; the example of §1.7; narrow and wide blocks with even and odd numbers of offsets, with and without a dictionary; the shortest and longest coded blocks; the most ops; the largest offsets; matches that reach the first byte of the dictionary; long tokens; long blocks of raw, wide and narrow parts, with offsets into the part before; random ops |
| D2: invalid blocks | One block or more for each rule of §1.6, narrow, wide and with a dictionary, and for the rules of §1.10 |
| D3: encoded blocks | The stored blocks of E1, for testing a decoder |
| E1: encoder output | Inputs with and without a dictionary, with the digest of the block that the crate writes. The format does not require other encoders to match them |
| F1: frames | Frames of `frame::compress`: zero, one and several blocks, with and without a dictionary and checks |
| F2: frames with an index | One and several blocks, with and without a dictionary and checks; with a flush in the middle; two joined frames; one frame with three trailers |
| F3: frames with data of an application | One and two entries, with and without content, checks and an index; one frame that announces data and has none |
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
