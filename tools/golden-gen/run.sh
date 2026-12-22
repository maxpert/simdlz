#!/usr/bin/env bash
# Regenerates simdlz/tests/golden/ from the crate. See simdlz/tests/golden/README.md.
#
#   tools/golden-gen/run.sh
#
# Set CARGO_TARGET_DIR to put build output somewhere other than the default (for example a RAM
# disk), and HEAVY to a command prefix to run cargo through it.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
repo=$(cd "$here/../.." && pwd)
cd "$here"
${HEAVY:-} cargo run --release --offline -- "$repo/simdlz/tests/golden"
