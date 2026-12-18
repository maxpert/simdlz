//! Block framing shared by encoder and decoder (ZXC v9 block header). Plain Rust.

const G: u64 = 0x9E37_79B9_7F4A_7C15;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum E {
    Header,
    Type,
    Unsupported,
    Corrupt,
    Offset,
    Overflow,
    Size,
}

/// 8-bit block header checksum: header as LE u64 with byte 7 zeroed.
#[inline]
pub fn hdr_check(h: &[u8]) -> u8 {
    let mut b = [0u8; 8];
    b.copy_from_slice(&h[..8]);
    b[7] = 0;
    ((u64::from_le_bytes(b) ^ G).wrapping_mul(G) >> 56) as u8
}
