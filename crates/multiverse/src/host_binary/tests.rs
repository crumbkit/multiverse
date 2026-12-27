#![expect(
    clippy::disallowed_methods,
    reason = "the tests write fake binaries and read PATH to find the real ones"
)]
#![expect(
    clippy::disallowed_macros,
    reason = "the tests of the real binaries print which one they checked or why they skipped"
)]

use std::fs;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};

use tempfile::TempDir;

use std::time::{Duration, Instant};

use super::{
    BinaryRefusal, BinaryRefusalCode, BinaryVersion, FoundBinary, HostServer, find, find_program,
};

/// Writes an executable shell script `name` in `dir` that runs `body`.
fn script(dir: &Path, name: &str, body: &str) -> PathBuf {
    fs::create_dir_all(dir).unwrap();
    let path = dir.join(name);
    fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    path
}

/// Writes a fake `postgres` in `dir` that prints `version` for
/// `--version`, with `initdb` and `psql` beside it.
fn postgres(dir: &Path, version: &str) -> PathBuf {
    script(dir, "initdb", "echo 'initdb (PostgreSQL) 0'");
    script(dir, "psql", "echo 'psql (PostgreSQL) 0'");
    fake(
        dir,
        "postgres",
        "--version",
        &format!("postgres (PostgreSQL) {version}"),
    )
}

/// Writes a fake `name` in `dir` that prints `line` only when its
/// arguments are exactly `args`, and otherwise fails as an unknown flag.
fn fake(dir: &Path, name: &str, args: &str, line: &str) -> PathBuf {
    script(
        dir,
        name,
        &format!(
            "if [ \"$*\" = '{args}' ]; then echo '{line}'; else echo 'unknown flag' >&2; exit 1; fi"
        ),
    )
}

/// Writes a fake `mailpit` in `dir` that prints `version` for
/// `version --no-release-check`, as Mailpit 1.27.6 and later do.
fn mailpit(dir: &Path, version: &str) -> PathBuf {
    fake(
        dir,
        "mailpit",
        "version --no-release-check",
        &format!(
            "{}/mailpit v{version} compiled with go1.24.5 on linux/amd64",
            dir.display()
        ),
    )
}

/// A temporary directory with the directories `a` and `b` for PATH, and a
/// checkout directory `work`.
struct Host {
    dir: TempDir,
}

impl Host {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir_all(dir.path().join("work")).unwrap();
        Self { dir }
    }

    fn bin(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }

    fn work(&self) -> PathBuf {
        self.dir.path().join("work")
    }

    fn find(&self, server: HostServer, dirs: &[&str]) -> Result<FoundBinary, BinaryRefusal> {
        let dirs: Vec<PathBuf> = dirs.iter().map(|name| self.bin(name)).collect();
        find(server, &dirs, &self.work())
    }
}

fn refused(result: Result<FoundBinary, BinaryRefusal>) -> BinaryRefusal {
    match result {
        Ok(found) => panic!("{found:?} was admitted"),
        Err(refusal) => refusal,
    }
}

fn admitted(result: Result<FoundBinary, BinaryRefusal>) -> FoundBinary {
    match result {
        Ok(found) => found,
        Err(refusal) => panic!("refused: {}", refusal.message),
    }
}

#[test]
fn no_postgres_on_path_is_refused_with_how_to_install_it() {
    let host = Host::new();
    fs::create_dir_all(host.bin("a")).unwrap();
    let refusal = refused(host.find(HostServer::Postgres, &["a"]));
    assert_eq!(refusal.code, BinaryRefusalCode::Missing);
    assert_eq!(refusal.program, "postgres");
    assert!(
        refusal.message.contains("`postgres`"),
        "{}",
        refusal.message
    );
    assert!(refusal.message.contains("PATH"), "{}", refusal.message);
    assert!(
        refusal
            .message
            .contains("`brew install postgresql@18` followed by `brew link --force postgresql@18`"),
        "{}",
        refusal.message
    );
}

#[test]
fn a_postgres_on_path_is_recorded_with_its_absolute_path_and_version() {
    let host = Host::new();
    let path = postgres(&host.bin("b"), "18.6 (Postgres.app)");
    let found = admitted(host.find(HostServer::Postgres, &["a", "b"]));
    assert_eq!(found.server, HostServer::Postgres);
    assert_eq!(found.program, "postgres");
    assert!(found.path.is_absolute());
    assert_eq!(found.path, path);
    assert_eq!(found.version.to_string(), "18.6");
    assert_eq!(
        found.companions,
        vec![host.bin("b").join("initdb"), host.bin("b").join("psql")]
    );
}

#[test]
fn postgres_14_is_refused_as_too_old() {
    let host = Host::new();
    let path = postgres(&host.bin("a"), "14.15");
    let refusal = refused(host.find(HostServer::Postgres, &["a"]));
    assert_eq!(refusal.code, BinaryRefusalCode::TooOld);
    assert_eq!(refusal.program, "postgres");
    assert!(
        refusal.message.contains(&path.display().to_string()),
        "{}",
        refusal.message
    );
    assert!(refusal.message.contains("14.15"), "{}", refusal.message);
    assert!(
        refusal.message.contains("15 or later"),
        "{}",
        refusal.message
    );
    assert!(
        refusal
            .message
            .contains("`brew install postgresql@18` followed by `brew link --force postgresql@18`"),
        "{}",
        refusal.message
    );
}

#[test]
fn postgres_15_is_admitted() {
    let host = Host::new();
    postgres(&host.bin("a"), "15.0");
    let found = admitted(host.find(HostServer::Postgres, &["a"]));
    assert_eq!(found.version.to_string(), "15.0");
}

#[test]
fn a_postgres_without_initdb_beside_it_is_refused_as_missing() {
    let host = Host::new();
    let path = fake(
        &host.bin("a"),
        "postgres",
        "--version",
        "postgres (PostgreSQL) 18.6",
    );
    script(&host.bin("a"), "psql", "true");
    script(&host.bin("b"), "initdb", "true");
    let refusal = refused(host.find(HostServer::Postgres, &["a", "b"]));
    assert_eq!(refusal.code, BinaryRefusalCode::Missing);
    assert_eq!(refusal.program, "initdb");
    assert!(
        refusal.message.contains(&path.display().to_string()),
        "{}",
        refusal.message
    );
}

#[test]
fn a_postgres_with_initdb_and_psql_beside_it_is_admitted() {
    let host = Host::new();
    postgres(&host.bin("a"), "18.6");
    let found = admitted(host.find(HostServer::Postgres, &["a"]));
    assert_eq!(found.companions.len(), 2);
}

#[test]
fn a_postgres_that_prints_no_version_is_refused_as_too_old() {
    let host = Host::new();
    postgres(&host.bin("a"), "");
    script(&host.bin("a"), "postgres", "echo 'something else'");
    let refusal = refused(host.find(HostServer::Postgres, &["a"]));
    assert_eq!(refusal.code, BinaryRefusalCode::TooOld);
    assert!(
        refusal.message.contains("printed no version"),
        "{}",
        refusal.message
    );
}

#[test]
fn postgres_versions_with_a_vendor_suffix_or_a_beta_parse() {
    let host = Host::new();
    for (line, version) in [
        ("15.10 (Ubuntu 15.10-1.pgdg24.04+1)", "15.10"),
        ("18.6 (Postgres.app)", "18.6"),
        ("16beta1", "16beta1"),
    ] {
        postgres(&host.bin("a"), line);
        let found = admitted(host.find(HostServer::Postgres, &["a"]));
        assert_eq!(found.version.to_string(), version);
    }
}

#[test]
fn redis_7_0_is_refused_as_too_old() {
    let host = Host::new();
    fake(
        &host.bin("a"),
        "redis-server",
        "--version",
        "Redis server v=7.0.15 sha=00000000:0 malloc=jemalloc-5.3.0 bits=64 build=1",
    );
    let refusal = refused(host.find(HostServer::Redis, &["a"]));
    assert_eq!(refusal.code, BinaryRefusalCode::TooOld);
    assert_eq!(refusal.program, "redis-server");
    assert!(refusal.message.contains("7.0.15"), "{}", refusal.message);
    assert!(
        refusal.message.contains("7.2 or later"),
        "{}",
        refusal.message
    );
}

#[test]
fn redis_7_2_is_admitted() {
    let host = Host::new();
    fake(
        &host.bin("a"),
        "redis-server",
        "--version",
        "Redis server v=7.2.0 sha=00000000:0 malloc=jemalloc-5.3.0 bits=64 build=1",
    );
    let found = admitted(host.find(HostServer::Redis, &["a"]));
    assert_eq!(found.program, "redis-server");
    assert_eq!(found.version.to_string(), "7.2.0");
    assert!(found.companions.is_empty());
}

#[test]
fn valkey_7_1_is_refused_as_too_old() {
    let host = Host::new();
    fake(
        &host.bin("a"),
        "valkey-server",
        "--version",
        "Server v=7.1.9 sha=00000000:0 malloc=jemalloc-5.3.0 bits=64 build=1",
    );
    let refusal = refused(host.find(HostServer::Redis, &["a"]));
    assert_eq!(refusal.code, BinaryRefusalCode::TooOld);
    assert_eq!(refusal.program, "valkey-server");
}

#[test]
fn valkey_7_2_is_admitted() {
    let host = Host::new();
    fake(
        &host.bin("a"),
        "valkey-server",
        "--version",
        "Server v=7.2.5 sha=00000000:0 malloc=jemalloc-5.3.0 bits=64 build=1",
    );
    let found = admitted(host.find(HostServer::Redis, &["a"]));
    assert_eq!(found.program, "valkey-server");
    assert_eq!(found.version.to_string(), "7.2.5");
}

#[test]
fn valkey_8_is_admitted_though_it_prints_another_prefix() {
    let host = Host::new();
    fake(
        &host.bin("a"),
        "valkey-server",
        "--version",
        "Valkey server v=8.1.0 sha=00000000:0 malloc=jemalloc-5.3.0 bits=64 build=1",
    );
    let found = admitted(host.find(HostServer::Redis, &["a"]));
    assert_eq!(found.version.to_string(), "8.1.0");
}

#[test]
fn no_redis_or_valkey_on_path_is_refused_with_how_to_install_either() {
    let host = Host::new();
    let refusal = refused(host.find(HostServer::Redis, &["a"]));
    assert_eq!(refusal.code, BinaryRefusalCode::Missing);
    assert!(
        refusal.message.contains("`redis-server`"),
        "{}",
        refusal.message
    );
    assert!(
        refusal.message.contains("`valkey-server`"),
        "{}",
        refusal.message
    );
    assert!(
        refusal.message.contains("brew install redis"),
        "{}",
        refusal.message
    );
}

#[test]
fn the_first_path_directory_that_holds_redis_or_valkey_wins() {
    let host = Host::new();
    fake(
        &host.bin("a"),
        "valkey-server",
        "--version",
        "Server v=7.2.5 sha=0",
    );
    fake(
        &host.bin("b"),
        "redis-server",
        "--version",
        "Redis server v=8.0.0 sha=0",
    );
    assert_eq!(
        admitted(host.find(HostServer::Redis, &["a", "b"])).program,
        "valkey-server"
    );
    assert_eq!(
        admitted(host.find(HostServer::Redis, &["b", "a"])).program,
        "redis-server"
    );
}

#[test]
fn mailpit_1_27_5_is_refused_as_too_old() {
    let host = Host::new();
    mailpit(&host.bin("a"), "1.27.5");
    let refusal = refused(host.find(HostServer::Mailpit, &["a"]));
    assert_eq!(refusal.code, BinaryRefusalCode::TooOld);
    assert_eq!(refusal.program, "mailpit");
    assert!(refusal.message.contains("1.27.5"), "{}", refusal.message);
    assert!(
        refusal.message.contains("1.27.6 or later"),
        "{}",
        refusal.message
    );
    assert!(
        refusal.message.contains("brew install mailpit"),
        "{}",
        refusal.message
    );
}

#[test]
fn mailpit_1_27_6_is_admitted_and_read_without_a_release_check() {
    let host = Host::new();
    mailpit(&host.bin("a"), "1.27.6");
    let found = admitted(host.find(HostServer::Mailpit, &["a"]));
    assert_eq!(found.program, "mailpit");
    assert_eq!(found.version.to_string(), "1.27.6");
}

#[test]
fn a_mailpit_that_refuses_no_release_check_is_refused_as_too_old() {
    let host = Host::new();
    fake(
        &host.bin("a"),
        "mailpit",
        "version",
        "mailpit v1.20.0 compiled with go1.23 on linux/amd64",
    );
    let refusal = refused(host.find(HostServer::Mailpit, &["a"]));
    assert_eq!(refusal.code, BinaryRefusalCode::TooOld);
    assert!(
        refusal.message.contains("1.27.6 or later"),
        "{}",
        refusal.message
    );
    assert!(
        refusal.message.contains("exited with an error"),
        "{}",
        refusal.message
    );
    assert!(
        refusal
            .message
            .contains("this Mailpit is older than 1.27.6"),
        "{}",
        refusal.message
    );
}

#[test]
fn a_version_command_that_exits_with_an_error_is_refused_as_too_old_and_says_so() {
    let host = Host::new();
    postgres(&host.bin("a"), "");
    script(
        &host.bin("a"),
        "postgres",
        "echo 'postgres (PostgreSQL) 18.6'; exit 3",
    );
    let refusal = refused(host.find(HostServer::Postgres, &["a"]));
    assert_eq!(refusal.code, BinaryRefusalCode::TooOld);
    assert!(
        refusal
            .message
            .contains("exited with an error when run as `postgres --version`"),
        "{}",
        refusal.message
    );
    assert!(
        !refusal.message.contains("older than"),
        "{}",
        refusal.message
    );
}

#[test]
fn a_version_command_that_hangs_past_the_wait_is_refused_as_too_old_and_says_so() {
    let host = Host::new();
    postgres(&host.bin("a"), "");
    script(&host.bin("a"), "postgres", "exec sleep 30");
    let started = Instant::now();
    let refusal = refused(host.find(HostServer::Postgres, &["a"]));
    assert!(started.elapsed() < Duration::from_secs(10));
    assert_eq!(refusal.code, BinaryRefusalCode::TooOld);
    assert!(
        refusal
            .message
            .contains("did not print a version within 2 seconds when run as `postgres --version`"),
        "{}",
        refusal.message
    );
}

#[test]
fn a_program_that_cannot_be_started_is_refused_as_missing_and_says_so() {
    let host = Host::new();
    postgres(&host.bin("a"), "");
    fs::write(
        host.bin("a").join("postgres"),
        "#!/nonexistent/interpreter\n",
    )
    .unwrap();
    let refusal = refused(host.find(HostServer::Postgres, &["a"]));
    assert_eq!(refusal.code, BinaryRefusalCode::Missing);
    assert_eq!(refusal.program, "postgres");
    assert!(
        refusal.message.contains("could not be started"),
        "{}",
        refusal.message
    );
}

#[test]
fn a_file_that_is_not_executable_is_passed_over() {
    let host = Host::new();
    fs::create_dir_all(host.bin("a")).unwrap();
    fs::write(host.bin("a").join("mailpit"), "#!/bin/sh\n").unwrap();
    mailpit(&host.bin("b"), "1.30.0");
    let found = admitted(host.find(HostServer::Mailpit, &["a", "b"]));
    assert_eq!(found.path, host.bin("b").join("mailpit"));
}

#[test]
fn a_directory_named_like_the_program_is_passed_over() {
    let host = Host::new();
    fs::create_dir_all(host.bin("a").join("mailpit")).unwrap();
    fs::set_permissions(
        host.bin("a").join("mailpit"),
        fs::Permissions::from_mode(0o755),
    )
    .unwrap();
    mailpit(&host.bin("b"), "1.30.0");
    let found = admitted(host.find(HostServer::Mailpit, &["a", "b"]));
    assert_eq!(found.path, host.bin("b").join("mailpit"));
}

#[test]
fn a_symlink_to_an_executable_program_is_admitted_at_the_link_path() {
    let host = Host::new();
    let target = mailpit(&host.bin("cellar"), "1.30.0");
    fs::create_dir_all(host.bin("a")).unwrap();
    std::os::unix::fs::symlink(&target, host.bin("a").join("mailpit")).unwrap();
    let found = admitted(host.find(HostServer::Mailpit, &["a"]));
    assert_eq!(found.path, host.bin("a").join("mailpit"));
    assert_eq!(found.version.to_string(), "1.30.0");
}

#[test]
fn a_broken_symlink_is_passed_over() {
    let host = Host::new();
    fs::create_dir_all(host.bin("a")).unwrap();
    std::os::unix::fs::symlink(host.bin("gone"), host.bin("a").join("mailpit")).unwrap();
    mailpit(&host.bin("b"), "1.30.0");
    let found = admitted(host.find(HostServer::Mailpit, &["a", "b"]));
    assert_eq!(found.path, host.bin("b").join("mailpit"));
}

#[test]
fn a_relative_path_directory_is_passed_over() {
    let host = Host::new();
    mailpit(&host.work().join("bin"), "1.30.0");
    let dirs = [PathBuf::from("bin")];
    let refusal = refused(find(HostServer::Mailpit, &dirs, &host.work()));
    assert_eq!(refusal.code, BinaryRefusalCode::Missing);
    let dirs = [host.work().join("bin")];
    admitted(find(HostServer::Mailpit, &dirs, &host.work()));
}

#[test]
fn the_version_is_read_in_the_checkout_directory() {
    let host = Host::new();
    script(&host.bin("a"), "initdb", "true");
    script(&host.bin("a"), "psql", "true");
    script(
        &host.bin("a"),
        "postgres",
        "if [ -f .tool-versions ]; then echo 'postgres (PostgreSQL) 17.2'; else echo 'postgres (PostgreSQL) 14.1'; fi",
    );
    assert_eq!(
        refused(host.find(HostServer::Postgres, &["a"])).code,
        BinaryRefusalCode::TooOld
    );
    fs::write(host.work().join(".tool-versions"), "postgres 17.2\n").unwrap();
    let found = admitted(host.find(HostServer::Postgres, &["a"]));
    assert_eq!(found.version.to_string(), "17.2");
}

#[test]
fn the_refusal_codes_are_spelled_as_mxv_reports_them() {
    assert_eq!(
        BinaryRefusalCode::Missing.as_str(),
        "mxv::service::binary_missing"
    );
    assert_eq!(
        BinaryRefusalCode::TooOld.as_str(),
        "mxv::service::binary_too_old"
    );
    assert_eq!(
        BinaryRefusalCode::WrongServer.as_str(),
        "mxv::service::binary_wrong_server"
    );
}

#[test]
fn versions_compare_by_their_numbers() {
    let version = |text: &str| BinaryVersion::parse(text).unwrap();
    assert!(version("15.0").at_least(&version("15")));
    assert!(version("7.10.0").at_least(&version("7.2")));
    assert!(!version("7.1.99").at_least(&version("7.2")));
    assert!(!version("1.27.5").at_least(&version("1.27.6")));
    assert!(version("2.0.0").at_least(&version("1.27.6")));
    assert_eq!(version("16beta1").to_string(), "16beta1");
    assert!(version("16beta1").at_least(&HostServer::Postgres.floor()));
    assert_eq!(BinaryVersion::parse("beta"), None);
    assert_eq!(BinaryVersion::parse(""), None);
}

/// Checks the real binary of `server` on this machine's PATH, which must
/// be at or above its floor. A machine without it, or with one below its
/// floor, skips the check, unless `MXV_REQUIRE_HOST_BINARIES` is set, as
/// CI's `multiverse` job sets it after it installs PostgreSQL, Redis,
/// Mailpit and MySQL.
fn the_real(server: HostServer) {
    let dirs: Vec<PathBuf> = std::env::var_os("PATH")
        .map(|path| std::env::split_paths(&path).collect())
        .unwrap_or_default();
    let required = std::env::var_os("MXV_REQUIRE_HOST_BINARIES").is_some();
    let work = tempfile::tempdir().unwrap();
    match find(server, &dirs, work.path()) {
        Ok(found) => println!(
            "{} {} at {}",
            found.program,
            found.version,
            found.path.display()
        ),
        Err(refusal) if !required => {
            println!("skipped: {}", refusal.message);
        }
        Err(refusal) => panic!("{}: {}", refusal.code.as_str(), refusal.message),
    }
}

/// Writes a fake `rustack` in `dir` that prints `version` for `--version`,
/// as `rustack --version` prints `rustack 0.12.2`.
fn rustack(dir: &Path, version: &str) -> PathBuf {
    fake(dir, "rustack", "--version", &format!("rustack {version}"))
}

#[test]
fn up_refuses_an_s3_service_when_no_rustack_is_on_path_and_names_how_to_install_it() {
    let host = Host::new();
    fs::create_dir_all(host.bin("a")).unwrap();
    let refusal = refused(host.find(HostServer::Rustack, &["a"]));
    assert_eq!(refusal.code, BinaryRefusalCode::Missing);
    assert_eq!(refusal.program, "rustack");
    assert!(refusal.message.contains("`rustack`"), "{}", refusal.message);
    assert!(
        refusal.message.contains("`cargo install rustack-cli`"),
        "{}",
        refusal.message
    );
}

#[test]
fn a_rustack_on_path_is_recorded_with_its_path_and_version() {
    let host = Host::new();
    let path = rustack(&host.bin("b"), "0.12.2");
    let found = admitted(host.find(HostServer::Rustack, &["a", "b"]));
    assert_eq!(found.server, HostServer::Rustack);
    assert_eq!(found.program, "rustack");
    assert_eq!(found.path, path);
    assert_eq!(found.version.to_string(), "0.12.2");
    assert!(found.companions.is_empty());
}

#[test]
fn rustack_0_12_1_is_refused_as_too_old() {
    let host = Host::new();
    let path = rustack(&host.bin("a"), "0.12.1");
    let refusal = refused(host.find(HostServer::Rustack, &["a"]));
    assert_eq!(refusal.code, BinaryRefusalCode::TooOld);
    assert_eq!(refusal.program, "rustack");
    for part in [
        path.display().to_string().as_str(),
        "0.12.1",
        "Rustack 0.12.2 or later",
        "`cargo install rustack-cli`",
    ] {
        assert!(refusal.message.contains(part), "{}", refusal.message);
    }
}

#[test]
fn rustack_0_12_2_is_admitted() {
    let host = Host::new();
    rustack(&host.bin("a"), "0.12.2");
    let found = admitted(host.find(HostServer::Rustack, &["a"]));
    assert_eq!(found.version.to_string(), "0.12.2");
}

#[test]
fn the_rustack_on_this_machines_path_is_admitted() {
    the_real(HostServer::Rustack);
}

#[test]
fn the_postgres_on_this_machines_path_is_admitted() {
    the_real(HostServer::Postgres);
}

#[test]
fn the_redis_or_valkey_on_this_machines_path_is_admitted() {
    the_real(HostServer::Redis);
}

#[test]
fn the_mailpit_on_this_machines_path_is_admitted() {
    the_real(HostServer::Mailpit);
}

#[test]
fn the_mysql_on_this_machines_path_is_admitted() {
    the_real(HostServer::Mysql);
}

/// Returns a directory below the tests' current directory, which a
/// relative `PATH` entry names, as a repository's `bin` would be.
fn relative_dir() -> (TempDir, PathBuf) {
    let dir = tempfile::tempdir_in(".").unwrap();
    let relative = PathBuf::from(dir.path().file_name().unwrap());
    (dir, relative)
}

#[test]
fn a_program_in_a_relative_path_directory_is_not_found() {
    let (dir, relative) = relative_dir();
    script(dir.path(), "gh", "exit 0");
    assert!(relative.join("gh").is_file());

    assert_eq!(find_program(&[relative], "gh"), None);
}

#[test]
fn a_program_reached_through_an_empty_path_element_is_not_found() {
    let (dir, relative) = relative_dir();
    script(dir.path(), "gh", "exit 0");
    let program = relative.join("gh");

    assert_eq!(
        find_program(&[PathBuf::new()], program.to_str().unwrap()),
        None
    );
}

#[test]
fn a_program_in_an_absolute_path_directory_is_found_after_a_relative_one() {
    let (dir, relative) = relative_dir();
    let found = script(dir.path(), "gh", "exit 0");
    let absolute = fs::canonicalize(dir.path()).unwrap();

    assert_eq!(
        find_program(&[relative, PathBuf::new(), absolute.clone()], "gh"),
        Some(absolute.join("gh"))
    );
    assert!(found.is_file());
}

#[test]
fn a_file_without_an_execute_bit_is_not_found_and_an_executable_one_after_it_is() {
    let plain = tempfile::tempdir().unwrap();
    let path = plain.path().join("aws");
    fs::write(&path, "#!/bin/sh\nexit 0\n").unwrap();
    let runnable = tempfile::tempdir().unwrap();
    let found = script(runnable.path(), "aws", "exit 0");

    assert_eq!(find_program(&[plain.path().to_path_buf()], "aws"), None);
    assert_eq!(
        find_program(
            &[plain.path().to_path_buf(), runnable.path().to_path_buf()],
            "aws"
        ),
        Some(found)
    );
}

/// Writes a fake `mysqld` in `dir` that prints `version` after `Ver` for
/// `--version`, ending its line with `comment`, with `mysql` beside it.
fn mysqld(dir: &Path, version: &str, comment: &str) -> PathBuf {
    script(dir, "mysql", "echo 'mysql  Ver 0'");
    fake(
        dir,
        "mysqld",
        "--version",
        &format!(
            "{}/mysqld  Ver {version} for macos15 on arm64 ({comment})",
            dir.display()
        ),
    )
}

/// The comment that Oracle's own MySQL builds end their version line with.
const ORACLE: &str = "MySQL Community Server - GPL";

#[test]
fn no_mysqld_on_path_is_refused_with_how_to_install_it() {
    let host = Host::new();
    fs::create_dir_all(host.bin("a")).unwrap();
    let refusal = refused(host.find(HostServer::Mysql, &["a"]));
    assert_eq!(refusal.code, BinaryRefusalCode::Missing);
    assert_eq!(refusal.program, "mysqld");
    for part in ["`mysqld`", "PATH", "`brew install mysql`"] {
        assert!(refusal.message.contains(part), "{}", refusal.message);
    }
}

#[test]
fn mysqld_9_6_is_refused_as_too_old() {
    let host = Host::new();
    let path = mysqld(&host.bin("a"), "9.6.0", ORACLE);
    let refusal = refused(host.find(HostServer::Mysql, &["a"]));
    assert_eq!(refusal.code, BinaryRefusalCode::TooOld);
    assert_eq!(refusal.program, "mysqld");
    for part in [
        path.display().to_string().as_str(),
        "9.6.0",
        "MySQL 9.7 or later",
        "`brew install mysql`",
    ] {
        assert!(refusal.message.contains(part), "{}", refusal.message);
    }
}

#[test]
fn mysqld_9_7_0_is_admitted() {
    let host = Host::new();
    let path = mysqld(&host.bin("b"), "9.7.0", ORACLE);
    let found = admitted(host.find(HostServer::Mysql, &["a", "b"]));
    assert_eq!(found.server, HostServer::Mysql);
    assert_eq!(found.program, "mysqld");
    assert_eq!(found.path, path);
    assert_eq!(found.version.to_string(), "9.7.0");
    assert_eq!(found.companions, vec![host.bin("b").join("mysql")]);
}

#[test]
fn a_mariadb_mysqld_is_refused_by_name() {
    for version in ["11.8.3-MariaDB", "10.6.12-MariaDB-log"] {
        let host = Host::new();
        let path = mysqld(&host.bin("a"), version, "Homebrew");
        let refusal = refused(host.find(HostServer::Mysql, &["a"]));
        assert_eq!(refusal.code, BinaryRefusalCode::WrongServer, "{version}");
        assert_eq!(refusal.code.as_str(), "mxv::service::binary_wrong_server");
        assert_eq!(refusal.program, "mysqld");
        assert_eq!(
            refusal.message,
            format!(
                "\"{}\" is MariaDB, and mxv runs only Oracle's MySQL, 9.7 or later; install it with `brew unlink mariadb` followed by `brew install mysql`, or with any tool that puts `mysqld` and `mysql` in one directory of PATH",
                path.display()
            )
        );
    }
}

#[test]
fn a_mysqld_in_a_folder_named_mariadb_is_admitted() {
    let host = Host::new();
    mysqld(&host.bin("MariaDB"), "9.7.4", ORACLE);
    let found = admitted(host.find(HostServer::Mysql, &["MariaDB"]));
    assert_eq!(found.version.to_string(), "9.7.4");
}

#[test]
fn mysqld_26_10_0_1_printing_ver_26_10_0_is_admitted() {
    let host = Host::new();
    mysqld(&host.bin("a"), "26.10.0", ORACLE);
    let found = admitted(host.find(HostServer::Mysql, &["a"]));
    assert_eq!(found.version.to_string(), "26.10.0");
}

#[test]
fn a_homebrew_mysqld_whose_line_ends_homebrew_is_admitted() {
    let host = Host::new();
    mysqld(&host.bin("a"), "26.10.0", "Homebrew");
    let found = admitted(host.find(HostServer::Mysql, &["a"]));
    assert_eq!(found.version.to_string(), "26.10.0");
}

#[test]
fn a_mysqld_without_mysql_beside_it_is_refused_as_missing() {
    let host = Host::new();
    let path = fake(
        &host.bin("a"),
        "mysqld",
        "--version",
        &format!("mysqld  Ver 9.7.4 for macos15 on arm64 ({ORACLE})"),
    );
    script(&host.bin("b"), "mysql", "true");
    let refusal = refused(host.find(HostServer::Mysql, &["a", "b"]));
    assert_eq!(refusal.code, BinaryRefusalCode::Missing);
    assert_eq!(refusal.program, "mysql");
    assert!(
        refusal.message.contains(&path.display().to_string()),
        "{}",
        refusal.message
    );
}

#[test]
fn a_mysqld_that_prints_no_ver_is_refused_as_too_old() {
    let host = Host::new();
    mysqld(&host.bin("a"), "", ORACLE);
    script(&host.bin("a"), "mysqld", "echo 'mysqld 9.7.4'");
    let refusal = refused(host.find(HostServer::Mysql, &["a"]));
    assert_eq!(refusal.code, BinaryRefusalCode::TooOld);
    assert!(
        refusal.message.contains("printed no version"),
        "{}",
        refusal.message
    );
}

#[test]
fn the_floci_on_this_machines_path_is_admitted() {
    the_real(HostServer::Floci);
}
