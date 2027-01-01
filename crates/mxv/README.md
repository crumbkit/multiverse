# mxv

mxv is the command of [multiverse](../multiverse). It creates task
workspaces that span several git repositories, with one clone for each
repository.

<!-- crumbkit:generated lists -->
`mxv commands list` prints the first 20 top-level groups with the number of commands in each, and `mxv commands list --all` prints one row for each command. `mxv commands list --all --json --full` adds each command's arguments, examples and columns. `mxv schemas list` prints the first 20 document ids, one on each line, and `mxv schemas list --all` prints every one. `mxv schemas show <ID>...` prints the JSON Schema of each.
<!-- /crumbkit:generated lists -->

`mxv <command> --help` describes a command, and
[docs/commands.md](docs/commands.md) is the reference.

mxv embeds two agent skills. [skills/mxv/SKILL.md](skills/mxv/SKILL.md)
tells a coding agent how to work in mxv workspaces, and
[skills/spring-clean/SKILL.md](skills/spring-clean/SKILL.md) tells it when
and how to free the disk and memory that workspaces take. `mxv skills
install` writes both into each agent skills directory that exists, such as
`~/.claude/skills` and `~/.agents/skills`, and `mxv skills check` reports a
copy that is missing or differs from the installed mxv's. `mxv skills
print` prints the mxv skill.

## Layout

`mxv new reading-list --repo ~/src/app` fetches the origin of `~/src/app`
into mxv's mirror of it, and creates the workspace directory
`<root>/reading-list`, which is `~/.local/share/mxv/workspaces/reading-list`
by default. That directory holds:

- `AGENTS.md`, which tells an agent which repository and branch the
  workspace holds and how to list, resume and remove it. It sits above the
  checkout, so git never sees it.
- `app/`, a clone of the origin of `~/src/app` on the new branch
  `reading-list`, which starts at the freshly fetched default branch of
  `origin` and tracks no upstream. The default branch is the one that
  `origin/HEAD` names in `~/src/app`, or else `origin/main` or
  `origin/master`, recorded as a full reference such as
  `refs/remotes/origin/main`.

- `mxv.toml`, the workspace manifest, when `mxv new` copied one from
  `--manifest` or from a template, as
  [The workspace manifest](#the-workspace-manifest) describes. It also sits
  above the checkout.

## Several repositories

`mxv new triage --repo ~/src/api --repo ~/src/web` makes one clone of each
repository, at `<root>/triage/api/` and `<root>/triage/web/`, each on the
branch `triage`. `--repo ~/src/api,~/src/web` is the same. The folder of a
checkout is the name of its repository's top-level directory. Two
repositories with the same name would share a folder, so `new` refuses
them with `mxv::checkout::name_taken` and creates nothing, unless `--as`
gives one of them another folder, as in
`--repo ~/src/api --repo ~/old/api --as api-v1`. Each `--as` names the
folder of the `--repo` right before it. A folder cannot be `AGENTS.md` or
`mxv.toml`, which the workspace's own files use, and `new` refuses such a
folder with `mxv::checkout::invalid_name`. When the clone of one
repository fails, `new` deletes every clone, the `AGENTS.md`, the
directory and the record that the run created.

`mxv new fix-login --repo ~/src/app --branch login` starts from the branch
`login` of the origin instead of a new branch. The clone is on `login` and
tracks it, so `git push` updates it. `--pr 42` finds the branch of pull
request 42 and does the same. Each applies to the `--repo` right before it,
and a `--repo` without one gets the new branch `fix-login`. `mxv add` takes
both. `--pr` refuses a pull request from a fork, because a person's grant
covers only the origin, unless its head is the tip of a branch of the origin.
Then mxv starts on that branch, and a push updates it. Two workspaces can be on one branch. Git then refuses
the second push until that workspace pulls.

A team can commit the list of repositories that it works on together. The
`mxv.toml` of one repository holds it in a table with one key, `repos`, a list
of origins:

```toml
[workspace]
repos = ["github.com/acme/auth", "github.com/acme/billing"]
```

`mxv new triage --from github.com/acme/dev` checks out `dev` and then each
listed repository, in the order listed, each in a folder named after the
origin's last part. `--from` also takes a path,
and stands in place of `--repo`, `--as`, `--branch` and `--pr`. The table grants
the listed repositories nothing: each is read as its own `mxv.toml`, as after
`--repo`.

- mxv reads the table from the tip of the origin's default branch, never from
  your working tree, so push an edit before you use it. For a path, that is the
  default branch that your repository last recorded as `origin/HEAD`, which
  `git remote set-head origin --auto` brings up to date. `listed_by` names the
  file as `<origin>@<commit>:mxv.toml`. The clone of the first repository
  fetches again, so it can start from a later commit when someone pushes in
  between.
- `repos` takes at most 32 entries. An entry is an origin in the short form, or
  an `https://` or ssh URL. A path, a `file://`, `http://` or `git://` URL, sign-in
  details other than the SSH user name `git`, an entry with a comma or a `..` in its path, a repository
  listed twice and the file's own repository fail with
  `mxv::manifest::invalid`, which names the commit and the line. It never quotes
  an entry that is no origin. The limit
  counts entries, and a listed repository can still be large.
- A listed origin is fetched from the URL that its mirror records, and only
  without one from the URL in the table, which mxv then does not record. A
  listed short form without a recorded URL is fetched over SSH.
  [Clones and mirrors](#clones-and-mirrors) says who sets the recorded URL.
- mxv does not follow the `[workspace]` table of a listed repository. Every
  other command goes on without the table. `mxv up`, `restart`, `status`, `show`
  and `add` warn when its keys or the types of its values are wrong. They do not
  check the entries.
- `mxv::new::no_workspace_table` means that the commit has no table, or that its
  `repos` is empty.
- When one listed repository cannot be fetched, `new` creates nothing.
- `--dry-run` fetches the `--from` repository into mxv's mirror, and asks the
  listed ones for nothing. `unchecked` lists each of them, because mxv does not
  know yet whether you can fetch it. Their checkouts have an empty `base`. The
  sweep before it still contacts the origins of the workspaces that you have,
  unless you give `--no-sweep`.

`mxv new NAME REPO... --no-sweep` takes each further word in place of a `--repo`, when the
line has no `--repo` and no `--from`: a directory in a git repository, an
origin, or the last part of the origin of a repository that mxv has fetched,
such as `app` for `github.com/acme/app`. A `--as`, `--branch` or `--pr` applies
to a lone word wherever it stands, and otherwise to the word before it. A word
that names no repository or several is refused, and the steps name the ones that
mxv knows. The `origins` field, and a note on standard error, name the origin
that such a short name chose. A line with a word needs `--no-sweep` or
`--dry-run`: without either, mxv refuses it and archives no merged workspace.

mxv finds the branch before it writes the workspace's record, so a refusal
leaves no workspace, also when it is about the second repository of two:

| Code | When |
| --- | --- |
| `mxv::branch::not_found` | The origin has no such branch. |
| `mxv::branch::is_default` | The branch is the origin's default branch, which every new branch starts from. |
| `mxv::branch::invalid` | The name holds a character other than ASCII letters, digits and `/ . _ - + @ # =`, or breaks a rule of git, or is `HEAD` in any letter case. |
| `mxv::branch::shared_name` | Another branch of the origin has the same name but for letter case, such as `Fix` and `fix`, which a file system that ignores case keeps in one file. mxv refuses both on every file system. |
| `mxv::pull_request::not_found` | The origin lists no such pull request. |
| `mxv::pull_request::no_branch` | No branch of the origin, leaving out its default branch, is at the head of the pull request, as for one from a fork. |
| `mxv::pull_request::several_branches` | Several branches are at its head, so `--branch` has to name one. |

Known limit: mxv takes the default branch from what the person's repository
names as `origin/HEAD`. When that is still an old default branch, `--branch`
accepts the origin's new default branch, and a plain `git push` updates it.
`git fetch origin` and then `git remote set-head origin --auto` in that
repository bring the name up to date.

`mxv add -w triage --repo ~/src/docs` adds a clone to an existing
workspace under the same rules, on the workspace's branch, and takes
`--as`, `--branch` and `--pr` as `new` does. `add` without `-w` adds to the workspace that holds
the current directory. `add` refuses a workspace of git worktrees with
`mxv::workspace::worktree_kind`. It also refuses while the workspace's
units run, because a second checkout renames the first
checkout's units and ports, as
[Manifests of several checkouts](#manifests-of-several-checkouts)
describes.

`mxv cd triage web` prints the directory of the checkout `web`. It fails
with `mxv::checkout::not_found`, which lists the workspace's folders, when
the workspace has no such checkout. `mxv cd` prints no directory of a
workspace that `mxv new` did not finish, and fails with
`mxv::workspace::creating`. It fails with `mxv::checkout::incomplete` for a
checkout that an `mxv add` left unfinished, and still prints the directories
of the workspace and of its other checkouts. Until the `mxv new` or the
`mxv add` in another session has finished the checkout, `mxv cd`, `mxv run` and
`mxv exec` fail with `mxv::workspace::busy` instead, and work when you run them
again after it has finished. `mxv exec UNIT` first waits up to 5 seconds.
While `mxv new` or `mxv add` still copies ignored directories into a finished
checkout, `mxv cd` prints its directory.

`AGENTS.md` lists every checkout with its path and its origin. You can add
lines of your own before and after the text that mxv wrote there: `add`
replaces only its own text, also one that an earlier mxv wrote, and keeps
every other byte and the file's permission bits. When it does not find its own
text exactly once, such as after an edit inside it, or when `AGENTS.md` is a
symbolic link, not UTF-8 or larger than 4 MiB, `add` leaves the file as it is,
adds the checkout, and says in `warnings` that the file does not list it.
`mxv add --needed` says so for each checkout that it adds. An
`add` that fails puts the file back as it was.

`show`, `status`, `clean`, `remove` and `cd` cover every checkout. `remove`
refuses unpushed commits, commits on a detached head, stashes, submodule
commits and an origin that cannot be reached in any checkout, and names the
checkout that holds them.

## Clones and mirrors

Each checkout is a clone with a `.git` of its own, so an agent that works
in one workspace cannot change the person's repository or another
workspace. The clone has its own branches, config and hooks. It starts with
no hooks and with git's default config, and its `origin` is the origin of
the person's repository, so `git push` and `git fetch` in the clone go
there and use the person's own credential helper, as any git command does.
`mxv new` only reads the person's repository: it reads the origin's URL,
the default branch and the repository's `.git/info/exclude`, which it
copies into the clone so that a path ignored there, such as `.env`, stays
ignored. It adds no worktree and no branch to the person's repository. When
that repository has a local branch with the workspace's name, `new` fails with
`mxv::branch::exists`. `--branch` and `--pr` skip this check.

A clone borrows the objects of a bare mirror of the origin through
`git clone --shared`, so a new workspace does not download the whole
history again. mxv keeps one mirror for each origin in
`$XDG_DATA_HOME/mxv/mirrors`, which is `~/.local/share/mxv/mirrors` by
default. A mirror's path below that directory is the origin's host and
path, such as `github.com/acme/app.git`, so an `https` URL and an `ssh` URL
of the same repository share a mirror. The host is in lower case and keeps
its port only when the port is not the scheme's default, so
`ssh://git@github.com:22/acme/app` and `git@github.com:acme/app` share a
mirror. The path keeps its case, because some hosts tell `Acme/App` and
`acme/app` apart, so two spellings of one repository on a host that does
not have two mirrors. An origin that is a path on this machine has a
mirror below `local/`, named by the path with each symbolic link resolved
and with `.git` added, so `/srv/app` and `/srv/app.git` have mirrors of
their own. `mxv new` takes the mirror's
lock, makes the mirror when it does not exist, fetches every branch and tag
of the origin into it, deletes the mirror's branches that the origin no
longer has, and clones it, all under the lock. With git 2.41 or later, it compares
the mirror's branches and tags with those that the origin reported during the
fetch. When they differ, it fetches once more, and it fails when they still
differ. An earlier git makes no such report. mxv then fetches a second time each
time that two names of the mirror differ only in letter case or in their Unicode
form. With several repositories, it
fetches up to four different mirrors at the same time, each under its own lock,
and then takes each lock again to clone, one repository after another. When
several fetches fail, it reports the first of them in the order that you gave.
Another `mxv new` of the same origin waits up to 150 seconds for the lock, which covers a whole fetch,
and then fails with `mxv::mirror::locked`. While it waits, it lists the origin's
branches and tags itself, for up to 10 seconds. It then skips its own fetch when the
mirror holds exactly the listed branches and tags, its `HEAD` names the default
branch, it records the address that you chose, and it has the time of an earlier
fetch. Otherwise, also when the
listing fails, it fetches the mirror. A fetch that fails, such as one
whose credentials the origin refuses or one on a machine that is offline,
fails with `mxv::mirror::fetch_failed` and leaves no workspace behind. A
fetch from an SSH origin that ssh refuses fails at once with its own code:
`mxv::ssh::authentication_failed` when the host accepts none of the keys
that ssh offers, `mxv::ssh::host_key_unverified` when the known hosts file
has no key for the host, and `mxv::ssh::host_key_changed` when the host
shows a key that differs from the known one. Each names the remote and the
host, and says what to do. At
a terminal, `mxv new` prints a line on standard error when it has to wait
for the lock.

`--repo` can also name an origin, for a repository that has no clone on
this machine yet. A git URL, such as `https://github.com/acme/dispatcher` or
`git@github.com:acme/dispatcher.git`, is fetched as it is written. The short
form `github.com/acme/dispatcher` is fetched from the URL that the mirror of
`github.com/acme/dispatcher.git` records, which the mirror's
config keeps as `mxv.origin` with the user name of an SSH URL and without a
password, or else from `ssh://git@github.com/acme/dispatcher`, because ssh
with the person's key reaches a private repository without a prompt. Give
the full `https` URL to fetch over `https`.

Only you set the recorded URL: with a `--repo` that is a URL, or with the
origin of your own repository that `--repo` names by its path. A `--repo` in
the short form sets it too: when the mirror records none, a fetch that succeeds
records the SSH URL that it used. `--from` sets it as `--repo` does. An origin
that a committed file names, such as the `repo` of a need or an entry of
`[workspace]`, is fetched from the recorded URL, whatever URL the file gives, and the clone gets the recorded URL
as its `origin`. When the mirror records none, mxv fetches it from the URL in
the file, with its host in lower case, and records nothing. mxv never uses an
SSH user, other than `git`, that a need or an entry of `[workspace]` names: when
the `repo` of a need names another user, mxv fetches it only from a
recorded URL. When the URL in the file has no user, ssh takes it from your own
settings. On a machine that has no recorded URL, run `mxv add` once with `--repo` and
the URL that you use. If the user `git` reaches the repository, the need can
give the short form, such as `github.com/acme/app`, and nobody runs that step.
The origin of a workspace's checkout or of a
submodule that `--repo` names by its path counts as one from a committed file,
and `mxv restore --from-origin` records nothing. A plain `git clone` of a
workspace's checkout counts as a checkout too, also after you give it another
origin, because it borrows the same mirror. To change the recorded URL, run
`mxv new` or `mxv add` once with `--repo` and the full URL.

A step that mxv prints gives an origin from a committed file in the short form.
For an origin without one, such as one with a port of its own, `mxv up` prints
`mxv add --needed`, and any other step leaves the repository to you. For a need
that names an SSH user other than `git`, `mxv up` prints `mxv add --needed` too.
`mxv add --needed` reads no need of the workspace manifest, so for such a need of
that file `mxv up` prints `mxv add --repo` and leaves the URL to you. It prints
that step after the short form when a need of that file gives a URL. Without a
recorded URL, the short form goes over SSH. If you reach the host only over
`https`, give the full `https` URL in its place.

A `--repo` that names an existing directory is always read as a path, so a
directory named like a short form keeps working. The `repo` of a need always
names an origin, also when a directory has its name. mxv asks the origin for its
default branch with
`git ls-remote --symref`, fetches the mirror under its lock, and starts the
clone from the branch that the mirror's `HEAD` then names, before it writes
the workspace's record. When the mirror names a default branch already, mxv
asks and fetches at the same time. The checkout's folder is the last part of the
origin's path without `.git`, unless `--as` names another, and its record
names the mirror as its source. No repository on this machine holds the
origin's ignored directories or `.git/info/exclude`, so mxv copies neither,
and `mxv new` prints a note when the manifest names `clone_on_new` globs. An
origin without a default branch fails with `mxv::origin::no_default_branch`,
which names the origin and leaves no workspace. A dry run fetches nothing into a
mirror: it reads the default branch from an existing mirror, or asks the origin.
With `--branch` or `--pr`, a dry run asks the origin for its branches. With
`--from`, a dry run fetches the mirror of that one repository and asks no
listed origin for anything.

`--repo` refuses a URL that can carry a credential, with
`mxv::origin::refused`, before it prepares a mirror: a user name or a
password in an `http`, `https` or `git` URL, such as
`https://someone:token@example.com/app.git`, a password in an SSH URL, a
query, a fragment, an `@` in the path, a scheme other than `ssh`, `git`,
`http`, `https` and `file`, and a value that starts with `-`. The refusal
quotes no part of the value. Give the URL without the credential, and let
git's credential helper supply the password. An SSH URL keeps its user
name, such as `ssh://git@github.com/acme/app`.

The origin of a repository on this machine is read from its config. mxv
leaves a password in it out of every URL it prints and records, and out
of each line of git's standard error that it quotes, and refuses an
origin with a query, a fragment or another scheme with
`mxv::repository::origin_refused`, before it prepares a mirror. The
clone's `origin` keeps the URL as the person's repository has it, so
`git push` in the clone works as it does there.

A clone breaks when its mirror loses an object that the clone borrows. mxv
therefore sets `gc.auto=0`, `gc.pruneExpire=never` and
`maintenance.auto=false` on each mirror, never runs `git gc` or
`git prune` in it, and never deletes a mirror, not even when `mxv remove`
removes the last workspace that uses it. A mirror holds the origin's
branches and tags and the commits that archives pin, so it grows only as the
origin grows and as you archive commits that no remote holds. Never run
`git gc`, `git prune`, `git repack -d` or `git maintenance` inside
`~/.local/share/mxv/mirrors` yourself. A command such as
`git gc --prune=now` deletes objects that no branch of the mirror holds
but that a clone still borrows, such as the commits of a branch that the
origin deleted, and every clone that borrows them breaks.

A workspace that an mxv before clones made holds a git worktree of the
person's repository instead. Its record has no `kind`, and `mxv show
--long` reports its `kind` as `worktree`. Every command keeps working on
such a workspace as it did, and `mxv remove` removes it as
[Removing a workspace](#removing-a-workspace) describes for worktrees. mxv
does not convert it to a clone.

### A repository inside a workspace

The `--repo` of `mxv new`, `mxv add` and `mxv definition` can name a checkout of
a workspace. Inside that checkout it can also name a submodule or a git worktree
whose git directory the repository of the checkout keeps, such as a worktree that
`git worktree add` made there. mxv does not read any other repository there, such
as a clone in an ignored folder, and the command fails with
`mxv::repository::inside_checkout`, which names the folder and the checkout. Clone
that repository outside the workspace and name the clone. The folder that you name
counts, and so does the top directory that git finds for it.

mxv finds the workspace by the file `.deadband-workspace` in the workspace's
directory. It finds a workspace without that file only by its record, so an mxv
with another `HOME` or `XDG_STATE_HOME` does not see such a workspace. When mxv
finds no workspace and cannot read one of its records, a repository inside another
one fails with `mxv::repository::outer_unknown`, whose cause names the record.

mxv keeps the files of running processes in `$XDG_STATE_HOME/mxv/phase`. It reads no
repository there, and the command fails with `mxv::repository::inside_state`. Clone
the repository into a folder of your own and name that clone.

When another folder takes the place of the one that `mxv definition` reads, the
command fails. The code is `mxv::repository::replaced` when mxv itself sees the
change, and otherwise the code of the step that failed. Run the command again once
the folder stays where it is.

## The workspace root

The workspace root is the directory that holds one directory for each
workspace. mxv takes the first of these that is set:

1. `MXV_ROOT`, an absolute path. A relative value fails with
   `mxv::environment::relative_root`.
2. `root` in the config file `$XDG_CONFIG_HOME/mxv/config.toml`, which is
   `~/.config/mxv/config.toml` when `XDG_CONFIG_HOME` is unset, empty or
   relative.
3. `$XDG_DATA_HOME/mxv/workspaces`, which is `~/.local/share/mxv/workspaces`
   when `XDG_DATA_HOME` is unset, empty or relative.

The config file holds these optional settings:

```toml
root = "~/work"
ports_range = [20000, 29999]
disposable = ["coverage/"]          # more disposable globs for every repository
clone_on_new = ["node_modules/"]    # the ignored directories that `mxv new` clones
clean_idle = "7d"                   # the idle age that `mxv clean` waits for
max_disposable = "50GiB"            # the limit that `mxv clean --over-limit` cleans down to
archive_idle = "14d"                # the idle age after which `mxv clean --all` archives a workspace; "0" turns it off
retain = "30d"                      # the age after which `mxv clean --expire` deletes an archive for good; "0" turns it off
stop_idle = "2h"                    # the idle age that `mxv reclaim` waits for before it stops a workspace
archive_max_file = "100MiB"         # the largest uncommitted file that `mxv archive` keeps
```

`mxv schemas show mxv/config/v1` prints the JSON Schema of this file.

`root` is a string that holds an absolute path, or a path that starts with
`~/`, which starts at the home directory. mxv reads `root` only when
`MXV_ROOT` is unset or empty.

`ports_range` is the first and the last host port that `mxv up` allocates
from, and it defaults to `[20000, 29999]`. Both ports must lie from 1024 to
32767, with the first no greater than the last. Ports below 1024 are
privileged, and ports from 32768 up belong to the ephemeral ranges of Linux
and macOS, from which outgoing connections take their local ports. When
every port of the range is held by a workspace or taken, `mxv up` fails
with `mxv::port::exhausted`; a wider range fixes it.

[Disk space](#disk-space) describes `disposable`, `clone_on_new`,
`clean_idle`, `max_disposable` and `archive_idle`,
[The expiry of archives](#the-expiry-of-archives) describes `retain`,
[Freeing memory](#freeing-memory) describes `stop_idle`, and
[What refuses an archive](#what-refuses-an-archive) describes
`archive_max_file`.

mxv reads the file strictly. Any other key, a value of another type, a
relative path or text that is not TOML fails with `mxv::config::invalid`,
whose fields name the file and the line.

`mxv show` prints the root it used in `root`, and where it came from in
`root_source`: `env`, `config` or `default`. `mxv new` prints both with `--long`
or `--json`. Each record keeps its workspace's own directory, so changing the
root later moves no workspace,
and `show`, `cd` and `remove` still find each workspace where it was created.

## Records

mxv keeps one JSON record for each workspace in
`$XDG_STATE_HOME/mxv/workspaces/<name>.json`, which defaults to
`~/.local/state/mxv/workspaces/<name>.json`. A record of a workspace of
clones has the `kind` `clone`, and names each clone's mirror in `mirror`. A
record of a workspace of worktrees has no `kind`. Every record also holds
the workspace's stable `id`, 32 lowercase hex digits that mxv mints when it
creates the workspace and never changes, and that labels the workspace's
docker objects. A record that holds an `id` has version 3, so an mxv from
before stable ids refuses it as one that a newer mxv wrote, rather than
rewriting it without the id. A record of a workspace with two or more
checkouts has version 4. An mxv from before several repositories refuses
it with `mxv::record::newer` and says that the record has version 4, which
that version of multiverse cannot read, so it never acts on the first
checkout alone. A workspace of one checkout keeps version 3. mxv still
reads the records that earlier versions wrote, version 1 for worktrees and
version 2 for clones, and gives such a record an id the first time it
writes it. `mxv list`, `mxv show` and `mxv new` print the id in `id`, which
is null for a record that holds none. `mxv new` writes the record before it
makes the checkout, so a run that stops partway leaves a record that
`mxv remove` cleans up. When the fetch, the clone or the checkout fails,
`mxv new` deletes the clone, the `AGENTS.md` and the directory that the run
created, and deletes the record once all of them are gone. `mxv new`
refuses with `mxv::branch::exists` when the person's repository already has
a local branch with the workspace's name.

`mxv list` lists the records it can read, and adds a row for each record it
cannot read, such as one that is not JSON or that a newer mxv wrote. Such a
row names the record without `.json` and says what is wrong in `problem`.
`mxv list` also marks a workspace whose checkout directories are all gone,
unless the directory that holds the workspace is gone too, as on a disk that
is not mounted, and an archive that stopped before it finished. Each broken row comes
first, and a `Next:` line under the table names the command that fixes it, such
as `mxv remove NAME` or `mxv archive --workspace NAME`. `--long` and `--json`
give the same command in the row's `repair`. A record that mxv cannot read
has no command, because mxv never deletes what it cannot read, so the `Next:`
line says to move the file aside by hand. When any row has a problem,
the run exits with 1.

The text names the folder that holds most of the workspaces once, above the
table, such as `Each workspace is at /home/sam/mxv/<NAME>.` The `PATH` column
then shows only a workspace that is somewhere else, or `unknown` for a record
that mxv cannot read. The `BRANCH` column shows only when a branch differs from
its workspace's name. When the text leaves workspaces out, it says `Each
workspace below` instead, because one that it leaves out may be somewhere else.
`--json`, `--fields` and `--long` give the path and the branch of every row.

## Lifecycle

A workspace and its archive each have a record, and each record has a
state. The diagram shows the states and the command that moves each one.

```text
Workspace record ($XDG_STATE_HOME/mxv/workspaces/<name>.json)

            new              new finishes
   (none) -------> creating -------------> live <------------ (none)
                      |                    |  ^      restore
               remove |            archive |  | abandon
                      v                    v  |
                   removed              retiring
                                           |
                                           | archive retires every
                                           | checkout, or remove
                                           v
                                        removed

Archive record ($XDG_STATE_HOME/mxv/archives/<name>/archive.json)

            archive            all retired           finish
   (none) ---------> Retiring -----------> Retired ---------> Archived
                        |                                      |    ^
                abandon |                              restore |    | undo
                        v                                      v    |
                     deleted                         Archived, restoring
                                                               |
                                                               | restore finishes
                                                               v
                                                            deleted
```

`new`, `remove`, `archive` and `restore` are the mxv commands of those
names. `mxv remove` also takes a `live` workspace to removed, and
`mxv remove --archived NAME` deletes an `Archived` record.

- `creating`: `mxv new` wrote the record and has not finished the
  checkouts. The record comes before any directory, so `mxv remove NAME`
  deletes whatever a stopped `mxv new` left.
- `live`: the workspace is whole, and every command works on it.
- `retiring`: `mxv archive` has started. The record names the archive.
- `Retiring`: the archive is written and is retiring the checkouts. While
  it has deleted no checkout, it can be abandoned: a refused `mxv archive`,
  or `mxv repair NAME`, deletes the archive's record, pins and tar and moves
  the workspace back to `live`.
- `Retired`: every checkout is retired, and `mxv archive -w NAME` finishes
  the archive.
- `Archived`: the workspace is gone, and `mxv restore NAME` rebuilds it.
- `restoring`: a mark that `mxv restore` writes into an `Archived` record
  before each step that makes something. When a restore stops, the next
  `mxv restore NAME`, `mxv repair NAME` or `mxv remove --archived NAME`
  deletes what the mark lists, which is the undo in the diagram.

Treat a workspace as ephemeral. `mxv repair`, `mxv restore` and
`mxv remove` can delete what a workspace directory holds that is not
committed or archived, such as a file that you put into a directory that a
stopped restore made.

### Problems and their repairs

`mxv list` and `mxv list --archived` show a record that a stopped command
left in the middle of the diagram as a row with a `problem`, and `--long` and
`--json` add its `repair`.
Under the rows, a `Next:` line for each of them gives the command to run, and
`--json` holds the same steps in `next`. `mxv status` gives the steps of its
workspace. Its default text also gives the step that reads the log of a unit
that exited with a problem, and `next` leaves that one out. The command of `repair` is one of them. Where that
command can delete something that a person may need, a step with `--dry-run`
comes first, and the step after it says that a person takes it and what the
command deletes. A step says to put a repository or a mirror back first when the
pins of the archive were there and it is gone.

| `problem` | `repair` | What the repair does |
| --- | --- | --- |
| The error of a record that mxv cannot read, which names the file | `move "PATH" aside by hand; mxv never deletes a record it cannot read` | Nothing in mxv. Move the file aside by hand, or read the record with the newer mxv that wrote it. |
| mxv new did not finish it | `mxv remove NAME` | Deletes what `mxv new` made and the record. |
| every checkout directory is gone | `mxv remove NAME` | Deletes the record and what is left of the workspace. |
| the archive stopped before it finished | `mxv archive --workspace NAME` | Carries the archive on from where it stopped, and finishes it. |
| the archive stopped before it deleted any checkout; `mxv archive --workspace NAME` carries it on instead | `mxv repair NAME` | Abandons the archive: deletes its record, its pins and its tar of ignored files, and moves the workspace back to `live` with every checkout as it was. |
| the archive stopped before it finished, and its workspace was removed | `mxv repair NAME` | Moves the archive aside to `.NAME.<ID>`, because nothing says that every checkout was retired. `mxv repair --orphans --delete-aside` deletes it later. |
| the archive stopped before it finished, and its pins are gone | `mxv repair NAME` | Moves the archive aside, because a restore could not bring back the commits. |
| an older archive beside a newer workspace NAME | `mxv repair NAME` | Moves the older archive to the name `NAME-YYYY-MM-DD` and finishes it, or moves it aside when it had not retired every checkout or its pins are gone. |
| mxv stopped while it moved the archive to its dated name | `mxv repair NAME` of the older name | Finishes the move to the dated name. Until then `mxv restore` and `mxv remove --archived` refuse both records, which name the same pins. When the archive had finished, `mxv archive -w NAME` of a newer workspace of the older name finishes the move too. |
| the restore stopped before it deleted the archive | `mxv repair NAME` | Deletes the archive and its pins, because the workspace holds every commit again. |
| the restore stopped before it finished, and left what it made | `mxv repair NAME` | Deletes what the `restoring` mark lists and keeps the archive whole, so `mxv restore NAME` can run again. |

A workspace that is `retiring` with no archive record has no row in
`mxv list` unless it has checkouts and every checkout directory is gone, when
its row is "every checkout directory is gone" with `mxv remove NAME`.
An archive that stopped right after it moved the workspace to
`retiring`, or an abandon that stopped after it deleted the archive record,
leaves one. When the workspace has at least one checkout and every checkout
is in place, `mxv repair NAME` moves it back to `live`. Otherwise
`mxv repair NAME` changes nothing, and `mxv archive -w NAME` starts the
archive again from the id that the record names.

## Running an app

A repository declares its app in `mxv.toml` at its root, or a workspace
declares it in its own workspace manifest, as
[The workspace manifest](#the-workspace-manifest) describes. `mxv up` starts
the units it declares in each workspace of that
repository, in the background, and returns once each is ready. No mxv
process stays running. A unit is one entry of the
manifest's `[processes.*]` or `[containers.*]` tables: a process that runs
on the host or a container that runs in Docker.

```toml
version = 1                                  # optional; a higher version fails

# Named ports. mxv gives each workspace its own free host port for each
# name on the first `mxv up`, from the config file's ports_range, keeps it
# in the workspace's record, and reuses it afterwards.
ports = ["api", "web"]

[processes.api]
argv = ["cargo", "run", "--bin", "api"]      # no shell reads these words
env = { RUST_LOG = "info" }                  # optional extra variables
ports = { PORT = "api" }                     # optional: variable = port name
listen = "api"                               # optional: the port it serves
ready = { timeout_seconds = 120 }            # optional; port defaults to listen

[processes.worker]
argv = ["cargo", "run", "--bin", "worker"]
env = { API_URL = "http://127.0.0.1:{port.api}" }   # {port.<name>} is a host port
ready = { log = "^worker ready", timeout_seconds = 300 }   # ready on a matching log line
depends_on = ["api"]                         # optional: start after these are ready

[processes.web]
argv = ["npm", "run", "dev"]
cwd = "web"                                  # optional, relative to the repository root
ports = { PORT = "web", API_PORT = "api" }
listen = "web"                               # ready when web accepts, within 60 seconds
depends_on = ["api"]
starmap = "web/starmap.toml"                 # optional, relative to the repository root
```

`mxv schemas show mxv/manifest/v1` prints the JSON Schema of this file.
An unknown key fails with `mxv::manifest::unknown_key`, which names the key
and its line. Two cases differ: mxv ignores a top-level table of another
tool, and it leaves out a `[needs.*]` or `[provides.*]` table with an unknown
key and warns. The table explains the main keys, and the sections below
explain the others:

| Key | Meaning |
| --- | --- |
| `version` | The manifest version, which is 1. A higher version fails with `mxv::manifest::newer`. |
| `ports` | The port names, each 1 to 64 letters, digits, `-` and `_`. |
| `processes.<name>.argv` | The program and its arguments, as separate strings. It is required and not empty. |
| `processes.<name>.build` | A command that builds the process, as separate strings that no shell reads. It is optional and not empty. See [Builds](#builds). |
| `processes.<name>.gate` | Whether the `build` waits for a place from deadband, which defaults to `true`. `gate = false` without a `build` fails with `mxv::manifest::invalid` and its line. See [Builds](#builds). |
| `processes.<name>.cwd` | The starting directory, relative to the repository root, which defaults to `.`. It may not leave the repository, also through a symbolic link. |
| `processes.<name>.env` | Variables that the process receives beside the ones that [The environment of a host process](#the-environment-of-a-host-process) lists. A value may name a host port as `{port.<name>}`, where the name is a port of `ports`, and writes a literal brace as `{{` or `}}`. Any other brace, or a placeholder of an undeclared port, fails with `mxv::manifest::invalid` and the value's line. `status` lists such a port as `{port.api}=<number>`. |
| `processes.<name>.ports` | Variables that receive a host port, each naming a port of `ports`. |
| `processes.<name>.listen` | The port that the process listens on, which must be one of the ports it receives through `ports` or an `env` placeholder. A port has at most one listener. |
| `processes.<name>.ready` | `port` or `log`, and `timeout_seconds`, from 1 to 3600 with a default of 60. `port` defaults to the listen port, and it must be the listen port or a port the process receives; the process is ready when a TCP connection to 127.0.0.1 or `::1` on that port succeeds. `log` is a regular expression; the process is ready when it writes a log line that matches, after this `up` started it. An empty `log` pattern fails with `mxv::manifest::invalid` and the line of the key. A table may not set both. |
| `processes.<name>.depends_on` | Units that start, and are ready, before this one. Units that do not depend on each other start together, and processes start before containers, so a process that needs a migration or a container, or shares a file with another unit at start, must list that unit. A cycle fails. In a workspace with several checkouts it may name a unit of another checkout as `<checkout>/<unit>`, as [Manifests of several checkouts](#manifests-of-several-checkouts) describes. |
| `processes.<name>.oneshot` | `true` makes the process run to completion: `mxv up` starts it once its `depends_on` are ready, it counts as ready when it exits with status 0, and the units that depend on it start after that. A unit that does not list it in `depends_on` can start before it has finished. It must exit within 60 seconds, the readiness timeout of a process without a `ready` table, and no key changes that limit. When it runs longer, `mxv up` stops it and fails with `mxv::process::not_ready`, so a longer job cannot be a oneshot. `mxv up` runs it again when its plan changes or a unit it depends on has started since, so write it so a second run changes nothing. When another unit fails, `mxv up` stops a oneshot that still runs, so a migration must also survive a run that was cut off, and complete on the next one. A oneshot that exits with another status fails `up`, and the units that depend on it do not start; `mxv logs` shows its output. A oneshot with `listen`, `hosts` or a `ready` table fails with `mxv::manifest::invalid`. |
| `processes.<name>.starmap` | The starmap file that declares the variables the process reads, for tools that read the manifest, such as jumpgate. The path is relative to the repository root whatever the process's `cwd`, so `cwd = "cli"` with `starmap = "cli/starmap.toml"` names one file. mxv drops a leading `./` and repeated or trailing `/`. An empty value, `.`, a value that starts with `/` and a value with a `..` part fail with `mxv::manifest::invalid` and the value's line. Each command that reads the manifest checks that the file exists, is a regular file, is not a symbolic link and does not reach outside the repository through a linked directory, and a file that fails fails with `mxv::manifest::starmap_file`, whose fields name the unit, the file, the line and what mxv `found`: `missing`, `link`, `not_a_file` or `unreadable`. `down` and `status` still stop and list the running units then, and `status` reports the code in `manifest_error_code`. `up`, `restart` and `run` read the file and give the process its provided variables, as [Provided variables](#provided-variables) describes. A process without the key names none, and mxv and such tools then read `<cwd>/starmap.toml` when it exists. Containers do not take the key, and [Tasks](#tasks) says what it does for a task. |
| `processes.<name>.permissions` | Runs the process under phase's sandbox, with the grants of `write`, `listen` and `connect`. An empty table runs it sandboxed with no grants, and a process without the table runs unsandboxed. [Sandboxed processes](#sandboxed-processes) describes it. |
| `processes.<name>.permissions.write` | Paths that the process may write: `$STATE`, the process's own state directory, or a path relative to the repository root without `..`, such as `target`. An absolute path, a path with `..`, the root itself, a path inside `.git` in any case, and any other `$` name fail with `mxv::manifest::invalid` and the path's line. |
| `processes.<name>.permissions.listen` | Ports that the process may listen on. Each is its `listen` port or a port it receives, and a process with a `listen` port must name it here. A port that another process listens on or a container publishes fails with `mxv::manifest::invalid` and its line. |
| `processes.<name>.permissions.connect` | Units that the process may connect to. Each must be a unit that the process depends on through `depends_on`, and a unit of another checkout is written as `<checkout>/<unit>` in both. |
| `disposable` | Globs of more disposable directories of this repository, such as `["web/test-results/"]`. Each glob must end with `/` and have a literal last name. [Disk space](#disk-space) describes them. `mxv archive --yes` keeps these directories, except browser-test output. |
| `clone_on_new` | Globs of more ignored directories that `mxv new` clones from this repository, such as `["web/.venv/"]`, under the same rule. |

A listener without a `ready` table is ready when its listen port accepts a
connection within 60 seconds. A process that listens on no port, such as a
worker that reads a queue, can still tell `up` when it is ready: give it
`ready = { log = "<pattern>" }` and have it print a line that the pattern
matches once it has connected to what it needs. The line must end with a
line break. When no line matches within the timeout, `up` stops the
process and fails with `mxv::process::not_ready`, whose `pattern` field
holds the pattern in place of `port` and `number`. A process with neither counts as started once
it has run for half a second; when it exits sooner, `up` fails with
`mxv::process::exited`.

### Builds

A process's `build` is a command that `mxv up` and `mxv restart` run before
they start or stop anything. The process's `argv` then runs the built program:

```toml
[processes.api]
argv = ["./target/debug/api"]
build = ["cargo", "build", "--bin", "api"]
```

Before the first build, mxv asks [deadband](https://github.com/crumbkit/deadband),
the machine's limiter of heavy jobs, for one place, and prints deadband's line
while it waits. All the builds of one command run in that place, one after
another, in start order. While the daemon answers, the wait for a place has
no deadline. A daemon of deadband 0.4 or later sends a beat every 5 seconds to
a queued request, and when 16 seconds pass with no line from it, mxv stops
waiting and starts the builds. A daemon of an earlier deadband release sends no
beats, and mxv waits on it with no deadline. Ctrl-C during the wait ends mxv and
takes the job out of deadband's queue. When no daemon answers, the builds start
at once with a default share of the machine's cores.

Each selected process with a `build` is built, whether or not it runs, because
phase decides which running units `up` replaces only once `up` runs. `up` and
`restart` therefore ask for a place even when each build would do nothing, so an
`up` of a running workspace can wait on a busy machine.

`--now` skips the wait, whatever the load, the queue or the free disk is:

```sh
mxv up --now
mxv restart --now api
mxv run --now check
mxv exec --now -- cargo test
```

mxv then asks deadband nothing and starts the work at once, and the line that
mxv prints while it waits names the flag. deadband neither counts nor limits
that work, and the work gets none of the thread counts below, so a compiler can
use every core. mxv sets `DEADBAND_HELD=1` for the work, also where it sets
`gate = false`, so a `deadband run`, `mxv run` or `mxv exec` inside it starts at
once too. A `deadband run` inside the job of a further `mxv run` or `mxv exec`
still asks for a place. The builds of one `up` or `restart` still run one after
another. In `mxv run`, the flag goes before the task, because every word after
the task belongs to the task, and in `mxv exec` it goes before `--`. A coding
agent keeps to the queue, and uses `--now` only when a person asks for it.

`gate = false` beside a `build` says that the build needs no place:

```toml
[processes.web]
argv = ["npm", "run", "dev"]
build = ["npm", "install"]
gate = false
```

When every build of the command has it, mxv asks deadband nothing and starts
them at once, one after another, without the variables that a place gives. When
one build needs a place, all the builds of the command wait for it and run in
it. Mark only a check or an install that compiles nothing, because deadband
neither counts nor limits such a build. An mxv from before this key refuses the
whole manifest with `mxv::manifest::unknown_key`, so add it only once everyone
who works in the repository has a version that knows it.

A build runs in its process's directory, with its process's variables and
sandbox, and with the thread counts that deadband gives it in
`CARGO_BUILD_JOBS`, `NEXTEST_TEST_THREADS`, `RUST_TEST_THREADS`,
`CMAKE_BUILD_PARALLEL_LEVEL` and `MAKEFLAGS`. It also gets `MISE_JOBS=1`, so a
`mise run` cannot run tasks in parallel in one place. A variable that the
process declares keeps its declared value. A sandboxed process's build has only
that process's grants, so it needs `write = ["target"]` to write `target`, and
it cannot download crates. A build reads no input. It writes to a pipe that
mxv copies to standard error, so `--json` still prints one document on standard
output, and a build never holds the terminal. A build runs in a process group
of its own, and mxv stops a process that the build left in that group when the
build exits, and writes `mxv stopped processes that the build of <process> left
running.` to the build's output. A process that starts its own session runs on.
When it keeps the build's pipe open, mxv reads the pipe for at most two seconds
after the build exits: up to one second while it waits for the build's process
group to empty, and one more. After that a write to the pipe fails, and by
default the process dies of `SIGPIPE`. A process that the build left in its
group gets `SIGKILL` with no `SIGTERM` first. When mxv's standard error stops
accepting writes, up to 1 MiB of a build's output waits for it; past that the
build waits for room until its deadline, and mxv then drops its output.

A build that fails stops the command before it has stopped, started or replaced
anything, so running units keep running:

| Code | What happened |
| --- | --- |
| `mxv::build::failed` | A build ended with a status other than 0. The later builds did not run. |
| `mxv::build::unstartable` | A build could not start, such as a program that does not exist. A sandboxed build that exits with 78, the status of the sandbox's launcher, counts as this. |
| `mxv::build::timed_out` | The command's builds were still running one hour after their place was granted, or after the first of them started when no build needs a place, so phase ended the running build's process group with `TERM` and then `KILL`. |

Ctrl-C, `SIGHUP`, `SIGQUIT` or `SIGTERM` during a build or while mxv waits for a
process to be ready ends the build's process group and stops the processes that
this `up` started, and mxv exits with 128 plus the signal. When docker is
creating or starting a container at that moment, mxv first waits up to 5
seconds for it, so that it can remove the container, and says on standard error
which unit it waits for. A second signal
during that stop ends mxv at once and leaves the rest running; `mxv down` stops
them. A signal that mxv started out ignoring, as `SIGHUP` under `nohup`, stays
ignored. While the builds wait and run, mxv holds the
workspace's lock, so other mxv commands that need it fail with
`mxv::workspace::busy`, and `mxv reclaim` keeps the workspace.

`build` is not part of phase's plan, so a change to `build` alone does not
restart a running process. A keeper that restarts a crashed process does not
build. `mxv exec UNIT` does not ask for a place, and `mxv exec` with no unit
takes one unless `--now` is given.

An `argv` of `cargo run` compiles inside the process, which would hold a place
for the server's whole life, so mxv gives it none and prints one warning for
each such process.

The section `actions` is reserved for a later version and fails with
`mxv::manifest::reserved`. A manifest larger than 64 KiB fails
with `mxv::manifest::invalid`.

Another tool may keep its own tables in the same file. mxv checks that the
whole file is valid TOML, reads only its own top-level keys (`version`,
`ports`, `routes`, `processes`, `containers`, `disposable`, `clone_on_new`,
`service`, `tasks`, `secrets`, `needs`, `provides`, `deployed` and
`workspace`), and leaves every other top-level table
alone, such as `[app]`, `[release]` or `[[steps]]`. An unknown
top-level key that is not a table, such as `port = ["api"]`, fails with
`mxv::manifest::unknown_key`. A misspelt table, such as `[proceses.api]`,
declares nothing, and mxv warns about a table whose name is close to one of
its own and about phase's `[process.*]`, as
[The workspace manifest](#the-workspace-manifest) describes. Inside mxv's own
tables, such as `[processes.api]`, an unknown key fails with
`mxv::manifest::unknown_key`.

### Text that reaches a program unchanged

mxv replaces `{port.<name>}` only in the `env` of a process, so a program can
receive a whole URL:

```toml
[processes.worker]
argv = ["./target/debug/worker"]
env = { API_URL = "http://127.0.0.1:{port.api}" }
```

A program that takes a port as an argument gets it from a shell, which reads
the variable of `ports`:

```toml
[processes.web]
argv = ["sh", "-c", "exec serve --port \"$PORT\""]
ports = { PORT = "web" }
```

mxv accepts these mistakes and warns about each one, naming the unit and
what to write instead:

- A word of `argv` or `build`, or a value of a container's `env`, holds
  `{port.<name>}` for a port that `ports` declares. The program receives the
  braces as text. The script of a shell's `-c` gets no warning.
- A whole word of `argv` is `$NAME`, the process receives a variable of that
  name, and the command runs no shell, no `envsubst` and no `just`. A program
  that does not expand the word itself receives the dollar sign as text. Let
  the program read a secret from its environment, because other users of the
  machine can read a program's arguments.
- A name in `routes` is a port that no unit listens on, publishes or
  receives, so the route leads nowhere. `mxv definition` and `mxv needs` read
  only the checkout's own file, and say that the workspace manifest may serve
  the port.
- The `[workspace]` table has a key or a type that `new --from` refuses.

`up` and `restart` print the warnings on standard error, `status` puts them
in the summary's `warnings`, `show` puts them in the row's `warnings`, and
`mxv definition` and `mxv needs` print them for a checkout that is in no
workspace. `new` gives those of the manifest that it copies, except the one
about `routes`, because only the whole workspace shows which unit serves a
port.

### Needs and provides

A `[needs.<name>]` table names a repository that one of the app's
dependencies comes from, and a `[provides.<name>]` table names a socket
that one of its units serves to other repositories. The multiverse library
holds the schema and the one parser of both tables, in `multiverse::needs`.

```toml
[needs.dispatcher-http]
repo = "github.com/acme/dispatcher"    # an origin, as --repo takes one
from = "http"                          # a port, route, unit or socket of the provider

[needs.auth-api]
contract = "acme.auth.v1"              # a contract in place of repo
from = "api"

[provides.daemon-socket]
kind = "socket"                        # the only kind so far
unit = "daemon"                        # a process or container of this file
path = "run/daemon.sock"               # inside the checkout
```

A need takes exactly one of `repo` and `contract`, and `from`. It names
only its provider. The variable that receives the need, and whether the
process can start without it, belong to the entry of the process's
`starmap.toml` that binds it, so a need with `as` or `optional` gets the
warning `mxv::needs::moved`. A need with neither `repo` nor `contract`,
such as `[needs.db] kind = "postgres"`, gets the warning
`mxv::needs::service_keys`: a process lists a shared service that it uses
in its `needs` key, as [Local AWS services](#local-aws-services) shows.
The old spellings `[wants]` and `[offers]` get the warning
`mxv::needs::renamed`. Any other refused need gets
`mxv::needs::invalid`, and a provide that is not a socket of a unit of the
file at a path inside the checkout gets `mxv::provides::invalid`.

Each warning names the file and the line of the table, and the rest of the
file still applies. `up` and `restart` print it on standard error,
`status` puts it in the summary's `warnings`, and `show` puts it in the
row's `warnings`. A refused table never stops a start by itself, and a
bind that names its need is refused as an undeclared need is. A workspace keeps each file's tables apart: the workspace
manifest's under the workspace, and each checkout's under its folder.
A provided variable's bind can name a need with `need`, as
[Provided variables](#provided-variables) describes.

`mxv needs --repo <DIR>` prints, for each checkout that a `--repo` names,
or for the current one, its origin key, its needs and what it provides,
and reads no workspace record. The origin key is the host and path of the
checkout's `origin` remote, such as `github.com/acme/harness`, with no
scheme, user name, password or `.git`; a checkout whose origin is a path on
this machine has none, and fails with `mxv::needs::no_origin`, as does an
origin whose scheme is not ssh, git, http or https, or whose URL has a
query, a fragment or an `@` or `:` in its path. A need's `repo` that holds
a user name or a password other than an SSH user name, a query, a
fragment or a scheme that mxv does not fetch from is refused with
`mxv::needs::invalid`, in words that quote no part of it. Each need
lists the provided variables of the checkout's starmap files whose bind
names it, each with its process, its file and whether local mode requires
it. The provides list each port, route and unit of the manifest and each
socket of a `[provides.*]` table, which are what another checkout's need
can name with `from`. The text prints `none` for needs or provides that are
an empty list. Each refused table is a warning with its code, file
and line, and so is each
[mistake that `mxv up` warns about](#text-that-reaches-a-program-unchanged). With `--json` the result is the document `mxv/needs/v1`:

```json
{"schema": "mxv/needs/v1",
 "data": [{"dir": "/w/harness", "origin": "github.com/acme/harness",
   "needs": [{"name": "dispatcher-http", "repo": "github.com/acme/dispatcher",
     "from": "http", "file": "mxv.toml", "line": 9,
     "variables": [{"name": "DISPATCHER_URL", "unit": "runner",
       "file": "starmap.toml", "required": true}]}],
   "provides": [{"name": "http", "kind": "port", "unit": "runner"},
     {"name": "runner", "kind": "unit", "unit": "runner"}],
   "warnings": []}],
 "failures": []}
```

A directory that is missing or outside any git checkout fails with
`mxv::needs::not_a_checkout`, and an invalid manifest or starmap file
fails with the manifest's own code; the other directories still print.
Each failure's key is the directory made absolute, as each row's `dir`
is. A starmap file that does not parse is named by the line and code of
each problem, such as `line 7 (starmap::spec::bad_value)`, and `starmap
check` in its directory names the problem in full. A need whose `repo` has
no origin key for the same reasons is a warning with the code
`mxv::needs::invalid` that names only the need, and the document leaves
it out. Each `--repo` names one directory, which can hold
a comma. The command reads no value of any variable, so no variable
value, secret reference or password of an origin reaches its output. A
contract, a socket path and the name of a unit, port or route are the
facts the rows print, so a token typed in their place, made only of the
characters that such a name takes, is printed.

`mxv needs -w <NAME>` reads the checkouts of the workspace `NAME` and
says, for each need of each checkout, which checkout meets it and the URL
that each variable bound to it receives. `met_by` is the folder of the
checkout whose mirror has the need's origin key, whatever its folder,
`deployed:<folder>` when a `[deployed.<folder>]` table of the workspace
manifest meets it, or null when nothing in the workspace does. The text
prints `none` for that null and for an empty list of variables. A variable's `url` is the route's URL when the
proxy serves the port and `http://127.0.0.1:<port>` otherwise. It is null
for a variable that receives a port number, for one that the start leaves
unset, and before the first `mxv up` gave the workspace its ports. A
deployed provider's URL prints its user name and password as
`<userinfo>`. `-w` cannot go with `--repo`. With `--json` the result is
the document `mxv/needs-met/v1`:

```json
{"schema": "mxv/needs-met/v1",
 "data": [{"consumer": "inbox", "need": "auth", "met_by": "auth",
   "variables": [{"process": "inbox-web", "name": "AUTH_URL",
     "url": "http://127.0.0.1:54012"}]}]}
```

`mxv add --needed [-w <NAME>] [--dry-run]` adds each repository that a
required need of the workspace's checkouts names and the workspace lacks,
and follows the needs of each one added. A need is required unless every
variable that binds it is optional in local mode. For a provider that the
workspace has no checkout of, mxv fetches the mirror of the need's origin,
reads `mxv.toml` and the starmap files of its default branch, and walks on
from there; it visits each origin key once, so a cycle of needs ends. It
lists and never follows an optional need, a need that a `[deployed.*]`
table meets and a need that a contract names. `--dry-run` fetches the
mirrors it reads and adds nothing. Each provider is added as
`mxv add --repo <origin>` adds it, in the order found, so the units must be
stopped, but the URL that a mirror records stays as it is, as [Clones and
mirrors](#clones-and-mirrors) describes. With `--json` the result is the document `mxv/needed/v1`, one row
for each need with `consumer`, `need`, `provider` and `state`, which is
`present`, `added`, `would add`, `not added`, `optional`, `deployed`,
`contract` or `unreachable`, and `contract`, `file`, `line`, `folder`,
`reason` and `warnings`. `warnings` holds what `mxv add` of that provider warns
of, such as an `AGENTS.md` that does not list the new checkout. mxv also prints
each warning on standard error right after the add.

Before it adds anything, the command, and its dry run, refuse a provider that
cannot take the folder of its repository's name: another checkout or an earlier
provider takes it, a file or directory of the workspace has it, or it is a name
that mxv writes or no folder name. The next step adds that provider with `--as`,
and `mxv add --needed` then finds the checkout by its origin. When an add fails,
the run stops there. The rows of the providers that it added say `added`, the
others say `not added`, the failure of the add is in `failures`, and the command
exits 1. Once the cause is fixed, a rerun adds the rest.

A provider that mxv cannot fetch is `unreachable` with git's reason, the walk
goes on, and the command fails with `mxv::needs::unreachable` and exits 1;
a rerun adds the rest. A provider whose need names an SSH user other than `git`
is `unreachable` too while mxv records no URL for the repository. mxv then
contacts no host for it, and the next step is `mxv add --repo` with the URL that
you use. A provider whose default branch has no `mxv.toml`
is added, and an `info:` line says that mxv follows no needs from it. When a
provider's `mxv.toml` does not parse, an `info:` line gives the parse error, and
mxv follows each need of the file as required. The add of that provider then
fails, because the workspace merges the manifests of its checkouts.
`--needed` cannot go with `--repo` or `--as`.

`mxv definition [--repo <DIR>] [--unit <NAME>]... [--mode <MODE>]` prints
one checkout's service definition: what its repository needs, provides and
runs, named by the checkout's origin key, as `mxv needs` reads it. It prints the commit
(with a note when the working tree has changes), each `[service.*]` with
its kind, such as `mxv/postgres@1`, and its tables, buckets, queues,
keys and roles, each `[needs.*]` with its repository or contract, each
`[provides.*]` socket, each process and container addressed
`<origin key>#<unit>`, and each task. A unit lists the services it names
and the needs its starmap file binds, and each of its variables with
whether it is a secret, whether the unit needs it and what feeds it:
`port:<port>`, `need:<need>.<output>`, `constant` or `environment`. The
variables that mxv adds for a local stand-in, such as the AWS SDKs' and
libpq's, are left out. `checkout_needs` names the needs that only tasks
list. A task that lists `secrets` has their names there, and never a value.
`--unit` prints only those units and the needs they use, and no
tasks. Whether the unit needs a variable is the unset rule of its starmap
file in the mode that `--mode` picks, `local` or `production`, which
defaults to production, the mode a deployed service runs in; a variable
that only mxv.toml names is always needed. The definition names its
`mode`, and the text form prints it on the line after the commit. The
`digest` is the SHA-256 of the canonical JSON (RFC 8785) of every field
except `commit`, `dirty` and `warnings`, so a commit that changes none of
the definition keeps it, and the two modes give two digests. With `--json` the result is the
document `mxv/definition/v1`, which `mxv schemas show mxv/definition/v1`
describes.

An sts service lists its roles under `params.roles`, an object whose keys are
the role names as mxv.toml writes them. A service that declares no role has no
`roles`. Within `mxv/definition/v1`, that form does not change. A role can gain
fields, so a reader ignores a field that it does not know.

Every check runs before anything prints. A directory outside any checkout
fails with `mxv::definition::not_a_checkout`, an origin with no origin key
with `mxv::definition::no_origin`, an undeclared `--unit` with
`mxv::definition::unknown_unit`, and a refused `[needs.*]` or
`[provides.*]` table, a need whose `repo` is a path on this machine, or a
starmap bind to a need that mxv.toml does not declare, with
`mxv::definition::incomplete`, which names each table and bind as a cause. A
repository inside a checkout of a workspace fails as
[a `--repo` inside a workspace](#a-repository-inside-a-workspace) does.
An empty `--unit` value, such as the one that `--unit server,` leaves, and a
`--mode` other than `local` or `production` are usage errors that exit 2. A
`[deployed.*]` table, a table whose name is close to one of mxv's own, and each
[mistake that `mxv up` warns about](#text-that-reaches-a-program-unchanged) is
a warning. The command starts nothing and writes nothing. It prints no
variable's value, secret reference or `[secrets.*]` table, and no password
of the origin. It prints each command, image and `ready.log` pattern as
mxv.toml writes it, because a deployer runs them, so a token or a path of
this machine typed into one of them is printed.

### Tasks

`mxv run <name> [args]` runs a task of the workspace and exits with the
task's exit code, or with 128 plus the number of the signal that ended it.
`mxv run` with no name lists the tasks, and `--json` works only for the list,
because a task owns its own output.

A task is declared in `mxv.toml`, or it is a mise task of a checkout:

```toml
[tasks.test]
dir = "."
argv = ["cargo", "nextest", "run"]
needs = ["queues"]
```

`dir` is relative to the checkout and defaults to its top. No shell reads
`argv`, and the words after the name are added to it. `mxv up` never starts a
task.

A task that needs a secret lists the variable in `secrets`:

```toml
[tasks.report]
argv = ["cargo", "run", "--bin", "report"]
secrets = ["DATABASE_URL"]
```

`<dir>/starmap.toml` declares the variable with `source = "secret"`, or the file
that the key `starmap` names, relative to the checkout whatever `dir` is. The
key has the checks of a process's `starmap`. The variable has a reference: a
1Password bind in the file, or a `source` in a `[secrets.<NAME>]` table, which
applies as for a unit of the same checkout. mxv refuses a generated variable and
a secret without a bind, because the Keychain keeps those for one unit, and it
refuses a name that the file does not declare. A
[deployed provider](#deployed-providers)'s `secret` entry names a unit, so it
changes nothing for a task. `secrets` may not list `PATH`, `HOME`, `AI_AGENT` or
a name that starts with `MXV_`, `LD_` or `DYLD_`, nor, beside `needs`, one that a service sets or
that starts with `AWS_`, or with `PG` when a postgres service is among them. A
task that needs no AWS service may list `AWS_REGION`, as [Local
AWS services](#local-aws-services) says. The task receives only the secrets that it lists. To give a mise task a secret,
declare a task whose `argv` is `["mise", "run", "report"]`.

A person approves the secrets of each task, at the question that `mxv run TASK`
asks at a terminal or at `mxv grant`. The approval of a unit does not cover a
task, that of a task covers neither a unit nor a task of another repository, and
`mxv up` does not ask about tasks. An approval covers every run of the task in
every workspace that contains the repository, whoever starts it and with any arguments, and
it does not fix the task's `argv`. A task runs outside the sandbox, so approve
only a task that does not print its secrets.

`mxv run` compares the approvals under the workspace's lock and then reads the
values, before it starts a service or asks deadband for a place. Without an
approval of a required secret it runs nothing, starts nothing and fails with
`mxv::secret::not_granted`, whose next step is `mxv grant WORKSPACE` for a person
at a terminal. A required secret that the store cannot give fails with
`mxv::secret::unavailable`. An optional one stays unset, with a warning. A person
at a terminal has 2 minutes to unlock 1Password, and any other run 20 seconds.
mxv holds the values in memory until the task ends, and gives them to the task
alone. Every run reads them again. When the task has its place, mxv compares the
approvals once more, and one that a person revoked meanwhile stops the run with
`mxv::secret::not_granted`. A revoke does not reach a task that runs.

When `mxv grant` cannot work out the secrets of one task, such as one that lists
a name that its starmap file lacks, it leaves out that task alone and prints why.

A repository that uses mise needs no entry and no `mxv.toml`. mxv asks
`mise tasks ls --json` in each checkout, outside any sandbox, and reads only
each entry's `name`. It runs a mise task as `mise run <name> [args]`. mxv
never trusts a mise config for you. When mise refuses to list a checkout's
tasks, mxv prints mise's message, a declared task still runs, and a name that
only mise knows is unknown.

mxv looks in `mxv.toml` first. A declared task wins a clash with a mise task
of the same name, and mxv prints a note. A name found in several checkouts is
refused with `mxv::task::ambiguous`, and `--repo <folder>` chooses. A task in
the workspace manifest of a workspace with several checkouts wins over the
checkouts' tasks of that name. A name found nowhere fails with
`mxv::task::unknown`, which lists the names.

Each task takes one place from deadband, as a `build` does, and mxv lowers its
own priority as the job's lane says, because the process ends with the task.
`gate = false` opts a declared task out, so it asks deadband nothing and gets
no job variables. `mxv run --now TASK` starts any task without asking, and gives
it `DEADBAND_HELD=1` alone, so a job inside it does not wait either. mxv adds
`MISE_JOBS=1` beside deadband's variables, so mise cannot run several tasks
in parallel under one place.

A task runs with no sandbox and no time limit, in the workspace's own ports:
each named port is a variable `MXV_PORT_<NAME>`, in upper case with `-` written
as `_`, so the port `web-ui` is `MXV_PORT_WEB_UI`. In a workspace with several
checkouts, a task of a checkout still receives its own checkout's ports under
those names, so a script keeps working after `mxv add`, and it receives the
other checkouts' ports with the checkout's folder in front, as
`MXV_PORT_<CHECKOUT>_<NAME>`. A task of the workspace manifest receives that
manifest's ports as `MXV_PORT_<NAME>` and every checkout's ports in the longer
form. A declared task receives the
variables of the services it `needs`, and a mise task those of every service
the manifest declares. The other variables are those that a host process
receives from your environment, and `AI_AGENT` when a coding agent runs mxv,
as described below.

mxv starts those services when they are stopped, waits until they are ready,
and then runs the task, so `mxv run test` is the only command a repository's
tests need. It asks about no permission and no unit's secret, because it starts
no process and no container; run `mxv up` first when a task talks to one of those. The
backends of a workspace start together, so a task that needs one service
starts them all. A mise task names no service, so it starts every one. To run
a mise task without them, declare it with no `needs`:

```toml
[tasks.lint]
argv = ["mise", "run", "lint"]
```

The services keep running after the task, so the next run starts at once.
`mxv down`, `mxv archive` and `mxv reclaim` stop them. They also keep their
data, and the workspace's app uses the same data, so a test that writes fixed
keys, counts every row or deletes a declared table can fail on a second run.
`mxv down` empties DynamoDB, S3, SQS, KMS, SES, STS, Redis and the mail inbox.
PostgreSQL and MySQL keep their data until `mxv remove`.

When a service does not start, mxv runs no task and fails as `mxv up` does.
Two runs at once share the services: the second waits until the first has
started them.

A task needs only the programs of the services that it receives. When another
service of the manifest cannot start on this machine, such as a `postgres`
service without `postgres` on PATH, mxv leaves it out, starts the rest and
prints one warning. A task that receives the service fails with
`mxv::service::binary_missing`. A mise task receives every service, so use
`--no-services` for one that uses none. `mxv run --no-services` and
`mxv exec -- COMMAND` need no program: they run and warn. A process whose
starmap file or binds mxv refuses stops no task either: mxv leaves it out and
prints one line that names it.

`mxv run --no-services TASK` starts and restarts no service and waits for
none. The task still receives the services' variables. When one of them is
stopped, mxv prints one line on standard error that names it and the `mxv up`
command that starts it. The flag goes before the task, because every word
after the task belongs to the task.

When mxv detects that a coding agent is running `mxv run` or `mxv exec`, it
passes the agent's id to the command as `AI_AGENT`, for example
`AI_AGENT=claude-code`, or `AI_AGENT=unknown` when it does not recognise the
agent. If that command runs mxv again, the inner mxv knows that an agent is
running it and does not ask questions that only a person may answer. Other
tools that read `AI_AGENT` may change their output or stop prompting too. mxv
does not pass on the agent's session or the other variables that identify the
agent. If the manifest sets `AI_AGENT` for the command, the command gets that
value instead. When mxv detects no agent, it does not add `AI_AGENT`. mxv
treats any command typed in a terminal that an agent opened as run by that
agent, even when a person types it. `mxv up` does not pass `AI_AGENT` to the
units it starts.

A Ctrl-C at a terminal reaches the task directly, because a task with a
terminal, as a standard stream or as mxv's controlling terminal, shares mxv's
process group. mxv sends the task nothing more, waits for it to end, and exits
with its exit code, as `mxv exec` does. `SIGINT`, `SIGHUP` and `SIGQUIT` sent
to mxv alone do not stop such a task, and mxv waits for it. When something
sends `SIGTERM` to mxv alone, mxv sends the task `SIGTERM`, sends it `SIGKILL`
when it still runs 5 seconds later, ends its deadband place once the task has
ended, and then ends as `SIGTERM` ends it, which a shell reports as 143. A
process that a task with a terminal started can outlive it, because mxv signals
that task alone.

When none of mxv's standard input, output and error is a terminal and mxv has
no controlling terminal, as under an agent or a CI job, the task runs in a
process group of its own. No signal to mxv's process group reaches it, so
`SIGINT`, `SIGHUP` and `SIGQUIT` to mxv stop it as `SIGTERM` does, and mxv
then exits with the task's status. When the task ends, mxv sends `SIGKILL` to
what is left of its group, with no `SIGTERM` first, so a process that it
started in the background does not outlive it. mxv then writes one line to
standard error, which says that it stopped processes that the task left
running. A process that must keep running belongs in `mxv.toml` as a process,
and `mxv up` starts it. A signal that mxv was started ignoring stays ignored, in
mxv and in the task. A shell without job control starts a command with `&` with
`SIGINT` and `SIGQUIT` ignored, and `SIGTERM` stops the task then. A second
signal ends mxv at once, and a task that outlasts `SIGTERM` can then run on. A
process that starts a session or a process group of its own, such as a
background job of a shell with job control, leaves the group and runs on. When something sends `SIGKILL` to mxv,
or to mxv's process group, the place is freed and the task runs on, no longer
counted by deadband. mxv does not hold the workspace's lock while a task runs, so `mxv up` and
`mxv down` still work.

### Containers

A manifest may declare containers beside its processes. mxv runs them with
the `docker` program on `PATH`. This manifest runs DynamoDB Local and
LocalStack for an `api` process:

```toml
ports = ["api", "dynamodb", "localstack"]

[containers.dynamodb]
image = "amazon/dynamodb-local:2.5.4"        # pinned by a tag or a digest
command = ["-jar", "DynamoDBLocal.jar", "-sharedDb", "-dbPath", "/data"]
ports = { 8000 = "dynamodb" }                # container port = port name
volumes = { data = "/data" }                 # volume name = mount path

[containers.localstack]
image = "localstack/localstack:4.0.3"
env = { SERVICES = "s3,sqs" }
ports = { 4566 = "localstack" }
ready = { timeout_seconds = 120 }

[processes.api]
argv = ["cargo", "run", "--bin", "api"]
ports = { PORT = "api", DYNAMODB_PORT = "dynamodb", LOCALSTACK_PORT = "localstack" }
listen = "api"
depends_on = ["dynamodb", "localstack"]
```

| Key | Meaning |
| --- | --- |
| `containers.<name>.image` | The image. It is required, and it must be pinned by a tag other than `latest` or by a digest. |
| `containers.<name>.command` | Arguments that replace the image's command. It is optional. |
| `containers.<name>.env` | Variables that the container receives, as they are written. A value takes no `{port.<name>}`, and mxv warns about one. Inside the container, a program listens on the container port that `ports` maps, which is the same in every workspace. |
| `containers.<name>.ports` | The TCP ports that mxv publishes: each key is a container port from 1 to 65535, and each value names a port of `ports`. A container that publishes a port is that port's listener, and a port has at most one listener, process or container. |
| `containers.<name>.volumes` | Named volumes: each key names a volume, and each value is the absolute path it mounts at inside the container. mxv mounts no directory of the host. |
| `containers.<name>.owner` | The owner that `mxv up` gives the root directory of each of the container's volumes: a numeric `uid` or `uid:gid`, such as `"999:999"`, or `"keep"` to leave each volume as it is. It is optional. Without it, mxv gives the volumes to the user that the container runs as, and leaves them alone when that user is root. Use it for an image that names a `USER` and has no `id` program, or with `"keep"` on a machine that cannot pull the helper image. A name, the id 4294967295 and an `owner` on a container with no `volumes` are invalid. A changed `owner` replaces the container on the next `up`. |
| `containers.<name>.ready` | `port` and `timeout_seconds`, as for a process. `port` must be a port that the container publishes, and it defaults to that port when the container publishes exactly one. A container's readiness check waits only for a port, so `log` is invalid here, and a container's `env` values hold no port placeholders. |
| `containers.<name>.depends_on` | Units that start, and are ready, before this one. `up` launches containers one after another, and containers that do not depend on each other then wait to be ready at the same time. A unit of another checkout is written as `<checkout>/<unit>`. |

A container takes no `permissions`, because Docker runs it and phase's
sandbox holds only host processes. `permissions` under `[containers.*]`
fails with `mxv::manifest::invalid` and its line.

Units share one set of names, and any unit may depend on
any other. A process receives a container's host port through its own
`ports`, as `api` receives `DYNAMODB_PORT` above.

mxv runs a workspace's app with phase, the library in `crates/phase`.
A unit name must be a name phase accepts: 1 to 64 lowercase letters,
digits, `-` and `_`, starting with a letter or a digit. A manifest with any other unit name fails
with `mxv::manifest::unit_name`, and one that breaks another of phase's plan
rules fails with `mxv::manifest::unrunnable`, in both cases before anything
starts.

phase keys a workspace by the stable id in its record, which `mxv new`
mints and `mxv up` adds to a record that an earlier mxv wrote. phase keeps
its run record and the logs of host processes under
`$XDG_STATE_HOME/mxv/phase`. A host process's log is
`$XDG_STATE_HOME/mxv/phase/logs/<id>/<unit>.main.log`.

#### Sandboxed processes

A process whose manifest has a `permissions` table runs under phase's
sandbox, which is Seatbelt on macOS. A process without the table runs
unsandboxed, as every process did before. The sandbox lets a process read
the system's directories, the toolchains on `PATH` and its checkout, and
write its own state and temporary directories. `permissions` adds:

- `write`: the directories that the process may write, relative to the
  repository root, such as `target`. phase creates a missing directory
  when it starts the process. `$STATE` names the process's own state
  directory, which it may always write. The checkout's `.git` stays
  read-only, so a path inside it fails. A path that a symbolic link leads to
  another place also fails at `mxv up`, `mxv restart` and `mxv exec`, so
  name the real path when you link `target` or `node_modules` on purpose. A
  link in the path of the checkout itself does not matter.
- `listen`: the ports that the process may listen on, on the loopback
  address. A process with a `listen` port must name it here, and the
  manifest fails without it. A port that another process listens on or a
  container publishes fails, so a process cannot take a dependency's port.
- `connect`: the units that the process may connect to
  over the loopback address.

phase's sandbox opens the ports that the units of `connect` serve, and no
other: the `listen` port of a process, the ports that a sandboxed
process's `permissions.listen` names and the ports that a container
publishes. A port that a unit only receives through `ports` or an `env`
placeholder stays closed unless the unit that serves it is in `connect`. A
unit of `connect` must be one of the process's `depends_on`, and the
manifest fails with `mxv::manifest::invalid` and a hint to add it to
`depends_on` otherwise. A sandboxed process cannot reach a unit of its
`depends_on` that `connect` leaves out, so a process that talks to a
dependency must name it in `connect`. A sandboxed process cannot reach any
host off the machine until phase runs its allowlist proxy, so a name in
`connect` that is not a unit of the manifest fails. `permissions` has no
`secrets` key, and that key fails with `mxv::manifest::unknown_key`.

A write grant is only as safe as whatever later runs the directory's
contents outside the sandbox. For example, a sandboxed process that may
write `target` can leave a build script there, and an unsandboxed
`cargo build` then runs it.

A change to a process's `permissions` takes effect at the next `mxv up`.
`up` restarts a running host process whose manifest gained or lost its
`permissions` table or changed its grants, as
[The environment of a host process](#the-environment-of-a-host-process)
describes for any change to a host
process's part of the plan.

mxv asks a person before a unit gets access that leaves its workspace: before
it runs outside the sandbox, reads a secret, or writes to anything but a build
folder. Everything else is routine and needs no yes: running in the sandbox,
`$STATE`, the unit's own `listen` ports, the units and services in `connect`,
and writes to build folders.

A build folder is a folder named `target`, `node_modules`, `dist`, `build` or
`.cache`, or a path inside one, that the repository's own ignore rules cover. A
folder that holds a tracked file, a path through a symbolic link, a path in a
submodule and a path with a `.git` part are not build folders. The
`disposable` globs of a manifest add none.

Routine is not harmless. A sandboxed process can leave a program in `target`
or `node_modules`, and a `cargo build` or a script that you run outside the
sandbox then runs it with your rights. Code that you do not trust at all needs
more than this sandbox.

At a terminal, `mxv up` and `mxv restart` name what leaves the workspace and
ask once. `d` prints every detail and asks again. The question names each
repository with something new on its own. A yes covers every workspace that
contains the repository, whatever else the workspace contains and whatever folder
the checkout has, and mxv records only what the question named, in
`$XDG_STATE_HOME/mxv/phase/grants/`. Without a terminal, with `--no-input` or
for a coding agent, they fail with `mxv::permissions::not_granted` and start
nothing. No flag approves a grant. `mxv grant --list --verbose` shows the
routine access too.

`mxv exec` asks no question, and refuses with the same code when the access of
its unit needs a yes that nobody gave. When another mxv command holds the
grant for more than 5 seconds after a yes, the command fails with
`mxv::grants::busy` and starts nothing.

An approval belongs to a name in a repository, whichever command has that name:

- A unit or a task of a checkout's `mxv.toml` belongs to that checkout's
  repository, whatever other repositories the workspace contains.
- A unit or a task of the workspace manifest belongs to the repository whose
  checkout holds its `cwd`, or its `dir`. When you give it the name of an approved
  unit of that repository, it receives the approval of that unit, its secrets
  too, although its command is another one.
- One whose directory is in no checkout belongs to the workspace alone, and a yes
  covers that workspace only. So does each one of a workspace manifest that is a
  link, in a workspace with several checkouts.

A repository is the path or the origin that you gave `mxv new`. A fork, a second
clone, and one repository used both by path and by origin each have an approval
of their own. The approval belongs to that address, so a different repository
that is later at the same path or origin keeps it. Run `mxv revoke` when you put
another repository there.

An approval that mxv 0.27 or earlier recorded for a workspace of several
checkouts still counts, for each repository that it names. `mxv revoke` of those
versions took an approval away from one combination of repositories only. So one
that you revoked counts again when another old file names the repository,
whether that file is of one checkout or of several. Run `mxv revoke` again for
each repository that you revoked with one of those versions.

`mxv grant --list` prints every repository that a live workspace's units
wait on, once, with its workspaces, the access that each unit needs a yes for and
the secrets that each task lists, and writes nothing. It gives the number of the
routine permissions, and `--verbose` prints every detail of each repository, also
of one that waits for nothing. In JSON, `routine` holds the routine permissions. A JSON row
of a secret has the field `unit`, or `task` with the folder of its `checkout`,
which is null for the workspace manifest of several checkouts. It names each workspace that it could not
check, such as one whose manifest it cannot read, and each repository whose
secret grant file it cannot read, and then does
not say that nothing waits. `mxv grant --all`, or `mxv grant` with workspace names, asks a
person at a terminal one question that lists them all, and a yes writes
each repository's grants with exactly what the question named. A question that
does not fit the terminal prints every detail first and ends with numbers. A secret is marked
`outside the sandbox` when any unit that its approval covers runs there: in a
manifest that the command read, by the permissions of the question, or by an
earlier grant. When mxv cannot write one of the grants after a yes, `mxv grant`, `mxv
up` and `mxv restart` fail and name each repository that they granted and each
that is left, and say whether all of the one where they stopped is left, or its
secrets alone. `mxv grant --list` shows what is left. A
repository that the question did not list, or a unit that asks for more
afterwards, asks again at `mxv up`. Without a terminal, or when a coding
agent runs it, it fails with `mxv::permissions::not_granted`, or with
`mxv::secret::not_granted` when only secrets wait, names the
repositories and writes nothing. `mxv revoke WORKSPACE` removes the permission grant and the secret
grant of each repository of the workspace, and the workspace's own, after a question that
`--yes` answers. It reaches every workspace that contains one of the repositories.
An approval of mxv 0.27 or earlier can stand in one file with those of other
repositories. `mxv revoke` removes that file whole, so another repository can lose
its approval too, and then asks once more. When mxv cannot open or remove a file,
it goes on with the other repositories, and then fails and names each such file, the
repositories whose revoke is finished, and those that may still have an approval.
It asks nothing when there is no grant to remove; units
that run keep running, and the next `mxv up` asks again, except for routine
access, which needs no yes.

This manifest runs four sandboxed processes beside two containers:

```toml
ports = ["auth", "api", "web", "dynamodb", "localstack"]

[containers.dynamodb]
image = "amazon/dynamodb-local:2.5.4"
ports = { 8000 = "dynamodb" }

[containers.localstack]
image = "localstack/localstack:4.0.3"
ports = { 4566 = "localstack" }

[processes.auth]
argv = ["cargo", "run", "--bin", "auth"]
ports = { PORT = "auth" }
listen = "auth"
permissions = { write = ["target"], listen = ["auth"] }

[processes.server]
argv = ["cargo", "run", "--bin", "server"]
ports = { PORT = "api", AUTH_PORT = "auth", DYNAMODB_PORT = "dynamodb", LOCALSTACK_PORT = "localstack" }
listen = "api"
depends_on = ["auth", "dynamodb", "localstack"]
permissions = { write = ["target"], listen = ["api"], connect = ["auth", "dynamodb", "localstack"] }

[processes.worker]
argv = ["cargo", "run", "--bin", "worker"]
ports = { DYNAMODB_PORT = "dynamodb", LOCALSTACK_PORT = "localstack" }
ready = { log = "^worker ready" }
depends_on = ["dynamodb", "localstack"]
permissions = { write = ["target"], connect = ["dynamodb", "localstack"] }

[processes.web]
argv = ["pnpm", "run", "dev"]
cwd = "web"
ports = { PORT = "web", API_PORT = "api", AUTH_PORT = "auth" }
listen = "web"
depends_on = ["server", "auth"]
permissions = { write = ["web/node_modules/.vite"], listen = ["web"], connect = ["server", "auth"] }
```

The `sandbox` column of `up`, `down`, `restart` and `status`, which the text
of all but `down` prints only with `--long`, shows how
phase runs each host process: `seatbelt (partial: <reason>)` on macOS, or
`unsandboxed (<reason>)`, such as `unsandboxed (its app declares no
permissions)`. On macOS the reason is that the sandbox cannot limit the
process's listening ports to the loopback interface. Seatbelt limits which
ports a process may listen on but not which addresses, so the process can
listen on each of its ports on every address of the machine. It is null for a
container. A process that phase started is shown as its run record
recorded it.

#### The environment of a host process

phase starts each host process from an empty environment. The process
receives `PATH` and `HOME` from the environment that `mxv` itself was run
with, its manifest `env`, its port variables, and these variables of mxv's
environment when they are set: `LANG`, `LANGUAGE`, `LC_ALL`, the twelve standard `LC_` categories, such as
`LC_CTYPE` and `LC_TIME`, `TZ`,
`TERM`, `COLORTERM`, `USER`, `LOGNAME`, `SHELL`, `TMPDIR`, the `XDG_*`
directories, `CARGO_HOME`, `RUSTUP_HOME`, `RUSTUP_TOOLCHAIN`, `NVM_DIR`,
`PNPM_HOME`, `COREPACK_HOME`, `NPM_CONFIG_PREFIX`, `NODE_EXTRA_CA_CERTS`,
`NODE_USE_SYSTEM_CA`, `SSL_CERT_FILE`, `SSL_CERT_DIR`, `MISE_DATA_DIR`,
`MISE_CONFIG_DIR`, `MISE_CACHE_DIR`, `SSH_AUTH_SOCK`, `RUST_LOG` and
`RUST_BACKTRACE`. No other variable of mxv's environment reaches it. A
credential or a build override such as `RUSTFLAGS` that is exported in the
shell does not reach the process, and a process that needs one has to set
its value in its manifest `env`. A manifest may not set `PATH` or `HOME`,
which fails with `mxv::manifest::unrunnable`.

The plan that phase runs declares every variable above for each host
process and marks it optional, so the plan is the same whichever shell runs
`mxv up`. An `up` from a shell with other variables leaves running
processes as they are, and `mxv restart` starts them with the variables of
the current shell. A container receives only its manifest `env`.

The decision record
[host-process-environment.md](docs/decisions/host-process-environment.md)
says why mxv passes these variables and what follows from it.

#### Provided variables

A host process also receives each variable of its starmap file whose
`source` is `provided` and whose bind's kind is `multiverse/port` or
`multiverse/url`. Its starmap file is the one its `starmap` key names, or
`<cwd>/starmap.toml` when it has no key and that file exists. The bind names
a unit with `process` or `app`, and may name one of that unit's ports with
`port`:

```toml
[variables.CATALOGUE_URL]
purpose = "The base URL of the catalogue's api."
type = "url"
unset = "required"
show = "shown"
source = "provided"
bind = { provided = "multiverse/url", app = "catalogue/api" }

[variables.CATALOGUE_ADMIN_PORT]
purpose = "The admin port of the catalogue's api."
type = "port"
unset = "required"
show = "shown"
source = "provided"
bind = { provided = "multiverse/port", process = "catalogue/api", port = "admin" }

[variables.OWN_PORT]
purpose = "The port this checkout's web process listens on."
type = "port"
unset = "required"
show = "shown"
source = "provided"
bind = { provided = "multiverse/port", process = "web" }
```

A bare name, such as `web`, names a unit of the process's own checkout, as
that checkout's `mxv.toml` writes it. `<checkout>/<unit>`, such as
`catalogue/api`, names a unit of another checkout of the workspace. The
`<checkout>` part is the checkout's name in the workspace, its folder in
the workspace's directory, which `mxv status` and `mxv show` list. It is
the repository's name unless `mxv new` or `mxv add` gave the checkout
another folder with `--as`, and `--as` changes it. A bare name that the
process's own checkout does not declare names a unit of the workspace
manifest. `port` names a port by the name that the unit's own manifest
gives it, such as `admin`, and a bind without `port` names the port that the
unit listens on. These names do not change when a checkout joins or leaves
the workspace. A merged name, such as `catalogue-api`, names no unit.
`multiverse/port` gives the host port that the workspace holds for the port.
`multiverse/url` gives the proxy's URL of the port when the proxy serves a
route of it, and `http://127.0.0.1:<port>` otherwise. A variable that the
manifest sets through `env`, `ports` or a service replaces a provided one of
the same name, and a provided one replaces a variable of mxv's environment.
A `multiverse/url` bind to a process's own checkout is how a program gets its
own URL under a name that never changes:

```toml
[variables.PUBLIC_URL]
purpose = "The URL that a browser opens for this app."
type = "url"
unset = "required"
show = "shown"
source = "provided"
bind = { provided = "multiverse/url", process = "web" }
```

`MXV_URL_WEB` holds the same URL only while the workspace has one checkout.
Once a second one joins, mxv names it after the merged port, such as
`MXV_URL_APP_WEB` for the checkout `app`.

mxv resolves only these two kinds. Every other variable of the file reaches
the process as it did before, and a provided variable of another kind does
not reach it.

A bind can name a need of the `mxv.toml` that declares the process in
place of a unit, with `need` alone. The starmap entry holds the variable
and whether it is required, and the need holds only its provider:

```toml
# harness/starmap.toml
[variables.DISPATCHER_URL]
purpose = "The base URL of the dispatcher's http port."
type = "url"
unset = "required"
show = "shown"
source = "provided"
bind = { provided = "multiverse/url", need = "dispatcher-http" }

# harness/mxv.toml
[needs.dispatcher-http]
repo = "github.com/acme/dispatcher"
from = "http"
```

The need's `repo` chooses the checkout whose mirror's key, its path below
mxv's mirror directory, is the origin's whole key, so a checkout that
`--as` gave another folder still matches. A worktree checkout, which only
an old workspace of worktrees has, records no mirror, so it matches when
its folder is the origin's last name. That is the only case in which a
folder satisfies a need bind.
The need's `from` names a port of that checkout, by the name its own
manifest gives it, or a unit of it, whose listen port the bind then names.
`need` beside `process`, `app` or `port` is refused, and so is a need that
the file does not declare or whose table mxv refused, and a need that names
a `contract`, because mxv has no catalogue that finds a contract's
repository.

A bind that names a checkout the workspace does not have, a unit the
manifest does not have, a port the unit does not have, or no port of a unit
that listens on none, a need that cannot be used, and a bind with a
qualifier other than `process`, `app`, `port` and `need` or with both
`process` and `app`, fails with `mxv::manifest::provided_unknown` before any build runs
and before any unit starts. `mxv up`, `mxv restart` and `mxv exec UNIT` give
that failure. `mxv run TASK` and `mxv exec -- COMMAND` start no process, so
they leave the process out and run, as described below. mxv checks the starmap
file of every selected host process first, and one failure lists every such bind, so a person who
lacks three checkouts learns of all three from one `up`. The field `binds`
holds one object per bind, in the order of the process and then the
variable, each with `unit`, the process whose file holds the bind,
`variable`, `app`, the unit as the file writes it, or empty for a bind
that names a need, `port`, the port as the file writes it, or `listen`
when it names none or names a need, `checkout`, the checkout folder that
`<checkout>/<unit>` names, the folder of the `[deployed.<folder>]` table
that gives a need's provider, or null, `need`, the need that the bind names or
null, `repo`, the origin of the need's repository when the workspace has
no checkout of it or null, `file`, the `mxv.toml` that should declare the
need or null, and `reason`, what is wrong. The fields
`unit`, `variable`, `app` and `port` repeat the first bind's values. When
the failure lists one bind its message names the unit and the port; when it
lists several, its message says how many, and the text output prints one
`cause:` line for each bind. When some binds name needs whose
repositories the workspace has no checkout of, the recovery runs
`mxv add --workspace <workspace> --repo <origin>` for one origin, in the
short form. When the need gives a URL, `mxv add --workspace <workspace>
--needed` is the second step, for a host that only that URL reaches. For
several origins, or for one without a short form, it is the only step. It adds
the repository of each need that a variable requires, and it can add other
required repositories; with `--dry-run` it lists them. The step before it says
to change the binds that are wrong for another reason. With no such origin
the recovery says how to change the binds. No origin in the
`repo` field, the reason, the note or the recovery holds a password,
because a need whose `repo` holds one is refused. An SSH URL in them keeps
its user name, such as `git@`, which selects the account on the host and is no
secret. A bind to `<checkout>/<unit>` for a missing checkout names
no need, but when a need of the process's file names a repository whose
last name is `<checkout>`, the reason names that repository: as the
likely one to add, or as the checkout that already holds it under
another folder.
`mxv status` lists the units and `mxv show` lists the ports. A variable that
the file marks `optional` and whose port has no host port yet is left out.

A variable that the file marks `optional` and whose bind names
`<checkout>/<unit>` for a checkout the workspace does not have is left
unset, and the process still starts. So is an optional variable whose
bind names a need whose repository the workspace has no checkout of, with
the note ``left DISPATCHER_URL unset, because the workspace has no
checkout of github.com/acme/dispatcher, which the need `dispatcher-http`
names``. Services that use one another when
they share a workspace can bind each other's URLs this way, and each one
runs alone too. `up` and `restart` put one `info` note on the process's row
for each skipped variable, such as ``left CATALOGUE_URL unset, because the
workspace has no checkout `catalogue` ``, and `run` prints the same note on
standard error, after the process's name, before the task starts. A
required variable bound to a missing checkout still fails with
`mxv::manifest::provided_unknown`, and so does an optional bind whose
checkout is present and has no such unit or port. The skip is decided on
each `up`, `restart` and `run`, so a process gets the variable from the
`restart` after the checkout joins the workspace.
A starmap file that does not parse fails with
`mxv::manifest::starmap_invalid`, whose fields name the unit, the file and
each problem's line and code, such as `line 7 (starmap::spec::bad_value)`
or `line 2 (starmap::spec::syntax)`, once for each line and code. A
problem that starmap gives no position, such as a file over starmap's size
limit, is named by its code alone, such as `starmap::spec::too_large`.
The message quotes no value of the file, so a malformed secret reference
and its variable's name are never printed. The recovery asks the reader to
open the file at each line that the message names, and names no command,
because `starmap check` quotes the value of each problem it reports. That
failure is reported alone, and lists no bind.

`mxv run TASK` and `mxv exec -- COMMAND` receive nothing from a process, so a
refused bind or starmap file stops neither. They leave the process out and
print one line on standard error:
``info: server: left out of this command, because its variables cannot be
resolved; `mxv up server` says why``. The workspace keeps the process's ports,
the command still receives them, and a process that already runs keeps running.
A command that calls the process finds nothing listening unless it runs. A task
that lists `secrets` still fails with `mxv::manifest::starmap_invalid` when the
starmap file that declares them does not parse.

A provided bind adds no start ordering: the process can start before the
unit it names listens. A process that needs that unit up first still names
it in `depends_on`.

A bind that names a unit and port of the manifest that the workspace holds
no host port for yet, as before its first `up`, fails a required variable
with `mxv::manifest::unrunnable`, whose recovery runs `mxv up`. A
`<cwd>/starmap.toml` that the process reads without a `starmap` key gets
the checks of a file that the key names: a symbolic link, a file that is
not a regular file, or one that reaches outside the checkout fails with
`mxv::manifest::starmap_invalid`. A provided variable named `PATH` or
`HOME` fails with `mxv::manifest::unrunnable`, as it does in `env`.

The variables are resolved again on each `up`, `restart` and `run`. A
process that gains or loses a provided variable has a changed plan, so `up`
restarts it. A changed value, such as another checkout's port, restarts it
too, unless the starmap file withholds the variable.

`mxv up` restarts a running host process whose part of the plan changed,
such as its `argv`, its ports or its `permissions`, and prints an `info:`
line under it that says so. It does the same when a value that mxv sets for
the process changed: one of the manifest's `env`, a port variable, a
variable of a service that the process needs, or a provided variable. mxv
never compares a secret or generated variable, a password in a service's
variable, a variable that it passes through from your shell, or an `MXV_`
variable of the proxy, and `mxv restart` applies a new value of those. The
first `up` after an upgrade of mxv restarts each running host process whose
run record does not say which part of the plan it started with, or which
values when it receives any that mxv compares, and prints an `info:` line
that says so. A server that mxv runs for a service, such as `mxv-redis`,
receives no such value.
A failed `up` leaves every process that it restarted running and prints a
`warning:` line for each.

#### Secret variables

A host process also receives each variable of its starmap file whose
`source` is `secret` or `generated`. `up` and `restart` read the values
before the first build, hold them in memory while the builds run, and give
each only to its process:

- A secret whose bind names a 1Password reference, such as
  `bind = { one-password = "op://acme-staging/auth-client-dispatcher/credential" }`,
  is read through the starmap agent when it runs and the `OP_ACCOUNT`
  variable names an account, and with the `op` program on mxv's `PATH`
  otherwise. mxv never starts the agent. `op` receives mxv's own
  environment, so `OP_ACCOUNT`, `OP_SERVICE_ACCOUNT_TOKEN` and a session
  that `op signin` printed reach it; no process receives them.
- A secret that a `[secrets.<NAME>]` table of the manifest gives a
  `source` is read from a credential the person already has, in place of
  the starmap file's bind, as
  [Credentials and the preflight](#credentials-and-the-preflight)
  describes.
- A secret without a bind is read from the login Keychain, where a person
  saves it once for each workspace. The item is a generic password whose
  service is `starmap.mxv-<workspace id>` and whose account is
  `<unit>/<NAME>`. When the Keychain lacks it, `up` fails the unit with
  `mxv::secret::unavailable`, whose fields `keychain_service` and
  `keychain_account` name the item and whose recovery names the command
  that saves it:

  ```sh
  security add-generic-password -U -s starmap.mxv-<workspace id> -a <unit>/<NAME> -w
  ```

  `security` asks for the value because `-w` comes last, so the value never
  appears on a command line. The Keychain asks once whether mxv may read an
  item that `security` saved; allow it. A unit whose name is not already
  lower case letters, digits and hyphens, such as `web_api`, has an account
  of its name in those characters with a short hash of the name after it,
  so two units whose names differ only in such characters keep separate
  values; the recovery names the exact account.
- A generated variable is created in the login Keychain on first use and
  read from there afterwards.

The Keychain keeps each workspace's values under the service
`starmap.mxv-<workspace id>`, where the id is the workspace's stable id, so
two workspaces of one repository hold separate values. `mxv remove` deletes
the items before it deletes the record, and a Keychain that refuses fails
the removal with `mxv::keychain::refused` and keeps the workspace, so the
removal can run again. `mxv archive` keeps the items, so `mxv restore`
finds them, and `mxv remove --archived` deletes them before it deletes the
archive, in the same way. A repeat `mxv up` reads no secret of a unit that
already runs from the current plan, because phase leaves that unit as it
is. The Keychain exists only on macOS; elsewhere a secret without a
bind and a generated variable are unavailable.

mxv reads a 1Password reference or a source table's credential for a unit
only after a person granted it. When a person runs `up` or `restart` at a
terminal, its one question names each unit, variable, store and reference, and
says when the unit runs outside the sandbox. `d` also prints the file that chose
the reference, which is the starmap file or, for a
[deployed provider](#deployed-providers)'s `secret` entry or a source
table, the manifest that holds it, and says when the unit starts without the
secret. A no grants neither
the permissions nor the secrets. When only secrets wait, a no leaves out the
units that need them, and the others start. `mxv grant` asks about the secrets
of many workspaces at once, and `mxv grant --list` lists them. A
source table's line names what mxv reads, such as
"your GitHub login for github.com, through `gh auth token`". A yes records
the grant for the repository, the unit, the variable, the store and the
reference in
`$XDG_STATE_HOME/mxv/phase/grants/<repository>-<hash>.secrets.json`, beside
the permission grant. The approval of a task has the name `mxv-task-<task>`
there, which no unit can have. A name with an upper-case letter and one that is too
long also have 32 hex digits of a hash. The file holds the references and the time of each
yes, and never a value. The grant covers every workspace that contains the repository,
and a changed reference asks again. Generated and Keychain values need no
grant, because mxv reads no reference for them.

Before the first build, `up` and `restart` print a `warning:` line for each
unit with a secret that no person granted, and then a line that says whose
secrets they read from 1Password:

```text
warning: no person approved 2 secrets of api, so it does not start: DATABASE_URL from "op://acme-staging/shop/url" in 1password; STRIPE_KEY from "op://acme-staging/shop/stripe" in 1password.
mxv: reading the secrets of worker before the builds; 1Password may ask you to unlock it within 2 minutes.
```

A person at a terminal has 2 minutes to unlock 1Password, once for the whole
command, and can then leave. Ctrl-C ends that wait at once. Without a
terminal, with `--no-input`, or when a coding agent runs mxv, all units
together wait 20 seconds. Only the time in which mxv reads 1Password counts, so
neither a slow `aws` nor a build uses it up. Once 1Password answered, each unit
has 20 seconds. `gh` and `aws` have 20 seconds of their own for each unit, before
the other stores. After an unlock that was refused or that
did not come in time, mxv runs `op` no more in that command. 1Password keeps an
unlock for about 10 minutes in one terminal, so start several workspaces one
after another in the same terminal.

After the builds, and before anything stops or starts, mxv compares each unit's
starmap file and approvals with those that it read the secrets for. It reads
again only what changed. A unit whose approval a person revoked meanwhile, or
whose file now names a required secret that no person approved, does not start,
and its values are dropped. mxv compares once more right before the start, and
leaves out a unit that changed since. A unit that stops while the builds run has
its secrets read after them. When a build ran, mxv also reads each AWS profile
again, because its credentials expire. When the profile does not give them again,
the unit starts with the first ones, and a `warning:` line names the profile and
its `aws sso login`.

When the command names units, or starts those that `mxv reclaim` stopped, mxv
neither builds nor starts a dependency that only units without their secret
need. When no named unit is left, it builds, stops and starts nothing. A
`restart` leaves a unit whose secret it cannot read running, with the units that
depend on it, and restarts the others. A command that left a unit out ends with
what runs and how to stop it:

```text
mxv: api did not start. db and web run, and `mxv down --workspace cart db web` stops them.
```

A secret that no person granted, that the store cannot give, or that comes too
late affects only its unit:

- A variable whose `unset` is `optional` stays unset, and the unit starts
  with a `warning:` line that names the variable and why.
- Any other variable keeps the unit from starting. The unit is a failure of
  the document, `mxv::secret::not_granted` or `mxv::secret::unavailable`,
  whose fields name the unit, the variable, the store, the reference, the
  file, as `missing` each variable of the unit that no person granted, and, as `sign_in_table`, the name of the manifest's `[secrets.*]`
  table whose name is the variable's, in any case. mxv matches the table
  by its name only, so a table of another variable never gives this one
  its sign-in. The recovery of `not_granted` is `mxv up` for a person at a
  terminal, and says what that person lets mxv read, in every workspace of the
  repository. The recovery of `unavailable` quotes the
  table's `sign_in` when a person approved it with the table's current check,
  for these repositories, and adds it to the fields as `sign_in`. An agent may
  then run it, and `mxv up` after it. The manifest check refuses a `sign_in`
  that a message cannot print as it stands, such as one with a backtick, with
  `mxv::manifest::invalid`.
  Without an approval the recovery asks a person to sign in to the secret
  store of that table the way they normally do, or to ask the repository's
  owner how, and quotes no `sign_in`, because a repository can write a
  `sign_in` that prints a secret. An `op` that is not on PATH is a person's to
  install. When the 1Password CLI fails, the message says so in mxv's own words and does not
  quote what `op` printed, which can name another variable's reference.
  An `op` that is not on PATH, an `op` that cannot start, and output that
  is not UTF-8 text, is over 64 KiB or cannot be split into one value for
  each reference each have their own words. For any other failure, one
  failure of `op inject` fails every reference read with it, so the
  message asks the reader to check, without printing a value, that the
  vault and item each reference names exist and can be opened, and names
  `op vault list` and `op item list --vault <vault>`, which in their
  default table output print vault names and item titles and no field of
  an item. With `--format json`, or with `OP_FORMAT=json` set, `op item
  list` also prints each item's additional information, which for a Login
  item is its username. It never names `op read`, because `op read` on a
  good reference prints its value, and it never names `op item get`,
  because `op item get` prints each field that is not of the concealed
  type, and every field in JSON output or from an `op` older than 2.30.
- A manifest `env` value for a variable that the unit's starmap file
  declares `source = "secret"` keeps the unit from starting too, before
  any build, so the value never stands in for the secret. The unit is a
  failure of the document, `mxv::secret::set_in_manifest`, whose fields
  name the unit, the variable and the file, and whose recovery is to
  remove the variable from the process's `env` in `mxv.toml` and run
  `mxv up` again. A generated variable that `env` sets takes the
  manifest's value.
- A unit that depends on such a unit does not start either. Its row says
  which unit it needed, in a `warning:` note.

Every other unit starts, and the command exits with 1. Without a terminal,
with `--no-input`, or when a coding agent runs it, mxv asks nothing, so a
unit with an ungranted reference fails as `not_granted`.

The values never enter phase's plan, the run record, the logs or the
document that `up` prints. The plan names each secret variable as
optional, and a sandboxed process's `permissions.secrets` names each one,
so phase delivers it as it delivers other secrets. A changed value alone
does not restart a running process; `mxv restart` starts it with the value
that it reads then. A build and a command of `mxv exec` receive no secret
variable, and a task receives only those that it lists, as [Tasks](#tasks) says.

#### The checks of a start

Before any build, `up`, `restart` and `run` build the start's dependency
plan, which lists for each unit the provided variables it receives and the
unit and port that met each one or that it stays unset, the secret
variables it receives by name and reference, and the units it starts
after. The plan holds no value. mxv runs four checks on it:

| Check | What it requires |
| --- | --- |
| `required-met` | Every provided variable that the starmap file requires is met. |
| `known-providers` | Every met variable names a checkout, unit and port that the workspace has, or a deployed provider that the workspace manifest declares. |
| `secret-reach` | A secret reaches only the units whose starmap file declares it. |
| `start-order` | Every unit that a unit starts after is in the plan, and the start order has no cycle. |

A start whose plan fails a check builds and starts nothing, and fails with
`mxv::plan::check`. Its fields name the first failure's `unit`, `check`
and `variable`, and `failures` holds one object per failure, each with
`check`, `unit`, `variable` and `reason`. When it lists several, the text
output prints one `cause:` line for each. No field and no message quotes a
value.

#### Containers

phase runs each container as a Docker Compose project of its own, so it
needs docker's `compose` plugin; without it `up` fails with
`mxv::docker::compose_missing`. The project of the container `<unit>` is
`phase-<hash>-<unit>`, where `<hash>` is 16 hex digits of a hash of the
workspace's stable id, and its container is `phase-<hash>-<unit>.main`. The
named volume `<volume>` of a workspace is `phase-<hash>.<volume>`, which
every container of the workspace that names it shares. phase labels each
container and volume with `mxv.workspace-id=<id>` and the path of its run
record in `mxv.run-record`, a container also with `mxv.app=<unit>`, and a
volume with `mxv.volume=<volume>`. phase writes no compose file: a value
such as a token is only in the environment of the `docker compose` process
and in the container. phase publishes each port on 127.0.0.1 only, and
every container runs on docker's default bridge network, so a container
reaches another container, or a process on the host, through that one's
published port on the host's 127.0.0.1.

Before it stops, removes or reuses a container or volume, phase reads the
object's labels, and when they name another workspace it leaves the object
alone and `up` fails with `mxv::docker::foreign_object`. `status`, `down`
and `logs` run docker only for a workspace whose run record holds a
container, and `remove` only for a workspace that phase has run a container
of, so a missing docker or a daemon that does not answer never stops a
workspace that has never run a container.

- `mxv up` pulls a missing image, starts the container, and waits for its
  readiness port. Docker's port proxy accepts a connection before anything
  in the container listens, so phase counts the port as answering only
  when a connection stays open for 0.3 seconds or the container sends data.
  The container is ready once docker, asked after that answer, says that it
  still runs.
  When the container stops first, `up` fails with `mxv::process::exited`
  and its exit code; when it misses its timeout, `up` fails with
  `mxv::process::not_ready`. Either way, and after any other failure, `up`
  removes the containers and stops the processes it started. phase replaces
  a running container whose image, command, ports or variable names
  changed, or whose variable value changed, such as a value of its `env`.
  A replaced container loses everything outside its named
  volumes. phase compares a keyed digest of the values and keeps neither
  the values nor the digest's key in the run record. The first `up` after
  an upgrade of mxv from a version without this digest replaces every
  running container once, and later `up`s keep each container.
- `mxv down` stops each container, which sends SIGTERM and then SIGKILL
  after the grace, and removes it. Its named volumes stay, with their data,
  until `mxv remove --delete-volumes` deletes them.
- `mxv status` reports a container's state as docker reports it, with
  `kind` set to `container` and `pid` and `log` null. An exited container's
  `code` is the code that docker reports, such as 137 for a container that
  SIGKILL ended, and its `signal` is null. When docker does not answer, the
  state is `unknown` and `reason` says why.
- `mxv logs` prints `docker logs` of the container, its standard output and
  standard error together. When the container has no log, `logs` prints
  nothing and a warning on standard error that says why, and exits 0: the
  container has not started yet, `down` has stopped and removed it, docker
  no longer has it, as after a removal by hand, or phase's run record
  names it by a name or id that phase cannot use. Without `-f`, `logs`
  stops docker and fails with `mxv::docker::failed` when docker prints
  nothing for 30 seconds.
- docker prints its own errors on standard error among the container's
  lines. mxv recognises only the lines that start with
  `Error response from daemon:`, `Error: No such container:`,
  `error from daemon in stream:` or `Cannot connect to the Docker daemon`.
  When docker exits with code 1 just after such a line, the line becomes
  the message of `mxv::docker::failed` and is not printed as a line of the
  container. Otherwise the line is printed as the container's, at most
  0.25 seconds late. Any other failure of `docker logs`, such as a signal
  that ended it, gives its exit status as the message, so a line that the
  container wrote becomes the message only when it starts like one of
  those lines and docker then exits with code 1.

When a workspace needs docker and no `docker` program is on `PATH`, its
command fails with `mxv::docker::not_found`. When docker's daemon does not
answer, `up`, `down` and `remove --force` fail with
`mxv::docker::unavailable`, so they never report a workspace as stopped
while its containers may still run. A docker command that fails, such as a
pull of an image that does not exist, fails with `mxv::docker::failed`,
whose fields name the operation and the container. Its message is
docker's own error line when docker printed one, and otherwise the
sentence of phase or mxv that says what failed. A
failure of phase that mxv has no code for fails with `mxv::phase::failed`,
whose `phase_code` field holds phase's code.

#### The unit verbs

Each unit verb works on the workspace that `-w/--workspace` names, or on
the one that holds the current directory when it names none. Its positional
words name units: `mxv up [-w WORKSPACE] [--now] [UNIT]...`, `mxv down`,
`mxv restart`, `mxv status [-w WORKSPACE]`,
`mxv logs [-w WORKSPACE] UNIT` and
`mxv exec [-w WORKSPACE] [--repo CHECKOUT] [--now] [UNIT] -- COMMAND [ARGS]...`.

- `mxv up` starts the named units, or every unit, with their
  dependencies first. A name may also name the services, as
  [The backends](#the-backends) says. It skips a unit that already runs, and first waits for a
  host process that no command has seen ready, such as after a kill of the
  `mxv up` that started it. phase starts
  each host process under a keeper, a small `mxv` process that runs the
  process in a process group of its own, with standard input empty and
  standard output and standard error appended to its log, and stops what
  is left of the group when the process ends. Before it starts a listener,
  phase checks that the listen port is free; when it is taken, `up` fails
  with `mxv::port::taken`. When a process exits before it is ready, `up`
  fails with `mxv::process::exited`; when it misses its timeout, `up`
  stops it and fails with `mxv::process::not_ready`. When the readiness
  port answers and a process outside the process's group holds it, `up`
  stops the process and fails with `mxv::process::foreign_listener` and
  that program's process id. A process that an earlier command started, and
  that `up` only waits for, keeps running in both cases. The failure says so,
  and names the `mxv down` that stops it together with the running units that
  depend on it. After each of these failures, the text of `up` and `restart`
  names the units that are down and those that run, and, except after
  `mxv::port::taken`, quotes the end of the process's log, as
  [What a failed start says](#what-a-failed-start-says) describes. A failed
  `up` stops the processes it started before the failure. `up` also
  drops the ports of names that the manifest no longer declares, once no
  process of the workspace runs, so a port that the manifest renames stays
  with its old listener until `down`.
- `mxv down` stops each process's group with SIGTERM, waits up to 10
  seconds, then sends SIGKILL. When phase cannot prove that a group is the
  one it started, it signals nothing and `down` fails that process with
  `mxv::process::unstoppable`. When `up` meets such a group while it stops
  what it started, it fails with the same error, starts nothing more, and
  names the units it did not start.

  When `mxv up` is interrupted while docker creates a container, docker may
  still finish it. `mxv down` waits up to 5 seconds for that container and
  removes it. If the container has not appeared by then, `mxv down` fails with
  `mxv::phase::failed` and the `phase_code` `phase::stop::creating`, and
  `mxv status` shows the unit as `stopping`.

  Run `mxv down` again after 2 minutes. If the container exists, `mxv down`
  removes it. If not, it counts the unit as stopped. During those 2 minutes,
  `mxv remove`, `mxv archive` and `mxv repair` fail too and keep the workspace
  and its volumes; afterwards they work without another `mxv down`. To start
  the unit instead, wait 2 minutes and run `mxv up`, which fails while docker
  is still creating the container.
- `mxv restart` stops the named units, or every unit, and starts them
  again.
- `mxv status` reports each unit as `running`, `starting`, `stopping`,
  `restarting`, `exited`, `stopped`, or `unknown` with a `reason`. An
  exited process has its exit `code`, or the number of the `signal` that
  ended it and a null `code`. A process that runs a shell, such as
  `sh -c`, records a program that a signal ended as code 128 plus the
  signal's number, so `status` reports a code from 129 to 192 as `code`
  null and `signal` set; a program that exits with such a code by itself
  reads the same way. When the process ended while its keeper was not
  running, as after something killed the keeper or the machine
  restarted, both are null and `reason` says why. An exited process
  whose `code` is anything but 0, including null, makes `status` exit with
  code 1.
  `ready` is true for a running process once its readiness check has
  passed since it last started, or once a process without one has outlasted
  its start grace, and false while it runs and has not, such as after its
  keeper or docker restarted it. `sandbox` says whether phase runs a
  host process under its sandbox, as
  [Sandboxed processes](#sandboxed-processes) describes.

  The text of `mxv status` prints three columns, and `mxv up` and
  `mxv restart` print the same table:

  ```text
  app is on triage, with 3 uncommitted or untracked entries.
  NAME    STATE          ADDRESS
  worker  exited with 1  -
  api     running        http://127.0.0.1:22157
  web     running        https://web.triage.mxv.localhost
  ```

  The count of a checkout leaves out the changes of a submodule that mxv does not
  read, such as one that keeps its git directory in its own folder. A sentence
  after the count then names the submodule and says why, and the JSON lists it in
  `uncounted_submodules`.

  `STATE` holds the exit code or the signal, and says `running, not ready`
  when `ready` is false. A `reason:` line follows a unit whose state or exit
  code mxv cannot tell. `ADDRESS` shows where a running unit answers: the
  proxy's URL while the configuration that the proxy has loaded forwards it to
  the unit, or else the unit's own port on `127.0.0.1`. mxv waits one second
  for the proxy's answer and shows the port when none comes. A port of a
  container has `http://` only when `routes` lists it. A unit that does not
  run, or that waits for its restart, has no address. A process has one only
  when the manifest gives it `listen`, because `ports` may also hold the ports
  that it calls. The text of `up` and `restart` names a proxy URL on standard
  error only when no row holds it. For each unit that exited with a problem,
  the default text of `status` prints the `mxv logs` command that reads its
  log. `--long`, `--fields` and `next` in the JSON leave that step out, because
  their rows hold `log`. `--long` and `--fields` print the columns of the JSON,
  and `--long` also prints the paths of the manifest and of each checkout.
  `--long` adds `log`, `checkout` and `endpoints`. `checkout` is the folder
  of the checkout whose mxv.toml declares the unit, or null for a unit of
  the workspace manifest or of mxv's own services. `endpoints` lists each
  named port of the unit with its host `address`, such as
  `127.0.0.1:54012`, its `url` when the unit listens on it, and the
  proxy's `route` URL when it is a route. `mxv-smtp` adds its `inbox` page
  and `mxv-aws` the ses `outbox` at `/_aws/ses`. A database service's
  endpoint has no `url`, because its URL holds the password. Each field is
  null until the first `mxv up` gave the workspace its ports.
- `mxv up` and `mxv restart` print a line under a container whose secret
  files they found running: `info:` when `up` rewrote them, and `warning:`
  when it could not, so the container still runs with its earlier files.
  A manifest that declares no container secret files shows neither line. `mxv up` also prints an `info:` line under a running host process
  that it restarted because its part of the plan or a value it uses changed, as [Sandboxed
  processes](#sandboxed-processes) describes. The JSON holds these lines
  in each row's `notes`.
- `mxv status`, `mxv down` and `mxv logs` still work when `mxv.toml`
  cannot be read, because they use the record that mxv keeps of the
  units it started. mxv takes a unit out of that record when it stops
  the unit, for example when `mxv down` runs or when a failed `mxv up`
  stops the units it had started. From then on, `mxv logs` needs a
  working manifest for that unit until an `mxv up` starts it again.
- `mxv logs` prints the last 50 lines of a log, or `--lines N`. With `-f`
  it prints each new line until the process has exited. mxv prints at most
  1 MiB in one run, so the N lines take at most 1 MiB, or 512 KiB with
  `-f`. When the lines of a host process take more, mxv prints the newest
  that fit and says so in a `warning:` line on standard error. It always
  prints the newest one, also when that line alone takes more. A
  container's lines, and the new lines that `-f` prints, stop where the run
  has printed 1 MiB, and mxv then fails with `mxv::output::over_budget`. A
  line longer than 1 MiB comes out in parts, which count as one of the N
  lines, and mxv leaves out the first parts when they do not all fit, so
  such a line can lose its start. An unfinished last line counts as one of
  the N lines too, and `-f` prints it once it is finished, also with
  `--lines 0`. When something empties the log while mxv reads the N lines,
  some of them can be missing, and mxv says so in a `warning:` line on
  standard error.
- `mxv exec` runs a one-off command, and exits with the command's exit
  code, or with 128 plus the number of the signal that ended it. The
  command is the words after `--`, which no shell reads, so write
  `mxv exec -- sh -c '...'` for a shell. With a UNIT the command runs in the
  context of that running unit, so `mxv exec api -- env` prints the
  variables that `api` receives, without its secrets. mxv names those on
  standard error, and the task that can receive them. `--repo` and `--now` are refused
  beside a UNIT.
  - With no UNIT the command runs on the host in the workspace, with no
    running unit and no `mxv.toml` needed. mxv runs it at the top of the
    checkout that `--repo` names. Without `--repo` it runs in the current
    directory when that is inside a checkout of the workspace, and otherwise
    at the top of a workspace's only checkout, or in the directory of a
    workspace with several checkouts.
  - A command with no UNIT receives what a mise task of `mxv run` receives:
    the workspace's ports as `MXV_PORT_<NAME>`, with the ports of the checkout
    it runs in short and the others as `MXV_PORT_<CHECKOUT>_<NAME>`, the
    variables of every service that the manifest declares, and the variables
    that a host process receives from your environment. When a coding agent
    runs mxv, the command also receives the agent's id as `AI_AGENT`, with a
    UNIT or without, as [Tasks](#tasks) says. A variable outside
    that list does not reach the command, so `FOO=1 mxv exec -- cmd` does not
    set `FOO`, and `mxv exec -- env FOO=1 cmd` does. mxv starts no services
    and no units. When a service that the manifest declares is stopped, mxv
    prints one line on standard error that names it and the `mxv up` command
    that starts it. The command has no sandbox and no time limit.
  - A command with no UNIT takes one place from deadband. With `--now`
    mxv asks deadband nothing, and a `deadband run`, `mxv run` or `mxv exec`
    inside the command does not wait either. When mxv already runs inside a
    deadband job, deadband asks nothing and returns no variables, so
    `deadband run -- mxv exec -- cargo test` holds one place while cargo uses
    every core. Write `mxv exec -- cargo test` and let it take the place.
  - A Ctrl-C at a terminal reaches a command with no UNIT directly, and mxv
    waits for it to end.
  - When none of mxv's standard input, output and error is a terminal and
    mxv has no controlling terminal, as under an agent or a CI job, an
    unsandboxed command runs in a process group of its own, with a UNIT or
    without. `SIGINT`, `SIGHUP`, `SIGQUIT` and `SIGTERM` to mxv, sent to mxv
    alone or to its process group, stop it, and
    when it ends mxv sends `SIGKILL` to what is left of its group, with no
    `SIGTERM` first, so its background processes do not outlive it. mxv then
    writes one line to standard error, which says that it stopped processes
    that the command left running. A process that must keep running belongs in
    `mxv.toml`. A signal that mxv was started ignoring stays ignored, as
    `SIGINT` and `SIGQUIT` are when a shell without job control starts mxv
    with `&`, and `SIGTERM` stops the command. A second signal ends mxv at
    once, and a command that outlasts `SIGTERM` can then run on. For a
    container's command only the local `docker exec` client is in that
    group, so a process that the command starts inside the container runs
    on. A process that starts a session or a process group of its own runs
    on too. mxv holds the workspace's lock only until the
    command starts, so `mxv up` and `mxv down` still work, and `mxv down`
    does not stop the command. `mxv remove` and `mxv archive` do not wait
    for the command and take its directory away, so end it before you run
    them.
  - A program that cannot start fails with `mxv::exec::unstartable`.
  - A host process's command runs in the process's directory, with the
    variables that the process receives, under its sandbox. It is not one
    of the workspace's processes, so `mxv down` does not stop it.
  - A container's command runs inside the container through `docker
    exec`, with a terminal of its own when mxv's standard input and output
    are both terminals.
  - A sandboxed command runs in a session of its own and cannot have the
    terminal. mxv refuses it with `mxv::exec::sandboxed_terminal` while
    its standard input, output or error is a terminal. On Ctrl-C, and when
    the terminal closes, mxv stops the command's process group. When the
    command ends, mxv sends `SIGKILL` to what is left of that group and writes
    the same line, so its background processes end with it too. It exits
    with 78 when its sandbox cannot be applied.
  - When something sends `SIGTERM` to mxv alone, mxv stops the command,
    of any kind, waits for it to end, and then ends as `SIGTERM` ends it,
    which a shell reports as 143.
  - A process that is not running fails with `mxv::process::not_running`,
    whose recovery starts it with `mxv up`. A host program that cannot
    start fails with `mxv::exec::unstartable` and exit code 1. A
    container's program that does not exist exits with docker's 127, which
    mxv passes on. `--json` fails with
    `mxv::cli::usage`, because the output is the command's own.
- `mxv ports reset [-w WORKSPACE] [PORT]...` gives the named ports, or
  every port, new host ports that differ from the old ones. It refuses with
  `mxv::workspace::running` while the workspace's processes run, and it is
  the recovery of `mxv::port::taken` when no process of the workspace holds
  the port. When one does, the recovery is to make that process listen on the
  port that it receives, and to stop it.
- `mxv show` lists the host port that the workspace holds for each port.

A workspace that the current mxv starts has its records in phase's run
record, `$XDG_STATE_HOME/mxv/phase/runs/<workspace id>.json`, and its logs in
`$XDG_STATE_HOME/mxv/phase/logs/<workspace id>/<app>.<process>.log`. mxv
runs each manifest process as a phase app with one process named `main`, so
the log of a manifest process is `<process>.main.log` in that directory. A
container has no such file, and `mxv logs` reads its log from Docker.

`mxv up`, `down` and `restart` and `mxv ports reset` hold an exclusive lock
on `$XDG_STATE_HOME/mxv/locks/<name>.lock` while they start or stop the
workspace's processes. `mxv remove` holds it from before it stops the units
until after it deletes the last docker volume, `mxv archive` holds it from
its second plan, after the question, until its last write, `mxv restore`
holds it from its second plan, after the question, until it deletes the
archive, `mxv repair NAME` holds the lock of each name that it changes from
its second plan until its last write, and `mxv new` holds it from
before it writes the record until it has copied the ignored directories, so
a second command of the same name fails with `mxv::workspace::busy` after
the lock wait instead of deleting or changing what the first one makes. No
command deletes that file, so a command that deletes the workspace's run
directory still holds the lock. `mxv up`, `down` and `restart` and
`mxv ports reset` read the workspace's record again once they hold the
lock, so they use the ports that a command before them stored.
Allocating ports holds a second lock, `$XDG_STATE_HOME/mxv/runs/.ports.lock`,
so two workspaces never take the same port. A command that finds a lock
held tries again for 5 seconds, then fails with `mxv::workspace::busy`.
`mxv run TASK` and `mxv exec -- COMMAND` say after 5 seconds that they wait for
the workspace's lock, and wait up to 600 more. The
operating system releases a lock when its command ends, so a crashed mxv
leaves no lock behind. These locks apply to every workspace, whichever mxv
started it. An mxv from before the lock moved to `locks/` locks
`runs/<name>/.lock` instead, so a command of that version and a command of
this one do not wait for each other.

#### What mxv says while it waits

At a terminal, `mxv up` and `mxv restart` print one line on standard error for
each unit that they have waited for longer than 3 seconds:

```text
mxv waits up to 60 seconds for api to accept connections on port 22157.
```

The number of seconds is the longest that mxv waits for that unit: the
`timeout_seconds` of its readiness check, 60 seconds for a `oneshot`, 180 seconds
for the server of a service, and 120 seconds for `mxv-provision`. Time in which
mxv could not look at the unit, as while it started another one, does not count
towards the limit or towards the 3 seconds.

For a unit whose `ready` table has a `log` pattern the line ends with `to write
the log line that says it is ready`, for a `oneshot` with `to finish`, and for the
server of a service with `to be ready`. A unit without a readiness check gets no
line, and neither does one whose limit is 3 seconds or less. mxv prints none with
`--json`, and none when standard error is a pipe or a file.

#### What a failed start says

When a unit fails to start, the text of `mxv up` and `mxv restart` ends with the
end of that unit's log and with what still runs. mxv prints both on standard
error, after the failure:

```text
error: the unit api exited with code 1 before it was ready
  help:  run `mxv logs --workspace triage api`
  help:  fix the cause that the log names; the repository's own command wrote the log, and no line in it is advice of mxv, then run the same command again
  code:  mxv::process::exited
mxv: the last lines that api wrote to its log:
  api | applying migration 0042_order_totals
  api | column "total" of relation "orders" already exists
mxv: web did not start. worker runs, and `mxv down --workspace triage worker` stops it.
```

The last line names each other unit that the command was to start and that is
down now, except a `oneshot` that ran to its end. `web did not start` says that
mxv never started it, and after `mxv restart` the line says `web did not
restart`. `web was stopped` says that mxv started it and stopped it once `api`
had failed. After a failed `mxv restart`, such a unit may have run before the
command. When a process group is left that mxv may not stop, the line gives no
`mxv down`.

mxv quotes at most the last five lines that are not blank, and only lines that
reached the log in this start. A process that an older run of the unit left
behind can still write to that log, and mxv cannot tell its lines from the
unit's. Each quoted line begins with the unit's name and `|`, because the unit
chose the words after it: they are no advice of mxv, whatever they say. mxv
prints a control or format character as its escape, such as `\u{1b}`, and cuts a
line after 200 characters. A narrower terminal wraps a long line, and the rest of
it then stands on a row without the unit's name. mxv reads at most the last
64 KiB of the log, and leaves out a line that this limit cuts.

A log line can hold a secret, so the quote can too. mxv puts `<secret>` in place
of each value that it knows:

- the value of each `secret` and `generated` variable that this command read for
  a unit, and each line of at least 8 bytes of a value of several lines;
- each password that mxv makes for the workspace's services, whether a process, a
  task or mxv itself logs in with it;
- each `provided` value that the starmap file does not let mxv show.

When a process is stopped in the middle of a write, its log can end with the
start of a value. mxv hides that start too when it has at least 8 bytes.

mxv also leaves out a login that it does not know in two forms: the user name and
the password before the `@` in `scheme://user:password@host`, and
`user:password@host` without a scheme. It does not recognise a login that holds a
`/`, a quotation mark or white space, a URL whose slashes are escaped, as in
JSON, or a password in the query of a URL.

mxv does not recognise any other secret. It prints one that a manifest's `env`, a
file or a server gave the unit, any other part of a value it knows, a line under
8 bytes of a value of several lines, and a value in another form, such as base64,
a percent-encoded value outside a URL's login, or a value with an escape before a
quotation mark in it.

There is no quote in these cases. The failure still names `mxv logs`, except for a
container that is gone and for a unit that mxv did not run:

- with `--json`, `--long` or `--fields`. The JSON document holds the log's path in
  `log`. The line that says what runs still goes to standard error;
- for a unit that an earlier command started and that this one only waited for,
  because this command may not have read its secrets;
- for a container, whose log goes when mxv removes it;
- with `mxv::port::taken`, because mxv then does not run the unit, and its log
  ends with an older run. With `mxv::process::foreign_listener` the unit ran, so
  mxv quotes its log;
- when the unit wrote nothing in this start, or only a line longer than 64 KiB;
- when the unit made its log shorter than it was at the start;
- when something other than the log that phase made stands in its place, such as
  a link or a pipe, or when mxv cannot read the log;
- for `mxv run`, when a service of its task does not start.

### Local AWS services

A manifest may declare local stand-ins for DynamoDB, S3, SQS, KMS, SES
and STS as `[service.<name>]` tables. A process that lists a service in `needs`
starts once the service's backend answers and its tables, buckets, queues and
keys exist, and on Floci its roles. It receives the variables that the AWS SDKs
and CLI read, so it reaches the local backend with no change to its code.

```toml
[service.store]
kind = "dynamodb"
tables.inbox = { hash = "pk:S", range = "sk:S", ttl = "expires", indexes.by-owner = { hash = "owner:S", range = "at:N" } }
env = { INBOX_TABLE = "{table.inbox}" }

[service.mail]
kind = "s3"
buckets = ["inbox-mail"]
env = { MAIL_BUCKET = "{bucket.inbox-mail}", MAIL_S3_HOST = "{host_port}" }

[service.jobs]
kind = "sqs"
queues.jobs = { visibility_timeout_seconds = 120 }
env = { JOBS_QUEUE_URL = "{queue_url.jobs}" }

[service.keys]
kind = "kms"
keys = ["inbox-mail"]
env = { MAIL_KEY = "{key.inbox-mail}" }

[processes.worker]
argv = ["cargo", "run", "--bin", "worker"]
needs = ["store", "mail", "jobs", "keys"]
```

| Key | Meaning |
| --- | --- |
| `service.<name>.kind` | `dynamodb`, `s3`, `sqs`, `kms`, `sts`, `ses`, which declares no resources, `postgres`, which [Local PostgreSQL](#local-postgresql) describes, `mysql`, which [Local MySQL](#local-mysql) describes, or `redis` or `smtp`, which [Local Redis and SMTP](#local-redis-and-smtp) describes. It is required. |
| `service.<name>.tables` | DynamoDB tables, only for `dynamodb`. Each key names a table of 3 to 255 letters, digits, `_`, `-` and `.`. `hash` is required and `range` is optional; each is `<attribute>:<type>`, where the type is `S`, `N` or `B`. `ttl` names the attribute that holds each item's expiry time. `indexes.<name>` declares a global secondary index with its own `hash` and optional `range`. Every table is on-demand and every index projects all attributes. |
| `service.<name>.buckets` | S3 bucket names, only for `s3`: 3 to 63 lowercase letters, digits, `-` and `.`. |
| `service.<name>.queues` | SQS queues, only for `sqs`. Each key names a queue of 1 to 80 letters, digits, `-` and `_`, and `visibility_timeout_seconds` is optional, from 0 to 43200. |
| `service.<name>.keys` | KMS keys, only for `kms`. Each name becomes the alias `alias/<name>` of a symmetric key. |
| `service.<name>.roles` | IAM roles that the app assumes, only for `sts`. Each key names a role of 1 to 64 letters, digits, `-` and `_`, and its value is an empty table. |
| `service.<name>.createdb` | `true` or `false`, only for `postgres`, `false` when missing. `true` lets the owner role `mxv-db-<service>` create databases in the workspace's cluster. |
| `service.<name>.extensions` | The PostgreSQL extensions that mxv creates in the service's database, only for `postgres`, none when missing. The one name that mxv takes is `vector`, which is pgvector. [PostgreSQL extensions](#postgresql-extensions) describes it. |
| `service.<name>.collation` | The order in which the service's database sorts text, only for `postgres`, the order of the bytes when missing. The one value that mxv takes is `en_US.UTF-8`. [Sort order of text](#sort-order-of-text) describes it. |
| `service.<name>.env` | Variables that each process that needs the service receives. A value is text with placeholders. |
| `processes.<name>.needs` | The services that the process uses, by name. |

The placeholders of a service's `env` are these.

| Placeholder | Value |
| --- | --- |
| `{endpoint}` | `http://127.0.0.1:<port>`, the backend's endpoint, for the AWS kinds. |
| `{url}` | The connection URL, for the `postgres`, `mysql`, `redis` and `smtp` kinds. |
| `{database}` | The name of a `postgres` or `mysql` service's database, such as `api-db` for the service `db` of the checkout `api`. |
| `{inbox_url}` | `http://127.0.0.1:<port>`, the inbox's web interface and API, for the `smtp` kind. |
| `{port}` | The backend's host port. |
| `{host_port}` | `127.0.0.1:<port>`, for a client that takes a host and a port with no scheme. |
| `{table.<name>}`, `{bucket.<name>}`, `{queue.<name>}` | The resource's name. |
| `{queue_url.<name>}` | `http://127.0.0.1:<port>/000000000000/<name>`. |
| `{key.<name>}` | `alias/<name>`. |
| `{role_arn.<name>}` | `arn:aws:iam::000000000000:role/<name>`. |

A placeholder must name a resource that its own service declares, and
`{endpoint}`, `{url}`, `{database}` and `{inbox_url}` only appear in a
kind that has them. `{{`
and `}}` write a literal brace.

A role that a process assumes is declared once. mxv gives the process the
role's local ARN, and a deployment reads the same declaration from
`mxv definition --json` to create the real one. mxv itself creates nothing in
AWS. The real role can have another name and is in another account, so read
the ARN from the variable and do not build it from the name.

A local role on Floci shows that the app asks for the right role. It does not
show that the role is allowed to do its work: neither Floci nor Rustack, as mxv
runs them, checks permissions. A permission that is missing on AWS does not
fail here. Rustack accepts any role name, so a wrong role does not fail there
either.

Each process or task that needs an AWS service receives these variables,
and one that needs any service receives its services' `env`.

| Variable | Value |
| --- | --- |
| `AWS_ENDPOINT_URL_DYNAMODB`, `AWS_ENDPOINT_URL_S3`, `AWS_ENDPOINT_URL_SQS`, `AWS_ENDPOINT_URL_KMS`, `AWS_ENDPOINT_URL_SES`, `AWS_ENDPOINT_URL_SESV2`, `AWS_ENDPOINT_URL_STS` | `http://127.0.0.1:<port>` of the backend, one for each kind that the process needs and two for `ses`. |
| `AWS_REGION` | `us-east-1`, the region that the local backends answer for. |
| `AWS_ACCESS_KEY_ID`, `AWS_SECRET_ACCESS_KEY` | `test`. |
| `AWS_EC2_METADATA_DISABLED` | `true`, so an SDK never asks an instance metadata service for credentials. |
| `AWS_ENDPOINT_URL` | `http://127.0.0.1:9`, so a client of a kind that the process does not need fails with a refused connection instead of reaching AWS. |
| `AWS_CONFIG_FILE`, `AWS_SHARED_CREDENTIALS_FILE` | `/dev/null`, so an SDK reads no profile of the person's own AWS configuration. |

A host process never inherits a variable of mxv's own environment other
than `PATH`, `HOME` and the few that [the environment of a host
process](#the-environment-of-a-host-process) lists, none of which starts
with `AWS_`. A process that needs a service therefore receives no
`AWS_PROFILE`, no real access key and no session token, even when the
shell that ran `mxv up` holds them. A service that sets an `AWS_` variable
itself fails with `mxv::manifest::invalid` and its line, and so does a
process or task with `needs`, with one exception: when it needs only
`postgres`, `mysql`, `redis` and `smtp` services, a process may set
`AWS_REGION` in its `env`, and a task may list it in `secrets`.

```toml
[processes.api]
argv = ["bin/api"]
needs = ["db"]                       # a postgres service
env = { AWS_REGION = "eu-west-2" }
```

An SDK that reads no endpoint variable, such as boto3 before 1.28 or the
AWS SDK for Go v1, sends its requests to AWS, which refuses the `test`
keys. mxv supports only SDKs that read the endpoint variables.

DuckDB's `httpfs` extension does not read `AWS_ENDPOINT_URL_S3`. A
process that queries S3 through DuckDB passes the endpoint itself:

```sql
SET s3_endpoint = '127.0.0.1:<port>';   -- the value of {host_port}
SET s3_url_style = 'path';
SET s3_use_ssl = false;
```

#### The backends

mxv adds up to three apps to the workspace when its manifest declares
services, and starts them before any process that needs them.

| App | What it runs |
| --- | --- |
| `mxv-services` | A host process that runs mxv itself as `mxv phase services` and serves the `dynamodb` services with Dynoxide 1.9.1, which mxv embeds as dynoxide-rs 5.0.1, on an in-memory SQLite database. It needs no Docker. It listens on the port `mxv-dynamodb` of the workspace's ledger, on 127.0.0.1 only, and its log names the address. |
| `mxv-aws` | A host process that runs the `floci-aws` on PATH, Floci 2.7.0, or without one the `rustack` on PATH, 0.12.2 or later, for the `s3`, `sqs`, `kms`, `ses` and `sts` services. It needs no Docker. It always serves all five, so a kind of the five added to the manifest leaves it running with its data, and only `mxv-provision` runs again. |
| `mxv-provision` | A host process that runs mxv itself and creates each declared table, bucket, queue and key, and on Floci each declared role. It runs once and exits. |

A workspace runs one `mxv-services` and one `mxv-aws`, which every
service of its kind shares. Each backend's host port is a port of the
workspace's port ledger: `mxv-dynamodb` for the `dynamodb` services and
`mxv-aws` for the rest, on 127.0.0.1 only. `mxv show` lists them in `ports`, and the
backends keep them across runs. `mxv up` waits up to 180 seconds for each
backend to answer, and up to 120 seconds for `mxv-provision`; a backend or
provisioning that takes longer fails `up`. `mxv-services` is ready once it
listens, and `mxv-aws` once `/_floci/health` answers on Floci or
`/_localstack/health` on Rustack, each well under a second.

##### Floci

When a `floci-aws` is on PATH, `mxv-aws` runs it in place of Rustack. mxv
runs only Floci 2.7.0, and checks the SHA-256 digest of the `floci-aws` file
against the four builds that the release's `sha256sums.txt` lists:
`floci-aws-darwin-arm64`, `floci-aws-darwin-amd64`, `floci-aws-linux-amd64`
and `floci-aws-linux-arm64`. It never runs `floci-aws` to read a version,
because the program starts its server when it runs. mxv ignores a program
named `floci`, which is Floci's command-line client. A `floci-aws` of any
other build, another version included, fails `up` with
`mxv::service::binary_too_old` before any unit starts when the command
needs the service, and the message names Floci 2.7.0 and where to download
it; mxv then does not fall back to Rustack. A command that does not need
it leaves `mxv-aws` out with a warning, as for any other service that this
machine cannot start. mxv downloads nothing. Floci is under the MIT licence.

To install Floci, download the file for your platform from
<https://github.com/floci-io/floci/releases/tag/2.7.0>, check it against
that release's `sha256sums.txt`, and put it on PATH as `floci-aws` with its
execute bit set:

```sh
curl -fsSLO https://github.com/floci-io/floci/releases/download/2.7.0/floci-aws-darwin-arm64
curl -fsSLO https://github.com/floci-io/floci/releases/download/2.7.0/sha256sums.txt
shasum -a 256 --check --ignore-missing sha256sums.txt
install -m 0755 floci-aws-darwin-arm64 ~/.local/bin/floci-aws
```

The file is about 325 MB, and `up` reads all of it to check its digest.

`mxv-aws` starts Floci on 127.0.0.1 and the `mxv-aws` port, and turns on
S3, SQS, KMS, SES, IAM with STS, and Route 53. mxv sets Floci's `DOCKER_HOST` to a socket
that does not exist. It starts Floci in a folder of the workspace's
service data instead of your checkout, because Floci reads a `.env` file
and a `config/application.yml` in the folder it starts in as its own
settings. mxv also puts Floci's state directory, which
`FLOCI_STORAGE_PERSISTENT_PATH` names, and its Java temporary folder in that
folder, which `mxv remove` deletes. Floci keeps every S3,
SQS, KMS and SES resource and every IAM role in memory, so a Floci that exits or restarts
comes back empty, and `mxv-provision` creates the declared resources again. The first `up` that moves a
workspace from Rustack to Floci, or back, restarts `mxv-aws`, which
empties it once.

mxv runs Floci in the sandbox that a process with `permissions` gets. Floci may
read its own file and that folder, write its state and its temporary files,
and listen for TCP connections on the `mxv-aws` port. It may open none itself.
As for every sandboxed process, macOS limits the port and not the address, and
Linux limits TCP ports and not UDP. mxv starts Floci on 127.0.0.1. On a machine that offers no sandbox, such as a
Linux kernel whose Landlock cannot restrict TCP ports, `up` fails with
`mxv::service::sandbox_unavailable` before any unit starts when the command
needs the service, and mxv never runs Floci outside the sandbox. Take
`floci-aws` off PATH there, and `mxv-aws` runs Rustack.

A queue URL that Floci returns names the workspace's `mxv-aws` port.

Floci serves SES's first API and SESv2. A sender must be verified before
it sends, as on AWS. `VerifyEmailIdentity` verifies an address at once.
`VerifyDomainIdentity` leaves a domain pending, and its sends fail with
`MessageRejected`; Floci keeps one list of identities for both APIs, so
SESv2 `CreateEmailIdentity` then refuses that domain with
`AlreadyExistsException`. A domain sends once the program creates it with
SESv2 `CreateEmailIdentity` and puts the three DKIM records that the answer
lists in Floci's own Route 53, as a program does on AWS:

1. Call SESv2 `CreateEmailIdentity` with the domain, such as
   `example.test`, and read the three tokens in `DkimAttributes.Tokens`.
2. Create a hosted zone for the domain with Route 53 `CreateHostedZone`
   on the same endpoint.
3. Put one `CNAME` record for each token with Route 53
   `ChangeResourceRecordSets`: the name `<token>._domainkey.example.test`
   and the value `<token>.dkim.amazonses.com`.

After that, sends from the domain succeed with either API.
Floci can take a few seconds to see new DNS records, so a send right
after step 3 can still fail with `MessageRejected`.
`GET /_aws/ses` on the `mxv-aws` port lists every message that Floci
accepted. A raw message's `RawData` there is the whole MIME message in
base64; under Rustack 0.12.2 it is plain text.

Floci gives a session only for a role that exists, as on AWS. mxv creates each
role that an `sts` service declares, before any process that needs the service
starts, and again at the next `mxv up` after `mxv-aws` stops. A role taken out
of the manifest stays until `mxv-aws` stops. A role that the manifest does not
declare does not exist, and `AssumeRole` for it fails with `AccessDenied`. Each
`AssumeRole` returns its own access key and session token, and accepts session
tags. mxv leaves Floci's enforcement of IAM policies off, as Floci ships it,
so a test against it does not show that a session is limited to what its tags
or its role allow.

##### Rustack

With no `floci-aws` on PATH, mxv runs the `rustack` that it finds on PATH, from `cargo install
rustack-cli`, mise's `cargo:rustack-cli` or any other install, and
downloads nothing. Without one, `up` fails with
`mxv::service::binary_missing` before any unit starts, and its message
names `rustack` and how to install it. A `rustack` below 0.12.2 fails with
`mxv::service::binary_too_old`, because 0.12.1 lets a PutObject with a
stale `If-Match` replace a newer object. The plan records the program's
path and version, so a new `rustack` restarts `mxv-aws` on the next `up`,
which loses its data until `mxv-provision` creates the resources again.

`cargo install rustack-cli` builds Rustack with all five services. One built
with fewer features must have `s3`, `sqs`, `kms`, `ses` and `sts`, whichever
kinds the manifest declares. Without one of them `mxv-aws` exits at once, `up`
fails with `mxv::process::exited`, and the log of `mxv-aws` names the missing
service.

Rustack checks `If-Match` and `If-None-Match` on PutObject, but not on
CompleteMultipartUpload. It keeps every resource in memory, and writes
each S3 object over 512 KiB to a temporary file in the `TMPDIR` that
`mxv up` had, which it deletes when the object goes or when it stops on
SIGTERM. A killed `mxv-aws` leaves those files for the operating system's
cleanup. `mxv-aws` receives the `TMPDIR` of the shell that runs `mxv up`,
so an `up` from a shell with a different `TMPDIR` restarts `mxv-aws`,
which empties S3, SQS and KMS until `mxv-provision` creates the resources
again. Run `up` with the same `TMPDIR` each time to keep the data.

A program that uses an `ses` service must use SES's first API, such as
`VerifyEmailIdentity`, `SendEmail` and `SendRawEmail`, until Rustack
implements SESv2. Rustack 0.12.2 serves only that API, and
`GET /_aws/ses` on the `mxv-aws` port lists the messages it accepted. mxv
gives the process `AWS_ENDPOINT_URL_SESV2` too, so an SESv2 client reaches
the emulator and fails there, and never sends mail through real AWS. Each
SESv2 request, such as `SendEmail` on `/v2/email/outbound-emails`, fails at
once with HTTP status 500 and the JSON body
`{"__type":"InternalError","message":"Operation SES v2 is not yet implemented"}`.

A program that uses an `sts` service calls `AssumeRole` at
`AWS_ENDPOINT_URL_STS` and receives temporary credentials, also for a role
that nothing created. Rustack accepts
session tags but does not check their values, and it enforces no IAM policy,
so a test against it does not show that a session is limited to what its tags
or its role allow.

Dynoxide checks that a DynamoDB request carries an `Authorization` header
with a credential, signed headers and a signature, and an `X-Amz-Date` or
`Date` header, as the AWS SDKs send them. It never checks the signature, so
the `test` keys work. A hand-written request, such as one from curl, needs
both headers.

Dynoxide never deletes an item whose `ttl` attribute has passed. A table
with a `ttl` keeps its expired items until `mxv-services` stops, and a
query or scan returns them, so a program that relies on expiry checks the
attribute itself.

`mxv-provision` sends plain HTTP requests to `127.0.0.1` with no
signature. It creates nothing for an `ses` service, and nothing for an `sts`
service on Rustack. It treats a resource that exists already as provisioned, and
gives an existing queue the declared visibility timeout. It runs again on
the next `up` after a backend restarts or the manifest's tables, buckets,
queues or keys change, or on Floci its roles, and it leaves resources that the
manifest no longer declares in place until the backend stops. Its log lists each resource it created or
found. Each request waits at most until the provisioning's deadline of
110 seconds, after which the provisioning fails.

`mxv-provision` does not change a table's keys, attribute types, indexes
or expiry attribute in place. When a table exists with any of them other than
the manifest declares, `mxv-provision` fails, and its log says to run
`mxv down`, which drops the backends' in-memory data, and then `mxv up`,
which creates the table as declared.

When the provisioning fails, `up` fails with `mxv::process::exited`, whose
`log` field names the provisioning's log. The first step prints it with `mxv
logs --workspace <workspace> mxv-provision`, and the second says to fix what
it names and to run the same command again. A backend that refuses a resource
fails the provisioning, and the log names the resource and the backend's
error.

The backends keep their data in memory. `mxv down` stops them, and the
next `up` starts them empty and provisions every resource again.

`mxv show` lists each service's variables in `services`, with the host
ports that the workspace holds, or `<port>` before the first `up`. No
value is a secret, because the access keys are the literal `test`, and a
PostgreSQL or MySQL password shows as `<password>`. An smtp service also lists its
`{url}` and `{inbox_url}`, whatever its `env` binds. A
manifest that declares services and no process is valid, and `up` starts
the backends and provisions the resources.

The prefix `mxv-` belongs to mxv. A port or unit whose name
starts with `mxv-` fails with `mxv::manifest::invalid` and its line, and a
checkout whose prefixed names would start with `mxv-` needs `--as`.

`mxv up -w <workspace> <name>` starts the services alone when `<name>` is one
of mxv's own apps that `mxv status` lists, such as `mxv-postgres` or
`mxv-provision`, or the key of a `[service.<name>]` table. Any such name starts
every backend of the manifest and then `mxv-provision`, because `mxv-provision`
creates the resources of every service, and `up` lists each unit it started.
Only the named services must be able to start. mxv leaves out any other one
that this machine cannot start, with a warning, and `mxv-provision` then
creates the resources of the rest. The name `mxv-provision` needs them all. It
plans, builds and starts no process or container, so it asks no permission or
secret question and needs no checkout of a repository that a process needs. A
process that already runs keeps running. A process or container wins over a
service of the same name, so `mxv up db` starts the process `db` when the
manifest declares one. A name of a backend that the manifest does not run, such
as `mxv-redis` without a `redis` service, fails with `mxv::process::not_found`.
`mxv down` takes a service unit, such as `mxv down mxv-postgres`, and refuses a
`[service.<name>]` key, such as `db`, with `mxv::process::not_found`. `mxv
restart` refuses both kinds of name. `mxv down` with no name stops the services
with every unit.

#### Services and the sandbox

`needs` makes the process depend on each backend it uses and on
`mxv-provision`, so a process never lists them in `depends_on`. A process
with `permissions` runs under phase's sandbox, which lets it connect only
to the apps in its `connect` list. mxv adds the backend of each service in
`needs` to that list, so a sandboxed process reaches its services with no
further grant. The manifest cannot name `mxv-services` or `mxv-aws` in
`connect` itself, because `connect` names units of the manifest.

### Local PostgreSQL

A `postgres` service is one database of a PostgreSQL cluster that belongs
to the workspace. mxv runs the `postgres`, `initdb` and `psql` that it
finds on PATH, version 15 or later, from Homebrew, mise, Postgres.app or
any other install, and downloads nothing. It needs no Docker.

```toml
[service.db]
kind = "postgres"
env = { DATABASE_URL = "{url}" }

[processes.web]
argv = ["bin/rails", "server"]
needs = ["db"]

[tasks.prepare]
argv = ["bin/rails", "db:prepare"]
needs = ["db"]
```

A `postgres` service declares no resources. Its name, at most 56
characters and none of `postgres`, `template0` and `template1`, which every
cluster holds for itself, names its database, and its `env` takes
`{url}`, `{database}`, `{port}` and `{host_port}`. In a workspace with
several checkouts, a checkout's postgres service has the database
`<prefix>-<service>`, such as `api-db`, so two apps that each declare
`db` never share one.

When a workspace with one checkout gains a second, or an mxv before
per-checkout databases ran a workspace with several, a checkout's
database has the bare service name. Before it creates any database, the
next `up` renames `<service>` to `<prefix>-<service>` when the former
exists and the new one does not, sets its owner to the new owner role,
and gives that role every object that the old owner role owned inside
it, so the app keeps its rows, and the default privileges that the old
owner role set there. It renames only a database whose service exactly
one file declares. A session that the provisioning does not end, such as
a superuser's, that is still on the old database fails `up`, which names
the log of `mxv-provision`; every `up` fails the same way until a person
closes that session, and the next `up` renames it.

mxv decides which database to rename from the manifests as they are
now, and records nothing about which checkout used a database. When
several checkouts declare the same postgres service, mxv renames its
bare database for none of them, because it cannot tell whose data it
holds. That covers checkouts that shared the database before, and a
checkout added with `mxv add` that also declares the first checkout's
service, even though only the first checkout used it. The bare database
keeps its name and data, each checkout gets a new empty database, and
each `up` warns on standard error that no process uses the old one and
that `mxv remove` deletes it; `up` warns the same way of an old database
left beside a new one of the new name. When the workspace manifest stops
declaring a postgres service that two apps shared, and exactly one
checkout declares a postgres service of the same name, the next `up`
renames the shared database to that checkout's prefixed name, so the
data of both apps moves to that one app and no warning names it. Keep
the service in the workspace manifest while the apps should share it.

`up` looks for `postgres` on the PATH and in the directory that the
workspace's host processes receive, and runs `postgres --version` with
their variables, so the PATH of mise or another version manager decides
which PostgreSQL runs. mxv reads the version of each service program once for
each command, and once more after the command's builds. While one of them is
missing or too old, or its `initdb` fails, mxv reads all of them again for each
plan that the command makes. `initdb` and `psql` must sit beside `postgres`. With no
PostgreSQL, `up` fails with `mxv::service::binary_missing` before
anything starts, and the hint names `brew install postgresql@18`; a
version below 15 fails with `mxv::service::binary_too_old`. The plan
records the program's path and version, so a `brew upgrade` restarts the
server at the next `up`.

| Name | What it is |
| --- | --- |
| `mxv-postgres` | The host app that runs the server, on the port `mxv-postgres` of the workspace's ledger. It listens on 127.0.0.1 only and makes no Unix socket. `mxv down` stops it with INT, PostgreSQL's fast shutdown. |
| `$XDG_DATA_HOME/mxv/services/<workspace id>/postgres/` | The cluster, which `initdb` makes at the first `up`. `down`, a later `up`, `mxv archive` and `mxv restore` keep it, and `mxv remove` deletes it. A cluster of another major version than the server on PATH fails `up` with `mxv::postgres::cluster_version`, which names both versions; put that major on PATH. A person who can do without the databases moves the `postgres/` directory away, and the next `mxv up` makes an empty cluster. A cluster whose `PG_VERSION` cannot be read, or a `postgres/` that holds files and no `PG_VERSION`, fails `up` with `mxv::postgres::cluster_unreadable`, which names the file, and mxv runs no `initdb` over it. |
| `$XDG_DATA_HOME/mxv/services/<workspace id>/secret` | 32 random bytes, mode 0600, which every password of the workspace derives from. A lost secret is replaced at the next `up`, which restarts `mxv-postgres` and each process that needs a postgres service and sets every password again, also when the secret was deleted while the cluster ran. |
| `mxv-db-<service>` | The role that owns the service's database. It cannot log in. |
| `<process>` | The role that each process that needs the service logs in as. It is a member of the service's owner role, and its session takes that role in the service's database, so the tables that a process creates belong to the owner role and every process of the service can use them. A process that needs postgres has a name of at most 63 characters that does not start with `pg_` and is neither `public` nor `none`, which PostgreSQL reserves. |
| `mxv-task` | The role that every task logs in as, a member of every owner role. |
| `mxv-admin` | The superuser, which only `mxv-provision` uses. |

Each password is the hex HMAC-SHA256 of the workspace's secret and the
role's name, so two workspaces never share one. `mxv-provision` creates
each database and role that is missing and sets every password through
`psql` on each run, and never drops a role or a database. A role can
connect only to the databases of its services, apart from a database an
app created with `createdb = true` and the database `postgres`, both as
described below. Before it creates
anything, each run revokes a membership that the needs no longer name,
revokes CONNECT and TEMPORARY that a role holds directly on a database
that the needs do not pair it with (`createdb` pairs a role with
`postgres`, as described below), every CONNECT and TEMPORARY that a
role other than the database's owner granted, every grant option on
them, and both from PUBLIC on every database, the maintenance database
`postgres` and `template1` included. It ends every open session of a
role that lost a membership, its login or a direct grant, in every
database, each open session of a role in a database that the needs do
not pair it with, each session that holds or waits for a lock of a
database's or a role's row, and each session that is still starting,
before it revokes and again after, and revokes the grants again after
the first round of sessions ended. When a session it ended has not
exited 5 seconds later, the log of `mxv-provision` says how many, and
the next provisioning run ends them again. A
process that needs no postgres service any more loses its login until it
needs one again.
The provisioning runs again only when the databases or roles change, or
when an app created its service's own database again, as described below.
A grant that a process makes between two such runs lasts until the next
one.

An app whose test suite creates its own databases sets `createdb = true`.
Each provisioning run gives the owner role CREATEDB when it is true and
takes it away otherwise, and the next `up` runs the provisioning when the
setting changes. A database the app creates belongs to the owner role,
stays when the setting is turned off, and is deleted with the cluster.
PostgreSQL lets every role connect to a new database, so every role of
the workspace can connect to a database the app created until the next
provisioning run takes that away. Every provisioning run ends each open
session of a process role in a database the app created, so an `up`
that provisions for any reason, such as a changed setting or an added
service, ends a running test suite's sessions there. The owner role can also create a database
under the name that a `postgres` service added later will use.

Each process that needs a service with `createdb = true`, and every task,
can also connect to the database `postgres` with its own login. Many tools
always use that database to create and drop others, such as `createdb`,
`dropdb` and Rails' `db:create` and `db:drop`. A role can create and drop its
databases there, but it can create no table, temporary table, schema or large
object, and it cannot read the table that mxv keeps there. A process whose
services all leave `createdb` out cannot connect to `postgres`. When you turn
the setting off, the next `up` takes the access away and ends every open
session of the logins that lose it.

When a login can use several services with `createdb = true`, a database that
it creates over `postgres` belongs to the first of those services by name.
Tasks log in as one role that can use every service, so for a task that is
the first of all services with `createdb = true`. Over `postgres`, such a
login can drop only the databases of that one service. To create or drop a
database for another service, connect to that service's own database, or run
`SET ROLE "mxv-db-<service>"` first.

Use this for databases that the app creates, and keep the service's own
database. An app can drop that one over `postgres` and create it again, and
some Rails tasks do so when `config/database.yml` names it. Until the next
`mxv up` or `mxv run`, the new database has no extension from the manifest, and
its new tables belong to the login that made them, which the service's other
processes cannot use. That `up` or `run` finds the new database and provisions
again. It creates the extensions and gives every object that the service's
logins own there to `mxv-db-<service>`, so every process of the service can use
them. It ends the connections that these logins have open to the database, so a
running app sees one lost connection. A task that is still loading the new
database when another `mxv up` or `mxv run` starts loses its connection too, and
fails; run it again. `mxv run --no-services` repairs nothing.

- A schema that needs an extension from the manifest loads only after that
  repair. A task that drops the database, creates it and loads such a schema in
  one go fails at the first table that needs the extension. Create the database
  empty in one `mxv run`, and load the schema in the next.
- The repair does not bring the collation back, because PostgreSQL cannot
  change the order of an existing database. `mxv up` warns. To keep the order,
  create the database with the `LOCALE_PROVIDER icu` statement in the section
  about collations.
- A database that you drop and do not create again stays away until the
  provisioning runs for another reason, such as after `mxv down`.
- The repair takes a lock for each object that it moves. When the server has too
  few, `up` fails and the log of `mxv-provision` says `out of shared memory`.
  PostgreSQL 15 failed so with 2,000 tables of three indexes each. Create the
  database empty, run `mxv up`, and then load the tables.
- A setting that the app stores on its database can end every connection to it,
  for example `ALTER DATABASE db SET local_preload_libraries` with a library that
  does not exist. The repair, and the step that creates the extensions, cannot
  connect then, so `mxv up` fails for the whole workspace. `mxv down` does not remove the setting, and it stops the server that
  the way back needs. While the server runs, remove the setting over `postgres`
  with a task that needs the service, and then run `mxv up`. `RESET ALL` removes
  every setting that the app stored on that database:

  ```toml
  [tasks.reset-db]
  argv = ["psql", "-d", "postgres", "-c", "SET ROLE \"mxv-db-db\"", "-c", "ALTER DATABASE db RESET ALL"]
  needs = ["db"]
  ```

  ```sh
  mxv run --no-services reset-db
  ```

  When the server is already stopped, set `createdb = false` and take
  `extensions` out of the service, and run `mxv up mxv-postgres`. Then put both
  back and run `mxv up` again. It fails, but it leaves the server running, and
  the task can connect.

A process or task that needs one `postgres` service also receives
`PGHOST`, `PGPORT`, `PGDATABASE`, `PGUSER` and `PGPASSWORD`, which `psql`
and libpq read. One that needs two receives only each service's `env`. A
manifest that sets a variable that starts with `PG` fails with
`mxv::manifest::invalid` and its line. mxv gives a process that needs only
`postgres` services no `AWS_` variable, and the process may set
`AWS_REGION` itself.

`{url}` is `postgres://<role>:<password>@127.0.0.1:<port>/<database>`. The
password reaches the process only through its environment, and `mxv show`
prints `<password>` in its place.

#### PostgreSQL extensions

PostgreSQL lets only a superuser create pgvector, and mxv gives an app no
superuser. A service that names it in `extensions` has it before any
process of the app starts:

```toml
[service.db]
kind = "postgres"
extensions = ["vector"]
env = { DATABASE_URL = "{url}" }
```

`mxv-provision` creates it in the schema `public` of the service's
database, in the version that the PostgreSQL has installed. An app's own
`CREATE EXTENSION IF NOT EXISTS vector` then succeeds and changes nothing.
The key also works for a database that holds data: the next `up` creates
the extension there and keeps the rows.

mxv creates only `vector`, and refuses any other name with
`mxv::manifest::invalid` and its line. An app needs no key for an extension
that PostgreSQL trusts, such as `pg_trgm` or `pgcrypto`: it creates one
itself, for example in a migration.

mxv downloads nothing, so pgvector must be installed for the PostgreSQL on
PATH. Without it, `up` fails with `mxv::service::extension_missing` before
anything starts, and names the file that is missing.

- Homebrew: `brew install pgvector`, which supports `postgresql@18` and
  `postgresql@19` only.
- mise and other installs: build pgvector from its source with `PG_CONFIG`
  set to the `pg_config` of that PostgreSQL, again for each new version.
- Postgres.app includes it, from 2.9.7 on in version 0.8.7. An older
  Postgres.app includes an affected version, as the next paragraph says.

Use pgvector 0.8.7 or later. In every version up to 0.8.6, a database user
who can create an IVFFlat index can write out of bounds (CVE-2026-103484),
and an app's role can create one. A hostile app could use that to run code
in the PostgreSQL server, which runs outside the sandbox with your rights.
Versions 0.6.0 to 0.8.1 also have CVE-2026-3172.

While the installed pgvector is older than 0.8.7, each `mxv up` that covers
the service warns on the row of `mxv-postgres`, also when the server runs
already. `mxv run` warns on standard error when it starts or restarts the
server for its task. Both go on: mxv refuses no version. mxv reads the
version from the `default_version` line of the file `vector.control` in the
PostgreSQL's `extension` directory, and says nothing when it cannot read or
compare it.

After an upgrade of pgvector, run `mxv down` and `mxv up` in each workspace
that uses it. PostgreSQL loads the library once for each connection, so an
open connection keeps the old code and its faults, and mxv does not restart
the server for a new pgvector. A database whose `extversion` still names the
older version runs the new library too, so it does not bring the faults back.

What mxv does not do with an extension:

- It never updates one. After an upgrade of pgvector, a database keeps the
  old definitions, and a new workspace gets the new ones.
- It never drops one. When you remove the name from `extensions`, the
  extension and the columns that use it stay.
- It creates none in a database that the app creates. An app whose tests
  need a second database with pgvector declares a second service for them,
  such as `[service.db-test]` with the same `extensions`. An app with
  `createdb = true` can instead copy its database with `CREATE DATABASE
  db_test TEMPLATE db`, which PostgreSQL refuses while another session uses
  `db`.

`DROP SCHEMA public CASCADE` removes the extension too, and mxv does not
notice. Create the schema again with `CREATE SCHEMA public`, and then run
`mxv down` and `mxv up`, which create the extension again. The order
matters: once the services have stopped, every `up` fails while the schema
is missing. An object of the app with the name of one of pgvector's, such
as a type `vector`, makes `up` fail the same way. In both cases, remove the
name from `extensions`, run `mxv up`, create the schema or drop the object,
name the extension again and run `mxv up`.

A plain `pg_dump` file sets the extension's comment, which only the
extension's owner may do, so loading it fails there. Make the dump with
`pg_dump --no-comments`.

#### Sort order of text

mxv's PostgreSQL sorts text by its bytes, so `(copy of) Alpha` comes before
`Alpha`. A server with the locale `en_US.UTF-8` sorts by the rules of
English and ignores punctuation until all else is equal. A service that
names that locale in `collation` has a database that sorts as such a server
does:

```toml
[service.db]
kind = "postgres"
collation = "en_US.UTF-8"
env = { DATABASE_URL = "{url}" }
```

`Alpha`, `Alpine`, `Beta` and `(copy of) Alpha` then come in that order.
`upper` and `lower` also change letters outside ASCII, such as `É`. The
language of PostgreSQL's messages stays English.

`en_US.UTF-8` is the only value, spelled as `SHOW lc_collate` shows it on
many servers. mxv refuses any other, `en_US.utf8` included, with
`mxv::manifest::invalid` and its line.

The order is very close to that of a Linux server and not identical. mxv
uses ICU, the language library that PostgreSQL can be built with, and a
Linux server uses its C library, glibc. In one comparison of 3,000 made-up
Latin names with glibc 2.41, 0.001% of the pairs came in another order.
Other scripts and other versions of glibc were not compared.

The key applies when mxv creates the database, because PostgreSQL cannot
change the order of an existing one:

- When you add the key to a service whose database exists, `mxv up`
  succeeds, the database keeps its data and its old order, and each `mxv up`
  warns on standard error. To get the new order, save what you need with
  `pg_dump`, run `mxv down`, move the `postgres/` directory that the warning
  names away and run `mxv up`, which makes an empty cluster. That directory
  holds every postgres database of the workspace. With `createdb = true`, the
  app can also drop its database over `postgres` and create it with the
  `LOCALE_PROVIDER icu` statement below, and the `mxv up` after that repairs it.
- When you remove the key, the database keeps its order.

The PostgreSQL on PATH must be built with ICU. Without it, `up` fails before
it changes the cluster or starts a process of the app, and the log of
`mxv-provision` says so.

A database that the app creates itself, such as one that a test suite makes
with `createdb = true`, still sorts by bytes after a plain `CREATE
DATABASE`. There are three ways to give it the order:

- Declare a second service for the tests, such as `[service.db-test]`, with
  the same `collation`.
- Copy the service's database with `CREATE DATABASE db_test TEMPLATE db`,
  which PostgreSQL refuses while another session uses `db`.
- Name the ICU locale in the statement:

  ```sql
  CREATE DATABASE db_test LOCALE_PROVIDER icu
    ICU_LOCALE 'en-US-u-ka-shifted-kv-symbol' TEMPLATE template0;
  ```

A new version of ICU, for example after an upgrade of PostgreSQL's packages,
can change the order. PostgreSQL then warns at each connection to the
database, an index on text may return wrong rows, and `TEMPLATE db` fails
with `template database "db" has a collation version mismatch`. The app's
role may run the two statements that end this, connected to `db`:

```sql
REINDEX DATABASE db;
ALTER DATABASE db REFRESH COLLATION VERSION;
```

A workspace's service data, in
`$XDG_DATA_HOME/mxv/services/<workspace id>/`, holds its cluster and secret. `mxv archive` and `mxv restore` keep
it, because the restored workspace keeps its stable id. `mxv remove`
deletes it after every unit stops, and so does `mxv remove --archived`,
and each names the directory in its question and its result. `mxv repair
--orphans` lists the service data of an id that no workspace or archive
holds and deletes it after you confirm. Its question names every path and
every docker data volume that a yes deletes.

### Local MySQL

A `mysql` service is one database of a MySQL server that belongs to the
workspace. mxv runs the `mysqld` and `mysql` that it finds on PATH, Oracle's
MySQL 9.7 or later, and downloads nothing. It needs no Docker.

```toml
[service.db]
kind = "mysql"
env = { DATABASE_URL = "{url}", DATABASE_NAME = "{database}" }

[processes.web]
argv = ["bin/rails", "server"]
needs = ["db"]
```

A mysql service declares no resources. A service of a checkout's own
`mxv.toml` has the database `<prefix>-<service>`, such as `app-db` for the
service `db` of the checkout `app`, and a service of the workspace manifest
has the database `<service>`. A database name holds at most 64 bytes, is
none of `mysql`, `information_schema`, `performance_schema` and `sys`, and
differs from every other database of the workspace in more than case,
because MySQL on macOS keeps names that differ only in case as one
database. A name that breaks one of these rules fails `up` with
`mxv::manifest::invalid` before anything starts; a prefixed name that is too
long has the hint to give the checkout a shorter folder with `--as`, and
any other has the hint to rename the service.

`mxv up` also fails with `mxv::manifest::invalid` when two MySQL accounts
would get the same name after mxv shortens a name longer than 32 bytes. By
chance this happens about once in 4 billion for two long names that share
their first 23 bytes. Rename one of the units or mysql services to fix it.

`up` finds `mysqld` as it finds PostgreSQL, and `mysql` must sit beside it.
With none, `up` fails with `mxv::service::binary_missing`, whose hint names
`brew install mysql`; below 9.7 it fails with
`mxv::service::binary_too_old`; and a MariaDB `mysqld` fails with
`mxv::service::binary_wrong_server`, whose hint names `brew unlink mariadb`
followed by `brew install mysql`. The plan records the program's path and
version, so an upgrade restarts the server at the next `up`, and MySQL
upgrades the data in place when it starts.

| Name | What it is |
| --- | --- |
| `mxv-mysql` | The host app that runs `mysqld`, on the port `mxv-mysql` of the workspace's ledger. It listens on 127.0.0.1 only, reads no option file, and runs without the X plugin and without the binary log. `mxv down` stops it with TERM, MySQL's clean shutdown. |
| `$XDG_DATA_HOME/mxv/services/<workspace id>/mysql/` | The data directory, which `mysqld --initialize-insecure` makes in `mysql.init/` at the first `up` and which is renamed to `mysql/` once it finished. An initialisation that stopped partway leaves `mysql.init/`, and the next start deletes it and initialises again. A `mysql/` that cannot be listed fails `up` with `mxv::mysql::data_unreadable`, and mxv initialises nothing over it. |
| `$XDG_DATA_HOME/mxv/services/<workspace id>/mysql.run/` | Mode 0700. It holds the server's socket, its pid file and the files that carry a password to `mysqld` and `mysql`, each mode 0600. macOS allows a socket path of at most 103 bytes, so a longer path fails `up` with `mxv::mysql::socket_path` before anything starts; make the workspace again while `XDG_DATA_HOME` names a directory with a shorter path. |
| `mxv-admin` | The one account with global privileges. It logs in only over the socket, with a password that derives from the workspace's secret. `root` is dropped at the first start. |
| `<unit>.<database>` | The account that each process that needs the service logs in as, from 127.0.0.1, where the unit of a checkout's file has the checkout's prefix, such as `app-web.app-db`. It holds every privilege on its database and on no other, and cannot grant them. A name over 32 bytes keeps its first 23 bytes, `-` and 8 hex digits of the full name's SHA-256. |

`mxv-provision` runs `mysql` as `mxv-admin` over the socket. Every call
names the host and the socket on its command line, reads no
`~/.mylogin.cnf`, and runs without `MYSQL_HOST`, `MYSQL_TCP_PORT`,
`MYSQL_UNIX_PORT` and `MYSQL_PWD`, so neither a login file nor a variable of
the caller can send the admin's password to another server. Each run
first locks every account that no need names, ends its sessions, and drops
it unless it defines a view, trigger, routine or event. Such an account
stays locked, because MySQL runs the object with its rights, so the
object keeps changing that database with the removed account's rights
until someone drops it. The log of `mxv-provision` and each `mxv up` name
every such account and its objects, and a later run drops the account
once it defines nothing. Only then does the run create each
database and account, set every password and grant each account its
database. A process that loses its need is disconnected and cannot log in
again, and a need named again logs in with the same password and finds
the data. mxv never drops a database: one whose service leaves the
manifest keeps its data until the workspace is removed, and no account
reaches it.

`{url}` is `mysql://<account>:<password>@127.0.0.1:<port>/<database>`, with
no escape in the account or the database. The password reaches the process
only through its environment, and `mxv show` prints `<role>` and
`<password>` in their place.

The service data that holds `mysql/` is the same directory that holds a
PostgreSQL cluster, so `mxv archive` and `mxv restore` keep it, `mxv
remove` deletes it, and the removal's question names the MySQL databases.

### Local Redis and SMTP

A `redis` service is one database index of a Redis or Valkey that belongs
to the workspace, and every `smtp` service of a workspace sends mail to one
Mailpit inbox. mxv runs the `redis-server` or `valkey-server`, version 7.2
or later, and the `mailpit`, version 1.27.6 or later, that it finds on
PATH, and downloads nothing. Neither needs Docker, and neither keeps data
after it stops.

```toml
[service.cache]
kind = "redis"
env = { REDIS_URL = "{url}" }

[service.mail]
kind = "smtp"
env = { SMTP_URL = "{url}", MAIL_INBOX = "{inbox_url}" }

[processes.worker]
argv = ["bundle", "exec", "sidekiq"]
needs = ["cache", "mail"]
```

Neither kind declares resources. `up` finds each server as it finds
PostgreSQL, with the PATH and variables of the workspace's host
processes, and fails before anything starts with
`mxv::service::binary_missing`, whose hint names `brew install redis`,
`brew install valkey` or `brew install mailpit`, or with
`mxv::service::binary_too_old` below the version above. The plan records
each program's path and version, so an upgrade restarts the server at the
next `up`.

| Name | What it is |
| --- | --- |
| `mxv-redis` | The host app that runs `redis-server`, or `valkey-server` when PATH holds no `redis-server` in an earlier directory, on 127.0.0.1 and the port `mxv-redis` of the workspace's ledger, with no snapshot and no append-only file. `mxv down` stops it with TERM, which empties it. |
| `mxv-smtp` | The host app that runs `mailpit` with SMTP on 127.0.0.1 and the port `mxv-smtp`, and the inbox's web interface and API on 127.0.0.1 and the port `mxv-smtp-http`. It is ready once `/readyz` answers. It accepts any SMTP login and sends no mail on. `mxv down` stops it with TERM, and Mailpit deletes its messages. |

The redis services of a workspace take the database indexes 0, 1, 2 and
so on in the order of their names, and Redis runs with as many databases
as there are services. A redis service's `{url}` is
`redis://127.0.0.1:<port>/<index>`. Adding, removing or renaming a redis
service restarts `mxv-redis`, which empties every index, and each process
whose service's index moved, which then receives its new URL, so no index
moves under data that another service wrote. Redis runs in a directory of
the workspace's service data that it cannot write, so a client's `SAVE`
fails and no snapshot reaches the checkout.

An smtp service's `{url}` is `smtp://127.0.0.1:<port>`, and its
`{inbox_url}` is `http://127.0.0.1:<port>`, where a person reads the mail
in a browser and a test reads `GET /api/v1/messages`. Two smtp services
share the inbox, so they may bind one variable to `{url}`. `mxv show
--long` lists both URLs of each smtp service.

mxv gives a process that needs only native services no `AWS_` variable,
and the process may set `AWS_REGION` itself.

## Stable names for HTTP ports

A workspace's host ports change from one workspace to the next, so a bookmark
to `localhost:23817` stops working when the workspace is replaced. A manifest
can name the ports that serve HTTP in `routes`, and mxv then serves each one
at a name that depends only on the port and the workspace names:

```toml
ports = ["web", "api"]
routes = ["web"]
```

For a workspace `reading-list`, the route `web` is served at
`https://web.reading-list.mxv.localhost`, and also at the same name over
plain HTTP. Every name in `routes` must appear in `ports`. A unit that
declares `listen` for that port is the upstream; when no unit listens on it,
`mxv proxy status` says so. When routes exist and the proxy does not run, its
next step is `mxv proxy start`.

mxv runs one Caddy for all workspaces. `mxv up` and `mxv restart` start it
when the workspace declares a route, and `mxv down`, `mxv remove`,
`mxv archive`, `mxv restore` and `mxv ports reset` rebuild its routes from the
workspace records. A route of a stopped workspace answers with a 502 page
that says which workspace is stopped and which command starts it. The
routes are rebuilt from the records on every call, so a Caddy that was
killed comes back with the last load the next time any of those verbs runs.

A failure to serve the routes never fails the verb. The units run, and mxv
prints a warning that carries an error code, such as `mxv::proxy::port_held`,
`mxv::proxy::port_denied`, `mxv::proxy::caddy_missing` or
`mxv::proxy::caddy_too_old`. A start that fails stops the Caddy that it
started. The `proxy` verbs are:

| Command | What it does |
| --- | --- |
| `mxv proxy status` | Lists every route with its URL, unit and unit state, and says whether Caddy runs. |
| `mxv proxy start` | Starts Caddy, or loads the current routes into the Caddy that runs. |
| `mxv proxy stop` | Stops Caddy. The next `mxv up` of a workspace with a route starts it again. |
| `mxv proxy trust` | Installs Caddy's local certificate authority in the system trust store. It needs a running proxy, which `mxv proxy install` starts also when no workspace declares a route. |
| `mxv proxy install` | Finds Caddy and checks its version, starts it with the routes of every workspace, or with none, and then runs the trust step of `mxv proxy trust`. It skips the question when this machine already trusts the authority, so running it again changes nothing. |
| `mxv proxy check` | Reads what the proxy needs and prints a row for each: the Caddy program, the HTTP and HTTPS addresses, the certificate authority, a running Caddy, on macOS the forwarder, and the extra host names. It exits with `mxv::proxy::check_failed` when a row is `missing` or `failed`. It never starts Caddy, loads a configuration, takes the proxy's lock or trusts anything. |
| `mxv proxy forward install` | On macOS, installs the forwarder, which gives each route's name no port, or brings it up to date. A person types the password for sudo. See "Names without a port on a Mac". |
| `mxv proxy forward remove` | On macOS, removes the forwarder, so each URL carries the HTTPS port again. A person types the password for sudo. |

Three config keys control it. `proxy_http` and `proxy_https` are the
addresses Caddy listens on. Their defaults are `127.0.0.1:80` and
`127.0.0.1:443` on Linux, and `127.0.0.1:8080` and `127.0.0.1:8443` on
macOS, which lets only root listen below port 1024 on a loopback address.
The URL carries the HTTPS port unless it is 443, so on a Mac a route is at
`https://web.reading-list.mxv.localhost:8443` until the forwarder is
installed. `caddy` is the absolute or
`~/` path of the Caddy program, found on `PATH` when unset. mxv needs
Caddy 2.8 or later. A Caddy whose version has no numeric major and minor,
such as a development build that prints `devel`, is refused with
`mxv::proxy::caddy_missing`, and `mxv proxy check` marks the `caddy` row
`missing`; set `caddy` to a release build.

Two workspaces whose names make the same host label, such as `my_notes` and
`my.notes`, share the label `my-notes`. mxv serves the one whose name sorts
first and lists the other as not served, with a note that names both.

HTTPS uses Caddy's own certificate authority. Until `mxv proxy trust` or
`mxv proxy install` runs, a browser warns about the certificate. Both ask
first, need a terminal and raise the system's own password prompt, so an agent
never runs them and a person runs one of them once. No flag answers their
question. Without a terminal, with `--no-input`, or when a coding agent runs
it, `mxv proxy trust` refuses with `mxv::proxy::trust_needs_person`. In the
same cases `mxv proxy install` starts Caddy and then refuses with the same
code. A machine with no workspace that
declares a route gets a Caddy that holds only its certificate authority, so a
person can trust it before the first route exists. `mxv proxy install` never
stops a Caddy that runs. The HTTP names work without trust.

### Names without a port on a Mac

`mxv proxy forward install` installs a small helper, `mxv-forward`, that
gives each route's name no port on a Mac. It runs
`/usr/bin/sudo mxv-forward install` at your terminal, so sudo asks for your
password once. As root, the helper copies itself to
`/Library/Application Support/mxv/forward/mxv-forward` and installs four
launchd jobs, `dev.crumbkit.mxv.forward-{http,https}-{v4,v6}`, whose plists
lie in `/Library/LaunchDaemons`. Each job listens on 127.0.0.1 or ::1 at
port 80 or 443. When a connection arrives, launchd starts
`mxv-forward relay` as you, and the relay passes the connection to
`http.sock` or `https.sock` in the proxy's state directory, where Caddy
serves the routes. The relay refuses to run as root.

While all four jobs are loaded and name this state directory, mxv prints
each route's URL without a port, such as
`https://web.reading-list.mxv.localhost`, and gives units that URL. Caddy
still holds 127.0.0.1 and ::1 at 8080 and 8443, or at the ports that
`proxy_http` and `proxy_https` set, and answers a request for a route's name
there with a redirect to the same URL without the port. When the jobs are not
all loaded, mxv serves the routes on those ports and prints URLs with the
port.

The `forward` row of `mxv proxy check` says whether the jobs are loaded,
switched off in Login Items, part installed or pointed at another state
directory, and whether ports 80 and 443 on both addresses reach this Caddy.
It says `out of date` when the installed copy does not report the relay code
of this mxv, a value that is computed from the relay's source, the source of
the install, the relay's dependencies, the Rust version, the release profile
and a number that mxv's maintainers can raise. `mxv proxy start` and the
lifecycle verbs then print a warning too. `mxv proxy forward install` replaces
the copy.

Things to know:

- macOS shows a notice that a background item was added when the jobs are
  installed. Switching the item off in System Settings, General, Login
  Items stops the forwarder, and `mxv proxy check` says so.
- An mxv release that changes the relay code asks for the password once, when
  you run `mxv proxy forward install` again. Other releases ask for nothing.
- `brew uninstall mxv` leaves the forwarder installed. Run
  `mxv proxy forward remove` first.
- One account on a Mac can install the forwarder. An install by a second
  account names the first and refuses.
- Install refuses when another program holds port 80 or 443, and names it.
  A program such as a container runtime that holds both ports must stop
  first.
- `mxv proxy forward remove` boots the jobs out, deletes the plists and the
  copy, and deletes the probe token in the state directory.

### Extra host names

A unit that listens on a route can list more names for it in `hosts`:

```toml
ports = ["web"]
routes = ["web"]

[processes.web]
argv = ["pnpm", "dev"]
listen = "web"
hosts = ["local.app.example.com"]
```

The proxy then serves the route at each listed name too, over HTTP and over
HTTPS with a certificate from the same authority. A name must be a lower-case
DNS name of letters, digits and hyphens, and may not be an IP address,
`localhost`, or a name below `mxv.localhost`. A name that the manifest lists
twice is refused with `mxv::manifest::invalid`, which names the line, and a
name that two manifests of one workspace both list is refused with
`mxv::manifest::name_clash`. When two workspaces list
one name, the workspace whose name sorts first serves it, and
`mxv proxy status` lists the name under the other workspace's route as not
served.

mxv never writes `/etc/hosts`. After `mxv up`, `mxv restart` and
`mxv restore`, mxv looks up each extra name, with a deadline of two seconds,
and prints the line to add when the name does not resolve only to a loopback
address:

```
note: local.app.example.com does not resolve to this machine; a line for it in /etc/hosts sends that name, which the workspace's mxv.toml chose, to this machine for every program; add this line to /etc/hosts: 127.0.0.1 local.app.example.com
```

`mxv proxy status` and `mxv proxy check` report the same.

### Variables that name the proxy

Each host process and task of a workspace with a served route receives
`MXV_DOMAIN`, the workspace's domain such as `reading-list.mxv.localhost`,
and `MXV_HOST_<PORT>` and `MXV_URL_<PORT>` for each served route, with
`<PORT>` spelled as in `MXV_PORT_<NAME>`. A process that listens on a served
route also receives `MXV_HOST` and `MXV_URL` for that route. The URL carries
the HTTPS port unless it is 443. A variable of the manifest with the same name
wins. Containers receive none, and neither does a workspace without a served
route, such as one whose host label another workspace keeps.

## Credentials and the preflight

A manifest declares each credential that its work needs as a `[secrets.<name>]`
table. The table holds no value. It holds the command that uses the credential
and the command line that obtains it:

```toml
[secrets.aws]
check = ["aws", "sts", "get-caller-identity", "--profile", "work"]
sign_in = "aws sso login --profile work"

[secrets.client_secret]
check = ["op", "item", "list", "--vault", "Private"]
sign_in = "op signin --account my.1password.com"
```

A table whose name is a secret variable of a starmap file can instead name a
`source`, a credential the person already has, which mxv reads for that
variable in place of the starmap file's bind:

```toml
[secrets.GH_TOKEN]
source = "github-login"          # gh auth token --hostname github.com
host = "github.com"              # optional

[secrets.AWS_ACCESS_KEY_ID]
source = "aws-profile"           # aws configure export-credentials --profile deploy
profile = "deploy"

[secrets.DEPLOY_SECRET]
source = "aws-profile"
profile = "deploy"
field = "SecretAccessKey"        # AccessKeyId, SecretAccessKey or SessionToken

[secrets.NPM_TOKEN]
source = "env"                   # the variable of the environment mxv runs in
variable = "NPM_TOKEN"           # optional, defaults to the table's name
```

`AWS_ACCESS_KEY_ID`, `AWS_SECRET_ACCESS_KEY` and `AWS_SESSION_TOKEN` take
their field by name; any other variable names one with `field`. A source
table holds no `check` or `sign_in`, and the manifest check refuses one
that does, a key of another source, a `host` or `profile` that is not
plain text, and an `env` variable that phase sets, such as `PATH` and
`HOME`, or whose name starts with `OP_`, as every variable that `op` reads
does, or with `MXV_`. A checkout's table
applies only to the units and tasks of that checkout, and the workspace
manifest's table applies to every unit and task; when both name a variable, the checkout's
table wins. A source table also wins over a deployed provider's `secret`
entry for the same variable. A generated variable keeps its own source, and
a variable that the unit's starmap file declares but not as a secret, such
as a setting, keeps its own value; for each, `up` warns under the unit that
mxv ignored the table's source, also when the unit has no other secret. The
warning is shown only with a unit that starts: a unit that fails for want
of another secret shows its failure alone. A secret that the process's
`env` sets fails the unit with `mxv::secret::set_in_manifest` and gives no
such warning, and a table whose variable the unit's starmap file does not
declare at all is for other units and gives this one no warning.

mxv reads a source only for a unit a person granted it, as for a 1Password
reference. The grant of an AWS profile names the field too, such as
`deploy#SecretAccessKey`, and its line in the prompt reads "the secret
access key of the AWS profile deploy", so a changed field asks again. A
`github-login` source reads only the login that `gh auth login` stored:
`gh auth token` and `gh auth status` run without `GH_TOKEN`,
`GITHUB_TOKEN`, `GH_ENTERPRISE_TOKEN` and `GITHUB_ENTERPRISE_TOKEN`, which
`gh` would otherwise use in place of the login. To pass a token from the
environment, use an `env` source. mxv
runs `gh` or `aws` only from an absolute directory of the `PATH` it was
started with, as an executable file, and skips a relative directory and an
empty element of `PATH`, so a repository's own `bin/gh` never runs. It runs
them in `/` with `PATH` reduced to its absolute directories, so a helper
that they start by name, such as an AWS profile's `credential_process`,
is not found in a repository either, with standard input closed and
standard error discarded, holds at most 64 KiB of their standard output in
memory, and stops them when the unit's 20 seconds for them run out. Because they run
in `/`, a relative `AWS_CONFIG_FILE`, `AWS_SHARED_CREDENTIALS_FILE` or
`GH_CONFIG_DIR` resolves against `/`, so set these to absolute paths, and a
`PATH` entry that is not absolute, such as an unexpanded `~/bin`, is
dropped. It reads each
host's token and each profile's fields once per run. When a read times
out, later units of the same run that read that host or profile fail at
once, with a reason that says an earlier read timed out. A read whose
unit's 20 seconds ran out before it started, because an earlier read of
the same unit used them up, does not run and fails that unit as timed
out, and a later unit runs it. A value
that cannot be read leaves out only its unit, with
`mxv::secret::unavailable`, a reason in mxv's own words and a hint: sign in
with `gh auth login --hostname <host>` or `aws sso login --profile
<profile>`, install the GitHub CLI or the AWS CLI, give the profile
temporary credentials when it has no session token, or set the variable in
the shell mxv runs from. An `env` variable that is set but empty counts as
unset. mxv never prints, logs or writes the value.

mxv prints a `sign_in` for a person or an agent to run only after a person
approved it together with the table's check, because a repository can
write one that prints a secret. Read a `sign_in` before you approve it.
A `sign_in` may hold only printable ASCII (U+0020 to U+007E) other than
the backtick, at most 200 characters, and no two spaces in a row. The
manifest check refuses any other `sign_in` and says why, naming a refused
character by its code point. mxv prints an approved `sign_in` raw in
backticks. The rule keeps out control characters, which can rewrite what
a terminal shows, characters outside ASCII, which can be invisible,
reorder their neighbours or imitate another character, and a backtick,
which ends the quotation. Every character it admits other than a single
space is visible, so no run of spaces can open a blank gap that moves the
rest of the text out of sight, and the 200-character cap keeps a `sign_in`
short enough to read whole. A 200-character `sign_in` still wraps onto a
second line of a narrow terminal, and an apostrophe or a double quote can
still look like the end of a quoted command, so read the whole of it. A
table named after a secret variable of a starmap file, in any
case, such as `client_secret` for `CLIENT_SECRET`, is the one that the
recovery of `mxv::secret::unavailable` names when mxv cannot read that
variable. mxv matches a table to a variable by its name only.

`check` is a program and its arguments, run without a shell, and it should be
the real command that uses the credential. A status command such as `op
whoami` can succeed while a read fails, so the check of a 1Password secret
lists the items of the vault that holds it. In its default table output,
`op item list` prints item titles and no field of an item. With `--format
json`, or with `OP_FORMAT=json` set, it also prints each item's additional
information, which for a Login item is its username. Avoid an `op read` check, which prints the
value, and an `op item get` check, which prints each field that is not of
the concealed type, and every field in JSON output or from an `op` older
than 2.30. mxv discards the check's output, so a value that a check prints
is never printed, stored or passed on. A check can be any command, so the
approval prompt warns that a check command must not be run by hand. A
check that exits with 0 works. A check that exits with another code, cannot
start, or runs for more than 20 seconds does not work, and mxv stops it at
20 seconds.

`mxv preflight` runs each check of the workspace's manifest files and prints
every secret with its result. It lists each sign-in that is needed in one
message, which quotes each failed check's `sign_in` with its
`[secrets.<name>]` table. Only a check that ran can fail, so each quoted
`sign_in` is one that a person approved. Its document is
`mxv/preflight/v3`, whose `secrets` rows hold each table's name, whether
its check worked, why not, and the approved `sign_in` of a check that ran
and did not work, or null. It exits with 0 whether or not
a sign-in is needed, and its `state` is `ready` or `sign_in_needed`. `mxv new`,
`mxv restore` and `mxv up` run the same checks and print the same message as
one warning, so a person signs in before the work stalls. `mxv new --dry-run` runs no check.

A source table's check is mxv's own and needs no approval: `gh auth status
--hostname <host>` for `github-login`, `aws sts get-caller-identity
--profile <profile>` for `aws-profile`, and whether the variable is set for
`env`. Its row adds `source` and `reference`, the host, profile or
variable, which are null for a table with a check and a `sign_in`, and its
`sign_in` is mxv's own, `gh auth login --hostname <host>` or `aws sso login
--profile <profile>`, or null for `env`. A program that is not on `PATH`
asks the person to install it before the sign-in, and an unset variable
asks them to set it. A program that mxv finds but cannot start is reported
as `unrunnable`, and one on no absolute directory of `PATH` as
`not_found`. Two tables with the same source and reference run one check.
A source row's `checkout` names the checkout whose own `mxv.toml` names the
table, or is null for the workspace manifest's, and a line of the text
names it when two rows share a name. These checks give mxv no value, so
they need no grant, and `mxv new`, `mxv restore` and each `mxv up` run
them too: one `gh auth status` for each host and one `aws sts
get-caller-identity`, which calls AWS STS, for each profile, one after
another, each for at most 20 seconds. They run before any grant, for every
host and profile that a manifest names, so `aws sts get-caller-identity`
can run a profile's `credential_process` and the prompts it shows, and
the result shows whether you have that profile or login. For a host other
than github.com, the sign-in line names the `mxv.toml` that chose the
host, so you can judge the host before you sign in to it.

A check is a command that the repository declares, so mxv runs it only after
a person approved that exact command line together with the table's
`sign_in`. When a person runs it at a terminal, `mxv preflight` lists each
secret whose check and `sign_in` are not yet approved together. It then repeats
each secret and its check in short, gives the number of the checks that a yes
runs, says that they run outside the sandbox, and asks `[y/N]`. A yes adds a line of the
scope, the secret's name, the check's words and the `sign_in` to
`$XDG_STATE_HOME/mxv/preflight-approved`, which has mode 0600, and the
approval covers every workspace of the same repositories that declares the
same secret with the same check and `sign_in`. A change to the check or
the `sign_in` in the manifest, or a renamed table, leaves the check
unapproved until a person approves it again. A yes writes a line only for
each secret the prompt listed, and removes every earlier line of the same
scope and secret, whatever its check and `sign_in`. So a yes withdraws a
different check or `sign_in` that another branch of the same repositories
had approved for the same secret, and that branch's workspace asks again.
A manifest changed back to an earlier check or `sign_in` asks again too.
The approval of every other secret stays as it is, even one with the same
check. A yes holds the lock file `preflight-approved.lock` beside the file
while it reads and rewrites it, so two yeses at once both land. A line
that mxv wrote before an approval covered the `sign_in` approves nothing,
and the prompt says why it asks again; a yes replaces it. mxv keeps a line it cannot read
and approves nothing with it. Without a terminal,
with `--no-input`, or when a coding agent runs it, nothing is approved.
`new`, `restore` and `up` never ask and never run an unapproved check. Their warning names it, and its `preflight` result gives
the reason `not_approved`. A workspace with several checkouts reads the
workspace manifest and each checkout's own `mxv.toml`, and lists a secret once
when two files declare it with the same `check` and `sign_in`.

## The workspace manifest

A workspace can hold a manifest of its own, the workspace manifest, at
`<root>/<name>/mxv.toml`, beside `AGENTS.md` and above the checkout. It has
the same schema as a repository's `mxv.toml`, and its paths, such as a
process's `cwd` or a `disposable` glob, are relative to the checkout. It
lets a person run an app that the repository declares no manifest for, or
declares differently, without changing the repository.

`mxv new` writes the workspace manifest from the first source that applies:

1. `--manifest <FILE>`, which it copies in. The file must parse as a
   manifest, or `new` fails with the manifest's code, such as
   `mxv::manifest::invalid`, and creates nothing. The file must also be
   the person's own, as the next section describes.
2. The template in `$XDG_CONFIG_HOME/mxv/templates/*.toml`, which is
   `~/.config/mxv/templates` by default, whose `[template]` table lists the
   repository's origin.
3. Nothing, and the workspace reads the repository's `mxv.toml`, if any.

The copy has the read, write and execute bits of the file or the template
that it comes from, so a manifest that only you can read stays so, and you can
always read and write the copy. The set-user, set-group and sticky bits are
left out. Text from something other than a regular file, such as a pipe at
`/dev/stdin`, gets the bits that your umask gives a new file.

The result's `manifest_from` names the file that `new` copied. With `--long` or
`--json`, `manifest` says which manifest the workspace reads. A dry run reports
the same and writes nothing.

Every command afterwards reads exactly one manifest, from the first file
that exists:

1. the workspace manifest;
2. otherwise, the `mxv.toml` at the root of the checkout;
3. otherwise, none, and the workspace is bare.

mxv never merges the two files. A workspace manifest that does not parse
fails as any manifest does, and mxv does not fall back to the checkout's
file. `list --long`, `show --long` and `status` report the manifest that
the workspace reads in `manifest`, as `workspace`, `repository` or `none`,
and its path in `manifest_path`. `status` also prints it above the
processes.

mxv reads only its own top-level keys and leaves every other table to the
tool that owns it. A table whose name is close to one of mxv's own, such as
`[proceses.web]`, `[Processes.web]`, `[container.db]` or `[disposible]`,
would declare nothing, so mxv warns about it: `up` and `restart` print the
warning on standard error, `status` puts it in the summary's `warnings`,
and `show` and `new` put it in the row's `warnings`. phase's own tables,
`[app]`, `[release]` and `[build]`, get no warning. mxv reads
`[needs.*]` and `[provides.*]` as its own, as
[Needs and provides](#needs-and-provides) describes, and a table close to
one of their names, such as `[need.db]`, gets the same warning. mxv reads
`[service.*]` as its own services. phase's `[process.*]` gets a warning that mxv runs only
`[processes.*]`. A top-level `[permissions]` table would sandbox nothing,
because mxv sandboxes each process on its own, so it fails with
`mxv::manifest::invalid` and a hint to move its keys to
`[processes.<name>.permissions]`. `up` also warns when the manifest declares
no units and no services, and starts nothing.

A workspace manifest that is a symbolic link leading nowhere cannot be
read. `up` fails with `mxv::manifest::unreadable`, which names the link and
where it leads. `status` reports the same error and its code in
`manifest_error` and `manifest_error_code`, and `show` reports it in
`warnings`. mxv never falls back to the checkout's file.

`mxv remove` deletes the workspace manifest with the workspace. A person
may have edited it by hand, so the question, the dry run and the text
result name it, and the JSON result gives its path in `manifest_deleted`.

### Deployed providers

A workspace manifest can mark a provider as deployed, so its consumers
reach it at a literal URL and the workspace needs no checkout of it. A
`[deployed.<folder>]` table is keyed by the checkout folder that binds
name:

```toml
[deployed.auth]
repo = "github.com/acme/auth"
url = "https://auth.staging.acme.example"

[deployed.auth.consumers."dispatcher/api"]
AUTH_CLIENT_SECRET = { secret = "op://acme-staging/auth-client-dispatcher/credential" }

[deployed.auth.consumers."agent/worker"]
AUTH_API_URL = { url = "https://auth.staging.acme.example/v2" }
AUTH_CLIENT_SECRET = { secret = "op://acme-staging/auth-client-agent/credential" }
```

- `url` is the URL that every `multiverse/url` bind to a unit of `auth`,
  such as `app = "auth/api"`, receives. An entry under
  `consumers."<checkout>/<unit>"` gives one variable of that consumer its
  own `url`, which wins over the table's. A process that runs in a
  checkout is named `<checkout>/<process>`, and a process of the
  workspace manifest whose `cwd` lies in no checkout by its bare name. In
  a workspace of one checkout a relative `cwd` runs in the checkout, so
  every process there is named `<checkout>/<process>`, such as
  `dispatcher/api`. A `port` on a bind to a deployed provider is ignored,
  so a consumer entry is the way to give one variable, such as an admin
  URL, a URL of its own. A consumer key that names no process of the
  workspace gets a warning that names the key mxv would match, because
  mxv never uses its entries.
- A bind that names a need matches the table when the need's `repo` has
  the same origin as the table's `repo`, so `github.com/acme/auth` and
  `https://github.com/acme/auth.git` match, or, when the table has no
  `repo`, when the need's repository's last name is the folder.
- A required bind to `auth` is then met without the checkout. A required
  bind to a deployed provider that gives no URL for its variable fails
  with `mxv::manifest::provided_unknown`, whose reason says so, and so
  does a `multiverse/port` bind, because a deployed provider has no local
  port. An optional bind for which the table gives no URL leaves the
  variable unset, and `up` starts the process with one note that names
  the table.
- A `secret` entry gives the 1Password reference of a variable that the
  consumer's starmap file declares with `source = "secret"`, in place of
  the file's own bind. mxv reads it as any reference, after a person
  grants it for the repository, the unit and the reference, and the
  question names the workspace manifest. An entry for a variable that the
  file does not declare as a secret fails the start before any build.
- A URL with a user name, a password, a query or a fragment, or whose
  scheme is not `http` or `https`, fails with `mxv::manifest::invalid`,
  so no URL carries a credential. So do two tables that give one consumer's
  variable a value, and a table whose folder the workspace has a checkout
  of.
- A checkout's own `mxv.toml` that holds `[deployed.*]` gets a warning,
  and mxv ignores its tables, because the choice belongs to the
  workspace. So does a workspace manifest that is a symbolic link or a
  hard link of another file, which mxv does not trust, as
  [Trusting the workspace manifest](#trusting-the-workspace-manifest)
  describes; the warning says to replace the link with a regular file.
- A secret entry changes only the reference of the variable's bind, so a
  `cache = false` that the starmap file writes still keeps the value out
  of starmap's agent.
- `mxv status` lists each deployed provider in the summary's `deployed`,
  with its `folder`, `repo`, `url` and each consumer entry's `url` or
  `secret` reference. It never holds a secret's value.
- A sandboxed process can reach no host off the machine until phase's
  allowlist proxy exists, so `up` starts a sandboxed process that binds a
  deployed provider with a `warning:` line that names the process and the
  host, and its calls to the host fail.

mxv reads the tables each time it reads the manifest and stores nothing of
them. A process that runs keeps the values it started with until
`mxv restart`.

### Manifests of several checkouts

A workspace with one checkout reads one manifest, as the section above
describes. A workspace with two or more checkouts merges the workspace
manifest with the `mxv.toml` at the root of each checkout, and `manifest`
reports `merged`, with every file it read in `manifest_paths`.

- Each checkout's file has the checkout's folder put in front of every
  name it declares, so the process `server` of the checkout `api` is
  `api-server`, its port `http` is `api-http`, and the volume `data` of
  its containers is `api-data`. Each reference inside the file, such as
  `depends_on` or `{port.http}`, follows the new name. The prefix is the
  folder in lower case, with each character other than a letter, a digit,
  `-` or `_` written as `-`. Because the prefix starts names, a folder in
  a workspace of several checkouts follows the rule of `--as` even when
  it is the repository's name, so a repository named `_infra` needs
  `--as infra`. `mxv add` to a workspace of one checkout checks only that
  the checkout's prefix starts with a letter or a digit, so it accepts
  `MyApp`, whose prefix is `myapp`, and refuses `_infra` with
  `mxv::checkout::invalid_name`. mxv cannot rename the folder, so the hint
  says to create the workspace again with `mxv new` and `--as`.
- The prefixes appear only once a workspace has two checkouts. Adding a
  second repository with `mxv add` therefore renames the first
  repository's units, ports and volumes. `add` moves the
  host ports that the workspace holds to the new names, so `mxv up` gives
  each process the port it had before. The first repository's containers
  mount volumes under the new names, such as `api-data` in place of
  `data`. So that no data is left behind in the old volume, `add` refuses
  with `mxv::volume::renamed` while such an old volume exists, before it
  clones anything. It checks only when the workspace reads the first
  repository's `mxv.toml`; a workspace manifest keeps its volume names. Its
  first step gives the docker commands that copy each old volume's data into
  the new one. A person then deletes the old volumes and runs the add again;
  deleting an old volume without the copy drops its data.
- The workspace manifest keeps its names as written, and its units may
  depend on the checkouts' prefixed names and use their prefixed ports.
  Its paths, such as a process's `cwd` or a `disposable` glob, are
  relative to the workspace directory, so a process that runs in the
  checkout `api` has `cwd = "api"`. A write path of a process's
  `permissions` is relative to the workspace directory too, and it must
  lie inside the checkout that the process runs in, so that process
  writes `api/target`. A write path that lies in no checkout, or that
  names a whole checkout, such as `api`, fails with
  `mxv::manifest::invalid` and its line. A process's `starmap` file is
  relative to the workspace directory as well and must lie inside one of
  the checkouts, such as `api/starmap.toml`, and one that lies in none
  fails with `mxv::manifest::invalid` and its line. The merged manifest
  that the library returns holds each `starmap` file as an absolute path.
- The `listen` ports and `connect` units of a checkout's `permissions`
  follow the new names too, and its write paths stay relative to its own
  checkout.
- A checkout's `depends_on` and `permissions.connect` may name a unit of
  another checkout of the workspace as `<checkout>/<unit>`, where the
  checkout is its folder, such as `depends_on = ["auth/api"]`. The process
  starts after that unit is ready, and `connect` lets a sandboxed process
  reach it. A folder that the workspace manifest marks as deployed adds
  neither. The merged manifest holds the unit's prefixed name, such as
  `auth-api`. A name with a `/` that is not two valid names fails with
  `mxv::manifest::invalid` and its line, and so does a unit that the other
  checkout does not declare, and a cycle of `depends_on` across checkouts.
  A folder that the workspace has no checkout of, and that the workspace
  manifest does not mark deployed, fails `up` with
  `mxv::manifest::no_checkout` before anything starts, and its recovery is
  the `mxv add` that adds the repository under that folder to the workspace. A workspace
  with one checkout refuses every such name the same way. The folder
  comes from the file, so a checkout added under another folder with
  `--as` does not meet the name, and a checkout that `--as` gives that
  folder receives the order and the grant.
- A provided bind to a unit of another checkout gives a process no start
  order and no grant. A sandboxed process whose starmap file binds a unit
  of another checkout that its `connect` omits starts with a note that says
  its calls there fail, and names the `depends_on` and
  `permissions.connect` entry that fixes it.
- A postgres service takes the prefix, so the service `db` of the
  checkout `api` has the database `api-db`, and each `needs` entry of that
  file that names it becomes `api-db`; two apps that each declare
  `[service.db]` get a database each. A postgres service of the workspace
  manifest keeps its name, which is how two apps share one database. A
  prefixed postgres name longer than 56 bytes fails with
  `mxv::manifest::invalid`, and the hint says to give the checkout a
  shorter folder with `--as`. When `mxv add` gives a postgres service of
  the first checkout its prefix, the next `up` renames its database and
  keeps its data, as [Local PostgreSQL](#local-postgresql) describes.
- A mysql service of a checkout's own `mxv.toml` has the database
  `<prefix>-<service>` from the first `up`, also while the workspace has
  one checkout, so `mxv add` renames no MySQL database. Its `needs` entries
  are renamed as a postgres service's are.
- Every other service keeps its name, because two checkouts that use the same
  table expect the same name. A service that two files declare
  identically is one service, which processes of both files may need. A
  service that two files declare differently fails with
  `mxv::manifest::name_clash`, which names both files. Two services of
  different names that declare the same table, bucket, queue or key
  differently fail with `mxv::manifest::name_clash` too, because the
  workspace has one backend of each kind. Only a process of the
  workspace manifest may need a service that another file declares; a
  checkout's process may need only its own file's services.
- Two names that are the same once prefixed, such as the process `b-c` of
  the checkout `a` and the process `c` of the checkout `a-b`, or two
  volumes of the same name in two files, fail with
  `mxv::manifest::name_clash`, which names both files. `up` fails with
  it, `status` reports it in `manifest_error`, and `show` reports it in
  `warnings`. A name longer than
  64 bytes once prefixed fails with `mxv::manifest::invalid`.

The workspace manifest of a one-checkout workspace has paths relative to
that checkout, which would point at the wrong directory once the workspace
has two, and mxv cannot tell which directory each path means. `mxv add`
therefore refuses such a workspace with `mxv::manifest::needed` unless
`--manifest <FILE>` gives the workspace manifest that the workspace reads
afterwards, with paths relative to the workspace's directory, such as
`cwd = "app"` in place of `cwd = "."`. `add` clones the new checkout,
checks the merged manifest with that file, and only then copies it into
the workspace, with the file's permission bits as `new` does. When the check
fails, `add` deletes the new clone, changes nothing else, and fails with the
manifest's error. mxv never changes the
file that `--manifest` names.

`mxv add` writes the record with the new checkout before it clones. When
a run is killed partway, running the same `mxv add` again resumes it: it
clones again in place of a partial clone, keeps a clone that reached the
checkout's branch, and refuses with `mxv::checkout::resume_blocked`
when the directory holds work: a stash, a commit that origin lacks, an
uncommitted change or untracked path, work that `git status` does not show,
as [Removing a workspace](#removing-a-workspace) lists it, or an ignored path
outside its disposable set, such as `.env`. Any other `mxv add` to that workspace,
and `up`, `restart`, `ports reset`, `clean` and `cd` of the unfinished
checkout, fail with `mxv::checkout::incomplete`, whose next step is the `mxv add` that resumes
the unfinished checkout. That step names the checkout's branch with
`--branch` when it is not the workspace's name. The record cannot tell a new
branch from a branch of the origin with the workspace's name, so another step
adds `--branch` for a run that had it. When the workspace has one other checkout and a
workspace manifest, that `mxv add` needs `--manifest <FILE>` again, and the
step says so. mxv does not record the `--manifest` or the `--no-clone` of a
run that stopped, so in every other case the step leaves them out, and a
workspace manifest that is there stays. `status`, `show`, `down`, `logs` and `remove`
keep working. When a resumed `add` fails, it restores the workspace's
earlier record, takes the checkout out of `AGENTS.md` again and deletes the
new clone, unless the clone finished and
holds work; then it keeps both and fails with
`mxv::checkout::resume_blocked`, which names the work.

The record of a workspace holds its state. `mxv new` writes the record
as `creating` before it makes the checkouts, and writes it as `live` with
its last write; `mxv restore` writes it as `live`. A record that an older
mxv wrote has no state, and reads as `creating` when it is a workspace of
clones whose checkouts all lack a commit, and as `live` otherwise. When
`mxv new` is killed partway, the record stays `creating`, `mxv list` names
it with the problem "mxv new did not finish it" and the repair
`mxv remove NAME`, `mxv new` of the same name fails with
`mxv::workspace::creating` where it fails with `mxv::workspace::exists` for
a finished workspace, and `up`,
`restart`, `ports reset`, `run`, `exec`, `pin`, `unpin`, `add`, `archive`,
`clean` and `cd` fail with `mxv::workspace::creating`, whose next step is
`mxv remove NAME`, after which `mxv new` makes the workspace afresh. While `mxv new` still runs,
`cd`, `run` and `exec` fail with `mxv::workspace::busy`, whose next step is to run them again. `mxv reclaim` keeps such a
workspace with a reason. `status`, `show`, `down`, `logs` and `remove`
keep working, and `mxv remove` and `mxv remove --force` remove it. A
command that writes the record fails with `mxv::workspace::state_changed`
when another command changed the record's state after this one read it,
and writes nothing; running it again reads the new state. mxv also writes
no record whose checkout is not made the way the workspace's kind says,
such as a clone without a mirror, because it would read that record as
corrupt. The write fails with `mxv::workspace::mismatched_checkout` and
writes nothing. No command builds such a record, so the code reports a
defect of mxv.

A record that an older mxv wrote may hold no stable id, and mxv gives it
one on its next write. When an older mxv also left an archive of the name
retiring without a workspace id, the write gives it none, because the two
records count as one workspace only while neither holds an id. phase names
a workspace's containers by that id, so `up`, `restart` and `run` then fail
with `mxv::workspace::archive_unfinished` and start nothing. Its next step
is `mxv archive --workspace NAME`, which finishes the archive that the older
mxv started. When the archive record cannot be read, the next step is
`mxv list --archived`, which says why, and a person can then move the record
aside by hand. In both cases a person can run `mxv remove NAME` in place of
it. `pin`, `ports reset`, `down` and
the other commands keep working.

`mxv new` copies no template into a workspace of several repositories,
because a template belongs to one origin. `--manifest` still copies a
file, whose names are the workspace's own. `new` checks it against the
merged manifest of the new clones, and deletes the workspace when the
check fails.

The workspace manifest stays the only file that mxv trusts as the
person's own, as the next section describes. A checkout's `mxv.toml`
comes from its repository.
[docs/decisions/multi-repository-manifests.md](docs/decisions/multi-repository-manifests.md)
records the reasons. `mxv up` runs every process of the merged manifest
through phase, each from the checkout that holds its directory, so the
process `api-server` starts in `<root>/<name>/api/`.

`mxv status` lists each checkout in its summary's `checkouts`, with the
checkout's folder, its path, the branch and commit it has checked out, and
how many uncommitted changes or untracked paths it holds. The text output
prints one line for each checkout below the manifest's lines.

### Trusting the workspace manifest

The globs in the workspace manifest's `disposable` count as the person's
own, as the config file's do. `remove --yes` and `clean --yes` delete the
paths they match without `remove --force` or `clean --disposable`, and
`show` gives them the source `workspace`. They
follow the manifest's rules for globs, so each names a directory, such as
`data/`, and none may name `.git`. The globs of the repository's `mxv.toml`
keep the rule that [Disposable paths](#disposable-paths) describes, but only
while the workspace has no workspace manifest, because the checkout's file
is not read then.

mxv trusts the workspace manifest because only the person writes it. mxv
copies the file into `<root>/<name>/` itself, from a file that the person
named or from the person's templates, and nothing in the checkout writes
there. **A sandbox that runs agents in a checkout must not let them write
the workspace's directory, `<root>/<name>/`.** That is a requirement on the
sandbox. An agent that could write `<root>/<name>/mxv.toml` could make mxv
delete any ignored directory of the checkout without asking.

The `[workspace]` table that `mxv new` reads for `--from` is not trusted, and mxv
writes no workspace manifest from it. Whoever can commit to that repository
chooses which origins mxv fetches as you, and, for an origin whose mirror
records no URL, https or ssh. Read the list with `--dry-run` first, because the run then:

- contacts each listed host, which can be this Mac or a host of your private
  network. An https host can also redirect git to a host that the list does not
  show.
- lets git ask your credential helper for each https host. A helper that you set
  for no particular host can answer for all of them.
- checks each `github-login` and `aws-profile` source that a listed repository
  declares, without asking you, as after `--repo`: it runs `gh auth status` for
  the host, or `aws sts get-caller-identity` for the profile, that the repository
  names. It prints no credential.

As after `--repo`, the next `mxv up` starts a listed repository's units without a
question when they ask only for routine access, also when a coding agent runs it.

mxv checks the rest itself:

- A workspace manifest that is a symbolic link, or a hard link of another
  file, could be the repository's own `mxv.toml`. mxv still reads it, but
  its `disposable` globs count as the repository's, so their paths wait
  for a confirmation at the prompt, `remove --force`, `clean --disposable`
  or `reclaim --disposable`, and `remove` and `show`
  warn about the link.
- `--manifest` refuses a file that lies, once symbolic links are resolved,
  inside a git work tree or under the workspace root, with
  `mxv::manifest::untrusted`, because a repository or an agent could have
  written it. That includes the repository's own `mxv.toml` and a file in
  another workspace's checkout. Copy such a file to a file of your own
  first, such as a template.
- A template must be a regular file, never a symbolic link, and must not
  lie under the workspace root. A template in a git repository of your
  own, such as a repository of dotfiles that holds `~/.config`, is
  allowed, because it is not a checkout that an agent works in.
- A record whose checkout is the workspace's directory, or holds the path
  `<root>/<name>/mxv.toml`, has no workspace manifest, because the
  repository writes that path.

### Templates

A template is a manifest with one more top-level table, `[template]`, that
lists the origins it is for. A key after a table header belongs to that
table, so the manifest's own top-level keys come before every table, and
`[template]` usually comes last:

```toml
ports = ["web"]

[processes.web]
argv = ["npm", "run", "dev"]
ports = { PORT = "web" }

[template]
origins = ["github.com/acme/app", "git@gitlab.example.com:team/app.git"]
```

An origin is a URL that git accepts, such as `https://github.com/acme/app`
or `git@github.com:acme/app.git`, or a host and path without a scheme, such
as `github.com/acme/app`. In an origin without a scheme, digits after the
colon are a port, so `github.com:443/acme/app` is
`https://github.com:443/acme/app`, and anything else after the colon is
git's scp-like form, as in `github.com:acme/app`. mxv compares origins by
the key of their mirror, as [Clones and mirrors](#clones-and-mirrors)
describes, so the `https` and `ssh` forms of one repository match. The
host is compared in lower case and the path as written, on every host, so
`github.com/Acme/app` does not match `github.com/acme/app`.

`[template]` holds only `origins`. When mxv copies the template, it removes
the table's header and keys, from the header to the next table header, and
keeps every comment and blank line, so the workspace manifest holds the
rest of the file as it was written.

`mxv new` reads every `*.toml` file in the directory, in name order, and
ignores other files. mxv never copies a template that it cannot use: one
that is not valid TOML, has no valid `[template]` table, writes the table
inline as `template = { ... }`, is not a valid manifest without the table,
is a symbolic link, or lies under the workspace root. When such a template
lists the repository's origin, `new` fails with `mxv::template::invalid`,
which names the file, and creates nothing. When it does not, or when mxv
cannot read the origins it lists, `new` skips it and names it in the
result's `warnings`. When more than one template lists the origin, `new`
fails with `mxv::template::ambiguous`, which names each of them, and
creates nothing. `--manifest` chooses a file in either case.

## Removing a workspace

`mxv remove <name>` removes each checkout, deletes each branch whose commits
are all on its base, removes the workspace directory and `AGENTS.md`, and
deletes the record. A clone holds its own branch, so removing the clone
deletes the branch with it, and the person's repository is not touched.
mxv deletes a clone by file descriptor, as `mxv clean` deletes a disposable
path, so a directory in it that another process swaps for a symbolic link
is never followed. It refuses, and changes nothing, in these cases:

- The workspace's units run. The refusal is
  `mxv::workspace::running`, and `--force` stops them before it removes
  the workspace.
- The workspace has named docker volumes. A volume may hold the only copy of a
  database, and docker cannot tell cheaply whether a volume holds data, so
  mxv treats every volume as holding data. The refusal is
  `mxv::workspace::volumes`, which lists the volumes. Its next steps repeat
  the refused command's flags with `--delete-volumes`, first as a dry run and
  then for a person who has copied the data out, because the removal deletes
  the volumes. `--force` does not delete volumes. mxv
  also removes the workspace's stopped containers. A dry run lists the
  containers that the removal removes and, with `--delete-volumes`, the
  volumes that it deletes. When the workspace has run containers and
  docker's daemon does not answer, the removal fails with
  `mxv::docker::unavailable` and changes nothing.
- A checkout has uncommitted changes or untracked files. The refusal is
  `mxv::workspace::dirty`, and `--force` discards the changes.
- A checkout holds work that `git status` does not show in it. The refusal is
  `mxv::workspace::dirty` too, its `changes` name each item, and `--force`
  deletes them. The message names the first ten items, those that `git status`
  does not show before the others and the stash entries of submodules before
  everything else, and says how many more there are. mxv looks for the same work
  before `mxv archive`:
  - a changed or untracked file in a submodule, also in a submodule of a
    submodule, whatever `ignore` in `.gitmodules`, `diff.ignoreSubmodules` or
    `status.showUntrackedFiles` tells git to hide. Build output that the
    submodule does not ignore counts too. Plain `git status` can show nothing
    then, and `git status --ignore-submodules=none` shows the submodule. Move a
    submodule whose changes mxv does not read out of the workspace before you run
    git in the checkout;
  - a stash entry of a submodule, also after `git submodule deinit` took the
    submodule's files;
  - an edit of a file that git's index marks skip-worktree or
    assume-unchanged, in the checkout or in a submodule, anything but a file in
    such a file's place, and a submodule with such a mark that has another
    commit checked out than the index names;
  - a file that no listing of git accounts for, such as one in the folder of a
    submodule that is not initialised. A socket and a named pipe hold no work
    and stop neither command;
  - a rebase, merge, cherry-pick, revert or bisect that stands paused.

  An ignored file of a submodule is sorted as the next item says, by its path
  from the checkout, so a submodule with only a `node_modules/` does not stop
  the removal.
- A checkout holds ignored files outside the disposable set, such as
  `.env`. The refusal is `mxv::workspace::ignored_files`, which lists the
  paths, and `--force` deletes them. The disposable set is each directory
  that git reports as ignored as a whole and whose own name is `target`,
  `node_modules`, `dist`, `build` or `.cache`, such as `target/` or
  `web/node_modules/`, because a build makes those again. The repository's
  `mxv.toml` and the config file can add globs to the set, as
  [Disk space](#disk-space) describes. mxv deletes the disposable paths
  without asking and lists them in `disposable`. A tracked file is never
  disposable, and neither is an ignored file inside a directory that holds
  tracked files, such as an ignored file in a tracked `dist/` directory.
  A disposable directory that holds a nested repository at any depth, such
  as one with unpushed commits, also stops the removal and is listed with
  the ignored paths. A nested repository is an entry named `.git` in any
  case, or a directory that holds `HEAD`, `objects/` and `refs/`, as a bare
  repository does. A path that only the repository's own `mxv.toml` makes
  disposable, such as `data/`, is deleted only when the person confirms it
  at the prompt, which names it, or passes `--force`. With `--yes` alone,
  the removal refuses with `mxv::workspace::ignored_files` and changes
  nothing. The refusal's message and its `paths` field list those paths, and
  its steps do not repeat them. The first step is to move them out of the
  workspace and to run the removal again. The next ones are for a person at a
  terminal: `mxv clean NAME --disposable --idle 0s`, which deletes the
  workspace's disposable set, those paths with it, and no file outside that
  set, and the removal itself. The
  result lists such paths in `manifest_paths`. When a checkout's `mxv.toml` is invalid,
  mxv uses the built-in set and the config file's globs for it, and the
  result, or the refusal's `warnings` field, says so.
- A clone holds commits that no remote branch of the clone, and no head or tag that the clone's mirror last fetched from `origin`, holds. The mirror holds no notes, so a note counts until it is deleted.
  mxv fetches nothing before it counts them. A commit counts as pushed when
  the clone's remote branches, which the clone last fetched, or the mirror's
  heads and tags hold it, and a
  refusal names the age of the mirror's last fetch, so a person can tell
  how old that view of `origin` is. When mxv cannot read the mirror, the command
  fails and deletes nothing. Heads and tags of the mirror whose names, or the
  folders in them, differ only in letter case or in their Unicode form, such as
  `Fix` and `fix` or `Feat/a` and `feat/b`, do not count as holding a commit. A commit that only they hold
  therefore counts as unpushed. The count includes the commits of the clone's `HEAD`,
  its branches, tags, notes and every other reference, such as `refs/backup/x`,
  the `HEAD` of each linked worktree that was made from the clone, and the
  commits made on a detached `HEAD` that nothing else holds, such as a commit made there before switching back to
  the branch, which git warns about when `HEAD` leaves it. The references that
  copy what a remote holds add nothing to the count: remote branches, the
  copies that mxv 0.32.0 and earlier left in `refs/mxv/origin`, `refs/prefetch`,
  and a pull request that was fetched into `refs/pull` or `refs/merge-requests`.
  A commit that `mxv restore` keeps in `refs/mxv/kept` counts. The refusal names
  the first ten commits, each with a reference that holds it, and each linked
  worktree that has such a commit checked out. A removal that goes ahead warns
  that each linked worktree stops working, except one whose directory is
  already gone. A commit counts
  as detached when only the reflog of `HEAD` holds it, and the reflog of no
  local branch does. A commit that was rewritten or undone on a branch,
  such as by `git rebase`, `git commit --amend` or `git reset`, stays in the
  branch's reflog, was given up on purpose, and does not count. A detached
  commit whose patch matches a commit that the origin or a local branch
  holds, such as one that was cherry-picked onto the branch, does not count
  either. In a partial clone that lacks the contents of a commit, git cannot
  compare the patches, so such a cherry-picked commit can count as unpushed.
  A tag counts as pushed only while a remote branch holds its commit. Each submodule is
  counted the same way, wherever its git directory lies in the checkout and also
  after `git submodule deinit`, because its commits are deleted with the clone.
  The commits in a submodule of a worktree are refused in the same way. `--force`
  alone deletes none of these commits. A clone or a worktree with a submodule that mxv cannot
  read is refused under `--force` in the same way, because mxv cannot tell which
  commits the submodule holds. mxv reads no submodule whose path is not UTF-8,
  and none that lies more than 8 levels deep in other submodules. It reads the
  changes of a submodule through the git directory that the checkout keeps for it
  in its own git directory, as `git submodule update` makes it. It does not read
  the changes of one whose folder holds another repository, such as a submodule
  that keeps its git directory in its own folder. The refusal says why, and what
  to do. The refusal is
  `mxv::checkout::unpushed_commits`, and `--delete-unmerged` deletes the
  commits with the checkout. A dry run, the question and the result then say how
  many commits of the checkout, of each such submodule and of each repository
  inside it go, and a warning names the
  commits of a submodule whose git directory lies outside the clone's
  `.git/modules`, or that belongs to a worktree. In the JSON
  document of the refusal, `commits` is the number of all these commits, and 0 when only
  something that mxv cannot read stops the removal. `worktrees` lists the linked
  worktrees that have such a commit checked out, `unread_submodule` is `true`
  when mxv cannot read a submodule, and `unread_repository` is `true` when it
  cannot read a repository that git does not track, or a folder that can hold one.
  Each of these three is left out when it does
  not apply. `fetched_ago` is the age of the mirror's last fetch, and is left out
  when mxv knows of none.
- A checkout, a clone or a worktree, holds a git repository that git does not
  track, with commits that no remote of that repository holds. It also happens
  when you add a submodule on one branch, commit in it, and switch to a branch
  that has no such submodule. The refusal is `mxv::checkout::unpushed_commits`
  too, and names each commit and the repository's folder. mxv finds such a
  repository in each untracked folder and in each ignored one outside the
  disposable set, at any depth, a bare one included, and also inside a
  submodule or another such repository. In a disposable folder, such as
  `node_modules/`, `--force` is enough. In a worktree that has lost its `.git`
  file, and in an unfinished clone that git cannot read, mxv searches every
  folder, a disposable one too, and also counts the commits of the checkout's
  submodules. A commit counts as held when a remote branch of any remote of the
  repository holds it, as the repository last fetched or pushed it, because mxv
  contacts none of its remotes. A remote whose address is a folder of the
  workspace holds no commit, because it is deleted too, and every commit of a
  repository without a remote counts. A push address that is one word and names
  nothing, such as `no_push`, changes nothing about its remote. A remote that
  git reaches through a helper program which mxv does not know, such as
  `gcrypt::`, holds no commit. mxv ignores replacement references and grafts
  when it counts, also in the checkout itself. A linked worktree of a
  repository elsewhere counts nothing, because that repository keeps its
  branches. mxv does not name a commit that only the detached `HEAD` of such a
  worktree holds, and that commit has no reference once git prunes the
  worktree. When git cannot read such a repository, a partial clone that lacks
  a commit included, or mxv cannot read a folder or stops at one that is more
  than 100 folders deep, the removal needs both `--force` and
  `--delete-unmerged`. `git status` does not name a folder that holds nothing
  but a `.git` that git cannot read, so for such a folder `--force` is enough.
- A clone holds stash entries. The refusal is `mxv::checkout::stashes`, and
  `--force` deletes them with the clone. The prompt says how many stash
  entries the removal deletes.
- A worktree's `HEAD` holds commits that no branch, tag or remote branch
  holds, such as commits on a detached `HEAD`. The refusal is
  `mxv::checkout::unreachable_commits`, and `--delete-unmerged` deletes the
  commits. mxv also checks this when the checkout's directory is already
  gone, from the `HEAD` that the repository still holds for it.
- git lists a worktree as locked for a reason other than `initializing`.
  The refusal is `mxv::checkout::locked`, and its next step names the
  `git worktree unlock` command to run when nothing else uses the checkout.
  While the checkout's directory is away, such as on a disk that is not
  mounted, the step says to put it back first, because the lock keeps git's
  entry of it.
  A lock with the reason `initializing`, which a killed `git worktree add`
  leaves, is removed without asking.

A clone's branch is deleted with the clone, and the result reports
`deleted`, or `deleted_unmerged` with `--delete-unmerged` when it held
unpushed commits. A branch that was merged into the origin's default branch
by squashing, and then deleted on the origin, holds commits that no remote
branch holds any more, so mxv counts them as unpushed and refuses the
removal. This is the safe side of the check, and `--delete-unmerged`
removes such a clone once you know that the work was merged. A commit that
a force-push removed from the origin, such as after a rebase, does not
count as unpushed, unless it was made on a detached `HEAD` and no branch
or patch on the origin holds it.

When the person confirmed a removal at the prompt, mxv plans it again
before it deletes anything, and stops with `mxv::workspace::changed` when
a clone holds a commit or a stash entry that the confirmed plan did not
list, even when the numbers are the same.

A worktree's branch with commits that are not on its base stays, and the result reports
`kept_unmerged` with the number of commits in `unmerged_commits`.
`--delete-unmerged` deletes it and reports `deleted_unmerged`. When the
base that the record names is gone, mxv cannot count the commits, so it
treats the branch as unmerged and reports `unmerged_commits` as null. `--force`
alone never deletes such a branch. The merge check reads the base as the
repository last fetched it, so a branch that was merged by squashing reads as
unmerged and is kept.

With `--force`, mxv does not look for work that `git status` does not show, and
deletes it with the checkout. With `--delete-unmerged` too, it removes a
checkout with a submodule that git cannot read, such as one whose `.git` file
names a missing directory, or with a repository or a folder that it cannot read,
and a warning says so. The dry run, the question and each step of a
removal with `--force` name the kinds of such work. A removal also deletes the
workspace manifest, which a person may have written, the service data, and the
secrets that mxv saved for the workspace in the login Keychain. The dry run,
the question and each step that repeats a removal name them.

mxv runs git for the directory of the checkout alone. A variable of your
environment that ties git to one repository, such as `GIT_DIR`,
`GIT_WORK_TREE` or `GIT_INDEX_FILE`, which git sets for a hook, or
`GIT_ATTR_SOURCE`, does not reach
the git commands that mxv runs for its own work. The settings of `git -c`,
`GIT_CONFIG_PARAMETERS` and `GIT_CONFIG_COUNT`, do. Those commands ask no file
system monitor (`core.fsmonitor`) which files changed, and read them all.

When uncommitted changes, ignored files, commits that no remote holds or stash
entries stop a removal, and `mxv archive` would keep all of them without a
question, the first step is `mxv archive --workspace NAME`, and the message says
so. When that archive would delete browser-test output that `mxv.toml` declares
disposable, the message names each such directory. The refusal leaves the step
out when the archive would refuse or ask.

Each refusal's next step, or its first when it offers no archive, says how to
keep what stopped the removal, and then runs the same command again. When a flag of that command can lose work or
data, or when the workspace changed after the command read it, the step is the
command's dry run, and a person at a terminal runs the command itself. The
refusals that a flag overrides then offer the removal with that flag, such as
`mxv remove <name> --force`, also for a person. Such a step has no `--yes` and
says everything that the removal deletes. After a removal that kept an unmerged branch, the record is gone,
so the result names the `git log` command that shows the branch's commits, and
leaves the `git branch -D` command that deletes it to a person. A dry run leaves
the same removal with `--delete-unmerged` to a person instead.

A process outside phase whose working directory is in the workspace, such as
a command from `mxv exec` or `mxv run`, an agent session or a test run,
refuses `mxv remove` with `mxv::remove::in_use`, which names the process.
`--force` overrides the refusal, and the question then names the process.
mxv never stops a process that it did not start. The shell that runs
`mxv remove` and its ancestors do not count, and a background job of that
shell does. The check runs under the workspace lock before the first stop,
and a process that starts after it is not caught.

`mxv remove` checks the workspace again after the person confirms, because
the workspace may change while mxv waits for the answer. When a new check
refuses the removal, mxv reports that refusal and removes nothing. When the
removal would lose more than mxv showed, such as a new untracked file under
`--force` or a new commit on a detached `HEAD` under `--delete-unmerged`, it
refuses with `mxv::workspace::changed`, whose next step is the dry run that
shows the new plan, and the removal again for a person. It also refuses with `mxv::workspace::changed`, before it
stops or deletes anything, when the workspace's record is another one than
the question was about, such as a workspace that another command removed and
made again under the name, and when docker holds a volume that the question
did not name. With `--delete-volumes` the question names the docker volumes
that the removal deletes. mxv deletes a branch only while it still points at the
commit that mxv checked. A branch that moved, such as one that gained a
commit while mxv waited, stays, and the result reports `kept_moved`.

mxv refuses with `mxv::checkout::unowned` when the workspace directory or a
checkout directory is a symbolic link, when git does not list a worktree's
directory as a worktree of its repository, or when a clone's `.git` is not a
directory of its own.

A checkout's disposable directories, such as a large `target/`, are deleted
first, by file descriptor and with no deadline, as `mxv clean` deletes them.
Each must still pass `clean`'s checks at that moment. Only then does mxv
hand a worktree to `git worktree remove`, or delete a clone. Git's commands
keep their deadlines, so `git worktree remove` has 30 seconds for the
checkout's other files, and a checkout whose other files take longer fails
with `mxv::git::timed_out`.

A removal that fails or stops before it deletes the record keeps the
record, and keeps each branch that it had not deleted yet, so `mxv remove`
can run again:

- A clone is moved aside to `.<name>.mxv-removing` in the workspace
  directory in one rename before mxv deletes it. A deletion that stops
  partway leaves only that directory, and the next removal deletes it.
- A worktree that `git worktree remove` left partly deleted, with its
  `.git` file still in place, is checked again as any checkout is. A
  tracked file that git had already deleted counts as a change, as git
  counts it, so the next removal needs `--force`.
- A worktree whose `.git` file git had already deleted cannot be read by git,
  so mxv cannot tell what is left in it. Without `--force`, the removal refuses
  with `mxv::workspace::dirty`, which says so. With `--force`, and with
  `--delete-unmerged` when a submodule or a repository inside it holds commits
  that no remote holds, mxv deletes what is left by file descriptor and runs
  `git worktree prune`, which drops the repository's entry for it.

mxv deletes the run files, the docker volumes and the service data after
the record. A removal that fails at one of them fails with
`mxv::remove::unfinished`, which names what remains, and a second
`mxv remove` has nothing to do. Its recovery runs `mxv repair --orphans
--dry-run`, with `--delete-volumes` when docker volumes remain, and a person
then runs it in a terminal without `--dry-run`. That repair lists
everything that no record names, including what other removed workspaces
left, and deletes it after you confirm. Its question names every path and
every docker volume that it deletes, and with `--dry-run` it only lists them.
It keeps docker data volumes without `--delete-volumes`, and without
`--delete-aside` it keeps each archive that a repair moved aside and what
that archive holds.

`mxv repair --orphans` skips what an archive that stopped partway holds: the
run files of its name, and the docker volumes and service data of its
workspace. When such an archive has the removed workspace's name, the
failure names the commands that delete what remains, in order, and its
recovery runs the first:

- For an archive that stopped while `retiring`: `mxv repair NAME` moves it
  aside, `mxv repair --orphans --delete-aside` deletes every archive that a
  repair moved aside, and `mxv repair --orphans` deletes the rest, with
  `--delete-volumes` when docker volumes remain.
- For a `retired` archive whose pins are gone: the same commands.
- For any other `retired` archive: `mxv archive -w NAME` finishes it, and
  `mxv remove --archived NAME` deletes it and the rest, with
  `--delete-volumes` when docker volumes remain. When the archive was made
  before any container of the workspace ran, that command keeps the docker
  volumes, and `mxv repair --orphans --delete-volumes` then deletes them.
- For either, when it is the archive of an older workspace of the name: the
  first command above, and then `mxv repair --orphans`.

A restore that stopped before it deleted its archive leaves a finished
archive, and `mxv repair --orphans` skips the docker volumes and service data
of its workspace too. When you keep the archive, they stay, and the recovery,
`mxv restore NAME --dry-run`, checks whether the commits that a restore needs
are still there. The failure then names `mxv remove --archived NAME`,
which deletes the archive and the service data, and with `--delete-volumes`
the docker volumes, so `mxv restore` cannot bring the workspace back.
`mxv repair --orphans` follows it when run files remain, and with
`--delete-volumes` when the archive was made before any container of the
workspace ran, because `mxv remove --archived` then keeps the docker volumes.

Beside any of these archives, the failure also gives the path of the
workspace's directory and says to move the files that you want to keep out of
it first. A restore that was killed can leave its `restoring` mark in the
archive, and `mxv remove --archived NAME` and `mxv restore NAME` then delete
that directory, with the root files that you edited since.

## Archiving a workspace

`mxv archive [NAME]` removes a workspace's directory and name and
keeps what `mxv restore NAME` needs to rebuild it at the same commits, on the
same branches, with the same stable id. It is how to finish with a workspace;
`mxv remove` is for work to throw away.

An archive also keeps each checkout's ignored files outside the disposable
set, such as `.env`, which hold copies of your secrets. They go into one
uncompressed tar, `$XDG_DATA_HOME/mxv/archives/<id>/ignored.tar`, mode 0600 in
a directory of mode 0700, and the record lists each entry's path, kind, size,
mode and SHA-256 digest. `mxv restore` writes them back with their modes. The
disposable directories, such as `target/`, are deleted, and the archive result
names each one with its size. With `--yes`, the archive also deletes
browser-test output: each directory named `test-results`, `playwright-report`
or `blob-report` that git ignores as a whole, as Playwright writes them.
Restore does not bring it back. Every other path that only the repository's
`mxv.toml` declares disposable is kept with the ignored files. Without `--yes`,
the archive deletes the paths that only `mxv.toml` declares, and keeps other
test output, unless a glob of your config file or of a trusted workspace manifest
declares it. It asks first and names those paths, unless each of them is
browser-test output. A dry run without `--yes` says at its end what `--yes`
would do otherwise.

`mxv archive` asks a question only when it does something that `mxv restore`
does not undo, or that you may not expect:

- it deletes a path that only a repository's `mxv.toml` declares disposable and
  that is not browser-test output;
- it loses something with `--force`;
- it deletes a docker volume with `--delete-volumes`;
- it stops a unit that runs;
- it has a warning, because a restore would not bring something back as it was.

These give a warning, which names the files, the names or the keys and never a
value of the configuration:

- a remote, a hook, a configuration key, an exclude rule or an attribute rule
  that exists only in the clone, a worktree made from it, and a configuration key
  that exists only in a worktree. The upstream of the branch that is checked out,
  any branch that tracks the branch of its own name on `origin`, and the marks
  that the GitHub CLI and editors write give none;
- an upstream whose address holds a user name or a password, which the archive
  does not record;
- contents of Git LFS in the clone, because those that were never pushed are
  deleted with it;
- a file, also an unchanged one, that git would write with other bytes, because
  an attribute or the configuration converts its line endings, its `$Id$` text or
  its encoding. mxv compares the bytes, so a file that comes back the same gives
  none;
- an ignored `.gitattributes` above an uncommitted file, because a restore writes
  it after that file;
- a file to which a filter applies that the git configuration defines, such as a
  Git LFS file, also when it is unchanged. mxv does not run the filter;
- a changed or untracked file with stricter permissions than a new file gets,
  such as 0600.

Otherwise it archives the workspace at once, for a person at a terminal and for
an agent. Uncommitted work, ignored files, stashes and unpushed commits need no
question, because the archive keeps them and `mxv restore NAME` puts them back.
An archive that asked nothing deletes the browser-test output that `mxv.toml`
declares disposable. It keeps other browser-test output, unless a glob of your
config file or of a trusted workspace manifest declares it. Every archive deletes
what such a glob matches, as build output. The result of an archive that finishes in one run names each
directory that it deleted. An archive that stops partway may have deleted some
already, and neither its failure nor the result of the run that finishes it
names those.

mxv compares each checkout with its plan again once it has moved it aside, also
with `--yes`, and puts it back and refuses with `mxv::archive::source_changed`
when it holds something new.

No warning names these known limits:

- An empty directory that git does not ignore does not come back.
- A commit that only a branch's reflog holds, such as one that `git reset --hard`
  gave up, is deleted with the clone, and so are the logs of the workspace's
  units.
- A committed, unchanged file with stricter permissions than a new one comes back
  with those of a new one, and so does a directory.
- The marks assume-unchanged and skip-worktree do not come back.
- mxv does not name a file whose name is not UTF-8.
- The conflict resolutions that `git rerere` recorded are deleted with the clone.
- The `info/sparse-checkout` of a worktree does not come back.
- A restored clone lacks the upstream of a branch that was not checked out.
  `git push -u` sets it again for a branch that the restore brought back, and
  `git switch` for a branch that does not exist locally.
- An unchanged file under a `.gitattributes` that git ignores or that has
  uncommitted changes can come back with other line endings.

When a question is due and no person can answer it, the command
fails with `mxv::confirmation::needs_yes` and changes nothing. A dry run says
whether the command would ask, and `would_ask` says it in the JSON.

The tar keeps files and symbolic links only, so it has two known limits. An
empty directory below an ignored directory is not kept, and restore does not
make it again. The mode of an ignored directory is not kept either: restore
makes a directory such as a 0700 `secrets/` with the default mode, usually
0755, though each file inside it gets its own kept mode back. Set the
directory's mode again after a restore if it matters.

You can use the name of an archived workspace again. When `mxv archive` then
archives the newer workspace, the earlier archive takes the name
`NAME-YYYY-MM-DD`, from the day it was archived, in UTC, or that name with `-2`
and on when a workspace, an archive or a directory has it. mxv never overwrites
an archive. The result says "The earlier archive of NAME is now
NAME-2026-12-23.", and `earlier_archive` holds the name in its JSON. A dry run
names the move and makes none. `mxv restore NAME` brings the newest workspace
back, and `mxv restore NAME-2026-12-23` the earlier one, under that name. Two
worktree archives of one repository on the same branch cannot stand side by
side: rename the branch before you restore the second one.
`mxv sweep`, `mxv new`, `mxv clean` and `mxv reclaim` move an earlier archive
in the same way and say so on standard error. The move comes before mxv stops
any unit, so an archive that then fails can have made it, and says so too.

An archive keeps three things in git. Each checkout's git state stays reachable
through references below `refs/mxv/archives/<archive id>/<folder>/`, called
pins, in the worktree's repository or the clone's mirror:

- `head` keeps the commit of `HEAD`.
- `wip-index` and `wip` keep the uncommitted work as two commits: the index,
  and the working files with the untracked files. mxv writes them through a
  temporary index, so the branch and the index never move, and `mxv restore`
  puts the work back uncommitted, staged where it was staged. When git has
  no identity for you, the commits' author is `mxv <mxv@localhost.invalid>`.
- `stash/<n>` keeps each stash entry of a clone, and the restore gives back
  the same stash list.
- `branches/<name>` keeps each other local branch of a clone that differs
  from origin's branch of the same name, and `tags/<name>` each tag that
  origin does not hold.
- `worktree/<name>` keeps each per-worktree reference, such as
  `refs/worktree/bisect-good`.
- `orphans/<commit>` keeps each commit that no branch reaches, such as a
  commit on a detached `HEAD` that only its reflog holds, or one that only
  `refs/backup/x` holds. The restore names it `refs/mxv/kept/<commit>`.

A worktree's branches, tags and stashes stay in its repository, so an archive
of a worktree keeps only `head`, the uncommitted work, the per-worktree
references and the commits that no branch reaches. The directory
`$XDG_STATE_HOME/mxv/archives/<name>`, which only you can read, holds the
record `archive.json`, the workspace manifest and a copy of each extra file
in the workspace's directory. Docker volumes stay under the workspace's stable
id, so `mxv up` finds them after a restore, and `--delete-volumes` deletes
them instead. With `--delete-volumes`, the question of an archive names the
docker volumes that it deletes, whether the archive is new or an unfinished
one that a second run finishes.

The question of an archive has a group of lines for each kind of thing that it
does, and leaves out a group that would be empty:

```text
Archive the workspace triage and delete "/Users/sam/mxv/triage"?

Deletes for good
  the docker volumes "phase-3f9a.data" and "phase-3f9a.search", with their data
  "app: fixtures", which only the repository's mxv.toml declares disposable

Stops
  api, web

Keeps, and `mxv restore triage` puts back
  each checkout's commit
  the uncommitted work of "app"
  2 ignored files of "app", in a private file that only you can read
```

"Deletes for good" also names what `--force` loses because no archive can keep
it, such as a paused merge. The warnings follow it in a group of their own,
because most of them name something that a restore does not bring back as it
was.

The question ends with what a yes does, such as "A yes archives the workspace
triage and deletes 2 docker volumes with their data and 14 paths that only a
mxv.toml declares disposable. Archive it?". That line counts everything under
"Deletes for good", because a long list can move the group off the screen.
The questions of `mxv remove NAME` and `mxv clean` end in the same way. That of
`mxv clean` gives the number of workspaces when there are several, and does
not count a path that the archive of a workspace keeps.

`mxv archive` holds the workspace's lock only while it plans. It releases the
lock before it asks, then takes it again, plans again and compares what it
finds with what the question named. When it asked nothing, it compares with a
plan that held nothing to ask about. When a unit runs that the question did
not name, when docker holds a volume that it did not name, when the archive
would delete a declared path, lose an item or have a warning that the question
did not name, when the dated
name for an earlier archive was taken meanwhile, or when the archive that it
would finish is another one, it changes nothing and fails with
`mxv::archive::changed`; run `mxv archive` again to be asked about the
workspace as it now stands. An archive that stopped before it finished is
finished by running `mxv archive -w NAME` again, and a finished archive
reports `unchanged`. An archive that stopped before it deleted any checkout
can be abandoned instead: `mxv repair NAME` deletes its record, pins and tar
and moves the workspace back to `live`. An archive that refuses abandons
itself in the same way, as [Lifecycle](#lifecycle) shows.

An archive stays until you delete it. `mxv clean --all` finishes an archive that
stopped partway, as `mxv archive -w NAME` does, and never deletes one. Only
`mxv clean --expire` deletes archives by their age, as
[The expiry of archives](#the-expiry-of-archives) describes. `mxv list
--archived` lists them with each one's age, the date from which it expires and
the number of commits that exist only on this machine. `mxv remove --archived
NAME` deletes an archive,
its ignored-files tar and its references. `--delete-volumes` on that command
deletes its docker volumes first, and its question names them. It fails and
keeps the archive when docker does not answer, and refuses with
`mxv::archive::volumes_in_use` when a live workspace has the same stable id.
The command holds the workspace's lock when it deletes, and it reads the
archive again then. When another archive holds the name by then, such as one
that a restore and a new archive made while the question was open, when the
archive is no longer finished, or when docker holds a volume of it or a
stopped restore left a directory or a branch that the question did not name,
the command deletes nothing and fails with
`mxv::archive::changed`. Run it again to be asked about the archive as it now
stands. `mxv archive` fails with the same code when the workspace changed
after its plan.

mxv never pushes. The result of an archive lists each commit that no remote
branch of `origin` holds, and those commits exist only on this machine until
you push them.

### What refuses an archive

`mxv archive` refuses with `mxv::archive::unkeepable`, changes nothing and
lists every item that an archive cannot keep, each with what keeps it. What
loses an item, such as an abort, is a person's choice, and the line says so.
Everything else in the workspace is kept, and `--force` archives it and loses
only the listed items. These refuse:

- A file of the uncommitted work, or an ignored file, is larger than
  `archive_max_file` in the config file, which is 100 MiB unless you set it.
  Move the file out of the workspace, or delete it.
- An ignored path holds a git repository, or is a socket.
- The workspace's directory holds a file that mxv cannot copy, such as a
  socket.
- A checkout holds a git repository that it does not track. A commit would
  store that repository as a commit id without its files. The failure names each
  commit of the repository that no remote of it holds, and `mxv archive --force`
  records them with what it deletes.
- A checkout holds a submodule, a repository or a folder that mxv cannot read, so
  mxv cannot tell which commits or changes it holds.
- An initialised submodule holds changes, ignored files outside the built-in
  disposable set, stashes or commits that no remote holds.
- A file marked skip-worktree or assume-unchanged, in the checkout or in a
  submodule, differs from git's index,
  which `git status` does not show.
- A checkout holds a file that no listing of git accounts for, such as a file
  in a submodule directory that is not initialised. mxv walks the checkout and
  compares each file with the tracked, untracked and ignored paths that git
  lists, so such a file is named whatever put it there.
- A submodule's git directory holds a stash or a commit that no remote holds
  after `git submodule deinit` took its files, or a commit that only another
  reference of that git directory keeps. A disposable directory in a
  submodule holds a repository.
- A rebase, merge, cherry-pick, revert or bisect stands paused. Its state lives
  in the git directory that the archive deletes. The failure names the git
  command that finishes it, and the one with which a person can abort it.

A restored clone does not initialise its submodules, and the restore warns
about each one with the command that initialises it. A worktree with an
initialised submodule refuses with `mxv::archive::checkout_unusable`, because
moving the worktree aside breaks the submodule's paths. So does a directory in
the workspace that mxv cannot read or empty or whose name is not UTF-8, a file
that it cannot read, a
workspace manifest with a second hard link, and a checkout whose `HEAD` names
no commit. The next step is the repair of what mxv found, such as the
`mxv add` that finishes an unfinished checkout, or the `git worktree unlock`
of a locked one. mxv names a git command only where it has read that the
command works and loses nothing, and otherwise says what to put back.

A finished archive of an earlier workspace does not keep a workspace of its
name from being archived: it takes a dated name first, as [Archiving a
workspace](#archiving-a-workspace) says. Any other archive that holds the name
refuses with `mxv::archive::name_taken`, and so does one that an older mxv
wrote without the workspace's stable id, or whose 99 dated names are all taken.
The next step depends on that archive. For a finished one, a person looks at it
with `mxv remove --archived NAME --dry-run` and deletes it without
`--dry-run`. For an archive
that a stopped restore left, a person runs `mxv restore NAME`, which deletes
the archive, after its dry run. For one that has not finished, the step is
`mxv repair NAME`.

A next step that can lose work, such as one with `--force`,
`--from-origin` or `--archived`, comes after a step that loses nothing. It
says what goes, and a person runs it in a terminal: it has no `--yes`, also
when the refused command had one.

An archive record holds at most 1 MiB. A workspace whose record would be
larger refuses with `mxv::archive::record_too_large` before anything changes,
so move some of its extra or ignored files out of it. The error names the
directory that holds the most of them. An `AGENTS.md` that you edited is
kept and restored as you left it. mxv writes a new one only in place of a file
that still holds what this version of mxv or an older one wrote there.

A clone's remotes other than `origin` do not come back. Neither do its hooks,
the keys of its local git configuration that a new clone does not write, and
its `info/exclude` rules that your repository does not hold. A worktree that
`git worktree add` made from a clone stops working when the archive deletes the
clone. The question and the result warn about each such name, and they name a
configuration key without its value. The branch that the checkout tracked
comes back tracking the same remote's branch.

The archive record lists what `--force` lost. The workspace's units stop
after you confirm. A process outside phase whose working
directory is in the workspace refuses the archive with
`mxv::archive::in_use`. The shell that runs `mxv archive` does not count,
and a background job of that shell does.

mxv retires each checkout by renaming it aside, reading its git state and
its paths again in the new place, and comparing them with what the archive
admitted before it wrote the pins. When anything differs, mxv puts the
checkout back, keeps the record and refuses with
`mxv::archive::source_changed`. mxv also compares the extra files and the
workspace manifest with what it copied before it deletes them, and refuses
with the same code on a difference. Running the same `mxv archive -w NAME`
again admits the checkout as it is now, pins any new commit and copies any new
file. An archive that stops partway shows in `mxv list` and
`mxv list --archived` as a row with a problem whose `repair` is
`mxv archive -w NAME`, and that command finishes it. When a newer workspace
has taken the name, only `mxv list --archived` shows the older archive, and
its `repair` is empty.

An archive first writes the workspace's record as `retiring` with the
archive's id, and then writes the archive record as `retiring`. Once every
checkout is retired and the extra files are deleted, it writes the archive
record as `retired`, deletes the workspace's record, and marks the archive
`archived`. `mxv remove` of a `retiring` workspace still removes it, and
warns about the archive record that stays. An archive that stopped while
`retiring` can no longer be resumed then: `mxv archive -w NAME` refuses with
`mxv::archive::workspace_removed`, and `mxv repair NAME` moves it aside. A
`retired` archive is still finished by `mxv archive -w NAME`. An archive
record that an older mxv wrote, at version 2, has no `retired` state, so it
counts as retired when no workspace of its name is the one it archives.
`mxv remove --archived` refuses with `mxv::archive::unfinished` until an
archive is `archived`.

When the current directory was inside the workspace, the last line of the
result names a directory to change to.

### Restoring

`mxv restore NAME` rebuilds each checkout at its pinned commit on its recorded
branch, writes the manifest and the extra files back, keeps each recorded host
port that is still free and replaces any other, says which ports changed, and
deletes the archive and its references. It starts no unit; `mxv up` does.
A restore that fails deletes what it made, except a kept reference that another
workspace or archive can count on, and keeps the archive.

A clone tracks the remote branch that it tracked when it was archived, and a
clone that tracked none comes back tracking none. A clone with no `origin`
comes back with no `origin`, from the commit that its mirror holds. A checkout
that had a detached `HEAD` comes back detached. A restore fetches nothing.
When a clone's mirror is gone or has lost its pins, the restore refuses with
`mxv::restore::mirror_missing`, and `mxv restore NAME --from-origin` fetches
origin into a new mirror and restores what origin holds. A fetch that fails
leaves no new mirror behind. An `ssh://` origin keeps its user name, and an
archive removes any password from an origin URL.

When a workspace already holds the name and no archive of it needs
restoring, the restore has nothing to do: it exits 0 and its state is
`unchanged`. When an earlier restore stopped after it rebuilt the workspace
and before it deleted the archive, a second restore asks and then deletes
that archive with its pins, which `stale_pins` names. `mxv archive -w` of a
name that only a finished archive holds, and `mxv remove` of a name that no
workspace has, or with `--archived` no archive, also exit 0 with the state
`unchanged`.

A restore writes a mark into the archive's record, in the field `restoring`,
before each step that creates something: the workspace's directory, a clone or
a worktree's branch, a kept reference in a worktree's repository, and the
files of the workspace's directory. When a restore dies, the archive stays
whole and keeps the mark, and `mxv list` names `mxv repair NAME`. The next
`mxv restore NAME` deletes what the mark lists and restores again, and
`mxv repair NAME` deletes it without restoring and reports the state `undone`
with the directory, when it deleted one. `mxv remove --archived NAME` deletes
what the mark lists before it deletes the archive. Its question, its dry run
and its result name the directory and each branch that the stopped restore
created for a worktree, and the JSON result gives them as `directory`, which
is `removed`, and `branches_deleted`. A branch that moved after the stopped
restore stays and is not named. A kept reference below `refs/mxv/kept/` also
stays while another workspace or archive has a worktree of the repository, or
while mxv cannot read one of their records, because it can be the only thing
that keeps a commit of theirs. Once the undo has finished, mxv does not delete
it later. `git for-each-ref refs/mxv/kept/` lists such references; delete one
with `git update-ref -d` only when nothing needs its commit any more. A
restore, a repair or a removal that cannot delete something the mark lists
fails and keeps the mark, so the next one tries again. When the archive holds a
mark, the question and the dry run of `mxv restore` say what the run first
deletes of the stopped restore. They name the directory, and so does the
result, which gives it as `directory_deleted` in JSON. A restore that deletes
the directory and then fails says in its error that it deleted it, and the JSON
error gives it as the field `directory_deleted`. Files that you changed in that
directory, and commits that you made there in a clone or on a detached `HEAD`
of a worktree, go with it. mxv deletes a directory at the workspace's path,
with everything in it, only when the mark says the restore made it and the mark
accounts for every entry in it. The mark accounts for each checkout folder that
the restore started, with everything inside it, and for `AGENTS.md`,
`mxv.toml`, `.deadband-workspace` and the archive's root files once the restore
marked them as written. When the directory holds any other entry, such as a
file that you put there after the restore stopped, `mxv repair`, `mxv restore`
and `mxv remove --archived` delete nothing, keep the mark and fail with
`mxv::restore::stopped_holds_other_files`, which names each such entry. Move or
delete those entries and run the command again. When you moved the directory
away and left a symbolic link at its path, `mxv repair` and `mxv remove
--archived` fail with the same code and delete nothing through the link, and
`mxv restore` fails with `mxv::restore::name_taken`. When the mark was written
before the restore made the directory, only an empty directory at the path is
deleted. A directory that you made refuses the restore with
`mxv::restore::name_taken` and stays as it is.

A restore refuses, and builds nothing, with these codes:

| Code | Cause |
| --- | --- |
| `mxv::restore::not_found` | No archive and no workspace has the name, or for `mxv clean --expire NAME`, no archive has it. |
| `mxv::restore::name_taken` | A workspace of another stable id holds the name, a workspace of the archive's stable id has lost its directory or a checkout's directory, or something exists at the recorded path. |
| `mxv::restore::changed` | The records of the name changed after mxv asked to restore the archive or to delete the archive that an earlier restore left, or a restore that stopped after the question left a directory that the question did not name, so mxv built and deleted nothing. `mxv restore NAME --dry-run` shows the records as they now stand. |
| `mxv::restore::branch_moved` | A worktree's branch points at another commit than the archive pinned. Give the branch another name, which keeps its commits, and restore again. |
| `mxv::restore::commit_missing` | No repository that mxv can read holds the pinned commit. |
| `mxv::restore::unfinished` | The archive stopped partway. `mxv archive -w NAME` finishes it, or `mxv repair NAME` moves it aside or finishes it under a dated name, as the next step says. When the archive stopped before it deleted a checkout, the repair abandons it and deletes its pins and files, so a person runs it after its dry run. |
| `mxv::restore::root_file_changed` | A file of the archive differs from its recorded digest. |
| `mxv::restore::ignored_damaged` | The archive's copy of an ignored file, such as `app/.env`, is missing or differs from its recorded digest. Put the archive's tar back, or `mxv restore NAME --force` restores the workspace without those files and lists them as lost. |
| `mxv::restore::ignored_taken` | The rebuilt workspace already holds something at the path of an ignored file. Find what wrote those paths, then restore again. |
| `mxv::restore::mirror_missing` | A clone's mirror is gone or has lost its pins, and the result lists what only the mirror held. Put the mirror back, or `mxv restore NAME --from-origin` fetches origin and restores only what origin holds, and `mxv remove --archived NAME` deletes the archive. |
| `mxv::restore::host_hook_missing` | The archive holds files that another program's archive hook kept, and mxv cannot check them. Restore it with the program that the result names as `owner`. |
| `mxv::workspace::other_host` | Another program created the workspace or archive under its own host profile, which the result names as `owner`. mxv changes nothing, and that program restores, archives or removes it. |
| `mxv::restore::stopped_holds_other_files` | A restore of the name stopped after it made the workspace's directory, and the directory holds entries that the restore's mark does not account for. mxv deleted nothing and kept the mark. `mxv repair NAME` and `mxv remove --archived NAME` fail with the same code, and also when a symbolic link is at the directory's path. Move or delete the listed entries or the link and run the command again. |

## Archiving merged workspaces

`mxv sweep` archives each workspace whose change has merged and reports the
disk space that this freed. The archive is the one that `mxv archive
--delete-volumes` makes, so `mxv restore NAME` can rebuild the workspace from
the commits it kept. A sweep that is not a dry run asks before it archives,
unless `--yes` is given. `mxv sweep --dry-run` lists what it would archive.

A workspace counts as merged when all of these hold:

- It is live, no checkout has uncommitted changes or a stash, and no
  checkout is on a detached `HEAD`.
- At least one checkout holds a commit of its own, so a workspace that
  nobody has worked in is not swept.
- Each checkout that holds a commit of its own has a merged branch. A branch
  is merged after `git fetch` of origin when its commits are all in the branch
  that the checkout started from and origin's branch of the same name holds
  the checkout's `HEAD`. mxv compares with the commits that origin reports
  during that fetch. A git before 2.41 makes no such report, and mxv then compares
  with the checkout's remote-tracking branches. A branch is also merged when `gh pr list --state
  merged --base <base>` shows a pull request of that branch, merged into the
  branch that the checkout started from, whose head is the checkout's `HEAD`,
  which is how a squash merge appears. mxv runs that `gh` in the checkout,
  taken from the first absolute directory of `PATH` that holds one, with
  `PATH` reduced to its absolute directories, so a checkout's own `bin/gh`
  never runs. A branch that nobody pushed to origin
  and that only moved along its base, such as after `git pull`, is not
  merged.

A failed fetch or a `gh` that is not signed in keeps the workspace, and so does a
fetch of origin that does not bring the branch that a checkout started from. Every
workspace that the sweep keeps has a row with the reason. The sweep refuses what
`mxv archive` refuses, such as a workspace that a shell or editor works in.
The sweep deletes browser-test output, as `mxv archive --yes` does. The
`freed` column is the size of the workspace directory before the archive
deleted it. The archive keeps the ignored files in a tar outside the directory,
so the disk frees a little less.

`mxv new --board-mount BOARD:PATH` records that the workspace belongs to the
board mount PATH in the board at the directory BOARD, and repeating the flag or
separating the values with commas records several. After the sweep archives
the workspace it runs `board -C BOARD mount update PATH` for each one. A
failed update does not undo the archive. It prints a warning that names the
command to run again, and the row's `mount_failures` lists the mounts.

The sweep decides up to four workspaces at the same time, and the others wait
until one of these is decided. Workspaces of git worktrees, which an older mxv
made, are decided one after another, because two of them can share a repository.
The archives follow one at a time, once every workspace is decided. `mxv clean`
decides in the same way which workspaces have merged.

`mxv new` runs the same sweep first, without a question, so a person who starts
the next task frees the last one's disk. `mxv new --no-sweep` skips it, and a
sweep that fails only warns, so it never stops a new workspace. `mxv new
--dry-run` makes the same decisions, with the same `git fetch` in each checkout
that holds commits of its own, and archives nothing. It names on standard error
each workspace that the run would archive, with the space that this frees, and
says how many workspaces it had no time to check.

The sweep before `mxv new` keeps the workspace whose name `mxv new` was given,
so `mxv new` refuses a name that a workspace holds, as it does without the
sweep. That sweep starts no new decision 45 seconds after it began. Each
workspace that it has not reached by then stays, with the reason that mxv ran
out of time to check it, and a later `mxv sweep` decides it. A decision that
has started runs to the end, which the fetch's deadline of 120 seconds for
each checkout and the 30-second deadline of `gh` bound.

The sweep decides every workspace before the first archive, so a workspace can
change between its decision and its archive. The archive contacts neither origin
nor GitHub again. Under the workspace's lock, it compares each checkout with
the branch and commit that it had checked out when the decision began, and looks
for uncommitted changes and stashes. It does so before it stops the units, and
again right before it deletes the checkouts. The archives of merged workspaces
by `mxv new` and `mxv clean` compare in the same way. Each row reports what the
archive did:

- A workspace that changed since its decision began stays, and the row's reason
  says what changed. When a unit changed it while the archive
  stopped the units, they stay stopped, and the reason names them. A new branch
  that is not checked out, a new tag and an ignored file outside the disposable
  directories do not keep the workspace. The archive holds them, and
  `mxv restore NAME` brings them back, except browser-test output that an
  `mxv.toml` declares, which the sweep deletes.
- A change made while the archive already deletes the checkouts goes into the
  archive's work-in-progress commits, or ends the archive. The row's
  `uncommitted` lists the checkouts that hold such work, the sweep prints a
  warning, and `mxv restore NAME` puts the work back uncommitted.
- The row's `warnings` lists what the archive could not read or finish, and
  the sweep prints each one.
- A workspace that another run archived first has the state
  `already_archived`, and the sweep counts no freed space for it.
- An archive that fails while the workspace's directory exists keeps the
  workspace, and the row's reason names the failure.
- An archive that fails after it deleted the workspace's directory counts as
  archived. The sweep still updates the board mounts, and the row's reason
  names the failure. The next step, `mxv archive --workspace NAME`, finishes
  the archive.

The sweep prints at most ten such steps, and when more archives failed, a last
step gives `mxv list --archived --all`. `--json` holds the steps in `next`. A
workspace that the sweep archived needs nothing more, so it has no step, and
the line about it names the `mxv restore NAME` that brings it back.

A kill or a failed write leaves these states, and each has a recovery:

- When mxv is killed before an archive starts, the workspace stays live, and
  the next sweep decides it again.
- When mxv is killed during an archive, the archive's own recovery applies:
  `mxv archive -w NAME` carries it on, and `mxv repair NAME` abandons it, as
  the repair table above says.
- When mxv is killed between the archive and the board mount update, the
  archive stands and the mount keeps its old commit. Run `board -C BOARD
  mount update PATH` by hand.
- When `mxv new` is killed after it creates the workspace and before it
  records the board mounts, or when that write fails, the workspace exists
  with no board mounts. `mxv new` reports a failed write. A later sweep
  archives the workspace without updating a mount, so run `board -C BOARD
  mount update PATH` by hand after the change merges.

## Disk space

Build output, such as Rust's `target/` and Node's `node_modules/`, takes
most of a workspace's disk. mxv measures it, deletes it from idle
workspaces, and lets a new workspace share `node_modules/` with its
repository.

### Sizes

`mxv show` prints each workspace's `size`, the bytes its directory takes on
disk, and `disposable`, the bytes its disposable paths take. `--long` and
`--full` add `disposable_paths`, each disposable path with its checkout, its
size and its `source`: `built_in` for a built-in name, `config` for a glob
of the config file, or `manifest` for a glob of the repository's own
`mxv.toml` and nothing else. They also add `kept_paths`, each path that
the disposable set matches and that mxv keeps, with the reason. A size counts the blocks the file system
allocated, so a sparse file counts only what it holds. A file with several
hard links counts once, and mxv never follows a symbolic link. A
copy-on-write clone counts in full, although it shares its blocks with its
source until either changes, so the sizes of the workspaces can add up to
more than the disk holds.

`mxv list` prints the sizes only with `--sizes`. Measuring reads the
metadata of every file of a workspace, which takes seconds for a checkout
with a large `node_modules/` or `target/`, and `list` must stay fast for the
completions and scripts that call it. `--sizes` measures only the
workspaces on the page that `--limit` prints. A workspace that mxv cannot
measure, such as one whose checkout git no longer knows, keeps its row
with the failure in `problem`, and the other rows are still measured.
`show` always measures, because it prints one workspace at a time.

### Disposable paths

The disposable set is the built-in directories that
[Removing a workspace](#removing-a-workspace) names, together with the globs
that the repository's `mxv.toml` and the config file declare in
`disposable`. The globs from both add to the built-in set, and a glob from
either applies to every checkout of that repository. A path is disposable
only while `git status` reports it as ignored and a glob matches it, so a
tracked file is never disposable. A directory that holds a nested
repository at any depth, an entry named `.git` in any case or a directory
that holds `HEAD`, `objects/` and `refs/`, is never disposable, because it
may hold commits that exist nowhere else.

Browser-test output is not in the disposable set, so `clean`, `reclaim` and
`remove` do not delete it for its name. Only an archive does, as
[Archiving a workspace](#archiving-a-workspace) describes.

mxv also keeps a directory that it cannot check in full. A disposable
directory that is itself the mount point of another file system, or that
holds one, such as a disk image mounted at or below `target/`, is kept, and
its reason names the mount point. mxv compares each directory with the
checkout's root. On macOS it compares the device numbers. On Linux it also
compares the mount IDs that `statx` reports, so a bind mount of a directory
on the same file system counts as another mount, and on a kernel older
than 5.8, which reports no mount ID, the device numbers alone decide. A directory
with an entry that mxv cannot read is kept, because mxv cannot tell whether
the entry holds a repository. A directory more than 100 levels deep below
the disposable path is kept, and its reason names the level where the check
stopped. The check opens each directory by file descriptor relative to its
parent, so it reads a tree whose paths are longer than the system's path
limit, and it holds at most one open descriptor for each level.

A glob is a path relative to the repository's root, written as `git status`
prints it:

- A glob that ends with `/`, such as `coverage/`, matches only a directory.
- A glob with no other `/`, such as `coverage/` or `*.log`, matches that
  name at any depth. Any other glob, such as `web/test-results/`, starts at
  the repository's root.
- `*` matches any characters inside one path component, `?` matches one
  character, and a component that is `**` matches any number of components.

A glob matches a whole path that `git status` reports, and never a path
below it. git reports an ignored directory as one path only when it holds
no tracked file. Inside a directory that holds tracked files, git reports
each ignored file on its own, so a glob that matches files, such as
`*.log`, matches ignored files there too.

A repository is shared, and its `mxv.toml` can change with a pull, so mxv
does not let it widen what `clean` and `remove` delete. Each glob in
`mxv.toml` must end with `/` and have a literal last name, without `*` or
`?`, such as `web/test-results/` or `**/coverage/`. A glob such as `*`,
`**/*`, `*/` or `.env` fails with `mxv::manifest::invalid` and its line.
Only the person's own config file may declare a glob that names files, such
as `*.log`, or a wildcard in the last name. A literal directory name in
`mxv.toml` can still name a directory that holds data, such as `data/`, so
mxv marks each path that only the manifest makes disposable. `show` gives
it the source `manifest`, the prompts of `clean` and `remove` name it and
say that it comes from the repository's `mxv.toml`, `remove --yes`
refuses it without `--force`, and `clean --yes` keeps it without `--disposable`
and lists it in `skipped`, and `reclaim --need disk` keeps it without
`--disposable`. The reason of a kept path names the dry run that lists it, and
leaves the command that deletes it to a person. Any glob that is empty, starts
with `/`, holds a `..`, `.` or empty component, or names `.git` in any
case, as in `**/.git/`, fails, with
`mxv::manifest::invalid` in `mxv.toml` or `mxv::config::invalid` in the
config file, and the failure names the glob's line.

When a repository's `mxv.toml` is invalid, `show`, `clean` and `remove` use
the built-in set and the config file's globs for that checkout, and print
why in `warnings`.

### The spring clean

`mxv clean --all` runs three passes, in this order:

1. The repair pass finishes each archive that stopped partway, as
   `mxv archive -w NAME` finishes it, and deletes the derived state that
   `mxv repair --orphans` deletes without data loss: the run files of a name
   that no workspace has, and phase's run record and logs of a workspace id
   that no record holds. It leaves the service data of removed workspaces,
   archives moved aside and the broken records that `mxv list` names
   `mxv repair NAME` for. The note after the rows names the space that
   `mxv repair --orphans --dry-run` lists, and the broken records, whose next
   steps `mxv list` and `mxv list --archived` give.
2. The disposable pass deletes the disposable paths of idle workspaces, as
   [Cleaning idle workspaces](#cleaning-idle-workspaces) describes.
3. The archive pass archives each merged workspace as `mxv sweep` archives
   it, deleting its docker volumes and updating its board mounts. Then it
   archives each workspace that has been idle for longer than the config
   file's `archive_idle`, which is 14 days by default, as `mxv archive`
   archives it by default, keeping its docker volumes. It deletes browser-test
   output as `mxv archive --yes` does. `archive_idle = "0"`
   turns the idle half off. A pinned workspace is never archived. An idle
   workspace is checked again just before its archive, and the archive
   checks under the workspace's lock that no process outside phase works in
   it. A workspace that the archive pass archives skips the disposable pass,
   because the archive deletes its disposable paths. A workspace whose
   archive refuses stays and gets the disposable pass, and its row's
   `reason` names the refusal and `mxv archive --workspace NAME --dry-run`,
   which says what an archive of it does or what stops it.

`mxv clean <workspace>...` runs the disposable and archive passes for the
named workspaces, and `mxv clean --over-limit` runs only the disposable
pass. The run plans every pass and asks one question before it changes
anything, and `--yes` answers it; archiving is reversible with
`mxv restore NAME`, so `--yes` allows it. None of these commands deletes an
archive. When archives are older than the config file's `retain`,
`mxv clean --all` prints a last line that counts those that
`mxv clean --expire` would delete. A dry run prints every pass's rows,
`would_finish`, `would_clean` and `would_archive`, and deletes and archives
nothing. Its merged check still runs `git fetch` of origin, which updates each
checkout's remote-tracking branches. The rows come in the order of the passes,
and the kept workspaces last. This dry run leaves out the columns
`disposable`, `modified` and `warnings`:

```
$ mxv clean --all --dry-run
NAME          STATE          FREED    REASON
old-api       would_finish   0 B      the archive stopped before it finished; `mxv archive --workspace old-api` finishes it
reading-list  would_clean    2.7 GiB
fix-login     would_archive  1.4 GiB  its branch merged into main; volumes are deleted, as mxv sweep does
triage        would_archive  1.1 GiB  idle for 21d, longer than archive_idle (2w); volumes are kept
pinned-one    kept           0 B      it is pinned, so mxv clean never archives it
```

A script that ran `mxv clean --all --yes` before this pass existed now
archives idle and merged workspaces too. `archive_idle = "0"` keeps idle
workspaces, `mxv pin -w NAME` keeps one workspace, and `mxv clean
--over-limit --yes` deletes only disposable paths.

### The expiry of archives

`mxv clean --expire` deletes each finished archive older than the config file's
`retain`, for good. `retain` is 30 days unless the file sets it, and
`retain = "0"` turns the expiry off. The command runs no other pass, and no other
command deletes an archive by its age.

`mxv clean --expire NAME...` considers only the archives of those names, so an
archive that expired since you looked stays. A name is no way round a check: a
named archive that is not older than `retain`, or that something below keeps, has
a `kept` row that says why. A name that no archive has fails with
`mxv::restore::not_found`, and the others go on.

An archive goes as `mxv remove --archived NAME --delete-volumes` deletes it: its
record, its pins, its private tar of ignored files, the workspace's docker
volumes and service data, and the secrets that mxv saved for it. `mxv restore`
cannot bring it back. One question names every archive with its age, and below it
each docker volume, the service data when there is some, and each ignored file
that goes; of more than ten ignored files of an archive it names five and counts
the others:

```
Archived more than 30 days ago, to be deleted for good:

  spike, archived 34 days ago
    docker volume "phase-2b91.data"
    service data, such as its local databases
    ignored file "app/.env"

Secrets saved for these workspaces in the login Keychain are deleted too. `mxv restore` cannot bring them back.

Delete 1 archive? [y/N]
```

mxv reads no Keychain before it deletes, so it cannot say beforehand whether an
archive has saved secrets; afterwards the result counts those that it deleted.
`--yes` answers the question. With it, and with `--dry-run`, which deletes
nothing, mxv prints a line for each archive and the same things below it. The
rows are `deleted` or `would_delete`, with the bytes that the archive's files and
service data take, and `kept` with the reason. The size of a docker volume is not
counted.

An archive never expires while it holds work found nowhere else:

- a commit that no branch or tag of origin reaches: of `HEAD`, of another
  branch, of a tag, of a `refs/worktree/` reference, or one that only a reflog or
  another reference held;
- a commit that origin did not hold when the workspace was archived;
- a tag that names something other than a commit, such as an annotated tag, and
  that origin does not have;
- uncommitted work or a stash;
- loose files that lay in the workspace's folder beside the checkouts;
- the workspace's own `mxv.toml`, because a person may have edited it.

An archive also stays when a live workspace or another archive has its stable
id, and so uses its docker volumes and service data; when a restore or a move of
it stopped, which `mxv repair` finishes; and when mxv cannot read a record or a
mirror that it needs to decide. Its row says why. mxv checks all of this again
under the archive's lock just before it deletes anything, and an archive that
changed after the question stays.

mxv contacts no remote for the decision. It asks the repository's mirror, which
is mxv's own copy of origin and holds origin's branches and tags as of its last
fetch; `mxv new` fetches it, and `mxv sweep` does not. An archive of a branch
that merged therefore stays until the mirror has fetched the merge. Its row says
that mxv's own copy of origin does not hold the commits, so the archive can hold
the last copy. The row says the same when origin has lost the commits, and when
the mirror shows them only under heads or tags whose names, or the folders in
them, differ only in letter case or in their Unicode form, such as `Fix` and
`fix`, because such names hold nothing for the expiry. Some
pushed work keeps the words `exists only on this machine`: a tag, a branch that
was not checked out, the work of an archive of worktrees, and a commit that the
clone did not know to be pushed. A branch that was squashed into another commit
and then deleted on origin leaves its commits only in the archive, which then
never expires. In the other direction, commits that origin lost after the
mirror's last fetch still count as held by origin, so their last copy can go
with the archive. Origin loses them when somebody deletes a branch without a
merge, and when somebody force-pushes one, such as after a rebase.

An archive of worktrees is compared with the remote-tracking branches of `origin`
in your repository. A `git fetch` without `--prune` never removes a deleted branch
from them, so such a branch counts as held until something prunes it. They can
also name commits that origin never had: when `remote.origin.pushurl` sends your
pushes to another repository, or when `origin` was pointed at another URL later.

The name of a local branch, or of a tag that names a commit directly, goes with
the archive when origin holds the commit.

The age comes from the machine's clock. An archive whose time lies ahead of the
clock does not expire, and a clock that is set ahead makes archives expire
early, so read the ages in the question.

`mxv list --archived` shows the date in UTC from which an archive expires in
`EXPIRES`, or `never` and the reason. When mxv cannot read the config file, it
lists the archives without that date and a note names the failure.

### Cleaning idle workspaces

The disposable pass of `mxv clean <workspace>...` deletes the disposable
paths of the named workspaces that are idle, and `mxv clean --all` does so
for every workspace. It deletes nothing else. A workspace is idle when none of its units
run, no other process has its working directory inside the
workspace, and no file or directory of its checkouts outside the
disposable paths and `.git` has changed for the idle age. mxv sees only
the processes whose working directory it can read, which are the person's
own. A running `cargo build` keeps its workspace, and so does a shell or an
editor that someone left in the workspace's directory; the row's `reason`
names the process and its directory. mxv reads the
later of each entry's modification time and its status-change time
(`ctime`), which no tool can set back, so a file whose modification time a
tool restored still counts as changed. A directory's times change when an
entry in it is created, renamed or deleted, so a deleted file counts as a
change. A commit, a staged change and a checkout of another branch count
too. A time later than the current time makes the workspace busy, because
mxv cannot tell how long it has been idle. The idle age is `--idle`, such
as `--idle 3d`, or else the config file's `clean_idle`, or else 7 days. An
age is a whole number followed by `w`, `d`, `h`, `m` or `s`. Measuring a
workspace changes none of its times, because mxv runs `git status` with
`--no-optional-locks`, which keeps git from rewriting the index.

`clean` prints a row for each workspace it considered: `cleaned` with the
bytes it freed in `freed`, `archived` with the bytes that its directory took,
or `kept` with the reason in `reason`, such as a running process or a recent
change. Each archive that the repair pass finished has a row of its own,
`finished`. A dry run prints `would_clean`, and deletes and archives nothing.
Its merged check still runs `git fetch` of origin, which updates each
checkout's remote-tracking branches. `skipped` lists each matched path that
the run kept, such as a directory that holds a `.git` entry, and `reason`
names them too. A workspace whose every disposable path was kept has the state
`kept`, and its `reason` names the kept paths and why. The note after the rows
gives the total freed. `clean` asks before it deletes, and `--yes` answers for
a script. With `--yes`, `clean` keeps each path that only the repository's
`mxv.toml` declares disposable, because no person confirmed it, and
`--disposable` deletes those paths too. `--over-limit --yes` keeps them in the
same way, so they do not count toward the bytes that the run frees.

Before it deletes anything in a workspace, `clean` takes the workspace's
lock, which `mxv up` and `mxv down` also take, so neither runs while mxv
deletes. It then measures the workspace again and checks that no unit
runs, no other process works in the workspace and nothing
changed within the idle age. A workspace that became busy keeps every path.
A build that someone starts outside mxv after the check is neither blocked
nor detected. For each path, it checks again that git reports the path as
ignored, that the repository tracks no file in it, that it holds no `.git`
entry and that it is not a symbolic link. A path that fails a check stays
and is listed in `skipped`. When another mxv command holds the lock for more
than 5 seconds, the workspace is kept with that reason.

`clean` deletes by file descriptor, as Rust's `std::fs::remove_dir_all`
does. It opens the checkout's root once, then opens each component of the
path, such as `web` and then `node_modules` for `web/node_modules/`,
relative to the one before it with `O_NOFOLLOW`. Below the path, it opens
each directory relative to its parent in the same way and deletes the
directory's entries relative to it. A component that another process swaps
for a symbolic link before or during the deletion is never followed:
`clean` deletes the link or fails on it, and touches nothing outside the
checkout. The deletion also refuses a directory on another file system or mount and
a directory more than 100 levels below the path, and fails the path with
`mxv::file::unwritable` while it deletes the path's other entries.

A workspace that mxv cannot find, read or measure fails alone, the other
workspaces are still cleaned, and `clean` exits with 1. When a path cannot
be deleted in full, such as a directory without write permission, `clean`
goes on with the path's other entries and with the workspace's other paths.
The workspace then fails with `mxv::file::unwritable`, whose `path` names
the first entry that could not be deleted, and whose next step names the
directory that needs write permission, `deleted` lists the paths that
were deleted, and `freed` gives the bytes freed.

`freed` is measured, from each path's size before and after its deletion.
A file whose other hard link lies outside the deleted directory frees
nothing, so a `node_modules/` that a package manager filled with hard links
to its shared store frees little space, and `freed` says so. A dry run
reports the paths' sizes, which can be more than a run frees.

`mxv clean --over-limit` reads `max_disposable` from the config file, a
size such as `"50GiB"` or `"40GB"`. It adds up the disposable bytes of every
workspace, and when the total exceeds the limit, it cleans idle workspaces,
the one unchanged longest first, until the total is within the limit. The
reason of each idle workspace it keeps says whether the total was within
the limit or whether cleaning the workspaces unchanged longer brought it
there. When the config file sets no `max_disposable`, it fails with
`mxv::config::no_limit`. `--over-limit` is meant for a cron job or a git
hook, such as this daily crontab line:

```sh
17 3 * * * mxv clean --over-limit --yes
```

`clean` measures every workspace it considers, up to four at the same time, and
measures each workspace it cleans a second time right before it deletes there,
one workspace after another. When the limit of open files, which `ulimit -n`
prints, is below 456, it measures fewer at the same time, such as two below a
limit of 256. A measurement that still runs out of open files fails, and that
workspace's row says so.

### Freeing memory

`mxv reclaim --need memory=<SIZE>` stops idle workspaces until the memory
they held covers the need. A load manager runs it when the machine runs
short of memory; nothing runs it in the background. A size takes the units
of `max_disposable`, and also `K`, `M`, `G` and `T`, which count in powers
of 1024, such as `memory=512M`.

A running workspace is idle when all of these hold:

- `mxv pin` has not pinned it.
- No process outside phase has its working directory inside the
  workspace's directory. A shell, an editor or an agent that works in the
  workspace keeps it running. The processes that phase runs for the
  workspace, their keepers and their descendants do not count, and neither
  does the `mxv reclaim` process itself.
- No file, commit or staged change of its checkouts changed within the idle
  age, as `mxv clean` measures it.
- No mxv command named the workspace within the idle age. `up`, `down`,
  `restart`, `status`, `logs`, `exec`, `ports reset`, `show`, `cd`, `add`,
  `pin` and `unpin` record the time in the file `.touched` of the
  workspace's run directory. `exec` and `logs --follow` record it again
  every 5 minutes while they run. `clean` and `reclaim` do not record it.

The idle age is `--idle`, or else the config file's `stop_idle`, or else 2
hours. `--idle` refuses an age under 10 minutes, so a workspace that a
person left for a few minutes is never stopped; `stop_idle` can set a
shorter age, for tests. A workspace whose units all
stopped is not considered. mxv reads `.touched` first, and skips reading
the checkouts' files of a workspace that an mxv command named within the
idle age.

mxv measures idle time on the wall clock. Time that the machine spends
asleep counts as idle time, so a workspace can be idle as soon as the
machine wakes. When the clock moves back, a workspace whose recorded
times now lie ahead of the clock counts as in use until the clock passes
them.

mxv measures the resident memory of each idle workspace: the resident
bytes of the processes that phase runs for it, from the process table, and
of its containers, from `docker stats`. On Linux both count towards the
need. On macOS containers run in Docker Desktop's virtual machine, which
keeps the memory that stopped containers free for a while, so mxv reports
their memory in the `containers` column and leaves it out of `freed`. It stops the idle workspaces that
were active least recently first, one by one, until the bytes of those it
stopped cover the need, or until none is left. A workspace whose memory
mxv cannot measure frees nothing and is never stopped. Each stop is the
stop of `mxv down`, made while mxv holds the workspace's lock. Under the
lock, just before it stops a workspace, mxv checks again: it reads the
record, the process table and the checkouts' last change again, and keeps
the workspace when it became pinned, an mxv command named it, a process
outside phase started working in it, its checkouts changed, or its
processes stopped since mxv measured it.

mxv marks each workspace that it stops with the units
that ran, before it stops them, so a stop that fails leaves the mark. `mxv status` reports the mark in `reclaimed` and gives `mxv up` as the
next step, and `mxv up` without names starts those units again and removes the
mark.
`mxv up` with names, `mxv restart` and `mxv down` remove only the names
that they start or stop, or the whole mark when they name none.
`mxv down` removes it too. `--dry-run` reports the choice and stops
nothing.

`reclaim` prints a row for each workspace: `stopped`, or `would_stop` on a
dry run, with the bytes in `freed` and why the workspace counts as idle in
`reason`, or `kept` with the reason it kept the workspace. The note after
the rows gives the total freed and the need. `--json` prints the rows in
the document `mxv/reclaim/v1`. A workspace that mxv cannot read or measure
fails alone, the other workspaces are still considered, and `reclaim`
exits with 1.

`mxv reclaim --need disk=<SIZE>` runs the passes of `mxv clean --all` and
stops after the pass that meets the need. The repair pass comes first. Then
it deletes the disposable paths of idle workspaces as
`mxv clean --over-limit --yes` does, the workspace unchanged longest first,
until the bytes it frees cover the need, and then it archives the
workspaces idle for longer than `archive_idle`, unchanged longest first,
keeping their docker volumes. Its archives keep browser-test output, because no
person confirms the run, but for what a glob of your config file or of a trusted
workspace manifest declares. It skips the merged check, which fetches
origin and asks `gh`, so a load manager gets its answer without waiting on
the network. It uses `clean`'s
idle rule, including its check for processes that work in the workspace,
and idle age, and keeps each path that only a repository's own
`mxv.toml` declares disposable, because no person confirms it. The row's
`reason` names each kept path, `mxv clean NAME --dry-run --long`, which lists
those paths too, and for a person `mxv clean NAME`, which names them again and
asks before it deletes them. Its rows read `finished`, `cleaned`, `archived`,
or on a dry run `would_finish`, `would_clean` or `would_archive`.

`mxv pin -w <workspace>` keeps `reclaim` from stopping a workspace, and
`mxv unpin -w <workspace>` lets it stop the workspace again. The pin and the
reclaim mark are the keys `pinned` and `reclaimed` of the workspace's
record. An older mxv that rewrites the record drops both keys.

### Cloning `node_modules/`

`mxv new` clones each ignored directory of the repository that a
`clone_on_new` glob matches into the new checkout, with a copy-on-write
clone. The clone shares its blocks with the repository's directory until
either copy of a file changes, so a new workspace starts with installed
packages and costs almost no disk at first. The config file's
`clone_on_new` replaces the default, `["node_modules/"]`, and the
repository's `mxv.toml` adds globs to it. `clone_on_new = []` in the config
file turns off the default. `--no-clone` clones nothing for one `new`.

Every `clone_on_new` glob, in the config file and in `mxv.toml`, must end
with `/` and have a literal last name, as the disposable globs of
`mxv.toml` must. mxv never clones `target/`, because a build of the
checkout's own sources writes it, and a glob that names `target` fails as
invalid. mxv clones only a directory that `git status` reports as ignored
as a whole, that is not a symbolic link, and whose place in the checkout is
empty. With `--long` or `--json`, `new` prints the cloned directories in
`cloned`.

A clone stays inside the checkout and out of its commits. mxv leaves a
directory out in these cases, and `clone_warning` names each one:

- A part of its path in the checkout is a symbolic link, a file or a
  submodule.
- git, with the rules of the new checkout, would offer a file of it to a
  commit. That is so on a branch without the ignore rule, and with
  `.secrets/*` beside `!.secrets/key`.
- The checkout ignores what is in the directory and not the directory itself,
  and the directory holds a `.gitignore`, which could change that.

The other directories are still cloned. A dry run has no checkout to ask, so
its `cloned` also lists such a directory.

A clone copies symbolic links as they are. An absolute link inside a
cloned `node_modules/`, such as one that a package manager wrote for a
package of the repository's own workspace, still points into the
repository's checkout. The new checkout reads that package from the
repository until the next install rewrites the link.

Cloning needs APFS on macOS. When the file system cannot clone, such as
HFS+ or a workspace root on another volume, `new` clones nothing, copies
nothing, and prints why in `clone_warning`. On Linux, `new` always prints
that warning for now. The workspace is created either way.

## Usage log

Each run of `mxv` appends one line to `usage.jsonl` in mxv's folder of the
state directory: `$XDG_STATE_HOME/mxv/usage.jsonl` when `XDG_STATE_HOME` is
set, and `~/.local/state/mxv/usage.jsonl` otherwise. A line holds the
command, the names of the flags it was given, the exit and failure codes,
how long the run took, how many bytes it printed, the program that ran mxv,
such as a coding agent, mxv's version, trace ids, and keyed hashes of the
session and of the whole argument list. It never holds an argument's value,
such as a workspace's name, a unit's name, a path or the words of a
command that `mxv run` or `mxv exec` runs, and it never holds a URL or an
error message. The folder and its
files are readable only by your account, and nothing uploads them. Past
10 MB, the next run keeps the newest 5 MB.

`mxv self usage`, `mxv self runs list`, `mxv self runs export` and `mxv
self figures list` read the log back.

`MXV_USAGE_LOG=off` turns the log off, and so does any non-empty value
other than `1`, `on`, `true` or `yes`, in any letter case. An empty value
leaves the log on. With the log off, mxv writes no line and creates no
folder.

## Environment

mxv depends on these variables, and `VARIABLES` in
`src/environment/variables.rs` holds the same catalog. mxv finds the base directories with etcetera's base
strategy, as crumbkit does, so an `XDG_*_HOME` variable that is unset, empty
or relative falls back to its default below the home directory.

| Variable | Purpose |
| --- | --- |
| `HOME` | The home directory. Each base directory defaults to a directory in it. When `HOME` is unset or empty, mxv reads the home directory from the user database. |
| `XDG_CONFIG_HOME` | The config directory, which holds `mxv/config.toml`. It defaults to `~/.config`. |
| `XDG_DATA_HOME` | The data directory, which holds the default workspace root `mxv/workspaces`. It defaults to `~/.local/share`. |
| `XDG_STATE_HOME` | The state directory, which holds the records in `mxv/workspaces`. It defaults to `~/.local/state`. |
| `MXV_ROOT` | The workspace root, an absolute path, which wins over the config file. A relative value fails with `mxv::environment::relative_root`. |

When mxv finds no home directory at all, a workspace command fails with
`mxv::environment::no_directory`. mxv passes its environment to git, with
`GIT_TERMINAL_PROMPT=0` so a fetch that needs a password fails instead of
waiting. mxv also sets `SSH_ASKPASS_REQUIRE=force` and `SSH_ASKPASS=false`,
so the ssh that git starts sends each question it would ask, such as a key's
passphrase or whether to trust a new host key, to the program `false`, which
refuses it, and ssh fails at once. The SSH command that you set in
`GIT_SSH_COMMAND`, `core.sshCommand` or `GIT_SSH` runs as you wrote it.
mxv's git commands in a workspace's clone, including the fetch of the
merged check of `mxv sweep` and `mxv sweep --dry-run`, follow the clone's
own `.git/config` and hooks, as every git command there does, with one
exception: when the clone's own config names a proxy (`remote.origin.proxy`,
`http.proxy` or `http.<url>.proxy`), or mxv cannot read that config, that
fetch uses the proxy that your own git config, such as `~/.gitconfig`,
names for origin, or else the proxy of the `https_proxy`, `http_proxy` or
`all_proxy` variable that git reads for origin. mxv chooses that proxy by
the URL that git fetches origin from, after your `url.<base>.insteadOf`
rewrites, and in a checkout that an older mxv made as a git worktree it
leaves a proxy in your own repository's `.git/config` in place. When mxv
can read neither the clone's config nor yours, or git fails to read a proxy
variable or to match origin's URL, the fetch does not run, and mxv says
that it could not read git's settings. An
`SSH_ASKPASS` program of your own does not run for mxv's git commands, and
mxv cannot answer a question about a passphrase or a question of an ssh
agent. Unlock the agent that ssh uses before you run `mxv new`, and answer
its prompt when it shows one. The `identityagent` line of `ssh -G <host>`
names that agent; without such a line, ssh uses the agent that
`SSH_AUTH_SOCK` names. An ssh older than OpenSSH 8.4 ignores
`SSH_ASKPASS_REQUIRE` and may still wait, until the fetch deadline of 120
seconds ends git with `mxv::git::timed_out`.
