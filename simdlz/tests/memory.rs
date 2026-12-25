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
    MAX_BLOCK_SIZE, MAX_DICT_SIZE,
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

/// Memory for a dictionary: none until a block uses one, then the table and the window (the
/// dictionary and room for the largest block) at once, and again only for a longer dictionary or
/// larger blocks.
#[test]
fn window_is_allocated_when_first_needed() {
    let t = train64k();
    let ed = EncoderDict::new(&t).unwrap();
    let short = EncoderDict::new(&t[..1000]).unwrap();
    let empty = EncoderDict::new(&[]).unwrap();
    let src = gen("json", 91, MAX_BLOCK_SIZE);
    let mut dst = vec![0u8; simdlz::compressed_buffer_len(MAX_BLOCK_SIZE)];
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
    // The window, a table that grows from 8 to 16 KiB, and for blocks of up to 1 KiB another table
    // of 16 KiB and the 4 KiB that they need to restore it.
    let small = mem + 1000 + 4096 + 8192 + 16_384 + 4096;
    assert_eq!(run(&mut c, 100, Some(&short)), (4, small));
    assert_eq!(run(&mut c, 4096, Some(&short)), (0, small));
    let large = small - 1000 + t.len();
    assert_eq!(run(&mut c, 4096, Some(&ed)), (1, large));
    // No allocation to change between dictionaries or to go on without one.
    for d in [Some(&short), Some(&ed), None, Some(&empty), Some(&short)] {
        assert_eq!(run(&mut c, 4096, d), (0, large));
    }
    // Larger blocks: first the buffers for any block, then the window and the table.
    let (_, plain) = run(&mut c, MAX_BLOCK_SIZE, None);
    let (k, full) = run(&mut c, MAX_BLOCK_SIZE, Some(&ed));
    assert_eq!((k, full), (2, plain + 65_536 - 4096 + 16_384));
    for n in [1, 4096, 16_383, 16_384, MAX_BLOCK_SIZE] {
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
    let mem = c.memory_bytes() + MAX_DICT_SIZE + 1024 + 16_384 + 4096;
    for n in [1, 1024] {
        let src = gen("json", 94, n);
        c.compress_block_into(&src, Some(&ed), &mut dst).unwrap();
        assert_eq!(c.memory_bytes(), mem, "{n} B");
    }
}

/// Slowly growing blocks with a dictionary do not allocate a window each.
#[test]
fn window_grows_in_steps() {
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
    assert_eq!(k, 2);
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

/// One block and its working room, whatever the dictionaries are, and no allocation to change them.
#[test]
fn multi_dict_decompressor_holds_no_dictionary() {
    let t = train64k();
    for isa in isas() {
        let mut m = MultiDictDecompressor::with_isa(isa).unwrap();
        assert_eq!(m.memory_bytes(), 0);
        for n in [4096usize, MAX_BLOCK_SIZE] {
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
    // DESIGN.md §6: the bytes, 2^13 + 2^14 slots of 2 B and the identity (two words).
    const INDEXES: usize = (8192 + 16_384) * 2 + 2 * size_of::<usize>();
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
    // Compressor: 4 bytes for each byte of the largest block, 16 KiB for a table and 1 KiB for the
    // rest; a dictionary of 65,535 B adds its copy next to a block, and a table for blocks of up to
    // 1 KiB. No growth after the first block of a kind.
    for (n, plain, with_dict) in [
        (4096usize, 34_000usize, 34_000 + 90_000usize),
        (MAX_BLOCK_SIZE, 280_000, 280_000 + 200_000),
    ] {
        let src = gen("json", 93, n);
        let mut dst = vec![0u8; simdlz::compressed_buffer_len(n)];
        let mut c = Compressor::new();
        c.reserve(n).unwrap();
        let reserved = c.memory_bytes();
        assert!(reserved <= plain, "{n} B blocks: {reserved}");
        c.compress_block_into(&src, None, &mut dst).unwrap();
        assert_eq!(c.memory_bytes(), reserved, "{n} B blocks");
        c.compress_block_into(&src, Some(&ed), &mut dst).unwrap();
        let held = c.memory_bytes();
        assert!(held <= with_dict, "{n} B blocks, dictionary: {held}");
        c.compress_block_into(&src, None, &mut dst).unwrap();
        c.compress_block_into(&src, Some(&ed), &mut dst).unwrap();
        assert_eq!(c.memory_bytes(), held, "{n} B blocks, dictionary");
    }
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
        &vec![0; MAX_BLOCK_SIZE],
        None,
        "zeros",
    ));
    let big = Header::new(MAX_BLOCK_SIZE, true);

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
    let (r, n) = count_big(MIB, || frame::decompress(&f, None, 2 * MAX_BLOCK_SIZE));
    assert_eq!(r, Err(Error::LimitExceeded), "100 blocks, limit 2");
    assert_eq!(n, 0, "100 blocks, limit 2: allocations of 1 MiB or more");

    // Within the limit: a few bytes that claim a lot, and end.
    for claim in [1 << 30, 1 << 40, i64::MAX as u64, u64::MAX] {
        for checks in [false, true] {
            let h = Header::new(MAX_BLOCK_SIZE, checks).size(claim);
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
#[cfg(feature = "frame")]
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
    for bs in [256, 1024, 2048, 4096, 16_384, 65_536] {
        let o = FrameOptions::new().block_size(bs).unwrap();
        for with_dict in [false, true] {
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
                            Encoder::with_dict(&o, &ed)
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
                    // Blocks that fit in the caller's output need less.
                    if bs >= 2048 {
                        let short = em - e.memory_bytes();
                        assert!(short < 16, "{ctx}: encoder {short} B less");
                        let short = dm - d.memory_bytes();
                        assert!(
                            kind != "random" || short < 16,
                            "{ctx}: decoder {short} B less"
                        );
                    }
                    e.reset();
                    d.reset();
                    let (_, n) = count(|| stream_through(&mut e, &mut d, &src, 3, 1001));
                    assert_eq!(n, 0, "{ctx}: allocations for another frame");
                }
            }
        }
    }
    // Over the largest sizes nothing changes.
    let most = Encoder::max_memory(65_536, 65_535);
    assert_eq!(Encoder::max_memory(usize::MAX, usize::MAX), most);
    assert_eq!(Decoder::max_memory(usize::MAX), Decoder::max_memory(65_536));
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
    for bs in [4096, 65_536] {
        let src = gen("mixed", 5, bs);
        for with_dict in [false, true] {
            let o = FrameOptions::new().block_size(bs).unwrap();
            let mut file = Vec::with_capacity(20 * bs);
            let mut e = Encoder::new(&o);
            let mut d = Decoder::new();
            if with_dict {
                e = Encoder::with_dict(&o, &ed);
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
    ] {
        let o = FrameOptions::new().block_size(bs).unwrap();
        // It is the limit that decides, also if a dictionary is missing.
        for dict in [None, Some(&ed)] {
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
    let h = Header::new(MAX_BLOCK_SIZE, true);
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
