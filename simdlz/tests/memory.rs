//! G6 (DESIGN.md §3, §6): memory is reported and bounded. Each object reports
//! `memory_bytes()`, which covers the heap it holds; after `reserve(n)`, calls with
//! `raw_len <= n` do not allocate (`append` excepted). The bounds come from DESIGN.md §6's table
//! (measured reference sizes) with slack.
//!
//! This binary counts allocations with a `GlobalAlloc` that forwards to `System`; counters are
//! per thread, so parallel tests do not disturb each other.
//!
//! Feature `frame`: decoding a frame allocates its output once; the last
//! block does not reallocate it (`--features frame`).

mod common;

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

use common::api::{encode_all, isas};
use common::format::plan;
use common::golden::train64k;
use common::inputs::{gen, KINDS};
use common::vectors::{self, Expect};
use simdlz::{
    Compressor, Decompressor, Dict, DictDecompressor, EncoderDict, MAX_BLOCK_SIZE, MAX_DICT_SIZE,
};

struct Counting;

thread_local! {
    static ALLOCS: Cell<u64> = const { Cell::new(0) };
    static LIVE: Cell<i64> = const { Cell::new(0) };
    /// Allocations and reallocations of at least `BIG_AT` bytes.
    static BIG: Cell<u64> = const { Cell::new(0) };
    static BIG_AT: Cell<usize> = const { Cell::new(usize::MAX) };
}

fn note(allocs: u64, live: i64) {
    let _ = ALLOCS.try_with(|c| c.set(c.get() + allocs));
    let _ = LIVE.try_with(|c| c.set(c.get() + live));
}

fn note_size(size: usize) {
    if BIG_AT.try_with(|c| size >= c.get()).unwrap_or(false) {
        let _ = BIG.try_with(|c| c.set(c.get() + 1));
    }
}

// SAFETY: every method forwards to `System` with the caller's arguments unchanged; the
// thread-local counters are const-initialised `Cell`s without destructors, so touching them
// never allocates or re-enters the allocator.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        note(1, l.size() as i64);
        note_size(l.size());
        // SAFETY: forwarded caller contract.
        unsafe { System.alloc(l) }
    }
    unsafe fn alloc_zeroed(&self, l: Layout) -> *mut u8 {
        note(1, l.size() as i64);
        note_size(l.size());
        // SAFETY: forwarded caller contract.
        unsafe { System.alloc_zeroed(l) }
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        note(0, -(l.size() as i64));
        // SAFETY: forwarded caller contract.
        unsafe { System.dealloc(p, l) }
    }
    unsafe fn realloc(&self, p: *mut u8, l: Layout, new: usize) -> *mut u8 {
        note(1, new as i64 - l.size() as i64);
        note_size(new);
        // SAFETY: forwarded caller contract.
        unsafe { System.realloc(p, l, new) }
    }
}

#[global_allocator]
static GLOBAL: Counting = Counting;

fn allocs() -> u64 {
    ALLOCS.with(|c| c.get())
}
fn live() -> i64 {
    LIVE.with(|c| c.get())
}

/// Allocations made by `f` on this thread.
fn count<T>(f: impl FnOnce() -> T) -> (T, u64) {
    let a = allocs();
    let v = f();
    (v, allocs() - a)
}

/// Blocks of every shape up to `max` bytes: raw, sequences, RLE literals (D1 and encoded).
fn blocks(max: usize, dict: &[u8], ed: Option<&EncoderDict>) -> Vec<(Vec<u8>, Vec<u8>)> {
    let mut v = Vec::new();
    let mut c = Compressor::new();
    for kind in KINDS {
        for n in [1usize, 33, 4096, 30_000, 65_536] {
            if n <= max {
                let src = gen(kind, 61, n);
                v.push((encode_all(&mut c, &src, ed, "blocks()"), src));
            }
        }
    }
    if dict.is_empty() {
        for x in vectors::d1() {
            if x.dict == "none" && x.raw_len <= max {
                let Expect::Ok(e) = x.expect else {
                    unreachable!()
                };
                v.push((x.block, e));
            }
        }
    }
    // An RLE-literal block of the largest size (the RLE scratch must be reserved too).
    let lits: Vec<u8> = (0..max)
        .map(|i| {
            if (i / 8) % 2 == 0 {
                0xAB
            } else {
                (i % 251) as u8
            }
        })
        .collect();
    let (p, e) = plan(&[], &[], &lits, None, true);
    v.push((p.assemble(), e));
    v
}

#[test]
fn compressor_after_reserve_does_not_allocate() {
    let ed = EncoderDict::new(&train64k()).unwrap();
    for n in [4096usize, MAX_BLOCK_SIZE] {
        for isa in isas() {
            let mut c = Compressor::with_isa(isa).unwrap();
            c.reserve(n).unwrap();
            let mem = c.memory_bytes();
            let mut dst = vec![0u8; simdlz::max_compressed_len(n)];
            let mut direct = vec![0u8; simdlz::compressed_buffer_len(n)];
            let mut small = vec![0u8; simdlz::max_compressed_len(n)];
            for kind in KINDS {
                for m in [1usize, 33, n / 4 + 1, n / 2, n] {
                    let src = gen(kind, 71, m);
                    for dict in [None, Some(&ed)] {
                        let (r, k) = count(|| c.compress_block_into(&src, dict, &mut dst));
                        let len = r.unwrap();
                        assert_eq!(k, 0, "{kind}-{m} ({isa:?}, reserve {n}): compress_block_into allocated {k} times (G6)");
                        // The direct path (a dst of compressed_buffer_len) does not allocate.
                        let (r, k) = count(|| c.compress_block_into(&src, dict, &mut direct));
                        assert_eq!(r, Ok(len));
                        assert_eq!(k, 0, "{kind}-{m} ({isa:?}, reserve {n}): compress_block_into into compressed_buffer_len allocated {k} times (G6)");
                        // The small-dst path (encode into scratch, copy) does not allocate either.
                        let (r, k) = count(|| c.compress_block_into(&src, dict, &mut small[..len]));
                        assert_eq!(r, Ok(len));
                        assert_eq!(k, 0, "{kind}-{m} ({isa:?}): compress_block_into with an exact dst allocated {k} times (G6)");
                    }
                }
            }
            assert_eq!(
                c.memory_bytes(),
                mem,
                "memory_bytes changed after reserve({n}) on calls within it"
            );
        }
    }
}

/// The 64 KiB working copy of a dictionary's index is allocated for the first block above 16 KiB
/// that has a dictionary, or by a `reserve` for such blocks, and once per context.
#[test]
fn index_copy_is_allocated_when_first_needed() {
    const COPY: usize = 65_536;
    let ed = EncoderDict::new(&train64k()).unwrap();
    let empty = EncoderDict::new(&[]).unwrap();
    let src = gen("json", 91, MAX_BLOCK_SIZE);
    let mut dst = vec![0u8; simdlz::compressed_buffer_len(MAX_BLOCK_SIZE)];
    let mut c = Compressor::new();
    // Neither a large block without a dictionary nor a small one with it.
    c.compress_block_into(&src, None, &mut dst).unwrap();
    let mem = c.memory_bytes();
    assert!(mem <= 125_802 + 4096, "without a dictionary: {mem}");
    for (n, dict) in [(MAX_BLOCK_SIZE, &empty), (16_384, &ed)] {
        let (r, k) = count(|| c.compress_block_into(&src[..n], Some(dict), &mut dst));
        r.unwrap();
        assert_eq!((k, c.memory_bytes()), (0, mem), "{n} B");
    }
    for want in [1, 0] {
        let (r, k) = count(|| c.compress_block_into(&src[..16_385], Some(&ed), &mut dst));
        r.unwrap();
        assert_eq!((k, c.memory_bytes()), (want, mem + COPY));
    }
    // `reserve` does not know whether a dictionary will be used, so it covers both.
    let mut small = Compressor::new();
    small.reserve(16_384).unwrap();
    let mut large = Compressor::new();
    large.reserve(16_385).unwrap();
    let grown = large.memory_bytes() - small.memory_bytes();
    assert!((COPY..COPY + 64).contains(&grown), "{grown}");
    // Also after a block of that size without a dictionary.
    let mut c = Compressor::new();
    c.compress_block_into(&src, None, &mut dst).unwrap();
    c.reserve(MAX_BLOCK_SIZE).unwrap();
    let (r, k) = count(|| c.compress_block_into(&src, Some(&ed), &mut dst));
    r.unwrap();
    assert_eq!(k, 0, "allocated {k} times after reserve (G6)");
}

#[test]
fn decompressor_after_reserve_does_not_allocate() {
    for n in [4096usize, MAX_BLOCK_SIZE] {
        let bs = blocks(n, &[], None);
        for isa in isas() {
            let mut d = Decompressor::with_isa(isa).unwrap();
            d.reserve(n).unwrap();
            let mem = d.memory_bytes();
            let mut dst = vec![0u8; n];
            let mut padded = vec![0u8; simdlz::decompressed_buffer_len(n)];
            for (i, (b, e)) in bs.iter().enumerate() {
                let (r, k) = count(|| d.decompress_block_into(b, e.len(), &mut dst[..e.len()]));
                r.unwrap_or_else(|err| panic!("block {i}: {err:?}"));
                assert!(dst[..e.len()] == e[..]);
                assert_eq!(k, 0, "block {i} ({} B, {isa:?}, reserve {n}): decompress_block_into allocated {k} times (G6)", e.len());
                // The fast path (a dst of decompressed_buffer_len) does not allocate either.
                let cap = simdlz::decompressed_buffer_len(e.len());
                let (r, k) = count(|| d.decompress_block_into(b, e.len(), &mut padded[..cap]));
                assert_eq!(r, Ok(e.len()), "block {i}: padded dst");
                assert!(padded[..e.len()] == e[..]);
                assert_eq!(k, 0, "block {i} ({} B, {isa:?}, reserve {n}): decompress_block_into into decompressed_buffer_len allocated {k} times (G6)", e.len());
                // append into a Vec with room for raw_len and the crate's own working room is
                // allowed to grow it: only correctness here.
                let mut out = Vec::new();
                d.decompress_block_append(b, e.len(), &mut out).unwrap();
                assert!(out == *e);
            }
            assert_eq!(
                d.memory_bytes(),
                mem,
                "memory_bytes changed within reserve({n})"
            );
        }
    }
}

#[test]
fn dict_decompressor_after_reserve_does_not_allocate() {
    let t = train64k();
    let ed = EncoderDict::new(&t).unwrap();
    let dict = Dict::new(&t).unwrap();
    let smaller = Dict::new(&t[..30_000]).unwrap();
    for n in [4096usize, MAX_BLOCK_SIZE] {
        let bs = blocks(n, &t, Some(&ed));
        for isa in isas() {
            let mut dd = DictDecompressor::with_isa(&dict, isa).unwrap();
            dd.reserve(n).unwrap();
            let mem = dd.memory_bytes();
            let mut dst = vec![0u8; n];
            let mut padded = vec![0u8; simdlz::decompressed_buffer_len(n)];
            for (i, (b, e)) in bs.iter().enumerate() {
                let (r, k) = count(|| {
                    dd.decompress_block_into(b, e.len(), &mut dst[..e.len()])
                        .map(|_| ())
                });
                r.unwrap_or_else(|err| panic!("block {i}: {err:?}"));
                assert_eq!(k, 0, "block {i} ({} B, {isa:?}, reserve {n}): decompress_block_into allocated {k} times (G6)", e.len());
                let cap = simdlz::decompressed_buffer_len(e.len());
                let (r, k) = count(|| dd.decompress_block_into(b, e.len(), &mut padded[..cap]));
                assert_eq!(r, Ok(e.len()), "block {i}: padded dst");
                assert!(padded[..e.len()] == e[..]);
                assert_eq!(k, 0, "block {i} ({} B, {isa:?}, reserve {n}): decompress_block_into into decompressed_buffer_len allocated {k} times (G6)", e.len());
                let (r, k) = count(|| dd.decompress_block_ref(b, e.len()).map(|s| s == &e[..]));
                assert_eq!(r, Ok(true));
                assert_eq!(
                    k, 0,
                    "block {i} ({isa:?}): decompress_block_ref allocated {k} times (G6)"
                );
            }
            assert_eq!(dd.memory_bytes(), mem);
            // rebind: one copy of the dictionary, no allocation when the buffer holds it.
            let (_, k) = count(|| dd.rebind(&smaller));
            assert_eq!(k, 0, "rebind to a smaller dictionary allocated {k} times");
            let (_, k) = count(|| dd.rebind(&dict));
            assert_eq!(
                k, 0,
                "rebind back to the reserved dictionary allocated {k} times"
            );
        }
    }
}

/// Without reserve: buffers grow to the largest raw_len seen (DESIGN.md §6), then stop.
#[test]
fn grow_only_after_the_largest_block_seen() {
    let bs = blocks(MAX_BLOCK_SIZE, &[], None);
    let mut d = Decompressor::new();
    let mut dst = vec![0u8; MAX_BLOCK_SIZE];
    for (b, e) in &bs {
        d.decompress_block_into(b, e.len(), &mut dst[..e.len()])
            .unwrap();
    }
    for (i, (b, e)) in bs.iter().enumerate() {
        let (_, k) = count(|| d.decompress_block_into(b, e.len(), &mut dst[..e.len()]));
        assert_eq!(
            k, 0,
            "block {i}: allocated {k} times after a larger block of the same kind was seen"
        );
    }
}

#[test]
fn memory_bytes_covers_the_heap_held() {
    // Each object: live heap delta of building it (and reserving) <= memory_bytes() + 1 KiB.
    let t = train64k();
    let base = live();
    let mut c = Compressor::new();
    c.reserve(4096).unwrap();
    let held = live() - base;
    assert!(
        held <= c.memory_bytes() as i64 + 1024,
        "Compressor holds {held} B, reports {}",
        c.memory_bytes()
    );

    let base = live();
    let mut d = Decompressor::new();
    d.reserve(4096).unwrap();
    let held = live() - base;
    assert!(
        held <= d.memory_bytes() as i64 + 1024,
        "Decompressor holds {held} B, reports {}",
        d.memory_bytes()
    );

    let base = live();
    let dict = Dict::new(&t).unwrap();
    let held = live() - base;
    assert!(
        held <= dict.memory_bytes() as i64 + 1024 && dict.memory_bytes() >= t.len(),
        "Dict holds {held} B, reports {}",
        dict.memory_bytes()
    );

    let base = live();
    let ed = EncoderDict::new(&t).unwrap();
    let held = live() - base;
    assert!(
        held <= ed.memory_bytes() as i64 + 1024,
        "EncoderDict holds {held} B, reports {}",
        ed.memory_bytes()
    );

    let base = live();
    let mut dd = DictDecompressor::new(&dict);
    dd.reserve(4096).unwrap();
    let held = live() - base;
    assert!(
        held <= dd.memory_bytes() as i64 + 1024,
        "DictDecompressor holds {held} B, reports {}",
        dd.memory_bytes()
    );
}

#[test]
fn memory_is_bounded_as_designed() {
    let t = train64k();
    // DESIGN.md §6: EncoderDict 131,135 B for a 65,535 B dictionary (bytes + slack + 2^14 x 4 B).
    let ed = EncoderDict::new(&t).unwrap();
    assert!(
        ed.memory_bytes() >= MAX_DICT_SIZE && ed.memory_bytes() <= 131_135 + 4096,
        "EncoderDict: {}",
        ed.memory_bytes()
    );
    let s = common::inputs::training_samples(common::inputs::TRAIN_SEED);
    let refs: Vec<&[u8]> = s.iter().map(|v| &v[..]).collect();
    let er = simdlz::train_encoder_dictionary(&refs, MAX_DICT_SIZE).unwrap();
    assert!(
        er.memory_bytes() <= 131_135 + 4096,
        "replay EncoderDict: {}",
        er.memory_bytes()
    );
    // Dict: the bytes.
    let d = Dict::new(&t).unwrap();
    assert!(
        d.memory_bytes() >= t.len() && d.memory_bytes() <= t.len() + 4096,
        "Dict: {}",
        d.memory_bytes()
    );
    // Compressor: 15,210 B at 4 KiB blocks (8 KiB of it the hash table), 191,338 B at 64 KiB
    // (16 KiB, and 64 KiB for the working copy of a dictionary's index).
    let mut c = Compressor::new();
    c.reserve(4096).unwrap();
    assert!(
        c.memory_bytes() <= 15_210 + 512,
        "Compressor at 4 KiB: {}",
        c.memory_bytes()
    );
    c.reserve(MAX_BLOCK_SIZE).unwrap();
    assert!(
        c.memory_bytes() <= 191_338 + 4096,
        "Compressor at 64 KiB: {}",
        c.memory_bytes()
    );
    // Decompressor: 0 until the first RLE block or `reserve`; then raw_len + 160 B.
    assert!(
        Decompressor::new().memory_bytes() <= 1024,
        "Decompressor::new: {}",
        Decompressor::new().memory_bytes()
    );
    let mut dec = Decompressor::new();
    dec.reserve(4096).unwrap();
    assert!(
        dec.memory_bytes() <= 4096 + 512,
        "Decompressor at 4 KiB: {}",
        dec.memory_bytes()
    );
    // DictDecompressor: 74,207 B at 4 KiB blocks with a 65,535 B dictionary, RLE buffer included.
    let mut dd = DictDecompressor::new(&d);
    dd.reserve(4096).unwrap();
    assert!(
        dd.memory_bytes() >= t.len() + 4096 && dd.memory_bytes() <= 74_207 + 512,
        "DictDecompressor at 4 KiB: {}",
        dd.memory_bytes()
    );
    // Scratch is bounded by MAX_BLOCK_SIZE whatever the history.
    let mut dd = DictDecompressor::new(&d);
    for kind in KINDS {
        let src = gen(kind, 81, MAX_BLOCK_SIZE);
        let b = encode_all(&mut Compressor::new(), &src, Some(&ed), "bound");
        dd.decompress_block_ref(&b, src.len()).unwrap();
    }
    assert!(
        dd.memory_bytes() <= t.len() + 2 * MAX_BLOCK_SIZE + 16 * 1024,
        "DictDecompressor at 64 KiB: {}",
        dd.memory_bytes()
    );
}

/// Allocations and reallocations of at least `at` bytes made by `f` on this thread.
#[cfg(feature = "frame")]
fn count_big<T>(at: usize, f: impl FnOnce() -> T) -> (T, u64) {
    BIG_AT.with(|c| c.set(at));
    let b = BIG.with(|c| c.get());
    let v = f();
    let n = BIG.with(|c| c.get()) - b;
    BIG_AT.with(|c| c.set(usize::MAX));
    (v, n)
}

/// `frame::decompress` allocates its output once. Content sizes that are a multiple of the
/// block size and ones with a short last block, with and without a dictionary and a checksum: at
/// most one allocation (or reallocation) of `content_size` bytes or more, i.e. the output is not
/// reallocated on its last block. Every other allocation of the call (the block decoder's
/// scratch, at most 64 KiB + working room) is smaller than the content sizes used here.
#[cfg(feature = "frame")]
#[test]
fn frame_decode_allocates_the_output_once() {
    use simdlz::frame::{self, FrameOptions};
    let t = train64k();
    let ed = EncoderDict::new(&t).unwrap();
    let d = Dict::new(&t).unwrap();
    for n in [200_000usize, 4 * 65_536, 3 * 65_536 + 1, 300_001] {
        for (bs, ck) in [(65_536usize, true), (65_536, false), (4096, true)] {
            let src = gen("mixed", n as u64, n);
            let opts = FrameOptions::new().checksum(ck).block_size(bs).unwrap();
            for dict in [false, true] {
                let ctx = format!("{n} B, block size {bs}, checksum {ck}, dictionary {dict}");
                let f = if dict {
                    frame::compress(&src, Some(&ed), &opts)
                } else {
                    frame::compress(&src, None, &opts)
                }
                .unwrap();
                let (out, big) = count_big(n, || {
                    frame::decompress(&f, if dict { Some(&d) } else { None }, n)
                });
                assert!(out.as_deref() == Ok(&src[..]), "{ctx}: round trip");
                assert!(
                    big <= 1,
                    "{ctx}: {big} allocations of >= {n} bytes: the output was reallocated"
                );
            }
        }
    }
}
