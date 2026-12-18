//! Golden vectors (FORMAT.md §3), generated from the frozen POC crate by
//! `tools/golden-gen/run.sh` (see `tests/golden/README.md`).
//!
//! - D1 valid hand-built blocks and D2 rejects: every decode entry, every ISA.
//! - D3 POC encoder blocks of synthetic inputs (`blocks.bin`): every decode entry, every ISA.
//! - E1 encoder digests: every encode entry, every ISA, no dictionary / freq3 index
//!   (`EncoderDict::new`) / replay index (`train_encoder_dictionary`), fresh and reloaded
//!   (`to_bytes`/`from_bytes`). Pins G4 (DESIGN.md §3) and the §7 Decision's two index paths.
//! - T1 trainer digests (`train_dictionary`, `train_dictionary_with`).

mod common;

use std::collections::BTreeMap;

use common::api::{class_matches, isas, Decoders};
use common::golden::{self, e1_input, spec_dict_bytes, xxh3};
use common::inputs::{concat, training_samples, TRAIN_SEED};
use common::vectors::{self, Expect};
use simdlz::{Compressor, EncoderDict, Level, TrainParams};

fn samples() -> Vec<Vec<u8>> {
    training_samples(TRAIN_SEED)
}

#[test]
fn manifest_covers_every_set() {
    let m = golden::manifest();
    let count = |s: &str| m.iter().filter(|l| l.set == s).count();
    assert!(count("D1") >= 90, "D1: {}", count("D1"));
    assert!(count("D2") >= 80, "D2: {}", count("D2"));
    assert_eq!(count("E1"), 350);
    assert_eq!(count("T1"), 4);
    assert_eq!(count("F1"), 9);
    let e1 = golden::set("E1");
    for d in [
        "none",
        "freq3-train64k",
        "replay-train64k",
        "freq3-small",
        "freq3-one",
    ] {
        assert_eq!(
            e1.iter().filter(|l| l.dict == d).count(),
            70,
            "E1 vectors with dictionary {d}"
        );
    }
    assert_eq!(golden::train64k().len(), 65_535);
}

/// The hand-built vectors are rebuilt by tests/common/vectors.rs: they must be the bytes the
/// generator recorded (pins the builder, so D1/D2 cannot drift silently).
#[test]
fn d1_d2_builder_matches_manifest() {
    let rec: BTreeMap<String, golden::Line> = golden::manifest()
        .into_iter()
        .filter(|l| l.set == "D1" || l.set == "D2")
        .map(|l| (l.name.clone(), l))
        .collect();
    let built: Vec<vectors::Vector> = vectors::d1().into_iter().chain(vectors::d2()).collect();
    assert_eq!(
        built.len(),
        rec.len(),
        "vector count differs from the manifest"
    );
    for v in &built {
        let l = rec
            .get(&v.name)
            .unwrap_or_else(|| panic!("{} not in manifest", v.name));
        assert_eq!(l.set, v.set);
        assert_eq!(l.raw_len, v.raw_len, "{}", v.name);
        assert_eq!(l.dict, v.dict, "{}", v.name);
        assert_eq!(
            l.block,
            ("gen".to_string(), xxh3(&v.block)),
            "{}: block bytes differ from the recorded ones",
            v.name
        );
        match &v.expect {
            Expect::Ok(e) => assert_eq!(l.ok_digest(), Some(xxh3(e)), "{}", v.name),
            Expect::Err(c) => assert_eq!(l.err_classes().as_ref(), Some(c), "{}", v.name),
        }
    }
}

#[test]
fn d1_valid_blocks_decode_on_every_entry_and_isa() {
    let rec: BTreeMap<String, golden::Line> = golden::set("D1")
        .into_iter()
        .map(|l| (l.name.clone(), l))
        .collect();
    for isa in isas() {
        let mut d = Decoders::new(isa);
        for v in vectors::d1() {
            let Expect::Ok(expected) = &v.expect else {
                unreachable!()
            };
            let ctx = format!("D1 {} ({isa:?})", v.name);
            let dict = vectors::dict_bytes(v.dict);
            let r = d.run(&v.block, &dict, v.raw_len, true, &ctx);
            for (e, x) in &r {
                let got = x
                    .as_ref()
                    .unwrap_or_else(|err| panic!("{ctx} {e:?}: {err:?}"));
                assert_eq!(
                    Some(xxh3(got)),
                    rec[&v.name].ok_digest(),
                    "{ctx} {e:?}: decoded digest"
                );
                assert!(got == expected, "{ctx} {e:?}: decoded bytes");
            }
        }
    }
}

#[test]
fn d2_rejects_on_every_entry_and_isa_with_the_named_class() {
    for isa in isas() {
        let mut d = Decoders::new(isa);
        for v in vectors::d2() {
            let Expect::Err(classes) = &v.expect else {
                unreachable!()
            };
            let ctx = format!("D2 {} ({isa:?})", v.name);
            let dict = vectors::dict_bytes(v.dict);
            let r = d.run(&v.block, &dict, v.raw_len, true, &ctx);
            for (e, x) in &r {
                match x {
                    Ok(_) => panic!("{ctx} {e:?}: accepted a block FORMAT.md §1 rejects"),
                    Err(err) => assert!(
                        class_matches(err, classes),
                        "{ctx} {e:?}: error {err:?}, expected one of {classes:?}"
                    ),
                }
            }
        }
    }
}

/// The E1 blocks kept as bytes (inputs <= 4 KiB): decode with every entry and ISA, without
/// depending on the encoder.
#[test]
fn d3_poc_blocks_decode_on_every_entry_and_isa() {
    let bin = golden::read("blocks.bin");
    let lines: Vec<golden::Line> = golden::set("E1")
        .into_iter()
        .filter(|l| l.place.is_some())
        .collect();
    assert!(lines.len() >= 300);
    for isa in isas() {
        let mut d = Decoders::new(isa);
        for l in &lines {
            let (at, len) = l.place.unwrap();
            let block = &bin[at..at + len];
            assert_eq!(xxh3(block), l.block.1, "blocks.bin damaged at {}", l.name);
            let dict = spec_dict_bytes(&l.dict);
            let ctx = format!("D3 {} {} ({isa:?})", l.name, l.dict);
            for (e, x) in d.run(block, &dict, l.raw_len, false, &ctx) {
                let got = x.unwrap_or_else(|err| panic!("{ctx} {e:?}: {err:?}"));
                assert_eq!(
                    Some(xxh3(&got)),
                    l.ok_digest(),
                    "{ctx} {e:?}: decoded digest"
                );
            }
        }
    }
}

/// The encoder dictionaries of the E1 specs, built through the public API.
fn e1_dicts() -> BTreeMap<String, Option<EncoderDict>> {
    let s = samples();
    let refs: Vec<&[u8]> = s.iter().map(|v| &v[..]).collect();
    let mut m = BTreeMap::new();
    m.insert("none".to_string(), None);
    for name in ["freq3-train64k", "freq3-small", "freq3-one"] {
        m.insert(
            name.to_string(),
            Some(EncoderDict::new(&spec_dict_bytes(name), Level::Default).expect(name)),
        );
    }
    let replay = simdlz::train_encoder_dictionary(&refs, 65_535, Level::Default)
        .expect("train_encoder_dictionary");
    m.insert("replay-train64k".to_string(), Some(replay));
    m
}

#[test]
fn e1_encoder_digests_on_every_isa() {
    let dicts = e1_dicts();
    for (name, ed) in &dicts {
        if let Some(ed) = ed {
            assert!(
                ed.as_bytes() == &spec_dict_bytes(name)[..],
                "{name}: EncoderDict::as_bytes is not the dictionary"
            );
        }
    }
    let e1 = golden::set("E1");
    for isa in isas() {
        let mut c = Compressor::with_isa(isa).expect("available ISA");
        for l in &e1 {
            let src = e1_input(&l.name);
            assert_eq!(
                Some(xxh3(&src)),
                l.ok_digest(),
                "E1 input generator drifted: {}",
                l.name
            );
            let ed = dicts[&l.dict].as_ref();
            let ctx = format!("E1 {} {} ({isa:?})", l.name, l.dict);
            let b = common::api::encode_all(&mut c, &src, ed, &ctx);
            assert_eq!(
                xxh3(&b),
                l.block.1,
                "{ctx}: encoder output differs from the POC's (G4)"
            );
        }
    }
}

/// The saved index (to_bytes/from_bytes) gives the bytes of the freshly built one (§7).
#[test]
fn e1_encoder_digests_with_reloaded_encoder_dicts() {
    let dicts = e1_dicts();
    let reloaded: BTreeMap<String, Option<EncoderDict>> = dicts
        .iter()
        .map(|(k, v)| {
            (
                k.clone(),
                v.as_ref().map(|ed| {
                    EncoderDict::from_bytes(&ed.to_bytes())
                        .unwrap_or_else(|e| panic!("{k}: reload: {e:?}"))
                }),
            )
        })
        .collect();
    let mut c = Compressor::new();
    for l in golden::set("E1") {
        let src = e1_input(&l.name);
        let ed = reloaded[&l.dict].as_ref();
        let ctx = format!("E1 reloaded {} {}", l.name, l.dict);
        let b = common::api::encode_all(&mut c, &src, ed, &ctx);
        assert_eq!(
            xxh3(&b),
            l.block.1,
            "{ctx}: reloaded encoder dictionary changes the output"
        );
    }
}

#[test]
fn t1_trainer_digests() {
    let s = samples();
    let refs: Vec<&[u8]> = s.iter().map(|v| &v[..]).collect();
    let t64 = simdlz::train_dictionary(&refs, 65_535).expect("train_dictionary");
    assert!(
        t64 == golden::train64k(),
        "train_dictionary(samples, 65535) differs from the POC trainer"
    );
    for l in golden::set("T1") {
        let size = l.raw_len;
        let got = if let Some(p) = l.name.strip_prefix("train-with-") {
            // seg<S>-kmer<K>-step<C>-<size>
            let f: Vec<&str> = p.split('-').collect();
            let num = |s: &str, pre: &str| s.strip_prefix(pre).unwrap().parse::<usize>().unwrap();
            let params = TrainParams::new(size)
                .and_then(|t| t.segment(num(f[0], "seg")))
                .and_then(|t| t.kmer(num(f[1], "kmer")))
                .and_then(|t| t.step(num(f[2], "step")))
                .unwrap_or_else(|e| panic!("{}: TrainParams: {e:?}", l.name));
            simdlz::train_dictionary_with(&refs, &params)
        } else {
            simdlz::train_dictionary(&refs, size)
        }
        .unwrap_or_else(|e| panic!("{}: {e:?}", l.name));
        assert!(
            got.len() <= size,
            "{}: {} bytes > max_size",
            l.name,
            got.len()
        );
        assert_eq!(
            xxh3(&got),
            l.block.1,
            "{}: trained dictionary differs from the POC trainer",
            l.name
        );
    }
    // Defaults of TrainParams are segment 1024, k-mer 7, step 2 (DESIGN.md §2).
    let p = TrainParams::new(65_535).unwrap();
    assert!(
        simdlz::train_dictionary_with(&refs, &p).unwrap() == t64,
        "TrainParams::new defaults differ from train_dictionary"
    );
}

/// §7: the replay path trains the same dictionary bytes as `train_dictionary`.
#[test]
fn replay_encoder_dict_has_the_trained_bytes() {
    let s = samples();
    let refs: Vec<&[u8]> = s.iter().map(|v| &v[..]).collect();
    let ed = simdlz::train_encoder_dictionary(&refs, 65_535, Level::Default).unwrap();
    assert!(ed.as_bytes() == &golden::train64k()[..]);
    assert_eq!(ed.level(), Level::Default);
    // The POC trains on one contiguous prefix: the samples concatenated in order.
    assert_eq!(
        concat(&s).len(),
        refs.iter().map(|r| r.len()).sum::<usize>()
    );
}
