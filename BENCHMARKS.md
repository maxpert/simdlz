# Benchmarks

`simdlz` compared with the C libraries of LZ4 1.10, ZXC 1.1 and zstd 1.6. There are two separate measurements, with
different programs and content. Don't compare numbers of one with numbers of the other.

- **Single blocks** on one thread: [averages](#averages), [each file](#each-file-4-kib-blocks),
  [where LZ4 is ahead](#where-lz4-is-faster-or-smaller),
  [random order and exact buffers](#random-order-and-buffers-of-the-exact-size), [test conditions](#test-conditions) and
  [how to run it](#running-the-benchmark).
- **[Streams](#streams)**, [with checksums](#with-checksums), [messages](#messages-of-4-kib),
  [several threads](#several-threads), [random reads](#random-reads) and
  [how they were measured](#how-the-streams-were-measured).

In all tables:

- **Ratio** is the original size divided by the compressed size: higher is better. Dictionaries are not counted.
- **Speeds** are in MB/s of uncompressed data, with 1 MB = 1,000,000 bytes.

## Averages

Geometric means over 13 files, for single blocks.

Without a dictionary:

| Block | Compressor | Ratio | M3 Pro compress | M3 Pro decompress | i7 compress | i7 decompress |
|---|---|---:|---:|---:|---:|---:|
| 1 KiB | simdlz | 1.45 | 1,445 | 14,209 | 561 | 3,650 |
| 1 KiB | LZ4 -1 | 1.44 | 930 | 5,260 | 420 | 2,579 |
| 1 KiB | ZXC -3 | 1.30 | 846 | 9,382 | 334 | 3,241 |
| 1 KiB | zstd -1 | 1.82 | 215 | 625 | 95 | 308 |
| 4 KiB | simdlz | 1.67 | 1,346 | 14,542 | 561 | 3,353 |
| 4 KiB | LZ4 -1 | 1.62 | 928 | 5,172 | 454 | 2,654 |
| 4 KiB | ZXC -3 | 1.49 | 818 | 12,431 | 341 | 3,780 |
| 4 KiB | zstd -1 | 2.18 | 398 | 954 | 163 | 424 |
| 16 KiB | simdlz | 1.84 | 1,223 | 13,836 | 518 | 3,482 |
| 16 KiB | LZ4 -1 | 1.82 | 841 | 4,780 | 428 | 2,458 |
| 16 KiB | ZXC -3 | 1.71 | 705 | 12,557 | 318 | 4,318 |
| 16 KiB | zstd -1 | 2.50 | 501 | 1,288 | 213 | 585 |
| 64 KiB | simdlz | 2.05 | 1,110 | 13,227 | 475 | 3,361 |
| 64 KiB | LZ4 -1 | 2.00 | 806 | 4,536 | 421 | 2,401 |
| 64 KiB | ZXC -3 | 1.95 | 606 | 12,334 | 277 | 4,111 |
| 64 KiB | zstd -1 | 2.69 | 676 | 1,643 | 266 | 726 |
| 256 KiB | simdlz | 2.12 | 1,085 | 12,577 | 458 | 3,411 |
| 256 KiB | LZ4 -1 | 2.04 | 956 | 6,029 | 454 | 3,110 |
| 256 KiB | ZXC -3 | 2.10 | 620 | 13,902 | 268 | 4,014 |
| 256 KiB | zstd -1 | 2.88 | 678 | 1,749 | 260 | 750 |
| 1 MiB | simdlz | 2.12 | 1,106 | 12,547 | 470 | 3,273 |
| 1 MiB | LZ4 -1 | 2.04 | 939 | 5,956 | 447 | 2,982 |
| 1 MiB | ZXC -3 | 2.08 | 748 | 15,665 | 311 | 4,029 |
| 1 MiB | zstd -1 | 2.92 | 705 | 1,875 | 279 | 813 |

With a 64 KiB dictionary:

| Block | Compressor | Ratio | M3 Pro compress | M3 Pro decompress | i7 compress | i7 decompress |
|---|---|---:|---:|---:|---:|---:|
| 1 KiB | simdlz | 1.92 | 933 | 12,042 | 358 | 3,276 |
| 1 KiB | LZ4 -1 | 1.83 | 801 | 5,150 | 313 | 2,713 |
| 1 KiB | ZXC -3 | 1.85 | 99 | 6,635 | 39 | 2,172 |
| 1 KiB | zstd -1 | 2.24 | 446 | 905 | 157 | 493 |
| 4 KiB | simdlz | 2.02 | 1,109 | 14,000 | 446 | 3,560 |
| 4 KiB | LZ4 -1 | 1.94 | 921 | 5,753 | 390 | 3,048 |
| 4 KiB | ZXC -3 | 2.01 | 177 | 8,088 | 76 | 2,460 |
| 4 KiB | zstd -1 | 2.52 | 399 | 1,310 | 158 | 591 |
| 16 KiB | simdlz | 2.15 | 1,105 | 14,206 | 449 | 3,522 |
| 16 KiB | LZ4 -1 | 2.02 | 946 | 5,909 | 405 | 3,099 |
| 16 KiB | ZXC -3 | 2.16 | 226 | 8,226 | 110 | 2,749 |
| 16 KiB | zstd -1 | 2.71 | 507 | 1,501 | 202 | 684 |
| 64 KiB | simdlz | 2.18 | 1,205 | 14,589 | 478 | 3,671 |
| 64 KiB | LZ4 -1 | 2.05 | 928 | 5,845 | 420 | 3,130 |
| 64 KiB | ZXC -3 | 2.26 | 246 | 8,564 | 123 | 2,847 |
| 64 KiB | zstd -1 | 2.82 | 597 | 1,652 | 223 | 729 |

- **Blocks of 256 KiB and 1 MiB** have no dictionary, because `simdlz` takes one only up to 64 KiB.
- `simdlz` is faster than LZ4 in every average. On the i7, its lead in compression is only 1% with 256 KiB blocks and 5%
  with 1 MiB. Its ratio is higher too, but at 1 and 16 KiB without a dictionary the difference is only about 1%.
- Without a dictionary, ZXC decompresses faster than `simdlz` on the i7 from 4 KiB blocks up, and on the M3 Pro with
  256 KiB and 1 MiB. With a dictionary, its ratio is higher from 16 KiB up.
- zstd has the highest ratio everywhere.
- `x-ray` and `sao` hardly compress, and `simdlz` handles such data much faster than other files, which raises its
  averages. Without these two files, its lead over LZ4 on the i7, with 4 KiB blocks and no dictionary, falls from 23% to
  12% in compression and from 26% to 14% in decompression. In compression on the i7, LZ4 is then 2.4% faster than
  `simdlz` with 256 KiB blocks and 1.1% with 1 MiB, and at 64 KiB the two are within 2%. The smallest lead in
  decompression is then 8%.
- **The rows of ZXC and zstd up to 64 KiB** are from earlier runs. As a check, both ran again with 4 and 64 KiB. Their
  averages were 1 to 4% higher than in the tables on the M3 Pro, and between 3% lower and 4% higher on the i7.

## Each file, 4 KiB blocks

Each cell is `simdlz` / LZ4. Without a dictionary:

| File | Ratio | M3 Pro compress | M3 Pro decompress | i7 compress | i7 decompress |
|---|---:|---:|---:|---:|---:|
| `dickens` (English text) | 1.33 / 1.32 | 858 / 558 | 10,833 / 3,897 | 374 / 294 | 2,302 / 2,224 |
| `xml` (XML) | 2.07 / 1.95 | 856 / 709 | 11,239 / 4,260 | 418 / 385 | 2,716 / 2,312 |
| `nci` (chemical database) | 4.12 / 3.69 | 1,535 / 1,321 | 13,875 / 6,245 | 681 / 677 | 3,591 / 3,215 |
| `osdb` (database pages) | 1.15 / 1.18 | 1,279 / 976 | 18,484 / 4,783 | 472 / 410 | 3,306 / 2,570 |
| `samba` (source code) | 1.53 / 1.51 | 1,366 / 1,080 | 13,814 / 6,248 | 609 / 546 | 3,540 / 3,214 |
| `gh` (JSON logs) | 2.71 / 2.60 | 1,434 / 1,171 | 13,742 / 5,650 | 579 / 547 | 3,587 / 2,862 |
| `mozilla` (executables) | 1.95 / 1.85 | 1,061 / 890 | 9,194 / 4,475 | 475 / 466 | 2,337 / 2,214 |
| `mr` (medical image) | 1.62 / 1.61 | 1,298 / 922 | 12,533 / 4,507 | 544 / 472 | 3,066 / 2,418 |
| `ooffice` (Windows DLL) | 1.50 / 1.47 | 1,081 / 800 | 10,478 / 4,244 | 479 / 400 | 2,457 / 2,174 |
| `reymont` (Polish PDF) | 1.81 / 1.60 | 661 / 486 | 8,738 / 3,445 | 319 / 282 | 2,009 / 1,919 |
| `sao` (star catalogue) | 1.01 / 1.06 | 2,495 / 820 | 34,828 / 4,179 | 815 / 359 | 6,495 / 2,058 |
| `webster` (dictionary text) | 1.71 / 1.64 | 828 / 648 | 10,979 / 4,307 | 396 / 342 | 2,569 / 2,334 |
| `x-ray` (X-ray image) | 1.00 / 1.00 | 8,310 / 3,461 | 54,383 / 20,390 | 2,389 / 1,227 | 12,157 / 7,744 |

With a 64 KiB dictionary:

| File | Ratio | M3 Pro compress | M3 Pro decompress | i7 compress | i7 decompress |
|---|---:|---:|---:|---:|---:|
| `dickens` (English text) | 1.66 / 1.56 | 618 / 548 | 9,900 / 4,311 | 268 / 255 | 2,355 / 2,563 |
| `xml` (XML) | 2.03 / 2.01 | 824 / 694 | 11,936 / 4,574 | 366 / 331 | 3,132 / 2,607 |
| `nci` (chemical database) | 5.96 / 5.24 | 1,418 / 1,260 | 16,168 / 6,173 | 648 / 587 | 4,465 / 3,318 |
| `osdb` (database pages) | 2.37 / 2.18 | 965 / 812 | 13,950 / 5,150 | 400 / 344 | 3,361 / 2,788 |
| `samba` (source code) | 1.65 / 1.62 | 1,167 / 1,036 | 14,270 / 6,584 | 483 / 450 | 3,906 / 3,645 |
| `gh` (JSON logs) | 4.95 / 4.51 | 1,602 / 1,373 | 14,920 / 6,252 | 652 / 578 | 4,694 / 3,217 |
| `mozilla` (executables) | 1.84 / 1.85 | 1,003 / 959 | 10,150 / 4,934 | 340 / 404 | 2,675 / 2,508 |
| `mr` (medical image) | 1.71 / 1.77 | 1,133 / 876 | 12,616 / 5,099 | 466 / 379 | 3,290 / 2,938 |
| `ooffice` (Windows DLL) | 1.46 / 1.48 | 1,006 / 896 | 12,076 / 4,781 | 400 / 360 | 2,975 / 2,509 |
| `reymont` (Polish PDF) | 2.30 / 2.05 | 566 / 513 | 9,010 / 3,796 | 277 / 264 | 2,235 / 2,277 |
| `sao` (star catalogue) | 1.06 / 1.06 | 1,175 / 977 | 18,149 / 7,239 | 374 / 319 | 3,747 / 3,316 |
| `webster` (dictionary text) | 2.13 / 1.98 | 662 / 600 | 10,567 / 4,453 | 301 / 287 | 2,711 / 2,620 |
| `x-ray` (X-ray image) | 1.00 / 1.01 | 5,842 / 2,743 | 52,347 / 19,918 | 1,724 / 806 | 12,248 / 7,390 |

## Where LZ4 is faster or smaller

Every file where LZ4 is ahead by more than 3%, at any block size. Combinations that are not listed have no such file. On
the i7, single files varied a lot between the three runs. Where LZ4 was not ahead by more than 3% in each of them, the
entry is in italics.

Compression:

| Machine | Dictionary | Block | LZ4 ahead by |
|---|---|---|---|
| Intel i7-3667U | none | 1 KiB | nci 7% |
| Intel i7-3667U | none | 64 KiB | *xml 26%*, *nci 12%*, reymont 8% |
| Intel i7-3667U | none | 256 KiB | dickens 10%, *mozilla 7%*, mr 6%, webster 9% |
| Intel i7-3667U | none | 1 MiB | dickens 12%, *mozilla 3.2%*, mr 9%, *webster 6%* |
| Intel i7-3667U | 64 KiB | 1 KiB | *sao 6%* |
| Intel i7-3667U | 64 KiB | 4 KiB | *mozilla 19%* |
| Intel i7-3667U | 64 KiB | 16 KiB | reymont 12%, sao 10%, *webster 6%* |
| Intel i7-3667U | 64 KiB | 64 KiB | *dickens 4%* |

Decompression:

| Machine | Dictionary | Block | LZ4 ahead by |
|---|---|---|---|
| Intel i7-3667U | none | 256 KiB | dickens 19%, reymont 6% |
| Intel i7-3667U | none | 1 MiB | dickens 20%, mr 9%, reymont 7% |
| Intel i7-3667U | 64 KiB | 4 KiB | dickens 9% |
| Intel i7-3667U | 64 KiB | 16 KiB | dickens 12%, *ooffice 11%*, *reymont 3.2%* |
| Intel i7-3667U | 64 KiB | 64 KiB | dickens 7%, *nci 15%* |

Size, on both machines. The figure is how much larger the `simdlz` output is:

| Dictionary | Block | LZ4 ahead by |
|---|---|---|
| none | 1 KiB | osdb 5% |
| none | 4 KiB | sao 5% |
| none | 16 KiB | sao 5% |
| none | 64 KiB | sao 3.1%, x-ray 4% |
| 64 KiB | 4 KiB | mr 4% |

## Random order and buffers of the exact size

The tables above decompress blocks in the order of the file, with spare room behind the output. This table shows the
alternatives, in MB/s. Each cell is `simdlz` / LZ4, and "–" means not measured.

| Block | Dictionary | M3 Pro in order | M3 Pro random | M3 Pro exact | i7 in order | i7 random | i7 exact |
|---|---|---:|---:|---:|---:|---:|---:|
| 1 KiB | none | 14,209 / 5,260 | 6,675 / 3,893 | 12,959 / 5,126 | 3,650 / 2,579 | 2,148 / 1,701 | 3,583 / 2,646 |
| 4 KiB | none | 14,542 / 5,172 | 9,300 / 4,531 | 13,121 / 5,111 | 3,353 / 2,654 | 3,173 / 2,559 | 3,266 / 2,723 |
| 16 KiB | none | 13,836 / 4,780 | – | 13,352 / 4,786 | 3,482 / 2,458 | – | 3,586 / 2,555 |
| 64 KiB | none | 13,227 / 4,536 | – | 13,076 / 4,514 | 3,361 / 2,401 | – | 3,527 / 2,510 |
| 1 KiB | 64 KiB | 12,042 / 5,150 | 6,432 / 3,899 | – | 3,276 / 2,713 | 2,049 / 1,843 | – |
| 4 KiB | 64 KiB | 14,000 / 5,753 | 9,384 / 4,996 | – | 3,560 / 3,048 | 3,245 / 2,897 | – |

- **Random:** the blocks are decompressed in a random order. Both libraries are slower. On the M3 Pro, `simdlz` loses
  more. Without a dictionary, it is 53% slower with blocks of 1 KiB and 36% with 4 KiB. LZ4 is 26% and 12% slower. On
  the i7, LZ4 is ahead by more than 3% on `nci` (9%, 1 KiB, no dictionary), `reymont` (9% with 1 KiB and 3.4% with 4
  KiB, with a dictionary) and `dickens` (14%, 4 KiB, with a dictionary).
- **Exact:** each block is decompressed into a slice of exactly its length (`decompress_block_into`), without a
  dictionary. LZ4 is then ahead by more than 3% on no file. On the M3 Pro, `simdlz` is 9 to 10% slower than in order with
  blocks of 1 and 4 KiB. Differences of a few percent between the columns are noise.

## Test conditions

This section and the next are about single blocks.

| Machine | Instruction set used by `simdlz` |
|---|---|
| Apple M3 Pro | NEON |
| Intel i7-3667U (Ivy Bridge, 2012 laptop) | SSE4.2 |

The speed of the AVX2 code has not been measured. On the M3 Pro the benchmark was built with Rust 1.100.1 and Apple
clang 21.0.0, and run on macOS 27.2.1. For the i7 it was built with Rust 1.100.1 and GCC 12.2.0, and run on Linux.

- **Commit:** `d291c65`. The rows of ZXC and zstd with blocks of up to 64 KiB are from runs of commit `1260a1a`, with the
  same versions of the libraries and the same content.
- **Levels:** LZ4 and zstd run at level 1, their fast standard level, and ZXC at level 3, its default. `simdlz` has one
  level. ZXC's setting for the block size starts at 4 KiB, so blocks of 1 KiB use that one.
- **Data:** at most the first 8 MiB of each file. The first 4 MiB train the dictionary, and the rest is the test data.
- **Tuning:** the token table of the format was built from other data. The compressor was first tuned on `dickens`,
  `xml`, `nci`, `osdb`, `samba` and `gh`. Later changes were measured on all 13 files.
- **Dictionaries:** each library uses its own trainer. LZ4 has none, so it uses a dictionary made by zstd's.
- **Headers:** the ratios include the headers that ZXC (8 bytes) and zstd (a 4-byte magic number, among others) write
  for each block. Blocks of `simdlz` and LZ4 have no such header.
- **Noise:** the machines were shared with other work. Each figure is the median of three runs. In each of them, `simdlz`
  and LZ4 took turns. On the M3 Pro, the averages of the runs were at most 4% apart, and single files at most 22%. On the
  i7, the averages were up to 21% apart, and single files up to 97%. The older figures of ZXC and zstd are the mean of
  the two runs that agreed best. Their averages were up to 7% apart.

## Running the benchmark

To repeat the figures for single blocks, check out the commit named under [test conditions](#test-conditions).
`simdlz-bench` uses only the public API of simdlz. Building it needs a C compiler. It reads 13 files from the directory
named by `SIMDLZ_DATA`: `gh.jsonl`, the start of the GH Archive file for the hour `2024-01-01-12`, and all twelve files of
the Silesia corpus in `silesia/`.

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
SIMDLZ_DATA=data cargo run -p simdlz-bench --release -- 262144 7 in-order simdlz,lz4 # and only these libraries
```

Blocks of more than 64 KiB run without a dictionary. A rest at the end of a file that is shorter than a block is left
out, so with 1 MiB blocks `xml` and `ooffice` have only one block.

For each file and codec, the benchmark prints the compressed size as a fraction of the input and the speed of compression
and decompression in MB/s. `MEAN-6` and `MEAN-7` are the geometric means of the first six and the last seven files; the
averages above are over all 13. The workspace's release profile uses fat LTO and one codegen unit.

**Modes.** They differ in decompression only:

| Mode | Order of the blocks | Output |
|---|---|---|
| `in-order`, the default | That of the file | With spare room behind the block |
| `random` | Random. It changes with each pass, but is the same for every codec and every run | The same |
| `exact` | That of the file | A slice of exactly the block's length. Only codecs without a dictionary |

The tables above use 15 passes for 4 KiB blocks and 7 for the other sizes.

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

## Streams

One thread, checksums off in all libraries. "Small" means that 4 KiB go in and at most 4 KiB come out with each call.
"Large" means pieces of 128 KiB. Memory is in KiB. An asterisk marks the default size of a library. The default of
`simdlz` is 1 MiB for a stream on one thread, 256 KiB with several threads, and 64 KiB with a dictionary, which is also
the most it takes with one. zstd has a window in place of a block size. The program for these measurements is not in the
repository.

The rows of zstd and ZXC are from earlier runs, unless a table says otherwise. As a check, both ran again with 64 KiB
and the 13 files. They were between 2% slower and 3% faster than in the tables on the M3 Pro, and 2 to 13% slower on the
i7.

### Apple M3 Pro

1 MiB from each of the 13 files, joined:

| Compressor | Block or window | Ratio | Write, small | Read, small | Write, large | Read, large | Writer, small | Reader, small | Writer, large | Reader, large |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| simdlz | 4 KiB | 1.57 | 1,137 | 10,066 | 1,167 | 12,862 | 14 | 9 | 14 | 5 |
| simdlz | 16 KiB | 1.72 | 1,060 | 10,184 | 1,074 | 12,816 | 55 | 33 | 39 | <1 |
| simdlz | 64 KiB | 1.88 | 1,010 | 9,238 | 1,041 | 12,245 | 169 | 129 | 105 | <1 |
| simdlz | 256 KiB | 1.93 | 965 | 8,928 | 1,001 | 11,100 | 233 | 193 | 233 | 129 |
| simdlz | 1 MiB* | 1.94 | 946 | 8,863 | 977 | 10,316 | 233 | 193 | 233 | 129 |
| LZ4, independent | 64 KiB | 1.85 | 799 | 3,860 | 800 | 4,380 | 80 | 128 | 16 | 128 |
| LZ4, independent | 256 KiB | 1.87 | 901 | 4,841 | 943 | 5,440 | 272 | 512 | 16 | 512 |
| LZ4, independent | 1 MiB | 1.88 | 901 | 4,868 | 942 | 5,430 | 1,040 | 2,048 | 16 | 2,048 |
| LZ4, linked | 64 KiB* | 1.88 | 891 | 4,631 | 863 | 5,217 | 208 | 256 | 80 | 256 |
| zstd -1 | 4 KiB | 1.91 | 484 | 1,115 | 487 | 1,129 | 116 | 110 | 116 | 110 |
| zstd -1 | 16 KiB | 2.15 | 653 | 1,500 | 656 | 1,540 | 197 | 158 | 197 | 158 |
| zstd -1 | 64 KiB | 2.33 | 728 | 1,640 | 729 | 1,704 | 521 | 350 | 521 | 350 |
| zstd -1 | 512 KiB* | 2.46 | 660 | 1,704 | 663 | 1,782 | 1,338 | 990 | 1,338 | 990 |
| zstd -3 | 64 KiB | 2.46 | 456 | 1,495 | 459 | 1,536 | 1,225 | 350 | 1,225 | 350 |
| zstd -3 | 2 MiB* | 2.66 | 355 | 1,554 | 356 | 1,621 | 3,578 | 2,526 | 3,578 | 2,526 |
| ZXC -3 | 4 KiB | 1.42 | 687 | 8,887 | 688 | 10,288 | 313 | 21 | 313 | 21 |
| ZXC -3 | 16 KiB | 1.58 | 558 | 9,375 | 563 | 10,775 | 368 | 69 | 368 | 69 |
| ZXC -3 | 64 KiB | 1.79 | 441 | 8,312 | 442 | 9,103 | 614 | 261 | 614 | 261 |
| ZXC -3 | 512 KiB* | 1.83 | 434 | 8,460 | 436 | 9,463 | 2,854 | 2,053 | 2,854 | 2,053 |

The second half of `gh.jsonl`, 4 MiB, without a dictionary and with one of 64 KiB. ZXC's streams take no dictionary:

| Compressor | Block or window | Dictionary | Ratio | Write, small | Read, small | Write, large | Read, large | Writer, small | Reader, small | Writer, large | Reader, large |
|---|---:|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| simdlz | 64 KiB | no | 4.59 | 1,657 | 12,591 | 1,703 | 15,910 | 169 | 91 | 41 | <1 |
| simdlz | 256 KiB | no | 5.07 | 1,603 | 12,391 | 1,675 | 15,101 | 233 | 155 | 169 | 129 |
| simdlz | 1 MiB* | no | 5.18 | 1,665 | 12,336 | 1,699 | 14,385 | 233 | 155 | 169 | 129 |
| LZ4, independent | 64 KiB | no | 4.39 | 1,387 | 5,597 | 1,416 | 6,212 | 80 | 128 | 16 | 128 |
| LZ4, independent | 1 MiB | no | 5.06 | 1,336 | 6,079 | 1,449 | 6,595 | 1,040 | 2,048 | 16 | 2,048 |
| LZ4, linked | 64 KiB* | no | 5.10 | 1,318 | 5,741 | 1,317 | 6,345 | 208 | 256 | 80 | 256 |
| zstd -1 | 64 KiB | no | 6.37 | 1,207 | 2,746 | 1,210 | 2,793 | 521 | 350 | 521 | 350 |
| zstd -3 | 64 KiB | no | 6.62 | 924 | 2,584 | 939 | 2,672 | 1,225 | 350 | 1,225 | 350 |
| ZXC -3 | 64 KiB | no | 4.51 | 663 | 8,336 | 658 | 8,883 | 614 | 261 | 614 | 261 |
| simdlz | 4 KiB | yes | 4.93 | 1,576 | 11,968 | 1,510 | 14,018 | 22 | 5 | 18 | 5 |
| simdlz | 16 KiB | yes | 5.68 | 1,655 | 12,415 | 1,722 | 15,843 | 71 | 26 | 39 | <1 |
| simdlz | 64 KiB* | yes | 5.90 | 1,786 | 12,298 | 1,911 | 16,716 | 185 | 83 | 57 | <1 |
| LZ4, independent | 64 KiB | yes | 5.31 | 1,294 | 4,411 | 1,313 | 4,844 | 80 | 128 | 16 | 128 |
| LZ4, linked | 64 KiB* | yes | 5.12 | 1,319 | 5,778 | 1,306 | 6,245 | 208 | 256 | 80 | 256 |
| zstd -1 | 4 KiB | yes | 3.58 | 632 | 1,426 | 632 | 1,411 | 84 | 110 | 84 | 110 |
| zstd -1 | 16 KiB | yes | 4.88 | 952 | 2,171 | 947 | 2,236 | 165 | 158 | 165 | 158 |
| zstd -1 | 64 KiB | yes | 6.41 | 1,178 | 2,623 | 1,200 | 2,737 | 489 | 350 | 489 | 350 |
| zstd -1 | 512 KiB* | yes | 9.61 | 1,310 | 3,096 | 1,305 | 3,271 | 1,306 | 990 | 1,306 | 990 |
| zstd -3 | 64 KiB | yes | 6.65 | 929 | 2,549 | 930 | 2,625 | 841 | 350 | 841 | 350 |
| zstd -3 | 2 MiB* | yes | 11.44 | 954 | 3,146 | 967 | 3,345 | 3,194 | 2,526 | 3,194 | 2,526 |

- **Memory of LZ4.** The caller has to bring an output buffer with room for a whole block, which is not counted. `simdlz`
  has its own, which is counted.
- **LZ4 with linked blocks,** the default of its library, is 4% larger than `simdlz` at its default size on the 13 files,
  and 2% on the JSON. With blocks of 64 KiB in both, it is as small on the 13 files and 10% smaller on the JSON. Linked
  blocks can't be decompressed on their own.
- **The ratios are those of small pieces.** With large pieces, LZ4 with blocks of 256 KiB and 1 MiB compresses less: 1.85
  on the 13 files, and 4.77 on the JSON with 1 MiB. The other ratios are the same.
- **Larger blocks** of `simdlz` compress smaller, but on the 13 files they are read and written a little more slowly.
- **zstd compresses smaller** in nearly all rows. Level 1 is its fastest normal level, and higher levels compress more and
  more slowly. It also has faster negative levels, which were not measured.
- **The dictionary itself comes on top.** Streams can share it. For writing and reading it takes 112 and 64 KiB with
  `simdlz`, 336 and 64 KiB with LZ4, and 111 and 91 KiB with zstd at level 1.

### Intel i7-3667U

The same content. The memory was the same, too. **These numbers scatter:** the three runs were typically 8% apart, one
figure in ten more than 20%, and one 75%, because the machine was not idle. Smaller differences mean nothing.

| Compressor | Block or window | Ratio | Write, small | Read, small | Write, large | Read, large |
|---|---:|---:|---:|---:|---:|---:|
| simdlz | 4 KiB | 1.57 | 465 | 2,410 | 504 | 2,715 |
| simdlz | 16 KiB | 1.72 | 447 | 2,308 | 428 | 2,865 |
| simdlz | 64 KiB | 1.88 | 370 | 2,189 | 425 | 2,980 |
| simdlz | 256 KiB | 1.93 | 373 | 1,927 | 414 | 2,773 |
| simdlz | 1 MiB* | 1.94 | 372 | 2,074 | 410 | 2,619 |
| LZ4, independent | 64 KiB | 1.85 | 405 | 1,760 | 420 | 2,261 |
| LZ4, independent | 256 KiB | 1.87 | 410 | 2,068 | 439 | 2,391 |
| LZ4, independent | 1 MiB | 1.88 | 396 | 1,921 | 398 | 2,426 |
| LZ4, linked | 64 KiB* | 1.88 | 411 | 2,028 | 379 | 2,515 |
| zstd -1 | 4 KiB | 1.91 | 187 | 493 | 181 | 488 |
| zstd -1 | 16 KiB | 2.15 | 243 | 629 | 238 | 605 |
| zstd -1 | 64 KiB | 2.33 | 264 | 700 | 255 | 716 |
| zstd -1 | 512 KiB* | 2.46 | 244 | 723 | 241 | 754 |
| zstd -3 | 64 KiB | 2.46 | 156 | 620 | 152 | 649 |
| zstd -3 | 2 MiB* | 2.66 | 99 | 631 | 99 | 635 |
| ZXC -3 | 4 KiB | 1.42 | 311 | 2,738 | 304 | 3,137 |
| ZXC -3 | 16 KiB | 1.58 | 263 | 2,849 | 257 | 3,112 |
| ZXC -3 | 64 KiB | 1.79 | 217 | 2,607 | 206 | 2,554 |
| ZXC -3 | 512 KiB* | 1.83 | 213 | 2,495 | 193 | 2,397 |

With the JSON:

| Compressor | Block or window | Dictionary | Ratio | Write, small | Read, small | Write, large | Read, large |
|---|---:|---|---:|---:|---:|---:|---:|
| simdlz | 64 KiB | no | 4.59 | 691 | 3,027 | 736 | 4,195 |
| simdlz | 256 KiB | no | 5.07 | 664 | 3,079 | 684 | 3,599 |
| simdlz | 1 MiB* | no | 5.18 | 668 | 2,962 | 664 | 3,483 |
| LZ4, independent | 64 KiB | no | 4.39 | 688 | 2,392 | 725 | 2,995 |
| LZ4, independent | 1 MiB | no | 5.06 | 633 | 2,327 | 691 | 2,854 |
| LZ4, linked | 64 KiB* | no | 5.10 | 646 | 2,499 | 589 | 2,884 |
| zstd -1 | 64 KiB | no | 6.37 | 421 | 1,093 | 402 | 1,123 |
| zstd -3 | 64 KiB | no | 6.62 | 298 | 1,043 | 291 | 1,081 |
| ZXC -3 | 64 KiB | no | 4.51 | 294 | 2,858 | 274 | 2,973 |
| simdlz | 4 KiB | yes | 4.93 | 624 | 2,843 | 637 | 2,814 |
| simdlz | 16 KiB | yes | 5.68 | 665 | 3,032 | 685 | 3,694 |
| simdlz | 64 KiB* | yes | 5.90 | 707 | 2,953 | 710 | 3,513 |
| LZ4, independent | 64 KiB | yes | 5.31 | 532 | 2,242 | 538 | 2,737 |
| LZ4, linked | 64 KiB* | yes | 5.12 | 647 | 2,483 | 585 | 2,827 |
| zstd -1 | 4 KiB | yes | 3.58 | 227 | 601 | 218 | 606 |
| zstd -1 | 16 KiB | yes | 4.88 | 332 | 876 | 331 | 901 |
| zstd -1 | 64 KiB | yes | 6.41 | 405 | 1,050 | 411 | 1,081 |
| zstd -1 | 512 KiB* | yes | 9.61 | 474 | 1,284 | 471 | 1,334 |
| zstd -3 | 64 KiB | yes | 6.65 | 309 | 1,036 | 318 | 1,074 |
| zstd -3 | 2 MiB* | yes | 11.44 | 333 | 1,214 | 345 | 1,332 |

- **LZ4 writes the 13 files faster than `simdlz` here.** In small pieces, it is 6 to 10% faster than `simdlz` at its
  default size, and 6 to 11% faster than `simdlz` with the same block size. In large pieces, it is 2 to 7% faster than
  the default size with independent blocks of 64 and 256 KiB.
- **On the JSON without a dictionary,** LZ4 with independent blocks of 64 KiB writes 3% faster than `simdlz` at its
  default size in small pieces and 9% in large ones, and with blocks of 1 MiB 4% faster in large ones.
- **Reading the 13 files in small pieces,** LZ4 with blocks of 256 KiB is 7% faster than `simdlz` with the same size and as
  fast as `simdlz` at its default size. With linked blocks, it is 2% slower than that.
- **ZXC reads the 13 files faster** than `simdlz` in most rows.

### With checksums

`simdlz` writes checksums by default, and the other libraries can. This is the first table again, in small pieces, with
the checksums of each library on. LZ4 has one for each block and one for the content, zstd one for the content, and ZXC
its own. All rows are from the same runs:

| Compressor | Block or window | Ratio | M3 Pro write | M3 Pro read | i7 write | i7 read |
|---|---:|---:|---:|---:|---:|---:|
| simdlz | 1 MiB* | 1.94 | 942 | 7,925 | 379 | 1,892 |
| LZ4, independent | 64 KiB | 1.85 | 736 | 2,829 | 354 | 1,510 |
| LZ4, linked | 64 KiB* | 1.87 | 825 | 3,201 | 376 | 1,569 |
| zstd -1 | 512 KiB* | 2.46 | 637 | 1,565 | 195 | 621 |
| ZXC -3 | 512 KiB* | 1.83 | 435 | 7,273 | 182 | 2,036 |

On the i7, LZ4 with linked blocks writes as fast as `simdlz` here, and ZXC reads 8% faster. On the M3 Pro, checksums made
`simdlz` less than 1% slower to write and 11% slower to read, and LZ4 with linked blocks 7 and 31% slower.

### Messages of 4 KiB

The same JSON, cut into messages of 4 KiB. Each is a frame of its own, with its size declared, and the same writer and
reader are used for all of them. Blocks and windows have 64 KiB, except that `simdlz` has its default size, 1 MiB without
a dictionary. A message is one block in both cases. For "large", the whole message is there at once, and LZ4, zstd and
ZXC are called through their functions for data in memory. Apple M3 Pro, with the rows of zstd and ZXC from earlier runs;
in new runs, zstd was within 3% of them, and ZXC up to 9% slower:

| Compressor | Dictionary | Ratio | Write, small | Read, small | Write, large | Read, large | Writer, small | Reader, small | Writer, large | Reader, large |
|---|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| simdlz | no | 2.67 | 1,488 | 11,378 | 1,532 | 13,088 | 18 | 5 | 14 | <1 |
| LZ4, independent | no | 2.56 | 1,173 | 5,136 | 1,172 | 5,471 | 80 | 128 | 16 | 128 |
| LZ4, linked | no | 2.56 | 872 | 5,711 | 1,245 | 5,857 | 208 | 256 | 16 | 128 |
| zstd -1 | no | 3.53 | 529 | 1,156 | 532 | 1,171 | 84 | 94 | 72 | 94 |
| zstd -3 | no | 3.60 | 460 | 1,122 | 464 | 1,147 | 100 | 94 | 88 | 94 |
| ZXC -3 | no | 2.27 | 406 | 7,353 | 681 | 8,938 | 554 | 261 | 486 | 131 |
| simdlz | yes | 4.81 | 1,533 | 11,483 | 1,573 | 13,659 | 26 | 5 | 22 | <1 |
| LZ4, independent | yes | 4.40 | 1,180 | 2,907 | 1,199 | 3,034 | 80 | 128 | 16 | 128 |
| LZ4, linked | yes | 4.40 | 1,207 | 1,986 | 1,222 | 3,290 | 208 | 256 | 16 | 128 |
| zstd -1 | yes | 6.58 | 958 | 1,707 | 965 | 1,764 | 84 | 94 | 72 | 94 |
| zstd -3 | yes | 7.02 | 757 | 1,727 | 758 | 1,792 | 100 | 94 | 88 | 94 |
| ZXC -3 | yes | 4.21 | – | – | 259 | 2,458 | – | – | 1,221 | 324 |

ZXC needs less memory if its block size is set to 4 KiB: 313 KiB to write and 21 KiB to read in small pieces.

**Frames of 1 KiB, read with a reader that is kept,** 2,048 different ones from each of the 13 files: LZ4 with linked blocks
is 1.35 times as fast as `simdlz` on the i7. On the M3 Pro, `simdlz` is 12% faster, but LZ4 is faster on 3 files. If only
128 frames repeat, LZ4 is faster on both, 1.6 and 1.2 times. Checksums are on in `simdlz` and off in LZ4.

Content that is whole in memory is better read with the block functions, which have no checksums.

Intel i7-3667U, with all rows from the same runs:

| Compressor | Dictionary | Ratio | Write, small | Read, small | Write, large | Read, large |
|---|---|---:|---:|---:|---:|---:|
| simdlz | no | 2.67 | 507 | 2,560 | 541 | 3,173 |
| LZ4, independent | no | 2.56 | 497 | 2,253 | 524 | 2,638 |
| LZ4, linked | no | 2.56 | 398 | 2,397 | 526 | 2,644 |
| zstd -1 | no | 3.53 | 174 | 478 | 195 | 501 |
| zstd -3 | no | 3.60 | 156 | 472 | 163 | 496 |
| ZXC -3 | no | 2.27 | 168 | 2,219 | 268 | 2,798 |
| simdlz | yes | 4.81 | 569 | 2,633 | 593 | 3,342 |
| LZ4, independent | yes | 4.40 | 483 | 1,745 | 502 | 2,002 |
| LZ4, linked | yes | 4.40 | 485 | 803 | 506 | 2,001 |
| zstd -1 | yes | 6.58 | 318 | 852 | 326 | 886 |
| zstd -3 | yes | 7.02 | 286 | 900 | 292 | 942 |
| ZXC -3 | yes | 4.21 | – | – | 90 | 781 |

### Several threads

The 13 MiB of the first table, 6 times in a row: 78 MiB. "ns/byte" is the processor time of all threads together for each
byte of content, first with one thread and then with the most. Memory is in KiB, with 4 and with 8 threads, without the
stacks of the threads. On the M3 Pro, the rows of zstd and ZXC are from earlier runs.
With 6 and 8 threads, some figures of `simdlz` differed by 10 to 18% between its two runs.

Compression on the Apple M3 Pro, which has 6 fast and 6 slow cores:

| Compressor | 1 thread | 2 threads | 4 threads | 6 threads | 8 threads | ns/byte, 1 | ns/byte, 8 | Memory, 4 | Memory, 8 |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| simdlz `ThreadedWriter`, 256 KiB* | 985 | 1,910 | 3,590 | 4,828 | 5,418 | 1.02 | 1.25 | 4,261 | 8,522 |
| simdlz `ThreadedWriter`, 64 KiB | 982 | 1,944 | 3,738 | 5,047 | 5,832 | 1.02 | 1.21 | 1,189 | 2,378 |
| simdlz `ThreadedWriter`, 16 KiB | 1,022 | 2,020 | 3,866 | 5,161 | 5,908 | 0.98 | 1.21 | 1,117 | 2,234 |
| simdlz `compress_into`, 256 KiB* | 1,005 | 1,946 | 3,815 | 5,232 | 6,072 | 0.99 | 1.24 | 2,210 | 4,420 |
| simdlz `compress_into`, 64 KiB | 1,032 | 1,984 | 3,863 | 5,388 | 6,224 | 0.97 | 1.23 | 674 | 1,348 |
| zstd -1, window 64 KiB | 727 | 1,304 | 2,405 | 3,428 | 4,036 | 1.38 | 1.61 | 13,637 | 24,193 |
| zstd -1, window 512 KiB* | 663 | 1,367 | 2,551 | 3,531 | 3,999 | 1.51 | 1.65 | 26,905 | 47,657 |
| zstd -3, window 2 MiB* | 350 | 762 | 1,296 | 1,690 | 1,772 | 2.85 | 3.22 | 103,569 | 182,553 |
| ZXC -3, 64 KiB, between files | 425 | 830 | 1,605 | 2,292 | 2,688 | 2.60 | 3.20 | 4,016 | 8,032 |
| ZXC -3, 512 KiB*, between files | 434 | 845 | 1,627 | 2,283 | 2,704 | 2.44 | 3.09 | 23,875 | 47,749 |

Decompression on the Apple M3 Pro:

| Compressor | 1 thread | 2 threads | 4 threads | 6 threads | 8 threads | ns/byte, 1 | ns/byte, 8 | Memory, 4 | Memory, 8 |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| simdlz, 256 KiB*, from memory | 11,964 | 21,752 | 38,143 | 45,770 | 49,090 | 0.08 | 0.15 | 17 | 17 |
| simdlz, 64 KiB, from memory | 12,050 | 22,208 | 38,224 | 45,621 | 48,722 | 0.08 | 0.15 | 68 | 68 |
| simdlz, 16 KiB, from memory | 12,880 | 23,750 | 40,709 | 45,864 | 48,181 | 0.08 | 0.15 | 68 | 68 |
| simdlz, 256 KiB*, from a file | 8,532 | 15,876 | 27,858 | 34,646 | 37,360 | 0.12 | 0.20 | 273 | 529 |
| simdlz, 64 KiB, from a file | 8,552 | 15,717 | 27,670 | 33,384 | 36,214 | 0.12 | 0.20 | 309 | 536 |
| ZXC -3, 64 KiB, from memory | 11,170 | 19,213 | 34,581 | 45,823 | 49,865 | 0.09 | 0.15 | 599 | 1,120 |
| ZXC -3, 512 KiB*, from memory | 11,987 | 21,228 | 38,124 | 48,820 | 56,017 | 0.08 | 0.13 | 4,115 | 8,220 |
| ZXC -3, 64 KiB, between files | 6,668 | 9,125 | 9,139 | 8,730 | 8,383 | 0.27 | 0.30 | 3,826 | 7,651 |

- **More threads cost more processor time.** With `simdlz`, 8 threads take about a quarter more than one to compress, and 60
  to 90% more to decompress.
- **A thread works on one block at a time.** Content of up to one block, 256 KiB by default, gains nothing from threads.
- **ZXC decompresses faster with 8 threads.** More than 6 threads gained `simdlz` at most 8%.
- **How threads are counted.** For `simdlz`, the number includes the calling thread. For zstd and ZXC, the caller comes on
  top, except with one thread. The rows "between files" call ZXC's functions that read one file and write another, with
  one more thread that writes. The files were on a RAM disk. So these rows include work that the others don't have.
- **Not in the tables:** the LZ4 library has no threads, and the zstd library decompresses on one thread.
- The output memory for decompression was used before. New memory is slower, because the system has to clear it first.

Intel i7-3667U, which has 2 cores with 2 threads each. All rows are from the same runs. Single figures differed
by up to 42% between them. Two earlier runs without all rows are left out; `simdlz` and zstd were up to about 30% faster in
them. ZXC decompresses faster from memory with 1 and 2 threads.

Compression:

| Compressor | 1 thread | 2 threads | 4 threads | ns/byte, 1 | ns/byte, 4 |
|---|---:|---:|---:|---:|---:|
| simdlz `ThreadedWriter`, 256 KiB* | 364 | 590 | 738 | 2.72 | 3.69 |
| simdlz `ThreadedWriter`, 64 KiB | 462 | 722 | 824 | 2.16 | 3.36 |
| simdlz `ThreadedWriter`, 16 KiB | 443 | 793 | 878 | 2.26 | 3.27 |
| simdlz `compress_into`, 256 KiB* | 428 | 712 | 796 | 2.34 | 3.56 |
| simdlz `compress_into`, 64 KiB | 467 | 614 | 894 | 2.14 | 3.27 |
| zstd -1, window 64 KiB | 254 | 378 | 389 | 3.93 | 6.17 |
| zstd -1, window 512 KiB* | 213 | 428 | 469 | 4.69 | 6.26 |
| zstd -3, window 2 MiB* | 86 | 162 | 131 | 11.61 | 21.06 |
| ZXC -3, 64 KiB, between files | 188 | 303 | 300 | 6.23 | 8.08 |
| ZXC -3, 512 KiB*, between files | 195 | 330 | 358 | 5.69 | 8.38 |

Decompression:

| Compressor | 1 thread | 2 threads | 4 threads | ns/byte, 1 | ns/byte, 4 |
|---|---:|---:|---:|---:|---:|
| simdlz, 256 KiB*, from memory | 2,696 | 3,502 | 4,856 | 0.37 | 0.62 |
| simdlz, 64 KiB, from memory | 2,915 | 3,544 | 4,836 | 0.34 | 0.62 |
| simdlz, 16 KiB, from memory | 3,023 | 3,651 | 5,105 | 0.33 | 0.61 |
| simdlz, 256 KiB*, from a file | 2,412 | 3,630 | 4,262 | 0.41 | 0.75 |
| simdlz, 64 KiB, from a file | 2,465 | 2,957 | 4,246 | 0.41 | 0.74 |
| ZXC -3, 64 KiB, from memory | 3,188 | 4,293 | 4,626 | 0.31 | 0.66 |
| ZXC -3, 512 KiB*, from memory | 3,280 | 4,185 | 4,113 | 0.30 | 0.70 |
| ZXC -3, 64 KiB, between files | 1,271 | 1,459 | 1,198 | 1.26 | 1.41 |
| ZXC -3, 512 KiB*, between files | 1,287 | 1,370 | 1,307 | 1.35 | 1.35 |

### Random reads

Reads of 4 KiB at random positions in the 13 MiB of the first table, on one thread, with an index. The compressed data is
in memory. zstd uses the seekable format from its `contrib` directory, with one frame for each block. LZ4 has no index
and no function for this. Memory is in KiB. Apple M3 Pro:

| Block | Compressor | Ratio | Reads per second | Memory |
|---:|---|---:|---:|---:|
| 4 KiB | simdlz | 1.57 | 934,000 | 11 |
| 4 KiB | ZXC -3 | 1.41 | 1,038,000 | 11 |
| 4 KiB | zstd -1 | 1.96 | 111,000 | 444 |
| 16 KiB | simdlz | 1.72 | 577,000 | 23 |
| 16 KiB | ZXC -3 | 1.58 | 553,000 | 35 |
| 16 KiB | zstd -1 | 2.21 | 63,000 | 434 |
| 64 KiB | simdlz | 1.88 | 189,000 | 71 |
| 64 KiB | ZXC -3 | 1.79 | 182,000 | 131 |
| 64 KiB | zstd -1 | 2.34 | 24,000 | 611 |
| 256 KiB | simdlz | 1.93 | 80,000 | 130 |
| 256 KiB | ZXC -3 | 1.83 | 55,000 | 515 |
| 256 KiB | zstd -1 | 2.46 | 9,000 | 991 |
| 1 MiB | simdlz | 1.94 | 24,000 | 129 |
| 1 MiB | ZXC -3 | 1.87 | 13,000 | 2,051 |
| 1 MiB | zstd -1 | 2.46 | 3,000 | 1,246 |

Intel i7-3667U:

| Block | Compressor | Reads per second |
|---:|---|---:|
| 4 KiB | simdlz | 286,000 |
| 4 KiB | ZXC -3 | 344,000 |
| 4 KiB | zstd -1 | 47,000 |
| 16 KiB | simdlz | 159,000 |
| 16 KiB | ZXC -3 | 189,000 |
| 16 KiB | zstd -1 | 27,000 |
| 64 KiB | simdlz | 49,000 |
| 64 KiB | ZXC -3 | 55,000 |
| 64 KiB | zstd -1 | 10,000 |
| 256 KiB | simdlz | 20,000 |
| 256 KiB | ZXC -3 | 14,000 |
| 256 KiB | zstd -1 | 4,000 |
| 1 MiB | simdlz | 6,000 |
| 1 MiB | ZXC -3 | 3,000 |
| 1 MiB | zstd -1 | 1,000 |

The rows of ZXC and zstd up to 64 KiB are from earlier runs.

- **ZXC is faster on the Intel CPU** up to 64 KiB, and on the Apple CPU with blocks of 4 KiB. With 256 KiB and 1 MiB,
  `simdlz` is faster on both.
- **Large blocks make small reads slow.** With 1 MiB, the default for a stream, `simdlz` does 39 times fewer reads per
  second on the M3 Pro than with 4 KiB.

### How the streams were measured

- **Machines:** an Apple M3 Pro with macOS (NEON), and an Intel i7-3667U, a laptop from 2012 with Linux (SSE4.2). LZ4,
  zstd and ZXC ran with the code that their own builds choose for that CPU; for ZXC on the i7 that is SSE2.
- **Load:** other programs used up to 1.8 of the 4 hardware threads of the i7, as a mean over a table. The M3 Pro
  was in normal desktop use.
- **Versions:** LZ4 1.10.0, zstd 1.6.0 and ZXC 1.1.0, and `simdlz` at commit `d291c65`. For threads and random
  reads, it was an earlier version with the same code for blocks. Built with Rust 1.100.1, fat LTO and one codegen unit.
- **Functions of `simdlz`:** the tables for streams and messages use `Encoder` and `Decoder`. `Writer` and `Reader` were
  within 2% of them for the 13 files in small pieces on the M3 Pro. For messages in small pieces, they were 4 and 16%
  slower on the M3 Pro, and 9 and 20% on the i7.
- **Levels:** LZ4 at 1, its fast standard level, zstd at 1 and 3, and ZXC at 3, its default.
- **Content:** 1 MiB from the middle of each of the 13 files that are listed under
  [Running the benchmark](#running-the-benchmark). The dictionaries were trained on the first half of `gh.jsonl`, and the
  second half was compressed.
- **Rounds:** all rows take turns in each round, and the result of a run is the median. There were 7 rounds, and 25 for
  messages and random reads; for threads on the i7 there were 5 or 9. For streams, checksums and messages, each figure is
  the median of three runs. For threads and random reads, it is the mean of two runs, or on the i7 the median of three
  for threads. The rows from earlier runs are from one run, or from two for streams on the i7.
- **Memory** is the most heap memory that was requested at any time, measured in all libraries.
- Every output was compared with the content.
