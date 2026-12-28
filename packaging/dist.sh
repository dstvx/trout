#!/usr/bin/env bash
# Produce a local source bundle for offline distro builds.
set -euo pipefail
export LC_ALL=C
name=trout-$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml)
out=${TROUT_PACKAGE_DIR:-target/packages}
mkdir -p "$out"
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
root=$tmp/$name
mkdir -p "$root/.cargo"
cp -r .github Cargo.{toml,lock} Makefile build.rs src tests tools protocols packaging LICENSE NOTICE README.md benches docs "$root/"
find "$root" -type d -name __pycache__ -prune -exec rm -r {} +
(cd "$root"; cargo vendor --locked --offline vendor >.cargo/config.toml)
tar --sort=name --owner=0 --group=0 --numeric-owner --mtime="@${SOURCE_DATE_EPOCH:-0}" \
    --mode='u+rw,go+rX,go-w' -C "$tmp" -cf - "$name" | gzip -n >"$out/$name.tar.gz"
sha256sum "$out/$name.tar.gz"
