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

   `mxv clean --all` deletes no archive. Step 3 deals with archives older than
   retain, and asks the person first.
3. Run `mxv clean --expire --dry-run` and show the person each archive it would
   delete, with its age, its size, its docker volumes, its ignored files and its
   service data, and each archive it keeps, with the reason. Say that the secrets
   saved for the workspace of each archive go too. Run
   `mxv clean --expire --yes` only when the person asked in this session to
   delete the archives the dry run showed. Otherwise, tell the person to run
   `mxv clean --expire` in their own terminal, where mxv asks them before it
   deletes the archives.

   Once the person has agreed, run `mxv clean --expire --dry-run` again. When it
   would delete only archives that the person agreed to, run
   `mxv clean --expire --yes` directly after it. When it would also delete
   another archive, do not ask again and do not run that command. Run
   `mxv remove --archived NAME --delete-volumes --yes` for each archive that the
   person agreed to and that this dry run would delete. Leave the other archive,
   and name it in your report. An archive that the person agreed to and that this
   dry run keeps stays. Report its reason, and never delete it with
   `mxv remove --archived`.

   Delete another archive or the data that `mxv repair --orphans` lists only
   when the person asked for that deletion in this session. Run
   `mxv repair --orphans` without `--yes` so that the person sees the
   question, and run `mxv remove --archived NAME` for an archive. A moved-aside
   archive needs `--delete-aside`.

## Report

Report in plain sentences:

- the bytes that each pass freed;
- the workspaces that the run archived;
- each workspace that the run kept, with its reason and the command that
  frees it, which its row names;
- name the archives older than retain that wait for the person's yes, and their
  size;
- the space that `mxv repair --orphans` lists as waiting on the person.
