//! Encoder: POC S3e combined (`h8,skb,kp,ix=s4k,rep,b14,rs16,rm4`) + `pg` page-sized
//! scratch + shared read-only dictionary index (built by the lean replay, equal tables).
//!
//! Extracted from pocmem `s3enc.rs` / `senc.rs` with the flag set fixed (H8 | SKB | KP, L = 1,
//! index IxS4K<16, 14>, no split, no gate, no BVAR, no P16). Plain Rust, generic over the
//! level's [`Simd`] primitives, which are used in exactly four places:
//! `common` (match length: `mismatch_w`), `copy_lits` (`copy16`), the off8 narrowing
//! (`narrow_u16`) and the RLE prefilter (`run4_count`). Everything else (hashing, probing,
//! parsing, varints, the block wrapper, RLE encoding, the index build) is shared scalar code.

use core::hint::cold_path;
use core::hint::select_unpredictable as sel;

use crate::orig::blk::hdr_check;
use crate::orig::simd::{Kernels, Simd, SimdError, SimdLevel};

const MM: usize = 5;
const DPAD: usize = 64;
const MAX_OFF: usize = 65535;
const P64: u64 = 0x9E37_79B1_85EB_CA87;
const PT_BITS: u32 = 12;
/// Constant `min_off` (KP).
const MIN_OFF: usize = 32;
/// Constant skip shift (KP).
const SKIP_SH: u32 = 4;
/// Dictionary index: 6-byte hash, 2^14 slots of 4 B (u16 tag + u16 position).
const IX_HSH: u32 = 64 - 8 * 6;
const IX_BITS: u32 = 14;
/// Index replay (rs16, rm4, rl64, score by length).
const RP_STEP: usize = 16;
const RP_MAXC: usize = 4;
const RP_LCAP: usize = 64;

#[inline(always)]
pub fn hmul(x: u64, sh: u32) -> u64 {
    (x << sh).wrapping_mul(P64)
}
#[inline(always)]
unsafe fn rd32(p: *const u8) -> u32 {
    // SAFETY: caller guarantees 4 readable bytes.
    unsafe { core::ptr::read_unaligned(p as *const u32) }
}
#[inline(always)]
unsafe fn rd64(p: *const u8) -> u64 {
    // SAFETY: caller guarantees 8 readable bytes.
    unsafe { core::ptr::read_unaligned(p as *const u64) }
}

/// Common prefix of a and b, at most `lim` bytes, reading at most `room` bytes from each
/// (room >= lim, or the byte loop's reads up to lim are valid). Scalar 8-byte head (H8), then
/// `S::CMP_W`-byte SIMD compares, then 8-byte and byte tails. Result = min(lim, first mismatch)
/// on every level.
#[inline(always)]
pub(crate) unsafe fn common<S: Simd>(a: *const u8, b: *const u8, lim: usize, room: usize) -> usize {
    // SAFETY (whole body): every read is below `room` from a and b, or below `lim` in the byte
    // loop (caller contract).
    unsafe {
        let mut k = 0usize;
        if room >= 8 {
            let x = rd64(a) ^ rd64(b);
            if x != 0 {
                return ((x.trailing_zeros() >> 3) as usize).min(lim);
            }
            k = 8;
            if k >= lim {
                return lim;
            }
        }
        while k + S::CMP_W <= room {
            let m = S::mismatch_w(a.add(k), b.add(k));
            if m < S::CMP_W {
                return (k + m).min(lim);
            }
            k += S::CMP_W;
            if k >= lim {
                return lim;
            }
        }
        while k + 8 <= room {
            let x = rd64(a.add(k)) ^ rd64(b.add(k));
            if x != 0 {
                return (k + (x.trailing_zeros() as usize >> 3)).min(lim);
            }
            k += 8;
            if k >= lim {
                return lim;
            }
        }
        while k < lim && *a.add(k) == *b.add(k) {
            k += 1;
        }
        k
    }
}

// ------------------------------------------------------------------ dictionary index

/// Read-only dictionary index, shared by every encoder thread of a table.
/// Slots: (tag16 << 16) | pos16; empty = u32::MAX.
pub struct DictIndex {
    d: Vec<u8>,
    n: usize,
    tab: Vec<u32>,
}

impl DictIndex {
    /// Builds the index of `dict` by replaying `prefix` (the training data), on the given level.
    pub fn build(k: &Kernels, dict: &[u8], prefix: &[u8]) -> DictIndex {
        assert!(dict.len() <= 65535);
        // SAFETY: tables are only handed out for available levels (Kernels docs).
        unsafe { (k.build_index)(dict, prefix) }
    }
    pub fn table(&self) -> &[u32] {
        &self.tab
    }
    pub fn dict(&self) -> &[u8] {
        &self.d[..self.n]
    }
    /// pocmem `IxS4::replay_lean` with hl 6, bits 14, step 16, maxc 4, lcap 64, score_len.
    #[inline(always)]
    pub(crate) unsafe fn build_impl<S: Simd>(dict: &[u8], prefix: &[u8]) -> DictIndex {
        let n = dict.len();
        let mut d = Vec::with_capacity(n + DPAD);
        d.extend_from_slice(dict);
        d.resize(n + DPAD, 0);
        let nb = 1usize << IX_BITS;
        let hsh = IX_HSH;
        let mut tab = vec![u32::MAX; nb];
        let rd64v = |i: usize| u64::from_le_bytes(d[i..i + 8].try_into().unwrap());
        let bk = |x: u64| (hmul(x, hsh) >> (64 - IX_BITS)) as usize;
        if n >= 6 {
            const NONE: u16 = u16::MAX; // positions <= n - 6 <= 65529
            let mut head = vec![NONE; nb];
            let mut next = vec![NONE; n];
            for i in 0..=n - 6 {
                let b = bk(rd64v(i));
                next[i] = head[b];
                head[b] = i as u16;
            }
            let mut score = vec![0u32; n];
            if prefix.len() > 16 {
                let pl = prefix.len();
                let pp = prefix.as_ptr();
                let dpp = d.as_ptr();
                let mut p = 0;
                while p + 8 <= pl {
                    // SAFETY: p + 8 <= pl; chain entries ci <= n - 6 so dpp + ci + 4 is inside
                    // d (n + 64 bytes); common reads lim - 4 <= min(n - ci, pl - p) - 4 bytes
                    // past ci + 4 and p + 4, inside d and prefix; head/next indexes are < nb / n.
                    unsafe {
                        let x = rd64(pp.add(p));
                        let mut c = *head.get_unchecked(bk(x));
                        let (mut best, mut bc, mut cnt) = (0usize, NONE, 0);
                        while c != NONE && cnt < RP_MAXC {
                            let ci = c as usize;
                            if rd32(dpp.add(ci)) == x as u32 {
                                let lim = RP_LCAP.min(n - ci).min(pl - p);
                                let l = if lim > 4 { 4 + common::<S>(dpp.add(ci + 4), pp.add(p + 4), lim - 4, lim - 4) } else { lim };
                                if l > best {
                                    best = l;
                                    bc = c;
                                }
                            }
                            c = *next.get_unchecked(ci);
                            cnt += 1;
                        }
                        if best >= MM {
                            *score.get_unchecked_mut(bc as usize) += best as u32;
                        }
                    }
                    p += RP_STEP;
                }
            }
            for b in 0..nb {
                let mut c = head[b];
                let (mut bs, mut bc) = (0u32, head[b]);
                while c != NONE {
                    if score[c as usize] > bs {
                        bs = score[c as usize];
                        bc = c;
                    }
                    c = next[c as usize];
                }
                if bc != NONE {
                    let i = bc as usize;
                    let h = hmul(rd64v(i), hsh);
                    let tag = ((h >> (64 - IX_BITS - 16)) & 0xFFFF) as u32;
                    tab[b] = (tag << 16) | bc as u32;
                }
            }
        }
        DictIndex { d, n, tab }
    }

    /// x86-tune E1: the tag half of [`DictIndex::probe`]: (tag equal, slot position).
    #[inline(always)]
    unsafe fn probe_tag(&self, x: u64) -> (bool, usize) {
        let h = hmul(x, IX_HSH);
        // SAFETY: h >> (64 - IX_BITS) < 2^IX_BITS = tab.len().
        let slot = unsafe { *self.tab.as_ptr().add((h >> (64 - IX_BITS)) as usize) };
        let tag = ((h >> (64 - IX_BITS - 16)) & 0xFFFF) as u32;
        ((slot >> 16) == tag, (slot & 0xFFFF) as usize)
    }
    /// x86-tune E1: the range half of [`DictIndex::probe`].
    #[inline(always)]
    fn probe_rest(&self, pos: usize, ip: usize) -> bool {
        let n = self.n;
        (pos < n) & (n + ip - pos.min(n) <= MAX_OFF)
    }
    /// (hit, dictionary position). On a hit: pos < n and n + ip - pos <= MAX_OFF.
    #[inline(always)]
    unsafe fn probe(&self, x: u64, ip: usize) -> (bool, usize) {
        let h = hmul(x, IX_HSH);
        // SAFETY: h >> (64 - IX_BITS) < 2^IX_BITS = tab.len().
        let slot = unsafe { *self.tab.as_ptr().add((h >> (64 - IX_BITS)) as usize) };
        let tag = ((h >> (64 - IX_BITS - 16)) & 0xFFFF) as u32;
        let pos = (slot & 0xFFFF) as usize;
        let n = self.n;
        let ok = ((slot >> 16) == tag) & (pos < n) & (n + ip - pos.min(n) <= MAX_OFF);
        (ok, pos)
    }
}

// ------------------------------------------------------------------ encoder scratch

/// Per-thread encoder state (`pg`: sized for pages of at most `max` bytes).
pub struct EncScratch {
    pt: Vec<u32>,
    gen: u32,
    toks: Vec<u8>,
    offs: Vec<u16>,
    ext: Vec<u8>,
    rle: Vec<u8>,
    max: usize,
}

impl EncScratch {
    /// Every sequence covers >= MM = 5 input bytes, so n_seq <= max / 5 < max / 4 + 16; each
    /// sequence adds at most two 3-byte varints, each only for a length >= 15, so
    /// ext <= 6 * max / 20 < max / 2 (+ 64 slack). rle grows on demand.
    pub fn for_page(max: usize) -> Self {
        assert!(max <= 1 << 16);
        let ns = max / 4 + 16;
        EncScratch { pt: vec![0; 1 << PT_BITS], gen: 1 << 17, toks: vec![0; ns], offs: vec![0; ns], ext: vec![0; max / 2 + 64], rle: Vec::new(), max }
    }
    pub fn bytes(&self) -> usize {
        self.pt.capacity() * 4 + self.toks.capacity() + self.offs.capacity() * 2 + self.ext.capacity() + self.rle.capacity()
    }
}

/// An encoder bound to one SIMD level, chosen once at construction.
pub struct Encoder {
    k: &'static Kernels,
    f: crate::orig::simd::EncFn,
    s: EncScratch,
}

impl Encoder {
    pub fn new(page_max: usize) -> Result<Self, SimdError> {
        let k = Kernels::from_env_or_detect()?;
        Ok(Encoder { k, f: k.encode, s: EncScratch::for_page(page_max) })
    }
    pub fn with_level(level: SimdLevel, page_max: usize) -> Result<Self, SimdError> {
        let k = Kernels::for_level(level)?;
        Ok(Encoder { k, f: k.encode, s: EncScratch::for_page(page_max) })
    }
    pub fn with_kernels(k: &'static Kernels, page_max: usize) -> Self {
        Encoder { k, f: k.encode, s: EncScratch::for_page(page_max) }
    }
    /// x86-tune POC: encoder variant `v` (0 = the default entry) of a level.
    #[doc(hidden)]
    pub fn with_variant(level: SimdLevel, page_max: usize, v: u32) -> Result<Self, SimdError> {
        let k = Kernels::for_level(level)?;
        Ok(Encoder { k, f: k.enc_v[v as usize], s: EncScratch::for_page(page_max) })
    }
    pub fn level(&self) -> SimdLevel {
        self.k.level()
    }
    /// Encodes one page (1 ..= page_max bytes) into `out` (cleared first).
    pub fn encode(&mut self, src: &[u8], ix: &DictIndex, out: &mut Vec<u8>) {
        assert!(!src.is_empty() && src.len() <= self.s.max);
        // SAFETY: the table's level is available (Kernels::for_level); the length is checked.
        unsafe { (self.f)(&mut self.s, src, ix, out) }
    }
    pub fn scratch_bytes(&self) -> usize {
        self.s.bytes()
    }
}

// ------------------------------------------------------------------ parse + emit

struct Em {
    lit: *mut u8,
    tok: *mut u8,
    off: *mut u16,
    ext: *mut u8,
    max_off: usize,
}

#[inline(always)]
unsafe fn put_varint(e: *mut u8, v: usize) -> *mut u8 {
    // SAFETY: the ext scratch bound (EncScratch::for_page) covers every varint.
    unsafe {
        if v < 0x80 {
            *e = v as u8;
            e.add(1)
        } else if v < 0x4000 {
            *e = 0x80 | (v & 0x3F) as u8;
            *e.add(1) = (v >> 6) as u8;
            e.add(2)
        } else {
            *e = 0xC0 | (v & 0x1F) as u8;
            *e.add(1) = (v >> 5) as u8;
            *e.add(2) = (v >> 13) as u8;
            e.add(3)
        }
    }
}

/// Copy `n` literal bytes; 16-byte vector copies when the source can be over-read safely
/// (`senc::copy_lits` with D_COPY). The destination has >= 16 bytes of slack (out reserve).
#[inline(always)]
unsafe fn copy_lits<S: Simd>(dst: *mut u8, s: *const u8, n: usize, src_room: usize) {
    // SAFETY: n + 16 <= src_room bounds the over-read; the out buffer holds len + 128.
    unsafe {
        if n + 16 <= src_room {
            let mut k = 0;
            loop {
                S::copy16(dst.add(k), s.add(k));
                k += 16;
                if k >= n {
                    break;
                }
            }
        } else {
            core::ptr::copy_nonoverlapping(s, dst, n);
        }
    }
}

impl Em {
    #[inline(always)]
    unsafe fn seq<S: Simd>(&mut self, sp: *const u8, len: usize, anchor: usize, p: usize, mlen: usize, off: usize) {
        // SAFETY: scratch bounds as EncScratch::for_page; literals stay below lit0 + len.
        unsafe {
            let ll = p - anchor;
            copy_lits::<S>(self.lit, sp.add(anchor), ll, len - anchor);
            self.lit = self.lit.add(ll);
            let mlc = mlen - 5;
            self.max_off = self.max_off.max(off - 1);
            *self.tok = ((ll.min(15) << 4) | mlc.min(15)) as u8;
            self.tok = self.tok.add(1);
            *self.off = (off - 1) as u16;
            self.off = self.off.add(1);
            if ll >= 15 {
                self.ext = put_varint(self.ext, ll - 15);
            }
            if mlc >= 15 {
                self.ext = put_varint(self.ext, mlc - 15);
            }
        }
    }
}

struct St {
    sp: *const u8,
    len: usize,
    limit: usize,
    ip: usize,
    anchor: usize,
    run: u32,
    pt: *mut u32,
    base: u32,
    done: bool,
}

/// Miss step: ip + 1; every 4th miss adds (ip - anchor) >> 4, branch-free (SKB).
#[inline(always)]
fn adv(ip: usize, run: u32, anchor: usize) -> (usize, u32) {
    let ip1 = ip + 1;
    let r1 = run + 1;
    let w = r1 == 4;
    let s = (ip1 - anchor) >> SKIP_SH;
    (ip1 + sel(w, s, 0), r1 & 3)
}

#[derive(Clone, Copy)]
struct Probe {
    okp: bool,
    rpos: usize,
    okd: bool,
    pos: usize,
}

/// x86-tune E1: page probe + dictionary tag only; `okd` here is the tag test, completed by
/// `DictIndex::probe_rest` only when `okp | tag` (same decisions as `probe_at`).
#[inline(always)]
unsafe fn probe_at_lazy(s: &St, ix: &DictIndex, ip: usize) -> Probe {
    // SAFETY: as probe_at.
    unsafe {
        let sp = s.sp;
        let x = rd64(sp.add(ip));
        let hp = hmul(x, 24);
        let hpi = (hp >> (64 - PT_BITS)) as usize;
        let cur = x as u32;
        let e = *s.pt.add(hpi);
        *s.pt.add(hpi) = s.base + ip as u32;
        let rel = e.wrapping_sub(s.base) as usize;
        let dist = ip.wrapping_sub(rel);
        let okd_dist = dist >= MIN_OFF && dist <= ip;
        let rpos = if okd_dist { ip - dist } else { ip };
        let okp = okd_dist & (rd32(sp.add(rpos)) == cur);
        let (tag, pos) = ix.probe_tag(x);
        Probe { okp, rpos, okd: tag, pos }
    }
}

#[inline(always)]
unsafe fn probe_at(s: &St, ix: &DictIndex, ip: usize) -> Probe {
    // SAFETY: ip < limit = len - 8: 8 bytes readable at ip; rpos <= ip; hpi < 2^PT_BITS.
    unsafe {
        let sp = s.sp;
        let x = rd64(sp.add(ip));
        let hp = hmul(x, 24);
        let hpi = (hp >> (64 - PT_BITS)) as usize;
        let cur = x as u32;
        let e = *s.pt.add(hpi);
        *s.pt.add(hpi) = s.base + ip as u32;
        let rel = e.wrapping_sub(s.base) as usize;
        let dist = ip.wrapping_sub(rel);
        let okd_dist = dist >= MIN_OFF && dist <= ip;
        let rpos = if okd_dist { ip - dist } else { ip };
        let okp = okd_dist & (rd32(sp.add(rpos)) == cur);
        let (okd, pos) = ix.probe(x, ip);
        Probe { okp, rpos, okd, pos }
    }
}

/// Dictionary candidate length at p (no 4-byte pre-verification: VER4 = false).
#[inline(always)]
unsafe fn ext_dict<S: Simd>(dp: *const u8, sp: *const u8, n: usize, r: usize, p: usize, lim: usize, room: usize) -> usize {
    // SAFETY: dictionary reads stay below r + dl + DPAD (padded copy); page reads below room.
    unsafe {
        let dl = n - r;
        if dl >= lim {
            common::<S>(dp.add(r), sp.add(p), lim, room.min(dl + DPAD))
        } else {
            let l1 = common::<S>(dp.add(r), sp.add(p), dl, room.min(dl + DPAD));
            if l1 == dl {
                dl + common::<S>(sp, sp.add(p + dl), lim - dl, room - dl)
            } else {
                l1
            }
        }
    }
}

#[inline(always)]
unsafe fn extend_emit<S: Simd>(s: &mut St, ix: &DictIndex, em: &mut Em, ip: usize, pr: &Probe) -> bool {
    // SAFETY: as s3enc::extend_emit; p < limit so lim = len - p >= 9.
    unsafe {
        let n = ix.n;
        let dp = ix.d.as_ptr();
        let sp = s.sp;
        let len = s.len;
        let p = ip;
        let lim = len - p;
        let room = len - p;
        let mut bl = MM - 1;
        let mut bv = usize::MAX;
        if pr.okp {
            let l = 4 + common::<S>(sp.add(pr.rpos + 4), sp.add(p + 4), lim - 4, room - 4);
            if l > bl {
                bl = l;
                bv = n + pr.rpos;
            }
        }
        if pr.okd {
            let l = ext_dict::<S>(dp, sp, n, pr.pos, p, lim, room);
            if l > bl {
                bl = l;
                bv = pr.pos;
            }
        }
        if bl < MM {
            return false;
        }
        let anchor = s.anchor;
        let mut p = p;
        let vbyte = |v: usize| -> u8 { if v < n { *dp.add(v) } else { *sp.add(v - n) } };
        while p > anchor && bv > 0 && vbyte(bv - 1) == *sp.add(p - 1) {
            p -= 1;
            bv -= 1;
            bl += 1;
        }
        let off = n + p - bv;
        em.seq::<S>(sp, len, anchor, p, bl, off);
        let mend = p + bl;
        if mend >= 2 && mend - 2 + 8 <= len && mend - 2 < s.limit {
            let q = mend - 2;
            let hq = (hmul(rd64(sp.add(q)), 24) >> (64 - PT_BITS)) as usize;
            *s.pt.add(hq) = s.base + q as u32;
        }
        s.ip = mend;
        s.anchor = mend;
        s.run = 0;
        s.done = mend >= s.limit;
        true
    }
}

/// x86-tune E16: the candidate path out of line, so the search loop keeps its registers.
#[inline(never)]
unsafe fn extend_emit_ool<S: Simd>(s: &mut St, ix: &DictIndex, em: &mut Em, ip: usize, pr: &Probe) -> bool {
    // SAFETY: forwarded (extend_emit's contract).
    unsafe { extend_emit::<S>(s, ix, em, ip, pr) }
}

#[inline(always)]
unsafe fn parse1<S: Simd, const V: u32>(sc: &mut EncScratch, src: &[u8], ix: &DictIndex, em: &mut Em) -> usize {
    let len = src.len();
    assert!(sc.pt.len() == 1 << PT_BITS);
    if sc.gen > u32::MAX - (1 << 18) {
        sc.pt.fill(0);
        sc.gen = 1 << 17;
    }
    let base = sc.gen;
    sc.gen += 1 << 17;
    let mut s = St { sp: src.as_ptr(), len, limit: len.saturating_sub(8), ip: 0, anchor: 0, run: 0, pt: sc.pt.as_mut_ptr(), base, done: len < 16 };
    if V & 8 != 0 {
        // x86-tune E8: a tight search loop over locals (page probe with `rel + MIN_OFF <= ip`,
        // dictionary tag only), leaving it only for a candidate; same decisions as below.
        if s.done {
            return s.anchor;
        }
        let (sp, pt, base, limit) = (s.sp, s.pt, s.base, s.limit);
        let tab = ix.tab.as_ptr();
        let (mut ip, mut run, mut anchor) = (s.ip, s.run, s.anchor);
        // One probe at q: (candidate, probe). V & 2: the page hash from the index hash
        // ((x << 24) * P == ((x << 16) * P) << 8, so the page index is bits 44..56 of h).
        macro_rules! probe {
            ($q:expr) => {{
                let q: usize = $q;
                let x = rd64(sp.add(q));
                let h = hmul(x, IX_HSH);
                let hpi = if V & 2 != 0 { ((h >> (64 - PT_BITS - 8)) as usize) & ((1 << PT_BITS) - 1) } else { (hmul(x, 24) >> (64 - PT_BITS)) as usize };
                let e = *pt.add(hpi);
                *pt.add(hpi) = base + q as u32;
                let rel = e.wrapping_sub(base) as usize;
                // u64: rel < 2^32 never overflows, also where usize is 32 bits
                let okd_dist = rel as u64 + MIN_OFF as u64 <= q as u64;
                let rpos = if okd_dist { rel } else { q };
                let okp = okd_dist & (rd32(sp.add(rpos)) == x as u32);
                let slot = *tab.add((h >> (64 - IX_BITS)) as usize);
                let tag = ((h >> (64 - IX_BITS - 16)) & 0xFFFF) as u32;
                let tok = (slot >> 16) == tag;
                (okp | tok, Probe { okp, rpos, okd: tok, pos: (slot & 0xFFFF) as usize })
            }};
        }
        'outer: loop {
            // SAFETY: every probe is at q < limit = len - 8: 8 bytes readable at q;
            // rel + MIN_OFF <= q => rpos < q; hash indexes are below the table sizes.
            let pr = unsafe {
                'srch: {
                    loop {
                        if V & 1 != 0 && run == 0 && ip + 3 < limit {
                            // E9: one streak of 4 probes unrolled (run implicit), skip after.
                            let (c, pr) = probe!(ip);
                            if c {
                                break 'srch pr;
                            }
                            let (c, pr) = probe!(ip + 1);
                            if c {
                                ip += 1;
                                run = 1;
                                break 'srch pr;
                            }
                            let (c, pr) = probe!(ip + 2);
                            if c {
                                ip += 2;
                                run = 2;
                                break 'srch pr;
                            }
                            let (c, pr) = probe!(ip + 3);
                            if c {
                                ip += 3;
                                run = 3;
                                break 'srch pr;
                            }
                            ip += 4;
                            ip += (ip - anchor) >> SKIP_SH;
                        } else {
                            let (c, pr) = probe!(ip);
                            if c {
                                break 'srch pr;
                            }
                            ip += 1;
                            run += 1;
                            if run == 4 {
                                cold_path();
                                ip += (ip - anchor) >> SKIP_SH;
                                run = 0;
                            }
                        }
                        if ip >= limit {
                            break 'outer;
                        }
                    }
                }
            };
            let mut pr = pr;
            pr.okd = pr.okd & ix.probe_rest(pr.pos, ip);
            s.ip = ip;
            s.run = run;
            // SAFETY: ip < limit.
            if (pr.okp | pr.okd) && unsafe { if V & 16 != 0 { extend_emit_ool::<S>(&mut s, ix, em, ip, &pr) } else { extend_emit::<S>(&mut s, ix, em, ip, &pr) } } {
                if s.done {
                    break;
                }
                ip = s.ip;
                anchor = s.anchor;
                run = 0;
                continue;
            }
            ip += 1;
            run += 1;
            if run == 4 {
                ip += (ip - anchor) >> SKIP_SH;
                run = 0;
            }
            if ip >= limit {
                break;
            }
        }
        return s.anchor;
    }
    while !s.done {
        let ip = s.ip;
        if V & 1 != 0 {
            // SAFETY: !done => ip < limit.
            let mut pr = unsafe { probe_at_lazy(&s, ix, ip) };
            if pr.okp | pr.okd {
                pr.okd = pr.okd & ix.probe_rest(pr.pos, ip);
                // SAFETY: as above.
                if (pr.okp | pr.okd) && unsafe { extend_emit::<S>(&mut s, ix, em, ip, &pr) } {
                    continue;
                }
            }
        } else {
            // SAFETY: !done => ip < limit.
            let pr = unsafe { probe_at(&s, ix, ip) };
            // SAFETY: as above.
            if (pr.okp | pr.okd) && unsafe { extend_emit::<S>(&mut s, ix, em, ip, &pr) } {
                continue;
            }
        }
        if V & 2 != 0 {
            // x86-tune E2: the every-4th-miss skip as a (periodic, predictable) branch.
            let ip1 = ip + 1;
            let r1 = s.run + 1;
            if r1 == 4 {
                cold_path();
                let nip = ip1 + ((ip1 - s.anchor) >> SKIP_SH);
                s.ip = nip;
                s.run = 0;
                s.done = nip >= s.limit;
            } else {
                s.ip = ip1;
                s.run = r1;
                s.done = ip1 >= s.limit;
            }
            continue;
        }
        let (nip, nrun) = adv(ip, s.run, s.anchor);
        s.ip = nip;
        s.run = nrun;
        s.done = nip >= s.limit;
    }
    s.anchor
}

/// Exact prefilter: RLE can only win if the literals hold enough 4-byte runs.
#[inline(always)]
fn rle_may_win<S: Simd>(l: &[u8]) -> bool {
    let n = l.len();
    if n < 4 {
        return false;
    }
    let bar = (n * 16) >> 8;
    // SAFETY: run4_count reads below its returned end + 3 <= n.
    let (mut q, mut i) = unsafe { S::run4_count(l.as_ptr(), n) };
    while i + 4 <= n {
        if l[i] == l[i + 1] && l[i + 1] == l[i + 2] && l[i + 2] == l[i + 3] {
            q += 1;
        }
        i += 1;
    }
    2 * q > bar
}

/// RLE literal section as zxc_spl_emit writes it.
fn rle_encode(lits: &[u8], out: &mut Vec<u8>) {
    out.clear();
    let n = lits.len();
    let mut i = 0;
    while i < n {
        let b = lits[i];
        let start = i;
        i += 1;
        while i < n && lits[i] == b {
            i += 1;
        }
        let mut run = i - start;
        if run >= 4 {
            while run >= 4 {
                let c = run.min(131);
                out.push(0x80 | (c - 4) as u8);
                out.push(b);
                run -= c;
            }
            if run > 0 {
                out.push((run - 1) as u8);
                out.extend_from_slice(&lits[i - run..i]);
            }
        } else {
            let ls = start;
            while i < n {
                if i + 3 < n && lits[i] == lits[i + 1] && lits[i + 1] == lits[i + 2] && lits[i + 2] == lits[i + 3] {
                    break;
                }
                i += 1;
            }
            let mut k = ls;
            while k < i {
                let c = (i - k).min(128);
                out.push((c - 1) as u8);
                out.extend_from_slice(&lits[k..k + c]);
                k += c;
            }
        }
    }
}

/// One page. Called only through a level's entry point.
#[inline(always)]
pub(crate) unsafe fn encode_impl<S: Simd, const V: u32>(sc: &mut EncScratch, src: &[u8], ix: &DictIndex, out: &mut Vec<u8>) {
    let len = src.len();
    assert!(len > 0 && len <= sc.max);
    out.clear();
    out.reserve(len + 128);
    // SAFETY: `out` holds len + 128 bytes: literals (<= len, 16 B over-copy) start at 20; the
    // token/offset/extra scratch is sized for any page <= max (EncScratch::for_page); the parse
    // reads src and the padded dictionary within bounds (s3enc::encode).
    unsafe {
        let lit0 = out.as_mut_ptr().add(20);
        let mut em = Em { lit: lit0, tok: sc.toks.as_mut_ptr(), off: sc.offs.as_mut_ptr(), ext: sc.ext.as_mut_ptr(), max_off: 0 };
        let anchor = parse1::<S, V>(sc, src, ix, &mut em);
        let ll = len - anchor;
        core::ptr::copy_nonoverlapping(src.as_ptr().add(anchor), em.lit, ll);
        em.lit = em.lit.add(ll);
        let n_lit = em.lit.offset_from(lit0) as usize;
        let n_seq = em.tok.offset_from(sc.toks.as_ptr()) as usize;
        let n_ext = em.ext.offset_from(sc.ext.as_ptr()) as usize;
        out.set_len(20 + n_lit);
        let lits = &out[20..20 + n_lit];
        let mut enc_lit = 0u8;
        if n_lit > 0 && rle_may_win::<S>(lits) {
            rle_encode(lits, &mut sc.rle);
            if sc.rle.len() + ((n_lit * 16) >> 8) < n_lit {
                enc_lit = 1;
            }
        }
        let off8 = em.max_off <= 255;
        if enc_lit == 1 {
            out.truncate(20);
            out.extend_from_slice(&(sc.rle.len() as u32).to_le_bytes());
            out.extend_from_slice(&sc.rle);
        }
        out[0..8].copy_from_slice(&[1, 0, 0, 0, 0, 0, 0, 0]);
        out[8..12].copy_from_slice(&(n_seq as u32).to_le_bytes());
        out[12..16].copy_from_slice(&(n_lit as u32).to_le_bytes());
        out[16..20].copy_from_slice(&[enc_lit, 0, 0, off8 as u8]);
        let behind0 = out.len();
        out.extend_from_slice(&sc.toks[..n_seq]);
        if off8 {
            let o = out.len();
            out.reserve(n_seq + 16);
            S::narrow_u16(out.as_mut_ptr().add(o), sc.offs.as_ptr(), n_seq);
            out.set_len(o + n_seq);
        } else if V & 4 != 0 && cfg!(target_endian = "little") {
            // x86-tune E4: the u16 offsets are already little-endian: one copy.
            let o = out.len();
            out.reserve(2 * n_seq);
            core::ptr::copy_nonoverlapping(sc.offs.as_ptr() as *const u8, out.as_mut_ptr().add(o), 2 * n_seq);
            out.set_len(o + 2 * n_seq);
        } else {
            for &v in &sc.offs[..n_seq] {
                out.extend_from_slice(&v.to_le_bytes());
            }
        }
        out.extend_from_slice(&sc.ext[..n_ext]);
        while out.len() - behind0 < 32 {
            out.push(0);
        }
        let comp = (out.len() - 8) as u32;
        out[3..7].copy_from_slice(&comp.to_le_bytes());
        out[7] = hdr_check(out);
        if out.len() < len {
            return;
        }
    }
    out.clear();
    out.extend_from_slice(&[0, 0, 0]);
    out.extend_from_slice(&(len as u32).to_le_bytes());
    out.push(0);
    out.extend_from_slice(src);
    out[7] = hdr_check(out);
}
