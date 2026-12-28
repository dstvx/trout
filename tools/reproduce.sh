#!/usr/bin/env bash
# Compare two independent, offline builds of a single source distribution.
set -euo pipefail
export SOURCE_DATE_EPOCH=${SOURCE_DATE_EPOCH:-0}
if [[ ${TROUT_RELR:-no} == lld ]]; then export RUSTFLAGS="${RUSTFLAGS:-} -C linker=clang"; fi
archive=$(realpath "$1")
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
for build in first second; do
    mkdir -p "$tmp/$build"
    tar xzf "$archive" --strip-components=1 -C "$tmp/$build"
    (
        cd "$tmp/$build"
        export CARGO_HOME="$PWD/.build-home"
        export RUSTFLAGS="${RUSTFLAGS:-} --remap-path-prefix=$PWD=/usr/src/trout"
        make product CARGO_FLAGS=--frozen
        sha256sum target/product/trout
        if [[ -n ${TROUT_REPRO_PACKAGES:-} ]]; then
            export TROUT_PACKAGE_DIR=$tmp/$build/packages
            make deb arch CARGO_FLAGS=--frozen
            cp target/product/trout "$TROUT_PACKAGE_DIR/$(basename "$archive" .tar.gz)-$(uname -m)"
        fi
    )
done
cmp "$tmp/first/target/product/trout" "$tmp/second/target/product/trout"
if [[ -n ${TROUT_REPRO_PACKAGES:-} ]]; then
    diff -qr "$tmp/first/packages" "$tmp/second/packages"
    mkdir -p "$TROUT_REPRO_PACKAGES"
    cp "$tmp/first/packages/"* "$TROUT_REPRO_PACKAGES/"
fi
