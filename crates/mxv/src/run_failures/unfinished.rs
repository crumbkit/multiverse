//! What a yes recorded when one of its secret grants could not be written.

use std::fmt;

use crumbkit::{Call, Code, Failure, Field, FieldValue, Recovery};
use multiverse::in_quotes;

use crate::failures::MxvFailure;

/// Returns what was granted and what is left, each in words: the repositories
/// `granted` and `left`.
pub(super) fn parts(granted: &[String], left: &[String]) -> (String, String) {
    let joined = |names: &[String]| {
        if names.is_empty() {
            "none".to_owned()
        } else {
            names.iter().map(in_quotes).collect::<Vec<_>>().join(", ")
        }
    };
    (joined(granted), joined(left))
}

/// Returns the step that lists what a yes left.
pub(super) fn list_left() -> Recovery {
    Recovery::Run(Call::new(&["grant"]).flag("list"))
}

/// A yes that mxv could not record in full, with the failure that stopped it.
/// Its code and its steps are those of that failure, with one more that lists
/// what is left. The write that failed may have reached the disk, so the
/// message says that mxv did not finish it.
#[derive(Debug)]
pub(crate) struct Unfinished {
    /// Why the write failed.
    pub(crate) error: MxvFailure,
    /// The repositories that were granted all that they wait for.
    pub(crate) granted: Vec<String>,
    /// The others, the one whose grant stopped first.
    pub(crate) left: Vec<String>,
}

impl fmt::Display for Unfinished {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (done, not) = parts(&self.granted, &self.left);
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
