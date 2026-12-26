//! The snapshot of the environment variables that mxv reads (BASE-6), and
//! the directories and settings that follow from them. The `variables`
//! module holds the catalog that says what each variable does (BASE-28).

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::ops::RangeInclusive;
use std::path::{Path, PathBuf};

use etcetera::BaseStrategy as _;
use multiverse::{
    CallerEnvironment, DEFAULT_PORT_RANGE, Host, Proxy, ProxySettings as Settings, Runs,
};
use schemars::JsonSchema;
use serde::Serialize;

use crate::config::{self, Config};
use crate::failures::MxvFailure;

#[cfg(test)]
mod tests;
mod variables;

use self::variables::DEADBAND_VARIABLES;
pub use self::variables::{VARIABLES, Variable};

/// The base directories that etcetera's base strategy finds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Bases {
    /// The home directory.
    pub home: PathBuf,
    /// The config directory, such as `~/.config`.
    pub config: PathBuf,
    /// The state directory, such as `~/.local/state`.
    pub state: PathBuf,
    /// The data directory, such as `~/.local/share`.
    pub data: PathBuf,
}

impl Bases {
    /// Returns the base directories that etcetera's base strategy finds, or
    /// `None` when it finds no home directory. An `XDG_*_HOME` variable
    /// that is unset, empty or relative falls back to its default below the
    /// home directory. Only `main` calls it, because it reads the
    /// environment.
    #[must_use]
    pub fn find() -> Option<Self> {
        let strategy = etcetera::choose_base_strategy().ok()?;
        Some(Self {
            home: strategy.home_dir().to_path_buf(),
            config: strategy.config_dir(),
            state: strategy.state_dir()?,
            data: strategy.data_dir(),
        })
    }
}

/// Where the workspace root came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub(crate) enum RootSource {
    /// The `MXV_ROOT` environment variable named it.
    Env,
    /// The config file's `root` named it.
    Config,
    /// Neither named one, so it is `$XDG_DATA_HOME/mxv/workspaces`.
    Default,
}

/// The workspace root and where it came from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Root {
    /// The directory that holds one directory for each workspace.
    pub(crate) path: PathBuf,
    /// Where the directory came from.
    pub(crate) source: RootSource,
}

/// The value of `MXV_ROOT`, read once in `main`, and the base directories.
#[derive(Clone, Debug, Default)]
pub struct Environment {
    /// The value of `MXV_ROOT`.
    root: Option<OsString>,
    /// The base directories, or `None` when no home directory was found.
    bases: Option<Bases>,
    /// The directory that mxv started in, which names the current
    /// workspace.
    current_dir: Option<PathBuf>,
    /// The variables of mxv's environment that phase's keepers and host
    /// processes receive.
    caller: CallerEnvironment,
    /// The mxv program, which phase starts each keeper with, or `None`
    /// when `main` could not find it.
    program: Option<PathBuf>,
    /// The variables of mxv's environment that deadband reads.
    deadband: BTreeMap<String, OsString>,
    /// How the proxy looks up the extra host names that units list, or
    /// `None` for the system's resolver.
    resolver: Option<std::sync::Arc<dyn multiverse::Resolver>>,
    /// Whether a debug build keeps the workspaces' saved secrets in a
    /// directory under mxv's state directory in place of the login
    /// Keychain, because its environment sets `MXV_TEST_KEYCHAIN`. Only
    /// the tests set it, so that no test reads or deletes an item of the
    /// person's own Keychain. A release build never reads the variable.
    /// The `compile_error!` of `src/lib.rs` and `tests/support/git.rs`
    /// keys on the same `debug_assertions`, so no test builds without it.
    test_keychain: bool,
    /// The directory that `MXV_TEST_ARCHIVE_PAUSE` names in a debug build:
    /// `mxv clean` waits in it after it checks again that a workspace is
    /// idle and before it archives it, so a test can start a unit then.
    test_archive_pause: Option<PathBuf>,
}

impl Environment {
    /// Returns the snapshot of `MXV_ROOT`, read with `read`, and `bases`.
    pub fn read(mut read: impl FnMut(&str) -> Option<OsString>, bases: Option<Bases>) -> Self {
        Self {
            root: read("MXV_ROOT"),
            bases,
            current_dir: None,
            caller: CallerEnvironment::default(),
            program: None,
            deadband: DEADBAND_VARIABLES
                .iter()
                .filter_map(|name| Some(((*name).to_owned(), read(name)?)))
                .collect(),
            resolver: None,
            test_keychain: cfg!(debug_assertions) && read("MXV_TEST_KEYCHAIN").is_some(),
            test_archive_pause: if cfg!(debug_assertions) {
                read("MXV_TEST_ARCHIVE_PAUSE").map(PathBuf::from)
            } else {
                None
            },
        }
    }

    /// Returns the snapshot with `resolver` as the way the proxy looks up
    /// the extra host names that units list, in place of the system's.
    #[must_use]
    pub fn with_resolver(mut self, resolver: std::sync::Arc<dyn multiverse::Resolver>) -> Self {
        self.resolver = Some(resolver);
        self
    }

    /// Returns how the proxy looks up the extra host names that units list.
    pub(crate) fn resolver(&self) -> std::sync::Arc<dyn multiverse::Resolver> {
        self.resolver
            .clone()
            .unwrap_or_else(|| std::sync::Arc::new(multiverse::SystemResolver::default()))
    }

    /// Returns the variables of mxv's environment that deadband reads.
    pub(crate) const fn deadband_variables(&self) -> &BTreeMap<String, OsString> {
        &self.deadband
    }

    /// Returns the base directories.
    fn bases(&self) -> Result<&Bases, MxvFailure> {
        self.bases.as_ref().ok_or(MxvFailure::NoHome)
    }

    /// Returns the snapshot with `dir` as the directory that mxv started
    /// in.
    #[must_use]
    pub fn with_current_dir(mut self, dir: Option<PathBuf>) -> Self {
        self.current_dir = dir;
        self
    }

    /// Returns the snapshot with `caller` as the variables that phase's
    /// keepers and host processes receive, and `program` as the mxv
    /// program that phase starts each keeper with.
    #[must_use]
    pub fn with_caller(mut self, caller: CallerEnvironment, program: Option<PathBuf>) -> Self {
        self.caller = caller;
        self.program = program;
        self
    }

    /// Returns the variables of mxv's environment, which `mxv preflight`
    /// finds `gh` and `aws` on and checks an `env` secret source in.
    pub(crate) const fn caller(&self) -> &CallerEnvironment {
        &self.caller
    }

    /// Returns the run files under mxv's state directory, whose phase
    /// starts each keeper as `mxv phase keep` and passes the caller's
    /// variables to host processes.
    pub(crate) fn runs(&self) -> Result<Runs, MxvFailure> {
        // A sandboxed app may never touch mxv's workspace records and run
        // files, which the state directory holds, or the mirrors that
        // clones borrow objects from. The workspaces themselves also lie
        // under mxv's data directory, so only the mirrors are protected
        // there.
        let https = self.proxy()?.url_address();
        let mut runs = Runs::new(&self.state()?)
            .with_host(Host::mxv())
            .with_proxy_urls(self.state()?.join("workspaces"), https)
            .with_mirrors(self.mirrors()?)
            .with_services(self.service_data()?)
            .with_caller(self.caller.clone())
            .with_protected(vec![
                self.state()?,
                self.mirrors()?,
                self.proxy_data()?,
                self.service_data()?,
            ]);
        if self.test_keychain {
            runs = runs.with_keychain(multiverse::KeychainPlace::Scratch(
                self.state()?.join("test-keychain"),
            ));
        }
        if let Some(program) = &self.program {
            runs = runs
                .with_keeper(
                    program.clone(),
                    crate::KEEPER_WORDS.iter().map(OsString::from).collect(),
                )
                .with_own_command(program, &crate::OWN_APP_WORDS);
        }
        Ok(runs)
    }

    /// Returns the path of `mxv-forward`, which ships beside the mxv
    /// program, or `None` when mxv does not know its own path.
    pub(crate) fn forward_helper(&self) -> Option<PathBuf> {
        let program = self.program.as_ref()?;
        Some(program.parent()?.join(multiverse::forward::HELPER))
    }

    /// Returns the proxy: Caddy, supervised by phase, with the addresses
    /// and the program that the config file names.
    pub(crate) fn proxy(&self) -> Result<Proxy, MxvFailure> {
        let config = self.config()?;
        let defaults = Settings::new(self.state()?, self.bases()?.data.join("mxv"));
        let settings = defaults
            .clone()
            .with_addresses(
                config.proxy_http.unwrap_or_else(|| defaults.http()),
                config.proxy_https.unwrap_or_else(|| defaults.https()),
            )
            .with_caddy(config.caddy)
            .with_search(self.caller.path_dirs())
            .with_config(self.config_file()?);
        let settings = match self.forward_helper() {
            Some(helper) => settings.with_forwarder(helper),
            None => settings,
        };
        let mut proxy = Proxy::new(settings)
            .with_host(Host::mxv())
            .with_caller(&self.caller);
        if let Some(program) = &self.program {
            proxy = proxy.with_keeper(
                program.clone(),
                crate::KEEPER_WORDS.iter().map(OsString::from).collect(),
            );
        }
        Ok(proxy)
    }

    /// Returns the directory of the proxy's certificates and keys,
    /// `$XDG_DATA_HOME/mxv/proxy`, which no sandboxed app may touch.
    fn proxy_data(&self) -> Result<PathBuf, MxvFailure> {
        Ok(self.bases()?.data.join("mxv").join("proxy"))
    }

    /// Returns the run files that [`Environment::runs`] builds, or `None`
    /// when mxv's state or data directory is unknown. It is public only so
    /// that a test can start a sandboxed app under mxv's own layout.
    #[doc(hidden)]
    #[must_use]
    pub fn runs_for_tests(&self) -> Option<Runs> {
        self.runs().ok()
    }

    /// Returns the directory that mxv started in, when `main` could read
    /// it.
    pub(crate) fn current_dir(&self) -> Option<&Path> {
        self.current_dir.as_deref()
    }

    /// Returns mxv's state directory, `$XDG_STATE_HOME/mxv`, which holds
    /// the workspace records, the run files of the workspaces' processes
    /// and phase's state.
    pub(crate) fn state(&self) -> Result<PathBuf, MxvFailure> {
        Ok(self.bases()?.state.join("mxv"))
    }

    /// Returns the directory in which a debug build of `mxv clean` waits
    /// before it archives an idle workspace, which only the tests set.
    pub(crate) fn test_archive_pause(&self) -> Option<&Path> {
        self.test_archive_pause.as_deref()
    }

    /// Returns the directory of the archives,
    /// `$XDG_STATE_HOME/mxv/archives`.
    pub(crate) fn archives(&self) -> Result<PathBuf, MxvFailure> {
        Ok(self.state()?.join("archives"))
    }

    /// Returns the directory that holds the ignored files of each archive,
    /// `$XDG_DATA_HOME/mxv/archives`.
    pub(crate) fn archive_data(&self) -> Result<PathBuf, MxvFailure> {
        Ok(self.bases()?.data.join("mxv").join("archives"))
    }

    /// Returns the directory of the workspace records,
    /// `$XDG_STATE_HOME/mxv/workspaces`.
    pub(crate) fn records(&self) -> Result<PathBuf, MxvFailure> {
        Ok(self.state()?.join("workspaces"))
    }

    /// Returns the directory of the workspaces' service data,
    /// `$XDG_DATA_HOME/mxv/services`, which holds each workspace's
    /// PostgreSQL cluster and secret and which no sandboxed app may touch.
    pub(crate) fn service_data(&self) -> Result<PathBuf, MxvFailure> {
        Ok(self.bases()?.data.join("mxv").join("services"))
    }

    /// Returns the directory of the bare mirrors that the workspaces' clones
    /// borrow objects from, `$XDG_DATA_HOME/mxv/mirrors`.
    pub(crate) fn mirrors(&self) -> Result<PathBuf, MxvFailure> {
        Ok(self.bases()?.data.join("mxv").join("mirrors"))
    }

    /// Returns the directory of the templates of workspace manifests,
    /// `$XDG_CONFIG_HOME/mxv/templates`.
    pub(crate) fn templates(&self) -> Result<PathBuf, MxvFailure> {
        Ok(self.bases()?.config.join("mxv").join("templates"))
    }

    /// Returns the path of the config file, `$XDG_CONFIG_HOME/mxv/config.toml`.
    pub(crate) fn config_file(&self) -> Result<PathBuf, MxvFailure> {
        Ok(self.bases()?.config.join("mxv").join("config.toml"))
    }

    /// Returns the settings of the config file, or the defaults when there
    /// is no config file.
    pub(crate) fn config(&self) -> Result<Config, MxvFailure> {
        config::read(&self.config_file()?, &self.bases()?.home)
    }

    /// Returns the host ports that `mxv up` allocates from: the config
    /// file's `ports_range`, or else [`DEFAULT_PORT_RANGE`].
    pub(crate) fn port_range(&self) -> Result<RangeInclusive<u16>, MxvFailure> {
        let bases = self.bases()?;
        Ok(config::read(&self.config_file()?, &bases.home)?
            .ports_range
            .unwrap_or(DEFAULT_PORT_RANGE))
    }

    /// Returns the directory that holds one directory for each workspace:
    /// `$MXV_ROOT`, or else the config file's `root`, or else
    /// `$XDG_DATA_HOME/mxv/workspaces`. mxv reads the config file only when
    /// `MXV_ROOT` is unset or empty.
    pub(crate) fn root(&self) -> Result<Root, MxvFailure> {
        if let Some(value) = self.root.as_ref().filter(|root| !root.is_empty()) {
            let path = PathBuf::from(value);
            if !path.is_absolute() {
                return Err(MxvFailure::RelativeRoot { value: path });
            }
            return Ok(Root {
                path,
                source: RootSource::Env,
            });
        }
        let bases = self.bases()?;
        if let Some(path) = config::read(&self.config_file()?, &bases.home)?.root {
            return Ok(Root {
                path,
                source: RootSource::Config,
            });
        }
        Ok(Root {
            path: bases.data.join("mxv").join("workspaces"),
            source: RootSource::Default,
        })
    }
}
