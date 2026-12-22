//! FORMAT.md §3 sets D1 (valid hand-built blocks) and D2 (one vector per MUST-reject rule),
//! built by [`super::format`], not by any encoder. Shared, through `#[path]`, with the golden
//! generator (which records their digests); **frozen once the goldens exist**.

use super::format::{fits, op, plan, raw_block, seal, seal_as, Op, Parts, Width, WIDTHS};
use super::inputs::{random, text, Rng};

/// Expected result of a vector: the decoded bytes, or one of the listed error classes
/// (`Error` variant names as `Debug` prints them; `"*"` = any error, class not specified).
#[derive(Clone, Debug)]
pub enum Expect {
    Ok(Vec<u8>),
    Err(Vec<String>),
}

#[derive(Clone, Debug)]
pub struct Vector {
    pub set: &'static str,
    pub name: String,
    pub dict: &'static str,
    pub raw_len: usize,
    pub block: Vec<u8>,
    pub expect: Expect,
}

/// The dictionaries of the hand-built vectors, by name.
pub fn dict_bytes(name: &str) -> Vec<u8> {
    match name {
        "none" => vec![],
        "one" => vec![0xFF],
        "small" => random(0xD1C7, 100),
        "synth64k" => text(0x64, 65_535),
        _ => panic!("unknown vector dictionary {name}"),
    }
}

/// A random valid program over `dict_len` dictionary bytes producing exactly `raw_len` bytes:
/// literal lengths 0..=40 (sometimes up to 400), match lengths 5..=60 (sometimes up to 600),
/// offsets anywhere in reach (biased to short ones). The literal bytes are drawn from a small
/// alphabet so RLE literals have runs.
pub fn random_program(r: &mut Rng, dict_len: usize, raw_len: usize) -> (Vec<Op>, Vec<u8>) {
    let mut ops = Vec::new();
    let mut d = 0usize;
    let lit_byte = |r: &mut Rng| -> u8 {
        if r.below(4) == 0 {
            b'z'
        } else {
            b'a' + r.below(6) as u8
        }
    };
    loop {
        let mut ll = if r.below(8) == 0 {
            r.range(0, 400)
        } else {
            r.range(0, 40)
        };
        if d + dict_len == 0 {
            ll = ll.max(1);
        }
        let ml = if r.below(8) == 0 {
            r.range(5, 600)
        } else {
            r.range(5, 60)
        };
        let reach = d + ll + dict_len;
        if d + ll + ml > raw_len {
            break;
        }
        let lits: Vec<u8> = (0..ll).map(|_| lit_byte(r)).collect();
        let max_off = reach.min(65_536);
        let off = match r.below(4) {
            0 => r.range(1, max_off.min(31)),
            1 => r.range(1, max_off.min(256)),
            _ => r.range(1, max_off),
        };
        ops.push(Op { lits, off, ml });
        d += ll + ml;
    }
    let tail: Vec<u8> = (0..raw_len - d).map(|_| lit_byte(r)).collect();
    (ops, tail)
}

/// [`random_program`], drawn again until its block fits the length limit for `raw_len`: very
/// short programs often save less than a header. Returns the block and its output.
pub fn random_block(
    r: &mut Rng,
    dict: &[u8],
    raw_len: usize,
    width: Option<Width>,
    rle: bool,
) -> (Vec<u8>, Vec<u8>) {
    for _ in 0..10_000 {
        let (ops, tail) = random_program(r, dict.len(), raw_len);
        let max = width.map_or(65_536, Width::max_offset);
        if ops.is_empty() || ops.iter().any(|o| o.off > max) {
            continue;
        }
        let (p, e) = plan(dict, &ops, &tail, width, rle);
        let b = p.assemble();
        if fits(&b, raw_len) {
            return (b, e);
        }
    }
    panic!("no program of {raw_len} bytes fits (width {width:?}, RLE {rle})");
}

fn ok(name: &str, dict: &'static str, block: Vec<u8>, expected: Vec<u8>) -> Vector {
    assert!(
        fits(&block, expected.len()),
        "{name}: a block of {} bytes for {}",
        block.len(),
        expected.len()
    );
    Vector {
        set: "D1",
        name: name.to_string(),
        dict,
        raw_len: expected.len(),
        block,
        expect: Expect::Ok(expected),
    }
}

fn err(name: &str, dict: &'static str, raw_len: usize, block: Vec<u8>, classes: &[&str]) -> Vector {
    Vector {
        set: "D2",
        name: name.to_string(),
        dict,
        raw_len,
        block,
        expect: Expect::Err(classes.iter().map(|s| s.to_string()).collect()),
    }
}

/// A sequence block from a plan, assembled, with its expected output.
fn seq(dict: &str, ops: &[Op], tail: &[u8], width: Option<Width>, rle: bool) -> (Vec<u8>, Vec<u8>) {
    let (p, e) = plan(&dict_bytes(dict), ops, tail, width, rle);
    (p.assemble(), e)
}

fn width_name(w: Width) -> &'static str {
    match w {
        Width::U8 => "u8",
        Width::U16 => "u16",
        Width::B12 => "12bit",
    }
}

#[allow(clippy::same_item_push)]
/// An RLE literal section of `a` 128-literal runs, `b` 1-literal runs and `c` 4-byte fills.
fn rle_exact(r: &mut Rng, a: usize, b: usize, c: usize) -> (Vec<u8>, Vec<u8>) {
    let (mut sec, mut lits) = (Vec::new(), Vec::new());
    for _ in 0..a {
        sec.push(127);
        for _ in 0..128 {
            let x = r.byte();
            sec.push(x);
            lits.push(x);
        }
    }
    for _ in 0..b {
        let x = r.byte();
        sec.extend_from_slice(&[0, x]);
        lits.push(x);
    }
    for _ in 0..c {
        let x = r.byte();
        sec.extend_from_slice(&[0x80, x]);
        lits.extend([x; 4]);
    }
    (sec, lits)
}

/// A block without sequences whose RLE section is `sec`, claiming `n_lit` literals.
fn rle_only(sec: Vec<u8>, n_lit: usize) -> Parts {
    Parts::new(Width::U8, true, n_lit, sec, vec![], vec![], vec![])
}

/// `n_seq` sequences of width `w`: literals that fill the width's reach (5,000 for u16) and a
/// match, then 6-byte matches at offsets spread over the whole reach, so that every bit of the
/// values varies.
fn spread(w: Width, n_seq: usize) -> Vec<Op> {
    let reach = w.max_offset().min(5000);
    let mut ops = vec![op(&random(reach as u64, reach), reach, 19)];
    ops.extend((1..n_seq).map(|i| op(b"", 1 + i * 0x9E5 % reach, 6)));
    ops
}

/// D1: valid blocks (FORMAT.md §3).
pub fn d1() -> Vec<Vector> {
    let mut v = Vec::new();
    let mut r = Rng::new(0xD1);
    // Raw blocks; 65,538 bytes is the longest block.
    for n in [1usize, 5, 20, 4096, 65_536] {
        let data = random(n as u64, n);
        v.push(ok(&format!("raw-{n}"), "none", raw_block(&data), data));
    }
    let ff = vec![0xFF; 65_536];
    v.push(ok("raw-65536-ff", "none", raw_block(&ff), ff));
    // No sequences: only runs make such a block short enough. n_lit = raw_len is the n_lit limit.
    for n in [10usize, 100, 65_536] {
        let (b, e) = seq("none", &[], &vec![0xFF; n], None, true);
        v.push(ok(&format!("lits-only-rle-{n}"), "none", b, e));
    }
    // The longest sequence block (65,538 bytes).
    let (sec, lits) = rle_exact(&mut r, 502, 88, 298);
    let b = rle_only(sec, lits.len()).assemble();
    assert_eq!((b.len(), lits.len()), (65_538, 65_536));
    v.push(ok("seq-65538-bytes", "none", b, lits));
    // The smallest: exactly raw_len + 2 bytes.
    let (b, e) = seq("none", &[op(b"a", 1, 6)], b"", None, false);
    assert_eq!((b.len(), e.len()), (9, 7));
    v.push(ok("seq-9-bytes", "none", b, e));
    // No literals at all, stored as an empty run section.
    let (b, e) = seq("one", &[op(b"", 1, 30)], b"", None, true);
    v.push(ok("rle-no-literals", "one", b, e));
    // Every width with raw and RLE literals; one group of 3 (spare bits in the 12-bit form).
    let ops = vec![
        op(b"abcdefgh", 8, 20),
        op(b"0123456789abcdefghijklmnopqrstuvwxyz", 36, 40),
        op(b"", 70, 5),
    ];
    for w in WIDTHS {
        for (rle, lits) in [(false, "raw"), (true, "rle")] {
            let (b, e) = seq("none", &ops, b"tail", Some(w), rle);
            v.push(ok(&format!("small-{}-{lits}", width_name(w)), "none", b, e));
        }
    }
    // Last groups of 1 to 4, alone, after one group and after two.
    for w in WIDTHS {
        for n in 1..=12 {
            let (b, e) = seq("none", &spread(w, n), b"end", Some(w), false);
            v.push(ok(&format!("groups-{}-{n}", width_name(w)), "none", b, e));
        }
    }
    // In-output offsets 1..=33 (overlapping matches) and the limits of each width.
    for off in (1..=33).chain([255, 256, 257, 4095, 4096, 4097]) {
        let lits = random(200 + off as u64, off);
        let ops = [op(&lits, off, 40 + off), op(b"x", off, 5)];
        let (p, e) = plan(&[], &ops, b"end", None, false);
        let want = match off {
            0..=256 => Width::U8,
            257..=4096 => Width::B12,
            _ => Width::U16,
        };
        assert_eq!(p.width, want);
        v.push(ok(&format!("off-{off}"), "none", p.assemble(), e));
    }
    // Varint escapes of 1, 2 and 3 bytes on literal and match lengths.
    for extra in [0usize, 127, 128, 16_383, 16_384] {
        let lits = text(300 + extra as u64, 15 + extra);
        let (b, e) = seq("none", &[op(&lits, 7, 19)], b"", None, false);
        v.push(ok(&format!("ll-escape-{extra}"), "none", b, e));
        let (b, e) = seq("none", &[op(b"abcdefg", 7, 20 + extra)], b"", None, false);
        v.push(ok(&format!("ml-escape-{extra}"), "none", b, e));
    }
    // A non-shortest varint is accepted (FORMAT.md §1.6): ll = 15 + 5 written as [0x85, 0x00].
    let (mut p, e) = plan(&[], &[op(&random(400, 20), 20, 19)], b"", None, false);
    assert_eq!(p.ext, vec![5]);
    p.ext = vec![0x85, 0x00];
    v.push(ok("varint-non-shortest", "none", p.assemble(), e));
    // n_seq at its limit (raw_len / 5): 5-byte matches, the first from a 1-byte dictionary.
    for n_seq in [4usize, 13_107] {
        let ops = vec![op(b"", 1, 5); n_seq];
        let (b, e) = seq("one", &ops, b"", None, false);
        assert_eq!(e.len() / 5, n_seq);
        v.push(ok(&format!("nseq-limit-{n_seq}"), "one", b, e));
    }
    // Matches reaching the dictionary's first byte.
    let (b, e) = seq("one", &[op(b"abc", 4, 9)], b"!", None, false);
    v.push(ok("dict-one-first-byte", "one", b, e));
    let (b, e) = seq("small", &[op(b"abc", 103, 50)], b"", None, false);
    v.push(ok("dict-small-first-byte", "small", b, e));
    let (b, e) = seq("synth64k", &[op(b"q", 65_536, 300)], b"", None, false);
    v.push(ok("dict-64k-off-65536", "synth64k", b, e));
    let (b, e) = seq("synth64k", &[op(b"", 65_535, 9)], b"", None, false);
    v.push(ok("dict-64k-first-byte-at-0", "synth64k", b, e));
    // Random valid programs: every dictionary, raw and RLE literals.
    for dict in ["none", "one", "small", "synth64k"] {
        let db = dict_bytes(dict);
        for n in [40usize, 300, 4096, 65_536] {
            for rle in [false, true] {
                let seed = ((db.len() as u64) << 20) ^ ((n as u64) << 1) ^ rle as u64;
                let mut pr = Rng::new(0xD1_0000 ^ seed);
                let (b, e) = random_block(&mut pr, &db, n, None, rle);
                v.push(ok(&format!("prog-{dict}-{n}-rle-{rle}"), dict, b, e));
            }
        }
    }
    v
}

/// A block of the format that preceded this one (never released): 8-byte header with the payload
/// length, 12-byte fixed part, literals, token, offset, extras, zero pad. It decoded to 108 bytes.
const OLD_FORMAT: [u8; 60] = {
    let mut b = [0u8; 60];
    let head = [
        0x01, 0x00, 0x00, 0x34, 0x00, 0x00, 0x00, 0x93, 0x01, 0x00, 0x00, 0x00, 0x08, 0x00, 0x00,
        0x00, 0x00, 0x00, 0x00, 0x01, 0x61, 0x62, 0x63, 0x64, 0x65, 0x66, 0x67, 0x68, 0x8F, 0x07,
        0x90, 0x01,
    ];
    let mut i = 0;
    while i < head.len() {
        b[i] = head[i];
        i += 1;
    }
    b
};

/// D2: rejects, at least one per MUST-reject rule of FORMAT.md §1, with the error class where the
/// format or the documentation of `Error` name one. Unless a vector is about the check byte, its
/// check byte is right, so that the rule in question is what rejects it.
pub fn d2() -> Vec<Vector> {
    let mut v = Vec::new();
    let mut r = Rng::new(0xD2);
    const LEN: &[&str] = &["LengthMismatch", "BadHeader", "InputTooLarge", "Corrupt"];
    const LONG: &[&str] = &["InputTooLarge", "BadHeader", "LengthMismatch"];
    const TAG: &[&str] = &["Unsupported", "BadHeader"];

    // The three header shapes: raw, sequences, sequences with RLE literals.
    let raw = raw_block(&random(120, 20));
    let (pt, et) = plan(&[], &[op(b"abcdefgh", 8, 40)], b"", None, false);
    let seqb = pt.assemble();
    let (pr, er) = plan(&[], &[op(&[7; 20], 20, 40)], b"", None, true);
    let rleb = pr.assemble();
    let shapes = [
        ("raw", &raw, 20, 2usize),
        ("seq", &seqb, et.len(), 6),
        ("rle", &rleb, er.len(), 8),
    ];

    // The check byte: itself, every other header byte, and the block length it covers.
    for (name, b, n, hl) in shapes {
        for bit in 0..8 {
            let mut m = b.clone();
            m[1] ^= 1 << bit;
            v.push(err(
                &format!("check-{name}-bit{bit}"),
                "none",
                n,
                m,
                &["BadHeader"],
            ));
        }
        for i in 2..hl {
            let mut m = b.clone();
            m[i] ^= 1;
            v.push(err(
                &format!("check-{name}-byte{i}"),
                "none",
                n,
                m,
                &["BadHeader"],
            ));
        }
        // Truncated inside the header, with the check byte of the full block and one that fits.
        for k in 0..hl {
            v.push(err(
                &format!("header-{name}-short-{k}"),
                "none",
                n,
                b[..k].to_vec(),
                &["BadHeader"],
            ));
            let mut m = b[..k].to_vec();
            seal(&mut m);
            if k >= 2 {
                v.push(err(
                    &format!("header-{name}-short-{k}-sealed"),
                    "none",
                    n,
                    m,
                    &["BadHeader", "Corrupt"],
                ));
            }
        }
    }
    for (name, b, n) in [("seq", &seqb, et.len()), ("rle", &rleb, er.len())] {
        let mut m = b.clone();
        m.push(0);
        v.push(err(
            &format!("check-{name}-longer"),
            "none",
            n,
            m,
            &["BadHeader"],
        ));
        let mut m = b.clone();
        m.pop();
        v.push(err(
            &format!("check-{name}-shorter"),
            "none",
            n,
            m,
            &["BadHeader"],
        ));
    }

    // Tags. Each is put on the block that a decoder looking only at the low bits would accept.
    for t in [0x00u8, 0x08, 0x40, 0x88, 0xC0, 0xF8] {
        let mut m = raw.clone();
        m[0] = t;
        seal(&mut m);
        v.push(err(&format!("tag-{t:02x}-raw"), "none", 20, m, TAG));
    }
    for t in [0x01u8, 0x09, 0x41, 0x89, 0xC1, 0xF9] {
        let mut m = seqb.clone();
        m[0] = t;
        seal(&mut m);
        v.push(err(&format!("tag-{t:02x}-seq"), "none", et.len(), m, TAG));
    }
    for t in [0x05u8, 0x0D, 0x8D, 0xFD] {
        let mut m = rleb.clone();
        m[0] = t;
        seal(&mut m);
        v.push(err(&format!("tag-{t:02x}-rle"), "none", er.len(), m, TAG));
    }
    // 0x84 (raw with RLE literals) on a raw block and on a block of runs.
    let mut m = raw.clone();
    m[0] = 0x84;
    seal_as(&mut m, 2);
    v.push(err("tag-84-raw", "none", 20, m, TAG));
    let mut p = rle_only(vec![0x80 | 16, 7], 20);
    p.tag = 0x84;
    v.push(err("tag-84-rle", "none", 20, p.assemble(), TAG));
    v.push(err("old-format", "none", 108, OLD_FORMAT.to_vec(), TAG));

    // Limits on raw_len and on the block length.
    v.push(err("raw-len-0", "none", 0, raw.clone(), &["EmptyInput"]));
    v.push(err(
        "raw-len-65537",
        "none",
        65_537,
        raw.clone(),
        &["InputTooLarge"],
    ));
    for n in [18usize, 19, 21, 22] {
        v.push(err(&format!("raw-20-as-{n}"), "none", n, raw.clone(), LEN));
    }
    let mut m = raw[..2].to_vec();
    seal(&mut m);
    v.push(err("raw-no-content", "none", 1, m, LEN));
    // One byte over raw_len + 2, valid otherwise.
    let (b, e) = seq("none", &[op(b"a", 1, 5)], b"", None, false);
    assert_eq!(b.len(), e.len() + 3);
    v.push(err("seq-3-over", "none", e.len(), b, LONG));
    let (b, e) = seq("none", &[], &random(121, 20), None, false);
    assert_eq!(b.len(), e.len() + 6);
    v.push(err("lits-only-raw-20", "none", e.len(), b, LONG));
    let (sec, lits) = rle_exact(&mut r, 501, 132, 319);
    let b = rle_only(sec, lits.len()).assemble();
    assert_eq!((b.len(), lits.len()), (65_539, 65_536));
    v.push(err("seq-65539-bytes", "none", 65_536, b, LONG));

    // Counts.
    for (name, p, n) in [("seq", &pt, et.len()), ("rle", &pr, er.len())] {
        let mut p = p.clone();
        p.bit31 = true;
        v.push(err(
            &format!("bit31-{name}"),
            "none",
            n,
            p.assemble(),
            &["Corrupt", "BadHeader", "Unsupported"],
        ));
    }
    let (b, _) = seq("one", &[op(b"", 1, 5), op(b"", 1, 5)], b"", None, true);
    v.push(err("nseq-limit-plus-1", "one", 9, b, &["*"]));
    let (b, _) = seq("none", &[], &[9; 21], None, true);
    v.push(err("nlit-limit-plus-1", "none", 20, b, &["*"]));
    // All 17 bits of n_lit count: 65,536 + 8 literals are not 8.
    let mut p = pt.clone();
    p.n_lit += 65_536;
    v.push(err("nlit-bit16", "none", et.len(), p.assemble(), &["*"]));

    // Sections past the end: by one byte and by many.
    let mut b = seqb.clone();
    let k = b.len() - pt.ext.len() - 1;
    b.truncate(k);
    seal(&mut b);
    v.push(err(
        "sections-1-past-end",
        "none",
        et.len(),
        b,
        &["Corrupt", "BadHeader"],
    ));
    let mut p = pt.clone();
    p.n_lit = 40;
    v.push(err("lits-past-end", "none", 80, p.assemble(), &["Corrupt"]));
    for c in [pr.lit_sec.len() as u16 + 40, u16::MAX] {
        let mut p = pr.clone();
        p.lit_comp = Some(c);
        v.push(err(
            &format!("lit-comp-{c}-past-end"),
            "none",
            er.len(),
            p.assemble(),
            &["Corrupt"],
        ));
    }
    for n_seq in [2u32, 4, 5, 40] {
        let mut p = pt.clone();
        p.n_seq = n_seq;
        p.n_lit = 0;
        p.lit_sec = vec![];
        p.ext = vec![];
        v.push(err(
            &format!("groups-{n_seq}-past-end"),
            "none",
            200,
            p.assemble(),
            &["Corrupt"],
        ));
    }

    // Spare bits after an odd number of 12-bit values.
    for n in [1usize, 3, 5, 7] {
        let (p, e) = plan(&[], &spread(Width::B12, n), b"end", None, false);
        assert_eq!(p.width, Width::B12);
        for spare in [1u8, 8] {
            let mut p = p.clone();
            p.spare = spare;
            v.push(err(
                &format!("spare-bits-{n}-{spare}"),
                "none",
                e.len(),
                p.assemble(),
                &["Corrupt"],
            ));
        }
    }

    // RLE literal section. The leading run of 31 equal bytes keeps the block short enough.
    let run = |rest: &[u8]| [&[0x80 | 27, 7][..], rest].concat();
    for (name, sec, n_lit, raw_len) in [
        ("rle-short-output", run(&[]), 32, 32),
        ("rle-long-output", run(&[]), 30, 31),
        ("rle-section-not-consumed", run(&[0]), 31, 31),
        ("rle-literal-run-past-section", run(&[4, 1, 2, 3]), 36, 36),
        ("rle-fill-without-byte", run(&[0x80]), 35, 35),
    ] {
        let b = rle_only(sec, n_lit).assemble();
        v.push(err(name, "none", raw_len, b, &["Corrupt"]));
    }

    // Sequences: literals past n_lit, output past raw_len.
    let mut p = pt.clone();
    p.n_lit = 5;
    p.lit_sec.truncate(5);
    v.push(err(
        "literal-copy-past-n_lit",
        "none",
        et.len(),
        p.assemble(),
        &["Corrupt"],
    ));
    let (b, _) = seq("none", &[op(b"0123456789", 10, 30)], b"", None, false);
    v.push(err("match-past-raw_len", "none", 39, b, &["Corrupt"]));
    let ops = [op(b"ab", 2, 30), op(b"0123456789ab", 1, 5)];
    let (b, _) = seq("none", &ops, b"", None, false);
    v.push(err("literal-past-raw_len", "none", 40, b, &["*"]));

    // Offsets: one past the reach, with and without a dictionary, in each width that holds it.
    for (name, dict, ops) in [
        ("nodict-at-0", "none", vec![op(b"", 1, 12)]),
        ("nodict", "none", vec![op(b"abcd", 5, 12)]),
        ("dict-one-at-0", "one", vec![op(b"", 2, 12)]),
        ("dict-small", "small", vec![op(b"abcd", 105, 12)]),
        (
            "second-seq",
            "none",
            vec![op(b"abcd", 4, 12), op(b"", 17, 5)],
        ),
        ("b12", "none", vec![op(&random(122, 4095), 4096, 19)]),
        ("u16", "none", vec![op(&random(123, 65_000), 65_001, 19)]),
    ] {
        for w in WIDTHS {
            let last = ops.len() - 1;
            if ops[last].off > w.max_offset() {
                continue;
            }
            // Planned at offset 1 of a stand-in dictionary (plan() checks the reach).
            let mut good = ops.clone();
            good[last].off = 1;
            let (mut p, e) = plan(&[0], &good, b"", Some(w), false);
            p.offs[last] = (ops[last].off - 1) as u16;
            v.push(err(
                &format!("offset-past-reach-{name}-{}", width_name(w)),
                dict,
                e.len(),
                p.assemble(),
                &["BadOffset"],
            ));
        }
    }

    // Varints: running past the extras (the group behind them must not be read), a first byte
    // with no meaning, and extras left over.
    for (len, extra) in [(1usize, 25), (2, 200), (3, 16_384)] {
        let (p, e) = plan(&[], &[op(&vec![b'q'; 15 + extra], 1, 19)], b"", None, false);
        assert_eq!(p.ext.len(), len);
        for keep in 0..len {
            let mut p = p.clone();
            p.ext.truncate(keep);
            v.push(err(
                &format!("varint-{keep}-of-{len}"),
                "none",
                e.len(),
                p.assemble(),
                &["Corrupt"],
            ));
        }
    }
    for b0 in [0xE0u8, 0xFF] {
        let mut p = pt.clone();
        p.ext = vec![b0, 0, 0];
        v.push(err(
            &format!("varint-first-byte-{b0:02x}"),
            "none",
            et.len(),
            p.assemble(),
            &["Corrupt"],
        ));
    }
    for (name, extra) in [
        ("nonzero", vec![1u8]),
        ("zero", vec![0]),
        ("32", vec![0; 24]),
    ] {
        let mut p = pt.clone();
        p.ext.extend(extra);
        v.push(err(
            &format!("extras-unconsumed-{name}"),
            "none",
            et.len(),
            p.assemble(),
            &["Corrupt"],
        ));
    }

    // Remaining literals != remaining output.
    let (pl, el) = plan(&[], &[op(b"abcdefgh", 8, 20)], b"tail", None, false);
    let mut p = pl.clone();
    p.n_lit += 1;
    p.lit_sec.push(b'!');
    v.push(err(
        "leftover-literal",
        "none",
        el.len(),
        p.assemble(),
        &["LengthMismatch"],
    ));
    v.push(err(
        "missing-literal",
        "none",
        el.len() + 1,
        pl.assemble(),
        &["LengthMismatch"],
    ));

    // Truncation at every section boundary and inside the groups, with the full block's check
    // byte and with one that fits.
    let mut tr = Rng::new(0x7);
    let lits: Vec<u8> = (0..400).map(|_| b'a' + tr.below(3) as u8).collect();
    let mut ops = vec![op(&lits, 1, 5), op(&[b'r'; 30], 30, 40)];
    ops.extend((0..5).map(|i| op(b"xy", 300 + i, 25)));
    let (p, e) = plan(&[], &ops, b"", None, true);
    assert_eq!((p.width, p.toks.len()), (Width::B12, 7));
    let full = p.assemble();
    let lits_end = 8 + p.lit_sec.len();
    let groups = lits_end + p.ext.len();
    for cut in [
        2,
        6,
        8,
        lits_end - 1,
        lits_end,
        groups,
        groups + 4,
        groups + 10,
        groups + 13,
        full.len() - 1,
    ] {
        let mut b = full[..cut].to_vec();
        v.push(err(
            &format!("truncated-at-{cut}"),
            "none",
            e.len(),
            b.clone(),
            &["BadHeader"],
        ));
        seal(&mut b);
        v.push(err(
            &format!("truncated-sealed-at-{cut}"),
            "none",
            e.len(),
            b,
            &["*"],
        ));
    }
    v
}
