//! Shared test helpers. `format`, `inputs` and `vectors` are plain Rust shared with the golden
//! generator (`tools/golden-gen`); `api` and `golden` use the public simdlz API only.
#![allow(dead_code)]

pub mod api;
pub mod format;
pub mod golden;
pub mod hostile;
pub mod inputs;
pub mod vectors;
