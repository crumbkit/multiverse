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

/// What `mxv clean merged` deletes.
pub(super) const MERGED_GOES: &str = "the directory and the build output of each merged workspace, whose commits and uncommitted work its archive keeps";

/// What a person allows with `mxv proxy trust`.
pub(crate) const TRUST_ALLOWS: &str = "the command asks that person to let this machine trust the certificate authority of mxv's proxy, for every app";
/// What a person allows with `mxv proxy forward install`.
pub(crate) const FORWARD_ALLOWS: &str = "the command asks that person for the password of sudo and installs mxv-forward as root, which passes ports 80 and 443 of this machine to mxv's proxy";
/// What a person allows with `mxv proxy forward remove`.
pub(crate) const UNFORWARD_ALLOWS: &str = "the command asks that person for the password of sudo and removes mxv-forward, which passes ports 80 and 443 of this machine to mxv's proxy";

/// Returns what `mxv clean orphans` deletes, with `--delete-aside` when
/// `aside`.
pub(crate) fn orphans_goes(aside: bool) -> String {
    let aside = if aside {
        ", and each archive that a repair moved aside, with the only copies of its files"
    } else {
        ""
    };
    format!(
        "everything that no record names, service data and what other removed workspaces left included{aside}"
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
