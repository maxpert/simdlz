//! Checks of the FORMAT.md §1 model itself (`common/format.rs`) and of the hand-built vectors: the
//! builder, the parser and the reference decoder against each other, against FORMAT.md and against
//! blocks worked out by hand. Nothing here runs the crate, so a failure is a mistake in the tests
//! or the document, not in simdlz.

mod common;

use common::format::{
    model_decode, op, parse, plan, shapes, split_parts, Block, MErr, FIRST_LITERAL_TOKEN, PART,
    ROWS,
};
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
    let narrow = hex("05 80 61 62 63 64 65 66 67 68 31 32 33 2D 21 90 00 13 80 00 92 CB EF 00 1D");
    let wide = hex("05 00 61 62 63 64 65 66 67 68 31 32 33 2D 21 09 00 13 00 08 00 92 CB EF 00 1D");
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
/// digest: the XXH3-64 of the 235 triples (repeat, literals, match).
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
    let triples: Vec<u8> = shapes()[..FIRST_LITERAL_TOKEN as usize]
        .iter()
        .flat_map(|s| [s.rep as u8, s.ll as u8, s.ml as u8])
        .collect();
    let digest = format!("{:016x}", xxh3(&triples));
    assert_eq!(digest, "35dce43498adcc91");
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
        let long = v.raw_len > PART;
        let parts = match long {
            true => split_parts(&v.block, v.raw_len).unwrap(),
            false => vec![(&v.block[..], v.raw_len)],
        };
        let mut content = &e[..];
        for (part, n) in parts {
            let own;
            (own, content) = content.split_at(n);
            kinds.insert(match parse(part, n).unwrap() {
                Block::Raw(b) => {
                    assert!(b == own, "{}", v.name);
                    (long, None, 0)
                }
                Block::Coded(p) => {
                    assert!(p.assemble() == part, "{}: reassembled", v.name);
                    (long, Some(p.narrow), p.offs.len() % 2)
                }
            });
        }
    }
    assert!(kinds.iter().filter(|k| !k.0).count() == 5 && kinds.iter().any(|k| k.0));
}

/// A match that runs from the dictionary into the output breaks a rule of its own, and any other
/// broken rule counts first. In a part of a long block it is valid: see the vector `parts-reach-back`.
#[test]
fn a_match_over_the_end_of_the_dictionary() {
    let dict = dict_bytes("small");
    for (off, m, want) in [(10, 7, true), (10, 8, false), (10, 10, false)] {
        let (p, e) = plan(
            &dict,
            &[op(b"abc", off, m), op(b"", 35 + m, 32)],
            b"end",
            false,
        );
        let got = model_decode(&p.assemble(), &dict, e.len());
        assert_eq!(
            got,
            if want {
                Ok(e.clone())
            } else {
                Err(MErr::Crossing)
            }
        );
        let more = model_decode(&p.assemble(), &dict, e.len() + 1);
        assert_eq!(more, Err(MErr::LengthMismatch));
    }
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
