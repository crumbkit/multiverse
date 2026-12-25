//! What a yes recorded when one of its grants could not be written.

use std::fmt;

use crumbkit::{Code, Failure, Field, FieldValue, Recovery};
use multiverse::in_quotes;

use crate::archive::counted;
use crate::failures::MxvFailure;

/// What was granted to the one set of repositories whose grant stopped.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Partly {
    /// Whether its permissions were granted by this yes.
    pub(crate) permissions: bool,
    /// How many of its secrets were granted, in the order of the question.
    pub(crate) secrets: usize,
    /// How many of its secrets are left.
    pub(crate) rest: usize,
}

/// Returns what was granted and what is left, each in words: the repositories
/// `granted`, and of `left` the first one as `first` says and then the others.
pub(super) fn parts(granted: &[String], left: &[String], first: Partly) -> (String, String) {
    let quoted = |names: &[String]| -> Vec<String> { names.iter().map(in_quotes).collect() };
    let (mut done, mut not) = (quoted(granted), quoted(left));
    if let (Some(stopped), true) = (not.first_mut(), first.permissions || first.secrets > 0) {
        if first.permissions {
            done.push(format!("the permissions of {stopped}"));
        }
        let secrets = |count| counted(count, "secret", "secrets");
        if first.secrets > 0 {
            done.push(format!("the first {} of {stopped}", secrets(first.secrets)));
            *stopped = format!("the other {} of {stopped}", secrets(first.rest));
        } else {
            *stopped = format!("the secrets of {stopped}");
        }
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

/// A yes that mxv could not record in full, with the failure that stopped it.
/// Its code and its steps are those of that failure. The write that failed may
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
        let (done, not) = parts(&self.granted, &self.left, self.first);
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
        self.error.alternatives()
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
    fn words(permissions: bool, secrets: usize, rest: usize) -> (String, String) {
        let names = |names: &[&str]| -> Vec<String> {
            names.iter().map(|name| (*name).to_owned()).collect()
        };
        let first = Partly {
            permissions,
            secrets,
            rest,
        };
        parts(&names(&["mail"]), &names(&["shop", "zoo"]), first)
    }

    #[test]
    fn the_words_name_each_part_of_the_repository_whose_grant_stopped() {
        let said = |done: &str, not: &str| (done.to_owned(), not.to_owned());
        assert_eq!(
            words(false, 0, 3),
            said("\"mail\"", "\"shop\", \"zoo\""),
            "nothing of shop was granted"
        );
        assert_eq!(
            words(true, 0, 3),
            said(
                "\"mail\", the permissions of \"shop\"",
                "the secrets of \"shop\", \"zoo\""
            )
        );
        assert_eq!(
            words(false, 1, 2),
            said(
                "\"mail\", the first 1 secret of \"shop\"",
                "the other 2 secrets of \"shop\", \"zoo\""
            )
        );
        assert_eq!(
            words(true, 2, 1),
            said(
                "\"mail\", the permissions of \"shop\", the first 2 secrets of \"shop\"",
                "the other 1 secret of \"shop\", \"zoo\""
            )
        );
    }
}
