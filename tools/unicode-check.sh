#!/usr/bin/env bash
set -euo pipefail
export TROUT_GRAPHEME_TEST=${TROUT_GRAPHEME_TEST:-"$PWD/target/GraphemeBreakTest-17.txt"}
mkdir -p target
if [[ ! -f $TROUT_GRAPHEME_TEST ]]; then
    curl --retry 2 -fsSL https://www.unicode.org/Public/17.0.0/ucd/auxiliary/GraphemeBreakTest.txt -o "$TROUT_GRAPHEME_TEST"
fi
echo "e2d134d2c52919bace503ebb6a551c1855fe1a1faec18478c78fff254a1793ec  $TROUT_GRAPHEME_TEST" | sha256sum -c -
cargo test --frozen --test reliability unicode_break_vectors_and_streaming -- --nocapture
