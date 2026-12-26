//! The memory of compression on several threads (feature `frame`): never more than `max_memory` says, in
//! all threads together. A single test, because the counters are those of the whole process.

mod common;

use std::alloc::{GlobalAlloc, Layout, System};
use std::io::{self, ErrorKind, Write};
use std::sync::atomic::{AtomicIsize, Ordering};
use std::sync::Barrier;
use std::thread;
use std::time::{Duration, Instant};

use common::inputs::gen;
use simdlz::frame::{self, Encoder, FrameOptions, Job, ParCompress, ThreadedWriter};
use simdlz::EncoderDict;

/// Calls of `ParCompress::work`.
const CALLS: usize = 16;

struct Counting;

static LIVE: AtomicIsize = AtomicIsize::new(0);
static PEAK: AtomicIsize = AtomicIsize::new(0);

fn note(n: isize) {
    let live = LIVE.fetch_add(n, Ordering::Relaxed) + n;
    PEAK.fetch_max(live, Ordering::Relaxed);
}

// SAFETY: every method forwards to `System` with the caller's arguments unchanged. The counters are
// atomics, so touching them never allocates.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        note(l.size() as isize);
        // SAFETY: forwarded caller contract.
        unsafe { System.alloc(l) }
    }
    unsafe fn alloc_zeroed(&self, l: Layout) -> *mut u8 {
        note(l.size() as isize);
        // SAFETY: forwarded caller contract.
        unsafe { System.alloc_zeroed(l) }
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        note(-(l.size() as isize));
        // SAFETY: forwarded caller contract.
        unsafe { System.dealloc(p, l) }
    }
    unsafe fn realloc(&self, p: *mut u8, l: Layout, new: usize) -> *mut u8 {
        note(new as isize - l.size() as isize);
        // SAFETY: forwarded caller contract.
        unsafe { System.realloc(p, l, new) }
    }
}

#[global_allocator]
static GLOBAL: Counting = Counting;

/// The most memory that `f` had at a time. `f` must free all that it allocates.
///
/// `thread::scope` returns when the closures of its threads have, but the threads still end after that, and
/// free what the standard library keeps for each. In the next measurement, that would count as less memory
/// in use. So this returns only when they have freed it.
fn peak(f: impl FnOnce()) -> usize {
    let before = LIVE.load(Ordering::Relaxed);
    PEAK.store(before, Ordering::Relaxed);
    f();
    let most = PEAK.load(Ordering::Relaxed);
    // The time is only there so that a leak fails and does not hang.
    let end = Instant::now() + Duration::from_secs(60);
    while LIVE.load(Ordering::Relaxed) > before {
        assert!(Instant::now() < end, "memory is not freed");
        thread::yield_now();
    }
    (most - before) as usize
}

/// Refuses every second call, so that all memory of the writer is in use.
struct Slow(usize);
impl Write for Slow {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.0 += 1;
        if self.0.is_multiple_of(2) {
            return Err(ErrorKind::WouldBlock.into());
        }
        Ok(buf.len().min(30_000))
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn write_all(w: &mut ThreadedWriter<Slow>, mut content: &[u8]) {
    while !content.is_empty() {
        match w.write(content) {
            Ok(n) => content = &content[n..],
            Err(e) => assert_eq!(e.kind(), ErrorKind::WouldBlock),
        }
    }
}

/// Adds entries of these many bytes in all, as they are stored.
fn add(w: &mut ThreadedWriter<Slow>, mut own: usize) {
    while own > 0 {
        let n = own.min(30_000);
        while let Err(e) = w.add_user_data(0, &[1; 30_000][..n - 16]) {
            assert_eq!(e.kind(), ErrorKind::WouldBlock);
        }
        own -= n;
    }
}

/// Several frames on their way at the same time share the memory for their data. Two of them fill it here.
fn split_frames_with_own_data(content: &[u8], threads: usize, limit: usize) {
    let bs = 4096;
    let o = FrameOptions::new().block_size(bs).unwrap().user_data(limit);
    let most = ThreadedWriter::max_memory(bs, 0, threads) + limit;
    let n = peak(|| {
        let mut w = ThreadedWriter::new(Slow(0), &o, threads).split_frames(65_536);
        for part in content.chunks(65_536) {
            write_all(&mut w, part);
            add(&mut w, limit / 2);
        }
        while w.try_finish().is_err() {}
    });
    assert!(n <= most, "{threads} threads: {n} bytes, and not {most}");
    assert!(n > limit + 65_536, "{threads} threads: only {n} bytes");
}

/// An open block moves between the threads with its compressor. There are never more than one for each
/// thread, and none is freed and allocated again.
fn flushes_need_no_more(content: &[u8], bs: usize, threads: usize) {
    let o = FrameOptions::new().block_size(bs).unwrap();
    let most = ThreadedWriter::max_memory(bs, 0, threads);
    let ctx = format!("blocks of {bs}, {threads} threads, flushes");
    let n = peak(|| {
        let mut w = ThreadedWriter::new(Slow(0), &o, threads);
        let mut rest = content;
        for n in [100, 300_000, 65_536, 1, 400_001, 70_000].iter().cycle() {
            let (part, behind) = rest.split_at(rest.len().min(*n));
            write_all(&mut w, part);
            while w.flush().is_err() {}
            rest = behind;
            if rest.is_empty() {
                break;
            }
        }
        while w.try_finish().is_err() {}
    });
    assert!(n <= most, "{ctx}: {n} bytes, and not {most}");
}

/// Later frames need nothing that the first ones have not allocated. The caller compresses everything here,
/// so that it is known who needs what.
///
/// Each frame also has the most data of the application that its options allow.
fn later_frames_allocate_nothing(
    content: &[u8],
    mut w: ThreadedWriter<Slow>,
    own: usize,
    ctx: &str,
) {
    let mut kept: Vec<Job> = Vec::new();
    w.set_spawner(move |job| kept.push(job)).unwrap();
    let mut frames = || {
        for part in [content, &content[..500]] {
            write_all(&mut w, part);
            add(&mut w, own);
            while w.end_frame().is_err() {}
        }
    };
    frames();
    assert_eq!(peak(frames), 0, "{ctx}: bytes for later frames");
}

#[test]
fn memory_is_limited_and_known_in_advance() {
    let mut content: Vec<u8> = ["text", "random", "json", "zero"]
        .iter()
        .flat_map(|kind| gen(kind, 5, 600_000))
        .collect();
    // The last block of each frame below has 500 bytes, or fewer if the blocks are shorter: with a
    // dictionary, such blocks need memory of their own.
    content.truncate(36 * 65_536 + 500);
    let frame_len = 15 * 65_536 + 500;
    let dict = EncoderDict::new(&content[..65_535]).unwrap();
    let mut out = vec![0; content.len() + content.len() / 10];
    for bs in [256, 4096, 16_384, 65_536, 1 << 18, 1 << 20] {
        for (dict, dict_len) in [(None, 0), (Some(&dict), 65_535)] {
            if dict.is_some() && bs > 65_536 {
                continue;
            }
            for threads in [1, 2, 4, 8] {
                for index in [false, true] {
                    let o = FrameOptions::new().block_size(bs).unwrap().index(index);
                    let more = if index { Encoder::INDEX_MEMORY } else { 0 };
                    let ctx =
                        format!("blocks of {bs}, dict {dict_len}, {threads} threads, {index}");

                    // Data of the application, in half of the cases.
                    let own = if index == (threads > 2) { 200_000 } else { 0 };
                    let o = o.user_data(own);
                    let most = ThreadedWriter::max_memory(bs, dict_len, threads) + more + own;
                    // What the system's threads and the lists may need, and the points not used.
                    let close = |n: usize| n + 5000 + more >= most;
                    for started in [true, false] {
                        let n = peak(|| {
                            let mut w = match dict {
                                Some(d) => {
                                    ThreadedWriter::with_dict(Slow(0), &o, d, threads).unwrap()
                                }
                                None => ThreadedWriter::new(Slow(0), &o, threads),
                            };
                            if !started {
                                // A pool that keeps its jobs and never runs them.
                                let mut kept: Vec<Job> = Vec::new();
                                w.set_spawner(move |job| kept.push(job)).unwrap();
                            }
                            for part in content.chunks(frame_len) {
                                write_all(&mut w, part);
                                add(&mut w, own);
                                while w.end_frame().is_err() {}
                            }
                        });
                        assert!(n <= most, "{ctx}: {n} bytes, and not {most}");
                        // The limit is not far off: all batches are used, unless threads are fast.
                        let used = 2 * threads * 65_536;
                        assert!(n >= used / 2, "{ctx}: only {n} bytes");
                        if threads == 1 && bs < frame_len {
                            assert!(close(n), "{ctx}: {n} bytes, far from {most}");
                        } else if !started && threads > 1 {
                            assert!(n >= 2 * used, "{ctx}: only {n} bytes");
                        }
                    }

                    let w = match dict {
                        Some(d) => ThreadedWriter::with_dict(Slow(0), &o, d, threads).unwrap(),
                        None => ThreadedWriter::new(Slow(0), &o, threads),
                    };
                    later_frames_allocate_nothing(&content, w, own, &ctx);

                    let most = ParCompress::max_memory(bs, dict_len, threads) + more;
                    let n = peak(|| {
                        frame::compress_into(&content, dict, &o, &mut out, threads).unwrap();
                    });
                    assert!(n <= most, "{ctx}: {n} bytes in memory, and not {most}");

                    // More calls than threads, all at the same time.
                    let n = peak(|| {
                        // In here, because some systems allocate for it when it is first used.
                        let start = Barrier::new(CALLS);
                        let job = ParCompress::new(&content, dict, &o, &mut out, threads).unwrap();
                        thread::scope(|scope| {
                            for _ in 0..CALLS {
                                scope.spawn(|| {
                                    start.wait();
                                    job.work()
                                });
                            }
                        });
                        job.finish().unwrap();
                    });
                    assert!(threads > 1 || n + 5000 + more >= most, "{ctx}: only {n}");
                    // The threads of the test need some memory too.
                    let most = most + CALLS * 1024;
                    assert!(
                        n <= most,
                        "{ctx}: {n} bytes for {CALLS} calls, and not {most}"
                    );
                }
            }
        }
    }
    for threads in [1, 2, 4, 8] {
        for bs in [256, 4096, 65_536, 1 << 18] {
            flushes_need_no_more(&content, bs, threads);
        }
    }
    for threads in [1, 2, 4] {
        split_frames_with_own_data(&content, threads, 200_000);
    }
    // As documented. These numbers are for 64 bits. With the shorter pointers of 32-bit x86, what is kept
    // about each batch is smaller.
    let (writer_less, compression_less) = if cfg!(target_arch = "x86") {
        (132, 52)
    } else {
        (0, 0)
    };
    let known = [
        (65_536, 1, 0, 176_486, 110_770),
        (65_536, 2, 0, 615_800, 352_936),
        (65_536, 4, 0, 1_231_600, 705_872),
        (65_536, 6, 0, 1_847_400, 1_058_808),
        (65_536, 8, 0, 2_463_200, 1_411_744),
        (65_536, 4, 65_535, 1_379_056, 853_328),
        (1 << 18, 4, 0, 4_377_496, 2_278_904),
        (1 << 20, 4, 0, 16_961_080, 8_571_032),
    ];
    let most = known.map(|(bs, threads, dict_len, ..)| {
        let batches = if threads == 1 { 1 } else { 2 * threads };
        let writer = ThreadedWriter::max_memory(bs, dict_len, threads);
        let compression = ParCompress::max_memory(bs, dict_len, threads);
        (
            bs,
            threads,
            dict_len,
            writer + batches * writer_less,
            compression + batches * compression_less,
        )
    });
    assert_eq!(most, known);
}
