# Benchmarks

simdlz against the C libraries of LZ4 1.10 (level 1), zstd 1.6 (level 1) and ZXC 1.1 (level 3), on one thread.

| Machine | Instruction set used by simdlz |
|---|---|
| Apple M3 Pro | NEON |
| Intel i7-3667U (Ivy Bridge, 2012 laptop) | SSE4.2 |

AVX2 has not been measured.

- **Data:** English text, XML, a chemical database, database pages and source code from the Silesia corpus, and JSON logs
  from GH Archive. Averages are geometric means over the six.
- **Dictionaries:** up to 64 KiB, trained on data that is not part of the test, and not included in the sizes. LZ4 has no
  trainer, so it gets a dictionary from zstd's.
- **Decompression with a dictionary:** simdlz and LZ4 decode in place, directly behind the dictionary, which is the
  fastest way to use either. zstd and ZXC write to the caller's buffer.
- **Noise:** both machines were shared with other work. Speeds can be off by 10% or more, and by much more on a single
  data set. Codecs take turns within a run, so compare codecs with each other, not speeds across block sizes.

[DESIGN.md](DESIGN.md#4-benchmarks) explains how to run the benchmark on your own machine.

## Averages, 4 KiB blocks

Speeds are in MB/s of uncompressed data. Size is the compressed size as a share of the original.

| | Dictionary | M3 Pro: compress | decompress | i7-3667U: compress | decompress | Size |
|---|---|---:|---:|---:|---:|---:|
| simdlz | 64 KiB | 827 | 8,715 | 339 | 3,080 | 36.1% |
| LZ4 level 1 | 64 KiB | 619 | 5,371 | 283 | 2,763 | 39.7% |
| zstd level 1 | 64 KiB | 491 | 919 | 175 | 566 | 29.1% |
| ZXC level 3 | 64 KiB | 214 | 8,393 | 81 | 2,487 | 39.0% |
| simdlz | none | 1,106 | 8,418 | 424 | 2,759 | 51.3% |
| LZ4 level 1 | none | 916 | 4,990 | 433 | 2,630 | 53.2% |
| zstd level 1 | none | 441 | 1,054 | 161 | 417 | 38.6% |
| ZXC level 3 | none | 785 | 11,471 | 301 | 3,593 | 58.9% |

`simdlz` compresses fastest, except on the Intel laptop without a dictionary, where it is about level with LZ4. zstd
makes by far the smallest output, and `simdlz` decompresses 8.0 to 9.5 times as fast as zstd on the M3 Pro and 5.4 to 6.6
times as fast on the Intel laptop.

ZXC's output is larger than that of `simdlz`. Without a dictionary ZXC decompresses faster, by 36% on the M3 Pro and 30%
on Intel. With one, `simdlz` measures 4% and 24% faster, but part of that is because it decodes in place here and ZXC
does not. Treat the two as about level on the M3 Pro.

## Where LZ4 is faster

All the averages where LZ4 is ahead:

| What | Block | Dictionary | Machine | LZ4 ahead by |
|---|---|---|---|---:|
| Compression | 64 KiB | 64 KiB | Apple M3 Pro | 8% |
| Compression | 64 KiB | 64 KiB | Intel i7-3667U | 10% |
| Compression | 4 KiB | none | Intel i7-3667U | 2% |
| Compression | 16 KiB | none | Intel i7-3667U | 4% |
| Compression | 64 KiB | none | Intel i7-3667U | 4% |
| Decompression | 1 KiB | none | Intel i7-3667U | 4% |

On single data sets with 4 KiB blocks and no dictionary, on the Intel laptop, LZ4 compresses the chemical database and
the JSON logs faster, and decompresses the chemical database faster.

## Other block sizes

Each cell is `simdlz` / LZ4, with speeds in MB/s:

| Block | Dictionary | M3 Pro: compress | decompress | i7-3667U: compress | decompress | Size |
|---|---|---:|---:|---:|---:|---:|
| 1 KiB | 64 KiB | 837 / 684 | 7,279 / 4,836 | 358 / 324 | 2,795 / 2,675 | 39.3% / 43.3% |
| 16 KiB | 64 KiB | 804 / 803 | 9,473 / 5,583 | 343 / 294 | 3,509 / 2,800 | 33.5% / 37.2% |
| 64 KiB | 64 KiB | 801 / 863 | 9,948 / 5,762 | 315 / 346 | 3,191 / 2,924 | 32.5% / 36.2% |
| 1 KiB | none | 1,210 / 944 | 6,592 / 5,112 | 463 / 431 | 2,539 / 2,641 | 62.3% / 62.9% |
| 16 KiB | none | 1,051 / 886 | 9,013 / 4,974 | 436 / 454 | 2,939 / 2,494 | 44.0% / 44.5% |
| 64 KiB | none | 1,048 / 914 | 9,398 / 4,988 | 446 / 464 | 2,805 / 2,454 | 37.1% / 38.3% |

## Each data set, 4 KiB blocks

Apple M3 Pro, with a dictionary (MB/s):

| Data | Compress: simdlz | LZ4 | Decompress: simdlz | LZ4 | Size: simdlz | LZ4 |
|---|---:|---:|---:|---:|---:|---:|
| English text (dickens) | 456 | 344 | 9,524 | 4,268 | 55.8% | 64.3% |
| XML (xml) | 681 | 419 | 6,277 | 4,457 | 47.9% | 49.7% |
| Chemical database (nci) | 1,055 | 961 | 9,787 | 5,969 | 17.0% | 19.4% |
| Database pages (osdb) | 815 | 508 | 8,737 | 5,107 | 41.5% | 45.6% |
| Source code (samba) | 921 | 703 | 9,380 | 6,643 | 58.6% | 62.0% |
| JSON logs (GH Archive) | 1,303 | 1,135 | 9,140 | 6,235 | 20.1% | 22.4% |

Apple M3 Pro, without a dictionary (MB/s):

| Data | Compress: simdlz | LZ4 | Decompress: simdlz | LZ4 | Size: simdlz | LZ4 |
|---|---:|---:|---:|---:|---:|---:|
| English text (dickens) | 829 | 549 | 8,802 | 3,940 | 75.3% | 75.6% |
| XML (xml) | 783 | 692 | 7,882 | 4,125 | 48.5% | 51.2% |
| Chemical database (nci) | 1,303 | 1,258 | 9,639 | 5,796 | 24.5% | 27.1% |
| Database pages (osdb) | 1,254 | 969 | 6,860 | 4,689 | 84.9% | 84.8% |
| Source code (samba) | 1,293 | 1,083 | 9,048 | 6,238 | 65.0% | 66.2% |
| JSON logs (GH Archive) | 1,336 | 1,178 | 8,571 | 5,599 | 36.8% | 38.5% |

Intel i7-3667U, with a dictionary (MB/s):

| Data | Compress: simdlz | LZ4 | Decompress: simdlz | LZ4 | Size: simdlz | LZ4 |
|---|---:|---:|---:|---:|---:|---:|
| English text (dickens) | 203 | 169 | 2,798 | 2,539 | 55.8% | 64.3% |
| XML (xml) | 263 | 205 | 2,615 | 2,394 | 47.9% | 49.7% |
| Chemical database (nci) | 445 | 453 | 3,177 | 2,724 | 17.0% | 19.4% |
| Database pages (osdb) | 317 | 206 | 2,891 | 2,482 | 41.5% | 45.6% |
| Source code (samba) | 369 | 317 | 3,540 | 3,320 | 58.6% | 62.0% |
| JSON logs (GH Archive) | 544 | 499 | 3,583 | 3,260 | 20.1% | 22.4% |

Intel i7-3667U, without a dictionary (MB/s):

| Data | Compress: simdlz | LZ4 | Decompress: simdlz | LZ4 | Size: simdlz | LZ4 |
|---|---:|---:|---:|---:|---:|---:|
| English text (dickens) | 331 | 289 | 2,495 | 2,176 | 75.3% | 75.6% |
| XML (xml) | 342 | 344 | 2,531 | 2,246 | 48.5% | 51.2% |
| Chemical database (nci) | 508 | 616 | 2,785 | 3,071 | 24.5% | 27.1% |
| Database pages (osdb) | 384 | 375 | 2,484 | 2,469 | 84.9% | 84.8% |
| Source code (samba) | 510 | 525 | 3,191 | 3,157 | 65.0% | 66.2% |
| JSON logs (GH Archive) | 516 | 551 | 3,167 | 2,827 | 36.8% | 38.5% |
