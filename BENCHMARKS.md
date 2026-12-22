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
- **Data:** two groups, averaged separately with geometric means. The first six are English text, XML, a chemical
  database, database pages and source code from the
  [Silesia corpus](https://sun.aei.polsl.pl/~sdeor/index.php?page=silesia), and JSON logs from
  [GH Archive](https://www.gharchive.org/). The other [seven files](#seven-more-files) are the rest of the Silesia
  corpus.
- **Dictionaries:** up to 64 KiB, trained on data that is not part of the test, and not included in the sizes. LZ4 has
  no trainer, so it uses a dictionary made by zstd's.
- **Decompression with a dictionary:** `simdlz` and LZ4 decode in place, directly behind the dictionary, which is the
  fastest way to use either. zstd and ZXC write to a separate buffer.
- **Noise:** both machines were shared with other work. Speeds can be off by 10% or more, and by much more on a single
  data set. Compare codecs within a row or table, not speeds across block sizes: each block size was a separate run.

To run the benchmark yourself, see [DESIGN.md](DESIGN.md#4-benchmarks).

## Averages, 4 KiB blocks

Six data sets. Without a dictionary:

| Compressor | Size | M3 Pro compress | M3 Pro decompress | i7-3667U compress | i7-3667U decompress |
|---|---:|---:|---:|---:|---:|
| simdlz | 51.3% | 1,111 | 8,281 | 478 | 3,087 |
| LZ4 level 1 | 53.2% | 918 | 5,074 | 480 | 2,822 |
| zstd level 1 | 38.6% | 445 | 1,063 | 183 | 473 |
| ZXC level 3 | 58.9% | 789 | 11,555 | 343 | 3,991 |

With a 64 KiB dictionary:

| Compressor | Size | M3 Pro compress | M3 Pro decompress | i7-3667U compress | i7-3667U decompress |
|---|---:|---:|---:|---:|---:|
| simdlz | 36.1% | 833 | 8,783 | 381 | 3,459 |
| LZ4 level 1 | 39.7% | 626 | 5,378 | 316 | 3,129 |
| zstd level 1 | 29.1% | 494 | 1,123 | 200 | 645 |
| ZXC level 3 | 39.0% | 216 | 8,613 | 93 | 2,768 |

## Other block sizes

Six data sets. Each cell is `simdlz` / LZ4.

| Block | Dictionary | Size | M3 Pro compress | M3 Pro decompress | i7-3667U compress | i7-3667U decompress |
|---|---|---:|---:|---:|---:|---:|
| 1 KiB | none | 62.3% / 62.9% | 1,180 / 913 | 6,155 / 4,976 | 475 / 448 | 2,711 / 2,767 |
| 16 KiB | none | 44.0% / 44.5% | 1,029 / 854 | 8,450 / 4,772 | 476 / 486 | 3,082 / 2,736 |
| 64 KiB | none | 37.1% / 38.3% | 1,037 / 903 | 9,212 / 4,944 | 494 / 515 | 3,119 / 2,769 |
| 1 KiB | 64 KiB | 39.3% / 43.3% | 796 / 665 | 6,940 / 4,683 | 379 / 331 | 2,880 / 2,756 |
| 16 KiB | 64 KiB | 33.5% / 37.2% | 779 / 779 | 9,227 / 5,390 | 365 / 313 | 3,599 / 3,169 |
| 64 KiB | 64 KiB | 33.2% / 36.2% | 868 / 854 | 9,943 / 5,710 | 431 / 380 | 3,945 / 3,277 |

## Where LZ4 is faster

Differences of up to 3% are counted as level. This covers every average of both groups, at all block sizes:

| What | Files | Block | Dictionary | Machine | LZ4 ahead by |
|---|---|---|---|---|---:|
| Compression | six | 64 KiB | none | Intel i7-3667U | 4% |
| Compression | seven | 16 KiB | 64 KiB | Apple M3 Pro | 7% |
| Decompression | seven | 1 KiB | 64 KiB | Intel i7-3667U | 4% |
| Decompression | seven | 16 KiB | 64 KiB | Intel i7-3667U | 3.2% |

In no average is the LZ4 output more than 3% smaller.

Single files where LZ4 leads by more than 3%, at 4 KiB blocks. For size, the figure is how much smaller the
LZ4 output is.

- Compression without a dictionary, Intel i7-3667U: nci 7%, samba 4%, gh 6%, mozilla 4%
- Decompression without a dictionary, Intel i7-3667U: mozilla 5%, mr 16%, reymont 5%
- Decompression with a dictionary, Apple M3 Pro: x-ray 20%
- Decompression with a dictionary, Intel i7-3667U: mozilla 10%, ooffice 9%, sao 12%, x-ray 21%
- Size without a dictionary: sao 4%

## Each data set, 4 KiB blocks

### Apple M3 Pro

Without a dictionary:

| Data | simdlz size | LZ4 size | simdlz compress | LZ4 compress | simdlz decompress | LZ4 decompress |
|---|---:|---:|---:|---:|---:|---:|
| English text (dickens) | 75.3% | 75.6% | 828 | 542 | 7,963 | 3,941 |
| XML (xml) | 48.5% | 51.2% | 816 | 709 | 8,296 | 4,321 |
| Chemical database (nci) | 24.5% | 27.1% | 1,357 | 1,318 | 10,022 | 6,179 |
| Database pages (osdb) | 84.9% | 84.8% | 1,263 | 983 | 6,645 | 4,704 |
| Source code (samba) | 65.0% | 66.2% | 1,261 | 1,052 | 9,045 | 6,287 |
| JSON logs (GH Archive) | 36.8% | 38.5% | 1,287 | 1,143 | 8,102 | 5,483 |

With a 64 KiB dictionary:

| Data | simdlz size | LZ4 size | simdlz compress | LZ4 compress | simdlz decompress | LZ4 decompress |
|---|---:|---:|---:|---:|---:|---:|
| English text (dickens) | 55.8% | 64.3% | 450 | 341 | 9,423 | 4,232 |
| XML (xml) | 47.9% | 49.7% | 704 | 443 | 6,828 | 4,560 |
| Chemical database (nci) | 17.0% | 19.4% | 1,112 | 1,006 | 10,217 | 6,247 |
| Database pages (osdb) | 41.5% | 45.6% | 834 | 516 | 8,864 | 5,150 |
| Source code (samba) | 58.6% | 62.0% | 916 | 699 | 9,117 | 6,412 |
| JSON logs (GH Archive) | 20.1% | 22.4% | 1,240 | 1,093 | 8,641 | 6,075 |

### Intel i7-3667U

Without a dictionary:

| Data | simdlz size | LZ4 size | simdlz compress | LZ4 compress | simdlz decompress | LZ4 decompress |
|---|---:|---:|---:|---:|---:|---:|
| English text (dickens) | 75.3% | 75.6% | 343 | 310 | 2,653 | 2,316 |
| XML (xml) | 48.5% | 51.2% | 386 | 397 | 2,723 | 2,347 |
| Chemical database (nci) | 24.5% | 27.1% | 646 | 689 | 3,578 | 3,347 |
| Database pages (osdb) | 84.9% | 84.8% | 454 | 428 | 2,902 | 2,700 |
| Source code (samba) | 65.0% | 66.2% | 564 | 585 | 3,451 | 3,441 |
| JSON logs (GH Archive) | 36.8% | 38.5% | 545 | 575 | 3,343 | 2,991 |

With a 64 KiB dictionary:

| Data | simdlz size | LZ4 size | simdlz compress | LZ4 compress | simdlz decompress | LZ4 decompress |
|---|---:|---:|---:|---:|---:|---:|
| English text (dickens) | 55.8% | 64.3% | 215 | 180 | 2,899 | 2,695 |
| XML (xml) | 47.9% | 49.7% | 311 | 238 | 2,815 | 2,691 |
| Chemical database (nci) | 17.0% | 19.4% | 555 | 518 | 4,299 | 3,518 |
| Database pages (osdb) | 41.5% | 45.6% | 361 | 247 | 3,508 | 2,910 |
| Source code (samba) | 58.6% | 62.0% | 399 | 347 | 3,746 | 3,785 |
| JSON logs (GH Archive) | 20.1% | 22.4% | 576 | 520 | 3,716 | 3,341 |

## Seven more files

The six data sets above were also used while choosing the compressor's settings. These seven were not, except that they
were looked at when the block size for switching the dictionary search was confirmed. They are the first 8 MiB of each
file, or all of it if it is shorter.

One file needs a note. `x-ray` hardly compresses, and `simdlz` gets through it about three times as fast as LZ4
in some modes, all of them with 16 or 64 KiB blocks. That pulls the compression means of the seven files up.

Averages, 4 KiB blocks, without a dictionary:

| Compressor | Size | M3 Pro compress | M3 Pro decompress | i7-3667U compress | i7-3667U decompress |
|---|---:|---:|---:|---:|---:|
| simdlz | 68.0% | 1,349 | 8,701 | 530 | 2,922 |
| LZ4 level 1 | 70.0% | 913 | 5,211 | 456 | 2,632 |
| zstd level 1 | 53.4% | 374 | 885 | 157 | 393 |
| ZXC level 3 | 74.7% | 871 | 13,785 | 360 | 4,046 |

With a 64 KiB dictionary:

| Compressor | Size | M3 Pro compress | M3 Pro decompress | i7-3667U compress | i7-3667U decompress |
|---|---:|---:|---:|---:|---:|
| simdlz | 61.3% | 833 | 8,145 | 317 | 2,997 |
| LZ4 level 1 | 64.9% | 519 | 5,985 | 254 | 3,084 |
| zstd level 1 | 51.7% | 345 | 900 | 140 | 446 |
| ZXC level 3 | 61.5% | 154 | 8,145 | 69 | 2,375 |

Other block sizes. Each cell is `simdlz` / LZ4.

| Block | Dictionary | Size | M3 Pro compress | M3 Pro decompress | i7-3667U compress | i7-3667U decompress |
|---|---|---:|---:|---:|---:|---:|
| 1 KiB | none | 75.1% / 75.8% | 1,414 / 916 | 7,281 / 5,270 | 527 / 424 | 3,038 / 2,661 |
| 16 KiB | none | 65.5% / 65.7% | 1,198 / 776 | 8,692 / 4,481 | 510 / 434 | 3,053 / 2,490 |
| 64 KiB | none | 62.2% / 63.0% | 1,071 / 730 | 8,744 / 4,227 | 432 / 379 | 2,712 / 2,161 |
| 1 KiB | 64 KiB | 63.7% / 67.2% | 800 / 641 | 6,815 / 5,318 | 301 / 282 | 2,686 / 2,802 |
| 16 KiB | 64 KiB | 59.5% / 63.4% | 768 / 821 | 8,251 / 6,016 | 303 / 264 | 3,149 / 3,249 |
| 64 KiB | 64 KiB | 61.0% / 62.8% | 1,047 / 880 | 11,095 / 6,093 | 426 / 323 | 3,761 / 3,142 |

### Apple M3 Pro, seven files

Without a dictionary:

| Data | simdlz size | LZ4 size | simdlz compress | LZ4 compress | simdlz decompress | LZ4 decompress |
|---|---:|---:|---:|---:|---:|---:|
| Tarred executables (mozilla) | 51.9% | 54.2% | 997 | 860 | 6,383 | 4,376 |
| Medical image (mr) | 60.4% | 62.2% | 1,233 | 915 | 4,487 | 4,436 |
| Windows DLL (ooffice) | 67.4% | 68.1% | 1,029 | 798 | 6,466 | 4,220 |
| Polish PDF (reymont) | 55.4% | 62.5% | 630 | 473 | 6,722 | 3,364 |
| Star catalogue (sao) | 98.2% | 94.7% | 2,191 | 822 | 10,169 | 4,155 |
| Dictionary text (webster) | 58.6% | 60.8% | 780 | 636 | 9,276 | 4,348 |
| X-ray image (x-ray) | 99.9% | 99.8% | 5,959 | 3,400 | 32,161 | 20,958 |

With a 64 KiB dictionary:

| Data | simdlz size | LZ4 size | simdlz compress | LZ4 compress | simdlz decompress | LZ4 decompress |
|---|---:|---:|---:|---:|---:|---:|
| Tarred executables (mozilla) | 53.0% | 54.0% | 882 | 595 | 5,516 | 4,882 |
| Medical image (mr) | 54.5% | 56.8% | 823 | 487 | 8,398 | 5,179 |
| Windows DLL (ooffice) | 65.8% | 67.7% | 806 | 489 | 5,744 | 4,789 |
| Polish PDF (reymont) | 42.1% | 49.2% | 425 | 407 | 7,413 | 3,723 |
| Star catalogue (sao) | 91.7% | 94.6% | 855 | 318 | 9,524 | 7,237 |
| Dictionary text (webster) | 44.5% | 50.6% | 501 | 429 | 7,885 | 4,392 |
| X-ray image (x-ray) | 99.6% | 99.3% | 2,614 | 1,292 | 16,047 | 19,211 |

### Intel i7-3667U, seven files

Without a dictionary:

| Data | simdlz size | LZ4 size | simdlz compress | LZ4 compress | simdlz decompress | LZ4 decompress |
|---|---:|---:|---:|---:|---:|---:|
| Tarred executables (mozilla) | 51.9% | 54.2% | 456 | 473 | 2,125 | 2,237 |
| Medical image (mr) | 60.4% | 62.2% | 498 | 478 | 2,075 | 2,401 |
| Windows DLL (ooffice) | 67.4% | 68.1% | 432 | 406 | 2,357 | 2,189 |
| Polish PDF (reymont) | 55.4% | 62.5% | 291 | 282 | 1,819 | 1,912 |
| Star catalogue (sao) | 98.2% | 94.7% | 656 | 358 | 3,962 | 2,018 |
| Dictionary text (webster) | 58.6% | 60.8% | 339 | 339 | 2,667 | 2,296 |
| X-ray image (x-ray) | 99.9% | 99.8% | 1,859 | 1,300 | 9,111 | 8,407 |

With a 64 KiB dictionary:

| Data | simdlz size | LZ4 size | simdlz compress | LZ4 compress | simdlz decompress | LZ4 decompress |
|---|---:|---:|---:|---:|---:|---:|
| Tarred executables (mozilla) | 53.0% | 54.0% | 350 | 290 | 2,257 | 2,490 |
| Medical image (mr) | 54.5% | 56.8% | 322 | 249 | 2,978 | 2,878 |
| Windows DLL (ooffice) | 65.8% | 67.7% | 312 | 231 | 2,287 | 2,488 |
| Polish PDF (reymont) | 42.1% | 49.2% | 216 | 219 | 2,604 | 2,261 |
| Star catalogue (sao) | 91.7% | 94.6% | 250 | 153 | 2,959 | 3,303 |
| Dictionary text (webster) | 44.5% | 50.6% | 236 | 211 | 2,827 | 2,545 |
| X-ray image (x-ray) | 99.6% | 99.3% | 721 | 581 | 6,483 | 7,825 |
