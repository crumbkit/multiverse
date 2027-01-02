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
2. For a full safe spring clean (derived orphan state, idle disposable
   directories, and merged workspaces), run `mxv clean all --dry-run` and read
   every row. Then run `mxv clean all --yes`. You can also run the passes
   individually:
   - Merged workspaces: `mxv clean merged --dry-run`, then `mxv clean merged --yes`.
     It archives each live workspace whose branch has merged and updates
     recorded board mounts. `mxv restore NAME` brings an archived workspace back.
   - Disposable build and dependency directories (`target/`, `node_modules/`,
     etc.): `mxv clean disposable --dry-run`, then `mxv clean disposable --yes`.
3. For orphaned run files, run records, and service data, run
   `mxv clean orphans --dry-run` and show the person what it lists. Delete
   orphaned state or archives only when the person asked for that deletion in
   this session: run `mxv clean orphans` without `--yes` so the person sees
   the question, and run `mxv remove --archived NAME` to delete a specific
   archive. A legacy moved-aside archive needs `--delete-aside`.

## Report

Report in plain sentences:

- the bytes that each command freed;
- the workspaces that `mxv clean all` or `mxv clean merged` archived;
- each workspace kept, with its reason;
- any space that `mxv clean orphans --dry-run` lists as waiting on the person.
