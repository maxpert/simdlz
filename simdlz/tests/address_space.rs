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
//! The unit tests in `src/dec/mod.rs` check the same limits on every target.
#![cfg(all(miri, target_pointer_width = "32"))]

mod common;

use common::format::{put_varint, seal};
use simdlz::{Decompressor, Error};

/// A block without a dictionary: 16 literals, `extras`, then `n_seq` sequences at offset 16. The
/// first group has the tokens `first`, the others four times `token`.
fn block(n_seq: usize, first: [u8; 4], token: u8, extras: &[u8]) -> Vec<u8> {
    let mut b = vec![0x81u8, 0];
    b.extend((n_seq as u32 | 16 << 14).to_le_bytes());
    b.extend([b'x'; 16]);
    b.extend(extras);
    for g in 0..n_seq / 4 {
        b.extend(if g == 0 { first } else { [token; 4] });
        b.extend([15u8; 4]);
    }
    seal(&mut b);
    b
}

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
    std::process::exit(if r == Err(Error::Corrupt) { 0 } else { 1 });
}

/// 74,692 bytes of matches behind the first group, which leaves 329 bytes of a destination of
/// 2,560. The first match is long, as one long copy takes Miri fewer addresses than many short ones.
#[test]
fn too_much_output() {
    let mut extras = vec![1];
    put_varint(&mut extras, 2180);
    extras.extend([127; 508]);
    let b = block(512, [0xFF, 0, 0, 0], 0x0F, &extras);
    let mut d = Decompressor::new();
    let (mut dst, _keep) = near_end(2560, 75_000);
    refused(&mut d, &b, &mut dst);
}

/// 63,048 literals, from a block that ends after 1,354 bytes. The output would fit.
#[test]
fn too_many_literals() {
    let b = block(444, [0xF0; 4], 0xF0, &[127; 444]);
    let mut d = Decompressor::new();
    let mut dst = vec![0u8; 65_536];
    let (mut src, _keep) = near_end(b.len(), 62_000);
    src.copy_from_slice(&b);
    refused(&mut d, &src, &mut dst);
}
