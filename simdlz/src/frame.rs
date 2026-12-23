//! Frames: a container for data of any length (feature `frame`).
//!
//! A frame splits its content into blocks and stores the content length, a checksum (optional) and
//! an identifier of the dictionary, if there is one. The content is compressed and decompressed in
//! memory; there is no streaming interface.
//!
//! ```
//! use simdlz::frame::{self, FrameOptions};
//!
//! let data = b"abcdefgh".repeat(50_000);
//! let packed = frame::compress(&data, None, &FrameOptions::new())?;
//!
//! // The last argument is the largest content to accept.
//! let back = frame::decompress(&packed, None, 1 << 20)?;
//! assert_eq!(back, data);
//! # Ok::<(), simdlz::Error>(())
//! ```

use xxhash_rust::xxh3::xxh3_64;

use crate::{Compressor, Decompressor, Dict, DictDecompressor, EncoderDict, Error, APPEND_ROOM};

const MAGIC: [u8; 4] = *b"SDLZ";
const VERSION: u8 = 1;
const F_DICT: u8 = 1;
const F_CHECK: u8 = 2;
/// The shortest block. A frame stores each block's length less this, as a u16: the longest block
/// has 65,538 bytes.
const MIN_BLOCK: usize = 3;
/// Bytes of a block's length.
const LEN_BYTES: usize = 2;

/// Options for [`compress`]: the checksum and the block size.
///
/// ```
/// use simdlz::frame::FrameOptions;
///
/// let options = FrameOptions::new().checksum(false).block_size(4096)?;
/// # let packed = simdlz::frame::compress(&[1; 10_000], None, &options)?;
/// # assert_eq!(simdlz::frame::decompress(&packed, None, 10_000)?, [1; 10_000]);
/// # Ok::<(), simdlz::Error>(())
/// ```
#[derive(Debug, Clone)]
pub struct FrameOptions {
    checksum: bool,
    block_log2: u8,
}

impl FrameOptions {
    /// The default options: a checksum, and blocks of 65,536 bytes.
    pub fn new() -> FrameOptions {
        FrameOptions {
            checksum: true,
            block_log2: 16,
        }
    }
    /// Sets whether the frame stores a checksum of its content. The default is `true`.
    pub fn checksum(mut self, on: bool) -> FrameOptions {
        self.checksum = on;
        self
    }
    /// Sets the number of content bytes per block. The default is 65,536, which usually gives the
    /// smallest frame.
    ///
    /// # Errors
    ///
    /// [`Error::InvalidParams`] if `bytes` is not a power of two from 256 to 65,536.
    pub fn block_size(mut self, bytes: usize) -> Result<FrameOptions, Error> {
        if !bytes.is_power_of_two() || !(256..=65_536).contains(&bytes) {
            return Err(Error::InvalidParams);
        }
        self.block_log2 = bytes.trailing_zeros() as u8;
        Ok(self)
    }
}

impl Default for FrameOptions {
    fn default() -> FrameOptions {
        FrameOptions::new()
    }
}

fn dict_id(d: &[u8]) -> [u8; 4] {
    (xxh3_64(d) as u32).to_le_bytes()
}

/// Compresses `src` into one frame, with `dict` if one is given. `src` may be empty.
///
/// # Errors
///
/// None at present.
pub fn compress(
    src: &[u8],
    dict: Option<&EncoderDict>,
    opts: &FrameOptions,
) -> Result<Vec<u8>, Error> {
    let bs = 1usize << opts.block_log2;
    let flags = if dict.is_some() { F_DICT } else { 0 } | if opts.checksum { F_CHECK } else { 0 };
    let mut f = Vec::with_capacity(32 + src.len() + (src.len() / bs + 1) * 4 + 8);
    f.extend_from_slice(&MAGIC);
    f.extend_from_slice(&[VERSION, flags, opts.block_log2, 0]);
    f.extend_from_slice(&(src.len() as u64).to_le_bytes());
    if let Some(d) = dict {
        f.extend_from_slice(&dict_id(d.as_bytes()));
    }
    f.push(xxh3_64(&f) as u8);
    let mut c = Compressor::new();
    for chunk in src.chunks(bs) {
        let at = f.len();
        f.extend_from_slice(&[0; LEN_BYTES]);
        let len = c.compress_block_append(chunk, dict, &mut f)?;
        // 3 <= len <= 65,538.
        f[at..at + LEN_BYTES].copy_from_slice(&((len - MIN_BLOCK) as u16).to_le_bytes());
    }
    if opts.checksum {
        f.extend_from_slice(&(xxh3_64(src) as u32).to_le_bytes());
    }
    Ok(f)
}

/// The block decoder of a frame: with or without its dictionary.
enum Dec {
    Plain(Decompressor),
    Dict(DictDecompressor),
}

/// Checks the content size `cs` that a frame claims, before anything is allocated from it (the
/// frame's "Limits" rule): at most `max_size`, at most what `body` bytes of blocks of `bs` bytes
/// can hold, and small enough for the output and its working room to be one allocation.
fn content_size(cs: u64, max_size: usize, body: usize, bs: usize) -> Result<usize, Error> {
    let most = (body / (LEN_BYTES + MIN_BLOCK)) as u128 * bs as u128;
    let limit = max_size.min(isize::MAX as usize - APPEND_ROOM);
    if cs > limit as u64 || cs as u128 > most {
        return Err(Error::LimitExceeded);
    }
    Ok(cs as usize)
}

/// Decompresses one frame and returns its content.
///
/// `src` must be exactly one frame. If the frame was compressed with a dictionary, `dict` must be
/// the same one; otherwise `dict` is ignored.
///
/// `max_size` is the largest content to accept, in bytes. A short frame can claim a large content,
/// so set a limit that suits your data if the frame comes from an untrusted source. The limit is
/// checked before memory is allocated for the content.
///
/// # Errors
///
/// - [`Error::BadMagic`] if `src` is not a frame.
/// - [`Error::UnsupportedVersion`] if this release cannot read the version.
/// - [`Error::DictRequired`] or [`Error::DictMismatch`] if the dictionary is missing or is not the
///   right one.
/// - [`Error::LimitExceeded`] if the content is larger than `max_size`.
/// - [`Error::ChecksumMismatch`] if the content does not match the checksum.
/// - Another [`Error`] if the frame is damaged.
pub fn decompress(src: &[u8], dict: Option<&Dict>, max_size: usize) -> Result<Vec<u8>, Error> {
    if src.len() < 4 || src[..4] != MAGIC {
        return Err(Error::BadMagic);
    }
    let Some(&version) = src.get(4) else {
        return Err(Error::BadHeader);
    };
    if version != VERSION {
        return Err(Error::UnsupportedVersion(version));
    }
    if src.len() < 17 {
        return Err(Error::BadHeader);
    }
    let flags = src[5];
    let hl = 16 + if flags & F_DICT != 0 { 4 } else { 0 };
    if src.len() < hl + 1 || src[hl] != xxh3_64(&src[..hl]) as u8 {
        return Err(Error::BadHeader);
    }
    let log2 = src[6];
    if flags & !(F_DICT | F_CHECK) != 0 || !(8..=16).contains(&log2) || src[7] != 0 {
        return Err(Error::BadHeader);
    }
    let bs = 1usize << log2;
    let mut cs8 = [0u8; 8];
    cs8.copy_from_slice(&src[8..16]);
    let cs = u64::from_le_bytes(cs8);
    let mut dec = if flags & F_DICT != 0 {
        let Some(d) = dict else {
            return Err(Error::DictRequired);
        };
        if src[16..20] != dict_id(d.as_bytes()) {
            return Err(Error::DictMismatch);
        }
        Dec::Dict(DictDecompressor::new(d))
    } else {
        Dec::Plain(Decompressor::new())
    };
    let tail = if flags & F_CHECK != 0 { 4 } else { 0 };
    let body = src.len().saturating_sub(hl + 1 + tail);
    let cs = content_size(cs, max_size, body, bs)?;
    // One allocation: the content plus the working room a block decode reserves past it.
    let mut out = Vec::with_capacity(cs + APPEND_ROOM);
    let mut p = hl + 1;
    let end = src.len() - tail;
    while out.len() < cs {
        let n = bs.min(cs - out.len());
        let rest = &src[p..end];
        let Some((h, rest)) = rest.split_first_chunk::<LEN_BYTES>() else {
            return Err(Error::BadHeader);
        };
        let blen = MIN_BLOCK + u16::from_le_bytes(*h) as usize;
        let Some(b) = rest.get(..blen) else {
            return Err(Error::BadHeader);
        };
        match &mut dec {
            Dec::Plain(d) => d.decompress_block_append(b, n, &mut out)?,
            Dec::Dict(d) => {
                let at = out.len();
                out.resize(at + n, 0);
                d.decompress_block_into(b, n, &mut out[at..])?;
            }
        }
        p += LEN_BYTES + blen;
    }
    if p != end {
        return Err(Error::Corrupt);
    }
    if tail == 4 && src[end..] != (xxh3_64(&out) as u32).to_le_bytes() {
        return Err(Error::ChecksumMismatch);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The three limits of the content size, on both sides of each.
    #[test]
    fn content_size_limits() {
        let room = isize::MAX as usize - APPEND_ROOM;
        // The caller's.
        assert_eq!(content_size(1000, 1000, usize::MAX, 65_536), Ok(1000));
        let r = content_size(1001, 1000, usize::MAX, 65_536);
        assert_eq!(r, Err(Error::LimitExceeded));
        // What three blocks can hold: each takes at least 3 bytes, with its length.
        assert_eq!(content_size(768, usize::MAX, 11, 256), Ok(768));
        let r = content_size(769, usize::MAX, 11, 256);
        assert_eq!(r, Err(Error::LimitExceeded));
        // One allocation, working room included.
        let r = content_size(room as u64, usize::MAX, usize::MAX, 65_536);
        assert_eq!(r, Ok(room));
        for cs in [
            room as u64 + 1,
            isize::MAX as u64,
            usize::MAX as u64,
            u64::MAX,
        ] {
            let r = content_size(cs, usize::MAX, usize::MAX, 65_536);
            assert_eq!(r, Err(Error::LimitExceeded), "{cs}");
        }
    }

    /// A frame can claim a content size that no allocation can hold, where addresses have 32 bits.
    #[cfg(target_pointer_width = "32")]
    #[test]
    fn content_size_past_the_largest_allocation() {
        let mut f = Vec::new();
        f.extend_from_slice(&MAGIC);
        f.extend_from_slice(&[VERSION, 0, 16, 0]);
        f.extend_from_slice(&(isize::MAX as u64).to_le_bytes());
        f.push(xxh3_64(&f) as u8);
        f.resize(200_000, 0);
        let r = decompress(&f, None, usize::MAX);
        assert_eq!(r, Err(Error::LimitExceeded));
    }
}
