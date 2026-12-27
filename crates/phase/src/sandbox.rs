//! The operating system's sandbox around a host process (decision P9).
//!
//! A host app that declares `[permissions]` runs each of its processes
//! under the sandbox, through the `nono` library: Seatbelt on macOS and
//! Landlock on Linux. An app without permissions runs unsandboxed, and the
//! plan records that, because it writes the app's permissions as `null`.
//! On a platform with no sandbox that phase supports, or a Linux kernel
//! whose Landlock cannot restrict TCP ports, an app with permissions runs
//! unsandboxed too, and `status` shows why. Landlock leaves Unix sockets
//! open, so phase still applies it on Linux but `status` reports the
//! process as unsandboxed ([`LANDLOCK_UNSANDBOXED`]). Seatbelt is reported
//! as a partial sandbox ([`SEATBELT_PARTIAL`]).
//!
//! The engine turns the plan into a [`SandboxSpec`]: the paths the process
//! may read and write, the paths it may only read, the ports it may listen
//! on and connect to, and the paths it is always denied. The spec holds
//! canonical paths and ports, never an environment value. The keeper
//! starts the app through the launcher, the program that links phase run
//! as `<keeper words> --sandboxed <spec> -- <app command>`, which checks
//! the spec again, applies the sandbox to itself and then replaces itself
//! with the app. So every start of the app, including each restart by its
//! keeper, runs under the sandbox, and the app's pid is the launcher's.
//!
//! The spec allows reading the system's own directories, the toolchain
//! directories that `PATH` names (Cargo, rustup, mise and the program
//! directories of Homebrew) and the app's checkout. A `PATH` entry that
//! leads through a symbolic link inside a path that an app of the plan may
//! write adds nothing. It allows writing the
//! app's own state directory, `<phase state>/apps/<workspace id>/<app>/state`,
//! its temporary directory `.../tmp`, which becomes the app's `TMPDIR`, and
//! the paths its permissions add. phase refuses to build a spec whose
//! allowed paths cover or lie inside a protected path: the credentials in
//! the home directory, the Keychains, the per-user temporary directory
//! that holds the agent's socket, phase's own state directory, the paths
//! the host program protects, and the workspace's own directory outside the
//! app's checkout. It also refuses a spec whose write paths reach a path
//! the app may only read: the launcher program and its directory, the
//! `PATH` directories, the toolchain directories and the checkout's
//! `.git`, or whose write paths a symbolic link below the checkout leads to
//! another place than their own names say. On macOS the profile also denies
//! the protected and read-only paths explicitly.
//!
//! The network is loopback only until phase runs its allowlist proxy: the
//! app may listen on the ports its permissions name and connect to the
//! ports that the apps its `connect` names serve. The plan refuses a
//! `connect` that names an external host or an app the app does not depend
//! on. On macOS phase writes its own Seatbelt rules for those ports,
//! because nono's port rules allow binding any port. Seatbelt
//! applies the last rule that matches, so the rules work only because nono
//! writes them after its `(deny network*)`, which it does for every rule
//! that starts with `(allow network`. The exact pin of nono in Cargo.toml,
//! a unit test of the rules' prefix and the macOS test of a sandboxed
//! process's ports guard that order.

use std::collections::BTreeSet;
use std::ffi::OsString;
use std::fmt;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde::{Deserialize, Serialize};

use crate::plan::{AppPlan, RunnerKind};
use crate::printable::in_quotes;

mod build;
#[cfg(all(feature = "sandbox", any(target_os = "macos", target_os = "linux")))]
mod capabilities;
mod error;
mod inside;
mod launch;
mod linked;
mod path_entry;
mod platform;
mod program;
mod protected;
#[cfg(any(all(feature = "sandbox", target_os = "macos"), test))]
mod seatbelt;
mod system_paths;
mod verify;

#[cfg(test)]
mod tests;

pub(crate) use build::AppDirs;
#[cfg(test)]
use build::unmade;
pub(crate) use build::{Context, WorkspacePaths, spec};
#[cfg(all(feature = "sandbox", any(target_os = "macos", target_os = "linux")))]
pub(crate) use capabilities::capabilities;
pub(crate) use error::SandboxError;
pub(crate) use launch::launcher_command;
pub use launch::{SANDBOX_REFUSED, launch};
#[cfg(not(feature = "sandbox"))]
pub(crate) use platform::UNBUILT;
pub(crate) use platform::{Platform, platform};
pub(crate) use program::grant_program;
pub(crate) use protected::Protected;
#[cfg(test)]
use system_paths::{
    add_toolchain, developer_dir, homebrew_deny, homebrew_read, toolchain, usr_without_local_data,
};
pub(crate) use verify::verify;
use verify::{check, is_profile_path};

/// Whether a host process runs under the sandbox, as `status` shows it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case", deny_unknown_fields)]
#[non_exhaustive]
pub enum Sandboxing {
    /// The process runs under macOS's Seatbelt, which confines it only in
    /// part: [`SEATBELT_PARTIAL`] says what the sandbox cannot enforce.
    #[non_exhaustive]
    Seatbelt {
        /// What Seatbelt leaves unrestricted.
        partial: String,
    },
    /// The process runs without a sandbox, for this reason. On Linux phase
    /// still applies Landlock, which [`LANDLOCK_UNSANDBOXED`] explains.
    #[non_exhaustive]
    Unsandboxed {
        /// Why, which names no environment value.
        reason: String,
    },
}

impl Sandboxing {
    /// Returns the sandbox of macOS, which [`SEATBELT_PARTIAL`] describes.
    #[must_use]
    pub fn seatbelt() -> Self {
        Self::Seatbelt {
            partial: SEATBELT_PARTIAL.to_owned(),
        }
    }

    /// Returns how Linux reports a process that runs under Landlock: as
    /// unsandboxed, for the reason [`LANDLOCK_UNSANDBOXED`] gives.
    #[must_use]
    pub fn landlock() -> Self {
        Self::Unsandboxed {
            reason: LANDLOCK_UNSANDBOXED.to_owned(),
        }
    }
}

impl fmt::Display for Sandboxing {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Seatbelt { partial } => write!(formatter, "seatbelt (partial: {partial})"),
            Self::Unsandboxed { reason } => write!(formatter, "unsandboxed ({reason})"),
        }
    }
}

/// The variables that every sandboxed process receives unless its own
/// environment sets them. `GIT_CONFIG_GLOBAL=/dev/null` makes git read no
/// global configuration. The sandbox protects `~/.gitconfig` and
/// `~/.config/git`, and git stops with "unable to access" when its global
/// configuration exists but cannot be read, so without it a sandboxed git
/// ran no command at all.
///
/// On macOS `SSL_CERT_FILE=/etc/ssl/cert.pem` names the bundle of the
/// trusted roots that macOS ships. rustls-native-certs, which the AWS
/// SDK's TLS uses, reads the roots from that file instead of asking the
/// keychain's `com.apple.SecurityServer` service, which nono's profile
/// denies, and OpenSSL reads it as its default bundle. Without it
/// rustls-native-certs found no roots under the sandbox, and the AWS SDK
/// panicked at startup. The file is a system file that the sandbox may
/// already read, so the variable grants nothing. An app that sets
/// `SSL_CERT_DIR` gets no `SSL_CERT_FILE`, because both readers trust the
/// roots of the two together, and the app's directory would then no
/// longer limit what it trusts.
///
/// Each entry is the variable, its value, and the variables any of which
/// the app's environment sets to keep phase from setting it.
#[cfg(target_os = "macos")]
pub(crate) const SANDBOX_ENVIRONMENT: &[(&str, &str, &[&str])] = &[
    ("GIT_CONFIG_GLOBAL", "/dev/null", &["GIT_CONFIG_GLOBAL"]),
    (
        "SSL_CERT_FILE",
        "/etc/ssl/cert.pem",
        &["SSL_CERT_FILE", "SSL_CERT_DIR"],
    ),
];

/// The variables that every sandboxed process receives on Linux unless
/// its own environment sets them, as the macOS list describes. Linux
/// reads its trusted roots from `/etc`, which the sandbox may read, so it
/// needs no `SSL_CERT_FILE`.
#[cfg(not(target_os = "macos"))]
pub(crate) const SANDBOX_ENVIRONMENT: &[(&str, &str, &[&str])] =
    &[("GIT_CONFIG_GLOBAL", "/dev/null", &["GIT_CONFIG_GLOBAL"])];

/// Sets on `command` the environment of a process that runs under a
/// sandbox whose temporary directory is `tmp`. `TMPDIR` names `tmp` and
/// replaces any other value, because the sandbox lets the process write no
/// other temporary directory. Each variable of [`SANDBOX_ENVIRONMENT`] is
/// set only when `command` sets none of the variables that its entry
/// names, so a value from the app's own environment wins. Call it after
/// the command's environment is set.
pub(crate) fn sandboxed_environment(command: &mut Command, tmp: &Path) {
    command.env("TMPDIR", tmp);
    for (name, value, unless) in SANDBOX_ENVIRONMENT {
        let set = command.get_envs().any(|(key, given)| {
            given.is_some()
                && unless
                    .iter()
                    .any(|other| key == std::ffi::OsStr::new(other))
        });
        if !set {
            command.env(name, value);
        }
    }
}

/// What the sandbox cannot enforce on macOS. Seatbelt restricts a bind by port
/// and never by address, and its `localhost` matches every address of the
/// machine, so a process that may listen on a port can listen on it on
/// every address and accept a peer on any of them.
pub const SEATBELT_PARTIAL: &str =
    "the sandbox cannot limit its listening ports to the loopback interface";

/// Why Linux reports a process under Landlock as unsandboxed (Luke's
/// choice, 5 November 2026). Before its ABI 9 Landlock cannot restrict
/// `connect` to a Unix socket, and nono 0.82 does not enforce
/// `ResolveUnix`, so a process can reach any Unix socket it can name, such
/// as Docker's, the user's D-Bus bus or an ssh or gpg agent, and leave the
/// sandbox through it. phase still applies Landlock, which confines files
/// and TCP ports.
pub const LANDLOCK_UNSANDBOXED: &str = "Landlock cannot restrict Unix sockets (nono does not yet enforce ResolveUnix), so a process could leave the sandbox through Docker or D-Bus; phase still applies Landlock to files and TCP ports";

/// The reason of a process whose app declares no permissions.
pub(crate) const UNDECLARED: &str = "its app declares no permissions";

/// Returns how the processes of the host `app` run on a machine that offers
/// `platform`, or `None` for a container app, which runs in Docker.
pub(crate) fn sandboxing(app: &AppPlan, platform: &Platform) -> Option<Sandboxing> {
    if app.runner != RunnerKind::Host {
        return None;
    }
    Some(match (&app.permissions, platform) {
        (None, _) => Sandboxing::Unsandboxed {
            reason: UNDECLARED.to_owned(),
        },
        (Some(_), Platform::Available(sandboxing)) => sandboxing.clone(),
        (Some(_), Platform::Unavailable(reason)) => Sandboxing::Unsandboxed {
            reason: reason.clone(),
        },
    })
}

/// The program that links phase and the words of its hidden keeper
/// subcommand, which the keeper runs as the launcher.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Launcher {
    /// The program's path.
    pub(crate) program: PathBuf,
    /// The words before the launcher's arguments, such as `phase keep`.
    pub(crate) words: Vec<String>,
}

/// What a sandboxed process may do, as the keeper passes it to the
/// launcher. It holds paths and ports, never an environment value. Its
/// read and write paths are canonical, so the launcher can tell that a
/// path moved before it applies the sandbox.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct SandboxSpec {
    /// The directories and files that the process may read.
    pub(crate) read: BTreeSet<PathBuf>,
    /// The directories that the process may read and write. The launcher
    /// creates one that does not exist yet.
    pub(crate) write: BTreeSet<PathBuf>,
    /// The directories of `PATH`, which the process may look a program up
    /// in.
    pub(crate) path_dirs: Vec<PathBuf>,
    /// The paths that the process may neither read nor write, apart from
    /// each one's exception.
    pub(crate) protected: Vec<Protected>,
    /// The paths that the process may read but never write: the launcher
    /// program and its directory, the `PATH` directories, the toolchain
    /// directories and the checkout's `.git`. A `.git` that is a symbolic
    /// link stands here by its name and by its target.
    pub(crate) read_only: BTreeSet<PathBuf>,
    /// The paths whose own metadata the process may read, and nothing
    /// more: the symbolic links it follows to a path that `read` grants,
    /// and the git configuration files of [`protected::HOME_METADATA`], which libgit2
    /// stats. Landlock does not restrict metadata, so only the macOS
    /// profile names them.
    #[serde(default)]
    pub(crate) metadata: BTreeSet<PathBuf>,
    /// The paths that the process is always denied, which the macOS
    /// profile names explicitly: the protected paths, and on macOS the
    /// directories inside a system directory or a Homebrew prefix's grants
    /// that it must not read.
    pub(crate) deny: BTreeSet<PathBuf>,
    /// The loopback ports that the process may listen on.
    pub(crate) listen: BTreeSet<u16>,
    /// The loopback ports that the process may connect to.
    pub(crate) connect: BTreeSet<u16>,
    /// The process's temporary directory, which becomes its `TMPDIR`.
    pub(crate) tmp: PathBuf,
    /// The program that applies the sandbox and then starts the app.
    pub(crate) launcher: Launcher,
    /// The file that the launcher execs in place of the program its
    /// command names, canonical, with the name the command gave as its
    /// first argument: a file that `read` grants, by itself or by a directory
    /// above it, so a
    /// symbolic link that changes after phase built the spec cannot make
    /// the launcher exec another file. `None` when phase granted nothing
    /// for the program, such as for a bare name that `PATH` looks up.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) program: Option<PathBuf>,
}

impl SandboxSpec {
    /// Returns a 32-byte digest of the spec, with its lists sorted, so two
    /// specs that grant the same paths and ports give the same digest
    /// whatever order the host program named its protected paths in. It
    /// holds paths and ports, never an environment value. It covers every
    /// field, which the pattern below names, so a new field fails to
    /// compile until it is sorted here or shown to need no sorting.
    pub(crate) fn launch_digest(&self) -> [u8; 32] {
        let mut spec = self.clone();
        let Self {
            read,
            write: _,
            path_dirs,
            protected,
            read_only: _,
            metadata: _,
            deny: _,
            listen: _,
            connect: _,
            tmp: _,
            launcher: _,
            program,
        } = &mut spec;
        // When `read` already holds the program's file, the digest leaves the
        // field out and stays what it was before the launcher named it.
        if program.as_ref().is_some_and(|file| read.contains(file)) {
            *program = None;
        }
        for found in protected.iter_mut() {
            found.except.sort();
        }
        protected.sort();
        path_dirs.sort();
        // The spec is plain data, so it always serializes.
        crate::plan::digest(&serde_json::to_vec(&spec).unwrap_or_default())
    }
}

/// Returns `path` with its symbolic links resolved. A path that does not
/// exist resolves its nearest existing ancestor and keeps the rest of its
/// names, so it compares equal to the path once it is created.
pub(crate) fn canonical(path: &Path) -> PathBuf {
    let mut names = Vec::new();
    let mut current = path;
    loop {
        if let Ok(resolved) = current.canonicalize() {
            return names
                .iter()
                .rev()
                .fold(resolved, |resolved, name| resolved.join(name));
        }
        match (current.parent(), current.file_name()) {
            (Some(parent), Some(name)) => {
                names.push(name.to_os_string());
                current = parent;
            }
            _ => return path.to_path_buf(),
        }
    }
}

/// Returns the launcher of the keeper program `program`, whose hidden
/// subcommand's words are `leading`.
///
/// # Errors
///
/// Returns [`SandboxError::Launcher`] when a word is not UTF-8.
pub(crate) fn launcher(program: &Path, leading: &[OsString]) -> Result<Launcher, SandboxError> {
    let words = leading
        .iter()
        .map(|word| {
            word.to_str().map(str::to_owned).ok_or_else(|| {
                SandboxError::Launcher(format!(
                    "the word {word} is not UTF-8",
                    word = in_quotes(&word.to_string_lossy())
                ))
            })
        })
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Launcher {
        program: program.to_path_buf(),
        words,
    })
}
