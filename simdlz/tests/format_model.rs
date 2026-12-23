//! Checks of the FORMAT.md §1 model itself (`common/format.rs`) and of the hand-built vectors: the
//! builder, the parser and the reference decoder against each other, against FORMAT.md and against
//! blocks worked out by hand. Nothing here runs the crate, so a failure is a mistake in the tests
//! or the document, not in simdlz.

mod common;

use common::format::{model_decode, parse, plan, shapes, Block, ROWS};
use common::golden::xxh3;
use common::vectors::{d1, d2, dict_bytes, example, Expect};

fn format_md() -> String {
    let p = concat!(env!("CARGO_MANIFEST_DIR"), "/../FORMAT.md");
    std::fs::read_to_string(p).expect("FORMAT.md")
}

fn hex(s: &str) -> Vec<u8> {
    s.split_whitespace()
        .map(|b| u8::from_str_radix(b, 16).expect("hex"))
        .collect()
}

/// The example of FORMAT.md §1.7, narrow and wide, decoded there by hand.
#[test]
fn the_example_of_the_document() {
    let out = b"abcdefghabcdefghabcdefgh123abcde-123abc!";
    let narrow = hex("05 80 61 62 63 64 65 66 67 68 31 32 33 2D 21 90 00 13 80 00 95 CE F2 00 1D");
    let wide = hex("05 00 61 62 63 64 65 66 67 68 31 32 33 2D 21 09 00 13 00 08 00 95 CE F2 00 1D");
    let (ops, tail) = example();
    let text = format_md();
    for (b, is_narrow) in [(narrow, true), (wide, false)] {
        assert_eq!(model_decode(&b, &[], 40).as_deref(), Ok(&out[..]));
        let (p, e) = plan(&[], &ops, tail, is_narrow);
        assert_eq!((p.assemble(), &e[..]), (b.clone(), &out[..]));
        let shown: Vec<String> = b.iter().map(|x| format!("{x:02X}")).collect();
        assert!(
            text.contains(&shown.join(" ")),
            "not in FORMAT.md: {shown:?}"
        );
    }
}

/// The token table of FORMAT.md §1.4, read from the document, is the one of the model; so is its
/// digest: the XXH3-64 of the 238 triples (repeat, literals, match).
#[test]
fn the_token_table_of_the_document() {
    let text = format_md();
    let at = text.find("### 1.4").expect("section 1.4");
    let end = at + text[at..].find("### 1.5").expect("section 1.5");
    let mut rows = Vec::new();
    for l in text[at..end].lines() {
        let f: Vec<&str> = l.trim_matches('|').split('|').map(str::trim).collect();
        let (4, Some((first, _))) = (f.len(), f[0].split_once("..=").or(Some((f[0], "")))) else {
            continue;
        };
        let (Ok(first), Ok(ll)) = (first.parse::<usize>(), f[2].parse::<u8>()) else {
            continue;
        };
        let rep = match f[1] {
            "new" => false,
            "last" => true,
            _ => continue,
        };
        let lengths: Vec<u8> = f[3]
            .split(", ")
            .flat_map(|r| {
                let (a, b) = r.split_once("..=").unwrap_or((r, r));
                a.parse::<u8>().unwrap()..=b.parse::<u8>().unwrap()
            })
            .collect();
        rows.push((first, rep, ll, lengths));
    }
    let mut next = 0;
    let want: Vec<_> = ROWS
        .iter()
        .map(|(rep, ll, m)| {
            let lengths: Vec<u8> = m.iter().cloned().flatten().collect();
            let first = next;
            next += lengths.len();
            (first, *rep, *ll, lengths)
        })
        .collect();
    assert_eq!(rows, want);
    let triples: Vec<u8> = shapes()[..238]
        .iter()
        .flat_map(|s| [s.rep as u8, s.ll as u8, s.ml as u8])
        .collect();
    let digest = format!("{:016x}", xxh3(&triples));
    assert_eq!(digest, "68226743475187b0");
    assert!(text[at..end].contains(&digest), "digest not in FORMAT.md");
}

/// Every valid vector decodes to its expected bytes, and parsing then assembling it gives the
/// same block. Between them they are raw, narrow and wide, with even and odd numbers of offsets.
#[test]
fn valid_vectors_decode_and_reassemble() {
    let mut kinds = std::collections::BTreeSet::new();
    for v in d1() {
        let Expect::Ok(e) = &v.expect else {
            unreachable!()
        };
        let got = model_decode(&v.block, &dict_bytes(v.dict), v.raw_len);
        assert!(got.as_ref() == Ok(e), "{}: {:?}", v.name, got.err());
        kinds.insert(match parse(&v.block, v.raw_len).unwrap() {
            Block::Raw(b) => {
                assert!(b == *e, "{}", v.name);
                (None, 0)
            }
            Block::Coded(p) => {
                assert!(p.assemble() == v.block, "{}: reassembled", v.name);
                (Some(p.narrow), p.offs.len() % 2)
            }
        });
    }
    assert_eq!(kinds.len(), 5);
}

/// The model rejects every invalid vector with its class; names are unique.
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
