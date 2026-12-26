//! The names that phase takes for a unit and its ports.

use super::{AppName, PortName, Unrunnable, UnrunnableKind};
use crate::printable::in_quotes;

/// Returns the app name of the unit `name`.
///
/// # Errors
///
/// Returns [`Unrunnable`] when `name` is not an app name, such as one with
/// an uppercase letter.
pub(crate) fn app_name(name: &str) -> Result<AppName, Unrunnable> {
    AppName::try_from(name.to_owned()).map_err(|error| Unrunnable {
        kind: UnrunnableKind::Plan,
        unit: Some(name.to_owned()),
        message: format!(
            "{name_q} is not a name phase can run, which holds 1 to 64 lowercase letters, digits, '-' and '_' and starts with a letter or a digit: {error}", name_q = in_quotes(name)
        ),
    })
}

/// Returns the phase port name of the port `port` of `unit`.
pub(super) fn port_name(unit: &str, port: &str) -> Result<PortName, Unrunnable> {
    PortName::try_from(port.to_owned()).map_err(|error| Unrunnable {
        kind: UnrunnableKind::Plan,
        unit: Some(unit.to_owned()),
        message: format!(
            "the port {} of `{unit}` is not a port name phase accepts: {error}",
            in_quotes(port)
        ),
    })
}

/// Returns the names `units` as text, which the dependency plan holds.
pub(super) fn texts(units: &[AppName]) -> Vec<String> {
    units.iter().map(ToString::to_string).collect()
}
