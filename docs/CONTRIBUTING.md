# Contributing to Trout

Start with an [issue or proposal](https://github.com/dstvx/trout/issues/new/choose). Include the smallest example that shows the problem, what you expected and what happened. Remove credentials, private paths and unrelated terminal output.

Anyone can report issues. Only collaborators can open pull requests. [Request access](https://github.com/dstvx/trout/issues/new?template=07-collaborator.yml) if you plan to submit a change.

## Making a change

1. Check [build requirements](../README.md#quick-start), run `git fetch origin --tags` and [choose the branch](#channels-and-release-decisions). Start ordinary work from `origin/main`.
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

A channel records the destination of a change. Only `main` is long-lived. Branch names below are examples.

| Channel | Where to work | When to merge or promote |
|---|---|---|
| `main` | `fix/wrap`, `feat/search`, `perf/replay` or `docs/setup` from `origin/main` | Merge to `main` after review and relevant checks, even during a release freeze. |
| `nightly` | Select a full CI pass on `main` | Identify a snapshot by UTC date and SHA. Scheduled tests alone publish nothing. |
| `rc` | Freeze a tested `main` revision. Isolate the line if development continues. | Publish a prerelease after the [release checks](#release-checklist). Only blocker fixes enter a frozen line. |
| `stable` | Prepare the final version from the accepted RC tag | Publish as the default download after feedback, final qualification and approval. |
| `hotfix` | `hotfix/2026.12.1` from the affected stable tag, e.g. `v2026.12.0` | Qualify the minimal urgent fix as a new patch release. Carry the fix forward to affected branches. |

For example, if `main` has advanced since RC1, create the release branch **once** with `git switch -c release/2026.12.0 v2026.12.0-rc.1`. Reuse it for the rest of that line's qualification. Target blocker PRs there or cherry-pick reviewed fixes with `git cherry-pick -x <sha>`. Review the complete diff against the last candidate. Keep unrelated development out of the release and bring fixes back to `main` without rolling its version back.

## Versioning

Use calendar versions `YEAR.MONTH.REVISION` with unpadded numbers. Start at zero in the month of the release freeze. Keep that base through qualification, even across a month boundary. Increment the revision for subsequent releases on that line. Skip months without releases.

An example release sequence is `v2026.12.0-rc.1`, `v2026.12.0-rc.2`, `v2026.12.0`, `v2026.12.1`. A new January line starts at `v2027.1.0`. Document breaking changes separately because the date conveys no compatibility guarantee.

Only release preparation changes the package version. Ordinary commits, merges and nightlies keep it unchanged, regardless of commit type. Bump `rc.N` once per replacement candidate when the frozen product or packaging changes. Work elsewhere on `main` and elapsed time alone do not trigger RC2. Drop the suffix for the accepted final build. Use the next unused revision for a subsequent release on that line.

## Release checklist

1. **Choose the base.** Record the channel, starting SHA, scope and blockers. Review changes since the previous tag, compatibility, migrations and known limitations. Stop for unresolved crashes, data loss, unsafe behavior or broken upgrades.
2. **Prepare the version.** Edit `Cargo.toml`, run `cargo check`, then `make sync-packaging`. Review the lockfile, recipes and [distribution versions](features.md#distribution-versions). Check the proposed tag with `GITHUB_REF_TYPE=tag GITHUB_REF_NAME=v2026.12.0-rc.2 make check-packaging`, substituting the intended version. Commit the reviewed preparation changes together.
3. **Verify the exact commit.** From a clean checkout run the [build and release checks](#verification). Require full CI on that SHA. For a release or hotfix branch, dispatch `gh workflow run ci.yml --ref <branch>` on the pushed branch and verify the run's SHA. A documentation-only check is insufficient.
4. **Test the downloads.** Check reproducibility, licenses, installation, upgrades, removal, both renderers, application compatibility and performance. Record the SHA and artifact digests. Before stable or hotfix publication, require final coverage, endurance, platform and security reviews on the final build. Repeat affected checks whenever inputs change.
5. **Tag and stage.** With explicit tag approval, tag the verified SHA as `v` plus the Cargo version. Never move a published tag. Check the remote tag and full tag CI. Draft the release with notes, limitations, source, executable, packages, recipes and checksums covering every download. Verify the downloaded files against the tested digests.
6. **Publish and follow up.** Obtain explicit publication approval. Mark RCs as prereleases and keep the existing default. Verify public links and checksums. Triage feedback for at least seven days after RC1. Revisit blockers before deciding on another candidate or preparing the final build. Time alone never promotes a candidate.
