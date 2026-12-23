//! The indexes of an encoder dictionary reach every part of the dictionary (DESIGN.md §7), and are the
//! same on every platform.

mod common;

use common::golden::{train64k, xxh3};
use common::inputs::{random, training_samples, TRAIN_SEED};
use simdlz::{Compressor, EncoderDict, MAX_DICT_SIZE};

/// A dictionary in which nothing repeats, so that nothing tells the positions of a slot apart.
fn random_dict() -> Vec<u8> {
    random(20_261_222, MAX_DICT_SIZE)
}

/// Pieces of the dictionary compress to less than half their size, wherever they are from: at least
/// `min` of 100 in every eighth of the dictionary. All of them did when this was written. With the
/// newest position in each slot, few pieces from the first eighth did.
#[test]
fn pieces_of_every_region_are_found() {
    let dict = random_dict();
    let ed = EncoderDict::new(&dict).unwrap();
    let mut c = Compressor::new();
    let mut out = vec![0u8; simdlz::compressed_buffer_len(4096)];
    for (piece, min) in [(256usize, 95usize), (1024, 95), (4096, 95)] {
        let (mut found, mut all) = ([0usize; 8], [0usize; 8]);
        for at in (0..=dict.len() - piece).step_by(97) {
            let src = &dict[at..at + piece];
            let n = c.compress_block_into(src, Some(&ed), &mut out).unwrap();
            let region = at * 8 / dict.len();
            all[region] += 1;
            found[region] += (n < piece / 2) as usize;
        }
        let share: Vec<usize> = (0..8).map(|i| found[i] * 100 / all[i].max(1)).collect();
        for (i, &s) in share.iter().enumerate() {
            assert!(all[i] == 0 || s >= min, "{piece} B, eighth {i}: {share:?}");
        }
    }
}

/// The digest of the saved dictionary, which holds both indexes: recorded, so that every platform is
/// compared with the same values.
#[test]
fn indexes_are_the_same_on_every_platform() {
    let s = training_samples(TRAIN_SEED);
    let refs: Vec<&[u8]> = s.iter().map(|v| &v[..]).collect();
    let digest =
        |ed: Result<EncoderDict, simdlz::Error>| format!("{:016x}", xxh3(&ed.unwrap().to_bytes()));
    let got = [
        digest(EncoderDict::new(&random_dict())),
        digest(EncoderDict::new(&train64k())),
        digest(simdlz::train_encoder_dictionary(&refs, MAX_DICT_SIZE)),
    ];
    assert_eq!(
        got,
        ["799733f630e08aef", "f8bb6336bf124a4a", "06adaf9894b6e43d",]
    );
}
