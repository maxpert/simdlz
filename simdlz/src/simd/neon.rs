//! AArch64 NEON primitives.

use core::arch::aarch64::*;

use super::{kernels_of, offsets12_by_two, Kernels, Simd};
use crate::Isa;

#[derive(Clone, Copy)]
pub(crate) struct Neon;

// NEON is baseline on AArch64: no target_feature attribute needed.
mod e {
    use super::Neon;
    crate::simd::level_entries!(Neon);
}

pub(crate) static KERNELS: Kernels = kernels_of!(Isa::Neon, e);

impl Simd for Neon {
    #[inline(always)]
    unsafe fn copy16(d: *mut u8, s: *const u8) {
        // SAFETY: caller guarantees 16 readable bytes at s, 16 writable at d.
        unsafe { vst1q_u8(d, vld1q_u8(s)) }
    }
    #[inline(always)]
    unsafe fn copy32(d: *mut u8, s: *const u8) {
        // SAFETY: caller guarantees 32 readable bytes at s, 32 writable at d; both loads first.
        unsafe {
            let a = vld1q_u8(s);
            let b = vld1q_u8(s.add(16));
            vst1q_u8(d, a);
            vst1q_u8(d.add(16), b);
        }
    }
    #[inline(always)]
    unsafe fn offsets12(end: *const u8, first: *const u8, n: usize, out: *mut u16) {
        let (mut end, mut out, mut left) = (end, out, n);
        // SAFETY: each step reads 16 bytes, if they are behind `first`, and writes 8 values, of which
        // at least one was asked for.
        unsafe {
            // The two bytes that hold each offset, the last offset first.
            const BYTES: [u8; 16] = [4, 5, 5, 6, 7, 8, 8, 9, 10, 11, 11, 12, 13, 14, 14, 15];
            const SHIFT: [i16; 8] = [0, -4, 0, -4, 0, -4, 0, -4];
            let (bytes, shift) = (vld1q_u8(BYTES.as_ptr()), vld1q_s16(SHIFT.as_ptr()));
            let mask = vdupq_n_u16(0xFFF);
            while left > 0 && end.offset_from(first) >= 16 {
                let v = vreinterpretq_u16_u8(vqtbl1q_u8(vld1q_u8(end.sub(16)), bytes));
                out = out.sub(8);
                vst1q_u16(out, vandq_u16(vshlq_u16(v, shift), mask));
                end = end.sub(12);
                left = left.saturating_sub(8);
            }
            offsets12_by_two(end, first, left, out);
        }
    }
}
