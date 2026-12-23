//! Golden vectors (FORMAT.md §3), written by `tools/golden-gen/run.sh` from the crate (see
//! `tests/golden/README.md`) and checked here against the FORMAT.md §1 model too, which shares no
//! code with it.
//!
//! - D1 valid hand-built blocks and D2 rejects: every decode entry, every ISA.
//! - D3 encoded blocks of synthetic inputs (`blocks.bin`): the model, every decode entry, every ISA.
//!   Also those of an earlier encoder (`earlier/`).
//! - E1 encoder digests: every encode entry, every ISA, no dictionary / freq3 index
//!   (`EncoderDict::new`) / replay index (`train_encoder_dictionary`), fresh and reloaded
//!   (`to_bytes`/`from_bytes`). Pins G4 (DESIGN.md §3) and the two index build paths of DESIGN.md §7.
//! - T1 trainer digests (`train_dictionary`, `train_dictionary_with`).
//! - Trainer and level settings: a `max_size` below the segment size trains (the segment is clamped to
//!   `max_size`), `train_encoder_dictionary_with`, `Compressor::with_level`.

mod common;

use std::collections::BTreeMap;

use common::api::{class_matches, isas, Decoders};
use common::format::model_decode;
use common::golden::{self, e1_input, spec_dict_bytes, xxh3};
use common::inputs::{concat, gen, training_samples, TRAIN_SEED};
use common::vectors::{self, Expect};
use simdlz::{Compressor, Dict, DictDecompressor, EncoderDict, Level, TrainParams};

fn samples() -> Vec<Vec<u8>> {
    training_samples(TRAIN_SEED)
}

#[test]
fn manifest_covers_every_set() {
    let m = golden::manifest();
    let count = |s: &str| m.iter().filter(|l| l.set == s).count();
    assert!(count("D1") >= 130, "D1: {}", count("D1"));
    assert!(count("D2") >= 140, "D2: {}", count("D2"));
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

/// The E1 blocks kept as bytes (inputs <= 4 KiB): decode with the model, then with every entry
/// and ISA, without depending on the encoder.
#[test]
fn d3_stored_blocks_decode_with_the_model_and_every_entry_and_isa() {
    stored_blocks_decode("");
}

/// The same for the blocks of an earlier encoder, which this one no longer writes.
#[test]
fn blocks_of_an_earlier_encoder_decode() {
    assert!(golden::read("earlier/blocks.bin") != golden::read("blocks.bin"));
    stored_blocks_decode("earlier/");
}

fn stored_blocks_decode(dir: &str) {
    let bin = golden::read(&format!("{dir}blocks.bin"));
    let lines: Vec<golden::Line> = golden::manifest_at(&format!("{dir}manifest.txt"))
        .into_iter()
        .filter(|l| l.set == "E1")
        .filter(|l| l.place.is_some())
        .collect();
    assert!(lines.len() >= 300);
    for l in &lines {
        let (at, len) = l.place.unwrap();
        let got = model_decode(&bin[at..at + len], &spec_dict_bytes(&l.dict), l.raw_len);
        assert!(
            got.as_deref() == Ok(&e1_input(&l.name)[..]),
            "D3 {} {}: the model does not decode the stored block to the input: {:?}",
            l.name,
            l.dict,
            got.err()
        );
    }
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
            Some(EncoderDict::new(&spec_dict_bytes(name)).expect(name)),
        );
    }
    let replay = simdlz::train_encoder_dictionary(&refs, 65_535).expect("train_encoder_dictionary");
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
                "{ctx}: encoder output differs from the recorded block (G4)"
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
        "train_dictionary(samples, 65535) differs from the recorded dictionary"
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
            "{}: trained dictionary differs from the recorded dictionary",
            l.name
        );
    }
    // Defaults of TrainParams are segment 1024, k-mer 7, step 2 (DESIGN.md §7).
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
    let ed = simdlz::train_encoder_dictionary(&refs, 65_535).unwrap();
    assert!(ed.as_bytes() == &golden::train64k()[..]);
    // Training reads the samples as one: concatenated in order.
    assert_eq!(
        concat(&s).len(),
        refs.iter().map(|r| r.len()).sum::<usize>()
    );
}

// ------------------------------------------------------------------ small max_size

/// With `max_size` below the segment size (1024 by default) the trainer trains (the segment
/// is clamped to `max_size`); it does not return the samples' first `max_size` bytes. On samples
/// that start with noise and on the golden samples: not a prefix of the concatenated samples,
/// deterministic, non-empty, at most `max_size`; the same bytes through every training entry.
#[test]
fn r5_max_size_below_the_segment_trains() {
    let mut noisy: Vec<Vec<u8>> = vec![gen("random", 77, 3000)];
    noisy.extend((0..60u64).map(|i| gen("json", 100 + i, 2000)));
    let gold = samples();
    for (sname, s) in [("noise then json", &noisy), ("golden samples", &gold)] {
        let refs: Vec<&[u8]> = s.iter().map(|v| &v[..]).collect();
        let cat = concat(s);
        for m in [64usize, 512, 1023] {
            let ctx = format!("{sname}, max_size {m}");
            let a = simdlz::train_dictionary(&refs, m).unwrap();
            assert!(!a.is_empty() && a.len() <= m, "{ctx}: {} bytes", a.len());
            assert!(
                !cat.starts_with(&a),
                "{ctx}: the dictionary is the samples' first {} bytes (training skipped)",
                a.len()
            );
            assert!(
                simdlz::train_dictionary(&refs, m).unwrap() == a,
                "{ctx}: not deterministic"
            );
            let p = TrainParams::new(m).unwrap();
            assert!(
                simdlz::train_dictionary_with(&refs, &p).unwrap() == a,
                "{ctx}: train_dictionary_with differs"
            );
            let ed = simdlz::train_encoder_dictionary(&refs, m).unwrap();
            assert!(
                ed.as_bytes() == &a[..],
                "{ctx}: train_encoder_dictionary has other bytes"
            );
        }
        // An explicit segment above max_size is clamped as well.
        let p = TrainParams::new(1500).unwrap().segment(4096).unwrap();
        let d = simdlz::train_dictionary_with(&refs, &p).unwrap();
        assert!(
            !d.is_empty() && d.len() <= 1500,
            "{sname}: segment 4096, max_size 1500"
        );
        assert!(
            !cat.starts_with(&d),
            "{sname}: segment 4096, max_size 1500: the samples' first {} bytes",
            d.len()
        );
    }
}

// ------------------------------------------------------------------ explicit params and level

/// `train_encoder_dictionary_with(samples, &params)` is the replay-built encoder dictionary
/// of `train_dictionary_with(samples, &params)`: with the defaults it is
/// `train_encoder_dictionary` blob for blob; with the T1 parameter sets its bytes are the T1
/// digests and its blocks decode with a `Dict` of those bytes.
#[test]
fn r6_train_encoder_dictionary_with_params() {
    let s = samples();
    let refs: Vec<&[u8]> = s.iter().map(|v| &v[..]).collect();
    let p = TrainParams::new(65_535).unwrap();
    let a = simdlz::train_encoder_dictionary_with(&refs, &p).unwrap();
    let b = simdlz::train_encoder_dictionary(&refs, 65_535).unwrap();
    assert!(
        a.to_bytes() == b.to_bytes(),
        "train_encoder_dictionary_with(default params) differs from train_encoder_dictionary"
    );
    for l in golden::set("T1") {
        let Some(p) = l.name.strip_prefix("train-with-") else {
            continue;
        };
        let f: Vec<&str> = p.split('-').collect();
        let num = |s: &str, pre: &str| s.strip_prefix(pre).unwrap().parse::<usize>().unwrap();
        let params = TrainParams::new(l.raw_len)
            .and_then(|t| t.segment(num(f[0], "seg")))
            .and_then(|t| t.kmer(num(f[1], "kmer")))
            .and_then(|t| t.step(num(f[2], "step")))
            .unwrap();
        let ed = simdlz::train_encoder_dictionary_with(&refs, &params)
            .unwrap_or_else(|e| panic!("{}: {e:?}", l.name));
        assert_eq!(
            xxh3(ed.as_bytes()),
            l.block.1,
            "{}: encoder dictionary bytes differ from train_dictionary_with",
            l.name
        );
        let reloaded = EncoderDict::from_bytes(&ed.to_bytes()).unwrap();
        let d = Dict::new(ed.as_bytes()).unwrap();
        let mut dd = DictDecompressor::new(&d);
        let mut c = Compressor::new();
        for kind in ["json", "text"] {
            let src = gen(kind, 5, 4096);
            let mut x = Vec::new();
            c.compress_block_append(&src, Some(&ed), &mut x).unwrap();
            let mut y = Vec::new();
            c.compress_block_append(&src, Some(&reloaded), &mut y)
                .unwrap();
            assert!(x == y, "{}: reloaded blob encodes differently", l.name);
            assert_eq!(
                dd.decompress_block_ref(&x, src.len()),
                Ok(&src[..]),
                "{}",
                l.name
            );
        }
    }
}

/// The level is a compressor setting. `Compressor::with_level(Level::Default)` writes the
/// E1 bytes, on every ISA and with every E1 dictionary.
#[test]
fn r6_compressor_with_level_default_writes_the_e1_bytes() {
    let dicts = e1_dicts();
    for isa in isas() {
        let mut c = Compressor::with_isa(isa)
            .unwrap()
            .with_level(Level::Default);
        assert_eq!(c.isa(), isa, "with_level keeps the ISA");
        for l in golden::set("E1").into_iter().filter(|l| l.raw_len <= 4096) {
            let src = e1_input(&l.name);
            let mut b = Vec::new();
            c.compress_block_append(&src, dicts[&l.dict].as_ref(), &mut b)
                .unwrap();
            assert_eq!(
                xxh3(&b),
                l.block.1,
                "E1 {} {} ({isa:?}) with_level",
                l.name,
                l.dict
            );
        }
    }
    let mut c = Compressor::new().with_level(Level::default());
    let mut b = Vec::new();
    c.compress_block_append(b"level default level default", None, &mut b)
        .unwrap();
    assert!(b == simdlz::block::compress(b"level default level default").unwrap());
}
