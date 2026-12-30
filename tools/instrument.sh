#!/usr/bin/env bash
# Requires nightly with llvm-tools, miri and rust-src.
set -euo pipefail
tc=${TROUT_NIGHTLY:-nightly-2026-08-15}
unset RUSTC RUSTDOC
triple=$(rustc +"$tc" -vV | sed -n 's/^host: //p')
export CARGO_TARGET_DIR="$PWD/target/instrument/${1:?coverage, asan or miri}"
mkdir -p "$CARGO_TARGET_DIR"
case "$1" in
miri)
    cargo +"$tc" miri test --frozen --no-default-features --test reliability vt_query_vectors_across_every_boundary
    ;;
asan)
    export RUSTFLAGS="-Zsanitizer=address" ASAN_OPTIONS=detect_leaks=1
    cargo +"$tc" test --frozen --target "$triple" --lib --tests --features images,compact-shm,cold-history,blend-cache
    ;;
coverage)
    dir=$(mktemp -d "$CARGO_TARGET_DIR/profiles.XXXXXXXX")
    tools=$(rustc +"$tc" --print sysroot)/lib/rustlib/$triple/bin
    export RUSTFLAGS="-Cinstrument-coverage -Zcoverage-options=branch" LLVM_PROFILE_FILE="$dir/%p-%m.profraw"
    cargo +"$tc" test --frozen --target "$triple" --all-features --lib --tests --message-format=json >"$dir/build.jsonl"
    binary="$CARGO_TARGET_DIR/$triple/debug/trout"
    bash tools/headless.sh --coverage "$binary" "$tc" "$triple"
    mapfile -t bins < <(python3 - "$dir/build.jsonl" <<'PY'
import sys,json
for m in map(json.loads,open(sys.argv[1])):
    if m.get('executable') and m.get('profile',{}).get('test'): print(m['executable'])
PY
)
    "$tools/llvm-profdata" merge -sparse "$dir"/*.profraw -o "$dir/trout.profdata"
    args=("${bins[0]}" -instr-profile="$dir/trout.profdata" -ignore-filename-regex='(/.cargo/|/.rustup/|/rustc/|/tests/|/target/)')
    args+=(-object "$binary")
    for bin in "${bins[@]:1}"; do args+=(-object "$bin"); done
    "$tools/llvm-cov" report "${args[@]}" -show-branch-summary | tee "$CARGO_TARGET_DIR/report.txt"
    "$tools/llvm-cov" export "${args[@]}" -summary-only >"$CARGO_TARGET_DIR/coverage.json"
    python3 tools/coverage.py
    ;;
*) exit 2 ;;
esac
