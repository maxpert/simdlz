//! TEST ORACLE ONLY (the crate's decoder is `zdec`). Previous decoder: POC S3d `vdec` with F = PAD ("v+pad": sd-serial's 4x batch loop, output pad
//! >= 192 B so batches run up to `cap` with one overrun check per batch), specialised: the
//! INL / DICTG / FAST / TAB / SWAR / TBL2 / TWOP branches (all off in v+pad) are removed and
//! DICT is always on (DICTG off), exactly as the v+pad instantiation compiles.
//!
//! Plain Rust, generic over the level's [`Simd`] primitives, used for: literal copies
//! (`copy16`, `copy32`), match copies (`copy32`, `copy16`), short in-output offsets
//! (`rep_pattern`), RLE literal runs (`copy16`, `fill16`). Parsing, varints, every bound
//! check, offsets and the batch control flow are shared scalar code.
//! Corrupt input is an error, never a panic or an out-of-bounds access.

use crate::orig::blk::{hdr_check, E};
use crate::orig::simd::{Kernels, Simd, SimdError, SimdLevel};

/// Output pad the caller must provide past `n`.
pub const OPAD: usize = 192;
const SLACK: usize = 32;

/// A table's dictionary with 32 zero bytes of read padding.
pub struct PadDict {
    buf: Vec<u8>,
    n: usize,
}
impl PadDict {
    pub fn new(d: &[u8]) -> Self {
        let mut buf = Vec::with_capacity(d.len() + SLACK);
        buf.extend_from_slice(d);
        buf.extend_from_slice(&[0; SLACK]);
        PadDict { buf, n: d.len() }
    }
    pub fn len(&self) -> usize {
        self.n
    }
}

pub(crate) struct Spl<'a> {
    pub n_seq: usize,
    pub lits: &'a [u8], // >= n_lit + SLACK readable
    pub n_lit: usize,
    pub tok: &'a [u8],
    pub off: &'a [u8],
    pub off8: bool,
    pub ext: &'a [u8],
}

#[inline]
pub(crate) fn block(src: &[u8]) -> Result<(u8, &[u8]), E> {
    if src.len() < 8 || src[7] != hdr_check(src) || src[1] != 0 || src[2] != 0 {
        return Err(E::Header);
    }
    let comp = u32::from_le_bytes([src[3], src[4], src[5], src[6]]) as usize;
    if src.len() != 8 + comp {
        return Err(E::Header);
    }
    Ok((src[0], &src[8..]))
}

#[inline(always)]
fn rd32(p: &[u8], i: usize) -> u32 {
    u32::from_le_bytes([p[i], p[i + 1], p[i + 2], p[i + 3]])
}

/// RLE literal decode into `rle` (n bytes + 160 of scratch).
#[inline(always)]
fn rle_decode<S: Simd>(sec: &[u8], n: usize, rle: &mut Vec<u8>) -> Result<(), E> {
    rle.clear();
    rle.reserve(n + 160);
    let dst = rle.as_mut_ptr();
    let sp = sec.as_ptr();
    let (mut r, mut w) = (0usize, 0usize);
    let sl = sec.len();
    while r < sl && w < n {
        let t = sec[r];
        r += 1;
        if t < 0x80 {
            let len = t as usize + 1;
            if w + len > n || r + len > sl {
                return Err(E::Corrupt);
            }
            // SAFETY: reads sp[r .. r + roundup16(len)] <= sl + 15, and the caller guarantees
            // >= SLACK readable bytes after `sec`; writes dst[w .. w + roundup16(len)] <= n + 15
            // < capacity n + 160.
            unsafe {
                let mut k = 0;
                while k < len {
                    S::copy16(dst.add(w + k), sp.add(r + k));
                    k += 16;
                }
            }
            r += len;
            w += len;
        } else {
            let len = (t & 0x7F) as usize + 4;
            if w + len > n || r >= sl {
                return Err(E::Corrupt);
            }
            let v = sec[r];
            r += 1;
            // SAFETY: writes dst[w .. w + roundup16(len)] <= n + 15 < capacity.
            unsafe {
                let mut k = 0;
                while k < len {
                    S::fill16(dst.add(w + k), v);
                    k += 16;
                }
            }
            w += len;
        }
    }
    if w != n || r != sl {
        return Err(E::Corrupt);
    }
    // SAFETY: n + SLACK <= capacity; zero the slack so wild literal reads see defined bytes.
    unsafe {
        core::ptr::write_bytes(dst.add(n), 0, SLACK);
        rle.set_len(n + SLACK);
    }
    Ok(())
}

#[inline(always)]
pub(crate) fn parse_spl<'a, S: Simd>(p: &'a [u8], rle: &'a mut Vec<u8>, cap: usize) -> Result<Spl<'a>, E> {
    if p.len() < 12 {
        return Err(E::Header);
    }
    let n_seq = rd32(p, 0) as usize;
    let n_lit_hdr = rd32(p, 4) as usize;
    let (enc_lit, enc_tok, enc_off) = (p[8], p[9], p[11]);
    match enc_tok {
        0 => {}
        2 => return Err(E::Unsupported),
        _ => return Err(E::Corrupt),
    }
    if enc_off > 1 {
        return Err(E::Corrupt);
    }
    let mut q = 12;
    let lit_comp = match enc_lit {
        0 => n_lit_hdr,
        1 => {
            if p.len() < 16 {
                return Err(E::Header);
            }
            q = 16;
            rd32(p, 12) as usize
        }
        2 | 3 => return Err(E::Unsupported),
        _ => return Err(E::Corrupt),
    };
    let avail = p.len() - q;
    let w = if enc_off == 1 { 1u64 } else { 2 };
    let consumed = lit_comp as u64 + n_seq as u64 + n_seq as u64 * w;
    if consumed > avail as u64 || avail - lit_comp < SLACK {
        return Err(E::Corrupt);
    }
    let rest = &p[q + lit_comp..];
    let (tok, rest) = rest.split_at(n_seq);
    let (off, ext) = rest.split_at(n_seq * w as usize);
    let lits: &'a [u8] = if enc_lit == 0 {
        &p[q..]
    } else {
        if n_lit_hdr > cap {
            return Err(E::Overflow);
        }
        rle_decode::<S>(&p[q..q + lit_comp], n_lit_hdr, rle)?;
        &rle[..]
    };
    let n_lit = if enc_lit == 0 { lit_comp } else { n_lit_hdr };
    Ok(Spl { n_seq, lits, n_lit, tok, off, off8: enc_off == 1, ext })
}

#[inline(always)]
fn varint(ext: &[u8], e: &mut usize) -> Result<usize, E> {
    let i = *e;
    let b0 = *ext.get(i).ok_or(E::Corrupt)? as usize;
    if b0 < 0x80 {
        *e = i + 1;
        Ok(b0)
    } else if b0 < 0xC0 {
        let b1 = *ext.get(i + 1).ok_or(E::Corrupt)? as usize;
        *e = i + 2;
        Ok((b0 & 0x3F) | (b1 << 6))
    } else if b0 < 0xE0 {
        if i + 2 >= ext.len() {
            return Err(E::Corrupt);
        }
        *e = i + 3;
        Ok((b0 & 0x1F) | ((ext[i + 1] as usize) << 5) | ((ext[i + 2] as usize) << 13))
    } else {
        Err(E::Corrupt)
    }
}

// ------------------------------------------------------------------ copies

#[inline(always)]
unsafe fn wild16<S: Simd>(d: *mut u8, s: *const u8, n: usize) {
    let mut k = 0;
    loop {
        // SAFETY: caller guarantees roundup16(max(n,1)) bytes readable at s, writable at d.
        unsafe { S::copy16(d.add(k), s.add(k)) };
        k += 16;
        if k >= n {
            break;
        }
    }
}

/// In-output match copy, source dst - off (off >= 1, off <= bytes written before dst).
/// Overshoots up to 31 bytes past `len`; reads only bytes before dst + 16.
#[inline(always)]
unsafe fn copy_internal<S: Simd>(dst: *mut u8, off: usize, len: usize) {
    // SAFETY: caller contract above; the output buffer has OPAD bytes past cap.
    unsafe {
        if off >= 32 {
            let s = dst.sub(off);
            let mut k = 0;
            loop {
                S::copy32(dst.add(k), s.add(k));
                k += 32;
                if k >= len {
                    break;
                }
            }
        } else if off >= 16 {
            let mut k = 0;
            loop {
                S::copy16(dst.add(k), dst.add(k).sub(off));
                k += 16;
                if k >= len {
                    break;
                }
            }
        } else {
            S::rep_pattern(dst, off, len);
        }
    }
}

pub(crate) struct Cx {
    op: *mut u8,
    cap: usize,
    lp: *const u8,
    n_lit: usize,
    lit_lim: usize,
    dend: *const u8,
    dn: usize,
}

/// One sequence with every check (sdec's `seq_careful`).
#[inline(always)]
unsafe fn seq_careful<S: Simd>(cx: &Cx, d: &mut usize, l: &mut usize, ll: usize, ml: usize, off: usize) -> Result<(), E> {
    if cx.n_lit < *l + ll || ll + ml > cx.cap - *d {
        return Err(E::Overflow);
    }
    // SAFETY (all below): d + ll + ml <= cap and the buffer holds cap + OPAD; every 32-byte
    // store starts below d + ll (or m + ml) so ends below cap + 32. Literal reads end below
    // l + ll + 32 <= n_lit + SLACK. Match sources: in-output (off <= m checked) or dictionary.
    unsafe {
        let dst = cx.op.add(*d);
        let ls = cx.lp.add(*l);
        S::copy32(dst, ls);
        if ll > 32 {
            let mut k = 32;
            while k < ll {
                S::copy32(dst.add(k), ls.add(k));
                k += 32;
            }
        }
        *d += ll;
        *l += ll;
        let m = *d;
        if off > m + cx.dn {
            return Err(E::Offset);
        }
        let ind = off > m;
        let special = (ind & (off.wrapping_sub(m) < ml)) | (!ind & (off < 32));
        if special {
            copy_match::<S>(cx, m, off, ml);
        } else {
            let src = (if ind { cx.dend } else { cx.op as *const u8 }).wrapping_add(m).wrapping_sub(off);
            let md = cx.op.add(m);
            S::copy32(md, src);
            if ml > 32 {
                let mut k = 32;
                while k < ml {
                    S::copy32(md.add(k), src.add(k));
                    k += 32;
                }
            }
        }
        *d += ml;
    }
    Ok(())
}

/// General match copy (any offset shape). m = match start (output offset), off <= m + dn.
#[inline(always)]
pub(crate) unsafe fn copy_match<S: Simd>(cx: &Cx, m: usize, off: usize, ml: usize) {
    // SAFETY: caller contract (off <= m + dn; output room as seq_careful / batch bounds).
    unsafe {
        let dst = cx.op.add(m);
        if off <= m {
            copy_internal::<S>(dst, off, ml);
        } else {
            let back = off - m; // <= dn
            let s = cx.dend.sub(back);
            if back >= ml {
                wild16::<S>(dst, s, ml);
            } else {
                wild16::<S>(dst, s, back);
                copy_internal::<S>(dst.add(back), off, ml - back);
            }
        }
    }
}

#[cold]
#[inline(never)]
fn bad_offset() -> E {
    E::Offset
}

#[derive(Clone, Copy, Default)]
pub(crate) struct St {
    i: usize,
    d: usize,
    l: usize,
    e: usize,
}

/// Escaped sequence (ll nibble 15); the level's cold hook calls this.
#[inline(always)]
pub(crate) unsafe fn esc_seq_impl<S: Simd>(cx: &Cx, s: &Spl, st: &mut St, t: u8, off: usize, rem: usize) -> Result<bool, E> {
    let (mut d, mut l, mut e) = (st.d, st.l, st.e);
    let mut ll = (t >> 4) as usize;
    let mut ml = (t & 15) as usize;
    if ll == 15 {
        ll += varint(s.ext, &mut e)?;
    }
    if ml == 15 {
        ml += varint(s.ext, &mut e)?;
    }
    ml += 5;
    if l + ll + rem * 14 > cx.lit_lim || d + ll + ml > cx.cap {
        return Ok(false);
    }
    // SAFETY: checked just above (32-byte copies end below lit_lim + 32 and cap + 32; the
    // remaining unescaped sequences of the batch end below cap + 3 * 33 + 32 < cap + OPAD).
    unsafe {
        let dst = cx.op.add(d);
        let ls = cx.lp.add(l);
        let mut q = 0;
        loop {
            S::copy32(dst.add(q), ls.add(q));
            q += 32;
            if q >= ll {
                break;
            }
        }
        d += ll;
        l += ll;
        if off > d + cx.dn {
            return Err(E::Offset);
        }
        copy_match::<S>(cx, d, off, ml);
    }
    d += ml;
    st.d = d;
    st.l = l;
    st.e = e;
    Ok(true)
}

/// Shared per-batch constants.
struct Bk {
    op: *mut u8,
    opu: usize,
    floor: usize,
    delta: usize,
}

/// Match copy for an unescaped length (ml <= 20). m = match start pointer.
#[inline(always)]
unsafe fn match_short<S: Simd, const CHECK: bool>(cx: &Cx, b: &Bk, m: *mut u8, off: usize, ml: usize) -> Result<(), E> {
    let src0 = (m as usize).wrapping_sub(off);
    if CHECK && src0 < b.floor {
        return Err(bad_offset());
    }
    let ind = src0 < b.opu;
    let back1 = b.opu.wrapping_sub(src0).wrapping_sub(1); // off - m - 1 when ind
    let cross = back1 < ml - 1;
    let slow = (off < 32) | cross;
    // SAFETY (copies): not slow => the source is a dictionary range ending at or before dend
    // (32 B of read pad behind it) or an in-output range starting at op or later (offset
    // checked against floor) and >= 32 bytes back.
    unsafe {
        if slow {
            S::special_copy(cx, m.offset_from(b.op) as usize, off, ml);
        } else {
            let src = (if ind { src0.wrapping_add(b.delta) } else { src0 }) as *const u8;
            S::copy32(m, src);
        }
    }
    Ok(())
}

/// Match copy for an escaped length (ml >= 20).
#[inline(always)]
unsafe fn match_long<S: Simd, const CHECK: bool>(cx: &Cx, b: &Bk, m: *mut u8, off: usize, ml: usize) -> Result<(), E> {
    let src0 = (m as usize).wrapping_sub(off);
    if CHECK && src0 < b.floor {
        return Err(bad_offset());
    }
    let ind = src0 < b.opu;
    let back1 = b.opu.wrapping_sub(src0).wrapping_sub(1);
    let cross = back1 < ml - 1;
    let slow = (off < 32) | cross;
    // SAFETY: as match_short; d + ml <= cap was checked by the caller.
    unsafe {
        if slow {
            S::special_copy(cx, m.offset_from(b.op) as usize, off, ml);
        } else {
            let src = (if ind { src0.wrapping_add(b.delta) } else { src0 }) as *const u8;
            let mut q = 0;
            loop {
                S::copy32(m.add(q), src.add(q));
                q += 32;
                if q >= ml {
                    break;
                }
            }
        }
    }
    Ok(())
}

/// One 4x batch at st (caller checked: i + 4 <= n_seq, batch room). Ok(false) = rolled back.
#[inline(always)]
unsafe fn batch<S: Simd, const OFF8: bool, const CHECK: bool>(cx: &Cx, s: &Spl, st: &mut St) -> Result<bool, E> {
    let op = cx.op;
    let lp = cx.lp;
    let opu = op as usize;
    let b = Bk { op, opu, floor: opu.wrapping_sub(cx.dn), delta: (cx.dend as usize).wrapping_sub(opu) };
    let i = st.i;
    // SAFETY: i + 4 <= n_seq: four token bytes and four offsets are in their sections.
    let toks = u32::from_le_bytes(unsafe { core::ptr::read_unaligned(s.tok.as_ptr().add(i) as *const [u8; 4]) });
    let offs = if OFF8 {
        // SAFETY: as above.
        let x = u32::from_le_bytes(unsafe { core::ptr::read_unaligned(s.off.as_ptr().add(i) as *const [u8; 4]) }) as u64;
        let x = (x | (x << 16)) & 0x0000_FFFF_0000_FFFF;
        (x | (x << 8)) & 0x00FF_00FF_00FF_00FF
    } else {
        // SAFETY: as above.
        u64::from_le_bytes(unsafe { core::ptr::read_unaligned(s.off.as_ptr().add(2 * i) as *const [u8; 8]) })
    };
    let mut e = st.e;
    // SAFETY: st.d <= cap, st.l <= lit_lim (room()).
    let (mut dp, mut lq) = unsafe { (op.add(st.d), lp.add(st.l)) };

    macro_rules! seq {
        ($k:expr, $rem:expr) => {{
            let t = (toks >> (8 * $k)) as u8;
            let off = ((offs >> (16 * $k)) & 0xFFFF) as usize + 1;
            if t >= 0xF0 {
                // SAFETY: dp, lq are inside the output / literal buffers.
                let mut s2 = unsafe { St { i, d: dp.offset_from(op) as usize, l: lq.offset_from(lp) as usize, e } };
                // SAFETY: esc_seq checks its own reserve.
                if !unsafe { S::esc_seq(cx, s, &mut s2, t, off, $rem) }? {
                    return Ok(false);
                }
                // SAFETY: s2.d <= cap, s2.l <= lit_lim.
                unsafe {
                    dp = op.add(s2.d);
                    lq = lp.add(s2.l);
                }
                e = s2.e;
            } else {
                let ll = (t >> 4) as usize;
                // SAFETY: batch entry bound (l + 56 <= lit_lim; output pad covers 4 sequences).
                unsafe {
                    S::copy16(dp, lq);
                    dp = dp.add(ll);
                    lq = lq.add(ll);
                }
                if t & 15 == 15 {
                    let ml = 20 + varint(s.ext, &mut e)?;
                    // SAFETY: dp is inside the output buffer.
                    let d = unsafe { dp.offset_from(op) } as usize;
                    if d + ml > cx.cap {
                        return Ok(false);
                    }
                    // SAFETY: d + ml <= cap.
                    unsafe {
                        match_long::<S, CHECK>(cx, &b, dp, off, ml)?;
                        dp = dp.add(ml);
                    }
                } else {
                    let ml = (t & 15) as usize + 5;
                    // SAFETY: batch bound: d <= cap at entry, unescaped sequences add <= 33 each
                    // and the pad is >= 4 * 33 + 32.
                    unsafe {
                        match_short::<S, CHECK>(cx, &b, dp, off, ml)?;
                        dp = dp.add(ml);
                    }
                }
            }
        }};
    }
    seq!(0u32, 3usize);
    seq!(1u32, 2usize);
    seq!(2u32, 1usize);
    seq!(3u32, 0usize);
    // SAFETY: dp, lq are inside their buffers.
    let d = unsafe { dp.offset_from(op) } as usize;
    if d > cx.cap {
        return Err(E::Overflow);
    }
    st.i = i + 4;
    st.d = d;
    // SAFETY: as above.
    st.l = unsafe { lq.offset_from(lp) } as usize;
    st.e = e;
    Ok(true)
}

/// Room for one more 4x batch at st.
#[inline(always)]
fn room(cx: &Cx, st: &St) -> bool {
    st.d <= cx.cap && st.l + 56 <= cx.lit_lim
}

#[inline(always)]
unsafe fn batches<S: Simd, const OFF8: bool, const CHECK: bool>(cx: &Cx, s: &Spl, st: &mut St, span: usize) -> Result<(), E> {
    while st.i + 4 <= s.n_seq && room(cx, st) && (!CHECK || st.d + cx.dn < span) {
        // SAFETY: the loop condition is batch's contract.
        if !unsafe { batch::<S, OFF8, CHECK>(cx, s, st) }? {
            return Ok(());
        }
    }
    Ok(())
}

#[inline(always)]
unsafe fn off_at<const OFF8: bool>(s: &Spl, i: usize) -> usize {
    let p = s.off.as_ptr();
    // SAFETY: i < n_seq: inside the offset section.
    unsafe {
        if OFF8 {
            *p.add(i) as usize + 1
        } else {
            u16::from_le_bytes([*p.add(2 * i), *p.add(2 * i + 1)]) as usize + 1
        }
    }
}

#[inline(always)]
unsafe fn serial_to<S: Simd, const OFF8: bool>(cx: &Cx, s: &Spl, st: &mut St, stop: usize) -> Result<(), E> {
    let tp = s.tok.as_ptr();
    for i in st.i..stop {
        // SAFETY: i < stop <= n_seq.
        let (t, off) = unsafe { (*tp.add(i), off_at::<OFF8>(s, i)) };
        let mut ll = (t >> 4) as usize;
        let mut ml = (t & 15) as usize;
        if ll == 15 {
            ll += varint(s.ext, &mut st.e)?;
        }
        if ml == 15 {
            ml += varint(s.ext, &mut st.e)?;
        }
        ml += 5;
        // SAFETY: seq_careful checks every bound itself.
        unsafe { seq_careful::<S>(cx, &mut st.d, &mut st.l, ll, ml, off)? };
    }
    st.i = stop;
    Ok(())
}

/// Decode loop: 4x batches (offset-checked while the output plus the dictionary is shorter
/// than the widest offset), a few careful sequences when a batch cannot run.
#[inline(always)]
unsafe fn run<S: Simd, const OFF8: bool>(cx: &Cx, s: &Spl, mut st: St) -> Result<(usize, usize), E> {
    let span = if OFF8 { 256 } else { 65536 };
    // SAFETY (calls): contracts as documented on each callee; cx describes valid buffers.
    unsafe {
        loop {
            if st.d + cx.dn < span {
                batches::<S, OFF8, true>(cx, s, &mut st, span)?;
            }
            if st.d + cx.dn >= span {
                batches::<S, OFF8, false>(cx, s, &mut st, span)?;
            }
            if st.i >= s.n_seq {
                break;
            }
            let stop = (st.i + 4).min(s.n_seq);
            serial_to::<S, OFF8>(cx, s, &mut st, stop)?;
        }
    }
    Ok((st.d, st.l))
}

#[inline(always)]
unsafe fn finish<S: Simd>(cx: &Cx, s: &Spl, n: usize, d: usize, l: usize) -> Result<usize, E> {
    if l > s.n_lit {
        return Err(E::Corrupt);
    }
    let rem = s.n_lit - l;
    if rem != n - d {
        return Err(E::Size);
    }
    // SAFETY: reads lp + l + roundup16(rem) <= n_lit + 15 < lits.len(); writes d + 15 + rem
    // <= n + 15 < n + OPAD.
    unsafe { wild16::<S>(cx.op.add(d), cx.lp.add(l), rem.max(1)) };
    Ok(n)
}

/// Per-thread decoder scratch (RLE literals only, grown on the first RLE page).
#[derive(Default)]
pub struct DecScratch {
    rle: Vec<u8>,
}

/// One page. Called only through a level's entry point.
#[inline(always)]
pub(crate) unsafe fn decode_impl<S: Simd>(sc: &mut DecScratch, src: &[u8], dict: &PadDict, out: &mut [u8], n: usize) -> Result<usize, E> {
    if out.len() < n + OPAD {
        return Err(E::Size);
    }
    let (kind, p) = block(src)?;
    let s = match kind {
        0 => {
            if p.len() != n {
                return Err(E::Size);
            }
            out[..n].copy_from_slice(p);
            return Ok(n);
        }
        1 => parse_spl::<S>(p, &mut sc.rle, n)?,
        2 => return Err(E::Unsupported),
        _ => return Err(E::Type),
    };
    let cx = Cx { op: out.as_mut_ptr(), cap: n, lp: s.lits.as_ptr(), n_lit: s.n_lit, lit_lim: s.lits.len() - SLACK, dend: dict.buf[dict.n..].as_ptr(), dn: dict.n };
    // SAFETY: cx describes buffers whose sizes parse_spl and the check above established: out
    // holds n + OPAD, lits n_lit + SLACK, the dictionary SLACK bytes of pad; tok holds n_seq
    // bytes, off n_seq * width; ext is a bounds-checked slice.
    unsafe {
        let (d, l) = if s.off8 { run::<S, true>(&cx, &s, St::default())? } else { run::<S, false>(&cx, &s, St::default())? };
        finish::<S>(&cx, &s, n, d, l)
    }
}

/// The previous decoder (POC S3d `vdec::<PAD>`), kept as a differential test oracle for
/// [`crate::Decoder`]. Not for production use.
#[doc(hidden)]
pub struct OracleDecoder {
    k: &'static Kernels,
    s: DecScratch,
}

impl OracleDecoder {
    pub fn new() -> Result<Self, SimdError> {
        Ok(OracleDecoder { k: Kernels::from_env_or_detect()?, s: DecScratch::default() })
    }
    pub fn with_level(level: SimdLevel) -> Result<Self, SimdError> {
        Ok(OracleDecoder { k: Kernels::for_level(level)?, s: DecScratch::default() })
    }
    pub fn with_kernels(k: &'static Kernels) -> Self {
        OracleDecoder { k, s: DecScratch::default() }
    }
    pub fn level(&self) -> SimdLevel {
        self.k.level()
    }
    /// Decodes one block of exactly `n` bytes into out[..n]; out.len() >= n + OPAD.
    pub fn decode(&mut self, src: &[u8], dict: &PadDict, out: &mut [u8], n: usize) -> Result<usize, E> {
        // SAFETY: the table's level is available; decode_impl checks every input bound.
        unsafe { (self.k.oracle_decode)(&mut self.s, src, dict, out, n) }
    }
}
