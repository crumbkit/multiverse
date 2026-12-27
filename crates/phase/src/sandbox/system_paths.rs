//! The paths outside its checkout that a sandboxed process may read: the
//! system's directories, the developer directory, and the toolchain and
//! Homebrew directories that `PATH` names. It also names the directories
//! inside those that the macOS profile denies again.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use super::canonical;
use super::path_entry::PathJudge;
use crate::record::store;

/// The system directories that every sandboxed process may read on macOS,
/// and the one file of `/Library/Preferences` that records whether the
/// Xcode license was accepted, which `xcodebuild` reads before `xcrun`
/// runs a tool. `/etc`, `/var` and `/tmp` are symbolic links into `/private`, and the
/// profile allows the resolved paths and the metadata of the `/var` link. Of `/Library` it allows only what
/// toolchains read. Of `/dev` it allows only the nodes that toolchains
/// use, and no terminal device, so a sandboxed process cannot open a
/// user's terminal and read what is typed into it. `/dev/null`, `/dev/zero`
/// and `/dev/tty` are also writable, which the capabilities add. `/dev/tty`
/// opens only the process's controlling terminal, and the launcher leaves
/// the caller's before it applies the sandbox. `dtracehelper` is the node
/// that dyld and the runtimes of Swift and Node.js open at startup.
#[cfg(target_os = "macos")]
const SYSTEM_READ: &[&str] = &[
    "/usr",
    "/bin",
    "/sbin",
    "/System",
    "/Library/Developer",
    "/Library/Frameworks",
    "/Library/Apple",
    "/private/etc",
    "/private/var/db/timezone",
    "/private/var/select",
    "/Library/Preferences/com.apple.dt.Xcode.plist",
    "/dev/null",
    "/dev/zero",
    "/dev/random",
    "/dev/urandom",
    "/dev/fd",
    "/dev/dtracehelper",
];

/// The system directories that every sandboxed process may read on Linux.
/// Of `/dev` it allows only the nodes that toolchains use, and no terminal
/// device such as `/dev/pts/*`. `/dev/fd` is a symbolic link into `/proc`,
/// which is allowed, so it needs no entry.
#[cfg(not(target_os = "macos"))]
const SYSTEM_READ: &[&str] = &[
    "/usr",
    "/bin",
    "/sbin",
    "/lib",
    "/lib32",
    "/lib64",
    "/etc",
    "/dev/null",
    "/dev/zero",
    "/dev/random",
    "/dev/urandom",
    "/proc",
];

/// The link that `xcode-select --switch` sets to the active developer
/// directory, which `xcode-select`, `xcrun` and the `/usr/bin` shims of
/// the developer tools read. On macOS [`SYSTEM_READ`] grants the link, and
/// the spec grants the directory it names, which [`developer_dir`] finds.
/// Linux has no such link, so there the spec grants nothing for it.
pub(super) const DEVELOPER_DIR_LINK: &str = "/private/var/select/developer_dir";

/// The directory whose app bundles, and the same directory in the home
/// directory, may hold the developer directory that
/// [`DEVELOPER_DIR_LINK`] names.
pub(super) const DEVELOPER_BUNDLES: &str = "/Applications";

/// The directory inside which the developer directory that
/// [`DEVELOPER_DIR_LINK`] names may also lie, such as the Command Line
/// Tools.
pub(super) const DEVELOPER_TOOLS: &str = "/Library/Developer";

/// The directories inside [`SYSTEM_READ`] that the macOS profile denies
/// again: the data and configuration of a Homebrew under `/usr/local`.
/// Landlock cannot deny a path inside a granted one, so Linux has none.
#[cfg(target_os = "macos")]
pub(super) const SYSTEM_DENY: &[&str] = &["/usr/local/var", "/usr/local/etc"];

/// The directories inside [`SYSTEM_READ`] that the profile denies again,
/// which Linux cannot.
#[cfg(not(target_os = "macos"))]
pub(super) const SYSTEM_DENY: &[&str] = &[];

/// The directories of a Homebrew prefix that a sandboxed process may read.
/// Its `var` and `etc`, which hold services' data and configuration, are
/// left out. [`homebrew_read`] adds one exception inside `etc`: OpenSSL's
/// directories, `etc/openssl` and each `etc/openssl@<version>`, which hold
/// OpenSSL's configuration and the CA bundle that Homebrew copies from the
/// system keychain. Neither is secret, and every TLS client that links
/// Homebrew's OpenSSL, such as Homebrew's node, opens them when it starts.
/// Each OpenSSL directory also holds `private`, OpenSSL's conventional
/// directory for private keys, which no sandboxed process may read, so
/// phase grants only the entries that [`OPENSSL_READ`] names, and the
/// macOS profile also denies each `private`, which [`homebrew_deny`]
/// names.
const HOMEBREW_READ: &[&str] = &[
    "bin",
    "sbin",
    "Cellar",
    "opt",
    "lib",
    "libexec",
    "share",
    "include",
    "Frameworks",
];

/// The files of a Homebrew prefix's `etc` that a sandboxed process may
/// read: `gitconfig`, the system configuration of Homebrew's git, which
/// git reads when it starts and stops on when it cannot. Homebrew or an
/// administrator installs it, and it holds no secret.
const HOMEBREW_ETC_READ: &[&str] = &["gitconfig"];

/// The Homebrew prefixes that phase knows.
const HOMEBREW_PREFIXES: &[&str] = &["/opt/homebrew", "/usr/local", "/home/linuxbrew/.linuxbrew"];

/// The entries of an OpenSSL directory of a Homebrew prefix that a
/// sandboxed process may read: OpenSSL's configuration, the CA bundle and
/// the directory of hashed CA certificates. phase grants these instead of
/// the directory, so no grant reaches its `private`. Homebrew's `cert.pem`
/// is a link to the bundle in `etc/ca-certificates`, and the spec also
/// records the link, which [`add_toolchain`] does.
const OPENSSL_READ: &[&str] = &["openssl.cnf", "cert.pem", "certs"];

/// Returns the Homebrew prefix that the `PATH` entry `entry` lies in.
pub(super) fn homebrew_prefix(entry: &Path) -> Option<&'static Path> {
    HOMEBREW_PREFIXES
        .iter()
        .map(Path::new)
        .find(|prefix| entry.starts_with(prefix))
}

/// Returns the OpenSSL directories of the Homebrew prefix `prefix`: the
/// entries of its `etc` named `openssl` or `openssl@<version>`.
fn openssl_dirs(prefix: &Path) -> Vec<PathBuf> {
    let is_openssl = |name: &str| name == "openssl" || name.starts_with("openssl@");
    store::read_dir(prefix.join("etc"))
        .map(|entries| {
            entries
                .filter_map(Result::ok)
                .filter(|entry| entry.file_name().to_str().is_some_and(is_openssl))
                .map(|entry| entry.path())
                .collect()
        })
        .unwrap_or_else(|_| Vec::new())
}

/// Returns the paths of the Homebrew prefix `prefix` that a sandboxed
/// process may read: [`HOMEBREW_READ`], [`HOMEBREW_ETC_READ`] and the
/// entries of each OpenSSL directory that [`OPENSSL_READ`] names. No other
/// entry of `etc` is returned.
pub(super) fn homebrew_read(prefix: &Path) -> Vec<PathBuf> {
    let openssl = openssl_dirs(prefix)
        .into_iter()
        .flat_map(|dir| OPENSSL_READ.iter().map(move |name| dir.join(name)));
    HOMEBREW_READ
        .iter()
        .map(|name| prefix.join(name))
        .chain(
            HOMEBREW_ETC_READ
                .iter()
                .map(|name| prefix.join("etc").join(name)),
        )
        .chain(openssl)
        .collect()
}

/// Returns the paths of the Homebrew prefix `prefix` that the macOS
/// profile denies: the `private` directory of each OpenSSL directory. No
/// grant of phase reaches one, and the deny keeps any other grant that
/// covers an OpenSSL directory from reaching it. Landlock cannot deny a
/// path, so it returns none on Linux.
pub(super) fn homebrew_deny(prefix: &Path) -> Vec<PathBuf> {
    if cfg!(target_os = "macos") {
        openssl_dirs(prefix)
            .into_iter()
            .map(|dir| dir.join("private"))
            .collect()
    } else {
        Vec::new()
    }
}

/// Returns the toolchain directories that the `PATH` entry `entry` lets a
/// sandboxed process read: for Cargo its `bin`, `registry` and `git`
/// directories and rustup's home, never Cargo's credentials; mise's data
/// directory; the program directories and OpenSSL's directories of a
/// Homebrew prefix; and otherwise the entry itself.
pub(super) fn toolchain(entry: &Path, home: Option<&Path>) -> Vec<PathBuf> {
    if let Some(home) = home {
        let cargo = home.join(".cargo");
        if entry.starts_with(&cargo) {
            return vec![
                cargo.join("bin"),
                cargo.join("registry"),
                cargo.join("git"),
                home.join(".rustup"),
            ];
        }
        for root in [home.join(".rustup"), home.join(".local/share/mise")] {
            if entry.starts_with(&root) {
                return vec![root];
            }
        }
    }
    if let Some(prefix) = homebrew_prefix(entry) {
        return homebrew_read(prefix);
    }
    vec![entry.to_path_buf()]
}

/// Adds the toolchain paths `paths` to a spec's sets. Each path goes into
/// `read_only` resolved. The place that `judge` admits for a path goes into
/// `read_only` too, and into `read`, when it exists. A place inside a write
/// path of any app of the plan that the checkout's grant covers needs no read
/// of its own. A path that the app may read and that is a symbolic link, such as the `cert.pem` of a Homebrew OpenSSL directory, also goes
/// into `metadata` with its directory resolved, so the macOS profile lets the
/// app read the link's own metadata and follow it to the file that `read`
/// grants.
pub(super) fn add_toolchain(
    read: &mut BTreeSet<PathBuf>,
    read_only: &mut BTreeSet<PathBuf>,
    metadata: &mut BTreeSet<PathBuf>,
    paths: &[PathBuf],
    judge: &PathJudge<'_>,
) {
    for path in paths {
        read_only.insert(canonical(path));
        let Some(place) = judge.place(path).filter(|place| place.path.exists()) else {
            continue;
        };
        read_only.insert(place.path.clone());
        metadata.extend(place.link);
        if !judge.is_covered(&place.path) {
            read.insert(place.path);
        }
    }
}

/// Returns the system directories that every sandboxed process may read.
/// On Linux `/usr` is listed by its entries, and `/usr/local` by its
/// entries apart from `etc` and `var`, because Landlock cannot deny a path
/// inside a granted one.
pub(super) fn system_read() -> Vec<PathBuf> {
    let paths = SYSTEM_READ.iter().map(PathBuf::from);
    if cfg!(target_os = "linux") {
        paths
            .flat_map(|path| {
                if path == Path::new("/usr") {
                    usr_without_local_data(&path)
                } else {
                    vec![path]
                }
            })
            .collect()
    } else {
        paths.collect()
    }
}

/// Returns the developer directory that the symbolic link `link` names,
/// resolved, when it is one of two kinds. The `Contents/Developer` of an
/// app bundle that lies inside one of `bundles`, such as
/// `/Applications/Xcode.app`, names the whole bundle, because Xcode's
/// tools also read the bundle's `Info.plist` and load its
/// `SharedFrameworks`. A directory inside one of `tools`, such as
/// `/Library/Developer/CommandLineTools`, names itself. Any other target,
/// and a relative or dangling link, names nothing.
pub(super) fn developer_dir(
    link: &Path,
    bundles: &[PathBuf],
    tools: &[PathBuf],
) -> Option<PathBuf> {
    let target = std::fs::read_link(link).ok()?;
    if !target.is_absolute() {
        return None;
    }
    let dir = target.canonicalize().ok()?;
    if !dir.is_dir() {
        return None;
    }
    let inside = |roots: &[PathBuf], path: &Path| {
        roots.iter().any(|root| {
            let root = canonical(root);
            path.starts_with(&root) && path != root
        })
    };
    if dir.ends_with("Contents/Developer")
        && let Some(bundle) = dir.ancestors().nth(2)
        && bundle.extension() == Some(std::ffi::OsStr::new("app"))
    {
        return inside(bundles, bundle).then(|| bundle.to_path_buf());
    }
    inside(tools, &dir).then_some(dir)
}

/// Returns the entries of `usr`, with `local` replaced by its entries
/// apart from `etc` and `var`.
pub(super) fn usr_without_local_data(usr: &Path) -> Vec<PathBuf> {
    let entries = |dir: &Path| -> Vec<PathBuf> {
        store::read_dir(dir)
            .map(|entries| {
                entries
                    .filter_map(Result::ok)
                    .map(|entry| entry.path())
                    .collect()
            })
            .unwrap_or_default()
    };
    entries(usr)
        .into_iter()
        .flat_map(|entry| {
            if entry.file_name() == Some(std::ffi::OsStr::new("local")) {
                entries(&entry)
                    .into_iter()
                    .filter(|inner| {
                        !matches!(
                            inner.file_name().and_then(std::ffi::OsStr::to_str),
                            Some("etc" | "var")
                        )
                    })
                    .collect()
            } else {
                vec![entry]
            }
        })
        .collect()
}
