//! `simdlz-gate`: the speed gates (see `gate.rs`). It drives the crate's hidden per-ISA entry
//! points, which exist only with `--cfg simdlz_internal`:
//!
//! ```sh
//! RUSTFLAGS="--cfg simdlz_internal" cargo build -p simdlz-bench --profile gate
//! ```
//!
//! Without the flag the binary only says how to build it (so `cargo build --workspace` and
//! clippy work without it).

#![allow(clippy::too_many_arguments)]

#[cfg(simdlz_internal)]
extern crate lzzzz; // links liblz4

// Without the cfg the dependencies are linked but unused.
#[cfg(not(simdlz_internal))]
use {lzzzz as _, simdlz as _, zstd as _, zxc_sys as _};

#[cfg(simdlz_internal)]
mod gate;
#[cfg(simdlz_internal)]
#[rustfmt::skip]
mod orig;

fn main() {
    #[cfg(simdlz_internal)]
    gate::main();
    #[cfg(not(simdlz_internal))]
    {
        eprintln!(
            "simdlz-gate: built without --cfg simdlz_internal; rebuild with \
             RUSTFLAGS=\"--cfg simdlz_internal\" cargo build -p simdlz-bench --profile gate"
        );
        std::process::exit(2);
    }
}
