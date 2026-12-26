//! Reading at any position and on several threads (FORMAT.md §2.4, feature `frame`): `Seekable`,
//! `Cursor`, the index that `compress` and `Encoder` write, and `Writer::split_frames`. The memory is
//! in `memory.rs`.
//!
//! Seeds: `SIMDLZ_SEEDS` (default 300), `SIMDLZ_SEED` replays one.

mod common;

use std::collections::HashSet;
use std::io::{self, BufRead, ErrorKind, Read, Seek, SeekFrom, Write};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::thread::{self, ThreadId};

use common::api::{mutate, seeds};
use common::frame::{self as model, Header, Index, Record, CHECKS, MORE, TRAILER};
use common::golden::{self, xxh3};
use common::inputs::{gen, Rng};
use common::stream::{encode_in_pieces, Cuts};
use simdlz::frame::{
    self, Cursor, Decoder, Encoder, FrameOptions, ReadAt, Reader, SeekOptions, Seekable, Writer,
};
use simdlz::{Compressor, Dict, EncoderDict, Error};

// ------------------------------------------------------------------ helpers

const ALL: usize = usize::MAX;

fn opts(checksum: bool, bs: usize) -> FrameOptions {
    let o = FrameOptions::new().checksum(checksum).index(true);
    o.block_size(bs).unwrap()
}

fn dicts() -> (EncoderDict, Dict) {
    let bytes = gen("text", 77, 3000);
    (
        EncoderDict::new(&bytes).unwrap(),
        Dict::new(&bytes).unwrap(),
    )
}

/// The error of the crate inside an `io::Error`.
#[track_caller]
fn inner(e: &io::Error) -> Error {
    *e.get_ref()
        .and_then(|e| e.downcast_ref::<Error>())
        .unwrap_or_else(|| panic!("not an error of simdlz: {e:?}"))
}

fn error<T>(r: io::Result<T>) -> Option<Error> {
    r.err().map(|e| inner(&e))
}

/// A source that is not in memory, as a file is. It gives at most `most` bytes for each read.
struct Slow {
    data: Vec<u8>,
    most: usize,
    /// How many bytes were read, and how often.
    bytes: AtomicU64,
    calls: AtomicU64,
    threads: Mutex<HashSet<ThreadId>>,
}

impl Slow {
    fn new(data: &[u8], most: usize) -> Slow {
        Slow {
            data: data.to_vec(),
            most,
            bytes: AtomicU64::new(0),
            calls: AtomicU64::new(0),
            threads: Mutex::default(),
        }
    }
    fn reset(&self) {
        self.bytes.store(0, Ordering::Relaxed);
        self.calls.store(0, Ordering::Relaxed);
        self.threads.lock().unwrap().clear();
    }
}

impl ReadAt for Slow {
    fn size(&self) -> io::Result<u64> {
        Ok(self.data.len() as u64)
    }
    fn read_at(&self, buf: &mut [u8], at: u64) -> io::Result<usize> {
        self.threads.lock().unwrap().insert(thread::current().id());
        let i = self.calls.fetch_add(1, Ordering::Relaxed);
        if self.most < 1000 && i.is_multiple_of(5) {
            return Err(ErrorKind::Interrupted.into());
        }
        let n = buf.len().min(self.most);
        let n = self.data.read_at(&mut buf[..n], at)?;
        self.bytes.fetch_add(n as u64, Ordering::Relaxed);
        Ok(n)
    }
}

/// A frame with a flush after random lengths.
fn flushed(content: &[u8], o: &FrameOptions, dict: Option<&EncoderDict>, r: &mut Rng) -> Vec<u8> {
    let mut e = dict.map_or_else(|| Encoder::new(o), |d| Encoder::with_dict(o, d).unwrap());
    let (mut at, mut flushes) = (0, vec![]);
    while at < content.len() {
        let most = [30, 3000, 90_000][r.below(3) as usize];
        at += r.range(1, most);
        flushes.push(at.min(content.len()));
    }
    let (mut i, mut o) = (Cuts::Same(100_000), Cuts::Same(70_000));
    encode_in_pieces(&mut e, content, &flushes, &mut i, &mut o)
}

/// Every way to read gives `want`.
fn reads_right<S: ReadAt + Send + Sync>(s: &Seekable<S>, want: &[u8], r: &mut Rng, ctx: &str) {
    assert_eq!(s.content_len(), want.len() as u64, "{ctx}");
    for threads in [0, 3] {
        // What is behind the content stays.
        let mut out = vec![9; want.len() + 5];
        s.decompress_into(&mut out, threads).unwrap();
        assert!(out[..want.len()] == *want, "{ctx}: {threads} threads");
        assert_eq!(out[want.len()..], [9; 5]);
    }
    let mut c = s.cursor();
    let least = r.range(0, 200_000) as u64;
    let mut at = 0;
    for p in s.pieces(least) {
        assert_eq!(p.content().start, at, "{ctx}");
        assert_eq!(p.content_len() as u64, p.content().end - at);
        at = p.content().end;
        assert!(p.content_len() as u64 >= least.max(1) || at == s.content_len());
        let mut out = vec![0; p.content_len()];
        c.decompress_piece(&mut out, &p).unwrap();
        assert!(
            out == want[p.content().start as usize..at as usize],
            "{ctx}"
        );
    }
    assert_eq!(at, s.content_len());
    // A range, in the middle of reading.
    for _ in 0..60 {
        let at = r.range(0, want.len() + 5);
        let most = [1, 100, 5000, 200_000][r.below(4) as usize];
        let mut out = vec![7; r.range(0, most)];
        let n = c.read_at(&mut out, at as u64).unwrap();
        let there = &want[at.min(want.len())..];
        assert_eq!(n, out.len().min(there.len()), "{ctx}");
        assert!(out[..n] == there[..n], "{ctx}: {n} bytes at {at}");

        let here = c.stream_position().unwrap() as usize;
        let b = c.fill_buf().unwrap();
        assert!(*b == want[here..here + b.len()], "{ctx}");
        assert_eq!(b.is_empty(), here == want.len(), "{ctx}");
        let n = r.range(0, b.len());
        c.consume(n);
        let mut b = vec![0; r.range(0, 3000)];
        let n = c.read(&mut b).unwrap();
        let here = c.stream_position().unwrap() as usize;
        assert!(b[..n] == want[here - n..here], "{ctx}");
        assert!(n == b.len() || here == want.len(), "{ctx}");
        if r.below(3) == 0 {
            c.seek(SeekFrom::Start(r.range(0, want.len()) as u64))
                .unwrap();
        }
    }
    c.seek(SeekFrom::End(-(want.len() as i64 / 3))).unwrap();
    let mut rest = Vec::new();
    c.read_to_end(&mut rest).unwrap();
    assert!(rest == want[want.len() - want.len() / 3..], "{ctx}");
}

// ------------------------------------------------------------------ valid frames

#[test]
fn every_way_to_read_gives_the_content() {
    let (ed, d) = dicts();
    let o = SeekOptions::new().dict(&d);
    let path = std::env::temp_dir().join(format!("simdlz-seek-{}", std::process::id()));
    let mut r = Rng::new(1);
    for (bs, checks) in [
        (256, true),
        (4096, false),
        (16_384, true),
        (65_536, true),
        (65_536, false),
    ] {
        let (mut joined, mut content) = (vec![], vec![]);
        for n in [0, 1, bs, 70_000, 400_000] {
            let kind = ["text", "mixed", "random", "json"][r.below(4) as usize];
            let want = gen(kind, n as u64, n);
            let dict = (r.below(2) == 0).then_some(&ed);
            let ctx = format!("{n} B of {kind}, blocks of {bs}, checks {checks}");
            let fo = opts(checks, bs);
            for f in [
                frame::compress(&want, dict, &fo).unwrap(),
                flushed(&want, &fo, dict, &mut r),
            ] {
                // The other readers skip the index.
                assert!(frame::decompress(&f, Some(&d), n).unwrap() == want, "{ctx}");
                let mut dec = Decoder::new();
                dec.set_dict(&d).unwrap();
                let mut back = vec![];
                Reader::with_decoder(&f[..], dec)
                    .read_to_end(&mut back)
                    .unwrap();
                assert!(back == want, "{ctx}");

                reads_right(&Seekable::open(&f[..], &o).unwrap(), &want, &mut r, &ctx);
                reads_right(&Seekable::scan(&f[..], &o).unwrap(), &want, &mut r, &ctx);
                let few = o.clone().max_points(0);
                reads_right(&Seekable::scan(&f[..], &few).unwrap(), &want, &mut r, &ctx);
                joined.extend(f);
                content.extend_from_slice(&want);
            }
        }
        let ctx = format!("joined, blocks of {bs}, checks {checks}");
        reads_right(
            &Seekable::open(&joined[..], &o).unwrap(),
            &content,
            &mut r,
            &ctx,
        );
        reads_right(
            &Seekable::scan(joined.clone(), &o).unwrap(),
            &content,
            &mut r,
            &ctx,
        );
        std::fs::write(&path, &joined).unwrap();
        let file = || std::fs::File::open(&path).unwrap();
        reads_right(&Seekable::open(file(), &o).unwrap(), &content, &mut r, &ctx);
        reads_right(&Seekable::scan(file(), &o).unwrap(), &content, &mut r, &ctx);
        let few = o.clone().max_points(20);
        reads_right(
            &Seekable::open(file(), &few).unwrap(),
            &content,
            &mut r,
            &ctx,
        );
        let slow = || Slow::new(&joined, 777);
        reads_right(&Seekable::open(slow(), &o).unwrap(), &content, &mut r, &ctx);
        reads_right(&Seekable::scan(slow(), &o).unwrap(), &content, &mut r, &ctx);
    }
    std::fs::remove_file(&path).unwrap();
}

/// The index has the bytes that FORMAT.md says: a point for each 64 KiB. `compress` and `Encoder` write
/// the same.
#[test]
fn the_index_has_the_specified_bytes() {
    let (ed, _) = dicts();
    let src = gen("mixed", 3, 700_000);
    for (bs, checks, dict) in [
        (4096, true, None),
        (65_536, true, Some(&ed)),
        (65_536, false, None),
    ] {
        for n in [0, 5, 65_536, 65_537, 700_000] {
            let src = &src[..n];
            let ctx = format!("{n} B, blocks of {bs}, checks {checks}");
            let f = frame::compress(src, dict, &opts(checks, bs)).unwrap();
            let m = model::read_frame(&f, 0, dict.map(|d| d.as_bytes()), n as u64).unwrap();
            let plain = frame::compress(src, dict, &opts(checks, bs).index(false)).unwrap();
            assert_eq!(m.trailers.len(), 1, "{ctx}");
            assert_eq!(m.records.last().unwrap().end, plain.len(), "{ctx}");

            let mut h = Header::new(bs, checks).flag(TRAILER);
            if let Some(d) = dict {
                h = h.dict(d.as_bytes());
            }
            if n > bs {
                h = h.size(n as u64);
            }
            let first = h.bytes().len();
            assert_eq!(f[..first], h.bytes(), "{ctx}");
            let mut index = Index::of(&f, &m);
            index.points.retain(|p| p.0 % 65_536 == 0);
            assert_eq!(index.points.len(), n.saturating_sub(1) / 65_536, "{ctx}");
            let last = match checks {
                true => u32::from_le_bytes(f[plain.len() - 4..plain.len()].try_into().unwrap()),
                false => 0,
            };
            let want = index.trailer(&h, first as u64, last);
            assert!(f[plain.len()..] == want, "{ctx}");

            let mut e = match dict {
                Some(d) => Encoder::with_dict(&opts(checks, bs), d).unwrap(),
                None => Encoder::new(&opts(checks, bs)),
            };
            for out in [1, 45, 300, (1 << 24) - 1] {
                e.reset();
                if n > bs {
                    e.set_content_size(Some(n as u64)).unwrap();
                }
                let mut out = Cuts::Same(out);
                if n < 1 << 17 || matches!(out, Cuts::Same(300..)) {
                    let s = encode_in_pieces(&mut e, src, &[], &mut Cuts::Same(ALL), &mut out);
                    // Without a declared size, a full block needs an empty end.
                    assert!(s == f || n == bs, "{ctx}, {out:?}");
                }
            }
        }
    }
    // A frame that this crate has written, as a whole.
    let f = frame::compress(&src, None, &opts(true, 65_536)).unwrap();
    assert_eq!((f.len(), xxh3(&f)), (GOLDEN.0, GOLDEN.1));
}

const GOLDEN: (usize, u64) = (356_756, 499_176_975_982_422_018);

/// The frame with an index that FORMAT.md §2.7 spells out.
#[test]
fn the_example_of_the_specification() {
    let content = [&b"abcdefgh".repeat(32)[..], b"123"].concat();
    let h = Header::new(256, true).flag(TRAILER);
    let mut block = Vec::new();
    let mut c = Compressor::new();
    c.compress_block_append(&content[..256], None, &mut block)
        .unwrap();
    let rs = [Record::full(block), Record::last(b"123".to_vec(), 3)];
    let mut f = model::write(&h, &rs);
    let last = u32::from_le_bytes(f[f.len() - 4..].try_into().unwrap());
    let index = Index {
        points: vec![(256, 34)],
        content: 259,
        stored: 46,
        others: 0,
    };
    f.extend(index.trailer(&h, 8, last));
    assert_eq!(f, model::examples()[3]);
    let s = Seekable::open(&f[..], &SeekOptions::new()).unwrap();
    reads_right(&s, &content, &mut Rng::new(1), "the example");
    assert_eq!(s.pieces(1).count(), 2);
}

/// Set F2: the crate still writes the recorded frames with an index, and everything reads them.
#[test]
fn f2_golden_frames_with_an_index() {
    let bin = golden::read("frames.bin");
    let d = Dict::new(&golden::train64k()).unwrap();
    let ed = EncoderDict::new(d.as_bytes()).unwrap();
    let place = |l: &golden::Line| l.place.expect("the frames are stored");
    // They follow the frames of F1.
    let mut end = golden::set("F1").iter().map(place).map(|p| p.0 + p.1).max();
    for l in golden::set("F2") {
        let name = &l.name;
        let number = |key| l.kv(key).map(|v| v.parse::<usize>().unwrap());
        let content = gen(
            l.kv("kind").unwrap(),
            number("seed").unwrap() as u64,
            l.raw_len,
        );
        assert_eq!(Some(xxh3(&content)), l.ok_digest(), "{name}");
        let (at, len) = place(&l);
        assert_eq!(Some(at), end, "{name}: frames.bin has no gaps");
        end = Some(at + len);
        let stored = &bin[at..at + len];
        assert_eq!(xxh3(stored), l.block.1, "frames.bin damaged at {name}");

        // Written again.
        let dict = (l.dict != "none").then_some(&ed);
        let o = opts(
            l.kv("checksum") == Some("true"),
            number("block_size").unwrap(),
        );
        let (flush, split) = (number("flush"), number("split"));
        let f = if flush.is_some() || split.is_some() {
            let mut w = Writer::new(Vec::new(), &o);
            if let Some(n) = split {
                w = w.split_frames(n as u64);
            }
            let (a, b) = content.split_at(flush.unwrap_or(0));
            w.write_all(a).unwrap();
            w.flush().unwrap();
            w.write_all(b).unwrap();
            w.finish().unwrap()
        } else {
            frame::compress(&content, dict, &o).unwrap()
        };
        let trailers = number("trailers").unwrap();
        let f = match trailers {
            1 => f,
            _ => {
                let m = model::read_frame(&f, 0, None, ALL as u64).unwrap();
                model::with_trailers(&f, &m, &model::golden_trailers(&m))
            }
        };
        assert!(
            f == stored,
            "{name}: the bytes differ from the recorded ones"
        );

        // The model reads the content, and its index has the same bytes.
        let (mut at, mut back, mut frames) = (0, vec![], 0);
        while at < len {
            let f = &stored[at..];
            let m = model::read_frame(f, 0, dict.map(|d| d.as_bytes()), ALL as u64).unwrap();
            assert_eq!(m.trailers.len(), trailers, "{name}");
            let others = &m.trailers[..trailers - 1];
            let others: Vec<_> = others.iter().map(|t| (t.0, &f[t.1.clone()])).collect();
            assert!(model::with_trailers(f, &m, &others) == f[..m.end], "{name}");
            at += m.end;
            back.extend(m.content);
            frames += 1;
        }
        assert!(back == content, "{name}: the content of the model");
        assert_eq!(Some(frames), number("frames"), "{name}");

        let so = SeekOptions::new().dict(&d);
        let back = frame::decompress(stored, dict.map(|_| &d), l.raw_len);
        assert!(back.unwrap() == content, "{name}");
        let mut r = Rng::new(7);
        let s = Seekable::open(stored, &so).unwrap();
        reads_right(&s, &content, &mut r, name);
        let s = Seekable::scan(stored, &so).unwrap();
        reads_right(&s, &content, &mut r, name);
    }
    // The frames of F3 follow: see `frame_own.rs`.
    assert!(end < Some(bin.len()));
}

/// Data of an application and an index in one frame.
#[test]
fn other_trailers_can_be_before_the_index() {
    let src = gen("text", 1, 2000);
    let h = Header::new(256, true).flag(TRAILER);
    let mut c = Compressor::new();
    let rs: Vec<Record> = src
        .chunks(256)
        .map(|b| {
            let mut v = vec![];
            c.compress_block_append(b, None, &mut v).unwrap();
            if b.len() < 256 {
                Record::last(v, b.len())
            } else {
                Record::full(v)
            }
        })
        .collect();
    let records = model::write(&h, &rs);
    let last = u32::from_le_bytes(records[records.len() - 4..].try_into().unwrap());
    let one = model::own_trailer(&h, MORE, &gen("random", 1, 50_000));
    let two = model::own_trailer(&h, MORE | 0x1_0000, b"");
    let frame = [&records[..], &one, &two, &model::trailer(&h, 0, b"")].concat();
    let m = model::read_frame(&frame, 0, None, 2000).unwrap();
    let mut index = Index::of(&frame, &m);
    index.others = (one.len() + two.len()) as u64;
    let with = |index: &Index, trailers: &[&[u8]]| {
        let index = index.trailer(&h, 8, last);
        [&records[..], &trailers.concat(), &index].concat()
    };
    let f = with(&index, &[&one, &two]);
    let o = SeekOptions::new();
    for f in [f.clone(), [&f[..], &f].concat()] {
        let want = frame::decompress(&f, None, 4000).unwrap();
        let mut r = Rng::new(3);
        reads_right(
            &Seekable::open(&f[..], &o).unwrap(),
            &want,
            &mut r,
            "memory",
        );
        reads_right(
            &Seekable::open(Slow::new(&f, ALL), &o).unwrap(),
            &want,
            &mut r,
            "slow",
        );
        reads_right(
            &Seekable::scan(Slow::new(&f, ALL), &o).unwrap(),
            &want,
            &mut r,
            "scan",
        );
    }
    // The one before the index has to say that another follows, and all must be there.
    let not_more = model::trailer(&h, 0x1_0000, b"");
    let f = with(&index, &[&one, &not_more]);
    assert_eq!(error(Seekable::open(&f[..], &o)), Some(Error::Corrupt));
    let f = with(&index, &[&one[..one.len() - 5], &two, b"12345"]);
    assert!(Seekable::open(&f[..], &o).is_err());
    index.others -= 12;
    let f = with(&index, &[&one, &two]);
    assert!(Seekable::open(&f[..], &o).is_err());
}

// ------------------------------------------------------------------ what a read costs

#[test]
fn a_file_is_read_no_more_than_necessary() {
    let src = gen("mixed", 4, 3_000_000);
    let f = frame::compress(&src, None, &opts(true, 65_536)).unwrap();
    let o = SeekOptions::new();
    let s = Seekable::open(Slow::new(&f, ALL), &o).unwrap();
    // A clone reads from the same source.
    let source = |s: &Seekable<&Slow>, want: (u64, u64), slow: &Slow, pos: u64| {
        slow.reset();
        let mut b = [0; 100];
        assert_eq!(s.cursor().read_at(&mut b, pos).unwrap(), 100);
        let got = (
            slow.calls.load(Ordering::Relaxed),
            slow.bytes.load(Ordering::Relaxed),
        );
        assert!(
            got.0 <= want.0 && got.1 <= want.1,
            "{got:?}, expected {want:?}"
        );
    };
    drop(s);
    let slow = Slow::new(&f, ALL);
    let s = Seekable::open(&slow, &o).unwrap();
    assert!(slow.calls.load(Ordering::Relaxed) <= 2);
    assert!(slow.bytes.load(Ordering::Relaxed) <= 33_000);
    // One read for a block that has a point.
    source(&s, (1, 65_600), &slow, 1_500_000);
    // With a point every few blocks: a short read for each block before it.
    let s = Seekable::scan(&slow, &o.clone().max_points(16)).unwrap();
    source(&s, (12, 65_600 + 11 * 9), &slow, 2_900_000);
}

/// No thread is started for 0 or 1, and never more than there are pieces.
#[test]
fn threads_are_started_only_for_enough_work() {
    let src = gen("mixed", 5, 6 << 20);
    let o = SeekOptions::new();
    for (n, threads, most) in [
        (6 << 20, 0, 1),
        (6 << 20, 1, 1),
        (6 << 20, 3, 3),
        (6 << 20, 1000, 6),
        (300_000, 8, 1),
        (0, 8, 1),
    ] {
        let f = frame::compress(&src[..n], None, &opts(true, 65_536)).unwrap();
        let slow = Slow::new(&f, ALL);
        let s = Seekable::open(&slow, &o).unwrap();
        slow.reset();
        let mut out = vec![0; n];
        s.decompress_into(&mut out, threads).unwrap();
        assert!(out == src[..n]);
        let ids = slow.threads.lock().unwrap();
        assert!(ids.len() <= most, "{n} B: {} threads", ids.len());
        if most == 1 {
            assert!(ids.iter().all(|&id| id == thread::current().id()));
        }
    }
}

/// One open value, eight threads, no copies of it and no lock.
#[test]
fn many_threads_read_at_the_same_time() {
    fn shared<T: Send + Sync + Clone + 'static>(_: &T) {}
    let src = gen("mixed", 6, 2_000_000);
    let f = frame::compress(&src, None, &opts(true, 16_384)).unwrap();
    let s = Seekable::open(f, &SeekOptions::new()).unwrap();
    shared(&s);
    let start = std::sync::Barrier::new(8);
    thread::scope(|scope| {
        for seed in 0..8 {
            let (s, src, start) = (&s, &src, &start);
            scope.spawn(move || {
                let mut r = Rng::new(seed);
                let mut c = s.cursor();
                start.wait();
                for i in 0..200 {
                    let mut b = vec![0; r.range(1, 20_000)];
                    let at = r.range(0, src.len() - b.len());
                    assert_eq!(c.read_at(&mut b, at as u64).unwrap(), b.len());
                    assert!(b == src[at..at + b.len()]);
                    if i % 100 == 0 {
                        let mut out = vec![0; src.len()];
                        s.decompress_into(&mut out, 2).unwrap();
                        assert!(out == *src);
                    }
                }
            });
        }
    });
}

// ------------------------------------------------------------------ errors

/// A source that fails or panics for reads that touch some places.
struct Bad<'a> {
    data: &'a [u8],
    at: &'a [(u64, bool)],
}

impl ReadAt for Bad<'_> {
    fn size(&self) -> io::Result<u64> {
        self.data.size()
    }
    fn read_at(&self, buf: &mut [u8], at: u64) -> io::Result<usize> {
        for &(bad, panics) in self.at {
            if (at..at + buf.len() as u64).contains(&bad) {
                assert!(!panics, "the source panics");
                return Err(io::Error::other(format!("bad place {bad}")));
            }
        }
        self.data.read_at(buf, at)
    }
}

/// The caller gets the first error in the order of the content, whatever thread met it, and a panic of
/// any thread.
#[test]
fn errors_and_panics_of_threads_reach_the_caller() {
    let src = gen("mixed", 7, 9 << 20);
    let f = frame::compress(&src, None, &opts(true, 65_536)).unwrap();
    let o = SeekOptions::new();
    let mut out = vec![0; src.len()];
    let at = |part: usize| (f.len() * part / 10) as u64;
    for threads in [1, 2, 8] {
        let bad = [(at(9), false), (at(4), false), (at(7), false)];
        let s = Seekable::open(Bad { data: &f, at: &bad }, &o).unwrap();
        let e = s.decompress_into(&mut out, threads).unwrap_err();
        assert_eq!(e.to_string(), format!("bad place {}", at(4)));

        // Damage, in several pieces.
        let mut g = f.clone();
        g[at(8) as usize] ^= 1;
        g[at(3) as usize] ^= 1;
        let s = Seekable::open(&g[..], &o).unwrap();
        let e = s.decompress_into(&mut out, threads).unwrap_err();
        assert_eq!(inner(&e), Error::ChecksumMismatch);

        for part in [1, 8] {
            let bad = [(at(part), true)];
            let s = Seekable::open(Bad { data: &f, at: &bad }, &o).unwrap();
            let r = catch_unwind(AssertUnwindSafe(|| s.decompress_into(&mut out, threads)));
            assert!(r.is_err(), "{threads} threads");
        }
        // Nothing of all that stays.
        let s = Seekable::open(&f[..], &o).unwrap();
        s.decompress_into(&mut out, threads).unwrap();
        assert!(out == src);
    }
}

/// A cursor gives the good blocks before the error, and goes on elsewhere.
#[test]
fn a_cursor_goes_on_after_an_error() {
    let src = gen("text", 8, 300_000);
    let f = frame::compress(&src, None, &opts(true, 65_536)).unwrap();
    let m = model::read_frame(&f, 0, None, 300_000).unwrap();
    let bad = [(m.records[2].start as u64 + 9, false)];
    let s = Seekable::open(Bad { data: &f, at: &bad }, &SeekOptions::new()).unwrap();
    let mut c = s.cursor();
    let mut out = vec![0; 300_000];
    for _ in 0..2 {
        assert!(c.read_at(&mut out, 100).is_err());
        c.rewind().unwrap();
        assert_eq!(c.read(&mut out).unwrap(), 2 * 65_536);
        assert!(out[..2 * 65_536] == src[..2 * 65_536]);
        assert!(c.read(&mut out).is_err());
        assert!(c.fill_buf().is_err());
        assert_eq!(c.stream_position().unwrap(), 2 * 65_536);
        c.seek(SeekFrom::Current(65_536)).unwrap();
        let n = c.read(&mut out).unwrap();
        assert!(out[..n] == src[3 * 65_536..]);
    }
    let e = c.seek(SeekFrom::End(-300_001)).unwrap_err();
    assert_eq!(e.kind(), ErrorKind::InvalidInput);
    assert_eq!(c.stream_position().unwrap(), 300_000);
    c.seek(SeekFrom::Start(u64::MAX)).unwrap();
    assert_eq!(c.read(&mut out).unwrap(), 0);
    assert!(c.fill_buf().unwrap().is_empty());
    assert!(c.seek(SeekFrom::Current(1)).is_err());
    assert_eq!(c.read_at(&mut out, u64::MAX).unwrap(), 0);
}

/// `consume` takes what `fill_buf` returned, whatever was read in between. That is the contract of
/// `BufRead`, and `read_at` and `decompress_piece` do not move the position.
#[test]
fn consume_after_other_reads() {
    let src = gen("text", 10, 400_000);
    let mut runs = 0;
    for bs in [4096, 65_536] {
        let mut f = frame::compress(&src, None, &opts(true, bs)).unwrap();
        // The last block is damaged.
        let m = model::read_frame(&f, 0, None, 400_000).unwrap();
        f[m.records.last().unwrap().start + 9] ^= 1;
        let s = Seekable::open(&f[..], &SeekOptions::new()).unwrap();
        let pieces: Vec<_> = s.pieces(1).collect();
        let far = &pieces[3];
        type Between<'a> = &'a dyn Fn(&mut Cursor<&'a [u8]>);
        let read_at: Between = &|c| {
            let mut b = [0; 4];
            assert_eq!(c.read_at(&mut b, 300_001).unwrap(), 4);
            assert_eq!(b, src[300_001..300_005]);
        };
        let direct: Between = &|c| {
            let mut b = vec![0; 100_000];
            assert_eq!(c.read_at(&mut b, 131_072).unwrap(), b.len());
            assert!(b == src[131_072..231_072]);
        };
        let piece: Between = &|c| {
            let mut b = vec![0; far.content_len()];
            c.decompress_piece(&mut b, far).unwrap();
            let at = far.content().start as usize;
            assert!(b == src[at..at + b.len()]);
        };
        let fails: Between = &|c| assert!(c.read_at(&mut [0], 399_999).is_err());
        let away: Between = &|c| {
            let here = c.stream_position().unwrap();
            c.seek(SeekFrom::Start(200_000)).unwrap();
            c.seek(SeekFrom::Start(here)).unwrap();
        };
        let orders: [&[Between]; 8] = [
            &[],
            &[read_at],
            &[direct],
            &[piece],
            &[fails],
            &[away],
            &[read_at, piece],
            &[piece, read_at, direct],
        ];
        for (i, order) in orders.iter().enumerate() {
            for start in [0, 100, 70_000] {
                let ctx = format!("blocks of {bs}, order {i}, from {start}");
                let mut c = s.cursor();
                c.seek(SeekFrom::Start(start as u64)).unwrap();
                let there = c.fill_buf().unwrap().to_vec();
                assert_eq!(there.len(), bs - start % bs, "{ctx}");
                order.iter().for_each(|f| f(&mut c));
                c.consume(8);
                assert_eq!(c.stream_position().unwrap(), start as u64 + 8, "{ctx}");
                // In two parts, with the same in between.
                order.iter().for_each(|f| f(&mut c));
                c.consume(5);
                let mut at = start + 13;
                assert_eq!(c.stream_position().unwrap(), at as u64, "{ctx}");
                let b = c.fill_buf().unwrap();
                assert!(b[..] == src[at..at + b.len()] && !b.is_empty(), "{ctx}");
                // Never more than was returned.
                order.iter().for_each(|f| f(&mut c));
                c.consume(ALL);
                at = start + there.len();
                assert_eq!(c.stream_position().unwrap(), at as u64, "{ctx}");
                c.consume(1);
                assert_eq!(c.stream_position().unwrap(), at as u64, "{ctx}");
                let mut b = [0; 50];
                assert_eq!(c.read(&mut b).unwrap(), 50, "{ctx}");
                assert_eq!(b, src[at..at + 50], "{ctx}");
                runs += 1;
            }
        }
        // Behind a `fill_buf` that failed, and where it returned nothing, there is nothing to take.
        let mut c = s.cursor();
        c.fill_buf().unwrap();
        c.seek(SeekFrom::Start(399_999)).unwrap();
        c.consume(1);
        assert!(c.fill_buf().is_err());
        c.consume(1);
        assert_eq!(c.stream_position().unwrap(), 399_999);
        c.seek(SeekFrom::End(0)).unwrap();
        assert!(c.fill_buf().unwrap().is_empty());
        c.consume(1);
        assert_eq!(c.stream_position().unwrap(), 400_000);
    }
    assert_eq!(runs, 48);
}

/// A piece uses the memory of the block that a cursor keeps for small reads.
#[test]
fn small_reads_around_a_piece() {
    let src = gen("text", 11, 300_000);
    for bs in [256, 4096, 65_536] {
        let f = frame::compress(&src, None, &opts(true, bs)).unwrap();
        let s = Seekable::open(&f[..], &SeekOptions::new()).unwrap();
        for p in s.pieces(1) {
            let mut c = s.cursor();
            let mut b = [0; 100];
            for at in [0, 100] {
                assert_eq!(c.read(&mut b).unwrap(), 100);
                assert_eq!(b, src[at..at + 100], "blocks of {bs}, {p:?}");
                let mut out = vec![0; p.content_len()];
                c.decompress_piece(&mut out, &p).unwrap();
                assert!(out == src[p.content().start as usize..p.content().end as usize]);
            }
        }
    }
}

#[test]
fn wrong_calls_are_errors() {
    let (a, b) = (gen("text", 1, 400_000), gen("text", 1, 200_000));
    let open = |c: &[u8], bs| {
        let f = frame::compress(c, None, &opts(true, bs)).unwrap();
        Seekable::open(f, &SeekOptions::new()).unwrap()
    };
    let (sa, sb) = (open(&a, 65_536), open(&b, 65_536));
    let mut out = vec![0; 400_000];
    for threads in [1, 4] {
        let r = sa.decompress_into(&mut out[..399_999], threads);
        assert_eq!(error(r), Some(Error::OutputTooSmall));
    }
    let pieces: Vec<_> = sa.pieces(1).collect();
    assert_eq!(pieces.len(), 7);
    let mut c = sb.cursor();
    for (i, p) in pieces.iter().enumerate() {
        let r = c.decompress_piece(&mut out, p);
        // The first ones are at the same places in both.
        assert_eq!(error(r), (i >= 3).then_some(Error::InvalidParams), "{i}");
        let r = sa
            .cursor()
            .decompress_piece(&mut out[..p.content_len() - 1], p);
        assert_eq!(error(r), Some(Error::OutputTooSmall));
    }
}

/// What `open` and `scan` say about bytes that they cannot use, and the limits.
#[test]
fn what_cannot_be_opened() {
    let (ed, d) = dicts();
    let src = gen("text", 9, 100_000);
    let o = SeekOptions::new();
    let plain = frame::compress(&src, None, &opts(true, 4096).index(false)).unwrap();
    let f = frame::compress(&src, Some(&ed), &opts(true, 4096)).unwrap();
    let open = |b: &[u8], o: &SeekOptions| {
        let slow = Slow::new(b, ALL);
        let e = error(Seekable::open(b, o));
        assert_eq!(error(Seekable::open(&slow, o)), e);
        let scan = error(Seekable::scan(b, o));
        assert_eq!(error(Seekable::scan(&slow, o)), scan);
        (e, scan)
    };
    let both = |e| (Some(e), Some(e));
    let no_index = |e| (Some(Error::NoIndex), e);
    assert_eq!(open(b"", &o), both(Error::Truncated));
    assert_eq!(open(b"SDL", &o), no_index(Some(Error::Truncated)));
    assert_eq!(open(&[7; 1000], &o), no_index(Some(Error::BadMagic)));
    assert_eq!(open(&plain, &o), no_index(None));
    assert_eq!(open(&f, &o), both(Error::DictRequired));
    let od = o.clone().dict(&d);
    let other = Dict::new(b"another").unwrap();
    assert_eq!(open(&f, &o.clone().dict(&other)), both(Error::DictMismatch));
    assert_eq!(open(&f, &od), (None, None));
    assert_eq!(open(&[&plain[..], &f].concat(), &od), no_index(None));
    assert_eq!(open(&[&f[..], &plain].concat(), &od), no_index(None));
    assert_eq!(
        open(&[&f[..], b"\0"].concat(), &od),
        no_index(Some(Error::BadMagic))
    );

    let small = od.clone().max_block_size(4095);
    assert_eq!(open(&f, &small), both(Error::LimitExceeded));
    let two = [&f[..], &f].concat();
    for (max, ok) in [(200_000, true), (199_999, false), (99_999, false)] {
        let want = if ok {
            (None, None)
        } else {
            both(Error::LimitExceeded)
        };
        assert_eq!(open(&two, &od.clone().max_content(max)), want, "{max}");
    }
    // Each frame keeps a point.
    let many = |n| {
        frame::compress(b"x", None, &opts(true, 256))
            .unwrap()
            .repeat(n)
    };
    assert_eq!(open(&many(16), &o.clone().max_points(16)), (None, None));
    let few = o.clone().max_points(16);
    assert_eq!(open(&many(17), &few), both(Error::LimitExceeded));
    let empty = frame::compress(b"", None, &opts(true, 256))
        .unwrap()
        .repeat(100);
    assert_eq!(open(&empty, &few), (None, None));
    let s = Seekable::open(&empty[..], &few).unwrap();
    assert_eq!((s.content_len(), s.pieces(1).count()), (0, 0));
    s.decompress_into(&mut [], 8).unwrap();
}

/// Sources that break the rules of `ReadAt`.
#[test]
fn a_source_that_lies_gives_errors() {
    struct Lies {
        data: Vec<u8>,
        size: u64,
        more: usize,
        memory: bool,
    }
    impl ReadAt for Lies {
        fn size(&self) -> io::Result<u64> {
            Ok(self.size)
        }
        fn read_at(&self, buf: &mut [u8], at: u64) -> io::Result<usize> {
            Ok(self.data.read_at(buf, at)?.saturating_add(self.more))
        }
        fn bytes(&self) -> Option<&[u8]> {
            self.memory.then_some(&self.data)
        }
    }
    let src = gen("text", 2, 200_000);
    let f = frame::compress(&src, None, &opts(true, 4096)).unwrap();
    let len = f.len() as u64;
    let o = SeekOptions::new();
    for size in [
        len,
        len - 1,
        len + 1,
        2 * len,
        1 << 40,
        u64::MAX - 1,
        u64::MAX,
    ] {
        for more in [0, 1, ALL] {
            for memory in [false, true] {
                let lies = || Lies {
                    data: f.clone(),
                    size,
                    more,
                    memory,
                };
                let right = size == len && (memory || more == 0);
                assert_eq!(Seekable::open(lies(), &o).is_ok(), right, "{size}, {more}");
                assert_eq!(Seekable::scan(lies(), &o).is_ok(), right, "{size}, {more}");
            }
        }
    }
    // It gets shorter, or starts to lie, after it was opened.
    for (keep, more, memory) in [
        (0, 0, false),
        (100_000, 0, false),
        (0, 0, true),
        (ALL, 9, false),
    ] {
        struct Later<'a>(&'a Lies, &'a std::sync::atomic::AtomicBool, &'a Lies);
        impl ReadAt for Later<'_> {
            fn size(&self) -> io::Result<u64> {
                self.0.size()
            }
            fn read_at(&self, buf: &mut [u8], at: u64) -> io::Result<usize> {
                if self.1.load(Ordering::Relaxed) {
                    self.2
                } else {
                    self.0
                }
                .read_at(buf, at)
            }
            fn bytes(&self) -> Option<&[u8]> {
                if self.1.load(Ordering::Relaxed) {
                    self.2
                } else {
                    self.0
                }
                .bytes()
            }
        }
        let first = Lies {
            data: f.clone(),
            size: len,
            more: 0,
            memory,
        };
        let then = Lies {
            data: f[..keep.min(f.len())].to_vec(),
            size: len,
            more,
            memory,
        };
        let late = std::sync::atomic::AtomicBool::new(false);
        let s = Seekable::open(Later(&first, &late, &then), &o).unwrap();
        late.store(true, Ordering::Relaxed);
        let mut out = vec![0; src.len()];
        assert!(s.decompress_into(&mut out, 2).is_err());
        assert!(s.cursor().read_at(&mut out[..10], 190_000).is_err());
    }
}

// ------------------------------------------------------------------ damage

/// All ways to read give an error or the right content. Returns whether opening and a whole read were
/// right. With `partial`, reads of a part must be right too.
fn right_or_error(f: &[u8], want: &[u8], partial: bool, r: &mut Rng, ctx: &str) -> bool {
    // What it claims decides how much is allocated here, so there is a limit.
    let o = SeekOptions::new().max_content(4 * want.len() as u64 + 1000);
    let mut right = false;
    for scan in [false, true] {
        let s = match scan {
            false => Seekable::open(f, &o),
            true => Seekable::scan(f, &o),
        };
        let Ok(s) = s else { continue };
        let mut out = vec![0; s.content_len() as usize];
        if s.decompress_into(&mut out, r.range(1, 3)).is_ok() {
            // Whatever the index said, this is what the other function says.
            let once = frame::decompress(f, None, ALL);
            assert!(
                once.as_ref() == Ok(&out),
                "{ctx}: other content than decompress"
            );
            right |= !scan && out == want;
        }
        let mut c = s.cursor();
        for _ in 0..8 {
            let at = r.range(0, want.len());
            let mut out = vec![0; r.range(1, 3000)];
            if let Ok(n) = c.read_at(&mut out, at as u64) {
                let there = want.get(at..at + n);
                assert!(
                    !partial || there == Some(&out[..n]),
                    "{ctx}: {n} wrong bytes at {at}"
                );
            }
        }
    }
    right
}

/// Every bit and every cut of small frames. Damage in an index is always found.
#[test]
fn no_damage_gives_wrong_content() {
    let src = gen("text", 10, 1500);
    let mut r = Rng::new(9);
    // With a point for each block, which the crate does not write for blocks of this size.
    let h = Header::new(256, true).flag(TRAILER);
    let mut f = flushed(&src, &opts(true, 256).index(false), None, &mut r);
    f = {
        let m = model::read_frame(&f, 0, None, 1500).unwrap();
        let rs: Vec<Record> = m
            .records
            .iter()
            .map(|r| record(&f[r.start..r.end - 4]))
            .collect();
        model::write(&h, &rs)
    };
    let last = u32::from_le_bytes(f[f.len() - 4..].try_into().unwrap());
    let with_end = [&f[..], &model::trailer(&h, 0, b"")].concat();
    let m = model::read_frame(&with_end, 0, None, 1500).unwrap();
    let index = Index::of(&f, &m);
    assert!(index.points.len() >= 5);
    f.extend(index.trailer(&h, 8, last));
    let joined = [
        &f[..],
        &frame::compress(b"end", None, &opts(true, 256)).unwrap(),
    ]
    .concat();
    for (f, want) in [(f, src.clone()), (joined, [&src[..], b"end"].concat())] {
        assert!(right_or_error(&f, &want, true, &mut r, "no damage"));
        let mut g = f.clone();
        for bit in 0..f.len() * 8 {
            g[bit / 8] ^= 1 << (bit % 8);
            let ctx = format!("bit {bit} of {}", f.len() * 8);
            assert!(
                !right_or_error(&g, &want, true, &mut r, &ctx),
                "{ctx}: not found"
            );
            g[bit / 8] ^= 1 << (bit % 8);
        }
        for k in 0..f.len() {
            // Cut between two frames, it is one whole frame.
            let ctx = format!("cut at {k} of {}", f.len());
            let ok = right_or_error(&f[..k], &want, true, &mut r, &ctx);
            assert!(!ok, "{ctx}");
        }
    }
}

/// The record with these bytes, without its check.
fn record(b: &[u8]) -> Record {
    let word = u32::from_le_bytes([b[0], b[1], b[2], 0]);
    let stored = word >> 17 != 0 && word & model::TOTAL != 0;
    let raw_len = stored.then(|| u16::from_le_bytes([b[3], b[4]]) as usize + 1);
    Record {
        word,
        raw_len,
        block: b[if stored { 5 } else { 3 }..].to_vec(),
    }
}

/// Indexes that lie, with checks that fit: each number wrong, near the right one or anywhere.
#[test]
fn an_index_that_lies_gives_no_wrong_content() {
    let (mut opened, mut whole) = (0, 0);
    let seeds = seeds(300);
    for &seed in &seeds {
        let mut r = Rng::new(seed ^ 0x1DE);
        let ctx = format!("replay with SIMDLZ_SEED={seed}");
        let n = r.range(1, 6000);
        let src = gen("text", seed, n);
        // Without checks in the records, a partial read has to believe the index.
        let checks = r.below(4) > 0;
        let f = flushed(&src, &opts(checks, 256).index(false), None, &mut r);
        let m = model::read_frame(&f, 0, None, n as u64).unwrap();
        let check = if checks { 4 } else { 0 };
        let rs: Vec<Record> = m
            .records
            .iter()
            .map(|r| record(&f[r.start..r.end - check]))
            .collect();
        let h = Header::new(256, checks).flag(TRAILER);
        assert_eq!(h.flags & CHECKS != 0, checks);
        let mut f = model::write(&h, &rs);
        let last = match checks {
            true => u32::from_le_bytes(f[f.len() - 4..].try_into().unwrap()),
            false => 0,
        };
        let good = Index::of(&f, &m);
        for _ in 0..10 {
            let mut x = good.clone();
            if r.below(3) == 0 {
                let keep = r.range(1, 4);
                let mut i = 0;
                x.points.retain(|_| {
                    i += 1;
                    i % keep == 0
                });
            }
            for _ in 0..r.below(3) {
                let mut wrong = |v: u64| match r.below(4) {
                    0 => v.wrapping_add(r.range(0, 10) as u64).wrapping_sub(5),
                    1 => v ^ 1 << r.below(64),
                    2 => r.below(2 * n as u64),
                    _ => u64::MAX - r.below(3),
                };
                let (a, b) = (wrong(x.content), wrong(x.stored));
                let c = wrong(0);
                let k = x.points.len() as u64;
                match r.below(8) {
                    0 => x.content = a,
                    1 => x.stored = b,
                    2 => x.others = c,
                    3 if k > 0 => {
                        x.points.remove(r.below(k) as usize);
                    }
                    4 if k > 0 => {
                        let i = r.below(k) as usize;
                        x.points.insert(i, x.points[i]);
                    }
                    5 if k > 0 => {
                        let i = r.below(k) as usize;
                        let delta = r.range(0, 600) as u64;
                        x.points[i].0 = x.points[i].0.wrapping_add(delta).wrapping_sub(300);
                    }
                    6 if k > 1 => {
                        let (i, j) = (r.below(k) as usize, r.below(k) as usize);
                        x.points[i].1 = x.points[j].1;
                    }
                    _ if k > 0 => {
                        let i = r.below(k) as usize;
                        x.points[i].1 = x.points[i].1.wrapping_add(r.range(0, 40) as u64);
                    }
                    _ => {}
                }
            }
            let end = f.len();
            f.extend(x.trailer(&h, 8, last));
            opened += Seekable::open(&f[..], &SeekOptions::new()).is_ok() as usize;
            whole += right_or_error(&f, &src, checks, &mut r, &ctx) as usize;
            // The same with damage in the whole.
            let g = mutate(&mut r, &f);
            right_or_error(&g, &src, false, &mut r, &ctx);
            f.truncate(end);
        }
    }
    if seeds.len() >= 100 {
        let all = seeds.len() * 10;
        assert!(
            opened > whole && whole > all / 4 && opened < all,
            "{opened}, {whole} of {all}"
        );
    }
}

/// Numbers in an index that are too large, too many, or not in their shortest form.
#[test]
fn an_index_of_the_wrong_form_is_an_error() {
    let h = Header::new(256, true).flag(TRAILER);
    let rs = [Record::short(vec![7; 9], 9), Record::last(vec![7; 9], 9)];
    let f = model::write(&h, &rs);
    let last = u32::from_le_bytes(f[f.len() - 4..].try_into().unwrap());
    let stored = f.len() as u64;
    // The opaque bytes: `points`, then a footer with these numbers.
    let with = |points: &[u8], count: u32, n: Option<u32>, tag: u32| {
        let mut b = points.to_vec();
        b.extend(count.to_le_bytes());
        for v in [18, stored, 0] {
            b.extend(v.to_le_bytes());
        }
        b.extend(n.unwrap_or(b.len() as u32 + 12).to_le_bytes());
        let head = model::trailer_head(&h, 0, 0);
        let hash = u32::from_le_bytes(head[8..].try_into().unwrap());
        let hash = hash.wrapping_sub(model::low32(&[0; 8]));
        b.extend(
            model::low32(&b)
                .wrapping_add(hash)
                .wrapping_add(last)
                .to_le_bytes(),
        );
        b.extend(b"SDLX");
        [&f[..], &model::trailer(&h, tag, &b)].concat()
    };
    let o = SeekOptions::new();
    let r = |f: &[u8]| error(Seekable::open(f, &o));
    assert_eq!(r(&with(&[9, 18], 1, None, 1)), None);
    assert_eq!(r(&with(&[], 0, None, 1)), None);
    let corrupt = Some(Error::Corrupt);
    for (points, count) in [
        (&[0x89, 0, 18][..], 1), // A number with a byte too many.
        (&[9, 18, 0], 1),
        (&[9], 1),
        (&[9, 18], 0),
        (&[9, 18], 2),
        (&[9, 18], u32::MAX),
        (&[0xFF; 20], 1),
        (&[0, 18], 1),
        (&[18, 18], 1),
        (&[9, 0], 1),
        (&[9, 36], 1),
    ] {
        assert_eq!(
            r(&with(points, count, None, 1)),
            corrupt,
            "{points:?}, {count}"
        );
    }
    for n in [0, 39, 40, 41, 43, 82, 83, u32::MAX] {
        assert!(r(&with(&[9, 18], 1, Some(n), 1)).is_some(), "n = {n}");
    }
    for tag in [0, 2, 1 | MORE] {
        assert_eq!(r(&with(&[9, 18], 1, None, tag)), corrupt, "tag {tag}");
    }
    // More points than any index may have, in a file that is long enough for them.
    let many = [1, 8].repeat(65_537);
    assert_eq!(r(&with(&many, 65_537, None, 1)), corrupt);
}

// ------------------------------------------------------------------ several frames

/// Gives errors at some calls, and takes few bytes.
struct Flaky {
    data: Vec<u8>,
    calls: usize,
    errors: bool,
}

impl Write for Flaky {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.calls += 1;
        match self.calls % 4 {
            1 if self.errors => Err(ErrorKind::WouldBlock.into()),
            2 if self.errors => Err(ErrorKind::Interrupted.into()),
            _ => {
                let n = if self.errors {
                    buf.len().min(100)
                } else {
                    buf.len()
                };
                self.data.extend(&buf[..n]);
                Ok(n)
            }
        }
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Repeats a call until it is not told to wait.
fn insist<T>(mut f: impl FnMut() -> io::Result<T>) -> T {
    loop {
        match f() {
            Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::Interrupted) => {}
            r => return r.unwrap(),
        }
    }
}

#[test]
fn a_writer_splits_long_content_into_frames() {
    let src = gen("text", 12, 5000);
    let o = opts(true, 256);
    for (n, split, frames) in [
        (0, 1000, vec![0]),
        (999, 1000, vec![999]),
        (1000, 1000, vec![1000]),
        (1001, 1000, vec![1000, 1]),
        (5000, 1024, vec![1024, 1024, 1024, 1024, 904]),
        (2048, 1024, vec![1024, 1024]),
        (600, 0, vec![256, 256, 88]),
        (5000, u64::MAX, vec![5000]),
    ] {
        // Each frame is the one that an encoder writes for its part.
        let (mut want, mut at) = (vec![], 0);
        for &k in &frames {
            let mut e = Encoder::new(&o);
            let (mut i, mut out) = (Cuts::Same(ALL), Cuts::Same(9000));
            want.extend(encode_in_pieces(
                &mut e,
                &src[at..at + k],
                &[],
                &mut i,
                &mut out,
            ));
            at += k;
        }
        for errors in [false, true] {
            for piece in [1, 300, ALL] {
                let ctx = format!("{n} B, frames of {split}, pieces of {piece}, errors {errors}");
                let inner = Flaky {
                    data: vec![],
                    calls: 0,
                    errors,
                };
                let mut w = Writer::new(inner, &o).split_frames(split);
                for part in src[..n].chunks(piece.min(n.max(1))) {
                    let mut part = part;
                    while !part.is_empty() {
                        let k = insist(|| w.write(part));
                        assert!(k > 0, "{ctx}");
                        part = &part[k..];
                    }
                }
                insist(|| w.try_finish());
                assert!(w.write(b"x").is_err(), "{ctx}");
                insist(|| w.try_finish());
                assert!(w.get_ref().data == want, "{ctx}");
            }
        }
        let s = Seekable::open(&want[..], &SeekOptions::new()).unwrap();
        reads_right(&s, &src[..n], &mut Rng::new(1), "split");
    }
    // Flushes change nothing about where the frames end, also right at the end of one.
    let inner = Flaky {
        data: vec![],
        calls: 0,
        errors: true,
    };
    let mut w = Writer::new(inner, &o).split_frames(1000);
    for part in src.chunks(250) {
        let mut part = part;
        while !part.is_empty() {
            let k = insist(|| w.write(part));
            part = &part[k..];
        }
        insist(|| w.flush());
        insist(|| w.flush());
    }
    insist(|| w.try_finish());
    insist(|| w.flush());
    let f = &w.get_ref().data;
    assert!(frame::decompress(f, None, 5000).unwrap() == src);
    let (mut at, mut sizes) = (0, vec![]);
    while at < f.len() {
        let m = model::read_frame(f, at, None, 5000).unwrap();
        sizes.push(m.content.len());
        at = m.end;
    }
    assert_eq!(sizes, [1000; 5]);
}

/// A declared size belongs to the first frame, so there can be no second one.
#[test]
fn a_declared_size_and_several_frames() {
    let sized = |n| {
        let mut e = Encoder::new(&opts(true, 256));
        e.set_content_size(Some(n)).unwrap();
        Writer::with_encoder(Vec::new(), e).split_frames(1000)
    };
    let mut w = sized(600);
    w.write_all(&[1; 600]).unwrap();
    let f = w.finish().unwrap();
    assert_eq!(frame::decompress(&f, None, ALL).unwrap(), [1; 600]);
    // Also the size of the first frame, and that of all of the content.
    for size in [600, 1000, 2000, 3000] {
        let e = sized(size).write_all(&[1; 2000]).unwrap_err();
        assert_eq!(inner(&e), Error::ContentSizeMismatch, "{size}");
    }
}
