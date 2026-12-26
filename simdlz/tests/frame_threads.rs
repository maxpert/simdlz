//! Compression on several threads (feature `frame`): `ThreadedWriter` against `Writer`, and
//! `compress_into` and `ParCompress` against `compress`. The bytes have to be the same, and nothing may
//! hang. The orders in which threads take turns are tested in `src/frame/threaded.rs` and
//! `src/frame/parallel.rs`, and the memory in `frame_threads_memory.rs`.
//!
//! Seeds: `SIMDLZ_SEED` replays one.

mod common;

use std::io::{self, ErrorKind, Write};
use std::mem;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use common::inputs::{gen, Rng, KINDS};
use simdlz::frame::{
    self, Encoder, FrameOptions, Job, ParCompress, SeekOptions, Seekable, ThreadedWriter, Writer,
};
use simdlz::{EncoderDict, Error};

const BATCH: usize = 65_536;

// ------------------------------------------------------------------ helpers

/// Runs `test` on a thread of its own, and fails if it does not end.
fn no_hang(test: impl FnOnce() + Send + 'static) {
    let (done, end) = mpsc::channel::<()>();
    let t = thread::spawn(move || {
        let _done = done;
        test()
    });
    if end.recv_timeout(Duration::from_secs(120)) == Err(RecvTimeoutError::Timeout) {
        panic!("this hangs");
    }
    if let Err(panic) = t.join() {
        std::panic::resume_unwind(panic);
    }
}

fn opts(bs: usize) -> FrameOptions {
    FrameOptions::new().block_size(bs).unwrap()
}

/// Content of all kinds, one behind the other, so that the threads take different times.
fn mixed(seed: u64, n: usize) -> Vec<u8> {
    let mut v = Vec::with_capacity(n);
    for i in 0.. {
        let left = n - v.len();
        if left == 0 {
            break;
        }
        v.extend(gen(
            KINDS[i % KINDS.len()],
            seed + i as u64,
            left.min(50_000),
        ));
    }
    v
}

fn inner(e: &io::Error) -> Option<Error> {
    e.get_ref()?.downcast_ref::<Error>().copied()
}

/// What a caller does with a writer.
#[derive(Debug, Clone, Copy)]
enum Step {
    Write(usize, usize),
    Flush,
    /// Data of the application: this much of the content.
    Own(usize),
}

const TAG: u32 = 0x1234_5678;

/// A `Writer` or a `ThreadedWriter`.
trait Frames: Write {
    fn own(&mut self, data: &[u8]) -> io::Result<()>;
    fn size(&mut self, size: Option<u64>) -> Result<(), Error>;
    fn end(&mut self) -> io::Result<()>;
    fn complete(&mut self) -> io::Result<()>;
}
impl<W: Write> Frames for Writer<W> {
    fn own(&mut self, data: &[u8]) -> io::Result<()> {
        self.add_user_data(TAG, data)
    }
    fn size(&mut self, size: Option<u64>) -> Result<(), Error> {
        self.set_content_size(size)
    }
    fn end(&mut self) -> io::Result<()> {
        self.end_frame()
    }
    fn complete(&mut self) -> io::Result<()> {
        self.try_finish()
    }
}
impl<W: Write> Frames for ThreadedWriter<W> {
    fn own(&mut self, data: &[u8]) -> io::Result<()> {
        self.add_user_data(TAG, data)
    }
    fn size(&mut self, size: Option<u64>) -> Result<(), Error> {
        self.set_content_size(size)
    }
    fn end(&mut self) -> io::Result<()> {
        self.end_frame()
    }
    fn complete(&mut self) -> io::Result<()> {
        self.try_finish()
    }
}

fn go<W: Frames>(w: &mut W, content: &[u8], steps: &[Step], retry: bool) {
    let again = |e: io::Error| {
        assert!(retry, "{e:?}");
    };
    for s in steps {
        match *s {
            Step::Write(from, to) => {
                let mut at = from;
                while at < to {
                    match w.write(&content[at..to]) {
                        Ok(n) => {
                            assert!(n > 0);
                            at += n;
                        }
                        Err(e) => again(e),
                    }
                }
            }
            Step::Flush => {
                while let Err(e) = w.flush() {
                    again(e);
                }
            }
            Step::Own(n) => {
                while let Err(e) = w.own(&content[..n]) {
                    // Both writers have to refuse the same entries: then the bytes are the same.
                    if inner(&e) == Some(Error::LimitExceeded) {
                        break;
                    }
                    again(e);
                }
            }
        }
    }
}

fn reference(
    content: &[u8],
    steps: &[Step],
    o: &FrameOptions,
    dict: Option<&EncoderDict>,
    size: Option<u64>,
    split: Option<u64>,
) -> Vec<u8> {
    let mut e = match dict {
        Some(d) => Encoder::with_dict(o, d).unwrap(),
        None => Encoder::new(o),
    };
    e.set_content_size(size).unwrap();
    let mut w = Writer::with_encoder(Vec::new(), e);
    if let Some(n) = split {
        w = w.split_frames(n);
    }
    go(&mut w, content, steps, false);
    w.finish().unwrap()
}

/// Takes at most `most` bytes for each call, and fails at some calls.
struct Flaky {
    data: Vec<u8>,
    most: usize,
    calls: usize,
    fail: Box<dyn FnMut(usize) -> bool + Send>,
    error: Option<ErrorKind>,
}

impl Flaky {
    fn new(
        most: usize,
        error: Option<ErrorKind>,
        fail: impl FnMut(usize) -> bool + Send + 'static,
    ) -> Flaky {
        Flaky {
            data: Vec::new(),
            most,
            calls: 0,
            fail: Box::new(fail),
            error,
        }
    }
}

impl Write for Flaky {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.calls += 1;
        if (self.fail)(self.calls) {
            return self.error.map_or(Ok(0), |e| Err(e.into()));
        }
        let n = buf.len().min(self.most);
        self.data.extend(&buf[..n]);
        Ok(n)
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// What a pool does with a job.
#[derive(Debug, Clone, Copy)]
enum Pool {
    /// There is none: the writer starts threads.
    Own,
    /// It has this many threads.
    Threads(usize),
    /// It runs the job at once, on the thread of the caller.
    Inline,
    Drop,
    /// It keeps every job, and runs some of them when the next one comes.
    Late,
}

fn set_pool<W: Write>(w: &mut ThreadedWriter<W>, pool: Pool) {
    match pool {
        Pool::Own => Ok(()),
        Pool::Threads(n) => {
            let (sender, jobs) = mpsc::channel::<Job>();
            let jobs = Arc::new(Mutex::new(jobs));
            for _ in 0..n {
                let jobs = jobs.clone();
                thread::spawn(move || loop {
                    let job = jobs.lock().unwrap().recv();
                    let Ok(job) = job else { return };
                    job.run();
                });
            }
            w.set_spawner(move |job| drop(sender.send(job)))
        }
        Pool::Inline => w.set_spawner(Job::run),
        Pool::Drop => w.set_spawner(drop),
        Pool::Late => {
            let mut kept: Vec<Job> = Vec::new();
            w.set_spawner(move |job| {
                if kept.len() == 2 {
                    kept.remove(0).run();
                }
                kept.push(job);
            })
        }
    }
    .unwrap()
}

// ------------------------------------------------------------------ the same bytes

/// Everything at random: the options, the content, the cuts, the flushes, the number of threads, the
/// pool, and an inner writer that takes little and fails.
#[test]
fn a_threaded_writer_writes_the_bytes_of_a_writer() {
    let seeds = match std::env::var("SIMDLZ_SEED") {
        Ok(s) => {
            let s: u64 = s.parse().unwrap();
            s..s + 1
        }
        Err(_) => 0..240,
    };
    no_hang(move || {
        let dict = EncoderDict::new(&gen("text", 77, 3000)).unwrap();
        for seed in seeds {
            let mut r = Rng::new(seed);
            let bs = 256 << r.range(0, 8);
            let o = opts(bs).checksum(r.below(4) > 0).index(r.below(2) == 0);
            let dict = (r.below(3) == 0).then_some(&dict);
            let n = match r.below(4) {
                0 => r.range(0, 3) * BATCH,
                1 => r.range(0, 5000),
                _ => r.range(0, 700_000),
            };
            let content = mixed(seed, n);
            let most = [1000, 100_000, 1_000_000][r.range(0, 2)];
            let flush = [0, 0, 5, 40][r.range(0, 3)];
            let mut steps = Vec::new();
            let mut at = 0;
            while at < n {
                let to = n.min(at + r.range(1, most));
                steps.push(Step::Write(at, to));
                at = to;
                if r.below(100) < flush {
                    steps.push(Step::Flush);
                }
            }
            if r.below(4) == 0 {
                steps.push(Step::Flush);
            }
            // Of a generator of its own.
            let mut own = Rng::new(seed ^ 2);
            let limit = [0, 0, 60, 1000, 200_000][own.range(0, 4)];
            let o = o.user_data(limit);
            for _ in 0..own.range(0, 8) {
                let len = own.range(0, limit.min(n));
                let len = len / [1, 5, 50][own.range(0, 2)];
                steps.insert(own.range(0, steps.len()), Step::Own(len));
            }
            let size = (r.below(3) == 0).then_some(n as u64);
            let split = (size.is_none() && r.below(3) == 0).then(|| match r.below(3) {
                0 => bs as u64 * r.range(1, 40) as u64,
                1 => BATCH as u64,
                _ => r.range(1000, 300_000) as u64,
            });
            let threads = r.range(1, 8);
            let pool = [
                Pool::Own,
                Pool::Own,
                Pool::Threads(1),
                Pool::Threads(3),
                Pool::Inline,
                Pool::Drop,
                Pool::Late,
            ][r.range(0, 6)];
            let ctx = format!(
                "seed {seed}: {n} bytes, {o:?}, {threads} threads, {pool:?}, size {size:?}, split \
                 {split:?}; replay with SIMDLZ_SEED={seed}"
            );
            let want = reference(&content, &steps, &o, dict, size, split);

            let flaky = r.below(2) == 0;
            let to = if flaky {
                let mut r = Rng::new(seed ^ 1);
                let error = [
                    None,
                    Some(ErrorKind::Interrupted),
                    Some(ErrorKind::WouldBlock),
                    Some(ErrorKind::Other),
                ][r.range(0, 3)];
                Flaky::new(r.range(500, 100_000), error, move |_| r.below(4) == 0)
            } else {
                Flaky::new(usize::MAX, None, |_| false)
            };
            let mut w = match dict {
                Some(d) => ThreadedWriter::with_dict(to, &o, d, threads).unwrap(),
                None => ThreadedWriter::new(to, &o, threads),
            };
            w.set_content_size(size).unwrap();
            if let Some(n) = split {
                w = w.split_frames(n);
            }
            set_pool(&mut w, pool);
            go(&mut w, &content, &steps, flaky);
            while let Err(e) = w.try_finish() {
                assert!(flaky, "{ctx}: {e:?}");
            }
            w.try_finish().unwrap();
            assert!(w.get_ref().data == want, "{ctx}");
        }
    });
}

/// Lengths around the ends of blocks and pieces, each without a declared size, with one, and with a
/// flush right before the end.
#[test]
fn ends_of_blocks_and_pieces() {
    no_hang(|| {
        let content = mixed(5, 3 * BATCH + 1);
        for bs in [256, 65_536] {
            for index in [false, true] {
                let o = opts(bs).index(index);
                for n in [
                    0,
                    1,
                    bs - 1,
                    bs,
                    bs + 1,
                    BATCH - 1,
                    BATCH,
                    BATCH + 1,
                    2 * BATCH,
                    3 * BATCH,
                    3 * BATCH + 1,
                ] {
                    for sized in [false, true] {
                        for flush in [false, true] {
                            let mut steps = vec![Step::Write(0, n)];
                            if flush {
                                steps.push(Step::Flush);
                            }
                            let size = sized.then_some(n as u64);
                            let want = reference(&content, &steps, &o, None, size, None);
                            for threads in [0, 1, 2, 5] {
                                let mut w = ThreadedWriter::new(Vec::new(), &o, threads);
                                w.set_content_size(size).unwrap();
                                go(&mut w, &content, &steps, false);
                                let got = w.finish().unwrap();
                                assert!(got == want, "{n} of {bs}, {sized}, {flush}, {threads}");
                            }
                        }
                    }
                }
            }
        }
    });
}

/// The threads work on several frames at the same time, and each has its own index.
#[test]
fn split_frames_have_an_index_each() {
    no_hang(|| {
        let content = mixed(8, 1_000_000);
        let o = opts(4096).index(true);
        for split in [
            1,
            5000,
            BATCH as u64,
            100_001,
            300_000,
            1_000_000,
            5_000_000,
        ] {
            let steps = [Step::Write(0, 1_000_000), Step::Flush];
            let want = reference(&content, &steps, &o, None, None, Some(split));
            let mut w = ThreadedWriter::new(Vec::new(), &o, 4).split_frames(split);
            go(&mut w, &content, &steps, false);
            let got = w.finish().unwrap();
            assert!(got == want, "{split}");
            let s = Seekable::open(&got[..], &SeekOptions::new()).unwrap();
            let mut part = [0; 100];
            s.cursor().read_at(&mut part, 777_777).unwrap();
            assert_eq!(part, content[777_777..777_877]);
        }
    });
}

/// An index that is full drops points: the one-shot call, which offers fewer places, has to agree.
#[cfg_attr(debug_assertions, ignore = "takes long without optimisation")]
#[test]
fn a_long_frame_has_the_same_index() {
    no_hang(|| {
        // 4,500 pieces: more than an index has points. Zeros are fast.
        let content = vec![0; 4500 * BATCH + 5];
        for bs in [16_384, 65_536] {
            let o = opts(bs).index(true).checksum(false);
            let want = frame::compress(&content, None, &o).unwrap();
            let mut out = vec![0; want.len()];
            for threads in [1, 4] {
                out.fill(0);
                let n = frame::compress_into(&content, None, &o, &mut out, threads);
                assert_eq!(n, Ok(want.len()));
                assert!(out == want, "{bs}, {threads} threads");
            }
            let mut w = ThreadedWriter::new(Vec::new(), &o, 4);
            w.set_content_size(Some(content.len() as u64)).unwrap();
            w.write_all(&content).unwrap();
            assert!(w.finish().unwrap() == want);
        }
    });
}

fn entries(file: &[u8]) -> Vec<(u64, Vec<u8>)> {
    let s = Seekable::scan(file, &SeekOptions::new()).unwrap();
    let found = s.user_data(TAG, 1 << 20).unwrap();
    found.into_iter().map(|d| (d.at, d.bytes)).collect()
}

/// Each entry is in the frame that the content before it belongs to, although several frames are on
/// their way at the same time. With a small limit, the writer has to wait for the frames before.
#[test]
fn split_frames_have_their_own_data() {
    no_hang(|| {
        let content = mixed(9, 1_000_000);
        for (limit, index) in [(100, true), (100, false), (100_000, true)] {
            let o = opts(4096).index(index).user_data(limit);
            let mut steps = vec![];
            let mut want = vec![];
            for i in 0..10 {
                steps.push(Step::Write(i * 100_000, (i + 1) * 100_000));
                // None in some, and two in others. The second one of 60 bytes does not fit in 100.
                for n in [&[][..], &[i], &[60, 50 - i]][i % 3] {
                    steps.push(Step::Own(*n));
                    if limit > 100 || *n != 50 - i {
                        want.push(((i as u64 + 1) * 100_000, content[..*n].to_vec()));
                    }
                }
            }
            let one = reference(&content, &steps, &o, None, None, Some(100_000));
            assert_eq!(entries(&one), want);
            for threads in [1, 2, 5] {
                let mut w = ThreadedWriter::new(Vec::new(), &o, threads).split_frames(100_000);
                go(&mut w, &content, &steps, false);
                assert!(w.finish().unwrap() == one, "{limit}, {threads} threads");
            }
        }
    });
}

/// The errors of `add_user_data` are those of a `Writer`, change nothing, and the writer goes on.
#[test]
fn limits_and_wrong_calls_for_own_data() {
    no_hang(|| {
        let o = opts(256).user_data(100);
        let mut w = ThreadedWriter::new(Vec::new(), &o, 2);
        let mut add = |tag, n| w.add_user_data(tag, &[1; 100][..n]).map_err(|e| inner(&e));
        for tag in [1, 2, 0xFFFF, 1 << 31, u32::MAX] {
            assert_eq!(add(tag, 0), Err(Some(Error::InvalidParams)), "{tag:#x}");
        }
        assert_eq!(add(TAG, 85), Err(Some(Error::LimitExceeded)));
        assert_eq!(add(TAG, 40), Ok(()));
        assert_eq!(add(TAG, 29), Err(Some(Error::LimitExceeded)));
        assert_eq!(add(TAG, 28), Ok(()));
        assert_eq!(add(TAG, 0), Err(Some(Error::LimitExceeded)));
        // A size can still be declared, and the frame has no content.
        w.set_content_size(Some(0)).unwrap();
        w.try_finish().unwrap();
        let e = w.add_user_data(TAG, b"").unwrap_err();
        assert_eq!(inner(&e), Some(Error::InvalidState));
        // The next frame has the whole limit again, and one without entries says so.
        w.end_frame().unwrap();
        w.add_user_data(TAG, &[2; 84]).unwrap();
        w.end_frame().unwrap();
        let file = w.finish().unwrap();
        assert_eq!(
            entries(&file),
            [(0, vec![1; 40]), (0, vec![1; 28]), (0, vec![2; 84])]
        );
        let empty = Writer::new(Vec::new(), &o).finish().unwrap();
        assert!(file.ends_with(&empty));

        let mut none = ThreadedWriter::new(Vec::new(), &opts(256), 2);
        let e = none.add_user_data(TAG, b"").unwrap_err();
        assert_eq!(inner(&e), Some(Error::LimitExceeded));
    });
}

/// An entry that has to wait is not added if the inner writer fails, and the call can be repeated.
#[test]
fn own_data_that_waits_survives_errors_of_the_inner_writer() {
    no_hang(|| {
        let content = mixed(10, 256 * 6);
        let o = opts(256).user_data(30);
        let mut steps = vec![];
        for i in 0..6 {
            steps.push(Step::Write(i * 256, (i + 1) * 256));
            steps.push(Step::Own(14 - i));
        }
        let want = reference(&content, &steps, &o, None, None, Some(256));
        for threads in [1, 3] {
            for error in [ErrorKind::WouldBlock, ErrorKind::Interrupted] {
                let to = Flaky::new(50, Some(error), |call| call % 3 != 0);
                let mut w = ThreadedWriter::new(to, &o, threads).split_frames(256);
                go(&mut w, &content, &steps, true);
                while w.try_finish().is_err() {}
                assert!(w.get_ref().data == want, "{threads} threads, {error:?}");
            }
        }
    });
}

/// A `write` ends a frame and then fails before it takes content for the next one. An entry that comes
/// now begins that frame, so it is written even if no content follows.
#[test]
fn own_data_after_a_failed_write_begins_a_frame() {
    no_hang(|| {
        const FRAME: usize = 4096;
        let content = mixed(11, 5 * FRAME);
        let o = opts(FRAME).user_data(100);
        for threads in [1, 2] {
            let to = Flaky::new(usize::MAX, Some(ErrorKind::WouldBlock), |_| true);
            let mut w = ThreadedWriter::new(to, &o, threads).split_frames(FRAME as u64);
            // Each write but the first one ends a frame. How many succeed depends on the threads, but
            // there is an error at the latest when all batches are in use.
            let mut taken = 0;
            let e = loop {
                match w.write(&content[taken..][..FRAME]) {
                    Ok(n) => taken += n,
                    Err(e) => break e,
                }
            };
            assert_eq!(e.kind(), ErrorKind::WouldBlock);
            assert!(taken > 0 && taken % FRAME == 0);
            w.own(&content[..10]).unwrap();
            w.get_mut().fail = Box::new(|_| false);
            let file = w.finish().unwrap().data;

            let steps = [Step::Write(0, taken)];
            let mut want = reference(&content, &steps, &o, None, None, Some(FRAME as u64));
            want.extend(reference(&content, &[Step::Own(10)], &o, None, None, None));
            assert_eq!(entries(&file), [(taken as u64, content[..10].to_vec())]);
            assert!(file == want, "{threads} threads");
        }
    });
}

#[test]
fn a_writer_is_used_for_many_frames() {
    no_hang(|| {
        let dict = EncoderDict::new(&gen("json", 3, 2000)).unwrap();
        let o = opts(4096).index(true);
        for pool in [Pool::Own, Pool::Threads(2), Pool::Drop] {
            let mut w = ThreadedWriter::with_dict(Vec::new(), &o, &dict, 3)
                .unwrap()
                .split_frames(300_000);
            set_pool(&mut w, pool);
            for (i, n) in [400_000, 0, 10, 65_536, 200_000, 700_000]
                .into_iter()
                .enumerate()
            {
                let content = mixed(i as u64, n);
                let steps = [Step::Write(0, n)];
                let size = (n < 300_000 && i % 2 == 0).then_some(n as u64);
                w.set_content_size(size).unwrap();
                go(&mut w, &content, &steps, false);
                // With and without a call before.
                if i % 2 == 0 {
                    w.try_finish().unwrap();
                    assert_eq!(w.set_content_size(None), Err(Error::InvalidState));
                }
                w.end_frame().unwrap();
                let got = mem::take(w.get_mut());
                let want = reference(&content, &steps, &o, Some(&dict), size, Some(300_000));
                assert!(got == want, "frame {i}");
            }
        }
    });
}

// ------------------------------------------------------------------ errors

/// The inner writer fails once, at each of its calls in turn and in each way. The caller goes on, and no
/// byte is lost or written twice.
#[test]
fn a_writer_goes_on_after_an_error_of_the_inner_writer() {
    no_hang(|| {
        let n = 5 * BATCH + 300;
        let content = mixed(1, n);
        let o = opts(16_384).index(true);
        let steps = [
            Step::Write(0, 3 * BATCH),
            Step::Flush,
            Step::Write(3 * BATCH, n),
        ];
        let want = reference(&content, &steps, &o, None, None, Some(4 * BATCH as u64));
        for error in [
            None,
            Some(ErrorKind::Interrupted),
            Some(ErrorKind::WouldBlock),
            Some(ErrorKind::Other),
        ] {
            for most in [usize::MAX, 20_000] {
                for fail_at in 1.. {
                    let to = Flaky::new(most, error, move |i| i == fail_at);
                    let mut w = ThreadedWriter::new(to, &o, 3).split_frames(4 * BATCH as u64);
                    go(&mut w, &content, &steps, true);
                    let mut errors = 0;
                    while w.try_finish().is_err() {
                        errors += 1;
                        // Nothing more can be written.
                        assert!(w.write(b"x").is_err());
                    }
                    let interrupted = error == Some(ErrorKind::Interrupted);
                    assert!(errors <= 1 && !(interrupted && errors > 0));
                    assert!(w.get_ref().data == want, "{error:?} at call {fail_at}");
                    if w.get_ref().calls < fail_at {
                        break;
                    }
                }
            }
        }
    });
}

/// An error that does not go away stays an error, and what was written is not a whole frame.
#[test]
fn an_error_that_stays_leaves_a_cut_frame() {
    no_hang(|| {
        let content = mixed(2, 6 * BATCH);
        let o = opts(65_536);
        for threads in [1, 2, 4] {
            for good in 0..6 {
                let to = Flaky::new(usize::MAX, Some(ErrorKind::Other), move |i| i > good);
                let mut w = ThreadedWriter::new(to, &o, threads);
                let _ = w.write_all(&content);
                for _ in 0..3 {
                    assert!(w.flush().is_err());
                }
                for _ in 0..3 {
                    assert!(w.try_finish().is_err());
                }
                // The error is that of the inner writer.
                assert_eq!(w.end_frame().unwrap_err().kind(), ErrorKind::Other);
                assert!(w.write(b"x").is_err());
                let r = frame::decompress(&w.get_ref().data, None, content.len());
                assert_eq!(r, Err(Error::Truncated), "{good} good calls");
            }
        }
    });
}

/// While the inner writer takes nothing, the writer takes no more content than it has memory for.
#[test]
fn a_blocked_inner_writer_stops_the_caller() {
    no_hang(|| {
        let content = mixed(3, 20 * BATCH);
        for threads in [1, 2, 4] {
            let to = Flaky::new(usize::MAX, Some(ErrorKind::WouldBlock), |_| true);
            let mut w = ThreadedWriter::new(to, &opts(16_384), threads);
            let mut at = 0;
            // It may give up early, when something is ready but not written. Then the caller tries again.
            let mut stuck = 0;
            while stuck < 1000 {
                match w.write(&content[at..]) {
                    Ok(n) => (at, stuck) = (at + n, 0),
                    Err(e) => {
                        assert_eq!(e.kind(), ErrorKind::WouldBlock);
                        stuck += 1;
                    }
                }
            }
            assert!(
                at <= if threads == 1 {
                    BATCH
                } else {
                    2 * threads * BATCH
                }
            );
            assert!(at >= BATCH);
        }
    });
}

/// An inner writer that panics at each of its calls in turn. Afterwards every call is an error: nobody
/// knows what was written.
#[test]
fn a_panic_of_the_inner_writer_ends_the_writer() {
    /// Panics after this many writes, and in each flush.
    struct Panics(Vec<u8>, usize);
    impl Write for Panics {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            assert!(self.1 > 0, "a test asked for this panic");
            self.1 -= 1;
            self.0.extend(buf);
            Ok(buf.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            panic!("a test asked for this panic");
        }
    }
    fn is_ended(w: &mut ThreadedWriter<Panics>) {
        for _ in 0..2 {
            assert_eq!(w.write(b"x").unwrap_err().kind(), ErrorKind::Other);
            assert_eq!(w.flush().unwrap_err().kind(), ErrorKind::Other);
            assert_eq!(w.try_finish().unwrap_err().kind(), ErrorKind::Other);
            assert_eq!(w.end_frame().unwrap_err().kind(), ErrorKind::Other);
            assert_eq!(w.own(b"").unwrap_err().kind(), ErrorKind::Other);
            assert_eq!(w.set_content_size(None), Err(Error::InvalidState));
        }
    }
    no_hang(|| {
        let content = mixed(4, 5 * BATCH);
        let o = opts(65_536).index(true);
        for good in 0..6 {
            let mut w = ThreadedWriter::new(Panics(Vec::new(), good), &o, 3);
            let r = catch_unwind(AssertUnwindSafe(|| {
                w.write_all(&content).unwrap();
                w.try_finish().unwrap();
            }));
            assert!(r.is_err(), "{good}");
            is_ended(&mut w);
        }
        // A flush of a new writer, after some content, and after the end.
        for (n, finish) in [(0, false), (10, false), (2 * BATCH, false), (10, true)] {
            let mut w = ThreadedWriter::new(Panics(Vec::new(), 100), &o, 3);
            w.write_all(&content[..n]).unwrap();
            if finish {
                w.try_finish().unwrap();
            }
            assert!(catch_unwind(AssertUnwindSafe(|| w.flush())).is_err());
            is_ended(&mut w);
        }
    });
}

/// A spawner that panics loses nothing: the caller can go on.
#[test]
fn a_panic_of_the_spawner_loses_nothing() {
    no_hang(|| {
        let content = mixed(6, 6 * BATCH);
        let o = opts(65_536);
        let want = reference(
            &content,
            &[Step::Write(0, content.len())],
            &o,
            None,
            None,
            None,
        );
        let mut w = ThreadedWriter::new(Vec::new(), &o, 3);
        w.set_spawner(|_| panic!("a test asked for this panic"))
            .unwrap();
        let mut at = 0;
        let mut panics = 0;
        while at < content.len() {
            match catch_unwind(AssertUnwindSafe(|| w.write(&content[at..]).unwrap())) {
                Ok(n) => at += n,
                Err(_) => panics += 1,
            }
        }
        assert!(panics > 0);
        assert!(w.finish().unwrap() == want);
    });
}

/// A writer that claims more than it got is broken, but no reason to panic.
#[test]
fn claims_of_more_bytes_are_cut() {
    struct Liar;
    impl Write for Liar {
        fn write(&mut self, _: &[u8]) -> io::Result<usize> {
            Ok(usize::MAX)
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    no_hang(|| {
        let mut w = ThreadedWriter::new(Liar, &opts(65_536), 2);
        w.write_all(&mixed(1, 300_000)).unwrap();
        w.finish().unwrap();
    });
}

/// Too much and too little content, as `Writer` does it, and calls at the wrong time.
#[test]
fn the_content_is_held_against_its_size() {
    no_hang(|| {
        let content = mixed(7, 3 * BATCH);
        let o = opts(65_536);
        for size in [0, 1, BATCH, 2 * BATCH + 5] {
            for n in [size.saturating_sub(1), size, size + 1] {
                let mut w = ThreadedWriter::new(Vec::new(), &o, 2);
                w.set_content_size(Some(size as u64)).unwrap();
                let r = w.write_all(&content[..n]).and_then(|_| w.try_finish());
                if n == size {
                    r.unwrap();
                    assert_eq!(
                        inner(&w.write(b"x").unwrap_err()),
                        Some(Error::InvalidState)
                    );
                    continue;
                }
                assert_eq!(inner(&r.unwrap_err()), Some(Error::ContentSizeMismatch));
                for r in [w.try_finish(), w.flush(), w.write_all(b"x")] {
                    assert_eq!(inner(&r.unwrap_err()), Some(Error::ContentSizeMismatch));
                }
                assert!(frame::decompress(w.get_ref(), None, 1 << 20).is_err());
            }
        }
        // A size that is larger than the frames.
        let mut w = ThreadedWriter::new(Vec::new(), &o, 2).split_frames(BATCH as u64);
        w.set_content_size(Some(2 * BATCH as u64)).unwrap();
        let e = w.write_all(&content[..2 * BATCH]).unwrap_err();
        assert_eq!(inner(&e), Some(Error::ContentSizeMismatch));

        // `end_frame` ends the frame, also one without content, and reports what is wrong with it.
        let mut w = ThreadedWriter::new(Vec::new(), &o, 2);
        w.end_frame().unwrap();
        assert!(*w.get_ref() == frame::compress(b"", None, &o).unwrap());
        w.set_content_size(Some(2)).unwrap();
        w.write_all(b"x").unwrap();
        assert_eq!(w.set_content_size(Some(1)), Err(Error::InvalidState));
        for _ in 0..2 {
            let e = w.end_frame().unwrap_err();
            assert_eq!(inner(&e), Some(Error::ContentSizeMismatch));
        }
    });
}

/// The writer goes on with its own threads once it has content, so a pool is refused then.
#[test]
fn a_pool_comes_before_the_content() {
    no_hang(|| {
        let content = mixed(14, 4 * BATCH);
        let o = opts(65_536);
        let steps = [Step::Write(0, content.len())];
        let want = reference(&content, &steps, &o, None, None, None);
        let refused = |w: &mut ThreadedWriter<Vec<u8>>| {
            let r = w.set_spawner(|_| panic!("not used"));
            assert_eq!(r, Err(Error::InvalidState));
        };
        let mut w = ThreadedWriter::new(Vec::new(), &o, 3);
        w.write_all(&content[..1]).unwrap();
        refused(&mut w);
        w.write_all(&content[1..]).unwrap();
        refused(&mut w);
        w.end_frame().unwrap();
        refused(&mut w);
        assert!(mem::take(w.get_mut()) == want);
        w.write_all(&content).unwrap();
        assert!(w.finish().unwrap() == want);

        // Before that, the last one counts.
        let mut w = ThreadedWriter::new(Vec::new(), &o, 3);
        w.set_spawner(|_| panic!("not used")).unwrap();
        set_pool(&mut w, Pool::Threads(2));
        w.write_all(&content).unwrap();
        assert!(w.finish().unwrap() == want);
    });
}

/// Dropping a writer ends its threads, at any moment and also if its pool never runs the jobs or runs
/// them afterwards. The frame is cut.
#[test]
fn a_writer_can_be_dropped_at_any_moment() {
    struct Shared(Arc<Mutex<Vec<u8>>>);
    impl Write for Shared {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            self.0.lock().unwrap().extend(buf);
            Ok(buf.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    no_hang(|| {
        let content = mixed(9, 12 * BATCH);
        let o = opts(65_536);
        for n in 0..12 {
            for threads in [1, 2, 8] {
                let out = Arc::new(Mutex::new(Vec::new()));
                let jobs = Arc::new(Mutex::new(Vec::new()));
                for own in [true, false] {
                    out.lock().unwrap().clear();
                    let mut w = ThreadedWriter::new(Shared(out.clone()), &o, threads);
                    if !own {
                        let to = jobs.clone();
                        w.set_spawner(move |job| to.lock().unwrap().push(job))
                            .unwrap();
                    }
                    w.write_all(&content[..n * BATCH + 1]).unwrap();
                    if n % 4 == 3 {
                        w.flush().unwrap();
                    }
                    drop(w);
                    let r = frame::decompress(&out.lock().unwrap(), None, content.len());
                    assert_eq!(r, Err(Error::Truncated));
                }
                let mut jobs = jobs.lock().unwrap();
                assert!(jobs.len() < threads);
                // Some run late, and some never.
                jobs.drain(..).skip(n % 2).for_each(Job::run);
            }
        }
    });
}

/// Many writers in one small pool, all at the same time: each writer runs in the pool that its jobs are
/// for. Nobody waits for a job that cannot start.
#[test]
fn writers_can_fill_the_pool_of_their_jobs() {
    type Task = Box<dyn FnOnce() + Send>;
    no_hang(|| {
        let content = Arc::new(mixed(10, 8 * BATCH));
        let o = opts(16_384);
        let want = reference(
            &content,
            &[Step::Write(0, content.len())],
            &o,
            None,
            None,
            None,
        );
        let want = Arc::new(want);
        let (sender, tasks) = mpsc::channel::<Task>();
        let tasks = Arc::new(Mutex::new(tasks));
        for _ in 0..2 {
            let tasks = tasks.clone();
            thread::spawn(move || loop {
                let task = tasks.lock().unwrap().recv();
                let Ok(task) = task else { return };
                task();
            });
        }
        let (done, all) = mpsc::channel();
        for _ in 0..10 {
            let (content, want, o, done) = (content.clone(), want.clone(), o.clone(), done.clone());
            let pool = sender.clone();
            let write = move || {
                let mut w = ThreadedWriter::new(Vec::new(), &o, 4);
                w.set_spawner(move |job| drop(pool.send(Box::new(|| job.run()))))
                    .unwrap();
                w.write_all(&content).unwrap();
                done.send(w.finish().unwrap() == *want).unwrap();
            };
            sender.send(Box::new(write)).unwrap();
        }
        drop(done);
        assert_eq!(all.into_iter().collect::<Vec<_>>(), [true; 10]);
    });
}

// ------------------------------------------------------------------ in memory

#[test]
fn compress_into_gives_the_bytes_of_compress() {
    no_hang(|| {
        let dict = EncoderDict::new(&gen("text", 77, 3000)).unwrap();
        let content = mixed(11, 700_000);
        for bs in [256, 4096, 65_536] {
            for (checks, index) in [(true, false), (true, true), (false, true), (false, false)] {
                let o = opts(bs).checksum(checks).index(index);
                // It cannot be given any data, so this changes nothing.
                let announced = o.clone().user_data(1000);
                for n in [
                    0, 1, 255, 256, 257, 4096, 65_535, 65_536, 65_537, 131_072, 200_000, 700_000,
                ] {
                    let src = &content[..n];
                    let dict = (n % 3 != 1).then_some(&dict);
                    let want = frame::compress(src, dict, &o).unwrap();
                    assert!(want.len() <= frame::max_frame_len(n, &o));
                    assert_eq!(
                        frame::max_frame_len(n, &announced),
                        frame::max_frame_len(n, &o)
                    );
                    assert!(frame::compress(src, dict, &announced).unwrap() == want);
                    for threads in [0, 1, 2, 3, 8] {
                        let ctx = format!("{n} bytes, {o:?}, {threads} threads");
                        // More room than necessary, and exactly enough.
                        for room in [frame::max_frame_len(n, &o) + 100, want.len()] {
                            let mut out = vec![0xA5; room];
                            let r = frame::compress_into(src, dict, &announced, &mut out, threads);
                            assert_eq!(r, Ok(want.len()), "{ctx}, {room}");
                            assert!(out[..want.len()] == want, "{ctx}, {room}");
                        }
                        // The header only, and one byte too few.
                        for room in [0, 5, 20.min(want.len() - 1), want.len() / 2, want.len() - 1] {
                            let mut out = vec![0; room];
                            let r = frame::compress_into(src, dict, &o, &mut out, threads);
                            assert_eq!(r, Err(Error::OutputTooSmall), "{ctx}, {room}");
                        }
                    }
                }
            }
        }
    });
}

/// Any number of calls of `work`, before or after each other or at the same time, and none at all.
#[test]
fn a_compression_takes_any_help() {
    no_hang(|| {
        let content = mixed(12, 900_000);
        let o = opts(16_384).index(true);
        let want = frame::compress(&content, None, &o).unwrap();
        for threads in [0, 1, 3] {
            for calls in [0, 1, 2, 10] {
                for together in [false, true] {
                    let mut out = vec![0; want.len()];
                    let job = ParCompress::new(&content, None, &o, &mut out, threads).unwrap();
                    if together {
                        thread::scope(|s| {
                            for _ in 0..calls {
                                s.spawn(|| job.work());
                            }
                        });
                    } else {
                        (0..calls).for_each(|_| job.work());
                    }
                    assert_eq!(job.finish(), Ok(want.len()));
                    assert!(out == want, "{threads} threads, {calls} calls");
                }
            }
        }
        // Dropped without `finish`.
        let mut out = vec![0; want.len()];
        drop(ParCompress::new(&content, None, &o, &mut out, 4).unwrap());
        let r = ParCompress::new(&content, None, &o, &mut out[..3], 4);
        assert_eq!(r.err(), Some(Error::OutputTooSmall));
    });
}

/// Any number is fine: far too many threads count as fewer.
#[test]
fn a_number_of_threads_without_sense() {
    no_hang(|| {
        let content = mixed(13, 200_000);
        let o = opts(65_536);
        let want = frame::compress(&content, None, &o).unwrap();
        let mut out = vec![0; want.len()];
        let n = frame::compress_into(&content, None, &o, &mut out, usize::MAX);
        assert_eq!(n, Ok(want.len()));
        assert!(out == want);
        let mut w = ThreadedWriter::new(Vec::new(), &o, usize::MAX);
        set_pool(&mut w, Pool::Inline);
        w.set_content_size(Some(200_000)).unwrap();
        w.write_all(&content).unwrap();
        assert!(w.finish().unwrap() == want);
        let most = |threads| ThreadedWriter::max_memory(0, usize::MAX, threads);
        assert_eq!(most(usize::MAX), most(256));
        assert_eq!(frame::max_frame_len(usize::MAX, &o), usize::MAX);
    });
}

// ------------------------------------------------------------------ the same calls on both

/// `end_frame` means the same for a `Writer` and a `ThreadedWriter`: also with data of the application, an
/// index, `split_frames`, a declared size, frames without content, and an inner writer that fails at each
/// of its calls in turn.
#[test]
fn both_writers_end_frames_alike() {
    type Frame = (Option<u64>, Vec<Step>);
    fn run<W: Frames>(w: &mut W, content: &[u8], frames: &[Frame]) {
        for (i, (size, steps)) in frames.iter().enumerate() {
            if size.is_some() {
                w.size(*size).unwrap();
            }
            go(w, content, steps, true);
            let last = i + 1 == frames.len();
            while let Err(e) = if last { w.complete() } else { w.end() } {
                assert_eq!(inner(&e), None);
                // The frame has no more content, and the next one has not begun.
                let e = w.write(b"x").unwrap_err();
                assert_eq!(inner(&e), Some(Error::InvalidState));
                assert_eq!(w.size(None), Err(Error::InvalidState));
            }
        }
    }
    no_hang(|| {
        let content = mixed(21, 1500);
        let split = Some(512);
        let frames: Vec<Frame> = vec![
            (Some(300), vec![Step::Write(0, 300), Step::Own(10)]),
            (None, vec![Step::Own(20)]),
            (None, vec![Step::Write(0, 1200), Step::Own(5)]),
            (None, vec![Step::Write(7, 519)]),
            (None, vec![Step::Write(0, 400), Step::Flush]),
            (None, vec![]),
            (Some(256), vec![Step::Write(100, 356)]),
            (None, vec![Step::Write(0, 9)]),
        ];
        for index in [false, true] {
            let o = opts(256).index(index).user_data(100);
            let want: Vec<u8> = frames
                .iter()
                .flat_map(|(size, steps)| reference(&content, steps, &o, None, *size, split))
                .collect();
            for error in [None, Some(ErrorKind::Interrupted), Some(ErrorKind::Other)] {
                for most in [usize::MAX, 90] {
                    for fail_at in 1.. {
                        let to = || Flaky::new(most, error, move |i| i == fail_at);
                        let ctx = format!("index {index}, {error:?} at call {fail_at}");
                        let mut one = Writer::new(to(), &o).split_frames(512);
                        run(&mut one, &content, &frames);
                        assert!(one.get_ref().data == want, "{ctx}");
                        let mut calls = one.get_ref().calls;
                        for threads in [1, 3] {
                            let w = ThreadedWriter::new(to(), &o, threads);
                            let mut w = w.split_frames(512);
                            run(&mut w, &content, &frames);
                            assert!(w.get_ref().data == want, "{ctx}, {threads} threads");
                            calls = calls.max(w.get_ref().calls);
                        }
                        if calls < fail_at {
                            break;
                        }
                    }
                }
            }
        }
    });
}

/// `with_dict` and `set_content_size` have the same results and the same errors for both.
#[test]
fn both_writers_take_a_dictionary_and_a_size_alike() {
    const SPLIT: usize = 512;
    const WRONG: Option<Error> = Some(Error::ContentSizeMismatch);
    let content = &mixed(22, 2000)[..];
    let dict = EncoderDict::new(&gen("json", 3, 2000)).unwrap();
    let o = opts(256).index(true).user_data(100);
    let check = |new: &dyn Fn(bool) -> Box<dyn Frames>| {
        let refused = |w: &mut Box<dyn Frames>| {
            assert_eq!(w.size(None), Err(Error::InvalidState));
            assert_eq!(w.size(Some(1)), Err(Error::InvalidState));
        };
        // Not after the first content, and not after an error that stays.
        let mut w = new(false);
        w.size(Some(9)).unwrap();
        w.size(Some(3)).unwrap();
        w.flush().unwrap();
        w.own(b"a").unwrap();
        w.size(Some(2)).unwrap();
        w.write_all(b"x").unwrap();
        refused(&mut w);
        assert_eq!(inner(&w.end().unwrap_err()), WRONG);
        refused(&mut w);
        assert_eq!(inner(&w.write(b"x").unwrap_err()), WRONG);
        assert_eq!(inner(&w.complete().unwrap_err()), WRONG);
        // Too much content.
        let mut w = new(false);
        w.size(Some(2)).unwrap();
        assert_eq!(inner(&w.write(b"xyz").unwrap_err()), WRONG);
        assert_eq!(inner(&w.end().unwrap_err()), WRONG);
        // Not after the end, but for the next frame. That one starts without a size.
        let mut w = new(false);
        w.size(Some(1)).unwrap();
        w.write_all(b"x").unwrap();
        w.complete().unwrap();
        refused(&mut w);
        w.end().unwrap();
        w.write_all(b"xyz").unwrap();
        w.end().unwrap();
        w.size(Some(2)).unwrap();
        w.write_all(b"xy").unwrap();
        w.complete().unwrap();
        // The size allows only the first of several frames, and later ones cannot have one.
        let mut w = new(true);
        w.size(Some(2 * SPLIT as u64)).unwrap();
        assert_eq!(inner(&w.write_all(content).unwrap_err()), WRONG);
        let mut w = new(true);
        w.write_all(&content[..SPLIT + 1]).unwrap();
        refused(&mut w);
    };
    check(&|split| {
        let w = Writer::with_dict(Vec::new(), &o, &dict).unwrap();
        Box::new(if split {
            w.split_frames(SPLIT as u64)
        } else {
            w
        })
    });
    check(&|split| {
        let w = ThreadedWriter::with_dict(Vec::new(), &o, &dict, 3).unwrap();
        Box::new(if split {
            w.split_frames(SPLIT as u64)
        } else {
            w
        })
    });

    let n = content.len();
    let steps = [Step::Write(0, n)];
    for (size, split) in [(Some(n as u64), None), (None, None), (None, Some(512))] {
        let want = reference(content, &steps, &o, Some(&dict), size, split);
        let mut one = Writer::with_dict(Vec::new(), &o, &dict).unwrap();
        let mut many = ThreadedWriter::with_dict(Vec::new(), &o, &dict, 3).unwrap();
        if let Some(n) = split {
            (one, many) = (one.split_frames(n), many.split_frames(n));
        }
        // Taking a size back leaves the rest as it was.
        one.set_content_size(Some(1)).unwrap();
        one.set_content_size(size).unwrap();
        many.set_content_size(size).unwrap();
        one.write_all(content).unwrap();
        many.write_all(content).unwrap();
        assert!(one.finish().unwrap() == want, "{size:?}, {split:?}");
        assert!(many.finish().unwrap() == want, "{size:?}, {split:?}");
    }

    // Data that comes after a write that ended a frame and failed begins the next one. It is a later one.
    fn later<W: Frames>(w: &mut W, content: &[u8]) {
        w.write_all(&content[..SPLIT]).unwrap();
        let _ = w.write(b"x");
        while w.own(b"a").is_err() {}
        assert_eq!(w.size(Some(1)), Err(Error::InvalidState));
    }
    let to = || Flaky::new(usize::MAX, Some(ErrorKind::Other), |i| i == 2);
    later(&mut Writer::new(to(), &o).split_frames(512), content);
    later(
        &mut ThreadedWriter::new(to(), &o, 2).split_frames(512),
        content,
    );
}
