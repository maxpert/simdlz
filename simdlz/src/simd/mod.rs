//! Instruction-set levels and the private kernel tables.
//!
//! The codec's leaf operations (a 16-byte compare, a 32-byte copy) run once per sequence, so a
//! call per leaf would cost more than the leaf. The tables therefore hold whole-block entry
//! points (`encode`, the decode entries, the replay index build, the self-test): each is one
//! function per level, compiled with that level's `#[target_feature]`s, in which the generic,
//! plain-Rust codec body (`enc`, `dec`) is monomorphised over the level's [`Simd`] primitives
//! and inlined. The primitives are the only SIMD code.
//!
//! Every level produces identical bytes: encoder output, index tables and decoder results
//! (including the error on corrupt input) equal the scalar level's. The scalar implementation
//! of each primitive defines its semantics.

use crate::enc::{EncScratch, IndexRef};
use crate::format::Sections;
use crate::{Error, Isa};

pub(crate) mod scalar;
#[cfg(simdlz_internal)]
mod selftest;

#[cfg(all(target_arch = "aarch64", target_endian = "little"))]
pub(crate) mod neon;

#[cfg(target_arch = "x86_64")]
pub(crate) mod x86;

/// Whole-block entry points for one level.
///
/// Safety invariant: a table whose level is not available on the running CPU is never handed
/// out; only [`Kernels::for_isa`] returns ISA tables and it checks availability first
/// (`scalar_w32` uses scalar primitives only). That makes calling the pointers sound although
/// they name `#[target_feature]` code.
pub(crate) struct Kernels {
    pub(crate) isa: Isa,
    /// Encodes a block without a dictionary into `dst` (`cap` bytes); see `enc::encode_plain`.
    pub(crate) encode_plain: EncodePlainFn,
    /// Encodes a block with a dictionary; see `enc::encode_dict` and `enc::encode_dict_large`.
    pub(crate) encode_dict: EncodeDictFn,
    /// Decodes a block without a dictionary; see `dec::plain_impl`.
    pub(crate) dec_plain: PlainFn,
    /// Decodes into a `[dictionary | block | tail]` buffer, then copies the block to `out`.
    pub(crate) dec_own_into: OwnIntoFn,
    /// Decodes into a `[dictionary | block | tail]` buffer and leaves the block there.
    pub(crate) dec_own_ref: OwnRefFn,
    /// The replay-built dictionary index (`dict.rs`).
    pub(crate) build_replay: unsafe fn(&[u8], &[u8]) -> Vec<u32>,
    /// The primitive self-test (`--cfg simdlz_internal`).
    #[cfg(simdlz_internal)]
    pub(crate) selftest: unsafe fn() -> Result<u64, String>,
}

pub(crate) type EncodePlainFn =
    unsafe fn(&mut EncScratch, &[u8], *mut u8, usize) -> Result<usize, Error>;
pub(crate) type EncodeDictFn =
    unsafe fn(&mut EncScratch, &[u8], &IndexRef<'_>, *mut u8, usize) -> Result<usize, Error>;
pub(crate) type PlainFn =
    unsafe fn(&mut Vec<u8>, &[u8], usize, *mut u8, usize) -> Result<(), Error>;
pub(crate) type OwnIntoFn =
    unsafe fn(&mut Vec<u8>, &mut [u8], usize, &[u8], &mut [u8]) -> Result<(), Error>;
pub(crate) type OwnRefFn =
    unsafe fn(&mut Vec<u8>, &mut [u8], usize, &[u8], usize) -> Result<(), Error>;

/// aarch64 copy-out after a dictionary decode: the level's 32-byte copies; x86 keeps libc
/// `memcpy` (`rep movsb`, faster on Ivy Bridge).
pub(crate) const SIMD_COPY_OUT: bool = cfg!(target_arch = "aarch64");
/// The dictionary decode loop: aarch64 uses the capacity as it is; x86 hides it from the optimiser
/// (with a known capacity LLVM rewrites the cursor as base + index, one more add per update).
pub(crate) const PLAIN_CAP: bool = cfg!(target_arch = "aarch64");

impl Kernels {
    /// The table of `isa`, if this CPU runs it.
    pub(crate) fn for_isa(isa: Isa) -> Result<&'static Kernels, Error> {
        if !isa.is_available() {
            return Err(Error::IsaUnavailable(isa));
        }
        let t: Option<&'static Kernels> = match isa {
            Isa::Scalar => Some(&scalar::KERNELS),
            #[cfg(all(target_arch = "aarch64", target_endian = "little"))]
            Isa::Neon => Some(&neon::KERNELS),
            #[cfg(target_arch = "x86_64")]
            Isa::Sse42 => Some(&x86::SSE42),
            #[cfg(target_arch = "x86_64")]
            Isa::Avx2 => Some(&x86::AVX2),
            #[allow(unreachable_patterns)]
            _ => None,
        };
        t.ok_or(Error::IsaUnavailable(isa))
    }

    /// The best table of this CPU.
    pub(crate) fn detect() -> &'static Kernels {
        Kernels::for_isa(Isa::detect()).unwrap_or(&scalar::KERNELS)
    }

    /// Test-only table: scalar primitives driven through the AVX2 level's control flow
    /// (32-byte compare width, 32-then-16 RLE prefilter chunks). Reports `Isa::Scalar`.
    #[cfg(simdlz_internal)]
    pub(crate) fn scalar_w32() -> &'static Kernels {
        &scalar::KERNELS_W32
    }
}

pub(crate) fn is_available(isa: Isa) -> bool {
    match isa {
        Isa::Scalar => true,
        #[cfg(all(target_arch = "aarch64", target_endian = "little"))]
        Isa::Neon => std::arch::is_aarch64_feature_detected!("neon"),
        #[cfg(target_arch = "x86_64")]
        Isa::Sse42 => x86::has_sse42(),
        #[cfg(target_arch = "x86_64")]
        Isa::Avx2 => x86::has_avx2(),
        #[allow(unreachable_patterns)]
        _ => false,
    }
}

/// The SIMD primitives of one level. Every method is `#[inline(always)]` so it is compiled
/// inside the level's `#[target_feature]` entry point. Semantics are those of the scalar impl.
///
/// # Safety
/// Callers guarantee the pointer ranges each method documents are valid.
pub(crate) trait Simd: Copy + 'static {
    /// Width of [`Simd::mismatch_w`]: 16, or 32 for AVX2.
    const CMP_W: usize;
    /// The dictionary decode loop (x86 tuning; the aarch64 levels and x86 scalar keep the default):
    /// each sequence of a group loads its own offset instead of extracting it from a word that
    /// holds all four, which then does not take up a register. Same bytes read, same checks.
    const DEC_OFF_LOADS: bool = false;
    /// Index of the first `i < CMP_W` with `a[i] != b[i]`, or `CMP_W` if all equal.
    /// Reads `CMP_W` bytes from each.
    unsafe fn mismatch_w(a: *const u8, b: *const u8) -> usize;
    /// Loads 16 bytes from `s`, then stores them at `d` (ranges may overlap).
    unsafe fn copy16(d: *mut u8, s: *const u8);
    /// Loads 32 bytes from `s`, then stores them at `d` (all loads before any store).
    unsafe fn copy32(d: *mut u8, s: *const u8);
    /// Stores 16 copies of `v` at `d`.
    unsafe fn fill16(d: *mut u8, v: u8);
    /// Counts positions `i` with `p[i] == p[i+1] == p[i+2] == p[i+3]` for i in 0..end, where
    /// `end` is any value the impl picks with `end + 3 <= n`; returns `(count, end)`.
    /// The caller counts the rest. (Scalar steps eight positions at a time in integer code.)
    unsafe fn run4_count(p: *const u8, n: usize) -> (usize, usize);
    /// `off` in 2..=31, `ml` <= 32: builds `p[i] = *(dst - off + i % off)` for i < 32 (reads 32
    /// bytes at dst - off; uses only the first `off`), then stores `p[..16]` at dst if
    /// `ml <= 16`, else `p[..32]`.
    unsafe fn overlap_short(dst: *mut u8, off: usize, ml: usize);
    /// `off` in 2..=31: the same 32-byte `p`, stored at dst + k for k = 0, st, 2 st, ... while
    /// k < ml, st = `STRIDE32[off]`.
    unsafe fn overlap_run32(dst: *mut u8, off: usize, ml: usize);
    /// Continues the last `off` bytes before `dst` for 16 bytes: `dst[i] = *(dst - off + i % off)`
    /// for `off <= 16`, a plain copy from `dst - off` above. Reads only the 16 bytes at
    /// `dst - max(off, 16)`; `off >= 1`.
    unsafe fn repeat16(dst: *mut u8, off: usize);
    /// The lengths of up to `n <= 128` groups of `stride` bytes at `t`, each of which starts with
    /// its four tokens.
    /// Group `i` gives the eight bytes ll0, ml0, ll1, ml1, .. of `out[i]`: the token's nibble,
    /// plus the next byte of the extras if the nibble is 15, plus 5 for a match.
    ///
    /// Stops before a group that starts with the extras cursor past `end`, or that uses an
    /// extras byte of 0x80 or more (the first byte of a longer varint, or not an extra at all).
    /// The bytes used are not checked against `end`: the caller compares the returned cursor.
    ///
    /// Reads 8 bytes at the cursor, which is then at or before `end`: 8 bytes must be readable at
    /// `end`. Writes at most `n` words at `out`.
    unsafe fn group_lengths(
        t: *const u8,
        stride: usize,
        n: usize,
        ext: *const u8,
        end: *const u8,
        out: *mut u64,
    ) -> GroupLengths;
    /// The sequence loop without a dictionary (`dec::seqs_plain`), compiled with this level's
    /// features and not inlined.
    unsafe fn seqs_plain<const W: u8>(
        s: &Sections<'_>,
        dst: *mut u8,
        cap: usize,
        n: usize,
    ) -> Result<(), Error>;
    /// The sequence loop with a dictionary (`dec::seqs_dict`), as `seqs_plain`.
    unsafe fn seqs_dict<const W: u8>(
        s: &Sections<'_>,
        dst: *mut u8,
        dn: usize,
        n: usize,
    ) -> Result<(), Error>;
}

/// What [`Simd::group_lengths`] returns.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct GroupLengths {
    /// Groups done.
    pub(crate) groups: usize,
    /// The extras cursor after them; it can be past the end of the extras.
    pub(crate) ext: *const u8,
    /// Sum of their literal lengths.
    pub(crate) lits: usize,
    /// Sum of their match lengths.
    pub(crate) matches: usize,
}

/// What [`Simd::group_lengths`] adds to the bytes of a group: 5 to each match length.
pub(crate) const MATCH_BASE: u64 = 0x0500_0500_0500_0500;

/// `REPEAT16[off][i] = 16 - off + i % off`: the bytes that follow the 16 before `dst` when the
/// last `off` of them repeat.
#[repr(align(16))]
pub(crate) struct Repeat16(pub(crate) [[u8; 16]; 17]);
pub(crate) static REPEAT16: Repeat16 = {
    let mut m = [[0u8; 16]; 17];
    let mut off = 1;
    while off <= 16 {
        let mut i = 0;
        while i < 16 {
            m[off][i] = (16 - off + i % off) as u8;
            i += 1;
        }
        off += 1;
    }
    Repeat16(m)
};

/// `SPREAD[m][i]`: the number of bits set below bit `i` of `m` if bit `i` is set, else 0xFF (a
/// shuffle index that gives 0). Moves the next extras bytes to the lengths that need them.
#[cfg(any(
    all(target_arch = "aarch64", target_endian = "little"),
    target_arch = "x86_64"
))]
#[repr(align(64))]
pub(crate) struct Spread(pub(crate) [[u8; 8]; 256]);
#[cfg(any(
    all(target_arch = "aarch64", target_endian = "little"),
    target_arch = "x86_64"
))]
pub(crate) static SPREAD: Spread = {
    let mut t = [[0xFFu8; 8]; 256];
    let mut m = 0;
    while m < 256 {
        let (mut i, mut n) = (0, 0);
        while i < 8 {
            if m >> i & 1 == 1 {
                t[m][i] = n;
                n += 1;
            }
            i += 1;
        }
        m += 1;
    }
    Spread(t)
};

/// `MASKS32[off][i] = i % off` for offsets 1..31 (the overlap shuffles).
#[repr(align(32))]
pub(crate) struct Masks32(pub(crate) [[u8; 32]; 32]);
pub(crate) static MASKS32: Masks32 = {
    let mut m = [[0u8; 32]; 32];
    let mut off = 1;
    while off < 32 {
        let mut i = 0;
        while i < 32 {
            m[off][i] = (i % off) as u8;
            i += 1;
        }
        off += 1;
    }
    Masks32(m)
};
/// The largest multiple of `off` <= 32 (overlap store stride).
pub(crate) static STRIDE32: [u8; 32] = {
    let mut s = [32u8; 32];
    let mut off = 2;
    while off < 32 {
        s[off] = ((32 / off) * off) as u8;
        off += 1;
    }
    s
};

/// Generates a level's entry points and its out-of-line encoder and decoder loops. With a feature
/// string every function gets `#[target_feature(enable = ...)]`.
macro_rules! level_entries {
    ($S:ty $(, $feat:literal)?) => {
        #[inline(never)]
        $(#[target_feature(enable = $feat)])?
        unsafe fn plain_loop<const BITS: u32>(e: &mut $crate::enc::EncScratch, src: &[u8], dst: *mut u8, cap: usize) -> Result<usize, $crate::Error> {
            // SAFETY: forwarded caller contract (the table's level is available).
            unsafe { $crate::enc::encode_plain::<$S, BITS>(e, src, dst, cap) }
        }
        pub(crate) unsafe fn encode_plain(e: &mut $crate::enc::EncScratch, src: &[u8], dst: *mut u8, cap: usize) -> Result<usize, $crate::Error> {
            // SAFETY: forwarded caller contract; the table size is that of the block.
            unsafe {
                match $crate::enc::table_bits(src.len()) {
                    $crate::enc::BITS_1K => plain_loop::<{ $crate::enc::BITS_1K }>(e, src, dst, cap),
                    $crate::enc::BITS_4K => plain_loop::<{ $crate::enc::BITS_4K }>(e, src, dst, cap),
                    _ => plain_loop::<{ $crate::enc::BITS_64K }>(e, src, dst, cap),
                }
            }
        }
        #[inline(never)]
        $(#[target_feature(enable = $feat)])?
        unsafe fn dict_loop<const BITS: u32>(e: &mut $crate::enc::EncScratch, src: &[u8], ix: &$crate::enc::IndexRef<'_>, dst: *mut u8, cap: usize) -> Result<usize, $crate::Error> {
            // SAFETY: forwarded caller contract.
            unsafe { $crate::enc::encode_dict::<$S, BITS>(e, src, ix, dst, cap) }
        }
        #[inline(never)]
        $(#[target_feature(enable = $feat)])?
        unsafe fn dict_large_loop(e: &mut $crate::enc::EncScratch, src: &[u8], ix: &$crate::enc::IndexRef<'_>, dst: *mut u8, cap: usize) -> Result<usize, $crate::Error> {
            // SAFETY: forwarded caller contract.
            unsafe { $crate::enc::encode_dict_large::<$S>(e, src, ix, dst, cap) }
        }
        pub(crate) unsafe fn encode_dict(e: &mut $crate::enc::EncScratch, src: &[u8], ix: &$crate::enc::IndexRef<'_>, dst: *mut u8, cap: usize) -> Result<usize, $crate::Error> {
            // SAFETY: as encode_plain; the caller allocated the index copy for a large block.
            unsafe {
                if src.len() > $crate::enc::DICT_TWO_TABLES_MAX {
                    return dict_large_loop(e, src, ix, dst, cap);
                }
                match $crate::enc::table_bits(src.len()) {
                    $crate::enc::BITS_1K => dict_loop::<{ $crate::enc::BITS_1K }>(e, src, ix, dst, cap),
                    $crate::enc::BITS_4K => dict_loop::<{ $crate::enc::BITS_4K }>(e, src, ix, dst, cap),
                    _ => dict_loop::<{ $crate::enc::BITS_64K }>(e, src, ix, dst, cap),
                }
            }
        }
        $(#[target_feature(enable = $feat)])?
        pub(crate) unsafe fn dec_plain(rle: &mut Vec<u8>, src: &[u8], n: usize, dst: *mut u8, cap: usize) -> Result<(), $crate::Error> {
            // SAFETY: forwarded caller contract.
            unsafe { $crate::dec::plain_impl::<$S>(rle, src, n, dst, cap) }
        }
        $(#[target_feature(enable = $feat)])?
        pub(crate) unsafe fn dec_own_into(rle: &mut Vec<u8>, buf: &mut [u8], dn: usize, src: &[u8], out: &mut [u8]) -> Result<(), $crate::Error> {
            // SAFETY: forwarded caller contract.
            unsafe { $crate::dec::own_into_impl::<$S>(rle, buf, dn, src, out) }
        }
        $(#[target_feature(enable = $feat)])?
        pub(crate) unsafe fn dec_own_ref(rle: &mut Vec<u8>, buf: &mut [u8], dn: usize, src: &[u8], n: usize) -> Result<(), $crate::Error> {
            // SAFETY: forwarded caller contract.
            unsafe { $crate::dec::own_ref_impl::<$S>(rle, buf, dn, src, n) }
        }
        #[inline(never)]
        $(#[target_feature(enable = $feat)])?
        pub(crate) unsafe fn seqs_plain<const W: u8>(s: &$crate::format::Sections<'_>, dst: *mut u8, cap: usize, n: usize) -> Result<(), $crate::Error> {
            // SAFETY: forwarded caller contract.
            unsafe { $crate::dec::seqs_plain::<$S, W>(s, dst, cap, n) }
        }
        #[inline(never)]
        $(#[target_feature(enable = $feat)])?
        pub(crate) unsafe fn seqs_dict<const W: u8>(s: &$crate::format::Sections<'_>, dst: *mut u8, dn: usize, n: usize) -> Result<(), $crate::Error> {
            // SAFETY: forwarded caller contract.
            unsafe { $crate::dec::seqs_dict::<$S, W>(s, dst, dn, n) }
        }
        $(#[target_feature(enable = $feat)])?
        pub(crate) unsafe fn build_replay(dict: &[u8], prefix: &[u8]) -> Vec<u32> {
            // SAFETY: forwarded caller contract.
            unsafe { $crate::dict::replay_impl::<$S>(dict, prefix) }
        }
        #[cfg(simdlz_internal)]
        $(#[target_feature(enable = $feat)])?
        pub(crate) unsafe fn selftest() -> Result<u64, String> {
            // SAFETY: forwarded caller contract.
            unsafe { $crate::simd::selftest::run::<$S>() }
        }
    };
}
pub(crate) use level_entries;

/// The table of a module generated by [`level_entries!`].
macro_rules! kernels_of {
    ($isa:expr, $m:ident) => {
        $crate::simd::Kernels {
            isa: $isa,
            encode_plain: $m::encode_plain,
            encode_dict: $m::encode_dict,
            dec_plain: $m::dec_plain,
            dec_own_into: $m::dec_own_into,
            dec_own_ref: $m::dec_own_ref,
            build_replay: $m::build_replay,
            #[cfg(simdlz_internal)]
            selftest: $m::selftest,
        }
    };
}
pub(crate) use kernels_of;
