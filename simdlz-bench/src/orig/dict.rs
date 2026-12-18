//! Own dictionary builder (FastCover-style), lean variant: pocmem `dtrain::train2_lean`, verbatim.
//! Plain Rust on every level (no SIMD: the build is not a hot loop).

use crate::orig::enc::hmul;

#[derive(Clone, Copy, Debug)]
pub enum Order {
    /// segments sorted by score, best last (POC S2)
    Score,
    /// ZDICT: filled from the tail in selection order (first chosen = last bytes)
    Tail,
}

#[derive(Clone, Copy, Debug)]
pub struct T2 {
    pub size: usize,
    pub k: usize,
    pub d: usize,
    pub f: u32,
    /// count every cstep-th position
    pub cstep: usize,
    /// use 1 of every frac 4 KiB pages of the prefix
    pub frac: usize,
    /// epochs = size / k / passes (each epoch visited ~passes times)
    pub passes: usize,
    pub trim: bool,
    /// dmers must lie inside one sample of this many bytes (0 = no boundaries)
    pub sample: usize,
    pub order: Order,
}

impl T2 {
    pub fn s2_default() -> Self {
        T2 { size: 65535, k: 128, d: 8, f: 16, cstep: 1, frac: 1, passes: 1, trim: false, sample: 0, order: Order::Score }
    }
}
/// train2 without the 4 B-per-position key array: hashes recomputed from the input (same dictionary).
pub fn train2_lean(prefix: &[u8], c: &T2) -> Vec<u8> {
    let src: Vec<u8>;
    let s: &[u8] = if c.frac > 1 {
        src = prefix.chunks(4096).step_by(c.frac).flatten().copied().collect();
        &src
    } else {
        prefix
    };
    if s.len() < c.k + 16 || c.size < c.k {
        return s[..s.len().min(c.size)].to_vec();
    }
    let sh = 64 - 8 * c.d as u32;
    let f = c.f;
    let nd = s.len() - 8;
    let key = |i: usize| -> usize {
        let x = u64::from_le_bytes(s[i..i + 8].try_into().unwrap());
        (hmul(x, sh) >> (64 - f)) as usize
    };
    let mut freq = vec![0u32; 1 << f];
    let mut i = 0;
    while i < nd {
        if c.sample == 0 || (i % c.sample) + c.d <= c.sample {
            freq[key(i)] += 1;
        }
        i += c.cstep;
    }
    let kd = c.k - c.d + 1;
    let epochs = (c.size / c.k / c.passes.max(1)).max(1);
    let esz = (nd / epochs).max(kd);
    let epochs = (nd / esz).max(1);
    let mut segf = vec![0u16; 1 << f];
    let mut dict = vec![0u8; c.size];
    let mut tail = c.size;
    let mut segs: Vec<(u64, usize, usize)> = vec![]; // score, begin, byte length
    let max_zero = 10.max(100.min(epochs >> 3));
    let mut zero_run = 0;
    let mut e = 0usize;
    let mut guard = 0usize;
    while tail > 0 && guard < 64 * epochs {
        guard += 1;
        let start = e * esz;
        let end = (start + esz).min(nd);
        e = (e + 1) % epochs;
        if end < start + kd {
            continue;
        }
        let mut score = 0u64;
        let mut best = (0u64, start);
        let mut ws = start;
        for we in start..end {
            let h = key(we);
            if segf[h] == 0 {
                score += freq[h] as u64;
            }
            segf[h] += 1;
            if we + 1 - ws > kd {
                let h0 = key(ws);
                segf[h0] -= 1;
                if segf[h0] == 0 {
                    score -= freq[h0] as u64;
                }
                ws += 1;
            }
            if we + 1 - ws == kd && score > best.0 {
                best = (score, ws);
            }
        }
        for t in ws..end {
            segf[key(t)] = 0;
        }
        if best.0 == 0 {
            zero_run += 1;
            if zero_run >= max_zero {
                break;
            }
            continue;
        }
        zero_run = 0;
        let (mut b, mut en) = (best.1, best.1 + kd);
        if c.trim {
            let (mut nb, mut ne) = (en, b);
            for p in b..en {
                if freq[key(p)] != 0 {
                    nb = nb.min(p);
                    ne = p + 1;
                }
            }
            b = nb;
            en = ne;
        }
        if en <= b {
            continue;
        }
        let seg_len = (en - b + c.d - 1).min(tail).min(s.len() - b);
        if seg_len < c.d {
            break;
        }
        for p in b..en {
            freq[key(p)] = 0;
        }
        match c.order {
            Order::Tail => {
                tail -= seg_len;
                dict[tail..tail + seg_len].copy_from_slice(&s[b..b + seg_len]);
            }
            Order::Score => {
                tail -= seg_len;
                segs.push((best.0, b, seg_len));
            }
        }
    }
    let out = match c.order {
        Order::Tail => dict[tail..].to_vec(),
        Order::Score => {
            segs.sort_by_key(|x| x.0);
            let mut o = Vec::with_capacity(c.size);
            for (_, b, l) in &segs {
                o.extend_from_slice(&s[*b..*b + l]);
            }
            o
        }
    };
    let cut = out.len().saturating_sub(c.size.min(65535));
    out[cut..].to_vec()
}

/// The adopted configuration: k1024, d7, cstep 2 (64 KiB - 1 dictionary, f 16).
pub fn adopted() -> T2 {
    let mut c = T2::s2_default();
    c.k = 1024;
    c.d = 7;
    c.cstep = 2;
    c
}
