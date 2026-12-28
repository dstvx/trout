# Trout

A lightweight Wayland terminal for Linux, written in Rust. Trout rasterizes text on the CPU and lets the compositor assemble the window. It needs no application-side GPU driver or rendering daemon.

## Build and run

Use a recent stable Rust toolchain, GNU Make, a C compiler, pkg-config, Wayland development files including wayland-scanner, wayland-protocols and xkbcommon. Install Fontconfig and a monospace font for automatic font selection.

```sh
make product
./target/product/trout
```

Run `make install-product PREFIX="$HOME/.local"` for a user install. Use the same feature settings for build and install. Inspect the result with `trout --features`.

| Capability | Product build |
|---|---|
| Rendering | Composite and plain shared memory, fractional scaling |
| Text | Truecolor, grapheme clusters, fallback fonts, bold face |
| Input | Kitty keyboard protocol, Compose, clipboard and primary selection |
| Navigation | Scrollback search, shell prompt jumps, URL and file hints |
| Graphics | Kitty graphics protocol, PNG previews and backgrounds |
| Optional | IME, HarfBuzz shaping, color emoji and OSC notifications |

## Choose what to compile

```sh
make product TROUT_PRODUCT_IMAGES=
make product TROUT_EXTRA_FEATURES="ime shaping color-emoji"
make TROUT_FEATURES="history fontconfig"
```

Each line is a separate build. See the [build options](docs/features.md) for minimal builds, dependencies, package formats and the full feature matrix.

## Use

**Ctrl+Shift+P** opens the command palette. **Ctrl+Shift+F** searches scrollback. Use **Ctrl+wheel** to zoom and **Ctrl+0** to reset.

Copy the [example](packaging/trout.conf) to `~/.config/trout/trout.conf` or use `$XDG_CONFIG_HOME/trout/trout.conf`. See the [configuration reference](docs/config-v1.md) for key bindings and appearance.

## Footprint

| Local measurement | Product reference | Profile-guided build |
|---|---:|---:|
| Stripped executable | 1,178,648 bytes | 857,176 bytes |
| Median idle PSS | 2,258 KiB | 1,819 KiB |
| Numbered ASCII | 264.8 MiB/s | 307.1 MiB/s |
| Mixed Unicode | 240.3 MiB/s | 334.3 MiB/s |

Measured on a Ryzen 5 5600X running Linux with headless dstwm. Idle proportional memory uses three runs with a test child. Throughput uses twelve runs at 102 × 50 cells, timed through a PTY reply. It excludes display latency. The experimental nightly build used raw backtraces and trained on these workloads. Results vary by toolchain, fonts and workload.

## License

[Apache-2.0](LICENSE) · [Attribution and third-party notices](NOTICE)

When mentioning or building on Trout, please credit [Trout by dstvx](https://github.com/dstvx/trout). The license governs redistribution.
