//! Blocks of more than one record (FORMAT.md §2.2, feature `frame`): blocks of up to 1 MiB, and blocks that
//! go on behind a flush. All writers against all readers and the reference reader of `common/frame.rs`,
//! jumps into a block, and damage in the middle of one.

mod common;

use std::io::{self, BufRead, Read, Seek, SeekFrom, Write};
use std::ops::Range;
use std::sync::atomic::{AtomicU64, Ordering};

use common::frame as model;
use common::inputs::gen;
use common::stream::{decode_in_pieces, encode_in_pieces, Cuts};
use simdlz::frame::{
    self, Decoder, Encoder, FrameOptions, ReadAt, Reader, SeekOptions, Seekable, ThreadedWriter,
    Writer,
};
use simdlz::Error;

const KIB: usize = 1024;
const MIB: usize = 1 << 20;
const ALL: usize = (1 << 24) - 1;

fn opts(bs: usize) -> FrameOptions {
    FrameOptions::new().block_size(bs).unwrap().index(true)
}

/// Text, then what does not compress, then text that repeats the first: each kind crosses the ends of parts.
fn content(n: usize) -> Vec<u8> {
    let mut v = gen("text", 3, n.min(150 * KIB));
    v.extend(gen("random", 4, n.saturating_sub(v.len()).min(100 * KIB)));
    while v.len() < n {
        let k = (n - v.len()).min(v.len());
        v.extend_from_within(..k);
    }
    v
}

/// The start of each record in the frame and in the content, and whether it starts a block.
fn records(f: &[u8]) -> Vec<(Range<usize>, u64, bool)> {
    let m = model::read_frame(f, 0, None, u64::MAX).unwrap();
    let mut at = 0;
    let part = (1u64 << f[6]).min(model::PART as u64);
    let record = |r: Range<usize>| {
        let word = u32::from_le_bytes([f[r.start], f[r.start + 1], f[r.start + 2], 0]);
        let here = at;
        at += match (word & (model::LAST | model::SHORT), word & model::TOTAL) {
            (0, _) => part,
            (_, 0) => 0,
            _ => u16::from_le_bytes([f[r.start + 3], f[r.start + 4]]) as u64 + 1,
        };
        (r, here, word & model::JOINED == 0)
    };
    m.records.into_iter().map(record).collect()
}

/// Everything that reads gives `want`.
fn read_everywhere(f: &[u8], want: &[u8], ctx: &str) {
    assert!(
        frame::decompress(f, None, want.len()).as_deref() == Ok(want),
        "{ctx}: decompress"
    );
    let mut back = vec![0; want.len()];
    let mut r = Reader::new(f);
    r.read_exact(&mut back).unwrap();
    assert!(
        back == want && r.read(&mut [0]).unwrap() == 0,
        "{ctx}: read_exact"
    );
    let (mut r, mut at) = (Reader::new(f), 0);
    loop {
        let b = r.fill_buf().unwrap();
        assert!(want[at..].starts_with(b), "{ctx}: fill_buf at {at}");
        // Not all at once.
        let n = b.len().min(40_000);
        if n == 0 {
            break;
        }
        at += n;
        r.consume(n);
    }
    assert_eq!(at, want.len(), "{ctx}");
    let mut d = Decoder::new();
    for (input, output) in [(1000, 70_000), (ALL, 200_000), (ALL, ALL), (99_999, 1000)] {
        d.reset();
        let (mut input, mut output) = (Cuts::Same(input), Cuts::Same(output));
        let (back, end) = decode_in_pieces(&mut d, f, &mut input, &mut output);
        assert!(
            end == Ok(f.len()) && back == want,
            "{ctx}: {input:?}, {output:?}"
        );
    }
    for s in [
        Seekable::open(f, &SeekOptions::new()).unwrap(),
        Seekable::scan(f, &SeekOptions::new()).unwrap(),
    ] {
        back.fill(0);
        s.decompress_into(&mut back, 2).unwrap();
        assert!(back == want, "{ctx}: decompress_into");
        back.fill(0);
        let mut c = s.cursor();
        assert_eq!(c.read_at(&mut back, 0).unwrap(), want.len());
        assert!(back == want, "{ctx}: read_at");
        // Back and forth, with reads of a few bytes and of several parts.
        let mut at = 7;
        for i in 0..24 {
            let n = [10, 100_000, 3000][i % 3];
            let end = want.len().min(at + n);
            let start = at.min(end);
            let mut b = vec![0; n];
            let k = c.read_at(&mut b, at as u64).unwrap();
            assert!(b[..k] == want[start..end], "{ctx}: {n} bytes at {at}");
            // Now and then right behind the last read.
            at = if i % 4 == 0 {
                end
            } else {
                (at * 31 + 65_537) % (want.len() + 1)
            };
        }
    }
}

/// Item by item, what all writers have in common: the content comes back, for all lengths around a part and
/// a block. The bytes do not depend on the writer, the pieces or the number of threads.
#[test]
fn all_writers_and_readers() {
    let src = content(3 * MIB);
    for bs in [256, 4 * KIB, 64 * KIB, 256 * KIB, MIB] {
        let o = opts(bs);
        for n in [
            0,
            1,
            64 * KIB - 1,
            64 * KIB,
            64 * KIB + 1,
            MIB - 1,
            MIB,
            MIB + 1,
            3 * MIB,
        ] {
            let ctx = format!("{n} B, blocks of {bs}");
            let src = &src[..n];
            let once = frame::compress(src, None, &o).unwrap();
            let m = model::read_frame(&once, 0, None, n as u64).unwrap();
            assert!(m.content == src, "{ctx}: the reference reader");
            read_everywhere(&once, src, &ctx);

            let mut out = vec![0; frame::max_frame_len(n, &o)];
            for threads in [1, 2, 4] {
                let k = frame::compress_into(src, None, &o, &mut out, threads).unwrap();
                assert!(out[..k] == once, "{ctx}: compress_into, {threads} threads");
            }
            let sized = n > bs.min(64 * KIB);
            // In a debug build, single bytes take long.
            for piece in [1, 1000, ALL]
                .into_iter()
                .filter(|&p| p > 1 || n <= MIB + 1)
            {
                let ctx = format!("{ctx}, pieces of {piece}");
                let mut e = Encoder::new(&o);
                e.set_content_size(sized.then_some(n as u64)).unwrap();
                let (mut input, mut output) = (Cuts::Same(piece), Cuts::Same(100_000));
                let f = encode_in_pieces(&mut e, src, &[], &mut input, &mut output);
                // Without a declared size, a full record needs an empty end.
                assert!(
                    f == once || !sized && n == bs.min(64 * KIB),
                    "{ctx}: Encoder"
                );
                let mut w = Writer::new(Vec::new(), &o);
                src.chunks(piece).for_each(|b| w.write_all(b).unwrap());
                let f = w.finish().unwrap();
                assert!(
                    frame::decompress(&f, None, n).as_deref() == Ok(src),
                    "{ctx}: Writer"
                );
                for threads in [1, 2, 4] {
                    let mut w = ThreadedWriter::new(Vec::new(), &o, threads);
                    src.chunks(piece).for_each(|b| w.write_all(b).unwrap());
                    let got = w.finish().unwrap();
                    assert!(got == f, "{ctx}: ThreadedWriter, {threads} threads");
                }
            }
        }
    }
}

/// A flush ends a record and not the block: what follows refers to the content before it. Threads make the
/// same bytes, whichever of them has the block then.
#[test]
fn a_flush_keeps_the_window() {
    let src = content(MIB + 300 * KIB);
    // Within a part, right at the end of one, in the second part, behind a block, and many small ones.
    let mut flushes = vec![
        100,
        5000,
        64 * KIB,
        64 * KIB + 1,
        200 * KIB,
        256 * KIB + 9,
        MIB,
        MIB + 70_000,
    ];
    flushes.extend((1..40).map(|i| 600 * KIB + 50 * i));
    flushes.sort_unstable();
    for bs in [256, 4 * KIB, 64 * KIB, 256 * KIB, MIB] {
        let o = opts(bs);
        let mut first = None;
        for piece in [999, ALL] {
            let mut e = Encoder::new(&o);
            let (mut input, mut output) = (Cuts::Same(piece), Cuts::Same(ALL));
            let f = encode_in_pieces(&mut e, &src, &flushes, &mut input, &mut output);
            assert!(
                *first.get_or_insert(f.clone()) == f,
                "blocks of {bs}, pieces of {piece}"
            );
        }
        let f = first.unwrap();
        read_everywhere(&f, &src, &format!("flushes, blocks of {bs}"));
        let starts = records(&f).iter().filter(|r| r.2).count();
        assert_eq!(
            starts,
            src.len().div_ceil(bs) + src.len().is_multiple_of(bs) as usize
        );
        for threads in [1, 2, 4] {
            let mut w = ThreadedWriter::new(Vec::new(), &o, threads);
            let mut at = 0;
            for &end in &flushes {
                w.write_all(&src[at..end]).unwrap();
                w.flush().unwrap();
                let sent = frame_so_far(w.get_ref());
                assert!(sent == src[..end], "blocks of {bs}, flushed at {end}");
                at = end;
            }
            w.write_all(&src[at..]).unwrap();
            assert!(
                w.finish().unwrap() == f,
                "blocks of {bs}, {threads} threads"
            );
        }
    }
    // The gain: 200 messages of 50 bytes that are alike.
    let mut w = Writer::new(Vec::new(), &FrameOptions::new());
    let message = gen("random", 1, 50);
    for _ in 0..200 {
        w.write_all(&message).unwrap();
        w.flush().unwrap();
    }
    assert!(w.finish().unwrap().len() < 200 * 25);
}

/// Messages of one length, each flushed: the content comes back, for lengths around a part too, and
/// any number of threads makes the same bytes. Every fourth message has several parts, so that other
/// threads than the caller's get the open block.
#[test]
fn messages_of_one_length() {
    let src = content(MIB + 300 * KIB);
    for bs in [256, 4 * KIB, 64 * KIB, 256 * KIB, MIB] {
        for n in [1, 100, 1000, 64 * KIB - 1, 64 * KIB, 64 * KIB + 1, bs] {
            for long in [0, 150_000] {
                let ctx = format!("{n} B, then {long}, blocks of {bs}");
                let write = |w: &mut dyn Write| {
                    let mut rest = &src[..src.len().min(2000 * n)];
                    for i in 0.. {
                        let k = if i % 4 == 3 && i < 24 { long.max(n) } else { n };
                        let (part, behind) = rest.split_at(k.min(rest.len()));
                        w.write_all(part).unwrap();
                        w.flush().unwrap();
                        rest = behind;
                        if rest.is_empty() {
                            break;
                        }
                    }
                };
                let mut w = Writer::new(Vec::new(), &opts(bs));
                write(&mut w);
                let f = w.finish().unwrap();
                let len = src.len().min(2000 * n);
                assert!(
                    frame::decompress(&f, None, len).as_deref() == Ok(&src[..len]),
                    "{ctx}"
                );
                for threads in [1, 2, 4] {
                    let mut w = ThreadedWriter::new(Vec::new(), &opts(bs), threads);
                    write(&mut w);
                    assert!(w.finish().unwrap() == f, "{ctx}: {threads} threads");
                }
            }
        }
    }
}

/// A block does not know what was before it, whatever was flushed: the same content in the next block, in the
/// next frame and in a frame after a reset gives the same records.
#[test]
fn nothing_goes_over_the_start_of_a_block() {
    for bs in [256, 4 * KIB, 64 * KIB, 256 * KIB] {
        let o = FrameOptions::new().block_size(bs).unwrap().checksum(false);
        let block = gen("text", 3, bs);
        for cuts in [&[100, bs][..], &[bs / 2 + 1, bs / 2 + 9, bs], &[bs - 1, bs]] {
            let ctx = format!("blocks of {bs}, {cuts:?}");
            let write = |w: &mut dyn Write| {
                let mut at = 0;
                for &end in cuts {
                    w.write_all(&block[at..end]).unwrap();
                    w.flush().unwrap();
                    at = end;
                }
            };
            let mut w = Writer::new(Vec::new(), &o);
            let mut ends = Vec::new();
            for _ in 0..3 {
                write(&mut w);
                ends.push(w.get_ref().len());
            }
            let f = w.get_ref();
            let one = f[ends[0]..ends[1]].to_vec();
            assert!(f[..ends[0]].ends_with(&one), "{ctx}: the first block");
            assert!(f[ends[1]..ends[2]] == one, "{ctx}: the third block");

            // Dropped or ended in the middle of a block.
            let mut e = Encoder::new(&o);
            let mut out = vec![0; 2 * bs + 1000];
            e.encode(&block[..bs / 2], &mut out).unwrap();
            e.flush(&mut out).unwrap();
            e.reset();
            let mut w = Writer::with_encoder(Vec::new(), e);
            write(&mut w);
            assert!(*w.get_ref() == f[..ends[0]], "{ctx}: after a reset");
            w.write_all(&block[..bs / 2]).unwrap();
            w.flush().unwrap();
            w.end_frame().unwrap();
            let at = w.get_ref().len();
            write(&mut w);
            assert!(w.get_ref()[at..] == f[..ends[0]], "{ctx}: the next frame");
            for threads in [1, 3] {
                let mut w = ThreadedWriter::new(Vec::new(), &o, threads);
                w.write_all(&block[..bs / 2]).unwrap();
                w.flush().unwrap();
                w.end_frame().unwrap();
                let at = w.get_ref().len();
                write(&mut w);
                assert!(
                    w.get_ref()[at..] == f[..ends[0]],
                    "{ctx}: {threads} threads"
                );
            }
        }
    }
}

/// The content of a frame that has no end yet.
fn frame_so_far(f: &[u8]) -> Vec<u8> {
    let mut out = vec![0; 2 * MIB];
    let p = Decoder::new().decode(f, &mut out).unwrap();
    assert_eq!(p.read, f.len());
    out.truncate(p.written);
    out
}

/// Fails on every access outside of one range, once it is set. Counts what is read.
struct Fence<'a> {
    data: &'a [u8],
    start: AtomicU64,
    end: AtomicU64,
    read: AtomicU64,
}

impl ReadAt for Fence<'_> {
    fn size(&self) -> io::Result<u64> {
        Ok(self.data.len() as u64)
    }
    fn read_at(&self, buf: &mut [u8], at: u64) -> io::Result<usize> {
        let end = at + buf.len() as u64;
        if at < self.start.load(Ordering::Relaxed) || end > self.end.load(Ordering::Relaxed) {
            return Err(io::Error::other("outside of the block"));
        }
        self.read.fetch_add(buf.len() as u64, Ordering::Relaxed);
        buf.copy_from_slice(&self.data[at as usize..end as usize]);
        Ok(buf.len())
    }
}

/// With the index, a jump reads one block and no byte of another, but for the 4 bytes of the check right
/// before it, which its own check needs. It stops behind the wanted byte, and reading on reads each record
/// once.
#[test]
fn a_jump_reads_only_its_block() {
    let src = content(3 * MIB);
    for bs in [64 * KIB, 256 * KIB, MIB] {
        let f = frame::compress(&src, None, &opts(bs)).unwrap();
        let records = records(&f);
        let source = Fence {
            data: &f,
            start: AtomicU64::new(0),
            end: AtomicU64::new(u64::MAX),
            read: AtomicU64::new(0),
        };
        let s = Seekable::open(&source, &SeekOptions::new()).unwrap();
        for n in 0..src.len() / bs {
            let mine = |r: &&(Range<usize>, u64, bool)| r.1 as usize / bs == n;
            let block: Vec<_> = records.iter().filter(mine).collect();
            let start = block[0].0.start as u64;
            source
                .start
                .store(start - if n > 0 { 4 } else { 0 }, Ordering::Relaxed);
            source
                .end
                .store(block.last().unwrap().0.end as u64, Ordering::Relaxed);
            for at in [0, 1, bs / 2, bs - 1] {
                let ctx = format!("byte {at} of block {n} of {bs}");
                let at = n * bs + at;
                source.read.store(0, Ordering::Relaxed);
                let mut c = s.cursor();
                let mut b = [0];
                assert_eq!(c.read_at(&mut b, at as u64).unwrap(), 1, "{ctx}");
                assert_eq!(b[0], src[at], "{ctx}");
                let i = block.iter().rposition(|r| r.1 as usize <= at).unwrap();
                let all = block.last().unwrap().0.end as u64 - start;
                let up_to = |i: usize| {
                    let read = source.read.load(Ordering::Relaxed);
                    // A read asks for the longest record that there can be, and the rest of it waits.
                    let end = block[i].0.end as u64 - start + 65_600;
                    assert!(read <= end.min(all + 4), "{ctx}: {read} of {all}");
                };
                up_to(i);
                // To the end of the block, in small steps: nothing is read twice.
                c.seek(SeekFrom::Start(at as u64)).unwrap();
                let mut rest = vec![0; (n + 1) * bs - at];
                for b in rest.chunks_mut(30_000) {
                    c.read_exact(b).unwrap();
                }
                assert!(rest == src[at..][..rest.len()], "{ctx}");
                up_to(block.len() - 1);
                assert!(c.memory_bytes() <= 200 * KIB, "{ctx}: {}", c.memory_bytes());
            }
            let mut other = [0];
            let r = s
                .cursor()
                .read_at(&mut other, ((n * bs + bs) % src.len()) as u64);
            assert!(r.is_err(), "the source does not notice other blocks");
        }
    }
}

/// Damage in each record in turn costs the rest of its block, and nothing before it or behind the block. All
/// readers say so.
fn damage_each_record(good: &[u8], src: &[u8], ctx: &str) {
    let records = records(good);
    for (i, (r, at, starts)) in records.iter().enumerate() {
        // The last byte before the check is one of the block.
        let mut f = good.to_vec();
        f[r.end - 5] ^= 0x10;
        let (at, ctx) = (*at as usize, format!("{ctx}, record {i}"));
        // Every reader: the content before it, and then the same error.
        assert_eq!(
            frame::decompress(&f, None, src.len()),
            Err(Error::ChecksumMismatch)
        );
        let mut d = Decoder::new();
        let (mut input, mut output) = (Cuts::Same(ALL), Cuts::Same(50_000));
        let (back, e) = decode_in_pieces(&mut d, &f, &mut input, &mut output);
        assert_eq!((back.len(), e), (at, Err(Error::ChecksumMismatch)), "{ctx}");
        let mut b = vec![0; src.len()];
        let e = Reader::new(&f[..]).read_exact(&mut b).unwrap_err();
        let inner = |e: &io::Error| *e.get_ref().unwrap().downcast_ref::<Error>().unwrap();
        assert_eq!(inner(&e), Error::ChecksumMismatch, "{ctx}");
        let s = Seekable::open(&f[..], &SeekOptions::new()).unwrap();
        let e = s.decompress_into(&mut b, 2).unwrap_err();
        assert_eq!(inner(&e), Error::ChecksumMismatch, "{ctx}");

        let mut c = s.cursor();
        let (mut back, mut gaps) = (Vec::new(), Vec::new());
        while c.read_to_end(&mut back).is_err() {
            let gap = c.skip_damage().unwrap().expect("damage");
            assert_eq!(gap.at as usize, back.len(), "{ctx}");
            gaps.push(gap.at as usize..(gap.at + gap.len) as usize);
            back.resize(back.len() + gap.len as usize, 0);
        }
        let next = records[i + 1..].iter().find(|r| r.2);
        let end = next.map_or(src.len(), |r| r.1 as usize);
        assert!(gaps.len() == 1 && gaps[0] == (at..end), "{ctx}: {gaps:?}");
        assert!(
            back[..at] == src[..at] && back[end..] == src[end..],
            "{ctx}"
        );
        // After a seek into the lost part, too, and to a good record of that block.
        let inside = at + (end - at > 1) as usize;
        c.seek(SeekFrom::Start(inside as u64)).unwrap();
        let gap = c.skip_damage().unwrap().unwrap();
        assert_eq!((gap.at + gap.len) as usize, end, "{ctx}");
        if !starts {
            let mut b = [0; 10];
            assert_eq!(c.read_at(&mut b, at as u64 - 10).unwrap(), 10, "{ctx}");
            assert!(b == src[at - 10..at], "{ctx}");
        }
    }
}

#[test]
fn damage_in_the_middle_of_a_block() {
    let src = content(3 * MIB + 5);
    for bs in [256 * KIB, MIB] {
        let good = frame::compress(&src, None, &opts(bs)).unwrap();
        damage_each_record(&good, &src, &format!("blocks of {bs}"));
    }
}

/// Blocks of more than a part that end before they are full. The format allows them, and nothing here writes
/// them: each is put together from the records of a frame of its own.
#[test]
fn blocks_that_end_early() {
    let all = content(700 * KIB);
    for bs in [256 * KIB, MIB] {
        for lens in [
            &[100 * KIB, 70 * KIB, 5][..],
            &[64 * KIB, 64 * KIB, 200 * KIB],
            &[10, 65 * KIB, 129 * KIB],
            &[128 * KIB, 1, 64 * KIB + 1],
            &[3 * 64 * KIB + 9, 300, 300],
        ] {
            let ctx = format!("blocks of {lens:?}, at most {bs}");
            let mut rs = Vec::new();
            let mut at = 0;
            for n in lens {
                let o = opts(bs).checksum(false).index(false);
                let f = frame::compress(&all[at..at + n], None, &o).unwrap();
                at += n;
                let mut starts: Vec<_> = records(&f).iter().map(|r| r.1 as usize).collect();
                starts.push(*n);
                for (i, r) in records(&f).iter().enumerate() {
                    let word =
                        u32::from_le_bytes([f[r.0.start], f[r.0.start + 1], f[r.0.start + 2], 0]);
                    let block = f[r.0.end - (word & model::TOTAL) as usize..r.0.end].to_vec();
                    let r = match starts[i + 1] - starts[i] {
                        model::PART => model::Record::full(block),
                        len => model::Record::short(block, len),
                    };
                    rs.push(if i > 0 { r.joined() } else { r });
                }
            }
            let last = rs.last_mut().unwrap();
            last.word = last.word & !model::SHORT | model::LAST;
            let src = &all[..at];
            let h = model::Header::new(bs, true).flag(model::TRAILER);
            let f = model::write(&h, &rs);
            // The model wants the trailer too.
            let empty = [&f[..], &model::trailer(&h, 2, b"")].concat();
            let m = model::read_frame(&empty, 0, None, at as u64).unwrap();
            assert!(m.content == src, "{ctx}: the reference reader");
            let index = model::Index::of(&f, &m);
            assert_eq!(index.points.len(), lens.len() - 1, "{ctx}");
            let last = u32::from_le_bytes(f[f.len() - 4..].try_into().unwrap());
            let f = [&f[..], &index.trailer(&h, m.records[0].start as u64, last)].concat();
            read_everywhere(&f, src, &ctx);
            damage_each_record(&f, src, &ctx);
        }
    }
}

/// Going back in a block by up to 64 KiB costs a copy, and nothing is read: over the end of a part, to a record
/// before a flush, and from a position that small reads have reached. The content is right after every step, also
/// behind a large read, which can leave less.
#[test]
fn going_back_in_a_block() {
    let src = content(MIB + 300 * KIB);
    let whole = frame::compress(&src, None, &opts(MIB)).unwrap();
    let mut w = Writer::new(Vec::new(), &opts(MIB));
    for part in src.chunks(30_011) {
        w.write_all(part).unwrap();
        w.flush().unwrap();
    }
    let flushed = w.finish().unwrap();
    for (f, ctx) in [(&whole, "whole parts"), (&flushed, "flushed")] {
        let source = Fence {
            data: f,
            start: AtomicU64::new(0),
            end: AtomicU64::new(u64::MAX),
            read: AtomicU64::new(0),
        };
        let s = Seekable::open(&source, &SeekOptions::new()).unwrap();
        for large in [false, true] {
            let mut c = s.cursor();
            let check = |c: &mut frame::Cursor<_>, at: usize, n: usize| {
                let mut b = vec![0; n];
                let before = source.read.load(Ordering::Relaxed);
                let k = c.read_at(&mut b, at as u64).unwrap();
                assert_eq!(k, n.min(src.len() - at), "{ctx}, {n} bytes at {at}");
                assert!(b[..k] == src[at..at + k], "{ctx}, {n} bytes at {at}");
                source.read.load(Ordering::Relaxed) - before
            };
            // The end of each step, at and around the ends of parts.
            for i in 1..=20 {
                for end in [i * 64 * KIB, i * 64 * KIB + 10, i * 64 * KIB + 40_000] {
                    let n = if large { 150_000.min(end) } else { 20 };
                    check(&mut c, end - n, n);
                    let block = (end - 1) / MIB * MIB;
                    for back in [1, 20, 30_000, 64 * KIB - 1, 64 * KIB] {
                        if large || end - block < back {
                            // To where it was, too.
                            check(&mut c, end - back.min(end), 20);
                            check(&mut c, end - 1, 30);
                        } else {
                            let read = check(&mut c, end - back, back.min(20));
                            assert_eq!(read, 0, "{ctx}: {back} back from {end}");
                            let read = check(&mut c, end - back, back);
                            assert_eq!(read, 0, "{ctx}: all {back} up to {end}");
                        }
                    }
                }
            }
        }
    }
}

/// A read that starts at a block and runs into a record that the cursor has kept from another read.
#[test]
fn a_read_over_what_was_kept() {
    let src = gen("text", 8, 256);
    let mut w = Writer::new(Vec::new(), &opts(256));
    for part in [0..3, 3..31, 31..50, 50..200] {
        w.write_all(&src[part]).unwrap();
        w.flush().unwrap();
    }
    w.write_all(&src[200..]).unwrap();
    let f = w.finish().unwrap();
    for kept in [0, 10, 40, 60, 210] {
        for end in 1..=256 {
            let mut c = Seekable::open(&f[..], &SeekOptions::new())
                .unwrap()
                .cursor();
            c.read_at(&mut [0; 2], kept).unwrap();
            let mut b = vec![0; end];
            c.read_at(&mut b, 0).unwrap();
            assert!(b == src[..end], "{end} bytes, {kept} was kept");
            let mut b = vec![0; 256 - end];
            c.read_at(&mut b, end as u64).unwrap();
            assert!(b == src[end..], "from {end} on, {kept} was kept");
        }
    }
}

/// An index that leads into the middle of a block is an error, in a read and when all is read.
#[test]
fn a_point_in_the_middle_of_a_block() {
    let src = content(MIB);
    let f = frame::compress(&src, None, &opts(256 * KIB)).unwrap();
    let m = model::read_frame(&f, 0, None, src.len() as u64).unwrap();
    // Points at each record, as the frame would have them if each record were a block.
    let first = m.records[0].start;
    let h = model::Header::new(256 * KIB, true)
        .size(src.len() as u64)
        .flag(model::TRAILER);
    let all = records(&f);
    let index = model::Index {
        points: all[1..].iter().map(|r| (r.1, r.0.start as u64)).collect(),
        content: src.len() as u64,
        stored: m.records.last().unwrap().end as u64,
        others: 0,
    };
    let end = index.stored as usize;
    let last = u32::from_le_bytes(f[end - 4..end].try_into().unwrap());
    let f = [&f[..end], &index.trailer(&h, first as u64, last)].concat();
    let s = Seekable::open(&f[..], &SeekOptions::new()).unwrap();
    for (r, at, starts) in &all {
        let e = s.cursor().read_at(&mut [0; 9], *at);
        assert_eq!(e.is_ok(), *starts, "the record at {}", r.start);
    }
    assert!(s.decompress_into(&mut vec![0; src.len()], 2).is_err());
    // Readers that do not use the index do not mind.
    assert!(frame::decompress(&f, None, src.len()).as_deref() == Ok(&src[..]));
}
