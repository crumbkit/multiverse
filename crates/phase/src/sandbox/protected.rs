//! The paths that every sandbox denies: the credentials and configuration
//! in the home directory, the Keychains and the directory of the agent's
//! socket, and [`Protected`], a denied path with its exceptions.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::canonical;

/// A path that the sandbox always denies, apart from the directories inside
/// it that the app may use.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Protected {
    /// The path, canonical.
    pub(super) path: PathBuf,
    /// The directories inside it that the app may use, as the caller names
    /// them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(super) except: Vec<PathBuf>,
}

impl Protected {
    /// Returns the protection of `path`.
    pub(crate) fn path(path: &Path) -> Self {
        Self {
            path: canonical(path),
            except: Vec::new(),
        }
    }

    /// Returns the protection of the name `path` itself, not resolved, so it
    /// covers a symbolic link there and not the link's target.
    pub(super) fn named(path: &Path) -> Self {
        Self {
            path: path.to_path_buf(),
            except: Vec::new(),
        }
    }

    /// Returns the protection of `path` apart from each of `except`, which
    /// the caller has resolved as far as they may be. They are held as they
    /// stand, so a link in place of one is no exception for its target.
    pub(super) fn except(path: &Path, except: &[&Path]) -> Self {
        Self {
            path: canonical(path),
            except: except.iter().map(|path| path.to_path_buf()).collect(),
        }
    }

    /// Reports whether allowing `allowed`, a canonical path, would reach
    /// the protected path: it covers the protected path, or lies inside it
    /// and outside its exceptions.
    pub(super) fn reached_by(&self, allowed: &Path) -> bool {
        let covers = self.path.starts_with(allowed);
        let inside = allowed.starts_with(&self.path)
            && !self.except.iter().any(|except| allowed.starts_with(except));
        covers || inside
    }
}

/// The paths in the home directory that every sandbox protects: the
/// credentials and configuration of ssh, AWS, GitHub's CLI, Docker, netrc,
/// git, gpg, Cargo, npm, PyPI, Kubernetes, Google Cloud and Azure, the
/// shells' startup files, the agents' own directories, mise's
/// configuration, and on macOS the Keychains and the user's launch agents.
const HOME_PROTECTED: &[&str] = &[
    ".ssh",
    ".aws",
    ".config/gh",
    ".docker",
    ".netrc",
    ".git-credentials",
    ".gnupg",
    ".cargo/credentials.toml",
    ".cargo/credentials",
    ".cargo/config.toml",
    ".cargo/config",
    ".gitconfig",
    ".config/git",
    ".npmrc",
    ".pypirc",
    ".kube",
    ".config/gcloud",
    ".azure",
    ".config/mise",
    ".claude",
    ".codex",
    ".profile",
    ".bashrc",
    ".bash_profile",
    ".bash_login",
    ".zshrc",
    ".zshenv",
    ".zprofile",
    ".zlogin",
    ".zlogout",
    ".config/fish",
    #[cfg(target_os = "macos")]
    "Library/Keychains",
    #[cfg(target_os = "macos")]
    "Library/LaunchAgents",
];

/// The protected paths in the home directory whose own metadata a
/// sandboxed process may read: git's global configuration file and its
/// XDG directory and file. libgit2, which cargo uses for git dependencies,
/// stats `~/.gitconfig`, and when the stat fails it treats a git
/// dependency that cargo fetched outside the sandbox as unusable and tries
/// to delete it, so cargo exits with status 101. No other protected path
/// keeps its metadata, because cargo stops when it can stat
/// `~/.cargo/config.toml` but cannot read it.
pub(super) const HOME_METADATA: &[&str] = &[".gitconfig", ".config/git", ".config/git/config"];

/// Returns the protected paths that every sandbox has on this platform:
/// [`HOME_PROTECTED`], the system Keychains, and the directory of the
/// agent's socket.
pub(super) fn always_protected(home: Option<&Path>) -> Vec<Protected> {
    let mut paths: Vec<PathBuf> = home
        .map(|home| HOME_PROTECTED.iter().map(|name| home.join(name)).collect())
        .unwrap_or_default();
    // Every per-user temporary directory that macOS hands out, including
    // the one that holds the agent's socket, lies under /private/var/folders.
    #[cfg(target_os = "macos")]
    paths.extend([
        PathBuf::from("/private/var/folders"),
        PathBuf::from("/Library/Keychains"),
    ]);
    #[cfg(target_os = "linux")]
    paths.push(PathBuf::from(format!(
        "/run/user/{}",
        rustix::process::getuid().as_raw()
    )));
    paths.iter().map(|path| Protected::path(path)).collect()
}
