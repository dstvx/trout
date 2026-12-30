#!/usr/bin/env bash
# Local binary packages for apt and pacman. Never writes into the host prefix.
set -euo pipefail
export LC_ALL=C SOURCE_DATE_EPOCH=${SOURCE_DATE_EPOCH:-0}
version=$(python3 tools/package_version.py "$1")
case $(uname -m) in
    x86_64) debarch=amd64 ;;
    aarch64) debarch=arm64 ;;
    *) echo 'No native package mapping for this architecture' >&2; exit 1 ;;
esac
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
out=$(realpath -m "${TROUT_PACKAGE_DIR:-$PWD/target/packages}")
mkdir -p "$out"
root=$tmp/root
make stage-product PREFIX=/usr DESTDIR="$root" CARGO_FLAGS=--frozen
size=$(du -sb "$root" | cut -f1)
case $1 in
deb)
    mkdir -p "$root/DEBIAN"
    glibc=$(readelf -V "$root/usr/bin/trout" | grep -oE 'GLIBC_[0-9.]+' | sort -Vu | tail -1)
    cat >"$root/DEBIAN/control" <<END
Package: trout
Version: $version-1
Architecture: $debarch
Section: x11
Priority: optional
Maintainer: dstvx <dstvx@users.noreply.github.com>
Installed-Size: $(( (size+1023)/1024 ))
Depends: libc6 (>= ${glibc#GLIBC_}), libgcc-s1, libwayland-client0, libxkbcommon0, libfontconfig1, libpng16-16t64 | libpng16-16, zlib1g
Recommends: fonts-dejavu-core, xdg-utils, libglib2.0-0t64 | libglib2.0-0, libharfbuzz0b
Description: Native Wayland terminal with compositor-assisted rendering
 Includes Trout terminfo and a sample configuration.
END
    find "$root" -exec touch -h -d "@$SOURCE_DATE_EPOCH" {} +
    deb="$out/trout_${version}-1_$debarch.deb"
    if command -v dpkg-deb >/dev/null; then
        dpkg-deb --root-owner-group -Zxz --build "$root" "$deb"
    else
        # Gentoo builders may have binutils and GNU tar without dpkg.
        cd "$tmp"
        printf '2.0\n' >debian-binary
        tar --sort=name --owner=0 --group=0 --numeric-owner -cJf control.tar.xz -C "$root/DEBIAN" .
        tar --sort=name --owner=0 --group=0 --numeric-owner -cJf data.tar.xz --exclude=./DEBIAN -C "$root" .
        ar rcD package.deb debian-binary control.tar.xz data.tar.xz
        mv package.deb "$deb"
    fi
    ;;
arch)
    # Share the local Arch recipe's dependency and license declarations.
    source packaging/arch/PKGBUILD
    test "$pkgver" = "$version"
    cd "$root"
    cat >.PKGINFO <<END
pkgname = $pkgname
pkgbase = $pkgname
pkgver = $version-$pkgrel
pkgdesc = $pkgdesc
builddate = $SOURCE_DATE_EPOCH
packager = dstvx <dstvx@users.noreply.github.com>
size = $size
arch = $(uname -m)
END
    printf 'license = %s\n' "${license[@]}" >>.PKGINFO
    printf 'depend = %s\n' "${depends[@]}" >>.PKGINFO
    printf 'optdepend = %s\n' "${optdepends[@]}" >>.PKGINFO
    tar --owner=0 --group=0 --numeric-owner --mtime="@$SOURCE_DATE_EPOCH" --sort=name -cf - .PKGINFO usr |
        zstd -q -T1 -o "$out/trout-$version-$pkgrel-$(uname -m).pkg.tar.zst" -f
    ;;
*) exit 2 ;;
esac
