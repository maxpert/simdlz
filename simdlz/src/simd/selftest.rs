//! Primitive-level differential test: every [`Simd`] method of a level against [`Scalar`] on
//! random and edge inputs (all mismatch positions, every overlap offset and length, groups with
//! every pattern of extras, every RLE prefilter length up to 300). Runs inside the level's entry
//! point so it executes that level's instructions.

use super::scalar::Scalar;
use super::{GroupLengths, Simd};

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
            let x = unsafe { S::mismatch_w(a.as_ptr(), b.as_ptr()) };
            let y = (0..w).find(|&i| a[i] != b[i]).unwrap_or(w);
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
    // repeat16: every offset 1..=40, against the definition
    for off in 1..=40usize {
        let base: Vec<u8> = (0..96).map(|_| rng.next() as u8).collect();
        let mut x = base.clone();
        // SAFETY: 48 bytes before dst and after it.
        unsafe { S::repeat16(x.as_mut_ptr().add(48), off) };
        let mut y = base;
        for i in 0..16 {
            y[48 + i] = if off <= 16 {
                y[48 - off + i % off]
            } else {
                y[48 - off + i]
            };
        }
        if x != y {
            return Err(format!("repeat16 off {off}"));
        }
        cases += 1;
    }
    // group_lengths: every set of nibbles that take an extra, in the first of up to 3 groups;
    // extras below 0x80 or with one byte above; ends that stop the walk
    for mask in 0..256usize {
        for kind in 0..6 {
            let n = 1 + (rng.next() % 3) as usize;
            let stride = [4usize, 8, 10, 12][(rng.next() % 4) as usize];
            let mut toks: Vec<u8> = (0..n * stride).map(|_| rng.next() as u8).collect();
            for (k, tok) in toks[..4].iter_mut().enumerate() {
                let nib = |rng: &mut Rng, bit: usize| {
                    if mask >> bit & 1 == 1 {
                        15
                    } else {
                        (rng.next() % 15) as u8
                    }
                };
                *tok = nib(&mut rng, 2 * k) << 4 | nib(&mut rng, 2 * k + 1);
            }
            let mut ext: Vec<u8> = (0..40).map(|_| rng.next() as u8 & 0x7F).collect();
            if kind % 2 == 1 {
                ext[(rng.next() % 24) as usize] |= 0x80;
            }
            let end = if kind < 4 {
                24
            } else {
                (rng.next() % 9) as usize
            };
            let (mut x, mut y) = ([0u64; 3], [0u64; 3]);
            // SAFETY: n groups of stride bytes, n words of output, and 40 bytes of extras with
            // end <= 24; the cursor is at most 8 past end when the walk stops.
            let (a, b) = unsafe {
                let (t, e) = (toks.as_ptr(), ext.as_ptr());
                (
                    S::group_lengths(t, stride, n, e, e.add(end), x.as_mut_ptr()),
                    lengths_by_definition(&toks, stride, n, &ext, end, &mut y),
                )
            };
            if a != b || x[..a.groups] != y[..a.groups] {
                return Err(format!(
                    "group_lengths: {a:?} {x:X?}, expected {b:?} {y:X?}; tokens {toks:02X?}, stride {stride}, extras {ext:02X?}, end {end}"
                ));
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
            let r = (0..n.saturating_sub(3))
                .filter(|&j| p[j] == p[j + 1] && p[j + 1] == p[j + 2] && p[j + 2] == p[j + 3])
                .count();
            if q != r {
                return Err(format!("run4_count n {n}: {q} != {r}"));
            }
            cases += 1;
        }
    }
    // run4_count on high-bit alphabets: a lone 0x80 difference byte is not a run, and a
    // difference byte >= 0x81 (a carry in a SWAR add) does not hide a run in the lane above.
    // Random draws for n 4..=200 at every offset 0..8, then every string over {00, 80, 01} of
    // length 11 and 12, alone (the scalar word step) and inside a 20-byte window at offset 4
    // (one 16-lane vector step).
    let alphabets: [&[u8]; 7] = [
        &[0x00, 0x80],
        &[0x7F, 0xFF],
        &[0x00, 0x01, 0x80, 0x81],
        &[0x00, 0xFF],
        &[0x7F, 0x80, 0xFF, 0x00],
        &[0x00, 0x80, 0x01],
        &[0x01, 0x82, 0xFE],
    ];
    let mut buf = vec![0u8; 200 + 8];
    for a in alphabets {
        for n in 4..=200 {
            for off in 0..8 {
                for _ in 0..2 {
                    for b in buf.iter_mut() {
                        *b = a[(rng.next() % a.len() as u64) as usize];
                    }
                    let l = &buf[off..off + n];
                    // SAFETY: l has n readable bytes.
                    let (q, r) = unsafe { run4_check::<S>(l) }?;
                    if q != r {
                        return Err(format!(
                            "run4_count alphabet {a:02X?} n {n} off {off}: {q} != {r}, input {l:02X?}"
                        ));
                    }
                    cases += 1;
                }
            }
        }
    }
    let sym = [0x00u8, 0x80, 0x01];
    for n in [11usize, 12] {
        let mut win = [0x80u8; 20];
        let mut l = vec![0u8; n];
        for code in 0..3usize.pow(n as u32) {
            let mut c = code;
            for b in l.iter_mut() {
                *b = sym[c % 3];
                c /= 3;
            }
            win[4..4 + n].copy_from_slice(&l);
            for t in [&l[..], &win[..]] {
                // SAFETY: t has t.len() readable bytes.
                let (q, r) = unsafe { run4_check::<S>(t) }?;
                if q != r {
                    return Err(format!(
                        "run4_count exhaustive n {n}: {q} != {r}, input {t:02X?}"
                    ));
                }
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

/// `S::run4_count` plus the byte tail, and the byte-by-byte count, over all of `p`; errors if
/// `run4_count` returns an end past its contract (`end + 3 <= n`).
#[inline(always)]
unsafe fn run4_check<S: Simd>(p: &[u8]) -> Result<(usize, usize), String> {
    let n = p.len();
    // SAFETY: n readable bytes at p.
    let (mut q, mut i) = unsafe { S::run4_count(p.as_ptr(), n) };
    if n >= 3 && i + 3 > n {
        return Err(format!("run4_count end {i} n {n}"));
    }
    while i + 4 <= n {
        q += (p[i] == p[i + 1] && p[i + 1] == p[i + 2] && p[i + 2] == p[i + 3]) as usize;
        i += 1;
    }
    let r = p
        .windows(4)
        .filter(|w| w[0] == w[1] && w[1] == w[2] && w[2] == w[3])
        .count();
    Ok((q, r))
}

/// [`Simd::group_lengths`] from its description, one nibble at a time.
fn lengths_by_definition(
    toks: &[u8],
    stride: usize,
    n: usize,
    ext: &[u8],
    end: usize,
    out: &mut [u64],
) -> GroupLengths {
    let (mut at, mut lits, mut matches, mut groups) = (0, 0, 0, 0);
    while groups < n && at <= end {
        let (mut bytes, mut used, mut long) = ([0u8; 8], 0, false);
        for (i, b) in bytes.iter_mut().enumerate() {
            let t = toks[groups * stride + i / 2];
            let nibble = if i % 2 == 0 { t >> 4 } else { t & 15 };
            *b = nibble + 5 * (i as u8 % 2);
            if nibble == 15 {
                long |= ext[at + used] >= 0x80;
                *b = b.wrapping_add(ext[at + used]);
                used += 1;
            }
        }
        if long {
            break;
        }
        out[groups] = u64::from_le_bytes(bytes);
        lits += bytes.iter().step_by(2).map(|&b| b as usize).sum::<usize>();
        matches += bytes[1..]
            .iter()
            .step_by(2)
            .map(|&b| b as usize)
            .sum::<usize>();
        at += used;
        groups += 1;
    }
    GroupLengths {
        groups,
        ext: ext[at..].as_ptr(),
        lits,
        matches,
    }
}
