# simdlz

> **Status: 0.1 in development (slice S1).** The API is specified in [`DESIGN.md`](DESIGN.md) and the bytes in
> [`FORMAT.md`](FORMAT.md). The figures below are those of the proof-of-concept crate the code was ported from; paths
> in brackets refer to its write-ups. Anything not measured is labelled *inference*. The POCs measured 4 KiB blocks.

## 1. What it is

`simdlz` is a general-purpose LZ77-family block compressor for small blocks (1 B to 64 KiB), written in Rust, with an
optional shared dictionary (up to 65,535 B), NEON/SSE4.2/AVX2 kernels on the hot loops chosen at run time, and a
scalar path that defines the bytes.

- No C code, one pure-Rust dependency (`xxhash-rust`, for checksums), no I/O, no threads, no environment variables,
  no global state.
- No panics: bad arguments and corrupt input return `Err`.
- Decode yields exactly the length you ask for; you never provide padding.
- Output is deterministic: the same bytes on every CPU and platform for one crate version.

```rust
// No dictionary
let block = simdlz::block::compress(data)?;
let back = simdlz::block::decompress(&block, data.len())?;

// With a dictionary, reusing contexts (one per thread)
let dict_bytes = simdlz::train_dictionary(&samples, simdlz::MAX_DICT_SIZE)?;
let enc_dict = simdlz::EncoderDict::new(&dict_bytes)?;                           // share with Arc
let mut c = simdlz::Compressor::new();
let mut out = vec![0u8; simdlz::max_compressed_len(data.len())];
let n = c.compress_block_into(data, Some(&enc_dict), &mut out)?;

let dict = simdlz::Dict::new(&dict_bytes)?;
let mut d = simdlz::DictDecompressor::new(&dict);
let bytes: &[u8] = d.decompress_block_ref(&out[..n], data.len())?;               // zero-copy
```

A block stores neither its decoded length nor a checksum; keep the length yourself, or use the optional `frame`
feature (magic, version, content size, dictionary id, checksum). `EncoderDict::new` builds the encoder index from
the dictionary bytes alone; `train_encoder_dictionary` builds a slightly better one from the training samples, and
`EncoderDict::to_bytes`/`from_bytes` save and reload it (`DESIGN.md` §7, `FORMAT.md` §4).

**Credit.** The block format is derived from [ZXC](https://github.com/hellobertrand/zxc) 1.1.0 (format v9,
BSD-3-Clause) and the decoder is a port of its decode loop structure. The format is forked and has its own spec;
ZXC's C library is a test oracle in the unpublished bench crate, not a dependency.

**Used by:** the Gluon storage engine, through this public API only.

## 2. Results

Apple M3 Pro, shared with its user (load 4.5–5.9), one thread, **4 KiB blocks, 6 corpora** (Silesia dickens, xml, nci,
osdb, samba + 48 MiB of GH Archive JSON), 64 KiB dictionary trained on the first 4 MiB and scored on the rest.
Ratio = compressed/raw (**lower is better**), geomean over the 6 corpora. Absolute numbers move ±10% between runs
and load levels; **only same-run comparisons are reliable.** Rows come from different runs where noted.

| | Ratio | Encode MB/s | Decode | Encoder state | Decoder state | Incompressible 4 KiB block, encode |
|---|---|---|---|---|---|---|
| LZ4 (C) L1 + 64K dict | 0.3974 | 576 (matrix) / 638 (S3e `rc`) | 1,931 ns/block | 32.1 KiB | 0 | 1,364 ns |
| ZSTD-1 + 64K ZDICT | 0.2928 | 456 | 3,628 ns/block | 118.6 KiB | 120.5 KiB | 2,955 ns |
| ZXC (C) L3 + 64K dict | 0.3574 | 180 | 528 ns/block | 4.70 MiB (malloc delta) | 160.8 KiB | 10,877 ns |
| **simdlz** (S3e config + zport decoder) | **0.3699** | **640** (`rc`; paired 0.996–1.000× LZ4 in 3 runs) | **0.93–1.01× zxc-C** hot, 0.93–0.99× fresh (≈ 0.27× LZ4's time, *inference*, see below) | **64 KiB shared + 21.1 KiB per thread** | 0–2.3 KiB scratch (+ dictionary/block buffer, see §5) | 1,187 ns (S2 proxy, see below) |

**Latest integrated run** (`pocfinal/timed/SUMMARY.md`: one crate, zport decoder and S3e encoder on every level, 21 passes), 64 KiB dictionary, 4 KiB blocks:

| Host | Ratio | Encode MB/s (vs LZ4, paired) | Decode into a slice | Zero-copy decode | zxc-C decode |
|---|---|---|---|---|---|
| Apple M3 Pro, NEON (load 3.7) | 0.3699 | 618 (0.976×) | 562 ns/block (1.18× zxc-C) | 455 ns/block (0.96×) | 478 ns/block |
| i7-3667U Ivy Bridge, SSE4.2 | 0.3699 | 247 (0.843×) | 1,763 ns/block (1.05×) | 1,536 ns/block (0.90×) | 1,733 ns/block |

In that run decode into a slice is slower than zxc-C on the M3, where the S4d harness below had it at parity; the two harnesses disagree and only same-run ratios count. LZ4 decodes at 3.74× (M3) and 1.52× (Ivy Bridge) zxc-C's time, ZSTD-1 at 7.15× and 4.16×.

Sources and caveats (earlier runs, table above):

- LZ4, ZSTD, ZXC rows: `matrix/matrix.md`, main table (one binary, 15 passes, rotated order). Ratios there are
  of ZDICT-trained dictionaries (not charged to the ratio).
- simdlz ratio and encode: `pocs3e/README.md` verdict table (`rc`: 640 MB/s at 0.3699 vs LZ4 638, S2 st1 549; runs `rp` and `rf` repeat the parity).
  The matrix run did not include the S3e encoder, so its encode figure sits in a different run from ZSTD/ZXC. In-run
  comparison available: ZXC-3 encodes at 0.31× LZ4 (180 vs 576, matrix); simdlz at 1.00× LZ4 (S3e runs).
- Decode: `pocs4d/README.md`, KEEP run K1 (31 passes, paired per-pass ratio to zxc-C, 9 cells {zxc3, s2, s3e blocks} × {d0, d16, d64}):
  zport+pad 0.927–1.009 hot (6 of 9 ≤ 1.00), 0.932–0.988 fresh. At the two headline cells: zxc3 d64 1.008 hot / 0.970 fresh; s3e d64 0.998 hot / 0.966 fresh.
  The POC's exact-slice decoder without a dictionary (`zport` strict) is 1.05–1.13× zxc-C; the crate may not ship an entry slower than `zport+pad` (`DESIGN.md` §4). **Absolute simdlz ns/block was not recorded in the sources I used**; "0.27× LZ4" is the matrix's ZXC-3/LZ4 ratio (528/1,931), applied by *inference* because simdlz ≈ zxc-C.
- Incompressible: the matrix's "GZX S2" row (same match finder family, not the S3e config). S3e was not measured on random blocks. Output expansion 1.0020 (LZ4 1.0044, ZSTD 1.0024–1.0034).
- ZXC-3 gets a better ratio (0.357 vs 0.370) because it searches more; it is the slower encoder for that reason (§3).
- Block-size sweep and per-corpus tables: `matrix/matrix.md`. Per-corpus S3e (ratio @ MB/s, `rf`): dickens 0.5578 @ 313, xml 0.5109 @ 441, nci 0.1726 @ 974, osdb 0.4169 @ 527, samba 0.6140 @ 600, gh 0.2036 @ 983.

## 3. Where the speed comes from

### Encoder: mostly algorithm and memory layout, not SIMD

| Change | Measured effect | Source |
|---|---|---|
| 1-way dictionary slots (4 content bytes + 6-byte hash): ~0.7 candidates per match instead of ~5 | S2 vs POC S encoder: 1.7–1.8× faster; ratio 0.344 → 0.372 | `pocs2/README.md` |
| Step-function parse (the parse's dependent chain is the cost) | same bytes, 486 → 575 MB/s | `pocs2/README.md` |
| 4 B slots (u16 tag + u16 position), 2^14 slots = 64 KiB, L1-sized, built by replaying the dictionary prefix and keeping the longest-matching copy per slot | +10.7% speed (b14); replay recovers ratio to 0.3677 (b14), built in 5.5 ms | `pocs3e/README.md` #3, #7 |
| Scalar 8-byte head (load, xor, ctz) before NEON match extension (`h8`) | same bytes, +5.0% | `pocs3e/README.md` #2 |
| Branch-free skip (`skb`) | +2.8% alone; `h8`+`skb` +8.2% | `pocs3e/README.md` #5 |
| Block-sized scratch (`pg`): per-thread state 592 KiB → ~21 KiB at 4 KiB blocks | +1.9–2.8% (inference: fits L1 with the block; not profiled) | `pocmem/README.md` |

**Dropped:** batched branch-free SIMD probes, 4 / 8 lanes: **−24% / −34%** (27% probe hit rate wastes lanes);
6-way buckets (−42%); ISA-L-style ICF pass (14.3 µs/block vs 8.1 µs for the whole encode); branchless varint (−0.7 to −1.3%).

**Where NEON is used in the encoder:** match extension past the first 8 bytes (and the block-size copies). The gains above are not SIMD gains.
**Whether ZXC's encoder uses SIMD was not checked.** The explanation for ZXC-3's slower encode is the search effort that buys its better ratio, not an absence of SIMD (*inference*).

### Decoder: same SIMD as zxc-C; parity comes from the loop structure

- zxc-C's decoder already uses NEON: `vld1q`/`vst1q` copies, `vqtbl1q`/`vqtbl2q` overlap copies (`pocs4d/README.md` §1: 178 q loads, 148 q stores, 36 `tbl` in the dict decode function). Our earlier Rust decoders used NEON copies too; **the gap was never "no SIMD"**.
- The gap (40.0 vs 30.8 instr/seq at zxc3 d64) was dictionary-base selection (~6 instr/seq), out-of-line escape calls with spills (~25–40 instr per escaped sequence; escapes are 12–29% of sequences), base+index cursors (~2/seq) and per-batch room checks (~2/seq) (`pocs4d/README.md` §2).
- `zport` is a port of `zxc_decode_block_spl_impl`'s loop structure with a contiguous `[dict | block]` buffer: 30.5 vs 30.8 instr/seq and 6.26–6.58 vs 6.34–6.52 cycles/seq (zxc3 d64; two runs). Ideas that tried to beat it with more SIMD or restructuring (two-pass decode, SWAR token masks, table-driven copies, two-block interleave) were all slower, +4% to +57% (`pocs3d/README.md`, verdict: DROP).
- **Zero-copy API (`decompress_block_ref`).** Returning a borrowed slice from the decoder's `[dict | block]` buffer skips the 4 KiB copy-out: 0.82–0.91× zxc-C hot, 0.77–0.87× fresh (a **9–23% lead**; ~0.8 cycles/seq, `pocs4d/README.md`). That comes from skipping a copy, not from SIMD. zxc-C's dictionary API cannot do it.
- Further SIMD gain in decode would need a format with independent sequences (*inference*; not measured).

## 4. SIMD levels and dispatch

| Level | Status |
|---|---|
| scalar | The oracle; defines every byte. Portable fallback builds everywhere (`--cfg zport_scalar` in the POC: byte-exact on 48,600 blocks, 0 panics on 18,000 mutants, 31.3 vs 30.5 instr/seq NEON) |
| NEON (aarch64) | Measured (all numbers above) |
| SSE4.2 | Measured on a real Ivy Bridge host and under Rosetta: byte-identical to scalar and to the M3's output, 0 decode failures (`pocfinal`); 1.05× scalar on encode, 1.06–1.11× on decode |
| AVX2 | **Never executed** (no AVX2 hardware): compiled, reviewed, control flow covered by a scalar test path |

- The level is detected once, when a `Compressor` or decompressor is built (`Isa::detect()`), or chosen by the caller (`with_isa`); never from the environment. Only the hot kernels are SIMD (literal/match copies, overlap shuffles, match extension, offset narrowing); everything else is plain Rust.
- **Output bytes are identical across levels**; SIMD changes speed only. An x86 port replaces the POC's `mod arch` only (`pocs4d/README.md`).
- x86 timing exists for SSE4.2 on one Ivy Bridge host only (`pocfinal`); none for AVX2. On the M3, NEON is 1.01–1.02× the scalar path: the speed is in the loop structure, not the vector width.

## 5. Memory

| Item | Size | Source |
|---|---|---|
| `EncoderDict` index, read-only, shared by all threads | 64 KiB (16 Ki × 4 B slots) | `pocmem/README.md` |
| `Compressor` scratch per thread (`pg`) | 21.1 KiB at 4 KiB blocks (+ ≤ 4.1 KiB RLE scratch, grows only on RLE blocks); about 97 KiB at 64 KiB blocks (*model*) | same |
| Total encoder | 64 KiB + T × 21.1 KiB; T=1: 85.1 KiB, T=8: 233 KiB (dictionary bytes excluded) | same |
| Decoder scratch | 0–2.3 KiB (lazy RLE scratch) | same |
| Dictionary bytes | one padded copy in `EncoderDict`, one in each `DictDecompressor` (LZ4 and ZSTD also keep dictionary bytes) | `DESIGN.md` §6 |

Compare (dictionary bytes excluded): LZ4 32 KiB, ZSTD-1 118.6 KiB / 120.5 KiB, ZXC-C 4.70 MiB encoder (malloc delta) / 160.8 KiB decoder.
Eight threads sharing one index produced the same output as one thread; throughput under concurrent load was not timed.
A `DictDecompressor`'s `[dict | block]` buffer (dictionary + largest block + working room) measured 72,273 B at 4 KiB blocks (`pocfinal`); that is the "+ dictionary/block buffer" of §2. In the same run the shared encoder dictionary was 131,135 B and each encoder 25,744 B. Every object reports `memory_bytes()`.

## 6. Dictionaries

`train_dictionary(samples, max_size)` is the crate's own builder (segment 1024, k-mer 7, step 2: `k1024,d7,c2`): ratio 0.3711 vs ZDICT's 0.3716 on the S3e harness,
**~13 ms per 4 MiB vs ZDICT's 136 ms** (matrix mean 136.1 ms, 79.5–219.4; own 13.1 ms, 10.9–21.3).
Builder peak memory 17.4 MB → 591 KB with the recomputed-hash variant, +7–9% build time (`pocmem/README.md`). Dictionary index preparation: 0.2 ms (matrix); the replay-built index of the measured configuration takes 5.5 ms (`pocs3e/README.md`). Any bytes are a valid dictionary.
(An earlier claim of 0.3719 at `k=128` did not reproduce: that setting gives 0.3828 in the matrix.)

## 7. Tuning knobs (compile-time constants)

Not part of the API. Defaults are the S3e combined config (`pocs3e/README.md`):

| Knob | Default | Alternative | Measured effect | Status |
|---|---|---|---|---|
| Skip shift | 4 | 3 | with `min_off` 16: 0.3705 at 648 MB/s vs 625 combined, 1.037× LZ4 paired; **one run only** | Unconfirmed |
| `min_off` (in output) | 32 | 16 | ratio −0.5%, decode about +4% slower | Keep 32 |
| Index bits (4 B slots) | 14 (64 KiB) | 15 / 16 | 0.3662 / 0.3643 at 608 / 599 MB/s | Ratio-leaning |
| Long-match split (zxc-C gated rule, cap 33) | off | on | 0.3748–0.3755, encode −14% (naive pass), decode 537 → 487 ns/block via zxc-C | Decode-leaning |

Dropped: 13-bit index (+2.0% ratio), `p16` u16 in-block table (same bytes, gave back the `pg` speed gain).

## 8. Safety

- Every decode entry returns `Err` for input that is not a valid block of exactly the requested length: never a panic, never an unbounded loop, never a write outside the destination. SIMD kernels over-read and over-write only inside buffers the crate owns or reserved, stated in each `// SAFETY:` comment.
- No public call panics: empty or oversize input, an oversize dictionary, a small destination and bad training parameters are errors.
- Byte-exactness: every decode checked against zxc-C and the scalar decoder; 48,600 blocks × 7 decoders, bad 0 (`pocs4d/README.md`).
- Robustness mutants (truncation, bit flips, every 4th header re-sealed), 0 panics, 0 canary hits:
  - S3e encoder blocks: 1,000 mutants × 3 decoders × 3 configs (`pocs3e/README.md`);
  - zport / zport+pad / zport+pad+ref: 18,000 mutants each, release and debug (11,154 err / 10 ok_same / 6,836 ok_garbage); same on the scalar fallback (`pocs4d/README.md`);
  - 1,000 mutants × 12 cells for the S3d decoders (`pocs3d/README.md`).
- **A decoder may accept garbage** (6,836 of 18,000 mutants decoded "ok" to wrong bytes): integrity is a checksum's job, not the decoder's (`FORMAT.md` §1.2); the `frame` feature has one.
- **Limits:** the canary catches *writes* past the output slice only. Out-of-bounds *reads* are argued in `SAFETY` comments and checked only by the debug build's pointer preconditions; **no sanitizer or Miri run yet**. The fuzzing in the sources is mutation, not coverage-guided.

## 9. Open items

| Item | State |
|---|---|
| Decode times in the matrix harness are ~1.6–1.8× those of the earlier POCs, for every codec (e.g. zxc-C d64 hot 465 ns in S3d vs 528 ns/block, d64 matrix) | **Unexplained.** Fresh-buffer writes were ruled out (fresh/hot costs 0–4%, `pocs3d/README.md`). Candidates (corpus mix, dictionary cells): inference only. Compare decode times only within one table. |
| S3e block ratio is 0.3991 in the S4d harness vs 0.3699 in S3e | Not investigated (corpus cut and dictionary differ) |
| x86 timing | SSE4.2 on one Ivy Bridge host (`pocfinal`); AVX2 never executed, by review until real hardware |
| Decoder memory with the `[dict \| block]` buffer | 72,273 B at 4 KiB blocks with a 65,535 B dictionary (`pocfinal`); other block sizes not measured |
| Skip shift 3 | One run only; needs a paired run |
| Encoder speed target | The 600 MB/s bar is load-sensitive (LZ4 itself measured 577 in `rf`); the stable result is parity with LZ4+dict |
| Absolute simdlz decode ns/block with the zport decoder | Not in the sources used for this draft (`pocs4d/raw/K1.md` has it) |
| `EncoderDict::new(bytes)` without the training data | freq3 index (ratio 0.3718 vs 0.3699 for the replay index), plus the saved replay index (`DESIGN.md` §7) |
| Exact-slice decode without a dictionary at `zport+pad` speed | Implemented (`DESIGN.md` §12 S1-3); speed gate P4 pending |

## License

MIT for simdlz. ZXC's BSD-3-Clause notice is carried in `LICENSE-THIRD-PARTY` (or `NOTICE`) for the derived format and decode loop; MIT and BSD-3 are compatible. The C baselines (zxc-compress-sys, lzzzz, zstd) are dev and bench dependencies only, in the `publish = false` `simdlz-bench` crate, so they never ship in `simdlz`.
