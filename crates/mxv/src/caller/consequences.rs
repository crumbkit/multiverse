//! The sentences that say what a repeated command deletes, and what a person
//! allows with one.

/// Returns what a person allows with `mxv grant`, of every live workspace
/// when `all`. The grant of a repository covers more than the workspace that
/// asked for it, and a workspace's own grant does not.
pub(crate) const fn grant_allows(all: bool) -> &'static str {
    if all {
        "the command lists what the units and tasks of the repositories of every live workspace ask for, and asks that person to grant all of it, and each grant covers every workspace that contains its repository, later ones included, except that the grant of a workspace's own units and tasks covers that workspace only"
    } else {
        "the command lists what the units and tasks of the repositories of the workspaces that it names ask for, and asks that person to grant it, and each grant covers every workspace that contains its repository, later ones included, except that the grant of a workspace's own units and tasks covers that workspace only"
    }
}

/// What each start and stop of units loses. docker makes a new container for
/// each start, so an agent runs these commands and knows it.
pub(crate) const CONTAINER_GOES: &str =
    "a container that the command stops or starts loses what it holds outside a named volume";

/// What a sweep of merged workspaces deletes.
pub(super) const SWEEP_GOES: &str = "the directory, the build output and the docker volumes, with the data in them, of each merged workspace, whose commits and uncommitted work its archive keeps";

/// What `mxv new` deletes, which sweeps first.
pub(crate) const SWEPT_FIRST: &str = "unless it has --no-sweep, the command first archives each merged workspace, which keeps its commits and uncommitted work and deletes its directory, its build output and its docker volumes with the data in them";

/// Returns what the expiry of archives deletes.
pub(crate) fn expiry_goes() -> String {
    format!(
        "each archive that its dry run names, with {}",
        crate::clean::WITH_EACH
    )
}

/// What the repair of the records of one name can delete.
pub(crate) const REPAIR_GOES: &str = "what its dry run names: the record, the pins and the copies of ignored files of an archive that it abandons or that a restore rebuilt, or what a stopped restore made";

/// What a person allows with `mxv proxy trust`.
pub(crate) const TRUST_ALLOWS: &str = "the command asks that person to let this machine trust the certificate authority of mxv's proxy, for every app";
/// What a person allows with `mxv proxy forward install`.
pub(crate) const FORWARD_ALLOWS: &str = "the command asks that person for the password of sudo and installs mxv-forward as root, which passes ports 80 and 443 of this machine to mxv's proxy";
/// What a person allows with `mxv proxy forward remove`.
pub(crate) const UNFORWARD_ALLOWS: &str = "the command asks that person for the password of sudo and removes mxv-forward, which passes ports 80 and 443 of this machine to mxv's proxy";

/// Returns what `mxv repair --orphans` deletes, with `--delete-aside` when
/// `aside` and with `--delete-volumes` when `volumes`.
pub(crate) fn orphans_goes(aside: bool, volumes: bool) -> String {
    let volumes = if volumes {
        ", docker data volumes included"
    } else {
        ""
    };
    let aside = if aside {
        ", and each archive that a repair moved aside, with the only copies of its files"
    } else {
        ""
    };
    format!(
        "everything that no record names, service data and what other removed workspaces left included{volumes}{aside}"
    )
}

/// Returns what a clean deletes, with the paths that only a repository
/// declares disposable when `disposable`.
pub(super) fn disposable_goes(disposable: bool) -> String {
    let declared = if disposable {
        " and each path that only a repository's mxv.toml declares disposable"
    } else {
        ""
    };
    format!(
        "the disposable directories, such as target/ and node_modules/{declared}, of each workspace that its dry run names"
    )
}
