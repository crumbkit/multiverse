//! The name of a task of a manifest, and the sentence that refuses one.

use std::fmt;

use phase::BadName;

/// The name of a task of a manifest, which follows the rule of a unit's
/// name: 1 to 64 letters, digits, '-' and '_', starting with a letter or a
/// digit.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct TaskName(String);

impl TaskName {
    /// Returns the name `text`.
    ///
    /// # Errors
    ///
    /// Returns the reason that `text` breaks the rule.
    pub fn new(text: &str) -> Result<Self, BadName> {
        phase::check_unit_name(text)?;
        Ok(Self(text.to_owned()))
    }

    /// Returns the name as text.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for TaskName {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

/// Returns the sentence that refuses the task name `task_q`, already
/// quoted, for `reason`. It never quotes the character that breaks the
/// rule.
pub(super) fn refusal(task_q: impl fmt::Display, reason: &BadName) -> String {
    let broken = match reason {
        BadName::Empty => "it is empty",
        BadName::TooLong => "it is longer than 64 bytes",
        BadName::BadStart => "it starts with a character other than a letter or a digit",
        // `phase::check_unit_name` gives only the reasons above and
        // `BadCharacter`; the other reasons come from other kinds of name.
        BadName::BadCharacter { .. } | BadName::Uppercase { .. } | BadName::BadDots | _ => {
            "it holds a character other than a letter, a digit, '-' or '_'"
        }
    };
    format!(
        "{task_q} is not a task name, which holds 1 to 64 letters, digits, '-' and '_' and starts with a letter or a digit: {broken}"
    )
}
