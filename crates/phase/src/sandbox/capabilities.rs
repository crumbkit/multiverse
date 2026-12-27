//! Turns a [`SandboxSpec`] into nono's capability set, which the launcher
//! applies.

use std::path::Path;

use nono::{AccessMode, CapabilitySet, FsCapability};

use super::{SandboxError, SandboxSpec};

/// The files under `/dev` that a sandboxed process may also write.
const DEV_WRITE: &[&str] = &["/dev/null", "/dev/zero", "/dev/tty"];

/// Returns the capability set of `spec`: read access to its read paths,
/// read and write access to its write paths, loopback TCP to its ports, and
/// no other network. On macOS it also denies the spec's protected paths
/// after the grants, allows again the grants that lie inside them, and
/// blocks the host's DNS resolver, so the process reaches no other host by
/// name.
///
/// nono resolves each path again when it builds a capability, after the
/// launcher's own checks, so a path that a sandboxed process replaced with
/// a symbolic link since then would grant the link's target. Each read and
/// write capability must therefore resolve to the very path that the spec
/// names, which [`super::verify()`] checked, or the set is refused. The
/// rules that phase adds on macOS name the paths as the spec holds them.
///
/// # Errors
///
/// Returns nono's message when a path cannot be granted or a rule is
/// refused, and says which path moved when a capability resolves to
/// another path than the spec's.
pub(crate) fn capabilities(spec: &SandboxSpec) -> Result<CapabilitySet, String> {
    let fail = |error: nono::NonoError| error.to_string();
    let mut caps = CapabilitySet::new().block_network();
    for path in &spec.read {
        caps.add_fs(granted(path, AccessMode::Read)?);
    }
    for path in &spec.write {
        caps.add_fs(granted(path, AccessMode::ReadWrite)?);
    }
    for path in DEV_WRITE.iter().map(Path::new).filter(|path| path.exists()) {
        caps = caps.allow_file(path, AccessMode::ReadWrite).map_err(fail)?;
    }
    platform(caps, spec)
}

/// Returns the capability of `access` to `path`, a directory or a file,
/// when it resolves to `path` itself.
fn granted(path: &Path, access: AccessMode) -> Result<FsCapability, String> {
    let cap = if path.is_dir() {
        FsCapability::new_dir(path, access)
    } else {
        FsCapability::new_file(path, access)
    }
    .map_err(|error| error.to_string())?;
    if cap.resolved != path {
        return Err(SandboxError::Moved {
            path: path.to_path_buf(),
            now: cap.resolved,
        }
        .to_string());
    }
    Ok(cap)
}

/// Adds the rules of macOS: the `PATH` lookups, the explicit denies and
/// the loopback ports, which phase writes itself because nono's port
/// rules allow binding any port. Every network rule starts with
/// `(allow network`, so nono writes it after its `(deny network*)`.
#[cfg(target_os = "macos")]
fn platform(caps: CapabilitySet, spec: &SandboxSpec) -> Result<CapabilitySet, String> {
    let mut caps = caps.block_dns();
    for dir in &spec.path_dirs {
        caps.add_path_metadata_dir(dir.clone());
    }
    for rule in super::seatbelt::rules(spec) {
        caps.add_platform_rule(rule)
            .map_err(|error| error.to_string())?;
    }
    Ok(caps)
}

/// Adds the rules of Linux: Landlock's TCP port rules. Landlock restricts
/// a port on every address, so a process that may connect to a loopback
/// port may also connect to that port on another host, and it does not
/// restrict UDP. Landlock cannot deny a path inside a granted one, so the
/// spec never grants one that reaches a protected path.
#[cfg(target_os = "linux")]
fn platform(caps: CapabilitySet, spec: &SandboxSpec) -> Result<CapabilitySet, String> {
    let mut caps = caps;
    for port in &spec.listen {
        caps.add_tcp_bind_port(*port);
    }
    for port in &spec.connect {
        caps.add_tcp_connect_port(*port);
    }
    Ok(caps)
}
