# Security

mxv runs locally as one person.

## Full-document conditions

| Condition | Holds | Evidence |
| --- | --- | --- |
| Holds tenant data | No | mxv has no tenants or server. |
| Holds personal data | Only locally | Described next. |
| Is deployed | No | `release.yml` publishes command-line archives. |
| Uses OpenTofu | No | No tracked `.tf` or `.tofu` file. |

## What mxv stores

- Workspace records hold names, paths (usually with the user name), branches, commits and ports.
- Mirrors hold each origin's branches and tags, and archive pins, which can be unpushed commits, stashes, or commits of a checkout's uncommitted and untracked files. An ignored file such as `.env` never enters a pin; the archive keeps it in its private tar instead (see "Archived ignored files").
- Archives (mode 0700) hold workspace root files and origins, which keep an SSH user name. Each archive's directory under `$XDG_DATA_HOME/mxv/archives/<id>/` also holds `ignored.tar`, a copy of the checkouts' ignored files, which can include secrets.
- Run records (0600) hold process ids and no environment values. `env-digest.key` is the key of the HMAC-SHA256 digests of each process's variables that the run records keep in place of the values. Those values include each PostgreSQL password and the workspace's service secret, so the digests resist a search for a value by anyone without the key.
- App logs (0600) hold what apps print, unrotated. Keeper diagnostic logs hold the keeper's notes and standard error.
- Docker volumes hold what containers wrote.
- Service data (`$XDG_DATA_HOME/mxv/services/<workspace id>/`, mode 0700) holds a workspace's PostgreSQL cluster and its `secret` file (0600), 32 random bytes from which every PostgreSQL password of the workspace derives. `mxv archive` and `mxv restore` keep it. `mxv remove`, `mxv remove --archived` and `mxv repair --orphans` delete it.
- Mailpit's temporary database in `TMPDIR` holds the messages that a workspace's processes sent to its smtp services, until `mxv-smtp` stops and deletes it. A workspace's Redis holds its data in memory only.
- Grants (`<phase state>/grants/*.json`) hold each repository's checkout paths and what its host units may do, with secret names and never values. Nothing deletes them.

## Credentials

mxv has no secret store, and a manifest's `secrets` key fails.

Each PostgreSQL role's password is the hex HMAC-SHA256 of the workspace's secret and the role's name. A process receives its own password only through its environment, `mxv-provision` receives the secret in `MXV_SERVICES_SECRET`, and `mxv-postgres` receives the superuser's password in `MXV_POSTGRES_PASSWORD` and removes it from the server's environment. No password appears on a command line or in `mxv show`. The plan's `inputs` of `mxv-postgres`, `mxv-provision` and each process that needs a postgres service hold the secret's fingerprint, the hex HMAC-SHA256 of the secret and a fixed label that no role has, so a new secret restarts them; the fingerprint reveals neither the secret nor a password. The server listens on 127.0.0.1 with SCRAM-SHA-256 and no Unix socket, so any local user who knows a password can log in, and no one else can. `mxv-provision` and the single-user `postgres` that sets the superuser's password both set `log_min_error_statement` to `panic`, so a statement that fails leaves its text, and any password in it, out of the server's log, and `mxv-provision` runs `psql` with terse errors, which print no statement text in its own log.

Each `up` that runs the provisioning takes away, before it creates or grants anything and in one transaction, every access that the needs no longer pair: group memberships, the login of a role that needs no postgres service, and CONNECT and TEMPORARY that a role holds directly on a database it is not paired with. It also revokes every CONNECT and TEMPORARY that a role other than the database's owner granted, to another role or to PUBLIC, each as the role that granted it, every grant option on them, and PUBLIC's CONNECT and TEMPORARY on every database, the maintenance database `postgres` and `template1` included, so a role holds only what provisioning granted it, apart from the known limit below. It records each role that lost a membership, its login or a direct grant in a table of the `postgres` database. Before the first revocation it ends every open session of such a role, in every database, every session of a role in a database that the needs do not pair it with, and every session that holds or waits for a lock of a database's or a role's catalog row, which the revocation would otherwise wait for. In the same step it makes the first change of every catalog row that the transaction changes: it revokes the memberships and logins and PUBLIC's access to every database. From then on, a session that a role opens and that wants one of those rows waits for the transaction, and the transaction's later changes of the row do not wait for that session. Each try of the step reads the list of sessions afresh, so it also sees a session that logged in after an earlier try, and builds both the list of statements and the list of sessions before it ends any session, so it reaches the rows right after the sessions are told to end. A session that takes a row's lock in that moment still holds it first; the step then waits at most half a second, undoes its changes and tries again, listing and ending the sessions again, up to 20 times, and `up` fails if every try loses. A try also starts again when another session commits its change of a row while the step waits for that row; any other error fails `up`. PostgreSQL does not check again a role that a session took with `SET ROLE` before the membership went, so these sessions must end. After the commit it ends those sessions again, revokes the grants again in a second transaction that takes its locks in the same way, so nothing that a session granted before it ended survives, and ends the sessions a third time. While it ends sessions it turns PostgreSQL's warnings off, so a session that exits on its own just before it is ended leaves no warning in the log of `mxv-provision`. The third time it also ends each session that is still starting and whose role PostgreSQL has not set yet, since such a session may have passed its CONNECT check before the commit; a process whose connection is starting at that moment sees it fail once. Only then does it empty the table, so a run that dies in between leaves the next run to end them. The provisioning session fails a statement that runs longer than 30 seconds, waits longer than 5 seconds for a lock or writes more than 64 MB of temporary files, so a role cannot make a revocation run without end. A role that keeps a need can lock its database's row at any time, and the step does not end its idle sessions. So a process whose roles act together, one of them keeping a need, can take a row in the moment between the listing and the step's change of it. If it does so in all 20 tries of a step, `up` fails and the role that lost the need keeps its access until a run succeeds; mxv does not prevent this, though against PostgreSQL 18.6 no such attack of up to 40 sessions won all 20 tries. Such a role can also make `up` fail after the revocation has committed, by holding its database's row while the run sets up that database's owner and access, which waits up to 5 seconds for the lock; the revoked access stays revoked then. That step runs again when a session commits a change of the row meanwhile. The provisioning session looks up names only in PostgreSQL's own schema (its `search_path` is `pg_catalog, pg_temp`), so a function, operator or type that a role created in the `public` schema of `postgres` cannot take the place of a built-in one. The run also refuses to write to its table of lost roles when a role other than the superuser owns it, and `up` then fails and names the table in the log of `mxv-provision`. PostgreSQL 14 and older let every role create objects in `public`, and mxv refuses a `postgres` older than 15 when it plans a workspace. A database it creates refuses every connection until PUBLIC has lost its CONNECT. A role that keeps a need is a member of the database's owner, which PostgreSQL lets act as the owner, so between two provisioning runs it can grant access on that database to any role; the next run revokes such a grant, and the provisioning runs only when the databases or roles change. Such a process could equally hand on its own password.

Known limit: code that a process created while it had a database need can still run with the database owner's rights after the need is removed. While a process has the need, its role is a member of the database's owner role, so it can create a function, a trigger or other code in that database, or in another database it reaches, that PostgreSQL runs with the owner's rights: a `SECURITY DEFINER` function runs as its owner whoever calls it, and a trigger runs when any role writes to its table. That code stays after `up` removes the need, because provisioning connects only to the `postgres` database and does not look inside each service database for code a process created. When the code runs, for example when another process writes to the table or any role calls the function, it can grant the role that lost the need CONNECT on the database and rights on its tables again, so the process can log in and read the data. The next provisioning run revokes the database grant, but the code stays and can grant it again, and provisioning runs only when the databases or roles change. mxv does not close this gap, because closing it needs a different permission model: process roles would stop being members of the owner role and get only the table rights they need, and every app that creates its tables at start-up would need another way to run its migrations. Until then, removing a need does not take access away from a process that set out to keep it this way, so treat a process that ever had a database need as able to reach that database again.

Per-role access holds against a process that is misconfigured, and against a hostile one only under the nono sandbox, whose reads are allow-listed. An unsandboxed process runs as the same user as mxv, so it can read `services/<workspace id>/secret` (mode 0600, the same owner) and derive every role's password, `mxv-admin`'s included, and it can read another process's environment.

`mxv-redis` and `mxv-smtp` listen on 127.0.0.1 with no password, so any local user can read and write a workspace's Redis and its inbox while they run. Mailpit accepts any SMTP login and sends no mail on. Neither server writes its data to disk: Redis runs with no snapshot and no append-only file, and Mailpit deletes its temporary database when it stops.

A password in an origin URL reaches git's command line and the clone's `.git/config`. mxv removes it from messages and records.

Host processes receive `PATH`, `HOME`, manifest-derived variables and the `PASSED_THROUGH` allowlist, which includes `SSH_AUTH_SOCK` and excludes `AWS_*`.

## Archived ignored files

`mxv archive` copies every ignored file and symbolic link that is outside the disposable set (the set `mxv clean` uses) into one tar. These files often hold secrets, such as `.env`, so the archive holds copies of those secrets.

- The tar is at `$XDG_DATA_HOME/mxv/archives/<id>/ignored.tar`. It has mode 0600 in a 0700 directory, so only the same user can read it. It is not compressed or encrypted, and it stays on this machine's disk until it is deleted.
- The archive record holds each entry's path, kind, size, mode and SHA-256 digest, and never any contents. No command prints the tar's contents, and `mxv list --archived` prints only the number of ignored entries and their total size.
- `mxv restore` checks every entry against its digest before it writes any. It never writes over a path the rebuilt checkout already holds, and never writes through a link. A damaged tar refuses with `mxv::restore::ignored_damaged` unless `--force` is given.
- `mxv restore` and `mxv remove --archived` delete the tar. Deleting an archive removes the tar's directory before the record.
- A single ignored file over `archive_max_file` (100 MiB by default) is refused with `mxv::archive::unkeepable` and is never tarred.
- Known limit: the tar keeps files and symbolic links only. An empty directory below an ignored directory is not kept, and the mode of an ignored directory is not kept. `mxv restore` makes a directory such as a 0700 `secrets/` again with the default mode, usually 0755, so other users may list the names of the files inside it. Each file gets its own kept mode back, so a 0600 file inside it stays unreadable to them.

## What mxv trusts

A repository's `mxv.toml` runs as code. `mxv up` and `restart` run its `argv` and `build`, run its container `image` with `command`, `env`, volumes and ports, and start its services' backends and the `mxv-provision` oneshot. `mxv new` copies ignored directories its `clone_on_new` globs name unprompted. `mxv run` runs a task's `argv` without a shell, or `mise run <name>`, unsandboxed, untimed, on the caller's terminal. Listing runs `mise tasks ls --json` in each checkout, and mxv never trusts a mise config.

- `check_manifest_source` refuses a `--manifest` file under the root of the workspaces or inside a git work tree. Templates must be regular files outside that root.
- Clones and mirrors start without hooks (`--template=`), but a global `core.hooksPath` still applies.
- A workspace manifest is trusted only as a regular one-link file that no checkout holds.

Built-in, config-file and trusted workspace-manifest disposable globs need only the prompt or `--yes`. A repository manifest's glob needs the prompt or `--force` (`--disposable` for `clean` and `reclaim`): `clean --yes` and `reclaim --need disk` hold it back; `remove --yes` and `archive --yes` refuse.

## What mxv deletes

Guards are in order.

- `clean` deletes disposable directories. Guards: unlocked `busy`; prompt; workspace lock; fresh measure; `busy`; `undeletable`.
- `reclaim` stops units; disk needs use `clean`. Guard: `reclaim::recheck` under the lock.
- `remove` deletes checkouts, a worktree repository's merged branches (unmerged with `--delete-unmerged`) and volumes. Guards: running units need `--force`; volumes need `--delete-volumes`; `plan_removal`; prompt; `loses_more` on a fresh plan. No workspace lock covers `Workspaces::remove`.
- `archive` deletes checkouts, root originals and, with `--delete-volumes`, volumes. Guards: workspace lock; `admit`; `refuse_outsider`; prompt; snapshot comparison in `retire`.
- `remove --archived` deletes the archive, its pins, its ignored-files tar and, with `--delete-volumes`, volumes. Guards: refuses `Retiring`; prompt; workspace lock; `refuse_live_volumes`.

## Sockets and ports

mxv keeps no listener open. The ledger allocates from `ports_range`, by default 20000 to 29999, and fails when none is free. Containers publish on 127.0.0.1. mxv connects to deadband's Unix socket.

Caddy listens on `proxy_http` and `proxy_https`, by default 127.0.0.1:80 and 127.0.0.1:443, and its admin API is a Unix socket in the proxy state directory that only the person can open. Each address is bound only on loopback. A route forwards to `localhost` and the host port of its workspace, which reaches 127.0.0.1 and ::1, so it opens no port that the workspace did not already expose. Caddy's certificate authority key lives under `$XDG_DATA_HOME/mxv/proxy/caddy`, which `mxv clean` and `sweep` protect. `mxv proxy trust` installs that authority in the system trust store, which gives it the power to vouch for any name, so mxv asks first, refuses without a terminal, and the skill tells agents never to run it.

## Sandbox

A process runs under nono only when it declares `[permissions]`. Seatbelt is partial, and Linux reports Landlock as unsandboxed. On an older kernel or a build without the `sandbox` feature, a declaring app runs unsandboxed.

`up`, `restart` and `exec` refuse a host unit whose permissions exceed its repository's grant, with `mxv::permissions::not_granted`, and change nothing. Only a person who answers yes at a terminal widens a grant; no flag or variable does. The check makes a widening visible. It does not stop a process that runs with the person's own access, outside the sandbox, from editing a grant file. The sandbox denies phase's state, so a sandboxed process cannot.

## Reporting a problem

Private vulnerability reporting is off. Open an issue at <https://github.com/crumbkit/multiverse/issues> without secrets.
