//! Checks of the FORMAT.md §1 model itself (`common/format.rs`) and of the hand-built vectors:
//! the builder, the parser and the reference decoder against each other and against blocks worked
//! out by hand. Nothing here runs the crate, so a failure is a mistake in the tests, not in
//! simdlz.

mod common;

use common::format::{
    groups_len, model_decode, op, parse, plan, Block, Op, Width, RAW, RLE, WIDTHS,
};
use common::vectors::{d1, d2, dict_bytes, Expect};

/// Blocks written out byte by byte from the format's description: one per tag shape and width.
#[test]
fn blocks_worked_out_by_hand() {
    assert_eq!(
        common::format::raw_block(b"abc"),
        [0x80, 0xDD, 0x61, 0x62, 0x63]
    );
    // 5 sequences with u16 offsets: a full group (4 tokens, 4 values), then a group of 1.
    let mut u16_ops = vec![op(b"0123456789", 10, 5)];
    u16_ops.extend((1..=4).map(|off| op(b"", off, 5)));
    // 3 sequences with 12-bit offsets 40, 50, 1 (stored 0x027, 0x031, 0x000) behind RLE literals.
    let b12_ops = [op(&[b'k'; 40], 40, 10), op(b"", 50, 9), op(b"", 1, 19)];
    let cases: [(&[Op], Width, bool, &[u8]); 3] = [
        (
            // Extras (0x04: match length 15 + 4 + 5) sit between the literals and the group.
            &[op(b"abcdefgh", 8, 24)],
            Width::U8,
            false,
            &[
                0x81, 0x6E, 0x01, 0x00, 0x02, 0x00, 0x61, 0x62, 0x63, 0x64, 0x65, 0x66, 0x67, 0x68,
                0x04, 0x8F, 0x07,
            ],
        ),
        (
            &b12_ops,
            Width::B12,
            true,
            &[
                0x87, 0x2C, 0x03, 0x00, 0x0A, 0x00, 0x02, 0x00, 0xA4, 0x6B, 0x19, 0xF5, 0x04, 0x0E,
                0x27, 0x10, 0x03, 0x00, 0x00,
            ],
        ),
        (
            &u16_ops,
            Width::U16,
            false,
            &[
                0x82, 0x19, 0x05, 0x80, 0x02, 0x00, 0x30, 0x31, 0x32, 0x33, 0x34, 0x35, 0x36, 0x37,
                0x38, 0x39, 0xA0, 0x00, 0x00, 0x00, 0x09, 0x00, 0x00, 0x00, 0x01, 0x00, 0x02, 0x00,
                0x00, 0x03, 0x00,
            ],
        ),
    ];
    for (ops, width, rle, bytes) in cases {
        let (p, out) = plan(&[], ops, b"", Some(width), rle);
        assert_eq!(p.assemble(), bytes, "{width:?}");
        assert_eq!(model_decode(bytes, &[], out.len()), Ok(out), "{width:?}");
    }
}

#[test]
fn group_sizes() {
    for (width, sizes) in [
        (Width::U8, [0usize, 2, 4, 6, 8, 10, 12, 14, 16]),
        (Width::B12, [0, 3, 5, 8, 10, 13, 15, 18, 20]),
        (Width::U16, [0, 3, 6, 9, 12, 15, 18, 21, 24]),
    ] {
        for (n, want) in sizes.into_iter().enumerate() {
            assert_eq!(groups_len(n, width), want, "{width:?}, {n} sequences");
        }
    }
}

/// Every valid vector decodes to its expected bytes, and parsing then assembling it gives the
/// same block. Between them the vectors use every tag, every last group and all varint sizes.
#[test]
fn valid_vectors_decode_and_reassemble() {
    let mut tags = Vec::new();
    let mut last_groups = Vec::new();
    for v in d1() {
        let Expect::Ok(e) = &v.expect else {
            unreachable!()
        };
        let got = model_decode(&v.block, &dict_bytes(v.dict), v.raw_len);
        assert!(got.as_ref() == Ok(e), "{}: {:?}", v.name, got.err());
        tags.push(v.block[0]);
        match parse(&v.block, v.raw_len).unwrap() {
            Block::Raw(b) => assert!(b == *e, "{}", v.name),
            Block::Seq(p) => {
                assert!(p.assemble() == v.block, "{}: reassembled", v.name);
                last_groups.push((p.width.tag(false), p.n_seq % 4));
            }
        }
    }
    tags.sort();
    tags.dedup();
    let mut want = vec![RAW];
    want.extend([1, 2, 3].map(|w| RAW + w));
    want.extend([1, 2, 3].map(|w| RAW + w + RLE));
    assert_eq!(tags, want);
    for w in WIDTHS {
        for r in 0..4 {
            assert!(last_groups.contains(&(w.tag(false), r)), "{w:?}, rest {r}");
        }
    }
}

/// The model rejects every invalid vector with one of its named classes; names are unique.
#[test]
fn invalid_vectors_are_rejected_with_their_class() {
    let mut wrong = Vec::new();
    for v in d2() {
        let Expect::Err(classes) = &v.expect else {
            unreachable!()
        };
        match model_decode(&v.block, &dict_bytes(v.dict), v.raw_len) {
            Err(e) if classes.iter().any(|c| c == "*" || *c == format!("{e:?}")) => {}
            r => wrong.push(format!(
                "{}: {:?}, not {classes:?}",
                v.name,
                r.map(|b| b.len())
            )),
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    let mut names: Vec<String> = d1().into_iter().chain(d2()).map(|v| v.name).collect();
    let n = names.len();
    names.sort();
    names.dedup();
    assert_eq!(names.len(), n, "two vectors share a name");
}
