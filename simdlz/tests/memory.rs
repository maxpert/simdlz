//! G6 (DESIGN.md §3, §6): memory is reported and bounded. Each object reports
//! `memory_bytes()`, which covers the heap it holds; after `reserve(n)`, calls with
//! `raw_len <= n` do not allocate (`append` excepted, and the first block with a dictionary). The bounds come from DESIGN.md §6's table
//! (measured reference sizes) with slack.
//!
//! This binary counts allocations with a `GlobalAlloc` that forwards to `System`; counters are
//! per thread, so parallel tests do not disturb each other.
//!
//! Feature `frame`: decoding a frame allocates its output once; the last
//! block does not reallocate it, and sizes that a frame only claims cost nothing (`--features frame`).
//! A stream needs memory for one block, whatever its length and whatever it claims.

mod common;

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

use common::api::{encode_all, isas};
use common::golden::train64k;
use common::inputs::{gen, KINDS};
use common::vectors::{self, Expect};
use simdlz::{
    Compressor, Decompressor, Dict, DictDecompressor, EncoderDict, MultiDictDecompressor,
    MAX_BLOCK_SIZE, MAX_BLOCK_SIZE_WITH_DICT, MAX_DICT_SIZE,
};

struct Counting;

thread_local! {
    static ALLOCS: Cell<u64> = const { Cell::new(0) };
    static LIVE: Cell<i64> = const { Cell::new(0) };
    /// The largest `LIVE` since it was last set.
    static PEAK: Cell<i64> = const { Cell::new(0) };
    /// Allocations and reallocations of at least `BIG_AT` bytes.
    static BIG: Cell<u64> = const { Cell::new(0) };
    static BIG_AT: Cell<usize> = const { Cell::new(usize::MAX) };
}

fn note(allocs: u64, live: i64) {
    let _ = ALLOCS.try_with(|c| c.set(c.get() + allocs));
    let _ = LIVE.try_with(|c| {
        c.set(c.get() + live);
        let _ = PEAK.try_with(|p| p.set(p.get().max(c.get())));
    });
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

/// Blocks of every shape up to `max` bytes: raw, narrow and wide (D1 and encoded).
fn blocks(max: usize, dict: &[u8], ed: Option<&EncoderDict>) -> Vec<(Vec<u8>, Vec<u8>)> {
    let mut v = Vec::new();
    let mut c = Compressor::new();
    for kind in KINDS {
        for n in [1usize, 33, 4096, 30_000, 65_536, 65_537, MAX_BLOCK_SIZE] {
            if n <= max && (dict.is_empty() || n <= MAX_BLOCK_SIZE_WITH_DICT) {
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
    v
}

#[test]
fn compressor_after_reserve_does_not_allocate() {
    let ed = EncoderDict::new(&train64k()).unwrap();
    for n in [4096usize, MAX_BLOCK_SIZE] {
        for isa in isas() {
            let mut c = Compressor::with_isa(isa).unwrap();
            c.reserve(n).unwrap();
            let mut dst = vec![0u8; simdlz::max_compressed_len(n)];
            // The first block with a dictionary, of any size, allocates for all of them.
            c.compress_block_into(b"x", Some(&ed), &mut dst).unwrap();
            let mem = c.memory_bytes();
            let mut direct = vec![0u8; simdlz::compressed_buffer_len(n)];
            let mut small = vec![0u8; simdlz::max_compressed_len(n)];
            for kind in KINDS {
                for m in [1usize, 33, n / 4 + 1, n / 2, n] {
                    let src = gen(kind, 71, m);
                    for dict in [None, Some(&ed)] {
                        if dict.is_some() && m > MAX_BLOCK_SIZE_WITH_DICT {
                            continue;
                        }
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

/// A larger block than reserved does not make the memory for small destinations too small for the blocks
/// that are reserved. Only a larger one for such a destination needs more.
#[test]
fn a_larger_block_does_not_undo_what_is_reserved() {
    let src = gen("random", 5, 4096);
    let mut dst = [0; 4096];
    for isa in isas() {
        let mut c = Compressor::with_isa(isa).unwrap();
        c.reserve(100).unwrap();
        c.compress_block_append(&src, None, &mut Vec::new())
            .unwrap();
        let mem = c.memory_bytes();
        for n in [100, 1, 100] {
            let (r, k) = count(|| c.compress_block_into(&src[..n], None, &mut dst[..n]));
            assert_eq!((r, k), (Ok(n), 0), "{isa:?}");
        }
        assert_eq!(c.memory_bytes(), mem, "{isa:?}");
        // At once for the largest block so far.
        for (n, want) in [(101, 1), (4096, 0)] {
            let (r, k) = count(|| c.compress_block_into(&src[..n], None, &mut dst[..n]));
            assert_eq!((r, k), (Ok(n), want), "{isa:?}");
        }
        assert_eq!(c.memory_bytes(), mem + 4096 - 100, "{isa:?}");
    }
}

/// Memory for a dictionary: none until a block uses one, then larger tables, whatever the dictionary is.
#[test]
fn memory_for_a_dictionary_is_allocated_when_first_needed() {
    const MOST: usize = MAX_BLOCK_SIZE_WITH_DICT;
    let t = train64k();
    let ed = EncoderDict::new(&t).unwrap();
    let short = EncoderDict::new(&t[..1000]).unwrap();
    let empty = EncoderDict::new(&[]).unwrap();
    let src = gen("json", 91, MOST);
    let mut dst = vec![0u8; simdlz::compressed_buffer_len(MOST)];
    let mut c = Compressor::new();
    c.reserve(4096).unwrap();
    let mem = c.memory_bytes();
    let mut run = |c: &mut Compressor, n: usize, d: Option<&EncoderDict>| {
        let (r, k) = count(|| c.compress_block_into(&src[..n], d, &mut dst));
        r.unwrap();
        (k, c.memory_bytes())
    };
    assert_eq!(run(&mut c, 4096, None), (0, mem));
    assert_eq!(run(&mut c, 4096, Some(&empty)), (0, mem));
    // A table that grows from 8 to 16 KiB.
    let first = mem + 8192;
    assert_eq!(run(&mut c, 1025, Some(&short)), (1, first));
    // For blocks of up to 1 KiB another table of 16 KiB and the 4 KiB that they need to restore it.
    let small = first + 16_384 + 4096;
    assert_eq!(run(&mut c, 1024, Some(&short)), (2, small));
    // No allocation to change between dictionaries or to go on without one.
    for d in [Some(&short), Some(&ed), None, Some(&empty), Some(&short)] {
        for n in [4096, 1024] {
            assert_eq!(run(&mut c, n, d), (0, small));
        }
    }
    // Larger blocks: first the room for the tokens of any block, then the table.
    let (_, plain) = run(&mut c, MOST, None);
    let (k, full) = run(&mut c, MOST, Some(&ed));
    assert_eq!((k, full), (1, plain + 16_384));
    for n in [1, 4096, 16_383, 16_384, MOST] {
        for d in [None, Some(&ed), Some(&short)] {
            assert_eq!(run(&mut c, n, d), (0, full), "{n} B");
        }
    }
}

/// If no block is longer than 1 KiB, the first table is not made larger for a dictionary.
#[test]
fn small_blocks_need_one_table_with_a_dictionary() {
    let ed = EncoderDict::new(&train64k()).unwrap();
    let mut dst = vec![0u8; simdlz::compressed_buffer_len(1024)];
    let mut c = Compressor::new();
    c.reserve(1024).unwrap();
    let mem = c.memory_bytes() + 16_384 + 4096;
    for n in [1, 1024] {
        let src = gen("json", 94, n);
        c.compress_block_into(&src, Some(&ed), &mut dst).unwrap();
        assert_eq!(c.memory_bytes(), mem, "{n} B");
    }
}

/// A compressor has no copy of the dictionary, however the blocks grow.
#[test]
fn compressor_holds_no_dictionary() {
    let ed = EncoderDict::new(&train64k()).unwrap();
    let src = gen("json", 92, 5000);
    let mut dst = vec![0u8; simdlz::compressed_buffer_len(src.len())];
    let mut c = Compressor::new();
    let big = |f: &mut dyn FnMut()| {
        BIG_AT.with(|b| b.set(MAX_DICT_SIZE));
        let before = BIG.with(|b| b.get());
        f();
        BIG_AT.with(|b| b.set(usize::MAX));
        BIG.with(|b| b.get()) - before
    };
    let k = big(&mut || {
        for n in 4000..=5000 {
            c.compress_block_into(&src[..n], Some(&ed), &mut dst)
                .unwrap();
        }
    });
    assert_eq!(k, 0);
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
    for n in [4096usize, MAX_BLOCK_SIZE_WITH_DICT] {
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

/// One block and its working room, whatever the dictionaries are, and no allocation to change them.
#[test]
fn multi_dict_decompressor_holds_no_dictionary() {
    let t = train64k();
    for isa in isas() {
        let mut m = MultiDictDecompressor::with_isa(isa).unwrap();
        assert_eq!(m.memory_bytes(), 0);
        for n in [4096usize, MAX_BLOCK_SIZE_WITH_DICT] {
            let base = live() - m.memory_bytes() as i64;
            m.reserve(n).unwrap();
            let mem = m.memory_bytes();
            assert_eq!(live() - base, mem as i64);
            assert!((n..=n + 512).contains(&mem), "{mem} bytes for {n}");
            m.reserve(n / 2).unwrap();
            for len in [t.len(), 0, 1000, 5, t.len()] {
                let dict = Dict::new(&t[..len]).unwrap();
                let ed = EncoderDict::new(&t[..len]).unwrap();
                let mut dst = vec![0u8; n];
                for (b, e) in blocks(n, &t[..len], Some(&ed)) {
                    let (r, k) =
                        count(|| m.decompress_block_ref(&b, e.len(), &dict).map(|s| s == e));
                    assert_eq!((r, k), (Ok(true), 0));
                    let (r, k) = count(|| m.decompress_block_into(&b, e.len(), &dict, &mut dst));
                    assert_eq!((r, k), (Ok(e.len()), 0));
                }
            }
            assert_eq!(m.memory_bytes(), mem);
        }
        // It grows with the blocks if nothing was reserved.
        let mut m = MultiDictDecompressor::with_isa(isa).unwrap();
        let dict = Dict::new(&t).unwrap();
        let (_, k) = count(|| m.decompress_block_ref(&[1; 9], 9, &dict).map(<[u8]>::len));
        assert_eq!(k, 1);
        let (_, k) = count(|| m.decompress_block_ref(&[1; 8], 8, &dict).map(<[u8]>::len));
        assert_eq!(k, 0);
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
    // DESIGN.md §6: the bytes, 2^13 + 2^14 slots of 2 B, the identity (two words), and 32 B behind
    // the bytes, so that a compare need not look where they end.
    const INDEXES: usize = (8192 + 16_384) * 2 + 2 * size_of::<usize>() + 32;
    let ed = EncoderDict::new(&t).unwrap();
    assert_eq!(ed.memory_bytes(), MAX_DICT_SIZE + INDEXES);
    let reloaded = EncoderDict::from_bytes(&ed.to_bytes()).unwrap();
    assert_eq!(reloaded.memory_bytes(), ed.memory_bytes());
    let s = common::inputs::training_samples(common::inputs::TRAIN_SEED);
    let refs: Vec<&[u8]> = s.iter().map(|v| &v[..]).collect();
    let er = simdlz::train_encoder_dictionary(&refs, MAX_DICT_SIZE).unwrap();
    assert_eq!(er.memory_bytes(), er.as_bytes().len() + INDEXES);
    // Dict: the bytes.
    let d = Dict::new(&t).unwrap();
    assert!(
        d.memory_bytes() >= t.len() && d.memory_bytes() <= t.len() + 4096,
        "Dict: {}",
        d.memory_bytes()
    );
    // Compressor: a table and room for tokens; a dictionary makes the table larger. No growth after the
    // first block of a kind.
    for (n, plain, with_dict) in [
        (4096usize, 9744usize, 17_936usize),
        (MAX_BLOCK_SIZE_WITH_DICT, 40_976, 57_360),
    ] {
        let src = gen("json", 93, n);
        let mut dst = vec![0u8; simdlz::compressed_buffer_len(n)];
        let mut c = Compressor::new();
        c.compress_block_into(&src, None, &mut dst).unwrap();
        assert_eq!(c.memory_bytes(), plain, "{n} B blocks");
        // And one block for destinations without working room.
        c.reserve(n).unwrap();
        let reserved = c.memory_bytes();
        assert_eq!(reserved, plain + n + 16, "{n} B blocks");
        c.compress_block_into(&src, None, &mut dst).unwrap();
        assert_eq!(c.memory_bytes(), reserved, "{n} B blocks");
        c.compress_block_into(&src, Some(&ed), &mut dst).unwrap();
        let held = c.memory_bytes();
        assert_eq!(held, with_dict + n + 16, "{n} B blocks, dictionary");
        c.compress_block_into(&src, None, &mut dst).unwrap();
        c.compress_block_into(&src, Some(&ed), &mut dst).unwrap();
        assert_eq!(c.memory_bytes(), held, "{n} B blocks, dictionary");
    }
    // A longer block takes what one of 65,536 bytes does.
    let src = gen("json", 93, MAX_BLOCK_SIZE);
    let mut c = Compressor::new();
    let mut dst = vec![0u8; simdlz::compressed_buffer_len(src.len())];
    let (r, most) = peak(|| c.compress_block_into(&src, None, &mut dst));
    assert_eq!((c.memory_bytes(), most), (40_976, 40_976));
    let n = r.unwrap();
    c.compress_block_into(&src, None, &mut dst[..n]).unwrap();
    assert_eq!(c.memory_bytes(), 40_976 + 65_552);
    c.reserve(MAX_BLOCK_SIZE).unwrap();
    assert_eq!(c.memory_bytes(), 40_976 + 65_552);
    let mut dec = Decompressor::new();
    let mut back = vec![0; src.len()];
    let (_, k) = count(|| {
        dec.decompress_block_into(&dst[..n], src.len(), &mut back)
            .unwrap()
    });
    assert!(k == 0 && back == src);
    // Decompressor: at most a buffer for one block.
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
    // DictDecompressor: 74,207 B at 4 KiB blocks with a 65,535 B dictionary at most.
    let mut dd = DictDecompressor::new(&d);
    dd.reserve(4096).unwrap();
    assert!(
        dd.memory_bytes() >= t.len() + 4096 && dd.memory_bytes() <= 74_207 + 512,
        "DictDecompressor at 4 KiB: {}",
        dd.memory_bytes()
    );
    // Scratch is bounded by MAX_BLOCK_SIZE_WITH_DICT whatever the history.
    let mut dd = DictDecompressor::new(&d);
    for kind in KINDS {
        let src = gen(kind, 81, MAX_BLOCK_SIZE_WITH_DICT);
        let b = encode_all(&mut Compressor::new(), &src, Some(&ed), "bound");
        dd.decompress_block_ref(&b, src.len()).unwrap();
    }
    assert!(
        dd.memory_bytes() <= t.len() + 2 * MAX_BLOCK_SIZE_WITH_DICT + 16 * 1024,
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
/// reallocated on its last block. If the frame stores the size, there is no other allocation: the
/// blocks go straight to the output, and the dictionary is read where it is.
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
                let dict = dict.then_some(&d);
                let (_, most) = peak(|| frame::decompress(&f, dict, n).unwrap());
                let (_, all) = count(|| frame::decompress(&f, dict, n).unwrap());
                let room = simdlz::decompressed_buffer_len(n);
                assert_eq!((all, most), (1, room), "{ctx}: allocations and bytes");
            }
        }
    }
}

/// What a frame claims costs no memory: the caller's limit is checked before the first allocation,
/// and a size within the limit is not believed until the input holds that much.
#[cfg(feature = "frame")]
#[test]
fn frames_do_not_allocate_what_they_only_claim() {
    use common::frame::{self as model, Header, Record, TRAILER};
    use simdlz::{frame, Error};
    const MIB: usize = 1 << 20;
    let t = train64k();
    let d = Dict::new(&t).unwrap();
    let block = Record::full(encode_all(
        &mut Compressor::new(),
        &vec![0; MAX_BLOCK_SIZE_WITH_DICT],
        None,
        "zeros",
    ));
    let big = Header::new(MAX_BLOCK_SIZE_WITH_DICT, true);

    // Over the limit: nothing is allocated.
    for (h, dict) in [(big.clone(), None), (big.clone().dict(&t), Some(&d))] {
        for claim in [1001, 1 << 40, u64::MAX] {
            let f = h.clone().size(claim).bytes();
            let (r, n) = count(|| frame::decompress(&f, dict, 1000));
            let ctx = format!("{claim} B, dictionary {}", dict.is_some());
            assert_eq!(r, Err(Error::LimitExceeded), "{ctx}");
            assert_eq!(n, 0, "{ctx}: allocations before the limit was checked");
        }
    }
    // An unknown size: decoding stops at the limit, not at the end of the input.
    let mut rs = vec![block; 100];
    rs.push(Record::end());
    let f = model::write(&big, &rs);
    let (r, n) = count_big(MIB, || {
        frame::decompress(&f, None, 2 * MAX_BLOCK_SIZE_WITH_DICT)
    });
    assert_eq!(r, Err(Error::LimitExceeded), "100 blocks, limit 2");
    assert_eq!(n, 0, "100 blocks, limit 2: allocations of 1 MiB or more");

    // Within the limit: a few bytes that claim a lot, and end.
    for claim in [1 << 30, 1 << 40, i64::MAX as u64, u64::MAX] {
        for checks in [false, true] {
            let h = Header::new(MAX_BLOCK_SIZE_WITH_DICT, checks).size(claim);
            for f in [h.bytes(), model::write(&h, &rs[..1])] {
                let (r, n) = count_big(MIB, || frame::decompress(&f, None, usize::MAX));
                // More than any allocation can hold may be refused for that.
                let ok = r == Err(Error::LimitExceeded) && claim > isize::MAX as u64 / 2
                    || r.as_ref().is_err_and(|e| format!("{e:?}") == "Truncated");
                assert!(ok, "{claim} B claimed: {:?}", r.map(|b| b.len()));
                assert_eq!(n, 0, "{claim} B claimed: allocations of 1 MiB or more");
            }
        }
    }
    let h = Header::new(256, true).flag(TRAILER);
    let mut f = model::write(&h, &[Record::end()]);
    f.extend(model::trailer_head(&h, 0, u32::MAX));
    let (r, n) = count_big(MIB, || frame::decompress(&f, None, usize::MAX));
    let r = r.map_err(|e| format!("{e:?}"));
    assert_eq!(r, Err("Truncated".to_string()), "trailer of 4 GiB");
    assert_eq!(n, 0, "trailer of 4 GiB: allocations of 1 MiB or more");
}

/// Without a content size, the output grows in steps that at least double it, but never past the
/// caller's limit and the working room of the decoder.
#[cfg(feature = "frame")]
#[test]
fn an_unknown_size_grows_the_output_up_to_the_limit() {
    use common::frame::{self as model, Header, Record};
    use simdlz::frame;
    let t = train64k();
    let d = Dict::new(&t).unwrap();
    let ed = EncoderDict::new(&t).unwrap();
    let room = simdlz::decompressed_buffer_len(0);
    // 293 KiB: the doubled capacities from one block on are 256 and 512 KiB, or nearly so.
    let n = 300_000;
    let src = gen("text", 12, n);
    for bs in [256usize, 65_536] {
        for (ed, dict) in [(None, None), (Some(&ed), Some(&d))] {
            let mut c = Compressor::new();
            let mut rs: Vec<Record> = src
                .chunks(bs)
                .map(|b| Record::short(encode_all(&mut c, b, ed, "chunk"), b.len()))
                .collect();
            rs.push(Record::end());
            let mut h = Header::new(bs, true);
            if dict.is_some() {
                h = h.dict(&t);
            }
            let f = model::write(&h, &rs);
            let ctx = format!("block size {bs}, dictionary {}", dict.is_some());
            let (out, big) = count_big(n + room + 1, || frame::decompress(&f, dict, n));
            assert!(out.as_deref() == Ok(&src[..]), "{ctx}: content");
            assert_eq!(big, 0, "{ctx}: allocations over the limit");
            // From 256 bytes to 300,000 the size doubles 11 times. A few more are the decoder's.
            let (_, all) = count(|| frame::decompress(&f, dict, n));
            assert!(all <= 16, "{ctx}: {all} allocations");
        }
    }
}

/// The first reservation for a content size is at most 32 times the input that is left, and at most
/// the caller's limit, each with the working room of the decoder.
#[cfg(feature = "frame")]
#[test]
fn a_claimed_size_reserves_at_most_what_the_input_can_hold() {
    use common::frame::{Header, Record};
    use simdlz::{frame, Error};
    let room = simdlz::decompressed_buffer_len(0);
    let block = Record::full(vec![7; 256]);
    for claim in [1 << 20, 1 << 30, 1 << 40] {
        let head = Header::new(256, true).size(claim).bytes();
        // The start of a record whose block is missing.
        for left in [0usize, 3, 4, 100] {
            let mut f = head.clone();
            f.extend(&block.word.to_le_bytes()[..3]);
            f.resize(head.len() + 3 + 100, 7);
            f.truncate(head.len() + left);
            let (r, n) = count_big(32 * left + room + 1, || {
                frame::decompress(&f, None, usize::MAX)
            });
            let ctx = format!("{claim} B claimed, {left} B left");
            // With 32-bit addresses, 1 TiB is over every limit.
            let fits = usize::try_from(claim).is_ok();
            let want = if fits {
                Error::Truncated
            } else {
                Error::LimitExceeded
            };
            assert_eq!(r, Err(want), "{ctx}");
            assert_eq!(n, 0, "{ctx}: allocations over 32 times the input");
        }
        // Input enough, but a lower limit: 1 MiB is the claim that it just allows.
        if claim == 1 << 20 {
            let mut f = head;
            f.extend(&block.word.to_le_bytes()[..3]);
            f.resize(200_000, 7);
            let (r, n) = count_big((1 << 20) + room + 1, || {
                frame::decompress(&f, None, 1 << 20)
            });
            assert_eq!(r, Err(Error::ChecksumMismatch));
            assert_eq!(n, 0, "allocations over the limit");
        }
    }
}

/// The most heap that `f` held at any time, above what was held before.
fn peak<T>(f: impl FnOnce() -> T) -> (T, usize) {
    let base = live();
    PEAK.with(|p| p.set(base));
    let v = f();
    (v, (PEAK.with(|p| p.get()) - base) as usize)
}

/// Writes `blocks` blocks of `bs` bytes to nowhere, in pieces, and reads them back from there.
#[cfg(feature = "frame")]
fn stream_through(
    e: &mut simdlz::frame::Encoder,
    d: &mut simdlz::frame::Decoder,
    src: &[u8],
    blocks: usize,
    piece: usize,
) {
    use simdlz::frame::Status;
    let mut packed = [0; 1000];
    let mut content = [0; 1500];
    let mut got = 0;
    let mut read = |mut part: &[u8]| {
        while !part.is_empty() {
            let p = d.decode(part, &mut content).unwrap();
            part = &part[p.read..];
            got += p.written;
        }
        while d.decode(&[], &mut content).unwrap().status == Status::NeedOutput {}
    };
    for _ in 0..blocks {
        for mut part in src.chunks(piece) {
            loop {
                let p = e.encode(part, &mut packed).unwrap();
                read(&packed[..p.written]);
                part = &part[p.read..];
                if p.status == Status::NeedInput {
                    break;
                }
            }
        }
    }
    loop {
        let p = e.finish(&mut packed).unwrap();
        read(&packed[..p.written]);
        if p.status == Status::Done {
            break;
        }
    }
    let _ = got;
    assert_eq!(d.finish(), Ok(()));
}

/// The heap that streams hold at any time is at most `max_memory`, for every block size, and about that
/// much for large blocks. The length of the content makes no difference, and a second frame allocates
/// nothing.
#[cfg(feature = "frame")]
#[test]
fn streams_use_the_memory_that_they_announce() {
    use simdlz::frame::{Decoder, Encoder, FrameOptions};
    let t = train64k();
    let (ed, dict) = (EncoderDict::new(&t).unwrap(), Dict::new(&t).unwrap());
    for bs in [256, 1024, 2048, 4096, 16_384, 65_536, 1 << 18, 1 << 20] {
        let o = FrameOptions::new().block_size(bs).unwrap();
        for with_dict in [false, true] {
            if with_dict && bs > 65_536 {
                continue;
            }
            let dict_len = if with_dict { t.len() } else { 0 };
            let (em, dm) = (Encoder::max_memory(bs, dict_len), Decoder::max_memory(bs));
            println!("blocks of {bs}, dictionary {with_dict}: encoder {em}, decoder {dm}");
            for kind in ["json", "random"] {
                let src = gen(kind, 5, bs);
                for blocks in [2, 40] {
                    let ctx = format!("{blocks} blocks of {bs}, {kind}, dictionary {with_dict}");
                    let ((mut e, mut d), most) = peak(|| {
                        let mut d = Decoder::new();
                        let e = if with_dict {
                            d.set_dict(&dict).unwrap();
                            Encoder::with_dict(&o, &ed).unwrap()
                        } else {
                            Encoder::new(&o)
                        };
                        d.set_max_block_size(bs);
                        (e, d)
                    });
                    assert_eq!(most, 0, "{ctx}: before the first input");
                    let (_, most) = peak(|| stream_through(&mut e, &mut d, &src, blocks, 777));
                    assert!(most <= em + dm, "{ctx}: {most} B, announced {}", em + dm);
                    assert_eq!(e.memory_bytes() + d.memory_bytes(), most, "{ctx}");
                    // Not used here with a dictionary: a table and a log for blocks of up to 1 KiB.
                    let more = if with_dict { 20 * 1024 } else { 0 };
                    // Blocks that fit in the caller's output need less.
                    if bs >= 2048 {
                        let short = em - e.memory_bytes();
                        assert!(
                            (more..more + 16).contains(&short),
                            "{ctx}: encoder {short} B less"
                        );
                        let short = dm - d.memory_bytes();
                        assert!(
                            kind != "random" || short < 16,
                            "{ctx}: decoder {short} B less"
                        );
                    }
                    e.reset();
                    d.reset();
                    let little = &src[..bs.min(1000)];
                    let (_, most) = peak(|| stream_through(&mut e, &mut d, little, 1, 777));
                    let held = e.memory_bytes();
                    assert!(held + d.memory_bytes() <= em + dm, "{ctx}: {most} B more");
                    assert!(
                        bs < 2048 || em - held < 16,
                        "{ctx}: a short block, {held} B"
                    );
                    e.reset();
                    d.reset();
                    let (_, n) = count(|| stream_through(&mut e, &mut d, &src, 3, 1001));
                    assert_eq!(n, 0, "{ctx}: allocations for another frame");
                }
            }
        }
    }
    // As documented.
    for (bs, dict_len, bytes) in [
        (256, 0, 2717),
        (4096, 0, 17_981),
        (65_536, 0, 172_093),
        (1 << 18, 0, 237_629),
        (1 << 20, 0, 237_629),
        (4096, 65_535, 46_653),
        (65_536, 65_535, 208_957),
    ] {
        assert_eq!(Encoder::max_memory(bs, dict_len), bytes);
    }
    for (bs, bytes) in [
        (4096, 8428),
        (65_536, 131_308),
        (1 << 18, 196_844),
        (1 << 20, 196_844),
    ] {
        assert_eq!(Decoder::max_memory(bs), bytes);
    }
    // Over the largest sizes nothing changes.
    let most = Encoder::max_memory(1 << 20, 65_535);
    assert_eq!(Encoder::max_memory(usize::MAX, usize::MAX), most);
    assert_eq!(
        Decoder::max_memory(usize::MAX),
        Decoder::max_memory(1 << 20)
    );
}

/// A `Reader` asks for some bytes behind a record. That needs no more than it announces, also behind the longest
/// record there is, if a trailer follows.
#[cfg(feature = "frame")]
#[test]
fn a_reader_with_a_trailer_stays_within_the_announced_memory() {
    use simdlz::frame::{self, Decoder, FrameOptions, Reader};
    use std::io::Read;
    for bs in [256, 4096, 65_536, 1 << 18, 1 << 20] {
        for parts in [1, 2] {
            for index in [false, true] {
                let src = gen("random", 7, parts * bs.min(65_536));
                let o = FrameOptions::new().block_size(bs).unwrap().index(index);
                let f = frame::compress(&src, None, &o).unwrap();
                let mut buf = [0; 100];
                let (n, most) = peak(|| {
                    let mut r = Reader::new(&f[..]);
                    let mut all = 0;
                    loop {
                        match r.read(&mut buf).unwrap() {
                            0 => return all,
                            n => all += n,
                        }
                    }
                });
                assert_eq!(n, src.len());
                let max = Decoder::max_memory(bs);
                let ctx = format!("{parts} parts, blocks of {bs}, index {index}");
                assert!(most <= max, "{ctx}: {most} B, announced {max}");
            }
        }
    }
}

/// Content of a few bytes does not need the memory for a long block. When more comes, the memory grows, and what
/// is there stays, also what was flushed. The old and the new memory are never there at once.
#[cfg(feature = "frame")]
#[test]
fn a_short_first_piece_takes_little_memory() {
    use simdlz::frame::{self, Encoder, FrameOptions, Status};
    let src = gen("text", 7, 200_000);
    let noise = gen("random", 7, 65_536);
    let mut out = vec![0; 300_000];
    for bs in [256, 8192, 65_536, 1 << 20] {
        let o = FrameOptions::new().block_size(bs).unwrap();
        for first in [7, 3000, 4096, 4097] {
            // With a frame before it that leaves all other memory in use.
            for before in [false, true] {
                let ctx = format!("{first} B, blocks of {bs}, {before}");
                let (n, most) = peak(|| {
                    let mut e = Encoder::new(&o);
                    if before {
                        // Not to `out`, so that the encoder needs memory for it.
                        let p = e.encode(&noise[..bs.min(65_536)], &mut []).unwrap();
                        assert_eq!(p.status, Status::NeedOutput, "{ctx}");
                        e.reset();
                    }
                    let held = e.memory_bytes();
                    let mut n = 0;
                    let mut put = |e: &mut Encoder, part: &[u8], flush| {
                        let p = e.encode(part, &mut out[n..]).unwrap();
                        assert_eq!(p.status, Status::NeedInput);
                        n += p.written;
                        if flush {
                            n += e.flush(&mut out[n..]).unwrap().written;
                        }
                        n
                    };
                    put(&mut e, &src[..first], false);
                    if first <= 4096 && bs > 4096 {
                        let more = e.memory_bytes() - held;
                        assert!(more <= 4096, "{ctx}: {more} B");
                    }
                    put(&mut e, &[], true);
                    let mut at = first;
                    for (i, len) in [1, 500, 1000, 3000, 9000, 70_000].into_iter().enumerate() {
                        put(&mut e, &src[at..at + len], i % 2 == 0);
                        at += len;
                    }
                    let n = put(&mut e, &src[at..], false);
                    n + e.finish(&mut out[n..]).unwrap().written
                });
                let max = Encoder::max_memory(bs, 0);
                assert!(most <= max, "{ctx}: {most} B, announced {max}");
                let back = frame::decompress(&out[..n], None, src.len()).unwrap();
                assert!(back == src, "{ctx}");
            }
        }
    }
}

/// The index of a stream takes `INDEX_MEMORY` more, for any length of content, also while it is written.
/// `compress` allocates its output once, and the table.
#[cfg(feature = "frame")]
#[test]
fn an_index_uses_the_memory_that_it_announces() {
    use simdlz::frame::{self, Encoder, FrameOptions, Status};
    let mut out = vec![0; 40_000];
    for (bs, blocks) in [(256, 2), (256, 100_000), (65_536, 6000), (1 << 20, 40)] {
        let o = FrameOptions::new().block_size(bs).unwrap().index(true);
        let src = vec![7; bs];
        for room in [100, 40_000] {
            let mut e = Encoder::new(&o);
            let mut write = |e: &mut Encoder, blocks: usize| {
                let mut size = 0;
                for _ in 0..blocks {
                    let mut part = &src[..];
                    loop {
                        let p = e.encode(part, &mut out[..room]).unwrap();
                        part = &part[p.read..];
                        size += p.written;
                        if p.status == Status::NeedInput {
                            break;
                        }
                    }
                }
                loop {
                    let p = e.finish(&mut out[..room]).unwrap();
                    size += p.written;
                    if p.status == Status::Done {
                        return size;
                    }
                }
            };
            let (_, most) = peak(|| write(&mut e, blocks));
            let max = Encoder::max_memory(bs, 0) + Encoder::INDEX_MEMORY;
            let ctx = format!("{blocks} blocks of {bs}, room for {room}: {most} B");
            assert!(most <= max, "{ctx}, announced {max}");
            assert_eq!(e.memory_bytes(), most, "{ctx}");
            e.reset();
            let (_, n) = count(|| write(&mut e, 3));
            assert_eq!(n, 0, "{ctx}: allocations for another frame");
        }
    }
    let src = gen("random", 1, 1 << 20);
    let o = FrameOptions::new().index(true);
    let (f, n) = count_big(1 << 20, || frame::compress(&src, None, &o).unwrap());
    assert_eq!(n, 1, "allocations of 1 MiB or more");
    drop(f);
}

/// What `Seekable` and `Cursor` say about their memory, and what they need while opening.
#[cfg(feature = "frame")]
#[test]
fn reading_at_any_position_uses_the_memory_that_it_announces() {
    use simdlz::frame::{self, FrameOptions, ReadAt, SeekOptions, Seekable};
    use std::io;
    struct NotInMemory<'a>(&'a [u8]);
    impl ReadAt for NotInMemory<'_> {
        fn size(&self) -> io::Result<u64> {
            self.0.size()
        }
        fn read_at(&self, buf: &mut [u8], at: u64) -> io::Result<usize> {
            self.0.read_at(buf, at)
        }
    }
    let src = gen("random", 5, 3 << 20);
    for bs in [256, 4096, 65_536, 1 << 20] {
        // Two parts of a block, and one record.
        let (held, record) = (bs.min(2 * 65_536), bs.min(65_536));
        let o = FrameOptions::new().block_size(bs).unwrap().index(true);
        let one = frame::compress(&src, None, &o).unwrap();
        let many = frame::compress(&src[..300], None, &o).unwrap().repeat(9000);
        for (f, frames) in [(&one, 1), (&many, 9000)] {
            for max_points in [16, 10_000, 1 << 18] {
                let so = SeekOptions::new().max_points(max_points);
                for scan in [false, true] {
                    let ctx = format!("blocks of {bs}, {frames} frames, {max_points}, scan {scan}");
                    let (s, most) = peak(|| match scan {
                        false => Seekable::open(NotInMemory(f), &so),
                        true => Seekable::scan(NotInMemory(f), &so),
                    });
                    // One window, and the points of one index.
                    let bound = |points: usize| 3 * (24 * points + 64 * frames) + 40_000;
                    let Ok(s) = s else {
                        assert!(frames > max_points / 2, "{ctx}");
                        assert!(most <= bound(max_points) + 1000, "{ctx}: {most} B");
                        continue;
                    };
                    let blocks = s.content_len() as usize / bs + frames;
                    let points = if scan {
                        blocks
                    } else {
                        blocks.min(48) + frames
                    };
                    let max = bound(points.min(max_points)) + 1000;
                    assert!(most <= max, "{ctx}: {most} B, expected {max}");
                    assert!(s.memory_bytes() <= max, "{ctx}");

                    let mut buf = vec![0; 100_000];
                    let (c, most) = peak(|| {
                        let mut c = s.cursor();
                        for i in 0..200 {
                            let at = i * 7919 * 131 % s.content_len();
                            c.read_at(&mut buf[..100], at).unwrap();
                            c.read_at(&mut buf, at).unwrap();
                        }
                        c
                    });
                    assert_eq!(c.memory_bytes(), most, "{ctx}");
                    let max = (held + 224) + (record + 13).max(32 * 1024);
                    assert!(most <= max, "{ctx}: {most} B in a cursor, expected {max}");
                }
            }
        }
        // In memory, only the block, or two parts of it.
        let s = Seekable::open(&one[..], &SeekOptions::new()).unwrap();
        let (_, most) = peak(|| s.cursor().read_at(&mut [0; 10], 100).unwrap());
        assert!(most <= held + 224, "{most} B");
    }
}

/// An index that claims many points or a long frame costs no more than the bytes that are there.
#[cfg(feature = "frame")]
#[test]
fn opening_allocates_nothing_for_claims() {
    use common::frame::{self as model, Header, Index, Record, TRAILER};
    use simdlz::frame::{SeekOptions, Seekable};
    let h = Header::new(256, true).flag(TRAILER);
    let f = model::write(&h, &[Record::last(vec![7; 9], 9)]);
    let last = u32::from_le_bytes(f[f.len() - 4..].try_into().unwrap());
    for (content, stored, others) in [
        (u64::MAX, f.len() as u64, 0),
        (1 << 40, f.len() as u64, 0),
        (9, u64::MAX, 0),
        (9, u64::MAX - 100, 200),
        (9, f.len() as u64, u64::MAX),
        (9, 0, f.len() as u64),
    ] {
        let index = Index {
            points: vec![],
            content,
            stored,
            others,
        };
        let f = [&f[..], &index.trailer(&h, 8, last)].concat();
        let (r, most) = peak(|| Seekable::open(&f[..], &SeekOptions::new()));
        assert!(most < 1000, "{content}, {stored}, {others}: {most} B");
        if let Ok(s) = r {
            // Only a wrong length of the content cannot be seen so far.
            assert_eq!((s.content_len(), stored), (content, f.len() as u64 - 52));
            let mut one = [0];
            assert!(s.cursor().read_at(&mut one, 0).is_err());
        }
    }
    // The footer claims 65,536 points, and as many bytes as the file has.
    let mut f = vec![0; 1 << 20];
    let at = f.len() - 40;
    f[at..at + 4].copy_from_slice(&(65_536u32).to_le_bytes());
    f[at + 28..at + 32].copy_from_slice(&(1u32 << 19).to_le_bytes());
    f[at + 36..].copy_from_slice(b"SDLX");
    let (r, most) = peak(|| Seekable::open(&f[..], &SeekOptions::new()).is_err());
    assert!(r && most < 1000, "{most} B");
}

/// The same bound for streams whose blocks grow slowly, through flushes, and for the wrappers, whose
/// inner reader gives a few bytes at a time.
#[cfg(feature = "frame")]
#[test]
fn growing_blocks_stay_within_the_announced_memory() {
    use simdlz::frame::{Decoder, Encoder, FrameOptions, Reader, Writer};
    use std::io::{self, Read, Write};
    struct Slow<'a>(&'a [u8]);
    impl Read for Slow<'_> {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            let n = buf.len().min(500);
            self.0.read(&mut buf[..n])
        }
    }
    let t = train64k();
    let (ed, dict) = (EncoderDict::new(&t).unwrap(), Dict::new(&t).unwrap());
    for bs in [256, 1024, 4096, 65_536, 1 << 18] {
        let src = gen("mixed", 5, bs);
        for with_dict in [false, true] {
            if with_dict && bs > 65_536 {
                continue;
            }
            let o = FrameOptions::new().block_size(bs).unwrap();
            let mut file = Vec::with_capacity(20 * bs);
            let mut e = Encoder::new(&o);
            let mut d = Decoder::new();
            if with_dict {
                e = Encoder::with_dict(&o, &ed).unwrap();
                d.set_dict(&dict).unwrap();
            }
            let (_, most) = peak(|| {
                let mut w = Writer::with_encoder(&mut file, e);
                for i in 1..=16 {
                    w.write_all(&src[..bs / 32 * i]).unwrap();
                    w.write_all(&src[..bs / 32 * i]).unwrap();
                    w.flush().unwrap();
                }
                w.finish().unwrap();
            });
            let max = Encoder::max_memory(bs, if with_dict { t.len() } else { 0 });
            assert!(most <= max, "blocks of {bs}: {most} B, announced {max}");
            let mut buf = [0; 100];
            let (n, most) = peak(|| {
                let mut r = Reader::with_decoder(Slow(&file), d);
                let mut all = 0;
                loop {
                    match r.read(&mut buf).unwrap() {
                        0 => return all,
                        n => all += n,
                    }
                }
            });
            assert_eq!(n, bs / 16 * (16 * 17 / 2));
            let max = Decoder::max_memory(bs);
            assert!(most <= max, "blocks of {bs}: {most} B, announced {max}");
        }
    }
}

/// Data of an application takes no more memory than its limits, for writing and for reading, and none if
/// nobody uses it.
#[cfg(feature = "frame")]
#[test]
fn user_data_uses_the_memory_that_it_announces() {
    use simdlz::frame::{Decoder, Encoder, FrameOptions, SeekOptions, Seekable, Status, UserData};
    let bs = 4096;
    let (tag, limit) = (0x1_0000, 100_000);
    let mut out = vec![0; 300_000];
    for (entries, len) in [(1, 99_984), (700, 100), (5000, 0)] {
        let o = FrameOptions::new().block_size(bs).unwrap();
        let o = o.user_data(limit);
        let data = vec![7; len];
        let mut e = Encoder::new(&o);
        let (n, most) = peak(|| {
            for _ in 0..entries {
                e.add_user_data(tag, &data).unwrap();
            }
            let p = e.finish(&mut out).unwrap();
            assert_eq!(p.status, Status::Done);
            p.written
        });
        let max = Encoder::max_memory(bs, 0) + limit;
        assert!(most <= max, "{entries} of {len}: {most} B, announced {max}");
        assert_eq!(e.memory_bytes(), most);
        let read = |d: &mut Decoder| {
            let mut buf = [0; 100];
            for part in out[..n].chunks(1000) {
                let mut part = part;
                while !part.is_empty() {
                    part = &part[d.decode(part, &mut buf).unwrap().read..];
                }
            }
        };
        let mut d = Decoder::new();
        let (_, most) = peak(|| read(&mut d));
        assert!(most <= 32, "{most} B for data that is skipped");
        let room = entries * (len + 132);
        let mut d = Decoder::new();
        let (_, most) = peak(|| {
            d.keep_user_data(&[tag], room);
            read(&mut d);
        });
        // A few bytes for the first entry and the list of tags.
        assert!(
            most <= room + 200,
            "{entries} of {len}: {most} B, announced {room}"
        );
        assert!(d.memory_bytes() <= most);
        let taken = std::iter::from_fn(|| d.take_user_data()).count();
        assert_eq!(taken, entries);
        let s = Seekable::scan(&out[..n], &SeekOptions::new()).unwrap();
        let (got, most) = peak(|| s.user_data(tag, room).unwrap());
        assert_eq!(got.len(), entries);
        // The list grows to twice its size, with the old one still there.
        let list = 3 * entries * size_of::<UserData>();
        assert!(
            most <= entries * (len + 4) + list + 200,
            "{entries} of {len}: {most} B"
        );
    }
}

/// To go on after damage takes no more memory than reading.
#[cfg(feature = "frame")]
#[test]
fn going_on_after_damage_needs_no_memory_of_its_own() {
    use simdlz::frame::{FrameOptions, ReadAt, SeekOptions, Seekable};
    use std::io::{self, Read};
    struct Far<'a>(&'a [u8]);
    impl ReadAt for Far<'_> {
        fn size(&self) -> io::Result<u64> {
            self.0.size()
        }
        fn read_at(&self, buf: &mut [u8], at: u64) -> io::Result<usize> {
            self.0.read_at(buf, at)
        }
    }
    fn check<S: ReadAt>(source: S, max: usize, damaged: usize) {
        let s = Seekable::open(source, &SeekOptions::new()).unwrap();
        let (mut c, mut buf) = (s.cursor(), vec![0; 1000]);
        let (gaps, most) = peak(|| {
            let mut gaps = 0;
            loop {
                match c.read(&mut buf) {
                    Ok(0) => return gaps,
                    Ok(_) => {}
                    Err(_) => gaps += c.skip_damage().unwrap().is_some() as usize,
                }
            }
        });
        assert!(
            // The error values take a few bytes too.
            gaps >= damaged && most <= max + 200,
            "{gaps} gaps, {most} B, expected {max}"
        );
        assert_eq!(c.memory_bytes(), max);
    }
    for bs in [256, 65_536, 1 << 20] {
        let (held, record) = (bs.min(2 * 65_536), bs.min(65_536));
        let src = gen("random", 6, 3 << 20);
        let o = FrameOptions::new().block_size(bs).unwrap().index(true);
        let mut f = simdlz::frame::compress(&src, None, &o).unwrap();
        let n = f.len();
        for at in 1..10 {
            f[at * n / 10..][..(at * bs / 3).min(200_000)].fill(4);
        }
        // Damage costs the rest of its block, and of the largest ones there are only three.
        let damaged = if bs > 65_536 { 2 } else { 8 };
        check(&f[..], held + 224, damaged);
        let far = held + 224 + (record + 13).max(32 * 1024);
        check(Far(&f), far, damaged);
    }
}

/// A frame with larger blocks than the caller allows is refused at its header, with no memory.
#[cfg(feature = "frame")]
#[test]
fn larger_blocks_than_allowed_allocate_nothing() {
    use simdlz::frame::{self, Decoder, FrameOptions};
    use simdlz::Error;
    let ed = EncoderDict::new(b"dictionary").unwrap();
    let mut out = vec![0; 70_000];
    for (bs, max, ok) in [
        (65_536, 65_535, false),
        (65_536, 65_536, true),
        (4096, 4096, true),
        (8192, 4096, false),
        (256, 0, false),
        (1 << 20, 65_536, false),
        (1 << 20, 1 << 20, true),
    ] {
        let o = FrameOptions::new().block_size(bs).unwrap();
        // It is the limit that decides, also if a dictionary is missing.
        for dict in [None, Some(&ed)] {
            if dict.is_some() && bs > 65_536 {
                continue;
            }
            let f = frame::compress(b"content", dict, &o).unwrap();
            let mut d = Decoder::new();
            d.set_max_block_size(max);
            let p = d.decode(&f, &mut out).unwrap();
            let rest = &f[p.read..];
            if !ok {
                let (r, n) = count(|| d.decode(rest, &mut out));
                assert_eq!((r, n), (Err(Error::LimitExceeded), 0), "{bs}, limit {max}");
                assert_eq!(d.finish(), Err(Error::LimitExceeded));
                assert_eq!((p.written, d.memory_bytes()), (0, 0));
                assert_eq!(d.info().unwrap().block_size, bs);
            } else if dict.is_none() {
                assert_eq!(&out[..p.written], b"content");
            }
        }
    }
}

/// Headers, records and trailers that claim as much as they can, and end.
#[cfg(feature = "frame")]
#[test]
fn streams_do_not_allocate_what_a_frame_only_claims() {
    use common::frame::{self as model, Header, Record, LAST, TRAILER};
    use simdlz::frame::{Decoder, Reader, Status};
    use std::io::Read;
    let h = Header::new(MAX_BLOCK_SIZE_WITH_DICT, true);
    let trailer = |n| {
        let h = Header::new(256, true).flag(TRAILER);
        let end = model::write(&h, &[Record::end()]);
        [end, model::trailer_head(&h, 0, n)].concat()
    };
    let word = |w: u32| [h.bytes(), w.to_le_bytes()[..3].to_vec()].concat();
    let cases = [
        (h.clone().size(u64::MAX).bytes(), 100),
        (h.clone().size(1 << 63).bytes(), 100),
        // A record of 64 KiB, and one of a length that is not possible.
        (word(65_536), 66_000),
        (word(LAST | 0x1_FFFF), 66_000),
        (trailer(u32::MAX), 300),
    ];
    for (i, (f, bound)) in cases.iter().enumerate() {
        let mut d = Decoder::new();
        let mut out = [0; 100];
        let (r, most) = peak(|| d.decode(f, &mut out));
        assert_eq!(r.unwrap().status, Status::NeedInput, "case {i}");
        assert!(most <= *bound, "case {i}: {most} B in the decoder");
        // With all that a reader asks for in advance, and the `io::Error`.
        let mut r = Reader::new(&f[..]);
        let (e, most) = peak(|| r.read(&mut out).unwrap_err().kind());
        assert_eq!(e, std::io::ErrorKind::UnexpectedEof, "case {i}");
        assert!(most <= bound + 100, "case {i}: {most} B in the reader");
    }
}

/// With `recommended_output_size` for each block, an encoder allocates no memory for output: for the first
/// record with the longest header, for later ones, for those that `flush` writes, and for an index and data
/// of the application. With one byte less, the longest first record needs a buffer, of exactly this size.
#[cfg(feature = "frame")]
#[test]
fn the_recommended_output_size_needs_no_output_buffer() {
    use simdlz::frame::{Encoder, FrameOptions, Status};
    let ed = EncoderDict::new(&train64k()[..5000]).unwrap();
    let mut out = vec![0; 1 << 20];
    // Everything that the encoder allocates, and the frame. `call` is how much content each call gets, and
    // `room` how much output for each block of it. `flush`: after each call.
    let mut write = |bs: usize, dict, flush, src: &[u8], size: bool, call, room: usize| {
        let o = FrameOptions::new().block_size(bs).unwrap().index(true);
        let o = o.user_data(3000);
        let mut frame = Vec::with_capacity(1 << 20);
        let (e, most) = peak(|| {
            let mut e = if dict {
                Encoder::with_dict(&o, &ed).unwrap()
            } else {
                Encoder::new(&o)
            };
            e.set_content_size(size.then_some(src.len() as u64))
                .unwrap();
            for mut part in src.chunks(call) {
                loop {
                    let room = room.saturating_mul(part.len().div_ceil(bs).max(1));
                    let p = e.encode(part, &mut out[..room.min(1 << 20)]).unwrap();
                    frame.extend_from_slice(&out[..p.written]);
                    part = &part[p.read..];
                    if p.status == Status::NeedInput {
                        break;
                    }
                }
                if flush {
                    loop {
                        let p = e.flush(&mut out[..room.min(1 << 20)]).unwrap();
                        frame.extend_from_slice(&out[..p.written]);
                        if p.status == Status::NeedInput {
                            break;
                        }
                    }
                }
            }
            e.add_user_data(0, &[7; 2900]).unwrap();
            loop {
                let p = e.finish(&mut out[..room.min(1 << 20)]).unwrap();
                frame.extend_from_slice(&out[..p.written]);
                if p.status == Status::Done {
                    return e;
                }
            }
        });
        assert_eq!(e.memory_bytes(), most);
        (most, frame)
    };
    for bs in [256, 4096, 65_536] {
        let room = Encoder::recommended_output_size(bs);
        let src = gen("random", 5, 5 * bs + 10);
        for (dict, flush) in [(false, false), (false, true), (true, false), (true, true)] {
            for (n, size, call) in [
                (bs, true, bs),
                (bs, false, bs),
                (5 * bs, true, bs),
                (5 * bs + 10, false, bs),
                (5 * bs + 10, false, bs - 1),
                (5 * bs + 10, true, 3 * bs - 1),
                (0, false, bs),
            ] {
                let ctx = format!("{n} bytes, blocks of {bs}, {call} at a time");
                let ctx = format!("{ctx}, dictionary {dict}, flush {flush}");
                let (least, want) = write(bs, dict, flush, &src[..n], size, call, usize::MAX);
                let (most, frame) = write(bs, dict, flush, &src[..n], size, call, room);
                assert_eq!(most, least, "{ctx}");
                assert!(frame == want, "{ctx}");
            }
            // The header has a size, and with a dictionary its identifier, which takes 4 bytes.
            let less = room - 1 - if dict { 0 } else { 4 };
            // The record from `flush` is not the last one, so its head is shorter and needs less room.
            let less = if flush { bs } else { less };
            let (least, want) = write(bs, dict, flush, &src[..bs], true, bs, room);
            let (most, frame) = write(bs, dict, flush, &src[..bs], true, bs, less);
            let ctx = format!("blocks of {bs}, dictionary {dict}, flush {flush}");
            if flush {
                assert!(most > least, "{ctx}");
            } else {
                assert_eq!(most, least + less + 1, "{ctx}");
            }
            assert!(frame == want);
        }
    }
    let most = Encoder::recommended_output_size(65_536);
    assert_eq!(Encoder::recommended_output_size(usize::MAX), most);
}
