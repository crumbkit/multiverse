//! The line that says which secrets of a unit a command of `mxv exec UNIT`
//! does not receive.

use crate::run_failures::hints::joined;

/// Says on standard error that the command does not receive `secrets`, those of
/// the unit `unit`, each with whether a task that lists it can receive it. It
/// says nothing when the unit has none.
pub(super) fn say(unit: &str, secrets: &[(&str, bool)]) {
    if let Some(line) = line(unit, secrets) {
        crate::notice(&line);
    }
}

/// Returns the line of [`say`] without its full stop, or `None`.
fn line(unit: &str, secrets: &[(&str, bool)]) -> Option<String> {
    let names: Vec<&str> = secrets.iter().map(|(name, _)| *name).collect();
    let listed: Vec<&str> = secrets
        .iter()
        .filter(|(_, reference)| *reference)
        .map(|(name, _)| *name)
        .collect();
    let what = match names.len() {
        0 => return None,
        1 => "a secret",
        _ => "secrets",
    };
    let line = format!(
        "this command does not receive {}, {what} of {unit}",
        joined(&names)
    );
    if listed.is_empty() {
        return Some(line);
    }
    let does = if listed.len() == names.len() {
        "does".to_owned()
    } else {
        format!("receives {}", joined(&listed))
    };
    Some(format!(
        "{line}. A task in mxv.toml with secrets = [\"{}\"] {does}",
        listed.join("\", \"")
    ))
}

#[cfg(test)]
mod tests {
    use super::line;

    #[test]
    fn the_line_offers_a_task_only_for_a_secret_with_a_reference() {
        assert_eq!(line("api", &[]), None);
        assert_eq!(
            line("api", &[("KEY", false)]).unwrap(),
            "this command does not receive KEY, a secret of api"
        );
        assert_eq!(
            line("api", &[("URL", true), ("KEY", true)]).unwrap(),
            "this command does not receive URL and KEY, secrets of api. A task in mxv.toml with secrets = [\"URL\", \"KEY\"] does"
        );
    }
}
