//! What an app asks for beyond its grant: the comparison of a request with
//! the grants, and the words that a question prints for the difference.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use super::{Grant, GrantPlace, Grants};
use crate::name::AppName;
use crate::plan::{Permissions, STATE};
use crate::printable::in_quotes;

/// What one app asks a grant for, and the checkout of the app, which a
/// scope with checkouts compares with the checkout that its entry names.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GrantRequest {
    /// What the app asks for.
    grant: Grant,
    /// The checkout of the app, or `None` when the host knows none.
    from: Option<GrantPlace>,
}

impl GrantRequest {
    /// Returns the request of an app that asks for `grant` and whose
    /// checkout is `from`.
    #[must_use]
    pub const fn new(grant: Grant, from: Option<GrantPlace>) -> Self {
        Self { grant, from }
    }
}

impl From<Grant> for GrantRequest {
    /// Returns the request of `grant` from no checkout, as an app of a
    /// scope without checkouts asks.
    fn from(grant: Grant) -> Self {
        Self::new(grant, None)
    }
}

impl Grants {
    /// Returns what `requested` asks for beyond these grants, by app. An app
    /// asks for more when its request holds an entry that its grant lacks,
    /// when it would run outside the sandbox and its grant is sandboxed, or
    /// when it has no grant. In a scope with checkouts an entry covers a
    /// request only from the checkout that it names, so a request from
    /// another checkout, or an entry that names none, asks for all of the
    /// request as a new unit. A request that stays the same or shrinks asks
    /// for nothing. It writes nothing.
    #[must_use]
    pub fn growth(&self, requested: &BTreeMap<AppName, GrantRequest>) -> Growth {
        let mut growth = Growth::default();
        for (app, request) in requested {
            let asked = match self.entry_from(app, request.from.as_ref()) {
                None => Some(Asked::New(request.grant.clone())),
                Some(entry) => entry.grant.beyond(&request.grant),
            };
            if let Some(asked) = asked {
                growth.apps.insert(app.clone(), asked);
                if let Some(from) = &request.from {
                    growth.places.insert(app.clone(), from.clone());
                }
            }
        }
        growth
    }
}

impl Grant {
    /// Returns what `requested` asks for beyond this grant, or `None` when
    /// this grant covers it. An unsandboxed grant covers every request.
    fn beyond(&self, requested: &Self) -> Option<Asked> {
        match (self, requested) {
            (Self::Unsandboxed, _) => None,
            (Self::Sandboxed(_), Self::Unsandboxed) => Some(Asked::Unsandboxed),
            (Self::Sandboxed(granted), Self::Sandboxed(requested)) => {
                let more = Permissions {
                    write: difference(&requested.write, &granted.write),
                    listen: difference(&requested.listen, &granted.listen),
                    connect: difference(&requested.connect, &granted.connect),
                    secrets: difference(&requested.secrets, &granted.secrets),
                };
                (more != Permissions::default()).then_some(Asked::More(more))
            }
        }
    }
}

/// Returns the entries of `requested` that `granted` lacks.
fn difference<T: Ord + Clone>(requested: &BTreeSet<T>, granted: &BTreeSet<T>) -> BTreeSet<T> {
    requested.difference(granted).cloned().collect()
}

impl Permissions {
    /// Returns the plain words of each thing that an app with these permissions
    /// may do, such as `write to "target" in its checkout`, for a person to read.
    /// Permissions without an entry allow one thing, to run in the sandbox.
    #[must_use]
    pub fn words(&self) -> Vec<String> {
        if *self == Self::default() {
            return vec![
                "run in the sandbox, writing only its own state and temporary directories"
                    .to_owned(),
            ];
        }
        let writes = self.write.iter().filter(|path| *path != STATE);
        let writes = writes.map(|path| {
            let place = if Path::new(path).is_absolute() {
                ""
            } else {
                " in its checkout"
            };
            format!("write to {}{place}", in_quotes(path))
        });
        let listens = self.listen.iter();
        let listens = listens.map(|port| format!("listen on the port {port}"));
        let connects = self.connect.iter();
        let connects = connects.map(|target| format!("connect to {target}"));
        let secrets = self.secrets.iter();
        let secrets = secrets.map(|name| format!("receive the secret {name}"));
        writes
            .chain(listens)
            .chain(connects)
            .chain(secrets)
            .collect()
    }
}

/// What one app asks for beyond its grant.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Asked {
    /// The app has no grant, and asks for all of this.
    New(Grant),
    /// The app's grant is sandboxed, and the app would run outside the
    /// sandbox.
    Unsandboxed,
    /// The app asks for these entries beyond its sandboxed grant.
    More(Permissions),
}

impl Asked {
    /// Returns the plain words of each thing the app asks for, such as
    /// `write to "target" in its checkout`.
    fn asks(&self) -> Vec<String> {
        match self {
            Self::New(Grant::Unsandboxed) | Self::Unsandboxed => {
                vec!["run outside the sandbox, with everything your account can reach".to_owned()]
            }
            Self::New(Grant::Sandboxed(permissions)) | Self::More(permissions) => {
                permissions.words()
            }
        }
    }

    /// Returns what this and `other` ask for together. Both compare the
    /// same app with one grant, so both are new or both are not; a new
    /// app's union stays new.
    fn union(self, other: &Self) -> Self {
        let new = matches!(self, Self::New(_)) || matches!(other, Self::New(_));
        let grant = |asked: &Self| match asked {
            Self::New(grant) => grant.clone(),
            Self::Unsandboxed => Grant::Unsandboxed,
            Self::More(more) => Grant::Sandboxed(more.clone()),
        };
        let both = grant(&self).with(other);
        match both {
            _ if new => Self::New(both),
            Grant::Unsandboxed => Self::Unsandboxed,
            Grant::Sandboxed(more) => Self::More(more),
        }
    }

    /// Returns how the app's heading describes it: `nothing granted before`, or `more
    /// than it was granted`.
    const fn heading(&self) -> &'static str {
        match self {
            Self::New(_) => "nothing granted before",
            Self::Unsandboxed | Self::More(_) => "more than it was granted",
        }
    }
}

/// What the apps of one request ask for beyond their grants, by app.
/// [`Grants::growth`] returns it, and [`Phase::grant`](crate::Phase::grant)
/// adds it to the grant.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Growth {
    /// What each app asks for.
    pub(super) apps: BTreeMap<AppName, Asked>,
    /// The checkout of each app of `apps` whose request named one.
    pub(super) places: BTreeMap<AppName, GrantPlace>,
}

impl Growth {
    /// Reports whether no app asks for more.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.apps.is_empty()
    }

    /// Returns what each app asks for, in name order.
    pub fn apps(&self) -> impl Iterator<Item = (&AppName, &Asked)> {
        self.apps.iter()
    }

    /// Adds what `other` asks for, such as the growth of another workspace
    /// of the same repositories, so each app asks for what either asked
    /// for. An app that either would run outside the sandbox asks for that.
    /// An app that this growth and `other` ask for from different
    /// checkouts keeps this growth's ask, so a grant of the merged growth
    /// leaves the other checkout's app to ask again.
    pub fn merge(&mut self, other: &Self) {
        for (app, asked) in &other.apps {
            let from = other.places.get(app);
            let merged = match self.apps.remove(app) {
                None => {
                    if let Some(from) = from {
                        self.places.insert(app.clone(), from.clone());
                    }
                    asked.clone()
                }
                Some(mine) if self.places.get(app) == from => mine.union(asked),
                Some(mine) => mine,
            };
            self.apps.insert(app.clone(), merged);
        }
    }

    /// Returns the growth in plain words, for a host that prints them as they
    /// are. mxv's question and refusal have shorter lines of their own. For
    /// each app, a line that names it and says whether it is new, then a
    /// line for each thing it asks for. The lines show no hash.
    ///
    /// ```text
    ///   api, nothing granted before:
    ///     write to "target" in its checkout
    ///     listen on the port api
    ///   web, more than it was granted:
    ///     write to "/tmp/cache"
    /// ```
    #[must_use]
    pub fn lines(&self) -> Vec<String> {
        let mut lines = Vec::new();
        for (app, asked) in &self.apps {
            lines.push(format!("  {app}, {}:", asked.heading()));
            lines.extend(asked.asks().into_iter().map(|ask| format!("    {ask}")));
        }
        lines
    }

    /// Returns one sentence for each app, such as `api, nothing granted before, asks
    /// to write to "target" in its checkout and listen on the port api`, for
    /// a refusal that prints on one line.
    #[must_use]
    pub fn sentences(&self) -> Vec<String> {
        self.apps
            .iter()
            .map(|(app, asked)| {
                format!(
                    "{app}, {}, asks to {}",
                    asked.heading(),
                    asked.asks().join(" and ")
                )
            })
            .collect()
    }
}
