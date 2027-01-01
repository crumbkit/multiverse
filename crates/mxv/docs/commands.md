# Commands of `mxv`

This reference is generated from the help of `mxv`. Edit the help in the tool's code, and not this file.

## `mxv`

Create, archive and restore task workspaces that span several git repositories

### Commands

- [`mxv new`](#mxv-new): Create a workspace with its own clone of each repository, on a new branch or an existing one
- [`mxv add`](#mxv-add): Add a clone of a repository to a workspace, on the workspace's branch or an existing one
- [`mxv list`](#mxv-list): List the workspaces
- [`mxv show`](#mxv-show): Show workspaces by name, in the order given
- [`mxv cd`](#mxv-cd): Print the directory of a workspace or of one of its checkouts
- [`mxv preflight`](#mxv-preflight): Check that each secret the manifest declares works, and list every sign-in that is needed
- [`mxv needs`](#mxv-needs): Print what each checkout needs from other repositories, and what it provides to them
- [`mxv definition`](#mxv-definition): Print the service definition of one checkout: what its repository needs, provides and runs
- [`mxv up`](#mxv-up): Build a workspace's units through deadband, then start them from its mxv.toml, in dependency order, and wait until each is ready
- [`mxv down`](#mxv-down): Stop a workspace's units with SIGTERM, then SIGKILL after 10 seconds
- [`mxv restart`](#mxv-restart): Build a workspace's units through deadband, then stop them and start them again
- [`mxv status`](#mxv-status): Report whether each unit of a workspace is running, exited or stopped
- [`mxv grant`](#mxv-grant): Grant, at one yes, the permissions and the secrets that the units of many workspaces' repositories wait for, or list them with --list
- [`mxv revoke`](#mxv-revoke): Remove the permission grant and the secret grant of each repository of the named workspaces
- [`mxv logs`](#mxv-logs): Print the last lines of a unit's log, and follow it with --follow
- [`mxv exec`](#mxv-exec): Run a one-off command in a workspace or in the context of a running unit, and exit with its exit code
- [`mxv run`](#mxv-run): Run a task of a workspace through deadband, or list its tasks
- [`mxv archive`](#mxv-archive): Archive a workspace, so restore can rebuild it at the same commits
- [`mxv restore`](#mxv-restore): Rebuild an archived workspace at its archived commits
- [`mxv repair`](#mxv-repair): Repair the broken records of one name that `mxv list` names `mxv repair NAME` for, or with --orphans list what no record names
- [`mxv remove`](#mxv-remove): Throw a workspace away: remove its clones with their branches, its directory and its record
- [`mxv clean`](#mxv-clean): Free disk: finish stopped archives, clean idle workspaces, archive merged and idle ones
- [`mxv sweep`](#mxv-sweep): Archive the workspaces whose change has merged, delete their build output and docker volumes, and report the disk space that this freed
- [`mxv reclaim`](#mxv-reclaim): Stop idle workspaces to free memory, or delete their build output and archive them to free disk, until the need is met
- [`mxv pin`](#mxv-pin): Keep mxv reclaim from stopping a workspace
- [`mxv unpin`](#mxv-unpin): Let mxv reclaim stop a workspace again while it is idle
- [`mxv ports`](#mxv-ports): Manage the host ports that a workspace holds
- [`mxv proxy`](#mxv-proxy): Serve the routes that workspaces declare at stable names
- [`mxv commands`](#mxv-commands): Explore mxv's commands
- [`mxv schemas`](#mxv-schemas): Explore the JSON documents that mxv prints
- [`mxv self`](#mxv-self): Review mxv's own use
- [`mxv skills`](#mxv-skills): Give agents mxv's skills
- [`mxv completion`](#mxv-completion): Set up mxv's completion in a shell

### Arguments

- `--json`: Print the result as a JSON document. The default prints text. Works after every subcommand.
- `--fields <FIELD>`: Print only these comma-separated fields, in this order. The default prints the compact columns. Takes more than one value. Works after every subcommand.
- `--long`: Add the long columns after the compact ones. The default prints only the compact columns. Works after every subcommand.
- `--full`: With --json, print every field of every row. The default prints only the fields of the columns. Works after every subcommand.
- `--no-input`: Fail instead of asking a question. Works after every subcommand.

## `mxv new`

Create a workspace with its own clone of each repository, on a new branch or an existing one.

Each --repo adds one clone, in the folder \<ROOT\>/\<NAME\>/\<FOLDER\>, where the folder is the repository's name or the one that an --as right after that --repo gives. Two folders with the same name, compared without case, are refused. A clone is on the new branch NAME, unless a --branch or --pr right after its --repo names an existing branch. Then the clone is on that branch and tracks it, so `git push` updates it. --pr asks the origin which branch is at the head of the pull request. It refuses a pull request from a fork, because a person's grant covers only the origin, unless its head is the tip of a branch of the origin. Then mxv starts on that branch, and a push updates it. With either flag, a dry run asks the origin for its branches and fetches nothing. The clone has a .git of its own, with no hooks, and its origin is the repository's origin, so nothing in it can change the repository or another workspace. It borrows the objects of a bare mirror of the origin in $XDG\_DATA\_HOME/mxv/mirrors, which mxv fetches first and never deletes. The clone's config sets maintenance.auto to false, so git starts no background maintenance in it that would make `mxv remove` see the workspace in use. The repository itself is only read, and its .git/info/exclude is copied into the clone.

Unless it has --no-sweep, the command first archives each merged workspace, which keeps its commits and uncommitted work and deletes its directory, its build output and its docker volumes with the data in them. It asks no question first. A dry run names each of these workspaces and archives none.

A --repo that names no directory may name an origin instead: a git URL, such as https://github.com/acme/dispatcher or git@github.com:acme/dispatcher.git, or the short form github.com/acme/dispatcher, which mxv fetches from the URL that its mirror records, or else from ssh://git@github.com/acme/dispatcher. mxv fetches the origin into its mirror, starts the clone from the origin's default branch, names the folder after the last part of the origin's path, and copies no ignored directories and no .git/info/exclude, because no repository on this machine holds them.

The flag --from takes the place of --repo. It checks out one repository, and then each origin that the `[workspace]` table of its committed mxv.toml lists, such as `repos = ["github.com/acme/auth"]`, in the folder that a --repo of the origin gets. mxv reads the table from the origin's default branch, or for a path from the default branch that the repository last recorded, so an edit counts once it is pushed, and `listed_by` names the commit. The table lists at most 32 origins, each in the short form or as an https or ssh URL, and gives them no trust. mxv fetches each from the URL that its mirror records, or else from the URL in the table, which it does not record. mxv does not follow the table of a listed repository. A dry run fetches the first repository into its mirror and asks no listed origin for anything, so `unchecked` names each one. The sweep before it still contacts the origins of existing workspaces, unless --no-sweep is given.

The workspace's directory is \<ROOT\>/\<NAME\>. The root is $MXV\_ROOT when it is set, or else the `root` that the config file $XDG\_CONFIG\_HOME/mxv/config.toml sets, such as `root = "~/work"`, or else $XDG\_DATA\_HOME/mxv/workspaces, which is \~/.local/share/mxv/workspaces when XDG\_DATA\_HOME is unset. The result names the root and where it came from. Each record keeps its workspace's own directory, so changing the root later moves no workspace.

New holds the workspace's lock from before it writes the record until it has copied the ignored directories, so `mxv remove` of the same name fails with mxv::workspace::busy meanwhile. A name that a workspace already holds fails with mxv::workspace::exists at once, without waiting for the lock, or with mxv::workspace::creating when an earlier mxv new left that workspace unfinished. A dry run takes no lock.

### Arguments

- `<NAME>`: The name of the workspace, its directory and each new branch. Required.
- `<REPO>`: Each repository, in place of a --repo: a directory in a git repository, an origin, or the last part of the origin of one repository that mxv has fetched, such as app for github.com/acme/app. mxv refuses a word that names no repository or several. The words need --no-sweep or --dry-run, so that they archive no merged workspace. Takes more than one value.
- `--repo <PATH|ORIGIN>`: A git repository, a directory in it, or an origin, as a URL or in the short form, such as github.com/acme/app. The command needs it, a REPO or --from. Repeat it or use commas. Takes more than one value.
- `--as <FOLDER>`: The folder of the --repo or REPO before it, by default the repository's name. It applies to a lone REPO wherever that stands. Takes more than one value.
- `--branch <BRANCH>`: Start on this branch of the origin of the --repo or REPO before it, instead of on a new branch. It applies to a lone REPO wherever that stands. Takes more than one value.
- `--pr <NUMBER>`: Start on the branch of the origin at the head of this pull request of the --repo or REPO before it. It applies to a lone REPO wherever that stands. A pull request from a fork is refused, unless its head is the tip of a branch of the origin. Then mxv starts on that branch, and a push updates it. Takes more than one value.
- `--from <PATH|ORIGIN>`: Check out the repository, then each repository that the `[workspace]` table of its `mxv.toml` lists, in the order listed
- `--no-clone`: Clone none of the repositories' ignored directories, such as node\_modules/, into the new checkouts
- `--manifest <FILE>`: Copy FILE into the new workspace as its workspace manifest, \<ROOT\>/\<NAME\>/mxv.toml, in place of a template. The copy keeps FILE's permission bits, and you can always read and write it
- `--board-mount <MOUNT>`: Update board mount BOARD:PATH when swept. Takes more than one value.
- `--no-sweep`: Archive no merged workspace first. Without the flag, the command archives each one and deletes its docker volumes, and a dry run only names them
- `--dry-run`: Report what the command would change, and change nothing

### Examples

Print the workspace that a checkout of the origin github.com/acme/app would get.

```sh
mxv new triage --repo github.com/acme/app --dry-run
```

### Columns

- `name`: The workspace's name, which is also the name of its directory.
- `branch`: The branch of the workspace's first checkout; `checkouts` gives the branch of each.
- `path`: The workspace's directory, which `mxv cd` prints. It comes from the workspace's record, so it stays where the workspace was created when the root changes later.
- `root`: The workspace root that the run used, in which `new` creates a workspace's directory.
- `root_source`: Where the root came from: `env` for `MXV_ROOT`, `config` for the config file's `root`, or `default` for `$XDG_DATA_HOME/mxv/workspaces`.
- `ports`: The host port that the workspace holds for each named port of its manifest, which the first `mxv up` allocates.
- `cloned`: Each ignored directory of the repository that `new` cloned into the checkout, or would clone on a dry run, with the checkout's name in front, such as `app: web/node_modules/`. A clone shares its disk with the repository's copy until a file in either changes.
- `clone_warning`: Why `new` cloned fewer directories than the globs name, such as a file system that cannot clone, or null. `new` never copies the directories in full.
- `manifest`: Which manifest the workspace's commands read: `workspace` for the workspace manifest above the checkout, `repository` for the checkout's own `mxv.toml`, `merged` for the files of a workspace with several checkouts, or `none` for a bare workspace.
- `manifest_from`: The file that `new` copied into the workspace manifest: the `--manifest` file, or the template whose `[template]` table lists the repository's origin, or null when it copied none.
- `listed_by`: The committed file whose `[workspace]` table lists the repositories after the first, as `<origin>@<commit>:mxv.toml` with the commit that mxv read, or null without the `--from` of `new`.
- `unchecked`: The origin of each repository that the table lists, on a dry run of `new --from`. mxv asked none of them for anything, so it has not checked that one exists or that it can be fetched, and `base` is empty in its entry of `checkouts`. Null on any other run.
- `origins`: The repository of each checkout that `new` got from a word that is no origin, with the checkout's name in front, such as `app: github.com/acme/app` for the word `app`: its origin, or its path when it has none. Null when there is no such word.
- `warnings`: The sentences, joined with `; `, for each template that `new` skipped because it cannot use it, and for each table of the copied manifest that mxv ignores although its name is close to one of mxv's own, for each mistake in it that mxv accepts, such as a `{port.<name>}` that a program receives as text, and the one of `add` when it left `AGENTS.md` as it is, so that the file does not list the new checkout, or null.

### Columns that `--long` adds

- `id`: The workspace's stable id: 32 lowercase hex digits that mxv mints when it creates the workspace and never changes. Null for a record that an mxv before stable ids wrote and no mxv has written since, and in a dry run of `new`, which mints no id.
- `kind`: How the workspace's checkouts are made: `clone` for a clone with a `.git` of its own, or `worktree` for a git worktree of the repository, which mxv made before clones.
- `manifest_path`: The path of the manifest that the workspace's commands read, or null when they read none. For a merged manifest, it is the workspace manifest when it exists, or else the first checkout's `mxv.toml`.
- `repositories`: The top-level directory of each repository that the workspace checks out.

Effects: additive, not idempotent, open-world.

Writes: applies all items or none.

Children: none. mxv prints each note on its own line on standard error.

## `mxv add`

Add a clone of a repository to a workspace, on the workspace's branch or an existing one.

The clone lives in \<ROOT\>/\<NAME\>/\<FOLDER\>, where the folder is the repository's name or the one that --as gives, and is made as `mxv new` makes each clone, so --repo may also name an origin, such as github.com/acme/dispatcher or a git URL. The workspace's record names it afterwards, and so does its AGENTS.md, in which mxv replaces only the text that it wrote and keeps yours. When mxv does not find its own text there exactly once, it leaves the file as it is and warns. A workspace with two or more checkouts merges each checkout's mxv.toml with the workspace manifest and puts the checkout's folder in front of each name that the checkout's mxv.toml declares, so adding a second repository renames the first repository's units and ports, such as `server` to `app-server`. The command therefore refuses while the workspace's units run, and moves the host ports that the workspace holds to the new names.

### Arguments

- `-w`, `--workspace <WORKSPACE>`: The workspace, which defaults to the one that holds the current directory
- `--repo <PATH|ORIGIN>`: A path in a git repository or an origin such as github.com/acme/web
- `--as <FOLDER>`: The checkout's folder, which defaults to the repository's name
- `--branch <BRANCH>`: Start on this branch of the origin of --repo, instead of on a new branch
- `--pr <NUMBER>`: Start on the branch of the origin at the head of this pull request of --repo

  A pull request from a fork is refused, unless its head is the tip of a branch of the origin. Then mxv starts on that branch, and a push updates it.
- `--no-clone`: Clone none of the repository's ignored directories, such as node\_modules/, into the new checkout
- `--manifest <FILE>`: Copy FILE into the workspace as its workspace manifest once it has the new checkout, with paths relative to the workspace's directory; a workspace of one checkout with a workspace manifest needs it

  The copy keeps FILE's permission bits, and you can always read and write it.
- `--needed`: Add each repository that a required need of the workspace's checkouts names and the workspace lacks, and follow the needs of each one added
- `--dry-run`: Report what the command would change, and change nothing

### Examples

Print the checkout that adding the origin github.com/acme/web to the workspace triage would make.

```sh
mxv add -w triage --repo github.com/acme/web --dry-run
```

### Columns

- `name`: The workspace's name, which is also the name of its directory.
- `branch`: The branch of the workspace's first checkout; `checkouts` gives the branch of each.
- `path`: The workspace's directory, which `mxv cd` prints. It comes from the workspace's record, so it stays where the workspace was created when the root changes later.
- `root`: The workspace root that the run used, in which `new` creates a workspace's directory.
- `root_source`: Where the root came from: `env` for `MXV_ROOT`, `config` for the config file's `root`, or `default` for `$XDG_DATA_HOME/mxv/workspaces`.
- `ports`: The host port that the workspace holds for each named port of its manifest, which the first `mxv up` allocates.
- `cloned`: Each ignored directory of the repository that `new` cloned into the checkout, or would clone on a dry run, with the checkout's name in front, such as `app: web/node_modules/`. A clone shares its disk with the repository's copy until a file in either changes.
- `clone_warning`: Why `new` cloned fewer directories than the globs name, such as a file system that cannot clone, or null. `new` never copies the directories in full.
- `manifest`: Which manifest the workspace's commands read: `workspace` for the workspace manifest above the checkout, `repository` for the checkout's own `mxv.toml`, `merged` for the files of a workspace with several checkouts, or `none` for a bare workspace.
- `manifest_from`: The file that `new` copied into the workspace manifest: the `--manifest` file, or the template whose `[template]` table lists the repository's origin, or null when it copied none.
- `listed_by`: The committed file whose `[workspace]` table lists the repositories after the first, as `<origin>@<commit>:mxv.toml` with the commit that mxv read, or null without the `--from` of `new`.
- `unchecked`: The origin of each repository that the table lists, on a dry run of `new --from`. mxv asked none of them for anything, so it has not checked that one exists or that it can be fetched, and `base` is empty in its entry of `checkouts`. Null on any other run.
- `origins`: The repository of each checkout that `new` got from a word that is no origin, with the checkout's name in front, such as `app: github.com/acme/app` for the word `app`: its origin, or its path when it has none. Null when there is no such word.
- `warnings`: The sentences, joined with `; `, for each template that `new` skipped because it cannot use it, and for each table of the copied manifest that mxv ignores although its name is close to one of mxv's own, for each mistake in it that mxv accepts, such as a `{port.<name>}` that a program receives as text, and the one of `add` when it left `AGENTS.md` as it is, so that the file does not list the new checkout, or null.

### Columns that `--long` adds

- `id`: The workspace's stable id: 32 lowercase hex digits that mxv mints when it creates the workspace and never changes. Null for a record that an mxv before stable ids wrote and no mxv has written since, and in a dry run of `new`, which mints no id.
- `kind`: How the workspace's checkouts are made: `clone` for a clone with a `.git` of its own, or `worktree` for a git worktree of the repository, which mxv made before clones.
- `manifest_path`: The path of the manifest that the workspace's commands read, or null when they read none. For a merged manifest, it is the workspace manifest when it exists, or else the first checkout's `mxv.toml`.
- `repositories`: The top-level directory of each repository that the workspace checks out.

Effects: additive, not idempotent, open-world.

Children: none. mxv prints each note on its own line on standard error.

## `mxv list`

List the workspaces.

The text names the folder that holds the workspaces once, above the table. PATH then shows only a workspace that is somewhere else, or `unknown` for a record that mxv cannot read, and BRANCH shows only when a branch differs from its workspace's name. When the text leaves workspaces out, the sentence speaks only of the workspaces below it. With --json, --fields or --long, each row has its own path and branch.

### Arguments

- `--limit <N>`: Print at most this many rows, up to 100; without it, text prints at most 20. Default: `25`.
- `--all`: Print every row
- `--sizes`: Measure each workspace's size on disk and its disposable size, which reads every file of every workspace on the page
- `--archived`: List the archived workspaces instead

  EXPIRES is the date from which mxv clean --expire deletes the archive. For an archive that holds work found nowhere else, it says never and gives the reason, and mxv clean --expire keeps that archive.

### Examples

List the first page of workspaces.

```sh
mxv list
```

### Columns

- `name`: The workspace's name, which is also the name of its directory.
- `branch`: The branch of the workspace's first checkout; `checkouts` gives the branch of each.
- `path`: The workspace's directory, which `mxv cd` prints.
- `size`: The bytes that the workspace's directory takes on disk, with each file that has several hard links counted once and no symbolic link followed, or null when `--sizes` was not given.
- `disposable`: The bytes that the workspace's disposable directories take on disk, such as `target/` and `node_modules/`, which `mxv clean` deletes, or null when `--sizes` was not given.
- `archived`: How long ago the workspace was archived, or null in a row of a workspace that is not archived.
- `expires`: The date from which `mxv clean --expire` deletes the archive, or never with the reason, or null in a row of a workspace that is not archived and of an archive that has not finished, and when mxv cannot read the config file.
- `local_only`: The number of commits of an archived workspace that exist only on this machine, or null in a row of a workspace that is not archived.
- `ignored`: The number of ignored files and links, such as `.env`, that the archive keeps in its private tar, or null in a row of a workspace that is not archived.
- `ignored_bytes`: The bytes that the ignored files and links in the archive's private tar take, or null in a row of a workspace that is not archived.
- `ports`: The host port that the workspace holds for each named port of its manifest, which the first `mxv up` allocates.
- `problem`: What is wrong with the workspace or its archive, or empty when nothing is: a record that mxv cannot read, such as one that is not JSON or that a newer mxv wrote, an archive that stopped before it deleted any checkout, which `mxv repair` abandons, an archive that stopped before it finished, one that stopped and whose pins are gone, an older archive beside a newer workspace of the same name, which only the archive listing shows, a restore that stopped before it deleted the archive, a restore that stopped before it finished the workspace, a workspace whose checkout directories are all gone, a workspace that mxv new did not finish, or a size that mxv cannot measure. A row of a record that mxv cannot read names the record in `name`, a workspace record without `.json` and an archive record by its directory, and leaves the other fields empty.
- `repair`: The command that repairs the problem, such as `mxv archive --workspace old-api` or `mxv repair old-api`, what the person does by hand when no command can, or empty when no repair is known.

### Columns that `--long` adds

- `id`: The workspace's stable id: 32 lowercase hex digits that mxv mints when it creates the workspace and never changes. Null for a record that an mxv before stable ids wrote and no mxv has written since, for a record that mxv cannot read, and for an archive that holds no id. Reading a record never mints its id.
- `kind`: How the workspace's checkouts are made: `clone` for a clone with a `.git` of its own, or `worktree` for a git worktree of the repository, which mxv made before clones. Null in a row whose record mxv cannot read.
- `manifest`: Which manifest the workspace's commands read: `workspace` for the workspace manifest above the checkout, `repository` for the checkout's own `mxv.toml`, `merged` for the files of a workspace with several checkouts, or `none` for a bare workspace. Null in a row whose record mxv cannot read.
- `manifest_path`: The path of the manifest that the workspace's commands read, or null when they read none. For a merged manifest, it is the workspace manifest when it exists, or else the first checkout's `mxv.toml`.
- `repositories`: The top-level directory of each repository that the workspace checks out.

Effects: read-only, closed-world.

## `mxv show`

Show workspaces by name, in the order given

### Arguments

- `<NAME>`: The names of the workspaces to show, separated by spaces. Required. Takes more than one value.
- `--sizes`: Measure each workspace's size on disk and its disposable size, which reads every file of each workspace and populates disposable\_paths, kept\_paths and disk-usage warnings

### Examples

Show the workspace reading-list.

```sh
mxv show reading-list
```

### Columns

- `name`: The workspace's name, which is also the name of its directory.
- `branch`: The branch of the workspace's first checkout; `checkouts` gives the branch of each.
- `path`: The workspace's directory, which `mxv cd` prints. It comes from the workspace's record, so it stays where the workspace was created when the root changes later.
- `root`: The workspace root that the run used, in which `new` creates a workspace's directory.
- `root_source`: Where the root came from: `env` for `MXV_ROOT`, `config` for the config file's `root`, or `default` for `$XDG_DATA_HOME/mxv/workspaces`.
- `size`: The bytes that the workspace's directory takes on disk, with each file that has several hard links counted once and no symbolic link followed, or null when `--sizes` was not given.
- `disposable`: The bytes that the workspace's disposable directories take on disk, such as `target/` and `node_modules/`, which `mxv clean` deletes, or null when `--sizes` was not given.
- `ports`: The host port that the workspace holds for each named port of its manifest, which the first `mxv up` allocates.
- `warnings`: Why a checkout's disposable set holds fewer globs than its `mxv.toml` declares, such as an invalid manifest, or why its paths wait for a confirmation, and each table of the manifest that mxv ignores although its name is close to one of mxv's own, and each mistake that mxv accepts, such as a route that no unit can serve, or null.

### Columns that `--long` adds

- `id`: The workspace's stable id: 32 lowercase hex digits that mxv mints when it creates the workspace and never changes. Null for a record that an mxv before stable ids wrote and no mxv has written since.
- `kind`: How the workspace's checkouts are made: `clone` for a clone with a `.git` of its own, or `worktree` for a git worktree of the repository, which mxv made before clones.
- `manifest`: Which manifest the workspace's commands read: `workspace` for the workspace manifest above the checkout, `repository` for the checkout's own `mxv.toml`, `merged` for the files of a workspace with several checkouts, or `none` for a bare workspace.
- `manifest_path`: The path of the manifest that the workspace's commands read, or null when they read none. For a merged manifest, it is the workspace manifest when it exists, or else the first checkout's `mxv.toml`.
- `repositories`: The top-level directory of each repository that the workspace checks out.
- `disposable_paths`: Each disposable path with its checkout and the bytes it takes.
- `kept_paths`: Each path that the disposable set matches and that mxv keeps, with the reason, such as a directory that holds a `.git` entry.
- `services`: Each service of the workspace's manifest, by name, with the variables that a process that needs it receives, such as `AWS_ENDPOINT_URL_DYNAMODB` for a local AWS service, libpq's `PGHOST` and `PGPASSWORD` for a postgres service, and the service's own `env`. A value holds `<port>` until the first `mxv up` gives the service's backend a host port. A local AWS service's access keys are the literal `test`. A postgres service's values show `<role>` in place of the role of the process and `<password>` in place of its password, which `mxv phase provision` sets on the role at each `mxv up`, after `mxv phase postgres` starts the server. A redis service's `{url}` ends in its database index. An smtp service also lists `{url}`, where a process sends mail, and `{inbox_url}`, where a person browses the workspace's inbox and a test reads its API.

Effects: read-only, closed-world.

## `mxv cd`

Print the directory of a workspace or of one of its checkouts.

Enter a workspace with `mxv cd NAME && cd "$(mxv cd NAME)"`, and join the next command with `&&` too, because a failed `mxv cd` leaves the shell where it was.

### Arguments

- `<NAME>`: The name of the workspace. Required.
- `<CHECKOUT>`: The folder of one of the workspace's checkouts, whose directory to print in place of the workspace's

### Examples

Print the directory of the workspace reading-list.

```sh
mxv cd reading-list
```

Effects: read-only, closed-world.

## `mxv preflight`

Check that each secret the manifest declares works, and list every sign-in that is needed.

A manifest declares a secret as `[secrets.<name>]` with a `check` command and a `sign_in` command line. Preflight runs each check, which should be the real command that uses the credential, such as `aws sts get-caller-identity --profile work` or an `op item list --vault <vault>` of the vault that holds the item, because a status command such as `op whoami` can succeed while a read fails. Avoid an `op read` check, which prints the value, and an `op item get` check, which prints each field that is not of the concealed type, and every field in JSON output or from an `op` older than 2.30. Preflight discards each check's output, so no value of a credential is printed, stored or passed on, and it stops a check that runs longer than 20 seconds. The result names every secret whose check did not work in one message, which quotes each one's `sign_in` with its `[secrets.<name>]` table. A check is a command that the repository declares and a `sign_in` can print a secret, so mxv runs a check, and prints its `sign_in`, only after a person approved the check's command line and the `sign_in` together: when a person runs `mxv preflight` at a terminal, it lists each unapproved check with its `sign_in` and asks, and an approval covers every workspace of the same repositories that declares the same secret with the same check and `sign_in`. A change to either one, or a renamed table, asks again, and a yes withdraws any other check or `sign_in` approved earlier for the same secret. Without a terminal, with --no-input, or when a coding agent runs it, `mxv preflight` asks nothing, and no check is approved. `mxv new`, `mxv restore` and `mxv up` run only approved checks and print the same message as one warning, and it also names each check that was not run for want of approval.

### Arguments

- `-w`, `--workspace <WORKSPACE>`: The workspace, which defaults to the one that holds the current directory

### Examples

Run the check of each secret that the manifest of the workspace reading-list declares, and list every sign-in that is needed.

```sh
mxv preflight -w reading-list
```

Effects: additive, idempotent, open-world.

## `mxv needs`

Print what each checkout needs from other repositories, and what it provides to them.

For each --repo, mxv finds the git checkout that holds the directory and reads the origin key of its `origin` remote, such as github.com/acme/harness, which is the remote URL's host and path without a scheme, user name, password or `.git`. A checkout whose origin is a path on this machine has no origin key and fails with mxv::needs::no\_origin. mxv then reads the `[needs.<name>]` and `[provides.<name>]` tables of the checkout's mxv.toml and the starmap file of each of its processes. Each need comes with each provided variable whose bind names it, such as `bind = { provided = "multiverse/url", need = "dispatcher-http" }`, with the process, the file and whether local mode requires it. The provides list each port, route and unit of the manifest and each socket of a `[provides.*]` table, which is everything that another checkout's need can name with `from`. Each table that the parser refused is a warning with its code, file and line, and so is each mistake that `mxv up` warns about, such as a `[workspace]` table that `new --from` refuses. A checkout without an mxv.toml has a row whose needs and provides are `none`, which are empty lists in JSON. With -w, a need that nothing in the workspace meets has `none` as its met\_by, and one that no variable binds has `none` as its variables, which are null and an empty list in JSON. A directory that mxv cannot read fails alone, and the others still print. The command reads no workspace record, starts nothing, writes nothing and reads no value of any variable, so no variable value, secret reference or password of an origin reaches its output. A contract, a socket path and the name of a unit, port or route are the facts it prints, so a token typed in their place, made only of the characters that such a name takes, is printed.

### Arguments

- `--repo <DIR>`: A directory inside a git checkout to read, given once for each checkout, which defaults to the current directory. Takes more than one value. Default: `.`.
- `-w`, `--workspace <NAME>`: Read the checkouts of workspace NAME and say which checkout meets each need, and the URL each bound variable receives

### Examples

Print what the checkouts harness and dispatcher need from other repositories and what each provides.

```sh
mxv needs --repo harness --repo dispatcher
```

### Columns

- `dir`: The directory as --repo gave it, made absolute.
- `origin`: The checkout's origin key, such as `github.com/acme/harness`: the host and path of its `origin` remote, with no scheme, user name, password or `.git`.
- `needs`: Each `[needs.<name>]` table of the checkout's `mxv.toml`, in name order.
- `provides`: Each port, route, unit and socket that a need's `from` can name in this checkout.

Effects: read-only, closed-world.

Children: one indented line under a checkout for each table of its mxv.toml that the parser refused or that mxv ignores and for each mistake that mxv accepts, which starts with `warning:` and names the file, line and code.

## `mxv definition`

Print the service definition of one checkout: what its repository needs, provides and runs.

mxv finds the git checkout that holds --repo and names the service by the origin key of its `origin` remote, as `mxv needs` does. It reads the checkout's mxv.toml and the starmap file of each process, and prints the services and needs of other repositories, the sockets, each process and container with its variables and what feeds each one, the tasks, and a digest of the definition that stays the same across commits that change none of it. --unit prints only the named units and the needs they use. --mode picks the starmap mode whose unset rule decides whether each variable is required; it defaults to production, the mode a deployed service runs in. A repository inside a checkout of a workspace fails the command with mxv::repository::inside\_checkout, unless it is a submodule or a git worktree whose git directory the repository of the checkout keeps, and a repository inside another one fails it with mxv::repository::outer\_unknown when mxv cannot read the record of a workspace. A submodule whose changes mxv does not read, such as one that keeps its git directory in its own folder, makes `dirty` true. A refused `[needs.*]` or `[provides.*]` table fails the command, as does a starmap bind to a need that mxv.toml does not declare, and a `[deployed.*]` table, a table whose name is close to one of mxv's own, and each mistake that `mxv up` warns about, such as a route that no unit can serve, is a warning. The command starts nothing, writes nothing and prints no variable's value and no secret reference. It prints each command, image and log pattern as mxv.toml writes it, so a token or a path of this machine that is typed into one of them is printed.

### Arguments

- `--repo <DIR>`: A directory inside the git checkout to read, which defaults to the current directory
- `--unit <NAME>`: A process or container to print, given once for each unit, which defaults to every unit. Takes more than one value.
- `--mode <MODE>`: The starmap mode, local or production, whose unset rule decides each variable's `required` field, which defaults to production

### Examples

Print the service definition of the unit server of the current checkout.

```sh
mxv definition --unit server
```

Effects: read-only, closed-world.

## `mxv up`

Build a workspace's units through deadband, then start them from its mxv.toml, in dependency order, and wait until each is ready.

Before anything builds, stops or starts, mxv compares the permissions of the selected host units and the units they depend on with what a person has granted to the repository. A unit needs a person's yes to run outside the sandbox, to receive a secret and to write to anything but a build folder that git ignores: `target`, `node_modules`, `dist`, `build` or `.cache`. Its other permissions are routine and need none. When a person runs it at a terminal, mxv names what no person granted and asks before it goes on, `d` prints every detail, and a yes adds what the question named to the grant of its repository, which every workspace that contains the repository shares, or to the grant of the workspace itself, which covers that workspace only. Without a terminal, with --no-input, or when a coding agent runs it, it fails with mxv::permissions::not\_granted and builds, stops and starts nothing. No flag or variable approves a grant. mxv then reads the units' secrets, before the first build, and names each one that no person approved. When every named unit lacks one, it builds and starts nothing. A UNIT that names a service unit, such as mxv-postgres or mxv-provision, or a \[service.\<name\>\] key starts every backend of the manifest, but for another one that this machine cannot start, and then mxv-provision, and no process or container, so it asks nothing; a process or container of the same name wins.

The builds wait for one place from deadband. With --now, mxv asks deadband nothing and starts the builds at once, one after another, with no thread limits. A `deadband run`, `mxv run` or `mxv exec` inside a build then starts at once too.

The text prints the table of `mxv status`: NAME, STATE and ADDRESS. With --json, --fields or --long, each row has the columns below.

### Arguments

- `--now`: Start at once, without waiting for deadband
- `-w`, `--workspace <WORKSPACE>`: The workspace, which defaults to the one that holds the current directory
- `<UNIT>`: The units, which default to every unit. `mxv up` also takes a service unit that `mxv status` lists, such as mxv-postgres, or a \[service.\<name\>\] key, and either starts every service of the manifest alone. `mxv down` takes a service unit and refuses a \[service.\<name\>\] key, and `mxv restart` refuses both. Takes more than one value.

### Examples

Start the unit web of the workspace reading-list and the units it depends on.

```sh
mxv up -w reading-list web
```

### Columns

- `name`: The unit's name in the manifest.
- `kind`: `process` or `container`.
- `state`: `running`, `exited` when it ended on its own or something other than `mxv down` stopped it, `created` for a container that docker created and did not start, `stopped`, `starting` while it is not ready yet, `stopping`, `restarting` while docker restarts a container, or `unknown` when mxv cannot tell.
- `ready`: Whether the unit has been ready since it last started: true once its readiness check passed, or once a unit without one outlasted its start grace, and false while it runs and has not, such as after its keeper or docker restarted it. It is null when it does not run.
- `pid`: The process id, which is also its process group's id, while a process runs, and null for a container.
- `code`: The exit code of an exited unit, or null when a signal ended it or it has not exited. A container's code is the one docker reports, such as 137 for a container that SIGKILL ended.
- `signal`: The number of the signal that ended an exited unit, such as 15 for SIGTERM, or null.
- `reason`: Why mxv cannot tell the state of an `unknown` unit, or why it does not know the exit code of an exited unit, or null when it knows.
- `ports`: The ports that a process receives, as `VARIABLE=port`, or that a container publishes, as `port-name=port`.
- `sandbox`: Whether phase runs a host process under its sandbox, as phase describes it: `seatbelt (partial: <what it leaves open>)` on macOS, or `unsandboxed (<reason>)`, such as `unsandboxed (its app declares no permissions)` for a process whose manifest has no `permissions` table. It is null for a container and for a process that phase does not run.

### Columns that `--long` adds

- `log`: The unit's log file, which `mxv logs` prints, or null for a container, whose output docker keeps and `mxv logs` also prints.

Effects: additive, idempotent, open-world.

Writes: applies all items or none.

Children: one indented line under a unit for each note of `up` or `restart`, which starts with `warning:` or `info:`.

## `mxv down`

Stop a workspace's units with SIGTERM, then SIGKILL after 10 seconds.

A named unit that a running unit outside the stopped set depends on keeps running, and so does what it depends on. Each kept unit fails the command with mxv::process::still\_needed, which names the units that need it, and the other named units stop. Name the dependants too to stop them all.

### Arguments

- `-w`, `--workspace <WORKSPACE>`: The workspace, which defaults to the one that holds the current directory
- `<UNIT>`: The units, which default to every unit. `mxv up` also takes a service unit that `mxv status` lists, such as mxv-postgres, or a \[service.\<name\>\] key, and either starts every service of the manifest alone. `mxv down` takes a service unit and refuses a \[service.\<name\>\] key, and `mxv restart` refuses both. Takes more than one value.

### Examples

Stop every unit of the workspace reading-list.

```sh
mxv down -w reading-list
```

### Columns

- `name`: The unit's name in the manifest.
- `kind`: `process` or `container`.
- `state`: `running`, `exited` when it ended on its own or something other than `mxv down` stopped it, `created` for a container that docker created and did not start, `stopped`, `starting` while it is not ready yet, `stopping`, `restarting` while docker restarts a container, or `unknown` when mxv cannot tell.
- `ready`: Whether the unit has been ready since it last started: true once its readiness check passed, or once a unit without one outlasted its start grace, and false while it runs and has not, such as after its keeper or docker restarted it. It is null when it does not run.
- `pid`: The process id, which is also its process group's id, while a process runs, and null for a container.
- `code`: The exit code of an exited unit, or null when a signal ended it or it has not exited. A container's code is the one docker reports, such as 137 for a container that SIGKILL ended.
- `signal`: The number of the signal that ended an exited unit, such as 15 for SIGTERM, or null.
- `reason`: Why mxv cannot tell the state of an `unknown` unit, or why it does not know the exit code of an exited unit, or null when it knows.
- `ports`: The ports that a process receives, as `VARIABLE=port`, or that a container publishes, as `port-name=port`.
- `sandbox`: Whether phase runs a host process under its sandbox, as phase describes it: `seatbelt (partial: <what it leaves open>)` on macOS, or `unsandboxed (<reason>)`, such as `unsandboxed (its app declares no permissions)` for a process whose manifest has no `permissions` table. It is null for a container and for a process that phase does not run.

### Columns that `--long` adds

- `log`: The unit's log file, which `mxv logs` prints, or null for a container, whose output docker keeps and `mxv logs` also prints.

Effects: destructive, idempotent, closed-world.

Writes: reports each item and exits 1 when any item fails.

Children: one indented line under a unit for each note of `up` or `restart`, which starts with `warning:` or `info:`.

## `mxv restart`

Build a workspace's units through deadband, then stop them and start them again.

Before anything builds, stops or starts, mxv checks the selected host units' permissions against the repository's grant and asks a person at a terminal, as `mxv up` does. Without a terminal, with --no-input, or when a coding agent runs it, it fails with mxv::permissions::not\_granted and builds, stops and starts nothing. A unit that a running unit depends on still restarts. The builds wait for one place from deadband, and --now starts them at once, as in `mxv up`.

The text prints the table of `mxv status`: NAME, STATE and ADDRESS. With --json, --fields or --long, each row has the columns below.

### Arguments

- `--now`: Start at once, without waiting for deadband
- `-w`, `--workspace <WORKSPACE>`: The workspace, which defaults to the one that holds the current directory
- `<UNIT>`: The units, which default to every unit. `mxv up` also takes a service unit that `mxv status` lists, such as mxv-postgres, or a \[service.\<name\>\] key, and either starts every service of the manifest alone. `mxv down` takes a service unit and refuses a \[service.\<name\>\] key, and `mxv restart` refuses both. Takes more than one value.

### Examples

Stop the unit web of the workspace reading-list and start it again.

```sh
mxv restart -w reading-list web
```

### Columns

- `name`: The unit's name in the manifest.
- `kind`: `process` or `container`.
- `state`: `running`, `exited` when it ended on its own or something other than `mxv down` stopped it, `created` for a container that docker created and did not start, `stopped`, `starting` while it is not ready yet, `stopping`, `restarting` while docker restarts a container, or `unknown` when mxv cannot tell.
- `ready`: Whether the unit has been ready since it last started: true once its readiness check passed, or once a unit without one outlasted its start grace, and false while it runs and has not, such as after its keeper or docker restarted it. It is null when it does not run.
- `pid`: The process id, which is also its process group's id, while a process runs, and null for a container.
- `code`: The exit code of an exited unit, or null when a signal ended it or it has not exited. A container's code is the one docker reports, such as 137 for a container that SIGKILL ended.
- `signal`: The number of the signal that ended an exited unit, such as 15 for SIGTERM, or null.
- `reason`: Why mxv cannot tell the state of an `unknown` unit, or why it does not know the exit code of an exited unit, or null when it knows.
- `ports`: The ports that a process receives, as `VARIABLE=port`, or that a container publishes, as `port-name=port`.
- `sandbox`: Whether phase runs a host process under its sandbox, as phase describes it: `seatbelt (partial: <what it leaves open>)` on macOS, or `unsandboxed (<reason>)`, such as `unsandboxed (its app declares no permissions)` for a process whose manifest has no `permissions` table. It is null for a container and for a process that phase does not run.

### Columns that `--long` adds

- `log`: The unit's log file, which `mxv logs` prints, or null for a container, whose output docker keeps and `mxv logs` also prints.

Effects: destructive, not idempotent, open-world.

Writes: applies all items or none.

Children: one indented line under a unit for each note of `up` or `restart`, which starts with `warning:` or `info:`.

## `mxv status`

Report whether each unit of a workspace is running, exited or stopped.

The text prints NAME, STATE and ADDRESS. STATE holds the exit code or the signal that ended a unit, such as `exited with 1`, and says `running, not ready` for a unit that runs and is not ready. ADDRESS is where a running unit answers: the proxy's URL while the running proxy forwards it to the unit, or else the unit's own port on 127.0.0.1. It is empty for a unit that does not run or waits for its restart, and for a process without `listen` in the manifest, because only `listen` says which port the process itself serves. A line above the table names the branch of each checkout and counts its uncommitted entries. The count leaves out the changes of a submodule that mxv does not read, such as one that keeps its git directory in its own folder, and the line then names the submodule and says why. With --json, --fields or --long, each row has the columns below, and --long also prints the paths of the manifest and the checkouts.

### Arguments

- `<NAME>`: The workspace, which defaults to the one that holds the current directory
- `-w`, `--workspace <WORKSPACE>`: The workspace, as NAME gives it

### Examples

Report the state of each unit of the workspace reading-list.

```sh
mxv status reading-list
```

### Columns

- `name`: The unit's name in the manifest.
- `kind`: `process` or `container`.
- `state`: `running`, `exited` when it ended on its own or something other than `mxv down` stopped it, `created` for a container that docker created and did not start, `stopped`, `starting` while it is not ready yet, `stopping`, `restarting` while docker restarts a container, or `unknown` when mxv cannot tell.
- `ready`: Whether the unit has been ready since it last started: true once its readiness check passed, or once a unit without one outlasted its start grace, and false while it runs and has not, such as after its keeper or docker restarted it. It is null when it does not run.
- `pid`: The process id, which is also its process group's id, while a process runs, and null for a container.
- `code`: The exit code of an exited unit, or null when a signal ended it or it has not exited. A container's code is the one docker reports, such as 137 for a container that SIGKILL ended.
- `signal`: The number of the signal that ended an exited unit, such as 15 for SIGTERM, or null.
- `reason`: Why mxv cannot tell the state of an `unknown` unit, or why it does not know the exit code of an exited unit, or null when it knows.
- `ports`: The ports that a process receives, as `VARIABLE=port`, or that a container publishes, as `port-name=port`.
- `sandbox`: Whether phase runs a host process under its sandbox, as phase describes it: `seatbelt (partial: <what it leaves open>)` on macOS, or `unsandboxed (<reason>)`, such as `unsandboxed (its app declares no permissions)` for a process whose manifest has no `permissions` table. It is null for a container and for a process that phase does not run.

### Columns that `--long` adds

- `log`: The unit's log file, which `mxv logs` prints, or null for a container, whose output docker keeps and `mxv logs` also prints.
- `checkout`: The folder of the checkout whose mxv.toml declares the unit, or null for a unit of the workspace manifest or of mxv's own services.
- `endpoints`: Each named port of the unit with its host address, such as `127.0.0.1:54012`, its URL when the unit listens on it, and the proxy's URL when it is a route. An smtp service adds its `inbox` page and an ses service its `outbox`. Each is null until the first `mxv up`.

Effects: read-only, closed-world.

Children: one indented line under a unit for each note of `up` or `restart`, which starts with `warning:` or `info:`.

## `mxv grant`

Grant, at one yes, the permissions and the secrets that the units of many workspaces' repositories wait for, or list them with --list.

mxv lists each repository that the named workspaces, or with --all every live workspace, wait on once, with its workspaces and the access that each unit and task needs a yes for, as the question of `mxv up` words it, and asks a person at a terminal one question. `d` prints every detail and asks again. A yes writes each repository's grants with exactly what the question named, so a repository created later, or a unit that asks for more or reads another reference later, asks again at `mxv up`, and a task at `mxv run`. The command reads no secret. A workspace whose manifest, starmap file or grant file cannot be read or run is left out with its reason, and so is a single task whose secrets mxv cannot work out. At a terminal, mxv saves a stable id into each workspace record that lacks one before it asks, so an answer other than yes writes no grant but may save those ids. Without a terminal, with --no-input, or when a coding agent runs it, it fails with mxv::permissions::not\_granted, or with mxv::secret::not\_granted when only secrets wait, names the repositories that wait and writes nothing. No flag or variable approves a grant. --list prints the same repositories and the number of the routine permissions, which need no yes, writes nothing and needs no terminal. With --verbose it prints every detail, and the routine permissions of each repository too.

### Arguments

- `<WORKSPACE>`: The workspaces whose repositories to grant, separated by spaces. Required, or give one of `--all` and `--list` in its place. Takes more than one value.
- `--all`: Grant the repositories of every live workspace. Required, or give one of `<WORKSPACE>` and `--list` in its place.
- `--list`: Print the repositories that wait for a grant, of the named workspaces or of every live workspace, and grant nothing. Required, or give one of `<WORKSPACE>` and `--all` in its place.
- `--verbose`: With --list, print every detail of each repository, with its routine access too

### Examples

List the repositories whose units wait for a person's grant.

```sh
mxv grant --list
```

Effects: additive, idempotent, closed-world.

Writes: reports each item and exits 1 when any item fails.

## `mxv revoke`

Remove the permission grant and the secret grant of each repository of the named workspaces.

A grant belongs to a repository, and every workspace that contains the repository shares it, so a revoke covers them all. To revoke one repository of several, name a workspace that contains only that one. Units that run keep running, and the next `mxv up` or `mxv restart` asks again, except for routine access, which needs no yes. mxv asks before it removes anything, and --yes revokes without asking. When no named workspace's repositories hold a grant, mxv asks nothing and removes nothing. When another grant holds a lock, mxv stops with mxv::grants::busy and names the repositories it revoked and those left.

### Arguments

- `<WORKSPACE>`: The workspaces whose repositories' grants to remove, separated by spaces. Required. Takes more than one value.
- `--yes`: Proceed without asking for confirmation

### Examples

Remove what a person granted the repository of reading-list.

```sh
mxv revoke reading-list --yes
```

Effects: destructive, idempotent, closed-world.

Writes: reports each item and exits 1 when any item fails.

## `mxv logs`

Print the last lines of a unit's log, and follow it with --follow

### Arguments

- `-w`, `--workspace <WORKSPACE>`: The workspace, which defaults to the one that holds the current directory
- `<UNIT>`: The unit whose log to print. Required.
- `-f`, `--follow`: Keep printing each line that the unit writes, until interrupted
- `--lines <N>`: How many of the log's last lines to print first, up to 1 MiB of them, or 512 KiB with --follow. Default: `50`.

### Examples

Print the last lines of the log of web, then each new line.

```sh
mxv logs -w reading-list web --follow
```

### Columns

- `line`: The line's text, without its line feed.

Effects: read-only, closed-world.

Output: one row per line as each arrives, and --json prints one JSON document per line.

Text: one line per row, `<LINE>`; --fields prints a table.

## `mxv exec`

Run a one-off command in a workspace or in the context of a running unit, and exit with its exit code.

With no UNIT, the command runs on the host in the workspace, and it needs no running unit and no mxv.toml. It runs at the top of the checkout that --repo names; or else in the current directory when that is inside a checkout; or else at the top of a workspace's only checkout; or else in the workspace's directory. It receives what a mise task of `mxv run` receives: the workspace's ports as MXV\_PORT\_\<NAME\>, with those of the checkout it runs in short and the others as MXV\_PORT\_\<CHECKOUT\>\_\<NAME\>, the variables of every service that the manifest declares, and the variables that a host process receives from your environment. It also receives AI\_AGENT when mxv detects a coding agent. A variable outside that list does not reach the command, so write `mxv exec -- env NAME=value COMMAND` to set one. mxv starts no services and no units. When a service that the manifest declares is stopped, mxv prints one line on standard error that names it and the `mxv up` command that starts it. A service that this machine cannot start, such as one whose program is not on PATH, gets a warning, and the command runs. A process whose starmap file or binds mxv refuses gets one line, and the command runs. The command has no sandbox and no time limit. It takes one place from deadband. With --now, mxv asks deadband nothing, and a `deadband run`, `mxv run` or `mxv exec` inside the command starts at once too. Inside `deadband run`, deadband gives the command no thread limits, so let `mxv exec` take the place itself. A Ctrl-C at a terminal reaches the command itself, and mxv waits for it to end. When none of mxv's standard input, output and error is a terminal and mxv has no controlling terminal, as under an agent or a CI job, the command runs in a process group of its own: SIGINT, SIGHUP, SIGQUIT and SIGTERM to mxv, sent to mxv alone or to its process group, stop it, and when it ends mxv sends SIGKILL to what is left of its group, with no SIGTERM first, so its background processes do not outlive it. mxv then says on standard error that it stopped them; a process that must keep running belongs in mxv.toml. A signal that mxv was started ignoring stays ignored, as SIGINT and SIGQUIT are when a shell without job control starts mxv with `&`, and SIGTERM stops the command. A second signal ends mxv at once, and a command that outlasts SIGTERM can then run on. mxv holds the workspace's lock only until the command starts, so `mxv up` and `mxv down` still work, and `mxv down` does not stop the command. `mxv remove` and `mxv archive` do not wait for the command, so end it before you run them.

With a UNIT, a host process's command runs in the process's directory, with the variables that the process receives and under its sandbox, as `mxv up` starts the process. The command receives no secret of the unit, and mxv names those on standard error. A container's command runs inside the container through `docker exec`, with a terminal of its own when mxv's standard input and output are both terminals. The command is the words after `--`, which no shell reads. mxv exits with the command's exit code, or with 128 plus the number of the signal that ended it. A sandboxed command exits with 78 when its sandbox cannot be applied. A sandboxed command runs in a session of its own and cannot have the terminal, so mxv refuses it while its standard input, output or error is a terminal, and on Ctrl-C mxv stops the command's process group. When a sandboxed command ends, its background processes end with it, as those of a command without a terminal do. An unsandboxed host command, and a container's `docker exec`, without a terminal run in a process group of its own as a command with no UNIT does; a process that a container's command starts inside the container is not in that group and keeps running. When something sends SIGTERM to mxv alone, mxv stops the command and then ends as SIGTERM ends it. A host command is not one of the workspace's processes, so `mxv down` does not stop it.

### Arguments

- `-w`, `--workspace <WORKSPACE>`: The workspace, which defaults to the one that holds the current directory
- `--repo <CHECKOUT>`: The folder of the checkout to run the command at the top of, when the command line names no UNIT
- `--now`: Start at once, without waiting for deadband, when the command line names no UNIT
- `<UNIT>`: The running unit in whose context the command runs, which defaults to running it on the host in the workspace
- `<COMMAND>`: The command's program and its arguments, after `--`. Required. Takes more than one value.

### Examples

Print the variables that a command receives in the context of web.

```sh
mxv exec -w reading-list web -- env
```

Print the variables that a command receives in the workspace, with no unit running.

```sh
mxv exec -w reading-list -- env
```

Effects: destructive, not idempotent, open-world.

Writes: applies all items or none.

## `mxv run`

Run a task of a workspace through deadband, or list its tasks.

A task is declared under `[tasks.<name>]` in mxv.toml, or is a mise task of a checkout, which `mise tasks ls --json` lists and `mise run` runs. A repository with mise tasks needs no mxv.toml. mxv never trusts a mise config for the person, so a config that mise refuses leaves its tasks unknown and mise's message is shown. A declared task wins over a mise task of the same name, with a note. A name found in several checkouts is refused, and --repo chooses.

Each task takes one place from deadband, and `gate = false` opts a declared task out. --now, before the task, starts any task at once: mxv asks deadband nothing, the task gets no thread limits, and a `deadband run`, `mxv run` or `mxv exec` inside it starts at once too. A task has no sandbox and no time limit, and receives its own checkout's ports as MXV\_PORT\_\<NAME\> and other checkouts' ports as MXV\_PORT\_\<CHECKOUT\>\_\<NAME\>. A task of the workspace manifest receives that manifest's ports as MXV\_PORT\_\<NAME\> and every checkout's in the longer form. A declared task receives the variables of the services that it needs, and a mise task those of every service. mxv starts those services when they are stopped, waits until they are ready, and then asks deadband for the task's place. The backends of a workspace start together, so a task that needs one service starts them all, and a task that receives no service starts none. mxv says so in one line on standard error, and starts no process or container. A declared task that lists `secrets` receives them after a person approved them for that task. Without that approval, and without a person at the terminal to ask, it fails with mxv::secret::not\_granted and runs nothing. A task needs only the programs of the services that it receives. mxv leaves out any other service that this machine cannot start, and warns when it starts the rest. It also leaves out each process whose starmap file or binds it refuses, with one line that names it. The services keep running after the task, with their data, until `mxv down`. When a service does not start, or a Ctrl-C arrives first, the task does not run. With --no-services before the task, mxv starts and restarts no service and waits for none. The task still receives their variables, and when one is stopped, mxv prints one line on standard error that names it and the `mxv up` command that starts it. mxv adds MISE\_JOBS=1 beside deadband's job variables, so a mise task runs one step at a time under its place. mxv exits with the task's exit code, or with 128 plus the number of the signal that ended it. A Ctrl-C at a terminal reaches the task itself, and mxv waits for it to end. When something sends SIGTERM to mxv alone, mxv sends the task SIGTERM, sends it SIGKILL when it still runs 5 seconds later, ends its deadband place once the task has ended, and then ends as SIGTERM ends it, which a shell reports as 143. A process that a task with a terminal, as a standard stream or as mxv's controlling terminal, started can outlive it, because mxv signals that task alone. When none of mxv's standard input, output and error is a terminal and mxv has no controlling terminal, as under an agent or a CI job, the task runs in a process group of its own: SIGINT, SIGHUP and SIGQUIT to mxv, sent to mxv alone or to its process group, stop it as SIGTERM does, and when the task ends mxv sends SIGKILL to what is left of its group, with no SIGTERM first, and says on standard error that it stopped them. A process that must keep running belongs in mxv.toml. A signal that mxv was started ignoring stays ignored, as SIGINT and SIGQUIT are when a shell without job control starts mxv with `&`, and SIGTERM stops the task. A second signal ends mxv at once, and a task that outlasts SIGTERM can then run on. A task runs on, no longer counted by deadband, when something sends SIGKILL to mxv.

### Arguments

- `-w`, `--workspace <WORKSPACE>`: The workspace, which defaults to the one that holds the current directory
- `--repo <CHECKOUT>`: The folder of the checkout whose task to run, which a name found in several checkouts needs
- `--no-services`: Start no service, and name each stopped one that the task receives
- `--now`: Start the task at once, without waiting for deadband
- `<TASK>`: The task, which defaults to listing the tasks, then the words to add to its command. Every word after the task belongs to the task, flags too. Takes more than one value.

### Examples

List the tasks of the workspace reading-list.

```sh
mxv run -w reading-list
```

### Columns

- `name`: The name that `mxv run` takes.
- `source`: Where the task comes from: `mxv.toml` or `mise`.
- `checkout`: The folder of the checkout that holds it, or null for the workspace manifest of a workspace with several checkouts.
- `gate`: Whether it takes a place from deadband.

Effects: destructive, not idempotent, open-world.

Writes: applies all items or none.

## `mxv archive`

Archive a workspace, so restore can rebuild it at the same commits.

Archive is how to finish with a workspace. It stops the units and services, deletes the build output, and keeps the commits, the uncommitted work and the ignored files. With --yes it also deletes browser-test output, which is each ignored directory named test-results, playwright-report or blob-report, and keeps every other path that only a repository's own mxv.toml declares disposable. Without --yes, it deletes the paths that only mxv.toml declares, and keeps other test output, unless a glob of your config file or of a trusted workspace manifest declares it. It asks first, unless each such path is browser-test output.

Archive asks only when it deletes a path, other than browser-test output, that only a repository's mxv.toml declares disposable, loses something with --force, deletes a docker volume, stops a unit, or has a warning. Otherwise it archives the workspace without a question, because `mxv restore` brings everything that it keeps back.

Run it again to finish an archive that stopped partway. An archive that finished reports unchanged. When the workspace changes after mxv planned the archive, as while the question is open, mxv changes nothing and fails with mxv::archive::changed. With --delete-volumes, every question names the docker volumes that the archive deletes.

When a finished archive of an earlier workspace has the name, that archive takes the name NAME-YYYY-MM-DD, from the day it was archived, or that name with -2 and on when it is taken. The result says the name, and `mxv restore` of it brings the earlier workspace back.

### Arguments

- `<NAME>`: The workspace, which defaults to the one that holds the current directory
- `-w`, `--workspace <WORKSPACE>`: The workspace, as NAME gives it
- `--force`: Lose what the archive cannot keep, such as a paused merge or a file over archive\_max\_file, and list it in the archive
- `--delete-volumes`: Delete the workspace's docker volumes and the data in them, which the question names; without this flag the volumes stay for the restore
- `--dry-run`: Report what the command would change, and change nothing
- `--yes`: Proceed without asking for confirmation

### Examples

Print what archiving the workspace reading-list would do.

```sh
mxv archive reading-list --dry-run
```

Effects: destructive, idempotent, closed-world.

## `mxv restore`

Rebuild an archived workspace at its archived commits.

`mxv restore NAME` rebuilds the workspace from the archive and its mirrors, and fetches nothing. A clone's archived commits live in its mirror, so when a mirror is gone or has lost its pins, mxv refuses with mxv::restore::mirror\_missing, lists per checkout what only the mirror held, such as uncommitted work, stashes, local branches and commits that origin did not hold, and changes nothing. `--from-origin` is the one option that contacts origin: it fetches origin into each clone's mirror, making the mirror again when it is gone or has lost its pins, and rebuilds each checkout at the archived commit when origin holds it, else at the tip of the archived branch on origin, else at the tip of origin's default branch. It restores the workspace's root files and the ignored files, lists each pin that it could not restore as lost, and then deletes the archive. A fetch that fails leaves the new mirror deleted and the archive whole.

When a workspace already has the name and no archive of it needs restoring, mxv changes nothing and the result's state is unchanged. When an earlier restore stopped after it rebuilt the workspace and before it deleted the archive, so the archive has the workspace's stable id, and the workspace's directory and every checkout's directory are there, mxv asks and then deletes the archive with its pins, because the workspace holds every commit again, and the state is still unchanged. When an earlier restore stopped before it finished the workspace, the archive holds a mark of what the restore made, and mxv deletes that after the question, as `mxv repair NAME` does, and restores again; the question, the dry run and the result name the directory that mxv deletes, with everything in it, and mxv deletes a directory at the workspace's path only when the mark says the restore made it or the directory is empty, and refuses with mxv::restore::name\_taken for any other directory. When the mark says the restore made the directory and the directory holds an entry that the mark does not account for, such as a file that you put there afterwards, mxv deletes nothing, keeps the mark and fails with mxv::restore::stopped\_holds\_other\_files, which names each such entry; move or delete them and run the command again. When one of those directories is gone, the archive may hold the only copies of the workspace's files, so mxv keeps it and refuses with mxv::restore::name\_taken; `mxv remove NAME` removes what is left of the workspace, and a restore then brings it back. When the workspace's containers ran, `mxv remove` needs --delete-volumes, which deletes the workspace's docker volumes, so the restore then brings back the files but not the volumes. When the records change after the question, so the archive is no longer the one that mxv offered to delete, mxv deletes nothing and fails with mxv::restore::changed. After the question, a restore takes the workspace's lock and plans again, and holds the lock until the archive is deleted. When another restore brought the workspace back meanwhile, the state is unchanged, and when the archive of the name is another one than the question was about, or a restore that stopped meanwhile left a directory that the question did not name, mxv deletes and builds nothing and fails with mxv::restore::changed. When a restore deletes the directory that a stopped restore left and then fails, the error says that mxv deleted it, and names it in the field directory\_deleted.

### Arguments

- `<NAME>`: The name of the archived workspace. Required.
- `--force`: Restore without the ignored files whose copy in the archive is missing or damaged, and list them as lost
- `--from-origin`: Fetch origin into each clone's mirror, making the mirror again when it is gone or has lost its pins, and restore only what origin holds; this is the only option that opens a network connection
- `--dry-run`: Report what the command would change, and change nothing
- `--yes`: Proceed without asking for confirmation

### Examples

Print what restoring the archived workspace sample would do, with its mirrors fetched from origin.

```sh
mxv restore sample --from-origin --dry-run
```

Effects: additive, idempotent, open-world.

## `mxv repair`

Repair the broken records of one name that `mxv list` names `mxv repair NAME` for, or with --orphans list what no record names.

An archive that stopped before it finished, and whose pins are gone, moves aside to the hidden directory .NAME.\<ID\> beside the other archives, which `mxv list --archived` does not list, and its private tar of ignored files stays at $XDG\_DATA\_HOME/mxv/archives/\<ID\>/ignored.tar. They stay until `mxv repair --orphans --delete-aside` deletes them; the result names both paths. An older archive that stopped before it finished, beside a newer workspace of the same name, takes the name NAME-YYYY-MM-DD, from the day the archive started, or that name with -2 and on when it is taken, and mxv finishes it, so `mxv restore` of the dated name brings it back. When its pins are gone, it moves aside instead. When a repair, or the archive of the newer workspace, stopped while it moved the archive, `mxv list` names `mxv repair` of the older name on both records, a repair of either name finishes the move, and `mxv archive -w` of either name refuses with mxv::archive::rename\_unfinished. An archive of the newer workspace does not refuse when the older archive had finished: it finishes the move. An archive beside the workspace that a restore of it rebuilt, because the restore stopped before it deleted the archive, is deleted with its pins. An archive whose restore stopped before it finished the workspace, which `mxv list` shows as a restore that stopped, keeps its mark of what the restore made: mxv deletes the workspace's directory when the mark says the restore made it, and the worktrees, branches and kept references that the mark lists, except a kept reference that another workspace or archive can count on, and the archive stays whole, and the result's state is undone and names the directory. When that directory holds an entry that the mark does not account for, such as a file that you put there afterwards, mxv deletes nothing, keeps the mark and fails with mxv::restore::stopped\_holds\_other\_files, which names each such entry; move or delete them and run the command again. A symbolic link at the directory's path fails with the same code, and mxv deletes nothing through it. An archive that stopped before it deleted any checkout, beside the workspace it archives, is abandoned: mxv deletes its record, its pins and its private tar of ignored files, moves the workspace back to live and leaves every checkout as it is, and the result's state is abandoned; `mxv archive -w NAME` carries such an archive on instead. A refused `mxv archive` abandons its archive in the same way. mxv asks before each repair that changes something, and --yes repairs without asking. When the records change between the question and the repair, so that the repair would differ from the one confirmed, mxv repairs nothing and fails with mxv::repair::changed. A name with nothing broken, or with a problem that another command repairs, changes nothing, and the result names that command. Each repair can run again after it stops partway.

With --orphans and no NAME, mxv lists, with its size, each item that no record names. The run files of a name that no workspace has, and phase's run record and logs of a workspace id that no workspace or archive record holds, are mxv's derived state, so mxv deletes them after you confirm. The service data of such an id, at $XDG\_DATA\_HOME/mxv/services/\<ID\>, which holds a removed workspace's PostgreSQL cluster, its MySQL data and its secret, is deleted after you confirm too, but only once phase keeps no run record of the id, which mxv sweeps first. Before it deletes a run record, phase's sweep stops the processes and removes the containers, networks and run volumes that it names; a process that phase cannot stop keeps the record and the logs, and its row names the process. The docker volumes that hold the data of such an id stay unless you pass --delete-volumes, which deletes them before the logs and also lists, by docker's workspace-id label, the volumes of this state directory whose id phase keeps nothing of. With --delete-volumes and a docker that does not answer, mxv refuses the whole sweep and deletes nothing, run files included. Each archive that a repair moved aside, and each directory of ignored files at $XDG\_DATA\_HOME/mxv/archives/\<ID\> whose archive no record names, such as the one of a moved-aside archive whose directory you deleted by hand, holds the only copies of its files, so mxv deletes them only with --delete-aside, and --yes only skips the question. A directory of the archives without its own record, such as a hidden one without the record of the archive that its name names, is listed as kept and never deleted. The listing and --dry-run take no lock and write nothing. When a workspace or archive record cannot be read, a moved-aside one included, mxv lists nothing, deletes nothing and fails with that record's error, because the record may name what looks orphaned; move the record aside and run the command again. The question names every path and every docker data volume that a yes deletes, with the lines that --dry-run prints, and ends with their counts. Before each deletion, mxv lists again, and it keeps the whole item when the listing no longer holds it, or holds a path or a docker volume of it that the question did not name. An item whose deletion fails has the state partly\_deleted, its row names the paths that are gone and gives the error, mxv goes on with the next item, prints every row, and then exits with the code of the first error.

### Arguments

- `<NAME>`: The name of the workspace or archive whose records to repair
- `--orphans`: List what no record names and delete its run files and run records. phase's sweep first stops the processes and removes the containers, networks and run volumes that a run record names
- `--delete-aside`: With --orphans, delete the archives that a repair moved aside and the ignored files that no archive names, which hold the only copies of their files
- `--delete-volumes`: With --orphans, also delete the docker volumes that hold the data of each workspace id that no record holds
- `--dry-run`: Report what the command would change, and change nothing
- `--yes`: Proceed without asking for confirmation

### Examples

Print what repairing the records of sample would do.

```sh
mxv repair sample --dry-run
```

Print what deleting the archive leftovers that no record names would delete.

```sh
mxv repair --orphans --delete-aside --dry-run
```

Effects: destructive, idempotent, closed-world.

## `mxv remove`

Throw a workspace away: remove its clones with their branches, its directory and its record.

Remove fetches nothing. It counts a clone's unpushed commits against the clone's own remote branches and the heads and tags that its mirror last fetched from origin, and a refusal names how long ago the mirror fetched.

When no workspace has the name, or with --archived no archive, there is nothing to remove, so mxv changes nothing and the result's state is unchanged.

Remove holds the workspace's lock from before it stops the units until after it deletes the workspace's service data, so a removal that meets a command that holds the lock for more than 5 seconds fails with mxv::workspace::busy and deletes nothing. After the question, it reads the workspace again, and when the workspace changed, or a unit runs that --force did not allow it to stop, or docker holds a volume that the question did not name, it deletes nothing and fails with mxv::workspace::changed or mxv::workspace::running. A process outside phase whose working directory is in the workspace refuses the removal with mxv::remove::in\_use, and --force overrides the refusal and names the process in its question; the shell that runs mxv remove does not count, and a background job of that shell does. With --delete-volumes, the question names the docker volumes that the removal deletes. Once every unit has stopped, remove deletes the workspace's service data at $XDG\_DATA\_HOME/mxv/services/\<ID\>, which holds the PostgreSQL cluster of its postgres services, the MySQL data of its mysql services and the secret that their passwords derive from; the question and the result name the directory, and `mxv archive` keeps it for `mxv restore`. A removal that fails after it deleted the workspace's record fails with mxv::remove::unfinished, which names what remains, and its recovery runs `mxv repair --orphans --dry-run`, with --delete-volumes when docker volumes remain; a person then runs it without --dry-run. That repair lists everything that no record names, including what other removed workspaces left, and deletes it after you confirm; with --dry-run it only lists. It keeps docker data volumes without --delete-volumes, and without --delete-aside each archive that a repair moved aside. When an archive of the name that stopped partway holds what remains, the failure names the commands that delete what remains, in order, and its recovery runs the first. When a finished archive holds it, which a restore that stopped before it deleted the archive leaves, the recovery is `mxv restore` with --dry-run, which checks the archive that you keep, and the next step is `mxv remove --archived`, which also deletes that archive. `mxv remove --archived` and `mxv restore` can also delete the workspace's directory, so beside any such archive the failure gives its path and says to move files out of it first.

With --archived, mxv holds the lock, reads the archive again after the question, and deletes only the archive that the question was about. When the archive is another one, such as a new archive of the same name after a restore, or is no longer finished, or docker holds a volume of it that the question did not name, mxv deletes nothing and fails with mxv::archive::changed. With --archived and --delete-volumes, the question names the docker volumes that the deletion deletes. With --archived, mxv also deletes the archived workspace's service data, unless a live workspace has the archive's stable id, and the question and the result name its directory. With --archived, when a restore of the archive stopped before it finished the workspace, mxv also deletes the workspace's directory that the restore made, with everything in it, and each branch that the restore created for a worktree and that has not moved since. The question, the dry run and the result name them, and when mxv would delete one that the question did not name, it deletes nothing and fails with mxv::archive::changed. When a symbolic link is at that directory's path, mxv deletes nothing and fails with mxv::restore::stopped\_holds\_other\_files.

### Arguments

- `<NAME>`: The name of the workspace to remove. Required.
- `--archived`: Delete the archive of this name and its pins, instead of a workspace
- `--force`: Discard uncommitted changes, untracked files, ignored files such as .env and a clone's stashes, also inside its submodules, and stop running units; a checkout's unmerged branch and the workspace's volumes are still kept
- `--delete-volumes`: Delete the workspace's docker volumes and the data in them
- `--delete-unmerged`: Delete branches with unmerged commits, commits on a detached HEAD, and commits of a clone, a submodule or an untracked repository that no remote holds
- `--dry-run`: Report what the command would change, and change nothing
- `--yes`: Proceed without asking for confirmation

### Examples

Print what removing the workspace reading-list would delete.

```sh
mxv remove reading-list --dry-run
```

Effects: destructive, idempotent, closed-world.

## `mxv clean`

Free disk: finish stopped archives, clean idle workspaces, archive merged and idle ones.

The disposable pass deletes the disposable directories, such as target/ and node\_modules/, of idle workspaces. A workspace is idle when none of its units run, no other process, such as a cargo build, a shell or an editor, has its working directory inside the workspace, and no file or directory of its checkout outside the disposable directories, and no commit or staged change, changed within the idle age. The disposable directories are the ignored directories named target, node\_modules, dist, build and .cache, and the paths that the `disposable` globs of the checkout's mxv.toml and of the config file match while git reports them as ignored. A directory that holds a .git entry at any depth is kept. The command deletes nothing else: no tracked file, no git data and no other ignored file. It takes each workspace's lock and checks again that the workspace is idle just before it deletes anything. A workspace that mxv cannot find, measure or clean fails alone, the others are still cleaned, and the command exits with 1. Nothing runs in the background, so a cron job or a hook runs `mxv clean --over-limit --yes` to keep the disk under the config file's `max_disposable`; --over-limit runs only the disposable pass. `mxv clean --all` runs three passes, in this order. The repair pass finishes each archive that stopped partway, as `mxv archive -w NAME` finishes it, and deletes the run files of a name that no workspace has and phase's run record and logs of a workspace id that no record holds, as `mxv repair --orphans` deletes them. It leaves the service data of removed workspaces, archives moved aside and the other broken records to a person. The note after the rows names the space that `mxv repair --orphans --dry-run` lists, and the broken records, whose next steps `mxv list` and `mxv list --archived` give. The disposable pass comes next. The archive pass archives each merged workspace as `mxv sweep` archives it, deleting its docker volumes and updating its board mounts, and then each workspace that has been idle for longer than the config file's `archive_idle`, which is 14d by default and which `archive_idle = "0"` turns off, as `mxv archive` archives it by default, keeping its docker volumes. The archive also deletes browser-test output, as `mxv archive --yes` does; the disposable pass does not. The archive pass never archives a pinned workspace, checks an idle workspace again just before it archives it, and leaves the disposable pass to the workspaces that it does not archive. A workspace whose archive refuses stays, gets the disposable pass, and its row names the refusal and `mxv archive --workspace NAME --dry-run`, which says what an archive of it does or what stops it. `mxv restore NAME` brings an archived workspace back, so --yes allows the archive pass. `mxv clean NAME...` runs the disposable and archive passes for the named workspaces. The run plans every pass and asks one question before it changes anything, and --dry-run lists every pass's rows and deletes and archives nothing. Its merged check still runs `git fetch` of origin, which updates each checkout's remote-tracking branches. --expire runs only the expiry pass, which deletes each finished archive older than the config file's `retain` (30d by default). Set `retain = "0"` to turn off expiry. This deletes archives the same way as `mxv remove --archived NAME --delete-volumes`. It keeps archives that hold commits, uncommitted work, stashes or branches found nowhere else. With names, it considers only those archives, and a name is no way round a check: an archive that stays has a row that says why. `--yes` with --expire allows this deletion, which `mxv restore` cannot undo; --all never deletes an archive, and its note counts those that `mxv clean --expire` would delete and names `mxv clean --expire --dry-run`, which lists them.

### Arguments

- `<NAME>`: The workspaces, or with --expire the archives, separated by spaces. Required, or give one of `--all`, `--over-limit` and `--expire` in its place. Takes more than one value.
- `--all`: Run every pass for every workspace. Required, or give one of `<NAME>`, `--over-limit` and `--expire` in its place.
- `--over-limit`: Clean idle workspaces, oldest first, down to the config file's max\_disposable

  It stops once the disposable directories of every workspace take no more than that. Required, or give one of `<NAME>`, `--all` and `--expire` in its place.
- `--expire`: Delete archives, all or named, older than retain in the config file (30d by default), after one question; --all deletes none. Required, or give one of `<NAME>`, `--all` and `--over-limit` in its place.
- `--idle <AGE>`: How long an idle checkout has been unmodified

  It is an age such as 7d, 36h or 0s, and defaults to the config file's clean\_idle, or else 7d.
- `--disposable`: With --yes, also delete the paths that only mxv.toml declares disposable

  \--yes alone keeps each path that only a repository's own mxv.toml declares disposable, because no person confirmed it.
- `--dry-run`: Report what the command would change, and change nothing
- `--yes`: Proceed without asking for confirmation

### Examples

Print what cleaning every idle workspace would delete.

```sh
mxv clean --all --dry-run
```

### Columns

- `name`: The workspace's name.
- `state`: `finished` when the run finished an archive that stopped partway, `cleaned` when it deleted the workspace's disposable directories, `archived` when it archived the workspace, `deleted` when it deleted an expired archive for good, `would_finish`, `would_clean`, `would_archive` or `would_delete` on a dry run, or `kept`.
- `freed`: The bytes that the run freed, measured before and after each deletion, or the bytes that the disposable directories take on a dry run, which is 0 for a workspace that the run kept. For an archived workspace it is the bytes that its directory took, and for a deleted archive the bytes that its files and its service data took, without its docker volumes. A file with a hard link outside the deleted directory frees nothing.
- `disposable`: The bytes that the workspace's disposable directories took on disk before the run.
- `modified`: When a file or directory of the workspace's checkouts outside the disposable directories, or a commit or staged change, last changed, or null when none exists.
- `reason`: Why the run kept the workspace's disposable directories, or some of them, or why it archived the workspace or deleted or kept the archive, or null.
- `warnings`: Why a checkout's disposable set holds fewer globs than its `mxv.toml` declares, such as an invalid manifest, or null.

### Columns that `--long` adds

- `paths`: Each disposable path that the run deleted, or would delete, with its checkout's name in front, such as `app: target/`.
- `skipped`: Each path that the disposable set matches and that the run kept, with the reason, such as a directory that holds a `.git` entry.
- `manifest_paths`: The paths of `paths` that only the repository's own `mxv.toml` declares disposable, which the prompt named.
- `volumes`: The docker volumes that the run deleted with an expired archive, or would delete.
- `services`: The directory of the workspace's service data, such as its local databases, that the run deleted with an expired archive, or would delete, or null when it has none.
- `secrets`: How many Keychain items the run deleted with an expired archive, which is 0 on a dry run, because mxv reads no Keychain before it deletes.
- `ignored`: The ignored files, such as `app/.env`, that the run deleted with an expired archive, or would delete.

Effects: destructive, idempotent, closed-world.

Writes: reports each item and exits 1 when any item fails.

## `mxv sweep`

Archive the workspaces whose change has merged, delete their build output and docker volumes, and report the disk space that this freed.

A workspace counts as merged when it is live, no checkout has uncommitted changes, a stash or a detached `HEAD`, at least one checkout holds a commit of its own, and each such checkout's branch is merged. A branch is merged when, after `git fetch` of origin, its commits are all in the branch that the checkout started from and origin's branch of the same name holds the checkout's `HEAD`, or when `gh pr list` shows a pull request of that branch, merged into the branch that the checkout started from, whose head is the checkout's `HEAD`, which is how a squash merge appears. A branch that nobody pushed to origin and that only moved along its base, such as after `git pull`, is not merged. When the fetch fails, or `gh` is missing, fails or is not signed in, mxv keeps the workspace, and its row says that mxv could not check the merge and why. The archive is the archive of `mxv archive --delete-volumes`: it keeps each checkout's commit for `mxv restore`, stops the workspace's units, deletes its directory, build output, browser-test output and docker volumes, and refuses what `mxv archive` refuses, such as a workspace that a shell or editor works in, which stays and has a row that says why. After each archive, mxv runs `board -C <board> mount update <path>` for each board mount that `mxv new --board-mount` recorded for the workspace, and a failed update prints a warning that names the command to run again. `mxv new` runs the same sweep before it makes a workspace, without a question, unless `--no-sweep` is given. Both name each workspace that they archived, the space that it freed, and the `mxv restore` command that brings it back. That sweep keeps the workspace whose name `mxv new` was given, and it starts no new decision 45 seconds after it began, so each workspace that it has not reached by then stays for a later `mxv sweep`. A decision that has started runs to the end of its own fetch and `gh` deadlines.

### Arguments

- `--dry-run`: Report what the command would change, and change nothing
- `--yes`: Proceed without asking for confirmation

### Examples

Print which merged workspaces sweeping would archive and the space that this frees.

```sh
mxv sweep --dry-run
```

### Columns

- `name`: The workspace's name.
- `state`: `archived` when the run archived the workspace, `would_archive` on a dry run, `already_archived` when an earlier run had archived it, or `kept`.
- `freed`: The bytes that the workspace's directory took before the archive deleted it, or take on a dry run, and 0 for a workspace that the run kept or that an earlier run had archived. The archive keeps the ignored files of its checkouts in a tar outside the directory, so the disk frees a little less.
- `reason`: Why the run kept the workspace, or what failed after the archive deleted the workspace's directory, or null.

### Columns that `--long` adds

- `uncommitted`: The folder of each checkout whose uncommitted work the archive kept as work-in-progress commits. `mxv restore` puts the work back uncommitted.
- `warnings`: What the archive could not read or finish, one sentence for each.
- `board_mounts`: Each board mount whose update the run ran, such as `/repos/multiverse in /Users/you/board`.
- `mount_failures`: Each board mount update that failed, with the command that runs it again.

Effects: destructive, idempotent, closed-world.

## `mxv reclaim`

Stop idle workspaces to free memory, or delete their build output and archive them to free disk, until the need is met.

With --need memory=SIZE, a running workspace is idle when it is not pinned, no process outside phase has its working directory inside the workspace's directory, and neither a file, commit or staged change of its checkouts nor an mxv command that named it changed within the idle age. `mxv exec` and `mxv logs --follow` name the workspace again every few minutes while they run. mxv stops the idle workspaces that were active least recently, one by one, until the resident memory of their processes, measured before the stop, covers the need, or until none is left. On Linux the memory of their containers counts too; on macOS mxv reports it separately and leaves it out, because Docker Desktop's virtual machine keeps the memory that stopped containers free for a while. Each stop is the stop of `mxv down`, which mxv makes while it holds the workspace's lock, after it checks again that the workspace is still idle. mxv marks each stopped workspace, `mxv status` reports the mark, and `mxv up` without names starts the same units again. mxv measures idle time on the wall clock, so time that the machine spends asleep counts as idle, and after the clock moves back a workspace whose recorded times lie ahead of it counts as in use until the clock passes them. With --need disk=SIZE, mxv runs the passes of `mxv clean --all` and stops after the pass that meets the need. It finishes the archives that stopped partway and deletes the derived state that no record names, then deletes the disposable directories of idle workspaces as `mxv clean --over-limit` does, oldest first, and keeps each path that only a repository's own mxv.toml declares disposable, and then archives the workspaces idle for longer than `archive_idle`, those unchanged longest first, keeping their docker volumes. Its archives keep browser-test output, unless a glob of your config file or of a trusted workspace manifest declares it. It skips the merged check of `mxv clean`, which fetches origin and asks `gh`, so a load manager gets its answer without waiting on the network. Nothing runs in the background, so a load manager runs the command when the machine runs short.

### Arguments

- `--need <NEED>`: What to free: memory=SIZE or disk=SIZE, such as memory=2GiB. Required.
- `--idle <AGE>`: How long a workspace must go unused to count as idle, at least 10m, such as 2h; it defaults to the config file's stop\_idle, or else 2h, for memory, and to clean\_idle, or else 7d, for disk
- `--disposable`: With a disk need, also delete the paths that only mxv.toml declares disposable

  Without it, reclaim keeps each path that only a repository's own mxv.toml declares disposable, because no person confirmed it. A memory need deletes nothing, so it ignores this flag.
- `--dry-run`: Report what the command would change, and change nothing

### Examples

Print which idle workspaces stopping would free 2 GiB of memory.

```sh
mxv reclaim --need memory=2GiB --dry-run
```

### Columns

- `name`: The workspace's name.
- `state`: `stopped`, `would_stop`, `cleaned`, `would_clean`, `finished`, `would_finish`, `archived`, `would_archive` or `kept`.
- `freed`: The bytes that the run freed, or would free on a dry run, which is 0 for a workspace that it kept. For memory it is the resident memory of the workspace's processes, measured before the stop, and on Linux of its containers too.
- `containers`: For memory, the resident memory of the workspace's containers, measured before the stop, and 0 for a workspace that the run kept or a disk need. On macOS Docker Desktop's virtual machine keeps the memory that stopped containers free for a while, so freed leaves it out there.
- `active`: How long ago the workspace was last active: its checkouts changed or an mxv command named it. It is null when neither happened, and for a workspace that the run kept without measuring.
- `reason`: Why the workspace counts as idle, for one that the run stopped or cleaned, or why the run kept it.

Effects: destructive, idempotent, closed-world.

Writes: reports each item and exits 1 when any item fails.

## `mxv pin`

Keep mxv reclaim from stopping a workspace

### Arguments

- `-w`, `--workspace <WORKSPACE>`: The workspace, which defaults to the one that holds the current directory

### Examples

Keep mxv reclaim from stopping the workspace reading-list.

```sh
mxv pin -w reading-list
```

Effects: additive, idempotent, closed-world.

## `mxv unpin`

Let mxv reclaim stop a workspace again while it is idle

### Arguments

- `-w`, `--workspace <WORKSPACE>`: The workspace, which defaults to the one that holds the current directory

### Examples

Let mxv reclaim stop the workspace reading-list while it is idle.

```sh
mxv unpin -w reading-list
```

Effects: additive, idempotent, closed-world.

## `mxv ports`

Manage the host ports that a workspace holds

### Commands

- [`mxv ports reset`](#mxv-ports-reset): Give a stopped workspace new host ports, each different from the port it held

## `mxv ports reset`

Give a stopped workspace new host ports, each different from the port it held

### Arguments

- `-w`, `--workspace <WORKSPACE>`: The workspace, which defaults to the one that holds the current directory
- `<PORT>`: The ports of the manifest to reallocate, which default to every port. Takes more than one value.

### Examples

Give the workspace reading-list a new host port for api.

```sh
mxv ports reset -w reading-list api
```

### Columns

- `name`: The port's name in the manifest.
- `port`: The host port that the workspace holds for it.

Effects: destructive, not idempotent, closed-world.

Writes: applies all items or none.

## `mxv proxy`

Serve the routes that workspaces declare at stable names

### Commands

- [`mxv proxy status`](#mxv-proxy-status): Show whether the proxy runs, and each route that a workspace declares
- [`mxv proxy start`](#mxv-proxy-start): Start the proxy, and load the routes of every workspace
- [`mxv proxy stop`](#mxv-proxy-stop): Stop the proxy; the next `mxv up` of a workspace with routes starts it again
- [`mxv proxy trust`](#mxv-proxy-trust): Ask a person to trust the proxy's certificate authority, so browsers accept its certificates
- [`mxv proxy install`](#mxv-proxy-install): Start the proxy and ask a person to trust its authority; safe to run again
- [`mxv proxy check`](#mxv-proxy-check): Say what the proxy still needs; it changes nothing
- [`mxv proxy forward`](#mxv-proxy-forward): Serve the routes' names without a port on a Mac

## `mxv proxy status`

Show whether the proxy runs, and each route that a workspace declares

### Examples

List the routes and say whether the proxy runs.

```sh
mxv proxy status
```

### Columns

- `route`: The route's name in the workspace's `routes`.
- `workspace`: The workspace that declares the route.
- `url`: The URL that serves the route, or `(not served)` when another workspace's name makes the same host label.
- `unit`: The process or container that listens on the route's port, or null when no unit does.
- `state`: The state of the unit: `running`, `stopped`, and so on, or why the route has no unit.

Effects: read-only, closed-world.

Children: one indented line under a route for each extra host name it serves, which says when the name does not resolve to this machine, and for a route or name that the proxy does not serve, which says which workspace keeps it.

## `mxv proxy start`

Start the proxy, and load the routes of every workspace

### Examples

Start the proxy, or load the current routes into it.

```sh
mxv proxy start
```

### Columns

- `route`: The route's name in the workspace's `routes`.
- `workspace`: The workspace that declares the route.
- `url`: The URL that serves the route, or `(not served)` when another workspace's name makes the same host label.
- `unit`: The process or container that listens on the route's port, or null when no unit does.
- `state`: The state of the unit: `running`, `stopped`, and so on, or why the route has no unit.

Effects: additive, idempotent, open-world.

Children: one indented line under a route for each extra host name it serves, which says when the name does not resolve to this machine, and for a route or name that the proxy does not serve, which says which workspace keeps it.

## `mxv proxy stop`

Stop the proxy; the next `mxv up` of a workspace with routes starts it again

### Examples

Stop the proxy.

```sh
mxv proxy stop
```

### Columns

- `route`: The route's name in the workspace's `routes`.
- `workspace`: The workspace that declares the route.
- `url`: The URL that serves the route, or `(not served)` when another workspace's name makes the same host label.
- `unit`: The process or container that listens on the route's port, or null when no unit does.
- `state`: The state of the unit: `running`, `stopped`, and so on, or why the route has no unit.

Effects: destructive, idempotent, closed-world.

Children: one indented line under a route for each extra host name it serves, which says when the name does not resolve to this machine, and for a route or name that the proxy does not serve, which says which workspace keeps it.

## `mxv proxy trust`

Ask a person to trust the proxy's certificate authority, so browsers accept its certificates

### Examples

Install the proxy's local certificate authority in the system trust store.

```sh
mxv proxy trust
```

Effects: additive, idempotent, open-world.

## `mxv proxy install`

Start the proxy and ask a person to trust its authority; safe to run again

### Examples

Start the proxy and trust its certificate authority, which a person at a terminal confirms.

```sh
mxv proxy install
```

Effects: additive, idempotent, open-world.

## `mxv proxy check`

Say what the proxy still needs; it changes nothing

### Examples

Say whether Caddy, its addresses, the authority and each extra host name are set up.

```sh
mxv proxy check
```

### Columns

- `check`: What the row checks.
- `state`: `ok`, `missing` for something that `mxv proxy install` or the person sets up, `failed` for something that is wrong, or `unknown` when mxv cannot tell.
- `detail`: What mxv found.

Effects: read-only, closed-world.

Children: one indented line under a row, such as the line to add to /etc/hosts for an extra host name that does not resolve to this machine.

## `mxv proxy forward`

Serve the routes' names without a port on a Mac

### Commands

- [`mxv proxy forward install`](#mxv-proxy-forward-install): Install the forwarder, or bring it up to date; a person types the password for sudo
- [`mxv proxy forward remove`](#mxv-proxy-forward-remove): Remove the forwarder; a person types the password for sudo

## `mxv proxy forward install`

Install the forwarder, or bring it up to date; a person types the password for sudo

### Examples

Serve each route's name at ports 80 and 443 on a Mac, so its URL has no port.

```sh
mxv proxy forward install
```

Effects: additive, idempotent, open-world.

## `mxv proxy forward remove`

Remove the forwarder; a person types the password for sudo

### Examples

Remove the forwarder, so each URL carries the HTTPS port again.

```sh
mxv proxy forward remove
```

Effects: destructive, idempotent, open-world.

## `mxv commands`

Explore mxv's commands

### Commands

- [`mxv commands list`](#mxv-commands-list): List a branch of mxv's commands with their arguments, examples and columns

## `mxv commands list`

List a branch of mxv's commands with their arguments, examples and columns

### Arguments

- `<PATH>`: The names of the commands below the root that lead to the branch, such as `books list`. Takes more than one value.
- `--limit <N>`: Print at most this many rows; without it, text prints at most 20. Default: `25`.
- `--all`: Print every row

### Examples

List every command.

```sh
mxv commands list
```

### Columns

- `path`: The command line that runs the command, such as `shelf books list`.
- `about`: The command's one-line description, or its full description when it has no one-line description.

Effects: read-only, closed-world.

## `mxv schemas`

Explore the JSON documents that mxv prints

### Commands

- [`mxv schemas list`](#mxv-schemas-list): List the JSON documents that mxv prints, with a description of each
- [`mxv schemas show`](#mxv-schemas-show): Print the JSON Schema of each document

## `mxv schemas list`

List the JSON documents that mxv prints, with a description of each

### Arguments

- `--limit <N>`: Print at most this many rows; without it, text prints at most 20. Default: `25`.
- `--all`: Print every row

### Examples

List every document that mxv prints.

```sh
mxv schemas list
```

### Columns

- `id`: The document's id, such as `shelf/books-list/v1`, which `schemas show` takes.
- `kind`: output when a command prints the document with its schema id, unwrapped when a command prints it without the envelope that holds its schema id, and file when it is a file format that users write and no command prints.
- `form`: stream when a command prints the document as a stream, one document on each line as each row arrives, and document when a command prints it once or it is a file format.
- `description`: What the document holds, in one line.

### Columns that `--long` adds

- `commands`: The command lines that print the document. It is empty for the failure document, which every command prints when it fails with --json, and for a file format.

Effects: read-only, closed-world.

Text: one line per row, `<ID>`; --fields and --long print a table.

## `mxv schemas show`

Print the JSON Schema of each document

### Arguments

- `<ID>`: The ids of the documents that `schemas list` lists, separated by spaces. Required. Takes more than one value.

### Examples

Print the JSON Schema of the document that schemas list prints.

```sh
mxv schemas show mxv/schemas-list/v1
```

### Columns

- `id`: The document's id, such as `shelf/books-list/v1`.
- `schema`: The document's 2020-12 JSON Schema.

Effects: read-only, closed-world.

## `mxv self`

Review mxv's own use

### Commands

- [`mxv self usage`](#mxv-self-usage): Report the patterns in mxv's usage log where callers waste effort
- [`mxv self figures`](#mxv-self-figures): Work with the figures of each command in mxv's usage log
- [`mxv self runs`](#mxv-self-runs): Work with each run in mxv's usage log

## `mxv self usage`

Report the patterns in mxv's usage log where callers waste effort

### Arguments

- `--since <DURATION>`: How far back to read the usage log, such as 12h, 7d or 2w. Default: `7d`.
- `--log <FILE>`: Read this usage log instead of the tool's own
- `--exclude-program <NAME>`: Leave out the runs that a program with this name marked, such as a test runner. Takes more than one value.
- `--limit <N>`: Print at most this many rows; without it, text prints at most 20. Default: `25`.
- `--all`: Print every row

### Examples

Report the findings of the last 7 days.

```sh
mxv self usage
```

### Columns

- `finding`: What the pattern is.
- `runs`: The runs that show the pattern.
- `command`: The command path below the tool's name, such as `books show`, or the tool's name for its root command.
- `suggestion`: What the pattern suggests, or the figure that raised it.

Effects: read-only, closed-world.

## `mxv self figures`

Work with the figures of each command in mxv's usage log

### Commands

- [`mxv self figures list`](#mxv-self-figures-list): List the figures of each command in mxv's usage log

## `mxv self figures list`

List the figures of each command in mxv's usage log

### Arguments

- `--since <DURATION>`: How far back to read the usage log, such as 12h, 7d or 2w. Default: `7d`.
- `--log <FILE>`: Read this usage log instead of the tool's own
- `--exclude-program <NAME>`: Leave out the runs that a program with this name marked, such as a test runner. Takes more than one value.
- `--context <LABEL>`: Keep only the runs that reported this context, such as project. Takes more than one value.
- `--limit <N>`: Print at most this many rows; without it, text prints at most 20. Default: `25`.
- `--all`: Print every row

### Examples

Print the figures of each command over the last 7 days.

```sh
mxv self figures list
```

### Columns

- `command`: The command path below the tool's name, such as `books show`, or the tool's name for its root command.
- `runs`: The runs that did not print a help page.
- `help_pages`: The runs that printed the command's help page.
- `help_before`: The help pages that each run's session read since its last run that printed no help page, summed over the runs.
- `failed`: The runs that failed.
- `p50_out_bytes`: The median of the bytes that the runs wrote to standard output, by the nearest-rank method, or null when no run printed a result.
- `p95_out_bytes`: The 95th percentile of the bytes that the runs wrote to standard output, or null when no run printed a result.

### Columns that `--long` adds

- `refused`: The runs whose command line was refused.
- `p50_ms`: The median of the runs' wall time in milliseconds, by the nearest-rank method, or null when every run printed help.
- `p95_ms`: The 95th percentile of the runs' wall time in milliseconds, or null when every run printed help.
- `cut_short`: The runs whose output a listing or stream cut short, because it showed fewer rows than its total or the output budget stopped it.
- `typed_full`: The runs that typed `--full`.
- `typed_all`: The runs that typed `--all`.
- `typed_long`: The runs that typed `--long`.

Effects: read-only, closed-world.

## `mxv self runs`

Work with each run in mxv's usage log

### Commands

- [`mxv self runs list`](#mxv-self-runs-list): List each run in mxv's usage log, grouped by session
- [`mxv self runs export`](#mxv-self-runs-export): Print the records of mxv's usage log after a run, oldest first

## `mxv self runs list`

List each run in mxv's usage log, grouped by session

### Arguments

- `--since <DURATION>`: How far back to read the usage log, such as 12h, 7d or 2w. Default: `7d`.
- `--log <FILE>`: Read this usage log instead of the tool's own
- `--exclude-program <NAME>`: Leave out the runs that a program with this name marked, such as a test runner. Takes more than one value.
- `--context <LABEL>`: Keep only the runs that reported this context, such as project. Takes more than one value.
- `--limit <N>`: Print at most this many rows; without it, text prints at most 20. Default: `25`.
- `--all`: Print every row

### Examples

Print each run of the last 7 days, grouped by session.

```sh
mxv self runs list
```

### Columns

- `session`: The run's session, numbered from 1 in the order of each session's first run in the listing's window.
- `step`: The run's place in its session, from 1.
- `command`: The command path below the tool's name, such as `books show`, or the tool's name for its root command.
- `exit`: The run's exit code, or null when the run ended before it exited.
- `code`: The code of the run's failure or refusal, such as `shelf::books::not_found`, or null when the run recorded none.
- `ms`: The run's wall time in milliseconds.
- `out_bytes`: The bytes that the run wrote to standard output, or null when the run did not reach `finish`.

### Columns that `--long` adds

- `at`: When the run ended, in RFC 3339 to the second in UTC, such as `2026-10-11T11:56:40Z`.
- `caller`: The coding agent's id, such as claude-code, person or unknown.
- `flags`: The names of the flags that the caller typed, never their values.
- `help`: Whether the run printed a help page.
- `truncated`: Whether a listing or stream cut the run's output short.
- `trace`: The id of the W3C trace that the run belongs to, as 32 lowercase hex digits.
- `run`: The run's own span id, as 16 lowercase hex digits, which its child runs name as their parent.
- `parent`: The span id of the run's caller, as 16 lowercase hex digits, or null when the run started a new trace.
- `lock_ms`: The milliseconds that the run spent waiting to take locks, or 0 when the tool reported none.
- `context`: The label of the place where the run took place, or null when the tool reported none.

Effects: read-only, closed-world.

## `mxv self runs export`

Print the records of mxv's usage log after a run, oldest first

### Arguments

- `--after <RUN>`: Print only the records after the run with this span id, the `run` of the last record an earlier export printed
- `--log <FILE>`: Read this usage log instead of the tool's own

### Examples

Print every line of the usage log as JSON.

```sh
mxv self runs export --json
```

### Columns

- `gap`: Whether records may be missing before this one, because the run that `--after` named is no longer in the log, so the export printed every record the log holds. Only the first line of an export can be true.
- `record`: The record with every field and value that the usage log stores, including the run's span id under `run`, which `--after` takes, and the keyed hashes of the run's session and command line.

Effects: read-only, closed-world.

Output: one row per line as each arrives, and --json prints one JSON document per line.

Text: one line per row, `<RUN>  <COMMAND>  <EXIT>  [after a gap]`; --fields prints a table.

## `mxv skills`

Give agents mxv's skills

### Commands

- [`mxv skills install`](#mxv-skills-install): Install mxv's skills into each agent skills directory that exists
- [`mxv skills check`](#mxv-skills-check): Check that each installed copy of mxv's skills matches this mxv
- [`mxv skills print`](#mxv-skills-print): Print mxv's skill

## `mxv skills install`

Install mxv's skills into each agent skills directory that exists

### Arguments

- `--dir <DIR>`: Install into this skills directory in place of the agent skills directories
- `--force`: Replace a file or a link that install did not write with the skill's own folder

### Examples

Install mxv's skills into each agent skills directory that exists.

```sh
mxv skills install
```

Install mxv's skills, replacing a file or a link that install did not write.

```sh
mxv skills install --force
```

### Columns

- `state`: What install did: failed, skipped, written or unchanged.
- `skill`: The skill's name, which names its folder in each skills directory, such as `shelf`.
- `dirs`: The skills directories that share this copy, as named. Directories that resolve to one place through a symbolic link share one copy.
- `reason`: Why install skipped or failed, or what it replaced under --force, such as `linked to /src/shelf/skill`, or null.

### Columns that `--long` adds

- `path`: The SKILL.md file that install wrote or left, or the skill's other file whose write failed, at its real path.

Effects: additive, idempotent, closed-world.

## `mxv skills check`

Check that each installed copy of mxv's skills matches this mxv

### Arguments

- `--dir <DIR>`: Check this skills directory in place of the agent skills directories

### Examples

Report each agent skills directory where mxv's skills are missing or differ.

```sh
mxv skills check
```

### Columns

- `state`: Whether the copy is the binary's: missing, differs, unreadable, linked or current.
- `skill`: The skill's name, which names its folder in each skills directory, such as `shelf`.
- `dirs`: The skills directories that share this copy, as named. Directories that resolve to one place through a symbolic link share one copy.
- `reason`: Why the copy is missing a file, differs, cannot be read or is linked, such as `written by shelf 0.2.0`, `REFERENCE.md is missing` or `linked to /src/shelf/skill`, or null.

### Columns that `--long` adds

- `path`: The SKILL.md file that was checked, at its real path.

Effects: read-only, closed-world.

## `mxv skills print`

Print mxv's skill

### Examples

Print mxv's skill.

```sh
mxv skills print
```

Effects: read-only, closed-world.

## `mxv completion`

Set up mxv's completion in a shell

### Commands

- [`mxv completion install`](#mxv-completion-install): Install mxv's completion where the shell loads it
- [`mxv completion check`](#mxv-completion-check): Check that mxv's installed completion file matches this mxv
- [`mxv completion print`](#mxv-completion-print): Print mxv's completion registration script for a shell

## `mxv completion install`

Install mxv's completion where the shell loads it

### Arguments

- `--shell <SHELL>`: Install for this shell in place of the one that SHELL names. One of `bash`, `elvish`, `fish`, `powershell`, `zsh`.
- `--force`: Replace a file or a link that install did not write; a link's target stays as it is

### Examples

Install mxv's completion for fish.

```sh
mxv completion install --shell fish
```

Install it for zsh, replacing a file or a link that install did not write.

```sh
mxv completion install --shell zsh --force
```

### Columns

- `state`: What install did: failed, skipped, written or unchanged.
- `shell`: The shell: bash, elvish, fish, powershell or zsh.
- `path`: The completion file that install wrote or left. When the file is a link to a file that install wrote, the path of that file.
- `reason`: Why install skipped or failed, or what it replaced under --force, such as `linked to /path/to/target.fish`, or null.

Effects: additive, idempotent, closed-world.

## `mxv completion check`

Check that mxv's installed completion file matches this mxv

### Arguments

- `--shell <SHELL>`: Check the file of this shell in place of the one that SHELL names. One of `bash`, `elvish`, `fish`, `powershell`, `zsh`.

### Examples

Report zsh's completion file when it is missing or differs.

```sh
mxv completion check --shell zsh
```

### Columns

- `state`: Whether the file holds the script that install writes: missing, differs, unreadable, linked or current.
- `shell`: The shell: bash, elvish, fish, powershell or zsh.
- `path`: The completion file that was checked. When the file is a link to a file that install wrote, the path of that file.
- `reason`: Why the file differs, cannot be read or is linked, such as `linked to /path/to/target.fish`, or null.

Effects: read-only, closed-world.

## `mxv completion print`

Print mxv's completion registration script for a shell

### Arguments

- `--shell <SHELL>`: Print the script of this shell in place of the one that SHELL names. One of `bash`, `elvish`, `fish`, `powershell`, `zsh`.

### Examples

Print the registration script for fish.

```sh
mxv completion print --shell fish
```

Effects: read-only, closed-world.
