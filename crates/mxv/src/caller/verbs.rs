//! The caller of each verb that can delete something or asks a person to
//! allow something: the words that repeat it, with the flags that the caller
//! gave, and what the command deletes or allows.

use super::consequences::{
    FORWARD_ALLOWS, REPAIR_GOES, TRUST_ALLOWS, UNFORWARD_ALLOWS, disposable_goes, expiry_goes,
    grant_allows, orphans_goes,
};
use super::{Caller, add_age, chosen};
use crate::archive::failure::ARCHIVE_GOES;
use crate::cli::{CleanArgs, RemoveArgs};
use crate::failures::RemoveFlags;
use crate::failures::removal::REMOVED_TOO;
use crate::grants::GrantArgs;
use crate::proxy::{ForwardCommand, ProxyCommand};
use crate::reclaim::{Need, ReclaimArgs};
use crate::repair::RepairArgs;

impl Caller {
    /// Returns the caller of the removal that `args` name.
    pub(super) fn remove(args: &RemoveArgs) -> Self {
        if args.archived {
            let volumes = if args.delete_volumes {
                ", and its docker volumes with the data in them"
            } else {
                ""
            };
            return Self::Deletes {
                words: chosen(&[
                    (true, "remove"),
                    (true, "--archived"),
                    (true, &args.name),
                    (args.delete_volumes, "--delete-volumes"),
                ]),
                goes: format!("{ARCHIVE_GOES}{volumes}"),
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

    /// Returns the caller of the repair that `args` name.
    pub(super) fn repair(args: &RepairArgs) -> Self {
        let Some(name) = &args.name else {
            return Self::Deletes {
                words: chosen(&[
                    (true, "repair"),
                    (true, "--orphans"),
                    (args.delete_aside, "--delete-aside"),
                    (args.delete_volumes, "--delete-volumes"),
                ]),
                goes: orphans_goes(args.delete_aside, args.delete_volumes),
                loses: true,
                always: None,
            };
        };
        let words = chosen(&[(true, "repair"), (true, name)]);
        Self::asked(words, REPAIR_GOES.to_owned(), false)
    }

    /// Returns the caller of the clean that `args` name.
    pub(super) fn clean(args: &CleanArgs) -> Self {
        if args.expire {
            let mut words = chosen(&[(true, "clean"), (true, "--expire")]);
            words.extend(args.names.iter().cloned());
            return Self::Deletes {
                words,
                goes: expiry_goes(),
                loses: true,
                always: None,
            };
        }
        if args.over_limit && !args.disposable {
            return Self::Safe;
        }
        let mut words = chosen(&[
            (true, "clean"),
            (args.all, "--all"),
            (args.over_limit, "--over-limit"),
        ]);
        words.extend(args.names.iter().cloned());
        add_age(&mut words, args.idle, args.disposable);
        let archived = if args.over_limit {
            ""
        } else {
            ", the directory of each merged or idle workspace that it archives, whose work the archive keeps, and the docker volumes of each merged one with the data in them"
        };
        let goes = format!("{}{archived}", disposable_goes(args.disposable));
        Self::asked(words, goes, args.disposable)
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
