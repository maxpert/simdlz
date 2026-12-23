# Benchmarks

`simdlz` compared with the C libraries of LZ4 1.10 (level 1), zstd 1.6 (level 1) and ZXC 1.1 (level 3).

**Correction:** earlier versions of this page called LZ4's dictionary compression in a slower way than necessary, so
they showed `simdlz` ahead where LZ4 was faster. All figures here use LZ4's fastest calls, and a faster way to
decompress zstd with a dictionary. The compressor has also changed since: see the [changelog](CHANGELOG.md).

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
- **Decompression without a dictionary:** every codec writes to a buffer with spare room behind the block. `simdlz` is
  slower without it. In a separate test with buffers of exactly the block's
  size, on the six data sets, LZ4 was 1.27 times as fast as `simdlz` at 1 KiB on the M3 Pro, and 1.5 times at 1 KiB and
  1.23 times at 4 KiB on the i7. At 16 and 64 KiB, `simdlz` was faster.
- **Compression with a dictionary:** LZ4 is fastest when each block is first copied directly behind the dictionary, so
  the benchmark does that. The time includes the copy.
- **Noise:** each figure is the mean of two runs, and both machines were shared with other work. On the i7, the averages
  at 1 KiB differed by up to 16% between the runs, and single files by up to 45%; at the other block sizes the
  averages differed by up to 9%. On the M3 Pro, the averages differed by up to 6%, and single files by up to 24%.
  Compare codecs within a row or table, not speeds across block sizes: each block size was measured separately.

To run the benchmark yourself, see [DESIGN.md](DESIGN.md#4-benchmarks).

## Averages, 4 KiB blocks

Six data sets. Without a dictionary:

| Compressor | Size | M3 Pro compress | M3 Pro decompress | i7-3667U compress | i7-3667U decompress |
|---|---:|---:|---:|---:|---:|
| simdlz | 51.3% | 1,166 | 8,468 | 532 | 2,926 |
| LZ4 level 1 | 53.2% | 939 | 5,165 | 460 | 2,721 |
| zstd level 1 | 38.6% | 452 | 1,090 | 173 | 466 |
| ZXC level 3 | 58.9% | 801 | 12,003 | 330 | 3,781 |

With a 64 KiB dictionary:

| Compressor | Size | M3 Pro compress | M3 Pro decompress | i7-3667U compress | i7-3667U decompress |
|---|---:|---:|---:|---:|---:|
| simdlz | 37.4% | 1,050 | 9,344 | 446 | 3,401 |
| LZ4 level 1 | 39.5% | 910 | 5,550 | 402 | 3,021 |
| zstd level 1 | 29.1% | 500 | 1,675 | 190 | 727 |
| ZXC level 3 | 39.0% | 220 | 8,534 | 89 | 2,612 |

## Other block sizes

Six data sets. Each cell is `simdlz` / LZ4. ZXC decompresses faster than both in every average without a dictionary, and
slower than `simdlz` in every average with one.

| Block | Dictionary | Size | M3 Pro compress | M3 Pro decompress | i7-3667U compress | i7-3667U decompress |
|---|---|---:|---:|---:|---:|---:|
| 1 KiB | none | 62.3% / 62.9% | 1,226 / 937 | 6,506 / 5,150 | 506 / 419 | 2,466 / 2,529 |
| 16 KiB | none | 44.0% / 44.5% | 1,121 / 904 | 9,196 / 5,042 | 540 / 478 | 3,041 / 2,718 |
| 64 KiB | none | 37.1% / 38.3% | 1,103 / 916 | 9,259 / 5,017 | 549 / 502 | 3,090 / 2,748 |
| 1 KiB | 64 KiB | 40.6% / 43.1% | 904 / 786 | 7,364 / 4,936 | 358 / 312 | 2,694 / 2,627 |
| 16 KiB | 64 KiB | 34.2% / 37.1% | 1,069 / 935 | 10,100 / 5,694 | 470 / 436 | 3,714 / 3,127 |
| 64 KiB | 64 KiB | 33.2% / 36.1% | 1,064 / 924 | 10,140 / 5,705 | 498 / 458 | 3,915 / 3,182 |

## Where LZ4 is ahead

Differences of up to 3% are counted as level.

**Averages:** at every block size, with and without a dictionary, `simdlz` compresses faster than LZ4 and its output is
smaller. It also decompresses faster, except in one average: 1 KiB blocks of the six data sets without a dictionary on
the i7, where LZ4 is 2.5% faster. That counts as level, and so do two averages where `simdlz` is ahead, both on the i7
with a dictionary: decompressing 1 KiB blocks of the six data sets (2.6%), and compressing 16 KiB blocks of the
seven files without `x-ray` (2.9%). The `simdlz` output is 0.2 to 8.3% smaller.

### Single files

Every file where LZ4 is ahead by more than 3%.

Compression:

| Machine | Dictionary | Block | LZ4 ahead by |
|---|---|---|---|
| Apple M3 Pro | none | 1 KiB | nci 5% |
| Apple M3 Pro | none | 4 KiB | no file |
| Apple M3 Pro | none | 16 KiB | no file |
| Apple M3 Pro | none | 64 KiB | no file |
| Apple M3 Pro | 64 KiB | 1 KiB | sao 7% |
| Apple M3 Pro | 64 KiB | 4 KiB | no file |
| Apple M3 Pro | 64 KiB | 16 KiB | sao 3.2% |
| Apple M3 Pro | 64 KiB | 64 KiB | no file |
| Intel i7-3667U | none | 1 KiB | nci 10% |
| Intel i7-3667U | none | 4 KiB | no file |
| Intel i7-3667U | none | 16 KiB | no file |
| Intel i7-3667U | none | 64 KiB | no file |
| Intel i7-3667U | 64 KiB | 1 KiB | xml 6%, ooffice 5% |
| Intel i7-3667U | 64 KiB | 4 KiB | no file |
| Intel i7-3667U | 64 KiB | 16 KiB | sao 3.0% |
| Intel i7-3667U | 64 KiB | 64 KiB | no file |

Decompression:

| Machine | Dictionary | Block | LZ4 ahead by |
|---|---|---|---|
| Apple M3 Pro | none | 1 KiB | osdb 16%, mr 11% |
| Apple M3 Pro | none | 4 KiB | no file |
| Apple M3 Pro | none | 16 KiB | no file |
| Apple M3 Pro | none | 64 KiB | no file |
| Apple M3 Pro | 64 KiB | 1 KiB | no file |
| Apple M3 Pro | 64 KiB | 4 KiB | no file |
| Apple M3 Pro | 64 KiB | 16 KiB | no file |
| Apple M3 Pro | 64 KiB | 64 KiB | no file |
| Intel i7-3667U | none | 1 KiB | osdb 34%, samba 7%, gh 9%, mozilla 13%, mr 20% |
| Intel i7-3667U | none | 4 KiB | samba 3.0%, mozilla 8%, mr 16%, reymont 6% |
| Intel i7-3667U | none | 16 KiB | mozilla 3.3%, mr 5% |
| Intel i7-3667U | none | 64 KiB | reymont 4% |
| Intel i7-3667U | 64 KiB | 1 KiB | samba 11%, mozilla 8%, sao 7% |
| Intel i7-3667U | 64 KiB | 4 KiB | mozilla 4% |
| Intel i7-3667U | 64 KiB | 16 KiB | no file |
| Intel i7-3667U | 64 KiB | 64 KiB | no file |

Size, on both machines. The figure is how much larger the `simdlz` output is:

| Dictionary | Block | LZ4 ahead by |
|---|---|---|
| none | 1 KiB | no file |
| none | 4 KiB | sao 4% |
| none | 16 KiB | sao 4% |
| none | 64 KiB | sao 3.2%, x-ray 3.2% |
| 64 KiB | 1 KiB | no file |
| 64 KiB | 4 KiB | no file |
| 64 KiB | 16 KiB | no file |
| 64 KiB | 64 KiB | no file |

## Each data set, 4 KiB blocks

### Apple M3 Pro

Without a dictionary:

| Data | simdlz size | LZ4 size | simdlz compress | LZ4 compress | simdlz decompress | LZ4 decompress |
|---|---:|---:|---:|---:|---:|---:|
| English text (dickens) | 75.3% | 75.6% | 837 | 562 | 8,360 | 3,998 |
| XML (xml) | 48.5% | 51.2% | 841 | 719 | 7,924 | 4,319 |
| Chemical database (nci) | 24.5% | 27.1% | 1,546 | 1,320 | 10,026 | 6,310 |
| Database pages (osdb) | 84.9% | 84.8% | 1,250 | 982 | 7,131 | 4,814 |
| Source code (samba) | 65.0% | 66.2% | 1,332 | 1,100 | 9,108 | 6,358 |
| JSON logs (GH Archive) | 36.8% | 38.5% | 1,388 | 1,189 | 8,555 | 5,696 |

With a 64 KiB dictionary:

| Data | simdlz size | LZ4 size | simdlz compress | LZ4 compress | simdlz decompress | LZ4 decompress |
|---|---:|---:|---:|---:|---:|---:|
| English text (dickens) | 60.2% | 64.0% | 632 | 550 | 9,797 | 4,390 |
| XML (xml) | 49.6% | 49.7% | 818 | 712 | 7,707 | 4,578 |
| Chemical database (nci) | 17.3% | 19.1% | 1,476 | 1,257 | 10,410 | 6,324 |
| Database pages (osdb) | 42.7% | 45.9% | 972 | 808 | 8,638 | 5,296 |
| Source code (samba) | 60.3% | 61.8% | 1,150 | 1,042 | 10,411 | 6,724 |
| JSON logs (GH Archive) | 20.6% | 22.1% | 1,573 | 1,372 | 9,420 | 6,456 |

### Intel i7-3667U

Without a dictionary:

| Data | simdlz size | LZ4 size | simdlz compress | LZ4 compress | simdlz decompress | LZ4 decompress |
|---|---:|---:|---:|---:|---:|---:|
| English text (dickens) | 75.3% | 75.6% | 384 | 294 | 2,542 | 2,202 |
| XML (xml) | 48.5% | 51.2% | 429 | 393 | 2,622 | 2,366 |
| Chemical database (nci) | 24.5% | 27.1% | 711 | 672 | 3,410 | 3,202 |
| Database pages (osdb) | 84.9% | 84.8% | 504 | 410 | 2,741 | 2,572 |
| Source code (samba) | 65.0% | 66.2% | 634 | 542 | 3,154 | 3,250 |
| JSON logs (GH Archive) | 36.8% | 38.5% | 606 | 552 | 3,200 | 2,910 |

With a 64 KiB dictionary:

| Data | simdlz size | LZ4 size | simdlz compress | LZ4 compress | simdlz decompress | LZ4 decompress |
|---|---:|---:|---:|---:|---:|---:|
| English text (dickens) | 60.2% | 64.0% | 273 | 252 | 2,869 | 2,566 |
| XML (xml) | 49.6% | 49.7% | 366 | 334 | 2,926 | 2,592 |
| Chemical database (nci) | 17.3% | 19.1% | 622 | 573 | 4,099 | 3,384 |
| Database pages (osdb) | 42.7% | 45.9% | 404 | 340 | 3,199 | 2,798 |
| Source code (samba) | 60.3% | 61.8% | 482 | 449 | 3,823 | 3,636 |
| JSON logs (GH Archive) | 20.6% | 22.1% | 652 | 572 | 3,679 | 3,321 |

## Seven more files

These are the first 8 MiB of each file, or all of it if it is shorter. The compressor's first settings were chosen on the
six data sets above alone. Later changes were measured on all thirteen files, so neither group is an independent test.

One file needs a note. `x-ray` hardly compresses, and at 64 KiB, and at 16 KiB without a dictionary, `simdlz`
compresses it 2.5 to 3.3 times as fast as LZ4. That pulls the compression means of the seven files up, so
means without it are given too.

Averages, 4 KiB blocks, without a dictionary:

| Compressor | Size | M3 Pro compress | M3 Pro decompress | i7-3667U compress | i7-3667U decompress |
|---|---:|---:|---:|---:|---:|
| simdlz | 68.1% | 1,388 | 9,694 | 614 | 3,014 |
| LZ4 level 1 | 70.0% | 936 | 5,376 | 452 | 2,624 |
| zstd level 1 | 53.4% | 381 | 912 | 156 | 398 |
| ZXC level 3 | 74.7% | 886 | 14,732 | 358 | 3,921 |

With a 64 KiB dictionary:

| Compressor | Size | M3 Pro compress | M3 Pro decompress | i7-3667U compress | i7-3667U decompress |
|---|---:|---:|---:|---:|---:|
| simdlz | 63.5% | 1,096 | 11,632 | 434 | 3,552 |
| LZ4 level 1 | 64.7% | 942 | 6,144 | 375 | 3,102 |
| zstd level 1 | 51.7% | 351 | 1,139 | 138 | 507 |
| ZXC level 3 | 61.5% | 157 | 8,300 | 68 | 2,356 |

All block sizes without `x-ray`, so over six of the seven files. Each cell is `simdlz` / LZ4.

| Block | Dictionary | Size | M3 Pro compress | M3 Pro decompress | i7-3667U compress | i7-3667U decompress |
|---|---|---:|---:|---:|---:|---:|
| 1 KiB | none | 71.6% / 72.3% | 1,229 / 789 | 6,962 / 4,500 | 512 / 362 | 2,519 / 2,150 |
| 4 KiB | none | 63.8% / 66.0% | 1,086 / 749 | 7,502 / 4,243 | 506 / 384 | 2,492 / 2,187 |
| 16 KiB | none | 61.1% / 61.4% | 946 / 690 | 7,494 / 3,991 | 462 / 373 | 2,468 / 2,127 |
| 64 KiB | none | 57.6% / 58.8% | 878 / 668 | 7,749 / 3,834 | 435 / 368 | 2,466 / 2,079 |
| 1 KiB | 64 KiB | 61.1% / 62.7% | 738 / 708 | 6,937 / 4,668 | 284 / 249 | 2,365 / 2,284 |
| 4 KiB | 64 KiB | 58.8% / 60.3% | 870 / 786 | 9,262 / 5,031 | 364 / 330 | 3,003 / 2,696 |
| 16 KiB | 64 KiB | 56.6% / 58.8% | 840 / 788 | 9,443 / 5,084 | 361 / 350 | 3,183 / 2,734 |
| 64 KiB | 64 KiB | 56.2% / 58.2% | 852 / 784 | 9,595 / 5,083 | 373 / 360 | 3,329 / 2,768 |

Other block sizes with all seven files. Each cell is `simdlz` / LZ4.

| Block | Dictionary | Size | M3 Pro compress | M3 Pro decompress | i7-3667U compress | i7-3667U decompress |
|---|---|---:|---:|---:|---:|---:|
| 1 KiB | none | 75.1% / 75.8% | 1,428 / 912 | 8,008 / 5,452 | 570 / 405 | 2,960 / 2,490 |
| 16 KiB | none | 65.5% / 65.7% | 1,260 / 810 | 9,494 / 4,694 | 574 / 414 | 3,043 / 2,432 |
| 64 KiB | none | 62.3% / 63.0% | 1,086 / 736 | 8,909 / 4,246 | 516 / 389 | 2,848 / 2,276 |
| 1 KiB | 64 KiB | 65.5% / 66.9% | 868 / 800 | 8,080 / 5,498 | 316 / 273 | 2,826 / 2,594 |
| 16 KiB | 64 KiB | 61.4% / 63.4% | 1,064 / 964 | 11,929 / 6,220 | 452 / 405 | 3,825 / 3,172 |
| 64 KiB | 64 KiB | 61.1% / 62.8% | 1,168 / 949 | 12,066 / 6,126 | 490 / 416 | 3,934 / 3,178 |

### Apple M3 Pro, seven files

Without a dictionary:

| Data | simdlz size | LZ4 size | simdlz compress | LZ4 compress | simdlz decompress | LZ4 decompress |
|---|---:|---:|---:|---:|---:|---:|
| Tarred executables (mozilla) | 51.9% | 54.2% | 1,058 | 896 | 6,364 | 4,526 |
| Medical image (mr) | 60.4% | 62.2% | 1,279 | 930 | 4,638 | 4,554 |
| Windows DLL (ooffice) | 67.4% | 68.1% | 1,062 | 806 | 6,627 | 4,340 |
| Polish PDF (reymont) | 55.4% | 62.5% | 653 | 486 | 7,099 | 3,502 |
| Star catalogue (sao) | 98.5% | 94.7% | 2,180 | 828 | 13,371 | 4,218 |
| Dictionary text (webster) | 58.6% | 60.8% | 802 | 654 | 9,604 | 4,412 |
| X-ray image (x-ray) | 100.0% | 99.8% | 6,050 | 3,533 | 45,123 | 22,254 |

With a 64 KiB dictionary:

| Data | simdlz size | LZ4 size | simdlz compress | LZ4 compress | simdlz decompress | LZ4 decompress |
|---|---:|---:|---:|---:|---:|---:|
| Tarred executables (mozilla) | 53.9% | 54.0% | 968 | 960 | 7,300 | 4,980 |
| Medical image (mr) | 57.5% | 56.4% | 1,108 | 882 | 10,131 | 5,203 |
| Windows DLL (ooffice) | 68.6% | 67.8% | 980 | 913 | 7,851 | 4,897 |
| Polish PDF (reymont) | 43.8% | 48.8% | 574 | 514 | 9,137 | 3,836 |
| Star catalogue (sao) | 94.2% | 94.7% | 1,083 | 982 | 13,779 | 7,466 |
| Dictionary text (webster) | 47.3% | 50.4% | 664 | 604 | 8,636 | 4,461 |
| X-ray image (x-ray) | 100.0% | 99.3% | 4,376 | 2,782 | 45,664 | 20,370 |

### Intel i7-3667U, seven files

Without a dictionary:

| Data | simdlz size | LZ4 size | simdlz compress | LZ4 compress | simdlz decompress | LZ4 decompress |
|---|---:|---:|---:|---:|---:|---:|
| Tarred executables (mozilla) | 51.9% | 54.2% | 532 | 474 | 2,104 | 2,274 |
| Medical image (mr) | 60.4% | 62.2% | 590 | 479 | 2,094 | 2,440 |
| Windows DLL (ooffice) | 67.4% | 68.1% | 500 | 404 | 2,364 | 2,175 |
| Polish PDF (reymont) | 55.4% | 62.5% | 333 | 282 | 1,818 | 1,929 |
| Star catalogue (sao) | 98.5% | 94.7% | 791 | 360 | 4,708 | 2,005 |
| Dictionary text (webster) | 58.6% | 60.8% | 407 | 342 | 2,690 | 2,345 |
| X-ray image (x-ray) | 100.0% | 99.8% | 1,969 | 1,219 | 9,404 | 7,812 |

With a 64 KiB dictionary:

| Data | simdlz size | LZ4 size | simdlz compress | LZ4 compress | simdlz decompress | LZ4 decompress |
|---|---:|---:|---:|---:|---:|---:|
| Tarred executables (mozilla) | 53.9% | 54.0% | 417 | 403 | 2,500 | 2,590 |
| Medical image (mr) | 57.5% | 56.4% | 458 | 374 | 3,436 | 2,972 |
| Windows DLL (ooffice) | 68.6% | 67.8% | 390 | 362 | 2,842 | 2,528 |
| Polish PDF (reymont) | 43.8% | 48.8% | 284 | 265 | 2,846 | 2,276 |
| Star catalogue (sao) | 94.2% | 94.7% | 360 | 316 | 3,512 | 3,316 |
| Dictionary text (webster) | 47.3% | 50.4% | 308 | 286 | 3,006 | 2,618 |
| X-ray image (x-ray) | 100.0% | 99.3% | 1,244 | 796 | 9,740 | 7,184 |
