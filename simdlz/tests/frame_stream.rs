//! Streams (FORMAT.md §2, feature `frame`): `Encoder`, `Decoder`, `Writer` and `Reader` against the
//! one-shot functions and the reference reader and writer of `common/frame.rs`. Their memory is in
//! `memory.rs`, and random damage in `no_panic.rs`.

mod common;

use std::io::{self, BufRead, ErrorKind, Read, Write};

use common::frame::{self as model, Header, Record, JOINED, LAST, MORE, SHORT, TOTAL, TRAILER};
use common::inputs::{gen, Rng};
use common::stream::{decode_in_pieces, encode_in_pieces, Cuts};
use simdlz::frame::{self, Decoder, Encoder, FrameOptions, Reader, Status, Writer};
use simdlz::{Compressor, Dict, EncoderDict, Error};

// ------------------------------------------------------------------ helpers

fn opts(checksum: bool, bs: usize) -> FrameOptions {
    FrameOptions::new()
        .checksum(checksum)
        .block_size(bs)
        .unwrap()
}

fn dicts() -> (EncoderDict, Dict) {
    let bytes = gen("text", 77, 3000);
    (
        EncoderDict::new(&bytes).unwrap(),
        Dict::new(&bytes).unwrap(),
    )
}

/// The frame that an `Encoder` must write, by the reference writer: full blocks, a cut after each
/// position in `flushes`, and at the end a last block, or an empty end if nothing waits.
fn expected(
    content: &[u8],
    bs: usize,
    checks: bool,
    dict: Option<&EncoderDict>,
    size: bool,
    flushes: &[usize],
) -> Vec<u8> {
    let mut h = Header::new(bs, checks);
    if let Some(d) = dict {
        h = h.dict(d.as_bytes());
    }
    if size {
        h = h.size(content.len() as u64);
    }
    if dict.is_none() && !flushes.is_empty() {
        return flushed(content, bs, checks, size, flushes);
    }
    let mut c = Compressor::new();
    let mut block = |b: &[u8]| {
        let mut v = Vec::new();
        c.compress_block_append(b, dict, &mut v).unwrap();
        v
    };
    let (mut rs, mut at) = (Vec::new(), 0);
    for end in flushes.iter().copied().chain([content.len()]) {
        let last = end == content.len() && !flushes.contains(&end);
        while end - at > bs || (end - at == bs && !(last && size)) {
            rs.push(Record::full(block(&content[at..at + bs])));
            at += bs;
        }
        let rest = &content[at..end];
        if !rest.is_empty() {
            let b = block(rest);
            rs.push(if last {
                Record::last(b, rest.len())
            } else {
                Record::short(b, rest.len())
            });
            at = end;
            if last {
                return model::write(&h, &rs);
            }
        }
    }
    rs.push(Record::end());
    model::write(&h, &rs)
}

/// The same with flushes and without a dictionary: then the blocks go on behind a flush, so their records
/// cannot be compressed one by one here. It is the frame that an `Encoder` writes for uncut input, once the
/// reference reader has found the content in it, and a record that ends at each flush and at each end of a
/// block, and nowhere else.
fn flushed(content: &[u8], bs: usize, checks: bool, size: bool, flushes: &[usize]) -> Vec<u8> {
    let mut e = Encoder::new(&opts(checks, bs));
    e.set_content_size(size.then_some(content.len() as u64))
        .unwrap();
    let all = || Cuts::Same((1 << 24) - 1);
    let f = encode_in_pieces(&mut e, content, flushes, &mut all(), &mut all());
    let m = model::read_frame(&f, 0, None, content.len() as u64).unwrap();
    assert!(m.content == content && m.end == f.len());
    let (mut at, mut ends) = (0, vec![]);
    for r in &m.records {
        let word = u32::from_le_bytes([f[r.start], f[r.start + 1], f[r.start + 2], 0]);
        assert_eq!(word & JOINED != 0, at % bs != 0 && word & TOTAL != 0);
        at += match (word & (SHORT | LAST), word & TOTAL) {
            (0, _) => bs,
            (_, 0) => 0,
            _ => u16::from_le_bytes([f[r.start + 3], f[r.start + 4]]) as usize + 1,
        };
        ends.push(at);
    }
    let mut want: Vec<usize> = (bs..=content.len()).step_by(bs).collect();
    want.extend(flushes);
    want.push(content.len());
    want.sort_unstable();
    want.dedup();
    ends.dedup();
    assert_eq!(ends, want);
    f
}

struct Sample {
    name: &'static str,
    frame: Vec<u8>,
    content: Vec<u8>,
    dict: bool,
    /// The opaque bytes of the trailer.
    opaque: usize,
}

/// Small frames of all shapes.
fn samples() -> Vec<Sample> {
    let (ed, _) = dicts();
    let src = gen("text", 6, 700);
    let raw = gen("random", 7, 300);
    let sample = |name, frame, content: &[u8], dict| Sample {
        name,
        frame,
        content: content.to_vec(),
        dict,
        opaque: 0,
    };
    let h = Header::new(256, true).flag(TRAILER);
    let rs = [
        Record::short(b"abc".to_vec(), 3),
        Record::full(raw[..256].to_vec()),
        Record::last(b"end".to_vec(), 3),
    ];
    let trailer = [
        model::write(&h, &rs),
        model::trailer(&h, MORE | 2, b""),
        model::own_trailer(&h, 0, b"opaque"),
    ]
    .concat();
    let mut v = vec![
        sample(
            "empty",
            expected(&[], 256, true, None, false, &[]),
            &[],
            false,
        ),
        sample(
            "one byte",
            expected(b"x", 256, true, None, false, &[]),
            b"x",
            false,
        ),
        sample(
            "unknown size, empty end",
            expected(&src[..512], 256, true, None, false, &[]),
            &src[..512],
            false,
        ),
        sample(
            "one-shot",
            frame::compress(&src, None, &opts(true, 256)).unwrap(),
            &src,
            false,
        ),
        sample(
            "one-shot, dictionary",
            frame::compress(&src, Some(&ed), &opts(true, 256)).unwrap(),
            &src,
            true,
        ),
        sample(
            "flushes",
            expected(&src, 256, true, None, true, &[10, 300]),
            &src,
            false,
        ),
        sample(
            "trailer",
            trailer,
            &[b"abc", &raw[..256], b"end"].concat(),
            false,
        ),
    ];
    v[6].opaque = 10;
    v
}

const ALL: usize = usize::MAX;

/// Ways to cut: the same size always, or random ones up to a size.
fn cuts() -> Vec<(Cuts, Cuts)> {
    let mut v = Vec::new();
    for i in [1, 2, 7, 300, ALL] {
        for o in [1, 100, 256, 256 + 191, 256 + 192, 1000] {
            v.push((Cuts::Same(i), Cuts::Same(o)));
        }
    }
    for seed in 0..20 {
        v.push((
            Cuts::Random(Rng::new(seed), 40),
            Cuts::Random(Rng::new(seed + 100), 600),
        ));
    }
    v
}

// ------------------------------------------------------------------ any cut gives the same bytes

#[test]
fn the_encoder_writes_the_same_frame_for_every_cut() {
    let (ed, dec) = dicts();
    let src = gen("text", 5, 3000);
    let bs = 256;
    for n in [0, 1, 255, 256, 257, 512, 768, 1500] {
        let content = &src[..n];
        for (i, (dict, size)) in [(None, false), (None, true), (Some(&ed), true)]
            .into_iter()
            .enumerate()
        {
            let checks = i != 1;
            let o = opts(checks, bs);
            for flushes in [&[][..], &[100, 256, 700, 1024]] {
                let flushes: Vec<usize> = flushes.iter().copied().filter(|&f| f <= n).collect();
                let want = expected(content, bs, checks, dict, size, &flushes);
                let ctx = format!("{n} B, case {i}, flushes {flushes:?}");
                let back = frame::decompress(&want, dict.map(|_| &dec), n);
                assert!(back.as_deref() == Ok(content), "{ctx}");
                if size && n > bs && flushes.is_empty() {
                    assert!(want == frame::compress(content, dict, &o).unwrap(), "{ctx}");
                }
                let mut e = match dict {
                    Some(d) => Encoder::with_dict(&o, d).unwrap(),
                    None => Encoder::new(&o),
                };
                for (mut input, mut output) in cuts() {
                    // The same encoder again: `reset` leaves nothing behind.
                    e.reset();
                    e.set_content_size(size.then_some(n as u64)).unwrap();
                    let ctx = format!("{ctx}, {input:?}, {output:?}");
                    let f = encode_in_pieces(&mut e, content, &flushes, &mut input, &mut output);
                    assert!(f == want, "{ctx}");
                }
            }
        }
    }
}

#[test]
fn the_decoder_gives_the_same_content_for_every_cut() {
    let (_, dict) = dicts();
    for s in samples() {
        let mut d = Decoder::new();
        for (mut input, mut output) in cuts() {
            d.reset();
            if s.dict {
                d.set_dict(&dict).unwrap();
            }
            let ctx = format!("{}, {input:?}, {output:?}", s.name);
            // What follows the frame is not taken.
            let f = [&s.frame[..], b"behind"].concat();
            let (content, r) = decode_in_pieces(&mut d, &f, &mut input, &mut output);
            assert_eq!(r, Ok(s.frame.len()), "{ctx}");
            assert!(content == s.content, "{ctx}");
            assert_eq!(d.finish(), Ok(()));
        }
    }
}

/// Large blocks, of all kinds of data, through all pairs of writer and reader.
#[test]
fn streams_and_one_shot_functions_read_each_other() {
    let (ed, dec) = dicts();
    let mut r = Rng::new(3);
    for (i, kind) in ["text", "random", "zero", "mixed", "json"]
        .iter()
        .enumerate()
    {
        let src = gen(kind, 8, 200_000);
        for bs in [4096, 65_536] {
            let o = opts(true, bs);
            for n in [0, 1, bs - 1, bs, bs + 1, 2 * bs, 200_000] {
                let content = &src[..n];
                let dict = (i + n) % 2 == 0;
                let ctx = format!("{kind}, {n} B, blocks of {bs}, dictionary {dict}");
                let encoder = if dict {
                    Encoder::with_dict(&o, &ed).unwrap()
                } else {
                    Encoder::new(&o)
                };
                let mut w = Writer::with_encoder(Vec::new(), encoder);
                let mut rest = content;
                while !rest.is_empty() {
                    let k = r.range(1, 100_000).min(rest.len());
                    w.write_all(&rest[..k]).unwrap();
                    rest = &rest[k..];
                }
                let streamed = w.finish().unwrap();
                let once = frame::compress(content, dict.then_some(&ed), &o).unwrap();
                for f in [&streamed, &once] {
                    let back = frame::decompress(f, dict.then_some(&dec), n).unwrap();
                    assert!(back == content, "{ctx}: decompress");
                    let mut d = Decoder::new();
                    if dict {
                        d.set_dict(&dec).unwrap();
                    }
                    let mut back = Vec::new();
                    let mut reader = Reader::with_decoder(&f[..], d);
                    reader.read_to_end(&mut back).unwrap();
                    assert!(back == content, "{ctx}: Reader");
                    let (_, mut d) = reader.into_parts();
                    for out in [bs, bs + 192, 50_000] {
                        d.reset();
                        let mut input = Cuts::Random(r.clone(), 100_000);
                        let (back, end) =
                            decode_in_pieces(&mut d, f, &mut input, &mut Cuts::Same(out));
                        assert_eq!(end, Ok(f.len()), "{ctx}: Decoder");
                        assert!(back == content, "{ctx}: Decoder");
                    }
                }
            }
        }
    }
}

// ------------------------------------------------------------------ damage

/// Content and error of a reader that is read to the end.
fn read_all(f: &[u8], dict: Option<&Dict>) -> (Vec<u8>, Result<(), Error>) {
    let mut d = Decoder::new();
    if let Some(dict) = dict {
        d.set_dict(dict).unwrap();
    }
    let mut content = Vec::new();
    let r = Reader::with_decoder(f, d).read_to_end(&mut content);
    (content, r.map(|_| ()).map_err(|e| inner(&e)))
}

/// The error of the crate inside an `io::Error`.
#[track_caller]
fn inner(e: &io::Error) -> Error {
    *e.get_ref()
        .and_then(|e| e.downcast_ref::<Error>())
        .unwrap_or_else(|| panic!("not an error of simdlz: {e:?}"))
}

#[test]
fn a_cut_frame_is_truncated_and_never_done() {
    let (_, dict) = dicts();
    for s in samples() {
        for k in 0..s.frame.len() {
            let f = &s.frame[..k];
            let ctx = format!("{}, cut at {k}", s.name);
            for (i, o) in [(1, 1), (ALL, 1000), (5, 300)] {
                let mut d = Decoder::new();
                if s.dict {
                    d.set_dict(&dict).unwrap();
                }
                let (content, r) =
                    decode_in_pieces(&mut d, f, &mut Cuts::Same(i), &mut Cuts::Same(o));
                assert_eq!(r, Err(Error::Truncated), "{ctx}");
                assert!(s.content.starts_with(&content), "{ctx}");
            }
            let (content, r) = read_all(f, s.dict.then_some(&dict));
            assert_eq!(r, Err(Error::Truncated), "{ctx}");
            assert!(s.content.starts_with(&content), "{ctx}");
        }
    }
}

/// Every byte, with four other values: the error of the one-shot function, for every cut, and before
/// it only good blocks. The opaque bytes of a trailer are not checked.
#[test]
fn a_changed_byte_is_an_error_and_no_bad_content_comes_out() {
    let (_, dict) = dicts();
    for s in samples() {
        let dict = s.dict.then_some(&dict);
        let mut f = s.frame.clone();
        for i in 0..f.len() - s.opaque {
            for change in [0x01, 0x10, 0x80, 0xFF] {
                f[i] ^= change;
                let ctx = format!("{}: byte {i} ^ {change:#x}", s.name);
                let want = frame::decompress(&f, dict, 1 << 20).unwrap_err();
                for (i, o) in [(1, 90), (ALL, 1000)] {
                    let mut d = Decoder::new();
                    if let Some(dict) = dict {
                        d.set_dict(dict).unwrap();
                    }
                    let (content, r) =
                        decode_in_pieces(&mut d, &f, &mut Cuts::Same(i), &mut Cuts::Same(o));
                    assert_eq!(r, Err(want), "{ctx}, pieces of {i}");
                    assert!(s.content.starts_with(&content), "{ctx}, pieces of {i}");
                    if want != Error::Truncated {
                        // It stays.
                        let mut out = [0; 1000];
                        assert_eq!(d.decode(&s.frame, &mut out), Err(want), "{ctx}");
                        assert_eq!(d.finish(), Err(want), "{ctx}");
                    }
                }
                let (content, r) = read_all(&f, dict);
                assert_eq!(r, Err(want), "{ctx}, Reader");
                assert!(s.content.starts_with(&content), "{ctx}, Reader");
                f[i] ^= change;
            }
        }
    }
}

/// With room for several blocks: first the good ones, with the position behind them, and then the
/// error.
#[test]
fn good_blocks_come_before_the_error() {
    let raw = gen("random", 9, 4 * 256);
    let h = Header::new(256, true);
    let rs: Vec<Record> = raw.chunks(256).map(|b| Record::full(b.to_vec())).collect();
    let mut f = model::write(&h, &rs);
    // A record has 3 + 256 + 4 bytes.
    let third = 8 + 2 * 263;
    f[third + 100] ^= 1;
    let mut out = [0; 2000];
    let mut d = Decoder::new();
    let p = d.decode(&f, &mut out).unwrap();
    let got = (p.read, p.written, p.status);
    assert_eq!(got, (third, 512, Status::NeedOutput));
    assert!(out[..512] == raw[..512]);
    for input in [&f[third..], &[]] {
        assert_eq!(d.decode(input, &mut out), Err(Error::ChecksumMismatch));
    }
    d.reset();
    assert_eq!(d.info(), None);
    let ok = frame::compress(b"next", None, &FrameOptions::new()).unwrap();
    let p = d.decode(&ok, &mut out).unwrap();
    assert_eq!((p.written, p.status), (4, Status::Done));
}

// ------------------------------------------------------------------ the state objects

#[test]
fn a_decoder_waits_for_the_right_dictionary() {
    let (ed, dict) = dicts();
    let wrong = Dict::new(b"wrong").unwrap();
    let src = gen("text", 1, 600);
    let f = frame::compress(&src, Some(&ed), &opts(true, 256)).unwrap();
    let mut out = [0; 1000];
    // A header of 8 + 8 + 4 bytes.
    let (header, rest) = f.split_at(20);
    for first in [None, Some(&wrong)] {
        let mut d = Decoder::new();
        let mut want = Error::DictRequired;
        if let Some(w) = first {
            d.set_dict(w).unwrap();
            want = Error::DictMismatch;
        }
        let p = d.decode(&f, &mut out).unwrap();
        assert_eq!((p.read, p.written, p.status), (20, 0, Status::NeedOutput));
        for _ in 0..2 {
            assert_eq!(d.decode(rest, &mut out), Err(want));
            assert_eq!(d.finish(), Err(want));
        }
        let info = d.info().unwrap();
        assert_eq!(info.dict_id, Some(model::low32(dict.as_bytes())));
        assert_eq!(info.content_size, Some(600));
        assert_eq!((info.block_size, info.checksum), (256, true));
        assert_eq!(d.set_dict(&wrong), Err(Error::DictMismatch));
        assert_eq!(d.decode(rest, &mut out), Err(want));
        d.set_dict(&dict).unwrap();
        assert_eq!(d.finish(), Err(Error::Truncated));
        let (content, r) = decode_in_pieces(&mut d, rest, &mut Cuts::Same(9), &mut Cuts::Same(100));
        assert_eq!(r, Ok(rest.len()));
        assert!(content == src);
        // Not in the middle of a frame.
        d.reset();
        d.decode(header, &mut out).unwrap();
        assert_eq!(d.set_dict(&dict), Err(Error::InvalidState));
        assert_eq!(d.decode(rest, &mut out).unwrap().status, Status::Done);
        assert!(out[..600] == src);
    }
    // A frame without one ignores it.
    let f = frame::compress(&src, None, &opts(true, 256)).unwrap();
    let mut d = Decoder::new();
    d.set_dict(&wrong).unwrap();
    assert_eq!(d.decode(&f, &mut out).unwrap().status, Status::Done);
}

#[test]
fn the_limit_holds_for_known_and_unknown_sizes() {
    let src = gen("text", 1, 600);
    let mut out = [0; 1000];
    for size in [false, true] {
        let f = expected(&src, 256, true, None, size, &[]);
        for (max, good) in [(600, 600), (599, 512), (256, 256), (255, 0), (0, 0)] {
            let mut d = Decoder::new();
            d.set_max_content(max);
            let (content, r) =
                decode_in_pieces(&mut d, &f, &mut Cuts::Same(ALL), &mut Cuts::Same(1000));
            if max == 600 {
                assert_eq!(r, Ok(f.len()));
            } else {
                assert_eq!(r, Err(Error::LimitExceeded));
            }
            // A known size fails at once.
            let good = if size && max < 600 { 0 } else { good };
            assert_eq!(content.len(), good, "limit {max}, size known: {size}");
        }
    }
    // Nothing is needed for an empty frame.
    let f = frame::compress(&[], None, &FrameOptions::new()).unwrap();
    let mut d = Decoder::new();
    d.set_max_content(0);
    assert_eq!(d.decode(&f, &mut out).unwrap().status, Status::Done);
}

#[test]
fn a_decoder_says_when_the_input_ended_too_early() {
    let f = frame::compress(&gen("text", 1, 600), None, &opts(true, 256)).unwrap();
    let mut d = Decoder::new();
    assert_eq!(d.finish(), Err(Error::Truncated));
    assert_eq!(d.info(), None);
    let mut out = [0; 256];
    let p = d.decode(&f, &mut out).unwrap();
    assert_eq!((p.written, p.status), (256, Status::NeedOutput));
    // There is more: the end of the input means nothing yet.
    assert_eq!(d.finish(), Err(Error::InvalidState));
    let q = d.decode(&f[p.read..], &mut out).unwrap();
    let r = d.decode(&f[p.read + q.read..], &mut out).unwrap();
    // An output of exactly the size of the content is enough, also for the end of the frame.
    assert_eq!((r.written, r.status), (600 - 512, Status::Done));
    assert_eq!(p.read + q.read + r.read, f.len());
    let p = d.decode(b"more", &mut out).unwrap();
    assert_eq!((p.read, p.written, p.status), (0, 0, Status::Done));
}

#[test]
fn an_encoder_holds_the_content_against_its_size() {
    let mut out = [0; 2000];
    let mut e = Encoder::new(&opts(true, 256));
    e.set_content_size(Some(300)).unwrap();
    e.encode(&[1; 200], &mut out).unwrap();
    assert_eq!(e.set_content_size(None), Err(Error::InvalidState));
    for _ in 0..2 {
        // Nothing of it is taken, and the error stays.
        let r = e.encode(&[1; 101], &mut out);
        assert_eq!(r, Err(Error::ContentSizeMismatch));
    }
    assert_eq!(e.finish(&mut out), Err(Error::ContentSizeMismatch));
    e.reset();
    e.set_content_size(Some(300)).unwrap();
    e.encode(&[1; 299], &mut out).unwrap();
    assert_eq!(e.finish(&mut out), Err(Error::ContentSizeMismatch));
    // `reset` forgets the size.
    e.reset();
    assert_eq!(e.finish(&mut out).unwrap().status, Status::Done);
    assert_eq!(e.finish(&mut out).unwrap().status, Status::Done);
    // Behind the end.
    assert_eq!(e.encode(b"x", &mut out), Err(Error::InvalidState));
    assert_eq!(e.flush(&mut out), Err(Error::InvalidState));
    assert_eq!(e.set_content_size(Some(1)), Err(Error::InvalidState));
    let p = e.finish(&mut out).unwrap();
    assert_eq!((p.written, p.status), (0, Status::Done));
}

/// From the first `finish` on, whatever the room in the output, there is no more content until
/// `reset`; and more calls of `finish` complete the frame.
#[test]
fn nothing_follows_the_first_call_of_finish() {
    let src = gen("random", 6, 300);
    for taken in [0, 100, 256, 300] {
        let src = &src[..taken];
        let want = expected(src, 256, true, None, false, &[]);
        for room in [0, 1, 100, 1000] {
            let ctx = format!("{taken} bytes, room for {room}");
            let mut e = Encoder::new(&opts(true, 256));
            // Without room, a full block waits in the encoder.
            let mut at = 0;
            let mut file: Vec<u8> = Vec::new();
            while at < taken {
                let mut out = [0; 50];
                let room = if at == 0 { 0 } else { 50 };
                let p = e.encode(&src[at..], &mut out[..room]).unwrap();
                at += p.read;
                file.extend(&out[..p.written]);
            }
            let mut out = [0; 1000];
            let mut p = e.finish(&mut out[..room]).unwrap();
            loop {
                file.extend(&out[..p.written]);
                for input in [&b"x"[..], b""] {
                    let r = e.encode(input, &mut [0; 1000]);
                    assert_eq!(r, Err(Error::InvalidState), "{ctx}");
                }
                assert_eq!(e.flush(&mut [0; 1000]), Err(Error::InvalidState), "{ctx}");
                let r = e.set_content_size(None);
                assert_eq!(r, Err(Error::InvalidState), "{ctx}");
                if p.status == Status::Done {
                    break;
                }
                p = e.finish(&mut out[..room.max(1)]).unwrap();
            }
            assert!(file == want, "{ctx}");
            e.reset();
            assert_eq!(e.encode(b"x", &mut out).unwrap().read, 1, "{ctx}");
        }
    }
}

/// Content that a flush has sent can be read before the frame goes on.
#[test]
fn flushed_content_can_be_read_at_once() {
    let mut w = Writer::new(Vec::new(), &FrameOptions::new());
    w.flush().unwrap();
    assert_eq!(w.get_ref().len(), 0, "nothing to send");
    let mut d = Decoder::new();
    let (mut at, mut out) = (0, vec![0; 70_000]);
    for message in [&b"first"[..], b"second", &gen("text", 4, 65_536)] {
        w.write_all(message).unwrap();
        w.flush().unwrap();
        let sent = w.get_ref().len();
        w.flush().unwrap();
        assert_eq!(w.get_ref().len(), sent, "nothing new");
        let p = d.decode(&w.get_ref()[at..], &mut out).unwrap();
        assert!(out[..p.written] == *message);
        assert_eq!(p.status, Status::NeedInput);
        at = sent;
    }
    let f = w.finish().unwrap();
    assert_eq!(d.decode(&f[at..], &mut out).unwrap().status, Status::Done);
}

// ------------------------------------------------------------------ Writer

/// Takes at most `most` bytes per call. Call number `fail_at` returns `error` instead, or `Ok(0)`.
struct Flaky {
    data: Vec<u8>,
    most: usize,
    calls: usize,
    fail_at: usize,
    error: Option<ErrorKind>,
    flushed: usize,
    /// How many calls of `flush` are interrupted first.
    interrupt_flush: usize,
}

impl Flaky {
    fn new(most: usize, fail_at: usize, error: Option<ErrorKind>) -> Flaky {
        Flaky {
            data: vec![],
            most,
            calls: 0,
            fail_at,
            error,
            flushed: 0,
            interrupt_flush: 0,
        }
    }
}

impl Write for Flaky {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.calls += 1;
        if self.calls == self.fail_at {
            return self.error.map_or(Ok(0), |e| Err(e.into()));
        }
        let n = buf.len().min(self.most);
        self.data.extend(&buf[..n]);
        Ok(n)
    }
    fn flush(&mut self) -> io::Result<()> {
        if self.interrupt_flush > 0 {
            self.interrupt_flush -= 1;
            return Err(ErrorKind::Interrupted.into());
        }
        self.flushed = self.data.len();
        Ok(())
    }
}

/// `inner` fails once, at every call that it gets. The caller is told exactly that, by the call in which it
/// happens or, if that has taken content, by the next one. It repeats what failed, and the frame is the same as
/// without the error.
#[test]
fn a_writer_goes_on_after_an_error_of_the_inner_writer() {
    let src = gen("random", 2, 1000);
    let want = expected(&src, 256, true, None, false, &[300]);
    let kinds = [
        Some(ErrorKind::Interrupted),
        Some(ErrorKind::WouldBlock),
        Some(ErrorKind::Other),
        None,
    ];
    let mut late_ones = 0;
    for error in kinds {
        let interrupted = error == Some(ErrorKind::Interrupted);
        for most in [100, ALL] {
            let mut fail_at = 0;
            loop {
                let ctx = format!("{error:?} at call {fail_at}, {most} bytes at most");
                let mut w = Writer::new(Flaky::new(most, fail_at, error), &opts(true, 256));
                // An error that happened in a `write` that has taken content. How many the caller got.
                let (mut late, mut failed) = (false, 0);
                // Makes a call, and compares its result with what `inner` did. `write`: the call is one.
                let mut told = |w: &mut Writer<Flaky>,
                                write: bool,
                                call: &mut dyn FnMut(&mut Writer<Flaky>) -> io::Result<usize>| {
                    let before = w.get_ref().calls;
                    let r = call(w);
                    let calls = w.get_ref().calls;
                    let now = before < fail_at && fail_at <= calls;
                    match &r {
                        Ok(n) if write => {
                            assert!(!late && (!now || *n > 0), "{ctx}: an error is lost");
                            late = now;
                            late_ones += now as usize;
                        }
                        Ok(_) => {
                            // Only what was interrupted is repeated.
                            assert!(interrupted || !late && !now, "{ctx}: an error is lost");
                            late = false;
                        }
                        Err(e) => {
                            assert!(late != now, "{ctx}: an error that did not happen");
                            assert!(!late || calls == before, "{ctx}: sent before the error");
                            assert!(write || !interrupted, "{ctx}: the call repeats it");
                            assert_eq!(e.kind(), error.unwrap_or(ErrorKind::WriteZero), "{ctx}");
                            late = false;
                            failed += 1;
                        }
                    }
                    r
                };
                for part in [&src[..300], &src[300..]] {
                    let mut rest = part;
                    while !rest.is_empty() {
                        if let Ok(n) = told(&mut w, true, &mut |w| w.write(rest)) {
                            rest = &rest[n..];
                        }
                    }
                    if part.len() == 300 {
                        while told(&mut w, false, &mut |w| w.flush().map(|_| 0)).is_err() {}
                        assert_eq!(w.get_ref().flushed, w.get_ref().data.len(), "{ctx}");
                    }
                }
                while told(&mut w, false, &mut |w| w.try_finish().map(|_| 0)).is_err() {}
                let calls = w.get_ref().calls;
                let happened = (1..=calls).contains(&fail_at);
                assert!(
                    interrupted || failed == happened as usize,
                    "{ctx}: {failed}"
                );
                // Once more does nothing, and there is no way on.
                w.try_finish().unwrap();
                w.flush().unwrap();
                assert_eq!(inner(&w.write(b"x").unwrap_err()), Error::InvalidState);
                assert!(w.get_ref().data == want, "{ctx}");
                if fail_at > calls {
                    break;
                }
                fail_at += 1;
            }
            assert!(fail_at > 5);
        }
    }
    assert!(late_ones > 5, "{late_ones}");
}

/// Like the one of `BufWriter`, `flush` is not for the caller to repeat after a signal.
#[test]
fn a_flush_repeats_what_was_interrupted() {
    let mut inner = Flaky::new(ALL, 1, Some(ErrorKind::Interrupted));
    inner.interrupt_flush = 2;
    let mut w = Writer::new(inner, &opts(true, 256));
    w.write_all(b"abc").unwrap();
    w.flush().unwrap();
    let inner = w.get_ref();
    assert_eq!((inner.calls, inner.interrupt_flush), (2, 0));
    assert!(inner.flushed > 0 && inner.flushed == inner.data.len());
    // The inner `flush` alone.
    w.get_mut().interrupt_flush = 1;
    w.flush().unwrap();
    let want = expected(b"abc", 256, true, None, false, &[3]);
    assert!(w.finish().unwrap().data == want);
}

/// `try_finish` fails at every call of the inner writer in turn. Then there is no more content, and
/// `try_finish` or `flush` completes the frame.
#[test]
fn a_writer_can_finish_after_it_failed_to() {
    let src = gen("random", 2, 256);
    let want = expected(&src, 256, true, None, false, &[]);
    for error in [Some(ErrorKind::WouldBlock), None] {
        for by_flush in [false, true] {
            let mut fail_at = 1;
            loop {
                let ctx = format!("{error:?} at call {fail_at}, by flush: {by_flush}");
                let mut w = Writer::new(Flaky::new(50, fail_at, error), &opts(true, 256));
                w.write_all(&src).unwrap();
                assert_eq!(w.get_ref().calls, 0, "the block waits");
                let Err(e) = w.try_finish() else {
                    break;
                };
                assert_eq!(e.kind(), error.unwrap_or(ErrorKind::WriteZero), "{ctx}");
                let e = w.write(b"x").expect_err(&ctx);
                assert_eq!(inner(&e), Error::InvalidState, "{ctx}");
                if by_flush {
                    w.flush().unwrap();
                    assert_eq!(w.get_ref().flushed, want.len(), "{ctx}");
                } else {
                    w.try_finish().unwrap();
                }
                assert!(w.get_ref().data == want, "{ctx}");
                assert!(w.finish().unwrap().data == want, "{ctx}");
                fail_at += 1;
            }
            assert!(fail_at > 5);
        }
    }
}

/// Reads or writes everything, and claims `more` bytes on top.
struct Boaster<T> {
    inner: T,
    more: usize,
}

impl Write for Boaster<Vec<u8>> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.inner.extend(buf);
        Ok(buf.len().saturating_add(self.more))
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Read for Boaster<&[u8]> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        Ok(self.inner.read(buf)?.saturating_add(self.more))
    }
}

/// An inner reader or writer that is broken is no reason to panic.
#[test]
fn claims_of_more_bytes_than_were_asked_for_are_cut() {
    let src = gen("random", 2, 1000);
    let want = expected(&src, 256, true, None, false, &[300]);
    for more in [1, 1000, ALL] {
        let to = Boaster {
            inner: Vec::new(),
            more,
        };
        let mut w = Writer::new(to, &opts(true, 256));
        w.write_all(&src[..300]).unwrap();
        w.flush().unwrap();
        w.write_all(&src[300..]).unwrap();
        assert!(w.finish().unwrap().inner == want, "{more}");

        // A whole frame fills every read, so only the claims are wrong.
        let from = Boaster {
            inner: &want[..],
            more,
        };
        let mut content = Vec::new();
        let mut r = Reader::new(from).single_frame();
        r.read_to_end(&mut content).unwrap();
        assert!(content == src, "{more}");
        // Behind the end, bytes are claimed that never came.
        let from = Boaster {
            inner: &want[..want.len() - 1],
            more,
        };
        assert!(Reader::new(from).read_to_end(&mut vec![]).is_err());
    }
}

#[test]
fn a_writer_that_is_dropped_leaves_a_cut_frame() {
    let src = gen("text", 2, 600);
    let mut file = Vec::new();
    let mut w = Writer::new(&mut file, &opts(true, 256));
    w.write_all(&src).unwrap();
    drop(w);
    assert_eq!(frame::decompress(&file, None, 1000), Err(Error::Truncated));
    let (content, r) = read_all(&file, None);
    assert_eq!(r, Err(Error::Truncated));
    assert!(src.starts_with(&content) && !content.is_empty());
}

#[test]
fn a_writer_holds_the_content_against_its_size() {
    let mut e = Encoder::new(&opts(true, 256));
    e.set_content_size(Some(512)).unwrap();
    let mut w = Writer::with_encoder(Vec::new(), e);
    w.write_all(&[1; 512]).unwrap();
    // The last block waits for `finish`.
    assert!(frame::decompress(w.get_ref(), None, 512) == Err(Error::Truncated));
    let e = w.write_all(b"x").unwrap_err();
    assert_eq!(e.kind(), ErrorKind::InvalidInput);
    assert_eq!(inner(&e), Error::ContentSizeMismatch);
    assert!(w.finish().is_err());
    // Too short. The error stays.
    let mut e = Encoder::new(&opts(true, 256));
    e.set_content_size(Some(512)).unwrap();
    let mut w = Writer::with_encoder(Vec::new(), e);
    w.write_all(&[1; 300]).unwrap();
    let errors = [
        w.try_finish().unwrap_err(),
        w.write(b"x").unwrap_err(),
        w.flush().unwrap_err(),
        w.try_finish().unwrap_err(),
    ];
    for e in errors {
        assert_eq!(inner(&e), Error::ContentSizeMismatch);
    }
}

// ------------------------------------------------------------------ Reader

/// Gives at most `most` bytes per call, and before each of them an error of `errors`, in turn.
/// Panics if it is asked for more than `data` has, unless `end` is set.
struct Source<'a> {
    data: &'a [u8],
    most: usize,
    errors: &'a [ErrorKind],
    calls: usize,
    end: bool,
}

impl Read for Source<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.calls += 1;
        let turn = self.calls % (self.errors.len() + 1);
        if turn > 0 {
            return Err(self.errors[turn - 1].into());
        }
        assert!(!buf.is_empty());
        assert!(
            self.end || buf.len() <= self.data.len(),
            "asked for {} bytes with {} left",
            buf.len(),
            self.data.len()
        );
        let n = buf.len().min(self.most);
        self.data.read(&mut buf[..n])
    }
}

/// Reads to the end in pieces of `n` bytes, and repeats what the source interrupted.
fn read_in_pieces(r: &mut impl Read, n: usize) -> io::Result<Vec<u8>> {
    let mut out = Vec::new();
    let mut buf = vec![0; n];
    loop {
        match r.read(&mut buf) {
            Ok(0) => return Ok(out),
            Ok(n) => out.extend(&buf[..n]),
            Err(e) if matches!(e.kind(), ErrorKind::Interrupted | ErrorKind::WouldBlock) => {}
            Err(e) => return Err(e),
        }
    }
}

/// Short reads and errors at every call. A single frame is read to its end, and no byte further is
/// ever asked for.
#[test]
fn a_reader_takes_exactly_its_frame() {
    let (_, dict) = dicts();
    let errors = [ErrorKind::Interrupted, ErrorKind::WouldBlock];
    for s in samples() {
        for most in [1, 3, 100, ALL] {
            for errors in [&[][..], &errors] {
                for n in [1, 200, 1000] {
                    let ctx = format!("{}, {most} at most, reads of {n}", s.name);
                    let source = Source {
                        data: &s.frame,
                        most,
                        errors,
                        calls: 0,
                        end: false,
                    };
                    let mut d = Decoder::new();
                    d.set_dict(&dict).unwrap();
                    let mut r = Reader::with_decoder(source, d).single_frame();
                    let content = read_in_pieces(&mut r, n).unwrap();
                    assert!(content == s.content, "{ctx}");
                    assert_eq!(r.read(&mut [0; 9]).unwrap(), 0, "{ctx}");
                    assert!(r.info().is_ok(), "{ctx}");
                    let (source, _) = r.into_parts();
                    assert_eq!(source.data.len(), 0, "{ctx}");
                    if most == ALL && errors.is_empty() {
                        // One read per block, a few for the header, and the trailers.
                        assert!(source.calls <= s.content.len().div_ceil(256) + 7, "{ctx}");
                    }
                }
            }
        }
    }
}

/// `get_mut` and `into_inner` give back the source, exactly behind a single frame.
#[test]
fn a_reader_gives_back_its_inner_reader() {
    let mut data = frame::compress(b"content", None, &FrameOptions::new()).unwrap();
    data.extend(b"what follows");
    let mut r = Reader::new(&data[..]).single_frame();
    let mut content = Vec::new();
    r.read_to_end(&mut content).unwrap();
    assert_eq!(content, b"content");
    let mut next = [0; 5];
    r.get_mut().read_exact(&mut next).unwrap();
    assert_eq!(&next, b"what ");
    assert_eq!(r.into_inner(), b"follows");
}

/// The number of reads that the documentation of `Reader` gives, for frames of one block.
#[test]
fn a_small_frame_takes_at_most_four_reads() {
    let (ed, dict) = dicts();
    let mut most = 0;
    for with_dict in [false, true] {
        for size in [None, Some(100)] {
            let mut e = if with_dict {
                Encoder::with_dict(&opts(true, 256), &ed).unwrap()
            } else {
                Encoder::new(&opts(true, 256))
            };
            e.set_content_size(size).unwrap();
            let mut w = Writer::with_encoder(Vec::new(), e);
            w.write_all(&[1; 100]).unwrap();
            let file = w.finish().unwrap();
            let source = Source {
                data: &file,
                most: ALL,
                errors: &[],
                calls: 0,
                end: true,
            };
            let mut r = Reader::new(source);
            r.decoder_mut().set_dict(&dict).unwrap();
            assert_eq!(r.read_to_end(&mut Vec::new()).unwrap(), 100);
            most = most.max(r.get_ref().calls);
        }
    }
    assert_eq!(most, 4);
}

#[test]
fn joined_frames_are_read_like_the_one_shot_function_does() {
    let (ed, dict) = dicts();
    let src = gen("text", 3, 2000);
    let empty = frame::compress(&[], None, &FrameOptions::new()).unwrap();
    let small = frame::compress(&src[..900], Some(&ed), &opts(true, 256)).unwrap();
    let large = frame::compress(&src[900..], None, &opts(false, 4096)).unwrap();
    let file = [&empty[..], &small, &empty, &large, &empty].concat();
    let zeros = [&file[..], &[0; 4]].concat();
    let start = [&file[..], b"SDL"].concat();
    let cases = [
        (&file, ALL, Ok(2000)),
        (&file, 2000, Ok(2000)),
        (&file, 1999, Err(Error::LimitExceeded)),
        (&file, 899, Err(Error::LimitExceeded)),
        (&zeros, ALL, Err(Error::BadMagic)),
        (&start, ALL, Err(Error::Truncated)),
        (&vec![], ALL, Err(Error::Truncated)),
    ];
    for (i, (f, max, want)) in cases.into_iter().enumerate() {
        let once = frame::decompress(f, Some(&dict), max).map(|c| c.len());
        assert_eq!(once, want, "case {i}");
        for most in [1, 10, ALL] {
            let mut d = Decoder::new();
            d.set_dict(&dict).unwrap();
            d.set_max_content(max as u64);
            let source = Source {
                data: f,
                most,
                errors: &[],
                calls: 0,
                end: true,
            };
            let mut r = Reader::with_decoder(source, d);
            let mut content = Vec::new();
            let got = r.read_to_end(&mut content).map_err(|e| inner(&e));
            assert_eq!(got, want, "case {i}, {most} at most");
            assert!(src.starts_with(&content), "case {i}, {most} at most");
            // The end stays the end, and an error an error.
            assert_eq!(r.read(&mut [0; 9]).is_ok(), want.is_ok());
        }
    }
}

#[test]
fn a_reader_goes_on_with_the_dictionary_it_asked_for() {
    let (ed, dict) = dicts();
    let src = gen("text", 3, 600);
    let one = frame::compress(&src, None, &opts(true, 256)).unwrap();
    let two = frame::compress(&src, Some(&ed), &opts(true, 256)).unwrap();
    let file = [one, two].concat();
    let mut r = Reader::new(&file[..]);
    assert_eq!(r.info().unwrap().dict_id, None);
    let mut content = Vec::new();
    for _ in 0..2 {
        let e = r.read_to_end(&mut content).unwrap_err();
        assert_eq!(e.kind(), ErrorKind::InvalidInput);
        assert_eq!(inner(&e), Error::DictRequired);
    }
    assert!(content == src);
    assert!(r.info().unwrap().dict_id.is_some());
    r.decoder_mut().set_dict(&dict).unwrap();
    r.read_to_end(&mut content).unwrap();
    assert!(content == src.repeat(2));
    // There is no frame any more.
    assert_eq!(r.info().unwrap_err().kind(), ErrorKind::UnexpectedEof);
}

#[test]
fn a_reader_lends_its_blocks() {
    let src = gen("text", 3, 600);
    let f = frame::compress(&src, None, &opts(true, 256)).unwrap();
    let mut r = Reader::new(&f[..]);
    let mut content: Vec<u8> = Vec::new();
    for want in [256, 256, 88, 0, 0] {
        assert_eq!(r.fill_buf().unwrap().len(), want);
        // `read` and `fill_buf` can be mixed.
        let mut first = [0; 10];
        let n = r.read(&mut first).unwrap();
        content.extend(&first[..n]);
        let rest = r.fill_buf().unwrap();
        let k = if want == 0 { 0 } else { rest.len() };
        content.extend(&rest[..k]);
        r.consume(k);
    }
    assert!(content == src);
}

#[test]
fn more_than_a_block_cannot_be_consumed() {
    let src = gen("random", 3, 600);
    let f = frame::compress(&src, None, &opts(true, 256)).unwrap();
    for n in [257, 1000, ALL] {
        let mut r = Reader::new(&f[..]);
        // Nothing is there yet.
        r.consume(n);
        for want in [&src[..256], &src[256..512], &src[512..], &[], &[]] {
            assert!(r.fill_buf().unwrap() == want, "{n}");
            r.consume(n);
        }
    }
}

// ------------------------------------------------------------------ without std::io

/// The read trait of an asynchronous runtime, and a source that is ready every other time.
mod poll {
    use super::*;
    use std::pin::Pin;
    use std::task::{ready, Context, Poll};

    pub trait AsyncBufRead {
        fn poll_fill_buf(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<&[u8]>>;
        fn consume(self: Pin<&mut Self>, n: usize);
    }

    pub struct Slow {
        pub data: Vec<u8>,
        pub at: usize,
        pub ready: bool,
    }
    impl AsyncBufRead for Slow {
        fn poll_fill_buf(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<&[u8]>> {
            let this = self.get_mut();
            this.ready = !this.ready;
            if this.ready {
                cx.waker().wake_by_ref();
                return Poll::Pending;
            }
            let end = this.data.len().min(this.at + 50);
            Poll::Ready(Ok(&this.data[this.at..end]))
        }
        fn consume(self: Pin<&mut Self>, n: usize) {
            self.get_mut().at += n;
        }
    }

    /// An asynchronous reader of one frame.
    pub struct AsyncReader<R> {
        pub inner: R,
        pub decoder: Decoder,
    }
    impl<R: AsyncBufRead + Unpin> AsyncReader<R> {
        pub fn poll_read(
            &mut self,
            cx: &mut Context<'_>,
            buf: &mut [u8],
        ) -> Poll<io::Result<usize>> {
            loop {
                // First what is inside already: it must not wait for input.
                let p = self.decoder.decode(&[], buf)?;
                if p.written > 0 || p.status == Status::Done {
                    return Poll::Ready(Ok(p.written));
                }
                let input = ready!(Pin::new(&mut self.inner).poll_fill_buf(cx))?;
                if input.is_empty() {
                    return Poll::Ready(self.decoder.finish().map(|()| 0).map_err(Into::into));
                }
                let p = self.decoder.decode(input, buf)?;
                Pin::new(&mut self.inner).consume(p.read);
                if p.written > 0 {
                    return Poll::Ready(Ok(p.written));
                }
            }
        }
    }
}

#[test]
fn an_asynchronous_reader_can_be_built_on_the_decoder() {
    use std::task::{Context, Poll, Waker};
    let mut cx = Context::from_waker(Waker::noop());
    let s = &samples()[3];
    for cut in [0, 1] {
        let mut r = poll::AsyncReader {
            inner: poll::Slow {
                data: s.frame[..s.frame.len() - cut].to_vec(),
                at: 0,
                ready: false,
            },
            decoder: Decoder::new(),
        };
        let (mut content, mut waits, mut buf) = (Vec::<u8>::new(), 0, [0; 300]);
        let end = loop {
            match r.poll_read(&mut cx, &mut buf) {
                Poll::Pending => waits += 1,
                Poll::Ready(Ok(0)) => break Ok(()),
                Poll::Ready(Ok(n)) => content.extend(&buf[..n]),
                Poll::Ready(Err(e)) => break Err(inner(&e)),
            }
        };
        assert!(waits > 3);
        if cut == 0 {
            assert_eq!(end, Ok(()));
            assert!(content == s.content);
        } else {
            assert_eq!(end, Err(Error::Truncated));
        }
    }
}

/// The content of one part, decoded to where the caller wants it, is copied only if a record that goes on in
/// its block can still come.
#[test]
fn content_of_one_part_is_not_kept() {
    let content = gen("text", 5, 2 * 65_536);
    for checks in [true, false] {
        let options = FrameOptions::new().checksum(checks);
        let whole = |n: usize| {
            let mut w = Writer::new(Vec::new(), &options);
            w.write_all(&content[..n]).unwrap();
            w.finish().unwrap()
        };
        let (one, two) = (whole(65_536), whole(2 * 65_536));
        let mut out = vec![0; 65_536];

        let mut d = Decoder::new();
        let p = d.decode(&one, &mut out).unwrap();
        assert_eq!((p.read, p.written), (one.len(), out.len()));
        assert!(out == content[..65_536]);
        assert_eq!(d.memory_bytes(), 0);

        // Only the word of the end is there.
        let end = one.len() - 3 - if checks { 4 } else { 0 };
        d.reset();
        assert_eq!(d.decode(&one[..end + 3], &mut out).unwrap().written, 65_536);
        assert!(d.memory_bytes() < 65_536);
        assert_eq!(d.decode(&one[end + 3..], &mut out).unwrap().written, 0);
        assert_eq!(d.finish(), Ok(()));
        let mut r = Reader::new(&one[..]);
        r.read_exact(&mut out).unwrap();
        assert_eq!(r.read(&mut [0]).unwrap(), 0);
        assert!(r.into_parts().1.memory_bytes() < 65_536);

        // Not even that: what comes may go on in the block, and then it needs the content before it.
        for there in 0..3 {
            d.reset();
            assert_eq!(
                d.decode(&two[..end + there], &mut out).unwrap().written,
                65_536
            );
            assert!(d.memory_bytes() > 2 * 65_536);
            assert_eq!(
                d.decode(&two[end + there..], &mut out).unwrap().written,
                65_536
            );
            assert!(out == content[65_536..]);
        }

        // The caller breaks the contract: a block begins in the input that is left, but the next call gets
        // a record that goes on in the last one. Its content is gone, so that is an error.
        let mut d = Decoder::new();
        let mut packed = two[..end].to_vec();
        packed.extend_from_slice(&one[8..end]); // Behind the header.
        let p = d.decode(&packed, &mut out).unwrap();
        assert_eq!(
            (p.read, p.written, p.status),
            (end, 65_536, Status::NeedOutput)
        );
        assert_eq!(d.decode(&two[end..], &mut out), Err(Error::Corrupt));
    }
}

/// Notes the length of each read that it is asked for, and gives at most `most` bytes.
struct Asked<'a> {
    rest: &'a [u8],
    most: usize,
    lengths: Vec<usize>,
}

impl Read for Asked<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.lengths.push(buf.len());
        let n = buf.len().min(self.most);
        self.rest.read(&mut buf[..n])
    }
}

/// A reader asks for the shortest header with the word of a record, then for exactly the rest, and then
/// for another frame. If the word is wrong, it does not ask for more.
#[test]
fn a_reader_asks_for_exact_lengths() {
    let content = b"some content, some content, some content";
    let f = frame::compress(content, None, &FrameOptions::new()).unwrap();
    let ask = |f: &[u8], most: usize| {
        let mut r = Reader::new(Asked {
            rest: f,
            most,
            lengths: vec![],
        });
        let mut out = vec![];
        let end = r.read_to_end(&mut out).map(|_| out);
        (end.map_err(|e| inner(&e)), r.into_inner().lengths)
    };
    let (out, lengths) = ask(&f, usize::MAX);
    assert_eq!(out.unwrap(), content);
    assert_eq!(lengths, [11, f.len() - 11, 11]);
    // The source gives the header without all of the word: the reader asks for that and a check.
    let (out, lengths) = ask(&f, 8);
    assert_eq!(out.unwrap(), content);
    assert_eq!(lengths[..2], [11, 7]);
    for (at, want) in [
        (0, Error::BadMagic),
        (7, Error::BadHeader),
        (10, Error::Corrupt),
    ] {
        let mut bad = f.clone();
        bad[at] ^= 0x20;
        assert_eq!(ask(&bad, usize::MAX), (Err(want), vec![11]), "byte {at}");
    }
}

/// After each way in which an input can end, the next one is read as by a new reader.
#[test]
fn a_reader_can_be_given_another_input() {
    let packed = |b: &[u8]| frame::compress(b, None, &FrameOptions::new()).unwrap();
    let (one, two) = (packed(&[1; 5000]), packed(&[2; 700]));
    let joined = [&one[..], &two].concat();
    let mut damaged = one.clone();
    *damaged.last_mut().unwrap() ^= 1;

    let mut r = Reader::new(&one[..]);
    let mut out = vec![];
    // In the middle of the content, then at its end.
    r.read_exact(&mut [0; 100]).unwrap();
    assert!(r.restart(&two[..]).is_empty());
    r.read_to_end(&mut out).unwrap();
    assert_eq!(out, [2; 700]);
    // Behind an error, and behind an input that ended too early. An empty input is an error again.
    for (bad, want) in [
        (&damaged[..], Error::ChecksumMismatch),
        (&one[..20], Error::Truncated),
        (&[][..], Error::Truncated),
    ] {
        r.restart(bad);
        assert_eq!(inner(&r.read_to_end(&mut out).unwrap_err()), want);
        out.clear();
        r.restart(&joined);
        r.read_to_end(&mut out).unwrap();
        assert_eq!(out, [&[1; 5000][..], &[2; 700]].concat());
    }
    // `single_frame` and the limits stay, and the content before does not count for them.
    let mut decoder = Decoder::new();
    decoder.set_max_content(5000);
    let mut r = Reader::with_decoder(&joined[..], decoder).single_frame();
    for _ in 0..3 {
        out.clear();
        r.read_to_end(&mut out).unwrap();
        assert_eq!(out, [1; 5000]);
        assert_eq!(r.restart(&joined), two);
    }
}
