#!/usr/bin/env bash
# Local and CI checks, no compositor needed.
set -euo pipefail
cargo test --frozen --no-default-features
cargo test --frozen --features compact-shm,blend-cache,cold-history,idle-buffers,repeat-sync,images,shared-glyphs,font-cache,mono-advance,fast-spawn,lazy-xkb,late-font,gradient-cursor,bold-font,wallpaper,command-notify
cargo test --frozen --no-default-features --features compact-shm
cargo test --frozen --all-features
cargo test --frozen --no-default-features --features images,ime,shaping
root=$(mktemp -d)
trap 'rm -rf "$root"' EXIT
make stage-product PREFIX=/usr DESTDIR="$root" CARGO_FLAGS=--frozen
test "$(wc -c <"$root/usr/bin/trout")" -le "${TROUT_SIZE_LIMIT:-1310720}"
"$root/usr/bin/trout" --features | grep -qx images=true
TERMINFO="$root/usr/share/terminfo" infocmp -x trout >/dev/null
python3 tools/terminfo.py "$root/usr/share/terminfo"
for page in packaging/trout.1 packaging/trout.conf.5; do groff -man -Tascii "$page" >/dev/null; done
python3 -m py_compile tools/*.py
if [[ -z ${TROUT_FEATURES+x}${TROUT_EXTRA_FEATURES+x}${TROUT_PRODUCT_IMAGES+x}${TROUT_PRODUCT_BLEND+x} ]]; then
    make --no-print-directory features | diff -u <(sed -n '/^| Feature |/,$p' docs/features.md) -
fi
for script in packaging/*.sh packaging/arch/PKGBUILD packaging/gentoo/*.ebuild packaging/exherbo/*.exheres-0; do
    if test -f "$script"; then bash -n "$script"; fi
done
# The all-features build selects segmented LRU. Exercise CLOCK independently.
cargo test --frozen --features blend-cache --bin trout tables::churn
for script in tools/*.sh; do bash -n "$script"; done
