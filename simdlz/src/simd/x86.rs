//! x86-64 primitives: SSE4.2 (x86-64-v2) and AVX2 (x86-64-v3).
//!
//! The SSE4.2 level uses SSE2 compares and moves, SSE2 `sad`, SSSE3 `pshufb` and POPCNT.
//! AVX2 widens the match compare (32 B), the 32 B copy and the RLE prefilter; the rest is the
//! SSE4.2 code (VEX-encoded inside the AVX2 entry points).

use core::arch::x86_64::*;

use super::{
    kernels_of, GroupLengths, Kernels, Simd, MASKS32, MATCH_BASE, REPEAT16, SPREAD, STRIDE32,
};
use crate::format::Sections;
use crate::{Error, Isa};

pub(crate) fn has_sse42() -> bool {
    is_x86_feature_detected!("sse4.2") && is_x86_feature_detected!("popcnt")
}

pub(crate) fn has_avx2() -> bool {
    has_sse42()
        && is_x86_feature_detected!("avx2")
        && is_x86_feature_detected!("bmi1")
        && is_x86_feature_detected!("bmi2")
        && is_x86_feature_detected!("lzcnt")
}

#[derive(Clone, Copy)]
pub(crate) struct Sse42;
#[derive(Clone, Copy)]
pub(crate) struct Avx2;

mod sse42 {
    use super::Sse42;
    crate::simd::level_entries!(Sse42, "sse4.2,popcnt");
}
mod avx2 {
    use super::Avx2;
    crate::simd::level_entries!(Avx2, "avx2,bmi1,bmi2,lzcnt,popcnt");
}

pub(crate) static SSE42: Kernels = kernels_of!(Isa::Sse42, sse42);
pub(crate) static AVX2: Kernels = kernels_of!(Isa::Avx2, avx2);

impl Simd for Sse42 {
    const CMP_W: usize = 16;
    // The word of four offsets costs a register across the group, and extracting offsets 1..3
    // from it takes 2-3 instructions each against one load.
    const DEC_OFF_LOADS: bool = true;
    #[inline(always)]
    unsafe fn mismatch_w(a: *const u8, b: *const u8) -> usize {
        // SAFETY: the caller guarantees 16 readable bytes at a and b; loadu has no alignment
        // requirement; SSE2 is baseline on x86-64.
        let eq = unsafe {
            _mm_movemask_epi8(_mm_cmpeq_epi8(
                _mm_loadu_si128(a.cast()),
                _mm_loadu_si128(b.cast()),
            ))
        } as u32;
        if eq == 0xFFFF {
            16
        } else {
            (!eq).trailing_zeros() as usize
        }
    }
    #[inline(always)]
    unsafe fn copy16(d: *mut u8, s: *const u8) {
        // SAFETY: caller guarantees 16 readable bytes at s, 16 writable at d.
        unsafe { _mm_storeu_si128(d.cast(), _mm_loadu_si128(s.cast())) }
    }
    #[inline(always)]
    unsafe fn copy32(d: *mut u8, s: *const u8) {
        // SAFETY: caller guarantees 32 readable at s, 32 writable at d; both loads first.
        unsafe {
            let a = _mm_loadu_si128(s.cast());
            let b = _mm_loadu_si128(s.add(16).cast());
            _mm_storeu_si128(d.cast(), a);
            _mm_storeu_si128(d.add(16).cast(), b);
        }
    }
    #[inline(always)]
    unsafe fn fill16(d: *mut u8, v: u8) {
        // SAFETY: caller guarantees 16 writable bytes at d.
        unsafe { _mm_storeu_si128(d.cast(), _mm_set1_epi8(v as i8)) }
    }
    #[inline(always)]
    unsafe fn run4_count(p: *const u8, n: usize) -> (usize, usize) {
        let mut q = 0usize;
        let mut i = 0usize;
        // SAFETY: each iteration reads p[i .. i + 19] with i + 19 <= n.
        unsafe {
            let z = _mm_setzero_si128();
            let mut acc = z;
            let mut chunks = 0;
            let hsum = |acc: __m128i| -> usize {
                let s = _mm_sad_epu8(acc, z);
                (_mm_cvtsi128_si64(s) + _mm_cvtsi128_si64(_mm_unpackhi_epi64(s, s))) as usize
            };
            while i + 19 <= n {
                let a = _mm_loadu_si128(p.add(i).cast());
                let b = _mm_loadu_si128(p.add(i + 1).cast());
                let c = _mm_loadu_si128(p.add(i + 2).cast());
                let d = _mm_loadu_si128(p.add(i + 3).cast());
                let e = _mm_and_si128(
                    _mm_and_si128(_mm_cmpeq_epi8(a, b), _mm_cmpeq_epi8(b, c)),
                    _mm_cmpeq_epi8(c, d),
                );
                acc = _mm_sub_epi8(acc, e); // +1 per hit lane
                i += 16;
                chunks += 1;
                if chunks == 255 {
                    q += hsum(acc);
                    acc = z;
                    chunks = 0;
                }
            }
            q += hsum(acc);
        }
        (q, i)
    }
    #[inline(always)]
    unsafe fn overlap_short(dst: *mut u8, off: usize, ml: usize) {
        // SAFETY: caller guarantees 32 readable bytes at dst - off and the stores writable.
        unsafe {
            let (lo, hi) = pattern32_sse(dst, off);
            _mm_storeu_si128(dst.cast(), lo);
            if ml > 16 {
                _mm_storeu_si128(dst.add(16).cast(), hi);
            }
        }
    }
    #[inline(always)]
    unsafe fn overlap_run32(dst: *mut u8, off: usize, ml: usize) {
        // SAFETY: as overlap_short; stores end below dst + roundup(ml, st) + 32.
        unsafe {
            let st = *STRIDE32.as_ptr().add(off) as usize;
            let (lo, hi) = pattern32_sse(dst, off);
            let mut c = 0;
            loop {
                _mm_storeu_si128(dst.add(c).cast(), lo);
                _mm_storeu_si128(dst.add(c + 16).cast(), hi);
                c += st;
                if c >= ml {
                    break;
                }
            }
        }
    }
    #[inline(always)]
    unsafe fn repeat16(dst: *mut u8, off: usize) {
        // SAFETY: the caller guarantees 16 readable bytes at dst - max(off, 16) and 16 writable at
        // dst; REPEAT16 has rows 0..=16 of 16 bytes and is 16-byte aligned.
        unsafe {
            let s = _mm_loadu_si128(dst.sub(off.max(16)).cast());
            let m = _mm_load_si128(REPEAT16.0.as_ptr().add(off.min(16)).cast());
            _mm_storeu_si128(dst.cast(), _mm_shuffle_epi8(s, m));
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
        // SAFETY: 4 readable bytes at each token address, 8 at ext <= end, n writable words at
        // out (caller contract). SPREAD has 256 rows of 8 bytes and m is a byte. The cursor moves
        // over bytes just read, and the token address by one group.
        unsafe {
            let fifteen = _mm_set1_epi8(15);
            let base = _mm_set1_epi64x(MATCH_BASE as i64);
            let low = _mm_set1_epi16(0xFF);
            // Sums per 16-bit lane, at most 128 * (15 + 127 + 5). Lanes 4..8 are not used.
            let (mut lits, mut matches) = (_mm_setzero_si128(), _mm_setzero_si128());
            while i < n && ext <= end {
                let v = _mm_cvtsi32_si128(core::ptr::read_unaligned(t as *const i32));
                let x = _mm_unpacklo_epi8(
                    _mm_and_si128(_mm_srli_epi16::<4>(v), fifteen),
                    _mm_and_si128(v, fifteen),
                );
                let m = _mm_movemask_epi8(_mm_cmpeq_epi8(x, fifteen)) as usize & 0xFF;
                let extra = _mm_shuffle_epi8(
                    _mm_loadl_epi64(ext.cast()),
                    _mm_loadl_epi64(SPREAD.0.as_ptr().add(m).cast()),
                );
                if _mm_movemask_epi8(extra) & 0xFF != 0 {
                    break;
                }
                let r = _mm_add_epi8(_mm_add_epi8(x, extra), base);
                _mm_storel_epi64(out.add(i).cast(), r);
                lits = _mm_add_epi16(lits, _mm_and_si128(r, low));
                matches = _mm_add_epi16(matches, _mm_srli_epi16::<8>(r));
                ext = ext.add(m.count_ones() as usize);
                t = t.add(stride);
                i += 1;
            }
            let sum = |v: __m128i| -> usize {
                let x = _mm_cvtsi128_si64(v) as u64;
                ((x & 0xFFFF) + (x >> 16 & 0xFFFF) + (x >> 32 & 0xFFFF) + (x >> 48)) as usize
            };
            GroupLengths {
                groups: i,
                ext,
                lits: sum(lits),
                matches: sum(matches),
            }
        }
    }
    #[inline(always)]
    unsafe fn seqs_plain<const W: u8>(
        s: &Sections<'_>,
        dst: *mut u8,
        cap: usize,
        n: usize,
    ) -> Result<(), Error> {
        // SAFETY: forwarded; only reached from Sse42 entry points, which run only when
        // has_sse42() (Kernels::for_isa).
        unsafe { sse42::seqs_plain::<W>(s, dst, cap, n) }
    }
    #[inline(always)]
    unsafe fn seqs_dict<const W: u8>(
        s: &Sections<'_>,
        dst: *mut u8,
        dn: usize,
        n: usize,
    ) -> Result<(), Error> {
        // SAFETY: forwarded; only reached from Sse42 entry points, which run only when
        // has_sse42() (Kernels::for_isa).
        unsafe { sse42::seqs_dict::<W>(s, dst, dn, n) }
    }
}

impl Simd for Avx2 {
    const CMP_W: usize = 32;
    // AVX2 uses the SSE4.2 choice and its speed has not been measured.
    const DEC_OFF_LOADS: bool = true;
    #[inline(always)]
    unsafe fn mismatch_w(a: *const u8, b: *const u8) -> usize {
        // SAFETY: the caller guarantees 32 readable bytes at a and b; only compiled into the
        // AVX2 entry points.
        let eq = unsafe {
            _mm256_movemask_epi8(_mm256_cmpeq_epi8(
                _mm256_loadu_si256(a.cast()),
                _mm256_loadu_si256(b.cast()),
            ))
        } as u32;
        if eq == u32::MAX {
            32
        } else {
            (!eq).trailing_zeros() as usize
        }
    }
    #[inline(always)]
    unsafe fn copy16(d: *mut u8, s: *const u8) {
        // SAFETY: as Sse42.
        unsafe { <Sse42 as Simd>::copy16(d, s) }
    }
    #[inline(always)]
    unsafe fn copy32(d: *mut u8, s: *const u8) {
        // SAFETY: caller guarantees 32 readable at s, 32 writable at d; one load then one store.
        unsafe { _mm256_storeu_si256(d.cast(), _mm256_loadu_si256(s.cast())) }
    }
    #[inline(always)]
    unsafe fn fill16(d: *mut u8, v: u8) {
        // SAFETY: as Sse42.
        unsafe { <Sse42 as Simd>::fill16(d, v) }
    }
    #[inline(always)]
    unsafe fn run4_count(p: *const u8, n: usize) -> (usize, usize) {
        let mut q = 0usize;
        let mut i = 0usize;
        // SAFETY: each iteration reads p[i .. i + 35] with i + 35 <= n.
        unsafe {
            let z = _mm256_setzero_si256();
            let mut acc = z;
            let mut chunks = 0;
            let hsum = |acc: __m256i| -> usize {
                let s = _mm256_sad_epu8(acc, z);
                let t = _mm_add_epi64(_mm256_castsi256_si128(s), _mm256_extracti128_si256::<1>(s));
                (_mm_cvtsi128_si64(t) + _mm_cvtsi128_si64(_mm_unpackhi_epi64(t, t))) as usize
            };
            while i + 35 <= n {
                let a = _mm256_loadu_si256(p.add(i).cast());
                let b = _mm256_loadu_si256(p.add(i + 1).cast());
                let c = _mm256_loadu_si256(p.add(i + 2).cast());
                let d = _mm256_loadu_si256(p.add(i + 3).cast());
                let e = _mm256_and_si256(
                    _mm256_and_si256(_mm256_cmpeq_epi8(a, b), _mm256_cmpeq_epi8(b, c)),
                    _mm256_cmpeq_epi8(c, d),
                );
                acc = _mm256_sub_epi8(acc, e);
                i += 32;
                chunks += 1;
                if chunks == 255 {
                    q += hsum(acc);
                    acc = z;
                    chunks = 0;
                }
            }
            q += hsum(acc);
            let (q2, i2) = <Sse42 as Simd>::run4_count(p.add(i), n - i);
            (q + q2, i + i2)
        }
    }
    #[inline(always)]
    unsafe fn overlap_short(dst: *mut u8, off: usize, ml: usize) {
        // SAFETY: as Sse42 (VEX-encoded inside the AVX2 entry points).
        unsafe { <Sse42 as Simd>::overlap_short(dst, off, ml) }
    }
    #[inline(always)]
    unsafe fn overlap_run32(dst: *mut u8, off: usize, ml: usize) {
        // SAFETY: caller guarantees 32 readable bytes at dst - off and dst .. dst + roundup(ml, st)
        // + 32 writable. The two 16-byte halves are joined into one 32-byte store.
        unsafe {
            let st = *STRIDE32.as_ptr().add(off) as usize;
            let (lo, hi) = pattern32_sse(dst, off);
            let p = _mm256_set_m128i(hi, lo);
            let mut c = 0;
            loop {
                _mm256_storeu_si256(dst.add(c).cast(), p);
                c += st;
                if c >= ml {
                    break;
                }
            }
        }
    }
    #[inline(always)]
    unsafe fn repeat16(dst: *mut u8, off: usize) {
        // SAFETY: forwarded caller contract.
        unsafe { <Sse42 as Simd>::repeat16(dst, off) }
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
        unsafe { <Sse42 as Simd>::group_lengths(t, stride, n, ext, end, out) }
    }
    #[inline(always)]
    unsafe fn seqs_plain<const W: u8>(
        s: &Sections<'_>,
        dst: *mut u8,
        cap: usize,
        n: usize,
    ) -> Result<(), Error> {
        // SAFETY: forwarded; only reached from AVX2 entry points (has_avx2()).
        unsafe { avx2::seqs_plain::<W>(s, dst, cap, n) }
    }
    #[inline(always)]
    unsafe fn seqs_dict<const W: u8>(
        s: &Sections<'_>,
        dst: *mut u8,
        dn: usize,
        n: usize,
    ) -> Result<(), Error> {
        // SAFETY: forwarded; only reached from AVX2 entry points (has_avx2()).
        unsafe { avx2::seqs_dict::<W>(s, dst, dn, n) }
    }
}

/// The 32-byte overlap pattern `p[i] = *(dst - off + i % off)` (off 2..=31) as two halves.
/// Low half: `pshufb` of the first 16 source bytes (indices < 16). High half: indices up to 30,
/// so two `pshufb`s: on the first 16 bytes with `idx +sat 0x70` (indices >= 16 get bit 7 set and
/// read as zero) and on the next 16 with `idx - 16` (indices < 16 wrap to >= 0xF0, zero), OR-ed.
#[inline(always)]
unsafe fn pattern32_sse(dst: *mut u8, off: usize) -> (__m128i, __m128i) {
    // SAFETY: the caller guarantees 32 readable bytes at dst - off; MASKS32 rows are 32-byte
    // aligned (repr(align(32))) so the aligned loads are valid. pshufb is SSSE3, available in
    // every entry point that monomorphises Sse42 or Avx2.
    unsafe {
        let s = dst.sub(off);
        let s0 = _mm_loadu_si128(s.cast());
        let s1 = _mm_loadu_si128(s.add(16).cast());
        let m = MASKS32.0.as_ptr().add(off) as *const u8;
        let m0 = _mm_load_si128(m.cast());
        let m1 = _mm_load_si128(m.add(16).cast());
        let lo = _mm_shuffle_epi8(s0, m0);
        let a = _mm_shuffle_epi8(s0, _mm_adds_epu8(m1, _mm_set1_epi8(0x70)));
        let b = _mm_shuffle_epi8(s1, _mm_sub_epi8(m1, _mm_set1_epi8(16)));
        (lo, _mm_or_si128(a, b))
    }
}
