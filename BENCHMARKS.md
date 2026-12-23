# Benchmarks

`simdlz` compared with the C libraries of LZ4 1.10 (level 1), zstd 1.6 (level 1) and ZXC 1.1 (level 3).

**Correction:** earlier versions of this page called LZ4's dictionary compression in a slower way than necessary, so
they showed `simdlz` ahead where LZ4 was faster. All figures here use LZ4's fastest calls, and a faster way to
decompress zstd with a dictionary. The format, the compressor and the decompressor have also changed since: see the
[changelog](CHANGELOG.md).

## Setup

| Machine | Instruction set used by `simdlz` |
|---|---|
| Apple M3 Pro | NEON |
| Intel i7-3667U (Ivy Bridge, 2012 laptop) | SSE4.2 |

The speed of the AVX2 code has not been measured.

- **Units:** speeds are in MB/s of uncompressed data, on one thread. Size is the compressed size as a share of the
  original.
- **Data:** two groups, averaged separately with geometric means. The first six are English text, XML, a chemical
  database, database pages and source code from the
  [Silesia corpus](https://sun.aei.polsl.pl/~sdeor/index.php?page=silesia), and JSON logs from
  [GH Archive](https://www.gharchive.org/). The other [seven files](#seven-more-files) are the rest of the Silesia
  corpus.
- **Dictionaries:** up to 64 KiB, trained on data that is not part of the test, and not included in the sizes. LZ4 has
  no trainer, so it uses a dictionary made by zstd's.
- **Decompression with a dictionary:** `simdlz`, LZ4 and zstd decode in place, directly behind the dictionary, which
  is the fastest way to use them. ZXC has no such call: it copies each block out of a buffer of its own.
- **Decompression without a dictionary:** every codec writes to a buffer with spare room behind the block. `simdlz` does
  it with `decompress_block_append`.
- **Order:** blocks are compressed and decompressed in the order of the file. In a random order, decompression is
  slower: see [below](#random-order-and-buffers-of-the-exact-size).
- **Compression with a dictionary:** LZ4 is fastest when each block is first copied directly behind the dictionary, so
  the benchmark does that. The time includes the copy.
- **Noise:** each figure is the mean of two runs, and both machines were shared with other work. If an average differed
  by more than 10% between the runs, we measured again and took the two runs that agreed best. That happened on the i7
  for 4 and 16 KiB blocks, for 1 KiB in random order and for 4 KiB in buffers of the exact
  size. In the runs used, the averages differed by up to 9% on the M3 Pro and up to 6% on the i7, and single
  files by up to 15% and 27%. In the runs in random order and with exact buffers, the averages
  differed by up to 10%.
  Compare codecs within a row or table, not speeds across block sizes: each block size was measured separately.

To run the benchmark yourself, see [DESIGN.md](DESIGN.md#4-benchmarks).

## Averages, 4 KiB blocks

Six data sets. Without a dictionary:

| Compressor | Size | M3 Pro compress | M3 Pro decompress | i7-3667U compress | i7-3667U decompress |
|---|---:|---:|---:|---:|---:|
| simdlz | 51.5% | 1,162 | 12,723 | 493 | 2,900 |
| LZ4 level 1 | 53.2% | 904 | 4,952 | 451 | 2,694 |
| zstd level 1 | 38.6% | 436 | 1,048 | 172 | 462 |
| ZXC level 3 | 58.9% | 778 | 11,262 | 323 | 3,654 |

With a 64 KiB dictionary:

| Compressor | Size | M3 Pro compress | M3 Pro decompress | i7-3667U compress | i7-3667U decompress |
|---|---:|---:|---:|---:|---:|
| simdlz | 37.2% | 1,034 | 13,138 | 431 | 3,148 |
| LZ4 level 1 | 39.5% | 876 | 5,320 | 392 | 2,970 |
| zstd level 1 | 29.1% | 482 | 1,615 | 188 | 720 |
| ZXC level 3 | 39.0% | 212 | 8,238 | 86 | 2,610 |

## Other block sizes

Six data sets. Each cell is `simdlz` / LZ4.

ZXC decompresses slower than `simdlz` in every average with a dictionary. Without one it is ahead on the i7 from 4 KiB
blocks on, by 17 to 40%, and on the M3 Pro in the averages of the seven files at 16 and 64 KiB, by 3 to 9%.

| Block | Dictionary | Size | M3 Pro compress | M3 Pro decompress | i7-3667U compress | i7-3667U decompress |
|---|---|---:|---:|---:|---:|---:|
| 1 KiB | none | 62.6% / 62.9% | 1,278 / 908 | 12,050 / 4,910 | 526 / 431 | 3,390 / 2,645 |
| 16 KiB | none | 44.0% / 44.5% | 1,094 / 868 | 13,402 / 4,812 | 524 / 498 | 3,258 / 2,764 |
| 64 KiB | none | 37.2% / 38.3% | 1,090 / 898 | 13,618 / 4,910 | 526 / 508 | 3,208 / 2,746 |
| 1 KiB | 64 KiB | 39.9% / 43.1% | 892 / 754 | 10,716 / 4,704 | 367 / 317 | 3,148 / 2,664 |
| 16 KiB | 64 KiB | 34.2% / 37.1% | 1,016 / 895 | 13,464 / 5,479 | 475 / 452 | 3,376 / 3,247 |
| 64 KiB | 64 KiB | 33.3% / 36.1% | 1,054 / 900 | 13,996 / 5,590 | 488 / 466 | 3,524 / 3,320 |

## Where LZ4 is ahead

**Averages:** in none. At every block size, with and without a dictionary, `simdlz` compresses and decompresses faster
than LZ4, and its output is 0.5 to 7.9% smaller.
Differences of up to 3% count as level, though, and these averages are that close:

| What | Files | Block | Dictionary | Machine | `simdlz` ahead by |
|---|---|---|---|---|---:|
| Size | six | 1 KiB | none | both | 0.5% |
| Size | six | 16 KiB | none | both | 1.3% |
| Size | seven | 1 KiB | none | both | 0.6% |
| Size | seven | 4 KiB | none | both | 2.7% |
| Size | seven | 16 KiB | none | both | 0.5% |
| Size | seven | 64 KiB | none | both | 1.5% |
| Size | seven | 1 KiB | 64 KiB | both | 2.0% |
| Size | seven | 4 KiB | 64 KiB | both | 1.6% |
| Size | seven | 64 KiB | 64 KiB | both | 3.0% |
| Size | seven without `x-ray` | 1 KiB | none | both | 0.7% |
| Size | seven without `x-ray` | 16 KiB | none | both | 0.8% |
| Size | seven without `x-ray` | 64 KiB | none | both | 2.4% |
| Size | seven without `x-ray` | 1 KiB | 64 KiB | both | 2.4% |
| Size | seven without `x-ray` | 4 KiB | 64 KiB | both | 2.0% |
| Compression | seven without `x-ray` | 1 KiB | 64 KiB | Intel i7-3667U | 1.5% |
| Compression | seven without `x-ray` | 16 KiB | 64 KiB | Intel i7-3667U | 2.2% |
| Compression | seven without `x-ray` | 64 KiB | 64 KiB | Intel i7-3667U | 2.6% |
| Decompression | seven without `x-ray` | 4 KiB | 64 KiB | Intel i7-3667U | 1.1% |
| Decompression | seven without `x-ray` | 16 KiB | 64 KiB | Intel i7-3667U | 2.9% |

### Single files

Every file where LZ4 is ahead by more than 3%.

Compression:

| Machine | Dictionary | Block | LZ4 ahead by |
|---|---|---|---|
| Apple M3 Pro | none | 1 KiB | no file |
| Apple M3 Pro | none | 4 KiB | no file |
| Apple M3 Pro | none | 16 KiB | no file |
| Apple M3 Pro | none | 64 KiB | no file |
| Apple M3 Pro | 64 KiB | 1 KiB | sao 5% |
| Apple M3 Pro | 64 KiB | 4 KiB | no file |
| Apple M3 Pro | 64 KiB | 16 KiB | no file |
| Apple M3 Pro | 64 KiB | 64 KiB | no file |
| Intel i7-3667U | none | 1 KiB | nci 6% |
| Intel i7-3667U | none | 4 KiB | no file |
| Intel i7-3667U | none | 16 KiB | nci 3.3% |
| Intel i7-3667U | none | 64 KiB | reymont 12% |
| Intel i7-3667U | 64 KiB | 1 KiB | ooffice 4%, sao 10% |
| Intel i7-3667U | 64 KiB | 4 KiB | no file |
| Intel i7-3667U | 64 KiB | 16 KiB | dickens 4%, mozilla 3.4% |
| Intel i7-3667U | 64 KiB | 64 KiB | dickens 4% |

Decompression:

| Machine | Dictionary | Block | LZ4 ahead by |
|---|---|---|---|
| Apple M3 Pro | none | 1 KiB | no file |
| Apple M3 Pro | none | 4 KiB | no file |
| Apple M3 Pro | none | 16 KiB | no file |
| Apple M3 Pro | none | 64 KiB | no file |
| Apple M3 Pro | 64 KiB | 1 KiB | no file |
| Apple M3 Pro | 64 KiB | 4 KiB | no file |
| Apple M3 Pro | 64 KiB | 16 KiB | no file |
| Apple M3 Pro | 64 KiB | 64 KiB | no file |
| Intel i7-3667U | none | 1 KiB | no file |
| Intel i7-3667U | none | 4 KiB | reymont 4% |
| Intel i7-3667U | none | 16 KiB | no file |
| Intel i7-3667U | none | 64 KiB | no file |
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
| 64 KiB | 16 KiB | no file |
| 64 KiB | 64 KiB | no file |

Smaller differences are not in the table. LZ4's output is the smaller one, by any amount, for 36 of the 104 combinations
of a file, a block size and a dictionary or none.

## Random order and buffers of the exact size

The other tables are the best case for decompression: blocks in the order of the file, and spare room behind the output.
This one has both alternatives, for decompression in MB/s. Each cell is `simdlz` / LZ4.

- **Random:** the blocks are decompressed in a random order. Both libraries are slower than in the order of the file,
  and `simdlz` loses more. On the six data sets with 1 KiB blocks and no dictionary, it falls from
  12,050 to 6,516 MB/s on the M3 Pro and from 3,390 to 1,883 MB/s on the i7. LZ4 falls from 4,910 to 3,948 and from
  2,645 to 1,570 MB/s.
- **Exact:** in the order of the file, into a slice of exactly the block's length (`decompress_block_into`). This was
  measured without a dictionary only.

Each mode was a run of its own, so differences of a few percent between columns mean nothing.

| Files | Block | Dictionary | M3 Pro in order | M3 Pro random | M3 Pro exact | i7 in order | i7 random | i7 exact |
|---|---|---|---:|---:|---:|---:|---:|---:|
| six | 1 KiB | none | 12,050 / 4,910 | 6,516 / 3,948 | 11,205 / 4,908 | 3,390 / 2,645 | 1,883 / 1,570 | 3,223 / 2,602 |
| six | 4 KiB | none | 12,723 / 4,952 | 9,207 / 4,558 | 11,641 / 5,048 | 2,900 / 2,694 | 2,689 / 2,556 | 2,632 / 2,604 |
| six | 16 KiB | none | 13,402 / 4,812 | not measured | 13,268 / 5,024 | 3,258 / 2,764 | not measured | 3,063 / 2,670 |
| six | 64 KiB | none | 13,618 / 4,910 | not measured | 13,536 / 4,937 | 3,208 / 2,746 | not measured | 3,058 / 2,676 |
| six | 1 KiB | 64 KiB | 10,716 / 4,704 | 6,615 / 3,927 | not measured | 3,148 / 2,664 | 1,898 / 1,699 | not measured |
| six | 4 KiB | 64 KiB | 13,138 / 5,320 | 9,726 / 4,913 | not measured | 3,148 / 2,970 | 2,966 / 2,809 | not measured |
| seven | 1 KiB | none | 15,184 / 5,150 | 6,940 / 4,018 | 14,586 / 5,240 | 3,530 / 2,616 | 2,102 / 1,659 | 3,588 / 2,648 |
| seven | 4 KiB | none | 15,097 / 5,070 | 9,371 / 4,457 | 14,324 / 5,135 | 3,322 / 2,579 | 3,056 / 2,438 | 3,049 / 2,498 |
| seven | 16 KiB | none | 13,450 / 4,484 | not measured | 13,632 / 4,586 | 3,344 / 2,471 | not measured | 3,152 / 2,376 |
| seven | 64 KiB | none | 13,176 / 4,089 | not measured | 13,435 / 4,156 | 3,080 / 2,291 | not measured | 2,940 / 2,205 |
| seven | 1 KiB | 64 KiB | 12,070 / 5,232 | 6,191 / 3,998 | not measured | 3,275 / 2,760 | 1,884 / 1,738 | not measured |
| seven | 4 KiB | 64 KiB | 14,115 / 5,859 | 8,992 / 5,082 | not measured | 3,317 / 3,054 | 3,068 / 2,852 | not measured |

`simdlz` is ahead of LZ4 in all of these averages, but its 1.1% on the i7 for the six data sets, with 4 KiB blocks
and exact buffers, count as level. Single files where LZ4 is ahead by more than 3%:

| Machine | Mode | Dictionary | Block | LZ4 ahead by |
|---|---|---|---|---|
| Apple M3 Pro | random | none | 1 KiB | no file |
| Apple M3 Pro | random | none | 4 KiB | no file |
| Apple M3 Pro | random | 64 KiB | 1 KiB | no file |
| Apple M3 Pro | random | 64 KiB | 4 KiB | no file |
| Apple M3 Pro | exact | none | 1 KiB | no file |
| Apple M3 Pro | exact | none | 4 KiB | no file |
| Apple M3 Pro | exact | none | 16 KiB | no file |
| Apple M3 Pro | exact | none | 64 KiB | no file |
| Intel i7-3667U | random | none | 1 KiB | reymont 8% |
| Intel i7-3667U | random | none | 4 KiB | dickens 3.0%, reymont 4% |
| Intel i7-3667U | random | 64 KiB | 1 KiB | reymont 5%, sao 12% |
| Intel i7-3667U | random | 64 KiB | 4 KiB | dickens 17%, reymont 11%, webster 5% |
| Intel i7-3667U | exact | none | 1 KiB | no file |
| Intel i7-3667U | exact | none | 4 KiB | dickens 8%, nci 3.2%, samba 7%, mozilla 6%, reymont 9% |
| Intel i7-3667U | exact | none | 16 KiB | no file |
| Intel i7-3667U | exact | none | 64 KiB | reymont 3.2% |

## Each data set, 4 KiB blocks

### Apple M3 Pro

Without a dictionary:

| Data | simdlz size | LZ4 size | simdlz compress | LZ4 compress | simdlz decompress | LZ4 decompress |
|---|---:|---:|---:|---:|---:|---:|
| English text (dickens) | 75.2% | 75.6% | 842 | 538 | 10,322 | 3,836 |
| XML (xml) | 48.3% | 51.2% | 840 | 689 | 10,990 | 4,098 |
| Chemical database (nci) | 24.3% | 27.1% | 1,501 | 1,278 | 13,470 | 6,092 |
| Database pages (osdb) | 87.1% | 84.8% | 1,250 | 954 | 14,396 | 4,600 |
| Source code (samba) | 65.5% | 66.2% | 1,330 | 1,058 | 14,010 | 6,102 |
| JSON logs (GH Archive) | 37.0% | 38.5% | 1,398 | 1,145 | 13,777 | 5,484 |

With a 64 KiB dictionary:

| Data | simdlz size | LZ4 size | simdlz compress | LZ4 compress | simdlz decompress | LZ4 decompress |
|---|---:|---:|---:|---:|---:|---:|
| English text (dickens) | 60.1% | 64.0% | 620 | 531 | 9,350 | 4,148 |
| XML (xml) | 49.4% | 49.7% | 807 | 687 | 11,598 | 4,395 |
| Chemical database (nci) | 16.8% | 19.1% | 1,440 | 1,213 | 16,087 | 6,118 |
| Database pages (osdb) | 42.2% | 45.9% | 956 | 768 | 13,348 | 5,015 |
| Source code (samba) | 60.8% | 61.8% | 1,134 | 996 | 14,105 | 6,526 |
| JSON logs (GH Archive) | 20.6% | 22.1% | 1,570 | 1,330 | 15,670 | 6,214 |

### Intel i7-3667U

Without a dictionary:

| Data | simdlz size | LZ4 size | simdlz compress | LZ4 compress | simdlz decompress | LZ4 decompress |
|---|---:|---:|---:|---:|---:|---:|
| English text (dickens) | 75.2% | 75.6% | 350 | 290 | 2,119 | 2,162 |
| XML (xml) | 48.3% | 51.2% | 403 | 382 | 2,450 | 2,336 |
| Chemical database (nci) | 24.3% | 27.1% | 674 | 670 | 3,336 | 3,196 |
| Database pages (osdb) | 87.1% | 84.8% | 448 | 376 | 3,142 | 2,556 |
| Source code (samba) | 65.5% | 66.2% | 594 | 549 | 3,394 | 3,254 |
| JSON logs (GH Archive) | 37.0% | 38.5% | 569 | 550 | 3,226 | 2,850 |

With a 64 KiB dictionary:

| Data | simdlz size | LZ4 size | simdlz compress | LZ4 compress | simdlz decompress | LZ4 decompress |
|---|---:|---:|---:|---:|---:|---:|
| English text (dickens) | 60.1% | 64.0% | 266 | 238 | 2,109 | 2,520 |
| XML (xml) | 49.4% | 49.7% | 356 | 328 | 2,842 | 2,564 |
| Chemical database (nci) | 16.8% | 19.1% | 572 | 564 | 3,592 | 3,328 |
| Database pages (osdb) | 42.2% | 45.9% | 396 | 334 | 3,019 | 2,810 |
| Source code (samba) | 60.8% | 61.8% | 476 | 437 | 3,623 | 3,516 |
| JSON logs (GH Archive) | 20.6% | 22.1% | 628 | 566 | 4,152 | 3,233 |

## Seven more files

These are the first 8 MiB of each file, or all of it if it is shorter. The compressor's first settings were chosen on the
six data sets above alone. Later changes were measured on all thirteen files, so neither group is an independent test.

One file needs a note. `x-ray` hardly compresses, and `simdlz` compresses it 1.4 to 4.3 times as fast as LZ4. That
pulls the compression means of the seven files up, so means without it are given too.

Averages, 4 KiB blocks, without a dictionary:

| Compressor | Size | M3 Pro compress | M3 Pro decompress | i7-3667U compress | i7-3667U decompress |
|---|---:|---:|---:|---:|---:|
| simdlz | 68.2% | 1,458 | 15,097 | 588 | 3,322 |
| LZ4 level 1 | 70.0% | 903 | 5,070 | 446 | 2,579 |
| zstd level 1 | 53.4% | 368 | 880 | 156 | 395 |
| ZXC level 3 | 74.7% | 854 | 13,528 | 356 | 3,887 |

With a 64 KiB dictionary:

| Compressor | Size | M3 Pro compress | M3 Pro decompress | i7-3667U compress | i7-3667U decompress |
|---|---:|---:|---:|---:|---:|
| simdlz | 63.7% | 1,126 | 14,115 | 438 | 3,317 |
| LZ4 level 1 | 64.7% | 908 | 5,859 | 370 | 3,054 |
| zstd level 1 | 51.7% | 340 | 1,096 | 136 | 500 |
| ZXC level 3 | 61.5% | 152 | 7,961 | 67 | 2,339 |

All block sizes without `x-ray`, so over six of the seven files. Each cell is `simdlz` / LZ4.

| Block | Dictionary | Size | M3 Pro compress | M3 Pro decompress | i7-3667U compress | i7-3667U decompress |
|---|---|---:|---:|---:|---:|---:|
| 1 KiB | none | 71.8% / 72.3% | 1,281 / 764 | 12,531 / 4,298 | 542 / 385 | 3,048 / 2,267 |
| 4 KiB | none | 64.0% / 66.0% | 1,098 / 725 | 12,312 / 4,056 | 470 / 378 | 2,704 / 2,155 |
| 16 KiB | none | 60.9% / 61.4% | 937 / 661 | 10,606 / 3,843 | 442 / 384 | 2,686 / 2,162 |
| 64 KiB | none | 57.4% / 58.8% | 867 / 644 | 10,787 / 3,699 | 409 / 376 | 2,551 / 2,105 |
| 1 KiB | 64 KiB | 61.2% / 62.7% | 742 / 685 | 9,435 / 4,457 | 288 / 284 | 2,762 / 2,449 |
| 4 KiB | 64 KiB | 59.1% / 60.3% | 874 / 759 | 11,349 / 4,814 | 359 / 327 | 2,687 / 2,659 |
| 16 KiB | 64 KiB | 56.5% / 58.8% | 820 / 756 | 11,244 / 4,934 | 361 / 354 | 2,865 / 2,784 |
| 64 KiB | 64 KiB | 56.2% / 58.2% | 853 / 762 | 11,809 / 4,941 | 371 / 362 | 3,013 / 2,814 |

Other block sizes with all seven files. Each cell is `simdlz` / LZ4.

| Block | Dictionary | Size | M3 Pro compress | M3 Pro decompress | i7-3667U compress | i7-3667U decompress |
|---|---|---:|---:|---:|---:|---:|
| 1 KiB | none | 75.3% / 75.8% | 1,518 / 881 | 15,184 / 5,150 | 616 / 425 | 3,530 / 2,616 |
| 16 KiB | none | 65.4% / 65.7% | 1,282 / 778 | 13,450 / 4,484 | 562 / 430 | 3,344 / 2,471 |
| 64 KiB | none | 62.1% / 63.0% | 1,100 / 711 | 13,176 / 4,089 | 494 / 396 | 3,080 / 2,291 |
| 1 KiB | 64 KiB | 65.6% / 66.9% | 882 / 776 | 12,070 / 5,232 | 327 / 307 | 3,275 / 2,760 |
| 16 KiB | 64 KiB | 61.3% / 63.4% | 1,094 / 923 | 14,240 / 6,038 | 472 / 410 | 3,593 / 3,194 |
| 64 KiB | 64 KiB | 61.0% / 62.8% | 1,246 / 918 | 14,931 / 5,941 | 507 / 419 | 3,630 / 3,221 |

### Apple M3 Pro, seven files

Without a dictionary:

| Data | simdlz size | LZ4 size | simdlz compress | LZ4 compress | simdlz decompress | LZ4 decompress |
|---|---:|---:|---:|---:|---:|---:|
| Tarred executables (mozilla) | 51.5% | 54.2% | 1,010 | 863 | 8,860 | 4,332 |
| Medical image (mr) | 62.2% | 62.2% | 1,258 | 898 | 12,666 | 4,340 |
| Windows DLL (ooffice) | 66.8% | 68.1% | 1,062 | 782 | 9,993 | 4,182 |
| Polish PDF (reymont) | 55.3% | 62.5% | 650 | 472 | 8,596 | 3,341 |
| Star catalogue (sao) | 99.1% | 94.7% | 2,472 | 804 | 32,424 | 4,081 |
| Dictionary text (webster) | 58.5% | 60.8% | 806 | 631 | 11,150 | 4,155 |
| X-ray image (x-ray) | 100.0% | 99.8% | 8,020 | 3,388 | 51,352 | 19,325 |

With a 64 KiB dictionary:

| Data | simdlz size | LZ4 size | simdlz compress | LZ4 compress | simdlz decompress | LZ4 decompress |
|---|---:|---:|---:|---:|---:|---:|
| Tarred executables (mozilla) | 54.5% | 54.0% | 980 | 914 | 9,738 | 4,719 |
| Medical image (mr) | 59.0% | 56.4% | 1,102 | 853 | 12,380 | 4,957 |
| Windows DLL (ooffice) | 68.5% | 67.8% | 990 | 880 | 11,500 | 4,675 |
| Polish PDF (reymont) | 43.5% | 48.8% | 556 | 499 | 8,676 | 3,680 |
| Star catalogue (sao) | 94.7% | 94.7% | 1,156 | 963 | 16,999 | 7,153 |
| Dictionary text (webster) | 46.9% | 50.4% | 646 | 578 | 10,460 | 4,321 |
| X-ray image (x-ray) | 100.0% | 99.3% | 5,134 | 2,679 | 52,261 | 19,050 |

### Intel i7-3667U, seven files

Without a dictionary:

| Data | simdlz size | LZ4 size | simdlz compress | LZ4 compress | simdlz decompress | LZ4 decompress |
|---|---:|---:|---:|---:|---:|---:|
| Tarred executables (mozilla) | 51.5% | 54.2% | 488 | 465 | 2,210 | 2,176 |
| Medical image (mr) | 62.2% | 62.2% | 528 | 472 | 2,736 | 2,407 |
| Windows DLL (ooffice) | 66.8% | 68.1% | 462 | 402 | 2,378 | 2,168 |
| Polish PDF (reymont) | 55.3% | 62.5% | 308 | 273 | 1,808 | 1,886 |
| Star catalogue (sao) | 99.1% | 94.7% | 770 | 356 | 6,318 | 2,028 |
| Dictionary text (webster) | 58.5% | 60.8% | 384 | 342 | 2,379 | 2,307 |
| X-ray image (x-ray) | 100.0% | 99.8% | 2,250 | 1,210 | 11,434 | 7,575 |

With a 64 KiB dictionary:

| Data | simdlz size | LZ4 size | simdlz compress | LZ4 compress | simdlz decompress | LZ4 decompress |
|---|---:|---:|---:|---:|---:|---:|
| Tarred executables (mozilla) | 54.5% | 54.0% | 417 | 404 | 2,598 | 2,513 |
| Medical image (mr) | 59.0% | 56.4% | 442 | 366 | 2,965 | 2,898 |
| Windows DLL (ooffice) | 68.5% | 67.8% | 386 | 357 | 2,772 | 2,489 |
| Polish PDF (reymont) | 43.5% | 48.8% | 278 | 260 | 2,040 | 2,260 |
| Star catalogue (sao) | 94.7% | 94.7% | 362 | 316 | 3,506 | 3,335 |
| Dictionary text (webster) | 46.9% | 50.4% | 299 | 282 | 2,464 | 2,587 |
| X-ray image (x-ray) | 100.0% | 99.3% | 1,447 | 783 | 11,738 | 7,022 |
