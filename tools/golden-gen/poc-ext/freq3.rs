//! Verbatim excerpt of `research/compression-2026-12-17/pocdictidx/simdlz/src/ixr.rs` (POC dictidx):
//! the helpers and rule 3 (`freq3`), the index the DESIGN.md §7 Decision builds from dictionary
//! bytes alone. Only the `use` of `T2` (unused here) is dropped. Added to a copy of the
//! `pocx86tune` crate by `tools/golden-gen/run.sh`. Not rustfmt-ed, to stay verbatim.
#![allow(dead_code)]

use crate::enc::hmul;

const HSH: u32 = 64 - 8 * 6;
const MM: usize = 5;

#[inline(always)]
fn rd64(d: &[u8], i: usize) -> u64 {
    u64::from_le_bytes(d[i..i + 8].try_into().unwrap())
}

/// Padded copy (8-byte reads at every position <= n - 6).
fn pad(dict: &[u8]) -> Vec<u8> {
    let mut d = dict.to_vec();
    d.resize(dict.len() + 64, 0);
    d
}

#[inline(always)]
fn bk(x: u64, bits: u32) -> usize {
    (hmul(x, HSH) >> (64 - bits)) as usize
}
#[inline(always)]
fn slot(x: u64, bits: u32, pos: usize) -> u32 {
    let h = hmul(x, HSH);
    let tag = ((h >> (64 - bits - 16)) & 0xFFFF) as u32;
    (tag << 16) | pos as u32
}

fn lcp(a: &[u8], b: &[u8], cap: usize) -> usize {
    let m = cap.min(a.len()).min(b.len());
    let mut k = 0;
    while k < m && a[k] == b[k] {
        k += 1;
    }
    k
}

const NONE: u32 = u32::MAX;

/// Hash chains over the dictionary: head[b] = newest position, next[i] = previous in bucket.
pub struct Chains {
    pub head: Vec<u32>,
    pub next: Vec<u32>,
}
pub fn chains(d: &[u8], n: usize, bits: u32) -> Chains {
    let mut head = vec![NONE; 1 << bits];
    let mut next = vec![NONE; n.max(1)];
    if n >= 6 {
        for i in 0..=n - 6 {
            let b = bk(rd64(d, i), bits);
            next[i] = head[b];
            head[b] = i as u32;
        }
    }
    Chains { head, next }
}



#[inline(always)]
fn lcp_w(d: &[u8], i: usize, j: usize, lim: usize) -> usize {
    // d is padded by 64 bytes; lim <= n - max(i, j) and lim <= 64, so 8-byte reads stay in d.
    let mut k = 0;
    while k < lim {
        let x = rd64(d, i + k) ^ rd64(d, j + k);
        if x != 0 {
            return (k + (x.trailing_zeros() as usize >> 3)).min(lim);
        }
        k += 8;
    }
    lim
}

/// Rule 3, the chosen form (= `freq2(.., maxg, cap, 0)`, same table): per bucket, among the
/// newest `maxg` entries, the one whose exact 6 bytes recur most among them wins; ties: largest
/// summed LCP (cap `cap` <= 64, clipped at the dictionary end) against those copies; then newest.
/// Each pair is compared once (word-wise LCP).
pub fn freq3(dict: &[u8], bits: u32, maxg: usize, cap: usize) -> Vec<u32> {
    assert!(cap <= 64 && maxg <= 64);
    let n = dict.len();
    let d = pad(dict);
    let mut tab = vec![u32::MAX; 1 << bits];
    if n < 6 {
        return tab;
    }
    let ch = chains(&d, n, bits);
    let mut ent = [0usize; 64];
    let mut key = [0u64; 64];
    let mut cnt = [0u32; 64];
    let mut cons = [0u32; 64];
    for b in 0..(1usize << bits) {
        let mut g = 0;
        let mut c = ch.head[b];
        while c != NONE && g < maxg {
            ent[g] = c as usize;
            key[g] = rd64(&d, c as usize) & 0xFFFF_FFFF_FFFF;
            cnt[g] = 0;
            cons[g] = 0;
            g += 1;
            c = ch.next[c as usize];
        }
        if g == 0 {
            continue;
        }
        if g > 1 {
            for ii in 0..g {
                for jj in ii + 1..g {
                    if key[ii] == key[jj] {
                        let (i, j) = (ent[ii], ent[jj]);
                        let l = lcp_w(&d, i, j, cap.min(n - i.max(j))) as u32;
                        // lcp(&d[i..n], &d[j..n], cap) is symmetric
                        cnt[ii] += 1;
                        cnt[jj] += 1;
                        cons[ii] += l;
                        cons[jj] += l;
                    }
                }
            }
        }
        let mut bi = 0;
        for ii in 1..g {
            if (cnt[ii], cons[ii]) > (cnt[bi], cons[bi]) {
                bi = ii;
            }
        }
        tab[b] = slot(rd64(&d, ent[bi]), bits, ent[bi]);
    }
    tab
}
