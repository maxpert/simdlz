//! The encoder: greedy LZ77 parse over an in-block hash table and, with a dictionary, a shared
//! read-only index of it, emitting block v1.
//!
//! Plain Rust, generic over the level's [`Simd`] primitives, which are used in exactly three
//! places: `common` (match length: `mismatch_w`), `put_seq` (literals: `copy16`) and the RLE
//! prefilter (`run4_count`). Everything else (hashing, probing, parsing, varints, the block
//! assembly, RLE encoding) is shared scalar code, so every level writes the same bytes.
//!
//! There are three loops, all with minimum match 5 and candidates at any distance from 1:
//!
//! - [`encode_plain`], without a dictionary: a table holds the last position in the block per hash
//!   of 5 bytes. It is cleared for each block; its size depends on the block's ([`table_bits`]).
//! - [`encode_dict`], for blocks of up to [`DICT_TWO_TABLES_MAX`] bytes with a dictionary: the same
//!   table, and the dictionary's index of 2^14 slots (u16 tag + u16 position each) by a hash of 6
//!   bytes. The two hashes share one multiply. The longer candidate wins.
//! - [`encode_dict_large`], for longer ones: one table, which starts as a copy of the index and
//!   takes the positions in the block as well.
//!
//! After every four misses in a row the step grows by a fraction of the distance since the last
//! match.

use core::hint::cold_path;
use core::ptr;

use crate::format::{
    check_byte, offset_bits, offsets_len, RAW_HEADER, RLE_HEADER, SEQ_HEADER, TAG, TAG_RLE, W12,
    W16, W8,
};
use crate::simd::Simd;
use crate::{Error, MAX_BLOCK_SIZE};

/// Minimum match length.
const MM: usize = 5;
/// Zero bytes after the dictionary bytes in an index's copy (match extension reads).
pub(crate) const DPAD: usize = 64;
const MAX_OFF: usize = 65535;
const P64: u64 = 0x9E37_79B1_85EB_CA87;
/// Log2 of the in-block table's entries, for blocks of up to 1 KiB, up to 4 KiB, and longer.
pub(crate) const BITS_1K: u32 = 10;
pub(crate) const BITS_4K: u32 = 12;
pub(crate) const BITS_64K: u32 = 13;
/// After four misses the step grows by the distance since the last match, shifted right by this,
/// in the loops with one lookup at each position ([`encode_plain`], [`encode_dict_large`]).
const SKIP_ONE_TABLE: u32 = 5;
/// The same for the loop with two lookups ([`encode_dict`]), which skips later: its blocks are
/// short, and a match in the dictionary is likely further on.
const SKIP_TWO_TABLES: u32 = 6;
/// Blocks shorter than this are not searched for matches.
const MIN_SEARCH: usize = 16;
/// Dictionary index: 6-byte hash, 2^14 slots of 4 B (u16 tag << 16 | u16 position).
pub(crate) const IX_HSH: u32 = 64 - 8 * 6;
pub(crate) const IX_BITS: u32 = 14;
pub(crate) const IX_SLOTS: usize = 1 << IX_BITS;
/// Blocks of up to this many bytes are searched with the dictionary's index next to the in-block
/// table; longer ones with a working copy of the index alone. The copy costs 64 KiB of writes per
/// block, and one lookup per position instead of two pays for that only in a large block. The part
/// of the dictionary in reach also shrinks along the block, so the second lookup finds less there.
pub(crate) const DICT_TWO_TABLES_MAX: usize = 16 * 1024;
/// Encoder working room past `raw_len` in the parse buffer (literal over-copies and the header).
pub(crate) const ENC_ROOM: usize = 128;
/// A destination of at least `raw_len + DIRECT_ROOM` bytes is the parse buffer itself (the
/// direct path); a smaller one gets the block assembled from the scratch.
pub(crate) const DIRECT_ROOM: usize = ENC_ROOM + 8;

/// Log2 of the in-block table's entries for a block of `len` bytes. Clearing the table is part of
/// the cost of a block, so short blocks use a small one.
#[inline(always)]
pub(crate) const fn table_bits(len: usize) -> u32 {
    match len {
        0..=1024 => BITS_1K,
        1025..=4096 => BITS_4K,
        _ => BITS_64K,
    }
}

/// `x << sh` drops the bytes that do not count: the top bits are a hash of the first
/// `8 - sh / 8` bytes at `x`.
#[inline(always)]
pub(crate) fn hmul(x: u64, sh: u32) -> u64 {
    (x << sh).wrapping_mul(P64)
}
#[inline(always)]
unsafe fn rd32(p: *const u8) -> u32 {
    // SAFETY: caller guarantees 4 readable bytes.
    u32::from_le(unsafe { ptr::read_unaligned(p as *const u32) })
}
#[inline(always)]
unsafe fn rd64(p: *const u8) -> u64 {
    // SAFETY: caller guarantees 8 readable bytes.
    u64::from_le(unsafe { ptr::read_unaligned(p as *const u64) })
}

/// Common prefix of a and b, at most `lim` bytes, reading at most `room` bytes from each
/// (room >= lim, or the byte loop's reads up to lim are valid). Scalar 8-byte head, then
/// `S::CMP_W`-byte SIMD compares, then 8-byte and byte tails. Result = min(lim, first mismatch)
/// on every level.
#[inline(always)]
pub(crate) unsafe fn common<S: Simd>(a: *const u8, b: *const u8, lim: usize, room: usize) -> usize {
    // SAFETY: (whole body) every read is below `room` from a and b, or below `lim` in the byte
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

// ------------------------------------------------------------------ dictionary index view

/// A dictionary index as the parse reads it: the dictionary bytes followed by `DPAD` zero
/// bytes, and `IX_SLOTS` slots (`(tag << 16) | pos`, empty = `u32::MAX`).
pub(crate) struct IndexRef<'a> {
    /// `n + DPAD` bytes.
    pub(crate) d: &'a [u8],
    pub(crate) n: usize,
    pub(crate) tab: &'a [u32; IX_SLOTS],
}

impl IndexRef<'_> {
    /// Whether a slot's position is in the dictionary and in reach at `ip`.
    #[inline(always)]
    fn in_reach(&self, pos: usize, ip: usize) -> bool {
        let n = self.n;
        (pos < n) & (n + ip - pos.min(n) <= MAX_OFF)
    }
}

// ------------------------------------------------------------------ encoder scratch

/// Per-context encoder state, grown to the largest block seen or reserved.
pub(crate) struct EncScratch {
    /// The in-block table: the last position per hash. An empty entry is position 0.
    table: Vec<u16>,
    /// The working copy of a dictionary's index, `IX_SLOTS` slots; empty until needed
    /// ([`EncScratch::reserve_index_copy`]). Every block overwrites it first.
    index_copy: Vec<u32>,
    toks: Vec<u8>,
    /// `offset - 1` of each token.
    offs: Vec<u16>,
    ext: Vec<u8>,
    /// `max + ENC_ROOM` bytes: the block under construction when the caller's destination is
    /// small, or the RLE literal section when it is large.
    buf: Vec<u8>,
    max: usize,
}

impl EncScratch {
    pub(crate) fn new() -> EncScratch {
        EncScratch {
            table: Vec::new(),
            index_copy: Vec::new(),
            toks: Vec::new(),
            offs: Vec::new(),
            ext: Vec::new(),
            buf: Vec::new(),
            max: 0,
        }
    }

    /// Sizes the scratch for blocks of up to `max` (<= MAX_BLOCK_SIZE) bytes. Every sequence
    /// covers >= MM bytes, so n_seq <= max / 5; a 1-byte varint needs a length >= 15 (literals)
    /// or >= 20 (matches), a 2-byte one >= 143, a 3-byte one >= 16,399, so the extras take at
    /// most max / 15 bytes.
    pub(crate) fn reserve(&mut self, max: usize) {
        debug_assert!(max <= MAX_BLOCK_SIZE);
        if max <= self.max {
            return;
        }
        let ns = max / MM + 16;
        self.table = vec![0; 1 << table_bits(max)];
        self.toks = vec![0; ns];
        self.offs = vec![0; ns];
        self.ext = vec![0; max / 15 + 16];
        self.buf = vec![0; max + ENC_ROOM];
        self.max = max;
    }

    /// Allocates the working copy of the index, which a block of `len` bytes with a dictionary
    /// needs above [`DICT_TWO_TABLES_MAX`].
    #[inline(always)]
    pub(crate) fn reserve_index_copy(&mut self, len: usize) {
        if len > DICT_TWO_TABLES_MAX && self.index_copy.is_empty() {
            self.index_copy = vec![0; IX_SLOTS];
        }
    }

    pub(crate) fn bytes(&self) -> usize {
        self.table.capacity() * 2
            + self.index_copy.capacity() * 4
            + self.toks.capacity()
            + self.offs.capacity() * 2
            + self.ext.capacity()
            + self.buf.capacity()
    }
}

// ------------------------------------------------------------------ sequences

#[inline(always)]
unsafe fn put_varint(e: *mut u8, v: usize) -> *mut u8 {
    // SAFETY: the ext scratch bound (EncScratch::reserve) covers every varint.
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

/// Where the parse writes: the literals straight into the block, the rest into the scratch.
struct Out {
    lit: *mut u8,
    tok: *mut u8,
    off: *mut u16,
    ext: *mut u8,
}

impl Out {
    /// Appends one sequence: the literals `src[anchor..p]`, then a match of `ml` >= MM bytes at
    /// distance `off`. `sp` is `src` of `len` bytes.
    #[inline(always)]
    unsafe fn put_seq<S: Simd>(
        &mut self,
        sp: *const u8,
        len: usize,
        anchor: usize,
        p: usize,
        ml: usize,
        off: usize,
    ) {
        // SAFETY: anchor <= p < len. The 16-byte steps read below p + 16 <= len, and write at most
        // 15 bytes past the literals, which ENC_ROOM covers. The scratch holds every token, offset
        // and varint (EncScratch::reserve).
        unsafe {
            let ll = p - anchor;
            if p + 16 <= len {
                S::copy16(self.lit, sp.add(anchor));
                let mut k = 16;
                while k < ll {
                    S::copy16(self.lit.add(k), sp.add(anchor + k));
                    k += 16;
                }
            } else {
                cold_path();
                ptr::copy_nonoverlapping(sp.add(anchor), self.lit, ll);
            }
            self.lit = self.lit.add(ll);
            *self.off = (off - 1) as u16;
            self.off = self.off.add(1);
            let mlc = ml - MM;
            let mut token = (ll << 4) as u8;
            if ll >= 15 {
                token = 0xF0;
                self.ext = put_varint(self.ext, ll - 15);
            }
            if mlc >= 15 {
                token |= 15;
                self.ext = put_varint(self.ext, mlc - 15);
            } else {
                token |= mlc as u8;
            }
            *self.tok = token;
            self.tok = self.tok.add(1);
        }
    }
}

/// Dictionary candidate length at p.
#[inline(always)]
unsafe fn ext_dict<S: Simd>(
    dp: *const u8,
    sp: *const u8,
    n: usize,
    r: usize,
    p: usize,
    lim: usize,
    room: usize,
) -> usize {
    // SAFETY: dictionary reads stay below r + dl + DPAD (padded copy); block reads below room.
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

/// The length of an in-block match of `src[r..]` and `src[ip..]`, at least 4: `x` is the xor of
/// their first 8 bytes. `lim` = `len - ip` >= 8.
#[inline(always)]
unsafe fn ext_block<S: Simd>(sp: *const u8, r: usize, ip: usize, x: u64, lim: usize) -> usize {
    if x != 0 {
        return (x.trailing_zeros() >> 3) as usize;
    }
    // SAFETY: r < ip, and lim bytes are readable at ip.
    unsafe { 8 + common::<S>(sp.add(r + 8), sp.add(ip + 8), lim - 8, lim - 8) }
}

/// Extends the match of `sp[ip..]` with `cand` backwards, to `anchor` at most; `behind` bytes
/// are readable before `cand`. Returns where it starts.
#[inline(always)]
unsafe fn extend_back(
    sp: *const u8,
    ip: usize,
    cand: *const u8,
    behind: usize,
    anchor: usize,
) -> usize {
    let mut p = ip;
    // SAFETY: anchor <= p <= ip; every read is less than ip bytes before sp + ip and at most
    // `behind` before cand.
    unsafe {
        if behind >= 8 && ip >= 8 {
            // Eight bytes at once: how many of those next to the match agree.
            let z = rd64(sp.add(ip - 8)) ^ rd64(cand.sub(8));
            let same = (z.leading_zeros() >> 3) as usize;
            p = (ip - same).max(anchor);
            if same < 8 {
                return p;
            }
        }
        while p > anchor && ip - p < behind && *sp.add(p - 1) == *cand.sub(ip - p + 1) {
            p -= 1;
        }
    }
    p
}

// ------------------------------------------------------------------ the three loops

/// Where the search for matches ends: 8 bytes can be read at every position before it.
#[inline(always)]
fn search_limit(len: usize) -> usize {
    if len < MIN_SEARCH {
        0
    } else {
        len - 8
    }
}

/// What the loops share before the parse. `$len` is the block's length.
macro_rules! start {
    ($sc:ident, $dst:ident, $cap:ident, $len:ident) => {{
        debug_assert!($len > 0 && $len <= $sc.max);
        let direct = $cap >= $len + DIRECT_ROOM;
        let lits = if direct { $dst } else { $sc.buf.as_mut_ptr() }.add(SEQ_HEADER);
        let out = Out {
            lit: lits,
            tok: $sc.toks.as_mut_ptr(),
            off: $sc.offs.as_mut_ptr(),
            ext: $sc.ext.as_mut_ptr(),
        };
        (lits, out)
    }};
}

/// Encodes one block (1..=MAX_BLOCK_SIZE bytes, scratch reserved for it) without a dictionary into
/// `dst` (`cap` writable bytes) and returns its length. `BITS` is `table_bits(src.len())`.
///
/// With `cap >= len + DIRECT_ROOM` the parse writes literals straight into `dst` (which may
/// then be uninitialised); otherwise into the scratch, and the block is assembled into `dst`
/// (whose `cap` bytes must then be initialised) if it fits (`OutputTooSmall` if not). Called
/// only through a level's entry point.
#[inline(always)]
pub(crate) unsafe fn encode_plain<S: Simd, const BITS: u32>(
    sc: &mut EncScratch,
    src: &[u8],
    dst: *mut u8,
    cap: usize,
) -> Result<usize, Error> {
    let len = src.len();
    let limit = search_limit(len);
    let sp = src.as_ptr();
    let mut anchor = 0usize;
    debug_assert!(sc.table.len() >= 1 << BITS);
    // SAFETY: a probe is at ip < limit = len - 8, so 8 bytes are readable there. Table entries are
    // 0 or an earlier probe or match, so below ip >= 1; hashes are below 1 << BITS. The literals go
    // to a buffer of len + ENC_ROOM bytes (dst or the scratch).
    unsafe {
        let (lits, mut out) = start!(sc, dst, cap, len);
        let table = sc.table.as_mut_ptr();
        ptr::write_bytes(table, 0, 1 << BITS);
        let hash = |x: u64| (hmul(x, 24) >> (64 - BITS)) as usize;
        // Looks up q and enters it: the candidate, and the 8 bytes at q.
        macro_rules! probe {
            ($q:expr) => {{
                let q: usize = $q;
                let x = rd64(sp.add(q));
                let e = table.add(hash(x));
                let r = *e as usize;
                *e = q as u16;
                (r, x)
            }};
        }
        // Position 0 has nothing before it; an empty entry names it, which is a valid candidate.
        let mut ip = 1usize;
        'outer: loop {
            let (r, x) = 'search: {
                while ip + 3 < limit {
                    macro_rules! at {
                        ($k:literal) => {
                            let (r, x) = probe!(ip + $k);
                            if rd32(sp.add(r)) == x as u32 {
                                let x = x ^ rd64(sp.add(r));
                                // At least MM equal bytes.
                                if x << 24 == 0 {
                                    ip += $k;
                                    break 'search (r, x);
                                }
                                cold_path();
                            }
                        };
                    }
                    at!(0);
                    at!(1);
                    at!(2);
                    at!(3);
                    ip += 4;
                    ip += (ip - anchor) >> SKIP_ONE_TABLE;
                }
                while ip < limit {
                    let (r, x) = probe!(ip);
                    let x = x ^ rd64(sp.add(r));
                    if x << 24 == 0 {
                        break 'search (r, x);
                    }
                    ip += 1;
                }
                break 'outer;
            };
            let end = ip + ext_block::<S>(sp, r, ip, x, len - ip);
            let p = extend_back(sp, ip, sp.add(r), r, anchor);
            out.put_seq::<S>(sp, len, anchor, p, end - p, ip - r);
            anchor = end;
            if end >= limit {
                break;
            }
            *table.add(hash(rd64(sp.add(end - 2)))) = (end - 2) as u16;
            ip = end;
        }
        assemble::<S>(sc, src, dst, cap, lits, out, anchor)
    }
}

/// As [`encode_plain`], with a dictionary, for blocks of up to [`DICT_TWO_TABLES_MAX`] bytes: at
/// each position the in-block candidate and the index slot; the longer match wins, the in-block
/// one if they are equal.
#[inline(always)]
pub(crate) unsafe fn encode_dict<S: Simd, const BITS: u32>(
    sc: &mut EncScratch,
    src: &[u8],
    ix: &IndexRef<'_>,
    dst: *mut u8,
    cap: usize,
) -> Result<usize, Error> {
    /// No in-block candidate.
    const NONE: usize = usize::MAX;
    let len = src.len();
    let limit = search_limit(len);
    let sp = src.as_ptr();
    let mut anchor = 0usize;
    debug_assert!(sc.table.len() >= 1 << BITS);
    // SAFETY: as encode_plain, but a table entry can be ip itself (position 0, or a probe repeated
    // after a match that ended there), which the distance test excludes. The hashes are below the
    // table sizes; a dictionary candidate is used only if in_reach, and its reads stay inside the
    // padded dictionary.
    unsafe {
        let (lits, mut out) = start!(sc, dst, cap, len);
        let table = sc.table.as_mut_ptr();
        ptr::write_bytes(table, 0, 1 << BITS);
        let (dp, n, slots) = (ix.d.as_ptr(), ix.n, ix.tab.as_ptr());
        // The table's hash from the index's: (x << 24) * P == ((x << 16) * P) << 8, so its top bits
        // are a bit field of the product. A shift of the product instead would be compiled to a
        // second multiply.
        let hash = |h: u64| (h >> (64 - 8 - BITS)) as usize & ((1 << BITS) - 1);
        let mut ip = 0usize;
        'outer: loop {
            // The in-block candidate and the xor of its first 8 bytes, the slot, and whether the
            // slot's tag matches.
            let (r, x, slot, tagged) = 'search: {
                macro_rules! at {
                    ($k:literal) => {
                        let q = ip + $k;
                        let x = rd64(sp.add(q));
                        let h = hmul(x, IX_HSH);
                        let e = table.add(hash(h));
                        let r = *e as usize;
                        *e = q as u16;
                        let slot = *slots.add((h >> (64 - IX_BITS)) as usize);
                        let tag = (h >> (64 - IX_BITS - 16)) as u32 & 0xFFFF;
                        // The tags are compared in each arm: one flag for both would be computed
                        // at every position.
                        if (rd32(sp.add(r)) == x as u32) & (r < q) {
                            let x = x ^ rd64(sp.add(r));
                            let tagged = slot >> 16 == tag;
                            if (x << 24 == 0) | tagged {
                                ip = q;
                                break 'search (r, x, slot, tagged);
                            }
                            cold_path();
                        } else if slot >> 16 == tag {
                            ip = q;
                            break 'search (NONE, 0, slot, true);
                        }
                    };
                }
                while ip + 3 < limit {
                    at!(0);
                    at!(1);
                    at!(2);
                    at!(3);
                    ip += 4;
                    ip += (ip - anchor) >> SKIP_TWO_TABLES;
                }
                cold_path();
                while ip < limit {
                    at!(0);
                    ip += 1;
                }
                break 'outer;
            };
            let lim = len - ip;
            let (mut ml, mut off, mut cand, mut behind) = (0, 0, sp, 0);
            if r != NONE {
                ml = ext_block::<S>(sp, r, ip, x, lim);
                (off, cand, behind) = (ip - r, sp.add(r), r);
            }
            let pos = (slot & 0xFFFF) as usize;
            if tagged && ix.in_reach(pos, ip) {
                let l = ext_dict::<S>(dp, sp, n, pos, ip, lim, lim);
                if l > ml {
                    ml = l;
                    (off, cand, behind) = (n + ip - pos, dp.add(pos), pos);
                }
            }
            if ml < MM {
                cold_path();
                ip += 1;
                if ip >= limit {
                    break;
                }
                continue;
            }
            let end = ip + ml;
            let p = extend_back(sp, ip, cand, behind, anchor);
            out.put_seq::<S>(sp, len, anchor, p, end - p, off);
            anchor = end;
            if end >= limit {
                break;
            }
            *table.add(hash(hmul(rd64(sp.add(end - 2)), IX_HSH))) = (end - 2) as u16;
            ip = end;
        }
        assemble::<S>(sc, src, dst, cap, lits, out, anchor)
    }
}

/// As [`encode_dict`], for blocks above [`DICT_TWO_TABLES_MAX`] bytes, with one lookup at each
/// position instead of two. The table starts as a copy of the index, and positions in the block
/// replace its slots as the parse goes on.
///
/// Positions count from the start of the dictionary (`n` bytes): `q` in the block is `n + q`. A
/// slot keeps the low 16 bits, so subtracting them from the current position mod 2^16 gives a
/// distance of at most `MAX_OFF`. It is the distance of the position that was entered if that is
/// in reach, and otherwise an arbitrary one. Either way it is only a candidate: what counts is
/// whether the bytes at that distance match.
///
/// `sc.index_copy` must be allocated ([`EncScratch::reserve_index_copy`]).
#[inline(always)]
pub(crate) unsafe fn encode_dict_large<S: Simd>(
    sc: &mut EncScratch,
    src: &[u8],
    ix: &IndexRef<'_>,
    dst: *mut u8,
    cap: usize,
) -> Result<usize, Error> {
    let len = src.len();
    let limit = search_limit(len);
    let sp = src.as_ptr();
    let mut anchor = 0usize;
    debug_assert!(len > DICT_TWO_TABLES_MAX);
    debug_assert!(sc.index_copy.len() == IX_SLOTS);
    // Nothing is assumed about the contents of a slot. An empty one (u32::MAX), one whose position is
    // out of reach and one that aliases another position after the 16 bits wrapped all give some
    // dist <= MAX_OFF, and the bounds of the reads follow from its range alone:
    //  - 0: not a candidate.
    //  - 1..=ip: the candidate is at r = ip - dist < ip in the block, and lim = len - ip bytes are
    //    readable from there.
    //  - ip + 1..=n + ip: it is at pos = n + ip - dist in the dictionary, and pos < n (it is 0 for
    //    the largest, n + ip). ext_dict reads the dictionary to at most n + DPAD, the length of the
    //    padded copy, and goes on at the start of the block if the match reaches the end of the
    //    dictionary: at most lim - (n - pos) bytes from there, which end before len.
    //  - above n + ip, with a dictionary shorter than 64 KiB: before its first byte, not a
    //    candidate.
    //
    // SAFETY: slot numbers are the top IX_BITS bits of a hash, so below IX_SLOTS, the length of
    // both tables. Positions are hashed at q < limit = len - 8 and at end - 2, where MM <= end <
    // limit, so 8 bytes are readable there; the last 8 bytes of the block are only read as part of
    // a match, up to len. Candidates are read within the bounds above, and extend_back reads at
    // most r or pos bytes before them.
    unsafe {
        let (lits, mut out) = start!(sc, dst, cap, len);
        let (dp, n) = (ix.d.as_ptr(), ix.n);
        let table = sc.index_copy.as_mut_ptr();
        ptr::copy_nonoverlapping(ix.tab.as_ptr(), table, IX_SLOTS);
        // The slot of the 8 bytes at q, and what to enter there for q.
        macro_rules! slot_of {
            ($q:expr) => {{
                let q: usize = $q;
                let h = hmul(rd64(sp.add(q)), IX_HSH);
                let tag = (h >> (64 - IX_BITS - 16)) as u32 & 0xFFFF;
                let entry = tag << 16 | ((n + q) & 0xFFFF) as u32;
                (table.add((h >> (64 - IX_BITS)) as usize), tag, entry)
            }};
        }
        let mut ip = 0usize;
        'outer: loop {
            let dist = 'search: {
                macro_rules! at {
                    ($k:literal) => {
                        let q = ip + $k;
                        let (slot, tag, entry) = slot_of!(q);
                        let s = *slot;
                        *slot = entry;
                        if s >> 16 == tag {
                            ip = q;
                            break 'search (n + q).wrapping_sub((s & 0xFFFF) as usize) & 0xFFFF;
                        }
                    };
                }
                while ip + 3 < limit {
                    at!(0);
                    at!(1);
                    at!(2);
                    at!(3);
                    ip += 4;
                    ip += (ip - anchor) >> SKIP_ONE_TABLE;
                }
                while ip < limit {
                    at!(0);
                    ip += 1;
                }
                break 'outer;
            };
            let lim = len - ip;
            let (mut ml, mut cand, mut behind) = (0, sp, 0);
            if dist != 0 && dist <= ip {
                let r = ip - dist;
                ml = common::<S>(sp.add(r), sp.add(ip), lim, lim);
                (cand, behind) = (sp.add(r), r);
            } else if dist != 0 && dist <= n + ip {
                let pos = n + ip - dist;
                ml = ext_dict::<S>(dp, sp, n, pos, ip, lim, lim);
                (cand, behind) = (dp.add(pos), pos);
            }
            if ml < MM {
                cold_path();
                ip += 1;
                if ip >= limit {
                    break;
                }
                continue;
            }
            let end = ip + ml;
            let p = extend_back(sp, ip, cand, behind, anchor);
            out.put_seq::<S>(sp, len, anchor, p, end - p, dist);
            anchor = end;
            if end >= limit {
                break;
            }
            let (slot, _, entry) = slot_of!(end - 2);
            *slot = entry;
            ip = end;
        }
        assemble::<S>(sc, src, dst, cap, lits, out, anchor)
    }
}

// ------------------------------------------------------------------ literals and block assembly

/// Exact prefilter: RLE can only win if the literals hold enough 4-byte runs.
#[inline(always)]
fn rle_may_win<S: Simd>(l: &[u8]) -> bool {
    let n = l.len();
    if n < 4 {
        return false;
    }
    let bar = (n * 16) >> 8;
    2 * run4_total::<S>(l) > bar
}

/// Positions `j < n - 3` with `l[j] == l[j+1] == l[j+2] == l[j+3]` (`n = l.len() >= 4`): the
/// level's `run4_count`, then the rest byte by byte.
#[inline(always)]
fn run4_total<S: Simd>(l: &[u8]) -> usize {
    let n = l.len();
    // SAFETY: run4_count reads below its returned end + 3 <= n.
    let (mut q, i) = unsafe { S::run4_count(l.as_ptr(), n) };
    // The rest: positions i .. n - 3, as a pointer walk with a count-down (one loop counter;
    // an index loop compiles to one more instruction per byte).
    let mut k = n - 3 - i;
    // SAFETY: i + 3 <= n (run4_count), so each read p[0..4] stays below l.as_ptr() + n.
    unsafe {
        let mut p = l.as_ptr().add(i);
        while k != 0 {
            if *p == *p.add(1) && *p.add(1) == *p.add(2) && *p.add(2) == *p.add(3) {
                q += 1;
            }
            p = p.add(1);
            k -= 1;
        }
    }
    q
}

/// RLE literal section: writes the encoding into `out` while it fits and returns
/// its exact length (bytes past `out.len()` are counted, not written).
fn rle_encode(lits: &[u8], out: &mut [u8]) -> usize {
    let cap = out.len();
    let mut w = 0usize;
    let mut put = |w: &mut usize, b: &[u8]| {
        if *w + b.len() <= cap {
            out[*w..*w + b.len()].copy_from_slice(b);
        }
        *w += b.len();
    };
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
                put(&mut w, &[0x80 | (c - 4) as u8, b]);
                run -= c;
            }
            if run > 0 {
                put(&mut w, &[(run - 1) as u8]);
                put(&mut w, &lits[i - run..i]);
            }
        } else {
            let ls = start;
            while i < n {
                if i + 3 < n
                    && lits[i] == lits[i + 1]
                    && lits[i + 1] == lits[i + 2]
                    && lits[i + 2] == lits[i + 3]
                {
                    break;
                }
                i += 1;
            }
            let mut k = ls;
            while k < i {
                let c = (i - k).min(128);
                put(&mut w, &[(c - 1) as u8]);
                put(&mut w, &lits[k..k + c]);
                k += c;
            }
        }
    }
    w
}

/// Writes the groups at `d`: four tokens, then their four offsets, narrowed to `W`; the last
/// group may hold fewer.
#[inline(always)]
unsafe fn put_groups<const W: u8>(mut d: *mut u8, toks: &[u8], offs: &[u16]) {
    // Up to four values of offset_bits(W) bits, value 0 lowest.
    let pack = |c: &[u16]| {
        let mut x = 0u64;
        for (i, &v) in c.iter().enumerate() {
            x |= (v as u64) << (offset_bits(W) * i);
        }
        x.to_le_bytes()
    };
    // The same for exactly four: narrows the 16-bit lanes in one register.
    let pack4 = |c: &[u16; 4]| {
        let mut x = c[0] as u64 | (c[1] as u64) << 16 | (c[2] as u64) << 32 | (c[3] as u64) << 48;
        match W {
            W8 => {
                x = (x | x >> 8) & 0x0000_FFFF_0000_FFFF;
                x |= x >> 16;
            }
            W12 => {
                x = (x & 0x0000_0FFF_0000_0FFF) | (x >> 4 & 0x00FF_F000_00FF_F000);
                x = (x & 0x00FF_FFFF) | (x >> 8 & 0x0000_FFFF_FF00_0000);
            }
            _ => {}
        }
        x.to_le_bytes()
    };
    let (toks, last_toks) = toks.as_chunks::<4>();
    let (offs, last_offs) = offs.as_chunks::<4>();
    // SAFETY: caller guarantees toks.len() + offsets_len(W, toks.len()) writable bytes at d, and as
    // many offsets as tokens.
    unsafe {
        for (t, o) in toks.iter().zip(offs) {
            ptr::copy_nonoverlapping(t.as_ptr(), d, 4);
            ptr::copy_nonoverlapping(pack4(o).as_ptr(), d.add(4), offsets_len(W, 4));
            d = d.add(4 + offsets_len(W, 4));
        }
        let r = last_toks.len();
        ptr::copy_nonoverlapping(last_toks.as_ptr(), d, r);
        ptr::copy_nonoverlapping(pack(last_offs).as_ptr(), d.add(r), offsets_len(W, r));
    }
}

/// From the parse to the block: the literals behind the last match, RLE literals, the offset
/// width, the sections and the header; or a raw block, if that is not longer.
///
/// # Safety
/// As [`encode_plain`]; `out` is where the parse of `src` with this scratch ended, `lits` where its
/// literals start and `anchor` the end of its last match.
#[inline(always)]
unsafe fn assemble<S: Simd>(
    sc: &mut EncScratch,
    src: &[u8],
    dst: *mut u8,
    cap: usize,
    lits: *mut u8,
    out: Out,
    anchor: usize,
) -> Result<usize, Error> {
    let len = src.len();
    let direct = cap >= len + DIRECT_ROOM;
    // SAFETY: the literal buffer holds len + ENC_ROOM bytes, and the literals are part of src. The
    // sections are written at dst only if total <= cap.
    unsafe {
        let rest = len - anchor;
        ptr::copy_nonoverlapping(src.as_ptr().add(anchor), out.lit, rest);
        let n_lit = out.lit.offset_from(lits) as usize + rest;
        let n_seq = out.tok.offset_from(sc.toks.as_ptr()) as usize;
        let n_ext = out.ext.offset_from(sc.ext.as_ptr()) as usize;
        // The literal bytes were all written by the parse.
        let lits = core::slice::from_raw_parts(lits, n_lit);

        // RLE literals: encoded into the scratch's buf (direct) or straight into the block's
        // place in dst (else); the length is exact either way.
        let mut rle = None;
        if n_lit > 0 && rle_may_win::<S>(lits) {
            let place: &mut [u8] = if direct {
                &mut sc.buf[..]
            } else if cap > RLE_HEADER {
                // Not direct: dst's cap bytes are initialised (contract above).
                core::slice::from_raw_parts_mut(dst.add(RLE_HEADER), cap - RLE_HEADER)
            } else {
                &mut []
            };
            let n = rle_encode(lits, place);
            // Worth decoding only if it saves 1/16. That also keeps n below 2^16.
            if n + ((n_lit * 16) >> 8) < n_lit {
                rle = Some(n);
            }
        }
        // The bits that any stored offset uses.
        let used = sc.offs[..n_seq].iter().fold(0, |a, &v| a | v);
        let width = match used {
            0..=0xFF => W8,
            0x100..=0xFFF => W12,
            _ => W16,
        };
        let ext_at = match rle {
            Some(n) => RLE_HEADER + n,
            None => SEQ_HEADER + n_lit,
        };
        let groups_at = ext_at + n_ext;
        let total = groups_at + n_seq + offsets_len(width, n_seq);
        if total < len {
            if total > cap {
                return Err(Error::OutputTooSmall);
            }
            match rle {
                Some(n) if direct => {
                    ptr::copy_nonoverlapping(sc.buf.as_ptr(), dst.add(RLE_HEADER), n)
                }
                None if !direct => {
                    ptr::copy_nonoverlapping(lits.as_ptr(), dst.add(SEQ_HEADER), n_lit)
                }
                _ => {}
            }
            ptr::copy_nonoverlapping(sc.ext.as_ptr(), dst.add(ext_at), n_ext);
            let (toks, offs) = (&sc.toks[..n_seq], &sc.offs[..n_seq]);
            match width {
                W8 => put_groups::<W8>(dst.add(groups_at), toks, offs),
                W12 => put_groups::<W12>(dst.add(groups_at), toks, offs),
                _ => put_groups::<W16>(dst.add(groups_at), toks, offs),
            }
            // n_seq <= 13,107 has 14 bits, n_lit <= 65,536 has 17.
            let counts = n_seq as u64 | (n_lit as u64) << 14;
            let mut h = (TAG | width) as u64 | counts << 16;
            let mut header_len = SEQ_HEADER;
            if let Some(n) = rle {
                h |= TAG_RLE as u64 | (n as u64) << 48;
                header_len = RLE_HEADER;
            }
            h |= (check_byte(h, total) as u64) << 8;
            ptr::copy_nonoverlapping(h.to_le_bytes().as_ptr(), dst, header_len);
            return Ok(total);
        }
        let total = RAW_HEADER + len;
        if total > cap {
            return Err(Error::OutputTooSmall);
        }
        let h = [TAG, check_byte(TAG as u64, total)];
        ptr::copy_nonoverlapping(h.as_ptr(), dst, RAW_HEADER);
        ptr::copy_nonoverlapping(src.as_ptr(), dst.add(RAW_HEADER), len);
        Ok(total)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The run-of-4 count of the scalar level (word-at-a-time `run4_count`, then the byte
    /// tail) equals a byte-by-byte count, for every length up to 120 on run-rich and run-poor
    /// data (every lane of the word step, the step boundary and the byte tail are hit), and on
    /// high-bit alphabets: the SWAR zero-byte test must not count a lone 0x80 difference byte
    /// as a run, and a carry out of a difference byte >= 0x81 must not hide a run in the lane
    /// above it. Random draws for n 4..=200 at every word offset 0..8, plus every string over
    /// {00, 80, 01} of length 11 and 12 (one full word step, then the tail).
    #[test]
    fn scalar_run4_total_matches_bytewise() {
        use crate::simd::scalar::Scalar;
        fn bytewise(l: &[u8]) -> usize {
            l.windows(4)
                .filter(|w| w[0] == w[1] && w[1] == w[2] && w[2] == w[3])
                .count()
        }
        let mut x = 0x9E37_79B9_7F4A_7C15u64;
        let mut next = || {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x
        };
        for n in 4..120 {
            for dens in [1u64, 2, 3, 256] {
                for _ in 0..8 {
                    let l: Vec<u8> = (0..n).map(|_| (next() % dens) as u8).collect();
                    let want = bytewise(&l);
                    assert_eq!(run4_total::<Scalar>(&l), want, "n {n} dens {dens}");
                }
            }
        }
        // High-bit alphabets, random draws, every word offset.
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
                            *b = a[(next() % a.len() as u64) as usize];
                        }
                        let l = &buf[off..off + n];
                        assert_eq!(
                            run4_total::<Scalar>(l),
                            bytewise(l),
                            "alphabet {a:02X?} n {n} off {off} input {l:02X?}"
                        );
                    }
                }
            }
        }
        // Exhaustive over {00, 80, 01} at lengths 11 and 12.
        let sym = [0x00u8, 0x80, 0x01];
        for n in [11usize, 12] {
            let mut l = vec![0u8; n];
            for code in 0..3usize.pow(n as u32) {
                let mut c = code;
                for b in l.iter_mut() {
                    *b = sym[c % 3];
                    c /= 3;
                }
                assert_eq!(
                    run4_total::<Scalar>(&l),
                    bytewise(&l),
                    "exhaustive n {n} input {l:02X?}"
                );
            }
        }
    }
}
