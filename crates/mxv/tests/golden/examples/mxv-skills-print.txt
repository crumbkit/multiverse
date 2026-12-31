---
name: mxv
description: Create and operate mxv task workspaces. Use when starting isolated work across one or more repositories, running or testing an app in a workspace, resuming a workspace, or getting a workspace's ports or logs.
---

# Working in mxv workspaces

An mxv workspace gives a task its own clone of each repository, on a new or
existing branch, and its own host ports. Work in one workspace cannot change
the source repository or another workspace.

Create a workspace when a task changes code, or runs an app that another
session may run too. A task that only reads needs none.

Create one with `mxv new NAME --repo PATH`, repeating `--repo` for each
repository. Each is a folder in it. PATH can be
`github.com/acme/app` too.
`mxv add -w NAME --repo PATH` adds a repository to an existing workspace.
`mxv new NAME --from PATH` also checks out each repository that the
`[workspace]` table of its committed `mxv.toml` lists.

To fix or review work already on origin, run
`mxv new NAME --repo PATH --branch BRANCH`, or `--pr NUMBER` for a pull request.
The clone is on that branch, and `git push` updates it. Finish a review
workspace too; the sweep keeps one without commits of its own.

`mxv up`, `mxv run`, `mxv exec`, `mxv status` and `mxv logs` act on the
workspace that holds the current directory. Pass `-w NAME` elsewhere.

## Choose the command

| Job | Command | Behaviour |
| --- | --- | --- |
| Run the app | `mxv up [UNIT]...` | Builds and starts the processes and containers in `mxv.toml`, in dependency order, and returns once each is ready. `mxv restart [UNIT]...` builds, stops and starts them again, and `mxv down` stops them. |
| Run a job that finishes, such as tests | `mxv run TASK` | Starts the services the task needs, waits for them, runs it, exits with its code. TASK is a `[tasks.<name>]` of `mxv.toml` or a mise task. No TASK lists them. Never start a database yourself. List its secrets in `secrets`; never fetch or print one. |
| Run an ad hoc command, such as one test | `mxv exec -- COMMAND` | Runs on the host with the workspace's ports and every service's variables, in the current directory if inside a checkout or at the top of `--repo FOLDER`. It needs no unit or `mxv.toml`, starts no services, and prints the command that does. |
| Run one command inside a running unit | `mxv exec UNIT -- COMMAND` | The command gets a host process's directory, variables and sandbox, or runs inside the container. |

If old data fails a test, `mxv down` stops the app and clears all
but PostgreSQL and MySQL. A process `left out` blocks only `mxv up`.
Without a terminal, mxv ends what a task or command leaves running; put servers
in `mxv.toml`.

## Check sign-ins first

Each `[secrets.<name>]` table gives a `check` and a `sign_in`, or a `source`
that mxv reads. `mxv new`, `restore` and `up` warn once with each needed
sign-in and its approved `sign_in`. Pass it on, then run `mxv preflight`
after they sign in. Only a person approves checks, at a terminal.

## Resume a workspace and read its state

- `mxv list --all` names every workspace. `mxv cd NAME && cd "$(mxv cd NAME)"`
  resumes one. A failed `mxv cd` leaves the shell where it was, so join with
  `&&`. `mxv cd NAME FOLDER` prints one checkout's directory.
- `mxv list --all --json --fields name,id` lists each id.
- When `mxv list` or `mxv status` finds a broken record, take the steps
  after `Next:`, or in `next` of `--json`. Leave a step that
  says `let a person at a terminal` to the person, and quote what it deletes.
- `mxv status` reports each unit's state and address, and `mxv show NAME` the host
  port of each named port.
- `mxv logs UNIT` prints its last 50 lines, and `--follow` new ones too.

## Finish with a workspace

Run `mxv down -w NAME && mxv archive NAME`, with no dry run first.
`mxv restore NAME` brings back all but build output and browser-test output that
`mxv.toml` declares. If more would go, archive changes nothing and asks:
`--dry-run` names it. Ask a person. If it stops, repeat `mxv archive NAME`.
Use `mxv remove NAME` only to delete work.

## Run heavy jobs through deadband

`mxv up`, `mxv restart`, `mxv run` and `mxv exec -- COMMAND` ask deadband for a
place themselves, so never wrap them in `deadband run`; inside it, builds lose
its thread limits. With `--now` they start at once. Keep to the queue, and use
`--now` only when a person asks for it. `mxv exec UNIT -- COMMAND` never asks,
so run a heavy one with `mxv exec -- COMMAND`. Where deadband runs, start
other heavy jobs with `deadband run --label <label> -- <command>`.

## When mxv asks for permissions or secrets

mxv fails with `mxv::permissions::not_granted` and changes nothing, or names
unapproved secrets and starts the rest. `mxv grant --list NAME` shows both.
Never retry: only a person approves at a terminal with `mxv grant NAME`.
Quote it. Go on if it skips only tasks and lists only tasks' secrets or,
with `--verbose`, "it starts without it". A task stops only itself.
`mxv down UNIT` fails with `mxv::process::still_needed` when a running unit
depends on UNIT; name the dependants too.

## Keep this skill current

`mxv skills install` writes this skill into each agent skills directory that
exists, and `mxv skills check` exits with 1 when a copy is missing or differs.

## Reach the workspace's other services

Run `mxv status --json --fields checkout,name,state,ready,endpoints,log` instead of reading another checkout's files. A unit that is not `running` serves nothing.
`mxv needs -w NAME --json` says which checkout meets each need and the URL it set.
When `mxv up` names a missing checkout, run `mxv add --needed --dry-run`, then `mxv add --needed` with the units stopped.

## Find everything else

<!-- crumbkit:generated lists -->
`mxv commands list` prints the first 20 top-level groups with the number of commands in each, and `mxv commands list --all` prints one row for each command. `mxv commands list --all --json --full` adds each command's arguments, examples and columns. `mxv schemas list` prints the first 20 document ids, one on each line, and `mxv schemas list --all` prints every one. `mxv schemas show <ID>...` prints the JSON Schema of each.
<!-- /crumbkit:generated lists -->

Schemas describe `--json` output. `mxv <command> --help` describes a command.
Before you write `mxv.toml`, read `mxv schemas show mxv/manifest/v1`.
`{port.<name>}` works only in a process's `env`. A `multiverse/url` bind gives a
process its own URL.

## Stable names for HTTP ports

When the manifest lists `routes`, `mxv up` serves each at
`https://<port>.<workspace>.mxv.localhost`, and `mxv proxy status` lists the
URLs. Open them instead of `localhost:<port>`. An `mxv up` warning with a
`mxv::proxy::` code leaves the units running; report it. Never run
`mxv proxy trust` or `mxv proxy install`: only the person can answer the
password prompt, so tell them to run `mxv proxy install`.
`mxv proxy check` lists what the proxy still needs. A unit on a route can list
more names in `hosts`; when one does not resolve to this machine, `mxv up`
prints the line that the person adds to `/etc/hosts`. Never edit that file. Host
processes and tasks receive `MXV_DOMAIN`, `MXV_HOST_<PORT>` and
`MXV_URL_<PORT>`, and a process on a route receives `MXV_HOST` and `MXV_URL`; use those names.
