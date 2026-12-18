//! Primitive-level differential test: every [`Simd`] method of a level against [`Scalar`] on
//! random and edge inputs (all mismatch positions, every pattern offset and length, offsets
//! above 255 for the narrowing, every RLE prefilter length up to 300). Runs inside the level's
//! entry point so it executes that level's instructions.

use super::scalar::Scalar;
use super::{Simd, STRIDE};

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
}

#[inline(always)]
pub(crate) unsafe fn run<S: Simd>() -> Result<u64, String> {
    let mut rng = Rng(0x1234_5678_9ABC_DEF1);
    let mut cases = 0u64;
    let w = S::CMP_W;
    // mismatch_w: equal blocks with one difference at each position, plus all-equal
    for _ in 0..64 {
        let a: Vec<u8> = (0..64).map(|_| rng.next() as u8).collect();
        for pos in 0..=w {
            let mut b = a.clone();
            if pos < w {
                b[pos] ^= 1 << (rng.next() % 8);
            }
            // a second, later difference must not matter
            if pos + 1 < w {
                b[w - 1] ^= 0x80;
            }
            // SAFETY: 64-byte buffers >= CMP_W.
            let (x, y) = unsafe { (S::mismatch_w(a.as_ptr(), b.as_ptr()), mismatch_ref(&a, &b, w)) };
            if x != y {
                return Err(format!("mismatch_w pos {pos}: {x} != {y}"));
            }
            cases += 1;
        }
    }
    // copy16 / copy32 / fill16, overlapping too
    for _ in 0..256 {
        let src: Vec<u8> = (0..128).map(|_| rng.next() as u8).collect();
        for (k, sh) in [(0usize, 40usize), (1, 40), (0, 0), (1, 5), (1, 17)] {
            let mut x = src.clone();
            let mut y = src.clone();
            // SAFETY: offsets keep 32-byte ranges inside 128 bytes; overlapping ranges are part
            // of the contract (load before store).
            unsafe {
                let (d, s) = (20 + sh, 20);
                if k == 0 {
                    S::copy16(x.as_mut_ptr().add(d), x.as_ptr().add(s));
                    Scalar::copy16(y.as_mut_ptr().add(d), y.as_ptr().add(s));
                } else {
                    S::copy32(x.as_mut_ptr().add(d), x.as_ptr().add(s));
                    Scalar::copy32(y.as_mut_ptr().add(d), y.as_ptr().add(s));
                }
                let v = rng.next() as u8;
                S::fill16(x.as_mut_ptr().add(90), v);
                Scalar::fill16(y.as_mut_ptr().add(90), v);
            }
            if x != y {
                return Err(format!("copy/fill kind {k} shift {sh}"));
            }
            cases += 1;
        }
    }
    // rep_pattern: every offset 1..15, lengths 1..80
    for off in 1..16 {
        for len in 1..80 {
            let base: Vec<u8> = (0..256).map(|_| rng.next() as u8).collect();
            let (mut x, mut y) = (base.clone(), base.clone());
            // SAFETY: dst at 64: 64 bytes behind, len + 16 + stride <= 112 bytes ahead.
            unsafe {
                S::rep_pattern(x.as_mut_ptr().add(64), off, len);
                Scalar::rep_pattern(y.as_mut_ptr().add(64), off, len);
            }
            if x != y {
                return Err(format!("rep_pattern off {off} len {len}"));
            }
            for i in 0..len {
                if x[64 + i] != x[64 - off + i % off] {
                    return Err(format!("rep_pattern semantics off {off} len {len} st {}", STRIDE[off]));
                }
            }
            cases += 1;
        }
    }
    // narrow_u16: values <= 255 (the encoder's case) and arbitrary (truncation)
    for n in 0..100 {
        for big in [false, true] {
            let v: Vec<u16> = (0..n).map(|_| if big { rng.next() as u16 } else { rng.next() as u16 & 0xFF }).collect();
            let (mut x, mut y) = (vec![0xEEu8; n + 8], vec![0xEEu8; n + 8]);
            // SAFETY: n elements / n bytes.
            unsafe {
                S::narrow_u16(x.as_mut_ptr(), v.as_ptr(), n);
                Scalar::narrow_u16(y.as_mut_ptr(), v.as_ptr(), n);
            }
            if x != y {
                return Err(format!("narrow_u16 n {n} big {big}"));
            }
            cases += 1;
        }
    }
    // run4_count + scalar tail == full scalar count, for every n up to 300, run-rich data
    for n in 0..300 {
        for dens in [2u64, 4, 64] {
            let p: Vec<u8> = (0..n).map(|_| (rng.next() % dens) as u8).collect();
            // SAFETY: the contract is end + 3 <= n.
            let (mut q, mut i) = unsafe { S::run4_count(p.as_ptr(), n) };
            if n >= 3 && i + 3 > n {
                return Err(format!("run4_count end {i} n {n}"));
            }
            while i + 4 <= n {
                q += (p[i] == p[i + 1] && p[i + 1] == p[i + 2] && p[i + 2] == p[i + 3]) as usize;
                i += 1;
            }
            let r = (0..n.saturating_sub(3)).filter(|&j| p[j] == p[j + 1] && p[j + 1] == p[j + 2] && p[j + 2] == p[j + 3]).count();
            if q != r {
                return Err(format!("run4_count n {n}: {q} != {r}"));
            }
            cases += 1;
        }
    }
    // overlap_short (ml 1..=32) and overlap_run32 (ml 1..=100): every offset 2..31
    for off in 2..32 {
        for kind in 0..2 {
            let top = if kind == 0 { 32 } else { 100 };
            for ml in 1..=top {
                let base: Vec<u8> = (0..320).map(|_| rng.next() as u8).collect();
                let (mut x, mut y) = (base.clone(), base.clone());
                // SAFETY: dst at 64: 64 bytes behind (>= off, 32-byte read from dst - off ends
                // below dst + 31), stores end below 64 + ml + 32 + 32 <= 228 < 320.
                unsafe {
                    if kind == 0 {
                        S::overlap_short(x.as_mut_ptr().add(64), off, ml);
                        Scalar::overlap_short(y.as_mut_ptr().add(64), off, ml);
                    } else {
                        S::overlap_run32(x.as_mut_ptr().add(64), off, ml);
                        Scalar::overlap_run32(y.as_mut_ptr().add(64), off, ml);
                    }
                }
                if x != y {
                    return Err(format!("overlap kind {kind} off {off} ml {ml}"));
                }
                for i in 0..ml {
                    if x[64 + i] != x[64 - off + i % off] {
                        return Err(format!("overlap semantics kind {kind} off {off} ml {ml}"));
                    }
                }
                cases += 1;
            }
        }
    }
    Ok(cases)
}

fn mismatch_ref(a: &[u8], b: &[u8], w: usize) -> usize {
    (0..w).find(|&i| a[i] != b[i]).unwrap_or(w)
}
