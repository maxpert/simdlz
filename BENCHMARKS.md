# Benchmarks

`simdlz` compared with the C libraries of LZ4 1.10 (level 1), zstd 1.6 (level 1) and ZXC 1.1 (level 3).

**Correction:** earlier versions of this page called LZ4's dictionary compression in a slower way than necessary, so
they showed `simdlz` ahead where LZ4 is faster. All figures were measured again with LZ4's fastest calls, and with a
faster way to decompress zstd with a dictionary.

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
- **Decompression with a dictionary:** `simdlz`, LZ4 and zstd decode in place, directly behind the dictionary, which
  is the fastest way to use them. ZXC has no such call: it copies each block out of a buffer of its own.
- **Compression with a dictionary:** LZ4 is fastest when each block is first copied directly behind the dictionary, so
  the benchmark does that. The time includes the copy.
- **Noise:** both machines were shared with other work. Speeds can be off by 10% or more, and by much more on a single
  data set. Compare codecs within a row or table, not speeds across block sizes: each block size was a separate run.

To run the benchmark yourself, see [DESIGN.md](DESIGN.md#4-benchmarks).

## Averages, 4 KiB blocks

Six data sets. Without a dictionary:

| Compressor | Size | M3 Pro compress | M3 Pro decompress | i7-3667U compress | i7-3667U decompress |
|---|---:|---:|---:|---:|---:|
| simdlz | 51.3% | 1,133 | 8,596 | 474 | 3,022 |
| LZ4 level 1 | 53.2% | 934 | 5,165 | 475 | 2,797 |
| zstd level 1 | 38.6% | 453 | 1,089 | 180 | 480 |
| ZXC level 3 | 58.9% | 802 | 12,061 | 337 | 3,860 |

With a 64 KiB dictionary:

| Compressor | Size | M3 Pro compress | M3 Pro decompress | i7-3667U compress | i7-3667U decompress |
|---|---:|---:|---:|---:|---:|
| simdlz | 36.1% | 844 | 8,978 | 375 | 3,421 |
| LZ4 level 1 | 39.5% | 911 | 5,520 | 418 | 3,066 |
| zstd level 1 | 29.1% | 504 | 1,671 | 196 | 751 |
| ZXC level 3 | 39.0% | 221 | 8,620 | 91 | 2,684 |

## Other block sizes

Six data sets. Each cell is `simdlz` / LZ4.

| Block | Dictionary | Size | M3 Pro compress | M3 Pro decompress | i7-3667U compress | i7-3667U decompress |
|---|---|---:|---:|---:|---:|---:|
| 1 KiB | none | 62.3% / 62.9% | 1,213 / 944 | 6,433 / 5,208 | 437 / 425 | 2,523 / 2,650 |
| 16 KiB | none | 44.0% / 44.5% | 1,067 / 899 | 9,049 / 5,030 | 483 / 492 | 3,135 / 2,787 |
| 64 KiB | none | 37.1% / 38.3% | 1,026 / 889 | 9,141 / 4,884 | 495 / 514 | 3,131 / 2,749 |
| 1 KiB | 64 KiB | 39.3% / 43.1% | 839 / 785 | 7,222 / 4,925 | 346 / 323 | 2,657 / 2,603 |
| 16 KiB | 64 KiB | 33.5% / 37.1% | 817 / 894 | 9,678 / 5,675 | 366 / 453 | 3,669 / 3,203 |
| 64 KiB | 64 KiB | 33.2% / 36.1% | 854 / 906 | 9,756 / 5,608 | 427 / 467 | 3,890 / 3,254 |

## Where LZ4 is ahead

Differences of up to 3% are counted as level. This covers every average, at all block sizes:

| What | Files | Block | Dictionary | Machine | LZ4 ahead by |
|---|---|---|---|---|---:|
| Compression | six | 64 KiB | none | Intel i7-3667U | 4% |
| Compression | six | 4 KiB | 64 KiB | Apple M3 Pro | 8% |
| Compression | six | 4 KiB | 64 KiB | Intel i7-3667U | 11% |
| Compression | six | 16 KiB | 64 KiB | Apple M3 Pro | 9% |
| Compression | six | 16 KiB | 64 KiB | Intel i7-3667U | 24% |
| Compression | six | 64 KiB | 64 KiB | Apple M3 Pro | 6% |
| Compression | six | 64 KiB | 64 KiB | Intel i7-3667U | 9% |
| Compression | seven | 1 KiB | 64 KiB | Intel i7-3667U | 7% |
| Compression | seven | 4 KiB | 64 KiB | Apple M3 Pro | 11% |
| Compression | seven | 4 KiB | 64 KiB | Intel i7-3667U | 22% |
| Compression | seven | 16 KiB | 64 KiB | Apple M3 Pro | 16% |
| Compression | seven | 16 KiB | 64 KiB | Intel i7-3667U | 37% |
| Compression | seven without `x-ray` | 1 KiB | 64 KiB | Intel i7-3667U | 6% |
| Compression | seven without `x-ray` | 4 KiB | 64 KiB | Apple M3 Pro | 12% |
| Compression | seven without `x-ray` | 4 KiB | 64 KiB | Intel i7-3667U | 22% |
| Compression | seven without `x-ray` | 16 KiB | 64 KiB | Apple M3 Pro | 14% |
| Compression | seven without `x-ray` | 16 KiB | 64 KiB | Intel i7-3667U | 33% |
| Compression | seven without `x-ray` | 64 KiB | 64 KiB | Apple M3 Pro | 5% |
| Compression | seven without `x-ray` | 64 KiB | 64 KiB | Intel i7-3667U | 11% |
| Decompression | six | 1 KiB | none | Intel i7-3667U | 5% |
| Decompression | seven | 1 KiB | 64 KiB | Intel i7-3667U | 4% |
| Decompression | seven | 4 KiB | 64 KiB | Intel i7-3667U | 5% |
| Decompression | seven | 16 KiB | 64 KiB | Intel i7-3667U | 4% |
| Decompression | seven without `x-ray` | 1 KiB | 64 KiB | Intel i7-3667U | 3.4% |

The `simdlz` output is the smaller one in every average.

### Single files

Every file where LZ4 is ahead by more than 3%.

Compression:

| Machine | Dictionary | Block | LZ4 ahead by |
|---|---|---|---|
| Apple M3 Pro | none | 1 KiB | nci 17% |
| Apple M3 Pro | none | 4 KiB | no file |
| Apple M3 Pro | none | 16 KiB | no file |
| Apple M3 Pro | none | 64 KiB | no file |
| Apple M3 Pro | 64 KiB | 1 KiB | dickens 6%, ooffice 3.1%, webster 6% |
| Apple M3 Pro | 64 KiB | 4 KiB | dickens 19%, nci 16%, samba 12%, gh 6%, mozilla 7%, mr 6%, ooffice 13%, reymont 18%, sao 14%, webster 19% |
| Apple M3 Pro | 64 KiB | 16 KiB | dickens 26%, nci 14%, samba 12%, mozilla 3.2%, mr 10%, ooffice 12%, reymont 16%, sao 24%, webster 20%, x-ray 29% |
| Apple M3 Pro | 64 KiB | 64 KiB | dickens 18%, nci 13%, samba 7%, reymont 13%, sao 10%, webster 16% |
| Intel i7-3667U | none | 1 KiB | nci 35%, gh 6% |
| Intel i7-3667U | none | 4 KiB | xml 3.0%, nci 8%, gh 7%, mozilla 4% |
| Intel i7-3667U | none | 16 KiB | xml 7%, nci 8%, gh 7%, mozilla 4% |
| Intel i7-3667U | none | 64 KiB | xml 11%, nci 11%, samba 6%, gh 6%, reymont 14% |
| Intel i7-3667U | 64 KiB | 1 KiB | dickens 4%, samba 8%, mozilla 15%, ooffice 10%, sao 12%, x-ray 14% |
| Intel i7-3667U | 64 KiB | 4 KiB | dickens 24%, xml 14%, nci 9%, samba 18%, gh 6%, mozilla 18%, mr 20%, ooffice 23%, reymont 24%, sao 27%, webster 21%, x-ray 21% |
| Intel i7-3667U | 64 KiB | 16 KiB | dickens 43%, xml 25%, nci 25%, osdb 12%, samba 26%, gh 13%, mozilla 21%, mr 29%, ooffice 29%, reymont 37%, sao 49%, webster 34%, x-ray 66% |
| Intel i7-3667U | 64 KiB | 64 KiB | dickens 20%, xml 6%, nci 14%, samba 10%, gh 4%, mozilla 7%, mr 5%, ooffice 7%, reymont 17%, sao 12%, webster 19% |

Decompression:

| Machine | Dictionary | Block | LZ4 ahead by |
|---|---|---|---|
| Apple M3 Pro | none | 1 KiB | osdb 26%, mr 12%, x-ray 3.0% |
| Apple M3 Pro | none | 4 KiB | no file |
| Apple M3 Pro | none | 16 KiB | no file |
| Apple M3 Pro | none | 64 KiB | no file |
| Apple M3 Pro | 64 KiB | 1 KiB | x-ray 24% |
| Apple M3 Pro | 64 KiB | 4 KiB | x-ray 9% |
| Apple M3 Pro | 64 KiB | 16 KiB | x-ray 7% |
| Apple M3 Pro | 64 KiB | 64 KiB | no file |
| Intel i7-3667U | none | 1 KiB | nci 8%, osdb 48%, mozilla 27%, mr 21% |
| Intel i7-3667U | none | 4 KiB | mozilla 6%, mr 19%, reymont 5% |
| Intel i7-3667U | none | 16 KiB | mozilla 6%, mr 8%, reymont 4% |
| Intel i7-3667U | none | 64 KiB | samba 6% |
| Intel i7-3667U | 64 KiB | 1 KiB | xml 10%, samba 7%, gh 7%, mozilla 17%, ooffice 20%, sao 9%, x-ray 4% |
| Intel i7-3667U | 64 KiB | 4 KiB | mozilla 11%, ooffice 11%, sao 16%, x-ray 22% |
| Intel i7-3667U | 64 KiB | 16 KiB | mozilla 4%, ooffice 6%, sao 20%, x-ray 32% |
| Intel i7-3667U | 64 KiB | 64 KiB | no file |

Size, on both machines. The figure is how much larger the `simdlz` output is:

| Dictionary | Block | LZ4 ahead by |
|---|---|---|
| none | 1 KiB | no file |
| none | 4 KiB | sao 4% |
| none | 16 KiB | sao 4% |
| none | 64 KiB | sao 3.2%, x-ray 3.1% |
| 64 KiB | 1 KiB | no file |
| 64 KiB | 4 KiB | no file |
| 64 KiB | 16 KiB | no file |
| 64 KiB | 64 KiB | no file |

## Each data set, 4 KiB blocks

### Apple M3 Pro

Without a dictionary:

| Data | simdlz size | LZ4 size | simdlz compress | LZ4 compress | simdlz decompress | LZ4 decompress |
|---|---:|---:|---:|---:|---:|---:|
| English text (dickens) | 75.3% | 75.6% | 840 | 561 | 8,661 | 4,008 |
| XML (xml) | 48.5% | 51.2% | 821 | 716 | 8,261 | 4,305 |
| Chemical database (nci) | 24.5% | 27.1% | 1,390 | 1,318 | 10,128 | 6,320 |
| Database pages (osdb) | 84.9% | 84.8% | 1,272 | 979 | 6,970 | 4,815 |
| Source code (samba) | 65.0% | 66.2% | 1,304 | 1,093 | 9,285 | 6,375 |
| JSON logs (GH Archive) | 36.8% | 38.5% | 1,331 | 1,177 | 8,604 | 5,673 |

With a 64 KiB dictionary:

| Data | simdlz size | LZ4 size | simdlz compress | LZ4 compress | simdlz decompress | LZ4 decompress |
|---|---:|---:|---:|---:|---:|---:|
| English text (dickens) | 55.8% | 64.0% | 462 | 549 | 9,480 | 4,337 |
| XML (xml) | 47.9% | 49.7% | 712 | 710 | 6,890 | 4,617 |
| Chemical database (nci) | 17.0% | 19.1% | 1,082 | 1,258 | 10,426 | 6,269 |
| Database pages (osdb) | 41.5% | 45.9% | 838 | 811 | 8,805 | 5,213 |
| Source code (samba) | 58.6% | 61.8% | 927 | 1,041 | 9,623 | 6,783 |
| JSON logs (GH Archive) | 20.1% | 22.1% | 1,304 | 1,383 | 9,074 | 6,376 |

### Intel i7-3667U

Without a dictionary:

| Data | simdlz size | LZ4 size | simdlz compress | LZ4 compress | simdlz decompress | LZ4 decompress |
|---|---:|---:|---:|---:|---:|---:|
| English text (dickens) | 75.3% | 75.6% | 350 | 309 | 2,689 | 2,314 |
| XML (xml) | 48.5% | 51.2% | 399 | 411 | 2,769 | 2,518 |
| Chemical database (nci) | 24.5% | 27.1% | 626 | 678 | 3,446 | 3,205 |
| Database pages (osdb) | 84.9% | 84.8% | 429 | 409 | 2,712 | 2,564 |
| Source code (samba) | 65.0% | 66.2% | 540 | 547 | 3,245 | 3,251 |
| JSON logs (GH Archive) | 36.8% | 38.5% | 557 | 594 | 3,376 | 3,076 |

With a 64 KiB dictionary:

| Data | simdlz size | LZ4 size | simdlz compress | LZ4 compress | simdlz decompress | LZ4 decompress |
|---|---:|---:|---:|---:|---:|---:|
| English text (dickens) | 55.8% | 64.0% | 213 | 264 | 2,997 | 2,689 |
| XML (xml) | 47.9% | 49.7% | 314 | 359 | 2,857 | 2,720 |
| Chemical database (nci) | 17.0% | 19.1% | 540 | 588 | 4,108 | 3,311 |
| Database pages (osdb) | 41.5% | 45.9% | 344 | 341 | 3,314 | 2,723 |
| Source code (samba) | 58.6% | 61.8% | 382 | 449 | 3,584 | 3,603 |
| JSON logs (GH Archive) | 20.1% | 22.1% | 588 | 624 | 3,834 | 3,495 |

## Seven more files

The six data sets above were also used while choosing the compressor's settings. These seven were not, except that they
were looked at when the block size for switching the dictionary search was confirmed. They are the first 8 MiB of each
file, or all of it if it is shorter.

One file needs a note. `x-ray` hardly compresses, and at 64 KiB, and at 16 KiB without a dictionary, `simdlz`
compresses it 2.5 to 3.4 times as fast as LZ4. That pulls the compression means of the seven files up, so
means without it are given too.

Averages, 4 KiB blocks, without a dictionary:

| Compressor | Size | M3 Pro compress | M3 Pro decompress | i7-3667U compress | i7-3667U decompress |
|---|---:|---:|---:|---:|---:|
| simdlz | 68.0% | 1,372 | 8,746 | 551 | 3,015 |
| LZ4 level 1 | 70.0% | 933 | 5,273 | 472 | 2,747 |
| zstd level 1 | 53.4% | 382 | 910 | 165 | 418 |
| ZXC level 3 | 74.7% | 886 | 14,165 | 372 | 4,212 |

With a 64 KiB dictionary:

| Compressor | Size | M3 Pro compress | M3 Pro decompress | i7-3667U compress | i7-3667U decompress |
|---|---:|---:|---:|---:|---:|
| simdlz | 61.3% | 850 | 8,423 | 326 | 3,058 |
| LZ4 level 1 | 64.7% | 940 | 6,086 | 398 | 3,211 |
| zstd level 1 | 51.7% | 351 | 1,132 | 145 | 529 |
| ZXC level 3 | 61.5% | 158 | 8,333 | 72 | 2,445 |

All block sizes without `x-ray`, so over six of the seven files. Each cell is `simdlz` / LZ4.

| Block | Dictionary | Size | M3 Pro compress | M3 Pro decompress | i7-3667U compress | i7-3667U decompress |
|---|---|---:|---:|---:|---:|---:|
| 1 KiB | none | 71.6% / 72.3% | 1,237 / 804 | 6,522 / 4,565 | 480 / 397 | 2,640 / 2,407 |
| 4 KiB | none | 63.8% / 66.0% | 1,070 / 748 | 7,034 / 4,179 | 450 / 399 | 2,520 / 2,274 |
| 16 KiB | none | 61.1% / 61.4% | 911 / 674 | 7,291 / 3,874 | 417 / 392 | 2,583 / 2,212 |
| 64 KiB | none | 57.6% / 58.8% | 851 / 657 | 7,762 / 3,775 | 375 / 365 | 2,420 / 2,049 |
| 1 KiB | 64 KiB | 59.1% / 62.7% | 709 / 708 | 6,428 / 4,661 | 287 / 304 | 2,462 / 2,546 |
| 4 KiB | 64 KiB | 56.5% / 60.3% | 698 / 785 | 7,429 / 5,017 | 287 / 351 | 2,717 / 2,784 |
| 16 KiB | 64 KiB | 54.7% / 58.8% | 651 / 742 | 7,421 / 4,998 | 276 / 367 | 2,876 / 2,875 |
| 64 KiB | 64 KiB | 56.2% / 58.2% | 733 / 771 | 8,627 / 5,030 | 321 / 356 | 3,226 / 2,744 |

Other block sizes with all seven files. Each cell is `simdlz` / LZ4.

| Block | Dictionary | Size | M3 Pro compress | M3 Pro decompress | i7-3667U compress | i7-3667U decompress |
|---|---|---:|---:|---:|---:|---:|
| 1 KiB | none | 75.1% / 75.8% | 1,438 / 928 | 7,482 / 5,535 | 536 / 441 | 3,111 / 2,782 |
| 16 KiB | none | 65.5% / 65.7% | 1,216 / 788 | 8,818 / 4,513 | 527 / 440 | 3,086 / 2,530 |
| 64 KiB | none | 62.2% / 63.0% | 1,063 / 725 | 8,811 / 4,191 | 447 / 378 | 2,767 / 2,220 |
| 1 KiB | 64 KiB | 63.7% / 66.9% | 816 / 799 | 6,994 / 5,472 | 308 / 330 | 2,777 / 2,875 |
| 16 KiB | 64 KiB | 59.5% / 63.4% | 779 / 904 | 8,454 / 6,083 | 309 / 424 | 3,210 / 3,339 |
| 64 KiB | 64 KiB | 61.0% / 62.8% | 1,033 / 932 | 10,908 / 6,068 | 431 / 411 | 3,778 / 3,116 |

### Apple M3 Pro, seven files

Without a dictionary:

| Data | simdlz size | LZ4 size | simdlz compress | LZ4 compress | simdlz decompress | LZ4 decompress |
|---|---:|---:|---:|---:|---:|---:|
| Tarred executables (mozilla) | 51.9% | 54.2% | 1,018 | 891 | 6,445 | 4,480 |
| Medical image (mr) | 60.4% | 62.2% | 1,250 | 924 | 4,568 | 4,475 |
| Windows DLL (ooffice) | 67.4% | 68.1% | 1,038 | 807 | 6,579 | 4,346 |
| Polish PDF (reymont) | 55.4% | 62.5% | 646 | 487 | 6,676 | 3,408 |
| Star catalogue (sao) | 98.2% | 94.7% | 2,210 | 830 | 10,254 | 4,169 |
| Dictionary text (webster) | 58.6% | 60.8% | 798 | 653 | 9,135 | 4,302 |
| X-ray image (x-ray) | 99.9% | 99.8% | 6,073 | 3,518 | 32,316 | 21,291 |

With a 64 KiB dictionary:

| Data | simdlz size | LZ4 size | simdlz compress | LZ4 compress | simdlz decompress | LZ4 decompress |
|---|---:|---:|---:|---:|---:|---:|
| Tarred executables (mozilla) | 53.0% | 54.0% | 901 | 960 | 5,661 | 4,944 |
| Medical image (mr) | 54.5% | 56.4% | 826 | 877 | 8,459 | 5,178 |
| Windows DLL (ooffice) | 65.8% | 67.8% | 807 | 910 | 5,857 | 4,885 |
| Polish PDF (reymont) | 42.1% | 48.8% | 438 | 515 | 7,825 | 3,820 |
| Star catalogue (sao) | 91.7% | 94.7% | 866 | 987 | 9,631 | 7,408 |
| Dictionary text (webster) | 44.5% | 50.4% | 507 | 603 | 7,956 | 4,504 |
| X-ray image (x-ray) | 99.6% | 99.3% | 2,790 | 2,768 | 17,880 | 19,403 |

### Intel i7-3667U, seven files

Without a dictionary:

| Data | simdlz size | LZ4 size | simdlz compress | LZ4 compress | simdlz decompress | LZ4 decompress |
|---|---:|---:|---:|---:|---:|---:|
| Tarred executables (mozilla) | 51.9% | 54.2% | 486 | 507 | 2,274 | 2,409 |
| Medical image (mr) | 60.4% | 62.2% | 532 | 510 | 2,189 | 2,599 |
| Windows DLL (ooffice) | 67.4% | 68.1% | 456 | 435 | 2,473 | 2,323 |
| Polish PDF (reymont) | 55.4% | 62.5% | 314 | 302 | 1,951 | 2,056 |
| Star catalogue (sao) | 98.2% | 94.7% | 654 | 348 | 3,948 | 2,009 |
| Dictionary text (webster) | 58.6% | 60.8% | 343 | 339 | 2,703 | 2,301 |
| X-ray image (x-ray) | 99.9% | 99.8% | 1,865 | 1,301 | 8,829 | 8,548 |

With a 64 KiB dictionary:

| Data | simdlz size | LZ4 size | simdlz compress | LZ4 compress | simdlz decompress | LZ4 decompress |
|---|---:|---:|---:|---:|---:|---:|
| Tarred executables (mozilla) | 53.0% | 54.0% | 374 | 441 | 2,423 | 2,688 |
| Medical image (mr) | 54.5% | 56.4% | 337 | 405 | 3,160 | 3,105 |
| Windows DLL (ooffice) | 65.8% | 67.8% | 320 | 394 | 2,393 | 2,655 |
| Polish PDF (reymont) | 42.1% | 48.8% | 230 | 285 | 2,717 | 2,412 |
| Star catalogue (sao) | 91.7% | 94.7% | 255 | 325 | 2,879 | 3,333 |
| Dictionary text (webster) | 44.5% | 50.4% | 235 | 285 | 2,808 | 2,614 |
| X-ray image (x-ray) | 99.6% | 99.3% | 701 | 847 | 6,212 | 7,552 |
