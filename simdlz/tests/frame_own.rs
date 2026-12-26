//! Data of an application in the trailers of a frame (FORMAT.md §2.4, feature `frame`): writing with
//! `Encoder` and `Writer`, reading with `Decoder`, `Reader` and `Seekable`. The memory is in `memory.rs`.

mod common;

use std::io::{self, BufRead, ErrorKind, Read, Write};
use std::sync::atomic::{AtomicU64, Ordering};

use common::frame::{self as model, Header, Record, MORE, TRAILER};
use common::golden;
use common::inputs::gen;
use common::stream::{decode_in_pieces, encode_in_pieces, Cuts};
use simdlz::frame::{
    self, Decoder, Encoder, FrameOptions, ReadAt, Reader, SeekOptions, Seekable, Status,
    ThreadedWriter, UserData, Writer,
};
use simdlz::{Dict, EncoderDict, Error};

const ALL: usize = usize::MAX;
const TAG: u32 = 0x1234_5678;
/// Longer than any buffer.
const LONG: usize = 300_000;

#[track_caller]
fn inner(e: &io::Error) -> Error {
    *e.get_ref()
        .and_then(|e| e.downcast_ref::<Error>())
        .unwrap_or_else(|| panic!("not an error of simdlz: {e:?}"))
}

fn plain(d: &[UserData]) -> Vec<(u32, u64, &[u8])> {
    d.iter().map(|d| (d.tag, d.at, &d.bytes[..])).collect()
}

fn take_all(d: &mut Decoder) -> Vec<UserData> {
    std::iter::from_fn(|| d.take_user_data()).collect()
}

/// All lengths, several entries, and every option of a frame. The reference reader finds the entries,
/// whoever does not ask for them reads the content as without them, and nobody reads the content for them.
#[test]
fn entries_come_back_from_every_frame() {
    let bytes = gen("text", 77, 3000);
    let (ed, dict) = (
        EncoderDict::new(&bytes).unwrap(),
        Dict::new(&bytes).unwrap(),
    );
    let long = gen("random", 1, LONG);
    let sets: [&[(u32, &[u8])]; 6] = [
        &[],
        &[(TAG, b"")],
        &[(0, b"x")],
        &[
            (TAG, b"one"),
            (0, b"private"),
            (TAG, b"two"),
            (u32::MAX >> 1, b""),
        ],
        &[(0x1_0000, &long)],
        &[(TAG, &long), (TAG, &long[..5000]), (TAG, &long[1..])],
    ];
    for n in [0, 700, 70_000] {
        let src = gen("mixed", 2, n);
        for bits in 0..8 {
            let (index, checks, with_dict) = (bits & 1 > 0, bits & 2 > 0, bits & 4 > 0);
            let o = FrameOptions::new().block_size(4096).unwrap();
            let o = o.checksum(checks).index(index);
            let new = |o: &FrameOptions| match with_dict {
                true => Encoder::with_dict(o, &ed).unwrap(),
                false => Encoder::new(o),
            };
            let without = {
                let mut e = new(&o);
                encode_in_pieces(
                    &mut e,
                    &src,
                    &[],
                    &mut Cuts::Same(ALL),
                    &mut Cuts::Same(9999),
                )
            };
            let mut e = new(&o.clone().user_data(1 << 20));
            for (i, set) in sets.iter().enumerate() {
                let ctx = format!("set {i}, {n} B, options {bits:#b}");
                e.reset();
                for (tag, data) in *set {
                    e.add_user_data(*tag, data).unwrap();
                }
                let out = [1, 100, 9999][i % 3];
                let (mut whole, mut out) = (Cuts::Same(ALL), Cuts::Same(out));
                let f = encode_in_pieces(&mut e, &src, &[], &mut whole, &mut out);
                let used: usize = set.iter().map(|d| 16 + d.1.len()).sum();
                let base = without.len();
                // Only a frame that announced data and has none needs a trailer that says nothing.
                let nothing = if set.is_empty() && !index { 12 } else { 0 };
                assert_eq!(f.len(), base + used + nothing, "{ctx}");

                let model_dict = with_dict.then_some(&bytes[..]);
                let m = model::read_frame(&f, 0, model_dict, 1 << 20).unwrap();
                assert!(m.content == src && m.end == f.len(), "{ctx}");
                let own: Vec<(u32, &[u8])> = m
                    .trailers
                    .iter()
                    .filter_map(|(tag, at)| {
                        let data = model::own_data(m.h, *tag, &f[at.clone()])?;
                        Some((*tag, data.unwrap()))
                    })
                    .collect();
                assert_eq!(own, *set, "{ctx}");
                if nothing > 0 {
                    assert_eq!(m.trailers, [(2, f.len()..f.len())], "{ctx}");
                }

                let dict = with_dict.then_some(&dict);
                assert!(frame::decompress(&f, dict, n).as_ref() == Ok(&src), "{ctx}");
                let want: Vec<(u32, u64, &[u8])> =
                    set.iter().map(|d| (d.0, n as u64, d.1)).collect();
                for cuts in [1, 3000, ALL] {
                    if cuts == 1 && f.len() > 10_000 {
                        continue;
                    }
                    let mut d = Decoder::new();
                    if let Some(dict) = dict {
                        d.set_dict(dict).unwrap();
                    }
                    d.keep_user_data(&[0, TAG, 0x1_0000, u32::MAX >> 1, 1, 2], 1 << 20);
                    let (mut i, mut o) = (Cuts::Same(cuts), Cuts::Same(5000));
                    let (content, r) = decode_in_pieces(&mut d, &f, &mut i, &mut o);
                    assert!(
                        content == src && r == Ok(f.len()),
                        "{ctx}, pieces of {cuts}"
                    );
                    assert_eq!(plain(&take_all(&mut d)), want, "{ctx}, pieces of {cuts}");
                    assert_eq!(d.take_user_data(), None);
                }
                let mut so = SeekOptions::new();
                if let Some(dict) = dict {
                    so = so.dict(dict);
                }
                for scan in [false, true] {
                    let s = match scan {
                        true => Seekable::scan(&f[..], &so),
                        false if index => Seekable::open(&f[..], &so),
                        false => continue,
                    };
                    let s = s.unwrap();
                    for tag in [0, TAG, 0x1_0000, 0x1_0001] {
                        let want: Vec<_> = want.iter().filter(|d| d.0 == tag).copied().collect();
                        let got = s.user_data(tag, 1 << 20).unwrap();
                        assert_eq!(plain(&got), want, "{ctx}, scan {scan}");
                    }
                }
            }
        }
    }
}

/// At the start, between frames and at the end of a file, in frames without content, and in each frame
/// that `split_frames` makes. The position is the end of the frame.
#[test]
fn entries_can_be_anywhere_in_a_file() {
    let src = gen("text", 3, 30_000);
    let o = FrameOptions::new().block_size(1024).unwrap().index(true);
    let own = o.clone().user_data(100);
    let alone = |file, name: &[u8]| {
        let mut w = Writer::new(file, &own);
        w.add_user_data(TAG, name).unwrap();
        w.finish().unwrap()
    };
    let mut w = Writer::new(alone(vec![], b"start"), &own).split_frames(10_000);
    let mut at = 0;
    for i in 0..3u8 {
        while at < 10_000 * (i as usize + 1) {
            at += w.write(&src[at..10_000 * (i as usize + 1)]).unwrap();
        }
        // The next frame begins with the next byte of content.
        w.add_user_data(TAG, &[i]).unwrap();
    }
    let f = alone(w.finish().unwrap(), b"middle");
    let mut w = Writer::new(f, &o);
    w.write_all(b"more").unwrap();
    let f = alone(w.finish().unwrap(), b"end");
    let content = [&src[..], b"more"].concat();
    let want: [(u64, &[u8]); 6] = [
        (0, b"start"),
        (10_000, &[0]),
        (20_000, &[1]),
        (30_000, &[2]),
        (30_000, b"middle"),
        (30_004, b"end"),
    ];
    let same = |d: Vec<UserData>| {
        let d: Vec<_> = d.iter().map(|d| (d.at, &d.bytes[..])).collect();
        assert_eq!(d, want);
    };

    let mut r = Reader::new(&f[..]);
    r.decoder_mut().keep_user_data(&[TAG], 10_000);
    r.fill_buf().unwrap();
    let mut got = take_all(r.decoder_mut());
    assert_eq!(got.len(), 1, "before the content");
    let mut back = Vec::new();
    r.read_to_end(&mut back).unwrap();
    assert!(back == content);
    got.extend(take_all(r.decoder_mut()));
    same(got);

    /// Counts the bytes that are read.
    struct Counted<'a>(&'a [u8], AtomicU64);
    impl ReadAt for Counted<'_> {
        fn size(&self) -> io::Result<u64> {
            self.0.size()
        }
        fn read_at(&self, buf: &mut [u8], at: u64) -> io::Result<usize> {
            self.1.fetch_add(buf.len() as u64, Ordering::Relaxed);
            self.0.read_at(buf, at)
        }
    }
    for scan in [false, true] {
        let source = Counted(&f, AtomicU64::new(0));
        let s = match scan {
            false => Seekable::open(&source, &SeekOptions::new()).unwrap(),
            true => Seekable::scan(&source, &SeekOptions::new()).unwrap(),
        };
        source.1.store(0, Ordering::Relaxed);
        same(s.user_data(TAG, 10_000).unwrap());
        // Two heads and one entry for each.
        assert!(source.1.load(Ordering::Relaxed) < 6 * 50);
        let mut all = vec![0; content.len()];
        s.decompress_into(&mut all, 2).unwrap();
        assert!(all == content);
        // One frame more than allowed.
        let few = SeekOptions::new().max_points(16);
        let many = f.repeat(3);
        let r = match scan {
            false => Seekable::open(&many[..], &few),
            true => Seekable::scan(&many[..], &few),
        };
        assert_eq!(inner(&r.err().unwrap()), Error::LimitExceeded);
    }
}

#[test]
fn limits_and_wrong_calls_of_a_writer() {
    let o = FrameOptions::new().user_data(100);
    let mut e = Encoder::new(&o);
    assert_eq!(e.memory_bytes(), 0);
    for tag in [1, 2, 3, 0xFFFF, 1 << 31, u32::MAX] {
        assert_eq!(
            e.add_user_data(tag, b""),
            Err(Error::InvalidParams),
            "{tag:#x}"
        );
    }
    assert_eq!(e.add_user_data(TAG, &[0; 85]), Err(Error::LimitExceeded));
    assert_eq!(e.add_user_data(TAG, &[1; 40]), Ok(()));
    assert_eq!(e.add_user_data(TAG, &[2; 29]), Err(Error::LimitExceeded));
    assert_eq!(e.add_user_data(TAG, &[2; 28]), Ok(()));
    assert_eq!(e.add_user_data(TAG, b""), Err(Error::LimitExceeded));
    // The errors have changed nothing.
    let mut out = [0; 1000];
    let p = e.finish(&mut out).unwrap();
    assert_eq!(p.status, Status::Done);
    assert_eq!(e.add_user_data(TAG, b""), Err(Error::InvalidState));
    let m = model::read_frame(&out[..p.written], 0, None, 0).unwrap();
    assert_eq!(m.trailers.len(), 2);
    // Dropped with the frame.
    e.reset();
    e.add_user_data(TAG, b"old").unwrap();
    e.reset();
    let p = e.finish(&mut out).unwrap();
    let m = model::read_frame(&out[..p.written], 0, None, 0).unwrap();
    assert_eq!(m.trailers[0].0, 2);

    let mut none = Encoder::new(&FrameOptions::new());
    assert_eq!(none.add_user_data(TAG, b""), Err(Error::LimitExceeded));
    // More than there can be.
    let mut e = Encoder::new(&FrameOptions::new().user_data(ALL));
    assert_eq!(e.add_user_data(TAG, b""), Err(Error::LimitExceeded));
    // `compress` has no data, so it announces none.
    let f = frame::compress(b"abc", None, &o).unwrap();
    assert_eq!(
        f,
        frame::compress(b"abc", None, &FrameOptions::new()).unwrap()
    );
}

/// Takes 100 bytes at a time, and fails once, at the call with this number.
struct Failing(Vec<u8>, usize);
impl Write for Failing {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.1 -= 1;
        if self.1 == 0 {
            return Err(ErrorKind::WouldBlock.into());
        }
        let n = buf.len().min(100);
        self.0.extend(&buf[..n]);
        Ok(n)
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// A `Writer` or a `ThreadedWriter`.
trait Frames: Write + Sized {
    fn add(&mut self, tag: u32, data: &[u8]) -> io::Result<()>;
    fn to(&mut self) -> &mut Failing;
    fn end(self) -> Vec<u8>;
}
impl Frames for Writer<Failing> {
    fn add(&mut self, tag: u32, data: &[u8]) -> io::Result<()> {
        self.add_user_data(tag, data)
    }
    fn to(&mut self) -> &mut Failing {
        self.get_mut()
    }
    fn end(self) -> Vec<u8> {
        self.finish().unwrap().0
    }
}
impl Frames for ThreadedWriter<Failing> {
    fn add(&mut self, tag: u32, data: &[u8]) -> io::Result<()> {
        self.add_user_data(tag, data)
    }
    fn to(&mut self) -> &mut Failing {
        self.get_mut()
    }
    fn end(self) -> Vec<u8> {
        self.finish().unwrap().0
    }
}

/// `write` fails while it ends a frame. A refused entry, or no content, then does not begin the next one.
#[test]
fn a_refused_entry_does_not_begin_a_frame() {
    /// Returns whether the last `write` failed.
    fn check<W: Frames>(mut w: W, src: &[u8], limit: usize, ctx: &str) -> bool {
        let mut at = 0;
        while at < src.len() {
            match w.write(&src[at..]) {
                Ok(n) => at += n,
                Err(_) => w.to().1 = ALL,
            }
        }
        let failed = w.write(b"x").is_err();
        w.to().1 = ALL;
        let mut content = src.to_vec();
        if !failed {
            content.push(b'x');
        }
        let written = w.to().0.len();
        let too_long = vec![0; if limit == ALL { 0 } else { limit - 15 }];
        for (tag, data, want) in [
            (1, &b""[..], Error::InvalidParams),
            // Or, without a limit, more memory than there is.
            (TAG, &too_long, Error::LimitExceeded),
        ] {
            assert_eq!(inner(&w.add(tag, data).unwrap_err()), want, "{ctx}");
            assert_eq!(w.to().0.len(), written, "{ctx}");
        }
        assert_eq!(w.write(b"").unwrap(), 0, "{ctx}");
        let o = options(limit);
        let mut one = Writer::new(Vec::new(), &o).split_frames(256);
        one.write_all(&content).unwrap();
        assert!(w.end() == one.finish().unwrap(), "{ctx}");
        failed
    }
    fn options(limit: usize) -> FrameOptions {
        let o = FrameOptions::new().block_size(256).unwrap();
        o.user_data(limit)
    }
    // More frames than a `ThreadedWriter` has batches, so that it has to write some.
    let src = gen("random", 4, 256 * 20);
    for limit in [100, ALL] {
        let o = options(limit);
        let mut failed = [0; 3];
        for fail_at in 1..110 {
            let to = || Failing(vec![], fail_at);
            let ctx = format!("limit {limit}, call {fail_at}");
            let w = Writer::new(to(), &o).split_frames(256);
            failed[0] += check(w, &src, limit, &ctx) as usize;
            for threads in [1, 2] {
                let w = ThreadedWriter::new(to(), &o, threads).split_frames(256);
                let ctx = format!("{ctx}, {threads} threads");
                failed[threads] += check(w, &src, limit, &ctx) as usize;
            }
        }
        // With two threads, that depends on their turns.
        assert!(failed[0] > 0 && failed[1] > 0, "{failed:?}");
    }
}

/// A writer that failed while it ended a frame ends it before the new entry is taken.
#[test]
fn entries_belong_to_the_right_frame_after_an_error() {
    let src = gen("random", 4, 256);
    let o = FrameOptions::new().block_size(256).unwrap().user_data(100);
    for fail_at in 1..12 {
        let mut w = Writer::new(Failing(vec![], fail_at), &o).split_frames(256);
        let mut insist = |f: &mut dyn FnMut(&mut Writer<Failing>) -> io::Result<usize>| loop {
            match f(&mut w) {
                Ok(n) => return n,
                Err(e) => {
                    assert_eq!(e.kind(), ErrorKind::WouldBlock);
                    w.get_mut().1 = ALL;
                }
            }
        };
        insist(&mut |w| w.write(&src));
        insist(&mut |w| w.add_user_data(TAG, b"first").map(|()| 0));
        // The first try of this may only have ended the frame.
        insist(&mut |w| w.write(b"x"));
        insist(&mut |w| w.add_user_data(TAG, b"second").map(|()| 0));
        insist(&mut |w| w.try_finish().map(|()| 0));
        assert!(inner(&w.add_user_data(TAG, b"").unwrap_err()) == Error::InvalidState);
        let f = w.finish().unwrap().0;
        let mut r = Reader::new(&f[..]);
        r.decoder_mut().keep_user_data(&[TAG], 1000);
        assert_eq!(r.read_to_end(&mut vec![]).unwrap(), 257);
        let d = take_all(r.decoder_mut());
        assert_eq!(
            plain(&d),
            [(TAG, 256, &b"first"[..]), (TAG, 257, b"second")],
            "{fail_at}"
        );
    }
}

/// A frame with one record and these trailers.
fn with(trailers: &[Vec<u8>]) -> Vec<u8> {
    let f = model::write(&head(), &[Record::last(b"abc".to_vec(), 3)]);
    [&f[..], &trailers.concat()].concat()
}
fn head() -> Header {
    Header::new(256, true).flag(TRAILER)
}

/// What a decoder says that keeps `TAG`, and one that keeps another tag.
fn read_both(f: &[u8], max: usize) -> [Result<usize, Error>; 2] {
    [TAG, TAG + 1].map(|tag| {
        let mut d = Decoder::new();
        d.keep_user_data(&[tag], max);
        let mut all = Cuts::Same(ALL);
        let (content, r) = decode_in_pieces(&mut d, f, &mut all, &mut Cuts::Same(1000));
        assert_eq!(content, b"abc");
        let n = take_all(&mut d).len();
        r.map(|_| n)
    })
}

#[test]
fn only_data_that_is_wanted_is_checked() {
    let h = head();
    let from = |f: &[u8], max| {
        let s = Seekable::scan(f, &SeekOptions::new()).unwrap();
        s.user_data(TAG, max)
            .map(|d| d.len())
            .map_err(|e| inner(&e))
    };
    // Too short for a check.
    for n in [0, 1, 3] {
        let f = with(&[model::trailer(&h, TAG, &vec![7; n])]);
        assert_eq!(read_both(&f, 1 << 24), [Err(Error::Corrupt), Ok(0)], "{n}");
        assert_eq!(from(&f, 1 << 24), Err(Error::Corrupt), "{n}");
    }
    // Every bit of the data and its check.
    let good = with(&[model::own_trailer(&h, TAG, b"data")]);
    assert_eq!(read_both(&good, 200), [Ok(1), Ok(0)]);
    for bit in 0..64 {
        let mut f = good.clone();
        let at = f.len() - 8 + bit / 8;
        f[at] ^= 1 << (bit % 8);
        assert_eq!(read_both(&f, 200), [Err(Error::ChecksumMismatch), Ok(0)]);
        assert_eq!(from(&f, 200), Err(Error::ChecksumMismatch));
    }
    // Cut anywhere, the entry is not there and the frame is not complete.
    for k in 1..=20 {
        let cut = &good[..good.len() - k];
        assert_eq!(read_both(cut, 200), [Err(Error::Truncated); 2]);
    }
    let s = Seekable::scan(&good[..], &SeekOptions::new()).unwrap();
    for tag in [1, 2, 0xFFFF, MORE] {
        assert_eq!(
            inner(&s.user_data(tag, 200).unwrap_err()),
            Error::InvalidParams
        );
    }
}

/// The limit that is documented: the check of an entry covers neither its tag nor its place. So the data of
/// another entry with the same length is taken for its own.
#[test]
fn the_data_of_another_entry_is_not_noticed() {
    let o = FrameOptions::new().index(true).user_data(1000);
    let mut w = Writer::new(Vec::new(), &o);
    w.write_all(b"content").unwrap();
    w.add_user_data(TAG, b"first").unwrap();
    w.add_user_data(TAG + 1, b"other").unwrap();
    let mut f = w.finish().unwrap();
    let trailers = model::read_frame(&f, 0, None, 100).unwrap().trailers;
    let [a, b] = [0, 1].map(|i| trailers[i].1.clone());
    assert_eq!(f[b.clone()][..5], *b"other");
    f.copy_within(a, b.start);

    let s = Seekable::open(&f[..], &SeekOptions::new()).unwrap();
    let got = s.user_data(TAG + 1, 1000).unwrap();
    assert_eq!(plain(&got), [(TAG + 1, 7, &b"first"[..])]);
    let mut r = Reader::new(&f[..]);
    r.decoder_mut().keep_user_data(&[TAG + 1], 1000);
    let mut content = vec![];
    r.read_to_end(&mut content).unwrap();
    assert_eq!(content, b"content");
    assert_eq!(take_all(r.decoder_mut()), got);
}

/// What waits is limited, whatever a frame has. Taking an entry makes room, and data that nobody wants
/// takes none.
#[test]
fn what_waits_is_limited() {
    let h = head();
    let many = vec![model::own_trailer(&h, TAG | MORE, b""); 100_000];
    let f = with(&[many.concat(), model::own_trailer(&h, TAG, b"")]);
    assert_eq!(read_both(&f, 100_000), [Err(Error::LimitExceeded), Ok(0)]);
    let s = Seekable::scan(&f[..], &SeekOptions::new()).unwrap();
    assert_eq!(
        inner(&s.user_data(TAG, 100_000).unwrap_err()),
        Error::LimitExceeded
    );
    // One after another they fit.
    let mut d = Decoder::new();
    d.keep_user_data(&[TAG], 1000);
    let (mut out, mut n) = ([0; 1000], 0);
    for part in f.chunks(50) {
        let mut part = part;
        while !part.is_empty() {
            let p = d.decode(part, &mut out).unwrap();
            part = &part[p.read..];
        }
        n += take_all(&mut d).len();
    }
    assert_eq!(
        (d.decode(&[], &mut out).unwrap().status, n),
        (Status::Done, 100_001)
    );

    // Exactly the documented 132 bytes for each entry besides its data.
    let f = with(&[model::own_trailer(&h, TAG, &[1; 100])]);
    assert_eq!(read_both(&f, 231), [Err(Error::LimitExceeded), Ok(0)]);
    assert_eq!(read_both(&f, 232), [Ok(1), Ok(0)]);
    // `reset` drops what waits.
    let mut d = Decoder::new();
    d.keep_user_data(&[TAG], 1000);
    d.decode(&f, &mut out).unwrap();
    d.reset();
    assert_eq!(d.take_user_data(), None);
}

/// A trailer can claim almost 4 GiB. No memory is allocated for more than the caller allows, and a claim
/// that does not fit in the source is an error before that.
#[test]
fn a_claim_allocates_nothing() {
    let f = with(&[model::trailer_head(&head(), TAG, u32::MAX)]);
    let [kept, skipped] = read_both(&f, 1 << 20);
    assert_eq!(kept, Err(Error::LimitExceeded));
    assert_eq!(skipped, Err(Error::Truncated));
    let e = Seekable::scan(&f[..], &SeekOptions::new()).err().unwrap();
    assert_eq!(inner(&e), Error::Truncated);
}

/// Set F3: the crate still writes the recorded frames, and everything reads them.
#[test]
fn f3_golden_frames_with_data_of_an_application() {
    let bin = golden::read("frames.bin");
    // They follow the frames of F2.
    let place = |l: &golden::Line| l.place.expect("the frames are stored");
    let mut end = golden::set("F2").iter().map(place).map(|p| p.0 + p.1).max();
    for l in golden::set("F3") {
        let name = &l.name;
        let content = gen(l.kv("kind").unwrap(), 7, l.raw_len);
        assert_eq!(Some(golden::xxh3(&content)), l.ok_digest(), "{name}");
        let (at, len) = place(&l);
        assert_eq!(Some(at), end, "{name}: frames.bin has no gaps");
        end = Some(at + len);
        let stored = &bin[at..at + len];
        assert_eq!(golden::xxh3(stored), l.block.1, "damaged at {name}");

        // The tag and the length of each entry. The data is made like the content.
        let entries = l.kv("user_data").unwrap().split(',');
        let entries: Vec<(u32, Vec<u8>)> = entries
            .filter_map(|d| d.split_once(':'))
            .map(|(tag, n)| (tag.parse().unwrap(), gen("random", 7, n.parse().unwrap())))
            .collect();
        let m = model::read_frame(stored, 0, None, 1 << 20).unwrap();
        assert!(m.content == content && m.end == len, "{name}");
        let own = m.trailers.iter().filter_map(|(tag, at)| {
            let data = model::own_data(m.h, *tag, &stored[at.clone()])?;
            Some((*tag, data.unwrap().to_vec()))
        });
        assert!(own.eq(entries.iter().cloned()), "{name}: the entries");

        let index = l.kv("index") == Some("true");
        let o = FrameOptions::new().block_size(4096).unwrap().index(index);
        let o = o.checksum(l.kv("checksum") == Some("true"));
        let o = o.user_data(1 << 16);
        let mut e = Encoder::new(&o);
        e.set_content_size(Some(content.len() as u64)).unwrap();
        for (tag, data) in &entries {
            e.add_user_data(*tag, data).unwrap();
        }
        let (mut whole, mut out) = (Cuts::Same(ALL), Cuts::Same(9999));
        let f = encode_in_pieces(&mut e, &content, &[], &mut whole, &mut out);
        assert!(
            f == stored,
            "{name}: the bytes differ from the recorded ones"
        );
        let mut w = ThreadedWriter::new(Vec::new(), &o, 2);
        w.set_content_size(Some(content.len() as u64)).unwrap();
        for (tag, data) in &entries {
            w.add_user_data(*tag, data).unwrap();
        }
        w.write_all(&content).unwrap();
        assert!(w.finish().unwrap() == stored, "{name}: on two threads");

        let mut d = Decoder::new();
        d.keep_user_data(&[0, 0x1_0000, u32::MAX >> 1], 10_000);
        let (back, r) =
            decode_in_pieces(&mut d, stored, &mut Cuts::Same(ALL), &mut Cuts::Same(9999));
        assert!(back == content && r == Ok(len), "{name}");
        let got = take_all(&mut d).into_iter().map(|d| (d.tag, d.bytes));
        assert!(got.eq(entries), "{name}: the entries");
    }
    assert_eq!(
        end,
        Some(bin.len()),
        "frames.bin has bytes that no line names"
    );
}
