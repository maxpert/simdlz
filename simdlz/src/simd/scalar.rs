//! Scalar primitives: the reference semantics of every [`Simd`] method.

use super::{kernels_of, GroupLengths, Kernels, Simd, MASKS32, MATCH_BASE, REPEAT16, STRIDE32};
use crate::format::Sections;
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
    unsafe fn run4_count(p: *const u8, n: usize) -> (usize, usize) {
        // Eight positions per step in plain integer code. With a..d the little-endian words at
        // i .. i + 3, byte k of e = (a ^ b) | (b ^ c) | (c ^ d) is zero iff position i + k is a
        // run; ((e & 0x7F..) + 0x7F..) | e sets the high bit of exactly the non-zero bytes (no
        // carry crosses a byte), and one multiply sums the zero bytes.
        const LO7: u64 = 0x7F7F_7F7F_7F7F_7F7F;
        const HI: u64 = 0x8080_8080_8080_8080;
        const ONES: u64 = 0x0101_0101_0101_0101;
        let rd = |i: usize| -> u64 {
            // SAFETY: the caller guarantees n readable bytes at p; every call has i + 8 <= n.
            u64::from_le(unsafe { core::ptr::read_unaligned(p.add(i) as *const u64) })
        };
        let (mut q, mut i) = (0usize, 0usize);
        // Each step reads p[i .. i + 11], i + 11 <= n; it ends with i + 3 <= n (or i = 0).
        while i + 11 <= n {
            let (a, b, c, d) = (rd(i), rd(i + 1), rd(i + 2), rd(i + 3));
            let e = (a ^ b) | (b ^ c) | (c ^ d);
            let z = !(((e & LO7) + LO7) | e) & HI;
            q += ((z >> 7).wrapping_mul(ONES) >> 56) as usize;
            i += 8;
        }
        (q, i)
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
    unsafe fn repeat16(dst: *mut u8, off: usize) {
        // SAFETY: the caller guarantees 16 readable bytes at dst - max(off, 16) and 16 writable at
        // dst; the read completes before the store. off.min(16) is a row, its values are below 16.
        unsafe {
            let s = core::ptr::read_unaligned(dst.sub(off.max(16)) as *const [u8; 16]);
            let m = &REPEAT16.0[off.min(16)];
            let mut b = [0u8; 16];
            for (b, &i) in b.iter_mut().zip(m) {
                *b = s[i as usize & 15];
            }
            core::ptr::write_unaligned(dst as *mut [u8; 16], b);
        }
    }
    #[inline(always)]
    unsafe fn group_lengths(
        t: *const u8,
        stride: usize,
        n: usize,
        ext: *const u8,
        end: *const u8,
        out: *mut u64,
    ) -> GroupLengths {
        let (mut t, mut ext, mut i) = (t, ext, 0);
        let (mut lits, mut matches) = (0u64, 0u64);
        while i < n && ext <= end {
            // SAFETY: 4 readable bytes at every token address.
            let x = u32::from_le(unsafe { core::ptr::read_unaligned(t as *const u32) }) as u64;
            // One nibble per byte: ll0, ml0, ll1, ml1, ...
            let x = (x | x << 16) & 0x0000_FFFF_0000_FFFF;
            let x = (x | x << 8) & 0x00FF_00FF_00FF_00FF;
            let x = (x >> 4 & 0x000F_000F_000F_000F) | (x << 8 & 0x0F00_0F00_0F00_0F00);
            // The top bit of each byte that is 15; no carry leaves a byte.
            let mut m = (x + 0x7171_7171_7171_7171) & 0x8080_8080_8080_8080;
            let (mut r, mut any, mut used) = (x + MATCH_BASE, 0u8, 0usize);
            while m != 0 {
                // SAFETY: 8 readable bytes at ext <= end, and m has at most 8 bits set.
                let b = unsafe { *ext.add(used) };
                any |= b;
                // At most 15 + 5 + 127 in a byte, unless b is 0x80 or more: r is then dropped.
                r = r.wrapping_add((b as u64) << (m.trailing_zeros() - 7));
                used += 1;
                m &= m - 1;
            }
            if any >= 0x80 {
                break;
            }
            lits += (r & 0x00FF_00FF_00FF_00FF).wrapping_mul(0x0001_0001_0001_0001) >> 48;
            matches += (r >> 8 & 0x00FF_00FF_00FF_00FF).wrapping_mul(0x0001_0001_0001_0001) >> 48;
            // SAFETY: i < n words writable at out; the cursor moves over readable bytes, and the
            // token address by one of the caller's n groups.
            unsafe {
                *out.add(i) = r;
                ext = ext.add(used);
                t = t.add(stride);
            }
            i += 1;
        }
        GroupLengths {
            groups: i,
            ext,
            lits: lits as usize,
            matches: matches as usize,
        }
    }
    #[inline(always)]
    unsafe fn seqs_plain<const W: u8>(
        s: &Sections<'_>,
        dst: *mut u8,
        cap: usize,
        n: usize,
    ) -> Result<(), Error> {
        // SAFETY: forwarded caller contract.
        unsafe { e::seqs_plain::<W>(s, dst, cap, n) }
    }
    #[inline(always)]
    unsafe fn seqs_dict<const W: u8>(
        s: &Sections<'_>,
        dst: *mut u8,
        dn: usize,
        n: usize,
    ) -> Result<(), Error> {
        // SAFETY: forwarded caller contract.
        unsafe { e::seqs_dict::<W>(s, dst, dn, n) }
    }
}

/// Test-only: the AVX2 level's control flow in scalar code (32-byte match compares, a 32-wide
/// RLE prefilter chunk handed on to a 16-wide one), so the generic code paths AVX2 selects are
/// differential-tested on machines without AVX2. Same semantics as [`Scalar`].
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
    const CMP_W: usize = 32;
    // As Avx2.
    const DEC_OFF_LOADS: bool = true;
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
    unsafe fn repeat16(dst: *mut u8, off: usize) {
        // SAFETY: forwarded caller contract.
        unsafe { Scalar::repeat16(dst, off) }
    }
    #[inline(always)]
    unsafe fn group_lengths(
        t: *const u8,
        stride: usize,
        n: usize,
        ext: *const u8,
        end: *const u8,
        out: *mut u64,
    ) -> GroupLengths {
        // SAFETY: forwarded caller contract.
        unsafe { Scalar::group_lengths(t, stride, n, ext, end, out) }
    }
    #[inline(always)]
    unsafe fn seqs_plain<const W: u8>(
        s: &Sections<'_>,
        dst: *mut u8,
        cap: usize,
        n: usize,
    ) -> Result<(), Error> {
        // SAFETY: forwarded caller contract.
        unsafe { w32::seqs_plain::<W>(s, dst, cap, n) }
    }
    #[inline(always)]
    unsafe fn seqs_dict<const W: u8>(
        s: &Sections<'_>,
        dst: *mut u8,
        dn: usize,
        n: usize,
    ) -> Result<(), Error> {
        // SAFETY: forwarded caller contract.
        unsafe { w32::seqs_dict::<W>(s, dst, dn, n) }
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
