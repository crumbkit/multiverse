//! `mxv-forward install` and `mxv-forward uninstall`, which run as root.
//!
//! Install checks everything before it writes: that it runs as root, that
//! sudo names a real account other than root, that the state directory is
//! that account's own with mode 0700, that no directory it writes in is a
//! link or writable by anyone but root, and that nothing else holds an
//! address whose job is not loaded. It then writes its own bytes, read
//! once, over the installed copy, and loads or restarts each job. A job
//! whose plist is unchanged restarts with `launchctl kickstart -k`, so
//! launchd keeps its socket; a job whose plist changed is booted out,
//! written and bootstrapped again, which frees its address for a moment.
//! Install ends by connecting to all four addresses.
//!
//! Every path, program and port comes from a [`Layout`], so a test runs an
//! install against a scratch root folder with a stand-in launchctl.

use std::fmt;
use std::fs;
use std::io::{self, Write as _};
use std::net::SocketAddr;
use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _};
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::printable::in_quotes;
use crate::process::{Ran, run_command};
use crate::{ports, store};

use super::{COPY_DIR, DAEMONS, JOBS, Job, Ports, copy_path};

#[cfg(test)]
mod tests;

/// How long one `launchctl`, `id` or `lsof` call may take.
const COMMAND_WAIT: Duration = Duration::from_secs(15);

/// How long a probe of one address waits for a connection.
const PROBE_WAIT: Duration = Duration::from_secs(2);

/// The longest path of a Unix socket on macOS, without the final NUL.
const MOST_SOCKET_BYTES: usize = 103;

/// Where an install writes, which programs it runs and which ports the
/// jobs bind.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct Layout {
    /// The folder that stands for `/`.
    pub root: PathBuf,
    /// The `launchctl` program.
    pub launchctl: PathBuf,
    /// The `id` program, which names the account of a uid.
    pub id: PathBuf,
    /// The `lsof` program, which names the program that holds an address.
    pub lsof: PathBuf,
    /// The user that runs the install and owns its directories: root.
    pub owner: u32,
    /// The ports that the jobs bind.
    pub ports: Ports,
    /// Reports whether an address accepts a connection once the jobs are
    /// loaded.
    pub probe: fn(SocketAddr) -> bool,
}

impl Layout {
    /// Returns the layout of this machine: `/`, the system's programs,
    /// root, and ports 80 and 443.
    #[must_use]
    pub fn system() -> Self {
        Self {
            root: PathBuf::from("/"),
            launchctl: PathBuf::from("/bin/launchctl"),
            id: PathBuf::from("/usr/bin/id"),
            lsof: PathBuf::from("/usr/sbin/lsof"),
            owner: 0,
            ports: Ports::standard(),
            probe: answers,
        }
    }
}

/// Reports whether `address` accepts a TCP connection within two seconds.
#[must_use]
pub fn answers(address: SocketAddr) -> bool {
    ports::connect(&address, PROBE_WAIT).is_ok()
}

/// Why an install or uninstall refused or failed.
#[derive(Debug)]
#[non_exhaustive]
pub enum InstallError {
    /// The helper does not run as root.
    NotRoot,
    /// sudo set no `SUDO_UID`.
    NoSudoUid,
    /// `SUDO_UID` is not a number or is root's.
    BadSudoUid(String),
    /// No account has the uid.
    UnknownAccount(u32),
    /// The state directory is not the account's own with mode 0700.
    BadState(String),
    /// A directory or file that the install writes is a link or is
    /// writable by someone other than root.
    UnsafePath(PathBuf),
    /// Another account installed the forwarder.
    OtherAccount(String),
    /// Something other than a loaded job holds an address.
    Held {
        /// The address.
        address: SocketAddr,
        /// What `lsof` says holds it.
        holder: String,
    },
    /// A `launchctl` call failed.
    Launchctl(String),
    /// Addresses that did not accept a connection after the install.
    NotAnswering(Vec<SocketAddr>),
    /// A file could not be read or written.
    Io(PathBuf, io::Error),
}

impl fmt::Display for InstallError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotRoot => f.write_str("mxv-forward install and uninstall run only as root; `mxv proxy forward install` runs them with sudo"),
            Self::NoSudoUid => f.write_str("sudo set no SUDO_UID, so mxv-forward cannot tell whose state directory to serve; run it through `mxv proxy forward install`"),
            Self::BadSudoUid(value) => write!(f, "SUDO_UID is {value}, and mxv-forward needs the uid of an account other than root", value = in_quotes(&value)),
            Self::UnknownAccount(uid) => write!(f, "no account has the uid {uid}"),
            Self::BadState(why) | Self::Launchctl(why) => f.write_str(why),
            Self::UnsafePath(path) => write!(f, "{} is a link, or someone other than root can write it, so mxv-forward will not install there", in_quotes(&path.display())),
            Self::OtherAccount(user) => write!(f, "the account {user} installed the forwarder, and one account per Mac can; {user} runs `mxv proxy forward remove` first", user = in_quotes(&user)),
            Self::Held { address, holder } => write!(f, "{address} is held by {holder}; stop it, and run the install again"),
            Self::NotAnswering(addresses) => write!(
                f,
                "the forwarder was installed, and {} did not accept a connection",
                addresses.iter().map(ToString::to_string).collect::<Vec<_>>().join(", ")
            ),
            Self::Io(path, error) => write!(f, "{}: {error}", in_quotes(&path.display())),
        }
    }
}

impl std::error::Error for InstallError {}

/// What an install did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Installed {
    /// The jobs that were loaded with an unchanged plist and restarted.
    pub restarted: usize,
    /// The jobs whose plist was written and loaded.
    pub loaded: usize,
}

/// What `mxv-forward install` was asked.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct Request {
    /// The effective user of the helper.
    pub euid: u32,
    /// The value of `SUDO_UID`.
    pub sudo_uid: Option<String>,
    /// The proxy's state directory, which holds the sockets.
    pub state: PathBuf,
    /// The helper's own bytes, read once.
    pub program: Vec<u8>,
}

/// Installs the forwarder as `request` asks.
///
/// # Errors
///
/// Returns the [`InstallError`] of the first check that refused, or of the
/// step that failed.
pub fn install(layout: &Layout, request: &Request) -> Result<Installed, InstallError> {
    if request.euid != layout.owner {
        return Err(InstallError::NotRoot);
    }
    let uid = sudo_uid(request.sudo_uid.as_deref())?;
    let user = account(layout, uid)?;
    check_state(&request.state, uid)?;
    check_tree(layout)?;
    check_holder(layout, &user)?;
    let loaded: Vec<bool> = JOBS.iter().map(|job| is_loaded(layout, job)).collect();
    for (job, up) in JOBS.iter().zip(&loaded) {
        if !up {
            check_free(layout, job.address(layout.ports))?;
        }
    }
    let program = copy_path(&layout.root);
    store::write_file_with(&program, 0o755, |file| {
        file.write_all(&request.program)
            .map_err(|source| crate::error::Error::Unwritable {
                path: program.clone(),
                source,
            })
    })
    .map_err(|error| InstallError::Io(program.clone(), io::Error::other(error.to_string())))?;
    let mut done = Installed {
        restarted: 0,
        loaded: 0,
    };
    for (job, up) in JOBS.iter().zip(loaded) {
        let path = job.plist_path(&layout.root);
        let text = job.plist(
            &copy_path(Path::new("/")),
            &request.state,
            &user,
            layout.ports,
        );
        let same = store::read(&path).is_ok_and(|bytes| bytes == text.as_bytes());
        launchctl(layout, &["enable", &format!("system/{}", job.label)])?;
        if up && same {
            launchctl(
                layout,
                &["kickstart", "-k", &format!("system/{}", job.label)],
            )?;
            done.restarted += 1;
            continue;
        }
        if up {
            launchctl(layout, &["bootout", &format!("system/{}", job.label)])?;
        }
        store::write_file_with(&path, 0o644, |file| {
            file.write_all(text.as_bytes())
                .map_err(|source| crate::error::Error::Unwritable {
                    path: path.clone(),
                    source,
                })
        })
        .map_err(|error| InstallError::Io(path.clone(), io::Error::other(error.to_string())))?;
        launchctl(
            layout,
            &["bootstrap", "system", &path.display().to_string()],
        )?;
        done.loaded += 1;
    }
    let silent: Vec<SocketAddr> = JOBS
        .iter()
        .map(|job| job.address(layout.ports))
        .filter(|address| !(layout.probe)(*address))
        .collect();
    if silent.is_empty() {
        Ok(done)
    } else {
        Err(InstallError::NotAnswering(silent))
    }
}

/// Removes the forwarder: clears each job's disabled override, boots it
/// out, deletes its plist, and deletes the installed copy and its
/// directories when they are empty. A part that is already gone is no
/// failure.
///
/// # Errors
///
/// Returns [`InstallError::NotRoot`] when `euid` is not the layout's owner,
/// and the error of a file that could not be deleted.
pub fn uninstall(layout: &Layout, euid: u32) -> Result<(), InstallError> {
    if euid != layout.owner {
        return Err(InstallError::NotRoot);
    }
    for job in &JOBS {
        let target = format!("system/{}", job.label);
        let _ = launchctl(layout, &["enable", &target]);
        if is_loaded(layout, job) {
            launchctl(layout, &["bootout", &target])?;
        }
        remove(&job.plist_path(&layout.root))?;
    }
    remove(&copy_path(&layout.root))?;
    let copies = layout.root.join(COPY_DIR);
    let _ = fs::remove_dir(&copies);
    if let Some(parent) = copies.parent() {
        let _ = fs::remove_dir(parent);
    }
    Ok(())
}

/// Deletes the file at `path` without following a link, and counts a
/// missing file as deleted.
fn remove(path: &Path) -> Result<(), InstallError> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(InstallError::Io(path.to_path_buf(), error)),
    }
}

/// Returns the uid that `SUDO_UID` names.
fn sudo_uid(value: Option<&str>) -> Result<u32, InstallError> {
    let value = value.ok_or(InstallError::NoSudoUid)?;
    match value.parse::<u32>() {
        Ok(uid) if uid != 0 => Ok(uid),
        _ => Err(InstallError::BadSudoUid(value.to_owned())),
    }
}

/// Returns the name of the account whose uid is `uid`.
fn account(layout: &Layout, uid: u32) -> Result<String, InstallError> {
    let words = [
        layout.id.display().to_string(),
        "-nu".to_owned(),
        uid.to_string(),
    ];
    match run_command(&words, Path::new("/"), COMMAND_WAIT, true) {
        Ran::Exited {
            success: true,
            stdout,
        } => {
            let name = String::from_utf8_lossy(&stdout).trim().to_owned();
            if name.is_empty() || name.chars().any(|c| c.is_control() || c == '/') {
                Err(InstallError::UnknownAccount(uid))
            } else {
                Ok(name)
            }
        }
        Ran::Exited { .. } | Ran::Unstartable | Ran::TimedOut => {
            Err(InstallError::UnknownAccount(uid))
        }
    }
}

/// Checks that `state` is an absolute directory, not a link, that `uid`
/// owns with mode 0700, and that its sockets' paths fit a socket address.
fn check_state(state: &Path, uid: u32) -> Result<(), InstallError> {
    if !state.is_absolute() {
        return Err(InstallError::BadState(format!(
            "the state directory {} is not an absolute path",
            in_quotes(&state.display())
        )));
    }
    let found = fs::symlink_metadata(state).map_err(|error| {
        InstallError::BadState(format!("{}: {error}", in_quotes(&state.display())))
    })?;
    let mode = found.mode() & 0o7777;
    if !found.is_dir() || found.uid() != uid || mode != 0o700 {
        return Err(InstallError::BadState(format!(
            "{} must be a directory, not a link, of uid {uid} with mode 700; it is owned by uid {} with mode {mode:o}",
            in_quotes(&state.display()),
            found.uid()
        )));
    }
    for job in &JOBS {
        let bytes = job.socket(state).as_os_str().len();
        if bytes > MOST_SOCKET_BYTES {
            return Err(InstallError::BadState(format!(
                "{} is {bytes} bytes, and a socket path holds at most {MOST_SOCKET_BYTES}; use a shorter XDG_STATE_HOME",
                in_quotes(&job.socket(state).display())
            )));
        }
    }
    Ok(())
}

/// Checks each directory that the install writes in, and each file that it
/// replaces, and creates the copy's directories when they are missing.
fn check_tree(layout: &Layout) -> Result<(), InstallError> {
    let library = layout.root.join("Library");
    let support = library.join("Application Support");
    for dir in [&library, &layout.root.join(DAEMONS), &support] {
        check_dir(layout, dir)?;
    }
    let mxv = support.join("mxv");
    for dir in [mxv.clone(), mxv.join("forward")] {
        match fs::symlink_metadata(&dir) {
            Ok(_) => check_dir(layout, &dir)?,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                fs::create_dir(&dir).map_err(|error| InstallError::Io(dir.clone(), error))?;
                fs::set_permissions(&dir, fs::Permissions::from_mode(0o755))
                    .map_err(|error| InstallError::Io(dir.clone(), error))?;
            }
            Err(error) => return Err(InstallError::Io(dir.clone(), error)),
        }
    }
    let mut files: Vec<PathBuf> = JOBS
        .iter()
        .map(|job| job.plist_path(&layout.root))
        .collect();
    files.push(copy_path(&layout.root));
    for file in files {
        match fs::symlink_metadata(&file) {
            Ok(found) if found.is_file() && found.uid() == layout.owner => {}
            Ok(_) => return Err(InstallError::UnsafePath(file)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(InstallError::Io(file, error)),
        }
    }
    Ok(())
}

/// Checks that `dir` is a directory, not a link, that the layout's owner
/// owns and that nobody else can write.
fn check_dir(layout: &Layout, dir: &Path) -> Result<(), InstallError> {
    let found =
        fs::symlink_metadata(dir).map_err(|error| InstallError::Io(dir.to_path_buf(), error))?;
    if found.is_dir() && found.uid() == layout.owner && found.mode() & 0o022 == 0 {
        Ok(())
    } else {
        Err(InstallError::UnsafePath(dir.to_path_buf()))
    }
}

/// Refuses an install over jobs whose plists name another account.
fn check_holder(layout: &Layout, user: &str) -> Result<(), InstallError> {
    for job in &JOBS {
        let Ok(bytes) = store::read(job.plist_path(&layout.root)) else {
            continue;
        };
        let text = String::from_utf8_lossy(&bytes);
        if let Some(other) = user_name(&text).filter(|other| other != user) {
            return Err(InstallError::OtherAccount(other));
        }
    }
    Ok(())
}

/// Returns the `UserName` of a plist that [`Job::plist`] wrote.
fn user_name(plist: &str) -> Option<String> {
    let after = plist.split("<key>UserName</key>").nth(1)?;
    let start = after.find("<string>")? + "<string>".len();
    let rest = after.get(start..)?;
    let end = rest.find("</string>")?;
    rest.get(..end).map(str::to_owned)
}

/// Checks that nothing accepts connections at `address` and that it can be
/// bound, before a job is loaded there.
fn check_free(layout: &Layout, address: SocketAddr) -> Result<(), InstallError> {
    let held = answers(address)
        || ports::can_bind(address).is_err_and(|error| error.kind() == io::ErrorKind::AddrInUse);
    if held {
        Err(InstallError::Held {
            address,
            holder: holder(layout, address.port()),
        })
    } else {
        Ok(())
    }
}

/// Returns what `lsof` says listens on `port`: each program and its
/// account, or `another program` when `lsof` says nothing.
fn holder(layout: &Layout, port: u16) -> String {
    let words = [
        layout.lsof.display().to_string(),
        "-nP".to_owned(),
        format!("-iTCP:{port}"),
        "-sTCP:LISTEN".to_owned(),
        "-FcL".to_owned(),
    ];
    let Ran::Exited { stdout, .. } = run_command(&words, Path::new("/"), COMMAND_WAIT, true) else {
        return "another program".to_owned();
    };
    let text = String::from_utf8_lossy(&stdout);
    let mut found = Vec::new();
    let mut command = None;
    for line in text.lines() {
        if let Some(name) = line.strip_prefix('c') {
            command = Some(name.to_owned());
        } else if let Some(login) = line.strip_prefix('L')
            && let Some(name) = command.take()
        {
            found.push(format!(
                "{name} of the account {login}",
                login = in_quotes(&login),
                name = in_quotes(&name)
            ));
        }
    }
    found.sort();
    found.dedup();
    if found.is_empty() {
        "another program".to_owned()
    } else {
        found.join(", ")
    }
}

/// Reports whether launchd has the job loaded.
fn is_loaded(layout: &Layout, job: &Job) -> bool {
    let words = [
        layout.launchctl.display().to_string(),
        "print".to_owned(),
        format!("system/{}", job.label),
    ];
    matches!(
        run_command(&words, Path::new("/"), COMMAND_WAIT, false),
        Ran::Exited { success: true, .. }
    )
}

/// Runs `launchctl` with `arguments`, and fails when it does not exit 0.
fn launchctl(layout: &Layout, arguments: &[&str]) -> Result<(), InstallError> {
    let mut words = vec![layout.launchctl.display().to_string()];
    words.extend(arguments.iter().map(|word| (*word).to_owned()));
    match run_command(&words, Path::new("/"), COMMAND_WAIT, false) {
        Ran::Exited { success: true, .. } => Ok(()),
        Ran::Exited { .. } => Err(InstallError::Launchctl(format!(
            "`launchctl {}` failed",
            arguments.join(" ")
        ))),
        Ran::Unstartable => Err(InstallError::Launchctl(format!(
            "{} could not be started",
            in_quotes(&layout.launchctl.display())
        ))),
        Ran::TimedOut => Err(InstallError::Launchctl(format!(
            "`launchctl {}` did not finish within {} seconds",
            arguments.join(" "),
            COMMAND_WAIT.as_secs()
        ))),
    }
}
