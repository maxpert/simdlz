//! `Cursor::skip_damage` (FORMAT.md §2.9, feature `frame`). Every byte that comes back is compared with the
//! original at its position, and every other byte has to be in a gap. `Map` says which bytes these are, from
//! the undamaged file.
//!
//! Seeds: `SIMDLZ_SEEDS` (default 60), `SIMDLZ_SEED` replays one.

mod common;

use std::io::{self, ErrorKind, Read, Seek, SeekFrom, Write};
use std::ops::Range;
use std::sync::atomic::{AtomicU64, Ordering};

use common::api::seeds;
use common::frame::{self as model, Header, Index, Record, TRAILER};
use common::inputs::{gen, Rng};
use simdlz::frame::{
    self, Cursor, Encoder, FrameOptions, Gap, ReadAt, Reader, SeekOptions, Seekable, Writer,
};
use simdlz::{Compressor, Dict, EncoderDict, Error};

// ------------------------------------------------------------------ helpers

#[track_caller]
fn inner(e: &io::Error) -> Error {
    *e.get_ref()
        .and_then(|e| e.downcast_ref::<Error>())
        .unwrap_or_else(|| panic!("not an error of simdlz: {e:?}"))
}

/// Options with an index.
fn opts(bs: usize) -> FrameOptions {
    FrameOptions::new().block_size(bs).unwrap().index(true)
}

fn open<S: ReadAt>(source: S) -> io::Result<Seekable<S>> {
    Seekable::open(source, &SeekOptions::new())
}

fn error_of_open(f: &[u8]) -> Error {
    inner(&open(f).expect_err("the file can still be opened"))
}

/// One frame, with a flush after each part.
fn pack(o: &FrameOptions, parts: &[&[u8]]) -> Vec<u8> {
    let mut w = Writer::new(Vec::new(), o);
    for p in parts {
        w.write_all(p).unwrap();
        w.flush().unwrap();
    }
    w.finish().unwrap()
}

/// The frame `f` with other points in its index.
fn with_points(f: &[u8], dict: Option<&[u8]>, keep: impl FnMut(u64) -> bool) -> Vec<u8> {
    let m = model::read_frame(f, 0, dict, 1 << 30).unwrap();
    let others = m.trailers.iter().filter(|t| t.0 != 1);
    let others: Vec<_> = others.map(|t| (t.0, &f[t.1.clone()])).collect();
    model::with_index(f, &m, &others, keep)
}

/// A source that is not in memory. It counts what is read. If it fails, then less and less often, so that
/// each call can be repeated until it gets through.
struct Far<'a> {
    data: &'a [u8],
    bytes: AtomicU64,
    calls: AtomicU64,
    /// The call that fails next.
    fails: AtomicU64,
}

impl Far<'_> {
    fn new(data: &[u8], fails: bool) -> Far<'_> {
        Far {
            data,
            bytes: AtomicU64::new(0),
            calls: AtomicU64::new(0),
            fails: AtomicU64::new(if fails { 3 } else { u64::MAX }),
        }
    }
}

impl ReadAt for Far<'_> {
    fn size(&self) -> io::Result<u64> {
        self.data.size()
    }
    fn read_at(&self, buf: &mut [u8], at: u64) -> io::Result<usize> {
        let call = self.calls.fetch_add(1, Ordering::Relaxed);
        if call == self.fails.load(Ordering::Relaxed) {
            self.fails.store(call + call / 2 + 3, Ordering::Relaxed);
            return Err(ErrorKind::WouldBlock.into());
        }
        let n = self.data.read_at(buf, at)?;
        self.bytes.fetch_add(n as u64, Ordering::Relaxed);
        Ok(n)
    }
}

/// What came back: for each byte of the original whether it did.
struct Rescued {
    got: Vec<bool>,
    gaps: Vec<Gap>,
}

impl Rescued {
    fn missing(&self) -> usize {
        self.got.iter().filter(|g| !*g).count()
    }
}

/// Reads everything, from the start to the end, and compares it with `want`. In the parts `loose`, which
/// are damaged frames without checks, nothing is compared.
#[track_caller]
fn rescue<S: ReadAt>(c: &mut Cursor<S>, want: &[u8], loose: &[Range<usize>], ctx: &str) -> Rescued {
    let mut out = Rescued {
        got: vec![false; want.len()],
        gaps: vec![],
    };
    let mut at = 0;
    loop {
        let mut b = Vec::new();
        let result = c.read_to_end(&mut b);
        assert!(at + b.len() <= want.len(), "{ctx}: too much content");
        for (i, b) in b.iter().enumerate() {
            let i = at + i;
            assert!(
                *b == want[i] || loose.iter().any(|r| r.contains(&i)),
                "{ctx}: wrong content at {i}, read from {at} on, gaps {:?}",
                out.gaps
            );
            out.got[i] = true;
        }
        at += b.len();
        assert_eq!(c.stream_position().unwrap(), at as u64, "{ctx}");
        let Err(e) = result else {
            break;
        };
        if e.get_ref().is_none() {
            continue; // An error of the source.
        }
        match c.skip_damage() {
            Ok(Some(gap)) => {
                assert_eq!(gap.at, at as u64, "{ctx}");
                at += gap.len as usize;
                assert_eq!(c.stream_position().unwrap(), at as u64, "{ctx}");
                out.gaps.push(gap);
                // Now there is something to read. Only a frame without checks can be damaged here.
                match c.skip_damage() {
                    Ok(again) => assert_eq!(again, None, "{ctx}"),
                    Err(e) => assert!(
                        e.get_ref().is_none() || loose.iter().any(|r| r.contains(&at)),
                        "{ctx}"
                    ),
                }
            }
            Ok(None) => panic!("{ctx}: no damage, but {e:?}"),
            Err(e) if e.get_ref().is_none() => {}
            Err(e) => {
                // Only the caller can go on behind a damaged frame without checks.
                assert_eq!(inner(&e), Error::Unsupported, "{ctx}");
                assert_eq!(c.stream_position().unwrap(), at as u64, "{ctx}");
                let r = loose.iter().find(|r| r.contains(&at));
                at = r.unwrap_or_else(|| panic!("{ctx}: refused at {at}")).end;
                c.seek(SeekFrom::Start(at as u64)).unwrap();
            }
        }
    }
    assert_eq!(at, want.len(), "{ctx}: something is missing in no gap");
    assert_eq!(c.skip_damage().unwrap(), None, "{ctx}");
    out
}

/// Noise, text, and files with these options, which do not compress. So good records of other files are
/// everywhere.
fn content(seed: u64, n: usize, o: &FrameOptions) -> Vec<u8> {
    let mut r = Rng::new(seed);
    let mut v = Vec::with_capacity(n + 40_000);
    while v.len() < n {
        let len = r.range(1, 9000);
        match r.below(5) {
            0 | 1 => v.extend(gen("text", r.next_u64(), len)),
            2 | 3 => v.extend(gen("random", r.next_u64(), len)),
            _ => {
                let zeros = vec![0; r.range(1, 40_000)];
                let noise = gen("random", r.next_u64(), r.range(1, 30_000));
                let mut parts = vec![&zeros[..]];
                parts.extend(noise.chunks(r.range(100, 3000)));
                v.extend(pack(o, &parts));
            }
        }
    }
    v.truncate(n);
    v
}

// ------------------------------------------------------------------ what has to come back

struct Rec {
    /// With its check.
    file: Range<usize>,
    head: usize,
    content: Range<usize>,
    /// It goes on in the block of the record before.
    joined: bool,
}

/// The records between two points.
struct Part {
    recs: Vec<Rec>,
    /// The part starts with the first record of a frame.
    first: bool,
    checks: bool,
}

/// Where everything is in an undamaged file whose frames all have an index.
struct Map {
    parts: Vec<Part>,
    /// The content of each frame, its place in the file, and whether it has checks.
    frames: Vec<(Range<usize>, Range<usize>, bool)>,
    /// Without these bytes, the file cannot be opened.
    vital: Vec<Range<usize>>,
    /// Data of an application.
    own: Vec<Range<usize>>,
}

impl Map {
    fn of(f: &[u8], dict: Option<&[u8]>) -> Map {
        let mut map = Map {
            parts: vec![],
            frames: vec![],
            vital: vec![],
            own: vec![],
        };
        let (mut start, mut content) = (0, 0);
        while start < f.len() {
            let m = model::read_frame(f, start, dict, 1 << 30).unwrap();
            let checks = m.flags & model::CHECKS != 0;
            let check = if checks { 4 } else { 0 };
            map.vital.push(start..m.records[0].start);
            let last = m.records.last().unwrap().end;
            map.vital.push(last - check..last);
            if m.content.is_empty() {
                map.vital.push(m.records[0].clone());
            }
            let mut at = last;
            for (tag, opaque) in &m.trailers {
                map.vital.push(at..opaque.start);
                at = opaque.end;
                match tag {
                    1 | 2 => map.vital.push(opaque.clone()),
                    _ => map.own.push(opaque.clone()),
                }
            }
            // The positions of the points in the content of the frame.
            let index = &f[m.trailers.last().unwrap().1.clone()];
            let (mut points, mut sum) = (vec![], 0);
            let (mut number, mut shift, mut i) = (0, 0, 0);
            for b in &index[..index.len() - 40] {
                number |= ((b & 127) as usize) << shift;
                shift += 7;
                if b & 128 == 0 {
                    if i % 2 == 0 {
                        sum += number;
                        points.push(sum);
                    }
                    (number, shift, i) = (0, 0, i + 1);
                }
            }
            let mut pos = 0;
            for (i, r) in m.records.iter().enumerate() {
                let word = u32::from_le_bytes([f[r.start], f[r.start + 1], f[r.start + 2], 0]);
                let special = word & (model::LAST | model::SHORT) != 0;
                let n = match (special, word & model::TOTAL) {
                    (false, _) => (1usize << f[start + 6]).min(model::PART),
                    (true, 0) => 0,
                    (true, _) => 1 + u16::from_le_bytes([f[r.start + 3], f[r.start + 4]]) as usize,
                };
                let joined = word & model::JOINED != 0;
                if i == 0 || (n > 0 && points.contains(&pos)) {
                    map.parts.push(Part {
                        recs: vec![],
                        first: i == 0,
                        checks,
                    });
                }
                map.parts.last_mut().unwrap().recs.push(Rec {
                    file: r.clone(),
                    head: if special && n > 0 { 5 } else { 3 },
                    content: content + pos..content + pos + n,
                    joined,
                });
                pos += n;
            }
            assert_eq!(pos, m.content.len());
            map.frames
                .push((content..content + pos, start..m.end, checks));
            (start, content) = (m.end, content + pos);
        }
        map
    }
    /// Whether the damaged file `f` can be opened.
    fn opens(&self, good: &[u8], f: &[u8]) -> bool {
        self.vital.iter().all(|r| good[r.clone()] == f[r.clone()])
    }
    /// The content of the damaged frames without checks.
    fn loose(&self, good: &[u8], f: &[u8]) -> Vec<Range<usize>> {
        let frames = self.frames.iter().filter(|x| !x.2);
        frames
            .filter(|x| good[x.1.clone()] != f[x.1.clone()])
            .map(|x| x.0.clone())
            .collect()
    }
    /// Which content of `f` a reader has to return that goes from the start to the end, no more and no
    /// less. Frames without checks do not count.
    fn expected(&self, good: &[u8], f: &[u8]) -> Vec<bool> {
        let n = self.frames.last().unwrap().0.end;
        let mut got = vec![true; n];
        let same = |r: Range<usize>| good[r.clone()] == f[r];
        // The check at the end of the part before is damaged, and it is known what it was.
        let mut known = false;
        let mut check_before = 0..0;
        for p in self.parts.iter().filter(|p| p.checks) {
            let before = p.first || same(check_before);
            let mut bad: Vec<usize> = (0..p.recs.len())
                .filter(|&i| !same(p.recs[i].file.clone()))
                .collect();
            if !before && !known && bad.first() != Some(&0) {
                // Good, but nothing says so.
                bad.insert(0, 0);
            }
            known = false;
            let last = p.recs.len() - 1;
            check_before = p.recs[last].file.end - 4..p.recs[last].file.end;
            let Some(&d) = bad.first() else {
                continue;
            };
            let r = &p.recs[d];
            let (start, end) = (r.file.start, r.file.end);
            let computed = same(start..end - 4) && (d > 0 || before);
            let link = computed || same(end - 4..end);
            let alone = bad.len() == 1 && same(start..start + r.head);
            let to = match alone && (link || d == last) {
                true => r.content.end,
                false => p.recs[last].content.end,
            };
            got[r.content.start..to].fill(false);
            // Without the start of a block, the rest of it is lost.
            for (i, r) in p.recs.iter().enumerate().skip(1) {
                let whole = p.recs[i - 1].content.end;
                if r.joined && !r.content.is_empty() && !got[whole - 1] {
                    got[r.content.clone()].fill(false);
                }
            }
            known = alone && d == last && computed;
        }
        got
    }
}

// ------------------------------------------------------------------ one block

/// The fields of single records, one by one: in the middle of a part, on both sides of a point, and the last
/// ones.
#[test]
fn one_damaged_place_costs_one_block() {
    let bs = 4096;
    for n in [99 * bs + 1000, 99 * bs] {
        let src = gen("random", 1, n);
        let f = frame::compress(&src, None, &opts(bs)).unwrap();
        let w = pack(&opts(bs), &[&src]);
        for f in [f, w] {
            let map = Map::of(&f, None);
            assert_eq!(map.parts.len(), 7);
            assert_eq!(map.parts[0].recs.len(), 16);
            let recs: Vec<&Rec> = map.parts.iter().flat_map(|p| &p.recs).collect();
            for i in [
                0,
                1,
                5,
                14,
                15,
                16,
                17,
                95,
                96,
                recs.len() - 2,
                recs.len() - 1,
            ] {
                let (r, last) = (recs[i], i == recs.len() - 1);
                let n = r.file.len();
                for at in [0, 1, 2, 3, 10, n - 5, n - 4, n - 1] {
                    if at >= n || (last && at + 4 >= n) {
                        continue; // The last check: the file cannot be opened.
                    }
                    for change in [1, 0x55, 0x80] {
                        let mut f = f.clone();
                        f[r.file.start + at] ^= change;
                        let ctx = format!("record {i} of {}, byte {at}", recs.len());
                        let got = rescue(&mut open(&f[..]).unwrap().cursor(), &src, &[], &ctx);
                        let part = map.parts.iter().find(|p| {
                            let all = p.recs[0].file.start..p.recs.last().unwrap().file.end;
                            all.contains(&r.file.start)
                        });
                        let to = match at < r.head {
                            // The lengths: up to the next point.
                            true => part.unwrap().recs.last().unwrap().content.end,
                            false => r.content.end,
                        };
                        // An empty end is damaged: nothing is missing, but the gap says that something is.
                        let from = match r.content.is_empty() {
                            true => recs[i - 1].content.start,
                            false => r.content.start,
                        };
                        let len = if r.content.is_empty() { 0 } else { to - from };
                        assert_eq!(got.missing(), len, "{ctx}");
                        let gaps: Vec<_> = got.gaps.iter().map(|g| (g.at, g.len)).collect();
                        assert_eq!(gaps, [(from as u64, len as u64)], "{ctx}");
                    }
                }
            }
        }
    }
}

/// The check before a good block is damaged, and the position is in the middle of that block. Nothing of it is
/// missing, and the position stays, but only `skip_damage` can prove that. If the block is behind a point,
/// the reader does not know the check, and the block is lost.
#[test]
fn a_damaged_check_before_the_position() {
    let bs = 4096;
    let src = gen("random", 16, 40 * bs);
    let good = frame::compress(&src, None, &opts(bs)).unwrap();
    let records = model::read_frame(&good, 0, None, 1 << 20).unwrap().records;
    for i in [1, 5, 15, 16, 17, 31, 32, 38] {
        let mut f = good.clone();
        f[records[i].start - 2] ^= 1;
        let mut c = open(&f[..]).unwrap().cursor();
        let pos = i * bs + 100;
        c.seek(SeekFrom::Start(pos as u64)).unwrap();
        let mut one = [0];
        let e = c.read(&mut one).unwrap_err();
        assert_eq!(inner(&e), Error::ChecksumMismatch, "block {i}");
        let gap = c.skip_damage().unwrap().unwrap();
        let len = if i % 16 == 0 { bs - 100 } else { 0 };
        assert_eq!((gap.at, gap.len), (pos as u64, len as u64), "block {i}");
        c.read_exact(&mut one).unwrap();
        assert_eq!(one[0], src[pos + len], "block {i}");
    }
}

/// Every byte of small frames, with flushes, data of an application, and frames without content.
#[test]
fn every_changed_byte_of_a_small_file() {
    let o = opts(256).user_data(200);
    let src = content(5, 2500, &opts(256));
    let mut file = Vec::new();
    for (i, part) in src.chunks(700).enumerate() {
        let mut w = Writer::new(file, &o);
        for p in part.chunks(300) {
            w.write_all(p).unwrap();
            w.flush().unwrap();
        }
        if i != 2 {
            w.add_user_data(0, b"private").unwrap();
        }
        file = w.finish().unwrap();
        file.extend(frame::compress(&[], None, &opts(256)).unwrap());
    }
    let map = Map::of(&file, None);
    let (mut opened, mut own) = (0, 0);
    for at in 0..file.len() {
        for change in [1, 0x80, 0xFF] {
            let mut f = file.clone();
            f[at] ^= change;
            let ctx = format!("byte {at} ^ {change:#x}");
            let s = open(&f[..]);
            assert_eq!(s.is_ok(), map.opens(&file, &f), "{ctx}");
            let Ok(s) = s else {
                continue;
            };
            opened += 1;
            let got = rescue(&mut s.cursor(), &src, &[], &ctx);
            assert!(got.got == map.expected(&file, &f), "{ctx}: {:?}", got.gaps);
            let data = s.user_data(0, 1000);
            if map.own.iter().any(|r| r.contains(&at)) {
                own += 1;
                assert!(got.gaps.is_empty(), "{ctx}");
                assert_eq!(inner(&data.unwrap_err()), Error::ChecksumMismatch);
            } else {
                assert!(got.gaps.len() == 1, "{ctx}");
                assert!(data.unwrap().iter().all(|d| d.bytes == b"private"));
            }
        }
    }
    assert!(opened > 3000 && own == 3 * 11 * 3, "{opened}, {own}");
}

// ------------------------------------------------------------------ all kinds of damage

/// A file of several frames. Most have checks, some have a dictionary, own data or no content, and some an
/// index with few points.
fn file(r: &mut Rng, ed: &EncoderDict) -> (Vec<u8>, Vec<u8>) {
    let bs = [256, 4096, 65_536][r.below(3) as usize];
    let (mut f, mut src) = (Vec::new(), Vec::new());
    for _ in 0..r.range(1, 6) {
        let checks = r.below(5) > 0;
        let o = opts(bs).checksum(checks).user_data(100_000);
        let n = [0, 500, 50_000, 300_000][r.below(4) as usize];
        let part = content(r.next_u64(), n, &opts(bs));
        let with_dict = r.below(3) == 0;
        let e = match with_dict {
            true => Encoder::with_dict(&o, ed).unwrap(),
            false => Encoder::new(&o),
        };
        let mut w = Writer::with_encoder(Vec::new(), e);
        let mut rest = &part[..];
        while !rest.is_empty() {
            let most = [500, 100_000][r.below(2) as usize];
            let (a, b) = rest.split_at(r.range(1, most).min(rest.len()));
            w.write_all(a).unwrap();
            if r.below(3) == 0 {
                w.flush().unwrap();
            }
            rest = b;
        }
        if r.below(3) == 0 {
            // A file in the own data too.
            let inner = pack(&opts(bs), &[&gen("random", r.next_u64(), 5000), b"abc"]);
            w.add_user_data(0x1_0000, &inner).unwrap();
        }
        let mut g = w.finish().unwrap();
        if r.below(3) == 0 {
            let one_in = [1, 5, 1 << 40][r.below(3) as usize];
            let dict = with_dict.then_some(ed.as_bytes());
            g = with_points(&g, dict, |_| r.below(one_in) == 0);
        }
        f.extend(g);
        src.extend(part);
    }
    (f, src)
}

/// Changes a part of the file, and keeps its length. Half of the parts start or end at the boundary of a
/// record, a trailer or a frame, or close to one.
fn damage(f: &mut [u8], map: &Map, r: &mut Rng) -> String {
    let most = [4, 100, 10_000, 200_000][r.below(4) as usize];
    let n = r.range(1, most).min(f.len());
    let mut at = r.range(0, f.len() - n);
    if r.below(2) == 0 {
        let p = &map.parts[r.below(map.parts.len() as u64) as usize];
        let rec = &p.recs[r.below(p.recs.len() as u64) as usize];
        let v = &map.vital[r.below(map.vital.len() as u64) as usize];
        let place = [rec.file.start, rec.file.end, v.start, v.end][r.below(4) as usize];
        let place = place + r.below(6) as usize;
        at = place.saturating_sub([0, 3, n][r.below(3) as usize]);
        at = at.min(f.len() - n);
    }
    let from = r.range(0, f.len() - n);
    let what = match r.below(5) {
        0 => {
            f[at..at + n].fill(0);
            "zeros"
        }
        1 => {
            r.fill(&mut f[at..at + n]);
            "noise"
        }
        2 => {
            f[at] ^= 1 << r.below(8);
            "a bit"
        }
        3 => {
            f.copy_within(from..from + n, at);
            "another part"
        }
        _ => {
            // Two parts that lie next to each other.
            let n = n / 2;
            let (a, b) = f[at..at + 2 * n].split_at_mut(n);
            a.swap_with_slice(b);
            "swapped"
        }
    };
    format!("{what}: {n} at {at}, from {from}")
}

/// All kinds of damage. What comes back is exactly what the undamaged file says, also from a source that is
/// not in memory, that fails now and then, and from anywhere in the content.
#[test]
fn damage_gives_no_wrong_content_and_no_silent_gap() {
    let (ed, dict) = dicts();
    let so = SeekOptions::new().dict(&dict);
    let (mut opened, mut lost, mut refused) = (0, 0, 0);
    for seed in seeds(60) {
        let mut r = Rng::new(seed);
        let (good, src) = file(&mut r, &ed);
        let map = Map::of(&good, Some(ed.as_bytes()));
        for _ in 0..40 {
            let mut f = good.clone();
            let hits = r.range(1, 5);
            let what: Vec<_> = (0..hits).map(|_| damage(&mut f, &map, &mut r)).collect();
            let ctx = format!("seed {seed}, {what:?}");
            let s = Seekable::open(&f[..], &so);
            assert_eq!(s.is_ok(), map.opens(&good, &f), "{ctx}");
            let Ok(s) = s else {
                refused += 1;
                continue;
            };
            opened += 1;
            let loose = map.loose(&good, &f);
            let got = rescue(&mut s.cursor(), &src, &loose, &ctx);
            let want = map.expected(&good, &f);
            for (i, (a, b)) in got.got.iter().zip(&want).enumerate() {
                let free = loose.iter().any(|l| l.contains(&i));
                assert!(a == b || free, "{ctx}: {i} came back: {a}, {:?}", got.gaps);
            }
            lost += got.missing();

            for fails in [false, true] {
                let far = Far::new(&f, fails);
                let s = loop {
                    match Seekable::open(&far, &so) {
                        Ok(s) => break s,
                        Err(e) => assert!(e.get_ref().is_none(), "{ctx}"),
                    }
                };
                let same = rescue(&mut s.cursor(), &src, &loose, &ctx);
                assert!(same.got == got.got && same.gaps == got.gaps, "{ctx}");
            }

            // From anywhere, one byte.
            let mut c = s.cursor();
            for _ in 0..if src.is_empty() { 0 } else { 5 } {
                let pos = r.range(0, src.len() - 1);
                c.seek(SeekFrom::Start(pos as u64)).unwrap();
                let (mut one, mut to) = ([0], pos);
                if c.read(&mut one).is_err() {
                    match c.skip_damage() {
                        Ok(gap) => to = to.wrapping_add(gap.unwrap().len as usize),
                        Err(e) => {
                            assert_eq!(inner(&e), Error::Unsupported, "{ctx}");
                            continue;
                        }
                    }
                    assert_eq!(c.stream_position().unwrap(), to as u64, "{ctx}");
                    assert!(pos <= to && to <= src.len(), "{ctx}: from {pos} to {to}");
                    // Only parts with damage, or behind a damaged check.
                    for p in &map.parts {
                        let all = p.recs[0].file.start..p.recs.last().unwrap().file.end;
                        let c = p.recs[0].content.start.max(pos);
                        let hit = all.start.saturating_sub(4)..all.end;
                        assert!(
                            !(c < p.recs.last().unwrap().content.end.min(to))
                                || good[hit.clone()] != f[hit],
                            "{ctx}: from {pos} to {to}"
                        );
                    }
                    if to < src.len() && c.read(&mut one).is_err() {
                        continue; // A damaged frame without checks.
                    }
                }
                let free = loose.iter().any(|l| l.contains(&to));
                assert!(to == src.len() || one[0] == src[to] || free, "{ctx}");
            }
        }
    }
    println!("{opened} opened, {refused} not, {lost} bytes lost");
    assert!(seeds(60).len() < 60 || (opened > 500 && refused > 100 && lost > 1 << 20));
}

// ------------------------------------------------------------------ files inside of files

/// The first block holds a file with the same options, uncompressed. The damaged lengths of the block lead
/// exactly to a record of that file, at the position that the record has there. So the records from there on
/// are good, with the right header, position and chain. They end before the next point, or do not fit it.
#[test]
fn records_of_an_inner_file_are_not_taken_for_the_outer_one() {
    let o = opts(65_536);
    let noise = gen("random", 1, 60_000);
    let zeros = [0; 30_000];
    let mut parts: Vec<&[u8]> = vec![&zeros];
    parts.extend(noise.chunks(500));
    let inner = pack(&o, &parts);
    let src = [&[1, 2, 3, 4][..], &inner, &gen("random", 2, 300_000)].concat();
    let outer = pack(&o, &[&src]);
    let few = with_points(&outer, None, |_| false);
    let start = Map::of(&outer, None).parts[0].recs[0].file.start;
    assert_eq!(outer[start..start + 3], [0, 0, 1], "a raw block");
    // Where the inner file starts in the outer one.
    let base = start + 3 + 4;
    let mut tried = 0;
    for good in [&outer, &few] {
        let map = Map::of(good, None);
        for r in Map::of(&inner, None).parts.iter().flat_map(|p| &p.recs) {
            // A short record whose content ends where the one of `r` starts.
            let total = (base + r.file.start - 4).checked_sub(start + 5);
            let raw = r.content.start;
            let Some(total) = total.filter(|&t| t > 0 && t <= raw && raw <= 65_536) else {
                continue;
            };
            let mut f = good.clone();
            let word = model::SHORT | total as u32;
            f[start..start + 3].copy_from_slice(&word.to_le_bytes()[..3]);
            f[start + 3..start + 5].copy_from_slice(&((raw - 1) as u16).to_le_bytes());
            let s = open(&f[..]).unwrap();
            let got = rescue(&mut s.cursor(), &src, &[], &format!("record at {raw}"));
            assert!(got.got == map.expected(good, &f));
            tried += 1;
        }
    }
    assert!(tried > 100, "{tried}");
}

/// A block that seems to be the empty end of its frame, in front of a whole file. With and without checks,
/// at the start and between other frames.
#[test]
fn a_block_that_looks_like_the_end() {
    let o = opts(65_536);
    let inner = pack(&o, &[&gen("random", 3, 40_000)]);
    let src = [&[9, 9, 9, 9][..], &inner, &gen("random", 4, 90_000)].concat();
    let checked = pack(&o, &[&src]);
    let unchecked = pack(&o.clone().checksum(false), &[&src]);
    let all = [&src[..], &src, &src].concat();
    for (files, damaged) in [
        ([&checked, &checked, &checked], 0),
        ([&checked, &checked, &checked], 1),
        ([&checked, &unchecked, &checked], 1),
        ([&unchecked, &checked, &unchecked], 1),
        ([&checked, &unchecked, &checked], 0),
    ] {
        let good = files.map(|f| &f[..]).concat();
        let map = Map::of(&good, None);
        let from = files[..damaged].iter().map(|f| f.len()).sum::<usize>();
        for part in map.parts.iter().filter(|p| p.first) {
            let at = part.recs[0].file.start;
            if at < from || at > from + 100 {
                continue;
            }
            assert_eq!(good[at..at + 3], [0, 0, 1], "a raw block");
            for word in [[0, 0, 2], [4, 0, 4], [4, 0, 2], [0, 0, 0], [1, 0, 0]] {
                let mut f = good.clone();
                f[at..at + 3].copy_from_slice(&word);
                let ctx = format!("frame {damaged}, {word:?}");
                let loose = map.loose(&good, &f);
                assert_eq!(loose.len(), !part.checks as usize);
                let s = open(&f[..]).unwrap();
                let got = rescue(&mut s.cursor(), &all, &loose, &ctx);
                if part.checks {
                    assert_eq!(got.missing(), 65_536, "{ctx}");
                    assert!(got.got == map.expected(&good, &f), "{ctx}");
                } else {
                    // Nothing of it, and all of the others.
                    let n = part.recs[0].content.start;
                    assert!(got.got[..n].iter().all(|g| *g), "{ctx}");
                    assert!(got.got[n + src.len()..].iter().all(|g| *g), "{ctx}");
                    let lost = got.got[n..n + src.len()].iter().all(|g| !*g);
                    assert!(lost || word != [0, 0, 2], "{ctx}");
                }
            }
        }
    }
}

/// A file in the data of an application, and every bit of the head of its trailer: the length can then lead
/// into that file. The index notices all of them.
#[test]
fn a_damaged_trailer_prevents_opening() {
    let o = opts(4096).user_data(10_000);
    let inner = pack(&opts(4096), &[&gen("random", 5, 60)]);
    let mut w = Writer::new(Vec::new(), &o);
    w.write_all(&gen("random", 6, 9000)).unwrap();
    w.add_user_data(0, &inner).unwrap();
    let f = w.finish().unwrap();
    let f = [&f[..], &f].concat();
    let m = model::read_frame(&f, 0, None, 1 << 20).unwrap();
    let data = m.trailers[0].1.start;
    for bit in 0..12 * 8 {
        let mut f = f.clone();
        f[data - 12 + bit / 8] ^= 1 << (bit % 8);
        assert!(open(&f[..]).is_err(), "bit {bit}");
    }
}

// ------------------------------------------------------------------ joined frames

fn dicts() -> (EncoderDict, Dict) {
    let bytes = gen("text", 77, 3000);
    (
        EncoderDict::new(&bytes).unwrap(),
        Dict::new(&bytes).unwrap(),
    )
}

/// Damage up to the end of a frame, and into the next one, which has another dictionary or none. The blocks
/// of a frame are never read with the dictionary of another one.
#[test]
fn damage_between_frames_with_different_dictionaries() {
    let (ed, dict) = dicts();
    let other = EncoderDict::new(&gen("text", 78, 3000)).unwrap();
    let src = gen("text", 77, 100_000);
    let o = opts(4096);
    let [with, without, foreign] =
        [Some(&ed), None, Some(&other)].map(|d| frame::compress(&src, d, &o).unwrap());
    let so = SeekOptions::new().dict(&dict);
    let two = [&src[..], &src].concat();
    for (a, b) in [(&with, &without), (&without, &with)] {
        let good = [&a[..], b].concat();
        let map = Map::of(&good, Some(ed.as_bytes()));
        for n in [1, 100, 3000, 9000] {
            // The last check of the first frame stays, and so do its trailer and the next header.
            let mut f = good.clone();
            let end = model::read_frame(a, 0, Some(ed.as_bytes()), 1 << 20).unwrap();
            let end = end.records.last().unwrap().end - 4;
            f[end - n..end].fill(0);
            let next = map.parts.iter().filter(|p| p.first).nth(1).unwrap();
            let next = next.recs[0].file.start;
            f[next..next + n].fill(0);
            let s = Seekable::open(&f[..], &so).unwrap();
            let got = rescue(&mut s.cursor(), &two, &[], &format!("{n} bytes"));
            assert!(got.got == map.expected(&good, &f), "{n}: {:?}", got.gaps);
            assert!(got.missing() < two.len());
            // Over the boundary: the file cannot be opened.
            let mut f = good.clone();
            f[a.len() - n.min(300)..a.len() + n].fill(0);
            assert!(Seekable::open(&f[..], &so).is_err());
        }
    }
    let both = [&with[..], &foreign].concat();
    let e = Seekable::open(&both[..], &so);
    assert_eq!(inner(&e.err().unwrap()), Error::DictMismatch);
}

/// Damage in the last records of a frame costs nothing of the next one.
#[test]
fn the_next_frame_is_not_lost() {
    let o = opts(4096);
    let src = content(9, 360_000, &o);
    let good: Vec<u8> = src.chunks(120_000).flat_map(|c| pack(&o, &[c])).collect();
    let map = Map::of(&good, None);
    let third = map.parts.iter().filter(|p| p.first).nth(2).unwrap();
    assert_eq!(third.recs[0].content.start, 240_000);
    let second = map.parts.iter();
    let second = second.take_while(|p| p.recs[0].content.start < 240_000);
    for r in &second.last().unwrap().recs {
        for at in r.file.start..(r.file.start + 40).min(r.file.end - 4) {
            let mut f = good.clone();
            f[at] ^= 0x55;
            let got = rescue(&mut open(&f[..]).unwrap().cursor(), &src, &[], "one byte");
            assert!(got.got == map.expected(&good, &f), "byte {at}");
            assert!(got.got[240_000..].iter().all(|g| *g), "byte {at}");
        }
    }
}

/// If a part of the file is missing or is there twice, every place in the index is wrong. Such a file cannot
/// be opened. Only whole frames can be missing without an error, as everywhere.
#[test]
fn a_file_with_missing_parts_cannot_be_opened() {
    let src = gen("random", 7, 3 * 40 * 4096);
    let o = opts(4096);
    let good: Vec<u8> = src.chunks(40 * 4096).flat_map(|c| pack(&o, &[c])).collect();
    let map = Map::of(&good, None);
    let recs: Vec<&Rec> = map.parts.iter().flat_map(|p| &p.recs).collect();
    let one = map.frames[0].1.len();
    // All records but the start of the frame and its end, one record, and the length of a frame.
    let mut cuts: Vec<Range<usize>> = (0..45).map(|i| recs[i].file.clone()).collect();
    cuts.push(recs[10].file.start..recs[40].file.start);
    for cut in cuts {
        let mut f = good.clone();
        f.drain(cut.clone());
        assert!(open(&f[..]).is_err(), "without {cut:?}");
        let mut f = good.clone();
        f.splice(cut.start..cut.start, good[cut.clone()].to_vec());
        assert!(open(&f[..]).is_err(), "twice {cut:?}");
    }
    // The length of a frame, from one boundary to the next, or not.
    for i in [0, 1, 5, 16, 30] {
        let mut f = good.clone();
        f.drain(recs[i].file.start..recs[i].file.start + one);
        let rest = [&src[..i * 4096], &src[(i + 40) * 4096..]].concat();
        let ctx = format!("one frame less, from block {i}");
        let got = rescue(&mut open(&f[..]).unwrap().cursor(), &rest, &[], &ctx);
        // The block at the seam does not fit the one before.
        assert_eq!(got.missing(), if i == 0 { 0 } else { 4096 }, "{ctx}");
    }
}

/// The limit that is documented: records of another frame with the same header, at exactly the same
/// positions. A read that starts at a point takes them too, so this is not a matter of the damage.
#[test]
fn the_same_records_of_another_frame_are_not_noticed() {
    let src = gen("random", 8, 80 * 4096);
    let o = opts(4096);
    let mut f: Vec<u8> = src.chunks(40 * 4096).flat_map(|c| pack(&o, &[c])).collect();
    let map = Map::of(&f, None);
    let (from, to) = (map.frames[1].1.start, &map.parts[1].recs);
    let (start, end) = (to[0].file.start - 4, to[15].file.end);
    f.copy_within(from + start..from + end, start);
    let mut c = open(&f[..]).unwrap().cursor();
    let mut b = [0; 4096];
    c.read_at(&mut b, to[0].content.start as u64).unwrap();
    assert!(
        b == src[56 * 4096..57 * 4096],
        "the content of the second frame"
    );
    // Reading in order, both edges are noticed.
    assert_eq!(
        c.read_to_end(&mut vec![]).err().map(|e| inner(&e)),
        Some(Error::ChecksumMismatch)
    );
}

/// The same limit for the first record of a frame, which is at the same positions in all frames with this
/// header and has no check before it. So one of another file is taken for good, also if it is shorter. The
/// error comes behind it, and all other content comes back.
#[test]
fn the_first_record_of_another_file_is_not_noticed() {
    let (n, point) = (3 * 65_536, 65_536);
    let src = gen("random", 9, 2 * n);
    let text = gen("text", 10, point);
    for bs in [4096, 65_536] {
        let o = opts(bs);
        let good: Vec<u8> = src.chunks(n).flat_map(|c| pack(&o, &[c])).collect();
        let map = Map::of(&good, None);
        let other = pack(&o, &[&text[..1000], &text[1000..]]);
        let new = Map::of(&other, None).parts[0].recs[0].file.clone();
        for frame in [0, 1] {
            let ctx = format!("blocks of {bs}, frame {frame}");
            let (content, file, _) = &map.frames[frame];
            let head = &good[file.start..file.start + new.start];
            assert_eq!(head, &other[..new.start], "{ctx}: the same header");
            let mut recs = map.parts.iter().flat_map(|p| &p.recs);
            let old = recs.find(|r| r.file.start == file.start + new.start);
            assert!(new.len() < old.unwrap().file.len(), "{ctx}: it is shorter");
            let mut f = good.clone();
            f[file.start + new.start..][..new.len()].copy_from_slice(&other[new.clone()]);

            // What comes before the error, with the wrong 1000 bytes at the end.
            let before = [&src[..content.start], &text[..1000]].concat();
            let mut got = vec![];
            let e = Reader::new(&f[..]).read_to_end(&mut got).unwrap_err();
            inner(&e);
            assert!(got == before, "{ctx}: in order, {} bytes", got.len());

            let mut c = open(&f[..]).unwrap().cursor();
            let mut got = vec![];
            inner(&c.read_to_end(&mut got).unwrap_err());
            assert!(got == before, "{ctx}: with the index, {} bytes", got.len());
            let gap = c.skip_damage().unwrap().unwrap();
            let len = point - 1000;
            let want = (before.len() as u64, len as u64);
            assert_eq!((gap.at, gap.len), want, "{ctx}");
            let mut rest = vec![];
            c.read_to_end(&mut rest).unwrap();
            assert!(rest == src[content.start + point..], "{ctx}: the rest");
        }
    }
}

// ------------------------------------------------------------------ the call

/// What is no damage, what is refused, and that nothing changes then.
#[test]
fn what_is_not_damage_and_what_is_refused() {
    let src = gen("random", 12, 20_000);
    let good = frame::compress(&src, None, &opts(4096)).unwrap();
    let mut bad = good.clone();
    bad[9000] ^= 1;

    let mut c = open(&good[..]).unwrap().cursor();
    assert_eq!(c.skip_damage().unwrap(), None);
    c.read_exact(&mut [0; 5000]).unwrap();
    assert_eq!(c.skip_damage().unwrap(), None);
    assert_eq!(c.stream_position().unwrap(), 5000);
    c.seek(SeekFrom::Start(1 << 40)).unwrap();
    assert_eq!(c.skip_damage().unwrap(), None);
    // The damage is elsewhere.
    let mut c = open(&bad[..]).unwrap().cursor();
    assert_eq!(c.skip_damage().unwrap(), None);
    c.read_at(&mut [0], 9000).unwrap_err();
    assert_eq!(c.skip_damage().unwrap(), None);

    // Nothing to rely on.
    let scan = |f| Seekable::scan(f, &SeekOptions::new()).unwrap().cursor();
    for f in [&good, &bad] {
        let mut c = scan(&f[..]);
        let _ = c.read_to_end(&mut vec![]);
        let at = c.stream_position().unwrap();
        assert_eq!(inner(&c.skip_damage().unwrap_err()), Error::NoIndex);
        assert_eq!(c.stream_position().unwrap(), at);
    }
    let mut f =
        frame::compress(&gen("text", 1, 20_000), None, &opts(4096).checksum(false)).unwrap();
    let records = model::read_frame(&f, 0, None, 1 << 20).unwrap().records;
    f[records[2].start + 2] |= 0x80;
    let mut c = open(&f[..]).unwrap().cursor();
    let e = c.read_to_end(&mut vec![]).unwrap_err();
    for _ in 0..2 {
        assert_eq!(inner(&c.skip_damage().unwrap_err()), Error::Unsupported);
        assert_eq!(c.stream_position().unwrap(), 8192);
        assert_eq!(inner(&c.read(&mut [0]).unwrap_err()), inner(&e));
    }

    // Without an index there is no way to go on, and a damaged one is no index.
    let plain = frame::compress(&src, None, &FrameOptions::new()).unwrap();
    assert_eq!(error_of_open(&plain), Error::NoIndex);
    let mut f = good.clone();
    let n = f.len();
    f[n - 6] ^= 1;
    assert_eq!(error_of_open(&f), Error::ChecksumMismatch);
    // A reader stops, as always.
    let mut r = Reader::new(&bad[..]);
    let e = r.read_to_end(&mut vec![]).unwrap_err();
    assert_eq!(inner(&r.read(&mut [0]).unwrap_err()), inner(&e));
}

/// A claimed length that is wrong: `scan` believes it, the index does not.
#[test]
fn a_wrong_length_moves_nothing() {
    // Text, so that the length can get smaller and still be more than that of the block.
    let src = gen("text", 14, 100 * 3000);
    let parts: Vec<&[u8]> = src.chunks(3000).collect();
    let good = pack(&opts(65_536), &parts);
    let map = Map::of(&good, None);
    let recs: Vec<&Rec> = map.parts.iter().flat_map(|p| &p.recs).collect();
    let mut f = good.clone();
    f[recs[5].file.start + 3] -= 10;
    let scan = Seekable::scan(&f[..], &SeekOptions::new()).unwrap();
    assert_eq!(scan.content_len(), 299_990);
    let mut c = open(&f[..]).unwrap().cursor();
    let got = rescue(&mut c, &src, &[], "10 bytes less");
    let next = map.parts[1].recs[0].content.start;
    assert_eq!(got.missing(), next - 15_000);
    assert_eq!(got.gaps.len(), 1);
}

/// Blocks with the right check that are not valid. Each costs itself, however many there are.
#[test]
fn blocks_that_cannot_be_decoded_are_skipped() {
    let src = gen("random", 13, 256 * 400);
    let h = Header::new(256, true).flag(TRAILER);
    let mut rs: Vec<Record> = src.chunks(256).map(|b| Record::full(b.to_vec())).collect();
    let mut want = vec![true; src.len()];
    for i in [0, 7, 100, 101, 255, 256, 398, 399] {
        rs[i].block.truncate(200);
        rs[i].word = 200;
        want[i * 256..(i + 1) * 256].fill(false);
    }
    // One that needs a dictionary, in a frame that names none. The reader has it, and must not use it.
    let (ed, dict) = dicts();
    rs[300].block.clear();
    let part = &ed.as_bytes()[100..356];
    let n = Compressor::new().compress_block_append(part, Some(&ed), &mut rs[300].block);
    n.unwrap();
    rs[300].word = rs[300].block.len() as u32;
    want[300 * 256..301 * 256].fill(false);
    rs.push(Record::end());
    let records = model::write(&h, &rs);
    let (mut index, mut stored) = (vec![], 8);
    for (i, r) in rs.iter().enumerate() {
        if i == 256 {
            index.push((i as u64 * 256, stored));
        }
        stored += 3 + r.block.len() as u64 + 4;
    }
    let index = Index {
        points: index,
        content: src.len() as u64,
        stored,
        others: 0,
    };
    let last = u32::from_le_bytes(records[records.len() - 4..].try_into().unwrap());
    let f = [&records[..], &index.trailer(&h, 8, last)].concat();
    let s = Seekable::open(&f[..], &SeekOptions::new().dict(&dict)).unwrap();
    let got = rescue(&mut s.cursor(), &src, &[], "invalid blocks");
    assert!(got.got == want, "{:?}", got.gaps);
    assert_eq!(got.gaps.len(), 6);
    // Another try has the same error.
    let mut c = s.cursor();
    let [a, b] = [0, 0].map(|_| inner(&c.read(&mut [0]).unwrap_err()));
    assert_eq!(a, b);
    assert_ne!(a, Error::ChecksumMismatch);

    // Damage behind such a block and before the next point: now nothing proves what is between them, so
    // all of the part is missing. Block 256 is behind the point, and is not valid either.
    let mut f = f.clone();
    f[8 + (0..20).map(|i| 3 + rs[i].block.len() + 4).sum::<usize>() + 100] ^= 1;
    want[..257 * 256].fill(false);
    let s = Seekable::open(&f[..], &SeekOptions::new().dict(&dict)).unwrap();
    let got = rescue(
        &mut s.cursor(),
        &src,
        &[],
        "invalid blocks and a damaged one",
    );
    assert!(got.got == want, "{:?}", got.gaps);
    assert_eq!((got.gaps[0].at, got.gaps[0].len), (0, 257 * 256));
    assert_eq!(got.gaps.len(), 3);
}

/// A second damaged place in a block that the first call has gone to: what is good before it comes back, and so
/// does a good record that only what is behind it has kept a read from returning.
#[test]
fn a_second_gap_in_a_long_block() {
    const PART: usize = 64 * 1024;
    let bs = 16 * PART;
    let src = gen("text", 9, 2 * bs);
    let good = pack(&opts(bs), &[&src]);
    let m = model::read_frame(&good, 0, None, src.len() as u64).unwrap();
    let start = |i: usize| m.records[i].start;
    assert_eq!(m.records.len(), 33, "32 parts and an empty end");
    // The word of the empty end, or another part.
    let end = (start(32), (31 * PART, 31 * PART));
    let part = (start(21) + 50, (21 * PART, 2 * bs));
    for (i, (at, second)) in [end, part].into_iter().enumerate() {
        let mut f = good.clone();
        f[start(3) + 50] ^= 1;
        f[at] ^= 0x10;
        let mut c = open(&f[..]).unwrap().cursor();
        let out = rescue(&mut c, &src, &[], &format!("case {i}"));
        let from_to = |g: &Gap| (g.at as usize, (g.at + g.len) as usize);
        let gaps: Vec<_> = out.gaps.iter().map(from_to).collect();
        assert_eq!(gaps, [(3 * PART, bs), second], "case {i}");
        // The same without the first gap.
        let mut c = open(&f[..]).unwrap().cursor();
        c.seek(SeekFrom::Start(second.0 as u64)).unwrap();
        assert!(c.read(&mut [0]).is_err(), "case {i}");
        let gap = c.skip_damage().unwrap().unwrap();
        assert_eq!(from_to(&gap), second, "case {i}");
    }
}

// ------------------------------------------------------------------ hostile input

/// The work is linear, also with an index without points. This counts bytes, not time.
#[test]
fn many_damaged_places_cost_a_linear_amount_of_work() {
    let noise = gen("random", 5, 60_000);
    let parts: Vec<&[u8]> = noise.chunks(1).collect();
    let small = pack(&opts(256), &parts);
    let large = pack(&opts(256), &[&gen("random", 6, 700_000)]);
    // Blocks that are not valid behind checks that are right.
    let h = Header::new(256, true).flag(TRAILER);
    let mut rs = Vec::new();
    for i in 0..60_000 {
        rs.push(match i % 2 {
            0 => Record::short(vec![0xFF, 0xFF], 3),
            _ => Record::short(vec![1, 2, 3], 3),
        });
    }
    rs.push(Record::end());
    let invalid = model::write(&h, &rs);
    let last = u32::from_le_bytes(invalid[invalid.len() - 4..].try_into().unwrap());
    let index = Index {
        points: vec![],
        content: 3 * 60_000,
        stored: invalid.len() as u64,
        others: 0,
    };
    let invalid = [&invalid[..], &index.trailer(&h, 8, last)].concat();

    let mut files = vec![("invalid blocks".to_string(), invalid)];
    for (name, good) in [("small", small), ("large", large)] {
        let few = with_points(&good, None, |_| false);
        for (points, good) in [("many points", good), ("no points", few)] {
            let map = Map::of(&good, None);
            for (what, at, from, every) in [
                ("blocks", 5, 1, 2),
                ("lengths", 1, 1, 2),
                ("one block", 5, 1, usize::MAX),
                ("a late block", 5, 2000, usize::MAX),
                ("a late length", 1, 2000, usize::MAX),
            ] {
                let mut f = good.clone();
                let recs = map.parts.iter().flat_map(|p| &p.recs);
                for r in recs
                    .skip(from)
                    .step_by(every)
                    .filter(|r| !r.content.is_empty())
                {
                    f[r.file.start + at] ^= 1;
                }
                files.push((format!("{name}, {points}, {what}"), f));
            }
        }
    }
    for (name, f) in files {
        let far = Far::new(&f, false);
        let mut c = open(&far).unwrap().cursor();
        let n = c.seek(SeekFrom::End(0)).unwrap();
        c.rewind().unwrap();
        far.bytes.store(0, Ordering::Relaxed);
        let (mut buf, mut back, mut gaps) = (vec![0; 5000], 0, 0);
        loop {
            match c.read(&mut buf) {
                Ok(0) => break,
                Ok(k) => back += k as u64,
                Err(_) => {
                    back += c.skip_damage().unwrap().unwrap().len;
                    gaps += 1;
                }
            }
        }
        assert_eq!(back, n, "{name}");
        let bytes = far.bytes.load(Ordering::Relaxed);
        println!("{name}: {gaps} gaps, {bytes} bytes read of {}", f.len());
        assert!(gaps > 0 && bytes <= 5 * f.len() as u64, "{name}: {bytes}");
        assert!(name != "invalid blocks" || gaps == 30_000);
    }
}

/// Indexes that somebody made up, with places where no record can end. All records are good, but one that
/// contradicts the index is not given, like without damage.
#[test]
fn an_index_that_lies_proves_nothing() {
    let src = gen("random", 15, 4 * 256);
    let h = Header::new(256, true).flag(TRAILER);
    let full: Vec<Record> = src.chunks(256).map(|b| Record::full(b.to_vec())).collect();
    let last = |i: usize| Record::last(full[i].block.clone(), 256);
    let some = |n: usize| full[..n].to_vec();
    // Where record `i` starts.
    let at = |i: u64| 8 + 263 * i;
    let all = [some(4), vec![Record::end()]].concat();
    // The records, the points, the length of the content, and what is missing.
    type Case = (Vec<Record>, Vec<(u64, u64)>, u64, &'static [(u64, u64)]);
    // The same if the first block is damaged.
    let damaged: [&[(u64, u64)]; 12] = [
        &[(0, 256)],
        &[(0, 512)],
        &[(0, 1024)],
        &[(0, 256), (768, 256)],
        &[(0, 512)],
        &[(0, 1024)],
        &[(0, 1024)],
        &[(0, 1024)],
        &[(0, 512)],
        &[(0, 256), (1024, 1)],
        &[(0, 256), (768, 132)],
        &[(0, 500)],
    ];
    let cases: [Case; 12] = [
        (all.clone(), vec![(512, at(2))], 1024, &[]),
        // The last record is in the middle, at a point and elsewhere.
        (
            [
                some(1),
                vec![last(1)],
                full[2..].to_vec(),
                vec![Record::end()],
            ]
            .concat(),
            vec![(512, at(2) + 2)],
            1024,
            &[(256, 256)],
        ),
        (
            [
                some(1),
                vec![last(1)],
                full[2..].to_vec(),
                vec![Record::end()],
            ]
            .concat(),
            vec![],
            1024,
            &[(256, 768)],
        ),
        // There is no last record, or one more behind it.
        (some(4), vec![(512, at(2))], 1024, &[(768, 256)]),
        (
            [some(1), vec![last(1), Record::end()]].concat(),
            vec![],
            512,
            &[(256, 256)],
        ),
        // A point is too far on in the frame, by a record or by an empty end.
        (all.clone(), vec![(512, at(3))], 1024, &[(256, 768)]),
        (all.clone(), vec![(512, at(2) + 7)], 1024, &[(256, 768)]),
        // Or in the content.
        (all.clone(), vec![(768, at(2))], 1024, &[(512, 512)]),
        // The content is shorter or longer than the records.
        (all.clone(), vec![], 512, &[(256, 256)]),
        (all.clone(), vec![(512, at(2))], 1025, &[(1024, 1)]),
        (all.clone(), vec![(512, at(2))], 900, &[(768, 132)]),
        (vec![full[0].clone(), last(1)], vec![], 500, &[(256, 244)]),
    ];
    for (i, (records, points, content, want)) in cases.into_iter().enumerate() {
        let f = model::write(&h, &records);
        let last = u32::from_le_bytes(f[f.len() - 4..].try_into().unwrap());
        let index = Index {
            points,
            content,
            stored: f.len() as u64,
            others: 0,
        };
        let mut f = [&f[..], &index.trailer(&h, 8, last)].concat();
        let mut full = src[..content.min(1024) as usize].to_vec();
        full.resize(content as usize, 0);
        for want in [want, damaged[i]] {
            let mut c = open(&f[..]).unwrap().cursor();
            let got = rescue(&mut c, &full, &[], &format!("case {i}"));
            let gaps: Vec<_> = got.gaps.iter().map(|g| (g.at, g.len)).collect();
            assert_eq!(gaps, want, "case {i}");
            f[100] ^= 1;
        }
    }
}

/// Indexes that somebody made up, with lengths up to the largest number. Nothing overflows or panics, and
/// the calls come to an end.
#[test]
fn a_made_up_index_gives_no_panic() {
    let h = Header::new(256, true).flag(TRAILER);
    let block = vec![7; 256];
    // A record that is right at any position.
    let record = |kind: u32, content: u64, before: u32| {
        let mut b = (kind | 256).to_le_bytes()[..3].to_vec();
        if kind != 0 {
            b.extend([255, 0]);
        }
        b.extend(&block);
        let check = model::next_check(&b, h.h(), content, before);
        b.extend(check.to_le_bytes());
        (b, check)
    };
    let mut r = Rng::new(3);
    for content in [u64::MAX, u64::MAX - 1, 1 << 63, 1 << 33, 1000] {
        for left in [1, 2, 255, 256, 257, 600] {
            for damaged in [false, true] {
                for kind in [0, model::SHORT, model::LAST] {
                    let point = content - left;
                    let (one, c) = record(0, 0, 0);
                    let (two, c) = record(kind, point, c);
                    let end = point.wrapping_add(256);
                    let (three, c) = record(model::LAST, end, c);
                    let head = h.bytes();
                    let stored = (head.len() + one.len()) as u64;
                    let mut f = [&head[..], &one, &two, &three].concat();
                    let index = Index {
                        points: vec![(point, stored)],
                        content,
                        stored: f.len() as u64,
                        others: 0,
                    };
                    f.extend(index.trailer(&h, head.len() as u64, c));
                    if damaged {
                        f[stored as usize + 20] ^= 1;
                    }
                    let mut c = open(&f[..]).unwrap().cursor();
                    let mut places = vec![0, 255, 256, 257, point, point + left - 1];
                    places.push(point - r.below(300).min(point));
                    for pos in places {
                        c.seek(SeekFrom::Start(pos)).unwrap();
                        for _ in 0..6 {
                            let before = c.stream_position().unwrap();
                            assert!(before <= content);
                            if c.read(&mut [0; 1000]).is_ok() {
                                continue;
                            }
                            let gap = c.skip_damage().unwrap().unwrap();
                            assert_eq!(gap.at, before);
                            assert_eq!(c.stream_position().unwrap(), before + gap.len);
                        }
                    }
                }
            }
        }
    }
}
