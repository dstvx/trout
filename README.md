<p align="center">
  <img src="packaging/trout.png" width="128" height="128" alt="A pixel-art trout crossing the orange Rust gear">
</p>

<h1 align="center">Trout</h1>

<p align="center">
  A lightweight Wayland terminal for Linux, written in Rust.
</p>

<p align="center">
  <a href="#quick-start">Quick start</a> ·
  <a href="docs/features.md">Build options</a> ·
  <a href="docs/config-v1.md">Configuration</a> ·
  <a href="https://github.com/dstvx/trout/blob/main/AGENTS.md">Contribute</a> ·
  <a href="#performance">Performance</a> ·
  <a href="https://github.com/dstvx/trout/issues/new/choose">Open an issue</a>
</p>

Trout draws text on the CPU and lets your Wayland compositor assemble the window. One executable supports both compositor-assisted rendering and plain shared memory. Neither renderer needs a separate Trout daemon.

## Quick start

From the repository root, build the desktop preset and launch your shell.

```sh
make product
./target/product/trout
```

<details>
<summary>Build requirements</summary>

- A recent stable Rust toolchain, GNU Make, a C compiler and pkg-config
- Wayland development files, `wayland-scanner`, `wayland-protocols` and xkbcommon
- Fontconfig and a monospace font for automatic font selection

See [build options](docs/features.md) for optional libraries and distribution packages.

</details>

To install for your user, run `make install-product PREFIX="$HOME/.local"`. Use the same build flags when installing.

## Features

| Area | Desktop preset |
|---|---|
| Text | Truecolor, grapheme clusters, fallback fonts and fractional scaling |
| Navigation | Scrollback search, shell prompt jumps, URL and file hints |
| Input | Kitty keyboard protocol, Compose, clipboard and primary selection |
| Graphics | Kitty graphics protocol, PNG previews and backgrounds |

### Choose what to compile

Each command builds a separate variant.

```sh
# Desktop preset without inline images
make product TROUT_PRODUCT_IMAGES=

# Desktop preset with IME, text shaping and color emoji
make product TROUT_EXTRA_FEATURES="ime shaping color-emoji"

# Small build with scrollback and automatic font selection
make TROUT_FEATURES="history fontconfig"
```

Run `make features` to compare presets or `trout --features` to inspect an installed binary. The [feature matrix](docs/features.md#feature-matrix) lists defaults and dependencies.

## Everyday use

Open the command palette with **Ctrl+Shift+P** or search scrollback with **Ctrl+Shift+F**. Hold **Ctrl** and scroll to zoom. Press **Ctrl+0** to reset.

Trout runs without a configuration file. To customize it, copy the [example](packaging/trout.conf) to `~/.config/trout/trout.conf`. If you set `XDG_CONFIG_HOME`, use `$XDG_CONFIG_HOME/trout/trout.conf` instead. See [configuration](docs/config-v1.md) for shortcuts and appearance settings.

## Performance

| Measurement | Desktop preset | Experimental PGO build |
|---|---:|---:|
| Stripped executable | 1,178,648 bytes | 857,176 bytes |
| Median idle memory (PSS) | 2,258 KiB | 1,819 KiB |
| Numbered ASCII | 264.8 MiB/s | 307.1 MiB/s |
| Mixed Unicode | 240.3 MiB/s | 334.3 MiB/s |

<details>
<summary>How these numbers were measured</summary>

Local tests ran on a Ryzen 5 5600X under Linux with headless dstwm. Idle memory is the median proportional set size across three runs with a test child. Throughput is the median of twelve runs at 102 × 50 cells, timed through a PTY reply. Display latency is excluded.

The experimental build used nightly Rust, address-only backtraces and profile-guided optimization (PGO). Its training data included these workloads. Results vary with the toolchain, fonts and workload.

</details>

## License

Trout is licensed under [Apache 2.0](LICENSE). See [NOTICE](NOTICE) for artwork and third-party credits. If you mention or build on Trout, please credit [Trout by dstvx](https://github.com/dstvx/trout).
