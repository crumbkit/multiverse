//! What a yes recorded when one of its grants could not be written.

use std::fmt;

use crumbkit::{Call, Code, Failure, Field, FieldValue, Recovery};
use multiverse::{in_quotes, printable};

use crate::archive::counted;
use crate::failures::MxvFailure;
use crate::question::ending::{and_more, most_of};

/// What was granted to the one set of repositories whose grant stopped. A
/// secret is its unit and its variable, such as `api reads API_KEY`, with no
/// reference and no value, and whether that unit runs outside the sandbox.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Partly {
    /// Whether its permissions were granted by this yes.
    pub(crate) permissions: bool,
    /// Its secrets that were granted.
    pub(crate) granted: Vec<(String, bool)>,
    /// Its secrets that are left.
    pub(crate) left: Vec<(String, bool)>,
}

/// Returns `secrets` of the repositories `name`: their number and each one,
/// those of units outside the sandbox first, or the first few of a long list
/// and how many more there are.
fn named(secrets: &[(String, bool)], name: &str) -> String {
    let (outside, inside): (Vec<_>, Vec<_>) = secrets.iter().partition(|(_, outside)| *outside);
    let shown = most_of(secrets.len());
    let named = outside.iter().chain(&inside).take(shown);
    let mut words: Vec<String> = named.map(|(secret, _)| printable(secret)).collect();
    if shown < secrets.len() {
        let left = secrets.len().saturating_sub(shown);
        words.push(and_more(left, outside.len(), shown));
    }
    format!(
        "{} of {name} ({})",
        counted(secrets.len(), "secret", "secrets"),
        words.join("; ")
    )
}

/// Returns what was granted and what is left, each in words: the repositories
/// `granted`, and of `left` the first one as `first` says and then the others.
pub(super) fn parts(granted: &[String], left: &[String], first: &Partly) -> (String, String) {
    let quoted = |names: &[String]| -> Vec<String> { names.iter().map(in_quotes).collect() };
    let (mut done, mut not) = (quoted(granted), quoted(left));
    // A write of permissions that failed names no secret, so a list of secrets
    // says that they alone are left.
    let some = first.permissions || !first.granted.is_empty() || !first.left.is_empty();
    if let (Some(stopped), true) = (not.first_mut(), some) {
        if first.permissions {
            done.push(format!("the permissions of {stopped}"));
        }
        *stopped = if first.granted.is_empty() {
            format!("the secrets of {stopped}")
        } else {
            done.push(named(&first.granted, stopped));
            named(&first.left, stopped)
        };
    }
    let joined = |words: Vec<String>| {
        if words.is_empty() {
            "none".to_owned()
        } else {
            words.join(", ")
        }
    };
    (joined(done), joined(not))
}

/// Returns the step that lists what a yes left.
pub(super) fn list_left() -> Recovery {
    Recovery::Run(Call::new(&["grant"]).flag("list"))
}

/// A yes that mxv could not record in full, with the failure that stopped it.
/// Its code and its steps are those of that failure, with one more that lists
/// what is left. The write that failed may
/// have reached the disk, so the message says that mxv did not finish it.
#[derive(Debug)]
pub(crate) struct Unfinished {
    /// Why the write failed.
    pub(crate) error: MxvFailure,
    /// The repositories that were granted all that they wait for.
    pub(crate) granted: Vec<String>,
    /// The others, the one whose grant stopped first.
    pub(crate) left: Vec<String>,
    /// What was granted of the one whose grant stopped.
    pub(crate) first: Partly,
}

impl fmt::Display for Unfinished {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (done, not) = parts(&self.granted, &self.left, &self.first);
        write!(
            formatter,
            "{}; mxv granted {done} and did not finish granting {not}",
            self.error
        )
    }
}

impl std::error::Error for Unfinished {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        self.error.source()
    }
}

impl Failure for Unfinished {
    fn code(&self) -> Code<'_> {
        self.error.code()
    }

    fn causes(&self) -> Vec<String> {
        self.error.causes()
    }

    fn recovery(&self) -> Recovery {
        self.error.recovery()
    }

    fn alternatives(&self) -> Vec<Recovery> {
        let mut steps = self.error.alternatives();
        steps.push(list_left());
        steps
    }

    fn fields(&self) -> Vec<Field<'_>> {
        let mut fields = self.error.fields();
        fields.push(Field::new("granted", FieldValue::list(self.granted.iter())));
        fields.push(Field::new("left", FieldValue::list(self.left.iter())));
        fields
    }

    fn url(&self) -> Option<&str> {
        self.error.url()
    }

    fn sentence(&self) -> Option<&'static str> {
        self.error.sentence()
    }
}

#[cfg(test)]
mod tests {
    use super::{Partly, parts};

    /// Returns the words of [`parts`] for the repositories `mail`, which was
    /// granted, and `shop` and `zoo`, which are left.
    fn words(first: &Partly) -> (String, String) {
        let names = |names: &[&str]| -> Vec<String> {
            names.iter().map(|name| (*name).to_owned()).collect()
        };
        parts(&names(&["mail"]), &names(&["shop", "zoo"]), first)
    }

    /// Returns `count` secrets of the unit `unit`.
    fn secrets(unit: &str, count: usize) -> Vec<(String, bool)> {
        let names = 0..count;
        names
            .map(|index| (format!("{unit} reads KEY_{index}"), false))
            .collect()
    }

    #[test]
    fn the_words_name_each_part_of_the_repository_whose_grant_stopped() {
        let said = |done: &str, not: &str| (done.to_owned(), not.to_owned());
        assert_eq!(
            words(&Partly::default()),
            said("\"mail\"", "\"shop\", \"zoo\"")
        );
        let mut first = Partly {
            permissions: true,
            granted: Vec::new(),
            left: secrets("api", 3),
        };
        assert_eq!(
            words(&first),
            said(
                "\"mail\", the permissions of \"shop\"",
                "the secrets of \"shop\", \"zoo\""
            )
        );
        first.permissions = false;
        assert_eq!(
            words(&first),
            said("\"mail\"", "the secrets of \"shop\", \"zoo\""),
            "the question held secrets alone"
        );
        first.granted = secrets("web", 1);
        assert_eq!(
            words(&first),
            said(
                "\"mail\", 1 secret of \"shop\" (web reads KEY_0)",
                "3 secrets of \"shop\" (api reads KEY_0; api reads KEY_1; api reads KEY_2), \"zoo\""
            )
        );
    }

    #[test]
    fn a_long_list_names_the_first_few_secrets_and_how_many_more_there_are() {
        let first = Partly {
            permissions: false,
            granted: secrets("web", 10),
            left: secrets("api", 11),
        };

        let (done, not) = words(&first);

        assert!(done.ends_with("web reads KEY_9)"), "{done}");
        assert_eq!(
            not,
            "11 secrets of \"shop\" (api reads KEY_0; api reads KEY_1; api reads KEY_2; api reads KEY_3; api reads KEY_4; and 6 more), \"zoo\""
        );
    }
}
