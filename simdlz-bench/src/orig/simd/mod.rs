//! Level detection and dispatch for simdlz, mirroring `gluon-simd`.
//!
//! Same shape as `gluon-simd`: a [`SimdLevel`] enum with the same names, detection and
//! `SIMDLZ_SIMD` override; one static [`Kernels`] table per level, chosen once (per encoder /
//! decoder construction) and handed out only for levels the CPU supports.
//!
//! The difference is granularity. `gluon-simd` kernels are leaf functions (a call per kernel).
//! the codec's leaf operations (a 16-byte compare, a 16-byte copy) run once per sequence, so a call
//! per leaf would cost more than the leaf. Here the table holds whole-page entry points
//! (`encode`, `decode_into`, `decode_ref`, `build_index`): each is one `#[target_feature]` function per level in
//! which the generic, plain-Rust codec body (`enc.rs`, `dec.rs`) is monomorphised over that
//! level's [`Simd`] primitives and inlined. The primitives are the only SIMD code.
//!
//! Every level produces identical bytes: encoder output, index tables and decoder results
//! (including the error and the output buffer on corrupt input) are equal to the scalar level's.
//! The scalar implementation of each primitive defines its semantics.

use std::fmt;

use crate::orig::blk::E;
use crate::orig::dec::{Cx, DecScratch, PadDict, Spl, St};
use crate::orig::enc::{DictIndex, EncScratch};
use crate::orig::zdec::{ZDict, ZScratch};

pub mod scalar;
mod selftest;

#[cfg(all(target_arch = "aarch64", target_endian = "little"))]
pub mod neon;

#[cfg(target_arch = "x86_64")]
pub mod x86;

/// A SIMD instruction-set level (same names and order as `gluon_simd::SimdLevel`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SimdLevel {
    /// Portable reference code. Defines every primitive's semantics.
    Scalar,
    /// AArch64 Advanced SIMD (128-bit).
    Neon,
    /// x86-64-v2: SSE4.2 and POPCNT (the primitives use SSE2 + SSSE3 `pshufb`).
    Sse42,
    /// x86-64-v3: AVX2, BMI1, BMI2, LZCNT.
    Avx2,
    /// AVX-512: no primitive of its own yet; uses the AVX2 table (as `gluon-simd`'s page
    /// kernels do).
    Avx512,
}

impl SimdLevel {
    pub const ALL: [SimdLevel; 5] = [SimdLevel::Scalar, SimdLevel::Neon, SimdLevel::Sse42, SimdLevel::Avx2, SimdLevel::Avx512];

    /// The name used by `SIMDLZ_SIMD`.
    pub const fn name(self) -> &'static str {
        match self {
            SimdLevel::Scalar => "scalar",
            SimdLevel::Neon => "neon",
            SimdLevel::Sse42 => "sse42",
            SimdLevel::Avx2 => "avx2",
            SimdLevel::Avx512 => "avx512",
        }
    }

    pub fn parse(s: &str) -> Option<SimdLevel> {
        SimdLevel::ALL.into_iter().find(|l| l.name().eq_ignore_ascii_case(s.trim()))
    }

    /// Whether this CPU supports the level (same feature sets as `gluon-simd`).
    pub fn is_available(self) -> bool {
        match self {
            SimdLevel::Scalar => true,
            #[cfg(all(target_arch = "aarch64", target_endian = "little"))]
            SimdLevel::Neon => std::arch::is_aarch64_feature_detected!("neon"),
            #[cfg(target_arch = "x86_64")]
            SimdLevel::Sse42 => x86::has_sse42(),
            #[cfg(target_arch = "x86_64")]
            SimdLevel::Avx2 => x86::has_avx2(),
            #[cfg(target_arch = "x86_64")]
            SimdLevel::Avx512 => x86::has_avx512(),
            #[allow(unreachable_patterns)]
            _ => false,
        }
    }

    pub fn detect() -> SimdLevel {
        SimdLevel::ALL.into_iter().rev().find(|l| l.is_available()).unwrap_or(SimdLevel::Scalar)
    }

    pub fn available() -> Vec<SimdLevel> {
        SimdLevel::ALL.into_iter().filter(|l| l.is_available()).collect()
    }
}

impl fmt::Display for SimdLevel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SimdError {
    UnknownLevel(String),
    Unavailable(SimdLevel),
}

impl fmt::Display for SimdError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SimdError::UnknownLevel(s) => write!(f, "SIMDLZ_SIMD={s:?} is not a known level (scalar, neon, sse42, avx2, avx512)"),
            SimdError::Unavailable(l) => write!(f, "SIMD level {l} is not supported by this CPU"),
        }
    }
}

impl std::error::Error for SimdError {}

/// Whole-page entry points for one level.
///
/// Safety invariant (as `gluon_simd::Kernels`): a table whose level is not available on the
/// running CPU is never handed out; only [`Kernels::for_level`] returns tables and it checks
/// availability first. That makes the safe wrappers sound although the pointers name
/// `#[target_feature]` code.
pub struct Kernels {
    pub(crate) level: SimdLevel,
    pub(crate) encode: unsafe fn(&mut EncScratch, &[u8], &DictIndex, &mut Vec<u8>),
    /// The decoder (zport, pad variant): decode into the caller's buffer.
    pub(crate) decode_into: unsafe fn(&mut ZScratch, &[u8], &ZDict, &mut [u8], usize) -> Result<usize, E>,
    /// The decoder (zport, pad variant): decode into the scratch's `[dict | page]` buffer.
    pub(crate) decode_ref: unsafe fn(&mut ZScratch, &[u8], &ZDict, usize) -> Result<(), E>,
    /// The previous decoder (POC S3d `vdec::<PAD>`), kept as a test oracle only.
    pub(crate) oracle_decode: unsafe fn(&mut DecScratch, &[u8], &PadDict, &mut [u8], usize) -> Result<usize, E>,
    pub(crate) build_index: unsafe fn(&[u8], &[u8]) -> DictIndex,
    pub(crate) selftest: unsafe fn() -> Result<u64, String>,
    /// x86-tune POC: encoder / decoder variants (index 0 = the entries above).
    pub(crate) enc_v: &'static [EncFn; NEVAR],
    pub(crate) into_v: &'static [IntoFn; NVAR],
    pub(crate) ref_v: &'static [RefFn; NVAR],
}

/// x86-tune: the variants the default entries use (bytes identical to variant 0 everywhere).
/// Encoder: 14 = E8 tight search loop + shared page/index hash + E4 offsets copy; aarch64 adds E9
/// (one 4-probe streak unrolled) = 15. Decoder: aarch64 5 = D1 NEON copy-out + D4 plain cap;
/// x86 keeps 0 (libc `rep movsb` copy-out measured faster on Ivy Bridge).
#[cfg(target_arch = "aarch64")]
pub(crate) const EV_DEFAULT: u32 = 15;
#[cfg(not(target_arch = "aarch64"))]
pub(crate) const EV_DEFAULT: u32 = 14;
#[cfg(target_arch = "aarch64")]
pub(crate) const DV_DEFAULT: u32 = 5;
#[cfg(not(target_arch = "aarch64"))]
pub(crate) const DV_DEFAULT: u32 = 0;
/// Number of encoder / decoder variant slots (x86-tune POC switches).
pub const NVAR: usize = 16;
/// Number of encoder variant slots (x86-tune POC switches).
pub const NEVAR: usize = 32;
pub(crate) type EncFn = unsafe fn(&mut EncScratch, &[u8], &DictIndex, &mut Vec<u8>);
pub(crate) type IntoFn = unsafe fn(&mut ZScratch, &[u8], &ZDict, &mut [u8], usize) -> Result<usize, E>;
pub(crate) type RefFn = unsafe fn(&mut ZScratch, &[u8], &ZDict, usize) -> Result<(), E>;

impl fmt::Debug for Kernels {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Kernels").field("level", &self.level).finish()
    }
}

impl Kernels {
    pub fn for_level(level: SimdLevel) -> Result<&'static Kernels, SimdError> {
        if !level.is_available() {
            return Err(SimdError::Unavailable(level));
        }
        let table: Option<&'static Kernels> = match level {
            SimdLevel::Scalar => Some(&scalar::KERNELS),
            #[cfg(all(target_arch = "aarch64", target_endian = "little"))]
            SimdLevel::Neon => Some(&neon::KERNELS),
            #[cfg(target_arch = "x86_64")]
            SimdLevel::Sse42 => Some(&x86::SSE42),
            #[cfg(target_arch = "x86_64")]
            SimdLevel::Avx2 => Some(&x86::AVX2),
            #[cfg(target_arch = "x86_64")]
            SimdLevel::Avx512 => Some(&x86::AVX512),
            #[allow(unreachable_patterns)]
            _ => None,
        };
        table.ok_or(SimdError::Unavailable(level))
    }

    /// `SIMDLZ_SIMD` if set, otherwise the best level this CPU supports.
    pub fn from_env_or_detect() -> Result<&'static Kernels, SimdError> {
        match std::env::var("SIMDLZ_SIMD") {
            Ok(v) if !v.trim().is_empty() => {
                let level = SimdLevel::parse(&v).ok_or(SimdError::UnknownLevel(v))?;
                Kernels::for_level(level)
            }
            _ => Kernels::for_level(SimdLevel::detect()),
        }
    }

    pub fn level(&self) -> SimdLevel {
        self.level
    }

    /// Primitive differential self-test of this table's level against scalar; returns the
    /// number of cases checked.
    pub fn selftest(&self) -> Result<u64, String> {
        // SAFETY: tables are only handed out for available levels.
        unsafe { (self.selftest)() }
    }

    /// Test-only table: scalar primitives driven through the AVX2 level's control flow
    /// (32-byte compare width, 32-then-16 RLE prefilter chunks). Reports level `scalar`.
    #[doc(hidden)]
    pub fn scalar_w32_for_tests() -> &'static Kernels {
        &scalar::KERNELS_W32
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
    /// Index of the first `i < CMP_W` with `a[i] != b[i]`, or `CMP_W` if all equal.
    /// Reads `CMP_W` bytes from each.
    unsafe fn mismatch_w(a: *const u8, b: *const u8) -> usize;
    /// Loads 16 bytes from `s`, then stores them at `d` (ranges may overlap).
    unsafe fn copy16(d: *mut u8, s: *const u8);
    /// Loads 32 bytes from `s`, then stores them at `d` (all loads before any store).
    unsafe fn copy32(d: *mut u8, s: *const u8);
    /// Stores 16 copies of `v` at `d`.
    unsafe fn fill16(d: *mut u8, v: u8);
    /// `off` in 1..16: builds `p[i] = *(dst - off + i % off)` for i < 16 (reads dst - off ..
    /// dst - off + 16, uses only the first `off` bytes), then stores `p` at dst + k for
    /// k = 0, st, 2 st, ... while k < len, st = `STRIDE[off]`.
    unsafe fn rep_pattern(dst: *mut u8, off: usize, len: usize);
    /// `dst[i] = src[i] as u8` (truncation) for i < n.
    unsafe fn narrow_u16(dst: *mut u8, src: *const u16, n: usize);
    /// x86-tune D2: a cache hint for a line about to be written (no effect on any byte). The
    /// default (scalar) does nothing.
    #[inline(always)]
    unsafe fn prefetch_w(_p: *const u8) {}
    /// Counts positions `i` with `p[i] == p[i+1] == p[i+2] == p[i+3]` for i in 0..end, where
    /// `end` is any value the impl picks with `end + 3 <= n`; returns `(count, end)`.
    /// The caller counts the rest. (Scalar returns `(0, 0)`.)
    unsafe fn run4_count(p: *const u8, n: usize) -> (usize, usize);
    /// `off` in 2..=31, `ml` <= 32: builds `p[i] = *(dst - off + i % off)` for i < 32 (reads up to
    /// 32 bytes at dst - off; uses only the first `off`), then stores `p[..16]` at dst if
    /// `ml <= 16`, else `p[..32]` (zxc-C `zxc_decode_copy_overlap_short`).
    unsafe fn overlap_short(dst: *mut u8, off: usize, ml: usize);
    /// `off` in 2..=31: the same 32-byte `p`, stored at dst + k for k = 0, st, 2 st, ... while
    /// k < ml, st = `STRIDE32[off]` (zxc-C `zxc_decode_copy_overlap_run32`).
    unsafe fn overlap_run32(dst: *mut u8, off: usize, ml: usize);
    /// The decoder's SPL body (`zdec::spl_impl`, pad variant), not inlined, compiled with this
    /// level's features.
    unsafe fn zspl<const V: u32, const DICT: bool, const OFF8: bool>(s: &Spl, dst: *mut u8, cap: usize, dn: usize) -> Result<usize, E>;
    /// The decoder's cold general match copy, compiled with this level's features.
    unsafe fn special_copy(cx: &Cx, m: usize, off: usize, ml: usize);
    /// The decoder's cold escaped-sequence path, compiled with this level's features.
    unsafe fn esc_seq(cx: &Cx, s: &Spl, st: &mut St, t: u8, off: usize, rem: usize) -> Result<bool, E>;
}

/// Pattern masks for in-output offsets 1..15: `MASKS[off][i] = i % off`.
#[repr(align(16))]
pub(crate) struct Masks(pub [[u8; 16]; 16]);
pub(crate) static MASKS: Masks = {
    let mut m = [[0u8; 16]; 16];
    let mut off = 1;
    while off < 16 {
        let mut i = 0;
        while i < 16 {
            m[off][i] = (i % off) as u8;
            i += 1;
        }
        off += 1;
    }
    Masks(m)
};
/// zxc-C `zxc_overlap_masks32`: `MASKS32[off][i] = i % off` for offsets 1..31.
#[repr(align(32))]
pub(crate) struct Masks32(pub [[u8; 32]; 32]);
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
/// zxc-C `zxc_overlap_strides32`: the largest multiple of `off` <= 32.
pub(crate) static STRIDE32: [u8; 32] = {
    let mut s = [32u8; 32];
    let mut off = 2;
    while off < 32 {
        s[off] = ((32 / off) * off) as u8;
        off += 1;
    }
    s
};
/// Store stride for an offset-`off` pattern (largest multiple of `off` <= 16).
pub(crate) static STRIDE: [u8; 16] = [16, 16, 16, 15, 16, 15, 12, 14, 16, 9, 10, 11, 12, 13, 14, 15];

/// Generates a level's entry points and its cold decoder hooks. With a feature string every
/// function gets `#[target_feature(enable = ...)]`.
macro_rules! level_entries {
    ($S:ty $(, $feat:literal)?) => {
        $(#[target_feature(enable = $feat)])?
        pub(crate) unsafe fn encode(e: &mut $crate::orig::enc::EncScratch, src: &[u8], ix: &$crate::orig::enc::DictIndex, out: &mut Vec<u8>) {
            // SAFETY: forwarded caller contract (the table's level is available).
            unsafe { $crate::orig::enc::encode_impl::<$S, { $crate::orig::simd::EV_DEFAULT }>(e, src, ix, out) }
        }
        $(#[target_feature(enable = $feat)])?
        pub(crate) unsafe fn encode_v<const V: u32>(e: &mut $crate::orig::enc::EncScratch, src: &[u8], ix: &$crate::orig::enc::DictIndex, out: &mut Vec<u8>) {
            // SAFETY: forwarded caller contract (the table's level is available).
            unsafe { $crate::orig::enc::encode_impl::<$S, V>(e, src, ix, out) }
        }
        $(#[target_feature(enable = $feat)])?
        pub(crate) unsafe fn decode_into_v<const V: u32>(z: &mut $crate::orig::zdec::ZScratch, src: &[u8], dict: &$crate::orig::zdec::ZDict, out: &mut [u8], n: usize) -> Result<usize, $crate::orig::blk::E> {
            // SAFETY: forwarded caller contract.
            unsafe { $crate::orig::zdec::into_impl::<$S, V>(z, src, dict, out, n) }
        }
        $(#[target_feature(enable = $feat)])?
        pub(crate) unsafe fn decode_ref_v<const V: u32>(z: &mut $crate::orig::zdec::ZScratch, src: &[u8], dict: &$crate::orig::zdec::ZDict, n: usize) -> Result<(), $crate::orig::blk::E> {
            // SAFETY: forwarded caller contract.
            unsafe { $crate::orig::zdec::ref_impl::<$S, V>(z, src, dict, n) }
        }
        pub(crate) static ENC_V: [$crate::orig::simd::EncFn; $crate::orig::simd::NEVAR] = [encode_v::<0>, encode_v::<1>, encode_v::<2>, encode_v::<3>, encode_v::<4>, encode_v::<5>, encode_v::<6>, encode_v::<7>, encode_v::<8>, encode_v::<9>, encode_v::<10>, encode_v::<11>, encode_v::<12>, encode_v::<13>, encode_v::<14>, encode_v::<15>, encode_v::<16>, encode_v::<17>, encode_v::<18>, encode_v::<19>, encode_v::<20>, encode_v::<21>, encode_v::<22>, encode_v::<23>, encode_v::<24>, encode_v::<25>, encode_v::<26>, encode_v::<27>, encode_v::<28>, encode_v::<29>, encode_v::<30>, encode_v::<31>];
        pub(crate) static INTO_V: [$crate::orig::simd::IntoFn; $crate::orig::simd::NVAR] = [decode_into_v::<0>, decode_into_v::<1>, decode_into_v::<2>, decode_into_v::<3>, decode_into_v::<4>, decode_into_v::<5>, decode_into_v::<6>, decode_into_v::<7>, decode_into_v::<8>, decode_into_v::<9>, decode_into_v::<10>, decode_into_v::<11>, decode_into_v::<12>, decode_into_v::<13>, decode_into_v::<14>, decode_into_v::<15>];
        pub(crate) static REF_V: [$crate::orig::simd::RefFn; $crate::orig::simd::NVAR] = [decode_ref_v::<0>, decode_ref_v::<1>, decode_ref_v::<2>, decode_ref_v::<3>, decode_ref_v::<4>, decode_ref_v::<5>, decode_ref_v::<6>, decode_ref_v::<7>, decode_ref_v::<8>, decode_ref_v::<9>, decode_ref_v::<10>, decode_ref_v::<11>, decode_ref_v::<12>, decode_ref_v::<13>, decode_ref_v::<14>, decode_ref_v::<15>];
        $(#[target_feature(enable = $feat)])?
        pub(crate) unsafe fn oracle_decode(d: &mut $crate::orig::dec::DecScratch, src: &[u8], dict: &$crate::orig::dec::PadDict, out: &mut [u8], n: usize) -> Result<usize, $crate::orig::blk::E> {
            // SAFETY: forwarded caller contract.
            unsafe { $crate::orig::dec::decode_impl::<$S>(d, src, dict, out, n) }
        }
        $(#[target_feature(enable = $feat)])?
        pub(crate) unsafe fn decode_into(z: &mut $crate::orig::zdec::ZScratch, src: &[u8], dict: &$crate::orig::zdec::ZDict, out: &mut [u8], n: usize) -> Result<usize, $crate::orig::blk::E> {
            // SAFETY: forwarded caller contract.
            unsafe { $crate::orig::zdec::into_impl::<$S, { $crate::orig::simd::DV_DEFAULT }>(z, src, dict, out, n) }
        }
        $(#[target_feature(enable = $feat)])?
        pub(crate) unsafe fn decode_ref(z: &mut $crate::orig::zdec::ZScratch, src: &[u8], dict: &$crate::orig::zdec::ZDict, n: usize) -> Result<(), $crate::orig::blk::E> {
            // SAFETY: forwarded caller contract.
            unsafe { $crate::orig::zdec::ref_impl::<$S, { $crate::orig::simd::DV_DEFAULT }>(z, src, dict, n) }
        }
        #[inline(never)]
        $(#[target_feature(enable = $feat)])?
        pub(crate) unsafe fn zspl<const V: u32, const DICT: bool, const OFF8: bool>(s: &$crate::orig::dec::Spl, dst: *mut u8, cap: usize, dn: usize) -> Result<usize, $crate::orig::blk::E> {
            // SAFETY: forwarded caller contract (zdec.rs).
            unsafe { $crate::orig::zdec::spl_impl::<$S, V, true, DICT, OFF8>(s, dst, cap, dn) }
        }
        $(#[target_feature(enable = $feat)])?
        pub(crate) unsafe fn build_index(dict: &[u8], prefix: &[u8]) -> $crate::orig::enc::DictIndex {
            // SAFETY: forwarded caller contract.
            unsafe { $crate::orig::enc::DictIndex::build_impl::<$S>(dict, prefix) }
        }
        $(#[target_feature(enable = $feat)])?
        pub(crate) unsafe fn selftest() -> Result<u64, String> {
            // SAFETY: forwarded caller contract.
            unsafe { $crate::orig::simd::selftest::run::<$S>() }
        }
        #[cold]
        #[inline(never)]
        $(#[target_feature(enable = $feat)])?
        pub(crate) unsafe fn special_copy(cx: &$crate::orig::dec::Cx, m: usize, off: usize, ml: usize) {
            // SAFETY: forwarded caller contract (dec.rs).
            unsafe { $crate::orig::dec::copy_match::<$S>(cx, m, off, ml) }
        }
        #[cold]
        #[inline(never)]
        $(#[target_feature(enable = $feat)])?
        pub(crate) unsafe fn esc_seq(cx: &$crate::orig::dec::Cx, s: &$crate::orig::dec::Spl, st: &mut $crate::orig::dec::St, t: u8, off: usize, rem: usize) -> Result<bool, $crate::orig::blk::E> {
            // SAFETY: forwarded caller contract (dec.rs).
            unsafe { $crate::orig::dec::esc_seq_impl::<$S>(cx, s, st, t, off, rem) }
        }
    };
}
pub(crate) use level_entries;
