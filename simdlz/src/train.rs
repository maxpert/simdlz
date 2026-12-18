//! Dictionary training (FastCover-like): segment 1024, k-mer 7, step 2, 2^16 counters, segments
//! ordered by score. Plain Rust on every level: training is not a hot loop.

use crate::enc::hmul;
use crate::{Error, MAX_BLOCK_SIZE, MAX_DICT_SIZE};

/// Counter table bits.
const F: u32 = 16;

/// Dictionary-training parameters. Every setter validates.
#[derive(Debug, Clone)]
pub struct TrainParams {
    size: usize,
    k: usize,
    d: usize,
    cstep: usize,
}

impl TrainParams {
    /// Parameters for a dictionary of at most `max_size` bytes (1..=[`MAX_DICT_SIZE`]), with
    /// the defaults: segment 1024, k-mer 7, step 2.
    pub fn new(max_size: usize) -> Result<TrainParams, Error> {
        if max_size == 0 {
            return Err(Error::InvalidParams);
        }
        if max_size > MAX_DICT_SIZE {
            return Err(Error::DictTooLarge);
        }
        Ok(TrainParams {
            size: max_size,
            k: 1024,
            d: 7,
            cstep: 2,
        })
    }
    /// Segment size in bytes (default 1024): at least the k-mer length, at most 65,536. A
    /// segment longer than the dictionary's `max_size` is trained as `max_size` bytes.
    pub fn segment(mut self, bytes: usize) -> Result<TrainParams, Error> {
        if bytes < self.d || bytes > MAX_BLOCK_SIZE {
            return Err(Error::InvalidParams);
        }
        self.k = bytes;
        Ok(self)
    }
    /// k-mer length (default 7): 1..=8, and at most the segment size.
    pub fn kmer(mut self, d: usize) -> Result<TrainParams, Error> {
        if d == 0 || d > 8 || d > self.k {
            return Err(Error::InvalidParams);
        }
        self.d = d;
        Ok(self)
    }
    /// Counting step (default 2): count every `c`-th position, 1..=65,536.
    pub fn step(mut self, c: usize) -> Result<TrainParams, Error> {
        if c == 0 || c > MAX_BLOCK_SIZE {
            return Err(Error::InvalidParams);
        }
        self.cstep = c;
        Ok(self)
    }
}

/// The samples concatenated in order: training (and the index replay) runs over one contiguous
/// buffer.
pub(crate) fn concat(samples: &[&[u8]]) -> Vec<u8> {
    let total = samples
        .iter()
        .fold(0usize, |a, s| a.saturating_add(s.len()));
    let mut v = Vec::with_capacity(total);
    for s in samples {
        v.extend_from_slice(s);
    }
    v
}

#[inline(always)]
fn rd64(s: &[u8], i: usize) -> u64 {
    let mut b = [0u8; 8];
    b.copy_from_slice(&s[i..i + 8]);
    u64::from_le_bytes(b)
}

/// The trainer over the concatenated samples `s`: count k-mer frequencies (every `cstep`-th
/// position), then per epoch pick the segment with the highest score of not-yet-used k-mers,
/// until `size` bytes are chosen; the segments are emitted in ascending score order. Window
/// counters are `u32` (a `u16` overflows for a 65,536-byte segment); frequency counters
/// saturate. The segment is clamped to `size` (with at least one k-mer), so a dictionary smaller
/// than the segment still trains.
pub(crate) fn train(s: &[u8], c: &TrainParams) -> Vec<u8> {
    let (size, d, cstep) = (c.size, c.d, c.cstep);
    let k = c.k.min(size.max(d));
    if s.len() < k + 16 || size < k {
        return s[..s.len().min(size)].to_vec();
    }
    let sh = 64 - 8 * d as u32;
    let nd = s.len() - 8;
    let key = |i: usize| -> usize { (hmul(rd64(s, i), sh) >> (64 - F)) as usize };
    let mut freq = vec![0u32; 1 << F];
    let mut i = 0;
    while i < nd {
        let f = &mut freq[key(i)];
        *f = f.saturating_add(1);
        i += cstep;
    }
    let kd = k - d + 1;
    let epochs = (size / k).max(1);
    let esz = (nd / epochs).max(kd);
    let epochs = (nd / esz).max(1);
    let mut segf = vec![0u32; 1 << F];
    let mut tail = size;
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
        let (b, en) = (best.1, best.1 + kd);
        let seg_len = (en - b + d - 1).min(tail).min(s.len() - b);
        if seg_len < d {
            break;
        }
        for p in b..en {
            freq[key(p)] = 0;
        }
        tail -= seg_len;
        segs.push((best.0, b, seg_len));
    }
    segs.sort_by_key(|x| x.0);
    let mut o = Vec::with_capacity(size);
    for (_, b, l) in &segs {
        o.extend_from_slice(&s[*b..*b + l]);
    }
    let cut = o.len().saturating_sub(size.min(MAX_DICT_SIZE));
    o[cut..].to_vec()
}
