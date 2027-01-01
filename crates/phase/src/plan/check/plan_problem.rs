//! The texts of the problems of an app's source.

use std::fmt;

use super::SourceProblem;
use crate::printable::in_quotes;

impl fmt::Display for SourceProblem {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::RelativeCheckout(dir) => {
                write!(
                    formatter,
                    "the checkout {} is a relative path",
                    in_quotes(&dir.display())
                )
            }
            Self::OutputOutsideCheckout(path) => {
                write!(
                    formatter,
                    "the build output {} is outside the checkout",
                    in_quotes(&path.display())
                )
            }
            Self::BinaryOutsideAsset(path) => {
                write!(
                    formatter,
                    "the program {} is outside the asset",
                    in_quotes(&path.display())
                )
            }
        }
    }
}
