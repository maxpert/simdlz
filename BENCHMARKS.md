# Benchmarks

`simdlz` compared with the C libraries of LZ4 1.10 (level 1), zstd 1.6 (level 1) and ZXC 1.1 (level 3).

## Setup

| Machine | Instruction set used by `simdlz` |
|---|---|
| Apple M3 Pro | NEON |
| Intel i7-3667U (Ivy Bridge, 2012 laptop) | SSE4.2 |

AVX2 has not been measured.

- **Units:** speeds are in MB/s of uncompressed data, on one thread. Size is the compressed size as a share of the
  original.
- **Data:** English text, XML, a chemical database, database pages and source code from the
  [Silesia corpus](https://sun.aei.polsl.pl/~sdeor/index.php?page=silesia), and JSON logs from
  [GH Archive](https://www.gharchive.org/). Averages are geometric means over the six.
- **Dictionaries:** up to 64 KiB, trained on data that is not part of the test, and not included in the sizes. LZ4 has
  no trainer, so it uses a dictionary made by zstd's.
- **Decompression with a dictionary:** `simdlz` and LZ4 decode in place, directly behind the dictionary, which is the
  fastest way to use either. zstd and ZXC write to a separate buffer.
- **Noise:** both machines were shared with other work. Speeds can be off by 10% or more, and by much more on a single
  data set. Compare codecs within a row or table, not speeds across block sizes: each block size was a separate run.

To run the benchmark yourself, see [DESIGN.md](DESIGN.md#4-benchmarks).

## Averages, 4 KiB blocks

Without a dictionary:

| Compressor | Size | M3 Pro compress | M3 Pro decompress | i7-3667U compress | i7-3667U decompress |
|---|---:|---:|---:|---:|---:|
| simdlz | 51.3% | 1,106 | 8,418 | 424 | 2,759 |
| LZ4 level 1 | 53.2% | 916 | 4,990 | 433 | 2,630 |
| zstd level 1 | 38.6% | 441 | 1,054 | 161 | 417 |
| ZXC level 3 | 58.9% | 785 | 11,471 | 301 | 3,593 |

With a 64 KiB dictionary:

| Compressor | Size | M3 Pro compress | M3 Pro decompress | i7-3667U compress | i7-3667U decompress |
|---|---:|---:|---:|---:|---:|
| simdlz | 36.1% | 827 | 8,715 | 339 | 3,080 |
| LZ4 level 1 | 39.7% | 619 | 5,371 | 283 | 2,763 |
| zstd level 1 | 29.1% | 491 | 919 | 175 | 566 |
| ZXC level 3 | 39.0% | 214 | 8,393 | 81 | 2,487 |

## Other block sizes

Each cell is `simdlz` / LZ4.

| Block | Dictionary | Size | M3 Pro compress | M3 Pro decompress | i7-3667U compress | i7-3667U decompress |
|---|---|---:|---:|---:|---:|---:|
| 1 KiB | none | 62.3% / 62.9% | 1,210 / 944 | 6,592 / 5,112 | 463 / 431 | 2,539 / 2,641 |
| 16 KiB | none | 44.0% / 44.5% | 1,051 / 886 | 9,013 / 4,974 | 436 / 454 | 2,939 / 2,494 |
| 64 KiB | none | 37.1% / 38.3% | 1,048 / 914 | 9,398 / 4,988 | 446 / 464 | 2,805 / 2,454 |
| 1 KiB | 64 KiB | 39.3% / 43.3% | 837 / 684 | 7,279 / 4,836 | 358 / 324 | 2,795 / 2,675 |
| 16 KiB | 64 KiB | 33.5% / 37.2% | 804 / 803 | 9,473 / 5,583 | 343 / 294 | 3,509 / 2,800 |
| 64 KiB | 64 KiB | 32.5% / 36.2% | 801 / 863 | 9,948 / 5,762 | 315 / 346 | 3,191 / 2,924 |

## Where LZ4 is faster

Averages:

| What | Block | Dictionary | Machine | LZ4 ahead by |
|---|---|---|---|---:|
| Compression | 64 KiB | 64 KiB | Apple M3 Pro | 8% |
| Compression | 64 KiB | 64 KiB | Intel i7-3667U | 10% |
| Compression | 4 KiB | none | Intel i7-3667U | 2% |
| Compression | 16 KiB | none | Intel i7-3667U | 4% |
| Compression | 64 KiB | none | Intel i7-3667U | 4% |
| Decompression | 1 KiB | none | Intel i7-3667U | 4% |

Single data sets, 4 KiB blocks, all on the Intel laptop:

- Compression without a dictionary: XML, chemical database, source code and JSON logs
- Compression with a dictionary: chemical database
- Decompression without a dictionary: chemical database

LZ4 output is also slightly smaller for the database pages without a dictionary (84.8% against 84.9%).

## Each data set, 4 KiB blocks

### Apple M3 Pro

Without a dictionary:

| Data | simdlz size | LZ4 size | simdlz compress | LZ4 compress | simdlz decompress | LZ4 decompress |
|---|---:|---:|---:|---:|---:|---:|
| English text (dickens) | 75.3% | 75.6% | 829 | 549 | 8,802 | 3,940 |
| XML (xml) | 48.5% | 51.2% | 783 | 692 | 7,882 | 4,125 |
| Chemical database (nci) | 24.5% | 27.1% | 1,303 | 1,258 | 9,639 | 5,796 |
| Database pages (osdb) | 84.9% | 84.8% | 1,254 | 969 | 6,860 | 4,689 |
| Source code (samba) | 65.0% | 66.2% | 1,293 | 1,083 | 9,048 | 6,238 |
| JSON logs (GH Archive) | 36.8% | 38.5% | 1,336 | 1,178 | 8,571 | 5,599 |

With a 64 KiB dictionary:

| Data | simdlz size | LZ4 size | simdlz compress | LZ4 compress | simdlz decompress | LZ4 decompress |
|---|---:|---:|---:|---:|---:|---:|
| English text (dickens) | 55.8% | 64.3% | 456 | 344 | 9,524 | 4,268 |
| XML (xml) | 47.9% | 49.7% | 681 | 419 | 6,277 | 4,457 |
| Chemical database (nci) | 17.0% | 19.4% | 1,055 | 961 | 9,787 | 5,969 |
| Database pages (osdb) | 41.5% | 45.6% | 815 | 508 | 8,737 | 5,107 |
| Source code (samba) | 58.6% | 62.0% | 921 | 703 | 9,380 | 6,643 |
| JSON logs (GH Archive) | 20.1% | 22.4% | 1,303 | 1,135 | 9,140 | 6,235 |

### Intel i7-3667U

Without a dictionary:

| Data | simdlz size | LZ4 size | simdlz compress | LZ4 compress | simdlz decompress | LZ4 decompress |
|---|---:|---:|---:|---:|---:|---:|
| English text (dickens) | 75.3% | 75.6% | 331 | 289 | 2,495 | 2,176 |
| XML (xml) | 48.5% | 51.2% | 342 | 344 | 2,531 | 2,246 |
| Chemical database (nci) | 24.5% | 27.1% | 508 | 616 | 2,785 | 3,071 |
| Database pages (osdb) | 84.9% | 84.8% | 384 | 375 | 2,484 | 2,469 |
| Source code (samba) | 65.0% | 66.2% | 510 | 525 | 3,191 | 3,157 |
| JSON logs (GH Archive) | 36.8% | 38.5% | 516 | 551 | 3,167 | 2,827 |

With a 64 KiB dictionary:

| Data | simdlz size | LZ4 size | simdlz compress | LZ4 compress | simdlz decompress | LZ4 decompress |
|---|---:|---:|---:|---:|---:|---:|
| English text (dickens) | 55.8% | 64.3% | 203 | 169 | 2,798 | 2,539 |
| XML (xml) | 47.9% | 49.7% | 263 | 205 | 2,615 | 2,394 |
| Chemical database (nci) | 17.0% | 19.4% | 445 | 453 | 3,177 | 2,724 |
| Database pages (osdb) | 41.5% | 45.6% | 317 | 206 | 2,891 | 2,482 |
| Source code (samba) | 58.6% | 62.0% | 369 | 317 | 3,540 | 3,320 |
| JSON logs (GH Archive) | 20.1% | 22.4% | 544 | 499 | 3,583 | 3,260 |
