# Working on multiverse

multiverse is a Cargo workspace: `crates/multiverse`, the library,
`crates/mxv`, the command, `crates/phase`, published as `mxv-phase`, which
runs a workspace's apps ([design](crates/phase/docs/design.md)), and
`crates/services`, a workspace's in-memory DynamoDB. The rules are the Rust
standards that [rust-standards.toml](rust-standards.toml) adopts and
crumbkit's, which [crumbkit-standards.toml](crumbkit-standards.toml)
adopts.

A change is ready when the steps of the `lane` and `multiverse` jobs in
[.github/workflows/ci.yml](.github/workflows/ci.yml) pass locally with
`CARGO_BUILD_WARNINGS=deny`, and `scripts/file-size-ratchet origin/main`
passes. The `lanes` decision in rust-standards.toml lists the steps.
`/suites/multiverse-pr-lane` records each run on a head commit.

- Write the test first, named as a sentence (BASE-36).
- Give each new dependency a reason in `Cargo.toml` (BASE-23).
- A production Rust file has one job and at most 1,000 lines. A longer one may
  not grow.
- `SNAPSHOTS=overwrite cargo nextest run` rewrites
  `crates/mxv/tests/golden` and `crates/mxv/docs/commands.md`. Read the
  diff before you commit it.
- A pull request that builds a workspace verb removes that verb's opt-outs
  from `crates/mxv/tests/conventions.rs`.

## Writing

Docs, comments and commit messages use plain declarative sentences with a
named subject. Avoid "not X but Y", fragments, metaphors and closing
flourishes. A stated limit says what it counts and what happens when it is
hit. Commit messages describe changed behaviour.
