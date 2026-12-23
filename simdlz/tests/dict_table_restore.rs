//! A block of up to 1 KiB with a dictionary writes its positions into a table that the compressor
//! keeps, and restores that table at the end (DESIGN.md §11). Whatever a compressor did before, it
//! must write the block that a new one writes: after blocks of any size, with other dictionaries or
//! none, blocks that are stored raw, and destinations that are too small.
//!
//! With debug assertions, the encoder also compares the table with the index before each such block.
//!
//! Under Miri (a few blocks, one instruction set):
//!
//! ```sh
//! cargo +nightly miri test -p simdlz --test dict_table_restore
//! ```

mod common;

use common::api::isas;
use common::inputs::{gen, Rng, KINDS};
use simdlz::{Compressor, EncoderDict, Error, Isa};

/// A piece of the dictionary with a few bytes changed, or generated data.
fn block(r: &mut Rng, dict: &[u8], n: usize) -> Vec<u8> {
    let kind = KINDS[r.below(KINDS.len() as u64) as usize];
    let mut v = gen(kind, r.next_u64(), n);
    if r.below(2) == 0 {
        let len = n.min(dict.len());
        let from = r.range(0, dict.len() - len);
        v[..len].copy_from_slice(&dict[from..from + len]);
        for _ in 0..r.below(8) {
            let at = r.range(0, n - 1);
            v[at] ^= 1 + r.below(255) as u8;
        }
    }
    v
}

#[test]
fn a_used_compressor_writes_what_a_new_one_writes() {
    let miri = cfg!(miri);
    let dicts: Vec<Vec<u8>> = if miri {
        vec![gen("json", 1, 600), gen("random", 2, 300)]
    } else {
        vec![
            gen("json", 1, 65_535),
            gen("random", 2, 65_535),
            gen("text", 3, 65_000),
            gen("mixed", 4, 700),
            vec![7],
        ]
    };
    let eds: Vec<EncoderDict> = dicts.iter().map(|d| EncoderDict::new(d).unwrap()).collect();
    let isas = if miri { vec![Isa::Scalar] } else { isas() };
    let (mut raw, mut too_small, mut packed) = (0, 0, 0);
    for isa in isas {
        let mut r = Rng::new(0x5E57);
        let mut used = Compressor::with_isa(isa).unwrap();
        let mut di = 0;
        for i in 0..if miri { 24 } else { 3000 } {
            // Mostly the same dictionary as before, so that a wrong entry stays.
            if r.below(16) == 0 {
                di = r.below(dicts.len() as u64) as usize;
            }
            let n = match r.below(if miri { 8 } else { 40 }) {
                0 if miri => 1100,
                0 => r.range(16_384, 65_536),
                1 if !miri => r.range(1025, 16_383),
                2 => 1024,
                3 => r.range(1, 20),
                _ => r.range(1, if miri { 200 } else { 1024 }),
            };
            let src = block(&mut r, &dicts[di], n);
            let ed = (r.below(10) != 0).then_some(&eds[di]);
            let ctx = format!("block {i} ({n} B, dictionary {di}, {isa:?})");

            let mut want = Vec::new();
            Compressor::with_isa(isa)
                .unwrap()
                .compress_block_append(&src, ed, &mut want)
                .unwrap();
            raw += (want.len() == n + 2) as u32;
            packed += (want.len() < n) as u32;
            if r.below(4) == 0 {
                let mut short = vec![0u8; r.range(0, want.len() - 1)];
                assert_eq!(
                    used.compress_block_into(&src, ed, &mut short),
                    Err(Error::OutputTooSmall),
                    "{ctx}"
                );
                too_small += 1;
            }
            // Into the destination directly, and by way of the scratch.
            let room = [want.len(), simdlz::compressed_buffer_len(n)][r.below(2) as usize];
            let mut got = vec![0u8; room];
            let k = used.compress_block_into(&src, ed, &mut got);
            assert_eq!(k, Ok(want.len()), "{ctx}");
            assert!(got[..want.len()] == want[..], "{ctx}");
        }
    }
    assert!(raw > 0 && too_small > 0 && packed > 0);
}
