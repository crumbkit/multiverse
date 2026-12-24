//! The texts of the problems of an app's source and of its container.

use std::fmt;

use super::{ContainerProblem, SourceProblem};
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
            Self::BadAssetName(asset) => {
                write!(
                    formatter,
                    "the asset name {asset} does not name a file",
                    asset = in_quotes(&asset)
                )
            }
        }
    }
}

impl fmt::Display for ContainerProblem {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::OnHostApp => formatter.write_str("the app runs on the host"),
            Self::RelativeHostPath(path) => {
                write!(
                    formatter,
                    "the host path {} is relative",
                    in_quotes(&path.display())
                )
            }
            Self::RelativeContainerPath(path) => {
                write!(
                    formatter,
                    "the container path {} is relative",
                    in_quotes(&path.display())
                )
            }
            Self::EmptyUser => formatter.write_str("the run-as user is empty"),
            Self::BadOwner(owner) => write!(
                formatter,
                "the volume owner {owner} is not keep or a numeric uid or uid:gid such as 999:999",
                owner = in_quotes(&owner)
            ),
        }
    }
}
