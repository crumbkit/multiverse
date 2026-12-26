//! A failure with the steps of the command that met it, which prints every
//! other part of the failure as it was.

use std::fmt;

use crumbkit::{Code, Failure, Field, Recovery};

use crate::failures::steps::Steps;

/// A failure with the steps for its caller.
#[derive(Debug)]
pub(super) struct Told {
    /// The failure.
    pub(super) error: crumbkit::Error,
    /// Its steps.
    pub(super) steps: Steps,
}

impl fmt::Display for Told {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.error.fmt(formatter)
    }
}

impl std::error::Error for Told {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        self.error.source()
    }
}

impl Failure for Told {
    fn code(&self) -> Code<'_> {
        self.error.failure().code()
    }

    fn causes(&self) -> Vec<String> {
        self.error.failure().causes()
    }

    fn recovery(&self) -> Recovery {
        self.steps.recovery.clone()
    }

    fn alternatives(&self) -> Vec<Recovery> {
        self.steps.alternatives.clone()
    }

    fn fields(&self) -> Vec<Field<'_>> {
        self.error.failure().fields()
    }

    fn url(&self) -> Option<&str> {
        self.error.failure().url()
    }

    fn sentence(&self) -> Option<&'static str> {
        self.error.failure().sentence()
    }
}
