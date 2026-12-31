use std::path::PathBuf;

use multiverse::Workspace;

use super::*;

/// Returns the row of the workspace `name` in `folder`.
fn row(folder: &str, name: &str) -> WorkspaceRow {
    WorkspaceRow::from(&Workspace::new(
        name.parse().unwrap(),
        PathBuf::from(folder).join(name),
        Vec::new(),
    ))
}

/// Returns the paths of `rows`.
fn paths(rows: &[WorkspaceRow]) -> Vec<&str> {
    rows.iter().map(|row| row.path.as_str()).collect()
}

fn words(line: &str) -> Vec<OsString> {
    line.split(' ').map(OsString::from).collect()
}

#[test]
fn only_a_view_flag_takes_the_default_text_away() {
    for line in ["mxv list", "mxv ls --limit 5", "mxv list --sizes --all"] {
        assert!(default_rows(&words(line)).is_some(), "{line}");
    }
    for line in [
        "mxv list --json",
        "mxv --long list",
        "mxv list --fields name",
        "mxv list --fields=name",
        "mxv list --json --full",
    ] {
        assert_eq!(default_rows(&words(line)), None, "{line}");
    }
}

#[test]
fn a_page_flag_prints_every_row_of_the_page() {
    assert_eq!(default_rows(&words("mxv list --sizes")), Some(TEXT_ROWS));
    for line in ["mxv list --all", "mxv ls --limit 25", "mxv list --limit=25"] {
        assert_eq!(default_rows(&words(line)), Some(usize::MAX), "{line}");
    }
}

#[test]
fn the_text_of_crumbkit_prints_as_many_rows_as_mxv_reads() {
    let command = <crate::cli::ListArgs as clap::Args>::augment_args(clap::Command::new("list"));
    let limit = command
        .get_arguments()
        .find(|argument| argument.get_id() == "limit")
        .unwrap();

    let help = limit.get_help().unwrap().to_string();

    assert!(
        help.ends_with(&format!("text prints at most {TEXT_ROWS}")),
        "{help}"
    );
}

#[test]
fn the_sentence_names_the_folder_of_the_most_workspaces() {
    let mut rows = vec![row("/old", "a"), row("/new", "b"), row("/new", "c")];

    let sentence = named_once(&mut rows, 3);

    assert_eq!(
        sentence,
        "Each workspace with no PATH below is at /new/<NAME>."
    );
    assert_eq!(paths(&rows), ["/old/a", "", ""]);
}

#[test]
fn the_sentence_names_the_first_of_two_folders_with_as_many_workspaces() {
    let mut rows = vec![row("/one", "a"), row("/two", "b")];

    assert_eq!(
        named_once(&mut rows, 2),
        "Each workspace with no PATH below is at /one/<NAME>."
    );
}

#[test]
fn a_folder_with_a_line_break_stays_on_the_line_of_the_sentence() {
    let mut rows = vec![row("/my work", "a")];
    assert_eq!(
        named_once(&mut rows, 1),
        "Each workspace is at /my work/<NAME>."
    );

    let mut rows = vec![row("/a\nerror: b", "a")];
    assert_eq!(
        named_once(&mut rows, 1),
        "Each workspace is at \"/a\\u{a}error: b/<NAME>\"."
    );
}

#[test]
fn a_directory_with_another_name_keeps_its_path_and_gives_no_sentence() {
    let mut other = row("/work", "a");
    "/work/b".clone_into(&mut other.path);
    let mut rows = vec![other];

    assert_eq!(named_once(&mut rows, 1), "");
    assert_eq!(paths(&rows), ["/work/b"]);
}

#[test]
fn a_workspace_that_the_text_leaves_out_changes_only_which_ones_the_sentence_speaks_of() {
    let mut elsewhere = row("/old", "b");
    "fix".clone_into(&mut elsewhere.branch);
    let mut rows = vec![row("/new", "a"), elsewhere];

    assert_eq!(
        named_once(&mut rows, 1),
        "Each workspace below is at /new/<NAME>."
    );
    assert_eq!(rows[0].branch, "");
    assert_eq!(rows[1].branch, "fix");
}

#[test]
fn one_branch_with_another_name_keeps_every_branch() {
    let mut other = row("/new", "b");
    "fix".clone_into(&mut other.branch);
    let mut rows = vec![row("/new", "a"), other];

    named_once(&mut rows, 2);

    assert_eq!([&*rows[0].branch, &*rows[1].branch], ["a", "fix"]);
}
