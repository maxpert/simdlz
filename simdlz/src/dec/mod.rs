//! The decoder: two sequence loops, one for blocks without a dictionary and one for blocks with
//! one.
//!
//! - [`seqs_plain`] works in two steps. It turns the tokens and extras of a batch of groups into
//!   lengths, checks the batch's totals once, then copies. It never reads a byte of the output
//!   that it has not written, so the output may be uninitialised.
//! - [`seqs_dict`] parses and copies one sequence at a time, behind the dictionary in the
//!   context's own initialised buffer. It is a port of the sequence decode loop of ZXC 1.1.0.
//!
//! Both are generic over the level's [`Simd`] primitives and the offset width, and compiled once
//! per level. Near the end of the literals or of the output they hand over to
//! [`exact_seqs`], which copies exactly the bytes asked for.
//!
//! Corrupt input is an error, never a panic or an access out of bounds.

use core::hint::cold_path;
use core::ops::Range;
use core::ptr;

use crate::format::{
    block, group_len, offset_bits, offsets_len, sections, Block, Sections, LIT_SLACK, W12, W16, W8,
};
use crate::simd::{GroupLengths, Simd, MATCH_BASE, PLAIN_CAP, SIMD_COPY_OUT};
use crate::Error;

/// Working room past `n` that the loops may write into (`decompressed_buffer_len` is `n + ZPAD`).
/// A valid block never needs more than this in `seqs_dict`, so that running out of room means the
/// block is corrupt.
pub(crate) const ZPAD: usize = 192;
/// Bytes past the block start of a decoder's own buffer: `ZPAD`, plus room for the 32-byte
/// pattern reads that start below the capacity.
pub(crate) const BTAIL: usize = 256;

/// The shortest match.
const MIN_MATCH: usize = 5;
/// What `read_varint` returns for a varint it cannot read: longer than any block.
const VARINT_INVALID: usize = 1 << 22;

// ------------------------------------------------------------------ parsing

/// Reads the varint at `e` and moves `e` past it; `VARINT_INVALID` if it is not one or runs past
/// `end`.
#[inline(always)]
unsafe fn read_varint(e: &mut *const u8, end: *const u8) -> usize {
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
unsafe fn le32(p: *const u8) -> u32 {
    // SAFETY: callers pass a pointer with 4 readable bytes.
    u32::from_le(unsafe { ptr::read_unaligned(p as *const u32) })
}
#[inline(always)]
unsafe fn le64(p: *const u8) -> u64 {
    // SAFETY: callers pass a pointer with 8 readable bytes.
    u64::from_le(unsafe { ptr::read_unaligned(p as *const u64) })
}

/// Token and `offset - 1` of sequence `i` of `n`, whose groups are at `groups`.
#[inline(always)]
unsafe fn seq_at<const W: u8>(groups: *const u8, i: usize, n: usize) -> (usize, usize) {
    let (g, j) = (i / 4, i % 4);
    // SAFETY: caller guarantees i < n and the groups of n sequences. The offsets of a group start
    // after its min(n - 4 g, 4) tokens, and each load is inside the bytes of its own offset (for
    // 12 bits, the two bytes that hold it).
    unsafe {
        let tokens = groups.add(g * group_len(W));
        let offs = tokens.add((n - 4 * g).min(4));
        let le16 = |p: *const u8| u16::from_le(ptr::read_unaligned(p as *const u16)) as usize;
        let v = match W {
            W8 => *offs.add(j) as usize,
            W12 => le16(offs.add(j * 3 / 2)) >> (4 * (j & 1)) & 0xFFF,
            _ => le16(offs.add(2 * j)),
        };
        (*tokens.add(j) as usize, v)
    }
}

/// The four `offset - 1` values of the full group whose tokens are at `t`: value `i` at bit
/// `offset_bits(W) * i`. The bits above the fourth value are 0.
#[inline(always)]
unsafe fn offsets_of<const W: u8>(t: *const u8) -> u64 {
    // SAFETY: caller guarantees a full group at t: 8, 10 or 12 bytes.
    unsafe {
        match W {
            W8 => le32(t.add(4)) as u64,
            // The last 8 of the 10 bytes; the first two of them are tokens.
            W12 => le64(t.add(2)) >> 16,
            _ => le64(t.add(4)),
        }
    }
}

// ------------------------------------------------------------------ copies

/// A match without over-read or over-write; an overlapping one by doubling. Plain Rust.
#[inline(never)]
unsafe fn copy_match_exact(d: *mut u8, off: usize, ml: usize) {
    // SAFETY: caller guarantees off <= bytes before d in the buffer and ml writable at d; every
    // read is of a byte written before it.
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

/// A match with an offset below 16, in chunks of 32 bytes (at least one). `written` is how much
/// output there is before `d`.
#[inline(always)]
unsafe fn copy_overlapping<S: Simd>(d: *mut u8, off: usize, ml: usize, written: usize) {
    // SAFETY: caller guarantees 1 <= off <= written, and ml + 32 writable bytes at d. A chunk reads
    // the 16 bytes before it: output, or an earlier chunk.
    unsafe {
        if written < 16 {
            cold_path();
            return copy_match_exact(d, off, ml);
        }
        let mut k = 0;
        loop {
            S::repeat16(d.add(k), off);
            S::repeat16(d.add(k + 16), off);
            k += 32;
            if k >= ml {
                break;
            }
        }
    }
}

// ------------------------------------------------------------------ exact sequences

/// The cursors of a loop: output, literals, extras.
#[derive(Clone, Copy)]
struct Cursor {
    d: *mut u8,
    l: *const u8,
    e: *const u8,
}

/// Decodes the sequences `range` from the cursor `c` with every check and no over-read or
/// over-write. The output ends at `d_end`, and matches reach back to the address `floor`.
///
/// # Safety
/// `s` as `sections` returns it, with offsets of width `W`; `range` inside `0..n_seq`; `c.l` in the
/// literals or at their end, `c.e` likewise in the extras; the bytes `floor..c.d` readable and
/// `c.d..d_end` writable, in one allocation.
#[cold]
#[inline(never)]
unsafe fn exact_seqs<const W: u8>(
    s: &Sections<'_>,
    range: Range<usize>,
    mut c: Cursor,
    d_end: *mut u8,
    floor: usize,
) -> Result<Cursor, Error> {
    // SAFETY: each copy is checked against what is left of the literals and the output before it,
    // which keeps the cursors inside their ranges, and each offset against the floor. read_varint
    // checks its reads.
    unsafe {
        let groups = s.blk.as_ptr().add(s.groups);
        let l_end = s.lits.as_ptr().add(s.n_lit);
        for i in range {
            let (token, v) = seq_at::<W>(groups, i, s.n_seq);
            let (mut ll, mut ml) = (token >> 4, token & 15);
            if ll == 15 {
                ll += read_varint(&mut c.e, groups);
            }
            if ml == 15 {
                ml += read_varint(&mut c.e, groups);
            }
            ml += MIN_MATCH;
            if ll > l_end.offset_from(c.l) as usize || ll > d_end.offset_from(c.d) as usize {
                return Err(Error::Corrupt);
            }
            ptr::copy_nonoverlapping(c.l, c.d, ll);
            c.l = c.l.add(ll);
            c.d = c.d.add(ll);
            if c.d as usize - floor <= v {
                return Err(Error::BadOffset);
            }
            if ml > d_end.offset_from(c.d) as usize {
                return Err(Error::Corrupt);
            }
            copy_match_exact(c.d, v + 1, ml);
            c.d = c.d.add(ml);
        }
        Ok(c)
    }
}

/// After the last sequence: the extras must be used up, and the rest of the literals must be the
/// rest of the block, which ends at `end`.
///
/// # Safety
/// As [`exact_seqs`]; `end` in the allocation of `c.d`, and writable from `c.d` if it is behind it.
#[inline(always)]
unsafe fn finish(s: &Sections<'_>, c: Cursor, end: *mut u8) -> Result<(), Error> {
    // SAFETY: the pointers are in the same allocation pairwise (caller contract), and the copy is
    // of the literals left into the output left, which are equally long.
    unsafe {
        // c.d can be past the end of the block, in the working room.
        if c.e != s.blk.as_ptr().add(s.groups) || c.d > end {
            return Err(Error::Corrupt);
        }
        let left = s.lits.as_ptr().add(s.n_lit).offset_from(c.l) as usize;
        if left != end.offset_from(c.d) as usize {
            return Err(Error::LengthMismatch);
        }
        ptr::copy_nonoverlapping(c.l, c.d, left);
    }
    Ok(())
}

// ------------------------------------------------------------------ without a dictionary

/// Groups per batch.
const BATCH: usize = 128;
/// How far a copy of `copy_seq` can read or write past the end of its literals or match.
const OVERRUN: usize = 64;

/// The largest `offset - 1` of any width.
const MAX_OFFSET_VALUE: usize = 0xFFFF;

/// The bytes from the address `at` to the limit `lim`; negative if `at` is past it. The two are in
/// one allocation or just outside it, so less than `isize::MAX` apart: the difference is right even
/// if one of them has wrapped. Totals are compared with this. Adding them to an address could wrap,
/// as a block can claim more than there is between its output and the end of the address space.
#[inline(always)]
fn room(at: usize, lim: usize) -> isize {
    lim.wrapping_sub(at) as isize
}

/// The address at or before which the literals of a batch must end, for `n_lit` literals at `l0`
/// with `len >= n_lit` readable bytes: `OVERRUN` bytes are readable there. It can be before `l0`.
#[inline(always)]
fn literal_limit(l0: usize, n_lit: usize, len: usize) -> usize {
    let missing = OVERRUN.saturating_sub(len - n_lit);
    l0.wrapping_add(n_lit).wrapping_sub(missing)
}

/// The address at or before which the output of a batch must end, for `cap` writable bytes at
/// `dst`: `OVERRUN` bytes are writable there. It can be before `dst`. An output in the first 64 KiB
/// of the address space, where `copy_seq` could not check an offset, gets no batches at all.
#[inline(always)]
fn output_limit(dst: usize, cap: usize) -> usize {
    if dst > MAX_OFFSET_VALUE {
        dst.wrapping_add(cap).wrapping_sub(OVERRUN)
    } else {
        0
    }
}

/// The four values `offset - 1` = 15.
const fn far_offsets(bits: usize) -> u64 {
    15 | 15 << bits | 15 << (2 * bits) | 15 << (3 * bits)
}

/// Copies `ll` literals from `l` to `d`, then a match of `ml` bytes at offset `v + 1`; returns the
/// cursors behind them, or `None` if the offset reaches before `floor`.
///
/// # Safety
/// `v <= MAX_OFFSET_VALUE < floor`; `ll + OVERRUN` readable bytes at `l`; `ll + ml + OVERRUN` writable at `d`; `floor..d` written,
/// in the same allocation.
#[inline(always)]
unsafe fn copy_seq<S: Simd>(
    d: *mut u8,
    l: *const u8,
    ll: usize,
    ml: usize,
    v: usize,
    floor: usize,
) -> Option<(*mut u8, *const u8)> {
    // SAFETY: the literal chunks end at max(32, 96, ll rounded up to 32), at most 63 past ll; the
    // match chunks at most 32 past ml. A match chunk reads bytes from at least 16 before it, at or
    // after the floor: output, or an earlier chunk of the same match.
    unsafe {
        S::copy32(d, l);
        if ll > 32 {
            cold_path();
            S::copy32(d.add(32), l.add(32));
            S::copy32(d.add(64), l.add(64));
            let mut k = 96;
            while k < ll {
                S::copy32(d.add(k), l.add(k));
                k += 32;
            }
        }
        let (d, l) = (d.add(ll), l.add(ll));
        // floor > MAX_OFFSET_VALUE >= v, so this is a plain subtraction: written so that it and the
        // match address are one instruction.
        if (d as usize).wrapping_sub(v) <= floor {
            return None;
        }
        if v >= 15 {
            let m = d.sub(v).sub(1);
            S::copy16(d, m);
            S::copy16(d.add(16), m.add(16));
            if ml > 32 {
                cold_path();
                let mut k = 32;
                while k < ml {
                    S::copy16(d.add(k), m.add(k));
                    S::copy16(d.add(k + 16), m.add(k + 16));
                    k += 32;
                }
            }
        } else {
            copy_overlapping::<S>(d, v + 1, ml, d as usize - floor);
        }
        Some((d.add(ml), l))
    }
}

/// How many of the groups in `lens` (each eight lengths, as `Simd::group_lengths` writes them) fit
/// into `lit_room` literals and `out_room` bytes of output, and the extras bytes they use.
/// `tokens(i)` is group `i`'s tokens.
#[cold]
#[inline(never)]
fn groups_that_fit(
    lens: &[u64],
    tokens: impl Fn(usize) -> u32,
    lit_room: isize,
    out_room: isize,
) -> (usize, usize) {
    let (mut lits, mut out, mut used) = (0isize, 0isize, 0usize);
    for (i, x) in lens.iter().enumerate() {
        for p in x.to_le_bytes().as_chunks::<2>().0 {
            lits += p[0] as isize;
            out += p[0] as isize + p[1] as isize;
        }
        if lits > lit_room || out > out_room {
            return (i, used);
        }
        let t = tokens(i);
        used += (0..8).filter(|j| t >> (4 * j) & 15 == 15).count();
    }
    (lens.len(), used)
}

/// The sequences and the trailing literals of a block without a dictionary, in two steps per
/// batch of groups (at most 512 sequences, so one batch for a block of a few KiB).
/// `Simd::group_lengths` turns the tokens and their one-byte extras into lengths, four sequences
/// per shuffle and without a branch on the data. The totals of the batch are then checked once,
/// and the sequences copied without a check on their lengths. All lengths are known before the
/// first copy, so a mispredicted branch in a copy delays nothing else.
///
/// The last 1 to 3 sequences are decoded as a full group whose other sequences are empty. A group
/// with a longer extra, or with less than `OVERRUN` bytes behind its literals or its output, goes
/// to `exact_seqs`.
///
/// # Safety
/// `s` as `sections` returns it for a block of `n` bytes, with offsets of width `W`; `cap >= n`
/// writable bytes at `dst`, which may be uninitialised.
#[inline(always)]
pub(crate) unsafe fn seqs_plain<S: Simd, const W: u8>(
    s: &Sections<'_>,
    dst: *mut u8,
    cap: usize,
    n: usize,
) -> Result<(), Error> {
    let bits = offset_bits(W);
    let stride = const { group_len(W) };
    let mask = (1u64 << bits) - 1;
    let n_full = s.n_seq / 4;
    let rest = s.n_seq % 4;
    // SAFETY: (whole body) the literal and output totals of a batch are checked before its copies,
    // with OVERRUN bytes behind them for copy_seq; each group read is one of the block's.
    unsafe {
        let b0 = s.blk.as_ptr();
        let b_end = b0.add(s.blk.len());
        let e_end = b0.add(s.groups);
        // Tokens of the next full group; behind the full groups, those of the partial one.
        let mut t = e_end;
        let mut full = n_full;
        let mut partial = rest > 0;
        let mut c = Cursor {
            d: dst,
            l: s.lits.as_ptr(),
            e: b0.add(s.extras),
        };
        let d_end = dst.add(cap);
        let floor = dst as usize;
        let l_lim = literal_limit(c.l as usize, s.n_lit, s.lits.len());
        let d_lim = output_limit(floor, cap);

        // The partial group, filled up with sequences without literals or match. The offsets of
        // those are 16 (the common path of copy_seq) if there is a full group, which writes 20
        // bytes or more, and 1 if not: the real sequences before them write at least 5.
        let mut last_tokens = [0u8; 4];
        let mut last_offsets = 0u64;
        if partial {
            // The offsets are the last 1 to 6 bytes of the block, which has 8 or more (a header of
            // 6, a token and an offset).
            let len = offsets_len(W, rest);
            last_offsets = le64(b_end.sub(8)) >> (64 - 8 * len);
            if full > 0 {
                last_offsets |= far_offsets(bits) << (rest * bits);
            }
            let p = t.add(full * stride);
            for i in [0, rest / 2, rest - 1] {
                last_tokens[i] = *p.add(i);
            }
        }

        // group_lengths reads 8 bytes at a cursor up to e_end: inside the block if the groups have
        // 8.
        let wide = s.blk.len() - s.groups >= 8;
        let mut buf = [const { core::mem::MaybeUninit::<u64>::uninit() }; BATCH + 1];
        let lens = buf.as_mut_ptr() as *mut u64;
        while full > 0 || partial {
            let want = full.min(BATCH);
            let mut g = GroupLengths {
                groups: 0,
                ext: c.e,
                lits: 0,
                matches: 0,
            };
            let mut with_partial = false;
            if wide {
                g = S::group_lengths(t, stride, want, c.e, e_end, lens);
                if g.groups == full && partial {
                    let p = last_tokens.as_ptr();
                    let last = S::group_lengths(p, 4, 1, g.ext, e_end, lens.add(full));
                    if last.groups == 1 {
                        // The empty sequences have no match.
                        *lens.add(full) -= MATCH_BASE << (16 * rest);
                        g.ext = last.ext;
                        g.lits += last.lits;
                        g.matches += last.matches - MIN_MATCH * (4 - rest);
                        with_partial = true;
                    }
                }
            }
            // The groups to copy: `n_copy` full ones, then the partial one if `with_partial`.
            let mut n_copy = g.groups;
            let lit_room = room(c.l as usize, l_lim);
            let out_room = room(c.d as usize, d_lim);
            // The totals are sums of at most 4 * (BATCH + 1) lengths below 256.
            if g.lits as isize > lit_room || (g.lits + g.matches) as isize > out_room {
                cold_path();
                let parsed = g.groups + with_partial as usize;
                let (k, used) = groups_that_fit(
                    core::slice::from_raw_parts(lens, parsed),
                    // `move`: a borrow would keep `t` in memory during the copies.
                    move |i| {
                        if i < g.groups {
                            le32(t.add(i * stride))
                        } else {
                            u32::from_le_bytes(last_tokens)
                        }
                    },
                    lit_room,
                    out_room,
                );
                with_partial &= k == parsed;
                n_copy = k - with_partial as usize;
                g.ext = c.e.add(used);
            }
            if g.ext > e_end {
                return Err(Error::Corrupt);
            }
            c.e = g.ext;
            let (mut d, mut l) = (c.d, c.l);
            for i in 0..n_copy + with_partial as usize {
                let mut x = *lens.add(i);
                let mut w = last_offsets;
                if i < n_copy {
                    w = offsets_of::<W>(t);
                    t = t.add(stride);
                }
                macro_rules! next {
                    () => {{
                        let (ll, ml) = ((x & 0xFF) as usize, (x >> 8 & 0xFF) as usize);
                        let v = (w & mask) as usize;
                        match copy_seq::<S>(d, l, ll, ml, v, floor) {
                            Some(p) => (d, l) = p,
                            None => return Err(Error::BadOffset),
                        }
                    }};
                }
                next!();
                x >>= 16;
                w >>= bits;
                next!();
                x >>= 16;
                w >>= bits;
                next!();
                x >>= 16;
                w >>= bits;
                next!();
            }
            (c.d, c.l) = (d, l);
            if with_partial {
                break;
            }
            full -= n_copy;
            if n_copy == want && (full > 0 || !partial) {
                continue;
            }
            // The next group has a longer extra, or is near the end of the literals or the output.
            let at = 4 * (n_full - full);
            if full > 0 {
                c = exact_seqs::<W>(s, at..at + 4, c, d_end, floor)?;
                t = t.add(stride);
                full -= 1;
            } else {
                c = exact_seqs::<W>(s, at..s.n_seq, c, d_end, floor)?;
                partial = false;
            }
        }
        finish(s, c, dst.add(n))
    }
}

// ------------------------------------------------------------------ with a dictionary

/// The most output of a sequence without extras: 14 literals and a match of 19.
const SHORT_SEQ: usize = 33;
/// Output room of a batch of four such sequences, with what the last copy writes past its end.
const BATCH_ROOM: usize = 4 * SHORT_SEQ + 36;
/// Literal room of such a batch, with what the last copy reads past its end.
const BATCH_LITS: usize = 4 * 14 + 32;
/// How far a copy of a sequence with extras can write past its end.
const LONG_OVERRUN: usize = 64;
/// The longest match that `copy_match_short` is used for in the one-by-one loop.
const SHORT_MATCH: usize = 19;

/// A literal run of 15 bytes or more: two chunks of 32 bytes at once, then one by one.
#[inline(always)]
unsafe fn copy_long_literals<S: Simd>(d: *mut u8, s: *const u8, len: usize) {
    // SAFETY: caller guarantees len + 64 bytes readable at s and writable at d. The chunks end at
    // 64 or at len rounded up to 32: the loop does chunks 2 ..= 1 + k, k = (len - 33) / 32.
    unsafe {
        S::copy32(d, s);
        S::copy32(d.add(32), s.add(32));
        if len > 64 {
            let mut k = (len - 33) >> 5;
            let mut d = d.add(32);
            let mut s = s.add(32);
            loop {
                d = d.add(32);
                s = s.add(32);
                S::copy32(d, s);
                k -= 1;
                if k == 0 {
                    break;
                }
            }
        }
    }
}

/// `ml` copies of `b`, in chunks of 32 bytes.
#[inline(always)]
unsafe fn fill_run<S: Simd>(d: *mut u8, b: u8, ml: usize) {
    // SAFETY: caller guarantees ml + 32 writable bytes at d.
    unsafe {
        let mut k = 0;
        loop {
            S::fill16(d.add(k), b);
            S::fill16(d.add(k + 16), b);
            k += 32;
            if k >= ml {
                break;
            }
            cold_path();
        }
    }
}

/// A match of any length.
#[inline(always)]
unsafe fn copy_match<S: Simd>(d: *mut u8, off: usize, ml: usize) {
    // SAFETY: caller guarantees off readable bytes before d and ml + 64 writable at d, all
    // initialised (the pattern reads of the short offsets run ahead of the write position).
    unsafe {
        if off >= 32 {
            // In order: a chunk may read the one before it.
            let s = d.sub(off);
            S::copy32(d, s);
            S::copy32(d.add(32), s.add(32));
            let mut k = 64;
            while k < ml {
                cold_path();
                S::copy32(d.add(k), s.add(k));
                k += 32;
            }
        } else if off == 1 {
            fill_run::<S>(d, *d.sub(1), ml);
        } else {
            S::overlap_run32(d, off, ml);
        }
    }
}

/// A match of `MIN_MATCH` to `SHORT_MATCH` bytes. One that is not longer than its offset does not
/// overlap itself: all of it is there before the copy, which loads its 32 bytes before it stores any.
#[inline(always)]
unsafe fn copy_match_short<S: Simd>(d: *mut u8, off: usize, ml: usize) {
    // SAFETY: as copy_match, with 32 writable bytes at d. The caller has checked that d - off is not
    // before the dictionary. The copy reads d - off .. d - off + 32, which ends at most 27 bytes
    // behind d, as off >= ml >= 5: inside the 32 bytes that it may write, which are initialised.
    // That holds for corrupt blocks too, as it does not depend on where d is. What it reads from d
    // on is not output yet and lands behind the match (off >= ml), where later copies replace it or
    // the block has ended. `Simd::copy32` allows the overlap: every level loads both halves first.
    unsafe {
        debug_assert!((MIN_MATCH..=SHORT_MATCH).contains(&ml));
        if off >= ml {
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

/// The sequences and the trailing literals of a block of `n` bytes behind a dictionary, four
/// sequences at a time and then one by one. Sequences without extras are covered by one check per
/// batch; one with extras checks the room for itself and the rest of its batch.
///
/// # Safety
/// `s` as `sections` returns it for a block of `n` bytes, with offsets of width `W`; at `dst`,
/// `n + BTAIL` writable and initialised bytes, and before it, in the same allocation, the `dn`
/// bytes of the dictionary.
#[inline(always)]
pub(crate) unsafe fn seqs_dict<S: Simd, const W: u8>(
    s: &Sections<'_>,
    dst: *mut u8,
    dn: usize,
    n: usize,
) -> Result<(), Error> {
    let cap = if PLAIN_CAP {
        n + ZPAD
    } else {
        core::hint::black_box(n + ZPAD)
    };
    // SAFETY: (whole body) every copy is preceded by a check of the room for it: the batch entry,
    // the checks behind a varint, or those of the one-by-one loop. Every offset is checked
    // against the floor while d < d_bounds; from there on no offset of this width reaches it.
    unsafe {
        let l0 = s.lits.as_ptr();
        let l_end = l0.add(s.n_lit);
        let groups = s.blk.as_ptr().add(s.groups);
        let e_end = groups;
        let floor = dst as usize - dn;
        let start = Cursor {
            d: dst,
            l: l0,
            e: s.blk.as_ptr().add(s.extras),
        };
        if s.lits.len() - s.n_lit < LIT_SLACK {
            // Too little behind the literals to read past them. Such a block has a few sequences.
            let c = exact_seqs::<W>(s, 0..s.n_seq, start, dst.add(n), floor)?;
            return finish(s, c, dst.add(n));
        }
        let Cursor {
            mut d,
            mut l,
            mut e,
        } = start;
        // A batch starts only below l_stop and d_stop.
        let l_stop = if s.lits.len() < BATCH_LITS {
            l0
        } else {
            l0.add((s.lits.len() - BATCH_LITS).min(s.n_lit) + 1)
        };
        let d_end = dst.add(cap);
        let d_stop = d_end.sub(BATCH_ROOM);
        let span = (1usize << offset_bits(W)).saturating_sub(dn);
        let d_bounds = if span >= cap { d_end } else { dst.add(span) };
        let stride = group_len(W);
        let mut t = groups;
        let t_end = groups.add(s.n_seq / 4 * stride);

        // Sequence `$k` of a batch, `$after` sequences before its end, which take `$reserve`
        // literals.
        macro_rules! seq {
            ($k:literal, $tokens:ident, $offs:ident, $reserve:expr, $checked:literal) => {{
                const AFTER: usize = 3 - $k;
                let mut ll = $tokens >> (8 * $k + 4) & 15;
                let mut ml = $tokens >> (8 * $k) & 15;
                let off = 1 + off_at!($offs, $k);
                if ll == 15 {
                    cold_path();
                    ll += read_varint(&mut e, e_end);
                    let reserve: usize = $reserve;
                    // l can be past l_end: the literals of the batch before this are not checked
                    // yet.
                    if (ll + reserve) as isize > l_end.offset_from(l)
                        || ll + ml + MIN_MATCH + AFTER * SHORT_SEQ + LONG_OVERRUN
                            > d_end.offset_from(d) as usize
                    {
                        return Err(Error::Corrupt);
                    }
                    copy_long_literals::<S>(d, l, ll);
                } else {
                    S::copy16(d, l);
                }
                l = l.add(ll);
                d = d.add(ll);
                if ml == 15 {
                    cold_path();
                    ml += read_varint(&mut e, e_end);
                    if ml + MIN_MATCH + AFTER * SHORT_SEQ + LONG_OVERRUN
                        > d_end.offset_from(d) as usize
                    {
                        return Err(Error::Corrupt);
                    }
                    ml += MIN_MATCH;
                    if $checked && d as usize - floor < off {
                        return Err(Error::BadOffset);
                    }
                    copy_match::<S>(d, off, ml);
                } else {
                    ml += MIN_MATCH;
                    if $checked && d as usize - floor < off {
                        return Err(Error::BadOffset);
                    }
                    copy_match_short::<S>(d, off, ml);
                }
                d = d.add(ml);
            }};
        }
        // `offset - 1` of sequence `$k`, with `t` behind the group: from the word `$offs`, or
        // (S::DEC_OFF_LOADS) loaded on its own from the group.
        macro_rules! off_at {
            ($offs:ident, $k:literal) => {
                if S::DEC_OFF_LOADS {
                    let le16 =
                        |p: *const u8| u16::from_le(ptr::read_unaligned(p as *const u16)) as usize;
                    match W {
                        W8 => *t.sub(4 - $k) as usize,
                        W12 => le16(t.sub(6).add($k * 3 / 2)) >> (4 * ($k & 1)) & 0xFFF,
                        _ => le16(t.sub(2 * (4 - $k))),
                    }
                } else {
                    ($offs >> (offset_bits(W) * $k)) as usize & ((1 << offset_bits(W)) - 1)
                }
            };
        }
        macro_rules! batch {
            ($checked:literal) => {{
                let tokens = le32(t) as usize;
                let offs = if S::DEC_OFF_LOADS {
                    0
                } else {
                    offsets_of::<W>(t)
                };
                t = t.add(stride);
                let lit = |k: usize| tokens >> (8 * k + 4) & 15;
                seq!(0, tokens, offs, lit(1) + lit(2) + lit(3), $checked);
                seq!(1, tokens, offs, lit(2) + lit(3), $checked);
                seq!(2, tokens, offs, lit(3), $checked);
                seq!(3, tokens, offs, 0, $checked);
            }};
        }
        while t < t_end && d < d_stop && l < l_stop && d < d_bounds {
            batch!(true);
        }
        // From d_bounds on, no offset of this width reaches before the dictionary.
        while t < t_end && d < d_stop && l < l_stop {
            batch!(false);
        }
        if l > l_end {
            return Err(Error::Corrupt);
        }

        // One by one: the last group, and what is left near the end of the literals.
        let mut i = (t as usize - groups as usize) / stride * 4;
        while i < s.n_seq {
            let e_before = e;
            let (token, v) = seq_at::<W>(groups, i, s.n_seq);
            let (mut ll, mut ml) = (token >> 4, token & 15);
            if ll == 15 {
                ll += read_varint(&mut e, e_end);
            }
            if ml == 15 {
                ml += read_varint(&mut e, e_end);
            }
            ml += MIN_MATCH;
            if ll + ml + LONG_OVERRUN > d_end.offset_from(d) as usize
                || ll > l_end.offset_from(l) as usize
            {
                e = e_before;
                break;
            }
            if ll < 15 {
                S::copy16(d, l);
            } else {
                copy_long_literals::<S>(d, l, ll);
            }
            l = l.add(ll);
            d = d.add(ll);
            if d as usize - floor <= v {
                return Err(Error::BadOffset);
            }
            if ml <= SHORT_MATCH {
                copy_match_short::<S>(d, v + 1, ml);
            } else {
                copy_match::<S>(d, v + 1, ml);
            }
            d = d.add(ml);
            i += 1;
        }
        let mut c = Cursor { d, l, e };
        if i < s.n_seq {
            c = exact_seqs::<W>(s, i..s.n_seq, c, d_end, floor)?;
        }
        finish(s, c, dst.add(n))
    }
}

// ------------------------------------------------------------------ entries

/// The decoder reads several streams of the block at once, each too short for the hardware
/// prefetcher. On x86, ask for the lines of a block that may not be in the cache first.
#[inline(always)]
fn prefetch(src: &[u8]) {
    #[cfg(target_arch = "x86_64")]
    for i in (0..src.len().min(4096)).step_by(64) {
        use core::arch::x86_64::{_mm_prefetch, _MM_HINT_T0};
        // SAFETY: the address is inside src, and a prefetch has no effect on memory contents.
        unsafe { _mm_prefetch::<_MM_HINT_T0>(src.as_ptr().add(i).cast()) };
    }
    #[cfg(not(target_arch = "x86_64"))]
    let _ = src;
}

/// Copies exactly `n` bytes from s to d (non-overlapping): 64 bytes per step with the level's
/// copies, then 16-byte steps, then a byte tail.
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

/// Decodes a sequence block at `dst`, which has `cap >= n` writable bytes, without a dictionary.
#[inline(always)]
unsafe fn plain_seqs<S: Simd>(
    s: &Sections<'_>,
    dst: *mut u8,
    cap: usize,
    n: usize,
) -> Result<(), Error> {
    // SAFETY: caller contract; the width is the block's.
    unsafe {
        match s.width {
            W8 => S::seqs_plain::<W8>(s, dst, cap, n),
            W12 => S::seqs_plain::<W12>(s, dst, cap, n),
            _ => S::seqs_plain::<W16>(s, dst, cap, n),
        }
    }
}

/// Decodes a block of `n` bytes without a dictionary into `dst`, which has `cap >= n` writable,
/// possibly uninitialised bytes; `cap = n + ZPAD` gives the fast loop room up to the end of the
/// block. On `Ok`, `dst[..n]` holds the block and the rest is working room, written only with bytes
/// of `src`, of the RLE literals or of the output itself. Called only through a level's entry point.
#[inline(always)]
pub(crate) unsafe fn plain_impl<S: Simd>(
    rle: &mut Vec<u8>,
    src: &[u8],
    n: usize,
    dst: *mut u8,
    cap: usize,
) -> Result<(), Error> {
    debug_assert!(cap >= n);
    prefetch(src);
    match block(src, n)? {
        Block::Raw(p) => {
            // SAFETY: p has n bytes, of another allocation; n writable bytes at dst.
            unsafe { ptr::copy_nonoverlapping(p.as_ptr(), dst, n) };
            Ok(())
        }
        Block::Seq(p) => {
            let s = sections::<S>(p, rle, n)?;
            // SAFETY: forwarded caller contract.
            unsafe { plain_seqs::<S>(&s, dst, cap, n) }
        }
    }
}

/// Decodes a sequence block into `buf` = `[dictionary (dn) | block | tail]`.
#[inline(always)]
unsafe fn own_seqs<S: Simd>(
    s: &Sections<'_>,
    buf: &mut [u8],
    dn: usize,
    n: usize,
) -> Result<(), Error> {
    debug_assert!(buf.len() >= dn + n + BTAIL);
    // SAFETY: caller guarantees buf.len() >= dn + n + BTAIL; the pointer is derived from the whole
    // buffer, as matches read the dictionary before the block. The width is the block's.
    unsafe {
        let dst = buf.as_mut_ptr().add(dn);
        match (dn, s.width) {
            (0, _) => plain_seqs::<S>(s, dst, n + ZPAD, n),
            (_, W8) => S::seqs_dict::<W8>(s, dst, dn, n),
            (_, W12) => S::seqs_dict::<W12>(s, dst, dn, n),
            (_, _) => S::seqs_dict::<W16>(s, dst, dn, n),
        }
    }
}

/// Decodes into `buf` = `[dictionary (dn) | block | tail]` (`buf.len() >= dn + out.len() +
/// BTAIL`), then copies the block to `out`. Called only through a level's entry point.
#[inline(always)]
pub(crate) unsafe fn own_into_impl<S: Simd>(
    rle: &mut Vec<u8>,
    buf: &mut [u8],
    dn: usize,
    src: &[u8],
    out: &mut [u8],
) -> Result<(), Error> {
    let n = out.len();
    prefetch(src);
    match block(src, n)? {
        Block::Raw(p) => out.copy_from_slice(p),
        Block::Seq(p) => {
            let s = sections::<S>(p, rle, n)?;
            // SAFETY: forwarded caller contract.
            unsafe { own_seqs::<S>(&s, buf, dn, n) }?;
            let decoded = &buf[dn..dn + n];
            if SIMD_COPY_OUT {
                // SAFETY: n bytes each, of distinct allocations.
                unsafe { copy_out::<S>(out.as_mut_ptr(), decoded.as_ptr(), n) };
            } else {
                out.copy_from_slice(decoded);
            }
        }
    }
    Ok(())
}

/// Decodes into `buf` = `[dictionary (dn) | block | tail]` (`buf.len() >= dn + n + BTAIL`), leaving
/// the block at `buf[dn..dn + n]`. Called only through a level's entry point.
#[inline(always)]
pub(crate) unsafe fn own_ref_impl<S: Simd>(
    rle: &mut Vec<u8>,
    buf: &mut [u8],
    dn: usize,
    src: &[u8],
    n: usize,
) -> Result<(), Error> {
    prefetch(src);
    match block(src, n)? {
        Block::Raw(p) => {
            buf[dn..dn + n].copy_from_slice(p);
            Ok(())
        }
        Block::Seq(p) => {
            let s = sections::<S>(p, rle, n)?;
            // SAFETY: forwarded caller contract.
            unsafe { own_seqs::<S>(&s, buf, dn, n) }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TOP: i128 = 1 << usize::BITS;

    /// The most that a batch can add up to.
    const MOST_LITS: usize = 4 * (BATCH + 1) * 142;
    const MOST_OUT: usize = 4 * (BATCH + 1) * (142 + 147);

    /// The check of `seqs_plain`, for one of the two totals.
    fn fits(total: usize, at: usize, lim: usize) -> bool {
        total as isize <= room(at, lim)
    }

    /// Start addresses for a buffer of `len` bytes: next to both ends of the address space, and
    /// around the address where an `isize` changes sign.
    fn starts(len: usize) -> Vec<usize> {
        let top = usize::MAX - len;
        let half = isize::MAX as usize;
        let mut v = vec![MAX_OFFSET_VALUE + 1, MAX_OFFSET_VALUE + 1000];
        v.extend([top, top - 1, top - 63, top - 64, top - 1000]);
        v.extend([half - len, half - len / 2, half - 1, half, half + 1]);
        v
    }

    /// `room` compares like the exact sums, wherever the buffer is. The sum of an address and a
    /// total can be past the end of the address space, and the cursor past the limit.
    #[test]
    fn room_is_exact_at_the_ends_of_the_address_space() {
        for cap in [1usize, 63, 64, 65, 2560, 65_536 + ZPAD] {
            for dst in starts(cap) {
                let lim = output_limit(dst, cap);
                let exact_lim = dst as i128 + cap as i128 - OVERRUN as i128;
                for used in [0, 1, cap / 2, cap.saturating_sub(64), cap - 1, cap] {
                    let at = dst + used;
                    for total in [0, 1, 63, 64, cap, 65_536, MOST_OUT] {
                        let want = at as i128 + total as i128 <= exact_lim;
                        let ctx = format!("cap {cap} at {dst:#x} + {used}, total {total}");
                        assert_eq!(fits(total, at, lim), want, "{ctx}");
                    }
                }
            }
        }
        // The case is covered: an address plus a batch's total can be past the end.
        assert!(starts(2560)
            .iter()
            .any(|&a| a as i128 + MOST_OUT as i128 >= TOP));
    }

    /// The same for the literals, whose limit also depends on what can be read behind them.
    #[test]
    fn literal_limit_leaves_the_overrun_readable() {
        for n_lit in [0usize, 1, 40, 63, 64, 65, 65_536] {
            for behind in [1usize, 2, 63, 64, 65, 40_000] {
                let len = n_lit + behind;
                // A block can also start right behind the null address.
                for l0 in starts(len).into_iter().chain([1, 8, 60, 100]) {
                    let lim = literal_limit(l0, n_lit, len);
                    let exact_lim = l0 as i128 + n_lit.min(len) as i128;
                    let exact_lim = exact_lim.min(l0 as i128 + len as i128 - OVERRUN as i128);
                    for used in [0, n_lit / 2, n_lit] {
                        for total in [0, 1, n_lit - used, n_lit - used + 1, MOST_LITS] {
                            let want = (l0 + used) as i128 + total as i128 <= exact_lim;
                            let ctx = format!("{n_lit} + {behind} at {l0:#x} + {used}, {total}");
                            assert_eq!(fits(total, l0 + used, lim), want, "{ctx}");
                        }
                    }
                }
            }
        }
    }

    /// An output that starts in the first 64 KiB of the address space gets no batch, not even an
    /// empty one, although the block may reach past them.
    #[test]
    fn no_batches_in_the_first_64_kib() {
        for dst in [1usize, 16, 4096, MAX_OFFSET_VALUE - 1, MAX_OFFSET_VALUE] {
            let cap = 65_536 + ZPAD;
            let lim = output_limit(dst, cap);
            for used in [0, 1, 4096, 65_536, cap] {
                for total in [0, 20, MOST_OUT] {
                    assert!(!fits(total, dst + used, lim), "{dst} + {used}, {total}");
                }
                let lens = [0x0500_0500_0500_0500u64; 2];
                let r = groups_that_fit(&lens, |_| 0, isize::MAX, room(dst + used, lim));
                assert_eq!(r, (0, 0), "{dst} + {used}");
            }
        }
        // The first address above has them.
        let dst = MAX_OFFSET_VALUE + 1;
        assert!(fits(2560, dst, output_limit(dst, 2560 + OVERRUN)));
        assert!(!fits(2561, dst, output_limit(dst, 2560 + OVERRUN)));
    }
}
