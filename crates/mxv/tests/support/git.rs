//! Git repositories that the end-to-end tests build in temporary
//! directories, and the variables that each run of `mxv` gets.

use std::path::{Path, PathBuf};

// mxv keeps saved secrets in the scratch directory that `MXV_TEST_KEYCHAIN`
// names only when it is built with debug assertions, as
// `Environment::read` in `src/environment.rs` checks. Without them every
// run of mxv here would read and delete items of the person's login
// Keychain, so a test build without them does not compile.
#[cfg(not(debug_assertions))]
compile_error!(
    "mxv's tests need debug assertions: without them mxv ignores MXV_TEST_KEYCHAIN \
     and its tests would read and delete items of the login Keychain. \
     Run the tests in a debug build, without --release."
);
use std::process::Command;

/// The `PATH` of each run, which finds git on Linux and macOS. It leaves
/// out `/opt/homebrew/bin` and `/usr/local/bin`, where the real 1Password
/// CLI is installed, so a test reaches `op` only through a fake that it
/// puts first on `PATH`.
///
/// On macOS the directory of the Command Line Tools comes first, because it
/// holds git itself. `/usr/bin/git` there is a stand-in that looks git up
/// through `xcrun` on every call, and one `mxv archive` runs about 200 gits,
/// so it took more than twice as long with the stand-in. Where the Command
/// Line Tools are not installed, the tests run `/usr/bin/git`.
/// tests/sandbox.rs runs mxv with `/usr/bin:/bin` alone, so mxv is tested
/// with the stand-in too.
#[cfg(target_os = "macos")]
pub(crate) const PATH: &str = "/Library/Developer/CommandLineTools/usr/bin:/usr/bin:/bin";
#[cfg(not(target_os = "macos"))]
pub(crate) const PATH: &str = "/usr/bin:/bin";

/// The variables that keep git from reading the person's own configuration
/// and give commits an author, that keep mxv's saved secrets in a
/// directory under the test's state directory in place of the person's
/// login Keychain, and that keep mxv away from the deadband daemon of the
/// machine that runs the tests.
///
/// No daemon listens on the `DEADBAND_SOCKET` here, so mxv starts a build, a
/// task or an `mxv exec` command at once. Without it mxv would ask the
/// machine's own daemon for a place. A test run that deadband admitted may
/// hold the only place, and then the test and the run would wait for each
/// other without end. A test that starts a daemon of its own sets
/// `DEADBAND_SOCKET` after these variables.
pub(crate) const GIT_ENV: &[(&str, &str)] = &[
    ("GIT_CONFIG_GLOBAL", "/dev/null"),
    ("GIT_CONFIG_NOSYSTEM", "1"),
    ("GIT_AUTHOR_NAME", "Test"),
    ("GIT_AUTHOR_EMAIL", "test@example.invalid"),
    ("GIT_COMMITTER_NAME", "Test"),
    ("GIT_COMMITTER_EMAIL", "test@example.invalid"),
    ("MXV_TEST_KEYCHAIN", "1"),
    ("DEADBAND_SOCKET", "/nonexistent/deadband.sock"),
];

/// Runs git in `dir` with `args` and returns its standard output.
pub(crate) fn git(dir: &Path, args: &[&str]) -> String {
    #[expect(
        clippy::disallowed_methods,
        reason = "the test fixture runs git to build repositories"
    )]
    let output = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .env("PATH", PATH)
        .envs(GIT_ENV.iter().copied())
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}

/// Creates, in `root`, a bare repository `origin.git` with one commit on
/// `main` and a clone of it named `app` whose `origin` is the relative
/// path `../origin.git`, so a copy of `root` keeps working. Returns the
/// clone's path.
pub(crate) fn repository(root: &Path) -> PathBuf {
    let seed = root.join("seed");
    std::fs::create_dir(&seed).unwrap();
    git(&seed, &["init", "--quiet", "--initial-branch=main"]);
    git(
        &seed,
        &["commit", "--quiet", "--allow-empty", "-m", "Start"],
    );
    git(root, &["clone", "--quiet", "--bare", "seed", "origin.git"]);
    std::fs::remove_dir_all(&seed).unwrap();
    git(root, &["clone", "--quiet", "origin.git", "app"]);
    let clone = root.join("app");
    git(&clone, &["remote", "set-url", "origin", "../origin.git"]);
    // A worktree workspace shares this repository's config, which mxv only
    // reads. Without this setting each commit in such a worktree starts a
    // detached `git maintenance run` that `mxv remove` counts as a process
    // in the workspace when the machine is busy. mxv turns the setting off
    // itself only in the clones that it makes.
    git(&clone, &["config", "maintenance.auto", "false"]);
    clone
}
