//! Block v1: header, limits and section parsing. Plain Rust.

use crate::simd::Simd;
use crate::{Error, MAX_BLOCK_SIZE};

/// Bytes a block may be longer than its content: the header of a raw block.
pub(crate) const RAW_HEADER: usize = 2;
/// Header of a sequence block.
pub(crate) const SEQ_HEADER: usize = 6;
/// Header of a sequence block with RLE literals.
pub(crate) const RLE_HEADER: usize = 8;

/// Tag of a raw block. A sequence block's tag adds its offset width, and `TAG_RLE` if its
/// literals are run-length encoded.
pub(crate) const TAG: u8 = 0x80;
pub(crate) const TAG_RLE: u8 = 4;

/// Offset widths, as the tag stores them.
pub(crate) const W8: u8 = 1;
pub(crate) const W16: u8 = 2;
pub(crate) const W12: u8 = 3;

/// Bits of one stored offset.
#[inline(always)]
pub(crate) const fn offset_bits(width: u8) -> usize {
    match width {
        W8 => 8,
        W12 => 12,
        _ => 16,
    }
}

/// Bytes of a full group: four tokens and their offsets.
#[inline(always)]
pub(crate) const fn group_len(width: u8) -> usize {
    4 + offset_bits(width) / 2
}

/// Bytes of the offsets of `n` sequences. Only the last group can hold an odd number of 12-bit
/// offsets, so this is right for a whole block as well as for one group.
#[inline(always)]
pub(crate) const fn offsets_len(width: u8, n: usize) -> usize {
    (n * offset_bits(width)).div_ceil(8)
}

/// Bytes the decode loops may read past a literal run. Raw literals have the rest of the block
/// behind them, which can be shorter: the loops check for that. RLE literals are decoded into a
/// buffer with this many zero bytes after them.
pub(crate) const LIT_SLACK: usize = 64;
/// Room of the RLE literal buffer past `n_lit`: `LIT_SLACK`, and the up to 15 bytes that a
/// 16-byte run copy writes past its end.
pub(crate) const RLE_ROOM: usize = 160;

const G: u64 = 0x9E37_79B9_7F4A_7C15;

/// The check byte. `header` is the header read as a little-endian u64, with byte 1 and the bytes
/// past its end 0; `total` is the length of the block.
#[inline(always)]
pub(crate) fn check_byte(header: u64, total: usize) -> u8 {
    (((header ^ G).wrapping_mul(G) ^ total as u64).wrapping_mul(G) >> 56) as u8
}

/// `raw_len` limits: 1..=MAX_BLOCK_SIZE.
#[inline]
pub(crate) fn check_raw_len(n: usize) -> Result<(), Error> {
    if n == 0 {
        Err(Error::EmptyInput)
    } else if n > MAX_BLOCK_SIZE {
        Err(Error::InputTooLarge)
    } else {
        Ok(())
    }
}

/// A block whose tag, check byte and length are valid.
pub(crate) enum Block<'a> {
    /// The content.
    Raw(&'a [u8]),
    /// The whole block, header included.
    Seq(&'a [u8]),
}

/// Checks the tag, the check byte and the length of a block of `n` decoded bytes.
#[inline(always)]
pub(crate) fn block(src: &[u8], n: usize) -> Result<Block<'_>, Error> {
    if src.len() < RAW_HEADER {
        return Err(Error::BadHeader);
    }
    let tag = src[0];
    if tag == TAG {
        if src[1] != check_byte(tag as u64, src.len()) {
            return Err(Error::BadHeader);
        }
        if src.len() - RAW_HEADER != n {
            return Err(Error::LengthMismatch);
        }
        return Ok(Block::Raw(&src[RAW_HEADER..]));
    }
    // What remains is 0x81..=0x83 and 0x85..=0x87.
    if tag & !7 != TAG || tag & 3 == 0 {
        return Err(Error::Unsupported);
    }
    let rle = tag & TAG_RLE != 0;
    if src.len() < if rle { RLE_HEADER } else { SEQ_HEADER } {
        return Err(Error::BadHeader);
    }
    let counts = u32::from_le_bytes([src[2], src[3], src[4], src[5]]) as u64;
    let lit_comp = if rle {
        u16::from_le_bytes([src[6], src[7]]) as u64
    } else {
        0
    };
    if src[1] != check_byte(tag as u64 | counts << 16 | lit_comp << 48, src.len()) {
        return Err(Error::BadHeader);
    }
    if src.len() > n + RAW_HEADER {
        return Err(Error::InputTooLarge);
    }
    Ok(Block::Seq(src))
}

/// The sections of a sequence block.
pub(crate) struct Sections<'a> {
    pub(crate) n_seq: usize,
    /// `W8`, `W16` or `W12`.
    pub(crate) width: u8,
    /// The `n_lit` literals and what may be read after them: the rest of the block, or
    /// `LIT_SLACK` zero bytes behind RLE literals.
    pub(crate) lits: &'a [u8],
    pub(crate) n_lit: usize,
    /// The whole block. The extras are `blk[extras..groups]`, the groups `blk[groups..]`, which
    /// is exactly `n_seq + offsets_len(width, n_seq)` bytes.
    pub(crate) blk: &'a [u8],
    pub(crate) extras: usize,
    pub(crate) groups: usize,
}

/// Decodes the RLE literal section `p[q..q + sl]` of block `p` into `rle` (`n` bytes, then
/// `LIT_SLACK` zero bytes; the buffer only grows).
#[inline(always)]
fn rle_decode<S: Simd>(
    p: &[u8],
    q: usize,
    sl: usize,
    n: usize,
    rle: &mut Vec<u8>,
) -> Result<(), Error> {
    let sec = &p[q..q + sl];
    rle.clear();
    rle.reserve(n + RLE_ROOM);
    let dst = rle.as_mut_ptr();
    // The 16-byte literal copies may read past the section, into the rest of the block: the
    // source pointer is derived from the whole block.
    // SAFETY: q + sl <= p.len().
    let sp = unsafe { p.as_ptr().add(q) };
    let (mut r, mut w) = (0usize, 0usize);
    while r < sl && w < n {
        let t = sec[r];
        r += 1;
        if t < 0x80 {
            let len = t as usize + 1;
            if w + len > n || r + len > sl {
                return Err(Error::Corrupt);
            }
            // SAFETY: r + len <= sl, so the exact copy reads inside the section. The chunks read
            // below sp + r + len + 15, which the test keeps inside p. Both write below
            // w + len + 15 <= n + 15, inside the capacity of n + RLE_ROOM.
            unsafe {
                if q + r + len + 15 > p.len() {
                    core::ptr::copy_nonoverlapping(sp.add(r), dst.add(w), len);
                } else {
                    let mut k = 0;
                    while k < len {
                        S::copy16(dst.add(w + k), sp.add(r + k));
                        k += 16;
                    }
                }
            }
            r += len;
            w += len;
        } else {
            let len = (t & 0x7F) as usize + 4;
            if w + len > n || r >= sl {
                return Err(Error::Corrupt);
            }
            let v = sec[r];
            r += 1;
            // SAFETY: writes below w + len + 15 <= n + 15, inside the capacity.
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
        return Err(Error::Corrupt);
    }
    // SAFETY: n + LIT_SLACK <= capacity; bytes 0..n were written above, and the slack here, so
    // that the decode loops' reads past the literals see defined bytes.
    unsafe {
        core::ptr::write_bytes(dst.add(n), 0, LIT_SLACK);
        rle.set_len(n + LIT_SLACK);
    }
    Ok(())
}

/// Splits a sequence block (as [`block`] returns it) of `n` (1..=MAX_BLOCK_SIZE) decoded bytes:
/// the limits of `n_seq` and `n_lit`, the section sizes and the spare bits. Decodes RLE literals
/// into `rle`.
#[inline(always)]
pub(crate) fn sections<'a, S: Simd>(
    blk: &'a [u8],
    rle: &'a mut Vec<u8>,
    n: usize,
) -> Result<Sections<'a>, Error> {
    let counts = u32::from_le_bytes([blk[2], blk[3], blk[4], blk[5]]) as usize;
    let (n_seq, n_lit) = (counts & 0x3FFF, counts >> 14);
    // The reserved top bit is still in n_lit, which it takes to 2^17 or more: rejected here too.
    if n_seq > n / 5 || n_lit > n {
        return Err(Error::Corrupt);
    }
    let width = blk[0] & 3;
    let is_rle = blk[0] & TAG_RLE != 0;
    let (at, lit_len) = if is_rle {
        let lit_comp = u16::from_le_bytes([blk[6], blk[7]]);
        (RLE_HEADER, lit_comp as usize)
    } else {
        (SEQ_HEADER, n_lit)
    };
    // At most 8 + 65,536 + 3 * 13,107: no overflow.
    let extras = at + lit_len;
    let groups_len = n_seq + offsets_len(width, n_seq);
    if extras + groups_len > blk.len() {
        return Err(Error::Corrupt);
    }
    // The last of an odd number of 12-bit offsets leaves the top half of the last byte unused.
    if width == W12 && n_seq & 1 == 1 && blk[blk.len() - 1] >> 4 != 0 {
        return Err(Error::Corrupt);
    }
    let lits: &'a [u8] = if is_rle {
        rle_decode::<S>(blk, at, lit_len, n_lit, rle)?;
        &rle[..]
    } else {
        &blk[at..]
    };
    Ok(Sections {
        n_seq,
        width,
        lits,
        n_lit,
        blk,
        extras,
        groups: blk.len() - groups_len,
    })
}
