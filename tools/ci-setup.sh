#!/usr/bin/env bash
# Used in the Debian-based Rust CI container.
set -euo pipefail
deps=(python3 pkg-config libwayland-dev wayland-protocols libxkbcommon-dev)
fonts=(xkb-data libfontconfig-dev libpng-dev fonts-dejavu-core)
case "$1" in
    packages) deps+=(ncurses-bin zstd) ;;
    native) deps+=("${fonts[@]}" weston) ;;
    verify|asan|coverage) deps+=("${fonts[@]}" libharfbuzz-dev libcairo2-dev ncurses-bin groff-base) ;;
    miri) deps+=("${fonts[@]}") ;;
    *) exit 2 ;;
esac
if [[ $1 == coverage ]]; then deps+=(weston); fi
apt-get update -qq
apt-get install -y --no-install-recommends "${deps[@]}"
tc=$RUST_VERSION
components=()
case "$1" in
    coverage) tc=$TROUT_NIGHTLY; components=(--component llvm-tools-preview) ;;
    asan) tc=$TROUT_NIGHTLY ;;
    miri) tc=$TROUT_NIGHTLY; components=(--component miri,rust-src) ;;
esac
rustup toolchain install "$tc" --profile minimal "${components[@]}"
export RUSTUP_TOOLCHAIN=$tc
echo "RUSTUP_TOOLCHAIN=$tc" >> "$GITHUB_ENV"
cargo fetch --locked
echo "Test seed: $TROUT_TEST_SEED"
