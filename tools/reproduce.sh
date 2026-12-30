#!/usr/bin/env bash
# Compare two independent, offline builds of a single source distribution.
set -euo pipefail
export SOURCE_DATE_EPOCH=${SOURCE_DATE_EPOCH:-0}
if [[ ${TROUT_RELR:-no} == lld ]]; then export RUSTFLAGS="${RUSTFLAGS:-} -C linker=clang"; fi
# With no archive, also produce and inspect the release bundle.
if (( $# == 0 )); then
    out=$(realpath -m "${TROUT_PACKAGE_DIR:-target/packages}")
    make check-packaging
    export TROUT_PACKAGE_DIR=$out
    make dist
    archive=$out/trout-$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml).tar.gz
    export TROUT_REPRO_PACKAGES=$out
    tar tzf "$archive" >"$out/archive.list"
    if grep -E '/(target|\.local|proofs|__pycache__)/|\.lean$' "$out/archive.list"; then exit 1; fi
    rm "$out/archive.list"
else
    archive=$(realpath "$1")
fi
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

if (( $# == 0 )); then
    debver=$(python3 tools/package_version.py deb)
    archver=$(python3 tools/package_version.py arch)
    cd "$out"
    name=$(basename "$archive" .tar.gz)
    binary=$name-$(uname -m)
    # Inspect both package formats, including the fallback ar-based deb.
    deb=("trout_$debver"-*_*.deb)
    arch=("trout-$archver"-*.pkg.tar.zst)
    test "${#deb[@]}" = 1 && test "${#arch[@]}" = 1 || exit 1
    ar p "${deb[0]}" control.tar.xz | tar xJOf - ./control | grep -Fx "Version: $debver-1"
    tar --zstd -xOf "${arch[0]}" .PKGINFO | grep -Fx "pkgver = $archver-1"
    ar p "${deb[0]}" data.tar.xz | tar xJf - -C "$tmp/first"
    tar --zstd -xf "${arch[0]}" -C "$tmp/second"
    for root in "$tmp/first/usr" "$tmp/second/usr"; do
        cmp "$binary" "$root/bin/trout"
        for file in doc/trout/{LICENSE,NOTICE} applications/trout.desktop man/man{1/trout.1,5/trout.conf.5}; do
            test -s "$root/share/$file"
        done
    done
    sha256sum "$name.tar.gz" "$binary" "${deb[0]}" "${arch[0]}" >SHA256SUMS
    sha256sum -c SHA256SUMS
fi
