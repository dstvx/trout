#!/usr/bin/env bash
# Local and CI checks, no compositor needed.
set -euo pipefail
cargo test --frozen --no-default-features
make check-product CARGO_FLAGS=--frozen
cargo test --frozen --no-default-features --features compact-shm
cargo test --frozen --all-features
cargo test --frozen --no-default-features --features images,ime,shaping
root=$(mktemp -d)
trap 'rm -rf "$root"' EXIT
make stage-product PREFIX=/usr DESTDIR="$root" CARGO_FLAGS=--frozen
test "$(wc -c <"$root/usr/bin/trout")" -le "${TROUT_SIZE_LIMIT:-1310720}"
python3 tools/check_package.py --binary "$root/usr/bin/trout"
TERMINFO="$root/usr/share/terminfo" infocmp -x trout >/dev/null
python3 tools/terminfo.py "$root/usr/share/terminfo"
for page in packaging/trout.1 packaging/trout.conf.5; do groff -man -Tascii "$page" >/dev/null; done
python3 -m py_compile tools/*.py
for script in packaging/*.sh packaging/arch/PKGBUILD packaging/gentoo/*.ebuild packaging/exherbo/*.exheres-0; do
    if test -f "$script"; then bash -n "$script"; fi
done
# The all-features build selects segmented LRU. Exercise CLOCK independently.
cargo test --frozen --features blend-cache --bin trout tables::churn
for script in tools/*.sh; do bash -n "$script"; done

# Exercise the real recipe functions without requiring a package manager.
for recipe in packaging/gentoo/*.ebuild packaging/exherbo/*.exheres-0; do
    for selection in full lean; do
        (
            P=trout PNV=trout WORKDIR="$root" WORKBASE="$root" DEPEND= TEMP="$root" T="$root"
            use() { [[ $selection == full ]]; }
            option() { use "$1"; }
            source "$recipe"
            src_configure
            flags=$(make -s --no-print-directory features)
            for flag in fast-spawn lazy-xkb font-cache late-font blend-cache images cold-history idle-buffers repeat-sync ime shaping color-emoji notifications frame-channel dmabuf; do
                expected=yes
                case "$flag" in
                    fast-spawn|lazy-xkb|font-cache|late-font|blend-cache) ;;
                    *) if [[ $selection == lean ]]; then expected=–; fi ;;
                esac
                awk -F'|' -v key="$flag" -v want="$expected" '
                    $2 == " `" key "` " { found = ($5 == " " want " ") }
                    END { if (!found) { print key, "expected", want; exit 1 } }
                ' <<<"$flags"
            done
        )
    done
done
