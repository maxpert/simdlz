//! Scalar primitives: the reference semantics of every [`Simd`] method.

use super::{kernels_of, offsets12_by_two, Kernels, Simd};
use crate::Isa;

#[derive(Clone, Copy)]
pub(crate) struct Scalar;

mod e {
    use super::Scalar;
    crate::simd::level_entries!(Scalar);
}

pub(crate) static KERNELS: Kernels = kernels_of!(Isa::Scalar, e);

impl Simd for Scalar {
    #[inline(always)]
    unsafe fn copy16(d: *mut u8, s: *const u8) {
        // SAFETY: caller guarantees 16 readable bytes at s and 16 writable at d; the load
        // completes before the store, so overlap behaves like a vector load/store.
        unsafe {
            let t = core::ptr::read_unaligned(s as *const [u8; 16]);
            core::ptr::write_unaligned(d as *mut [u8; 16], t);
        }
    }
    #[inline(always)]
    unsafe fn copy32(d: *mut u8, s: *const u8) {
        // SAFETY: as copy16, 32 bytes.
        unsafe {
            let t = core::ptr::read_unaligned(s as *const [u8; 32]);
            core::ptr::write_unaligned(d as *mut [u8; 32], t);
        }
    }
    #[inline(always)]
    unsafe fn offsets12(end: *const u8, first: *const u8, n: usize, out: *mut u16) {
        // SAFETY: forwarded caller contract.
        unsafe { offsets12_by_two(end, first, n, out) }
    }
}

/// Test-only: the control flow of the vector levels in scalar code (12-bit offsets eight at a time,
/// from 16 bytes), so that it is tested on every machine. Same semantics as [`Scalar`].
#[cfg(simdlz_internal)]
#[derive(Clone, Copy)]
pub(crate) struct ScalarW32;

#[cfg(simdlz_internal)]
mod w32 {
    use super::ScalarW32;
    crate::simd::level_entries!(ScalarW32);
}

#[cfg(simdlz_internal)]
pub(crate) static KERNELS_W32: Kernels = kernels_of!(Isa::Scalar, w32);

#[cfg(simdlz_internal)]
impl Simd for ScalarW32 {
    #[inline(always)]
    unsafe fn copy16(d: *mut u8, s: *const u8) {
        // SAFETY: forwarded.
        unsafe { Scalar::copy16(d, s) }
    }
    #[inline(always)]
    unsafe fn copy32(d: *mut u8, s: *const u8) {
        // SAFETY: forwarded.
        unsafe { Scalar::copy32(d, s) }
    }
    #[inline(always)]
    unsafe fn offsets12(end: *const u8, first: *const u8, n: usize, out: *mut u16) {
        let (mut end, mut out, mut left) = (end, out, n);
        // SAFETY: each step reads 16 bytes, if they are behind `first`, and writes 8 values, of which
        // at least one was asked for.
        unsafe {
            while left > 0 && end.offset_from(first) >= 16 {
                let v = core::ptr::read_unaligned(end.sub(16) as *const [u8; 16]);
                out = out.sub(8);
                for i in 0..8 {
                    let at = 4 + 3 * (i / 2) + i % 2;
                    let x = u16::from_le_bytes([v[at], v[at + 1]]);
                    let x = if i % 2 == 1 { x >> 4 } else { x & 0xFFF };
                    out.add(i).write_unaligned(x.to_le());
                }
                end = end.sub(12);
                left = left.saturating_sub(8);
            }
            offsets12_by_two(end, first, left, out);
        }
    }
}
