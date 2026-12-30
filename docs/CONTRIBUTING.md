# Contributing to Trout

Start with an [issue or proposal](https://github.com/dstvx/trout/issues/new/choose). Include the smallest example that shows the problem, what you expected and what happened. Remove credentials, private paths and unrelated terminal output.

Anyone can report issues. Only collaborators can open pull requests. [Request access](https://github.com/dstvx/trout/issues/new?template=07-collaborator.yml) if you plan to submit a change.

## Making a change

1. Check [build requirements](../README.md#quick-start) and create a topic branch from current `main`. Use the affected stable tag as the base for a hotfix.
2. Reproduce the problem and add a failing regression test. For optimizations, record a baseline on the same hardware with the same workload, preset and build flags.
3. Make one focused change. Keep experimental behavior opt-in. Document changes to user-visible behavior and explain migrations for incompatible changes.
4. Run the relevant checks below. Review the diff and report the results, including any skipped checks.

AI-assisted contributions are welcome. Review the patch yourself and be ready to explain the behavior and reproduce the results. Coding agents can start with [AGENTS.md](https://github.com/dstvx/trout/blob/main/AGENTS.md).

## Verification

| Change | Checks |
|---|---|
| Documentation | Check links and examples. Run `make check-packaging`. |
| Rust code | Run the focused regression, then `make check-product` and `cargo test --locked --no-default-features`. |
| Wayland behavior | Also run `make product` and `bash tools/headless.sh` with Weston installed. In a Wayland session, reproduce the change with `target/product/trout --renderer composite` and again with `--renderer shm`. |
| Performance | Repeat the baseline and report the measurements, tradeoffs and environment. |
| Build or release | Run `cargo fetch --locked`, `make verify` and `bash tools/reproduce.sh`. See [package checks](features.md#keeping-packages-current). |

## Commits and pull requests

Before each commit, record the intended [channel](#channels-and-release-decisions) and a concrete merge condition in the task or PR. Review `git diff --cached` and run `git diff --cached --check`.

Keep each commit focused on one change. Write a short imperative subject and include both Git trailers.

```text
fix(grid): preserve the last cell during delayed wrap

Channel: main
Merge-when: After the wrap regression passes on both presets and the PR is approved.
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

Only release preparation changes the package version. Follow the [packaging procedure](features.md#keeping-packages-current). The tag must equal `v` plus the Cargo version. The current validator accepts numeric versions only. Before the first RC, add and test prerelease support and package upgrade ordering.

Tagging and publishing require explicit maintainer approval. Never move a published tag. Attach the verified source bundle, executable, packages, checksums and release notes to the release. Mark candidates as prereleases.
