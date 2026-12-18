#!/usr/bin/env bash
# Regenerates simdlz/tests/golden/ from the frozen POC crate (the oracle). See simdlz/tests/golden/README.md.
#
#   CARGO_TARGET_DIR=<ram disk>/target tools/golden-gen/run.sh [POC_SRC_DIR]
#
# POC_SRC_DIR defaults to the archived pocx86tune crate. Set HEAVY to a command prefix (for
# example the host's CPU-cap wrapper) to run cargo through it.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
repo=$(cd "$here/../.." && pwd)
poc=${1:-/path/to/source}
[ -f "$poc/src/enc.rs" ] || { echo "run.sh: no POC sources at $poc" >&2; exit 1; }
trap 'rm -rf "$here/poc"' EXIT
rm -rf "$here/poc"
mkdir -p "$here/poc/src/simd"
# The library modules only (the POC's bin, harness and orig/ need C libraries and corpora).
for f in lib.rs blk.rs dec.rs dict.rs enc.rs zdec.rs; do cp "$poc/src/$f" "$here/poc/src/"; done
cp "$poc/src/simd/"*.rs "$here/poc/src/simd/"
(cd "$poc/src" && shasum -a 256 lib.rs blk.rs dec.rs dict.rs enc.rs zdec.rs simd/*.rs) > "$here/poc/SOURCES.sha256"
# The two POC dictidx additions: DictIndex::from_table and the freq3 rule.
cat "$here/poc-ext/from_table.rs" >> "$here/poc/src/enc.rs"
cp "$here/poc-ext/freq3.rs" "$here/poc/src/freq3.rs"
printf '\npub mod freq3;\n' >> "$here/poc/src/lib.rs"
cat > "$here/poc/Cargo.toml" <<'TOML'
[package]
name = "simdlz_poc"
version = "0.0.0"
edition = "2021"
publish = false
TOML
out="$repo/simdlz/tests/golden"
mkdir -p "$out"
cp "$here/poc/SOURCES.sha256" "$out/POC-SOURCES.sha256"
cd "$here"
${HEAVY:-} cargo run --release --offline -- "$out"
