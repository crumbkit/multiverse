//! The caller of each verb that can delete something or asks a person to
//! allow something: the words that repeat it, with the flags that the caller
//! gave, and what the command deletes or allows.

use super::consequences::{
    FORWARD_ALLOWS, MERGED_GOES, TRUST_ALLOWS, UNFORWARD_ALLOWS, disposable_goes, grant_allows,
    orphans_goes,
};
use super::{Caller, add_age, chosen};
use crate::archive::failure::ARCHIVE_GOES;
use crate::cli::{CleanCommand, RemoveArgs};
use crate::failures::RemoveFlags;
use crate::failures::removal::REMOVED_TOO;
use crate::grants::GrantArgs;
use crate::proxy::{ForwardCommand, ProxyCommand};
use crate::reclaim::{Need, ReclaimArgs};

impl Caller {
    /// Returns the caller of the removal that `args` name.
    pub(super) fn remove(args: &RemoveArgs) -> Self {
        if args.archived {
            return Self::Deletes {
                words: chosen(&[(true, "remove"), (true, "--archived"), (true, &args.name)]),
                goes: ARCHIVE_GOES.to_owned(),
                loses: true,
                always: None,
            };
        }
        let flags = RemoveFlags::new(args, false);
        Self::Deletes {
            words: flags.words(&args.name),
            goes: flags.goes(),
            loses: flags.loses(),
            always: Some(REMOVED_TOO.to_owned()),
        }
    }

    /// Returns the caller of the clean that `command` names.
    pub(super) fn clean(command: &CleanCommand) -> Self {
        match command {
            CleanCommand::All(args) => {
                let mut words = vec!["clean".to_owned(), "all".to_owned()];
                add_age(&mut words, args.idle, args.disposable);
                let goes = format!(
                    "{}, and the directory and build output of each merged workspace that it archives, whose commits and uncommitted work its archive keeps",
                    disposable_goes(args.disposable)
                );
                Self::asked(words, goes, args.disposable)
            }
            CleanCommand::Disposable(args) => {
                let mut words = vec!["clean".to_owned(), "disposable".to_owned()];
                words.extend(args.names.iter().cloned());
                add_age(&mut words, args.idle, args.disposable);
                let goes = disposable_goes(args.disposable);
                Self::asked(words, goes, args.disposable)
            }
            CleanCommand::Merged(_) => Self::asked(
                vec!["clean".to_owned(), "merged".to_owned()],
                MERGED_GOES.to_owned(),
                false,
            ),
            CleanCommand::Orphans(args) => Self::Deletes {
                words: chosen(&[
                    (true, "clean"),
                    (true, "orphans"),
                    (args.delete_aside, "--delete-aside"),
                ]),
                goes: orphans_goes(args.delete_aside),
                loses: true,
                always: None,
            },
        }
    }

    /// Returns the caller of the reclaim that `args` name. One of memory
    /// only stops units.
    pub(super) fn reclaim(args: &ReclaimArgs) -> Self {
        let Need::Disk(bytes) = args.need else {
            return Self::Safe;
        };
        let mut words = chosen(&[(true, "reclaim"), (true, "--need")]);
        words.push(format!("disk={bytes}B"));
        add_age(&mut words, args.idle, args.disposable);
        let goes = format!(
            "{}, and the directory of each idle workspace that it archives, whose work the archive keeps",
            disposable_goes(args.disposable)
        );
        Self::asked(words, goes, args.disposable)
    }

    /// Returns the caller of `mxv proxy` with `command`.
    pub(super) fn proxy(command: &ProxyCommand) -> Self {
        let (words, allows): (&[&str], _) = match command {
            ProxyCommand::Trust => (&["proxy", "trust"], TRUST_ALLOWS),
            ProxyCommand::Install => (&["proxy", "install"], TRUST_ALLOWS),
            ProxyCommand::Forward {
                command: ForwardCommand::Install,
            } => (&["proxy", "forward", "install"], FORWARD_ALLOWS),
            ProxyCommand::Forward {
                command: ForwardCommand::Remove,
            } => (&["proxy", "forward", "remove"], UNFORWARD_ALLOWS),
            ProxyCommand::Status
            | ProxyCommand::Start
            | ProxyCommand::Stop
            | ProxyCommand::Check => return Self::Safe,
        };
        Self::Asks {
            words: words.iter().map(|word| (*word).to_owned()).collect(),
            allows,
        }
    }

    /// Returns the caller of the grant that `args` name.
    pub(super) fn grant(args: &GrantArgs) -> Self {
        let mut words = chosen(&[(true, "grant"), (args.all, "--all")]);
        words.extend(args.workspaces.iter().cloned());
        Self::Asks {
            words,
            allows: grant_allows(args.all),
        }
    }
}
