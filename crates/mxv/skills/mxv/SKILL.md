---
name: mxv
description: Create and operate mxv task workspaces. Use when starting isolated work across one or more repositories, running or testing an app in a workspace, resuming a workspace, or getting a workspace's ports or logs.
---

# Working in mxv workspaces

An mxv workspace gives a task its own clone of each repository, on a new branch
from the freshly fetched origin, and its own host ports. Work in one workspace
cannot change the source repository or another workspace.

Create a workspace when a task changes code, or runs an app that another
session may also be running. A task that only reads a repository can use the
existing checkout.

Create one with `mxv new NAME --repo PATH`, repeating `--repo` for each
repository. Each repository becomes a folder inside the workspace directory.
`mxv add -w NAME --repo PATH` adds a repository to an existing workspace.

`mxv up`, `mxv run`, `mxv exec`, `mxv status` and `mxv logs` act on the
workspace that holds the current directory. Pass `-w NAME` from anywhere else.

## Choose the command that matches the job

| Job | Command | Behaviour |
| --- | --- | --- |
| Run the app | `mxv up [UNIT]...` | mxv builds and starts the processes and containers in `mxv.toml`, in dependency order, and returns once each is ready. `mxv restart [UNIT]...` builds them, stops them and starts them again, and `mxv down` stops them. |
| Run a job that finishes, such as tests | `mxv run TASK` | mxv runs a task from `[tasks.<name>]` in `mxv.toml` or a mise task of a checkout, and exits with its exit code. A repository with mise tasks needs no `mxv.toml`. `mxv run` with no task lists the tasks. |
| Run an ad hoc command, such as one test or a script | `mxv exec -- COMMAND` | mxv runs the command on the host with the workspace's ports and every service's variables, in the current directory when that is inside a checkout. It needs no running unit and no `mxv.toml`, and it starts no services, so run `mxv up` first when the command talks to them. `mxv exec --repo FOLDER -- COMMAND` runs it at the top of that checkout. |
| Run one command inside a running unit | `mxv exec UNIT -- COMMAND` | The command gets a host process's directory, variables and sandbox, or runs inside the container. The unit must be running. |

## Check sign-ins before work starts

Each `[secrets.<name>]` table gives a `check` and a `sign_in`, or a `source`
that mxv reads. `mxv new`, `restore` and `up` warn once with each needed
sign-in and its approved `sign_in`. Pass it on, then run `mxv preflight`
after they sign in. Only a person approves checks, at a terminal.

## Resume a workspace and read its state

- `mxv list` names the workspaces, and `cd "$(mxv cd NAME)"` resumes one.
  `mxv cd NAME FOLDER` prints the directory of one checkout.
- `mxv list --json --fields name,id` lists each id.
- When `mxv list` or `mxv status` finds a broken record, take the steps that
  it prints as `Next:`, or that `--json` holds in `next`. Leave a step that
  says `let a person at a terminal` to the person, and quote what it deletes.
- `mxv status` reports each unit's state and the ports it receives or
  publishes. `mxv show NAME` reports the host port for each named port.
- `mxv logs UNIT` prints a unit's last 50 log lines, and
  `mxv logs UNIT --follow` keeps printing new ones.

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
`mxv exec -- COMMAND` instead. On a machine that runs deadband, start every
other heavy job with `deadband run --label <label> -- <command>`.

## When mxv up asks for permissions

`mxv up`, `mxv restart` and `mxv exec UNIT` refuse with
`mxv::permissions::not_granted` when a unit is new or asks for more
permissions than a person granted its repository, and change nothing. Only a
person at a terminal can grant, with `mxv up` or `mxv grant --all`, so hand
that step to the person and quote what the failure lists.
`mxv down UNIT` fails with `mxv::process::still_needed` when a running unit
depends on UNIT; name the dependants too to stop them all.

## Keep this skill current

mxv embeds this skill. `mxv skills install` writes it into each agent skills
directory that exists, and `mxv skills check` exits with 1 when a copy is
missing or differs from this mxv's. `mxv skills print` prints it.

## Reach the workspace's other services

To reach your workspace's services, run `mxv status --long --json --fields checkout,name,state,ready,endpoints,log` instead of reading another checkout's files. A unit that is not `running` serves nothing.
`mxv needs -w NAME --json` says which checkout meets each need and the URL it set.
When `mxv up` names a missing checkout, run `mxv add --needed --dry-run`, then `mxv add --needed` with the units stopped.

## Find everything else in the tool

`mxv commands list --all` lists every command, and `mxv <command> --help`
describes one. `--json` prints JSON, and `mxv schemas list` and
`mxv schemas show <ID>` describe its documents. Before you write `mxv.toml`,
read `mxv schemas show mxv/manifest/v1`, which gives every key and the main rules.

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
