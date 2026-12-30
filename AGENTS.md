# Contributing to Trout

This guide is for contributors and coding agents. In a maintainer checkout, also read `.local/AGENTS.md` if present. A fresh clone needs no private files.

## Before changing code

1. Read the issue, run `git status -sb` and check recent commits for the affected paths. Preserve unrelated edits. Use a topic branch from current `main` for a pull request. [Request collaborator access](https://github.com/dstvx/trout/issues/new?template=07-collaborator.yml) if needed.
2. Describe the expected behavior, smallest reproducer and affected presets. For a fix, show the failure before changing production code. For a performance change, capture a baseline on the same hardware, workload and build flags.
3. Choose the **channel** and state **when the change may merge** before each commit. Record both in the task or PR and carry them into the commit message. An ignored `.local/TODO.md` can hold the working plan.

## Find the right code and checks

| Area | Start here |
|---|---|
| Escape sequences and grid | `src/parser.rs`, `src/lib.rs`, `src/vt.rs`, `tests/upstream.rs` |
| Width, wrapping and history | `src/sizing.rs`, `src/reflow.rs`, `tests/replay.rs` |
| Keyboard, PTY and desktop | `src/input.rs`, `src/pty.rs`, `src/wayland/`, `tests/desktop.rs` |
| Rendering and graphics | `src/raster.rs`, `src/graphics.rs`, `tests/renderer.rs` |
| Build and configuration | `Makefile`, [features](docs/features.md), [config v1](docs/config-v1.md), `packaging/` |

- Keep fixes small and include the regression test. Check split input, boundary sizes and disabled features where relevant. Keep private traces, audit notes and benchmark output outside the patch.
- Run the focused test first, then `make check-product` and `cargo test --locked --no-default-features` for code changes. The recommended desktop and package preset is `make product`. Plain `make` and Cargo defaults select different feature sets.
- For desktop changes, run `make product` and `bash tools/headless.sh` with Weston installed. Also reproduce the change in a Wayland session using `target/product/trout --renderer composite` and `--renderer shm`. For release or build changes, run `cargo fetch --locked`, `make verify` and `bash tools/reproduce.sh`. Check documentation links and run `make check-packaging` for documentation edits.
- Review `git diff --cached` and run `git diff --cached --check`. Report commands, failures and skipped checks. Include measured results for performance claims.

## Commit and merge

Keep each commit focused on one change. Write a short imperative subject and include both Git trailers.

```text
fix(grid): preserve the last cell during delayed wrap

Channel: main
Merge-when: After split-input tests pass on both presets and the PR is approved.
```

Use `fix` for corrections, `feat` for new behavior, `perf` for measured improvements, `refactor` for behavior-preserving edits, or `test`, `docs`, `build`, `ci`, `chore` or `revert`. Scope is optional. Mark incompatible changes with `!` and explain the migration in the body. Keep the trailers when squashing. Reserve Git tags for releases.

Open the PR against the intended branch. Include the issue, evidence, channel and merge condition. Merge when that condition, required checks and maintainer review pass. A direct maintainer push requires prior authorization and local verification. Check CI afterward.

## Channels and release decisions

A channel describes the intended destination. Most commits go to `main`. Nightlies and release candidates select a tested revision. They do not need permanent branches or duplicate commits.

| Channel | When to merge or promote |
|---|---|
| `main` | Integrate a reviewed change once its checks pass. Put experimental behavior behind an opt-in flag. |
| `nightly` | Select a passing full CI run on main. Identify the snapshot by UTC date and commit SHA. Scheduled tests alone do not publish downloads. |
| `rc` | Freeze a tested revision. Accept only blocker fixes during qualification. Require green full CI, reproducible packages, checksums, release notes and known limitations. Cut a new candidate after changes. |
| `stable` | Publish the default download after candidate review, final artifact verification, compatibility, endurance, performance and security checks, and maintainer approval. |
| `hotfix` | For an urgent stable regression, branch from the affected stable tag. Test the minimal fix, qualify a new patch release and bring the fix back to main. |

## Versioning

Use calendar versions `YEAR.MONTH.REVISION` with unpadded numbers. Start at zero in the month of the release freeze. Keep that base through qualification, even across a month boundary. Increment the revision for subsequent releases on that line. Skip months without releases.

An example release sequence is `v2026.12.0-rc.1`, `v2026.12.0-rc.2`, `v2026.12.0`, `v2026.12.1`. A new January line starts at `v2027.1.0`. Document breaking changes separately because the date conveys no compatibility guarantee.

Only release preparation changes the package version. Update `Cargo.toml` and `Cargo.lock`, run `make sync-packaging` and check the resulting recipes and manuals. The tag must equal `v` plus the Cargo version. The current validator accepts numeric versions only. Before the first RC, add and test prerelease support and package upgrade ordering.

Tagging and publishing require explicit maintainer approval. Never move a published tag. Attach the verified source bundle, executable, packages, checksums and release notes to the release. Mark candidates as prereleases.
