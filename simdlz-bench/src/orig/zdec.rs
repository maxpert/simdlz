//! The decoder: a port of zxc-C 1.1.0's SPL decode loop (`zxc_decode_block_spl_impl`,
//! `DECODE_SPL_BATCH_4X` / `DECODE_SPL_SEQ`, the 1x wild-copy tail, the exact tail), from POC
//! S4d `zport.rs`, variant `zport+pad` (`d_end = dst + n + 192`: the 4x and 1x loops may use the
//! caller's 192-byte pad; a failed batch reserve is `Overflow`, as C's fast variant).
//!
//! Generic over the level's [`Simd`] primitives: `copy16`, `copy32`, `fill16` (fill runs),
//! `overlap_short` / `overlap_run32` (in-output offsets 2..31). Everything else (parse,
//! varints, every bound and offset check, the loop structure) is shared plain Rust; the SPL body
//! is one `#[inline(never)]` function per level (`Simd::zspl`), compiled with the level's
//! features.
//!
//! Dictionary: as `zxc_decompress_block` with a dictionary, the decoder owns a contiguous
//! `[dict | page]` buffer (the dictionary is copied in once per [`ZDict`] id), so a match source
//! is always `d_ptr - off` and the only offset check is `d_ptr - d_floor < off`.
//! - [`Decoder::decode_into`] copies the page out (zport+pad);
//! - [`Decoder::decode_ref`] returns the page in place from that buffer (zport+pad+ref; not a
//!   zxc-C API).
//!
//! With an empty dictionary `decode_into` decodes straight into the caller's buffer.
//!
//! Corrupt input is an error, never a panic or an out-of-bounds access: every check of the C
//! safe paths is kept (the varint sentinel included).

use core::hint::cold_path;
use core::ptr;
use std::sync::atomic::{AtomicU64, Ordering};

use crate::orig::blk::E;
use crate::orig::dec::{block, parse_spl, Spl};
use crate::orig::simd::{Kernels, Simd, SimdError, SimdLevel};

/// Output pad the caller of [`Decoder::decode_into`] provides past `n` (bytes `n .. n + ZPAD`
/// of `out` may be overwritten).
pub const ZPAD: usize = 192;
const PAD_SIZE: usize = 32; // ZXC_PAD_SIZE
const MAX_SEQ_OUT: usize = 33; // ZXC_SPL_MAX_INLINE_OUT_PER_SEQ
const MARGIN_4X: usize = 4 * MAX_SEQ_OUT + PAD_SIZE + 4; // d_margin_4x = 168
const LIT_MARGIN_4X: usize = 56; // 4 * (ZXC_TOKEN_LL_MASK - 1)
const VARINT_INVALID: usize = 2 << 21; // 2 * ZXC_BLOCK_SIZE_MAX
const MIN_ML: usize = 5;
const MAX_INLINE_ML: usize = 19;
/// Buffer tail past n: >= ZPAD, plus room for the 32-byte pattern reads.
const BTAIL: usize = 256;
/// The page start in the decoder's own buffer sits at `PAGE_PHASE` modulo `LINE` bytes, whatever
/// the dictionary length. A 32-byte match read that starts in the last 32 bytes of the dictionary
/// then never straddles a cache line between dictionary and page: on Apple M3 such a straddle
/// with output bytes in the second line costs ~30 cycles per read (measured: one samba page,
/// 329 sequences reading 7 bytes before the page start, 8.6x slower when the page started at
/// offsets 63, 0..6 of a line, normal at 7..62; README in the regression notes).
const LINE: usize = 64;
const PAGE_PHASE: usize = 32;
/// x86-tune POC probe: overrides PAGE_PHASE when < 64 (set by the harness only).
static PHASE_PROBE: AtomicU64 = AtomicU64::new(u64::MAX);
#[doc(hidden)]
pub fn set_page_phase_for_tests(p: u64) {
    PHASE_PROBE.store(p, Ordering::Relaxed);
}
/// Largest dictionary (the format's 16-bit offsets).
pub const ZDICT_MAX: usize = 65535;

static NEXT_ID: AtomicU64 = AtomicU64::new(1);

/// A table's dictionary with an id, so a decoder copies it into its buffer once.
pub struct ZDict {
    d: Vec<u8>,
    id: u64,
}

impl ZDict {
    /// # Panics
    /// If `d` is longer than [`ZDICT_MAX`] (a configuration error, not an input error).
    pub fn new(d: &[u8]) -> Self {
        assert!(d.len() <= ZDICT_MAX, "dictionary longer than 65535 bytes");
        ZDict { d: d.to_vec(), id: NEXT_ID.fetch_add(1, Ordering::Relaxed) }
    }
    pub fn len(&self) -> usize {
        self.d.len()
    }
    pub fn is_empty(&self) -> bool {
        self.d.is_empty()
    }
    pub fn bytes(&self) -> &[u8] {
        &self.d
    }
}

/// Per-decoder state: lazy RLE scratch and the `[dict | page]` buffer.
///
/// The buffer is `bounce[lead .. lead + blen]` (`blen = dn + n + BTAIL`); `lead < LINE` puts the
/// page start at `PAGE_PHASE` modulo `LINE`.
#[derive(Default)]
pub struct ZScratch {
    rle: Vec<u8>,
    bounce: Vec<u8>,
    bid: u64,
    bn: usize,
    lead: usize,
    blen: usize,
}

impl ZScratch {
    /// Makes the buffer hold `dict` then at least `n + BTAIL` bytes. Never writes the dictionary
    /// part afterwards (the decoder only writes from `dn` on).
    #[inline(always)]
    fn prepare(&mut self, dict: &ZDict, n: usize) {
        let dn = dict.d.len();
        if self.bid != dict.id || self.bn != dn || self.blen < dn + n + BTAIL {
            cold_path();
            let blen = dn + n + BTAIL;
            self.bounce.clear();
            self.bounce.resize(blen + LINE, 0);
            let at = (self.bounce.as_ptr() as usize).wrapping_add(dn) % LINE;
            let pp = PHASE_PROBE.load(Ordering::Relaxed);
            let phase = if pp < LINE as u64 { pp as usize } else { PAGE_PHASE };
            let lead = (phase + LINE - at) % LINE;
            self.bounce[lead..lead + dn].copy_from_slice(&dict.d);
            self.lead = lead;
            self.blen = blen;
            self.bid = dict.id;
            self.bn = dn;
        }
    }
    /// The `[dict | page | tail]` buffer.
    #[inline(always)]
    fn buf(&self) -> &[u8] {
        &self.bounce[self.lead..self.lead + self.blen]
    }
    #[inline(always)]
    fn buf_mut(&mut self) -> &mut [u8] {
        &mut self.bounce[self.lead..self.lead + self.blen]
    }
    fn bytes(&self) -> usize {
        self.rle.capacity() + self.bounce.capacity()
    }
}

// ------------------------------------------------------------------ copies (plain Rust over S)

/// zxc_wild_copy32: at least one chunk, overshoot <= 31.
#[inline(always)]
unsafe fn wild_copy32<S: Simd>(mut d: *mut u8, mut s: *const u8, len: usize) {
    // SAFETY: caller guarantees roundup32(max(len, 1)) bytes readable at s and writable at d.
    unsafe {
        S::copy32(d, s);
        if len > 32 {
            cold_path();
            let mut rem = len - 32;
            d = d.add(32);
            s = s.add(32);
            while rem > 32 {
                S::copy32(d, s);
                d = d.add(32);
                s = s.add(32);
                rem -= 32;
            }
            S::copy32(d, s);
        }
    }
}

/// 32 bytes of `b` at d.
#[inline(always)]
unsafe fn splat32<S: Simd>(d: *mut u8, b: u8) {
    // SAFETY: caller guarantees 32 writable bytes at d.
    unsafe {
        S::fill16(d, b);
        S::fill16(d.add(16), b);
    }
}

/// zxc_decode_fill_run (off == 1).
#[inline(always)]
unsafe fn fill_run<S: Simd>(d: *mut u8, b: u8, ml: usize) {
    // SAFETY: caller guarantees d .. d + roundup32(ml) + 32 writable.
    unsafe {
        splat32::<S>(d, b);
        if ml > 32 {
            cold_path();
            let mut p = d;
            let last = d.add(ml - 32);
            loop {
                p = p.add(32);
                splat32::<S>(p, b);
                if p >= last {
                    break;
                }
            }
        }
    }
}

/// zxc_decode_copy_match (any ml).
#[inline(always)]
unsafe fn copy_match<S: Simd>(d: *mut u8, off: usize, ml: usize) {
    // SAFETY: caller contract of spl_impl (off checked against the floor; output room).
    unsafe {
        if off >= 32 {
            wild_copy32::<S>(d, d.sub(off), ml);
        } else if off == 1 {
            fill_run::<S>(d, *d.sub(1), ml);
        } else {
            S::overlap_run32(d, off, ml);
        }
    }
}

/// zxc_decode_copy_match_short (ml <= 32).
#[inline(always)]
unsafe fn copy_match_short<S: Simd>(d: *mut u8, off: usize, ml: usize) {
    // SAFETY: as copy_match.
    unsafe {
        // C: LIKELY(off >= 32)
        if off >= 32 {
            S::copy32(d, d.sub(off));
        } else if off == 1 {
            cold_path();
            fill_run::<S>(d, *d.sub(1), ml);
        } else {
            cold_path();
            S::overlap_short(d, off, ml);
        }
    }
}

#[inline(always)]
unsafe fn copy_match_spl<S: Simd>(d: *mut u8, off: usize, ml: usize) {
    // SAFETY: as copy_match.
    unsafe {
        if ml <= MAX_INLINE_ML {
            copy_match_short::<S>(d, off, ml);
        } else {
            copy_match::<S>(d, off, ml);
        }
    }
}

/// zxc_decode_copy_match_exact: no overshoot; overlapping runs by doubling. Plain Rust.
#[inline(never)]
unsafe fn copy_match_exact(d: *mut u8, off: usize, ml: usize) {
    // SAFETY: caller guarantees off <= bytes before d in the buffer and ml writable at d.
    unsafe {
        let s = d.sub(off);
        if off >= ml {
            ptr::copy_nonoverlapping(s, d, ml);
        } else if ml < 16 {
            for i in 0..ml {
                *d.add(i) = *s.add(i);
            }
        } else {
            let mut n = off;
            ptr::copy_nonoverlapping(s, d, n);
            while n <= ml - n {
                ptr::copy_nonoverlapping(d, d.add(n), n);
                n <<= 1;
            }
            ptr::copy_nonoverlapping(d, d.add(n), ml - n);
        }
    }
}

/// zxc_read_varint: VARINT_INVALID on a short or out-of-spec varint (never reads past end).
#[inline(always)]
unsafe fn rvarint(e: &mut *const u8, end: *const u8) -> usize {
    let p = *e;
    // SAFETY: every read is below `end`, checked before it.
    unsafe {
        if p >= end {
            return VARINT_INVALID;
        }
        let b0 = *p as usize;
        if b0 < 0x80 {
            *e = p.add(1);
            return b0;
        }
        if b0 < 0xC0 {
            if p.add(1) >= end {
                *e = end;
                return VARINT_INVALID;
            }
            *e = p.add(2);
            return (b0 & 0x3F) | ((*p.add(1) as usize) << 6);
        }
        if b0 < 0xE0 {
            if p.add(2) >= end {
                *e = end;
                return VARINT_INVALID;
            }
            *e = p.add(3);
            return (b0 & 0x1F) | ((*p.add(1) as usize) << 5) | ((*p.add(2) as usize) << 13);
        }
    }
    *e = end;
    VARINT_INVALID
}

#[inline(always)]
fn le32(p: *const u8) -> u32 {
    // SAFETY: callers pass a pointer with 4 readable bytes.
    u32::from_le(unsafe { ptr::read_unaligned(p as *const u32) })
}
#[inline(always)]
fn le64(p: *const u8) -> u64 {
    // SAFETY: callers pass a pointer with 8 readable bytes.
    u64::from_le(unsafe { ptr::read_unaligned(p as *const u64) })
}

/// The SPL body. Returns the decoded size.
///
/// # Safety
/// `cap` bytes writable at dst, plus 32 readable past every pattern source (the buffers here
/// hold n + ZPAD (caller) or n + BTAIL (own buffer) with cap = n + ZPAD); with DICT, `dn`
/// initialized bytes before dst in the same allocation; `s` as `parse_spl` returns it
/// (lits.len() >= n_lit + 32; tok n_seq bytes; off n_seq * width bytes). Called only from the
/// level's `zspl` entry.
#[inline(always)]
pub(crate) unsafe fn spl_impl<S: Simd, const V: u32, const PAD: bool, const DICT: bool, const OFF8: bool>(s: &Spl, dst: *mut u8, cap: usize, dn: usize) -> Result<usize, E> {
    // Opaque capacity: with a constant cap LLVM rewrites d_ptr as base + index (one more add
    // per cursor update) to compare against an immediate.
    let cap = if V & 4 != 0 { cap } else { core::hint::black_box(cap) };
    let dict_size = if DICT { dn } else { 0 };
    // SAFETY (whole body): pointer arithmetic stays inside the buffers described above; every
    // copy is preceded by the C safe paths' bound checks (batch entry margins, escape reserves,
    // 1x reserve, exact checks), and every offset is checked against d_floor while
    // d_ptr < d_bounds (past it no encodable offset reaches below d_floor).
    unsafe {
        let lp0 = s.lits.as_ptr();
        let mut l_ptr = lp0;
        let l_end = lp0.add(s.n_lit);
        // RAW: lits runs to the payload end; RLE: n_lit + 32. Either way C's zxc_raw_lit_stop.
        let reach = LIT_MARGIN_4X + PAD_SIZE;
        let l_stop = if s.lits.len() < reach { lp0 } else { lp0.add((s.lits.len() - reach).min(s.n_lit) + 1) };
        let mut t_ptr = s.tok.as_ptr();
        let mut o_ptr = s.off.as_ptr();
        let mut e_ptr = s.ext.as_ptr();
        let e_end = e_ptr.add(s.ext.len());
        let mut d_ptr = dst;
        let d_end = dst.add(cap);
        let d_floor = (dst as *const u8).wrapping_sub(dict_size);
        let d_end_safe = if cap > MARGIN_4X { d_end.sub(MARGIN_4X) } else { dst };
        let off_span: usize = if OFF8 { 1 << 8 } else { 1 << 16 };
        let span = if dict_size >= off_span { 0 } else { off_span - dict_size };
        let d_bounds = if span >= cap { d_end } else { dst.add(span) };
        let mut n_seq = s.n_seq;

        macro_rules! seq {
            ($ll:expr, $ml:expr, $off:expr, $reserve:expr, $nrem:expr, $safe:expr, $lb:lifetime) => {{
                let mut ll: usize = $ll;
                let mut ml: usize = $ml;
                let off: usize = $off;
                if ll == 15 {
                    cold_path();
                    ll += rvarint(&mut e_ptr, e_end);
                    let reserve: usize = $reserve;
                    if (ll + reserve) as isize > l_end.offset_from(l_ptr) || ll + ml + MIN_ML + $nrem * MAX_SEQ_OUT + PAD_SIZE > d_end.offset_from(d_ptr) as usize {
                        if PAD {
                            return Err(E::Overflow);
                        }
                        break $lb false;
                    }
                    wild_copy32::<S>(d_ptr, l_ptr, ll);
                } else {
                    S::copy16(d_ptr, l_ptr);
                }
                l_ptr = l_ptr.add(ll);
                d_ptr = d_ptr.add(ll);
                if ml == 15 {
                    cold_path();
                    ml += rvarint(&mut e_ptr, e_end);
                    if ml + MIN_ML + $nrem * MAX_SEQ_OUT + PAD_SIZE > d_end.offset_from(d_ptr) as usize {
                        if PAD {
                            return Err(E::Overflow);
                        }
                        break $lb false;
                    }
                    ml += MIN_ML;
                    if $safe && (d_ptr as usize - d_floor as usize) < off {
                        return Err(E::Offset);
                    }
                    copy_match::<S>(d_ptr, off, ml);
                } else {
                    ml += MIN_ML;
                    if $safe && (d_ptr as usize - d_floor as usize) < off {
                        return Err(E::Offset);
                    }
                    copy_match_short::<S>(d_ptr, off, ml);
                }
                d_ptr = d_ptr.add(ml);
            }};
        }
        macro_rules! batch {
            ($safe:expr, $lb:lifetime) => {{
                let tokens = le32(t_ptr) as usize;
                t_ptr = t_ptr.add(4);
                let offs: u64 = if OFF8 {
                    let x = le32(o_ptr) as u64;
                    o_ptr = o_ptr.add(4);
                    let x = (x | (x << 16)) & 0x0000_FFFF_0000_FFFF;
                    (x | (x << 8)) & 0x00FF_00FF_00FF_00FF
                } else {
                    let x = le64(o_ptr);
                    o_ptr = o_ptr.add(8);
                    x
                };
                seq!((tokens & 0xF0) >> 4, tokens & 0x0F, 1 + (offs & 0xFFFF) as usize, ((tokens >> 12) & 0xF) + ((tokens >> 20) & 0xF) + ((tokens >> 28) & 0xF), 3, $safe, $lb);
                seq!((tokens & 0xF000) >> 12, (tokens & 0xF00) >> 8, 1 + ((offs >> 16) & 0xFFFF) as usize, ((tokens >> 20) & 0xF) + ((tokens >> 28) & 0xF), 2, $safe, $lb);
                seq!((tokens & 0xF0_0000) >> 20, (tokens & 0x0F_0000) >> 16, 1 + ((offs >> 32) & 0xFFFF) as usize, (tokens >> 28) & 0xF, 1, $safe, $lb);
                seq!((tokens >> 28) & 0xF, (tokens >> 24) & 0x0F, 1 + (offs >> 48) as usize, 0, 0, $safe, $lb);
                n_seq -= 4;
            }};
        }

        // SAFE loop: offsets checked until d_bounds. A failed reserve returns Overflow (PAD) or
        // rolls the batch back and goes on with the 1x loops (strict; not instantiated).
        let mut rolled = false;
        while n_seq >= 4 && d_ptr < d_end_safe && l_ptr < l_stop && d_ptr < d_bounds {
            let (t_s, o_s, e_s, d_s, l_s) = (t_ptr, o_ptr, e_ptr, d_ptr, l_ptr);
            let ok = 'b: {
                batch!(true, 'b);
                true
            };
            if !ok {
                (t_ptr, o_ptr, e_ptr, d_ptr, l_ptr) = (t_s, o_s, e_s, d_s, l_s);
                rolled = true;
                break;
            }
        }
        // FAST loop: no encodable offset reaches below d_floor.
        while !rolled && n_seq >= 4 && d_ptr < d_end_safe && l_ptr < l_stop {
            let (t_s, o_s, e_s, d_s, l_s) = (t_ptr, o_ptr, e_ptr, d_ptr, l_ptr);
            let ok = 'f: {
                batch!(false, 'f);
                true
            };
            if !ok {
                (t_ptr, o_ptr, e_ptr, d_ptr, l_ptr) = (t_s, o_s, e_s, d_s, l_s);
                break;
            }
        }
        if l_ptr > l_end {
            return Err(E::Corrupt);
        }
        // 1x fast path (wild copies), rolls back to the exact path near the end.
        while n_seq > 0 {
            let (t_save, o_save, e_save) = (t_ptr, o_ptr, e_ptr);
            let token = *t_ptr as usize;
            t_ptr = t_ptr.add(1);
            let off = 1 + if OFF8 {
                let v = *o_ptr as usize;
                o_ptr = o_ptr.add(1);
                v
            } else {
                let v = u16::from_le(ptr::read_unaligned(o_ptr as *const u16)) as usize;
                o_ptr = o_ptr.add(2);
                v
            };
            let mut ll = token >> 4;
            let mut ml = token & 15;
            if ll == 15 {
                ll += rvarint(&mut e_ptr, e_end);
            }
            if ml == 15 {
                ml += rvarint(&mut e_ptr, e_end);
            }
            ml += MIN_ML;
            if ll + ml + PAD_SIZE > d_end.offset_from(d_ptr) as usize || ll > l_end.offset_from(l_ptr) as usize {
                t_ptr = t_save;
                o_ptr = o_save;
                e_ptr = e_save;
                break;
            }
            if ll < 15 {
                S::copy16(d_ptr, l_ptr);
            } else {
                wild_copy32::<S>(d_ptr, l_ptr, ll);
            }
            l_ptr = l_ptr.add(ll);
            d_ptr = d_ptr.add(ll);
            if d_ptr < d_bounds && (d_ptr as usize - d_floor as usize) < off {
                return Err(E::Offset);
            }
            copy_match_spl::<S>(d_ptr, off, ml);
            d_ptr = d_ptr.add(ml);
            n_seq -= 1;
        }
        // Exact path.
        while n_seq > 0 {
            let token = *t_ptr as usize;
            t_ptr = t_ptr.add(1);
            let off = 1 + if OFF8 {
                let v = *o_ptr as usize;
                o_ptr = o_ptr.add(1);
                v
            } else {
                let v = u16::from_le(ptr::read_unaligned(o_ptr as *const u16)) as usize;
                o_ptr = o_ptr.add(2);
                v
            };
            let mut ll = token >> 4;
            let mut ml = token & 15;
            if ll == 15 {
                ll += rvarint(&mut e_ptr, e_end);
            }
            if ml == 15 {
                ml += rvarint(&mut e_ptr, e_end);
            }
            ml += MIN_ML;
            if ll + ml > d_end.offset_from(d_ptr) as usize || ll > l_end.offset_from(l_ptr) as usize {
                return Err(E::Overflow);
            }
            ptr::copy_nonoverlapping(l_ptr, d_ptr, ll);
            l_ptr = l_ptr.add(ll);
            d_ptr = d_ptr.add(ll);
            if (d_ptr as usize - d_floor as usize) < off {
                return Err(E::Offset);
            }
            copy_match_exact(d_ptr, off, ml);
            d_ptr = d_ptr.add(ml);
            n_seq -= 1;
        }
        if d_ptr > d_end {
            return Err(E::Overflow);
        }
        let rem = l_end.offset_from(l_ptr) as usize;
        if rem > d_end.offset_from(d_ptr) as usize {
            return Err(E::Overflow);
        }
        ptr::copy_nonoverlapping(l_ptr, d_ptr, rem);
        d_ptr = d_ptr.add(rem);
        Ok(d_ptr.offset_from(dst) as usize)
    }
}

/// x86-tune D1: copies exactly `n` bytes from s to d (non-overlapping), 64 bytes per step with
/// the level's copies, then 16-byte steps, then a byte tail.
#[inline(always)]
unsafe fn copy_out<S: Simd>(d: *mut u8, s: *const u8, n: usize) {
    // SAFETY: caller guarantees n readable at s, n writable at d, no overlap; every access
    // below is inside [0, n).
    unsafe {
        let mut i = 0;
        while i + 64 <= n {
            S::copy32(d.add(i), s.add(i));
            S::copy32(d.add(i + 32), s.add(i + 32));
            i += 64;
        }
        while i + 16 <= n {
            S::copy16(d.add(i), s.add(i));
            i += 16;
        }
        while i < n {
            *d.add(i) = *s.add(i);
            i += 1;
        }
    }
}

/// `decode_into` body (zport+pad `decode::<true>`). Called only through a level's entry point.
#[inline(always)]
pub(crate) unsafe fn into_impl<S: Simd, const V: u32>(z: &mut ZScratch, src: &[u8], dict: &ZDict, out: &mut [u8], n: usize) -> Result<usize, E> {
    let need = n + ZPAD;
    if out.len() < need {
        return Err(E::Size);
    }
    let dn = dict.d.len();
    if dn != 0 {
        z.prepare(dict, n);
    }
    let (kind, p) = block(src)?;
    match kind {
        0 => {
            if p.len() != n {
                return Err(E::Size);
            }
            out[..n].copy_from_slice(p);
            return Ok(n);
        }
        1 => {}
        2 => return Err(E::Unsupported),
        _ => return Err(E::Type),
    }
    let s = parse_spl::<S>(p, &mut z.rle, n)?;
    if V & 2 != 0 && dn != 0 {
        // x86-tune D2: ask for the copy-out destination's lines before decoding, so their
        // fills overlap the decode instead of stalling the copy.
        let o = out.as_ptr();
        let mut k = 0;
        while k < n {
            // SAFETY: o + k is inside out (k < n <= out.len()); a prefetch never faults.
            unsafe { S::prefetch_w(o.add(k)) };
            k += 64;
        }
    }
    let r = if dn == 0 {
        // SAFETY: out holds `need` bytes (checked), cap = need; see spl_impl.
        unsafe {
            if s.off8 {
                S::zspl::<V, false, true>(&s, out.as_mut_ptr(), need, 0)
            } else {
                S::zspl::<V, false, false>(&s, out.as_mut_ptr(), need, 0)
            }
        }?
    } else {
        // [dict | output] buffer, as zxc_decompress_block with a dictionary.
        let base = z.bounce[z.lead + dn..z.lead + z.blen].as_mut_ptr();
        // SAFETY: the buffer holds dn dictionary bytes then n + BTAIL > need bytes.
        let k = unsafe {
            if s.off8 {
                S::zspl::<V, true, true>(&s, base, need, dn)
            } else {
                S::zspl::<V, true, false>(&s, base, need, dn)
            }
        }?;
        if k == n {
            if V & 1 != 0 {
                // x86-tune D1: copy out with the level's 32-byte copies (no libc memcpy).
                copy_out::<S>(out.as_mut_ptr(), z.buf()[dn..dn + n].as_ptr(), n);
            } else {
                out[..n].copy_from_slice(&z.buf()[dn..dn + n]);
            }
        }
        k
    };
    if r != n {
        return Err(E::Size);
    }
    Ok(n)
}

/// `decode_ref` body (zport+pad+ref): the page is left at `bounce[dn .. dn + n]`.
#[inline(always)]
pub(crate) unsafe fn ref_impl<S: Simd, const V: u32>(z: &mut ZScratch, src: &[u8], dict: &ZDict, n: usize) -> Result<(), E> {
    let need = n + ZPAD;
    let dn = dict.d.len();
    z.prepare(dict, n);
    let (kind, p) = block(src)?;
    match kind {
        0 => {
            if p.len() != n {
                return Err(E::Size);
            }
            z.buf_mut()[dn..dn + n].copy_from_slice(p);
            return Ok(());
        }
        1 => {}
        2 => return Err(E::Unsupported),
        _ => return Err(E::Type),
    }
    let s = parse_spl::<S>(p, &mut z.rle, n)?;
    let base = z.bounce[z.lead + dn..z.lead + z.blen].as_mut_ptr();
    // SAFETY: the buffer holds dn dictionary bytes then n + BTAIL > need bytes.
    let k = unsafe {
        match (dn == 0, s.off8) {
            (true, true) => S::zspl::<V, false, true>(&s, base, need, 0),
            (true, false) => S::zspl::<V, false, false>(&s, base, need, 0),
            (false, true) => S::zspl::<V, true, true>(&s, base, need, dn),
            (false, false) => S::zspl::<V, true, false>(&s, base, need, dn),
        }
    }?;
    if k != n {
        return Err(E::Size);
    }
    Ok(())
}

/// A decoder bound to one SIMD level, chosen once at construction.
pub struct Decoder {
    k: &'static Kernels,
    fi: crate::orig::simd::IntoFn,
    fr: crate::orig::simd::RefFn,
    z: ZScratch,
}

impl Decoder {
    /// `SIMDLZ_SIMD` if set, otherwise the best level this CPU supports.
    pub fn new() -> Result<Self, SimdError> {
        let k = Kernels::from_env_or_detect()?;
        Ok(Decoder { k, fi: k.decode_into, fr: k.decode_ref, z: ZScratch::default() })
    }
    pub fn with_level(level: SimdLevel) -> Result<Self, SimdError> {
        let k = Kernels::for_level(level)?;
        Ok(Decoder { k, fi: k.decode_into, fr: k.decode_ref, z: ZScratch::default() })
    }
    pub fn with_kernels(k: &'static Kernels) -> Self {
        Decoder { k, fi: k.decode_into, fr: k.decode_ref, z: ZScratch::default() }
    }
    /// x86-tune POC: decoder variant `v` (0 = the default entries) of a level.
    #[doc(hidden)]
    pub fn with_variant(level: SimdLevel, v: u32) -> Result<Self, SimdError> {
        let k = Kernels::for_level(level)?;
        Ok(Decoder { k, fi: k.into_v[v as usize], fr: k.ref_v[v as usize], z: ZScratch::default() })
    }
    pub fn level(&self) -> SimdLevel {
        self.k.level()
    }

    /// Decodes one block of exactly `n` bytes into `out[..n]`. `out.len() >= n + ZPAD`; bytes
    /// `n .. n + ZPAD` of `out` may be overwritten. Any other input is an `Err`.
    pub fn decode_into(&mut self, src: &[u8], dict: &ZDict, out: &mut [u8], n: usize) -> Result<usize, E> {
        // SAFETY: the table's level is available; into_impl checks every input bound.
        unsafe { (self.fi)(&mut self.z, src, dict, out, n) }
    }

    /// Decodes one block of exactly `n` bytes into the decoder's own `[dict | page]` buffer and
    /// returns the page, borrowed until the next call (no copy-out).
    pub fn decode_ref(&mut self, src: &[u8], dict: &ZDict, n: usize) -> Result<&[u8], E> {
        // SAFETY: as decode_into.
        unsafe { (self.fr)(&mut self.z, src, dict, n) }?;
        let dn = dict.d.len();
        Ok(&self.z.buf()[dn..dn + n])
    }

    /// Heap bytes the decoder holds (RLE scratch + `[dict | page]` buffer capacities).
    pub fn scratch_bytes(&self) -> usize {
        self.z.bytes()
    }

    /// Test hook: the whole `[dict | page | tail]` buffer.
    #[doc(hidden)]
    pub fn buffer_for_tests(&self) -> &[u8] {
        self.z.buf()
    }
}
