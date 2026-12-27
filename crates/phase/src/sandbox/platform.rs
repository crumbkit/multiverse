//! Says which sandbox this machine offers, or why it offers none.

use super::Sandboxing;

/// The sandbox that this machine offers, or why it offers none.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Platform {
    /// phase applies this machine's sandbox, Seatbelt or Landlock, and
    /// reports a process under it as this value: [`Sandboxing::Seatbelt`]
    /// on macOS, and [`Sandboxing::Unsandboxed`] on Linux, because
    /// Landlock leaves Unix sockets open.
    #[cfg_attr(
        all(not(feature = "sandbox"), not(test)),
        expect(
            dead_code,
            reason = "a build without the sandbox feature offers no sandbox"
        )
    )]
    Available(Sandboxing),
    /// This machine has no sandbox that phase supports, for this reason.
    Unavailable(String),
}

/// Returns the sandbox that this machine offers.
#[cfg(all(feature = "sandbox", target_os = "macos"))]
pub(crate) fn platform() -> Platform {
    if nono::Sandbox::is_supported() {
        Platform::Available(Sandboxing::seatbelt())
    } else {
        Platform::Unavailable(nono::Sandbox::support_info().details)
    }
}

/// Returns the sandbox that this machine offers. Landlock counts only when
/// it can restrict TCP ports, which needs its ABI 4. phase applies it, and
/// reports each process under it as unsandboxed ([`super::LANDLOCK_UNSANDBOXED`]).
#[cfg(all(feature = "sandbox", target_os = "linux"))]
pub(crate) fn platform() -> Platform {
    match nono::Sandbox::detect_abi() {
        Ok(abi) if abi.has_network() => Platform::Available(Sandboxing::landlock()),
        Ok(abi) => Platform::Unavailable(format!(
            "the kernel's Landlock ABI {} cannot restrict TCP ports, which needs ABI 4",
            abi.version_string()
        )),
        Err(error) => Platform::Unavailable(format!("the kernel offers no Landlock: {error}")),
    }
}

/// Returns the sandbox that this machine offers, which is none.
#[cfg(all(
    feature = "sandbox",
    not(any(target_os = "macos", target_os = "linux"))
))]
pub(crate) fn platform() -> Platform {
    Platform::Unavailable(format!("phase has no sandbox for {}", std::env::consts::OS))
}

/// Returns the sandbox that this machine offers, which is none, because
/// phase was built without its `sandbox` feature.
#[cfg(not(feature = "sandbox"))]
pub(crate) fn platform() -> Platform {
    Platform::Unavailable(UNBUILT.to_owned())
}

/// Returns why this machine offers no sandbox that phase can apply, or
/// `None` when it offers one. A host program reads it before it plans a
/// server of its own, which phase runs only under the sandbox
/// ([`OwnServer`](crate::OwnServer)).
#[must_use]
pub fn sandbox_unavailable() -> Option<String> {
    match platform() {
        Platform::Available(_) => None,
        Platform::Unavailable(reason) => Some(reason),
    }
}

/// Why an app with permissions runs unsandboxed when phase was built
/// without its `sandbox` feature.
#[cfg(not(feature = "sandbox"))]
pub(crate) const UNBUILT: &str = "phase was built without its sandbox feature";
