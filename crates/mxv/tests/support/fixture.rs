//! The fixture in which the convention tests and the terminal test run the
//! examples of `mxv`: the variables of each run and a directory of git
//! repositories.
//!
//! The module uses `crate::support`, so a test file that includes it must
//! also mount `support/git.rs` as the module `support`.

use tempfile::TempDir;

use crate::support::{PATH, git, repository};

/// The variables of every run: a `PATH` that finds git, and git without
/// the person's configuration. `MXV_ROOT` is unset, so the workspace root
/// comes from the config file of `tests/fixtures/xdg`. The saved secrets go
/// to a directory under the state directory in place of the login
/// Keychain, and no daemon listens on the deadband socket, as `GIT_ENV` of
/// `support/git.rs` explains.
pub(crate) const ENV: &[(&str, &str)] = &[
    ("PATH", PATH),
    ("GIT_CONFIG_GLOBAL", "/dev/null"),
    ("GIT_CONFIG_NOSYSTEM", "1"),
    ("MXV_TEST_KEYCHAIN", "1"),
    ("DEADBAND_SOCKET", "/nonexistent/deadband.sock"),
];

/// The directory of repositories that each run starts in a fresh copy of,
/// which the test deletes when it drops.
#[derive(Debug)]
pub(crate) struct Repositories {
    /// The temporary directory.
    _dir: TempDir,
    /// The directory's canonical path.
    pub(crate) path: String,
    /// The variables of [`ENV`], and those that make git read
    /// `github.com/acme/app` and `github.com/acme/web`, the origins that the
    /// examples of `mxv new` name, from `app` and `web` in the directory. So
    /// no run reaches the network.
    pub(crate) env: &'static [(&'static str, &'static str)],
}

/// Returns the variables of a run whose origins lie in the directory `path`.
/// They stay in memory until the test's process ends, because the settings of
/// crumbkit-test borrow them.
fn env(path: &str) -> &'static [(&'static str, &'static str)] {
    let key: &str = format!("url.file://{path}/.insteadOf").leak();
    let mut env = ENV.to_vec();
    env.extend([
        ("GIT_CONFIG_COUNT", "1"),
        ("GIT_CONFIG_KEY_0", key),
        ("GIT_CONFIG_VALUE_0", "ssh://git@github.com/acme/"),
        ("GIT_SSH_COMMAND", "false"),
    ]);
    env.leak()
}

/// Returns a new directory of repositories: a bare `origin.git`, its clones
/// `app` and `web`, a repository `plain` without an origin, a clone
/// `fresh` of an origin without commits, a clone `queried` whose origin is a
/// URL with a query, and a clone `hosted` whose origin is a hosted URL and
/// whose `mxv.toml` declares the unit `server`. The clone `app` also holds a branch named
/// `taken`, and its origin a branch named `login`.
pub(crate) fn repositories() -> Repositories {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let app = repository(&root);
    git(&app, &["branch", "taken"]);
    git(&app, &["push", "--quiet", "origin", "main:login"]);
    git(&root, &["clone", "--quiet", "origin.git", "web"]);
    git(
        &root.join("web"),
        &["remote", "set-url", "origin", "../origin.git"],
    );
    let plain = root.join("plain");
    std::fs::create_dir(&plain).unwrap();
    git(&plain, &["init", "--quiet"]);
    git(
        &root,
        &[
            "init",
            "--quiet",
            "--bare",
            "--initial-branch=main",
            "empty.git",
        ],
    );
    git(&root, &["clone", "--quiet", "empty.git", "fresh"]);
    git(
        &root.join("fresh"),
        &["remote", "set-url", "origin", "../empty.git"],
    );
    git(&root, &["clone", "--quiet", "origin.git", "queried"]);
    git(
        &root.join("queried"),
        &[
            "remote",
            "set-url",
            "origin",
            "https://example.invalid/acme/app?ref=main",
        ],
    );
    git(&root, &["clone", "--quiet", "origin.git", "hosted"]);
    let hosted = root.join("hosted");
    git(
        &hosted,
        &[
            "remote",
            "set-url",
            "origin",
            "https://example.invalid/acme/app",
        ],
    );
    declare_server(&hosted);
    let path = root.to_str().unwrap().to_owned();
    let env = env(&path);
    Repositories {
        _dir: dir,
        path,
        env,
    }
}

/// Writes an `mxv.toml` that declares the unit `server` into the checkout
/// `dir`, as a person would by hand.
fn declare_server(dir: &std::path::Path) {
    #[expect(
        clippy::disallowed_methods,
        reason = "the fixture writes a file that a person would write by hand"
    )]
    std::fs::write(
        dir.join("mxv.toml"),
        "[processes.server]\nargv = [\"true\"]\n",
    )
    .unwrap();
}
