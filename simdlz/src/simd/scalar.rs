//! Scalar primitives: the reference semantics of every [`Simd`] method.

use super::{kernels_of, Kernels, Simd, MASKS32, STRIDE32};
use crate::dec::Spl;
use crate::{Error, Isa};

#[derive(Clone, Copy)]
pub(crate) struct Scalar;

mod e {
    use super::Scalar;
    crate::simd::level_entries!(Scalar);
}

pub(crate) static KERNELS: Kernels = kernels_of!(Isa::Scalar, e);

impl Simd for Scalar {
    const CMP_W: usize = 16;
    #[inline(always)]
    unsafe fn mismatch_w(a: *const u8, b: *const u8) -> usize {
        // SAFETY: the caller guarantees 16 readable bytes at a and b.
        let (x0, x1) = unsafe {
            (
                core::ptr::read_unaligned(a as *const u64)
                    ^ core::ptr::read_unaligned(b as *const u64),
                core::ptr::read_unaligned(a.add(8) as *const u64)
                    ^ core::ptr::read_unaligned(b.add(8) as *const u64),
            )
        };
        let x0 = u64::from_le(x0);
        let x1 = u64::from_le(x1);
        if x0 != 0 {
            (x0.trailing_zeros() >> 3) as usize
        } else if x1 != 0 {
            8 + (x1.trailing_zeros() >> 3) as usize
        } else {
            16
        }
    }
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
    unsafe fn fill16(d: *mut u8, v: u8) {
        // SAFETY: caller guarantees 16 writable bytes at d.
        unsafe { core::ptr::write_unaligned(d as *mut [u8; 16], [v; 16]) }
    }
    #[inline(always)]
    unsafe fn narrow_u16(dst: *mut u8, src: *const u16, n: usize) {
        for i in 0..n {
            // SAFETY: caller guarantees n elements at src and n bytes at dst.
            unsafe { *dst.add(i) = *src.add(i) as u8 };
        }
    }
    #[inline(always)]
    unsafe fn run4_count(_p: *const u8, _n: usize) -> (usize, usize) {
        (0, 0)
    }
    #[inline(always)]
    unsafe fn overlap_short(dst: *mut u8, off: usize, ml: usize) {
        // SAFETY: the caller guarantees dst - off .. dst - off + 32 readable and dst .. dst + 32
        // writable (dst + 16 when ml <= 16).
        unsafe {
            let p = pattern32(dst, off);
            if ml > 16 {
                core::ptr::write_unaligned(dst as *mut [u8; 32], p);
            } else {
                core::ptr::write_unaligned(
                    dst as *mut [u8; 16],
                    core::ptr::read_unaligned(p.as_ptr() as *const [u8; 16]),
                );
            }
        }
    }
    #[inline(always)]
    unsafe fn overlap_run32(dst: *mut u8, off: usize, ml: usize) {
        let st = STRIDE32[off] as usize;
        // SAFETY: the caller guarantees the read range and dst .. dst + roundup(ml, st) + 32
        // writable.
        unsafe {
            let p = pattern32(dst, off);
            let mut k = 0;
            loop {
                core::ptr::write_unaligned(dst.add(k) as *mut [u8; 32], p);
                k += st;
                if k >= ml {
                    break;
                }
            }
        }
    }
    #[inline(always)]
    unsafe fn spl<const DICT: bool, const OFF8: bool, const MODE: u8>(
        s: &Spl<'_>,
        dst: *mut u8,
        cap: usize,
        dn: usize,
        n: usize,
    ) -> Result<usize, Error> {
        // SAFETY: forwarded caller contract.
        unsafe { e::spl::<DICT, OFF8, MODE>(s, dst, cap, dn, n) }
    }
}

/// Test-only: the AVX2 level's control flow in scalar code (32-byte match compares, a 32-wide
/// RLE prefilter chunk handed on to a 16-wide one), so the generic code paths AVX2 selects are
/// differential-tested on machines without AVX2. Same semantics as [`Scalar`].
#[cfg(feature = "internal-test")]
#[derive(Clone, Copy)]
pub(crate) struct ScalarW32;

#[cfg(feature = "internal-test")]
mod w32 {
    use super::ScalarW32;
    crate::simd::level_entries!(ScalarW32);
}

#[cfg(feature = "internal-test")]
pub(crate) static KERNELS_W32: Kernels = kernels_of!(Isa::Scalar, w32);

#[cfg(feature = "internal-test")]
impl Simd for ScalarW32 {
    const CMP_W: usize = 32;
    #[inline(always)]
    unsafe fn mismatch_w(a: *const u8, b: *const u8) -> usize {
        // SAFETY: the caller guarantees 32 readable bytes at a and b.
        unsafe {
            let m = Scalar::mismatch_w(a, b);
            if m < 16 {
                m
            } else {
                16 + Scalar::mismatch_w(a.add(16), b.add(16))
            }
        }
    }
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
    unsafe fn fill16(d: *mut u8, v: u8) {
        // SAFETY: forwarded.
        unsafe { Scalar::fill16(d, v) }
    }
    #[inline(always)]
    unsafe fn narrow_u16(dst: *mut u8, src: *const u16, n: usize) {
        // SAFETY: forwarded.
        unsafe { Scalar::narrow_u16(dst, src, n) }
    }
    #[inline(always)]
    unsafe fn run4_count(p: *const u8, n: usize) -> (usize, usize) {
        // 32-wide chunks while i + 35 <= n, then 16-wide while i + 19 <= n (as AVX2 then SSE).
        let mut i = 0;
        let mut q = 0;
        let run = |j: usize| -> bool {
            // SAFETY: j + 3 < n (loop bounds below).
            unsafe {
                *p.add(j) == *p.add(j + 1)
                    && *p.add(j + 1) == *p.add(j + 2)
                    && *p.add(j + 2) == *p.add(j + 3)
            }
        };
        while i + 35 <= n {
            q += (i..i + 32).filter(|&j| run(j)).count();
            i += 32;
        }
        while i + 19 <= n {
            q += (i..i + 16).filter(|&j| run(j)).count();
            i += 16;
        }
        (q, i)
    }
    #[inline(always)]
    unsafe fn overlap_short(dst: *mut u8, off: usize, ml: usize) {
        // SAFETY: forwarded.
        unsafe { Scalar::overlap_short(dst, off, ml) }
    }
    #[inline(always)]
    unsafe fn overlap_run32(dst: *mut u8, off: usize, ml: usize) {
        // SAFETY: forwarded.
        unsafe { Scalar::overlap_run32(dst, off, ml) }
    }
    #[inline(always)]
    unsafe fn spl<const DICT: bool, const OFF8: bool, const MODE: u8>(
        s: &Spl<'_>,
        dst: *mut u8,
        cap: usize,
        dn: usize,
        n: usize,
    ) -> Result<usize, Error> {
        // SAFETY: forwarded caller contract.
        unsafe { w32::spl::<DICT, OFF8, MODE>(s, dst, cap, dn, n) }
    }
}

/// The 32-byte overlap pattern: `p[i] = *(dst - off + i % off)`.
#[inline(always)]
unsafe fn pattern32(dst: *mut u8, off: usize) -> [u8; 32] {
    // SAFETY: the caller guarantees 32 readable bytes at dst - off.
    let src: [u8; 32] = unsafe { core::ptr::read_unaligned(dst.sub(off) as *const [u8; 32]) };
    let m = &MASKS32.0[off];
    let mut p = [0u8; 32];
    for i in 0..32 {
        p[i] = src[m[i] as usize];
    }
    p
}
