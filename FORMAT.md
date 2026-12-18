# simdlz formats: block v1, frame v1 and the encoder-dictionary blob v1

Status: **slice S1** (2026-12-18): implemented by the crate; §4 added in S1. The block bitstream is
the one the POC encoder and decoders already read and write (`research/compression-2026-12-17/pocfinal/simdlz/src/{blk,enc,zdec}.rs`),
with the limits and reserved values made explicit. It is derived from ZXC 1.1.0 (format v9, BSD-3-Clause) and is
**forked**: from v1 on, this document defines the bytes, not ZXC. Rules marked **(new in v1)** are not checked by the
POC decoders; §1.9 lists them.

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
`0x9E37_79B9_7F4A_7C15`, and the multiply wraps at 64 bits. It catches a damaged header only: in the POCs 6,836 of
18,000 mutated blocks still decoded without error to wrong bytes. **A block carries no magic, version, dictionary id
or content checksum.** Integrity and dictionary binding belong to the container (the frame of §2, or the caller's own).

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
  9   u8   reserved      MUST be 0 (ZXC's token-encoding byte); MUST reject otherwise
  10  u8   reserved      MUST be 0; MUST reject otherwise                                  (new in v1)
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

An encoder MUST write the shortest form. A v1 decoder MAY accept a longer form of a value (the check would sit on the
escape path, 12–29% of sequences; not worth it).

MUST reject:

| Condition | Error class |
|---|---|
| A literal copy that would pass `n_lit`, or output that would pass `raw_len` | corrupt |
| An offset greater than (output bytes so far, this sequence's literals included) + `dict_len` | bad offset |
| A varint that runs past the extras | corrupt |
| After the last sequence: remaining literals ≠ remaining output (`n_lit − l ≠ raw_len − d`) | length mismatch |
| Extras not fully consumed, apart from the tail pad (§1.7) **(new in v1)** | corrupt |

### 1.7 Tail pad (decision: kept, and made canonical)

At least **32 bytes MUST follow the literal section** inside the payload (tokens + offsets + extras + pad ≥ 32). The
encoder appends `pad_len = max(0, 32 − (n_seq × (1 + w) + extras_len))` zero bytes, `w` = offset width in bytes.

| | |
|---|---|
| Why kept | The decoder copies literals with 16 and 32-byte loads and no per-copy bound check; the pad makes the over-read land inside the block. Dropping it would add a check or a copy to the hot loop (user ruling 2026-12-17: no speed loss) |
| Cost | Up to 32 bytes, only in blocks with fewer than 32 bytes of tokens, offsets and extras; such a block falls back to raw when it is not shorter |
| Decoder | MUST reject a payload with fewer than 32 bytes after the literal section. MUST reject a pad that is not exactly `pad_len` zero bytes **(new in v1)**: one check per block, off the hot loop |

### 1.8 Determinism

The format does not fix the encoder's choices. The crate does: for one crate version, the encoder's output is a pure
function of (input bytes, dictionary bytes, level), on every ISA, thread count and platform (`DESIGN.md` §3). Every
conforming decoder of v1 decodes every v1 block from any crate version.

### 1.9 Differences from the POC decoders and from ZXC

| Rule | POC decoders | ZXC 1.1.0 |
|---|---|---|
| Payload byte 10 MUST be 0 | Not checked | **To check at S1**: zxc-C level 3 blocks are test inputs today (`pocx86` §3); if zxc writes non-zero there, zxc blocks stop being valid simdlz blocks and the oracle compares decoded bytes only |
| Canonical tail pad; extras fully consumed | Pad length checked (≥ 32), content and extras end not | To check at S1, as above |
| `n_seq ≤ raw_len / 5`, `n_lit ≤ raw_len`, total ≤ 65,544 | Implied by bounds checks during decode | — |
| `type` 2, `lit_enc` 2 and 3, token encoding 2 | "Unsupported" error | ZXC block types and entropy encodings simdlz does not implement; reserved here |
| No file header, no block checksum | Same | ZXC's file framing is not used |

Any future change to these bytes takes a new `type` value or a new frame version; a v1 decoder rejects it.

## 2. Frame v1 (optional, crate feature `frame`)

A frame is a self-describing container of blocks for callers with no framing of their own. One-shot only in v1
(the content size is known up front).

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

XXH3-64 is the only hash; it comes from one pure-Rust dependency (`xxhash-rust`, feature `xxh3`), also used by the
encoder-dictionary blob (§4). The block format needs no hash.

## 3. Golden vectors

Checked into the repository as `tests/golden/`, one `manifest.txt` line per vector: name, `raw_len`, dictionary file,
expected result (`ok` + XXH3-64 of the decoded bytes, or the error class), and for encode vectors the XXH3-64 of the
block. Every decoder entry point and every ISA runs all of them.

| Set | Contents | Pins |
|---|---|---|
| D1 valid blocks | Raw; sequences with u8 and u16 offsets; raw and RLE literals; escapes of 1, 2 and 3-byte varints; offsets 1, 2..=31, ≥ 32; a match reaching the dictionary's first byte; `raw_len` 1, 5, 20, 4,096, 65,536; `dict_len` 0, 1, 65,535 | The bitstream |
| D2 rejects | One vector per MUST-reject rule of §1 (each reserved value, each limit ± 1, a bad pad, unconsumed extras, offset = reach + 1, truncation at every section boundary) | Error conditions; the "new in v1" rules |
| D3 POC blocks | A sample of the 20,808 blocks of `pocx86` §3 with their digests | No drift from the measured POC bytes |
| E1 encode | Fixed inputs × {no dictionary, 64 KiB dictionary} → expected block digest, per crate version | Determinism across ISAs and platforms (slice S2). Regenerated, with a changelog line, when a release changes encoder output |
| F1 frames | Empty content; one block; several blocks with a short last one; with and without `dict_id` and checksum; one reject per rule of §2 | The frame (feature `frame`) |

D1 and D2 are hand-built by a small generator in the test tree (not by the encoder), so S1 does not depend on S2.

## 4. Encoder-dictionary blob v1

`EncoderDict::to_bytes` writes, and `EncoderDict::from_bytes` reads, the encoder side of a dictionary: the dictionary
bytes and the 2^14-slot match index exactly as built (replay or from the bytes alone, `DESIGN.md` §7), so a reloaded
`EncoderDict` encodes byte for byte like the one that wrote it. The blob is an encoder input only; decoders never see
it, and blocks written with any index decode the same.

**The blob is an encoder cache, not the dictionary of record.** A later release may write a new blob version and
stop reading this one (`UnsupportedVersion`); a caller keeps the dictionary bytes (`as_bytes()`) as well, or
recovers them with `Dict::from_encoder_blob`, and rebuilds with `EncoderDict::new` when `from_bytes` fails.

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
the dictionary of a blob of any version (and verifies the checksum of a version-1 blob), so a saved blob never locks
its owner out of decoding.

| Rule | |
|---|---|
| Length | A version-1 blob is exactly `12 + dict_len + 65,536 + 8` bytes; MUST reject trailing bytes and truncation |
| Order of checks (`from_bytes`) | Magic, then version (before the checksum: another version may have another layout), then length, then the checksum, then the configuration bytes, the reserved byte, `dict_len` and the slots |
| Slot hash | For a position `p`, `x` = the 8 bytes at `p` as a little-endian u64 (the dictionary is followed by zero bytes), `h = (x << 16) × 0x9E3779B185EBCA87` (wrapping), bucket = `h >> 50`, tag = `(h >> 34) & 0xFFFF` |
| Slot validity (load) | Every slot MUST be empty, or hold a position `p ≤ dict_len − 6` whose bucket is the slot's index and whose tag is the slot's high 16 bits. A dictionary shorter than 6 bytes has only empty slots. A blob that breaks this is an error even when its checksum is valid, so no blob can make the encoder probe outside the dictionary |
| Errors (`from_bytes`) | Wrong magic, shorter than 5 bytes, or a version-1 blob shorter than 20 bytes: `BadHeader`. Version other than 1: `UnsupportedVersion(version)`. Checksum mismatch: `Corrupt`. Index config other than 0 or `index_bits` other than 14 under a valid checksum (an index from another release): `UnsupportedVersion(1)`. `dict_len` above 65,535: `DictTooLarge`. Anything else: `Corrupt` |
| Errors (`Dict::from_encoder_blob`) | Wrong magic or shorter than 12 bytes: `BadHeader`. `dict_len` above 65,535: `DictTooLarge`. Dictionary past the end of the blob, or a version-1 checksum mismatch: `Corrupt` |
| Versioning | A release either loads an old blob version or returns an error; it never misreads one (`DESIGN.md` §10). The prefix above never changes |
