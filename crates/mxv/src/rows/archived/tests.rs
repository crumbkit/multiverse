use super::DeletedBranchRow;

#[test]
fn a_branch_that_the_deletion_of_an_archive_deletes_prints_escaped_and_stays_raw_in_json() {
    let row = DeletedBranchRow {
        repository: "/nowhere/re\u{202e}verse\u{1b}[2K".to_owned(),
        branch: "co\u{200b}py".to_owned(),
        unmerged_commits: Some(0),
    };

    assert_eq!(
        row.to_string(),
        "the branch \"co\\u{200b}py\" of \"/nowhere/re\\u{202e}verse\\u{1b}[2K\""
    );
    let json = serde_json::to_value(&row).unwrap();
    assert_eq!(json["branch"], "co\u{200b}py");
}
