//! Blocks that claim more than there is between a buffer and the end of a 32-bit address space, so
//! that an address plus the claimed length wraps.
//!
//! Only Miri hands out such addresses on request. Each test uses up the address space, so run them
//! one at a time, in release (the wrap is an overflow panic in a debug build):
//!
//! ```sh
//! cargo +nightly miri test --release -p simdlz --test address_space \
//!     --target i686-unknown-linux-gnu too_much_output
//! ```
//!
//! Positions in the output and in the block should be compared as distances, not as addresses.
#![cfg(all(miri, target_pointer_width = "32"))]

mod common;

use common::format::Parts;
use common::hostile::long_literals;
use simdlz::Decompressor;

/// `len` zero bytes that start less than `near` bytes before the end of the address space, and the
/// allocations that push them there.
fn near_end(len: usize, near: u64) -> (Vec<u8>, Vec<Vec<u8>>) {
    let mut keep: Vec<Vec<u8>> = Vec::with_capacity(16);
    loop {
        let v = vec![0u8; len];
        let left = (1u64 << 32) - v.as_ptr() as usize as u64;
        if left < near {
            return (v, keep);
        }
        keep.push(v);
        let skip = left.saturating_sub(near - 2 * len as u64);
        keep.push(Vec::with_capacity(skip.min(0x7FFF_0000) as usize));
    }
}

/// Decodes `src`, which must be refused, and ends the process: Miri gives every variable a new
/// address, and too few are left for the test harness to go on.
fn refused(d: &mut Decompressor, src: &[u8], dst: &mut [u8]) -> ! {
    let r = d.decompress_block_into(src, dst.len(), dst);
    std::process::exit(if r.is_err() { 0 } else { 1 });
}

/// 64,032 bytes from 2,001 ops, for a destination of 2,560.
#[test]
fn too_much_output() {
    let mut toks = vec![230; 2001];
    // 32 literals, 32 bytes at a new offset, and repeats of them.
    toks[..2].copy_from_slice(&[238, 27]);
    let b = Parts {
        narrow: true,
        n_ops: 2001,
        lits: vec![b'x'; 32],
        offs: vec![32],
        toks,
        spare: 0,
    };
    let mut d = Decompressor::new();
    let (mut dst, _keep) = near_end(2560, 60_000);
    refused(&mut d, &b.assemble(), &mut dst);
}

/// 62,400 literals, from a block that ends after 1,318 bytes. The output would fit.
#[test]
fn too_many_literals() {
    let b = long_literals(1300, 16);
    let mut d = Decompressor::new();
    let mut dst = vec![0u8; 65_536];
    let (mut src, _keep) = near_end(b.len(), 62_000);
    src.copy_from_slice(&b);
    refused(&mut d, &src, &mut dst);
}
