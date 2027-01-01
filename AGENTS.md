# Working on multiverse

multiverse is a Cargo workspace: `crates/multiverse`, the library,
`crates/mxv`, the command, and `crates/phase`, published as `mxv-phase`,
which runs a workspace's apps ([design](crates/phase/docs/design.md)).

A change is ready when the steps of the `lane` and `multiverse` jobs in
[.github/workflows/ci.yml](.github/workflows/ci.yml) pass locally with
`CARGO_BUILD_WARNINGS=deny`.

- Write the test first, named as a sentence.
- Give each new dependency a reason in `Cargo.toml`.
- Keep production Rust files focused and concise.
- `SNAPSHOTS=overwrite cargo nextest run` rewrites functional failure
  snapshots under `crates/mxv/tests/golden/failures`. Read the diff before
  you commit it.

## Writing

Docs, comments and commit messages use plain declarative sentences with a
named subject. Avoid "not X but Y", fragments, metaphors and closing
flourishes. A stated limit says what it counts and what happens when it is
hit. Commit messages describe changed behaviour.
