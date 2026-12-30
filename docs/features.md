# Build options

| Command | Output | Selection |
|---|---|---|
| `cargo build --release --locked` | `target/release/trout` | Cargo defaults |
| `make` | `target/release/trout` | Make defaults |
| `make product` | `target/product/trout` | Desktop preset with graphics |
| `make product-small` | `target/small/product/trout` | Product with address-only backtraces |

`product-small` needs nightly Rust with rust-src and a linker and loader supporting RELR. Pass `TROUT_RELR=no` to disable packed relocations. It does not apply profile-guided optimization.

## Custom builds

```sh
# Minimal PTY and shared-memory terminal with explicit font
make TROUT_FEATURES=
./target/release/trout --font /path/to/monospace.ttf

# Include only scrollback, font discovery and clipboard support
make TROUT_FEATURES="history fontconfig clipboard"

# Product without inline graphics or the blend cache
make product TROUT_PRODUCT_IMAGES= TROUT_PRODUCT_BLEND=

# Add text input, shaping, color emoji and OSC notifications
make product TROUT_EXTRA_FEATURES="ime shaping color-emoji notifications"
```

Use plain `make` with `TROUT_FEATURES` for exact control. The product targets always add desktop capabilities. Cargo enables dependencies transitively. For example, disabling inline images leaves wallpaper support in the product. To omit both, select a regular build without `images` or `wallpaper`.

PNG decoding uses libpng, compressed image transfers use zlib and notifications use GIO. Install HarfBuzz for shaping and HarfBuzz with Cairo for color emoji. IME requires compositor support for text-input-v3. Use `xdg-open` for links.

## Packaging and checks

- `make check` tests the current Make selection. `cargo test --locked --all-features` includes experimental paths.
- `make stage-product PREFIX=/usr DESTDIR="$PWD/target/stage"` stages the binary, manuals, desktop files, notices and terminfo. Install ncurses tools for `tic`.
- Run `cargo fetch --locked` before `make dist`, `make deb` or `make arch`. These create local packages under `target/packages`. The [Arch](../packaging/arch/PKGBUILD), [Gentoo](../packaging/gentoo/trout-2026.12.0_rc1.ebuild) and [Exherbo](../packaging/exherbo/trout-2026.12.0_rc1.exheres-0) recipes use the local source archive.

## AppImage

On Linux x86-64, run `bash tools/reproduce.sh` first. Install squashfs-tools with zstd support. Set `TROUT_APPIMAGE_RUNTIME` and `TROUT_APPIMAGE_LICENSE` to a verified [Type 2 runtime](https://github.com/AppImage/type2-runtime) file and its corresponding LICENSE. Run `make appimage` to wrap the checked package payload without downloading build inputs. Verify the printed digest before distribution.

The image includes Trout, desktop files, manuals and terminfo. It uses the host glibc, Wayland, keyboard, font and image libraries. Use `--appimage-extract-and-run` if FUSE is unavailable.

## Distribution versions

Cargo, source archives and the executable use `YEAR.MONTH.REVISION-rc.N` for candidates. Debian uses `~rcN`, Arch uses `rcN` and source recipe filenames use `_rcN` so a final release upgrades its candidates. Final versions omit the suffix.

For a local Arch build, put the vendored archive beside the PKGBUILD and set `TROUT_SOURCE_SHA256` to the archive digest from the verified release manifest before running `makepkg`. For a private source build, use the digest printed by your own `make dist`. Gentoo and Exherbo use the original archive filename in their distfiles directory.

## Keeping packages current

After changing the version in Cargo.toml, run `cargo check` to refresh Cargo.lock and `make sync-packaging` to update the Arch version, Gentoo and Exherbo filenames, recipe links and feature matrix. Review the changes before committing. Python 3.11 or later is required.

- `make check-packaging` checks those files, CLI options and documented configuration keys without building Trout.
- `make verify` tests the installed product and feature combinations after `cargo fetch --locked`. The source distro recipes inherit the product feature list and apply local overrides. Their package managers control optimization and stripping.
- `bash tools/reproduce.sh` compares two offline builds and checks the packaged executables. The bundle in `target/packages/` includes SHA256SUMS.

CI runs metadata checks for documentation changes and adds native, package and diagnostic tests for code changes. A manual run or a tag matching `v<version>` saves the x86-64 bundle as a workflow artifact. Verify the entire run passed before distributing it. No release is published automatically.

## Feature matrix

`make features` prints the effective selections, including overrides, with Python 3.11 or newer. A dash means disabled. The final column lists direct dependencies. Flags absent from every preset include experimental optimizations. Enabling all of them is intended for testing.

| Feature | Cargo | Make | Product | Also enables |
|---|:---:|:---:|:---:|---|
| `async-history` | – | – | – | `paged-history` |
| `blend-cache` | – | – | yes |  |
| `blink` | yes | yes | yes |  |
| `bold-font` | – | – | yes |  |
| `clip-rows` | – | – | – |  |
| `clipboard` | yes | yes | yes |  |
| `cold-history` | – | yes | yes | `history` |
| `cold-images` | – | – | – | `images`, `idle-buffers` |
| `color-emoji` | – | – | – | `fontconfig` |
| `command-notify` | – | – | yes | `desktop` |
| `compact-shm` | yes | yes | yes |  |
| `compose` | yes | yes | yes |  |
| `curve-bounds` | – | – | – |  |
| `damage-history` | – | – | – |  |
| `deferred-gaps` | – | – | – | `history` |
| `desktop` | yes | yes | yes | `history`, `clipboard`, `links` |
| `dmabuf` | – | – | – | `frame-channel` |
| `entropy-history` | – | – | – | `cold-history` |
| `fallback` | yes | yes | yes | `fontconfig` |
| `fast-spawn` | – | – | yes |  |
| `font-cache` | – | – | yes | `fontconfig` |
| `font-metadata` | – | – | – | `shared-glyphs` |
| `fontconfig` | yes | yes | yes |  |
| `fractional-scale` | yes | yes | yes |  |
| `frame-channel` | – | – | – | `compact-shm` |
| `frontier-reflow` | – | – | – | `cold-history` |
| `geometry-index` | – | – | – | `history` |
| `glyph-prefetch` | – | – | – |  |
| `gradient-cursor` | – | – | yes | `blink` |
| `graphemes` | yes | yes | yes | `dep:unicode-segmentation` |
| `history` | yes | yes | yes |  |
| `history-dictionary` | – | – | – | `cold-history` |
| `idle-buffers` | – | yes | yes |  |
| `image-runs` | – | – | yes | `images` |
| `image-tiles` | – | – | – | `images` |
| `images` | – | – | yes |  |
| `ime` | – | – | – |  |
| `indexed-history` | – | – | – | `cold-history`, `desktop` |
| `ink-bounds` | – | – | – |  |
| `kitty-keyboard` | yes | yes | yes |  |
| `late-font` | – | – | yes |  |
| `lazy-xkb` | – | – | yes |  |
| `links` | yes | yes | yes |  |
| `mask-runs` | – | – | – | `shared-glyphs` |
| `metrics` | – | – | – |  |
| `mono-advance` | – | – | yes |  |
| `notifications` | – | – | – |  |
| `page-transfer` | – | – | – | `history` |
| `paged-history` | – | – | – | `cold-history` |
| `palette-tracking` | – | – | – | `desktop` |
| `phase-clock` | – | – | – |  |
| `repeat-sync` | – | yes | yes |  |
| `row-arena` | – | – | – | `history` |
| `row-classes` | – | – | – | `history` |
| `row-replay` | – | – | – |  |
| `scrollbar-plane` | – | – | – | `compact-shm`, `history` |
| `segmented-cache` | – | – | – | `blend-cache` |
| `shaping` | – | – | – |  |
| `shared-glyphs` | – | – | yes |  |
| `stream-copy` | – | – | – | `damage-history` |
| `symbols` | yes | yes | yes |  |
| `tile-budget` | – | – | – | `image-tiles` |
| `vector-parser` | – | – | yes |  |
| `wallpaper` | – | – | yes | `desktop` |
| `width-pages` | – | – | – | `dep:unicode-width` |
