#!/usr/bin/env bash
# Regenerates simdlz/tests/golden/ from the frozen reference crate (the oracle). See simdlz/tests/golden/README.md.
#
#   SIMDLZ_REFERENCE_SRC=<path to the reference crate's directory> tools/golden-gen/run.sh
#   tools/golden-gen/run.sh <path to the reference crate's directory>
#
# The reference crate is the frozen earlier implementation the golden vectors were first produced
# with (it has src/enc.rs, src/dec.rs, ...). The path is required: the argument wins over the
# environment variable. Set CARGO_TARGET_DIR to put build output somewhere other than the default
# (for example a RAM disk), and HEAVY to a command prefix to run cargo through it.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
repo=$(cd "$here/../.." && pwd)
src=${1:-${SIMDLZ_REFERENCE_SRC:-}}
[ -n "$src" ] || { echo "run.sh: pass the reference crate directory as \$1 or set SIMDLZ_REFERENCE_SRC" >&2; exit 2; }
[ -f "$src/src/enc.rs" ] || { echo "run.sh: no reference sources at $src" >&2; exit 1; }
trap 'rm -rf "$here/reference"' EXIT
rm -rf "$here/reference"
mkdir -p "$here/reference/src/simd"
# The library modules only (the reference's bin, harness and orig/ need C libraries and corpora).
for f in lib.rs blk.rs dec.rs dict.rs enc.rs zdec.rs; do cp "$src/src/$f" "$here/reference/src/"; done
cp "$src/src/simd/"*.rs "$here/reference/src/simd/"
(cd "$src/src" && shasum -a 256 lib.rs blk.rs dec.rs dict.rs enc.rs zdec.rs simd/*.rs) > "$here/reference/SOURCES.sha256"
# The two index additions: DictIndex::from_table and the freq3 rule.
cat "$here/reference-ext/from_table.rs" >> "$here/reference/src/enc.rs"
cp "$here/reference-ext/freq3.rs" "$here/reference/src/freq3.rs"
printf '\npub mod freq3;\n' >> "$here/reference/src/lib.rs"
cat > "$here/reference/Cargo.toml" <<'TOML'
[package]
name = "simdlz_reference"
version = "0.0.0"
edition = "2021"
publish = false
TOML
out="$repo/simdlz/tests/golden"
mkdir -p "$out"
cp "$here/reference/SOURCES.sha256" "$out/REFERENCE-SOURCES.sha256"
cd "$here"
${HEAVY:-} cargo run --release --offline -- "$out"
