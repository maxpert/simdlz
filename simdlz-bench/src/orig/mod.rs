//! The frozen POC crate (`pocx86tune/simdlz`, the baseline of every gate, DESIGN.md §4), copied
//! verbatim except for module paths (`crate::x` -> `crate::orig::x`). Do not edit.
#![allow(clippy::all, dead_code, unused_imports, unreachable_pub)]

pub mod blk;
pub mod dec;
pub mod dict;
pub mod enc;
pub mod simd;
pub mod zdec;

pub use blk::E;
pub use dec::{OracleDecoder, PadDict, OPAD};
pub use enc::{DictIndex, Encoder};
pub use simd::{Kernels, SimdError, SimdLevel};
pub use zdec::{Decoder, ZDict, ZPAD};
