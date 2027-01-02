//! The caller's variables that a plan passes on: which of them each kind of
//! process receives, and the environment that mxv read them from.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::path::PathBuf;

use super::secrets;
use crate::redacted::{ExposeSecret, Redacted};

/// The variables of the caller's environment that a host process receives
/// when the caller's environment holds them, on top of `PATH` and `HOME`,
/// which phase passes itself. They cover the locale, the terminal, the
/// user, the temporary and XDG directories, and the tool managers that
/// `cargo run`, `pnpm run dev` and `sh -c` rely on. The locale variables
/// are `LANG`, `LANGUAGE` and the standard `LC_` categories; another
/// variable whose name starts with `LC_`, such as `LC_TERMINAL`, does not
/// pass, because the plan names each variable. Credentials, such as cloud
/// keys and tokens, and build overrides, such as `RUSTFLAGS` or
/// `CARGO_TARGET_DIR`, do not pass.
pub const PASSED_THROUGH: &[&str] = &[
    "LANG",
    "LANGUAGE",
    "LC_ALL",
    "LC_ADDRESS",
    "LC_COLLATE",
    "LC_CTYPE",
    "LC_IDENTIFICATION",
    "LC_MEASUREMENT",
    "LC_MESSAGES",
    "LC_MONETARY",
    "LC_NAME",
    "LC_NUMERIC",
    "LC_PAPER",
    "LC_TELEPHONE",
    "LC_TIME",
    "TZ",
    "TERM",
    "COLORTERM",
    "USER",
    "LOGNAME",
    "SHELL",
    "TMPDIR",
    "XDG_CONFIG_HOME",
    "XDG_DATA_HOME",
    "XDG_STATE_HOME",
    "XDG_CACHE_HOME",
    "XDG_RUNTIME_DIR",
    "CARGO_HOME",
    "RUSTUP_HOME",
    "RUSTUP_TOOLCHAIN",
    "NVM_DIR",
    "PNPM_HOME",
    "COREPACK_HOME",
    "NPM_CONFIG_PREFIX",
    "NODE_EXTRA_CA_CERTS",
    "NODE_USE_SYSTEM_CA",
    "SSL_CERT_FILE",
    "SSL_CERT_DIR",
    "MISE_DATA_DIR",
    "MISE_CONFIG_DIR",
    "MISE_CACHE_DIR",
    "SSH_AUTH_SOCK",
    "RUST_LOG",
    "RUST_BACKTRACE",
];

/// The variables that phase gives every host process from the caller's
/// environment itself. A manifest may not set them.
pub const PHASE_SETS: &[&str] = &["PATH", "HOME"];

/// Reports whether a host process receives the caller's variable `name`.
fn passes(name: &str) -> bool {
    PASSED_THROUGH.contains(&name)
}

/// The environment that mxv's `main` read, less any variable whose name or
/// value is not UTF-8. Each reader takes its own part of it: a manifest's
/// processes get [`PASSED_THROUGH`], an `env` source reads what the
/// manifest's parser allows, and `for_source_program` is what a source's
/// `gh` or `aws` gets. Programs mxv starts without clearing their
/// environment, such as `op`, inherit mxv's whole environment, not this
/// value.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct CallerEnvironment {
    /// The variables, by name.
    pub(super) vars: BTreeMap<String, Redacted>,
}

impl std::fmt::Debug for CallerEnvironment {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("CallerEnvironment")
            .field("names", &self.vars.keys().collect::<Vec<_>>())
            .finish()
    }
}

impl CallerEnvironment {
    /// Returns the environment of `vars`, such as `std::env::vars_os()`.
    /// Each reader below picks the variables it gives out by name.
    pub fn from_vars(vars: impl IntoIterator<Item = (OsString, OsString)>) -> Self {
        let vars = vars
            .into_iter()
            .filter_map(|(name, value)| Some((name.into_string().ok()?, value.into_string().ok()?)))
            .map(|(name, value)| (name, Redacted::new(value)))
            .collect();
        Self { vars }
    }

    /// Returns the variable `name`, which only a granted `env` source reads.
    pub(crate) fn variable(&self, name: &str) -> Option<&str> {
        self.vars.get(name).map(ExposeSecret::expose_secret)
    }

    /// Returns the directories of the caller's `PATH`, in order.
    #[must_use]
    pub fn path_dirs(&self) -> Vec<PathBuf> {
        self.vars
            .get("PATH")
            .map(|path| std::env::split_paths(path.expose_secret()).collect())
            .unwrap_or_default()
    }

    /// Returns `PATH` and `HOME`, for phase's inherited variables.
    pub(crate) fn inherited(&self) -> BTreeMap<String, String> {
        PHASE_SETS
            .iter()
            .filter_map(|name| {
                self.vars
                    .get(*name)
                    .map(|value| ((*name).to_owned(), value.expose_secret().to_owned()))
            })
            .collect()
    }

    /// Returns the variables that tell `op` and starmap's agent which
    /// 1Password account to use or that `op` need not prompt, by name.
    pub(crate) fn one_password(&self) -> impl Iterator<Item = (&str, &str)> {
        self.vars
            .iter()
            .filter(|(name, _)| secrets::reads_one_password(name))
            .map(|(name, value)| (name.as_str(), value.expose_secret()))
    }

    /// Returns the variables that a host process receives, by name.
    pub(crate) fn passed(&self) -> impl Iterator<Item = (&String, &Redacted)> {
        self.vars.iter().filter(|(name, _)| passes(name))
    }

    /// Returns the environment of a program that mxv found on the caller's
    /// `PATH` to read or check a secret source, such as `gh` or `aws`:
    /// every variable of the caller but those of `withheld`, with `PATH`
    /// holding only its absolute directories, as
    /// [`crate::host_binary::absolute_path`] returns them.
    pub(crate) fn for_source_program(&self, withheld: &[&str]) -> Vec<(String, OsString)> {
        let path = crate::host_binary::absolute_path(&self.path_dirs());
        self.vars
            .iter()
            .filter(|(name, _)| name.as_str() != "PATH" && !withheld.contains(&name.as_str()))
            .map(|(name, value)| (name.clone(), OsString::from(value.expose_secret())))
            .chain(std::iter::once(("PATH".to_owned(), path)))
            .collect()
    }
}
