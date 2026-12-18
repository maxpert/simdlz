//! FORMAT.md §3 sets D1 (valid hand-built blocks) and D2 (one vector per MUST-reject rule),
//! built by [`super::format`], not by any encoder. Shared, through `#[path]`, with the golden
//! generator (which decodes D1 with the POC decoder and records the digests); **frozen once
//! the goldens exist**.

use super::format::{execute, op, plan, raw_block, reseal_len, seal, Op, Parts};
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

fn ok(
    set: &'static str,
    name: &str,
    dict: &'static str,
    block: Vec<u8>,
    expected: Vec<u8>,
) -> Vector {
    Vector {
        set,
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
fn seq(dict: &str, ops: &[Op], tail: &[u8], off8: Option<bool>, rle: bool) -> (Vec<u8>, Vec<u8>) {
    let (p, e) = plan(&dict_bytes(dict), ops, tail, off8, rle);
    (p.assemble(), e)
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
        lits.extend_from_slice(&[x; 4]);
    }
    (sec, lits)
}

/// An all-literal sequence block whose RLE section is `sec` (decoding to `lits`).
fn rle_only_parts(sec: Vec<u8>, lits: &[u8]) -> Parts {
    let (mut p, _) = plan(&[], &[], lits, Some(true), true);
    p.lit_comp = Some(sec.len() as u32);
    p.lit_sec = sec;
    p
}

/// D1: valid blocks (FORMAT.md §3).
pub fn d1() -> Vec<Vector> {
    let mut v = Vec::new();
    let mut r = Rng::new(0xD1);
    // Raw blocks; raw_len 1, 5, 20, 4,096, 65,536 (the longest block: 65,544 bytes).
    for n in [1usize, 5, 20, 4096, 65_536] {
        let data = random(n as u64, n);
        v.push(ok(
            "D1",
            &format!("raw-{n}"),
            "none",
            raw_block(&data),
            data,
        ));
    }
    v.push(ok(
        "D1",
        "raw-65536-ff",
        "none",
        raw_block(&[0xFF; 65_536]),
        vec![0xFF; 65_536],
    ));
    // All-literal sequence blocks (n_seq 0, n_lit = raw_len: the n_lit limit).
    for n in [1usize, 20] {
        let data = random(100 + n as u64, n);
        let (b, e) = seq("none", &[], &data, Some(true), false);
        v.push(ok("D1", &format!("lits-only-{n}"), "none", b, e));
    }
    let (b, e) = seq("none", &[], &[0xFF; 100], Some(true), true);
    v.push(ok("D1", "lits-only-rle-ff-100", "none", b, e));
    // The longest sequence block (65,544 bytes), RLE literals.
    let (sec, lits) = rle_exact(&mut r, 502, 60, 305);
    let p = rle_only_parts(sec, &lits);
    assert_eq!(p.assemble().len(), 65_544);
    v.push(ok("D1", "seq-65544-bytes", "none", p.assemble(), lits));
    // u8 and u16 offsets, raw and RLE literals.
    let ops = vec![
        op(b"abcdefgh", 8, 20),
        op(b"0123456789abcdefghijklmnopqrstuvwxyz", 36, 40),
        op(b"", 70, 5),
    ];
    for (off8, rle) in [(true, false), (false, false), (true, true), (false, true)] {
        let (b, e) = seq("none", &ops, b"tail", Some(off8), rle);
        v.push(ok(
            "D1",
            &format!("small-off8-{off8}-rle-{rle}"),
            "none",
            b,
            e,
        ));
    }
    // In-output offsets 1..=31 (overlapping matches), 32, 255, 256 (largest u8), 257.
    for off in (1..=31).chain([32, 255, 256, 257]) {
        let lits = random(200 + off as u64, off);
        let (b, e) = seq(
            "none",
            &[op(&lits, off, 40 + off), op(b"x", off, 5)],
            b"end",
            None,
            false,
        );
        v.push(ok("D1", &format!("off-{off}"), "none", b, e));
    }
    // Varint escapes of 1, 2 and 3 bytes on literal and match lengths.
    for extra in [0usize, 127, 128, 16_383, 16_384] {
        let lits = text(300 + extra as u64, 15 + extra);
        let (b, e) = seq("none", &[op(&lits, 7, 5)], b"", None, false);
        v.push(ok("D1", &format!("ll-escape-{extra}"), "none", b, e));
        let (b, e) = seq("none", &[op(b"abcdefg", 7, 20 + extra)], b"", None, false);
        v.push(ok("D1", &format!("ml-escape-{extra}"), "none", b, e));
    }
    // A non-shortest varint is accepted (DESIGN.md D6): ll = 15 + 5 written as [0x85, 0x00].
    let lits = random(400, 20);
    let (mut p, e) = plan(&[], &[op(&lits, 20, 5)], b"", Some(true), false);
    assert_eq!(p.ext, vec![5]);
    p.ext = vec![0x85, 0x00];
    p.pad = p.canonical_pad();
    v.push(ok("D1", "varint-non-shortest", "none", p.assemble(), e));
    // Many sequences: no pad (tokens + offsets >= 32).
    let ops: Vec<Op> = (0..40)
        .map(|i| op(&[b'a' + (i % 26) as u8], 1, 5))
        .collect();
    let (b, e) = seq("none", &ops, b"", Some(true), false);
    v.push(ok("D1", "no-pad-40-seqs", "none", b, e));
    // n_seq at its limit (raw_len / 5): 4 matches of 5 bytes, the first from a 1-byte dictionary.
    let ops: Vec<Op> = (0..4).map(|_| op(b"", 1, 5)).collect();
    let (b, e) = seq("one", &ops, b"", None, false);
    assert_eq!(e.len(), 20);
    v.push(ok("D1", "nseq-limit-dict-one", "one", b, e));
    // Matches reaching the dictionary's first byte.
    let (b, e) = seq("one", &[op(b"abc", 4, 5)], b"!", None, false);
    v.push(ok("D1", "dict-one-first-byte", "one", b, e));
    let (b, e) = seq("small", &[op(b"abc", 103, 50)], b"", None, false);
    v.push(ok("D1", "dict-small-first-byte", "small", b, e));
    let (b, e) = seq("synth64k", &[op(b"q", 65_536, 300)], b"", None, false);
    v.push(ok("D1", "dict-64k-off-65536", "synth64k", b, e));
    let (b, e) = seq("synth64k", &[op(b"", 65_535, 9)], b"", None, false);
    v.push(ok("D1", "dict-64k-first-byte-at-0", "synth64k", b, e));
    // Random valid programs: every dictionary, raw_len 5, 20, 4,096, 65,536, raw and RLE literals.
    for dict in ["none", "one", "small", "synth64k"] {
        let dl = dict_bytes(dict).len();
        for n in [5usize, 20, 4096, 65_536] {
            for rle in [false, true] {
                let mut pr =
                    Rng::new(0xD1_0000 ^ ((dl as u64) << 20) ^ ((n as u64) << 1) ^ rle as u64);
                let (ops, tail) = random_program(&mut pr, dl, n);
                let (b, e) = seq(dict, &ops, &tail, None, rle);
                assert_eq!(e.len(), n);
                v.push(ok("D1", &format!("prog-{dict}-{n}-rle-{rle}"), dict, b, e));
            }
        }
    }
    v
}

/// D2: rejects, one per MUST-reject rule of FORMAT.md §1, with the error class where
/// FORMAT/DESIGN name one.
pub fn d2() -> Vec<Vector> {
    let mut v = Vec::new();
    let mut r = Rng::new(0xD2);
    let lits20 = random(120, 20);
    let (base_p, _) = plan(&[], &[], &lits20, Some(true), false);
    let base = base_p.assemble(); // valid all-literal block, raw_len 20

    // §1.2 header.
    let mut b = base.clone();
    b[7] ^= 1;
    v.push(err("hdr-check", "none", 20, b, &["BadHeader"]));
    for (i, name) in [(1usize, "hdr-reserved-1"), (2, "hdr-reserved-2")] {
        let mut b = base.clone();
        b[i] = 1;
        seal(&mut b);
        v.push(err(name, "none", 20, b, &["BadHeader"]));
    }
    for k in 0..8 {
        v.push(err(
            &format!("hdr-short-{k}"),
            "none",
            20,
            base[..k].to_vec(),
            &["BadHeader"],
        ));
    }
    for (delta, name) in [(1i64, "comp-len-plus-1"), (-1, "comp-len-minus-1")] {
        let mut b = base.clone();
        let c = (u32::from_le_bytes([b[3], b[4], b[5], b[6]]) as i64 + delta) as u32;
        b[3..7].copy_from_slice(&c.to_le_bytes());
        seal(&mut b);
        v.push(err(name, "none", 20, b, &["BadHeader"]));
    }
    let mut b = base.clone();
    b.push(0);
    v.push(err("trailing-byte", "none", 20, b, &["BadHeader"]));
    let mut b = base.clone();
    b.pop();
    v.push(err("truncated-1", "none", 20, b, &["BadHeader"]));
    // Reserved block types.
    for t in [2u8, 3, 255] {
        let mut b = base.clone();
        b[0] = t;
        seal(&mut b);
        v.push(err(
            &format!("type-{t}"),
            "none",
            20,
            b,
            &[&format!("UnsupportedBlockType({t})")],
        ));
    }
    // §1.1 limits on raw_len and on the block length.
    let raw20 = raw_block(&lits20);
    v.push(err("raw-len-0", "none", 0, raw20.clone(), &["EmptyInput"]));
    v.push(err(
        "raw-len-65537",
        "none",
        65_537,
        raw20.clone(),
        &["InputTooLarge"],
    ));
    // §1.3: comp_len != raw_len (class not named: either reading of DESIGN §2).
    v.push(err(
        "raw-comp-ne-raw-len-minus",
        "none",
        19,
        raw20.clone(),
        &["LengthMismatch", "BadHeader"],
    ));
    v.push(err(
        "raw-comp-ne-raw-len-plus",
        "none",
        21,
        raw20.clone(),
        &["LengthMismatch", "BadHeader"],
    ));
    let (sec, lits) = rle_exact(&mut r, 501, 104, 326);
    let p = rle_only_parts(sec, &lits);
    assert_eq!(p.assemble().len(), 65_545);
    v.push(err(
        "block-65545-bytes",
        "none",
        65_536,
        p.assemble(),
        &["InputTooLarge"],
    ));
    let (p, _) = plan(&[], &[], &random(121, 65_536), Some(true), false);
    v.push(err(
        "block-65588-bytes",
        "none",
        65_536,
        p.assemble(),
        &["InputTooLarge"],
    ));

    // §1.4 fixed part.
    let mut b = raw_block(&base[8..8 + 11]);
    b[0] = 1;
    seal(&mut b);
    v.push(err("payload-11", "none", 20, b, &["Corrupt", "BadHeader"]));
    let (pr, _) = plan(&[], &[], &[7u8; 20], Some(true), true);
    let mut b = raw_block(&pr.payload()[..15]);
    b[0] = 1;
    seal(&mut b);
    v.push(err(
        "payload-15-rle",
        "none",
        20,
        b,
        &["Corrupt", "BadHeader"],
    ));
    for x in [2u8, 3, 255] {
        let mut p = base_p.clone();
        p.lit_enc = x;
        v.push(err(
            &format!("lit-enc-{x}"),
            "none",
            20,
            p.assemble(),
            &[&format!("UnsupportedBlockType({x})")],
        ));
    }
    for x in [1u8, 2] {
        let mut p = base_p.clone();
        p.b9 = x;
        v.push(err(
            &format!("byte9-{x}"),
            "none",
            20,
            p.assemble(),
            &[
                &format!("UnsupportedBlockType({x})"),
                "Corrupt",
                "BadHeader",
            ],
        ));
    }
    for x in [1u8, 255] {
        let mut p = base_p.clone();
        p.b10 = x;
        v.push(err(
            &format!("byte10-{x}"),
            "none",
            20,
            p.assemble(),
            &["Corrupt", "BadHeader"],
        ));
    }
    for x in [2u8, 255] {
        let mut p = base_p.clone();
        p.ow = x;
        v.push(err(
            &format!("off-width-{x}"),
            "none",
            20,
            p.assemble(),
            &[
                &format!("UnsupportedBlockType({x})"),
                "Corrupt",
                "BadHeader",
            ],
        ));
    }
    // §1.1 n_seq and n_lit limits, + 1 (the limits themselves are D1 vectors).
    let ops: Vec<Op> = (0..4).map(|_| op(b"", 1, 5)).collect();
    let (p, _) = plan(&dict_bytes("one"), &ops, b"", None, false);
    v.push(err("nseq-limit-plus-1", "one", 19, p.assemble(), &["*"]));
    v.push(err("nlit-limit-plus-1", "none", 19, base.clone(), &["*"]));
    // Sections that do not fit; fewer than 32 bytes after the literal section.
    let mut p = base_p.clone();
    p.pad = vec![0; 31];
    v.push(err("after-lits-31", "none", 20, p.assemble(), &["Corrupt"]));
    let mut p = base_p.clone();
    p.n_lit = 20 + 33;
    v.push(err(
        "lits-past-payload",
        "none",
        64,
        p.assemble(),
        &["Corrupt"],
    ));
    let (pr, _) = plan(&[], &[], &[7u8; 20], Some(true), true);
    let mut p = pr.clone();
    p.lit_comp = Some(p.lit_sec.len() as u32 + 40);
    v.push(err(
        "rle-lit-comp-past-payload",
        "none",
        20,
        p.assemble(),
        &["Corrupt"],
    ));
    let (pt, _) = plan(&[], &[op(b"abcdefgh", 8, 20)], b"", Some(true), false);
    let mut p = pt.clone();
    p.n_seq = 40;
    p.pad = vec![];
    v.push(err(
        "tokens-past-payload",
        "none",
        200,
        p.assemble(),
        &["Corrupt"],
    ));
    // §1.5 RLE literal section.
    let mut p = pr.clone();
    p.n_lit = 21;
    v.push(err(
        "rle-short-output",
        "none",
        21,
        p.assemble(),
        &["Corrupt"],
    ));
    let mut p = pr.clone();
    p.n_lit = 19;
    v.push(err(
        "rle-long-output",
        "none",
        20,
        p.assemble(),
        &["Corrupt"],
    ));
    let mut p = pr.clone();
    p.lit_sec.push(0);
    p.lit_comp = Some(p.lit_sec.len() as u32);
    v.push(err(
        "rle-section-not-consumed",
        "none",
        20,
        p.assemble(),
        &["Corrupt"],
    ));
    let mut p = pr.clone();
    p.lit_sec = vec![4, 1, 2, 3];
    p.lit_comp = Some(4);
    p.n_lit = 5;
    v.push(err(
        "rle-literal-run-past-section",
        "none",
        5,
        p.assemble(),
        &["Corrupt"],
    ));
    let mut p = pr.clone();
    p.lit_sec = vec![0x80];
    p.lit_comp = Some(1);
    p.n_lit = 4;
    v.push(err(
        "rle-fill-without-byte",
        "none",
        4,
        p.assemble(),
        &["Corrupt"],
    ));
    // §1.6 sequences.
    let mut p = pt.clone();
    p.n_lit = 5;
    p.lit_sec.truncate(5);
    v.push(err(
        "literal-copy-past-n_lit",
        "none",
        28,
        p.assemble(),
        &["Corrupt"],
    ));
    let (p, _) = plan(&[], &[op(b"0123456789", 10, 20)], b"", Some(true), false);
    v.push(err(
        "match-past-raw_len",
        "none",
        25,
        p.assemble(),
        &["Corrupt"],
    ));
    let mut p = pt.clone();
    p.toks[0] = 0x80; // ll 8, ml 5
    v.push(err("literal-past-raw_len", "none", 7, p.assemble(), &["*"]));
    // Offsets: reach + 1, with and without a dictionary, u8 and u16.
    for (name, dict, ops, off8) in [
        (
            "offset-reach-plus-1-nodict-off8",
            "none",
            vec![op(b"abcd", 5, 5)],
            Some(true),
        ),
        (
            "offset-reach-plus-1-nodict-off16",
            "none",
            vec![op(b"abcd", 5, 5)],
            Some(false),
        ),
        (
            "offset-reach-plus-1-dict-one-at-0",
            "one",
            vec![op(b"", 2, 5)],
            Some(true),
        ),
        (
            "offset-reach-plus-1-dict-small",
            "small",
            vec![op(b"abcd", 105, 5)],
            Some(false),
        ),
        (
            "offset-reach-plus-1-second-seq",
            "none",
            vec![op(b"abcd", 4, 5), op(b"", 10, 5)],
            Some(true),
        ),
    ] {
        // Build with a valid offset, then raise it by one (plan() checks reach).
        let mut good = ops.clone();
        let last = good.len() - 1;
        good[last].off -= 1;
        let (mut p, _) = plan(&dict_bytes(dict), &good, b"", off8, false);
        let raw = execute(&dict_bytes(dict), &good, b"").len();
        let bad = ops[last].off - 1; // stored value
        if p.ow == 1 {
            p.offs[last] = bad as u8;
        } else {
            p.offs[2 * last..2 * last + 2].copy_from_slice(&(bad as u16).to_le_bytes());
        }
        v.push(err(name, dict, raw, p.assemble(), &["BadOffset"]));
    }
    // Varints.
    let ops20: Vec<Op> = (0..19)
        .map(|_| op(b"a", 1, 5))
        .chain([op(&[b'q'; 215], 1, 5)])
        .collect();
    let (pv, _) = plan(&[], &ops20, b"", Some(true), false);
    assert_eq!(pv.ext.len(), 2);
    assert!(pv.pad.is_empty());
    let raw_v = execute(&[], &ops20, b"").len();
    let mut p = pv.clone();
    p.ext.pop();
    v.push(err(
        "varint-past-extras",
        "none",
        raw_v,
        p.assemble(),
        &["Corrupt"],
    ));
    let mut p = pv.clone();
    p.ext = vec![0xE0, 0, 0];
    v.push(err(
        "varint-first-byte-e0",
        "none",
        raw_v,
        p.assemble(),
        &["Corrupt"],
    ));
    let mut p = pv.clone();
    p.ext = vec![0xFF, 0xFF, 0xFF];
    v.push(err(
        "varint-first-byte-ff",
        "none",
        raw_v,
        p.assemble(),
        &["Corrupt"],
    ));
    // Remaining literals != remaining output.
    let (pl, el) = plan(&[], &[op(b"abcdefgh", 8, 20)], b"tail", Some(true), false);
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
    // Extras not fully consumed; non-canonical pad.
    let mut p = pv.clone();
    p.ext.push(1);
    v.push(err(
        "extras-unconsumed-nonzero",
        "none",
        raw_v,
        p.assemble(),
        &["Corrupt"],
    ));
    let mut p = pv.clone();
    p.ext.push(0);
    v.push(err(
        "extras-unconsumed-zero",
        "none",
        raw_v,
        p.assemble(),
        &["Corrupt"],
    ));
    let mut p = base_p.clone();
    p.pad[5] = 1;
    v.push(err("pad-nonzero", "none", 20, p.assemble(), &["Corrupt"]));
    let mut p = base_p.clone();
    p.pad.push(0);
    v.push(err("pad-33", "none", 20, p.assemble(), &["Corrupt"]));
    let (pe, ee) = plan(&[], &[op(&[b'k'; 20], 20, 5)], b"", Some(true), false);
    let mut p = pe.clone();
    p.pad.push(0);
    v.push(err(
        "pad-one-long-after-extras",
        "none",
        ee.len(),
        p.assemble(),
        &["Corrupt"],
    ));
    // Truncation at every section boundary: resealed (class not named) and not (BadHeader).
    let ops_t = vec![op(&[b'r'; 30], 30, 40), op(b"xy", 300, 25)];
    let mut tr = Rng::new(0x7);
    let mut lits = Vec::new();
    for _ in 0..400 {
        lits.push(b'a' + tr.below(3) as u8);
    }
    let ops_t: Vec<Op> = std::iter::once(op(&lits, 1, 5)).chain(ops_t).collect();
    let (pt2, et2) = plan(&[], &ops_t, b"", Some(false), true);
    let full = pt2.assemble();
    let mut cut = vec![8usize, 12, 16, 20, 24];
    let mut at = 24 + pt2.lit_sec.len();
    cut.push(at);
    at += pt2.toks.len();
    cut.push(at);
    at += pt2.offs.len();
    cut.push(at);
    at += pt2.ext.len();
    cut.push(at);
    cut.push(at + 1);
    cut.push(full.len() - 1);
    for c in cut {
        assert!(c < full.len());
        let mut b = full[..c].to_vec();
        v.push(err(
            &format!("truncated-at-{c}"),
            "none",
            et2.len(),
            b.clone(),
            &["BadHeader"],
        ));
        reseal_len(&mut b);
        v.push(err(
            &format!("truncated-resealed-at-{c}"),
            "none",
            et2.len(),
            b,
            &["*"],
        ));
    }
    v
}
