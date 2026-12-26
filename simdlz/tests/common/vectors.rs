//! FORMAT.md §3 sets D1 (valid hand-built blocks) and D2 (invalid blocks, at least one for each
//! rule), built by [`super::format`], not by any encoder. Shared, through `#[path]`, with the
//! golden generator, which records their digests: **frozen once the golden files exist**.

use super::format::{
    execute, fits, join_parts, literal_ops, lits, op, plan, rep, seq, shapes, Op, Parts,
    FIRST_LITERAL_TOKEN, LONG_TOKEN, MAX_BLOCK, MAX_DICT, NARROW_MAX, PART,
};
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

/// Random valid ops over `dict_len` dictionary bytes, and the literals that bring the output to
/// `raw_len` bytes: every token, offsets anywhere in reach (biased to short ones), random
/// literals.
pub fn random_program(r: &mut Rng, dict_len: usize, raw_len: usize) -> (Vec<Op>, Vec<u8>) {
    let shapes = shapes();
    let mut ops: Vec<Op> = Vec::new();
    let (mut d, mut last) = (0usize, 0usize);
    let keep = r.range(0, 40);
    // Tokens that do not fit here are drawn again; a run of them ends the program.
    let mut misses = 0;
    while misses < 20 {
        let t = match r.below(16) {
            0 => LONG_TOKEN + r.below(3) as u8,
            1 | 2 => r.byte(),
            _ => r.below(FIRST_LITERAL_TOKEN as u64) as u8,
        };
        let mut s = shapes[t as usize];
        if s.step > 0 {
            // Often a short one, so that it fits.
            let most = [3, 255][r.below(2) as usize];
            s.ml += s.step * r.range(0, most);
        }
        // What the offset has to be at least.
        let least = s.ml.min(32);
        let reach = (d + s.ll + dict_len).min(65_535);
        let bad = if s.takes_offset() {
            reach < least
        } else {
            last < least
        };
        if bad || d + s.ll + s.ml + keep > raw_len {
            misses += 1;
            continue;
        }
        let mut off = last;
        if s.takes_offset() {
            off = match r.below(4) {
                0 => r.range(least, reach.min(least + 2)),
                1 => r.range(least, reach.min(64)),
                _ => r.range(least, reach),
            };
        }
        // A match that starts in the dictionary ends there.
        let before = off.saturating_sub(d + s.ll);
        if before > 0 && before < s.ml {
            misses += 1;
            continue;
        }
        misses = 0;
        if s.ml > 0 {
            last = off;
        }
        let l: Vec<u8> = (0..s.ll).map(|_| r.byte()).collect();
        ops.push(Op {
            lits: l,
            off: if s.ml > 0 { last } else { 0 },
            ml: s.ml,
            rep: s.rep,
        });
        d += s.ll + s.ml;
    }
    let tail: Vec<u8> = (0..raw_len - d).map(|_| r.byte()).collect();
    (ops, tail)
}

/// [`random_program`], drawn again until its block is shorter than its output. Returns the block
/// and the output.
pub fn random_block(r: &mut Rng, dict: &[u8], raw_len: usize, narrow: bool) -> (Vec<u8>, Vec<u8>) {
    for _ in 0..10_000 {
        let (ops, tail) = random_program(r, dict.len(), raw_len);
        let (p, e) = plan(dict, &ops, &tail, narrow);
        let b = p.assemble();
        if p.n_ops > 0 && fits(&b, raw_len) {
            return (b, e);
        }
    }
    panic!("no program of {raw_len} bytes fits");
}

/// The block of the example in FORMAT.md §1.7: its ops and the literals behind them.
pub fn example() -> (Vec<Op>, &'static [u8]) {
    let ops = vec![
        op(b"abcdefgh", 8, 8),
        rep(8, 8),
        lits(b"123"),
        op(b"", 19, 5),
        op(b"-", 9, 6),
    ];
    (ops, b"!")
}

/// `n_off` ops with an offset each, spread over what is in reach, behind 64 literals.
pub fn spread(n_off: usize) -> Vec<Op> {
    let mut ops = literal_ops(&random(n_off as u64, 64));
    ops.extend((0..n_off).map(|i| op(b"", 32 + i * 29 % (33 + 32 * i), 32)));
    ops
}

/// An op of 5 literals and its match, `n_ops - 1` repeats of 1 and 2 bytes: `raw_len` bytes.
fn many_ops(n_ops: usize, first: Op, raw_len: usize) -> Vec<Op> {
    let rest = raw_len - first.lits.len() - first.ml;
    let twos = rest - (n_ops - 1);
    let off = first.off;
    let mut ops = vec![first];
    ops.extend((0..n_ops - 1).map(|i| rep(off, if i < twos { 2 } else { 1 })));
    ops
}

fn ok(v: &mut Vec<Vector>, name: &str, dict: &'static str, block: Vec<u8>, expected: Vec<u8>) {
    v.push(Vector {
        set: "D1",
        name: name.to_string(),
        dict,
        raw_len: expected.len(),
        block,
        expect: Expect::Ok(expected),
    });
}

/// A coded block of `ops` and `tail`.
fn coded(
    v: &mut Vec<Vector>,
    name: &str,
    dict: &'static str,
    ops: &[Op],
    tail: &[u8],
    narrow: bool,
) {
    let (p, e) = plan(&dict_bytes(dict), ops, tail, narrow);
    let b = p.assemble();
    assert!(
        fits(&b, e.len()),
        "{name}: a block of {} bytes for {}",
        b.len(),
        e.len()
    );
    ok(v, name, dict, b, e);
}

/// D1: valid blocks (FORMAT.md §3).
pub fn d1() -> Vec<Vector> {
    let mut v = Vec::new();
    for n in [1usize, 2, 3, 20, 4096, 65_536] {
        let data = random(n as u64, n);
        ok(&mut v, &format!("raw-{n}"), "none", data.clone(), data);
    }
    let ff = vec![0xFF; 65_536];
    ok(&mut v, "raw-65536-ff", "none", ff.clone(), ff);

    let (ops, tail) = example();
    coded(&mut v, "example-narrow", "none", &ops, tail, true);
    coded(&mut v, "example-wide", "none", &ops, tail, false);
    // A narrow block has no dictionary, whatever the decoder has. A wide one can do without.
    coded(
        &mut v,
        "narrow-behind-dictionary",
        "small",
        &ops,
        tail,
        true,
    );
    coded(&mut v, "wide-behind-dictionary", "small", &ops, tail, false);

    // The shortest coded blocks, and the longest.
    coded(
        &mut v,
        "coded-5-bytes",
        "small",
        &[op(b"", 6, 6)],
        b"",
        false,
    );
    for narrow in [false, true] {
        let name = format!("coded-11-bytes-{narrow}");
        coded(&mut v, &name, "none", &[op(b"abcdef", 6, 6)], b"", narrow);
    }
    let tail = random(7, 65_524);
    coded(
        &mut v,
        "coded-65535-bytes",
        "none",
        &[op(b"abcdef", 6, 6)],
        &tail,
        false,
    );

    // Op counts: all 16 bits above 4,096 bytes, and as many as fit.
    let first = op(b"abcde", 5, 5);
    let ops = many_ops(4086, first.clone(), 4096);
    coded(&mut v, "ops-4086-narrow", "none", &ops, b"", true);
    let ops = many_ops(4087, first.clone(), 4097);
    coded(&mut v, "ops-4087", "none", &ops, b"", false);
    for n in [32_767usize, 32_768, 40_000] {
        let ops = many_ops(n, first.clone(), 65_536);
        coded(&mut v, &format!("ops-{n}"), "none", &ops, b"", false);
    }
    let ops = many_ops(65_531, op(b"", 5, 5), 65_536);
    coded(&mut v, "ops-65531", "small", &ops, b"", false);

    // Even and odd numbers of offsets, stored in 16 and in 12 bits.
    for n in 1..=9 {
        for narrow in [false, true] {
            let name = format!("offsets-{n}-narrow-{narrow}");
            coded(&mut v, &name, "none", &spread(n), b"end", narrow);
        }
    }
    // The 4 bits that an odd number of 12-bit offsets leaves over have no meaning.
    let (mut p, e) = plan(&[], &spread(3), b"end", true);
    p.spare = 15;
    ok(&mut v, "spare-bits", "none", p.assemble(), e);

    // The largest offsets: a match of the last 5 bytes with the first ones.
    for (n, narrow) in [(4096usize, true), (4096, false), (65_536, false)] {
        let mut ops = seq(&random(9, 32), 32, n - 32 - 5);
        ops.push(op(b"", n - 5, 5));
        let name = format!("offset-{}-narrow-{narrow}", n - 5);
        coded(&mut v, &name, "none", &ops, b"", narrow);
    }
    // Matches that begin at the first byte of the dictionary, and that end with it.
    coded(
        &mut v,
        "dict-small-first-byte",
        "small",
        &[op(b"abc", 103, 32)],
        b"",
        false,
    );
    coded(
        &mut v,
        "dict-small-last-bytes",
        "small",
        &[op(b"abc", 10, 7)],
        b"",
        false,
    );
    let ops = [op(b"", 65_535, 32), op(b"q", 65_535, 30)];
    coded(
        &mut v,
        "dict-64k-offset-65535",
        "synth64k",
        &ops,
        b"",
        false,
    );

    // Ops of literals only, before the first match and after the last.
    let mut ops = literal_ops(&random(11, 48 + 32 + 13));
    ops.push(op(b"", 32, 32));
    ops.extend(literal_ops(&random(12, 16 + 1)));
    coded(&mut v, "literal-ops", "none", &ops, b"", true);
    coded(
        &mut v,
        "literal-ops-and-tail",
        "none",
        &ops,
        &random(13, 100),
        true,
    );

    // Long matches: the shortest and the longest of each token, behind literals, and with a rest.
    for (name, ops) in [
        ("33", vec![op(b"", 32, 33)]),
        (
            "288-256-65-7",
            vec![op(b"", 40, 288), rep(40, 256), rep(40, 65), rep(40, 7)],
        ),
        (
            "two-offsets",
            vec![op(b"", 64, 100), op(b"", 33, 90), rep(33, 288)],
        ),
    ] {
        let ops = [literal_ops(&random(14, 64)), ops].concat();
        for narrow in [false, true] {
            let name = format!("long-{name}-narrow-{narrow}");
            coded(&mut v, &name, "none", &ops, b"end", narrow);
        }
    }
    let ops = [op(b"", 32, 32), rep(32, 65_024), rep(32, 256), rep(32, 224)];
    coded(&mut v, "long-65024", "small", &ops, b"", false);
    // One that has all of the dictionary.
    let ops = [op(b"", 100, 100), op(b"", 32, 32)];
    coded(&mut v, "long-dictionary", "small", &ops, b"", false);

    for (name, block, content) in long_blocks() {
        ok(&mut v, name, "none", block, content);
    }

    // Random valid programs.
    for dict in ["none", "one", "small", "synth64k"] {
        let db = dict_bytes(dict);
        for n in [40usize, 300, 4096, 65_536] {
            for narrow in [false, true] {
                if narrow && (n > NARROW_MAX || dict != "none") {
                    continue;
                }
                let seed = ((db.len() as u64) << 20) ^ ((n as u64) << 1) ^ narrow as u64;
                let (b, e) = random_block(&mut Rng::new(0xD1_0000 ^ seed), &db, n, narrow);
                ok(
                    &mut v,
                    &format!("prog-{dict}-{n}-narrow-{narrow}"),
                    dict,
                    b,
                    e,
                );
            }
        }
    }
    v
}

/// The next part of a long block, for `ops` and `tail`, whose content goes to the end of `all`.
fn part(all: &mut Vec<u8>, ops: &[Op], tail: &[u8], narrow: bool) -> Vec<u8> {
    let before = if narrow {
        all.len()
    } else {
        all.len().saturating_sub(MAX_DICT)
    };
    let (p, content) = plan(&all[before..], ops, tail, narrow);
    let b = p.assemble();
    assert!(fits(&b, content.len()) && content == execute(&all[before..], ops, tail));
    all.extend(content);
    b
}

/// Blocks of more than 65,536 bytes: name, block, content.
fn long_blocks() -> Vec<(&'static str, Vec<u8>, Vec<u8>)> {
    let noise = random(15, 2 * PART);
    let mut v = Vec::new();
    // Raw parts, the last one as short as can be.
    v.push((
        "parts-raw-65537",
        join_parts(&[&noise[..PART], b"x"]),
        [&noise[..PART], b"x"].concat(),
    ));
    let raw = [&noise[..PART], &noise[PART..]];
    v.push(("parts-raw-131072", join_parts(&raw), noise.clone()));
    // The largest offset, over the start of the part, at its first byte and later; matches that run
    // from the part before into this one, a short one and a long one. Then a part that is narrow.
    let mut all = noise[..PART].to_vec();
    let ops = [
        vec![op(b"", 65_535, 32), op(b"", 40, 20), op(b"", 60, 32)],
        vec![op(b"", 200, 288), rep(200, 100), op(b"abcde", 65_535, 7)],
    ]
    .concat();
    let tail = &noise[..PART - 484];
    let second = part(&mut all, &ops, tail, false);
    let third = part(&mut all, &[op(b"abcdefgh", 8, 8), rep(8, 8)], b"end", true);
    let block = join_parts(&[&noise[..PART], &second, &third]);
    v.push(("parts-reach-back", block, all));
    // The longest block, and one byte less: its parts take a few bytes each.
    for (name, n) in [
        ("parts-1048576", MAX_BLOCK),
        ("parts-1048575", MAX_BLOCK - 1),
    ] {
        let (mut all, mut parts) = (Vec::new(), Vec::new());
        while all.len() < n {
            let mut ops = vec![op(b"", 65_535, 32), rep(65_535, 65_024), rep(65_535, 224)];
            if all.is_empty() {
                ops = vec![lits(&noise[..32]), op(b"", 32, 288), rep(32, 64_768)];
                ops.extend([rep(32, 224), rep(32, 224)]);
            }
            let done: usize = ops.iter().map(|o| o.lits.len() + o.ml).sum();
            let tail = &noise[100 * parts.len()..][..PART.min(n - all.len()) - done];
            parts.push(part(&mut all, &ops, tail, false));
        }
        v.push((name, join_parts(&parts), all));
    }
    v
}

fn err(v: &mut Vec<Vector>, name: &str, dict: &'static str, raw_len: usize, b: Vec<u8>, c: &str) {
    v.push(Vector {
        set: "D2",
        name: name.to_string(),
        dict,
        raw_len,
        block: b,
        expect: Expect::Err(vec![c.to_string()]),
    });
}

/// D2: invalid blocks. Each breaks one rule of FORMAT.md §1.6 and has the error named there; `*`
/// where a block breaks more than one, of which any may be reported.
pub fn d2() -> Vec<Vector> {
    let mut v = Vec::new();
    let raw = random(120, 20);
    // The lengths.
    err(&mut v, "raw-len-0", "none", 0, raw.clone(), "EmptyInput");
    err(
        &mut v,
        "raw-len-1048577",
        "none",
        MAX_BLOCK + 1,
        raw.clone(),
        "InputTooLarge",
    );
    err(
        &mut v,
        "raw-len-65537-dict",
        "small",
        PART + 1,
        raw.clone(),
        "InputTooLarge",
    );
    for n in [1usize, 19] {
        let name = format!("block-longer-than-{n}");
        err(&mut v, &name, "none", n, raw.clone(), "InputTooLarge");
    }
    for k in 0..3 {
        let name = format!("block-of-{k}-bytes");
        err(
            &mut v,
            &name,
            "none",
            20,
            vec![1, 0][..k].to_vec(),
            "BadHeader",
        );
    }

    // Each of the rest as a narrow block, as a wide one and behind a dictionary.
    for (kind, dict, narrow) in [
        ("narrow", "none", true),
        ("wide", "none", false),
        ("dict", "small", false),
    ] {
        let reach = dict_bytes(dict).len();
        let make = |ops: &[Op], tail: &[u8]| -> (Parts, usize) {
            let (p, e) = plan(&dict_bytes(dict), ops, tail, narrow);
            assert!(fits(&p.assemble(), e.len()));
            (p, e.len())
        };
        let mut bad = |name: &str, p: Parts, n: usize, class: &str| {
            let b = p.assemble();
            assert!(fits(&b, n), "{name}: too long to be a coded block");
            err(&mut v, &format!("{name}-{kind}"), dict, n, b, class);
        };
        let base = [op(b"abcdefgh", 8, 8), rep(8, 8), op(b"xy", 12, 10)];
        let (good, n) = make(&base, b"tail");

        // The op count.
        let p = Parts {
            n_ops: 0,
            ..good.clone()
        };
        bad("op-count-0", p, n, "Unsupported");
        let body = good.assemble().len() - 2;
        for (name, n_ops) in [("1-past-end", body + 1), ("4000", 4000)] {
            let p = Parts {
                n_ops: n_ops as u16,
                ..good.clone()
            };
            bad(&format!("op-count-{name}"), p, n, "Corrupt");
        }
        // Tokens that need more offsets than there are bytes.
        let p = Parts {
            n_ops: 10,
            toks: vec![0; 10],
            offs: vec![],
            lits: vec![1; if narrow { 14 } else { 19 }],
            ..good.clone()
        };
        bad("offsets-past-start", p, 60, "Corrupt");

        // The first match repeats an offset that there is not.
        for lead in [0usize, 1, 5] {
            let mut ops = vec![lits(b"0123456789abcdef"); lead];
            ops.extend([op(b"", 32, 32), op(b"", 32, 32)]);
            if 16 * lead + reach < 32 {
                ops.insert(0, lits(&[7; 32]));
            }
            let (mut p, n) = make(&ops, b"");
            let at = p
                .toks
                .iter()
                .position(|&t| t < FIRST_LITERAL_TOKEN)
                .unwrap();
            p.toks[at] = 227;
            p.offs.remove(0);
            bad(&format!("first-match-repeats-{lead}"), p, n, "Corrupt");
        }

        // Offsets: 0, and one less than the match is long, new or repeated.
        for (name, off) in [("0", 0u16), ("below-match", 9)] {
            let mut p = good.clone();
            p.offs[1] = off;
            bad(&format!("offset-{name}"), p, n, "Corrupt");
        }
        let (mut p, _) = make(&base, b"tail");
        p.toks[1] = 196 + 8;
        bad("repeat-longer-than-offset", p, n + 1, "Corrupt");
        // One past the first byte that there is, at the first match and later.
        for (i, at) in [(0usize, 8usize), (1, 26)] {
            let mut p = good.clone();
            p.offs[i] = (at + reach + 1) as u16;
            bad(&format!("offset-past-reach-{i}"), p, n, "BadOffset");
        }

        // Long matches.
        let base = [lits(&[7; 32]), op(b"", 32, 100), rep(32, 256), rep(32, 50)];
        let (long, n_long) = make(&base, b"tail");
        let mut p = long.clone();
        p.toks.pop();
        p.n_ops -= 1;
        bad("long-without-length", p, n_long, "Corrupt");
        let mut p = long.clone();
        p.offs[0] = 31;
        bad("long-offset-31", p, n_long, "Corrupt");
        let mut p = long.clone();
        p.offs[0] = (32 + reach + 1) as u16;
        bad("long-offset-past-reach", p, n_long, "BadOffset");
        for (name, t) in [("254", 254), ("255", 255)] {
            let mut p = long.clone();
            p.toks[1] = t;
            p.offs.clear();
            bad(
                &format!("first-match-repeats-by-{name}"),
                p,
                n_long,
                "Corrupt",
            );
        }
        for (name, i, b) in [("254", 6, 255), ("255", 4, 255)] {
            let mut p = long.clone();
            p.toks[i] = b;
            bad(
                &format!("long-past-raw-len-{name}"),
                p,
                n_long,
                "LengthMismatch",
            );
        }

        // Ops that use more literals than there are, in a block that adds up.
        let (mut p, n2) = make(&base, b"tail");
        p.toks.push(237 + 4);
        p.n_ops += 1;
        bad("literals-past-end", p, n2, "Corrupt");
        let mut p = good.clone();
        p.toks.extend([236; 8]);
        p.n_ops += 8;
        bad("literals-far-past-end", p, 200, "*");

        // Sections that do not add up to raw_len.
        bad("one-byte-missing", good.clone(), n + 1, "LengthMismatch");
        bad("one-byte-too-many", good.clone(), n - 1, "LengthMismatch");
        let (p, n) = make(
            &[op(b"abcdefgh", 8, 8), rep(8, 8), rep(8, 8), rep(8, 8)],
            b"",
        );
        bad("match-past-raw-len", p, n - 1, "LengthMismatch");
        let (mut p, n) = make(&base, b"tail");
        p.lits.push(b'!');
        bad("literal-left-over", p, n, "LengthMismatch");
        let (mut p, n) = make(&base, b"tail");
        // Read as literals.
        p.offs.push(12);
        p.offs.push(12);
        bad("offsets-left-over", p, n + 1, "LengthMismatch");
    }

    // The parts of long blocks.
    let first = random(16, PART);
    let (p, e) = plan(&[], &[op(b"abcdefgh", 8, 8), rep(8, 8)], b"end", false);
    let (last, n) = (p.assemble(), PART + e.len());
    let good = join_parts(&[&first, &last]);
    let mut bad = |name: &str, b: Vec<u8>, class: &str| {
        err(&mut v, &format!("parts-{name}"), "none", n, b, class);
    };
    bad("no-second", good[..3 + PART].to_vec(), "Corrupt");
    bad("half-a-length", good[..3 + PART + 2].to_vec(), "Corrupt");
    bad("no-bytes", vec![], "Corrupt");
    bad(
        "one-byte-missing",
        good[..good.len() - 1].to_vec(),
        "Corrupt",
    );
    bad(
        "one-byte-left-over",
        [&good[..], b"!"].concat(),
        "LengthMismatch",
    );
    let with = |b: &[u8]| join_parts(&[&first, b]);
    bad("empty-second", with(&[]), "BadHeader");
    bad("second-too-long", with(&[1; 40]), "InputTooLarge");
    bad("op-count-0", with(&[0, 0, 1, 2]), "Unsupported");
    bad(
        "first-too-long",
        [&[1, 0, 1][..], &first, &[1; 300]].concat(),
        "InputTooLarge",
    );
    // The length of a part has 24 bits.
    let mut b = good.clone();
    b[2] = 0x81;
    bad("length-of-24-bits", b, "Corrupt");
    // A narrow part has nothing before it, and neither has the first part.
    let mut q = p.clone();
    (q.narrow, q.offs[0]) = (true, 9);
    bad("narrow-reaches-back", with(&q.assemble()), "BadOffset");
    let (mut q, _) = plan(&[], &[op(b"abcdefgh", 8, 8)], &first[16..], false);
    q.offs[0] = 9;
    bad(
        "first-reaches-back",
        join_parts(&[&q.assemble(), &last]),
        "BadOffset",
    );

    // The dictionary does not count for a narrow block.
    let (mut p, e) = plan(&[], &[op(b"abcdefgh", 8, 8), rep(8, 8)], b"", true);
    p.offs[0] = 9;
    err(
        &mut v,
        "narrow-offset-into-dictionary",
        "small",
        e.len(),
        p.assemble(),
        "BadOffset",
    );
    // Bit 15 is part of the op count above 4,096 bytes.
    let ops = seq(&random(9, 32), 32, 4064);
    let (p, _) = plan(&[], &ops, b"", true);
    err(&mut v, "narrow-4096", "none", 4097, p.assemble(), "Corrupt");
    // An op count of 0 in the two widths, for 4,096 and 4,097 bytes.
    for n in [4096usize, 4097] {
        let b = [&[0, 0][..], &random(1, 100)].concat();
        err(
            &mut v,
            &format!("op-count-0-of-{n}"),
            "none",
            n,
            b,
            "Unsupported",
        );
    }
    v
}
