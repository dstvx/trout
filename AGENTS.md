# Working on Trout

Trout is a Rust terminal for Linux and Wayland. The CPU draws text. The default desktop renderer uses the compositor to assemble surfaces. Plain shared memory is also supported.

## Start here

- Run `git status -sb` and read nearby code and tests. Preserve unrelated edits.
- Read [contribution and release rules](docs/CONTRIBUTING.md) before preparing commits. In a maintainer checkout, check `.local/AGENTS.md` for local workflow details if present.
- Use `make product` for the desktop build. Cargo defaults, plain `make` and the product preset differ. Compare them in [build options](docs/features.md). Inspect the built executable with `target/product/trout --features`.

## Regression checks

| Change | What to check |
|---|---|
| Parser and grid | In `tests/replay.rs` or `tests/upstream.rs`, compare a single read with input split inside escape sequences and UTF-8. Check pending replies as well as visible cells. |
| Width and reflow | Shrink and restore the grid. Check wide glyphs at the right edge, delayed wrap, the cursor and copied text. |
| Desktop and rendering | Check feature gates, focus, resize and both renderers. `tests/renderer.rs` checks selection without a display. It cannot verify pixels. |
| CLI and config | Keep the example, manuals and [config reference](docs/config-v1.md) consistent. Run `make check-packaging`. |

Start with a focused test. For example, this checks input fragmentation.

```sh
cargo test --locked --test replay fragmented_utf8_and_color -- --exact
```

Check that the intended test ran. Disabled features can leave zero matching tests. Follow the [checks for your change](docs/CONTRIBUTING.md#verification) before handing it off.

## Before committing

State the channel and the merge condition before each commit. Follow the [commit format](docs/CONTRIBUTING.md#commits-and-pull-requests). Report what passed, failed or was skipped. Keep local traces and private data out of the diff. Only push with authorization. Tags and releases need separate approval.
