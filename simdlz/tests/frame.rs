//! Frame v3 (FORMAT.md §2, feature `frame`): the one-shot functions against the reference reader
//! and writer of `common/frame.rs`, one invalid frame per rule, damage of all kinds, and the golden
//! set F1. What the functions allocate is in `memory.rs`.
//!
//! `FrameOptions` defaults are not specified, so every test sets both options explicitly.
//!
//! Seeds: `SIMDLZ_SEEDS` (default 400), `SIMDLZ_SEED` replays one.

mod common;

use std::io::Write;
use std::panic::{catch_unwind, AssertUnwindSafe};

use common::api::{class, mutate, seeds};
use common::format::{lits, op, plan};
use common::frame::{self as model, Header, Record, LAST, MORE, SHORT, TOTAL, TRAILER};
use common::golden::{self, xxh3};
use common::inputs::{gen, Rng};
use common::vectors::random_block;
use simdlz::frame::{self, Encoder, FrameOptions, ParCompress, ThreadedWriter, Writer};
use simdlz::{Compressor, Dict, EncoderDict, Error};

// ------------------------------------------------------------------ helpers

struct D {
    bytes: Vec<u8>,
    enc: EncoderDict,
    dec: Dict,
}

fn dict() -> D {
    let bytes = golden::train64k();
    D {
        enc: EncoderDict::new(&bytes).unwrap(),
        dec: Dict::new(&bytes).unwrap(),
        bytes,
    }
}

fn opts(checksum: bool, bs: usize) -> FrameOptions {
    FrameOptions::new()
        .checksum(checksum)
        .block_size(bs)
        .unwrap()
}

/// The records of `content` with the crate's blocks. The content ends with the last block, or, if
/// `empty_end` is set and that block is full, with an empty record behind it: a writer that does
/// not know that the content is over has to end it like this.
fn records(content: &[u8], bs: usize, dict: Option<&D>, empty_end: bool) -> Vec<Record> {
    let mut c = Compressor::new();
    let mut v = Vec::new();
    for chunk in content.chunks(bs) {
        let mut b = Vec::new();
        c.compress_block_append(chunk, dict.map(|d| &d.enc), &mut b)
            .unwrap();
        v.push(Record::full(b));
    }
    if content.is_empty() || (empty_end && content.len().is_multiple_of(bs)) {
        v.push(Record::end());
    } else {
        let block = v.pop().unwrap().block;
        v.push(Record::last(block, content.len() - v.len() * bs));
    }
    v
}

fn header(bs: usize, checks: bool, dict: Option<&D>) -> Header {
    let h = Header::new(bs, checks);
    match dict {
        Some(d) => h.dict(&d.bytes),
        None => h,
    }
}

/// A frame of unknown content size, as a streaming writer writes it.
fn stream(content: &[u8], bs: usize, checks: bool, dict: Option<&D>) -> Vec<u8> {
    let h = header(bs, checks, dict);
    model::write(&h, &records(content, bs, dict, true))
}

fn brief(r: &Result<Vec<u8>, String>) -> String {
    match r {
        Ok(b) => format!("Ok({} bytes, {:016x})", b.len(), xxh3(b)),
        Err(e) => format!("Err({e})"),
    }
}

fn read(f: &[u8], dict: Option<&D>, max: usize) -> Result<Vec<u8>, String> {
    frame::decompress(f, dict.map(|d| &d.dec), max).map_err(|e| class(&e))
}

/// The result of `f` in the reference reader and in the crate: this content or this error. If the
/// reference reader gives another, `f` is wrong: the test that made it, or `frame::compress`, or an
/// old golden file.
#[track_caller]
fn expect(f: &[u8], dict: Option<&D>, max: usize, want: Result<&[u8], &str>, ctx: &str) {
    let want = want.map(<[u8]>::to_vec).map_err(str::to_string);
    let m = model::read(f, dict.map(|d| &d.bytes[..]), max as u64).map_err(|e| e.class());
    assert!(
        m == want,
        "{ctx}: the reference reader gives {}, expected {}",
        brief(&m),
        brief(&want)
    );
    let got = read(f, dict, max);
    assert!(
        got == want,
        "{ctx}: decompress gives {}, expected {}",
        brief(&got),
        brief(&want)
    );
}

// ------------------------------------------------------------------ valid frames

/// The frames that FORMAT.md §2.7 spells out. The one with an index is also in `frame_seek`.
#[test]
fn the_examples_of_the_specification() {
    let examples = model::examples();
    let [empty, two, own, index, joined] = &examples[..] else {
        panic!("{} examples", examples.len());
    };
    let crate_writes = |parts: &[&[u8]], o: &FrameOptions, data: Option<&[u8]>| {
        let mut w = Writer::new(Vec::new(), o);
        for (i, part) in parts.iter().enumerate() {
            if i > 0 {
                w.flush().unwrap();
            }
            w.write_all(part).unwrap();
        }
        if let Some(data) = data {
            w.add_user_data(0, data).unwrap();
        }
        w.finish().unwrap()
    };
    assert_eq!(&crate_writes(&[], &opts(true, 4096), None), empty);
    expect(empty, None, 0, Ok(&[]), "empty");

    let content = [&b"abcdefgh".repeat(32)[..], b"123"].concat();
    assert_eq!(&crate_writes(&[&content], &opts(true, 256), None), two);
    expect(two, None, 259, Ok(&content), "two blocks");
    expect(index, None, 259, Ok(&content), "an index");

    let o = opts(true, 256).user_data(200);
    assert_eq!(&crate_writes(&[b"abc", b""], &o, Some(b"hi")), own);
    expect(own, None, 3, Ok(b"abc"), "a flush and a trailer");
    let m = model::read_frame(own, 0, None, 3).unwrap();
    let (tag, opaque) = m.trailers[0].clone();
    assert_eq!(
        model::own_data(m.h, tag, &own[opaque]),
        Some(Ok(&b"hi"[..]))
    );

    let lines = [
        &b"The first message of this stream\n"[..],
        b"The second message of this stream\n",
    ];
    assert_eq!(&crate_writes(&lines, &opts(true, 256), None), joined);
    expect(joined, None, 67, Ok(&lines.concat()), "a joined record");
}

/// `compress` writes exactly the frame that §2.8 says: the content size only above one block, and
/// no empty record behind a full last block. It reads back at a limit of exactly its size.
#[test]
fn one_shot_frames_have_the_specified_bytes_and_round_trip() {
    let d = dict();
    for log2 in 8..=16 {
        let bs = 1usize << log2;
        for n in [0, 1, 2, 100, bs - 1, bs, bs + 1, 2 * bs, 3 * bs + bs / 2] {
            for kind in ["mixed", "random", "zero"] {
                let src = gen(kind, n as u64, n);
                for (checks, dict) in [
                    (false, None),
                    (true, None),
                    (false, Some(&d)),
                    (true, Some(&d)),
                ] {
                    let ctx = format!(
                        "{kind} {n} B, block size {bs}, checks {checks}, dictionary {}",
                        dict.is_some()
                    );
                    let mut h = header(bs, checks, dict);
                    if n > bs {
                        h = h.size(n as u64);
                    }
                    let want = model::write(&h, &records(&src, bs, dict, false));
                    let f = frame::compress(&src, dict.map(|d| &d.enc), &opts(checks, bs)).unwrap();
                    assert!(
                        f == want,
                        "{ctx}: {} bytes, expected {}: other bytes than specified",
                        f.len(),
                        want.len()
                    );
                    expect(&f, dict, n, Ok(&src), &ctx);
                    if n > 0 {
                        expect(&f, dict, n - 1, Err("LimitExceeded"), &ctx);
                    }
                }
            }
        }
    }
}

/// The frames that only a streaming writer writes: an unknown size above one block, a known one
/// below, a full last block or an empty record behind it.
#[test]
fn frames_of_a_streaming_writer_are_read() {
    let d = dict();
    for bs in [256usize, 4096, 65_536] {
        for n in [0, 1, bs - 1, bs, bs + 1, 3 * bs] {
            let src = gen("mixed", n as u64, n);
            for (checks, dict) in [(false, None), (true, None), (true, Some(&d))] {
                for (sized, empty_end) in
                    [(false, false), (false, true), (true, false), (true, true)]
                {
                    let mut h = header(bs, checks, dict);
                    if sized {
                        h = h.size(n as u64);
                    }
                    let f = model::write(&h, &records(&src, bs, dict, empty_end));
                    let ctx = format!("{n} B, block size {bs}, checks {checks}, dictionary {}, size known {sized}, empty end {empty_end}", dict.is_some());
                    expect(&f, dict, n, Ok(&src), &ctx);
                    if n > 0 {
                        expect(&f, dict, n - 1, Err("LimitExceeded"), &ctx);
                    }
                }
            }
        }
    }
}

/// A writer that flushes: short records of any length from 1 byte to a full block, at the start,
/// between full ones, in a row and before either end.
#[test]
fn short_records_are_read_everywhere() {
    let d = dict();
    for bs in [256usize, 65_536] {
        for (lens, last) in [
            (&[1usize][..], 0),
            (&[1, 1, 1], 1),
            (&[bs], 0),
            (&[bs - 1, bs, 5], bs),
            (&[300 % bs, 2, bs / 2 + 1], 17),
        ] {
            // Each length twice, with a full record behind each pair.
            let lens: Vec<_> = lens
                .iter()
                .flat_map(|&n| [(n, true), (n, true), (bs, false)])
                .collect();
            let n = lens.iter().map(|l| l.0).sum::<usize>() + last;
            let src = gen("text", 11, n);
            for (checks, dict) in [(false, None), (true, None), (true, Some(&d))] {
                let mut c = Compressor::new();
                let mut rest = &src[..];
                let mut block = |n: usize| {
                    let (b, behind) = rest.split_at(n);
                    rest = behind;
                    let mut v = Vec::new();
                    c.compress_block_append(b, dict.map(|d| &d.enc), &mut v)
                        .unwrap();
                    v
                };
                let mut rs: Vec<_> = lens
                    .iter()
                    .map(|&(n, short)| match short {
                        true => Record::short(block(n), n),
                        false => Record::full(block(n)),
                    })
                    .collect();
                rs.push(match last {
                    0 => Record::end(),
                    _ => Record::last(block(last), last),
                });
                let h = header(bs, checks, dict);
                let ctx = format!("{n} B, block size {bs}, checks {checks}");
                for h in [h.clone(), h.clone().size(n as u64)] {
                    let f = model::write(&h, &rs);
                    expect(&f, dict, n, Ok(&src), &ctx);
                    expect(&f, dict, n - 1, Err("LimitExceeded"), &ctx);
                }
                for wrong in [n - 1, n + 1] {
                    let f = model::write(&h.clone().size(wrong as u64), &rs);
                    expect(&f, dict, usize::MAX, Err("Corrupt"), &ctx);
                }
            }
        }
    }
}

/// A dictionary that the frame does not need is ignored.
#[test]
fn an_unneeded_dictionary_is_ignored() {
    let src = gen("text", 1, 1000);
    expect(
        &stream(&src, 256, true, None),
        Some(&dict()),
        1000,
        Ok(&src),
        "plain frame",
    );
}

/// A trailer is verified and skipped, with and without checks in the records.
#[test]
fn trailers_are_verified_and_skipped() {
    let src = gen("text", 2, 600);
    for checks in [false, true] {
        let h = Header::new(256, checks).flag(TRAILER);
        let body = model::write(&h, &records(&src, 256, None, true));
        let with = |t: &[u8]| [&body, t].concat();
        for n in [0usize, 1, 5000] {
            // Private, reserved and free tags: none is known, so all are skipped.
            for tag in [0, 1, 0xFFFF, 0x1_0000, u32::MAX >> 1] {
                let mut f = with(&model::trailer(&h, tag, &gen("random", 3, n)));
                let ctx = format!("trailer {tag:#x} of {n} bytes, checks {checks}");
                expect(&f, None, 600, Ok(&src), &ctx);
                // The next frame starts behind it.
                f.extend(stream(b"next", 256, checks, None));
                expect(&f, None, 604, Ok(&[&src[..], b"next"].concat()), &ctx);
            }
        }
        // Several: all but the last one say that another follows.
        let (one, two) = (
            model::trailer(&h, MORE, b"private"),
            model::trailer(&h, MORE | 0x1_0000, b""),
        );
        let last = model::trailer(&h, 1, b"index");
        let three = [&one[..], &two, &last].concat();
        let mut f = with(&three);
        let ctx = format!("three trailers, checks {checks}");
        expect(&f, None, 600, Ok(&src), &ctx);
        f.extend(stream(b"next", 256, checks, None));
        expect(&f, None, 604, Ok(&[&src[..], b"next"].concat()), &ctx);
        let cut = with(&three[..one.len() + two.len()]);
        expect(&cut, None, 600, Err("Truncated"), "the last one is missing");
        let f = with(&[&last[..], &one].concat());
        expect(&f, None, 600, Err("BadMagic"), "one that was not announced");
        for i in 0..12 {
            let mut t = model::trailer(&h, 7, b"opaque");
            t[i] ^= 0x10;
            expect(
                &with(&t),
                None,
                600,
                Err("ChecksumMismatch"),
                &format!("byte {i} of the trailer, checks {checks}"),
            );
        }
        // A trailer that is longer than any input, and one whose check lacks H.
        let t = model::trailer_head(&h, 0, u32::MAX);
        expect(&with(&t), None, 600, Err("Truncated"), "n = 2^32 - 1");
        let t = [&[0; 8][..], &model::low32(&[0; 8]).to_le_bytes()].concat();
        expect(
            &with(&t),
            None,
            600,
            Err("ChecksumMismatch"),
            "n_check without H",
        );
    }
}

/// Joined frames give their contents one after another, under one limit.
#[test]
fn joined_frames_are_read_as_one() {
    let d = dict();
    let c: Vec<Vec<u8>> = [700usize, 0, 256, 5000, 0]
        .iter()
        .map(|&n| gen("json", 4, n))
        .collect();
    let f = [
        frame::compress(&c[0], None, &opts(true, 256)).unwrap(),
        stream(&c[1], 4096, false, None),
        stream(&c[2], 256, true, None),
        model::write(
            &header(1024, true, Some(&d)).size(5000),
            &records(&c[3], 1024, Some(&d), false),
        ),
        stream(&c[4], 65_536, true, None),
    ]
    .concat();
    let all = c.concat();
    expect(&f, Some(&d), all.len(), Ok(&all), "five frames");
    expect(
        &f,
        Some(&d),
        all.len() - 1,
        Err("LimitExceeded"),
        "one byte over the limit in the fourth frame",
    );
    expect(
        &f,
        Some(&d),
        700 + 255,
        Err("LimitExceeded"),
        "one byte over the limit in the third frame",
    );
    expect(
        &f,
        None,
        all.len(),
        Err("DictRequired"),
        "a dictionary in the fourth frame",
    );
    for tail in [&b"\0"[..], b"SDLz", b"X"] {
        let f = [&f[..], tail].concat();
        expect(
            &f,
            Some(&d),
            all.len(),
            Err("BadMagic"),
            "other bytes behind the frames",
        );
    }
}

// ------------------------------------------------------------------ invalid frames

/// One frame for each rule of §2.6 that breaks only this rule: hashes are right unless they are
/// the subject.
#[test]
fn one_reject_per_rule() {
    let d = dict();
    let src = gen("text", 5, 600);
    let rs = records(&src, 256, None, true);
    let h = Header::new(256, true);
    let no = |f: &[u8], want: &str, ctx: &str| expect(f, None, usize::MAX, Err(want), ctx);
    let good = model::write(&h, &rs);
    expect(
        &good,
        None,
        usize::MAX,
        Ok(&src),
        "the frame that the others are made from",
    );

    // Header.
    no(b"", "Truncated", "no input");
    no(b"SDX", "BadMagic", "three bytes, the last one wrong");
    for i in 0..4 {
        let mut f = good.clone();
        f[i] ^= 0x20;
        no(&f, "BadMagic", &format!("byte {i} of the magic"));
    }
    for v in [0u8, 1, 2, 4, 255] {
        let h = Header {
            version: v,
            ..h.clone()
        };
        let want = format!("UnsupportedVersion({v})");
        no(&model::write(&h, &rs), &want, "another version");
        no(
            &h.bytes()[..5],
            &want,
            "another version, and nothing behind it",
        );
    }
    let mut f = good.clone();
    f[7] ^= 1;
    no(&f, "BadHeader", "header_check");
    for log2 in [0u8, 7, 21, 255] {
        let h = Header {
            block_log2: log2,
            ..h.clone()
        };
        no(
            &model::write(&h, &rs),
            "BadHeader",
            &format!("block_log2 {log2}"),
        );
    }
    for log2 in [17, 20] {
        let h = Header {
            block_log2: log2,
            ..h.clone().dict(&d.bytes)
        };
        let f = model::write(&h, &rs);
        let ctx = "long blocks with a dictionary";
        expect(&f, Some(&d), usize::MAX, Err("BadHeader"), ctx);
    }
    for bit in 4..8 {
        let h = h.clone().size(600).flag(1 << bit);
        no(
            &model::write(&h, &rs),
            "Unsupported",
            &format!("flags bit {bit}"),
        );
        // A later version may give block_log2 another meaning together with the flag.
        let h = Header {
            block_log2: 40,
            ..h
        };
        no(
            &model::write(&h, &rs),
            "Unsupported",
            &format!("flags bit {bit}, and block_log2 40"),
        );
    }

    // Dictionary.
    let f = stream(&src, 256, true, Some(&d));
    no(&f, "DictRequired", "no dictionary");
    let other = d.bytes[..1000].to_vec();
    let other = D {
        enc: EncoderDict::new(&other).unwrap(),
        dec: Dict::new(&other).unwrap(),
        bytes: other,
    };
    expect(
        &f,
        Some(&other),
        600,
        Err("DictMismatch"),
        "another dictionary",
    );

    // Records. `bad(i, r)` is the frame with record `i` (full, full, last with 88 bytes) replaced.
    let bad = |h: &Header, i: usize, r: Record| {
        let mut rs = rs.clone();
        rs[i] = r;
        model::write(h, &rs)
    };
    let word = |i: usize, f: &dyn Fn(u32) -> u32| Record {
        word: f(rs[i].word),
        ..rs[i].clone()
    };
    for i in 0..3 {
        for bit in 19..24 {
            let f = bad(&h, i, word(i, &|w| w | 1 << bit));
            no(
                &f,
                "Corrupt",
                &format!("bit {bit} in the word of record {i}"),
            );
        }
    }
    for checks in [false, true] {
        let h = Header::new(256, checks);
        for (i, r) in rs.iter().enumerate() {
            let both = Record {
                word: r.word | LAST | SHORT,
                raw_len: Some(88),
                ..r.clone()
            };
            no(&bad(&h, i, both), "Corrupt", "short and last");
        }
        let empty = |word| Record {
            word,
            raw_len: None,
            block: vec![],
        };
        for word in [SHORT, SHORT | LAST] {
            no(&bad(&h, 1, empty(word)), "Corrupt", "total 0 and short");
            // Nothing behind the word is needed to tell.
            let f = [&h.bytes()[..], &word.to_le_bytes()[..3]].concat();
            no(&f, "Corrupt", "total 0 and short, and nothing behind it");
        }
    }
    let f = bad(&h, 1, Record::short(vec![7; 89], 88));
    no(&f, "Corrupt", "total over raw_len in a short record");
    let f = bad(&h, 1, Record::short(vec![7; 88], 257));
    no(
        &f,
        "Corrupt",
        "raw_len over the block size in a short record",
    );
    let f = bad(&h, 1, Record::full(vec![]));
    no(&f, "Corrupt", "total 0 in a full record");
    let f = bad(&h, 1, Record::full(vec![7; 257]));
    no(&f, "Corrupt", "total over the block size");
    let f = bad(&h, 2, Record::last(vec![7; 89], 88));
    no(&f, "Corrupt", "total over raw_len");
    let f = bad(&h, 2, Record::last(rs[2].block.clone(), 257));
    no(&f, "Corrupt", "raw_len over the block size");
    let big = Header::new(65_536, true);
    let f = model::write(&big, &[Record::full(vec![7; 65_537])]);
    no(&f, "Corrupt", "total over 65,536");

    // Records that go on in a block: `raw` is one that is stored as it is.
    let raw = |n: usize| Record::short(vec![7; n], n);
    let long = Header::new(1 << 20, true);
    let part = || Record::full(vec![7; model::PART]);
    let mut whole = vec![part()];
    whole.extend((1..16).map(|_| part().joined()));
    whole.push(raw(1).joined());
    for (ctx, h, rs) in [
        ("at the start", &h, vec![raw(9).joined(), Record::end()]),
        ("behind a full block", &h, vec![raw(256), raw(1).joined()]),
        ("past the block size", &h, vec![raw(200), raw(57).joined()]),
        (
            "a full one, past the block size",
            &h,
            vec![raw(1), Record::full(vec![7; 256]).joined()],
        ),
        ("an empty end", &h, vec![raw(9), Record::end().joined()]),
        (
            "over a multiple of 64 KiB",
            &long,
            vec![raw(9), part().joined()],
        ),
        (
            "over the next multiple of 64 KiB",
            &long,
            vec![part(), raw(9).joined(), raw(65_528).joined()],
        ),
        ("behind 1 MiB", &long, whole),
    ] {
        no(&model::write(h, &rs), "Corrupt", ctx);
    }
    let with_dict = Header::new(256, true).dict(&d.bytes);
    let f = model::write(&with_dict, &[raw(9), raw(9).joined(), Record::end()]);
    expect(
        &f,
        Some(&d),
        99,
        Err("Corrupt"),
        "going on with a dictionary",
    );
    let f = model::write(&h, &[raw(100), raw(156).joined(), raw(9), Record::end()]);
    expect(&f, None, 265, Ok(&[7; 265]), "the longest that go on");

    // Content size.
    for (n, what) in [
        (599, "the last block passes it"),
        (512, "the last block starts at it"),
        (511, "a full block passes it"),
        (0, "0, and records with content"),
        (601, "the last block does not reach it"),
        (1 << 30, "far more than the records have"),
    ] {
        let f = model::write(&h.clone().size(n), &rs);
        no(&f, "Corrupt", &format!("content_size {n}: {what}"));
    }
    let f = model::write(
        &h.clone().size(600),
        &[rs[0].clone(), rs[1].clone(), Record::end()],
    );
    no(&f, "Corrupt", "an empty end before content_size");
    let f = model::write(
        &Header::new(256, false).size(600),
        &[rs[0].clone(), rs[2].clone()],
    );
    no(&f, "Corrupt", "a record is missing, without checks");

    // The caller's limit applies before the bytes that it is about are there.
    let f = h.clone().size(601).bytes();
    expect(
        &f,
        None,
        600,
        Err("LimitExceeded"),
        "a header with too large a size",
    );
    let f = &good[..model::read_frame(&good, 0, None, 600).unwrap().records[1].start + 3];
    expect(
        f,
        None,
        511,
        Err("LimitExceeded"),
        "the word of a block that passes the limit",
    );

    // Checks, and what they cover.
    let last = model::read_frame(&good, 0, None, 600).unwrap().records[2].clone();
    let mut f = good.clone();
    f[last.end - 1] ^= 0x80;
    no(&f, "ChecksumMismatch", "the last check");
    let mut f = good.clone();
    f[last.start + 3] += 1;
    no(&f, "ChecksumMismatch", "raw_len of the last record");
    // Without the check, both of these would be read as other content.
    let short = bad(&h, 1, Record::short(vec![7; 9], 200));
    let at = model::read_frame(&good, 0, None, 600).unwrap().records[1].start;
    let mut f = short.clone();
    f[at + 3] += 1;
    no(&f, "ChecksumMismatch", "raw_len of a short record");
    let mut f = short;
    f[at + 2] ^= (SHORT >> 16) as u8;
    no(&f, "ChecksumMismatch", "a short record made a full one");

    // Blocks. The check comes first.
    let reserved = [&[0, 0, 1][..], &[7; 20]].concat();
    for (block, want) in [
        (vec![7], "BadHeader"),
        (vec![7, 7], "BadHeader"),
        (reserved, "Unsupported"),
    ] {
        let f = bad(&h, 1, Record::full(block));
        no(&f, want, "an invalid block");
        let mut f = f;
        let r = model::read_frame(&good, 0, None, 600).unwrap().records[1].start;
        f[r + 3] ^= 0x40;
        no(
            &f,
            "ChecksumMismatch",
            "an invalid block with a wrong check",
        );
    }
    let (p, _) = plan(&[], &[op(b"abcde", 5, 5), lits(b"x")], &[7; 90], true);
    let f = bad(&h, 1, Record::full(p.assemble()));
    no(&f, "LengthMismatch", "a block of another length");
}

/// Frames of a few records, each of which ends at its last byte and not before.
fn samples(d: &D) -> Vec<(&'static str, Vec<u8>, Vec<u8>, bool)> {
    let src = gen("text", 6, 600);
    let h = Header::new(256, true).flag(TRAILER);
    let trailer = [
        model::write(&h, &records(&src, 256, None, true)),
        model::own_trailer(&h, MORE, b"private"),
        model::own_trailer(&h, 0x1_0000, b"opaque"),
    ]
    .concat();
    let mut rs = records(&src[..256], 256, None, true);
    rs.insert(1, Record::short(b"flush".to_vec(), 5));
    let short = model::write(&Header::new(256, true), &rs);
    let short_content = [&src[..256], b"flush"].concat();
    let one_shot =
        |dict: Option<&D>| frame::compress(&src, dict.map(|d| &d.enc), &opts(true, 256)).unwrap();
    vec![
        ("empty", stream(&[], 256, true, None), vec![], false),
        (
            "unknown size, empty end",
            stream(&src[..512], 256, true, None),
            src[..512].to_vec(),
            false,
        ),
        ("one-shot", one_shot(None), src.clone(), false),
        ("one-shot, dictionary", one_shot(Some(d)), src.clone(), true),
        ("trailer", trailer, src, false),
        ("short record", short, short_content, false),
    ]
}

#[test]
fn a_frame_cut_at_any_byte_is_truncated() {
    let d = dict();
    let mut v = samples(&d);
    let src = gen("random", 7, 300);
    v.push(("no checks", stream(&src, 256, false, None), src, false));
    for (name, f, content, needs_dict) in &v {
        let dict = needs_dict.then_some(&d);
        expect(f, dict, usize::MAX, Ok(content), name);
        for k in 0..f.len() {
            expect(
                &f[..k],
                dict,
                usize::MAX,
                Err("Truncated"),
                &format!("{name}, cut at {k} of {}", f.len()),
            );
        }
    }
    // Behind a whole frame, a cut is noticed as well.
    let f = &v[1].1;
    let two = [&f[..], &f[..]].concat();
    for k in f.len() + 1..two.len() {
        expect(
            &two[..k],
            None,
            usize::MAX,
            Err("Truncated"),
            &format!("second frame, cut at {k}"),
        );
    }
}

/// Every single bit. Damage in a block or its check is found by the check, so before the block is
/// decoded. The opaque bytes of a trailer are the one place where damage is not noticed.
#[test]
fn every_flipped_bit_is_noticed() {
    let d = dict();
    for (name, f, content, needs_dict) in samples(&d) {
        let dict = needs_dict.then_some(&d);
        let read_frame = |f: &[u8]| model::read_frame(f, 0, dict.map(|d| &d.bytes[..]), 1 << 20);
        let layout = read_frame(&f).unwrap();
        let mut m = f.clone();
        for bit in 0..f.len() * 8 {
            let i = bit / 8;
            m[i] ^= 1 << (bit % 8);
            let ctx = format!("{name}: bit {} of byte {i}", bit % 8);
            let got = read(&m, dict, 1 << 20);
            // The word of a record, and raw_len if it is stored, come before its block.
            let in_block = layout.records.iter().any(|r| {
                let word = u32::from_le_bytes([f[r.start], f[r.start + 1], f[r.start + 2], 0]);
                let stored = word & (LAST | SHORT) != 0 && word & TOTAL != 0;
                let lens = if stored { 5 } else { 3 };
                (r.start + lens..r.end).contains(&i)
            });
            if layout.trailers.iter().any(|t| t.1.contains(&i)) {
                assert!(got.as_ref() == Ok(&content), "{ctx}: {}", brief(&got));
            } else if in_block {
                assert_eq!(brief(&got), "Err(ChecksumMismatch)", "{ctx}");
            } else {
                assert!(got.is_err() && read_frame(&m).is_err(), "{ctx}: accepted");
            }
            m[i] ^= 1 << (bit % 8);
        }
    }
}

/// Whole records in the wrong place. Each has a check that is right where it came from, the
/// content size is unknown, and all blocks are valid, so only the chain of the checks shows it.
#[test]
fn moved_records_break_the_chain() {
    let (a, b) = (gen("text", 8, 5 * 256), gen("text", 9, 5 * 256));
    let h = Header::new(256, true);
    // The header, then five full records and the empty end.
    let split = |h: &Header, content: &[u8]| -> Vec<Vec<u8>> {
        let f = model::write(h, &records(content, 256, None, true));
        let r = model::read_frame(&f, 0, None, 1 << 20).unwrap().records;
        let mut v = vec![f[..r[0].start].to_vec()];
        v.extend(r.into_iter().map(|r| f[r].to_vec()));
        assert_eq!(v.len(), 7);
        v
    };
    let (a, b, c) = (
        split(&h, &a),
        split(&h, &b),
        split(&h.clone().size(5 * 256), &b),
    );
    let no = |parts: Vec<Vec<u8>>, ctx: &str| {
        let f = parts.concat();
        expect(&f, None, usize::MAX, Err("ChecksumMismatch"), ctx);
    };
    for i in 1..=5 {
        let mut p = a.clone();
        p.remove(i);
        no(p, &format!("record {i} dropped"));
        let mut p = a.clone();
        p.insert(i, a[i].clone());
        no(p, &format!("record {i} twice"));
        for j in i + 1..=5 {
            let mut p = a.clone();
            p.swap(i, j);
            no(p, &format!("records {i} and {j} swapped"));
        }
        for (other, what) in [(&b, "the same header"), (&c, "another header")] {
            let mut p = a.clone();
            p[i] = other[i].clone();
            no(p, &format!("record {i} from a frame with {what}"));
            let p = [&a[..=i], &other[i + 1..]].concat();
            no(
                p,
                &format!("all behind record {i} from a frame with {what}"),
            );
        }
    }
    no([&c[..1], &a[1..]].concat(), "the header of another frame");
}

// ------------------------------------------------------------------ random frames

/// Random frames, valid and not, against the reference reader: the same content, or the same error.
/// Never a panic, and never more than the limit.
#[test]
fn random_frames_agree_with_the_reference_reader() {
    let small = gen("text", 10, 500);
    let small = D {
        enc: EncoderDict::new(&small).unwrap(),
        dec: Dict::new(&small).unwrap(),
        bytes: small,
    };
    let mut valid = 0;
    let seeds = seeds(400);
    for &seed in &seeds {
        let mut r = Rng::new(seed ^ 0xF4A);
        let mut f = Vec::new();
        for _ in 0..r.range(1, 2) {
            f.extend(random_frame(&mut r, &small));
        }
        if r.below(3) == 0 {
            f = mutate(&mut r, &f);
        }
        let dict = (r.below(8) > 0).then_some(&small);
        let max = [usize::MAX, usize::MAX, 1 << 20, 600, 0][r.below(5) as usize];
        // The crate accepts no more than an allocation can hold.
        let most = max.min(isize::MAX as usize) as u64;
        let want = model::read(&f, dict.map(|d| &d.bytes[..]), most);
        let got = catch_unwind(AssertUnwindSafe(|| read(&f, dict, max)))
            .unwrap_or_else(|_| panic!("seed {seed}: panicked; replay with SIMDLZ_SEED={seed}"));
        let want = want.map_err(|e| e.class());
        assert!(
            got == want,
            "seed {seed}: decompress gives {}, the reference reader {}; replay with SIMDLZ_SEED={seed}",
            brief(&got),
            brief(&want)
        );
        valid += want.is_ok() as usize;
    }
    if seeds.len() >= 100 {
        let share = valid * 100 / seeds.len();
        assert!(
            (20..=80).contains(&share),
            "{share}% of the frames are valid"
        );
    }
}

/// A frame of 0 to 4 records with random valid blocks. One in three has a wrong field, with hashes
/// that fit.
fn random_frame(r: &mut Rng, d: &D) -> Vec<u8> {
    let bs = 256usize << r.below(3);
    let mut h = Header::new(bs, r.below(4) > 0);
    let with_dict = r.below(3) == 0;
    if with_dict {
        h = h.dict(&d.bytes);
    }
    let dict = if with_dict { &d.bytes[..] } else { &[] };
    let mut rs = Vec::new();
    let mut size = 0;
    for _ in 0..r.below(4) {
        if r.below(3) == 0 {
            let n = r.range(64, bs);
            rs.push(Record::short(random_block(r, dict, n, !with_dict).0, n));
            size += n;
        } else {
            rs.push(Record::full(random_block(r, dict, bs, !with_dict).0));
            size += bs;
        }
    }
    if r.below(4) == 0 {
        rs.push(Record::end());
    } else {
        let n = r.range(64, bs);
        let mut b = vec![0; n];
        r.fill(&mut b);
        if r.below(2) == 0 {
            b = random_block(r, dict, n, !with_dict).0;
        }
        rs.push(Record::last(b, n));
        size += n;
    }
    if r.below(2) == 0 {
        h = h.size(size as u64);
    }
    if r.below(5) == 0 {
        h = h.flag(TRAILER);
    }
    if r.below(3) == 0 {
        let i = r.below(rs.len() as u64) as usize;
        match r.below(6) {
            0 => h.flags ^= 1 << r.below(8),
            1 => h.block_log2 = r.below(24) as u8,
            2 => h.content_size ^= 1 << r.below(64),
            3 => rs[i].word ^= 1 << r.below(24),
            4 => rs[i].raw_len = Some(r.range(1, 65_536)),
            _ => rs[i].block = mutate(r, &rs[i].block),
        }
    }
    let mut f = model::write(&h, &rs);
    if h.flags & TRAILER != 0 {
        loop {
            let n = r.range(0, 20);
            let tag = r.below(1 << 32) as u32 >> r.below(32);
            f.extend(model::trailer(&h, tag, &gen("random", 1, n)));
            if tag & MORE == 0 {
                break;
            }
        }
    }
    f
}

// ------------------------------------------------------------------ options, golden files

#[test]
fn frame_options_validate_block_size() {
    for log2 in 8..=20 {
        assert!(
            FrameOptions::new().block_size(1 << log2).is_ok(),
            "2^{log2}"
        );
    }
    for bs in [
        0usize,
        1,
        128,
        255,
        257,
        3000,
        65_535,
        65_537,
        1 << 21,
        usize::MAX,
    ] {
        assert_eq!(
            FrameOptions::new().block_size(bs).err(),
            Some(Error::InvalidParams),
            "block size {bs}"
        );
    }
    let _ = FrameOptions::default();
}

/// The default block sizes, and the error for large blocks with a dictionary from everything that gets both.
#[test]
fn default_block_sizes_and_large_blocks_with_a_dictionary() {
    let d = dict();
    let src = gen("text", 1, 1000);
    let o = FrameOptions::new();
    let log2 = |f: &[u8]| {
        assert_eq!(frame::decompress(f, Some(&d.dec), 1000).unwrap(), src);
        f[6]
    };
    let into = |dict: Option<&EncoderDict>, o: &FrameOptions, threads| {
        let mut out = vec![0; frame::max_frame_len(src.len(), o)];
        let n = frame::compress_into(&src, dict, o, &mut out, threads)?;
        Ok::<_, Error>(out[..n].to_vec())
    };
    let finish = |mut w: Writer<Vec<u8>>| {
        w.write_all(&src).unwrap();
        w.finish().unwrap()
    };
    let finish_threads = |mut w: ThreadedWriter<Vec<u8>>| {
        w.write_all(&src).unwrap();
        w.finish().unwrap()
    };
    let e = Some(&d.enc);
    assert_eq!(log2(&frame::compress(&src, None, &o).unwrap()), 20);
    assert_eq!(log2(&frame::compress(&src, e, &o).unwrap()), 16);
    assert_eq!(log2(&into(None, &o, 2).unwrap()), 18);
    assert_eq!(log2(&into(e, &o, 2).unwrap()), 16);
    assert_eq!(log2(&finish(Writer::new(vec![], &o))), 20);
    let w = Writer::with_dict(vec![], &o, &d.enc).unwrap();
    assert_eq!(log2(&finish(w)), 16);
    let w = ThreadedWriter::new(vec![], &o, 2);
    assert_eq!(log2(&finish_threads(w)), 18);
    let w = ThreadedWriter::with_dict(vec![], &o, &d.enc, 2).unwrap();
    assert_eq!(log2(&finish_threads(w)), 16);

    let o = o.block_size(1 << 17).unwrap();
    let no = Some(Error::InvalidParams);
    assert_eq!(frame::compress(&src, e, &o).err(), no);
    assert_eq!(into(e, &o, 1).err(), no);
    assert_eq!(into(e, &o, 2).err(), no);
    assert_eq!(ParCompress::new(&src, e, &o, &mut [0; 2000], 2).err(), no);
    assert_eq!(Encoder::with_dict(&o, &d.enc).err(), no);
    assert_eq!(Writer::with_dict(vec![0; 0], &o, &d.enc).err(), no);
    let w = ThreadedWriter::with_dict(vec![0; 0], &o, &d.enc, 2);
    assert_eq!(w.err(), no);
}

/// Set F1: the crate still writes the recorded frames, and both readers read them.
#[test]
fn f1_golden_frames_encode_and_decode() {
    let bin = golden::read("frames.bin");
    let d = dict();
    let mut end = 0;
    for l in golden::set("F1") {
        let name = &l.name;
        let content = gen(
            l.kv("kind").unwrap(),
            l.kv("seed").unwrap().parse().unwrap(),
            l.raw_len,
        );
        assert_eq!(
            Some(xxh3(&content)),
            l.ok_digest(),
            "{name}: content generator drifted"
        );
        let (at, len) = l.place.expect("F1 frames are stored");
        assert_eq!(at, end, "{name}: frames.bin has no gaps");
        end = at + len;
        let stored = &bin[at..end];
        assert_eq!(xxh3(stored), l.block.1, "frames.bin damaged at {name}");
        let dict = (l.dict != "none").then_some(&d);
        expect(stored, dict, content.len(), Ok(&content), name);
        let checks = l.kv("checksum") == Some("true");
        let bs = l.kv("block_size").unwrap().parse().unwrap();
        let f = frame::compress(&content, dict.map(|d| &d.enc), &opts(checks, bs)).unwrap();
        assert!(
            f == stored,
            "{name}: frame bytes differ from the recorded ones"
        );
    }
    // The frames of F2 follow: see `frame_seek.rs`.
    assert!(end < bin.len());
}
