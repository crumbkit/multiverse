# Architecture

multiverse gives each piece of work its own workspace of git checkouts, ports and processes. This document describes the code at this commit. [SECURITY.md](SECURITY.md) covers trust and deletion guards, and [LIFECYCLE.md](LIFECYCLE.md) covers states and crash recovery.

## Crates

The dependency direction is `mxv` to `multiverse` to `phase`. `phase` never depends on the other two. `mxv` also depends on `mxv-services`, which depends on no other crate of the workspace.

| Crate | Package | Owns |
| --- | --- | --- |
| `crates/mxv` | `mxv` | The command line, output, environment snapshot, confirmations, deadband admission, `clean`, `reclaim`, and the `mxv phase keep`, `mxv phase postgres`, `mxv phase provision` and `mxv phase services` entry points. |
| `crates/multiverse` | `multiverse` | Workspace records, git operations, mirrors, manifests, the port ledger, archives, restores, and the translation of a manifest into a phase plan. |
| `crates/phase` | `mxv-phase`, library name `phase` | Starting and stopping processes and containers, keepers, readiness, run records, logs, the sandbox and the process table. |
| `crates/services` | `mxv-services`, library name `services` | Serving a workspace's dynamodb services in memory on loopback ports with the embedded Dynoxide, for the host app `mxv-services`. |

`mxv` also uses `crumbkit` for its command conventions and `crumbkit-usage` for its local usage log. `phase` uses `nono` for the sandbox behind its default `sandbox` feature. `services` uses `dynoxide-rs` and `tokio`.

Four modules have a single job that the rest of `multiverse` goes through. `crates/multiverse/src/git/run.rs` starts git. `crates/multiverse/src/store.rs`, with `store/records.rs` and `store/replace.rs`, writes durable files, and reads, opens and lists files through `store::read`, `store::read_to_string`, `store::read_dir` and `store::open`. `crates/multiverse/src/ports.rs` opens sockets, to allocate ports and to connect to one through `ports::connect`. `crates/multiverse/src/clock.rs` reads the time through `clock::now` and `clock::wall_now`, and pauses between polls.

clippy.toml denies a direct read of the clock, a read or open of a file, a listing of a directory and a TCP connection anywhere outside these modules and their counterparts in phase and mxv, which are `crates/phase/src/clock.rs`, `crates/phase/src/record/store.rs`, `crates/phase/src/net.rs`, `crates/mxv/src/clock.rs` and `crates/mxv/src/config.rs`. Each owner and each test module that uses one of these effects directly carries `#[expect]` with a reason, and so does each test that prints with `println!` or `eprintln!` (BASE-5).

## `mxv new`

1. `main` in `crates/mxv/src/main.rs` reads the environment once into an `Environment`, and `mxv::run` selects the verb.
2. `verbs::new` in `crates/mxv/src/verbs/new.rs` parses the name, reads each `--repo` through `RepoSource::from_argument`, works out the manifest source through `copied`, and calls `Workspaces::create_repos`. An origin URL enters the library once, as a `RepoUrl` (`crates/multiverse/src/repo_url.rs`): `RepoUrl::parse` reads a URL that a person wrote and refuses one that can carry a credential, and `RepoUrl::from_remote` reads a repository's own origin from git and removes its password. The `GitRemote` that `from_remote` returns is the only value that holds a password, and only `Git` reads its text, to pass it to git.
3. `Workspaces::create_repos` in `crates/multiverse/src/workspaces/create.rs` calls `create_clone`, which plans each clone, writes the record through `Store::create`, with no commit on any checkout, and then calls `make_clones`. For a `--branch` or `--pr`, the plan is `Workspaces::existing` in `workspaces/existing.rs`: it finds the origin's branch, from the fetched mirror or from the one listing of `git/heads.rs`, and a refusal there leaves no record. `Store::create` reports `Created::Taken` when the name is in use.
4. `make_clones` makes the directory and calls `Workspaces::make_clone_at` for each checkout. It takes the mirror's lock, then calls `prepare_mirror`, `fetch_mirror` and `clone_mirror` on the `Backend`. `Git` in `git.rs` implements `Backend`.
5. `make_clones` writes `AGENTS.md`, the marker `.deadband-workspace` (`crates/multiverse/src/marker.rs`) and the workspace manifest, and `Store::update` records each commit.
6. A failed step calls `Workspaces::undo`, which removes what this run made.
7. `verbs::new` then calls `clone_into`, which copies ignored directories, and a failure there becomes a warning.

## `mxv up`

1. `processes::up` in `crates/mxv/src/processes/up.rs` loads the context, takes the workspace lock through `Runs::lock`, and reads the reclaim mark.
2. `Building::build` in `crates/mxv/src/processes/building.rs` calls `Runs::build` in `crates/multiverse/src/runs/phased/build.rs`, which runs each `build` command. `Admission` in `crates/mxv/src/admission.rs` asks deadband for a place first, unless every build sets `gate = false` or the command line says `--now`, and then opens the builds' cancel flag to the signal thread of `crates/mxv/src/signals.rs`, the only place in mxv that takes signals. A passed build yields a `BuildsPassed` token that borrows the lock and carries the cancel flag to `Runs::up`.
3. `processes::start` calls `Runs::up` in `crates/multiverse/src/runs/phased/up.rs`. `Runs::prepared` in `runs/phased/prepared.rs` gives the workspace its stable id and ports through `Runs::settled` and `Runs::assign_ports`, and `phase_plan::build` produces a `phase::Plan`.
4. `Runs::up` calls `Phase::up` in `crates/phase/src/phase/operations.rs`. The plan names variables and holds no value. Values reach phase through an `EnvironmentSource`.
5. The engine in `crates/phase/src/engine/run.rs` takes phase's lifecycle lock. `Op::up` in `crates/phase/src/engine/run/up.rs` writes every planned object through `Journal::plan`, starts each app once its dependencies are ready, and looks in turn at every app that is not ready yet, all on one thread. `Op::advance` in `run/starting.rs` goes on with the start of a host app, `start_process` in `run/start_process.rs` launches a host process, `Op::look` in `run/waiting.rs` checks whether it is ready, and `Op::advance_containers` in `run/start_containers.rs` goes on with the start of a container app. `stop_together` in `run/stop/together.rs` makes the stops of `down` and of an `up` that is cancelled or fails, also on one thread, and stops apps that do not depend on each other at the same time.
6. `start_process` calls `launch` in `crates/phase/src/engine/run/launch.rs`, and `HostRunner::launch` spawns the keeper as `mxv phase keep`. `crates/phase/src/engine/keeper.rs` documents the protocol. The engine writes a specification to the keeper's standard input, records the keeper, writes `go`, and reads the `Spawned` line and the handshake from its standard output.
7. The keeper starts its own session with `setsid` and starts the app in a process group of its own, with the app's output going to its log file. `supervise.rs` waits for the app and restarts it as the plan's policy says, and `supervise/stopping.rs` stops it on `TERM` or `INT`. The keeper outlives the `mxv` command that started it.
8. The engine records the keeper and the process through `Journal::started`, waits for readiness, and returns a `Report`.
9. `Runs::failure` turns a failed report into an outcome, and `Runs::roll_back_phase` stops the apps that this `up` started.

Later commands find the processes through the run record. The keeper's `Recorder` in `crates/phase/src/engine/keeper/recorder.rs` updates that record as the app restarts or ends.

## Postgres services

A manifest's `postgres` services are databases of one PostgreSQL cluster for each workspace, which runs from the host's `postgres` on PATH.

1. `phase_plan::native::postgres_app` in `crates/multiverse/src/phase_plan/native/postgres.rs` plans the host app `mxv-postgres`, which runs `mxv phase postgres` with the path of `postgres`, the workspace's service data and its host port. It refuses a cluster that another major version made with `mxv::postgres::cluster_version`, and a cluster whose `PG_VERSION` cannot be read with `mxv::postgres::cluster_unreadable`. It refuses an extension that this PostgreSQL lacks with `mxv::service::extension_missing`, which `phase_plan/native/extensions.rs` finds with `initdb --show`. `phase_plan/native/extensions/outdated.rs` reads the installed version from the extension's control file and words the warning about one with a known fault.
2. `mxv phase postgres` in `crates/mxv/src/postgres.rs` calls `postgres::prepare` in `crates/multiverse/src/service/native/postgres.rs`, which runs `initdb` when the workspace has no cluster and sets the superuser's password in single-user mode, and then `postgres::serve`, which replaces mxv with the server on 127.0.0.1.
3. `mxv phase provision` calls `provision::postgres::provision` in `crates/multiverse/src/provision/postgres/run.rs`, which runs `psql` to revoke, in one transaction, each membership, login and direct database grant that the manifest's needs no longer name, every grant that a role other than a database's owner made, every grant option and PUBLIC's access to every database, to end, before and after the revocations, every session of a role that lost access, each session of a role in a database that the needs do not pair it with, each session that holds or waits for a lock of a database's or a role's row and each session that is still starting, signalling every session before waiting for any, retrying a step whose lock another session took first or changed and committed meanwhile, with the sessions read afresh on each try, to revoke the grants again in a second transaction, and then to create each service's database, with the order of text that its `collation` names (`provision/postgres/collation.rs`), and group role, each process's login role and, last, the extensions that a service names (`provision/postgres/extensions.rs`).
4. A process that needs a postgres service receives libpq's `PG` variables and the service's `env`, with the password that `ServiceSecret::password` in `crates/multiverse/src/disk/service_data.rs` derives for its role. `phase_plan::native::secret_input` puts the secret's fingerprint, `ServiceSecret::fingerprint`, in the `inputs` of `mxv-postgres`, `mxv-provision` and each such process, so a new secret restarts them.
5. `Lifecycle::remove` and `Lifecycle::delete_archive_held` in `crates/multiverse/src/lifecycle.rs` delete the workspace's service data with `ServiceData::delete` once no unit runs, and `Workspaces::orphans` in `crates/multiverse/src/health/orphans.rs` lists the service data of an id that no record holds as `OrphanKind::ServiceData`.

## Redis and SMTP services

A manifest's `redis` services are database indexes of one Redis or Valkey for each workspace, and its `smtp` services share one Mailpit inbox. phase runs both servers from the host's PATH with no `mxv phase` command in between, and neither needs provisioning.

1. `phase_plan::native::redis_app` in `crates/multiverse/src/phase_plan/native.rs` plans the host app `mxv-redis`, which runs `redis-server` or `valkey-server` on 127.0.0.1 with no persistence and with `--databases` set to the number of redis services and `--dir` set to the unwritable `redis/` directory of the workspace's service data. `service::native::redis::index` in `crates/multiverse/src/service/native/redis.rs` gives each service its index in the order of the names. phase compares only the values that a process's plan names in `compared`, which hold no password, and none of `mxv-redis`, so the plan puts what else must restart a process in its `inputs`, which phase compares: each server's version, the redis services in index order for `mxv-redis`, and `redis::index_inputs`, the index of each redis service that a process needs.
2. `phase_plan::native::smtp_app` plans the host app `mxv-smtp`, which runs `mailpit` with SMTP on the ledger port `mxv-smtp` and the inbox's web interface and API on `mxv-smtp-http`, and waits for `/readyz`.
3. `service::native::urls` in `crates/multiverse/src/service/native.rs` renders `{url}`, `{database}` and `{inbox_url}` for each service a process needs, and `Manifest::service_listing` adds both of an smtp service's URLs to `mxv show`.

## AWS services

A manifest's `s3`, `sqs`, `kms`, `ses` and `sts` services share one Floci, or without a `floci-aws` on PATH one Rustack, for each workspace, which phase runs from the host's PATH with no `mxv phase` command in between.

1. `phase_plan::native::aws::lookup` chooses the server: the `floci-aws` of PATH when there is one, which `host_binary` admits only by the digest of a Floci 2.7.0 build (`crates/multiverse/src/host_binary/pinned.rs`), and otherwise the `rustack` of PATH. On Floci, `aws_app` gives it 127.0.0.1 and the ledger port `mxv-aws`, turns on S3, SQS, KMS, SES, IAM with STS, and Route 53 whichever kinds the manifest declares, and gives it a `DOCKER_HOST` that names a socket that does not exist, its folder of the workspace's service data as its working directory, because Floci reads a `.env` and a `config/application.yml` there, and a state directory (`FLOCI_STORAGE_PERSISTENT_PATH`) and a temporary directory (`-Djava.io.tmpdir`) in that folder, and waits for `/_floci/health`. `confine` puts Floci in phase's sandbox and marks it as mxv's own server (`phase::OwnServer`), so phase never starts it without the sandbox and excepts its folder from the protected service data. `lookup` refuses a `floci-aws` on a machine that offers no sandbox. It sets no `HOME`: phase passes mxv's own `HOME` to every host process, and its keeper refuses a plan that sets one.
2. `phase_plan::native::aws_app` in `crates/multiverse/src/phase_plan/native/aws.rs`, which `native.rs` re-exports, plans the host app `mxv-aws`; on Rustack it runs `rustack` with `GATEWAY_LISTEN` on 127.0.0.1 and the ledger port `mxv-aws`, `SERVICES` set to all five kinds whichever the manifest declares, and the caller's `TMPDIR`, and waits for `/_localstack/health`. Its `inputs` hold the version of the server and the list of services that mxv turns on in it, on Rustack the list in `SERVICES`, so an mxv that serves another list restarts it.
3. `mxv phase provision` creates the buckets, queues and keys with unsigned HTTP requests (`crates/multiverse/src/provision/resources.rs` and `provision/request.rs`), and on Floci the roles that the `sts` services declare (`provision/role.rs`). `Spec::of` in `crates/multiverse/src/provision.rs` leaves the roles out on Rustack, which accepts any role. The command creates nothing for an `ses` service.
4. `service::variables` in `crates/multiverse/src/service.rs` gives a process each needed kind's endpoint variables, which `ServiceKind::endpoint_variables` names, two for `ses`.

## `mxv run`

1. `run::run` in `crates/mxv/src/run.rs` finds the task through `resolve` in `crates/mxv/src/run/resolve.rs`, which a manifest's `[tasks.<name>]` declares or `Runs::mise_tasks` lists.
2. Under the workspace lock, `Runs::prepare_task` in `crates/multiverse/src/runs/phased/task.rs` assigns ports and builds the plan with one more app, `mxv-task`. `phase_plan::left_out` leaves out each backend that the task does not receive and this machine cannot start, and `left_out::processes` each host process whose starmap file or binds are refused. For a task that lists secrets, `run/secrets.rs` asks a person before the lock, and `Runs::read_task_secrets` in `crates/multiverse/src/runs/phased/task/secrets.rs` compares the approvals under the lock and reads the values. When a service that the task receives is stopped, `processes::services` starts the services through `Runs::up` under the same lock. The lock ends before the task starts.
3. `PreparedTask::run` asks `Admission` for a place and runs the task through `Phase::exec`, with the caller's standard streams, the values of its secrets and no timer. `exec::agent_marker` in `crates/mxv/src/exec.rs` asks crumbkit for the coding agent that runs mxv, and the task, like a command of `mxv exec`, receives its id as `AI_AGENT`. No run record names the task.

## `mxv definition`

1. `definition::definition` in `crates/mxv/src/definition.rs` finds the checkout and its origin key through `needs::named`, which `mxv needs` shares, and reads the manifest, its `[needs.*]` and `[provides.*]` tables through `needs::parse`, and the warnings through `needs::manifest_warnings`.
2. `unit_variables` in `crates/multiverse/src/unit_variables.rs` reads each process's starmap file, with its SHA-256, and returns each unit's variables, each with what feeds it, without reading a value.
3. `definition::build` in `crates/mxv/src/definition/build.rs` refuses a refused table or an undeclared `--unit` before anything prints, builds the `mxv/definition/v1` document of `definition/document.rs`, and takes its digest through `canonical::digest_of` in `crates/multiverse/src/canonical.rs`, which writes RFC 8785's canonical JSON for values without fractional numbers. `definition/text.rs` prints the text form.

## `mxv proxy`

1. `processes::sync_proxy` in `crates/mxv/src/processes.rs` runs after `up`, `restart`, `down` and `ports reset`, and `verbs::remove` and `archive` do the same after they change the records.
2. `proxy::sync` in `crates/mxv/src/proxy.rs` calls `Proxy::sync` in `crates/multiverse/src/proxy.rs` and turns a failure into a warning with an error code.
3. `Proxy::sync` derives `Route` values from the records (`proxy/routes.rs`), renders Caddy's JSON configuration (`proxy/caddy_config.rs`), starts Caddy through phase when needed (`proxy/running.rs`) and talks to its admin socket (`proxy/admin.rs`).

## Host profiles

A host is a program built on `multiverse`, such as `mxv`. `multiverse::Host` (`crates/multiverse/src/host.rs`) holds every name that a host leaves on disk, in git or in docker.

- `Host::mxv()` is mxv's profile. Its values are those that the public constants `MANIFEST_FILE`, `RESERVED_PREFIX`, `proxy::DOMAIN`, `AGENTS_FILE`, `KEPT_NAMESPACE` and `WIP_MESSAGE` hold.
- `Host::named(name)` derives another profile from a name of at most 32 bytes of lowercase letters, digits and dashes.
- The profile derives the manifest file `<name>.toml`, the reserved unit prefix `<name>-`, the git namespace `refs/<name>/`, the archive pins under `refs/<name>/archives/`, the kept commits under `refs/<name>/kept/`, the origin copies under `refs/<name>/origin/`, the work-in-progress commit's author and message, the suffixes `.<name>-removing` and `.<name>-archiving` of folders set aside, and phase's docker label prefix `<name>.`.
- `with_manifest_file`, `with_proxy_domain` and `with_agents_text` override the manifest file name, the proxy domain below `.localhost` and the text of a workspace's generated `AGENTS.md`.
- `Workspaces`, `Archives`, `Runs` and `Proxy` each take a profile with `with_host`, and default to `Host::mxv()`. `Runs::with_host` passes the label prefix to `phase::Phase::with_labels`.
- `Store::with_host` sets the manifest file, the unit prefix and the proxy domain that a record's manifest reads use. The proxy domain is the domain that a manifest's `hosts` entries may not lie below. A record on disk does not store these names, and two records that differ only in them compare equal. A record may store the data of the host that owns it, as the next section says.
- Each `Workspaces` method that takes an `Archives` refuses one of another host with `Error::HostMismatch` before it reads or writes anything, so one host names every archive reference, folder and commit.
- A manifest under any host refuses unit names that start with `mxv-` as well as the host's own prefix, because `Runs` adds its internal apps and ledger ports under `mxv-` for every host.
- mxv passes `Host::mxv()` to each of these in `crates/mxv/src/environment.rs`, `crates/mxv/src/verbs.rs` and `crates/mxv/src/archive.rs`.
- The state directory, the `MXV_*` environment variables, the names of mxv's own apps (including the proxy's phase workspace `mxv-proxy`), the Caddy server name `mxv` in the generated Caddy configuration and the text of error messages do not change with the profile.

## Host data and the archive hook

A host may keep its own facts and files for each workspace, and multiverse carries them without reading them.

- `Workspace::host` (`crates/multiverse/src/record/host_data.rs`) holds `HostData`: the name of the profile that owns the workspace and at most 64 string values under keys of 1 to 64 bytes of `[a-z0-9_.-]`, in at most 16,384 bytes of JSON. `Workspaces::create_with` takes it through `CreateOptions`, and `Workspaces::set_host_data` replaces it. Data over the limits is refused with `Error::HostDataTooLarge` before anything is written.
- A record that holds host data is written at record version 5, and an archive record that holds host data or host files at archive version 4. A record or archive without either keeps the version and the bytes that 0.6.0 writes, so mxv's own records do not change, as `a_0_6_0_record_and_archive_are_byte_identical_after_a_0_7_0_rewrite` checks against records that 0.6.0 wrote, and multiverse 0.6.0 refuses a version-5 record rather than rewrite it without the data.
- `Workspaces::remove`, `archive` and `set_host_data` refuse a workspace whose `host.profile` names another profile than their own with `Error::OtherHost`, and `Archives::read` and `Archives::list` refuse such an archive the same way, before anything is written. `restore` and `Archives::rename` read through `Archives::read`, so they refuse it too. Other writes of a workspace record do not check the owner: `Workspaces::add` and the port writes in `runs.rs` and `merged.rs` rewrite another profile's record, and keep its `host` field as it was. A workspace without host data keeps the behaviour of every profile.
- `Archives::with_archive_hook` takes an `ArchiveHook` (`crates/multiverse/src/archive/host_files.rs`). An archive calls `save` after it copies the root files and before it moves any checkout, records each file that the hook wrote with its SHA-256 digest in `Archive::host_files`, and keeps the files in `host/` in the archive's data directory. A resumed archive keeps the files that an earlier run listed when `host/` still matches the list, and calls `save` again only when the record lists no host files. A list that `host/` no longer matches stays, and a restore refuses the damaged files. A restore of an archive that holds host data or host files copies them into `<workspace>/.<host>-host/`, checks each digest, and calls `check` before it writes the workspace's record as live. A damaged file or a failed check undoes the restore and keeps the archive. An archive keeps at most 1,000 host files, 100 MiB of one file and 1 GiB in all.
- A restore whose `Archives` has no hook refuses an archive that holds host files with `RestoreRefusal::HostHookMissing`, so mxv, which registers no hook, never drops another host's files.
- Host data and host files are plain files with mode 0600 or 0700 in the caller's directories, so a host must not keep a secret in them.

## Key decisions

Decision records in `crates/mxv/docs/decisions/`:

- [The environment of a host process](crates/mxv/docs/decisions/host-process-environment.md) sets the allowlist of variables that a process inherits.
- [The manifests and ports of a workspace with several checkouts](crates/mxv/docs/decisions/multi-repository-manifests.md) sets how manifests merge and how names are prefixed.

The design of the process runner is in [crates/phase/docs/design.md](crates/phase/docs/design.md). That document also describes parts that the code does not have, such as the allowlist proxy, so check a claim against the source.

[rust-standards.toml](rust-standards.toml) records these decisions:

- `lanes` lists the continuous integration lanes and what each runs.
- `release-profile` sets the release profile.
- `unsafe-libproc` limits unsafe code to three shipped modules and five test modules.
- `workspace-clones` makes each checkout a `git clone --shared` of a bare mirror that mxv owns, so that a sandbox can allow writes to one workspace alone.
- `workspace-manifest` sets where the workspace manifest comes from and how it is read.

Records and files that must survive a crash go through `store::replace_file`, which calls crumbkit-durable's `write_atomically` to write a temporary file, sync it, rename it and sync the directory. Locks are crumbkit-durable's `PathLock`, an exclusive `flock`, so the operating system releases them when a process dies.
