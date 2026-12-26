//! The list of the environment variables that mxv reads, with what each one
//! does (BASE-28), and the ones that it passes to deadband.

/// One environment variable that mxv reads.
#[derive(Debug)]
pub struct Variable {
    /// The variable's name.
    pub name: &'static str,
    /// What the variable sets, the form it takes, and what mxv does when it
    /// is absent, empty or not an absolute path.
    pub purpose: &'static str,
}

/// Every environment variable that mxv depends on. The binary's `main`
/// reads `MXV_ROOT` and deadband's variables once into an [`Environment`](super::Environment),
/// and finds the base
/// directories once with etcetera's base strategy, which reads `HOME` and
/// the `XDG_*_HOME` variables, as crumbkit does (ADR-0027, ADR-0029).
/// crumbkit-usage reads `XDG_STATE_HOME` and `HOME` again for the usage
/// log.
pub const VARIABLES: &[Variable] = &[
    Variable {
        name: "HOME",
        purpose: "The person's home directory. Each base directory below defaults to a directory in it, and a config file's `root` may start with `~/` for it. When it is unset or empty, mxv reads the home directory from the user database. When mxv finds no home directory, a workspace command fails with mxv::environment::no_directory.",
    },
    Variable {
        name: "XDG_CONFIG_HOME",
        purpose: "The config directory, an absolute path. mxv reads its config file from `$XDG_CONFIG_HOME/mxv/config.toml`. When it is unset, empty or relative, mxv uses `~/.config`.",
    },
    Variable {
        name: "XDG_DATA_HOME",
        purpose: "The data directory, an absolute path. The workspace root defaults to `$XDG_DATA_HOME/mxv/workspaces`, mxv keeps one bare mirror for each origin in `$XDG_DATA_HOME/mxv/mirrors`, and the ignored files that an archive keeps, such as `.env`, are in `$XDG_DATA_HOME/mxv/archives/<id>/ignored.tar`, which only the person can read. When it is unset, empty or relative, mxv uses `~/.local/share`.",
    },
    Variable {
        name: "XDG_STATE_HOME",
        purpose: "The state directory, an absolute path. mxv keeps one record for each workspace in `$XDG_STATE_HOME/mxv/workspaces`, the lock of each workspace in `$XDG_STATE_HOME/mxv/locks/<name>.lock`, its marks in `$XDG_STATE_HOME/mxv/runs/<name>`, and the run records and logs of its units in `$XDG_STATE_HOME/mxv/phase`. Each archive's record is in `$XDG_STATE_HOME/mxv/archives/<name>`. When it is unset, empty or relative, mxv uses `~/.local/state`.",
    },
    Variable {
        name: "DEADBAND_SOCKET",
        purpose: "The path of the socket of deadband, the machine's job limiter, which `mxv up` and `mxv restart` ask for a place before a process's `build`, and `mxv run` before a task. When it is unset or empty, mxv uses `deadband.sock` in `DEADBAND_SOCKET_DIR` when that is set. Otherwise, on macOS, it uses the per-user temporary directory, then `TMPDIR`, then `$XDG_RUNTIME_DIR/deadband/deadband.sock`, and when none of those is set it uses `/tmp/deadband-<uid>/deadband.sock`. When no daemon answers, the build or task starts at once.",
    },
    Variable {
        name: "DEADBAND_SOCKET_DIR",
        purpose: "The directory that holds deadband's socket, named `deadband.sock`. It applies when `DEADBAND_SOCKET` is unset or empty, and it comes before the per-user temporary directory and `TMPDIR`. When it is unset or empty, mxv looks further.",
    },
    Variable {
        name: "TMPDIR",
        purpose: "The temporary directory, which holds deadband's socket when `DEADBAND_SOCKET` and `DEADBAND_SOCKET_DIR` are unset and the system has no per-user temporary directory (on macOS the per-user directory comes first). When it is unset or empty, mxv uses `$XDG_RUNTIME_DIR/deadband/deadband.sock`, or `/tmp/deadband-<uid>/deadband.sock` when `XDG_RUNTIME_DIR` is unset or empty too, where `<uid>` is the user's numeric id.",
    },
    Variable {
        name: "XDG_RUNTIME_DIR",
        purpose: "The user's runtime directory, which holds deadband's socket in `deadband/deadband.sock` when `DEADBAND_SOCKET`, `DEADBAND_SOCKET_DIR` and `TMPDIR` are unset and the system has no per-user temporary directory. When it is unset or empty, mxv uses `/tmp/deadband-<uid>/deadband.sock`, where `<uid>` is the user's numeric id.",
    },
    Variable {
        name: "DEADBAND_HELD",
        purpose: "Set by deadband for a job that it granted. When it is set to anything but 0, a `build` or a task runs at once without asking for another place, because the job that started mxv already holds one. When it is unset, empty or 0, mxv asks.",
    },
    Variable {
        name: "DEADBAND_BYPASS",
        purpose: "When it is set to anything but 0, a `build` or a task runs at once without asking deadband for a place. When it is unset, empty or 0, mxv asks.",
    },
    Variable {
        name: "MXV_ROOT",
        purpose: "The directory that holds one directory for each workspace, an absolute path. It wins over the config file's `root`, which wins over `$XDG_DATA_HOME/mxv/workspaces`. When it is unset or empty, mxv uses the next of those. When it is relative, a command that needs the root fails with mxv::environment::relative_root.",
    },
];

/// The variables that deadband reads to find its daemon and to tell
/// whether a job may ask for a place. [`VARIABLES`] lists the ones that
/// are deadband's alone.
pub(super) const DEADBAND_VARIABLES: &[&str] = &[
    "DEADBAND_SOCKET",
    "DEADBAND_SOCKET_DIR",
    "TMPDIR",
    "XDG_RUNTIME_DIR",
    "DEADBAND_HELD",
    "DEADBAND_BYPASS",
    "HOME",
    "XDG_CONFIG_HOME",
];
