//! Why `mxv add --needed` cannot reach a provider, or cannot give one its
//! folder, as failures with a code and next steps.

use std::fmt;

use crumbkit::{Code, Failure, Field, Recovery, Then};
use multiverse::needs::follow::{Clash, Holder};
use multiverse::{in_quotes, printable};

use super::{NEEDS_UNREACHABLE, key_of};
use crate::command::line;
use crate::failures::add::Given;
use crate::failures::steps::Steps;
use crate::failures::{CHECKOUT_INVALID_NAME, CHECKOUT_NAME_TAKEN, GIT, MxvFailure};

/// A provider that mxv could not fetch. An origin that no command line
/// prints leaves out the first of its steps, which `#[derive(Failure)]`
/// cannot do, so the impl is written by hand.
#[derive(Debug)]
pub(crate) struct Unreachable {
    /// The provider's origin key.
    pub(crate) origin: String,
    /// The folder of the checkout that needs it.
    pub(crate) consumer: String,
    /// The need.
    pub(crate) need: String,
    /// git's reason, which holds no password, or why mxv did not ask git.
    pub(crate) reason: String,
    /// Whether mxv waits for the person's own address of the provider.
    pub(crate) address_unknown: bool,
    /// The `mxv add --needed` that the caller ran, which the last step
    /// repeats.
    pub(crate) given: Given,
}

impl Unreachable {
    /// Returns the next steps: the command that shows whether git can read
    /// the provider's origin, and then the same `mxv add --needed`. When mxv
    /// waits for the person's address of the provider, the one step gives it.
    fn steps(&self) -> Steps {
        if self.address_unknown {
            return self.given.with_own_address().into();
        }
        let again = Recovery::after(
            format!("check that you can fetch {}", in_quotes(&self.origin)),
            Then::Run(self.given.again()),
        );
        let url = format!("https://{}", self.origin);
        if line("git", &[&"ls-remote", &url]).is_none() {
            return again.into();
        }
        Steps::from(Recovery::program(GIT, ["ls-remote", &url])).or(again)
    }
}

impl Failure for Unreachable {
    fn code(&self) -> Code<'_> {
        NEEDS_UNREACHABLE
    }

    fn recovery(&self) -> Recovery {
        self.steps().recovery
    }

    fn alternatives(&self) -> Vec<Recovery> {
        self.steps().alternatives
    }

    fn fields(&self) -> Vec<Field<'_>> {
        vec![
            Field::new("origin", &self.origin),
            Field::new("consumer", &self.consumer),
            Field::new("need", &self.need),
            Field::new("reason", &self.reason),
        ]
    }
}

impl fmt::Display for Unreachable {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let tried = if self.address_unknown {
            "did not"
        } else {
            "could not"
        };
        write!(
            formatter,
            "mxv {tried} fetch {}, which {} needs for {}",
            in_quotes(&self.origin),
            in_quotes(&self.consumer),
            in_quotes(&self.need)
        )?;
        if self.address_unknown {
            write!(formatter, ": {}", printable(&self.reason))?;
        }
        Ok(())
    }
}

impl std::error::Error for Unreachable {}

/// Two providers of the walk whose repositories share a last name, so both
/// would take one folder.
#[derive(Debug, Failure)]
#[failure(
    code = CHECKOUT_NAME_TAKEN,
    recovery = Recovery::Run(given.in_another_folder(repo.as_deref())),
    field(folder = folder, first = first, second = second)
)]
pub(crate) struct SharedFolder {
    /// The folder that both would take.
    pub(crate) folder: String,
    /// The origin key of the provider that the walk found first.
    pub(crate) first: String,
    /// The origin key of the provider that the walk found second.
    pub(crate) second: String,
    /// The short form of the second provider's origin, which the next step
    /// adds, or `None` when it has none.
    pub(crate) repo: Option<String>,
    /// The `mxv add --needed` that the caller ran, whose workspace and
    /// flags the next step keeps.
    pub(crate) given: Given,
}

impl fmt::Display for SharedFolder {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "the checkouts of {} and {} would both take the folder {}",
            in_quotes(&self.first),
            in_quotes(&self.second),
            in_quotes(&self.folder)
        )
    }
}

impl std::error::Error for SharedFolder {}

/// A provider that cannot take the folder of its repository's name, which
/// mxv finds before it adds any provider. Its message ends with why the next
/// `mxv add --needed` leaves a provider in another folder alone.
#[derive(Debug, Failure)]
pub(crate) enum NeededFolder {
    /// A checkout of the workspace is in the folder.
    #[failure(
        code = CHECKOUT_NAME_TAKEN,
        recovery = Recovery::Run(given.in_another_folder(repo.as_deref())),
        field(repository = repository, folder = folder)
    )]
    Checkout {
        /// The provider's origin key.
        repository: String,
        /// The short form of its origin, which the next step adds, or `None`
        /// when it has none.
        repo: Option<String>,
        /// The folder.
        folder: String,
        /// The `mxv add --needed` that the caller ran, whose workspace and
        /// flags the next step keeps.
        given: Given,
    },
    /// A file, a directory or a symbolic link of the workspace's directory
    /// has the folder's name.
    #[failure(
        code = CHECKOUT_NAME_TAKEN,
        recovery = Recovery::Run(given.in_another_folder(repo.as_deref())),
        field(repository = repository, folder = folder)
    )]
    Path {
        /// The provider's origin key.
        repository: String,
        /// The short form of its origin, which the next step adds, or `None`
        /// when it has none.
        repo: Option<String>,
        /// The folder.
        folder: String,
        /// The `mxv add --needed` that the caller ran.
        given: Given,
    },
    /// The repository's name is no folder name.
    #[failure(
        code = CHECKOUT_INVALID_NAME,
        recovery = Recovery::Run(given.in_another_folder(repo.as_deref())),
        field(repository = repository, folder = folder, reason = reason)
    )]
    Invalid {
        /// The provider's origin key.
        repository: String,
        /// The short form of its origin, which the next step adds, or `None`
        /// when it has none.
        repo: Option<String>,
        /// The repository's name.
        folder: String,
        /// The rule that it breaks.
        reason: String,
        /// The `mxv add --needed` that the caller ran.
        given: Given,
    },
}

impl fmt::Display for NeededFolder {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            // `mxv add` of the provider says the same of these two.
            Self::Checkout {
                repository, folder, ..
            } => {
                let refused = MxvFailure::FolderTaken {
                    repository: repository.into(),
                    folder: folder.clone(),
                };
                write!(formatter, "{refused}")?;
            }
            Self::Invalid { folder, reason, .. } => {
                let refused = MxvFailure::BadFolder {
                    folder: folder.clone(),
                    reason: reason.clone(),
                };
                write!(formatter, "{refused}")?;
            }
            Self::Path {
                repository, folder, ..
            } => write!(
                formatter,
                "the provider {} would take the folder {}, which a file or directory in the workspace's directory already has",
                in_quotes(repository),
                in_quotes(folder)
            )?,
        }
        formatter.write_str(
            "; once it is added under another folder, mxv finds that checkout by its origin",
        )
    }
}

impl std::error::Error for NeededFolder {}

/// Returns the failure of `clash`. `given` is what the caller gave.
pub(super) fn refused(clash: Clash, given: Given) -> crumbkit::Error {
    let repository = key_of(&clash.origin);
    let repo = clash.origin.short_form();
    let folder = clash.folder;
    match clash.holder {
        Holder::Provider(first) => SharedFolder {
            folder,
            first: key_of(&first),
            second: repository,
            repo,
            given,
        }
        .into(),
        Holder::Checkout => NeededFolder::Checkout {
            repository,
            repo,
            folder,
            given,
        }
        .into(),
        Holder::Invalid(reason) => NeededFolder::Invalid {
            repository,
            repo,
            folder,
            reason,
            given,
        }
        .into(),
        Holder::Path | _ => NeededFolder::Path {
            repository,
            repo,
            folder,
            given,
        }
        .into(),
    }
}
