---
name: spring-clean
description: Free disk and memory taken by mxv workspaces. Use when free disk is low, memory is under pressure, or a person asks for a spring clean.
---

# Spring clean

Clean when one of these holds:

- The free disk is under 10% of the size of the volume that holds the
  workspaces.
- The machine is under memory pressure.
- A person asks for a spring clean.

## Steps

1. For memory, run `mxv reclaim --need memory=4GiB`. It stops the idle
   workspaces that were active least recently until their memory covers the
   need, and `mxv up` starts them again.
2. For disk, run `mxv clean --all --dry-run` and read every row. Then run
   `mxv clean --all --yes`. The command runs three passes:
   - It finishes each archive that stopped partway, and deletes the run files
     and phase run records that no record names.
   - It deletes the disposable directories, such as `target/` and
     `node_modules/`, of idle workspaces.
   - It archives each workspace whose branch has merged, and deletes its
     docker volumes, as `mxv sweep` does. Then it archives each workspace that
     has been idle for longer than the config file's `archive_idle`, which is
     14 days unless the file sets it, and keeps its volumes. It never archives
     a pinned workspace. `mxv restore NAME` brings an archived workspace back.
3. Delete an archive or the data that `mxv repair --orphans` lists only when
   the person asked for that deletion in this session. Run
   `mxv repair --orphans` without `--yes` so that the person sees the
   question, and run `mxv remove --archived NAME` for an archive. A moved-aside
   archive needs `--delete-aside`.

## Report

Report in plain sentences:

- the bytes that each pass freed;
- the workspaces that the run archived;
- each workspace that the run kept, with its reason and the command that
  frees it, which its row names;
- the space that `mxv repair --orphans` lists as waiting on the person.
