# Benchmarks

`simdlz` compared with the C libraries of LZ4 1.10, ZXC 1.1 and zstd 1.6, on small blocks and one thread.

- **Ratio** is the original size divided by the compressed size: higher is better. Dictionaries are not counted.
- **Speeds** are in MB/s of uncompressed data.
- **Averages** are geometric means over 13 files.

## Averages

Without a dictionary:

| Block | Compressor | Ratio | M3 Pro compress | M3 Pro decompress | i7 compress | i7 decompress |
|---|---|---:|---:|---:|---:|---:|
| 1 KiB | simdlz | 1.45 | 1,402 | 13,649 | 573 | 3,466 |
| 1 KiB | LZ4 -1 | 1.44 | 894 | 5,037 | 428 | 2,630 |
| 1 KiB | ZXC -3 | 1.30 | 846 | 9,382 | 334 | 3,241 |
| 1 KiB | zstd -1 | 1.82 | 215 | 625 | 95 | 308 |
| 4 KiB | simdlz | 1.67 | 1,313 | 13,953 | 542 | 3,121 |
| 4 KiB | LZ4 -1 | 1.62 | 904 | 5,015 | 449 | 2,632 |
| 4 KiB | ZXC -3 | 1.49 | 818 | 12,431 | 341 | 3,780 |
| 4 KiB | zstd -1 | 2.18 | 398 | 954 | 163 | 424 |
| 16 KiB | simdlz | 1.84 | 1,191 | 13,431 | 544 | 3,305 |
| 16 KiB | LZ4 -1 | 1.82 | 818 | 4,633 | 460 | 2,603 |
| 16 KiB | ZXC -3 | 1.71 | 705 | 12,557 | 318 | 4,318 |
| 16 KiB | zstd -1 | 2.50 | 501 | 1,288 | 213 | 585 |
| 64 KiB | simdlz | 2.04 | 1,095 | 13,379 | 509 | 3,139 |
| 64 KiB | LZ4 -1 | 2.00 | 792 | 4,449 | 444 | 2,491 |
| 64 KiB | ZXC -3 | 1.95 | 606 | 12,334 | 277 | 4,111 |
| 64 KiB | zstd -1 | 2.69 | 676 | 1,643 | 266 | 726 |

With a 64 KiB dictionary:

| Block | Compressor | Ratio | M3 Pro compress | M3 Pro decompress | i7 compress | i7 decompress |
|---|---|---:|---:|---:|---:|---:|
| 1 KiB | simdlz | 1.92 | 887 | 11,427 | 345 | 3,217 |
| 1 KiB | LZ4 -1 | 1.83 | 766 | 4,982 | 312 | 2,716 |
| 1 KiB | ZXC -3 | 1.85 | 99 | 6,635 | 39 | 2,172 |
| 1 KiB | zstd -1 | 2.24 | 446 | 905 | 157 | 493 |
| 4 KiB | simdlz | 2.01 | 1,082 | 13,658 | 435 | 3,239 |
| 4 KiB | LZ4 -1 | 1.94 | 893 | 5,604 | 380 | 3,015 |
| 4 KiB | ZXC -3 | 2.01 | 177 | 8,088 | 76 | 2,460 |
| 4 KiB | zstd -1 | 2.52 | 399 | 1,310 | 158 | 591 |
| 16 KiB | simdlz | 2.13 | 1,057 | 13,877 | 473 | 3,492 |
| 16 KiB | LZ4 -1 | 2.02 | 910 | 5,773 | 430 | 3,219 |
| 16 KiB | ZXC -3 | 2.16 | 226 | 8,226 | 110 | 2,749 |
| 16 KiB | zstd -1 | 2.71 | 507 | 1,501 | 202 | 684 |
| 64 KiB | simdlz | 2.17 | 1,153 | 14,492 | 498 | 3,582 |
| 64 KiB | LZ4 -1 | 2.05 | 910 | 5,776 | 440 | 3,267 |
| 64 KiB | ZXC -3 | 2.26 | 246 | 8,564 | 123 | 2,847 |
| 64 KiB | zstd -1 | 2.82 | 597 | 1,652 | 223 | 729 |

- `simdlz` is faster than LZ4 in every average. Its ratio is higher too, but at 1 and 16 KiB without a dictionary the
  difference is only about 1%.
- Without a dictionary, ZXC decompresses faster than `simdlz` on the i7 from 4 KiB blocks up. With one, its ratio is
  higher from 16 KiB up.
- zstd has the highest ratio everywhere.
- `x-ray` and `sao` hardly compress, and `simdlz` handles such data much faster than other files, which raises its
  averages. Without these two files, its lead over LZ4 on the i7, with 4 KiB blocks and no dictionary, falls from 21% to
  10% in compression and from 19% to 6% in decompression. The smallest leads are then 3.9% in compression and 2.9% in
  decompression.

## Each file, 4 KiB blocks

Each cell is `simdlz` / LZ4. Without a dictionary:

| File | Ratio | M3 Pro compress | M3 Pro decompress | i7 compress | i7 decompress |
|---|---:|---:|---:|---:|---:|
| `dickens` (English text) | 1.33 / 1.32 | 842 / 538 | 10,322 / 3,836 | 350 / 290 | 2,119 / 2,162 |
| `xml` (XML) | 2.07 / 1.95 | 840 / 689 | 10,990 / 4,098 | 403 / 382 | 2,450 / 2,336 |
| `nci` (chemical database) | 4.12 / 3.69 | 1,501 / 1,278 | 13,470 / 6,092 | 674 / 670 | 3,336 / 3,196 |
| `osdb` (database pages) | 1.15 / 1.18 | 1,250 / 954 | 14,396 / 4,600 | 448 / 376 | 3,142 / 2,556 |
| `samba` (source code) | 1.53 / 1.51 | 1,330 / 1,058 | 14,010 / 6,102 | 594 / 549 | 3,394 / 3,254 |
| `gh` (JSON logs) | 2.70 / 2.60 | 1,398 / 1,145 | 13,777 / 5,484 | 569 / 550 | 3,226 / 2,850 |
| `mozilla` (executables) | 1.94 / 1.85 | 1,010 / 863 | 8,860 / 4,332 | 488 / 465 | 2,210 / 2,176 |
| `mr` (medical image) | 1.61 / 1.61 | 1,258 / 898 | 12,666 / 4,340 | 528 / 472 | 2,736 / 2,407 |
| `ooffice` (Windows DLL) | 1.50 / 1.47 | 1,062 / 782 | 9,993 / 4,182 | 462 / 402 | 2,378 / 2,168 |
| `reymont` (Polish PDF) | 1.81 / 1.60 | 650 / 472 | 8,596 / 3,341 | 308 / 273 | 1,808 / 1,886 |
| `sao` (star catalogue) | 1.01 / 1.06 | 2,472 / 804 | 32,424 / 4,081 | 770 / 356 | 6,318 / 2,028 |
| `webster` (dictionary text) | 1.71 / 1.64 | 806 / 631 | 11,150 / 4,155 | 384 / 342 | 2,379 / 2,307 |
| `x-ray` (X-ray image) | 1.00 / 1.00 | 8,020 / 3,388 | 51,352 / 19,325 | 2,250 / 1,210 | 11,434 / 7,575 |

With a 64 KiB dictionary:

| File | Ratio | M3 Pro compress | M3 Pro decompress | i7 compress | i7 decompress |
|---|---:|---:|---:|---:|---:|
| `dickens` (English text) | 1.66 / 1.56 | 620 / 531 | 9,350 / 4,148 | 266 / 238 | 2,109 / 2,520 |
| `xml` (XML) | 2.03 / 2.01 | 807 / 687 | 11,598 / 4,395 | 356 / 328 | 2,842 / 2,564 |
| `nci` (chemical database) | 5.95 / 5.24 | 1,440 / 1,213 | 16,087 / 6,118 | 572 / 564 | 3,592 / 3,328 |
| `osdb` (database pages) | 2.37 / 2.18 | 956 / 768 | 13,348 / 5,015 | 396 / 334 | 3,019 / 2,810 |
| `samba` (source code) | 1.65 / 1.62 | 1,134 / 996 | 14,105 / 6,526 | 476 / 437 | 3,623 / 3,516 |
| `gh` (JSON logs) | 4.85 / 4.51 | 1,570 / 1,330 | 15,670 / 6,214 | 628 / 566 | 4,152 / 3,233 |
| `mozilla` (executables) | 1.83 / 1.85 | 980 / 914 | 9,738 / 4,719 | 417 / 404 | 2,598 / 2,513 |
| `mr` (medical image) | 1.69 / 1.77 | 1,102 / 853 | 12,380 / 4,957 | 442 / 366 | 2,965 / 2,898 |
| `ooffice` (Windows DLL) | 1.46 / 1.48 | 990 / 880 | 11,500 / 4,675 | 386 / 357 | 2,772 / 2,489 |
| `reymont` (Polish PDF) | 2.30 / 2.05 | 556 / 499 | 8,676 / 3,680 | 278 / 260 | 2,040 / 2,260 |
| `sao` (star catalogue) | 1.06 / 1.06 | 1,156 / 963 | 16,999 / 7,153 | 362 / 316 | 3,506 / 3,335 |
| `webster` (dictionary text) | 2.13 / 1.98 | 646 / 578 | 10,460 / 4,321 | 299 / 282 | 2,464 / 2,587 |
| `x-ray` (X-ray image) | 1.00 / 1.01 | 5,134 / 2,679 | 52,261 / 19,050 | 1,447 / 783 | 11,738 / 7,022 |

## Where LZ4 is faster or smaller

Every file where LZ4 is ahead by more than 3%, at any block size. Combinations that are not listed have no such file.

Compression:

| Machine | Dictionary | Block | LZ4 ahead by |
|---|---|---|---|
| Apple M3 Pro | 64 KiB | 1 KiB | sao 5% |
| Intel i7-3667U | none | 1 KiB | nci 6% |
| Intel i7-3667U | none | 16 KiB | nci 3.3% |
| Intel i7-3667U | none | 64 KiB | reymont 12% |
| Intel i7-3667U | 64 KiB | 1 KiB | ooffice 4%, sao 10% |
| Intel i7-3667U | 64 KiB | 16 KiB | dickens 4%, mozilla 3.4% |
| Intel i7-3667U | 64 KiB | 64 KiB | dickens 4% |

Decompression:

| Machine | Dictionary | Block | LZ4 ahead by |
|---|---|---|---|
| Intel i7-3667U | none | 4 KiB | reymont 4% |
| Intel i7-3667U | 64 KiB | 1 KiB | dickens 12% |
| Intel i7-3667U | 64 KiB | 4 KiB | dickens 19%, reymont 11%, webster 5% |
| Intel i7-3667U | 64 KiB | 16 KiB | dickens 21%, reymont 10%, webster 4% |
| Intel i7-3667U | 64 KiB | 64 KiB | dickens 21%, reymont 8%, webster 4% |

Size, on both machines. The figure is how much larger the `simdlz` output is:

| Dictionary | Block | LZ4 ahead by |
|---|---|---|
| none | 1 KiB | osdb 5%, mr 4% |
| none | 4 KiB | sao 5% |
| none | 16 KiB | sao 5% |
| none | 64 KiB | sao 3.1%, x-ray 4% |
| 64 KiB | 1 KiB | mr 4% |
| 64 KiB | 4 KiB | mr 5% |

## Random order and buffers of the exact size

The tables above decompress blocks in the order of the file, with spare room behind the output. This table shows the
alternatives, in MB/s. Each cell is `simdlz` / LZ4, and "–" means not measured.

| Block | Dictionary | M3 Pro in order | M3 Pro random | M3 Pro exact | i7 in order | i7 random | i7 exact |
|---|---|---:|---:|---:|---:|---:|---:|
| 1 KiB | none | 13,649 / 5,037 | 6,741 / 3,986 | 12,916 / 5,084 | 3,466 / 2,630 | 2,001 / 1,619 | 3,415 / 2,627 |
| 4 KiB | none | 13,953 / 5,015 | 9,296 / 4,504 | 13,019 / 5,095 | 3,121 / 2,632 | 2,881 / 2,492 | 2,851 / 2,546 |
| 16 KiB | none | 13,431 / 4,633 | – | 13,465 / 4,783 | 3,305 / 2,603 | – | 3,111 / 2,507 |
| 64 KiB | none | 13,379 / 4,449 | – | 13,483 / 4,500 | 3,139 / 2,491 | – | 2,994 / 2,411 |
| 1 KiB | 64 KiB | 11,427 / 4,982 | 6,383 / 3,966 | – | 3,217 / 2,716 | 1,894 / 1,721 | – |
| 4 KiB | 64 KiB | 13,658 / 5,604 | 9,324 / 5,003 | – | 3,239 / 3,015 | 3,021 / 2,832 | – |

- **Random:** the blocks are decompressed in a random order. Both libraries are slower, and `simdlz` loses more. The
  speeds of single files vary too much between runs to compare them.
- **Exact:** each block is decompressed into a slice of exactly its length (`decompress_block_into`), without a
  dictionary. On the i7, LZ4 is then faster on five files with 4 KiB blocks, by up to 9%, and on `reymont` with 64 KiB
  blocks, by 3.2%. Differences of a few percent between the columns are noise.

## Test conditions

| Machine | Instruction set used by `simdlz` |
|---|---|
| Apple M3 Pro | NEON |
| Intel i7-3667U (Ivy Bridge, 2012 laptop) | SSE4.2 |

The speed of the AVX2 code has not been measured. The figures are for commit `1260a1a`. On the M3 Pro it was built with
Rust 1.100.1 and Apple clang 21.0.0, and run on macOS
27.2.1. For the i7 it was built with Rust 1.100.1 and GCC 12.2.0, and run on Linux.

- **Levels:** LZ4 and zstd run at level 1, their fast standard level, and ZXC at level 3, its default. `simdlz` has one
  level. ZXC's setting for the block size starts at 4 KiB, so blocks of 1 KiB use that one.
- **Data:** at most the first 8 MiB of each file. The first 4 MiB train the dictionary, and the rest is the test data.
- **Tuning:** the token table of the format was built from other data. The compressor was first tuned on `dickens`,
  `xml`, `nci`, `osdb`, `samba` and `gh`. Later changes were measured on all 13 files.
- **Dictionaries:** each library uses its own trainer. LZ4 has none, so it uses a dictionary made by zstd's.
- **Headers:** the ratios include the headers that ZXC (8 bytes) and zstd (a 4-byte magic number, among others) write
  for each block. Blocks of `simdlz` and LZ4 have no such header.
- **Noise:** each figure is the mean of two runs on machines shared with other work. Runs whose averages differed by
  more than 10% were repeated, and the two that agreed best were used. The averages above differed by up to 7% between
  the runs, or 9% for random order and exact buffers. Single files, in order, differed by up to 15% on the M3 Pro and
  27% on the i7.

## Running the benchmark

To repeat the figures on this page, check out commit `1260a1a`. `simdlz-bench` uses only the public API of simdlz.
Building it needs a C compiler. It reads 13 files from the directory named by `SIMDLZ_DATA`: `gh.jsonl`, the start of
the GH Archive file for the hour `2024-01-01-12`, and all twelve files of the Silesia corpus in `silesia/`.

```sh
mkdir -p data/silesia
curl -fL -o silesia.zip https://sun.aei.polsl.pl/~sdeor/corpus/silesia.zip
unzip silesia.zip -d data/silesia
curl -fL https://data.gharchive.org/2024-01-01-12.json.gz | gunzip | head -c 8388608 > data/gh.jsonl
```

```sh
SIMDLZ_DATA=data cargo run -p simdlz-bench --release                  # 4 KiB blocks, 31 passes
SIMDLZ_DATA=data cargo run -p simdlz-bench --release -- 65536 11      # block size, passes
SIMDLZ_DATA=data cargo run -p simdlz-bench --release -- 1024 7 random # block size, passes, mode
```

For each file and codec, the benchmark prints the compressed size as a fraction of the input and the speed of compression
and decompression in MB/s. `MEAN-6` and `MEAN-7` are the geometric means of the first six and the last seven files; the
averages on this page are over all 13. The workspace's release profile uses fat LTO and one codegen unit.

**Modes.** They differ in decompression only:

| Mode | Order of the blocks | Output |
|---|---|---|
| `in-order`, the default | That of the file | With spare room behind the block |
| `random` | Random. It changes with each pass, but is the same for every codec and every run | The same |
| `exact` | That of the file | A slice of exactly the block's length. Only codecs without a dictionary |

This page uses 15 passes for 4 KiB blocks and 7 for the other sizes.

**Procedure.** The test data is cut into independent blocks. Every block of every codec is first decompressed and compared
with its input. Then come the timed passes. Each one goes through all 13 files, and for each file compresses and
then decompresses all blocks with each codec in turn, starting with a different codec every time. One extra pass comes
first and is discarded, and each figure is the median of the others.

**Codecs.** Each library is called through the fastest calls we found. Dictionaries hold at most 65,535 bytes, except
that the one for LZ4 has 65,536, because LZ4 has a faster loop for exactly that size.

| Rows | Library calls | Dictionary |
|---|---|---|
| `simdlz` | `Compressor`, `Decompressor::decompress_block_append` to a `Vec` that is cleared for each block; in the mode `exact`, `Decompressor::decompress_block_into` | none |
| `simdlz+dict` | `Compressor`, `DictDecompressor::decompress_block_ref` | simdlz's trainer |
| `lz4` | `LZ4_compress_fast_extState`, or `LZ4_compress_fast_extState_fastReset` for blocks of up to 1 KiB; `LZ4_decompress_safe` | none |
| `lz4+dict` | `LZ4_loadDictSlow` once; then, for each block, `LZ4_compress_fast_continue` with a copy of that stream, on a copy of the block directly behind the dictionary; `LZ4_decompress_safe_usingDict` | The content of one from zstd's builder, since LZ4 has no trainer |
| `zstd` | Contexts that are reused, one frame per block, without the content size and dictionary ID | none |
| `zstd+dict` | The same, with the dictionary loaded once; `ZSTD_decompress_usingDDict` with a dictionary made by `ZSTD_createDDict_byReference` | zstd's builder |
| `zxc`, `zxc+dict` | The block interface, without checksums | none; ZXC's trainer |

**Copies when compressing.** The time of `lz4+dict` includes copying the 16 KiB hash table and the block. This is faster
than `LZ4_attach_dictionary`, which avoids both copies but has to look in two tables.
