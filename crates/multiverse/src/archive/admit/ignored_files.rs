//! Finding the ignored files of a checkout that an archive keeps, and the
//! files that it leaves out.

use std::fs;
use std::io;
use std::os::unix::fs::FileTypeExt as _;
use std::path::Path;

use super::reads::Standing;
use crate::archive::admit::{FileStatus, Uncommitted, Unkeepable, UnkeptKind};
use crate::archive::ignored::IgnoredSource;
use crate::backend::{Backend, Changes, Concealed, LargeFile};
use crate::error::Error;
use crate::printable::in_quotes;
use crate::store;
use crate::workspaces::{CheckoutRemoval, Removal, Workspaces};

/// Returns the items of `listed`, each `<folder>: <item>`, whose folder is
/// `folder`, without the folder.
pub(super) fn of_folder<'a>(
    listed: &'a [String],
    folder: &'a str,
) -> impl Iterator<Item = &'a str> {
    listed.iter().filter_map(move |item| {
        item.strip_prefix(folder)
            .and_then(|rest| rest.strip_prefix(": "))
    })
}

/// One entry below an ignored path, by its path relative to the checkout.
enum Found {
    /// A file of so many bytes, or a link with 0, that the archive keeps.
    Kept(String, u64),
    /// A file of so many bytes, over the limit.
    TooLarge(String, u64),
    /// Neither a file, a link nor a directory, such as a device.
    Other(String),
}

/// Calls `visit` with each file and link at or below `relative` in the
/// checkout at `checkout`, without following links, a directory's entries
/// in name order. A file over `max_file` bytes is too large. A socket and a
/// named pipe hold no work, so `visit` never sees one.
fn walk_ignored(
    checkout: &Path,
    relative: &str,
    max_file: u64,
    visit: &mut dyn FnMut(Found),
) -> Result<(), Error> {
    let on_disk = checkout.join(relative);
    let unreadable = |source| Error::StateUnreadable {
        path: on_disk.clone(),
        source,
    };
    let metadata = fs::symlink_metadata(&on_disk).map_err(unreadable)?;
    let kind = metadata.file_type();
    if kind.is_symlink() {
        visit(Found::Kept(relative.to_owned(), 0));
    } else if kind.is_file() {
        let bytes = metadata.len();
        if bytes > max_file {
            visit(Found::TooLarge(relative.to_owned(), bytes));
        } else {
            visit(Found::Kept(relative.to_owned(), bytes));
        }
    } else if kind.is_dir() {
        let mut names = Vec::new();
        for entry in store::read_dir(&on_disk).map_err(unreadable)? {
            names.push(entry.map_err(unreadable)?.file_name());
        }
        names.sort();
        for name in names {
            let Some(name) = name.to_str() else {
                return Err(unreadable(io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!(
                        "the name {name} is not UTF-8",
                        name = in_quotes(&name.to_string_lossy())
                    ),
                )));
            };
            walk_ignored(checkout, &format!("{relative}/{name}"), max_file, visit)?;
        }
    } else if !kind.is_socket() && !kind.is_fifo() {
        visit(Found::Other(relative.to_owned()));
    }
    Ok(())
}

impl<B: Backend> Workspaces<B> {
    /// Returns what the plan says about the files of the checkout that
    /// `planned` retires:
    ///
    /// - Each ignored file and link outside the disposable set, which the
    ///   archive keeps.
    /// - What an archive cannot keep: an ignored path that holds a repository
    ///   or is neither a file, a link nor a directory, the commits of a repository
    ///   that git does not track, an ignored file over
    ///   `max_file` bytes, what `concealed` found, and each file of `large`,
    ///   the files of the uncommitted work over `max_file` bytes.
    /// - The uncommitted changes that the archive keeps, without the ignored
    ///   files and the nested repositories.
    ///
    /// When the ignored files cannot be read and `large` is a failure too, it
    /// returns the failure of the ignored files.
    pub(super) fn scan_checkout(
        &self,
        removal: &Removal,
        planned: &CheckoutRemoval,
        concealed: &Concealed,
        max_file: u64,
        large: Result<Vec<LargeFile>, Error>,
    ) -> Result<Standing, Error> {
        let mut unkeepable = Unkeepable::default();
        let mut ignored = Vec::new();
        let folder = planned.checkout.name.as_str();
        let path = &planned.checkout.path;
        for item in of_folder(&removal.ignored, folder) {
            if crate::disk::keep_reason(path, item).is_some() {
                unkeepable.push(
                    folder,
                    path,
                    UnkeptKind::Ignored {
                        path: item.to_owned(),
                    },
                );
                continue;
            }
            walk_ignored(
                path,
                item.trim_end_matches('/'),
                max_file,
                &mut |found| match found {
                    Found::Kept(relative, bytes) => {
                        ignored.push(IgnoredSource::new(folder.to_owned(), relative, bytes));
                    }
                    Found::TooLarge(relative, bytes) => unkeepable.push(
                        folder,
                        path,
                        UnkeptKind::TooLarge {
                            path: relative,
                            bytes,
                            most: max_file,
                            status: FileStatus::Ignored,
                        },
                    ),
                    Found::Other(relative) => {
                        unkeepable.push(folder, path, UnkeptKind::Ignored { path: relative })
                    }
                },
            )?;
        }
        unkeepable.add_concealed(folder, path, concealed);
        let status = Changes {
            changed: of_folder(&removal.discarded, folder)
                .map(str::to_owned)
                .collect(),
            ignored: of_folder(&removal.ignored, folder)
                .chain(of_folder(&removal.disposable, folder))
                .map(str::to_owned)
                .collect(),
            ..Changes::default()
        };
        let (set, _) = self.disposable_set(&removal.workspace, &planned.checkout);
        let repositories = self.untracked_repositories(
            &removal.workspace,
            &planned.checkout,
            &status,
            &set,
            concealed,
        )?;
        unkeepable.add_repositories(folder, path, &repositories);
        let mut left_out = Vec::new();
        for large in large? {
            left_out.push(large.path.clone());
            unkeepable.push(
                folder,
                path,
                UnkeptKind::TooLarge {
                    path: large.path,
                    bytes: large.bytes,
                    most: max_file,
                    status: if large.untracked {
                        FileStatus::Untracked
                    } else {
                        FileStatus::Tracked
                    },
                },
            );
        }
        let ignored_items: Vec<&str> = of_folder(&removal.ignored, folder).collect();
        let nested: Vec<String> = concealed
            .nested
            .iter()
            .map(|path| format!("?? {path}"))
            .collect();
        let uncommitted = Uncommitted {
            folder: folder.to_owned(),
            changes: of_folder(&removal.discarded, folder)
                .filter(|item| {
                    !ignored_items.contains(item)
                        && !nested.iter().any(|n| n == item)
                        && !left_out
                            .iter()
                            .any(|large| item.get(3..) == Some(large.as_str()))
                })
                .map(str::to_owned)
                .collect(),
            left_out,
        };
        Ok(Standing {
            uncommitted,
            ignored,
            unkeepable,
            not_restored: None,
        })
    }
}
