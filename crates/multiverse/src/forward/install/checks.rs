//! The checks that an install makes before it writes the installed copy and
//! the jobs: who runs it, for which account, whose state directory it
//! serves, whether its own directories are safe, and whether the addresses
//! are free. [`check_tree`] also creates the copy's directories.

use std::fs;
use std::io;
use std::net::SocketAddr;
use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _};
use std::path::{Path, PathBuf};

use super::{COMMAND_WAIT, InstallError, Layout, answers};
use crate::forward::{DAEMONS, JOBS, copy_path};
use crate::printable::in_quotes;
use crate::process::{Ran, run_command};
use crate::{ports, store};

/// The longest path of a Unix socket on macOS, without the final NUL.
const MOST_SOCKET_BYTES: usize = 103;

/// Returns the uid that `SUDO_UID` names.
pub(super) fn sudo_uid(value: Option<&str>) -> Result<u32, InstallError> {
    let value = value.ok_or(InstallError::NoSudoUid)?;
    match value.parse::<u32>() {
        Ok(uid) if uid != 0 => Ok(uid),
        _ => Err(InstallError::BadSudoUid(value.to_owned())),
    }
}

/// Returns the name of the account whose uid is `uid`.
pub(super) fn account(layout: &Layout, uid: u32) -> Result<String, InstallError> {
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
pub(super) fn check_state(state: &Path, uid: u32) -> Result<(), InstallError> {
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
pub(super) fn check_tree(layout: &Layout) -> Result<(), InstallError> {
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
pub(super) fn check_holder(layout: &Layout, user: &str) -> Result<(), InstallError> {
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

/// Returns the `UserName` of a plist that [`Job::plist`](crate::forward::Job::plist) wrote.
fn user_name(plist: &str) -> Option<String> {
    let after = plist.split("<key>UserName</key>").nth(1)?;
    let start = after.find("<string>")? + "<string>".len();
    let rest = after.get(start..)?;
    let end = rest.find("</string>")?;
    rest.get(..end).map(str::to_owned)
}

/// Checks that nothing accepts connections at `address` and that it can be
/// bound, before a job is loaded there.
pub(super) fn check_free(layout: &Layout, address: SocketAddr) -> Result<(), InstallError> {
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
