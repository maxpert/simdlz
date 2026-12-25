//! Shared test helpers. `format`, `frame`, `inputs` and `vectors` are plain Rust shared with the
//! golden generator (`tools/golden-gen`); `api`, `golden` and `stream` use the public simdlz API only;
//! `guarded` is for tests of memory bounds.
#![allow(dead_code)]

pub mod api;
pub mod format;
pub mod frame;
pub mod golden;
pub mod guarded;
pub mod hostile;
pub mod inputs;
#[cfg(feature = "frame")]
pub mod stream;
pub mod vectors;
