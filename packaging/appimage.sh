#!/usr/bin/env bash
# Build from the same staged files as the verified Debian package. No network.
set -euo pipefail
export LC_ALL=C
[[ $(uname -m) == x86_64 ]] || { echo 'AppImage requires x86_64' >&2; exit 1; }
out=$(realpath "${TROUT_PACKAGE_DIR:-target/packages}")
version=$(python3 tools/package_version.py source)
debver=$(python3 tools/package_version.py deb)
runtime=$(realpath "${TROUT_APPIMAGE_RUNTIME:?Set TROUT_APPIMAGE_RUNTIME to the verified Type 2 runtime}")
license=$(realpath "${TROUT_APPIMAGE_LICENSE:?Set TROUT_APPIMAGE_LICENSE to its license file}")
binary=trout-$version-x86_64
deb=trout_${debver}-1_amd64.deb
epoch=${SOURCE_DATE_EPOCH:-0}
unset SOURCE_DATE_EPOCH

tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
root=$tmp/AppDir
mkdir "$root"
cd "$out"
sha256sum -c --strict SHA256SUMS
for file in "$binary" "$deb"; do
    grep -Fx "$(sha256sum "$file")" SHA256SUMS >/dev/null
done
ar p "$deb" data.tar.xz | tar xJf - -C "$root"
cmp "$binary" "$root/usr/bin/trout"
install -m644 "$license" "$root/usr/share/doc/trout/AppImage-runtime.LICENSE"
install -m644 "$root/usr/share/icons/hicolor/128x128/apps/trout.png" "$root/trout.png"
ln -s trout.png "$root/.DirIcon"
sed 's|^Exec=.*|Exec=trout|' "$root/usr/share/applications/trout.desktop" >"$root/trout.desktop"
cat > "$root/AppRun" <<'EOF'
#!/bin/sh
set -eu
base=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
export TERMINFO_DIRS="$base/usr/share/terminfo:${TERMINFO_DIRS:-}"
exec "$base/usr/bin/trout" "$@"
EOF
chmod 755 "$root/AppRun" "$root"
image=$binary.AppImage
mksquashfs "$root" "$tmp/fs" -noappend -no-progress -all-root -no-xattrs \
    -all-time "$epoch" -mkfs-time "$epoch" -comp zstd -processors 1
cat "$runtime" "$tmp/fs" >"$tmp/$image"
chmod 755 "$tmp/$image"
test "$("$tmp/$image" --appimage-extract-and-run --version)" = "trout $version"
mv "$tmp/$image" .
sha256sum "$image"
