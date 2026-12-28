# multiverse

multiverse creates task workspaces that span several git repositories. A
workspace holds one clone for each repository, with a `.git` of its own,
branched from the latest main, an `AGENTS.md` that tells an agent how to work there, an
empty `.deadband-workspace` from which deadband names the workspace of a job run inside
it, and a record from which an archived workspace can be restored.

The repository holds four crates:

- [`multiverse`](crates/multiverse), the library.
- [`mxv`](crates/mxv), the command built on the library.
- [`phase`](crates/phase), published as `mxv-phase`, the library that runs a
  workspace's apps for `mxv`.
- [`services`](crates/services), published as `mxv-services`, the library
  that serves a workspace's local DynamoDB in memory for `mxv`, with no
  Docker.

## Quick start

`mxv` builds with `cargo install --path crates/mxv`. A workspace starts
from local clones that each have a remote named `origin`, or from origins such
as `github.com/acme/app`:

```sh
mxv new reading-list --repo ~/src/app   # fetch origin, branch reading-list from origin/main
mxv add -w reading-list --repo ~/src/web # add a second repository on the same branch
mxv new fix-login --repo ~/src/app --branch login # work on a branch that origin already has
mxv cd reading-list && cd "$(mxv cd reading-list)" # resume the workspace
mxv list                                # list the workspaces
mxv show reading-list                   # print its record
mxv up -w reading-list                  # start the app's processes from its mxv.toml
mxv status -w reading-list              # report each process as running, exited or stopped
mxv logs -w reading-list web --follow   # print a process's log and follow it
mxv down -w reading-list                # stop the processes
mxv clean --all --dry-run               # list what the spring clean would finish, delete and archive
mxv reclaim --need memory=2GiB --dry-run # list the idle workspaces whose stop frees 2 GiB of memory
mxv archive -w reading-list             # finish: put it away, and ask only when a restore cannot undo it
```

Workspaces live in `~/.local/share/mxv/workspaces` by default. `MXV_ROOT`,
or `root = "~/work"` in `~/.config/mxv/config.toml`, moves the root for new
workspaces. [crates/mxv/README.md](crates/mxv/README.md) describes the layout
of a workspace, the root and its config file, the `mxv.toml` manifest and the workspace manifest that can stand in for it, where
mxv keeps its records, how mxv measures and frees disk space, and the
variables it reads.

multiverse is under construction. A workspace holds one or more
repositories, and `mxv new triage --repo ~/src/api --repo ~/src/web` or `mxv
add` gives it several. `mxv archive` puts a workspace away and `mxv restore`
rebuilds it at the same commits, with the uncommitted work, the stashes, the
other local branches, the tags that origin lacks and the commits that no
branch reaches put back as they were. `mxv list` lists broken records first,
each with the command that repairs it, and `mxv repair NAME` repairs the
archives that a stopped archive or restore left behind. `mxv repair
--orphans` lists what no record names. It deletes the run files and run
records among it after phase stops what they name, and the service data,
such as a PostgreSQL cluster, of a workspace that no record holds, deletes
the archive leftovers only with `--delete-aside`, and deletes the docker
volumes of an unknown workspace id only with `--delete-volumes`.

## Licence

multiverse is licensed under either of the Apache License, Version 2.0
([LICENSE-APACHE](LICENSE-APACHE)) or the MIT licence
([LICENSE-MIT](LICENSE-MIT)), at your option.
