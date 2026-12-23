# Contributing to simdlz

Bug reports, fixes and improvements are welcome. For a new feature, or a change to the API or the format, please open an
issue before you write the code.

## Reporting bugs

Open an [issue](https://github.com/maxpert/simdlz/issues) with:

- the commit, the output of `rustc --version`, the operating system and the CPU;
- the instruction set in use (`simdlz::Isa::detect()`);
- a small program or input that shows the problem. If the input is private, try to reproduce it with generated data.

For a speed problem, add the block size, the dictionary size and how you measured.

Report security problems privately: see [SECURITY.md](SECURITY.md).

## Building and testing

You need Rust 1.95 or later. The crate itself needs no C compiler; the benchmarks in `simdlz-bench` do.

```sh
cargo test -p simdlz --release --features frame
```

Some tests compare the instruction sets with each other through internal functions, which a compiler flag makes
visible. Run these too if you change the compressor, the decompressor or SIMD code:

```sh
RUSTFLAGS="--cfg simdlz_internal" cargo test -p simdlz --release --features frame
```

A randomised test that fails prints its seed. Set `SIMDLZ_SEED` to that number to run that seed alone.

Check the formatting, the lints and the documentation before you send a change:

```sh
cargo fmt --all --check
cargo clippy -p simdlz --all-targets --all-features -- -D warnings
RUSTDOCFLAGS="-D warnings" cargo doc -p simdlz --no-deps --all-features
```

Two more checks need a nightly toolchain, and CI has them as well: AddressSanitizer and Miri. The commands are in
`.github/workflows/ci.yml`. A test in `simdlz/tests/bounds.rs` that ends with a signal means an access outside a buffer.

CI runs the tests on Linux (x86-64, 32-bit x86 and 64-bit ARM) and macOS (ARM), and checks that the crate builds with
Rust 1.95.

## Changing the format or the compressed output

[FORMAT.md](FORMAT.md) specifies the formats. A change to them needs, in the same pull request:

- the new rules in FORMAT.md;
- the same change in the models, `format.rs` (blocks) and `frame.rs` (frames) in `simdlz/tests/common/`. They are written
  from FORMAT.md and must not share code with the crate;
- valid and invalid examples in `simdlz/tests/common/vectors.rs`;
- regenerated golden files;
- an entry in [CHANGELOG.md](CHANGELOG.md).

A change to the compressor that only makes it write different bytes needs the last two. The
[golden file README](simdlz/tests/golden/README.md) explains how to regenerate the files. If you did not mean to change
the output and a golden test fails, fix the code and leave the files as they are.

## Changing SIMD code

- Every instruction set must give the same compressed bytes, and the same result or error when decompressing, as the
  portable code in `simdlz/src/simd/scalar.rs`.
- Run the tests with `--cfg simdlz_internal`, on a CPU that has the instruction set you changed.
- Every `unsafe` block needs a `// SAFETY:` comment that says why it is sound.
- For a change that is meant to be faster, give the numbers before and after, and the CPU. `simdlz-bench` measures whole
  blocks; [BENCHMARKS.md](BENCHMARKS.md#running-the-benchmark) describes the method.

## Pull requests

- Keep each pull request to one topic, and say what it changes and why.
- Add a test. For a bug fix, it should fail without the fix.
- Update the documentation and [CHANGELOG.md](CHANGELOG.md) if users will notice the change.
- `README.md` and `simdlz/README.md` are copies: change both.
- A new public item also goes in the list in `simdlz/tests/public_api.rs`.

Contributions are accepted under the [MIT license](LICENSE) of the project.
