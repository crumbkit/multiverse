---
name: mxv
description: Create and operate mxv task workspaces. Use when starting isolated work across one or more repositories, running or testing an app in a workspace, resuming a workspace, or getting a workspace's ports or logs.
---

# Working in mxv workspaces

An mxv workspace gives a task its own clone of each repository, on a new branch
from the freshly fetched origin, and its own host ports. Work in one workspace
cannot change the source repository or another workspace.

Create a workspace when a task changes code, or runs an app that another
session may also be running. A task that only reads can use the existing
checkout.

Create one with `mxv new NAME --repo PATH`, repeating `--repo` for each
repository. Each is a folder in the workspace.
`mxv add -w NAME --repo PATH` adds a repository to an existing workspace.

`mxv up`, `mxv run`, `mxv exec`, `mxv status` and `mxv logs` act on the
workspace that holds the current directory. Pass `-w NAME` elsewhere.

## Choose the command that matches the job

| Job | Command | Behaviour |
| --- | --- | --- |
| Run the app | `mxv up [UNIT]...` | Builds and starts the processes and containers in `mxv.toml`, in dependency order, and returns once each is ready. `mxv restart [UNIT]...` builds, stops and starts them again, and `mxv down` stops them. |
| Run a job that finishes, such as tests | `mxv run TASK` | Starts the services the task needs, waits for them, runs it, exits with its code. TASK is a `[tasks.<name>]` of `mxv.toml` or a mise task, which needs no file. No TASK lists them. Never start a database yourself. |
| Run an ad hoc command, such as one test | `mxv exec -- COMMAND` | Runs on the host with the workspace's ports and every service's variables, in the current directory if that is inside a checkout, or at the top of `--repo FOLDER`. It needs no unit or `mxv.toml`, starts no services, and prints the command that does. |
| Run one command inside a running unit | `mxv exec UNIT -- COMMAND` | The command gets a host process's directory, variables and sandbox, or runs inside the container. |

If old data fails a test, `mxv down` stops the app and clears all
but PostgreSQL and MySQL.
Without a terminal, mxv ends what a task or command leaves running, so a server
belongs in `mxv.toml`.

## Check sign-ins before work starts

Each `[secrets.<name>]` table gives a `check` and a `sign_in`, or a `source`
that mxv reads. `mxv new`, `restore` and `up` warn once with each needed
sign-in and its approved `sign_in`. Pass it on, then run `mxv preflight`
after they sign in. Only a person approves checks, at a terminal.

## Resume a workspace and read its state

- `mxv list` names the workspaces. `mxv cd NAME && cd "$(mxv cd NAME)"` resumes
  one. A failed `mxv cd` leaves the shell where it was, so join the next command
  with `&&`. `mxv cd NAME FOLDER` prints one checkout's directory.
- `mxv list --json --fields name,id` lists each id.
- When `mxv list` or `mxv status` finds a broken record, take the steps that
  it prints as `Next:`, or that `--json` holds in `next`. Leave a step that
  says `let a person at a terminal` to the person, and quote what it deletes.
- `mxv status` reports each unit's state and the ports it receives or
  publishes. `mxv show NAME` reports the host port for each named port.
- `mxv logs UNIT` prints a unit's last 50 log lines, and
  `--follow` keeps printing new ones.

## Finish with a workspace

- `mxv archive -w NAME` puts a finished workspace away and keeps each
  checkout's commit, and `mxv restore NAME` rebuilds it at those commits.
  `mxv list --archived` lists the archives. `mxv sweep` archives workspaces
  whose change merged.
- `mxv remove NAME` removes a workspace's clones, branches and record. It refuses while a checkout holds unpushed or uncommitted work.

## Complete mxv's commands in a shell

`mxv completion install` writes the completion where your shell loads it, with
`--shell bash|zsh|fish` when `SHELL` does not name it.

## Run heavy jobs through deadband

`mxv up`, `mxv restart`, `mxv run` and `mxv exec -- COMMAND` ask deadband for a
place themselves, so never wrap them in `deadband run`; inside it, builds lose
deadband's thread limits. `mxv exec --no-gate -- COMMAND` asks deadband
nothing, for a light or interactive command.
`mxv exec UNIT -- COMMAND` does not ask deadband, so run a heavy command with
`mxv exec -- COMMAND` instead. Where deadband runs, start every other
heavy job with `deadband run --label <label> -- <command>`.

## When mxv up asks for permissions or secrets

mxv fails with `mxv::permissions::not_granted` and changes nothing, or names
unapproved secrets and starts the rest. `mxv grant --list NAME` shows both.
Never retry: only a person approves, at a terminal, with `mxv grant NAME`.
Quote the list. Go on if it skips nothing and lists only secrets marked
"it starts without it".
`mxv down UNIT` fails with `mxv::process::still_needed` when a running unit
depends on UNIT; name the dependants too to stop them all.

## Keep this skill current

`mxv skills install` writes this skill into each agent skills directory that
exists, and `mxv skills check` exits with 1 when a copy is missing or differs.

## Reach the workspace's other services

To reach your workspace's services, run `mxv status --json --fields checkout,name,state,ready,endpoints,log` instead of reading another checkout's files. A unit that is not `running` serves nothing.
`mxv needs -w NAME --json` says which checkout meets each need and the URL it set.
When `mxv up` names a missing checkout, run `mxv add --needed --dry-run`, then `mxv add --needed` with the units stopped.

## Find everything else in the tool

`mxv commands list --all` lists every command, and `mxv <command> --help`
describes one. `--json` prints JSON, and `mxv schemas list` and
`mxv schemas show <ID>` describe its documents. Before you write `mxv.toml`,
read `mxv schemas show mxv/manifest/v1`: every key and the main rules.

## Stable names for HTTP ports

When the manifest lists `routes`, `mxv up` serves each at
`https://<port>.<workspace>.mxv.localhost`, and `mxv proxy status` lists the
URLs. Open those names instead of `localhost:<port>`. A warning from `up` that
carries a `mxv::proxy::` code leaves the units running; report it. Never run
`mxv proxy trust` or `mxv proxy install`: they raise a system password prompt
that only the person can answer, so tell the person to run `mxv proxy install`.
`mxv proxy check` only reads, and lists what the proxy still needs. A unit that
listens on a route can list more names in `hosts`; when one does not resolve to
this machine, `mxv up` prints the line for the person to add to `/etc/hosts`,
and you never edit that file. Host processes and tasks receive `MXV_DOMAIN`,
`MXV_HOST_<PORT>` and `MXV_URL_<PORT>`, and a process that listens on a route
receives `MXV_HOST` and `MXV_URL`; use them in place of a hard-coded name.
