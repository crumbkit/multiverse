# Changelog

This file records the changes to multiverse, mxv and mxv-phase that a
workspace may need to act on.

## Unreleased

## [0.35.0] - 2027-01-02

### Changed

- Consolidated cleanup commands into `mxv clean` subcommands and removed
  `mxv sweep`, `mxv repair`, `mxv clean --over-limit`, and
  `mxv clean --expire`:
  - `mxv clean` now has four subcommands (`mxv/clean-all/v1`,
    `mxv/clean-disposable/v1`, `mxv/clean-merged/v1`, and
    `mxv/clean-orphans/v1`, sharing the same `CleanRow` batch shape):
    - `mxv clean all`: runs all three safe cleanup passes (derived orphan
      state, idle disposable directories, and merged workspaces).
    - `mxv clean disposable [NAME...]`: deletes disposable build and
      dependency directories (`target/`, `node_modules/`, `dist/`, `build/`,
      `.cache/`, and configured `disposable` globs) from named workspaces, or
      all idle workspaces when no name is given.
    - `mxv clean merged`: archives merged live workspaces and updates their
      board mounts (replacing `mxv sweep`).
    - `mxv clean orphans`: lists and deletes orphaned run files, phase run
      records/logs, and service data, plus legacy moved-aside archives with
      `--delete-aside` (replacing `mxv repair --orphans`).
  - `mxv reclaim` (`--need memory=SIZE|disk=SIZE`) and `mxv pin`/`mxv unpin`
    remain unchanged (with `mxv reclaim --need disk` still sweeping derived
    orphans, cleaning disposable paths, and archiving workspaces idle longer
    than `archive_idle`).
  - Config keys `max_disposable` and `retain` have been removed from
    `mxv/config/v1` (strict config parsing rejects them as unknown keys).
  - Document schemas added/bumped/retired: added `mxv/clean-all/v1`,
    `mxv/clean-disposable/v1`, `mxv/clean-merged/v1`, and
    `mxv/clean-orphans/v1`; bumped `mxv/list/v3` (removed `expires` from
    `mxv list --archived` rows); retired `mxv/clean/v3`, `mxv/sweep/v1`, and
    `mxv/repair/v3`.
  - multiverse: removed `Held`, `Unexpired`, `Expired`, `ExpiryRecords`,
    `KnowsOrigin`, and
    `Lifecycle::{unexpired, expiry_records, archive_bytes, expire_archive}`.
  - mxv: removed `mxv::config::no_limit` (`CONFIG_NO_LIMIT`) and
    `ArchiveFailure::ExpiryChanged`.

## [0.34.0] - 2027-01-02

### Changed

- Local `dynamodb` services now run in `mxv-aws` (the host's `rustack`
  0.12.2+) alongside `s3`, `sqs`, `kms`, `ses` and `sts`, instead of the
  embedded `mxv-services` process.
  - Workspaces that declare a `dynamodb` service need `rustack` 0.12.2+ (built
    with `dynamodb`, which `cargo install rustack-cli` enables by default) on
    `PATH`.
  - Commands that name the AWS backend unit now use `mxv-aws` in place of
    `mxv-services` (for example `mxv up mxv-aws` and `mxv down mxv-aws`), and
    `dynamodb` shares the `mxv-aws` port in the workspace port ledger in place
    of `mxv-dynamodb`.
  - multiverse / workspace: removed the `mxv-services` crate,
    `ServiceBackend::Services`, `SERVICES_APP`, `SERVICES_READY`, and
    `ProvisionSpec::dynamodb`.
- `mxv show` no longer measures disk usage by default; pass `--sizes` to measure
  it. Its document schema is now `mxv/show/v2`: `size` and `disposable` are
  `null` when `--sizes` is not given, and `disposable_paths`, `kept_paths`, and
  disk-usage warnings (such as paths waiting for confirmation) are omitted
  unless `--sizes` is given.
- `mxv new` no longer sweeps merged workspaces before creating a workspace
  (use `mxv sweep` explicitly; `--no-sweep` remains accepted as a hidden no-op).
  Positional `mxv new NAME REPO...` now works without `--no-sweep`, and
  `--branch`, `--pr`, and `--as` work either before or after a lone `--repo`.
- `mxv remove --yes` now locks and plans the removal once (via
  `multiverse::Lifecycle::remove_yes`) instead of planning twice, and no longer
  refuses on paths that only `mxv.toml` declares disposable.
- `mxv archive` no longer archives gitignored files (`ignored.tar`), extra
  workspace-root files (`root/`), or special-cases browser-test output
  (`test_output`). Archives continue to keep commits, uncommitted work (staged,
  unstaged, and untracked files), stashes, local branches/tags, and the
  workspace's own `mxv.toml`; extra files in the workspace root outside any
  checkout are left untouched on disk (matching `mxv remove`). Legacy v1–v3
  `archive.json` records containing `ignored` or `root` fields remain readable:
  `mxv restore` refuses with `mxv::restore::legacy_files` when a legacy
  archive still has `root/` or `$XDG_DATA_HOME/mxv/archives/<id>` on disk so
  nothing is silently discarded, and `mxv restore --force` restores git state
  and `mxv.toml` and deletes the legacy directory (`mxv remove --archived` also
  deletes the legacy directory).
  - Document schemas bumped: `mxv/archive/v3` (removed `ignored`, `root_files`,
    `with_yes`, `volumes`), `mxv/restore/v2` (removed `put_back[].ignored` and
    `lost`), `mxv/list/v2` (removed `ignored` and `ignored_bytes`),
    `mxv/repair/v2` (removed `ignored_files` orphan kind and `volumes`), and
    `mxv/clean/v2` (removed `ignored`).
  - `mxv restore --force` now allows restoring a legacy archive whose `root/`
    or `$XDG_DATA_HOME/mxv/archives/<id>` files will not be restored.
  - multiverse: removed `tar` dependency, `DeclaredPaths`, `TestOutput`,
    `TEST_OUTPUT`, `IgnoredEntry`, `IgnoredKind`, `IgnoredSource`, `RootEntry`,
    `RootKind`, `Held::LooseFiles`, `FileStatus::Ignored`,
    `UnkeptKind::{Ignored, Root}`,
    `RestoreRefusal::{RootFileChanged, IgnoredDamaged, IgnoredTaken}`,
    `OrphanKind::IgnoredFiles`, and `Repaired::MovedAside::ignored`.
  - mxv: removed unreachable failure codes `mxv::restore::root_file_changed`,
    `mxv::restore::ignored_damaged`, and `mxv::restore::ignored_taken`.
- Replaced the archive quarantine, double-snapshot, dated-rename-pair,
  stopped-restore-mark, and `mxv repair <NAME>` state machine with a minimal
  crash-safe archive/restore failsafe:
  - `mxv archive` commits uncommitted work via a temporary index, pins all
    references into each clone's mirror, verifies every pin resolves in its
    mirror (`verify_pins`), copies workspace `mxv.toml`, atomically writes
    `archive.json` as `Archived`, and only then deletes the live workspace
    (leaving extra root files untouched). A crash before `archive.json` leaves
    the live workspace untouched; a crash after `archive.json` once all
    checkouts are gone (and any workspace `mxv.toml` still matches the archived
    copy) resumes cleanly on the next `mxv archive -w <NAME>` (while any
    remaining checkout or edited `mxv.toml` refuses with
    `mxv::archive::name_taken`).
  - `mxv restore` rebuilds the workspace and atomically writes the live record
    before deleting mirror pins and the archive; a crash before the live record
    leaves the archive and pins intact, and a crash after the live record is
    cleaned up by re-running `mxv restore <NAME>`.
  - `mxv repair` now handles `--orphans` (and `--delete-aside` for legacy
    moved-aside archives) only; `mxv repair <NAME>` has been removed.
    `mxv remove --archived <NAME>` can delete any readable archive record
    including legacy v1–v3 `Retiring` and `Retired` records.
  - Document schemas bumped: `mxv/repair/v3` (dropped per-name repair states
    and fields), `mxv/archive/v4` (dropped `earlier_archive`), `mxv/restore/v3`
    (dropped `directory_deleted`), `mxv/remove/v2` (dropped `branches_deleted`),
    `mxv/clean/v3` (dropped `finished`/`would_finish`), and `mxv/reclaim/v2`
    (dropped `finished`/`would_finish`).
  - multiverse: removed `RestoreMark`, `StoppedRestore`, `StoppedBranch`,
    `OtherFiles`, `EarlierArchive`, `Finished`, `Repairing`, `RepairDone`,
    `Unrestored`, `health::Repaired`, `Problem::{Archive*, RenameUnfinished,
    Restore*}`, `Repair::{Archive, Repair}`, `ArchivePlanned::Finish`,
    `ArchiveRefusal::{PinsGone, WorkspaceRemoved, RenameUnfinished}`,
    `Archived::Finished`, `ArchiveDeleted::HalfMoved`, `Restoration::Unrestored`,
    `Held::StoppedRestore`, `Unexpired::HalfMoved`,
    `Error::{ArchiveUnfinished, DatedNamesTaken, StoppedRestoreHoldsOtherFiles}`,
    `Archive::counts_as_retired`, `Archives::other_half`,
    `ArchiveRecords::other_half`, `VolumesAsked::with_stopped`,
    `Workspaces::{repair, abandon_archive, stopped_restore}`,
    `Lifecycle::{repair, finish}`, and `Store::{repoint, abandon}`.
  - mxv: removed unreachable failure codes `mxv::archive::pins_gone`,
    `mxv::archive::workspace_removed`, `mxv::archive::rename_unfinished`,
    `mxv::archive::unfinished`, `mxv::workspace::archive_unfinished`,
    `mxv::repair::names_taken`, `mxv::repair::changed`, and
    `mxv::restore::stopped_holds_other_files`.
- Removed deep concealed-work / untracked-repository scanning
  (`crates/multiverse/src/git/concealed/`) and simplified `mxv remove` refusals
  and flags:
  - `mxv remove` now checks standard `git status --porcelain`, stashes, unpushed
    commits (of the clone and submodules kept under `.git/modules`), unowned
    directories, running units, and outside processes. Gitignored files no
    longer block `mxv remove` (`mxv::workspace::ignored_files` removed).
  - `mxv remove NAME --force` now overrides dirty/untracked changes, stashes,
    unpushed/unmerged commits, running units, and outside processes in one flag.
    `--delete-unmerged` remains accepted as a hidden compatibility alias.
  - `mxv archive` continues to refuse paused git operations (`merge`, `rebase`,
    `cherry-pick`, `revert`, `bisect`), untracked nested repositories, unpushed
    commits or stashes in submodules kept under `.git/modules`, and uncommitted
    files over `archive_max_file` unless `--force` is passed.
  - Document schema bumped: `mxv/status/v2` (`mxv status` no longer emits
    `uncounted_submodules` on checkout rows). `mxv::checkout::unpushed_commits`
    no longer emits `unread_submodule` or `unread_repository` fields.
  - multiverse: removed `Backend::concealed`,
    `FindsRewritten::{apart_commits, untracked_repositories}`, `Concealed`,
    `Hidden`, `Paused`, `SubmoduleWork`, `Unread`, `Repositories`,
    `RepositorySearch`, `OwnSubmodules`, `ApartCommits`, `HeldBy::Repository`,
    `RemovalPlan::IgnoredFiles`, `RemovalPlan::Dirty::uncounted_submodule`,
    `RemovalPlan::Unpushed::unread`, `CheckoutRemoval::{apart, unread}`,
    `Changes::unread`, `UnkeptKind::{Unread, Hidden, Unlisted}`,
    `UnkeptKind::Paused::at`, and `UnkeptKind::Nested::held`; simplified
    `FindsRewritten::held_commits` to take `&Path` and `UnkeptKind::Submodule`
    to report `.git/modules` unpushed commits and stashes; added
    `SubmoduleStashes` and
    `Backend::{paused_operations, nested_repositories, submodule_stashes}`.
  - mxv: removed `WORKSPACE_IGNORED_FILES` (`mxv::workspace::ignored_files`).

### Removed

- multiverse: removed multi-host profile plumbing (`Host`, `HostName`,
  `BadHost`, `HostData`, `HostKey`, `ArchiveHook`, `HookError`, `HostFile`,
  `CreateOptions`, `Workspaces::with_host`, `Workspaces::create_with`,
  `Workspaces::set_host_data`, `Archives::with_host`,
  `Archives::with_archive_hook`, `Runs::with_host`, `Proxy::with_host`,
  `Store::with_host`, `health::classify_for`,
  `HOST_RECORD_VERSION`, `HOST_ARCHIVE_VERSION`, `NO_HOST_ARCHIVE_VERSION`,
  and the `Host*` / `OtherHost` error and refusal variants). `mxv` names
  (`mxv.toml`, `mxv-`, `mxv.localhost`, `refs/mxv/`) are now fixed directly.
- mxv: removed the unreachable failure codes `mxv::workspace::host_mismatch`,
  `mxv::workspace::other_host`, and `mxv::restore::host_hook_missing`.
- multiverse / mxv: removed legacy `git worktree` workspace support
  (`WorkspaceKind`, `Made`, `WORKTREE_RECORD_VERSION`, `Workspaces::with_mirrors`,
  `Error::MismatchedCheckout`, `AddOutcome::Worktrees`,
  `RemovalPlan::{StrayCommits, Locked}`, `RestoreRefusal::BranchMoved`,
  worktree-only `Backend` methods, and the unreachable failure codes
  `mxv::workspace::worktree_kind`, `mxv::workspace::mismatched_checkout`,
  `mxv::checkout::unreachable_commits`, `mxv::checkout::locked`, and
  `mxv::restore::branch_moved`). Every workspace checkout is now a clone with a
  required `mirror`. Legacy worktree workspace and archive records on disk are
  refused safely as corrupt with manual removal instructions and no files modified.
- Removed Floci (`floci-aws`) support for `mxv-aws`; local AWS services
  (`dynamodb`, `s3`, `sqs`, `kms`, `ses`, `sts`) now always run on `rustack`
  0.12.2+.
  - multiverse: removed `HostServer::Floci`, `BinaryRefusalCode::NoSandbox`,
    `ProvisionSpec::roles`, `ServiceData::aws`, `ServiceData::ensure_aws`,
    Floci SHA-256 digest pinning, and IAM role provisioning (`provision/role.rs`).
    Manifest `[service.<name>].roles` declarations and `{role_arn.<name>}`
    placeholders remain supported for `mxv definition` and local STS ARNs.
  - mxv: removed `mxv::service::sandbox_unavailable`
    (`SERVICE_SANDBOX_UNAVAILABLE`).
- Removed Docker Compose container and volume support across `mxv-phase`,
  `multiverse`, and `mxv`; workspaces now run host processes and native local
  services only.
  - Manifest `[containers.*]` tables are refused with `mxv::manifest::invalid`.
  - Removed `--delete-volumes` from `mxv remove`, `mxv archive`, and
    `mxv repair --orphans`.
  - mxv: removed the unreachable failure codes `mxv::docker::not_found`,
    `mxv::docker::compose_missing`, `mxv::docker::unavailable`,
    `mxv::docker::failed`, `mxv::docker::foreign_object`,
    `mxv::docker::no_address_pool`, `mxv::workspace::volumes`,
    `mxv::volume::renamed`, and `mxv::archive::volumes_in_use`.
  - phase: removed `phase::engine::container`, `LabelPrefix`,
    `BadLabelPrefix`, `BindMount`, `ContainerOptions`, `ContainerProblem`,
    `VolumeName`, `VolumeOwnerProblem`, `ImageReference`, `COMPOSE_PATIENCE`,
    `ProcessState::Created`, `Docker*` record/error types, `Phase::volumes`,
    `Phase::delete_volumes`, `Phase::workspace_volume_ids`, and
    `Phase::container_memory`. Existing `phase/run/v8` run records with empty
    `containers`, `networks`, and `volumes` arrays remain readable; records
    containing legacy Docker entries are refused safely.
  - multiverse: removed `Container`, `Published`, `Unit`, `RenamedVolume`,
    `Volumes`, `STOP_CREATING`, `Kind::Container`, `Footprint::containers`,
    `Error::Docker*`, `Error::VolumesInUse`, `Runs::volumes`,
    `Runs::delete_volumes`, `Runs::archived_volumes`, `Runs::volume_ids`,
    `Runs::container_memory`, and `Runs::remember_containers`.
- Removed OS process sandboxing (`nono`) and per-unit permission grants across
  `mxv-phase`, `multiverse`, and `mxv`. Host processes now run directly as the
  current user; secret approvals (`mxv grant`, `mxv revoke`, and
  `phase/secret-grants/v1` `.secrets.json` files) and Keychain-backed secrets
  remain unchanged.
  - Existing manifests declaring `[processes.<name>.permissions]` continue to
    parse and emit a deprecation warning instead of failing.
  - Released CLI JSON schemas (`mxv/{status,up,restart,down,grant-list,revoke}/v1`
    and `mxv/manifest/v1`) keep their shapes: `sandbox` is always `null`,
    `routine` and `asks` are always empty, `outside_sandbox` is `true`, and
    `revoked.permissions` is `false`.
  - mxv: removed the unreachable failure codes `mxv::permissions::not_granted`
    (`PERMISSIONS_NOT_GRANTED`) and `mxv::exec::sandboxed_terminal`
    (`EXEC_SANDBOXED_TERMINAL`), and removed the hidden `mxv phase launch`
    sandbox launcher command.
  - phase: removed the `sandbox` Cargo feature and `nono` dependency,
    `phase::sandbox`, `AppPlan::permissions`, `ProcessRun::sandbox` (legacy
    `phase/run/v8` records with a `sandbox` field remain readable),
    `ExecOptions::allow_unsandboxed`, `ExecError::SandboxedTerminal`,
    `Error::SandboxUnsupported`, `Phase::granted`, `Phase::grant`,
    `Phase::revoke` (replaced by `Phase::revoke_secrets`), `Phase::launch`,
    `Permissions`, `WritePath`, `BadWritePath`, `OwnServer`, `Grant`,
    `GrantRequest`, `Grants`, `Growth`, `UnitGrowth`, and `Revoked`.
  - multiverse: removed `Process::permissions`, `Permissions`, `WritePath`,
    `Granting`, `PermissionAsk`, `RoutineAccess`, `Access`, `UnitOutside`,
    `BuildEnd::NotGranted`, `Runs::granting`, `Runs::access`, `Runs::grant`,
    and `Runs::outside`.
- mxv: migrated to `crumbkit 0.12.0` and removed `mxv self` (`usage`, `runs`,
  `figures`) and `mxv completion install` / `mxv completion check` (`mxv
  completion print` and `usage.jsonl` recording remain).

## [0.33.0] - 2027-01-01

### Changed

- `mxv remove` and `mxv archive` read what origin holds from the clone's mirror
  itself. They write no copies of the mirror's branches and tags into
  `refs/mxv/origin` of the clone. They fail when mxv cannot read the mirror.
- Branches and tags of a mirror whose names differ only in letter case or in their
  Unicode form, such as `Fix` and `fix`, do not show that origin holds a commit.
  - `mxv remove` and `mxv archive` count a commit that only such names hold as
    unpushed.
  - `mxv clean --expire` and `mxv list --archived` keep an archive when only such
    names hold one of its commits or tags. They also keep it when mxv cannot read a
    folder of the mirror's names.
- With git 2.41 or later, mxv compares a mirror with the branches and tags that
  origin reports during a fetch. When they differ, it fetches once more, and the
  command fails when they still differ. With an earlier git, mxv fetches a mirror
  twice when two of its names differ only in letter case or in their Unicode form.
- A mirror keeps each branch and tag in the Unicode form in which origin has it.
- With git 2.41 or later, the merged check of `mxv sweep`, `mxv new` and
  `mxv clean --all` compares with the commits that origin reports during its fetch.
  It keeps a workspace when the fetch of origin does not bring the branch that a
  checkout started from, also when a pull request of the branch merged.
  - multiverse: `Backend::fetch` returns the new type `OriginReport`, whose method
    `branch` returns the new type `ReportedBranch`.

## [0.32.0] - 2026-12-31

### Changed

- mxv reads the changes of a submodule through the git directory that the checkout
  keeps for it, which is where `git submodule update` puts it. It does not read the
  changes of a submodule whose folder holds another repository, such as one that
  keeps its git directory in its own folder, or whose git directory is damaged.
  - Without `--force`, `mxv archive` refuses a workspace with such a submodule.
    `mxv sweep` keeps it, and `mxv remove` needs `--force` and `--delete-unmerged`.
    Each says why. Follow the steps that the refusal gives, and then archive or
    remove the workspace.
  - `mxv status` names each submodule that it does not count, and its `--json` lists
    them in the new field `uncounted_submodules`. If a script takes a `changes` of 0
    to mean that a checkout is clean, let it also check that `uncounted_submodules`
    is absent. The field `dirty` of `mxv definition` is `true` for a checkout with
    such a submodule.
  - multiverse: `HeldCommits`, `ApartCommits` and `SubmoduleWork` have the field
    `files`, of the new type `Files`, in place of `gone`. `Changes` has `unread`,
    `RemovalPlan::Dirty` has `uncounted_submodule`, `UnkeptKind::Submodule` has
    `files` and `dir`, and `UnusableReason` has `UnreadSubmodule`.
  - multiverse: `Unread` has the new variants `SubmoduleOwnGitDir`,
    `SubmoduleReplaced`, `SubmoduleElsewhere` and `SubmoduleDamaged`, and the new
    methods `covers`, `submodule_path`, `hides_changes`, `uncounted` and `untold`.
    `Git::kept`, `InnerRepository`, `Workspaces::read_through`, `Workspaces::inner`,
    `Workspaces::source_origin` and `phase_state` are new.
- An untracked file in a submodule counts as a change, also when the git setting
  `status.showUntrackedFiles` is `no`.
- The `--repo` of `mxv new`, `mxv add` and `mxv definition` still names a checkout of
  a workspace, and a submodule or a git worktree in it whose git directory the
  checkout's repository keeps. They refuse any other repository inside a checkout.
  Clone it outside the workspace and name that clone. A repository inside another
  one fails with `mxv::repository::outer_unknown` when mxv finds no workspace and
  cannot read one of its records, and a repository in `$XDG_STATE_HOME/mxv/phase`,
  where mxv keeps the files of running processes, fails with
  `mxv::repository::inside_state`. The section "A repository inside a workspace" of
  the README gives the codes of the refusals.
- A text table prints a list as `a, b`, a map as `a=1, b=2`, and an empty list or
  map as `-`. It printed JSON before, such as `["PORT=28190"]`. If a script reads
  these cells, let it read `--json`, which has not changed. A list or map that
  holds an object, a list, null or an empty string is still JSON.
- When an archive holds a commit that was pushed and that mxv's own copy of origin
  lacks, `mxv clean --expire` and `mxv list --archived` now say so. mxv keeps the
  same archives as before.
  - multiverse: `Held::PushedCommits` is new, and `Held::Commits` does not count
    these commits.
- `mxv archive --dry-run` and `mxv remove --dry-run` try once more when another mxv
  command that reads the same workspace has moved the same reference meanwhile.
- The mxv skill says what `mxv commands list` and `mxv schemas list` print. Run
  `mxv skills install` after the upgrade.

### Fixed

- `mxv sweep`, and the sweep of `mxv new`, fetch once more when another git command
  moved the same branch meanwhile, such as a second sweep. When that fetch fails
  too, the row names the cause.

## [0.31.0] - 2026-12-31

### Changed

- When a unit fails to start, the text of `mxv up` and `mxv restart` quotes up to
  five of the last lines that the unit wrote to its log in this start, and says
  which units did not start or were stopped, and which run. mxv hides the
  secret values that it gave the units, and cannot recognise any other secret.
  `--json` holds no quote. The failure `mxv::process::foreign_listener` names
  `mxv logs` first.
  - multiverse: `Runs::up` takes a `Beside`, which holds the notes that it took
    before and a `FailedStart` for the start that failed.
  - mxv-phase: `Phase::log_of_failed_start` is new.
- At a terminal, `mxv up` and `mxv restart` name each unit that they have waited
  for longer than 3 seconds, with what they wait for and for how long at most. A
  pipe, a file and `--json` get no such line.
  - multiverse: `Runs::with_wait_notice` is new.
  - mxv-phase: `Phase::with_wait_notice`, `WaitNotice` and `LongWait` are new.
  - `Phase` and `Runs` are no longer `UnwindSafe` or `RefUnwindSafe`.
- The question of `mxv archive` groups what the archive does: what it deletes for
  good, its warnings, the units that it stops, and what `mxv restore` puts back.
  Its last line counts everything that goes for good. mxv asks in the same cases
  as before.
- `mxv remove` also judges the repositories inside a checkout that git does not
  track, and more submodules. It reads them without contacting their remotes.
  - It needs `--delete-unmerged`, also with `--force`, for commits that no remote
    holds in such a repository, in a submodule of a worktree that has lost its
    `.git` file, and in a submodule of an unfinished clone.
  - It needs both flags for such a repository that git cannot read, a folder that
    mxv cannot search, and a submodule whose path is not UTF-8 or that is more
    than 8 levels deep.
  - The refusal, the dry run, the question and the result name each repository
    whose commits stop the removal or go with it.
  - A repeated `mxv add` keeps an unfinished clone that holds such commits, and
    `mxv archive` names them.
  - In `--json`, the refusal has the new field `unread_repository`, and
    `unread_submodule` covers the submodules that need both flags.
    `unmerged_commits` of a removed clone leaves out its submodules, which
    `stray_commits` counts.
  - multiverse, for a program that implements `FindsRewritten`: the trait needs
    the new method `untracked_repositories`, `apart_commits` returns `Concealed`,
    and `held_commits` returns a list of `HeldCommits`.
  - multiverse, for a program that reads a removal: in `RemovalPlan::Unpushed`,
    `held` is a list of `HeldCommits` and `unread` a list of `Unread`.
    `UnkeptKind::Nested` has the new field `held`, and `UnkeptKind::Unread` is
    new. `CheckoutRemoval` has the new fields `apart` and `unread`,
    `SubmoduleWork` has `gone`, and `Concealed` has `unread`, `folders` and
    `git_dirs`.
  - multiverse: `ApartCommits`, `HeldBy`, `HeldCommit`, `HeldCommits`,
    `OwnSubmodules`, `Repositories`, `RepositorySearch` and `Unread` are new.

## [0.30.0] - 2026-12-31

### Changed

- The default text tables of mxv leave out a column that is empty in every row,
  such as `PORTS` when no workspace has a port. `--json` and `--fields` still
  hold it.
- `mxv needs` prints `none` in its text for a checkout that needs or provides
  nothing, and `mxv needs -w` does for a need that nothing in the workspace
  meets or that no variable binds. `--json` still holds the empty list or null.
- At a terminal that allows colour, mxv prints the problem of a row and the
  `error:` label of a failure in bold red, and the commands to run next in bold.
- The text of `mxv list` names the folder that holds the workspaces once, above
  the table. `PATH` shows only a workspace that is somewhere else, and `BRANCH`
  shows only when a branch differs from its workspace's name. `PORTS` and
  `REPAIR` print with `--long`, and the steps under the table give each repair.
  `--json` stays the same.
- The text of `mxv new` and `mxv add` prints the name, the branch and the path,
  and any warning. The other columns, such as `ROOT` and `CLONED`, print with
  `--long`. `--json` stays the same.
- The text of `mxv status`, `mxv up` and `mxv restart` prints `NAME`, `STATE`
  and `ADDRESS`. `STATE` holds the exit code, such as `exited with 1`, and
  `ADDRESS` shows where a running unit answers. The process ids, the port
  variables and the sandbox state print with `--long`. `mxv status` gives the
  `mxv logs` command for each unit that exited with a problem. `--json` stays
  the same.
- `mxv remove` refuses for work that `git status` does not show, as
  `mxv archive` does: submodule changes and stashes wherever the submodule's
  repository lies, edits that the index hides, and paused operations. Commits
  that origin does not hold, in any reference, linked worktree or submodule,
  need `--delete-unmerged`, also with `--force`, and the message names the first
  ten with what holds each. A submodule that git cannot read needs
  `--force --delete-unmerged`.
  - multiverse: `Backend` now requires the new trait `SkipsSubmodules`,
    `ListsCheckouts` needs the new method `linked_worktrees`, which returns the
    new `LinkedWorktree`, and `FindsRewritten` needs `apart_commits` and
    `held_commits`. `Hidden` and `UnkeptKind::Hidden` have the new fields `at`
    and `submodule`, `SubmoduleWork` has `apart` and `dir`, and
    `RemovalPlan::Unpushed` has `held`, `worktrees` and `unread`.
    `Concealed::module_referenced` is gone.
- mxv builds on starmap 0.5.0 and deadband 0.7.1. Its commands, its `--json`
  documents, its 1Password prompts and its wait for a place from deadband stay
  the same.

## [0.29.0] - 2026-12-30

### Added

- mxv warns about three mistakes in `mxv.toml` that it accepted silently before:
  a `{port.<name>}` in a process's `argv` or `build` or in a container's `env`,
  a word of `argv` that is `$NAME` for a variable the process receives when the
  command names no shell, and a name in `routes` that no unit can serve. No
  manifest becomes invalid.
  - multiverse: `mistakes`, `Mistake` and `MistakeKind` are new.
- `mxv up`, `mxv restart`, `mxv run` and `mxv exec` take `--now`, which starts
  the work at once and never waits for a place from deadband. A `deadband run`
  inside that work does not wait either. `mxv exec --no-gate` keeps working as a
  hidden alias, so a `deadband run` inside its command no longer waits either.
  The line that a command prints while it waits says how to skip the wait. The
  mxv skill tells a coding agent to use `--now` only when a person asks for it.
  Run `mxv skills install` after the upgrade.

### Changed

- `mxv down`, `restart`, `archive`, `remove`, `reclaim` and a cancelled or
  failed `up` stop units that do not depend on each other at the same time. A
  unit still stops before the units in its `depends_on`. A unit that uses
  another one without naming it in `depends_on` can now lose it while it shuts
  down, so declare it there. Containers still stop one at a time.
- `mxv up` waits for containers that do not depend on each other at the same
  time, so several containers with slow readiness checks take about as long as
  the slowest one, plus the time to launch each. It checks the versions of
  Docker and Compose once for each command.
- For a mirror that already names a default branch, `mxv new` and `mxv add` ask
  the origin for its default branch and fetch at the same time. A command that
  waited while another one fetched the same mirror fetches again only when the
  mirror differs from the origin, or when it cannot list the origin within 10
  seconds. It also fetches when the mirror records another address than the one
  that you chose, or no earlier fetch.
  - multiverse: `OriginHeads` has the new field `tags`, and
    `Backend::origin_heads` takes the longest time that the listing may run.
- `mxv new`, `mxv sweep` and `mxv clean` check up to four workspaces at the same
  time for merged work, `mxv clean` measures up to four at the same time, and
  `mxv list --archived` asks about up to eight archives at the same time.
  When the limit of open files is below 456, `mxv clean` measures fewer at once.
  Archives and deletions still follow one at a time. An SSH agent that asks
  about each connection can show several questions at once.
  - A workspace stays when, before its archive begins to delete the checkouts, a
    checkout has another commit or branch checked out, or has uncommitted
    changes or stashes. Its row says what changed.
  - A measurement that runs out of open files fails, where it left out a
    directory without a word before.
  - multiverse: `MergeTips`, `Workspaces::merge_tips`,
    `VolumesAsked::while_merged` and `Archived::ChangedSinceMerged` are new.
    `Workspaces::merge_verdict` takes the tips as a new argument.
- `mxv archive` reads up to four checkouts at the same time and overlaps
  independent git queries. It still compares every checkout again before it
  deletes it.
  - multiverse: `FindsRewritten` needs the new methods `detached_commits` and
    `head_reflog`.

### Fixed

- `mxv definition` and `mxv needs` print the warning about a `[workspace]` table
  that `mxv new --from` refuses, as `mxv up` does.
- The proxy works with Caddy 2.8, the oldest that mxv accepts. Caddy 2.8 refused
  every request of mxv, so `mxv proxy start` failed with
  `mxv::proxy::load_failed`. A refusal by Caddy now shows Caddy's own message.
- A start of the proxy that fails stops the Caddy that it started, which kept
  the proxy's ports. When mxv's own Caddy runs but does not answer,
  `mxv::proxy::port_held` says so and names `mxv proxy stop`.
  - multiverse: `ProxyError::OwnCaddySilent` is new.
- Undoing a stopped or failed restore keeps a reference below `refs/mxv/kept/`
  while another workspace or archive has a worktree of the repository, or while
  mxv cannot read one of their records. Once the undo has finished, mxv does not
  delete such a reference later.
- `mxv logs --lines N` prints the N lines asked for, where it read only the last
  64 KiB of the log before. When they do not fit in 1 MiB, or in 512 KiB with
  `--follow`, it prints the newest that fit and warns on standard error. It also
  warns when the log is emptied while it reads those lines. A container's log
  that passes 1 MiB still fails with `mxv::output::over_budget`.
  - multiverse: `LogOutput` has the new required fields `room` and `cost`.
  - mxv-phase: `host::LogFollower::hold` is gone. `LineSink` has the new methods
    `room` and `cost`, both with defaults, and `LogNote` has the new variants
    `Emptied` and `Shortened`.
- `mxv archive` compares the content of each file that changed in the second in
  which git recorded it, as git does in the checkout.
- An archive keeps edited and new files outside the folders of a sparse
  checkout, and a restore puts them back. In a partial clone it also keeps a
  file whose staged contents were never fetched, without the origin.
- `mxv cd` refuses a workspace that `mxv new` did not finish and a checkout that
  `mxv add` did not finish. While `mxv new` or `mxv add` still runs, `mxv cd`,
  `mxv run` and `mxv exec` say that another mxv command holds the workspace's
  lock, and to run the command again. The error for an unknown checkout folder
  names the workspace's folders, and its next step is `mxv status`.

## [0.28.0] - 2026-12-29

### Added

- `gate = false` beside a process's `build` in `mxv.toml` says that the build
  needs no place from deadband, as it does for a task. When every build of an
  `mxv up` or `mxv restart` has it, mxv asks deadband nothing. Mark only checks
  and installs that compile nothing. An older mxv refuses a manifest with the
  key, so add it once everyone who works in the repository has this version.
  - multiverse: `Process::gate` and `Asked::needs_place` are new. A host with its
    own `Admission` must read `needs_place`, or such builds still wait for a
    place.

### Changed

- `mxv up` and `mxv restart` start units that do not depend on each other
  together, and wait for all of them at the same time. Until now they waited
  until one unit was ready before they started the next, also when neither
  depended on the other. Containers still start one at a time.
  - A unit that needs a migration must list the migration's unit in
    `depends_on`. Without it, the unit can now start before the migration has
    finished, where the order of the names could hide that before. The same
    holds for two units that write the same file when they start.
  - A process that needs a container must list it in `depends_on`, because
    processes now start before containers.
  - When a unit fails, mxv also stops the units that it started and that were
    not ready yet. A `oneshot` that still runs, such as a migration, is stopped
    too, so it must be able to complete on the next run. A running unit that
    `mxv up` replaced, because its part of the manifest changed, keeps running,
    and the next `mxv up` waits until that unit is ready.
- `mxv status` reads up to eight checkouts at the same time, so it answers sooner
  in a workspace with several. Its output does not change.
- `mxv new` with several repositories contacts up to four different origins at
  the same time. It still makes the checkouts one after another. When several
  repositories fail, it reports the first of them in the order given. An SSH
  agent that asks about each connection can show several questions at once.
  - multiverse: `Backend` now requires `Sync`, because one creation calls it from
    several threads.
- mxv reads the version of each service program, such as `postgres`, once for
  each command, and once more after a command's builds. `mxv restart` read it
  about ten times. While one of the programs is missing or too old, or its
  `initdb` fails, mxv still reads all of them for each plan that the command
  makes. A program that is upgraded while a command runs is noticed by the next
  command.
  - multiverse: a `Runs` and its clones keep the versions, so a host that runs for
    longer makes a new `Runs` for each request.
- mxv no longer says after every release that the installed `mxv-forward` is out
  of date. It says so when the source of the relay or of its install, the
  relay's dependencies, the Rust version or the release profile changed, when a
  release asks everyone to install again, and when the installed copy cannot
  say which relay it is. The first upgrade to this version asks for
  `mxv proxy forward install`, and its password, once more.
  - `mxv-forward code` prints the value that mxv compares.
  - multiverse: `forward::RELAY_CODE` is new, `forward::run` takes a writer for
    standard output, and `forward::digest_file` and `Settings::with_forwarder`
    are gone.
- `mxv archive` deletes browser-test output (`test-results/`,
  `playwright-report/` and `blob-report/`) that the repository's `mxv.toml`
  declares disposable without asking. The result of an archive that finishes in
  one run names it. It still asks before it deletes any other path that only
  `mxv.toml` declares. Run `mxv skills install` after the upgrade.
- A person approves a repository once, and the approval holds in every workspace
  that contains it, whatever else the workspace contains and whatever folder the
  checkout has. Until now each combination of repositories asked again.
  - The questions and refusals of `mxv up`, `restart`, `run` and `grant` name each
    repository on its own, and only those with something new. They name a unit as
    its repository does, such as `api` where they had `shop-api`, and so does the
    JSON of `mxv grant --list` and of a refusal. `mxv up` still takes `shop-api`.
  - An approval belongs to a name in a repository, whichever command has that name.
    A unit of the workspace manifest belongs to the repository that its `cwd` is
    in, or to its workspace alone when that is no repository. SECURITY.md says
    which.
  - Approvals given with an earlier version still count for the repository that
    they name. In a new combination, a unit of the workspace manifest asks once
    more, and in each new workspace when it runs in no checkout or the manifest is
    a link. A task of a repository that one workspace checks out twice asks once
    more too.
  - `mxv revoke` of 0.27.x and earlier took an approval away from one combination
    only. It counts again after the upgrade when another old file names the
    repository. Run `mxv revoke` again for each repository that you revoked with an
    earlier version.
  - `mxv revoke` removes the approval of each repository of the workspace, in every
    workspace that contains it. It removes an old file of several repositories
    whole, so another repository of that file can ask once more. When it cannot
    open or remove a file, it goes on with the other repositories, and then fails
    and names each such file and what is left.
  - A secret grant file that cannot be read stops only the secrets of its
    repository. A row of `skipped` in the JSON of `mxv grant` then has
    `repository`.
  - After a downgrade, a workspace with several checkouts asks again for what was
    approved since the upgrade. An `mxv revoke` of the earlier version, in a
    workspace with one checkout or several, can leave other files of the
    repository. Run `mxv revoke` again after the next upgrade.
  - multiverse: an ask, a routine access and `GrantRepository::of` now come as a
    list with one entry for each repository, and `Runs::held` replaces
    `Runs::holds`. `Runs::revoke` and `Phase::revoke` fail with a list of every
    failure. `Runs::secret_granting` and `Runs::task_secret_granting` return
    the new `SecretAsks`. phase: `Phase::held` replaces `Phase::holds`,
    `with_workspace_entry` of `Grants` and `SecretGrants` is new, and
    `Growth::place`, `SecretRequest::place`, `GrantRepository::with_id`,
    `SecretAsk::take_held` and the field `from` of `AskedSecret` and `AskedUnit`
    are gone. `Outside::covers` takes one argument fewer.

## [0.27.1] - 2026-12-29

### Changed

- The mxv skill finishes a workspace with one line, `mxv down -w NAME && mxv
  archive NAME`, and names the dry run only for an archive that asks. Run
  `mxv skills install` after the upgrade.

## [0.27.0] - 2026-12-28

### Changed

- `mxv archive` asks a question only when it deletes a path that only a
  repository's `mxv.toml` declares disposable, loses something with `--force`,
  deletes a docker volume, stops a unit, or has a warning. Otherwise it archives
  the workspace at once and needs no `--yes`, because `mxv restore` puts back
  everything that it kept. `--yes` still answers the question, and such an archive
  can now refuse too when the workspace changes meanwhile, as below.
  - A dry run says whether the command would ask, in the text and in the new
    field `would_ask` of its JSON.
  - The first line of the result names the workspace.
  - These give a warning too, so the archive asks: a file that a restore would
    write with other bytes, because git converts it, or could, because a filter
    applies to it; an ignored `.gitattributes` above an uncommitted file; a
    changed or untracked file with stricter permissions than a new one; contents
    of Git LFS in the clone; and each configuration key and each rule of
    `info/attributes` that a restored checkout would lack. A branch that tracks
    the branch of its own name on `origin` gives none.
  - The archive does not record an upstream whose address holds a user name or a
    password, and warns that the restored branch has none.
  - mxv compares each checkout with its plan again once it has moved it aside,
    also with `--yes` and in a sweep. A hook, a configuration value, a linked
    worktree or a file as above that appeared meanwhile makes it put the checkout
    back and refuse.
  - multiverse: `VolumesAsked::as_planned`, `FindsRewritten`, `Rewritten`
    and the fields `attributes`, `digest`, `lfs_objects` and `hides_upstream` of
    `LocalNames` are new.
- `mxv archive NAME` and `mxv status NAME` take the workspace as a word, as `-w
  NAME` does.
- `mxv new NAME REPO... --no-sweep` takes each further word as a `--repo`, and
  so does a `--dry-run`: a directory, an origin, or the name of the one
  repository of that name that mxv has fetched. A word that names none or
  several is refused as before. Without either flag the line is refused as
  before, because it would sweep.
  - The new field `origins` of `mxv new --json`, and a note, name the repository
    of each checkout that a name or a directory chose. `mxv add --json` has the
    field too, and it is null there.
- `mxv remove` that ignored files, uncommitted changes, unpushed commits or
  stash entries stop offers `mxv archive --workspace NAME` as its first step,
  when that archive would run without a question. What it deletes is unchanged.

## [0.26.1] - 2026-12-28

### Fixed

- The note of `mxv definition` keeps `--json` and the other flags when it cannot
  print the value of `--repo`, and shows `--repo <DIR>` in its place. Before, it
  named `mxv definition` alone.
- `mxv clean --help` names the commands that the output of `mxv clean --all` names
  for a workspace whose archive refuses, for leftovers, for broken records and
  for archives older than `retain`.

## [0.26.0] - 2026-12-28

### Added

- `mxv clean --expire` deletes each archive older than the config file's new
  `retain`, which is 30 days unless the file sets it, after one question. `mxv
  restore` cannot bring such an archive back. `mxv clean --all` deletes no
  archive and says how many are past `retain`. An archive that holds work found
  nowhere else never expires. With names, it considers only those archives.
  `mxv list --archived` shows when each archive expires.
  mxv 0.25.0 and older refuse a config file that holds `retain`, so remove the
  key before you go back to one of them.
  - `mxv clean --json` has the new states `deleted` and `would_delete` and the
    new fields `volumes`, `ignored`, `services` and `secrets`, and `mxv list --json` the new field
    `expires`.
  - multiverse: `Lifecycle::expire_archive`, `unexpired`, `expiry_records` and
    `archive_bytes`, `Held`, `Unexpired`, `Expired`, `ExpiryRecords`,
    `KnowsOrigin` and `ArchiveRecords::other_half` are new.

### Fixed

- `mxv remove --archived` and `mxv restore` refuse while a record that cannot be
  read could be the other half of a stopped move of the archive to its dated
  name. Before, a removal deleted the pins and the files of both.
- The error `mxv::restore::not_found` offers `mxv list --archived --all`.
  Before, it offered `mxv list`, which shows no archive.

## [0.25.0] - 2026-12-28

### Breaking

- `mxv self usage --json` prints the first 25 findings unless you type
  `--all`. `total` counts every finding, and `truncated` says whether any are
  left out. A script that reads every finding passes `--all`.

### Changed

- The text of `mxv list`, `mxv schemas list`, `mxv commands list`,
  `mxv self usage`, `mxv self figures list` and `mxv self runs list` prints at
  most 20 rows unless you type `--limit` or `--all`. A line after the rows
  names the command that prints the rest. Their `--json` is unchanged, except
  that of `self usage`.
- `mxv schemas list` prints one id on each line, and `--long` prints the
  table. `mxv commands list` prints one row for each group of commands, and
  `--all` one row for each command.
- `mxv self usage` takes `--limit` and `--all`.
- mxv recognises more coding agents by their environment, so `mxv up`,
  `restart`, `run`, `grant`, `preflight`, `proxy install` and `proxy trust` ask
  no question in their shells.

## [0.24.0] - 2026-12-27

### Added

- On Floci, `mxv up` creates the roles that an `sts` service declares, so an app
  no longer creates its role itself.
  - multiverse: `ProvisionSpec::roles` is new.
- mxv: the refusal of a repository or a workspace's name in the wrong place
  prints the command with the name in the right place, such as
  `mxv new fix-login --repo github.com/acme/widget --no-sweep`. It covers an
  extra word after `mxv new NAME`, `mxv status` and `mxv archive`, and a bare
  name as the `--repo` of `mxv new` and `mxv add`.
  - multiverse: `RepoOrigin::fetched_named` is new.

### Changed

- mxv: the examples of `mxv new` and `mxv add` name an origin, which works from
  any directory, and `mxv new -h` says that it needs `--repo` or
  `--from`, and what a run without `--no-sweep` does to merged workspaces.

### Fixed

- mxv: `mxv logs --follow` prints the lines that a process writes just before it
  ends, also a last line without a line break. It could leave them out.

## [0.23.0] - 2026-12-27

### Breaking

- multiverse: `ServiceData::database_servers` and `ServiceData::servers_named`
  return an `Option`, which is `None` when the service data holds no database.

### Added

- `mxv-aws` runs Floci 2.7.0 for the `s3`, `sqs`, `kms`, `ses` and `sts`
  services when a `floci-aws` is on PATH, and Rustack as before when none is.
  - mxv admits only the published 2.7.0 builds, by their SHA-256 digests.
  - mxv starts Floci on 127.0.0.1 and the `mxv-aws` port, and turns on S3,
    SQS, KMS, SES, IAM with STS, and Route 53.
  - mxv runs Floci in its sandbox, with its own folder and its own port. On a
    machine that offers no sandbox, `up` fails with
    `mxv::service::sandbox_unavailable`, and Rustack still runs.
  - A program on Floci creates its role with IAM `CreateRole` before it calls
    `AssumeRole`. On Rustack any role works.
  - The README says how to install Floci and how a domain sends mail on it.
  - multiverse: `HostServer::Floci`, `BinaryRefusalCode::NoSandbox`,
    `ServiceData::aws` and `ServiceData::ensure_aws` are new.
  - mxv-phase: `OwnServer`, `AppPlan::own_server` and `sandbox_unavailable`
    are new.

### Fixed

- The questions of `mxv remove`, `mxv remove --archived` and
  `mxv repair --orphans`, and the message of a removal that stopped partway,
  name databases only when the workspace's service data holds some. Before,
  they named PostgreSQL databases of a workspace that has only a `redis`
  service.
- The question of `mxv up`, `restart`, `run` and `grant` says that a build folder
  "holds a file that git tracks" when that is why it asks. Before, it said that
  the repository does not ignore the folder, also when it does.
  A path beside such a file, as `build/out` beside a tracked `build/run.sh`,
  keeps the old words.
  - multiverse: `WriteReason::HoldsTracked` is new.
- On macOS, `mxv up` reports the exit status and the log of a program that ends
  within milliseconds of its start. Before, it could fail with
  `mxv::process::unstartable` and "the start time of the process N is
  unreadable".

## [0.22.0] - 2026-12-27

### Breaking

- multiverse: `NewOutcome::FolderTaken` and `NewOutcome::BadFolder` have the new
  field `index`, the place of the refused repository.
- multiverse: `Granting` holds no routine access, and `Runs::access` returns it
  beside a `Granting`. `AskedUnit` gains `new`, `writes` and `receives`.
- multiverse: `MissingRepo` gains the field `in_workspace_manifest`.

### Added

- `mxv new NAME --from REPO` checks out REPO and each repository that the
  `[workspace]` table of its committed mxv.toml lists. The table holds one key,
  `repos`, with at most 32 origins in the short form or as https or ssh URLs, and
  gives the listed repositories no trust.
  `mxv new --dry-run --from REPO` fetches REPO into mxv's mirror and lists the
  others in `unchecked`, without asking them for anything. `new` has the new
  fields `listed_by` and `unchecked`. mxv ignored a `[workspace]` table before;
  now `mxv up`, `restart`, `status`, `show` and `add` warn when the table has
  another shape.
  - An entry of `[workspace]` is fetched from the address that mxv recorded for
    the repository, as every origin that a committed file names.
  - multiverse: `Workspaces::committed_repos`, `CommittedRepos`,
    `CommittedFile` and `Git::mirror_file_at` are new. A dry run gives an
    origin that is `ChosenBy::Committed` and starts on a new branch an empty base
    and asks it for nothing.
- An `sts` service declares the roles that the app assumes, as in
  `roles.orders-account = {}`, and `{role_arn.orders-account}` gives a process
  the role's ARN. `mxv definition --json` prints the roles for a deployment to
  read. mxv 0.21.0 and earlier refuse a manifest with `roles`, so upgrade every
  machine first.
  - multiverse: `Service::roles` and `Placeholder::RoleArn` are new.
- `d` at the question of `mxv up`, `restart`, `run` and `grant` prints every
  detail, with paths, files and the routine permissions, and asks again.
- `mxv grant --list --verbose` prints the same details for each repository, also
  for one that waits for nothing. The JSON of `mxv grant` has a new list,
  `routine`.

### Changed

- `mxv add --needed` fetches a need whose `repo` names an SSH user other than
  `git` only from the address that mxv records for the repository. Without one
  the need is `unreachable`, and the step is one `mxv add --repo` with the URL
  that you use. `mxv up` leaves such a user out of its messages.
  - multiverse: `Error::AddressUnknown`, `Fetched::AddressUnknown`,
    `Needed::address_unknown`, `RepoOrigin::names_another_user` and
    `RepoOrigin::without_another_user` are new.
- `mxv add --needed` always adds a provider from its origin, also when a
  directory below the current one has the name that the need's `repo` gives. To
  add your own clone, run `mxv add --repo` with its path.
- For a need of the workspace manifest, `mxv up` prints `mxv add --repo` with the
  short form. When the need gives a URL, it also prints `mxv add --repo` and
  leaves the URL to you, because `mxv add --needed` does not read that file.
  Without a short form, that is the only step.
- When mxv fetches an origin from the URL in a committed file, it gives git the
  host in lower case, so your ssh settings for the host apply to each spelling.
- `mxv up` restarts a running host process when a value that mxv sets for it
  changed, such as a manifest `env` value, a port or a service's address, and
  says so in an `info:` line. It never compares a secret, a password in a
  service's variable, or a variable passed through from your shell. Before, a
  changed value took `mxv restart`.
- The first `mxv up` after this upgrade restarts, once, each running host
  process that receives such a value. A server that mxv runs for a service
  keeps running.
- The run record moves to `phase/run/v8`. An older mxv refuses it as written by
  a newer version. A process that an older mxv started and that this upgrade
  does not restart keeps running, and `mxv status` shows no restart or end of it
  that happens after the upgrade until it is started again.
  - mxv-phase: `ProcessPlan::compared`, `EnvironmentSource::resolve_compared`,
    `ProcessProblem::UndeclaredCompared` and `ProcessProblem::SecretCompared`
    are new. `Phase::left_alone` and `Phase::pending` take the environment
    source.
- `mxv up`, `mxv restart` and `mxv grant` ask only about access that leaves the
  workspace: a unit outside the sandbox, a secret, and a write to anything but a
  build folder. The question takes a few lines and gives the number of the other
  permissions. A coding agent can start a workspace that needs nothing else.
  - A repository can now do this without a question, also after a pull: start a
    new unit in the sandbox, which reads its whole checkout, `.env` included,
    listens on its own ports, connects to the units and services of the
    workspace, also to those outside the sandbox, and writes to build folders. A
    program that it leaves there runs with your rights when you run it outside
    the sandbox.
  - A build folder is named `target`, `node_modules`, `dist`, `build` or
    `.cache`, and git ignores it in the unit's checkout. Your global ignore file
    does not count. A folder with a tracked file, a link, a path in another
    repository and a path with a `.git` part ask as before.
  - A yes records only what the question named. Grants that you gave before stay
    valid. mxv 0.21.0 can read the new ones, and asks about the other permissions
    again.
- mxv's sandbox uses nono 0.84 in place of 0.83.

### Fixed

- When an app whose `postgres` service sets `createdb = true` drops that
  service's own database and creates it again, the next `mxv up` or `mxv run`
  repairs it: every process of the service can use the new tables, and the
  extensions of the manifest are there. The repair ends the app's open
  connections to that database once. Before, only `mxv down` and `mxv up`
  provisioned the database again, and its tables stayed with the login that made
  them. The `collation` does not come back; `mxv up` warns, and the warning now
  names the statement that creates the database with it.
  - mxv-phase: `Phase::forget_completion` is new.

## [0.21.0] - 2026-12-27

### Breaking

- multiverse: `Walk::clash` takes a function that says why the workspace
  refuses a folder, such as the new `Workspaces::provider_folder`, in place of
  the checkouts' folders.
- multiverse: `Backend::fetch_mirror` takes an `Address`, a URL with who chose
  it, in place of the URL. `Repo` has the new field `chosen_by`, and `Repo::of`
  takes it. `Address` and `ChosenBy` are new.
- multiverse: `ListsCheckouts` needs the new method `superproject`, and
  `Workspaces::repo_of_mirror` returns a path in place of an origin.
  `RepoOrigin::short_form` and `short_form_of_mirror` are new.

### Added

- A process or task that uses a `postgres` service with `createdb = true` can
  connect to the database `postgres`, and create and drop its own databases
  there. `createdb`, `dropdb` and Rails' `db:create` use that database. It can
  create nothing else there. An existing workspace gets this at the next
  `mxv up`.
  - multiverse: `PostgresSpec::maintenance` is new.

### Changed

- Only you set the address that mxv records for a repository, which the short
  form, such as `--repo github.com/acme/app`, is fetched from: with the URL of a
  `--repo`, or with the origin of your own repository that `--repo` names by its
  path. When none is recorded, your `--repo` in the short form records the SSH
  address that it used. To set it again, run `mxv new` or `mxv add` once with the full URL.
  - An origin that a committed file names, such as the `repo` of a need, is
    fetched from the recorded address, which its clone gets as `origin`. Without
    one, mxv uses the address in the file and records nothing.
  - `mxv restore --from-origin`, and a `--repo` that names a workspace's
    checkout or a submodule by its path, record nothing.
  - The steps that mxv prints give a need's origin in the short form. When it
    has none, `mxv up` names `mxv add --needed`, and the other steps leave the
    repository to you. When a need gives a URL, `mxv up` names both.
  - `--repo` takes only a directory of a repository that has a `.git`, a git
    worktree or a submodule. mxv refuses a directory whose files only have the
    layout of a git directory, with `mxv::repository::not_found`, and also a
    repository whose `core.worktree` names a folder without a `.git`.
  - When a clone's mirror is gone and no repository of yours has it, `mxv
    archive` names the clone's path in its `mxv new` step.
- `mxv up`, `mxv restart` and `mxv exec` refuse a sandboxed process when a
  symbolic link below its checkout leads one of its `write` paths to another
  place. The failure names both paths. Remove the link, or name the real path
  in `write`, which needs a person's yes. `$STATE` and a checkout that itself
  lies behind a link work as before.
- `mxv add --needed` refuses before it adds anything when a provider's folder is
  taken by a file or directory of the workspace, is a name that mxv writes, or
  is not a folder name. The refusal's next step adds that provider with `--as`.
- When an add of `mxv add --needed` fails, the command prints the rows of the
  providers that it added, gives the others the new state `not added`, and
  exits 1. The failure is in `failures`, also when the first add fails, so a
  script reads `failures[0].code` where it read `code`.
- `mxv add --needed --dry-run` refuses in a workspace of git worktrees when a
  provider is missing, as the run does. It said `would add`.
- `mxv add --needed` says when a provider's `mxv.toml` does not parse.
  - multiverse: `Fetched`, `Holder` and `NeededState` have new variants, and
    `Walk::unparsed` and `Walk::not_added` are new.

### Fixed

- The recovery of `mxv::ssh::authentication_failed`, and the reason that a
  fetch gives for refused sign-in details, say to run `ssh -G` for the host to
  see which agent ssh uses, to check that this agent is unlocked and holds a
  key that the host accepts, and to approve its prompt. Before, both named
  `ssh-add`, which uses the agent of `SSH_AUTH_SOCK` even when your ssh
  configuration names another with `IdentityAgent`.
- `mxv down` no longer forgets a container that docker is still creating for an
  interrupted `mxv up`. It waits up to 5 seconds for the container and removes
  it. If the container has not appeared by then, `mxv down` fails with
  `mxv::phase::failed` and the new `phase_code` `phase::stop::creating`; run it
  again after 2 minutes. Before, it reported the unit as `stopped`, and the
  container appeared later with no record of it.
  - mxv-phase: `SweepOutcome::Creating`, `PhaseError::Creating` and
    `CREATION_WAIT` are new.
  - multiverse: `STOP_CREATING` is new.
- `mxv remove`, `mxv archive` and `mxv repair` keep the workspace and its
  volumes while docker may still be creating a container for that workspace.
  Before, they could delete the workspace and leave the container behind.
- After a Ctrl-C while docker creates or starts a container, `mxv up` and
  `mxv restart` wait up to 5 seconds for docker and remove the container. They
  say so on standard error, with the unit's name. A second Ctrl-C ends the wait
  at once.
  - mxv-phase: `Cancel::insist`, `Cancel::waits_for` and `COMPOSE_PATIENCE` are
    new.
- A `PATH` entry that leads through a symbolic link inside a `write` path of any
  sandboxed app of the workspace adds nothing to what an app may read. It can no
  longer run programs through that link; name the link's target on `PATH`
  instead. The same holds for a unit's or an `exec`'s program that is named
  through such a link. Real folders on `PATH`, such as `.venv/bin`, work as
  before.

## [0.20.0] - 2026-12-26

### Breaking

- multiverse: `Workspaces::add`, `create_repos` and `create_with_manifest`,
  `CreateOptions`, `Manifest::read_named` and `read_named_unchecked`, and
  `Template`, whose field `text` is now `manifest`, hold a manifest to copy as
  a `ManifestCopy`, which carries the permission bits of its file.
  `ManifestCopy::from` takes text alone. `AddOutcome` gains `AddedUnlisted`.
- multiverse: `RetireDone` gains the field `earlier`, `ArchiveDeleted` gains
  `HalfMoved`, and `Backend` needs the new trait `ListsCheckouts`, which takes
  `listed_checkout` from it and adds `checkouts_on`.

### Added

- A postgres service in `mxv.toml` can name `collation = "en_US.UTF-8"`, and
  `mxv up` then creates its database so that it sorts text as a server with
  that locale does, instead of by its bytes. The order comes from ICU and is
  very close to that of a Linux server, not identical.
  - A database that exists keeps its data and its order, and each `mxv up`
    warns and says how to get the new order.
  - A PostgreSQL that was built without ICU fails `mxv up` before anything
    changes.
  - mxv 0.19.0 and earlier refuse the key with `mxv::manifest::unknown_key`.
  - multiverse: `PostgresCollation`, `Service::collation` and
    `PostgresSpec::collations` are new.
- A service in `mxv.toml` can be `kind = "sts"`. `mxv-aws` serves it on its
  one port, and a process that needs it receives `AWS_ENDPOINT_URL_STS`, so
  it can call AWS STS `AssumeRole` locally.
  - The first `mxv up` after the upgrade restarts `mxv-aws` once, which
    empties S3, SQS, KMS and SES. `mxv-provision` then creates the declared
    buckets, queues and keys again.
  - Rustack must have its `sts` service, as `cargo install rustack-cli`
    builds it. With one built without it, `mxv up` fails and says so, also
    when the manifest declares no sts service.
  - mxv 0.19.0 and earlier refuse the kind with `mxv::manifest::invalid`.
- multiverse: `EarlierArchive`, `ArchivePlan::earlier` and
  `Archives::other_half` are new.

### Changed

- `mxv archive` of a workspace whose name an earlier archive has no longer
  refuses with `mxv::archive::name_taken`. The earlier archive takes the name
  `NAME-YYYY-MM-DD`, which the result says and `earlier_archive` holds, and
  both can be restored; two worktree archives of one branch need the branch
  renamed first. `mxv sweep`, `mxv new`, `mxv clean` and `mxv reclaim`
  do the same. `mxv list` says "mxv stopped while it moved the
  archive to its dated name" in place of "a repair stopped ...".
- The questions of `mxv remove`, `mxv archive` and `mxv clean` end with the
  name of the workspace, or the number of workspaces, and the number of paths
  that only a `mxv.toml` declares disposable and that a yes deletes.
- The question of `mxv clean` counts a workspace that it archives only in the
  archive line, so the number of workspaces in the disposable line can be
  smaller. The archive line says when mxv would delete the disposable
  directories of such a workspace after a refused archive. The JSON rows keep
  their form.
- multiverse: `Verdict` has the new variant `Unchecked`, for a check that
  failed.

### Fixed

- `mxv clean --dry-run` keeps a merged workspace that a process outside phase
  works in, as the run does, and the question leaves it out.
- A kept row of `mxv clean` names the merged check that failed, such as a
  `git fetch`, and gives the reason of a refused archive on one line.
- `mxv clean` keeps a path that only a repository's `mxv.toml` declares
  disposable when the archive of its workspace refuses after the question,
  because the question did not name it. With `--disposable --yes` it goes.
- The help of `mxv clean` says that a dry run still runs `git fetch` of origin.
- `mxv run TASK` and `mxv exec -- COMMAND` run when a process that they do not
  start has a refused bind or starmap file, such as a bind to a repository that
  the workspace has no checkout of. One `info:` line names each such process.
  Before, both failed with `mxv::manifest::provided_unknown` or
  `starmap_invalid`, as `mxv up` still does.
  - multiverse: `ProcessNote::ProcessLeftOut` is new.
- `mxv add` keeps what you wrote in the workspace's `AGENTS.md`, before and
  after mxv's own text, and an `add` that fails puts the file back. Before,
  both replaced the whole file. When `add` cannot find its own text there, it
  leaves the file as it is, and `warnings` says that it does not list the new
  checkout. The rows of `mxv add --needed` gain `warnings` for it, and for the
  other warnings of an `add`, which that command left out before.
- `mxv new --manifest`, `mxv add --manifest` and a template keep the permission
  bits of the file that they copy, so a manifest that only you can read stays
  so. Before, the copy got the bits of your umask, usually 0644. A failed
  `add` puts back the earlier manifest with its bits.
- `mxv up` no longer calls a container ready that exited while docker held the
  connection of its readiness check open. It fails with `mxv::process::exited`
  and the container's exit code.

## [0.19.0] - 2026-12-26

### Breaking

- multiverse: `AskedSecret` and `SecretFailure` have the field `consumer`, a
  `Consumer`, in place of `unit`, because a task can read a secret too.
- multiverse: `Repo` gains the field `start`, `NewOutcome` and `AddOutcome`
  gain `StartRefused`, and `Backend::origin_heads` replaces
  `Backend::remote_default`.

### Added

- A task in `mxv.toml` can name secrets of its starmap file in `secrets`, and
  `mxv run` gives them to it once a person approved them for that task.
  `mxv grant` asks about tasks and units in one question. Builds and `mxv exec`
  still receive no secret, and `mxv exec UNIT` now says which ones it leaves out.
  - The key `starmap` of a task names its starmap file, whose default is
    `<dir>/starmap.toml`.
  - A row of `mxv grant --list --json` for a task has the fields `task` and
    `checkout` in place of `unit`. A failure of its secret has `task`.
  - `mxv grant` leaves out a task whose secrets it cannot work out, and still asks
    about the rest of the workspace.
  - `mxv definition` prints `secrets` and `starmap` of a task that has them. The
    digest of any other definition stays the same.
  - multiverse: `TaskSecrets`, `Runs::task_secret_granting`,
    `Runs::read_task_secrets`, `TaskStart::with_secrets`, `Exec::left_out` and
    `UnrunnableKind::TaskSecret` are new.
- A process that needs only `postgres`, `mysql`, `redis` and `smtp` services
  may set `AWS_REGION` in its `env`, and such a task may list it in `secrets`.
  Before, `mxv::manifest::invalid` refused it. Beside a `dynamodb`, `s3`,
  `sqs`, `kms` or `ses` service mxv still sets the region itself, and every
  other `AWS_` variable stays refused beside `needs`. mxv 0.18.0 and earlier
  refuse a manifest that sets it.
- `mxv new` and `mxv add` start a clone on a branch that the origin already
  has. `--branch BRANCH` names it, and `--pr NUMBER` finds the branch at the
  head of a pull request. Each applies to the `--repo` right before it. The
  clone tracks the branch, so `git push` updates it.
  - The refusals are `mxv::branch::not_found`, `mxv::branch::is_default`,
    `mxv::branch::invalid`, `mxv::branch::shared_name`, which a name that
    differs from another branch only in letter case gives,
    `mxv::pull_request::not_found`,
    `mxv::pull_request::no_branch`, which a pull request from a fork gives, and
    `mxv::pull_request::several_branches`. None leaves a workspace.
  - The branch of a workspace can now differ from its name. The JSON results
    have the same fields, and `branch` is the branch of the first checkout.
  - `AGENTS.md` no longer says that a branch with another name than the
    workspace started from the default branch.
- multiverse: `Start`, `StartRefusal`, `StartRefused`, `BranchName`,
  `BadBranchName`, `OriginHeads`, `Repo::starting_on` and `Backend::ignores`
  are new.

### Changed

- `mxv archive -w NAME --yes` is now how to finish with a workspace, and no
  longer refuses a path that only the repository's `mxv.toml` declares
  disposable.
  - It deletes browser-test output as it deletes build output: each ignored
    directory named `test-results`, `playwright-report` or `blob-report`,
    declared or not. The result names each one with its size, and restore does
    not bring it back. Before, an undeclared one was kept and restored.
  - It keeps every other such path in the archive, and restore writes it back.
  - `mxv sweep`, the sweep of `mxv new`, and `mxv clean` do the same when they
    archive, so they no longer skip such a workspace. The archives of `mxv
    reclaim` keep browser-test output. The questions do not change.
  - `mxv archive --dry-run --yes` shows what `--yes` does. A dry run without it
    names what `--yes` would do otherwise, also in the new JSON field `with_yes`.
  - The code `mxv::archive::manifest_disposable` is gone.
    `mxv::archive::record_too_large` names the directory with the most files, in
    the new field `largest`.
  - The skill, the README, the help and the `AGENTS.md` of a workspace teach
    `mxv archive` as the way to finish.
- multiverse: `ArchiveOptions` gains `test_output` and `declared`, whose
  defaults keep its behaviour, and `ArchiveRefusal::RecordTooLarge` gains
  `largest`. `TestOutput`, `DeclaredPaths`, `TEST_OUTPUT` and
  `DisposableSet::test_output` are new.
- `mxv archive` takes an `AGENTS.md` that an earlier mxv wrote for one that mxv
  wrote, and `mxv restore` writes the file again. Before, `mxv archive` kept such
  a file as one that you edited, and `mxv restore` put it back as it was.

### Fixed

- `mxv up` starts a unit whose starmap file has a `[groups.<name>]` table that
  names a variable whose value a `[secrets.<NAME>]` source gives. Before, it
  refused the manifest with `mxv::manifest::unrunnable`.
- `mxv new` and `mxv add` no longer copy an ignored directory through a
  symbolic link of the new checkout, or into a checkout that does not ignore
  it, or that would let git commit a file of it. `clone_warning` names each
  directory that they leave out, and the others are still copied.
- On a file system that ignores letter case, `mxv new` no longer fails once the
  origin gains a branch whose name differs from a fetched one only in case. When
  git cannot fetch such names, `mxv::mirror::fetch_failed` says why.

## [0.18.0] - 2026-12-25

### Breaking

- A background process that an unsandboxed command of `mxv exec` or a
  task of `mxv run` starts no longer outlives the command when mxv's
  standard input, output and error are not terminals and mxv has no
  controlling terminal, such as under an agent, a service or a CI job.
  Such a command now runs in a process group of its own. A process that
  must keep running belongs in `mxv.toml` as a process.
  - When mxv stopped such a process, it writes one line to standard error:
    `mxv stopped processes that the command left running. A process that must
    keep running belongs in mxv.toml.` For a task the line says `task`.
    Standard output and the exit code stay the command's own.
  - When the command exits, mxv sends `SIGKILL` at once to every process
    left in its group, with no `SIGTERM` first, so such a process gets no
    chance to clean up, such as to remove a lock file or a half-written
    file. Before, it ran on.
  - On a cancel, mxv sends `SIGTERM` to the whole group, waits up to the
    kill wait (5 seconds) for the command itself to exit, and then sends
    `SIGKILL` to what is left. A process of the group that is still
    running when the command exits is killed then, without the rest of
    the kill wait.
  - No signal to mxv's process group reaches the command any more, so a
    `SIGINT`, `SIGHUP` or `SIGQUIT` to mxv, sent to mxv alone or to its
    process group, now cancels it, as a `SIGTERM` does and as each of them
    does for a sandboxed command, and mxv then exits with the command's
    status. A signal that mxv was started ignoring stays ignored, as `SIGINT`
    and `SIGQUIT` are when a shell without job control starts mxv with `&`,
    and `SIGTERM` stops the command. A second signal ends mxv at once, and a
    command that outlasts `SIGTERM` can then run on. A supervisor that sends
    `SIGKILL` to mxv's process group kills mxv alone, and the command and its
    group run on, no longer counted by deadband.
  - For a container's command, only the local `docker exec` client runs
    in that group, so a process that the command starts inside the
    container keeps running.
  - A process that starts a session or a process group of its own, such
    as a background job of a shell with job control (`set -m`), leaves the
    group and keeps running.
  - A command with a terminal, as a standard stream or as mxv's
    controlling terminal, still shares mxv's process group, so the
    terminal's Ctrl-C reaches it, and its background processes still
    outlive it.
- The background processes of a sandboxed command of `mxv exec UNIT` now end
  with it too, with `SIGKILL` and the same line on standard error. Before, mxv
  stopped them only on a cancel.
- A build of `mxv up` or `mxv restart` that leaves a process in its
  process group, such as a compiler's daemon, now has that process killed
  with `SIGKILL`, with no `SIGTERM` first, when the build exits, and mxv
  writes `mxv stopped processes that the build of <process> left
  running.` to the build's output. A process that starts a session or a
  process group of its own is not stopped. On a cancel or at the deadline
  the whole group gets `SIGTERM` first, and `SIGKILL` once the build
  itself has exited or the kill wait has passed.
- A build's standard output and standard error now reach mxv through two
  pipes, and mxv writes each as whole lines, so a line of one stream never
  splits a line of the other. A line waits until its end arrives or 64 KiB
  of it build up, so a progress line that a build rewrites with a carriage
  return appears only once its line ends. mxv adds a line end to a last
  line that lacks one once the build ends. A line of standard output and a
  line of standard error can appear in another order than the build wrote
  them.
- When mxv's standard error stops accepting writes, such as a pipe whose
  reader has paused, up to 1 MiB of a build's output waits for it. Past
  that, the build waits for room until its deadline or a cancel, and mxv
  then drops its output, so the build's deadline still ends the build.
  Once the build has ended, mxv waits at most 2 seconds for the waiting
  output to be written, and drops what is left.
- mxv-phase's `Phase::exec` returns an `ExecFinished`, which gives how the
  command ended (`ExecOutcome`: ended, timed out or cancelled), its
  crumbkit-process `Status`, exported as `ChildStatus`, and whether
  processes of its group outlived it. `ExecIo::Streams` is replaced by
  `ExecIo::Copied`, which reads no input and sends both output streams to
  one function as whole lines. A panic of that function makes
  `Phase::exec` return `phase::exec::unstartable` once the command has
  ended, and the function is not called again. `ExecRequest::with_deadline`
  stops the command at a deadline. `exec_runs_in_own_group` reports
  whether an unsandboxed command with inherited streams runs in a process
  group of its own, which no signal to the caller's group reaches.
  multiverse's `ExecEnd::Exited` and `TaskEnd::Exited` hold a `CommandEnd`,
  which gives the command's `ChildStatus` and whether mxv stopped processes
  that it left running.
- mxv-phase's `ReleaseSpec::asset` is an `AssetName`, and
  `ReleaseSpec::new` takes one. `SourceProblem::BadAssetName` is gone: a
  text that names no file is refused as `BadSourceText::BadFileName` when
  the `AssetName` is built or a plan is read from JSON, where `Plan::new`
  refused it before.
- The multiverse library's `RestorePlan` holds its `RestoreOptions` as
  `options`, in place of the fields `force` and `from_origin`.
- mxv-phase: `DockerError` is a struct in place of an enum.
  - `DockerError::kind` returns a `DockerFailure`, `Unavailable` or
    `Refused`, and `DockerError::message` returns the message. A program that
    matched `DockerError::Unavailable { message, .. }` calls them instead.
  - The other accessors, the constructors and the printed text stay.
- mxv-phase: `AppName` implements `Borrow<str>`, so a map keyed by app names
  is read with a text.
- mxv-phase: `app_volume_labels` returns the volume's own label first in every
  build. A build without the `sandbox` feature returned the labels in the
  order of their names before.
- multiverse: the names of processes and containers are `phase::AppName` in
  place of `String`: the keys of `Manifest::processes`, `containers` and
  `declared_by`, the `depends_on` of `Process`, `Container` and `Unit`,
  `Permissions::connect` and `Selected::units`.
- multiverse: `Manifest::start_order` returns a `Vec<AppName>` in place of a
  `Vec<String>`. It and `Manifest::selection` fail with `UnknownUnit`, whose
  `name` is the name as the caller gave it, in place of a `String`.
  `Manifest::units_in_order` returns every unit in start order and
  cannot fail.
- multiverse: `Manifest::renamed` is gone. `Joined::add_prefixed` adds the
  names of a checkout's manifest with the prefix of its folder.
- multiverse: `Workspace::manifest` of a workspace with several checkouts
  fails with `ManifestProblem::Unrunnable` when a merged name of a unit is one
  that phase cannot run, such as `_web-api` of a checkout in the folder
  `_web`. mxv makes no workspace of several checkouts with such a folder, and
  `mxv up` refused the name before.
- multiverse: `Manifest::parse_joining` and `Workspace::workspace_manifest`
  leave out of `depends_on` and `Permissions::connect` a unit of another
  checkout whose merged name phase cannot run, such as one over 64 bytes.
  Before, they kept the name.

### Added

- A `postgres` service of `mxv.toml` takes `extensions = ["vector"]`, and
  `mxv up` then creates pgvector in the service's database before any
  process starts. `vector` is the only name that mxv takes.
  - When the PostgreSQL on PATH lacks pgvector, `up` fails with the new code
    `mxv::service::extension_missing` before anything starts.
  - While the installed pgvector is older than 0.8.7, which fixes
    CVE-2026-103484, each `mxv up` that covers the service warns on the row
    of `mxv-postgres`, and `mxv run` warns when it starts the server.
    Neither refuses.
  - mxv 0.17.0 and earlier refuse a manifest with the key, with
    `mxv::manifest::unknown_key`.
  - The library has `PostgresExtension`, `Service::extensions`,
    `PostgresSpec::extensions`, `UnrunnableKind::ExtensionMissing`,
    `ProcessNote::ExtensionOutdated` and
    `PreparedTask::outdated_extensions`.

### Changed

- `mxv grant` asks for the secrets that units read as well as for their
  permissions, for all named workspaces in one question, and a yes grants both.
  `mxv up` and `mxv restart` also ask one question in place of two. A no to a
  question that holds permissions grants neither.
  - Without a person, `mxv grant` fails with `mxv::secret::not_granted` when
    only secrets wait, and with `mxv::permissions::not_granted` otherwise.
  - The last lines of a question name each unit once, with the number of secrets
    that it reads, in place of each reference. A name stands there twice when two
    files of a set of several checkouts declare a unit of it. The line of a secret
    says when a unit that its approval covers runs outside the sandbox.
  - A secret that several sets of repositories share is printed once, unless the
    unit starts without it in one set and not in the other.
  - When a grant cannot be written after a yes, the failure names each
    repository that was granted and each that is left. When it stopped between two
    secret grants of one set of repositories, it names those secrets by unit and
    variable, and only five of more than ten.
- `mxv grant --list` names each secret that no person approved, with its unit,
  reference and file, and says when the unit starts without it. Its JSON rows
  gain `secrets`, and a repository that waits
  only for secrets has an empty `asks`. The list no longer says that nothing
  waits when it could not check a workspace, such as one whose record or secret
  grant file it cannot read.
- `mxv::secret::not_granted` of `mxv up` and `mxv restart` offers `mxv grant
  --list` as another next step. The step of `mxv::permissions::not_granted` says
  that the same yes lets mxv read the secrets that the question names.
- multiverse: `Runs::secret_granting` returns an error for a secret grant file
  that cannot be read, and the unit whose secrets cannot be planned. It returned
  `None` for both. `SecretAsk::merge`, `SecretAsk::take_held`, `GrantRepository::with_id` and
  `AskedSecret::same_read` are new, and `AskedSecret` gains `required` and
  `from`. `Runs::outside`, `Outside`, `PermissionAsk::units` and
  `AskedUnit` are new too. mxv-phase: `SecretRequest::place`, `Growth::place`,
  `GrantScope::entry_place` and `Grants::unsandboxed_apps` are new.
- `mxv run TASK` starts the services whose variables the task receives,
  waits until they are ready, and then runs the task. It says so in one line
  on standard error, which also names the `mxv down --workspace NAME` that
  stops them. The services run until then. Before, it
  started nothing, and a task failed to connect. A declared task without
  `needs` starts none, and `mxv run --no-services TASK` starts none and
  names each stopped one. While another mxv command holds the workspace,
  `mxv run TASK` and `mxv exec -- COMMAND` now wait up to 600 seconds in
  place of 5.
- `mxv exec -- COMMAND` still starts no services, and now names a stopped
  one and the command that starts it.
- `mxv new --dry-run` names on standard error each merged workspace that
  `mxv new` would first archive, with the space that this frees, and says that
  `--no-sweep` leaves them as they are. The help of `mxv new` describes that
  archive too. The JSON document is the same as before.
- A service whose program is missing or too old no longer stops every
  `mxv run` and `mxv exec`. `mxv run TASK` needs only the programs of the
  services that the task receives. `mxv exec -- COMMAND` and
  `mxv run --no-services TASK` need none, and print one warning for each
  service that cannot start. `mxv up SERVICE` needs only the program of the
  service it names. `mxv up` without a name still refuses.
- multiverse: `Selected::backends`, the backends that the names select,
  replaces `Selected::services`. `TaskStart::without_starting_services`,
  `PreparedTask::backends`, `PreparedTask::left_out`,
  `ProcessNote::ServiceLeftOut` and `UnrunnableKind::is_of_a_service` are new.
- The run record moves to `phase/run/v7`, which records where in its log each
  start of a host process begins. phase reads every earlier version and
  writes v7. An older mxv or phase refuses a v7 record with
  `phase::record::newer` and asks for an upgrade. A process that an older mxv
  started keeps running. Once this mxv has written its workspace's record,
  the record no longer hears how that process ends, until mxv starts it
  again.
- `mxv up` and `mxv restart` read secrets before the first build, so 1Password
  asks for its unlock at the start. A restart that cannot read a secret leaves
  that unit running. At a terminal you have 2 minutes to unlock it, once for the
  whole command. Before, each unit had 20 seconds after the builds. Without a
  person, all units now share 20 seconds. Only the time in which mxv reads
  1Password counts. After a refused or late unlock, mxv runs `op` no more in
  that command.
  - A unit does not start when a person revokes its approval while the builds
    run, or when its starmap file then names a required secret that no person
    approved. mxv reads an approved reference that changed meanwhile again.
  - After a build, mxv reads each AWS profile again. When the profile does not
    give its credentials again, the unit starts with the first ones and has a
    warning that names `aws sso login --profile NAME`.
- `mxv up` names every secret that no person approved before the first build.
  When you name units, it no longer builds or starts a dependency that only
  refused units need. It ends with what runs and the `mxv down` that stops it.
  - `mxv::permissions::not_granted` names the missing secrets too, in its message
    and in a new `secrets` field. `mxv::secret::not_granted` names all of the
    unit's, and lists the variables in a new `missing` field.
- multiverse: `Runs::build` takes a `Starting` in place of the names, reads the
  secrets, and can end as `BuildEnd::Refused`. `BuildEnd::NotGranted` has the
  fields `permissions` and `secrets`. `Runs::refresh_secrets`,
  `Runs::stopped_by_restart`, `Runs::with_unlock_wait`, `UNLOCK_WAIT`,
  `Admission::before_builds`, `BeforeBuilds`, `Unapproved`,
  `SecretFailure::missing`, `SecretProblem::Changed`,
  `ProcessNote::CredentialsKept` and `spoken` are new.
- mxv takes starmap 0.4.11. After you dismiss the 1Password prompt or `op` says you are signed out, `mxv up` stops running `op` for that unit's other secrets in more cases.

### Fixed

- `mxv up` waits for a host process that already runs when no command has seen
  it ready, such as after a `SIGKILL` of the `mxv up` that started it, or
  after its keeper restarted it. Before, it reported the process as running
  and started what depends on it at once. A process that does not become
  ready in its timeout now fails `mxv up`, and keeps running. The failure
  says so, and names the `mxv down` that stops it together with the running
  units that depend on it. Containers do not change.
- The warning about a unit that a failed `mxv up` could not stop names the
  running units that depend on it in its `mxv down` too, because `mxv down`
  refuses to stop the unit without them.
- `mxv up` no longer calls the server of a service a oneshot when it misses
  its timeout, and names no signal when it does not know how a unit ended.
- The line that mxv teaches for entering a workspace is now `mxv cd NAME && cd
  "$(mxv cd NAME)"`. In sh, bash and zsh, the line that it taught before stayed
  in the current directory and succeeded when `mxv cd` failed, so the next
  command ran in the wrong directory. fish refuses `cd ""`, so the line failed
  there. `mxv cd` itself does not change.
  - The new line stands in `mxv cd --help`, the mxv skill, the README and the
    `AGENTS.md` that mxv writes into a workspace. The `AGENTS.md` of an existing
    workspace keeps the old line until `mxv add` writes the file again. `mxv
    archive` keeps that file as one that you edited, and `mxv restore` puts it
    back as it was.
  - The help and the skill say to join the next command with `&&` too.
  - The summary of `mxv cd` and the description of `mxv/cd/v1` say what the
    command prints, and show no shell line.
- The mxv skill tells an agent to find a workspace's services with `mxv status
  --json --fields checkout,name,state,ready,endpoints,log`. The skill's command
  had `--long` too, which mxv refuses beside `--fields` with `mxv::cli::usage`.
  `mxv skills install` updates an installed copy of the skill.
- The next step after `mxv::build::failed` says that mxv, and not the
  repository's build command, writes the line about processes that it stopped.
- An optional secret that no person approved stays unset, with a warning, also
  when another variable of its unit has the same reference and an approval. It
  received the value of that variable before.

## [0.17.0] - 2026-12-24

### Added

- `mxv schemas show mxv/manifest/v1` prints the JSON Schema of `mxv.toml`, and
  `mxv schemas show mxv/config/v1` that of the config file
  `$XDG_CONFIG_HOME/mxv/config.toml`. `mxv schemas list --all` lists both with
  the kind `file`. Each schema refuses the keys that mxv refuses, and the
  descriptions state the main rules of the values, which mxv alone checks.
  - `mxv::manifest::unknown_key`, and `mxv::config::invalid` for a key that is
    no setting, give that command as one more step, after the steps that they
    gave before.
  - The library has `ManifestFile`, the type of the schema of `mxv.toml`, and
    `file_schema`, which gives the schema of a file.

### Changed

- Eight refusals give their next step as a command in place of a sentence,
  so `--json` carries it as a step to run. The codes, exit codes and fields
  do not change. A script that reads the `text` of one of these hints reads
  `repair` and `call` in its place.
  - `mxv::workspace::dirty`, `mxv::workspace::ignored_files`,
    `mxv::checkout::unreachable_commits`, `mxv::checkout::locked`,
    `mxv::checkout::unpushed_commits` and `mxv::checkout::stashes` give an
    `after` step: what to repair first, then the refused command.
  - `mxv::workspace::worktree_kind` gives `mxv new <NAME> --repo
    <PATH|ORIGIN>`, and its message says to create the new workspace with
    every repository.
  - `mxv::task::ambiguous` gives one `mxv run` for each checkout that holds
    the task, the first as the recovery and the others as alternatives.
    Each keeps the words that the caller gave after the task's name.
    Before, it named only the first.
- The refusals of `mxv new`, `add`, `add --needed`, `needs`, `definition`,
  `clean --over-limit` and `repair`, and the failures of git, docker, ssh,
  records and templates, give their next steps in the same form. The codes,
  exit codes and fields do not change. A script that reads the `text` of one
  of these hints reads `kind`, and then `repair`, `call` or `run`.
  - These steps were refused when they ran, and now run.
    `mxv::manifest::needed` repeats the refused `mxv add` with
    `--manifest <FILE>`, where it left out `--repo`.
    `mxv::workspace::archive_unfinished` gives `mxv archive --workspace
    NAME`, where it gave `mxv archive NAME`. `mxv::needs::unreachable` and
    the `mxv::checkout::name_taken` of two providers name the workspace, so
    their `mxv add` also runs outside it.
    `mxv::checkout::incomplete` gives the origin as `--repo` for a
    checkout that was added from an origin, where it gave the directory of
    the origin's mirror. It gives `<PATH|ORIGIN>` when mxv knows no origin.
    When the workspace has one other checkout and a workspace manifest, the
    step has the `--manifest <FILE>` that `mxv add` then needs. When the
    person's repository is gone, the step says to put it back first.
  - The steps of `mxv::manifest::needed` and of `mxv add --needed` keep the
    `--no-clone`, `--manifest` and `--dry-run` that the caller gave.
  - `mxv::remove::in_use`, `mxv::repair::changed`,
    `mxv::repair::names_taken`, `mxv::checkout::incomplete`,
    `mxv::checkout::invalid_name` of a workspace's one checkout and
    `mxv::workspace::creating` give a command to run.
    `mxv::checkout::invalid_name` says in its message that mxv cannot
    rename the folder.
  - `mxv::mirror::fetch_failed`, `mxv::origin::no_default_branch` and
    `mxv::needs::unreachable` give the `git ls-remote` that shows the cause.
  - Where the refused command itself is the step, the failure gives `retry`,
    or `after` with what to repair first. `mxv::workspace::state_changed`,
    `mxv::grants::busy`, `mxv::mirror::locked` and, outside `mxv
    preflight`, `mxv::workspace::busy` give `retry`.
  - A failure with several repairs gives one step for each, and the first
    loses nothing.
  - `mxv::git::timed_out` gives `mxv list` in place of a forced removal of a
    workspace that it could not name. `mxv::phase::failed` gives `mxv status
    --workspace <WORKSPACE>`, which also runs outside the workspace.
- The refusals of `mxv archive`, `mxv restore` and `mxv remove --archived`
  give their next steps in the same form, and so does
  `mxv::remove::unfinished`. The codes, exit codes and fields do not change.
  - A command that can lose work comes after a step that loses nothing, says
    what goes, and is a `terminal` step for a person without `--yes`, also
    when the refused command had `--yes`; only its dry run is a step to run.
    Those are the commands with `--force`, `--from-origin`, `--archived` or
    `--delete-volumes`, a restore that only deletes an archive, `mxv clean`,
    `mxv remove`, `mxv repair --orphans`, and the `mxv repair NAME` that
    abandons an archive. Any other `mxv repair NAME` moves an archive aside
    or finishes it, and stays a step to run.
  - `mxv::archive::name_taken` gives the commands that free the name. For the
    finished archive of an older workspace they are `mxv remove --archived
    NAME`, with `--dry-run` first. It gave `mxv restore NAME`, which fails
    while another workspace has the name.
  - `mxv::archive::manifest_disposable` first says to move the paths out of
    the workspace and to run the archive again. It gave a dry run of `mxv
    clean`, which reports that it frees nothing while a unit or the caller's
    shell is in the workspace.
  - `mxv::archive::unkeepable` names in its message the paths that only a
    repository's `mxv.toml` declares disposable, because an archive with
    `--force` deletes them too. Its first step and the line of each item say
    what keeps the item. They name what drops it, such as `git merge
    --abort`, as a person's choice, with what goes.
  - `mxv::archive::unfinished` and `mxv::restore::unfinished` say when the
    repair abandons the archive, which deletes its pins and its copies of
    ignored files.
  - `mxv::archive::checkout_unusable` says what is wrong and what to put
    back. It names a command only where mxv has read that the command works:
    the `mxv add` that finishes a checkout, `git worktree unlock` while the
    worktree's directory is there, and `git worktree repair` for a worktree
    that its repository lists.
  - `mxv::archive::mirror_missing` and `mxv::restore::mirror_missing` first
    say to put the mirror back. The first then gives `mxv new <NAME> --repo`
    with the repository, or with the clone's origin, and `--no-sweep`.
  - `mxv::archive::pins_gone` and the unfinished refusals say to put a
    repository or a mirror back that is not there, before the repair moves
    the archive aside.
  - `mxv::restore::branch_moved` gives the branch another name, which keeps
    its commits. `mxv::restore::commit_missing` first gives the `git fetch`
    that brings the commit back, and `mxv::restore::ignored_damaged` the
    archive's tar to put back.
  - `mxv::archive::origin_refused` names the record's file, whose origin the
    person changes, before `mxv new`.
  - `mxv::archive::changed` gives a dry run, and then the command for a
    person, because the caller had answered about another state. After an
    archive without `--force` and `--delete-volumes`, which loses nothing, it
    gives the same command again.
  - A step that repeats the refused command with another flag keeps the
    caller's `--force`, `--from-origin`, `--delete-volumes` and `--dry-run`.
    The step after `mxv::archive::volumes_in_use` leaves out
    `--delete-volumes`.
  - `mxv::remove::unfinished` gives each command as a step, in order, where
    its message listed them. The first is `mxv repair --orphans --dry-run`,
    or, beside a finished archive, `mxv restore NAME --dry-run`. Beside a
    stopped archive whose pins are gone it is `mxv repair NAME`, where
    `mxv archive` failed.
- A removal, a clean or a repair that can lose work is a step for a person,
  as it is for an archive.
  - The refusals of `mxv remove` gave `mxv remove NAME` with `--force --yes`,
    `--delete-unmerged --yes` or `--delete-volumes --yes` as a command to
    run. Each is now a `terminal` step without `--yes`, after a step that
    keeps the work, and says everything that the removal deletes.
  - A failure of `mxv remove`, `archive`, `restore`, `repair`, `clean` or
    `reclaim --need disk` whose step repeats the command gives its dry run,
    and then the command for a person, when the caller gave a flag that can
    lose work or data, such as `--force`, `--delete-volumes`, `--disposable`,
    `--orphans` or `--archived`. That holds for a failure such as
    `mxv::workspace::busy` too. After `mxv::workspace::changed`,
    `mxv::workspace::state_changed`, or when another workspace has the name,
    it holds for each of these commands and for `sweep`, but not for an `mxv
    archive` or `mxv restore` without such a flag, whose step stays a
    `retry`. After `mxv::keychain::refused` the removal is a person's step.
    Any other failure gives the same command again, as a `retry`.
  - The `retry` of `mxv sweep`, `mxv new`, `mxv clean NAME`, `mxv clean --all`,
    `mxv reclaim --need disk` and `mxv repair NAME` says what the command
    deletes, such as the docker volumes of merged workspaces.
  - After another command held a lock, the `retry` of a command that says what
    it deletes or loses says to wait until the other command has finished.
  - The result of a finished removal names the login Keychain only when mxv
    deleted a secret from it. The dry run says `any secrets`.
  - The steps of a removal, its question and its dry run name what a removal
    deletes and no refusal lists: the secrets that mxv saved in the login
    Keychain, an edit of a file that git's index marks skip-worktree or
    assume-unchanged, and a stash entry or an ignored file inside a submodule.
    The steps also name the service data and the workspace manifest. The
    removal itself does not change.
  - After `mxv archive` without `--workspace`, a person's step names the
    workspace that holds the current directory.
  - A step that said to delete a file, a record, a branch or a directory says
    to move it away or to give it another name, as in
    `mxv::record::corrupt`, `mxv::branch::exists`, `mxv::file::unwritable`
    and `mxv::checkout::resume_blocked`.
  - `mxv::checkout::stashes` gives `git stash pop --index`, which also brings
    the staged version of a file back. It no longer names `git stash drop`, and
    `mxv::workspace::dirty` no longer says to delete the changes.
  - `mxv::checkout::locked` and `mxv::checkout::unreachable_commits` say to
    put the checkout's directory back when it is not there. They named a git
    command that fails without the directory, or that lets git forget the
    checkout.
  - The `mxv::workspace::ignored_files` of paths that only a repository's
    `mxv.toml` declares disposable first says to move them out. It gave an
    `mxv clean` that skips a workspace in use, the caller's own shell
    included.
  - `mxv::repository::not_found` after `mxv restore` says to put the
    repository back. It named `--repo`, which `mxv restore` does not have.
  - `mxv::repair::changed`, `mxv::restore::changed` and
    `mxv::repair::names_taken` give a command that only reads, and then the
    repair or the restore for a person.
  - `mxv::keychain::refused` leaves the removal to the person who unlocks
    the login keychain.
  - The `mxv new` of a step has `--no-sweep`, so it archives no merged
    workspace.
- The failures of `mxv up`, `restart`, `run`, `exec`, `preflight`, `grant`
  and `mxv proxy`, and of every manifest, give their next steps in the same
  form. The codes, exit codes and fields do not change.
  - Where the refused command itself is the step, it is a `retry`, so it
    keeps the workspace, the units, the task's words and `restart`. It was
    `mxv up` of one unit, or of the whole workspace.
  - What only a person can give is a `terminal` step that says what that
    person allows: a grant, a sign-in that no person approved, a value saved
    in the login Keychain, trust in the proxy's certificate authority and the
    forwarder that sudo installs. A script that
    reads `kind` `terminal` in the recovery of `mxv::permissions::not_granted`
    or a `needs_person` code reads `after`, and `terminal` in its `then`.
    The step after `mxv::secret::unavailable` was a command to run. It still
    is after the `sign_in` that a person approved.
  - The steps of `mxv::permissions::not_granted`, `mxv::secret::not_granted`
    and `mxv grant`, and the questions that they lead to, say that a grant
    covers every workspace of its repository. What a grant covers does not
    change.
  - A step that starts or stops units says that a container loses what it
    holds outside a named volume.
  - `mxv::permissions::not_granted` keeps the units that the caller named,
    and gives `mxv restart` after an `mxv restart`.
  - `mxv::process::exited` and `mxv::process::not_ready` first give `mxv
    logs --workspace NAME UNIT`. For a container they name no log, because
    mxv removes a container that did not start, and docker deletes its log.
  - `mxv::manifest::no_checkout` names the workspace, so its `mxv add` also
    runs outside it.
  - `mxv::manifest::provided_unknown` gives `mxv add --workspace NAME
    --needed` when several repositories are missing. It gave one `mxv add`
    for each.
  - `mxv::postgres::cluster_version`, `mxv::postgres::cluster_unreadable` and
    `mxv::mysql::data_unreadable` leave it to a person to move the data away
    or to remove the workspace. The messages of the first two no longer say to
    delete the directory.
  - `mxv::port::taken` of a port that the workspace's own unit holds says to
    make that unit listen on the port that it receives, and then stops it.
  - `mxv::build::timed_out` no longer says to run the build by hand.
  - `mxv::secret::unavailable` says to install the 1Password CLI when it is
    not on PATH.
  - `mxv::volume::renamed` gives the docker commands that copy the data, and
    leaves the deletion of the old volumes to a person.
  - `mxv::exec::sandboxed_terminal` no longer names a unit without a
    permissions table.
  - `mxv::proxy::port_denied` says to choose a port from 1024 up. It said to
    stop the process that holds the address.
  - A step that installs or stops a program for the proxy, or changes where
    it listens, is for a person. `mxv proxy start` alone stays a command to
    run.
  - `mxv proxy trust` with no running proxy fails with the same code, and
    gives `mxv proxy install`, which starts the proxy also when no workspace
    declares a route.
  - The steps of `mxv proxy install` and `mxv proxy trust` that install Caddy
    or fix its start end in the same command. They ended in `mxv proxy start`.
  - `mxv::proxy::start_failed` names the file that holds Caddy's output.
  - `mxv proxy check`, its failure, and the note of `mxv up` say that a line in
    /etc/hosts sends a host name to this machine for every program, and that
    the `mxv.toml` of a workspace chose the name.
  - `mxv::workspace::busy` of `mxv preflight` names the workspace.
- The messages, the questions, the steps and the results of mxv show a path, a
  branch, a folder, an origin, the values of a starmap bind, the name of a
  database object and each other value that mxv did not write itself in
  quotation marks. Each quotation mark, backslash, backtick, `$`, control
  character, character that no terminal shows, blank other than a space, and
  space after another space is escaped.
  - The text of git, docker, mise and Caddy stands in quotation marks too. A
    step that points at the text of git or docker says whose text it is. The
    step after a failed build or a unit that stopped says that the repository's
    own command wrote the output.
  - A message about a manifest starts with the file's path in quotation marks
    and the line, as in `"/work/app/mxv.toml":4:`. It was the path alone. The
    names of keys and units in it stay between backticks, and a name that mxv
    does not print is `(not quoted)`, as before.
  - A name, an id, a host or a number whose type allows only letters, digits
    and a few signs stands as it is.
  - The fields hold the values as they are; a field that holds a whole
    sentence, such as `message`, `reason`, `asks` and `differences`, has the
    quotation marks and the escapes too. A cell of a table holds the value.
- The question about permissions of `mxv up`, `restart` and `grant`, the question
  about secrets and the question of `mxv preflight` repeat their list in short
  before they ask.
  - The question about permissions names the units that would run outside the
    sandbox, and then the others. The question about secrets gives each reference
    and the unit that reads it, and names the units outside the sandbox first.
    The question of `mxv preflight` gives each secret and its check command, and
    says that a check runs outside the sandbox.
  - The question about permissions does so when a unit would run outside the
    sandbox. Without one, it ends with `Grant them?` as before.
  - A long reference or command shows its start, its end and its length there.
  - The lines fit the terminal's columns and rows. With more than ten entries, or
    when they do not fit, the question names the first few and says how many more
    the list holds. The line with the number of units, secrets or checks stands
    directly before the words that ask.
- A step names a command in words when one of its values holds a character that
  no terminal shows.
- phase: `in_quotes`, `each_in_quotes`, `printable` and
  `Growth::unsandboxed_apps` are new. `Growth::lines` and
  `Growth::sentences` show each write path in quotation marks.
- multiverse: `in_quotes` and `each_in_quotes` are new. `RemovalDone` and
  `ArchivedRemoval` have the new field `secrets`, the number of Keychain items
  that the removal deleted. `ArchiveRefusal::Unusable` holds its reason as an
  `UnusableReason`, which prints the text that the field held as a `String`.
  This breaks a caller that reads the field as a `String`. `Unkeepable` has
  the new field `manifest`, `Records` implements `Default`, and
  `path_is_free`, `Archives::copy_of`, `Archives::tar_of` and
  `Workspaces::repo_of_mirror` are new.
- The results of commands give their next steps as commands. Each command is
  rendered from mxv's command tree, so its form is `mxv archive --workspace
  NAME` where it was `mxv archive -w NAME`. The fields keep their names, types
  and meaning.
  - `mxv list` and `mxv list --archived` print a `Next:` step for each broken
    row on the page, and `--json` holds it in `next`. A command that can delete
    something comes after its dry run, and its step says that a person takes it
    and what goes. A step says to put a repository or a mirror that held the
    archive's pins back first when it is gone. For an archive that stopped
    before it deleted a checkout, the first step finishes the archive. The
    `repair` field stays, and names one of these commands.
  - `mxv list` without a workspace gives `mxv new <NAME> --repo <PATH|ORIGIN>
    --no-sweep` as a step. The step of `mxv show` or `mxv restore` stands only
    when a row that has no problem is on the page.
  - `mxv status` gives the steps of `mxv list` for its workspace when a record
    of it is broken, and `mxv up` after `mxv reclaim` stopped its units.
  - `mxv sweep` gives a step for each archive that failed after it deleted the
    directory, which finishes it, at most ten, and then `mxv list --archived`.
    The line about each other archived workspace names its `mxv restore NAME`,
    as before. It is no step, because it would undo the sweep.
  - `mxv proxy status`, `start` and `stop` give `mxv proxy start` as a step when
    routes exist and the proxy does not run. The line about an authority that
    this machine does not trust says what a person allows, and names `mxv proxy
    install` when the proxy does not run, because `mxv proxy trust` needs one
    that does.
  - No result names a command with `--yes` that can lose work. The dry run of
    `mxv remove` named `mxv remove NAME --delete-unmerged --yes`, and a removal
    that kept a branch named `git branch -D`. Each is a person's now, with what
    goes, and the dry run keeps the caller's `--delete-volumes`. The removal
    first names the `git log` that shows the commits. So is the command that
    deletes an archive that `mxv repair` moved aside.
  - For a path that only a repository's `mxv.toml` declares disposable, `mxv
    clean` and `mxv reclaim` name `mxv clean NAME --dry-run --long`, which lists
    the path, and leave `mxv clean NAME`, which names it again and asks, to a
    person.
  - `mxv clean --all` names each broken record that it leaves, and `mxv list`
    and `mxv list --archived`, which give the steps. It named the repairs. Its
    note stands on several lines, where it printed `\n` between them.
  - A workspace whose archive refuses in `mxv clean` names the dry run of the
    archive. It named the archive itself.
  - `mxv archive` of an archived workspace whose restore had stopped says what
    the next restore first deletes.
  - `mxv remove` of a workspace whose stopped archive lost its pins names `mxv
    repair NAME`. It named an `mxv archive` that refuses.
  - The note of `mxv definition` keeps the caller's `--repo`, `--unit` and
    `--mode`.
  - The warnings of `mxv up` about the proxy leave what installs, stops or moves
    something to a person, with the `mxv proxy start` after it, and say what an
    `mxv restart` of another workspace loses.
- mxv builds on crumbkit 0.7.1.

## [0.16.0] - 2026-12-23

### Breaking

- Before you upgrade, if you set `CRUMBKIT_USAGE_LOG=off` to keep mxv's
  usage log off, set `MXV_USAGE_LOG=off` as well. mxv now reads only
  `MXV_USAGE_LOG`, with the same values as before: `off`, or any
  non-empty value other than `1`, `on`, `true` or `yes`, in any letter
  case, turns the log off, and an empty value leaves it on. With only
  `CRUMBKIT_USAGE_LOG=off` set, the upgraded mxv writes its log again.

### Added

- `mxv self runs export` prints the records of mxv's usage log, oldest
  first, so mxv now mounts all four commands that read the log: `self
  usage`, `self runs list`, `self runs export` and `self figures list`.
  The help of `mxv self usage` names the log's file and `MXV_USAGE_LOG`.
- A checkout's `depends_on` and `permissions.connect` may name a unit of
  another checkout of the workspace as `<checkout>/<unit>`, where the
  checkout is its folder, such as `depends_on = ["auth/api"]`. The process
  starts after that unit is ready, and `connect` lets a sandboxed process
  reach it. A folder that the workspace manifest marks as deployed adds
  neither. A folder that the workspace has no checkout of fails `mxv up`
  with the new code `mxv::manifest::no_checkout`, whose recovery is the
  `mxv add` of that folder. Before, a checkout's file could name only its
  own units there.
- `oneshot = true` makes the process run to completion: `mxv up` starts
  it once its `depends_on` are ready, it counts as ready when it exits
  with status 0, and the units that depend on it start after that. `mxv
  up` runs it again when its plan changes or a unit it depends on has
  started since, so write it so a second run changes nothing. It must
  exit within 60 seconds, the fixed readiness timeout of a process
  without a `ready` table; past that, `mxv up` stops it and fails with
  `mxv::process::not_ready`. A seed job that needs another checkout's
  service is the case it is for.
- `mxv up` puts a note beside a sandboxed process whose starmap file binds
  a unit of another checkout that its `connect` omits, because the
  sandbox refuses its calls to that unit.
- `mxv up` takes the service units that `mxv status` lists, such as
  `mxv-postgres` and `mxv-provision`, and the key of a `[service.<name>]`
  table. Any such name starts every backend of the manifest and then
  `mxv-provision`, and no process or container, so it asks no permission
  or secret question and needs no checkout of a repository that a process
  needs. Before, `mxv up` refused these names with
  `mxv::process::not_found`. A process or container of the same name still
  wins.
- mxv-phase exports `exit_status`, which gives the standard library's
  `ExitStatus` for a crumbkit-process `Status`, and `LogRequest` has a
  public `cancel` field, which stops a read of a log once it is set. Two
  `Cancel` values are equal when they are clones of one flag.

### Changed

- When the only thing that stops `mxv remove NAME --yes` or `mxv archive
  -w NAME --yes` is a path that only a repository's own `mxv.toml`
  declares disposable, the refusal still lists those paths, and its first
  step is now `mxv clean NAME --disposable --idle 0s --dry-run`, which
  shows what the clean would free and deletes nothing. Its next step is
  `mxv clean NAME --disposable --idle 0s --yes`, which deletes the
  workspace's disposable set, those paths with it, and no file outside
  that set. The prompt and `--force` steps follow as
  alternatives. The code and message of each refusal do not change, and
  `--json` carries the steps as `run`, `after` and `terminal` steps in
  place of a `hint`.
- A grant of a workspace with several checkouts now names each
  checkout's folder beside its repository, so a workspace of the same
  repositories under other folders has its own grant and asks at `mxv
  up`. Workspaces with several checkouts ask once more after this
  upgrade, and `mxv revoke` also removes the grant they had before. A
  grant of one checkout is unchanged.
- Each entry of a grant of a workspace with several checkouts, and each
  entry of its secret grant, now names the checkout of its app in `from`:
  `{"checkout": "<source>"}`, the source directory of the checkout whose
  `mxv.toml` declares the unit, or `"workspace"` for a unit of the
  workspace manifest. A
  grant of one checkout names no checkout in its entries, as before. In
  mxv-phase, `Grants::growth` takes a `GrantRequest` for each app, and
  `SecretGrants::missing` and `Phase::grant_secrets` take a
  `SecretRequest`, each of which names the app's `GrantPlace` or none.
- mxv takes crumbkit 0.6.17 and adopts its standard's usage-log rules,
  KIT-8, KIT-USE-1 and KIT-USE-2, and multiverse follows the Rust
  standards at the commit that withdraws CLI-2 to CLI-7, whose rules
  crumbkit's standard now holds.
- mxv checks an origin that reads as a path. When a component of the path
  has the form `user:password@host`, such as
  `//someone:password@example.com/acme/app` or `//:token@example.com/acme/app`,
  `mxv new`, `mxv add` and `mxv restore` refuse it as an origin that holds a
  user name or a password. A need and a deployed table take no path, and
  refuse it as a text that is not a repository origin. A path such as
  `/srv/a@b/app` reads as a path.
- `mxv logs` of a container runs `docker logs` in a process group of its
  own. When mxv stops it, because the reader stopped, docker printed
  nothing for the idle time or a signal reached mxv, it ends every process
  that `docker logs` started, such as the child of a `docker` wrapper
  script that does not exec. Before, that child ran on. Ctrl-C, `SIGHUP`,
  `SIGQUIT` or `SIGTERM` during `mxv logs` stops the read, and mxv ends as
  the signal ends it, as before. While the reader, such as a pager, pauses,
  mxv holds at most 16 MiB of the log and docker waits, and the end of the
  log still arrives when the reader resumes after docker exits.
- The check for commits that only a detached `HEAD` holds runs `git log`
  and `git patch-id` in process groups of their own, and at the deadline it
  ends every process that either started.
- Ctrl-C at the password prompt of `caddy trust`, during `mxv proxy trust`
  or `mxv proxy install`, reaches caddy alone. mxv then reports that
  `caddy trust` failed. Before, mxv ended with caddy. mxv's tests use a
  stand-in for caddy, so a real password prompt is untested.
- Ctrl-C, `SIGHUP`, `SIGQUIT` or `SIGTERM` while `mxv up` or `mxv restart`
  waits for a process to be ready stops the processes that the command
  started, and mxv exits with 128 plus the signal. Before, mxv ended and
  left them running. A second signal during that stop ends mxv at once.
- `SIGTERM` during a build of `mxv up` or `mxv restart` ends the build's
  process group, and mxv exits with 143. Before, the build ran on after
  mxv ended.
- A run started with `SIGINT` ignored no longer has its builds cancelled by
  `SIGINT`.
- `SIGTERM` to `mxv exec` alone stops the command, and mxv ends as
  `SIGTERM` ends it once the command has ended. Before, the command ran on.
- When `mxv up` fails and cannot stop a unit that it started, it prints a
  warning that names the unit, phase's reason and the `mxv down` command
  that stops it.
- multiverse and mxv-phase hold the secrets they pass to a process or a
  container in secrecy types, which overwrite each value with zeros when it
  drops. `Redacted` implements secrecy's `ExposeSecret<str>` in place of
  its crate-private `reveal`.
- multiverse's compliance report judges BASE-5, BASE-21, BASE-24, BASE-50,
  DUR-1 and DUR-4 of the Rust standards by the result of the `lane` job, and
  records an opt-out of PROC-1 with its reason. A failing `lane` on main now
  marks these rules failing.
- mxv-phase syncs its state directory after it creates the digest key file,
  so a new key survives a power loss. A directory that cannot be synced
  fails the creation.
- dynoxide-rs is now 5.0.1, the library of Dynoxide 1.9.1, in place of
  4.1.1 (Dynoxide 1.8.1). A workspace's `dynamodb` service answers four
  requests differently:
  - CreateTable with neither `BillingMode` nor `ProvisionedThroughput`
    fails with `ValidationException` and creates no table. Before, it made
    a provisioned table with no throughput. mxv's own provisioning sends
    `PAY_PER_REQUEST` and is unaffected, but an app that creates its own
    tables must set `BillingMode` or give a `ProvisionedThroughput`.
  - Table names and index names that differ only in case are kept apart,
    as DynamoDB keeps them. Before, CreateTable `users` beside `Users` was
    refused. A Query must name an index in its exact case.
  - `if_not_exists` with a `list_append` as its fallback, such as
    `SET c = if_not_exists(c, list_append(:a, :b))`, is refused. Before, it
    was accepted.
  - A request with an `Origin` header whose host is not `localhost`,
    `127.0.0.1` or `[::1]` gets `403`. AWS SDKs and the AWS CLI send no
    `Origin` and are unaffected. A web page served from another host can no
    longer call the service.
- `mxv up` refuses a manifest in which two MySQL accounts would get the same
  name because mxv shortens names longer than 32 bytes. Before, two logins
  that should be separate shared one account and one password.
- The clones that mxv makes set git's `maintenance.auto` to false, so git
  starts no background maintenance in them after a commit, fetch, merge or
  pull. Before, that maintenance could make `mxv remove` straight after a
  commit refuse with `mxv::remove::in_use`. `mxv archive` no longer names
  this setting as configuration that exists only in the clone.
- mxv's sandbox uses nono 0.83 in place of 0.82.

### Old mirror folders and archive records

If you ever gave mxv an origin that holds a password, check mxv's mirror
folder, `$XDG_DATA_HOME/mxv/mirrors` (`~/.local/share/mxv/mirrors` when
`XDG_DATA_HOME` is unset), and your archive records, which `mxv list
--archived` lists and which are kept in `$XDG_STATE_HOME/mxv/archives`
(`~/.local/state/mxv/archives` when `XDG_STATE_HOME` is unset), for that
origin, and change the password. Remove such an archive with `mxv remove
--archived NAME`. Remove such a mirror folder by hand only after you have
removed every workspace and archive that uses it, because their clones
borrow objects from it. mxv does not remove them for you.

## [0.15.0] - 2026-12-21

### Added

- `mxv proxy forward install` gives each route's name no port on a Mac,
  such as `https://web.reading-list.mxv.localhost`. It runs the new helper
  `mxv-forward` as root once through sudo, which installs four launchd jobs
  that listen on 127.0.0.1 and ::1 at ports 80 and 443 and pass each
  connection, as the person, to Caddy's sockets. `mxv proxy forward remove`
  takes it away. `mxv proxy check` has a `forward` row on macOS. The release
  archives hold `mxv-forward` beside `mxv`.

### Changed

- On macOS the proxy's default addresses are `127.0.0.1:8080` and
  `127.0.0.1:8443`, because macOS lets only root listen below port 1024 on a
  loopback address. URLs carry port 8443 there until the forwarder is
  installed. Linux keeps 80 and 443.
- `mxv proxy check` says that an address is free when Caddy runs with no
  route, because Caddy then listens on neither address. On a Mac it no
  longer advises stopping the program that holds port 80 or 443.

## [0.14.0] - 2026-12-20

### Added

- A `postgres` service takes `createdb = true`, which lets its owner role
  create databases in the workspace's cluster, so an app whose test suite
  creates its own databases can run it. It is off by default.

## [0.13.0] - 2026-12-19

### Added

- `mxv add --needed` adds each repository that a required need of the
  workspace's checkouts names and the workspace lacks, and follows the
  needs of each one added. `--dry-run` lists them first and adds nothing.
- `mxv needs -w NAME` says which checkout meets each need of a workspace
  and the URL that each variable bound to the need receives.
- `mxv status --long` adds the columns `checkout` and `endpoints`, which
  give each unit's checkout and each of its ports' address, URL and route
  URL, with an smtp service's inbox page and an ses service's outbox.
- The release attests each mxv archive it publishes, so
  `gh attestation verify <archive> -R crumbkit/multiverse` passes on the
  archives of this release and later ones. Earlier releases have no
  attestation.

### Changed

- mxv: suggested git, docker, board and mxv commands quote each value,
  so a name with a space or a quote pastes as one word. A value that
  holds a backtick, a line feed or another control character leaves the
  command out of the hint. An origin that holds a backtick is refused, as
  no hosted repository's name holds one. The message of a failed `board mount update`
  names neither the board nor the mount, which the warning of `mxv sweep`
  names in the command that runs it again.
- In the multiverse library, `RepoUrlError` gains the variant `Character`,
  which `RepoOrigin::parse` returns for an origin that holds a backtick,
  and `mxv new --repo` and `mxv add --repo` refuse such a URL in its own
  words.
- mxv: the results of `mxv remove`, `mxv archive`, `mxv restore` and
  `mxv repair`, the `warning:` lines, the `info:` lines of `mxv run` and
  `mxv add --needed`, and the questions print a control character, a
  format character or a line separator in a file name, branch, origin or
  path as its escape, such as `\u{a}`, so each name stays on its own
  line. `--json` keeps each name as it is.
- mxv asks the questions of `mxv up`, `mxv restart`, `mxv grant`,
  `mxv preflight`, `mxv proxy install` and `mxv proxy trust` only when a
  person can answer them, meaning at a terminal with no coding agent running
  mxv, as `mxv remove` already did, so an agent in a
  terminal pane gets the refusal a script gets instead of a question it
  cannot answer.
- `mxv exec` and `mxv run` now tell the command when a coding agent is running
  mxv. They pass the agent's id as `AI_AGENT`, for example
  `AI_AGENT=claude-code`. If that command runs mxv again, the inner mxv knows
  that an agent is running it and does not ask questions that only a person
  may answer. Before, an `mxv up` or `mxv grant` inside the command could ask
  the agent to grant permissions. Other tools that read `AI_AGENT` may change
  their output or stop prompting too. If the manifest sets `AI_AGENT` for the
  command, the command gets that value instead. When mxv detects no agent, it
  does not add `AI_AGENT`. In the library, `Exec::run` and `PreparedTask::run`
  take an `Option<AgentMarker>`.
- The failure code `mxv::proxy::trust_needs_terminal` is renamed
  `mxv::proxy::trust_needs_person`. `mxv proxy trust` and
  `mxv proxy install` return it whenever no person can answer the trust
  question, including when a coding agent runs them at a terminal.
  A script that matches on the old code must match on the new one.
- A workspace clone of a repository whose origin holds sign-in details,
  which may be a user name, a password or a token, no longer copies them
  into the clone's `.git/config`, except an SSH user name. `mxv new` and
  `mxv add` say when they left sign-in details out.
- `mxv new --repo`, a need's `repo` and a deployed table's `repo` accept an
  SSH user name with an encoded character when it decodes to letters, digits
  or `@._+-`, such as `first.last%40example.com`. A URL's host must hold
  only ASCII letters, digits or `._+-`, or be an IPv6 address in brackets.
- mxv refuses a repository's own origin that is a `git://` URL with a user
  name or a password, because git reads them as a part of the host's name.
- When git cannot fetch from an origin, mxv's error gives the host and the
  cause in mxv's own words. `git ls-remote <ORIGIN>` shows git's own words.
- `mxv sweep` and the sweep before `mxv new` say that mxv could not check
  whether a branch merged, and why, when `gh` is missing, fails, times out
  or prints a list that mxv cannot read. Before, they said the branch was
  not merged. `PullRequests::merged` returns `PullRequestAnswer` in place of
  `bool`.
- `mxv new` and `mxv sweep` name each workspace that the sweep archived, the
  space it freed and the `mxv restore` command that brings it back. Before,
  `mxv new` printed only the total.
- `mxv up` and the log of `mxv-provision` name each MySQL account that
  stays locked because it defines a view, trigger, routine or event, with
  those objects.
- mxv.toml refuses a process, task, build or secret check whose first word
  is empty when the manifest is read, where a process's empty program used
  to fail only when `mxv up` started it. A refused task name or `env` value
  now says which rule it breaks.
- `Process::argv` is a `Command`. `Command::new` returns
  `Result<Command, BadCommand>` and `TaskName::new` returns
  `Result<TaskName, BadName>`, in place of `Option`. mxv-phase adds
  `check_unit_name` and refuses a host process whose program is empty with
  `ProcessProblem::EmptyProgram`.
- In its questions, and in the refusals that list a repository's paths
  or branches, mxv writes each invisible formatting character as a code,
  such as `\u{200b}` for a zero-width space. A name that holds one
  therefore no longer looks like the same name without it. Names that
  need such a character, such as some Persian words and joined emoji,
  show the code too.

### Fixed

- The fetch of the merged check of `mxv sweep`, and of the sweep that
  `mxv new` runs first, uses the proxy that your own git config names for
  origin, or else the proxy of the `https_proxy`, `http_proxy` or
  `all_proxy` variable that git reads for origin, when the workspace
  clone's own `.git/config` names a proxy (`remote.origin.proxy`,
  `http.proxy` or `http.<url>.proxy`) or when mxv cannot read that
  config, so the host that mxv's message names is the host that git
  contacted. mxv chooses that proxy by the URL that git fetches origin
  from, after your `url.<base>.insteadOf` rewrites. In a checkout that
  an older mxv made as a git worktree, a proxy in your own repository's
  `.git/config` stays in place. When mxv can read neither that config
  nor your own, cannot tell which of your proxies git would use for
  origin, or fails to read a proxy variable or to match origin's URL,
  the fetch does not run and mxv says it could not read git's settings.
  The rest of the clone's config and its hooks apply to mxv's git
  commands in the clone, including that fetch under `mxv sweep
  --dry-run`, as they apply to every git command there. A failed fetch
  through a proxy names the proxy, with no user name or password, as the
  host that git could not reach. A fetch that `no_proxy` or `NO_PROXY`
  sends past the proxy names origin's host.
- `mxv up` and `mxv restart` no longer print a 1Password reference that a
  workspace manifest chose when starmap rejects it. The failure names the
  manifest and starmap's problem codes, and ends "check the manifest's
  secret references". A failure to replace a starmap file's binds with the
  manifest's secret sources also names only the codes, and ends "check the
  manifest's secret sources and the starmap binds". mxv takes starmap
  0.4.6.
- `mxv logs` prints the log of a unit in mxv's run record even when the
  workspace's manifest, such as its `mxv.toml`, cannot be read or does
  not parse. It warns on standard error that the manifest cannot be
  used. Before, it failed and printed no log lines. The record holds
  each unit that `mxv up` started until mxv stops it or cleans up after
  it, for example when `mxv down` runs or when a failed `mxv up` stops
  the units it had started. A unit that ends by itself stays in the
  record until then. For a unit that is not in the record, `mxv logs`
  still fails with the manifest's error, such as
  `mxv::manifest::invalid`, because the manifest may declare the unit.

## [0.12.0] - 2026-12-15

### Added

- `mxv clean --all` runs the whole spring clean in three passes. It first
  finishes each archive that stopped partway, as `mxv archive -w NAME`
  does, and deletes the run files and phase run records that no record
  names. It then deletes the disposable directories of idle workspaces, as
  before. Last it archives each merged workspace as `mxv sweep` does, and
  each workspace idle for longer than the new config key `archive_idle`
  (14 days by default), keeping its docker volumes. It never archives a
  pinned workspace. A script that runs `mxv clean --all --yes` now archives
  idle and merged workspaces; `archive_idle = "0"` turns the idle half off,
  `mxv pin` keeps one workspace, and `mxv restore NAME` brings an archive
  back. `mxv clean NAME...` runs the last two passes, `--over-limit` runs
  only the disposable pass, and `--dry-run` lists every pass's rows.
  `mxv reclaim --need disk` runs the repair pass, the disposable pass and
  the idle half of the archive pass, stops once the need is met, and skips
  the merged check, which needs the network.
- `mxv skills install` also installs a `spring-clean` skill, which tells an
  agent when to clean, to run a dry run before `--yes`, that deleting an
  archive or orphan data needs the person's request, and how to report.
  The skills now live in crates/mxv/skills/.

- A `mysql` service kind runs the host's MySQL 9.7 or later as the host
  app `mxv-mysql`, one server for each workspace with its data in the
  workspace's service data. Each service gets a database, and each process
  that needs it gets its own account, which can reach that database alone,
  in `{url}` and `{database}`. A service of a checkout's own `mxv.toml` has
  the database `<prefix>-<service>` from the first `up`, so `mxv add`
  renames none. An account whose need goes is locked, disconnected and
  dropped before anything is created, and stays locked while it defines a
  view, trigger, routine or event. `mxv-provision` reaches the server only
  over its socket, whatever `~/.mylogin.cnf` or a `MYSQL_*` variable says.
  A MariaDB `mysqld` fails with `mxv::service::binary_wrong_server`, a
  socket path over 103 bytes with `mxv::mysql::socket_path`, and a data
  directory that cannot be listed with `mxv::mysql::data_unreadable`.
- `mxv definition` prints one checkout's service definition from its
  mxv.toml and its processes' starmap files: the service's origin key and
  commit, each service with its kind, such as `mxv/postgres@1`, each need of
  another repository, each socket, each process and container addressed
  `<origin key>#<unit>` with its variables and what feeds each one, the
  tasks, and a digest of the definition that a new commit or a moved
  warning keeps. `--unit NAME` prints only the named units and the needs
  they use, and `--json` prints the document `mxv/definition/v1`.
  `--mode local|production`, which defaults to production, picks the
  starmap mode whose unset rule decides whether each variable is
  required, and the definition names its mode. It
  prints no variable's value, secret reference or `[secrets.*]` table, and
  prints commands, images and log patterns as mxv.toml writes them. It
  fails with `mxv::definition::not_a_checkout`, `mxv::definition::no_origin`,
  `mxv::definition::unknown_unit` or `mxv::definition::incomplete` before it
  prints anything.
- A postgres service's `env` may use `{database}`, which is the name of
  the service's database.
- `mxv grant --list` lists each repository whose units wait for a person's
  grant, once, with its workspaces and what each unit asks for, and writes
  nothing. `mxv grant --all`, or `mxv grant` with workspace names, asks a
  person at a terminal one question about all of them, and a yes writes each
  repository's grant with what the question printed. Without a terminal it
  fails with `mxv::permissions::not_granted` and writes nothing. The
  refusal of `mxv up` and `mxv restart` now also names `mxv grant --list`.
- `mxv revoke WORKSPACE` removes the permission grant and the secret grant
  of the workspace's current set of checkouts after a question that `--yes`
  answers, and asks nothing when there is no grant to remove. Units that
  run keep running, and the next `mxv up` asks again.
- The permission questions of `mxv up`, `mxv restart` and `mxv grant` print
  control characters in a repository's folder name, its paths and a skip
  reason as escapes, such as `\u{1b}`.

- A `[service.<name>]` of `kind = "ses"` is a local SES. It declares no
  resources, and a process that needs it receives
  `AWS_ENDPOINT_URL_SES` and `AWS_ENDPOINT_URL_SESV2`, both on the
  `mxv-aws` port. Rustack 0.12.2 serves only SES's first API, and
  `GET /_aws/ses` on that port lists the messages sent. A program must use
  that API's calls, such as `VerifyEmailIdentity`, `SendEmail` and
  `SendRawEmail`, with this kind until Rustack implements SESv2. Each
  SESv2 request fails with HTTP status 500 and an `InternalError` whose
  message is `Operation SES v2 is not yet implemented`.
- A `[secrets.<NAME>]` table may name a `source`, which gives a host
  process the variable NAME from a credential the person already has:
  `github-login` reads `gh auth token --hostname <host>` (`host` defaults
  to `github.com`), `aws-profile` reads one field of
  `aws configure export-credentials --profile <profile>`, and `env` reads
  a variable of the environment mxv runs in (`variable` defaults to NAME).
  `AWS_ACCESS_KEY_ID`, `AWS_SECRET_ACCESS_KEY` and `AWS_SESSION_TOKEN`
  take their field by name, and any other variable names one with
  `field`. A source table needs no `check` or `sign_in`. A checkout's
  table applies to its own units, the workspace manifest's to every unit,
  and the table's source replaces the starmap file's bind. Each read
  needs a person's grant for the unit, variable, store and reference, as
  a 1Password reference does. `mxv preflight` runs each source's own
  check, `gh auth status` or `aws sts get-caller-identity`, without an
  approval, and a source that cannot be read fails only its unit with
  `mxv::secret::unavailable` and a hint that names the sign-in.
- multiverse publishes a compliance report. `standards.toml` adopts the
  Rust standards and, in `crumbkit-standards.toml`, the rules of
  crumbkit's standard for the crumbkit crates multiverse uses. CI's `lane`
  job judges KIT-2, KIT-4, KIT-5, KIT-6, KIT-7, KIT-DUR-1, KIT-DUR-2 and
  KIT-PROC-1 and its `multiverse` job judges KIT-SKILL-1, through
  `scripts/compliance-results.sh`, and a review in `standards.toml` judges
  KIT-1 and KIT-3. Both jobs now also run on the daily schedule, and the
  `multiverse` job checks the embedded skill's command lines.

### Security

- mxv-phase now builds on nono 0.82.0, whose macOS profile lets a
  sandboxed process exec a program only inside a path it may read, as
  Landlock already did on Linux. `exec` grants read of the one program
  that its command names, and of nothing else in that program's
  directory, so a program outside the app's paths still starts, now on
  Linux too. `exec` refuses a program inside a protected or denied path,
  or reached through a symbolic link inside one, with
  `phase::exec::unstartable` before anything starts, and grants nothing
  for a program reached through a link inside a path the app may write.
  The launcher runs the granted file itself, keeping the given name as
  the program's first argument, and refuses to start it when the named
  program no longer resolves to that file, so a link changed after the
  grant cannot make it run another file with the grant. A keeper's own
  absolute program is checked and runs the same way: `up` refuses a
  keeper whose program is reached through a link inside a protected or
  denied path with `phase::keeper::unstartable`, and grants nothing for
  one reached through a link inside a path the app may write, such as the
  interpreter link of a writable `.venv`, which then starts only when the
  link's target lies inside the app's paths. A program that a sandboxed process
  starts itself, such as one that a script runs, must now lie inside the
  app's paths on macOS as on Linux. phase's own Seatbelt rules deny exec
  and executable mapping wherever they deny reading a file's contents.
- dynoxide-rs is now 4.1.1, the library of Dynoxide 1.8.1, and clap,
  toml, regex, reflink-copy and crumbkit-durable take their latest patch
  releases.
- mxv never prints, logs or writes a value that a source table reads. It
  runs `gh` and `aws` with standard input closed, standard error
  discarded and at most 64 KiB of standard output held in memory, within
  the unit's 20 seconds, and quotes nothing they print. The manifest
  check refuses an `env` source that names `PATH`, `HOME`, or a variable
  whose name starts with `OP_` or `MXV_`, and a `host` or `profile` that
  is not plain text, so neither can become another argument. mxv runs
  `gh` and `aws` only from an absolute directory of `PATH`, as an
  executable file, so a relative or empty `PATH` entry cannot make it run
  a repository's own `bin/gh`. An AWS grant names the profile and the
  field, so a changed field asks again. `mxv preflight` and the
  announcement of `mxv new`, `mxv restore` and `mxv up` run `gh auth
  status` and `aws sts get-caller-identity` without a grant, because
  they give mxv no value; they still run a profile's `credential_process`
  and its prompts for any profile a manifest names, and each host and
  profile adds up to 20 seconds when its program hangs.
- A `github-login` source reads only the login that `gh auth login`
  stored. mxv runs `gh auth token` and `gh auth status` without
  `GH_TOKEN`, `GITHUB_TOKEN`, `GH_ENTERPRISE_TOKEN` and
  `GITHUB_ENTERPRISE_TOKEN`, so a repository that names a host of its own
  never receives an enterprise token that the shell exports. To pass a
  token from the environment, use an `env` source.
- mxv runs `gh` and `aws`, and its checks of them, in `/` with `PATH`
  reduced to its absolute directories, so a helper they start by name is
  not found in a repository. A relative `AWS_CONFIG_FILE`,
  `AWS_SHARED_CREDENTIALS_FILE` or `GH_CONFIG_DIR` now resolves against
  `/`, and a `PATH` entry that is not absolute, such as an unexpanded
  `~/bin`, is dropped for them.
- mxv no longer runs `op` by bare name. It runs the `op` of the first
  absolute directory of `PATH` that holds one, so an `op` that only a
  relative `PATH` entry holds is not found.
- `mxv sweep`, and the sweep that `mxv new` runs first, run the `gh` of the
  first absolute directory of `PATH` that holds one, with `PATH` reduced to
  its absolute directories, so a checkout's own `bin/gh` never runs.
- The secret question of `mxv up` and `mxv restart` prints control
  characters in a repository's folder name, its paths and its files as
  escapes, such as `\u{1b}`, as the permission questions do.
- For a GitHub host other than github.com, the sign-in line of
  `mxv preflight` names the `mxv.toml` that chose the host, and its
  summary says that a repository chose it.

- When a process loses a need for a postgres service, `up` now also
  revokes CONNECT and TEMPORARY that its role holds directly on that
  database, with every grant passed on from it, and ends every open
  session of that role, in every database, and each open session of a
  role in a database that the needs no longer pair it with. Before, a
  role that had granted itself CONNECT while it was a member of the
  database's owner kept reaching the database, and an open session kept
  running, even one that had taken the owner's role with `SET ROLE` and
  could grant the access back. `up` takes this access away in one
  transaction before it creates or grants anything, so a statement that
  fails cannot leave part of it in place. It first ends each session
  that holds or waits for a lock of a database's or a role's row, and
  makes the first change of each such row before a new session can lock
  it. When a session still takes such a row first, `up` reads the
  sessions afresh, ends them and tries again, up to 20 times, and it also
  tries again when a session commits a change of a row it waited for.
  The provisioning session fails a statement after 30 seconds, a lock
  wait after 5 seconds and temporary files over 64 MB. Ending a session
  that has already exited no longer logs a warning.
- `up` also ends every session that is still starting when it lists the
  sessions to end. Before PostgreSQL 18 such a session is missing from
  `pg_stat_activity`, so a login of a role that lost a need, which had
  passed its CONNECT check before the revocation and was slow to start,
  could finish into the lost database as its owner after `up` succeeded.
- After each commit `up` signals every session it ends before it waits
  for any, and waits for them together for at most 5 seconds. Before,
  it waited up to 5 seconds for each in turn, so sessions that were slow
  to exit made `up` fail after the revocation, before it had ended the
  sessions after them. When sessions are still running after the last
  wait, `up` logs one warning in the log of `mxv-provision` that names
  how many, and keeps their roles for the next provisioning run to end
  again.
- Each provisioning run also revokes every CONNECT and TEMPORARY on a
  database that a role other than its owner granted, and every grant
  option. A grant that a process passed on to another role, or to
  PUBLIC, therefore lasts until the next provisioning run, even while
  the process keeps its need, and provisioning runs only when the
  databases or roles change. A cycle of such grants, or a grant whose
  grantor has since lost its own grant option, is revoked too and no
  longer stops the run.
- A database that `up` creates refuses connections until PUBLIC has lost
  the CONNECT that PostgreSQL gives it by default.
- No process or task role can connect to the maintenance database
  `postgres` or to `template1` any more: `up` revokes PUBLIC's CONNECT
  and TEMPORARY on every database of the cluster. Only `mxv-provision`,
  as the superuser, connects there.
- The provisioning session looks up functions, operators and types only
  in PostgreSQL's own schema, and refuses to write to its table of lost
  roles when a role other than the superuser owns that table, so an
  object that a role created in the `public` schema of `postgres` does
  not run as the superuser.
- Setting up a database's owner and access runs again when a session
  commits a change of the database's row meanwhile, so that no longer
  fails `up`.
- Known limit: code that a process created while it had a database need,
  such as a `SECURITY DEFINER` function or a trigger, can grant its role
  the access back after `up` removes the need. SECURITY.md describes the
  limit.
- Known limit: the roles of two or more processes that act together, at
  least one of them keeping a need, can still take a catalog row in the
  moment before each of the 20 tries changes it. When they win all 20,
  `up` fails and the role that lost the need keeps its access until a
  run succeeds. Such an attack won in a quarter to two thirds of test runs
  against PostgreSQL 15 and 18. They can also hold their database's row or a role's row to make
  `up` fail after the revocation has committed. SECURITY.md describes
  the limit.

### Changed

- mxv refuses a variable whose name starts with `LD_` or `DYLD_`, on every
  platform and for processes, tasks and containers alike. A manifest that
  sets one in `env`, `ports` or the `env` of a service that a process
  needs fails to load, a starmap file that declares one fails before
  anything starts, and so does a resolved environment that holds one.
  Remove the variable, or set it inside the command that the process runs
  or in the container's image. `mxv down` still stops the units of a
  workspace whose manifest no longer loads.
- multiverse takes crumbkit 0.6.5.
- Breaking: in a workspace with several checkouts, a postgres service
  that a checkout's own `mxv.toml` declares is named `<prefix>-<service>`,
  like the checkout's units, so the service `db` of the checkout `api`
  has the database `api-db`, and `{url}`, `PGDATABASE` and the `services`
  keys of `mxv show --json` name it. An app that names its database
  should read `{database}` or `PGDATABASE`. Two apps that each declare
  `[service.db]` no longer share one database. A postgres service of the
  workspace manifest keeps its name. A prefixed name over 56 bytes fails
  with `mxv::manifest::invalid`. The first `up` after the change, or
  after `mxv add` gives a one-checkout workspace its second checkout,
  renames a database whose service one checkout alone declares to its
  new name, and keeps its rows and default privileges. A database whose
  service several checkouts declare, including one that a checkout added
  later also declares, keeps its data, each checkout starts with a new
  empty database, and `up` warns that the old one is unused until
  `mxv remove` deletes it.

- Breaking: mxv prints a `[secrets.*]` table's `sign_in` again, but only
  after a person approves it together with the table's check. The
  approval prompt of `mxv preflight` shows each check and its `sign_in`,
  and says that mxv prints the `sign_in` for a person or an agent to run.
  `mxv preflight`, the warning of `mxv new`, `mxv restore` and `mxv up`,
  and the recovery of `mxv::secret::unavailable` quote the `sign_in` of a
  check whose approval covers the current check and `sign_in`, and keep
  today's words for any other check. The `mxv::secret::unavailable`
  failure gains a `sign_in` field in that case.
- Breaking: a `sign_in` may hold only printable ASCII (U+0020 to U+007E)
  other than the backtick. The manifest check refuses any other
  character and names it by its code point: control characters, the
  backtick, and every character outside ASCII, including letters such as
  `é` or Cyrillic, right-to-left letters, look-alikes of ASCII
  punctuation, blank-looking characters, and Unicode format characters
  such as U+202E or U+200B. mxv prints an approved `sign_in` raw in
  backticks, so the rule keeps that text free of characters that can
  rewrite, hide or reorder it or imitate another character. The rule
  reads no Unicode table, so every Rust toolchain that builds mxv admits
  the same characters. A `sign_in` may also hold at most 200 characters
  and no two spaces in a row, so no run of spaces opens a blank gap that
  moves text out of sight and the text stays short enough to read whole.
  A 200-character `sign_in` can still wrap on a narrow terminal, and an
  apostrophe or a double quote can still look like the end of the quoted
  command. A manifest whose `sign_in` breaks the rule
  no longer loads for any mxv command until the line is fixed.
- Breaking: an approval in `$XDG_STATE_HOME/mxv/preflight-approved` now
  holds the secret's name and the check's `sign_in` beside its words, so a
  change to the check or the `sign_in`, or a renamed table, asks again. A
  yes replaces every earlier approval of the same secret for the same
  repositories, whatever its check and `sign_in`, so it withdraws a
  different `sign_in` that another branch had approved for that secret,
  and a manifest changed back to an earlier one asks again. It keeps the
  approval of every other secret, and holds a lock file,
  `preflight-approved.lock`, while it rewrites the file. An approval written by an earlier mxv
  approves nothing, and the prompt says why it asks again. Upgrade note:
  run `mxv preflight` once at a terminal in a workspace of each set of
  repositories and answer the prompt; until then `mxv new`, `restore` and
  `up` report those checks as not approved and do not run them.
- Breaking: the preflight document is now `mxv/preflight/v3`. Each
  `secrets` row gains `sign_in`, the approved `sign_in` of a check that
  ran and did not work, or null, and `source`, `reference` and `checkout`,
  which name a source table's source, its host, profile or variable, and
  the checkout whose own `mxv.toml` names it, or null. The reason gains
  `not_found`, for a source's program on no absolute directory of `PATH`.
  The library's `Checked` gains the public fields `sign_in`, `source`,
  `checkout` and `file`, and `Outcome` gains `NotFound`, so a caller that
  builds `Checked` with a struct literal or matches `Outcome` exhaustively
  must change; `Preflight::with_sources` takes the workspace's directory
  and each source with the manifest file that names it, which
  `Workspace::secret_sources` returns. `GitHub` is built with
  `GitHub::on_path` and the directories of the caller's `PATH`.
  `Approvals` gains `outdated`. `Approvals::covers`
  takes the secret's name before the secret, and `Approvals::approve`
  takes each secret with its name and can fail with `Error::Busy` while
  another yes holds the lock.
- `mxv new --repo`, a need's `repo` and a `[deployed.<folder>]` table's
  `repo` refuse a URL that can carry a credential: a user name or a
  password in an `http`, `https` or `git` URL, a password in an SSH URL or
  git's scp-like form, a query, a fragment, an `@` in the path, a scheme
  other than `ssh`, `git`, `http`, `https` and `file`, and a value that
  starts with `-` or whose bracketed host does. A password is refused even
  in a URL that names no path or has a bad port, an SSH user name with a
  `%` is refused, and a `--repo` value with `://` that names no repository
  fails as `mxv::origin::refused` instead of as a missing path.
  `mxv new --repo https://user:token@...` worked before
  and now fails with the new code `mxv::origin::refused`; give the URL
  without the credential and let git's credential helper supply it. An
  SSH user name, such as `git@`, is still accepted. A need refuses such a
  `repo` with `mxv::needs::invalid`, and a deployed table with the manifest
  check's refusal. No refusal quotes the value.
- `mxv new` and `mxv add` of a repository whose `origin` has a query, a
  fragment or a scheme that mxv does not fetch from fail with the new code
  `mxv::repository::origin_refused` before a mirror is prepared, and
  `mxv archive` of such a checkout fails the same way. `mxv needs` reports
  such a checkout as `mxv::needs::no_origin`, as before, and its next step
  now says to change the origin with `git remote set-url` in place of
  adding one.
- `mxv restore` of an archive that an older mxv wrote with such an origin
  for a clone fails with the new code `mxv::archive::origin_refused` and
  makes nothing. Its next step names what to remove from the origin. The archive still reads and stays as it is.
- The recovery of a refused bind no longer says that mxv left a password
  out of an origin, because no accepted need's `repo` holds one.
- The multiverse library reads every origin URL as the new type
  `RepoUrl`, whose `Display` prints no password, query or fragment, with
  the refusal `RepoUrlError`, and passes a repository's own origin to git
  as `GitRemote`, which has no `Display`. `RepoOrigin::parse` and
  `RepoSource::from_argument` return a `Result` with the `RepoUrlError`;
  `RepoOrigin` implements `Display` in place of `as_str`.
  `Backend::origin_url` returns a `GitRemote`, and `fetch_mirror`,
  `remote_default` and `clone_mirror` take one. The `origin` fields of
  `Error::OriginNoBranch` and `Error::MirrorFetchFailed` and the `remote`
  of `Error::SshRefused` are `RepoUrl`s. `ArchivedCheckout::origin` is an
  `ArchivedOrigin`, which reads an older record's refused origin and
  writes it back unchanged. `Error` gains `OriginRefused` and
  `RestoreRefusal` gains `OriginRefused`. `MissingRepo::origin` is a
  `RepoOrigin`, and `MissingRepo::credential_removed` is gone.
- The `s3`, `sqs` and `kms` kinds run in `mxv-aws`, a host process that
  runs the `rustack` on PATH, 0.12.2 or later, and no longer in a
  LocalStack container, so they need no Docker. mxv downloads nothing:
  without `rustack`, `mxv up` fails with `mxv::service::binary_missing`
  before any unit starts, and below 0.12.2 with
  `mxv::service::binary_too_old`; both name `cargo install rustack-cli`.
  Install it with that command or mise's `cargo:rustack-cli`. Before the
  first `up` with this mxv, run `mxv down` in a workspace whose LocalStack
  still runs, because the container holds the `mxv-aws` port; otherwise
  that `up` fails with `mxv::port::taken`, and `mxv down` with this mxv
  stops the container.
  `mxv-aws` always serves S3, SQS, KMS and SES, so adding one of them
  beside another keeps its data. A new `rustack` restarts it at the next
  `up`, which empties it until `mxv-provision` runs again. Rustack writes
  an S3 object over 512 KiB to a temporary file in the `TMPDIR` that
  `mxv up` had, and deletes it when `mxv-aws` stops on SIGTERM; a killed
  `mxv-aws` leaves the file. An `up` from a shell with a different
  `TMPDIR` restarts `mxv-aws` and empties it until `mxv-provision` runs
  again. Rustack checks `If-Match` on PutObject but
  not on CompleteMultipartUpload.
- `{queue_url.<name>}` renders `http://127.0.0.1:<port>/000000000000/<name>`,
  the URL Rustack gives a queue, in place of LocalStack's
  `/queue/us-east-1/000000000000/<name>`.
- The multiverse library's `ServiceBackend::Aws` is
  `ServiceBackend::Rustack`, whose `server` is the new
  `host_binary::HostServer::Rustack`, `ServiceBackend::is_container` and
  `LOCALSTACK_IMAGE` are gone, and `ServiceKind::endpoint_variable` is
  `endpoint_variables`, which returns a slice, two for `ses`.

- The multiverse library keeps a `[deployed.<folder>]` consumer entry in
  the types the manifest check parsed it into. `Deployed::consumers` maps
  each consumer to a map keyed by `starmap::Name`,
  `ConsumerValue::Secret` holds a `starmap::OnePasswordRef`, and
  `Deployed::url_for` takes the variable as a `starmap::Name`. A caller
  that built these values from text parses the text with `str::parse`.
- `multiverse::RefusedBind` names what a refused bind targets in one
  field, `target`, of the new enum `BindTarget`: `Unit` with the unit,
  port and checkout, `Need` with a `NeedTarget` that holds the need's
  name, its manifest file, the folder of a deployed table that gives it,
  and a `MissingRepo` with the origin, as a `RepoOrigin`, when the
  workspace has no checkout of its repository, `Deployed`
  with the deployed table's folder, or `Unread`. The flat fields `app`,
  `port`, `checkout`, `need`, `repo`, `credential_removed` and `file` are
  gone. The `binds` field of mxv's `provided_unknown` failure keeps its
  shape. A bind that names a need beside `process`, `app` or `port` now
  reports an empty `app`, the port `listen` and no checkout in `binds`,
  as a need bind with no deployed provider does. When such a bind is the
  first refused bind, the failure's own `app` and `port` fields read an
  empty `app` and `listen` too.

### Fixed

- `mxv remove --archived` names the workspace's directory and each git
  branch that it deletes because an `mxv restore` was killed partway. The
  question, the dry run and the result name them, and in `mxv/remove/v1`
  `directory` is `removed` in place of `missing` and the new
  `branches_deleted` lists each branch with its repository and its number
  of unmerged commits. Before, no text named them, and a yes deleted files
  and commits that a person had made in that directory since. When a
  restore is killed while the question is open, mxv now deletes nothing and
  fails with `mxv::archive::changed`.
- `mxv remove --archived` and `mxv repair` after a killed restore no longer
  delete files through a symbolic link at the workspace's path, such as one
  left after moving the directory away. They delete nothing and fail with
  `mxv::restore::stopped_holds_other_files`.
- `mxv restore` after a killed restore says that it first deletes the
  workspace's directory with everything in it. Its question, its dry run
  and its result name the directory, and `mxv/restore/v1` gains
  `directory_deleted`. When another restore is killed while the question is
  open, mxv changes nothing and fails with `mxv::restore::changed`. When the
  restore deletes the directory and then fails, its error names the
  directory too.
- In the library, `Workspaces::stopped_restore` returns what undoing a
  killed restore deletes, as a `StoppedRestore`, and replaces
  `Lifecycle::check_stopped_restore`. A program that calls
  `Lifecycle::delete_archive` passes that value with
  `VolumesAsked::with_stopped`, and without it gets
  `ArchiveDeleted::Changed` when the deletion would delete such a directory
  or branch. `RestorePlan`, `Restored` and `ArchivedRemoval` gain `stopped`.
  `Lifecycle::restore` returns the new `Restoration::Unrestored` when it
  deleted such a directory and then refused or failed, and
  `Error::StoppedRestoreHoldsOtherFiles` holds `found`, an `OtherFiles`, in
  place of `paths`.
- An `mxv remove` that fails after it deleted the workspace's record, such
  as because docker refuses to delete a volume in use, now fails with
  `mxv::remove::unfinished`. It names the run files, docker volumes and
  service data that remain, and its recovery runs `mxv repair --orphans`,
  with `--delete-volumes` when docker volumes remain. It says that this
  repair also lists and deletes what other removed workspaces left, and that
  it keeps docker data volumes when it runs without `--delete-volumes`. When
  an archive of the name that stopped partway holds what remains, which that
  repair skips, the failure names the commands that delete what remains, in
  order, and its recovery runs the first. It does the same for a finished
  archive that a stopped restore left, where the first command is
  `mxv remove --archived`, which also deletes that archive. Beside either
  archive, it gives the path of the workspace's directory, which
  `mxv remove --archived` and `mxv restore` can also delete, and says to move
  files out of it first. Before, it printed only the step's own error, such
  as `mxv::docker::failed`, and a second `mxv remove` reported `unchanged`.
  In the library, `Lifecycle::remove` returns the new `Removed::Unfinished`
  for such a failure in place of the step's `Error`, so a program that
  matches `Removed` needs an arm for it.
- A `SIGTERM` sent to `mxv run` alone no longer leaves its task running
  uncounted by deadband. mxv sends the task `SIGTERM`, and `SIGKILL` when it
  still runs 5 seconds later, ends the task's deadband place once the task
  has ended, and then ends as `SIGTERM` ends it. A `SIGKILL` of mxv still
  leaves the task running. Builds of `mxv up` and `mxv restart`, and
  `mxv exec`, still end mxv at once on `SIGTERM`.
- A `SIGTERM` to `mxv run` while its task waits for another command of the
  workspace, such as an `mxv up`, ends mxv and starts no task. A Ctrl-C
  during the same wait now ends a build of `mxv up` or `mxv restart`, and a
  sandboxed `mxv exec`, at once. Before, each waited up to 10 minutes for
  the other command first.
- `mxv up` refuses a postgres cluster whose `PG_VERSION` cannot be read,
  or whose `postgres/` directory holds files and no `PG_VERSION`, with
  `mxv::postgres::cluster_unreadable`, which names the file and its
  error. mxv used to take such a cluster for no cluster, run `initdb`,
  and fail at the rename with a message about `postgres.init`. Only a
  missing or empty `postgres/` now counts as no cluster.
  `multiverse::UnrunnableKind` and `multiverse::PostgresClusterError`
  gain the variants `ClusterUnreadable` and `Unreadable`.
- `mxv repair --orphans` names every path and every docker data volume that
  a yes deletes, each on its own line, and ends its question with the
  counts, such as `Delete 1 path and 4 docker volumes?`. Before, the question
  named only the first path or volume of each item, and a yes also deleted
  the other volumes, the logs beside a run record and, with
  `--delete-aside`, the ignored files of a moved-aside archive. `--dry-run`
  and the report print the same lines, and each row of `mxv/repair/v1` gains
  `paths`.
- A yes to `mxv repair --orphans` deletes only what the question named. When
  a docker volume or a path of a removed workspace appears while the
  question waits, mxv keeps that whole item, says that another command
  changed it, and lists it on the next run. Before, it deleted the new volume
  too. A docker that fails after the yes now leaves the run record in place.
  In the library, `Workspaces::sweep_orphan` has no `delete_volumes` argument
  and deletes the volumes that the `Orphan` names, `volumes` of
  `OrphanKind::RunRecord` is `None` when the listing did not ask docker, and
  `Orphan::paths` and `Orphan::volumes` are new.

## [0.11.0] - 2026-11-30

### Added

- A `[service.<name>]` of `kind = "postgres"` is one database of a
  PostgreSQL cluster of the workspace's own, which mxv runs from the
  `postgres`, `initdb` and `psql` on PATH, version 15 or later, as the
  host app `mxv-postgres`, with no Docker. The cluster and a 0600 secret
  live in `$XDG_DATA_HOME/mxv/services/<workspace id>/` and survive
  `down`. `mxv-provision` creates each service's database, owned by the
  role `mxv-db-<service>`, and a login role for each process that needs
  it, whose password derives from the secret. Each `up` revokes a
  membership that the needs no longer name and the login of a process
  that needs no postgres service any more. The service's `env` takes
  `{url}`, and a process that needs one postgres service also receives
  `PGHOST`, `PGPORT`, `PGDATABASE`, `PGUSER` and `PGPASSWORD`. `up`
  refuses before anything starts with `mxv::service::binary_missing`
  when PATH holds no PostgreSQL, `mxv::service::binary_too_old` below
  15, and `mxv::postgres::cluster_version` when the cluster is of
  another major version. A process named `public` or `none` that needs
  a postgres service, and a postgres service named `postgres`,
  `template0` or `template1`, fail with `mxv::manifest::invalid` and
  their line.
- A `[service.<name>]` of `kind = "redis"` is one database index of a
  Redis or Valkey of the workspace's own, which mxv runs from the
  `redis-server` or `valkey-server` on PATH, version 7.2 or later, as the
  host app `mxv-redis`, on 127.0.0.1 with no snapshot and no append-only
  file. The redis services take the indexes 0, 1, 2 and so on in the
  order of their names, and the service's `env` takes `{url}`,
  `redis://127.0.0.1:<port>/<index>`. Adding, removing or renaming a
  redis service restarts `mxv-redis`, which empties every index, and each
  process whose index moved, which receives its new URL. Redis runs in a
  directory of the workspace's service data that it cannot write, so a
  client's `SAVE` fails and nothing is written to the checkout.
- A `[service.<name>]` of `kind = "smtp"` sends mail to one Mailpit inbox
  of the workspace, which mxv runs from the `mailpit` on PATH, version
  1.27.6 or later, as the host app `mxv-smtp`. Mailpit receives SMTP on
  the ledger port `mxv-smtp` and serves its web interface and API on
  `mxv-smtp-http`, both on 127.0.0.1, and keeps the messages until it
  stops. The service's `env` takes `{url}`, `smtp://127.0.0.1:<port>`,
  and `{inbox_url}`, `http://127.0.0.1:<port>`, and `mxv show --long`
  lists both for each smtp service. `up` refuses before anything starts
  with `mxv::service::binary_missing` when PATH holds no Redis, Valkey or
  Mailpit, and `mxv::service::binary_too_old` below its floor.
- A new version of the host's PostgreSQL, Redis, Valkey or Mailpit
  restarts its app at the next `up`, also when the upgrade keeps the
  program's path, as `brew upgrade` does.
- `mxv remove` deletes a workspace's service data in
  `$XDG_DATA_HOME/mxv/services/<workspace id>/`, its PostgreSQL cluster
  and secret included, after every unit stops, and its dry run, its
  question and its result name the directory (`services` in
  `mxv/remove/v1`). `mxv remove --archived` deletes the archived
  workspace's service data too, unless a live workspace has its stable
  id. `mxv archive` and `mxv restore` keep it.
- `mxv repair --orphans` lists the service data of a workspace id that no
  workspace or archive record holds, with the kind `service_data`, and
  deletes it after you confirm, once phase keeps no run record of the id.
- A new services secret, such as one written after the old one was
  deleted while the cluster ran, restarts `mxv-postgres`, runs
  `mxv-provision` again and restarts each process that needs a postgres
  service, so each receives and sets its new password. The plan carries a
  fingerprint of the secret, never the secret, in their `inputs`.
- mxv-phase: a `ProcessPlan` has `inputs`, a map of names to values that
  are not secret and that a run of the process depends on. A new value
  changes the process's part of the plan, so `up` restarts the running
  process. phase passes them to no process. A process without inputs
  writes no `inputs` in its JSON, and its plan hash is unchanged.

### Changed

- A service's `env` that sets a variable starting with `PG` fails with
  `mxv::manifest::invalid`, and so does a process's `env` that sets one
  when the process needs a postgres service. `{endpoint}` belongs to the
  AWS kinds, `{url}` to the native kinds and `{inbox_url}` to smtp.
- A process that needs no AWS kind receives no `AWS_` variable.
- The public `ServiceValue::render_with` and `Service::rendered_env` take
  a `ServiceUrls` with the values of `{url}` and `{inbox_url}` in place
  of the value of `{url}` alone.
- The public `OrphanKind` gains `ServiceData`, and it stays exhaustive,
  so a `match` on it outside the crate needs the new arm. `RemovalDone`
  and `ArchivedRemoval` gain the field `services`.
- The public `ServiceKind` gains `Postgres`, `Redis` and `Smtp`, and
  `Placeholder` gains `Url` and `InboxUrl`. Both enums and the new
  `ServiceUrls` struct are `#[non_exhaustive]`, so a `match` on either
  enum outside the crate needs a wildcard arm, and `ServiceUrls` is built
  with `ServiceUrls::default()` and its fields.

## [0.10.0] - 2026-11-30

### Added

- `mxv needs --repo <DIR>...` prints, for each checkout, or for the
  current one, its origin key, each `[needs.<name>]` table of its
  `mxv.toml` with the provided starmap variables whose bind names the
  need, each port, route, unit and socket that a need's `from` can name in
  it, and each table that the parser refused as a warning with its code,
  file and line. `--json` prints the document `mxv/needs/v1`. A directory
  that is missing or outside any git checkout fails with
  `mxv::needs::not_a_checkout`, and a checkout whose `origin` is missing or
  is a path on this machine, including a `file://` URL, or has another
  scheme than ssh, git, http and https, a query, a fragment or an `@`,
  `:`, `;` or `%` in its path, fails with `mxv::needs::no_origin`; the
  other directories still print. A starmap file that does not parse is
  named by each problem's line and code, with no value of the file. The
  warnings also hold each top-level table that mxv ignores although its
  name is close to one of mxv's own, such as `[need.x]`, with the code
  `mxv::manifest::ignored_table`, and the checkout's own `[deployed.*]`
  tables, which mxv ignores, with `mxv::deployed::ignored`. The command
  reads no workspace record and no value of any variable.
  `multiverse::needs::need_variables` returns the variables whose bind
  names a need, and `RepoOrigin::origin_key` returns an origin's key, or
  `None` for such an origin.

### Changed

- A provide's `path` holds 1 to 104 letters, digits, `.`, `-`, `_` and
  `/`, so a URL or a secret reference typed in its place is refused with
  `mxv::provides::invalid` and never printed. A refusal of a `[needs.*]`
  or `[provides.*]` table checks the table's name first and quotes a name
  or key only when it is 1 to 64 lowercase letters, digits, `-` and `_`;
  any other key is named by its line. A manifest error names an unknown
  key only when it is quotable, and a key path writes
  `<a key that is not a name>` for a key that is not.
  `ManifestProblem::UnknownKey`'s
  `key` is an `Option<String>`, `None` for a key that is not quotable.
  `multiverse::ignored_tables` returns the top-level tables that mxv
  ignores although their names are close to one of mxv's own.
- A manifest error, a warning, a recovery hint and a failure's fields
  quote a name or a value of `mxv.toml` only when it is quotable: 1 to 32
  bytes that are all lowercase letters, digits, `-`, `_` and `.`, or all
  uppercase letters, digits and `_`. A path is quoted only when each of
  its names is. Any other name or value is written `(not quoted)`, and
  the error's file and line say where it is. This covers the names of
  processes, containers, tasks, secrets, ports, routes, volumes, container
  ports, environment variables and deployed consumers and variables, the
  values of `image`, `depends_on`, `listen`, port references, `cwd`, a
  task's `dir`, volume mounts, `owner`, readiness ports, permission write
  paths and the `disposable` and `clone_on_new` globs, the starmap file
  in the message, the hint and the `file` field, and the unit of
  `mxv::manifest::unit_name` in the message, the hint and the `unit`
  field. It also covers the names and kinds of `[service.*]` tables, their
  bucket, key, table, index, attribute and queue names, and the services
  that a process or a task needs. A container image that phase cannot
  run, such as one with a user name and a password, is refused by the
  manifest check.
  `multiverse::quoted`, `quoted_path` and `is_quotable` apply the rule.
- A path is quoted only when it also holds at most 104 bytes in all, so a
  long token split into short names by `/` is written `(not quoted)`.
- The hint of the listen refusal writes `{port.<name>}` for a port that
  is not quotable. The refusals of an `AWS_` variable or of a variable
  that a process and its service both set quote the variable under the
  rule. `mxv::process::not_ready` quotes a `ready.log` pattern under the
  rule in its message and leaves out its `pattern` field when it is not
  quotable.
- `mxv::manifest::starmap_invalid` names the starmap file by its path
  relative to the checkout of its process, and under the rule, in its
  message, its hint and its `file` field, which it leaves out when the
  path is not quotable or lies outside that checkout. `UnrunnableKind::StarmapInvalid`'s `file` is that relative
  path, an `Option<PathBuf>`.
- Every refusal and note of `mxv up` that names a `[deployed.*]` table
  names a folder that is not quotable as `a [deployed.*] table`: a secret
  entry that the starmap file does not declare as a secret, a port bind
  to a deployed provider, and a URL bind to a table that gives no URL.
  The `checkout` of a refused bind in `mxv::manifest::provided_unknown`
  is left out when it is not quotable. `mxv status` still prints each
  folder as written, and each deployed consumer's `op://` reference,
  because they are facts of its rows.
- A `[deployed.<folder>]` table's folder holds 1 to 100 letters, digits,
  `.`, `-` and `_`, and is not `.` or `..`. Any other folder, such as one
  with a `:` or an `@`, is refused on its line without being printed, and
  a message names a folder that is not quotable as `a [deployed.*] table`.
- `KeychainPlace::Scratch` and `Runs::with_keychain` are hidden from the
  multiverse documentation and outside the semver promise, because only
  tests may name them. A build of mxv's tests without debug assertions,
  such as `cargo test --release`, fails to compile with a message that
  says why, because mxv ignores `MXV_TEST_KEYCHAIN` in such a build and
  its tests would read and delete items of the login Keychain. Every mxv
  test that runs the binary sets the variable, and the tests that build
  the run files through `Environment::read` pass it through the reader.

## [0.9.0] - 2026-11-29

### Added

- A workspace manifest can mark a provider as deployed with a
  `[deployed.<folder>]` table, keyed by the checkout folder that binds
  name. Its `url` is the URL that every `multiverse/url` bind to that
  folder receives, and `consumers."<checkout>/<unit>"` entries give one
  consumer's variable its own `url` or the `secret` reference of a
  variable that its starmap file declares `source = "secret"`. A need
  bind reaches the table when the need's `repo` has the origin of the
  table's `repo`, or the folder's name when the table has none. A
  required bind to the folder is then met without its checkout, and the
  dependency plan records it as met by the deployed provider. A
  `multiverse/port` bind to it, or a required bind for which it gives no
  URL, fails with `mxv::manifest::provided_unknown`, and an optional one
  leaves the variable unset with a note. A secret entry is read
  with the same grant per repository, unit and reference, and the
  question names the workspace manifest; an entry for a variable that is
  not a declared secret fails the start. A URL with a user name, password,
  query or fragment, or another scheme than `http` and `https`, and a
  table beside a checkout of its folder, fail with
  `mxv::manifest::invalid`. A checkout's own `[deployed.*]`, and that of
  a workspace manifest that is a symbolic or hard link, get a warning and
  are ignored, and so does a consumer key that names no process. A secret
  entry keeps the bind's `cache = false`. `mxv
  status` lists each deployed provider in the summary's `deployed`, and
  `up` warns when it starts a sandboxed process that binds one, because
  the sandbox lets it reach no host off the machine.
- `mxv ls` runs `mxv list`, and prints `note: mxv ls runs mxv list` on
  standard error. `ls` is hidden, as `rm` is, so help, `Next:` lines and
  `mxv commands list` name only `list`.
- A `multiverse/url` or `multiverse/port` bind of a starmap file can name a
  need of the `mxv.toml` that declares the process, with
  `need = "<name>"` in place of `process`, `app` and `port`. The need's
  `repo` chooses the checkout whose mirror is that origin's, so a checkout
  renamed with `--as` still matches, and its `from` names a port of that
  checkout or a unit whose listen port is used. A required need bind whose
  repository has no checkout fails with `mxv::manifest::provided_unknown`,
  whose entry in `binds` now has the fields `need`, `repo` and `file`, and
  whose recovery runs `mxv add -w <workspace> --repo <origin>` once for
  each missing origin, after changing any bind wrong for another reason.
  The password of a URL origin never reaches the failure, and neither
  does the user name of a URL other than SSH; the recovery then says that
  git's credential helper supplies the password. An optional one is left
  unset with a note. A need that the file does not declare, a need whose
  table was refused, a `contract` need and `need` beside another qualifier
  are refused. A bind to a
  missing `<checkout>/<unit>` now names, in its reason, the repository of a
  need whose last name is that checkout's, or the checkout that already
  holds it. `multiverse::Runs::with_mirrors` names the mirror directory,
  whose keys need binds match.
- The multiverse library reads the `[needs.*]` and `[provides.*]` tables
  of `mxv.toml` with one parser, in the public module `multiverse::needs`.
  A need takes exactly one of `repo`, an origin such as
  `github.com/acme/dispatcher`, and `contract`, and `from`. A provide is a
  socket with `kind = "socket"`, `unit` and `path`. A refused table gives a
  warning with its file, line and code in `up`, `restart`, `status` and
  `show`, and never fails a start: `mxv::needs::moved` for a need with
  `as` or `optional`, `mxv::needs::service_keys` for a need that names no
  provider, such as `[needs.db] kind = "postgres"`, `mxv::needs::renamed`
  for `[wants]` and `[offers]`, `mxv::needs::invalid` for another refused
  need and `mxv::provides::invalid` for a refused provide.
- `mxv up`, `mxv restart` and `mxv run` check the start's dependency plan
  before any build, and fail with `mxv::plan::check` when a check fails:
  a required provided variable left unset, a variable met by a checkout,
  unit or port that the workspace lacks, a secret that reaches a unit
  whose starmap file does not declare it, or a start order with a missing
  unit or a cycle. The failure lists each check, unit and
  variable, and quotes no value.

- `mxv new` and `mxv add` take an origin for `--repo` as well as a path: a
  git URL, such as `https://github.com/acme/dispatcher` or
  `git@github.com:acme/dispatcher.git`, or the short form
  `github.com/acme/dispatcher`, so no `git clone` is needed first. mxv
  fetches the origin into its mirror and clones the checkout from there, on
  a new branch from the origin's default branch. The short form is fetched
  from the URL that its mirror last fetched from, which the mirror's config
  now keeps as `mxv.origin` with an SSH user name and never a password, or
  else from `ssh://git@<host>/<path>`. A value that names an existing directory is
  still read as a path. Such a checkout gets no ignored directories and no
  `.git/info/exclude` copied in, and an origin without a default branch
  fails with `mxv::origin::no_default_branch`, which names the origin.
- `mxv up` and `mxv restart` give a host process each variable of its
  starmap file whose `source` is `secret` or `generated`. A 1Password
  reference is read through the starmap agent when it runs and with `op`
  otherwise, a secret without a bind is read from the login Keychain, and a
  generated value is created there on first use, with 20 seconds for each
  unit's secrets. The Keychain keeps them under the service
  `starmap.mxv-<workspace id>` and the account `<unit>/<NAME>`, so two
  workspaces of one repository hold separate values, and `mxv remove`
  deletes them before the record; a Keychain that refuses fails the removal
  with `mxv::keychain::refused` and keeps the workspace. `mxv archive` keeps
  them, and `mxv remove --archived` deletes them before the archive, unless
  a restored workspace holds the archive's stable id.
- A secret without a bind that the Keychain lacks fails its unit with
  `mxv::secret::unavailable`, whose `keychain_service` and
  `keychain_account` fields name the item and whose recovery names the
  `security add-generic-password -U -s <service> -a <account> -w` command
  that saves it.
- A repeat `mxv up` reads no secret of a unit that phase leaves running
  from the current plan, so it runs no `op` and raises no prompt when
  nothing needs starting, and a running unit is not reported as not
  started.
- mxv reads a 1Password reference for a unit only after a person at a
  terminal answered yes to a question that names the unit, the variable,
  the store, the reference and the file. The grant is kept per repository,
  unit and reference in `<phase state>/grants/<repository>-<hash>.secrets.json`
  (`phase/secret-grants/v1`), which holds no value, and a changed reference
  asks again. A secret that no person granted, or that its store cannot
  give in time, affects only its unit: an optional variable stays unset
  with a warning, and any other one fails the unit with
  `mxv::secret::not_granted` or `mxv::secret::unavailable`, with the
  `sign_in` of a matching `[secrets.*]` table. The units that depend on it
  do not start and their rows say why, and every other unit starts.
- In the multiverse library, `SecretFailure`, `SecretProblem`,
  `SecretSource`, `AskedSecret`, `SecretAsk`, `Runs::secret_granting`,
  `Runs::grant_secrets`, `UpOutcome::Withheld`, `ProcessNote::SecretDefaulted`,
  `ProcessNote::NotStarted`, `Error::KeychainRefused`, `forget_keychain`,
  `keychain_service`, `KeychainItem`, `SecretFailure::keychain` and
  `Lifecycle::with_forget`; in phase, `SecretGrants`, `SecretRead`,
  `Phase::secrets_granted`, `Phase::grant_secrets` and `Phase::left_alone`,
  which names the host apps that `up` would leave running.

### Changed

- `mxv::manifest::starmap_invalid` for a starmap file that does not parse
  lists each problem by its line and its kind's code, such as
  `line 7 (starmap::spec::bad_value)` or `line 2 (starmap::spec::syntax)`,
  once for each line and code, in its message and its `message` field, and
  its recovery asks the reader to open the file at each line that the
  message names. It names no command, because `starmap check` quotes the
  value of each problem it reports. It used to quote starmap's own
  text, which holds the offending value, so a malformed secret reference
  and its variable's name reached the output of `mxv up`, `restart` and
  `run`.
- `mxv::secret::unavailable`, and the warning for an optional secret that
  fell back, say that the 1Password CLI failed, in mxv's own words, when
  `op` fails for a reason mxv does not recognise, and ask the reader to
  check the vault and item that each reference names with commands that
  print no field of an item in their default output, such as
  `op vault list` and `op item list --vault <vault>`. With `--format json`,
  or with `OP_FORMAT=json` set, `op item list` also prints each item's
  additional information, which for a Login item is its username. An `op` that is not on PATH or cannot
  start, and `op` output that is not UTF-8 text, is over 64 KiB or cannot
  be split into one value for each reference, each have their own words. They used to quote the
  last line `op` printed, which for `op inject` can name another
  variable's reference. Any other failure of a secret store is named in
  mxv's own words too, and so is the reason of `mxv::keychain::refused`
  when `mxv remove` cannot delete a workspace's Keychain items, so no text
  of a store or a program reaches the output. The message still names the
  variable's own reference in its `from <reference>` clause and its
  `reference` field, as the grant prompt does.
- `mxv::manifest::invalid` for an `mxv.toml` that does not parse names the
  line, the key path of the value at fault and a fixed code, such as
  `` `secrets.op.check` holds a value of the wrong type (toml::invalid_type) ``,
  or `is not valid TOML (toml::syntax)` for text that is not TOML. It used
  to quote serde's message, which holds the value, so a mistyped value
  such as a secret reference written as one string reached the output of
  every command that reads the manifest, such as `mxv new`, `add`, `show`,
  `preflight`, `up`, `restart`, `status`, `logs`, `exec`, `run`,
  `ports reset`, `proxy status` and `clean`. The key path quotes each key
  on the path as the file writes it, so a reference written as a key,
  such as `env = { "op://vault/item/field" = 5 }`, is printed.
- Some manifest messages still quote a key, or a value that is not meant
  to hold a secret, from the file. This list names each such message of
  the manifest checks that run after the parse. They quote these values:
  a container's `image`, `owner`, port items, volume names and mount
  paths; a `starmap` path; a `ports` item; a port name that a process's
  `listen`, readiness check, permissions or `env` placeholder such as
  `{port.<name>}` names; a host name that a process's permissions name;
  an `env` name; an unknown key; a `cwd` and a task's `dir`, and the
  target of the symbolic link through which either leaves the repository;
  a disposable glob; a permissions write path; a host; a `depends_on`
  item; a process's `needs` item; a service's `kind`; and a service's
  bucket, table, index, queue and key names and its dynamodb key
  attributes, such as `pk:S`. They quote these keys too: the names of
  processes, containers, tasks, `[secrets.*]` tables, ports, routes and
  services; the names of `[needs.*]` and `[provides.*]` tables and an
  unknown key in one; the name of a reserved section and of a table whose
  name is close to one of mxv's; and a `[deployed.*]` folder, consumer
  and variable. A reference reaches one of these messages only when it is
  pasted into the wrong place.
- `mxv::manifest::invalid` for a `[service.*]` `env` value with a brace
  that is not part of a placeholder, or with a placeholder such as
  `{table.<name>}` that names a resource the service does not declare,
  names the variable and the service and no part of the value, as the
  same check of a process's `env` does. It used to quote the value from
  the brace to its end, or the whole placeholder.
- A `[deployed.*]` `repo` with a query or a fragment, such as
  `?token=...`, is refused with `mxv::manifest::invalid`, whose message
  names only the key path, as the `url` key already was. `mxv status`
  used to print the whole `repo`, query included, in text and in
  `--json`.
- A `[needs.*]` `repo` with a query or a fragment is refused with the
  warning `mxv::needs::invalid`, whose message names only the need and the
  key, so no part of it reaches a bind's `repo` or reason in
  `mxv::manifest::provided_unknown`, its `mxv add --repo` recovery, or the
  note of an optional bind that was left unset.
- Breaking: mxv never prints a `[secrets.*]` `sign_in` and never tells
  anyone to run one, because a repository can write a `sign_in` that
  prints a secret and no person approves it. `mxv preflight` and the
  warning of `mxv new`, `restore` and `up` name each `[secrets.*]` table
  whose check failed, such as `` `[secrets.aws]` ``, and ask the person to
  sign in to that secret store the way they normally do, or to ask the
  repository's owner how. The preflight document is now
  `mxv/preflight/v2`, whose `secrets` rows have no `sign_in` property. The
  recovery of `mxv::secret::unavailable` names the table the same way,
  and its `sign_in` field is replaced by `sign_in_table`, the table's
  name. mxv matches that table to a variable by its name only, in any
  case, so a table whose `check` names the variable's reference but which
  belongs to another variable no longer matches it. The multiverse
  library drops the public fields `Checked::sign_in` and
  `SecretFailure::sign_in`; `SecretFailure::sign_in_table` names the
  table.
- Breaking: `multiverse::forget_keychain` and the `Forget` function that
  `Lifecycle::with_forget` takes have a new first argument, the
  `KeychainPlace` that keeps the workspace's saved secrets.
  `Runs::with_keychain` names a `KeychainPlace::Scratch` directory in
  place of the login Keychain, and `Runs::keychain` returns the place. A
  debug build of mxv uses a directory under its state directory when
  `MXV_TEST_KEYCHAIN` is set, which only mxv's tests set, so no test reads
  or deletes an item of the login Keychain. A release build never reads
  the variable.
- The approval prompt of `mxv preflight` warns that a check command can
  print the credential it uses and must not be run by hand. The README's
  example 1Password check, and the check that `mxv preflight --help`
  names, is `op item list --vault <vault>`, which in its default table
  output prints item titles and no field of an item, in place of
  `op read`, which prints the value. The README's example names the
  table after the variable it signs in, `[secrets.client_secret]` for
  `CLIENT_SECRET`, because mxv matches a table by its name. The
  README and the help say to avoid `op item get` too, which prints each
  field that is not of the concealed type, and every field in JSON output
  or from an `op` older than 2.30.
- A `[needs.*]` table names only its provider. `as` and `optional` moved to
  the starmap entry whose bind names the need, and a need that holds either
  now gets the warning `mxv::needs::moved`. multiverse's own `mxv.toml`
  drops both from `[needs.deadband]`. mxv no longer treats `[needs.*]` as
  phase's table, and a table named close to `needs` or `provides`, such as
  `[need.db]`, gets the near-miss warning.
- A manifest `env` value for a variable that the process's starmap file
  declares `source = "secret"` used to replace the secret. It now fails
  that unit, and the units that depend on it, with
  `mxv::secret::set_in_manifest`, as a missing secret does, so a secret
  never sits in the manifest. Every other unit still starts. The failure
  names the unit and the variable and says to remove the `env` value.

- `mxv up` and `mxv restart` print a batch: the `mxv/up/v1` and
  `mxv/restart/v1` documents gain a `failures` list beside `data`, which
  holds a failure for each unit that lacks a secret, and the command exits
  with 1 when the list is not empty, so exit 1 can carry an `mxv/up/v1` or
  `mxv/restart/v1` document in place of a failure document. The `cut`
  property is gone from both documents. `data` is unchanged when every unit
  starts. A unit that did not start because a unit it depends on lacks a
  secret has a row with a `warning` note that names that unit.

- `mxv up`, `restart` and `run` check the starmap file of every selected
  host process before they report a wrong provided bind, and
  `mxv::manifest::provided_unknown` lists every such bind in one failure.
  Before, mxv stopped at the first one, so a person missing several
  checkouts met them one start at a time. The new `binds` field holds one
  object per bind with `unit`, `variable`, `app`, `port`, `checkout` and
  `reason`, and the text output prints one `cause:` line per bind when
  there are several. The fields `unit`, `variable`, `app` and `port` still
  give the first bind. An optional bind to a missing checkout stays unset
  and is not listed, and `mxv::manifest::starmap_invalid` is still reported
  alone. A process whose `cwd`, name or permissions phase cannot run is
  reported only when no bind is wrong.
- In the multiverse library, which is 0.x, so this is a minor-version
  change, `UnrunnableKind::ProvidedUnknown` holds `RefusedBinds`, a
  non-empty list of `RefusedBind`, in place of one variable, unit and port.

## [0.8.0] - 2026-11-27

### Added

- `mxv up`, `restart` and `run` give a host process each variable of its
  starmap file whose bind is `multiverse/port` or `multiverse/url`, such as
  `{ provided = "multiverse/url", app = "catalogue/api" }`, with the host
  port or the URL of the named unit's port. A bare unit name names a unit
  of the process's own checkout, `<checkout>/<unit>` names a unit of
  another checkout by the checkout's folder, and `port` names a port by
  the unit's own name for it. A bind that names a unit or port the
  workspace does not have fails with `mxv::manifest::provided_unknown`, and
  a starmap file that does not parse fails with
  `mxv::manifest::starmap_invalid`, both before any unit starts.
- `mxv up`, `restart` and `run` leave an optional provided variable unset,
  and start the process, when its bind names `<checkout>/<unit>` for a
  checkout the workspace does not have. `up` and `restart` put an `info`
  note on the process's row for each such variable, and `run` prints it on
  standard error before the task starts. A required variable, and an
  optional bind to a present checkout with no such unit or port, still fail
  with `mxv::manifest::provided_unknown`. `ProcessNote::ProvidedSkipped`
  carries the note, with the variable and the checkout, and
  `PreparedTask::notes` returns the plan's notes of each unit.

- `phase::is_variable_name` reports whether a name is one phase passes to
  a process: an ASCII letter or `_`, then ASCII letters, digits and `_`.
- `Runs::stable_id` returns a workspace's stable id, and mints and saves
  one when the record holds none, only while the caller holds the
  workspace's lock.
- `Error::GrantsBusy` reports a grant that waited for all of the lock wait
  for another grant of the same repository. mxv reports it as
  `mxv::grants::busy`. Before, it was `Error::Busy` and
  `mxv::workspace::busy`.

### Changed

- Breaking: `Unrunnable` has a new public field, `kind`, an
  `UnrunnableKind`, which tells a plan that breaks phase's rules from a
  provided variable whose bind names no port of the workspace, a provided
  variable whose port has no host port yet, and a starmap file that does
  not parse. A caller that builds `Unrunnable` with a struct literal adds
  `kind: UnrunnableKind::Plan`.
- `Runs::granting` takes the workspace's stable id in place of a `Store`,
  and writes nothing. A caller gets the id from `Runs::stable_id` first.
- `mxv up` without names after `mxv reclaim` asks a person to grant only
  the permissions of the processes that it starts again.

### Fixed

- `mxv add` refuses with `mxv::workspace::not_found`, and changes
  nothing, when the workspace was archived or removed and another
  workspace of the same name took its place while the command waited for
  the workspace's lock. Before, it added its checkout to the new
  workspace.
- A rerun of `mxv restore` that finds the workspace already restored
  serves its routes, and starts the proxy when they need it, as a full
  restore does. Before, a restore that stopped after it wrote the
  workspace's record left the routes out of Caddy until the next
  `mxv up`, `mxv down` or `mxv proxy start`.
- A rerun of `mxv archive` that finds the workspace already archived
  takes its routes away from a running proxy. Before, an archive that
  stopped after it finished left Caddy serving the archived workspace's
  routes, and `mxv proxy check` failed `caddy runs`.
- `mxv up`, `mxv restart` and `mxv run` find a deadband daemon that
  listens at `$XDG_RUNTIME_DIR/deadband/deadband.sock`, which deadband
  uses when `DEADBAND_SOCKET`, `DEADBAND_SOCKET_DIR` and `TMPDIR` are
  unset, as on Linux with a systemd login session. Before, mxv looked in
  `/tmp/deadband-<uid>`, found no daemon and started every build and task
  at once without a place.
- A command that waited for a workspace's lock while an `mxv archive` and
  an `mxv restore` or `mxv new` replaced the workspace with another of the
  same name now fails with `mxv::workspace::not_found` and changes
  nothing. The message names the new workspace's stable id and says to
  run the command again. Before, `mxv up` started the new workspace and
  `mxv down` stopped its processes. `mxv reclaim` keeps such a workspace
  and gives the reason.
- `mxv up` and `mxv restart` at a terminal, on a workspace whose record
  has no stable id, report `mxv::workspace::not_found` when an
  `mxv archive` or `mxv remove` deleted the record while they waited for
  the lock. Before, they reported `mxv::docker::failed`.
  `Runs::stable_id` returns `Error::RecordMissing` in that case.
- `mxv down` of a named process that has exited, while a running process
  depends on it, succeeds and reports it stopped. Before, it failed with
  `mxv::process::still_needed`.
- `Workspaces::check_manifest_source` refuses a manifest that lies in a
  tracked directory shaped like a bare repository, one holding `HEAD`,
  `objects/` and `refs/`, or below one, inside a git work tree. Before
  this fix git took that directory for a bare repository, the check found
  no work tree and trusted the manifest, and `mxv new --manifest` would
  have deleted its `disposable` globs without asking. The check also
  refuses a manifest inside a clone's own `.git` directory, which it
  trusted before.

### Known issues

- A command does not detect the replacement of a workspace whose record
  held no stable id when the command read it, because any write gives
  such a record its first id. Only records that an mxv from before
  stable ids wrote lack an id.

## [0.7.0] - 2026-11-22

### Added

- A workspace record can hold the data of the host profile that owns it,
  `Workspace::host`: the profile's name and up to 64 string values that
  only that host reads, in at most 16,384 bytes. `Workspaces::create_with`
  writes it with the first record through `CreateOptions`, and
  `Workspaces::set_host_data` replaces it. An archive keeps it, and a
  restore writes it back. Data over the limits is refused with
  `Error::HostDataTooLarge` before anything is written.
- `Archives::with_archive_hook` takes an `ArchiveHook`, whose `save`
  writes the host's own files of a workspace into the archive before any
  checkout moves, and whose `check` checks them after a restore puts them
  back in `.<host>-host/` and before the workspace goes live. The archive
  records each file's SHA-256 digest. A damaged file refuses the restore
  with `RestoreRefusal::HostFilesDamaged`, and a failed check with
  `RestoreRefusal::HostCheckFailed`; both undo the restore and keep the
  archive. An archive keeps at most 1,000 host files and 1 GiB of them,
  and stops before any checkout moves when the hook writes more. A
  resumed archive keeps the host files of its earlier run.
- A workspace or archive that another host profile owns is refused with
  `Error::OtherHost` by `remove`, `archive`, `restore` and
  `set_host_data`, before anything is written. `add` and the port writes
  do not check the owner, and keep the record's host data. mxv reports it as
  `mxv::workspace::other_host` and names the owner.
- A restore without a hook refuses an archive that holds host files with
  `RestoreRefusal::HostHookMissing`, which mxv reports as
  `mxv::restore::host_hook_missing`.

### Changed

- A workspace record that holds host data is written at version 5, and an
  archive record that holds host data or files at version 4
  (`HOST_ARCHIVE_VERSION`; one without them stays at
  `NO_HOST_ARCHIVE_VERSION`, 3). Records and archives without them keep
  their versions and bytes, so mxv's own are
  unchanged and an older mxv still reads them. multiverse 0.6.0 and older
  refuse a version-5 record instead of rewriting it without the host's
  data.

## [0.6.0] - 2026-11-22

### Added

- multiverse has a host profile, `multiverse::Host`, which holds every name
  that a program built on multiverse leaves on disk, in git and in docker.
  `Host::mxv()` holds mxv's names. `Host::named(name)` derives another
  profile from a name of at most 32 bytes of lowercase letters, digits and
  dashes: the manifest file `<name>.toml`, the reserved unit prefix
  `<name>-`, the git namespace `refs/<name>/`, the suffixes
  `.<name>-removing` and `.<name>-archiving`, the author and message of the
  work-in-progress commit, and the docker label prefix `<name>.`.
  `with_manifest_file`, `with_proxy_domain` and `with_agents_text` override
  the manifest file, the proxy domain below `.localhost` and the generated
  `AGENTS.md`. A bad name or value returns `BadHost`.
- `Workspaces`, `Archives`, `Runs`, `Proxy` and `Store` have `with_host`,
  and each defaults to `Host::mxv()`. `Runs::with_host` gives phase the
  profile's label prefix. A host lists, prunes, sweeps, restores
  and deletes only its own references, folders and docker objects, so two
  hosts can share a mirror and a docker daemon. `Archives` refuses an
  archive record whose references lie in another host's namespace.
- Each `Workspaces` method that takes an `Archives` refuses one of another
  host with `Error::HostMismatch` before it reads or writes anything. mxv
  reports it as `mxv::workspace::host_mismatch`, a defect to report,
  because mxv gives both `Host::mxv()`.
- `health::classify_for` classifies the records of a given host, so an
  archive that the host started reads under the host's own folder suffix.
  `health::classify` classifies mxv's.

### Changed

- The public constants `MANIFEST_FILE`, `RESERVED_PREFIX`, `proxy::DOMAIN`,
  `AGENTS_FILE`, `KEPT_NAMESPACE` and `WIP_MESSAGE` keep their values, which
  are mxv's profile. mxv's output, references, folders and labels are
  unchanged.
- `Backend::unpushed_commits`, `orphans`, `write_wip`, `concealed` and
  `local_only_commits` take a `&Host`. `write_wip` takes the host in place
  of the commit message, and writes the host's message and, when git has
  no identity of the person, the host's author. A `Backend` outside this
  repository adds the argument to each of these methods.
- A manifest under any host refuses unit and port names that start with
  `mxv-` as well as the host's own prefix, because `Runs` adds its internal
  apps and ledger ports, such as `mxv-services` and `mxv-aws`, under that
  prefix for every host.

## [0.5.1] - 2026-11-22

### Added

- mxv-phase has `LabelPrefix` and `Phase::with_labels`, which set the
  prefix of the labels on phase's docker containers and volumes.
  A prefix is a name of at most 32 bytes that starts with a lowercase
  letter and holds lowercase letters, digits and dashes, followed by a dot.
  `LabelPrefix::new` refuses any other name with `BadLabelPrefix`, whose
  message states this rule.
  `LabelPrefix::mxv()` is `mxv.`, the default, so mxv's labels are
  unchanged. phase's sweep lists, stops and deletes only objects that
  carry its own prefix.

## [0.5.0] - 2026-11-22

### Added

- mxv-phase's `http` readiness probe can expect one exact status and can
  check the response's JSON body. `ProbeCheck::Http` has two optional
  fields: `status`, the one status that passes, and `json`, a list of
  fields named by JSON pointer (RFC 6901) that must be present or equal a
  scalar. `ProbeCheck::http_expecting` builds such a check, and
  `HttpStatus`, `JsonExpectation`, `JsonPointer` and `JsonScalar` are new
  public types. A probe with `json` reads at most 65,536 bytes of body as
  sent, counting a chunked body's framing, and a longer body fails the
  attempt. The plan refuses a status outside 100 to 599, a malformed
  pointer, more than 32 expectations on one probe and an expected string
  longer than 1,024 bytes. A probe that sets neither field
  passes on any 2xx as before, and its plan has the same JSON and digest,
  so an upgrade restarts no running process. mxv's manifest and output are
  unchanged.

### Fixed

- A git command, a docker command, or the check command of a manifest's
  secret whose descendant keeps its output open no longer holds mxv until
  that descendant exits. mxv returns at most about one second after the
  command itself exits.
- `mxv run` and its listing of mise tasks read a checkout's tasks when a
  process that the mise config starts in the background keeps mise's output
  open. Before, mxv waited 30 seconds and then said that mise did not list
  the tasks.
- `mxv up` and `mxv restart` stop a cancelled secret write or readiness
  probe within a few milliseconds. Before, they took up to 50 ms or 20 ms.

## [0.4.0] - 2026-11-20

### Added

- `mxv list`, `mxv list --archived`, `mxv show`, `mxv new` and `mxv add`
  print each workspace's stable id in the field `id`. `id` is a long column,
  so it appears with `--long`, `--full` or `--fields`, such as
  `mxv list --json --fields name,id,path`. Plain `mxv list` and its table
  are unchanged. `id` is null for a record that an mxv before stable ids
  wrote and no mxv has written since, for a record that mxv cannot read,
  for an archive that holds no id, and in a dry run of `mxv new`. Reading a
  record never mints its id.
  The schemas `mxv/list/v1`, `mxv/show/v1`, `mxv/new/v1` and `mxv/add/v1`
  gain the field.
- `mxv sweep` archives each workspace whose change has merged, deletes its
  directory, build output and docker volumes, and reports the disk space it
  freed. A workspace counts as merged when every checkout that holds a commit
  of its own is merged, either because the branch is contained in its base
  after a fetch and origin holds the branch under its own name, or because
  `gh` shows a pull request of that branch merged into its base at its
  `HEAD`. A workspace with uncommitted changes, a stash or a detached
  `HEAD` stays, with a row that says why. `mxv new` runs the same sweep first,
  without a question, unless `--no-sweep` is given, and a failed sweep only
  warns. That sweep starts no new decision after 45 seconds and keeps the
  workspaces it has not reached. `mxv new --board-mount BOARD:PATH` records
  a board mount that the sweep updates with `board -C BOARD mount update
  PATH` after it archives the workspace. The workspace record gains an
  optional `board_mounts` list. Each row lists the checkouts whose
  uncommitted work the archive kept as work-in-progress commits, which
  `mxv restore` puts back, and the archive's warnings.

## [0.3.0] - 2026-11-20

### Added

- A process in `mxv.toml` may name the starmap file that declares its
  variables with `starmap = "<path>"` in its `[processes.<name>]` table, for
  tools such as jumpgate that read the manifest. The path is relative to
  the top of the checkout, whatever the process's `cwd`. An empty path, a
  path that starts with `/` and a path with a `..` part fail with
  `mxv::manifest::invalid` and the line. A file that is missing, is a
  symbolic link, is not a regular file or leaves the checkout through a
  linked directory fails each command that reads the manifest to act,
  such as `mxv up`, with the new code `mxv::manifest::starmap_file`, which
  names the unit, the file and the line. `mxv down` still stops every running
  unit then, and `mxv status` still lists them and reports the code in
  `manifest_error_code`. mxv does not read the file. Before this release
  the key failed with `mxv::manifest::unknown_key`.
- A manifest declares the credentials its work needs as `[secrets.<name>]`
  tables with a `check` command and a `sign_in` command line. `mxv preflight`
  runs each check, which should be the real command that uses the credential,
  and lists every sign-in that is needed in one message. `mxv new`,
  `mxv restore` and `mxv up` print that message as one warning once the
  workspace exists. A check command comes from the repository, so mxv runs it
  only after a person approved that command line at a terminal through
  `mxv preflight`, and the warning names each check that was not run. mxv
  discards each check's output, so no credential value is printed, stored or
  passed on. A manifest that used `[secrets]` before this release
  failed with `mxv::manifest::reserved`, and now needs the new form.

### Changed

- A `dynamodb` service runs in `mxv-services`, a host process that serves
  DynamoDB in memory with Dynoxide 1.7.0, which mxv embeds, in place of the
  DynamoDB Local container `mxv-dynamodb`. A manifest whose services are
  all `dynamodb` needs no Docker. Processes receive the same endpoint,
  region and placeholder-key variables on the same port, `mxv-dynamodb`.
  `mxv up` and `mxv status` list `mxv-services` as a process, and
  `mxv logs mxv-services` prints the address it listens on. Run
  `mxv down` in a workspace whose DynamoDB Local container runs before its
  first `up` with this version, so the container gives up the port
  `mxv-dynamodb` that `mxv-services` listens on. That `up` creates the
  tables again.
- A DynamoDB request needs an `X-Amz-Date` or `Date` header beside its
  `Authorization` header, as the AWS SDKs send them. A hand-written request,
  such as one from curl, that sent only `Authorization` is refused.
- An item whose `ttl` attribute has passed is never deleted, and reads
  return it until `mxv-services` stops.
- Library: `ServiceBackend::Dynamodb` is now `ServiceBackend::Services`,
  whose app is `SERVICES_APP`. `ServiceKind::port` names the ledger port of
  a kind, and `ServiceBackend::is_container` says whether a backend runs in
  a container. `DYNAMODB_IMAGE`, `ServiceBackend::image` and
  `ServiceBackend::container_port` are gone. `Runs::with_provisioner` is
  now `Runs::with_own_command`, whose words stop before `provision`.
- `mxv remove` refuses with `mxv::remove::in_use` when a process that mxv
  did not start, such as a command from `mxv exec` or `mxv run` or an agent
  session, works in the workspace, and names the process. `--force`
  overrides the refusal and names the process in its question. A script that
  removes a workspace while its own child runs inside it needs `--force`.
- Library: `Repaired` is exhaustive, so a match on it names every kind of repair.

### Fixed

- The `mxv proxy` routes listing names the host label that two workspaces
  share in its note on a shadowed route, also when the route's name holds
  `_`, `.` or an upper-case letter, such as `api_v2`. The note used to show
  no label for those names.
- An archive whose restore mark names a reference outside `refs/mxv/kept/`,
  or a repository that is not the source of one of its checkouts, is
  reported as a corrupt archive. `mxv restore`, `mxv repair` and
  `mxv remove --archived` no longer delete such a reference, such as a
  branch of yours.

## [0.2.0] - 2026-11-18

Version 0.2.0 was not released as binaries, and 0.3.0 holds its changes.

### Added

- A manifest's `routes` list names ports that serve HTTP, and mxv serves
  each at `https://<port>.<workspace>.mxv.localhost` through one Caddy for
  all workspaces. `mxv up`, `restart`, `down`, `remove`, `archive`, `restore`
  and `ports reset` keep the routes in line with the workspace records, and a
  failure to do so is a warning with an error code and never fails the verb.
- `mxv proxy status`, `start`, `stop` and `trust` operate the proxy. The
  config keys `proxy_http`, `proxy_https` and `caddy` set its addresses and
  program. `mxv proxy trust` needs a terminal and a confirmation.
- A process or container can list `hosts` in its manifest, and the proxy
  serves the route that it listens on at each extra name too. When two
  workspaces list a name, the workspace whose name sorts first serves it. mxv
  looks each name up after `mxv up`, `restart` and `restore`, and prints the
  `/etc/hosts` line to add when it does not resolve to this machine; it never
  writes the file.
- Host processes and tasks of a workspace with a served route receive
  `MXV_DOMAIN`, `MXV_HOST_<PORT>` and `MXV_URL_<PORT>`, and a process that
  listens on a served route also receives `MXV_HOST` and `MXV_URL`.
- `mxv proxy install` finds Caddy, starts it, with the routes there are or
  with none, and asks a person to trust its certificate authority. Running it
  again changes nothing that is set up, and it never stops a Caddy that runs.
  The check marks `caddy runs` failed when Caddy holds other routes than the
  records give, and every row and recovery that tells a person to edit the
  config file names the file mxv reads, including under `XDG_CONFIG_HOME`.
  mxv refuses a Caddy whose version has no numeric major and minor, such as a
  development build that prints `devel`, with `mxv::proxy::caddy_missing`,
  and the check marks the `caddy` row `missing`.
  `mxv proxy check` reads what the proxy needs, prints a row for each and
  exits with `mxv::proxy::check_failed` when one is missing or failed. The
  library gains `Proxy::check`, `Proxy::ensure_running`, `Proxy::caddy`,
  the `Resolver` trait with `SystemResolver`, `missing_hosts` and `hosts_line`.
  A host lookup that takes more than two seconds is `unknown` in the check and
  prints no `/etc/hosts` line. The check marks an authority whose trust mxv
  cannot read as `unknown`, which does not fail it. `mxv up` prints a note
  for the manifest of the workspace it ran when the routes leave it out, and
  names each running workspace that lost a route to the workspace it started, with the `mxv restart` command that gives it the current
  variables.
- `.github/workflows/proxy.yml` runs the tests that start a real Caddy, with
  the Caddy release pinned by digest. It is not a required check.

### Changed

- mxv and phase write their records and files and take their locks through
  crumbkit-durable. A lock file that mxv creates from now on has mode 0600
  instead of the umask's bits; an existing lock file keeps its mode. A
  symbolic link where a lock file goes is refused with
  `mxv::file::unwritable` instead of followed. A command that waits for a
  lock notices its release within 5 ms instead of 50 ms, and the length of
  the wait does not change. A write that replaces a whole file, such as a
  workspace record, `AGENTS.md`, the manifest, an archive record or a run
  record, now behaves better in three ways. Two such writes of one file at
  once in one mxv both succeed. A temporary file that a crashed mxv with the
  same process id left no longer makes the write fail. A failed write names
  the file it was writing instead of its hidden temporary file. The
  temporary file of such a write is now `.<name>.<pid>.<n>.tmp`, and phase
  leaves one that a crash left in place instead of deleting it on its next
  write. The first write of a workspace record and the writes that copy
  archived files keep their old temporary file, so a leftover of the same
  process id still fails them, and their errors still name that file.
- mxv builds on crumbkit 0.6.0 and deadband 0.4.0, which read and print
  durations with jiff in place of humantime, so RUSTSEC-2026-0542 no longer
  applies to mxv. `mxv self usage --since` now reads `3mo` and `1y` as
  calendar months and years, and refuses a capital `M`, `0`, a fraction such
  as `1.5d` and a negative age such as `-1h`. `mxv self runs list` and
  `mxv self figures list` take `--context`, and `mxv self runs list --long`
  adds the `lock_ms` and `context` columns. The `mxv skills` commands name
  mxv in their help and examples. A command line that names a group without
  its subcommand, such as `mxv skills`, prints the group's help and exits 0.
  The help of a listing that shows only problem rows by default says it also
  shows warning rows. The failure object in every JSON document schema gains
  the optional `sentence` and `causes` members and the recovery step kinds
  `program` and `after`; it drops nothing. deadband 0.4.0 asks its daemon for
  beats, so when a deadband 0.4 daemon queues an mxv build and then sends no
  line for 16 seconds, mxv stops waiting and starts the build; before, it
  waited with no deadline.
- `mxv list` names a workspace that a killed `mxv new` left in the `creating`
  state, with the repair `mxv remove NAME`, and `mxv new` of that name fails
  with `mxv::workspace::creating` instead of `mxv::workspace::exists`.
- `mxv restore` writes a mark into the archive's record, in the optional
  field `restoring`, before each step that creates something. When a restore
  dies, the next `mxv restore` of the name deletes what the mark lists and
  restores again, instead of refusing with `mxv::restore::name_taken`, and
  `mxv repair NAME` deletes it without restoring, with the new state
  `undone` that names the directory. `mxv list` shows the new problem "the
  restore stopped before it finished, and left what it made". mxv deletes a
  directory at the workspace's path only when the mark says the restore made
  it, or when the directory is empty. The archive record stays at version 3.
  `mxv remove --archived NAME` on an archive that holds a mark deletes what
  the stopped restore made before it deletes the record, and a repair, a
  restore or a removal keeps the mark when something it made cannot be
  deleted. When the mark says the restore made the directory and the
  directory holds an entry that the mark does not account for, such as a
  file that the person put there afterwards, `mxv repair NAME`,
  `mxv restore NAME` and `mxv remove --archived NAME` delete nothing, keep
  the mark and fail with `mxv::restore::stopped_holds_other_files`, which
  names each such entry. Their dry runs refuse the same way, and
  `mxv remove --archived` refuses before it asks. The mark accounts for each checkout that the
  restore started, with everything inside it, and for `AGENTS.md`, the
  manifest, the marker and the archive's root files once the restore marked
  them as written. The `directory` field of the repair result and the question name
  the workspace's directory only when the repair deletes it, and the question
  and dry run of `mxv restore` say that the run first deletes what a stopped
  restore left.
- `mxv repair NAME` abandons an archive that stopped before it deleted any
  checkout: it deletes the archive's record, pins and ignored-files tar, and
  the workspace is `live` again with every checkout as it was. The result
  has the new states `abandoned` and `would_abandon`. `mxv list` names
  `mxv repair NAME` for such an archive, with the new problem "the archive
  stopped before it deleted any checkout", where it named
  `mxv archive -w NAME`, which still carries the archive on. `mxv restore`
  and `mxv remove --archived` of the name name `mxv repair NAME` too. A
  refused `mxv archive`, such as one that found a file written while a
  checkout was moved aside, abandons its archive in the same way and still
  reports the refusal. An archive that has deleted or moved aside a
  checkout keeps `mxv archive -w NAME`.
- `mxv up` and every other verb that reads the manifest refuse `ready = { log = "" }`
  with `mxv::manifest::invalid` and the line of the `log` key. Before, phase
  refused the empty pattern only when it checked the plan, with no line.
  `multiverse::LogPattern` is now `phase::LogPattern`, and phase exports
  `LogPattern` and `BadLogPattern`. The `multiverse` crate no longer depends on `regex`.
- `mxv repair NAME` deletes an archive that a restore already rebuilt only
  when it is the archive the person confirmed. When another archive of the
  name needs that repair by the time the lock is held, the repair reports
  `mxv::repair::changed` and deletes nothing.
- The library's `Workspaces::finish_archive` is private to the crate, so a caller outside it cannot mark an archive of any
  state as archived. `Lifecycle::archive` and `Lifecycle::finish` still
  finish archives.
- `CheckoutRemoval` holds what only a worktree or only a clone has in
  `kind`, a `RemovalKind`: a worktree's `stray_commits`, `unlock` and
  `partial`, or a clone's `lost` commits and `stashes`.
  `CheckoutRemoval::lost_commits` returns the count that `stray_commits`
  held for both kinds.
- `mxv restore` and `mxv repair NAME` take the workspace lock, plan again
  and act through the library, in `Lifecycle::restore` and
  `Lifecycle::repair`. A second `mxv restore` that waited for the lock
  while the first one brought the workspace back reports `unchanged` and
  exits 0. Before, it failed with `mxv::restore::name_taken`. A restore
  whose archive another archive of the same name replaced after the
  question builds nothing and fails with `mxv::restore::changed`. Before,
  it restored the new archive. The library gains `Lifecycle::restore`,
  `Lifecycle::repair`, `Restoration`, `Repairing` and `RepairDone`.
- `mxv archive` holds the workspace's lock from its second plan, after the
  question, until its last write, and it asks without the lock. Before, it
  took the lock before its first plan and held it through the question, so
  an `mxv up` of the same name failed with `mxv::workspace::busy` until the
  person answered. Now `mxv up` runs while the question is open. When a
  unit runs that the question did not name, when docker holds a volume
  that it did not name, or when the workspace or the archive to finish is
  another one, the command changes nothing and fails with
  `mxv::archive::changed`. A second `mxv archive` of an unfinished archive
  finishes it, and one of a finished archive reports `unchanged`. With
  `--delete-volumes`, every question of an archive names the docker
  volumes that it deletes, and the finish path of an archive that an
  earlier run left unfinished asks before it deletes them, so a script that
  runs `mxv archive -w NAME --delete-volumes` without a terminal needs
  `--yes` there. The library gains `Lifecycle::plan_archive`,
  `Lifecycle::archive`, `Lifecycle::finish`,
  `Lifecycle::with_in_use`, `Archived`, `Finished`, `Finish`, `FinishDone`,
  `RetireDone` and `InUse`, and `VolumesAsked::with_units`.
- `mxv remove` holds the workspace's lock from before it stops the units
  until after it deletes the last docker volume, and `mxv new` holds it from
  before it writes the record until it has copied the ignored directories.
  Before, `mxv remove` took the lock only to stop units and `mxv new` took
  none, so `mxv remove --force` could delete the checkouts under a running
  `mxv up`, and `mxv remove` could delete the checkouts that `mxv new` was
  making. A command that meets the held lock waits 5 seconds and fails with
  `mxv::workspace::busy`, and `mxv new` of a name that a workspace holds
  still fails with `mxv::workspace::exists` at once. `mxv remove` also reads
  the workspace again under the lock and fails with
  `mxv::workspace::changed`, before it stops anything, when the record is
  another one than the question was about or docker holds a volume that the
  question did not name. With `--delete-volumes`, the question of `mxv
  remove` names the docker volumes that it deletes. The library gains
  `Lifecycle`, `RemoveAsked`, `Removed` and `RemovalDone`.
- `mxv remove --archived` reads the archive again once it holds the
  workspace's lock, and deletes only the archive that the question was
  about. Before, it passed the archive that it read before the question to
  the deletion, so a person who restored the workspace and archived it
  again while the question was open lost the record of the new archive, and
  its references and its tar of ignored files stayed with no record. Now,
  when another archive holds the name, when the archive is no longer
  finished, or when docker holds a volume of it that the question did not
  name, the command deletes nothing and fails with the new code
  `mxv::archive::changed`. With `--delete-volumes`, the question names the
  docker volumes that it deletes. The library gains
  `Lifecycle::delete_archive`, `Lifecycle::delete_archive_held`,
  `Lifecycle::volumes_in_use`, `VolumesAsked` and `ArchiveDeleted`;
  `Lifecycle::new` takes the archives, and `Removed` is no longer
  `#[non_exhaustive]`.
- The help of `mxv skills install`, `check` and `print` and of `mxv skills`
  takes crumbkit's wording: "this tool's skills" in place of "mxv's skill",
  and crumbkit's examples.
- On macOS, mxv finds the deadband daemon's socket in the per-user
  temporary directory, where the launchd daemon listens, before `TMPDIR`.
  Before, a shell whose `TMPDIR` differed from that directory made mxv find
  no daemon and build without admission. `DEADBAND_SOCKET` and
  `DEADBAND_SOCKET_DIR` still win.
- A library error that mxv gives no next step of its own now offers
  crumbkit's retry. Its text is `run the same command again later`, and in
  JSON its next step has the kind `retry`. Before, it was a hint whose text
  was `run the command again`.
- mxv builds on crumbkit 0.5.0 and deadband 0.4.0-alpha.1, and the output
  of these commands changes with it:
  - `mxv list`, `mxv list --archived` and `mxv schemas list` print their
    next step on two lines, a sentence and then the command. In JSON, the
    `text` of a `next` entry holds the sentence.
  - The rows of `mxv skills install` and `mxv skills check` gain a `skill`
    column, and `mxv skills print` gains a `skill` field.
  - `mxv self usage`, `mxv self figures list` and `mxv self runs list`
    accept `--exclude-program`, which leaves out the runs that a program
    with the given name marked.
  - The help of `mxv completion install` and `mxv completion check` gives
    `linked to /path/to/target.fish` as the example of a reason.
  - The help of `mxv skills install` and `mxv skills check` describes the
    `path` and `reason` columns in crumbkit-skills 0.5.0's words.
  - The declaration of `root-verbs` in the opt-out report says that root
    help lists each verb under the heading of the root goal that names it.

- The lock that a command takes on a workspace is the file
  `$XDG_STATE_HOME/mxv/locks/<name>.lock`, which no command deletes. Before,
  it was `$XDG_STATE_HOME/mxv/runs/<name>/.lock`, which `mxv archive`,
  `mxv remove` and `mxv repair --orphans` deleted with the run directory, so
  a second command of the name could take the lock while the first still
  held it. A second `mxv archive` of a workspace whose archive is still
  deleting its volumes now fails with `mxv::workspace::busy`. An older mxv
  locks the old file and this one the new file, so a command of each
  version does not wait for the other. Let running mxv commands finish
  before an upgrade or a rollback. `runs/<name>/.lock` files that an older
  mxv left are never opened, and the next archive or removal of the name
  deletes them.
- `Store::create`, `Store::update`, `Store::advance` and `Store::repoint`
  refuse a workspace whose checkout is not made the way its kind says, a
  clone without a mirror or a worktree with one, with the new error
  `MismatchedCheckout`, and change nothing in memory or on disk. Before,
  the store wrote such a record, and the next read refused it as corrupt.
  mxv reports the error as `mxv::workspace::mismatched_checkout`, a defect
  of mxv to report. No command builds such a record.
- `Runs::lock` returns a `WorkspaceLock`, which keeps the name of the
  workspace it locks, in place of `Lock`. `Runs::build`, `Runs::up`, `Runs::down`,
  `Runs::reset_ports`, `Runs::prepare_task`, `Lifecycle::delete_archive_held`
  and `Lifecycle::finish_held` refuse a lock of another name with the new
  error `WrongLock` and do nothing. mxv reports it as
  `mxv::workspace::wrong_lock`, a defect of mxv to report. No command
  passes such a lock.
- A workspace's record stores its state: `creating` from the first write
  of `mxv new` until its last write, then `live`. `mxv restore` writes
  `live`. A record without a state, which an older mxv wrote, reads as
  `creating` when it is a workspace of clones whose checkouts all lack a
  commit, and as `live` otherwise. The next write of the record by any
  command, such as `mxv pin`, stores the state that was read. A worktree
  workspace whose `mxv new` stopped partway now reads as `creating`, where
  before it looked finished. `up`, `restart`, `ports reset`, `run`,
  `exec`, `pin`, `unpin`, `add`, `archive` and `clean` refuse a `creating`
  workspace with `mxv::workspace::creating`, in place of
  `mxv::checkout::incomplete` for a workspace of clones, and its hint names
  `mxv remove NAME` and then `mxv new`. `mxv reclaim` keeps it with a
  reason, and `down`, `status`, `show`, `logs` and `remove` work on it. A
  write fails with `mxv::workspace::state_changed`, and writes nothing,
  when another command changed the record's state after this one read it.
  The library gains `WorkspaceState`, `Workspace::state`, `Store::advance`,
  `AddOutcome::Creating`, `ArchiveRefusal::Creating` and the errors
  `StateChanged` and `TransitionRefused`. `Workspace::new` returns a
  `creating` record.
- `mxv archive` writes the workspace's record as `retiring` with the
  archive's id before it writes the archive record, and writes the archive
  record as `retired` once every checkout is retired, before it deletes
  the workspace's record. Every archive record is now version 3, which an
  older mxv refuses as newer. A version 2 record that says `retiring`
  counts as retired when no workspace of its name is the one it archives.
  An archive that stopped while `retiring`, whose workspace was then
  removed, can no longer be finished: `mxv archive -w` refuses with
  `mxv::archive::workspace_removed`, `mxv list --archived` names the
  problem, and `mxv repair` moves it aside. `mxv remove` of a `retiring`
  workspace warns about the archive record that stays. An archive that
  lost the head pin of any checkout now counts as pins gone, where before
  it needed to lose every one. `mxv remove --archived` refuses a `retired`
  archive. A record and a version 3 archive that both lack a stable id are
  two workspaces. A write of a record without a stable id gives it none
  while a version 2 `retiring` archive without a workspace id, or an
  archive record that cannot be read, holds its name, and `up`, `restart`
  and `run` then refuse with `mxv::workspace::archive_unfinished`. An
  archive id that is not 32 hexadecimal digits makes its record corrupt.
  The library gains `ArchiveId`, `ArchiveState::Retired`,
  `WorkspaceState::Retiring`, `Store::repoint`,
  `ArchiveRefusal::WorkspaceRemoved`, `Problem::ArchiveWorkspaceRemoved`
  and the error `ArchiveUnfinished`, and `Archive::id` is an `ArchiveId`.
- A workspace record whose checkout does not match the record's kind, a
  checkout of a workspace of clones without a `mirror` or a checkout of a
  workspace of worktrees with one, now reads as corrupt and lists as a
  record that cannot be read. An archive record whose checkout does not
  match the archive's kind reads as corrupt in the same way. The library's
  `Checkout::mirror` field becomes `Checkout::made`, a `Made` that is
  `Clone` with its mirror or `Worktree`; `Checkout::mirror()` returns the
  mirror, and `Checkout::new` takes the `Made`. The record on disk is
  unchanged.
- `mxv restore` and `mxv remove --archived` of an unfinished archive name
  `mxv repair` in their hint when `mxv list --archived` names it as the
  repair, such as for an archive whose workspace was removed before it
  retired every checkout, and `mxv archive -w` otherwise.
  `mxv::archive::name_taken` beside a newer workspace says that `mxv
  repair` moves aside an archive that stopped before it retired every
  checkout. `mxv remove` also warns about a stopped archive whose workspace
  id matches the removed record, as when an older mxv dropped the record's
  state. The library's `health::same_workspace` is public.
- A fetch from an SSH origin never waits on a question from ssh. mxv sets
  `SSH_ASKPASS_REQUIRE=force` and `SSH_ASKPASS=false` beside
  `GIT_TERMINAL_PROMPT=0` on every git command, so ssh fails at once where it
  would have asked for a passphrase or about a host key. The SSH command that
  a person set in `GIT_SSH_COMMAND`, `core.sshCommand` or `GIT_SSH` is kept.
  A person's own `SSH_ASKPASS` program no longer runs for mxv's git commands.
- A fetch that ssh refuses fails with `mxv::ssh::authentication_failed`,
  `mxv::ssh::host_key_unverified` or `mxv::ssh::host_key_changed`, whose
  fields name the remote, the host and ssh's line, in place of
  `mxv::mirror::fetch_failed` or `mxv::git::failed`. A script that matched
  `mxv::mirror::fetch_failed` for such a failure reads the new codes. The
  library's `Error` has the variant `SshRefused`, the method `ssh_host`, and
  the enum `SshRefusal`.
- No lifecycle verb fetches unless a person passes `--from-origin`. `mxv remove`
  and `mxv archive` no longer fetch origin before they count a clone's
  unpushed commits, so they work offline, and a refusal for unpushed commits
  names how long ago the clone's mirror last fetched. The count treats a head or tag that the mirror holds as pushed, and a note as unpushed, because the mirror holds no notes. Clones made by earlier versions keep their `refs/mxv/origin/` copies of tags and notes, which still count as pushed. The code
  `mxv::checkout::origin_unreachable` is gone.
- `mxv restore` refuses with the new code `mxv::restore::mirror_missing` when a
  clone's mirror is gone, lists what only that mirror held, and changes
  nothing. `mxv restore NAME --from-origin` makes a new mirror and rebuilds
  each checkout at the archived commit when origin holds it, else at the
  archived branch's tip on origin, else at origin's default branch. It lists
  each pin it could not restore as lost, in the new `lost_pins` field of the
  result, and then deletes the archive.
- `mxv archive`, `mxv restore` and `mxv remove` succeed with nothing to do
  when their goal already holds, and their documents gain a `state` of
  `done`, `planned` or `unchanged`. `mxv archive -w NAME` of a name that
  only a finished archive holds lists the archive's pins and names
  `mxv restore NAME`, where it refused with `mxv::archive::name_taken`.
  `mxv restore NAME` of a name that a workspace holds and no archive needs
  restoring exits 0. When an earlier restore stopped after it rebuilt the
  workspace and before it deleted the archive, so the archive has the
  workspace's stable id, `mxv restore` asks and then deletes the archive
  with its pins, which its new `stale_pins` field names, where it refused
  with `mxv::restore::name_taken`. It still refuses when the workspace's
  directory or a checkout's directory is gone, because the archive may
  then hold the only copies of the workspace's files, and `mxv repair`
  keeps such an archive too. When the records change after that question,
  `mxv restore` deletes nothing and fails with the new code
  `mxv::restore::changed`. `mxv remove NAME` of a name that no
  workspace has, and `mxv remove --archived NAME` of a name that no archive
  has, exit 0, where they failed with `mxv::workspace::not_found` and
  `mxv::archive::not_found`. Their `Effects:` lines now say idempotent. The
  library's `ArchivePlanned::Unchanged` and `RestorePlanned::Unchanged`
  report these cases.
- `mxv archive` keeps a checkout's git state instead of refusing it. It
  keeps the staged and unstaged changes and the untracked files as two
  commits that only its pins name, so the branch and the index never move,
  and `mxv restore` puts them back uncommitted. It also keeps each stash,
  the other local branches of a clone, the tags that origin does not hold,
  the per-worktree references, and each commit that no branch reaches,
  which comes back as `refs/mxv/kept/<commit>`. The pin of `HEAD` is now
  `refs/mxv/archives/<id>/<folder>/head`, and an archive record of version
  1 still restores.
- An archive refuses only what it cannot keep: a paused merge, rebase,
  cherry-pick, revert or bisect, a repository that git does not track, the
  work of a submodule, a file marked skip-worktree or assume-unchanged with
  local edits, a file that git does not list, an ignored path that holds a
  repository or is a socket, an entry of the workspace's directory such as a
  socket, and a file over `archive_max_file`. The failure code is `mxv::archive::unkeepable`, which
  replaces `mxv::archive::unsaved_work`, and each line says what to do.
  `--force` loses only those items.
- `mxv archive` keeps each checkout's ignored files outside the disposable
  set, such as `.env`, in a private tar at
  `$XDG_DATA_HOME/mxv/archives/<id>/ignored.tar`, readable only by the
  person, and `mxv restore` writes them back with their modes. The archive
  record lists each entry's path, kind, size, mode and digest. `mxv restore`
  refuses a damaged entry with `mxv::restore::ignored_damaged`, and
  `--force` restores without it. A path that the rebuilt checkout already
  holds refuses with `mxv::restore::ignored_taken`. The archive result and
  the dry run name each ignored file kept and each disposable directory
  deleted with its size, and `mxv list --archived` has the new field
  `ignored`. The archive document gains the rows `ignored` and
  `disposable`, and the restore document gains `put_back[].ignored` and
  `lost`.
- The `mxv archive` document is version 2. It replaces `wip` with `kept`,
  which lists what the archive kept of each checkout. The `mxv restore`
  document gains `put_back`, which lists what the restore put back, and
  warns about each submodule that comes back uninitialised.

### Added

- `mxv list` and `mxv list --archived` gain a `repair` column, which names
  the command that fixes each broken row, and list the broken rows first. A
  workspace whose checkout directories are all gone names `mxv remove NAME`,
  unless the directory that holds the workspace is gone too, as on a disk
  that is not mounted.
  An archive that stopped before it finished names `mxv archive -w NAME`,
  and its problem now reads "the archive stopped before it finished". A
  record that mxv cannot read says to move the file aside by hand, and the
  row of an archive record that mxv cannot read is named by the archive's
  directory instead of `archive`. An
  unfinished archive whose name a newer workspace holds shows only in
  `mxv list --archived`, and no longer marks the newer workspace's row.
  The library's `multiverse::health::classify` finds these records.
- `mxv repair NAME` repairs the broken records that `mxv list` names it
  for, and `--dry-run` prints what it would do. It asks before it changes
  anything, and `--yes` repairs without asking. An unfinished archive whose
  pins are gone moves aside to the hidden directory `.NAME.<id>`, and
  nothing is deleted; that directory and the archive's
  `$XDG_DATA_HOME/mxv/archives/<id>/ignored.tar` stay until
  `mxv repair --orphans --delete-aside` deletes them. An older unfinished archive beside a newer workspace of the same name is
  finished under the name `NAME-YYYY-MM-DD`, so `mxv restore` of that name
  brings it back. An archive left beside the workspace that a restore of it
  rebuilt is deleted. The new problems read "the archive stopped before it
  finished, and its pins are gone" and "the restore stopped before it
  deleted the archive". `mxv archive -w` refuses to finish an archive whose
  pins are gone, with `mxv::archive::pins_gone`, and the recovery of
  `mxv::archive::name_taken` for an older archive now names `mxv repair`.
  A repair that stopped while it moved an archive to its dated name shows
  as "a repair stopped while it moved the archive to its dated name" on
  both records, with `mxv repair` of the older name, and `mxv archive -w`
  of either name refuses with `mxv::archive::rename_unfinished`. A repair
  whose records change after its question repairs nothing and fails with
  `mxv::repair::changed`, and an older archive whose dated names are all
  taken fails with `mxv::repair::names_taken`. A repair of a name whose
  archive record cannot be read fails with the read error. A repair that
  finishes a stopped rename holds the locks of both names.
  The library's `classify` now takes the backend that reads the pins, and
  `Workspaces::repair` carries out the repairs. phase exports its calendar
  functions as `phase::calendar`.
- `mxv repair --orphans` lists, with their sizes, the archives that a
  repair moved aside and the directories of ignored files whose archive no
  record names. Each holds the only copies of its files, so it is deleted
  only with `--delete-aside`, and `--yes` only skips the question. The
  listing and `--dry-run` write nothing. When an archive record cannot be
  read, the command fails with that record's error and deletes nothing.
  The `mxv/repair/v1` document gains an `orphans` list, and its `name` is
  null with `--orphans`. The library's `Workspaces::orphans` and
  `Workspaces::sweep_orphan` find and delete these items.
- `mxv repair --orphans` also lists the run files of a name that no
  workspace has and phase's run record and logs of a workspace id that no
  record holds, and deletes them after the person confirms. phase's sweep
  first stops the processes and removes the containers, networks and run
  volumes that the run record names. `--delete-volumes` also deletes the
  docker volumes that hold the data of such an id, before its logs, so a
  docker failure leaves the logs and the next sweep lists the id again.
  With `--delete-volumes` the listing also finds, by docker's workspace-id
  label, the volumes of an id that phase keeps nothing of, such as those
  that a removal stopped after it forgot the id leaves. Each is a
  `run_record` row whose path is its first volume's name, and a row's
  `volumes` names the volumes of its id. It counts only the volumes whose
  run-record label names this state directory, so it never lists those of
  another state directory, and it asks docker once for the whole listing.
  A docker that does not answer then fails the listing before anything is
  deleted, run files included. A directory of the
  archives without its own record is listed as kept and never deleted. A
  deletion that fails partway has the row state `partly_deleted`, and its
  `deleted` field names the paths that are gone. A row now carries `name`,
  `id`, `deleted` and `volumes`.
- `Runs::forget` deletes the logs of a workspace id only once phase's sweep
  removed its run record, so the logs stay while phase keeps the record.
  `mxv remove` and `mxv archive` then report a warning for each process
  that phase kept the record for, which says to stop that process.
- The config key `archive_max_file` sets the largest file of a checkout's
  uncommitted work that `mxv archive` keeps, such as `"1GiB"`. It defaults
  to 100 MiB.

### Removed

- `mxv archive --wip` is gone, because an archive keeps uncommitted work
  without a commit on the branch.

### Fixed

- An `mxv` command that is killed while it starts a process no longer leaves
  a keeper and an app that the run record does not name. The engine records
  the keeper before it tells the keeper to start the app, and a keeper that
  never hears that the engine recorded it starts nothing. An `up` whose keeper
  misses its handshake deadline now stops the app that the keeper had started,
  and reports `AppOutcome::StartUncertain` when it cannot stop it, with the
  app named in the record so that `down` finds it. While an old and a new
  `mxv` binary run side by side during an upgrade, one start can fail,
  because a keeper and an engine of different versions do not speak the same
  protocol; the next `up` starts the process.

- A command that waited for a workspace's lock while another command
  archived the workspace no longer writes the workspace's record back.
  `mxv up`, `down`, `restart`, `ports reset`, `pin`, `unpin`, `exec` and
  `run` fail with `mxv::workspace::not_found` when the record is gone once
  they hold the lock, and start or stop nothing. `mxv reclaim` keeps such a
  workspace with a reason and carries on, and `mxv remove --force` exits
  with the state `unchanged`. `Store::update` returns the new
  `Error::RecordMissing` when no record of the name exists, so only
  `Store::create` makes a record.
- phase treats a container or volume as its own only when its `mxv.run-record`
  label names its own run record. A second state directory that holds the
  same workspace id, such as a copy, no longer lists, deletes, mounts or
  replaces the first one's volumes and containers; `mxv up` fails with
  `mxv::docker::foreign_object` instead. A state directory reached by another
  path than the one that made its objects (a moved `XDG_STATE_HOME`, or one
  set through a symbolic link) now finds them foreign and keeps them; run mxv
  with the old path to reach them again.
- phase's sweep, `status` and volume-owner helper removal also match an object
  by its `mxv.run-record` label, as `up` does. `mxv remove`, `mxv archive` and
  `mxv repair --orphans` in a second state directory that holds the same
  workspace id no longer remove the first directory's containers, volumes or
  volume-owner helpers; the sweep reports them as gone, and `mxv status`
  there shows them as not running. A state directory reached by another path
  than the one that made its objects now leaves its containers running when
  `mxv remove` deletes its run record. `docker rm --force` of the containers
  that `docker ps --filter label=mxv.workspace-id=<id>` lists removes them.

## [0.1.1] - 2026-11-11

### Fixed

- The release binaries build again, because mxv no longer depends on an
  unmaintained TOML crate. Version 0.1.0 was tagged but never released.

## [0.1.0] - 2026-11-11

### Added

- `deadband status` and `deadband top` show the workspace of each job that
  mxv admits and of each job that a person runs by hand inside a workspace.
  mxv names the workspace in every build and task it asks deadband for, and
  `mxv new`, `mxv add` and `mxv restore` write an empty file
  `.deadband-workspace` in the workspace's directory, which deadband finds
  by walking up from a job's directory. `mxv up`, `mxv restart`, `mxv run`
  and `mxv exec` write the file when it is missing, so a workspace made
  earlier gains it, and warn when they cannot. `mxv remove` and
  `mxv archive` delete an empty marker, and `mxv restore` writes it again.
  `.deadband-workspace` is no longer allowed as a checkout's folder. mxv
  now needs the deadband commit that names workspaces, crumbkit/deadband#19.

- `mxv completion install` writes mxv's shell completion where the shell loads
  it, for bash, zsh and fish, with `--shell` naming the shell when `SHELL`
  does not. `mxv completion check` exits with 1 when the installed file is
  missing or differs, and `mxv completion print` prints the registration
  script. mxv also answers a shell's completion request, which a shell makes
  by running mxv with `COMPLETE` set to its name. mxv now builds on crumbkit
  0.3.1 with its `complete` feature.
- `mxv skills install` writes mxv's agent skill into each agent skills
  directory that exists, `~/.claude/skills`, `~/.agents/skills` and
  `$CODEX_HOME/skills`, or into the directory that `--dir` names.
  `mxv skills check` exits with 1 when an installed copy is missing or
  differs from the installed mxv's, and `mxv skills print` prints the skill.
  The skill is crates/mxv/skill/SKILL.md, embedded in the binary.
- `mxv self runs list` prints each run in mxv's usage log, grouped by
  session, as the `mxv/self-runs-list/v1` document. mxv now builds on
  crumbkit 0.3, so the figures of `mxv self figures list` also give each
  command `p50_ms`, `p50_out_bytes` and `cut_short`, and a failure's JSON
  recovery can have the kind `terminal`, which names a command that a person
  must run in a terminal.
- `mxv exec` takes no UNIT to run a one-off command on the host in a
  workspace, as `mxv exec -- COMMAND`. The command needs no running unit and
  no `mxv.toml`. It receives the workspace's ports and every service's
  variables, and mxv starts no services or units. `--repo CHECKOUT` chooses
  the checkout it runs at the top of, and otherwise it runs in the current
  directory when that is inside a checkout. It takes one place from deadband,
  and `--no-gate` asks deadband nothing. `mxv exec UNIT` behaves as before and
  refuses both flags.
- `mxv archive` removes a workspace's directory and name and keeps each
  checkout's commit in a reference under `refs/mxv/archives/`, and
  `mxv restore` rebuilds the workspace at those commits with the same stable
  id, so its docker volumes attach again. `mxv list --archived` lists the
  archives and `mxv remove --archived NAME` deletes one. mxv writes archives
  to `$XDG_STATE_HOME/mxv/archives`, and a tool that read the failure code
  `mxv::command::unbuilt` no longer sees it. The JSON document of `mxv list`
  has the new fields `archived` and `local_only`, and the document of
  `mxv remove` has the new field `pins`. An archive refuses and names an
  untracked nested repository, a submodule's unsaved work, a
  skip-worktree or assume-unchanged file with local edits, a file that git
  does not list, a commit that only an unusual reference keeps, and a paused
  git operation. The new failure
  codes `mxv::archive::record_too_large` and
  `mxv::archive::volumes_in_use` report an archive record over 1 MiB and
  docker volumes that a live workspace uses.
- mxv-phase has a `sandbox` feature, on by default, that applies the
  operating system's sandbox through nono. A program that links mxv-phase
  with `default-features = false` builds without nono, and with it without
  serde_json's `preserve_order`, which nono turns on for the whole build.
  In such a build an app that declares permissions runs unsandboxed, `exec`
  runs its command unsandboxed, the launcher refuses `--sandboxed`, and
  `status` gives the reason "phase was built without its sandbox feature".
- `[containers.<name>] owner` in `mxv.toml` sets the owner of the
  container's named volumes. Its value is a numeric `uid` or `uid:gid`, such
  as `"999:999"`, or `"keep"`. mxv refuses a name, a malformed value, the id
  4294967295 and an `owner` on a container that mounts no volume when it
  reads the manifest. mxv-phase has a public `is_volume_owner` function that
  says which values a plan accepts.

### Removed

- mxv no longer reads, stops or reports what a version from before phase
  started. On each workspace that such a version started, run
  `mxv down -w <WORKSPACE>` with that earlier mxv before you upgrade. After
  the upgrade mxv ignores the run files under
  `$XDG_STATE_HOME/mxv/runs/<WORKSPACE>/` and `mxv remove` deletes them, but
  a process or container that still runs is no longer stopped or reported.
  A process left running keeps its ports. When it holds the port that a
  process declares as its `listen` port, `mxv up` fails with
  `mxv::port::taken`. When it holds a port that the process only receives,
  the new copy cannot bind it, and `mxv up` reports `mxv::process::exited`
  or a readiness failure. A container left running keeps its published
  ports, and `mxv up` fails with `mxv::port::taken`. Stop what is left by
  hand.
- A container whose data sits in a volume named
  `mxv-<id8>-<WORKSPACE>.<volume>` starts on an empty volume, because
  `mxv up` no longer checks for that name, and `mxv remove --delete-volumes`
  no longer deletes it. To keep the data, follow these steps in order. Do
  not create the new volume yourself, because `mxv up` refuses a volume
  without the workspace's labels.
  1. Run `mxv up -w <WORKSPACE>` and then `mxv down -w <WORKSPACE>`, which
     create the new volume with its labels and leave no container using it.
  2. Find the new volume's name, `phase-<hash>.<volume>`, with
     `docker volume ls --filter label=mxv.workspace-id=<ID> --filter label=mxv.volume=<volume> --format '{{.Name}}'`.
     `<ID>` is the `id` field of
     `$XDG_STATE_HOME/mxv/workspaces/<WORKSPACE>.json`.
  3. Empty the new volume, because the container may have initialised it:
     `docker run --rm -v <NEW>:/to busybox:1.37.0 find /to -mindepth 1 -delete`.
  4. Copy the old data:
     `docker run --rm -v <OLD>:/from -v <NEW>:/to busybox:1.37.0 cp -a /from/. /to/`.
  5. Run `mxv up -w <WORKSPACE>`. Delete the old volume with
     `docker volume rm <OLD>` when you no longer need it.
- An anonymous volume of a container's image that an earlier `mxv down`
  kept stays in docker, and nothing names its workspace any more, because
  `mxv remove` no longer lists it, refuses for it or deletes it, and it
  deletes the `.volumes` file that held its name. If you are removing the
  workspace and its data before you upgrade, run
  `mxv remove --delete-volumes` with the earlier mxv. Otherwise, before
  `mxv remove` deletes the file, and only when you no longer need its data,
  run `docker volume rm` on each name in
  `$XDG_STATE_HOME/mxv/runs/<WORKSPACE>/.volumes` that does not start with
  `mxv-`. An image with a `VOLUME` path keeps its only copy of that data in
  such a volume. That file also lists the workspace's named volumes, and a name
  that starts with `mxv-` is one of them, so deleting it destroys the data
  that the previous item keeps. This command prints only the anonymous
  volumes' names:
  `jq -r '.volumes[] | select(startswith("mxv-") | not)' <FILE>`. After
  `mxv remove` has deleted the file,
  `docker volume ls --filter label=com.docker.volume.anonymous --filter dangling=true`
  lists every anonymous volume that no container uses, across all of
  docker, so check each one before you delete it.
- The failure codes `mxv::workspace::legacy_running` and
  `mxv::volume::not_moved` and the `group_alive` field of the documents of
  the unit verbs are gone. The field was null for every unit that phase
  runs.
- mxv-phase's `AppOutcome::AwaitingGrant`, `AppOutcome::awaiting_grant` and
  the code `phase::grant::awaiting` are gone. The permission check runs
  before `Phase::up`, so nothing could return them.

### Changed

- `mxv up` and `mxv restart` compare the permissions of the selected host
  units and their dependencies with what a person has granted to the
  repository, before anything builds, stops or starts. A unit that is new,
  that holds a permission entry the grant lacks, or that would leave the
  sandbox asks for more. At a terminal, mxv lists what each unit asks for
  and asks `Grant them? [y/N]`. Without a terminal, or with `--no-input`,
  the command fails with `mxv::permissions::not_granted`, whose recovery is
  `mxv up` run by a person in a terminal, and every running unit keeps
  running. `mxv exec UNIT` refuses with the same code and never asks. No
  flag or variable approves a grant. Each repository already in use asks
  once after the upgrade, so an agent's `mxv up` there refuses until a
  person answers in a terminal. The grant lives in
  `$XDG_STATE_HOME/mxv/phase/grants/`, is shared by every workspace of the
  repository, only grows, and is never deleted by mxv. Move its file away
  to be asked about every unit again.
- `mxv down` with names keeps a named unit that a running unit outside the
  stopped set depends on, and what that unit depends on in turn. Each kept
  unit fails the command with `mxv::process::still_needed`, which names the
  units that need it and the `mxv down` that stops them all. The other
  named units stop, and the command exits 1. `mxv down` with no names and
  `mxv restart` stop what they stopped before.

- `mxv clean --force` is now `mxv clean --disposable`. It deletes, with
  `--yes`, the paths that only a repository's `mxv.toml` declares
  disposable. The old spelling is gone and is not accepted, so update any
  script or cron job that passes it. The `--force` flags of `remove` and
  `archive` keep their names. `mxv reclaim --need disk=<SIZE>` takes the
  same `--disposable` flag and deletes those paths too when it is given.
  Without the flag, reclaim keeps them, as before. The `reason` of a row
  that kept such a path now names the command that deletes it: rerunning
  reclaim with `--disposable`, or for `clean`, answering its prompt or
  running `mxv clean <NAME> --yes --disposable`.
- A workspace with several checkouts now reads its workspace manifest
  strictly: while one checkout's `mxv.toml` cannot be parsed, the read
  fails with that file's error. Before this change the read skipped the
  broken file and checked the workspace manifest against the names of the
  other checkouts, so it could report an undeclared name with a different
  message. The commands that read the workspace manifest for its
  `disposable` globs, which are `remove`, `archive` and `clean`, now warn
  and use no `disposable` globs of the workspace manifest in any checkout
  while one checkout's manifest is broken. `remove` and `archive` without
  `--force` can then refuse because of ignored files that only those
  globs cover, and `clean` reclaims fewer paths. `list` and `show` reach the
  same read through `disk_usage`, so their disposable byte figures shrink
  too, and `show` carries the same warning. Fix the broken file to
  restore the globs.
- mxv uses crumbkit 0.2.0, which changes some documents that a tool may
  read. `mxv list --json` and `mxv list --archived --json` now print a
  top-level `next` array of next steps when there are any, and the schemas
  of `mxv list` and `mxv status` gain the `next` field, although `mxv status`
  never prints it. `mxv commands list --json --full` gives the root row a
  `goals` field that holds the headings of the help and the commands under
  each. The descriptions in the schemas of the failure code and the output
  budget no longer say "in the tool's spelling".
- `up` of a container app that runs as another user than root and mounts a
  volume now gives the root directory of each such volume to that user,
  through a helper container. The helper runs busybox pinned by digest, so
  the machine needs that image or access to Docker Hub to pull it. Without
  them `up` fails for that app before it removes any container. Set
  `owner = "keep"` in the container's table of `mxv.toml`, or the app's
  `container.owner` in a phase plan, to leave its volumes alone and run no
  helper.
- A sandboxed process can connect over loopback only to the units that its
  `permissions.connect` names. Before this change the sandbox opened the
  ports of every unit in the process's `depends_on`, and `connect` was only
  checked to name units of `depends_on`. A workspace whose sandboxed
  process reaches a dependency that its `connect` leaves out must add that
  unit to `connect`; otherwise the process's connections to it fail with
  "Operation not permitted" on macOS.
- A sandboxed process can no longer reach the ports that another unit
  only receives. Naming a unit in `connect` opens the port that unit
  listens on, the ports its `permissions.listen` names, or the ports it
  publishes if it is a container. Before this change it also opened every
  port that the unit received through `ports` or an `env` placeholder. An
  unsandboxed process that serves a port without declaring it as its
  `listen` port must declare it, or sandboxed processes cannot reach it.
- `mxv up` restarts a running host process whose part of the plan changed,
  such as its `argv`, its ports, its `permissions` or its sandbox, and
  prints an `info:` line under it that says so. A changed variable value
  alone does not restart it; `mxv restart` applies that. The first `up`
  after this upgrade restarts every running host process once, because
  their run records do not say which part of the plan each one started
  from. That restart also applies the sandbox rules above. `mxv exec` builds
  its sandbox afresh and applies them at once.
  An `up` that fails later leaves each process it restarted running and
  prints a `warning:` line for it.
- `up` replaces a running container when the value of one of its variables
  that is not a secret changes, such as LocalStack's `SERVICES` going from
  `s3` to `s3,sqs`. Before this change the new value waited for
  `mxv restart`. A renewed secret never replaces a container. phase compares
  an HMAC-SHA-256 digest of the values, keyed by 32 random bytes that it
  creates in `env-digest.key` in its state directory with mode 0600. phase
  refuses a key file that others can read and fails `up` for the app,
  leaving its containers running. Remove the file to make a new key.
- The first `up` after this upgrade replaces every running container once,
  because their recorded hashes hold no digest. A replaced container loses
  everything outside its named volumes, so LocalStack loses its in-memory
  data and `mxv-provision` creates its resources again. Later `up`s keep
  each container, and the run record stays at `phase/run/v6`.
- `up` now resolves the environment of each running container on every run.
  An `EnvironmentSource` that cannot resolve a container without secret
  files makes `up` report the app as errored, and leaves the container
  running.
- The run record moves to `phase/run/v6`, which records the hash of each
  host process's part of the plan. phase reads every earlier version and
  writes v6. An older mxv or phase refuses a v6 record with
  `phase::record::newer` and asks for an upgrade.

### Fixed

- mxv works on a machine where git's `safe.bareRepository` setting is
  `explicit`. Before this fix, `mxv new`, `mxv add` and `mxv archive` failed
  there with "not in a git directory" or "cannot use bare repository",
  `mxv restore` refused and said that the commit was missing, and
  `mxv remove --archived` exited 0, printed a warning and left the archive's
  pin in the mirror. A pin that an earlier `mxv remove --archived` left
  behind stays in the mirror.
