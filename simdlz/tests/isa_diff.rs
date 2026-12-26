//! ISA differential (DESIGN.md §5, G4, §8 "Tests"): every ISA this CPU runs, against
//! `Isa::Scalar`, gives the same encoder bytes, the same decode result (bytes or the same
//! `Error`) on valid blocks and on mutants, on every entry.
//!
//! With `--cfg simdlz_internal` (the hidden per-ISA entries, `scalar_w32` and the primitive
//! self-test; a compiler flag, not a Cargo feature, so no dependent crate can turn it on) the
//! same checks also run on the `scalar_w32` kernel set (the AVX2 control flow on scalar
//! primitives: the only coverage AVX2's control flow gets on a host without AVX2), the
//! dictionary-index builds (freq3 and replay) run per kernel set, and the self-test runs:
//!
//! ```sh
//! RUSTFLAGS="--cfg simdlz_internal" cargo test -p simdlz --release --test isa_diff
//! ```
//!
//! Seeds: `SIMDLZ_SEEDS` (default 800), `SIMDLZ_SEED` replays one.

mod common;

use common::api::{isas, mutate, seeds, Decoders, Results, ALL_ISAS};
use common::golden::train64k;
use common::inputs::{gen, training_samples, Rng, KINDS, TRAIN_SEED};
use common::vectors::{self, dict_bytes, random_block};
use simdlz::{Compressor, EncoderDict, Isa};

#[test]
fn isa_detection_and_names() {
    assert!(Isa::Scalar.is_available());
    let d = Isa::detect();
    assert!(d.is_available());
    // detect() is the best available level (DESIGN.md §5 order).
    let best = [Isa::Avx2, Isa::Sse42, Isa::Neon, Isa::Scalar]
        .into_iter()
        .find(|i| i.is_available())
        .unwrap();
    assert_eq!(d, best);
    assert_eq!(Isa::detect(), d, "detect() changed between calls");
    assert_eq!(Isa::Scalar.name(), "scalar");
    assert_eq!(Isa::Neon.name(), "neon");
    assert_eq!(Isa::Sse42.name(), "sse4.2");
    assert_eq!(Isa::Avx2.name(), "avx2");
    assert_eq!(Compressor::new().isa(), d);
    assert_eq!(simdlz::Decompressor::new().isa(), d);
    assert_eq!(
        simdlz::DictDecompressor::new(&simdlz::Dict::new(&[]).unwrap()).isa(),
        d
    );
    #[cfg(target_arch = "aarch64")]
    assert!(Isa::Neon.is_available() && !Isa::Sse42.is_available() && !Isa::Avx2.is_available());
    #[cfg(target_arch = "x86_64")]
    assert!(!Isa::Neon.is_available());
    for isa in ALL_ISAS {
        assert_eq!(
            isa.is_available(),
            isa.is_available(),
            "is_available is not stable"
        );
    }
}

fn enc_dicts() -> Vec<(&'static str, Vec<u8>, Option<EncoderDict>)> {
    let s = training_samples(TRAIN_SEED);
    let refs: Vec<&[u8]> = s.iter().map(|v| &v[..]).collect();
    let t = train64k();
    let replay = simdlz::train_encoder_dictionary(&refs, 65_535).unwrap();
    vec![
        ("none", vec![], None),
        ("freq3-64k", t.clone(), Some(EncoderDict::new(&t).unwrap())),
        ("replay-64k", t, Some(replay)),
        (
            "freq3-small",
            dict_bytes("small"),
            Some(EncoderDict::new(&dict_bytes("small")).unwrap()),
        ),
    ]
}

fn encode(
    c: &mut Compressor,
    src: &[u8],
    ed: Option<&EncoderDict>,
) -> Result<Vec<u8>, simdlz::Error> {
    let mut out = Vec::new();
    c.compress_block_append(src, ed, &mut out).map(|_| out)
}

#[test]
fn encoder_bytes_identical_across_isas() {
    let dicts = enc_dicts();
    let mut scalar = Compressor::with_isa(Isa::Scalar).unwrap();
    let mut others: Vec<Compressor> = isas()
        .into_iter()
        .filter(|&i| i != Isa::Scalar)
        .map(|i| Compressor::with_isa(i).unwrap())
        .collect();
    let mut inputs: Vec<Vec<u8>> = Vec::new();
    for kind in KINDS {
        for n in [
            1usize, 2, 15, 16, 17, 31, 32, 33, 63, 64, 65, 100, 1000, 4096, 65_536,
        ] {
            inputs.push(gen(kind, 11, n));
        }
    }
    let long = inputs.len();
    for kind in KINDS {
        for n in [65_537usize, 131_072, 200_000, 1 << 20] {
            inputs.push(gen(kind, 11, n));
        }
        // A part without matches before one with them.
        inputs.push([gen("random", 12, 70_000), gen(kind, 13, 80_000)].concat());
    }
    let long = long..inputs.len();
    for seed in seeds(200) {
        let mut r = Rng::new(seed ^ 0x15A);
        let n = r.range(1, 65_536);
        inputs.push(gen(KINDS[r.below(KINDS.len() as u64) as usize], seed, n));
    }
    for (i, src) in inputs.iter().enumerate() {
        for (name, _, ed) in &dicts {
            if long.contains(&i) && ed.is_some() {
                continue;
            }
            let want = encode(&mut scalar, src, ed.as_ref())
                .unwrap_or_else(|e| panic!("input {i} {name}: scalar encode: {e:?}"));
            for c in others.iter_mut() {
                let got = encode(c, src, ed.as_ref()).unwrap();
                assert!(
                    got == want,
                    "input {i} ({} B) dict {name}: {:?} bytes differ from scalar (G4)",
                    src.len(),
                    c.isa()
                );
            }
        }
    }
}

fn same_results(want: &Results, got: &Results, ctx: &str) {
    assert_eq!(want.len(), got.len(), "{ctx}: entry count");
    for ((e, a), (_, b)) in want.iter().zip(got) {
        assert!(
            a == b,
            "{ctx} {e:?}: scalar {:?}, this ISA {:?}",
            a.as_ref().map(|v| v.len()),
            b.as_ref().map(|v| v.len())
        );
    }
}

/// Valid blocks (D1, encoder blocks, random programs) and their mutants: the same result as scalar.
#[test]
fn decode_results_identical_across_isas() {
    let all = isas();
    if all.len() == 1 {
        eprintln!("only the scalar level runs here; nothing to compare");
    }
    let mut bases: Vec<(Vec<u8>, Vec<u8>, usize)> = vectors::d1()
        .into_iter()
        .map(|v| (v.block, dict_bytes(v.dict), v.raw_len))
        .collect();
    let mut c = Compressor::with_isa(Isa::Scalar).unwrap();
    for (_, bytes, ed) in enc_dicts() {
        for kind in KINDS {
            for n in [33usize, 1000, 4096] {
                let b = encode(&mut c, &gen(kind, 1, n), ed.as_ref()).unwrap();
                bases.push((b, bytes.clone(), n));
            }
        }
    }
    let mut scalar = Decoders::new(Isa::Scalar);
    let mut others: Vec<Decoders> = all
        .iter()
        .filter(|&&i| i != Isa::Scalar)
        .map(|&i| Decoders::new(i))
        .collect();
    for (k, (b, dict, n)) in bases.iter().enumerate() {
        let want = scalar.run(b, dict, *n, false, &format!("base {k} scalar"));
        for d in others.iter_mut() {
            let mut got = d.run(b, dict, *n, false, &format!("base {k} {:?}", d.isa));
            // The one-call entries run only on the scalar pass.
            got.retain(|(e, _)| want.iter().any(|(w, _)| w == e));
            let w: Results = want
                .iter()
                .filter(|(e, _)| got.iter().any(|(g, _)| g == e))
                .cloned()
                .collect();
            same_results(&w, &got, &format!("valid base {k}"));
        }
    }
    let mut r = Rng::new(0xD1FF);
    for i in 0..30u64 {
        let dict = dict_bytes(["none", "small", "synth64k"][(i % 3) as usize]);
        let n = [4096usize, 65_536][(i % 2) as usize];
        let narrow = dict.is_empty() && n == 4096 && i % 4 == 0;
        let (b, _) = random_block(&mut r, &dict, n, narrow);
        bases.push((b, dict, n));
    }
    for seed in seeds(800) {
        let mut r = Rng::new(seed ^ 0xD1F2);
        let k = r.below(bases.len() as u64) as usize;
        let (b, dict, n) = &bases[k];
        let m = mutate(&mut r, b);
        let want = scalar.run(&m, dict, *n, false, &format!("seed {seed} scalar"));
        for d in others.iter_mut() {
            let ctx = format!(
                "seed {seed} mutant of base {k} ({:?}); replay with SIMDLZ_SEED={seed}",
                d.isa
            );
            let got = d.run(&m, dict, *n, false, &ctx);
            let w: Results = want
                .iter()
                .filter(|(e, _)| got.iter().any(|(g, _)| g == e))
                .cloned()
                .collect();
            same_results(&w, &got, &ctx);
        }
    }
}

#[cfg(simdlz_internal)]
mod internal {
    use super::*;
    use simdlz::__internal::{self as int, KernelSet};
    use simdlz::Level;

    #[test]
    fn kernel_sets_are_scalar_first_and_include_scalar_w32() {
        let ks = int::kernel_sets();
        assert_eq!(ks.first(), Some(&KernelSet::Isa(Isa::Scalar)));
        assert!(ks.contains(&KernelSet::ScalarW32));
        for isa in isas() {
            assert!(
                ks.contains(&KernelSet::Isa(isa)),
                "{isa:?} missing from kernel_sets()"
            );
        }
        for isa in ALL_ISAS.into_iter().filter(|i| !i.is_available()) {
            assert!(!ks.contains(&KernelSet::Isa(isa)));
            assert_eq!(
                int::compressor(KernelSet::Isa(isa)).err(),
                Some(simdlz::Error::IsaUnavailable(isa))
            );
        }
    }

    #[test]
    fn selftest_passes_on_every_kernel_set() {
        for k in int::kernel_sets() {
            let n = int::selftest(k).unwrap_or_else(|e| panic!("{k:?}: self-test: {e}"));
            assert!(n > 0, "{k:?}: self-test checked nothing");
        }
    }

    #[test]
    fn scalar_w32_encode_and_decode_match_scalar() {
        let dicts = enc_dicts();
        let mut s = int::compressor(KernelSet::Isa(Isa::Scalar)).unwrap();
        let mut w = int::compressor(KernelSet::ScalarW32).unwrap();
        let mut sd = int::decompressor(KernelSet::Isa(Isa::Scalar)).unwrap();
        let mut wd = int::decompressor(KernelSet::ScalarW32).unwrap();
        for kind in KINDS {
            for n in [1usize, 31, 32, 33, 64, 4096, 65_536] {
                let src = gen(kind, 21, n);
                for (name, bytes, ed) in &dicts {
                    let a = encode(&mut s, &src, ed.as_ref()).unwrap();
                    let b = encode(&mut w, &src, ed.as_ref()).unwrap();
                    assert!(a == b, "{kind}-{n} {name}: scalar_w32 encoder bytes differ");
                    let d = simdlz::Dict::new(bytes).unwrap();
                    let mut sdd = int::dict_decompressor(&d, KernelSet::Isa(Isa::Scalar)).unwrap();
                    let mut wdd = int::dict_decompressor(&d, KernelSet::ScalarW32).unwrap();
                    assert_eq!(wdd.decompress_block_ref(&a, n).unwrap(), &src[..]);
                    assert_eq!(sdd.decompress_block_ref(&a, n).unwrap(), &src[..]);
                    if bytes.is_empty() {
                        // Exact and decompressed_buffer_len capacities: the same bytes.
                        for cap in [n, simdlz::decompressed_buffer_len(n)] {
                            let mut o1 = vec![0u8; cap];
                            let mut o2 = vec![0u8; cap];
                            assert_eq!(sd.decompress_block_into(&a, n, &mut o1), Ok(n));
                            assert_eq!(wd.decompress_block_into(&a, n, &mut o2), Ok(n));
                            assert!(
                                o1[..n] == src[..] && o2[..n] == src[..],
                                "{kind}-{n} {name}: dst of {cap} bytes"
                            );
                        }
                    }
                }
            }
        }
        // Mutants: same result on scalar_w32 as on scalar.
        let base = encode(&mut s, &gen("json", 3, 4096), None).unwrap();
        for seed in seeds(400) {
            let mut r = Rng::new(seed ^ 0x3232);
            let m = mutate(&mut r, &base);
            for cap in [4096, simdlz::decompressed_buffer_len(4096)] {
                let mut o1 = vec![0u8; cap];
                let mut o2 = vec![0u8; cap];
                let a = sd
                    .decompress_block_into(&m, 4096, &mut o1)
                    .map(|k| o1[..k].to_vec());
                let b = wd
                    .decompress_block_into(&m, 4096, &mut o2)
                    .map(|k| o2[..k].to_vec());
                assert!(a == b, "seed {seed}, dst {cap} B: scalar_w32 decode differs from scalar; replay with SIMDLZ_SEED={seed}");
            }
        }
    }

    /// DESIGN.md §7: both index build paths per kernel set give the scalar index (same blob).
    #[test]
    fn index_builds_identical_across_kernel_sets() {
        let s = training_samples(TRAIN_SEED);
        let refs: Vec<&[u8]> = s.iter().map(|v| &v[..]).collect();
        let t = train64k();
        let f0 = int::encoder_dict(&t, Level::Default, KernelSet::Isa(Isa::Scalar))
            .unwrap()
            .to_bytes();
        let r0 = int::train_encoder_dictionary(
            &refs,
            65_535,
            Level::Default,
            KernelSet::Isa(Isa::Scalar),
        )
        .unwrap()
        .to_bytes();
        assert!(
            f0 == EncoderDict::new(&t).unwrap().to_bytes(),
            "EncoderDict::new is not the scalar freq3 index"
        );
        assert!(
            r0 == simdlz::train_encoder_dictionary(&refs, 65_535)
                .unwrap()
                .to_bytes(),
            "train_encoder_dictionary is not the scalar replay index"
        );
        assert!(
            f0 != r0,
            "freq3 and replay blobs are equal on the golden dictionary"
        );
        for k in int::kernel_sets() {
            assert!(
                int::encoder_dict(&t, Level::Default, k).unwrap().to_bytes() == f0,
                "{k:?}: freq3 index differs from scalar"
            );
            assert!(
                int::train_encoder_dictionary(&refs, 65_535, Level::Default, k)
                    .unwrap()
                    .to_bytes()
                    == r0,
                "{k:?}: replay index differs from scalar"
            );
        }
    }
}
