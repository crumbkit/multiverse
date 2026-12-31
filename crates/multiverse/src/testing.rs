//! Git repositories that the unit tests create in temporary directories.

use std::path::{Path, PathBuf};
use std::process::Command;

use tempfile::TempDir;

use crate::address::{Address, ChosenBy};
use crate::repo_url::GitRemote;

/// A temporary directory that holds a bare repository `origin.git` with one
/// commit on `main`, and a clone of it, `app`, whose `origin` is that
/// bare repository.
pub(crate) struct Fixture {
    /// The temporary directory, which is deleted when the fixture drops.
    pub(crate) dir: TempDir,
    /// The clone's top-level directory.
    pub(crate) clone: PathBuf,
    /// The bare repository.
    pub(crate) origin: PathBuf,
}

/// Runs git in `dir` with `args` and the test identity, without the
/// person's own git configuration, and returns its standard output.
pub(crate) fn git(dir: &Path, args: &[&str]) -> String {
    #[expect(
        clippy::disallowed_methods,
        reason = "no limit: the test fixture runs git on local repositories that it builds, and a git that hangs holds up only the test"
    )]
    let output = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_AUTHOR_NAME", "Test")
        .env("GIT_AUTHOR_EMAIL", "test@example.invalid")
        .env("GIT_COMMITTER_NAME", "Test")
        .env("GIT_COMMITTER_EMAIL", "test@example.invalid")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}

/// Makes a named pipe at `path`.
pub(crate) fn named_pipe(path: &Path) {
    #[expect(
        clippy::disallowed_methods,
        reason = "no limit: mkfifo makes one directory entry and waits for nothing"
    )]
    let made = Command::new("mkfifo").arg(path).status();
    assert!(made.unwrap().success());
}

/// Returns the `PATH` of the test alone, as the caller's environment of a sealed
/// git command, so the command runs the git that [`git`] runs.
pub(crate) fn own_path() -> std::collections::BTreeMap<String, String> {
    #[expect(
        clippy::disallowed_methods,
        reason = "the test gives git the PATH that git is found on"
    )]
    let path = std::env::var("PATH").unwrap_or_default();
    std::collections::BTreeMap::from([("PATH".to_owned(), path)])
}

/// Returns a new fixture whose clone is named `app`.
pub(crate) fn fixture() -> Fixture {
    fixture_named("app")
}

/// Returns a new fixture whose clone is named `name`.
pub(crate) fn fixture_named(name: &str) -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let seed = root.join("seed");
    std::fs::create_dir(&seed).unwrap();
    git(&seed, &["init", "--quiet", "--initial-branch=main"]);
    git(
        &seed,
        &["commit", "--quiet", "--allow-empty", "-m", "Start"],
    );
    let origin = root.join("origin.git");
    git(&root, &["clone", "--quiet", "--bare", "seed", "origin.git"]);
    git(&root, &["clone", "--quiet", "origin.git", name]);
    Fixture {
        dir,
        clone: root.join(name),
        origin,
    }
}

/// Adds a commit to `main` in the bare repository of `fixture`, through
/// a second clone, and returns the commit.
pub(crate) fn advance_origin(fixture: &Fixture) -> String {
    let root = fixture.dir.path().canonicalize().unwrap();
    let other = root.join("other");
    if !other.exists() {
        git(&root, &["clone", "--quiet", "origin.git", "other"]);
    }
    git(&other, &["pull", "--quiet"]);
    git(
        &other,
        &["commit", "--quiet", "--allow-empty", "-m", "Advance"],
    );
    git(&other, &["push", "--quiet", "origin", "main"]);
    git(&other, &["rev-parse", "HEAD"]).trim().to_owned()
}

/// Adds a commit to the branch `branch` in the bare repository of `fixture`,
/// through a second clone, and returns the commit. A branch that the bare
/// repository lacks starts from its `main`.
pub(crate) fn push_branch(fixture: &Fixture, branch: &str) -> String {
    let root = fixture.dir.path().canonicalize().unwrap();
    let other = root.join("other");
    if !other.exists() {
        git(&root, &["clone", "--quiet", "origin.git", "other"]);
    }
    git(&other, &["fetch", "--quiet", "--prune", "origin"]);
    let held = git(
        &other,
        &["for-each-ref", &format!("refs/remotes/origin/{branch}")],
    );
    let from = if held.is_empty() { "main" } else { branch };
    let start = format!("refs/remotes/origin/{from}");
    git(&other, &["checkout", "--quiet", "--detach", &start]);
    let message = format!("Work on {branch}");
    git(
        &other,
        &["commit", "--quiet", "--allow-empty", "-m", &message],
    );
    let target = format!("HEAD:refs/heads/{branch}");
    git(&other, &["push", "--quiet", "origin", &target]);
    let commit = git(&other, &["rev-parse", "HEAD"]).trim().to_owned();
    git(&other, &["checkout", "--quiet", "main"]);
    commit
}

/// Makes `commit` the head of the pull request `number` of the bare
/// repository of `fixture`, as GitHub names it.
pub(crate) fn open_pull_request(fixture: &Fixture, number: u64, commit: &str) {
    let reference = format!("refs/pull/{number}/head");
    git(&fixture.origin, &["update-ref", &reference, commit]);
}

/// Returns `url` as an address that the person chose.
pub(crate) fn by_person(url: &GitRemote) -> Address {
    Address {
        url: url.clone(),
        chosen_by: ChosenBy::Person,
    }
}

/// Writes `text` to the file at `path`, as a person editing a checkout or a
/// record by hand would.
pub(crate) fn write(path: impl AsRef<Path>, text: impl AsRef<[u8]>) {
    #[expect(
        clippy::disallowed_methods,
        reason = "the tests write files that a person would edit by hand"
    )]
    std::fs::write(path, text).unwrap();
}

/// Gives the repository at `checkout` a file system monitor, a script in
/// `dir`, that tells git that no file ever changes.
pub(crate) fn silent_monitor(checkout: &Path, dir: &Path) {
    use std::os::unix::fs::PermissionsExt as _;
    let script = dir.join("silent-monitor");
    write(&script, "#!/bin/sh\nprintf 'token\\0'\n");
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    git(
        checkout,
        &["config", "core.fsmonitor", script.to_str().unwrap()],
    );
    git(checkout, &["update-index", "--fsmonitor"]);
    git(checkout, &["status", "--porcelain"]);
}

/// Returns how a checkout of a workspace of clones is made, for a test
/// record whose checkouts no test clones: a clone of a mirror that does
/// not exist.
pub(crate) fn unmade_clone() -> crate::record::Made {
    crate::record::Made::clone_of(PathBuf::from("/nowhere/mirrors/app.git"))
}

/// The SSH URL that the tests give an origin. `.invalid` is a name that no
/// network resolves, so only the fake ssh of [`fake_ssh`] can answer it.
pub(crate) const SSH_ORIGIN: &str = "ssh://git@example.invalid/acme/app.git";

/// A stand-in for ssh that answers at once. Its first word chooses how the
/// host answers: `deny` refuses every key, `unknown` shows a host key that
/// the known hosts file lacks, `changed` shows a host key that differs from
/// the known one, and `accept` serves the repository `ORIGIN` with
/// `git upload-pack`. Each run appends its words and the values of
/// `SSH_ASKPASS` and `SSH_ASKPASS_REQUIRE` to the file `LOG`.
///
/// A real ssh asks a question, and waits, when it lacks a usable key or
/// knows no key for the host, unless `SSH_ASKPASS_REQUIRE=force` sends the
/// question to an askpass program. The stand-in prints ssh's own line and
/// exits with 255 when those variables would send the question to the
/// program, and otherwise prints `fake ssh would prompt` and exits with 97,
/// so a test that fails still fails at once.
const FAKE_SSH: &str = r#"#!/bin/sh
mode=$1
shift
printf 'args: %s %s\nSSH_ASKPASS=%s\nSSH_ASKPASS_REQUIRE=%s\n' "$mode" "$*" "${SSH_ASKPASS-}" "${SSH_ASKPASS_REQUIRE-}" >> 'LOG'
for word in "$@"; do
  [ "$word" = -G ] && exit 0
done
if [ "$mode" = accept ]; then
  exec git upload-pack 'ORIGIN'
fi
if [ "${SSH_ASKPASS_REQUIRE-}" = force ] && [ -n "${SSH_ASKPASS-}" ]; then
  case $mode in
    deny) echo 'git@example.invalid: Permission denied (publickey).' >&2 ;;
    changed)
      echo '@    WARNING: REMOTE HOST IDENTIFICATION HAS CHANGED!     @' >&2
      echo 'Host key verification failed.' >&2 ;;
    *) echo 'Host key verification failed.' >&2 ;;
  esac
  exit 255
fi
echo 'fake ssh would prompt' >&2
exit 97
"#;

/// A fake ssh written by [`fake_ssh`].
pub(crate) struct FakeSsh {
    /// The script.
    pub(crate) program: PathBuf,
    /// The file that each run of the script appends to.
    pub(crate) log: PathBuf,
}

impl FakeSsh {
    /// Returns the SSH command that runs the script in `mode`, as a person
    /// would write it in `core.sshCommand` or `GIT_SSH_COMMAND`.
    pub(crate) fn command(&self, mode: &str) -> String {
        format!("{} {mode}", self.program.display())
    }

    /// Returns what the runs of the script have logged.
    #[expect(
        clippy::disallowed_methods,
        reason = "the fake ssh logs its runs to a file that the test reads"
    )]
    pub(crate) fn logged(&self) -> String {
        std::fs::read_to_string(&self.log).unwrap_or_default()
    }
}

/// Writes the fake ssh of [`FAKE_SSH`] into `dir`, serving `origin` in its
/// `accept` mode.
pub(crate) fn fake_ssh(dir: &Path, origin: &Path) -> FakeSsh {
    use std::os::unix::fs::PermissionsExt as _;
    let program = dir.join("fake-ssh");
    let log = dir.join("fake-ssh.log");
    let script = FAKE_SSH
        .replace("'LOG'", &format!("'{}'", log.display()))
        .replace("'ORIGIN'", &format!("'{}'", origin.display()));
    write(&program, script);
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
    FakeSsh { program, log }
}

/// Returns the app names `names` as text, to compare them with literals.
pub(crate) fn texts<'a>(names: impl IntoIterator<Item = &'a phase::AppName>) -> Vec<&'a str> {
    names.into_iter().map(phase::AppName::as_str).collect()
}

/// Returns `manifest`, a checkout's own file, with the names that it has in
/// a merged manifest where the checkout's prefix is `prefix`.
pub(crate) fn merged(
    manifest: &crate::manifest::Manifest,
    prefix: &str,
) -> crate::manifest::Manifest {
    let rename = |name: &str| crate::lookup::prefixed(prefix, name);
    manifest
        .services_renamed(&rename)
        .units_renamed(&rename)
        .unwrap()
}

/// Gives the repository with the git directory `git_dir` a filter for every
/// file, which writes a line to the file `ran`.
pub(crate) fn name_programs(git_dir: &Path, ran: &Path) {
    use std::os::unix::fs::PermissionsExt as _;
    let program = git_dir.join("filter");
    // A filter that leaves input unread can stop git with a broken pipe.
    let script = format!("#!/bin/sh\necho filter >> '{}'\nexec cat\n", ran.display());
    write(&program, script);
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
    let config = git_dir.join("config").display().to_string();
    let program = program.display().to_string();
    let set = ["config", "--file", &config, "filter.named.clean", &program];
    git(git_dir, &set);
    std::fs::create_dir_all(git_dir.join("info")).unwrap();
    write(git_dir.join("info/attributes"), "* filter=named\n");
}

/// Checks that the filter of [`name_programs`] runs, and so makes the file `ran`,
/// once git reads the changes of the repository in `folder`.
pub(crate) fn filter_runs(folder: &Path, ran: &Path) {
    git(folder, &["--no-optional-locks", "status"]);
    assert!(ran.exists(), "the filter does not run");
}

/// Puts a repository of its own, on the commit of the `HEAD` of `origin`, in the
/// place of the one in `folder`, whose files stay, and returns its git directory.
pub(crate) fn replace_repository(folder: &Path, origin: &Path) -> PathBuf {
    let own = folder.join(".git");
    std::fs::remove_file(&own).unwrap();
    git(folder, &["init", "--quiet"]);
    git(
        folder,
        &["remote", "add", "origin", origin.to_str().unwrap()],
    );
    git(folder, &["fetch", "--quiet", "origin"]);
    let commit = git(origin, &["rev-parse", "HEAD"]);
    git(folder, &["reset", "--quiet", commit.trim()]);
    own
}
