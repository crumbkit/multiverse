//! The exact words of a question, a refusal and a revoke that name several
//! repositories, one of them, or a workspace itself. Every reference is made up.

use std::path::PathBuf;
use std::time::Duration;

use crumbkit::Failure as _;
use multiverse::WorkspaceName;

use super::Selected;
use super::revoke::revoke_with;
use super::secret_tests::{SANDBOXED, URL};
use super::tests::Place;
use crate::processes::tests::up_answers;
use crate::question::ending::Screen;
use crate::testing::write;

/// The unit `api`, which runs outside the sandbox.
const OUTSIDE: &str = "[processes.api]\nargv = [\"true\"]\n";

/// The unit `api`, which runs in the sandbox, and the unit `web`, which has one
/// routine permission.
const ROUTINE: &str = "[processes.api]\nargv = [\"true\"]\npermissions = {}\n\n[processes.web]\nargv = [\"true\"]\nstarmap = \"none.toml\"\npermissions = {}\n";

/// The unit `tunnel` of a workspace manifest, which runs in no checkout.
const TUNNEL: &str = "[processes.tunnel]\nargv = [\"true\"]\n";

/// The last line of each question about a revoke.
const AFTER: &str = "Units that run keep running; the next `mxv up` or `mxv restart` asks again, except for routine access, which needs no yes.";

/// Returns the workspace `cart` of `billing`, whose unit runs outside the
/// sandbox, and `shop`, whose unit reads a secret, with `own` as its manifest.
fn cart(own: Option<&str>) -> Place {
    let place = Place::new();
    place.workspace_of(
        "cart",
        &[("billing", "billing", OUTSIDE), ("shop", "shop", ROUTINE)],
    );
    place.secrets("cart", "shop", &[("DATABASE_URL", URL, true)]);
    write(place.file("cart", "billing", "starmap.toml"), "");
    write(place.file("cart", "shop", "none.toml"), "");
    if let Some(own) = own {
        write(place.dir.path().join("mxv/cart/mxv.toml"), own);
    }
    place
}

/// Returns the question that `mxv up` asks in `name`, and the message and the
/// next step of the failure when a person says no.
fn up(place: &Place, name: &str) -> (String, String, String) {
    let store = place.store();
    let workspace = store.read(&name.parse().unwrap()).unwrap().unwrap();
    let (question, failure) = up_answers(place.runs(), store, workspace, false);
    let failure = failure.unwrap();
    let step = format!("{:?}", failure.failure().recovery());
    (question, failure.failure().to_string(), step)
}

/// Returns the message of `mxv up` in `name` without a person, the text of its
/// step, and its fields.
fn refused(place: &Place, name: &str) -> (String, String, String) {
    let store = place.store();
    let workspace = store.read(&name.parse().unwrap()).unwrap().unwrap();
    let failure = crate::processes::tests::up_refused(place.runs(), store, workspace);
    let step = format!("{:?}", failure.recovery());
    (failure.to_string(), step, format!("{:?}", failure.fields()))
}

#[test]
fn a_question_about_several_repositories_names_each_on_its_own() {
    let place = cart(None);

    let (question, no, step) = up(&place, "cart");

    assert_eq!(
        question,
        format!(
            "2 repositories ask for access that leaves their workspaces:\n\n  \"billing\", for cart\n    api would run outside the sandbox, with everything your account can reach\n  \"shop\", for cart\n    api reads DATABASE_URL from \"{URL}\" in 1password\n\n1 routine permission inside the workspaces needs no yes.\nA yes covers every workspace that contains one of these repositories, later\nones too.\nType d for details.\nGrant all of this?"
        )
    );
    assert_eq!(
        no,
        "the answer was not yes, so mxv granted nothing to the repositories \"billing\" (\"/nowhere/billing\") and \"shop\" (\"/nowhere/shop\") and started, stopped and ran nothing"
    );
    assert!(
        step.contains("in every workspace that contains one of those repositories, later ones included, and then starts"),
        "{step}"
    );
}

#[test]
fn a_question_names_only_the_repository_that_is_new() {
    let place = cart(None);
    let (code, _) = place.grant_all(true, "y\n");
    assert_eq!(code, None);
    place.workspace_of(
        "find",
        &[("shop", "shop", SANDBOXED), ("search", "search", OUTSIDE)],
    );
    place.secrets("find", "shop", &[("DATABASE_URL", URL, true)]);
    place.rewrite("find", "shop", ROUTINE);
    write(place.file("find", "shop", "none.toml"), "");

    let (question, no, _) = up(&place, "find");

    assert_eq!(
        question,
        "\"search\" asks for access that leaves its workspace:\n\n  api would run outside the sandbox, with everything your account can reach\n\nA yes covers every workspace that contains \"search\", later ones too.\nType d for details.\nGrant this?"
    );
    assert_eq!(
        no,
        "the answer was not yes, so mxv granted nothing to the repository \"search\" (\"/nowhere/search\") and started, stopped and ran nothing"
    );
}

#[test]
fn a_question_about_the_workspace_itself_says_that_a_yes_covers_it_alone() {
    let place = Place::new();
    let checkouts = [("billing", "billing", ""), ("shop", "shop", "")];
    place.workspace_of("cart", &checkouts);
    write(place.dir.path().join("mxv/cart/mxv.toml"), TUNNEL);

    let (question, _, _) = up(&place, "cart");
    let (message, step, _) = refused(&place, "cart");
    let list = place.listed().to_string();

    assert_eq!(
        question,
        "The workspace \"cart\" asks for access that leaves it:\n\n  tunnel would run outside the sandbox, with everything your account can reach\n\nA yes covers this workspace only. Type d for details.\nGrant this?"
    );
    assert_eq!(
        message,
        "the workspace \"cart\" asks for access that only a person can grant, so mxv started, stopped and ran nothing: tunnel would run outside the sandbox, with everything your account can reach"
    );
    assert!(step.contains("in that workspace only, and then"), "{step}");
    assert!(
        list.contains("\n  the workspace \"cart\"\n    tunnel would "),
        "{list}"
    );
}

#[test]
fn a_question_about_repositories_and_the_workspace_says_what_a_yes_covers_for_each() {
    let place = cart(Some(TUNNEL));
    let (code, _) = place.grant_all(true, "y\n");
    assert_eq!(code, None);
    place.rewrite("cart", "shop", "");
    place.workspace_of(
        "find",
        &[("search", "search", OUTSIDE), ("shop", "shop", "")],
    );
    write(place.dir.path().join("mxv/find/mxv.toml"), TUNNEL);

    let (question, _, _) = up(&place, "find");
    let details = place.listed().showing(super::list::RoutineAs::Details);

    assert_eq!(
        question,
        "1 repository and 1 workspace ask for access that leaves their workspaces:\n\n  \"search\", for find\n    api would run outside the sandbox, with everything your account can reach\n  the workspace \"find\"\n    tunnel would run outside the sandbox, with everything your account can reach\n\nA yes covers every workspace that contains one of these repositories, later\nones too.\nFor a workspace, it covers that workspace only. Type d for details.\nGrant all of this?"
    );
    let details = details.to_string();
    assert!(
        details.contains(
            "Workspace \"find\", for what belongs to no repository\n\nNeeds your yes:\n  tunnel, "
        ),
        "{details}"
    );
    assert!(
        details.contains("Repository \"search\" (\"/nowhere/search\"), workspace find\n"),
        "{details}"
    );
}

#[test]
fn a_refusal_names_each_repository_and_whose_each_thing_is() {
    let place = cart(None);

    let (message, step, fields) = refused(&place, "cart");

    assert_eq!(
        message,
        format!(
            "the repositories \"billing\" (\"/nowhere/billing\") and \"shop\" (\"/nowhere/shop\") ask for access that only a person can grant, so mxv started, stopped and ran nothing: for \"billing\", api would run outside the sandbox, with everything your account can reach; for \"shop\", api reads DATABASE_URL from \"{URL}\" in 1password"
        )
    );
    assert!(
        step.contains(
            "grant the units of the repositories \\\"billing\\\" and \\\"shop\\\" the permissions"
        ),
        "{step}"
    );
    for text in [
        "billing+shop",
        "for \\\"billing\\\", api, nothing granted before, asks to run outside",
        "for \\\"shop\\\", api reads DATABASE_URL from ",
    ] {
        assert!(fields.contains(text), "{text}: {fields}");
    }

    let place = Place::new();
    place.workspace("cart", "shop", OUTSIDE);
    let (message, step, _) = refused(&place, "cart");
    assert_eq!(
        message,
        "the repository \"shop\" (\"/nowhere/shop\") asks for access that only a person can grant, so mxv started, stopped and ran nothing: api would run outside the sandbox, with everything your account can reach"
    );
    assert!(
        step.contains(
            "in every workspace that contains that repository, later ones included, and then"
        ),
        "{step}"
    );
}

#[test]
fn a_hostile_folder_name_stands_escaped_in_each_form() {
    let place = Place::new();
    let hostile = "sh\u{1b}[2J\u{202e}op\"";
    place.workspace_of(
        "cart",
        &[("billing", "billing", OUTSIDE), ("shop", hostile, OUTSIDE)],
    );
    let escaped = "\"sh\\u{1b}[2J\\u{202e}op\\\"\"";

    let (question, no, _) = up(&place, "cart");
    let (message, _, _) = refused(&place, "cart");
    let (code, _) = place.grant_all(true, "y\n");
    assert_eq!(code, None);
    let (revoke, result) = revoked(&place, &["cart"]);

    assert!(
        question.contains(&format!("\n  {escaped}, for cart\n")),
        "{question}"
    );
    assert!(
        message.contains(&format!("for {escaped}, api would run")),
        "{message}"
    );
    assert!(
        revoke.contains(&format!("\n  {escaped}, for cart\n")),
        "{revoke}"
    );
    for text in [&question, &no, &message, &revoke, &result] {
        assert!(text.contains(escaped), "{text}");
        assert!(!text.contains(['\u{1b}', '\u{202e}']), "{text}");
    }
}

/// Revokes the grants of the workspaces `names`, and returns the question and the
/// result.
fn revoked(place: &Place, names: &[&str]) -> (String, String) {
    let mut asked = String::new();
    let names: Vec<WorkspaceName> = names.iter().map(|name| name.parse().unwrap()).collect();
    let confirm = &mut |question: &str| {
        asked = question.to_owned();
        Ok(())
    };
    let list = revoke_with(confirm, &place.runs(), &place.store(), &names).unwrap();
    (asked, list.value().to_string())
}

#[test]
fn a_revoke_says_that_it_covers_every_workspace_of_each_repository() {
    let place = cart(None);
    let (code, _) = place.grant_all(true, "y\n");
    assert_eq!(code, None);
    let (question, result) = revoked(&place, &["cart"]);
    assert_eq!(
        question,
        format!(
            "Revoke what a person granted these 2 repositories?\n  \"billing\", for cart\n  \"shop\", for cart\nThis covers every workspace that contains one of them. {AFTER}\nRevoke them?"
        )
    );
    assert_eq!(
        result,
        "Revoked the permission grant of \"billing\", which held no secret grant.\nRevoked the permission grant and the secret grant of \"shop\"."
    );

    let place = Place::new();
    place.workspace("cart", "shop", OUTSIDE);
    place.workspace("find", "shop", OUTSIDE);
    let (code, _) = place.grant_all(true, "y\n");
    assert_eq!(code, None);
    let (question, result) = revoked(&place, &["cart"]);
    assert_eq!(
        question,
        format!(
            "Revoke what a person granted the repository \"shop\" (\"/nowhere/shop\")?\nThis covers every workspace that contains it, not only cart. {AFTER}\nRevoke it?"
        )
    );
    assert_eq!(
        result,
        "Revoked the permission grant of \"shop\", which held no secret grant."
    );
    assert!(!place.covered("find"));
}

#[test]
fn a_revoke_names_the_workspace_itself_only_when_it_holds_a_grant() {
    let place = cart(Some(TUNNEL));
    let (code, _) = place.grant_all(true, "y\n");
    assert_eq!(code, None);

    let (question, result) = revoked(&place, &["cart"]);

    assert_eq!(
        question,
        format!(
            "Revoke what a person granted these 2 repositories and this workspace?\n  \"billing\", for cart\n  \"shop\", for cart\n  the workspace \"cart\"\nThis covers every workspace that contains one of them. For a workspace, it covers that workspace only. {AFTER}\nRevoke them?"
        )
    );
    assert!(
        result.ends_with(
            "\nRevoked the permission grant of the workspace \"cart\", which held no secret grant."
        ),
        "{result}"
    );
    let (question, result) = revoked(&place, &["cart"]);
    assert_eq!(question, "", "nothing is left to ask about");
    assert_eq!(result.lines().count(), 2, "{result}");
}

/// Returns the result of `mxv revoke` of `names` and the text of the next step,
/// when it fails.
fn revoke_fails(place: &Place, names: &[&str]) -> (String, String) {
    let names: Vec<WorkspaceName> = names.iter().map(|name| name.parse().unwrap()).collect();
    let confirm = &mut |_: &str| Ok(());
    let failure = revoke_with(confirm, &place.runs(), &place.store(), &names).unwrap_err();
    let failure = failure.failure();
    (failure.to_string(), format!("{:?}", failure.recovery()))
}

#[test]
fn a_revoke_beside_a_file_that_cannot_be_opened_goes_on_and_counts_no_repository_as_revoked() {
    let place = Place::new();
    place.workspace("cart", "billing", OUTSIDE);
    place.workspace("find", "shop", OUTSIDE);
    let (code, _) = place.grant_all(true, "y\n");
    assert_eq!(code, None);
    // It may be a file of an earlier version that names both.
    let unopened = place.dir.path().join("phase/grants/x.json");
    std::fs::create_dir(&unopened).unwrap();

    let (message, step) = revoke_fails(&place, &["cart", "find"]);

    assert!(
        message.contains(&format!(
            "the grant file \"{}\" cannot be read",
            unopened.display()
        )),
        "{message}"
    );
    assert!(
        message.ends_with("; mxv removed every grant file of \"billing\", the workspace \"cart\", \"shop\", the workspace \"find\" that it could, but one or more may be left, so their revoke is not finished; repositories whose revoke is finished: none"),
        "{message}"
    );
    assert!(
        step.contains("\"cart\"") && step.contains("\"find\""),
        "{step}"
    );
    assert_eq!(place.grant_files(), std::slice::from_ref(&unopened));
    std::fs::remove_dir(&unopened).unwrap();
    assert!(!place.covered("cart") && !place.covered("find"));
    let (question, _) = revoked(&place, &["cart", "find"]);
    assert_eq!(question, "", "nothing is left to revoke");
}

/// Puts a directory in place of the lock of the grant file of `repository`, and
/// returns its path.
fn block_lock(place: &Place, repository: &str) -> std::path::PathBuf {
    let mut files = place.grant_files();
    files.retain(|path| path.to_string_lossy().contains(&format!("/{repository}-")));
    let lock = files.remove(0).with_extension("lock");
    std::fs::remove_file(&lock).unwrap();
    std::fs::create_dir(&lock).unwrap();
    lock
}

#[test]
fn a_revoke_names_the_repository_that_it_finished_beside_one_whose_file_it_cannot_remove() {
    let place = Place::new();
    place.workspace("cart", "billing", OUTSIDE);
    place.workspace("find", "shop", OUTSIDE);
    let (code, _) = place.grant_all(true, "y\n");
    assert_eq!(code, None);
    let lock = block_lock(&place, "billing");

    let (message, step) = revoke_fails(&place, &["cart", "find"]);

    assert!(message.contains(&lock.display().to_string()), "{message}");
    assert!(
        message.ends_with("; mxv removed every grant file of \"billing\" that it could, but one or more may be left, so their revoke is not finished; repositories whose revoke is finished: \"shop\""),
        "{message}"
    );
    assert!(!step.contains("approval"), "a lock holds none: {step}");
    assert!(place.covered("cart"));
    assert!(!place.covered("find"));
}

#[test]
fn a_revoke_names_the_file_of_each_repository_that_failed() {
    let place = Place::new();
    place.workspace("cart", "billing", OUTSIDE);
    place.workspace("find", "shop", OUTSIDE);
    let (code, _) = place.grant_all(true, "y\n");
    assert_eq!(code, None);
    let locks = [block_lock(&place, "billing"), block_lock(&place, "shop")];

    let (message, _) = revoke_fails(&place, &["cart", "find"]);

    for lock in locks {
        assert!(message.contains(&lock.display().to_string()), "{message}");
    }
}

#[test]
fn a_revoke_names_each_file_that_cannot_be_opened_once() {
    let place = Place::new();
    place.workspace("cart", "billing", OUTSIDE);
    place.workspace("find", "shop", OUTSIDE);
    let (code, _) = place.grant_all(true, "y\n");
    assert_eq!(code, None);
    let unopened =
        ["x.json", "y.json"].map(|name| place.dir.path().join("phase/grants").join(name));
    for path in &unopened {
        std::fs::create_dir(path).unwrap();
    }

    let (message, _) = revoke_fails(&place, &["cart", "find"]);

    for path in &unopened {
        let named = format!("the grant file \"{}\" cannot be read", path.display());
        assert_eq!(message.matches(&named).count(), 1, "{message}");
    }
}

/// Returns what `mxv grant --all` prints after a yes.
fn granted(place: &Place) -> String {
    let list = super::grant_with(
        &mut |_| true,
        Screen::TESTED,
        &mut Vec::new(),
        true,
        &place.runs(),
        &place.store(),
        &Selected::All,
    );
    list.map_err(|error| error.failure().to_string())
        .unwrap()
        .value()
        .to_string()
}

#[test]
fn after_a_yes_mxv_says_that_it_does_not_ask_about_this_access_again() {
    let after = "mxv does not ask about this access again.";
    let one = Place::new();
    one.workspace("cart", "shop", OUTSIDE);
    assert_eq!(granted(&one), format!("Granted 1 repository. {after}"));

    let own = Place::new();
    own.workspace_of("cart", &[("billing", "billing", ""), ("shop", "shop", "")]);
    write(own.dir.path().join("mxv/cart/mxv.toml"), TUNNEL);
    assert_eq!(granted(&own), format!("Granted 1 workspace. {after}"));

    let several = cart(Some(TUNNEL));
    assert_eq!(
        granted(&several),
        format!("Granted 2 repositories and 1 workspace. {after}")
    );
}

#[test]
fn a_secret_file_that_cannot_be_read_stops_only_the_secrets_of_its_repository() {
    let place = Place::new();
    let secret = [("DATABASE_URL", URL, true)];
    place.workspace("find", "shop", SANDBOXED);
    place.secrets("find", "shop", &secret);
    let (code, _) = place.grant_all(true, "y\n");
    assert_eq!(code, None);
    let damaged = place.secret_files().remove(0);
    write(&damaged, "{");
    let checkouts = ["billing", "shop"].map(|name| (name, name, SANDBOXED));
    place.workspace_of("cart", &checkouts);
    place.secrets("cart", "billing", &secret);
    place.secrets("cart", "shop", &secret);

    let (question, _, _) = up(&place, "cart");
    let list = place.listed().to_string();

    let reads = format!("api reads DATABASE_URL from \"{URL}\" in 1password");
    for text in [&question, &list] {
        assert_eq!(text.matches(&reads).count(), 1, "{text}");
        assert!(text.contains("\"billing\""), "{text}");
    }
    assert!(!question.contains("\"shop\""), "{question}");
    // An unreadable file counts as no approval, and the list says so.
    let skipped = format!(
        "Skipped the secrets of \"shop\" in cart: phase failed with phase::grants::unreadable: the grant file \"{}\"",
        damaged.display()
    );
    assert!(list.contains(&skipped), "{list}");
    let (code, _) = place.grant_all(true, "y\n");
    assert_eq!(code, None);
    assert_eq!(damaged.metadata().unwrap().len(), 1, "nothing wrote it");
    let list = place.listed().to_string();
    assert!(list.contains(&skipped), "{list}");
    assert!(
        list.ends_with("\nNo repository waits among the tasks and units that mxv could check. It left out the secrets of 1 repository, which the lines above name."),
        "{list}"
    );
}

#[test]
fn one_workspace_that_waits_on_two_repositories_counts_once_in_the_list() {
    let list = cart(None).listed().to_string();

    assert!(
        list.starts_with("2 repositories wait for a person's grant (1 workspace):\n\n  \"billing\", workspace cart\n"),
        "{list}"
    );
}

#[test]
fn a_busy_second_repository_is_named_as_left_by_up_and_by_mxv_grant() {
    let place = cart(None);
    let (code, _) = place.grant_all(true, "y\n");
    assert_eq!(code, None);
    let (_, _) = revoked(&place, &["cart"]);
    let held = place.hold_lock("shop-", ".secrets.json.lock");
    let runs = place.runs().with_lock_wait(Duration::from_millis(20));
    let store = place.store();
    let workspace = store.read(&"cart".parse().unwrap()).unwrap().unwrap();

    let (_, failure) = up_answers(runs.clone(), store, workspace, true);

    let message = failure.unwrap().failure().to_string();
    assert!(
        message.ends_with(
            "; mxv granted \"billing\", the permissions of \"shop\" and did not finish granting the secrets of \"shop\""
        ),
        "{message}"
    );
    drop(held);
    let (_, _) = revoked(&place, &["cart"]);
    let held = place.hold_lock("shop-", ".secrets.json.lock");
    let busy = super::grant_with(
        &mut |_| true,
        Screen::TESTED,
        &mut Vec::new(),
        true,
        &runs,
        &place.store(),
        &Selected::All,
    );
    let message = busy.err().unwrap().failure().to_string();
    assert!(
        message.ends_with("so mxv granted \"billing\", the permissions of \"shop\" and not the secrets of \"shop\""),
        "{message}"
    );
    drop(held);
}

impl Place {
    /// Holds the lock of the grant directory whose name starts with `start` and
    /// ends with `end`, and returns the open file.
    #[expect(
        clippy::disallowed_methods,
        reason = "the test holds the lock that another mxv would hold"
    )]
    fn hold_lock(&self, start: &str, end: &str) -> std::fs::File {
        let grants = self.dir.path().join("phase/grants");
        let entries = std::fs::read_dir(grants).unwrap();
        let mut files = entries.map(|entry| entry.unwrap().path());
        let lock: PathBuf = files
            .find(|path| {
                let name = path.file_name().unwrap().to_string_lossy();
                name.starts_with(start) && name.ends_with(end)
            })
            .unwrap();
        let held = std::fs::OpenOptions::new().append(true).open(lock).unwrap();
        held.lock().unwrap();
        held
    }
}
