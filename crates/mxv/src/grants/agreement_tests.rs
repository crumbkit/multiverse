//! Tests that the lines, the last lines and the failures of a question agree
//! with each other and with what a yes writes. Every reference is made up.

#![expect(
    clippy::disallowed_methods,
    reason = "the tests read the files that the code under test writes"
)]

use std::fs;
use std::path::PathBuf;

use multiverse::Error;

use super::list::RoutineAs;
use super::secret_tests::{SANDBOXED, URL, spec, two_sets};
use super::tests::{Place, UNSANDBOXED};
use super::waits::Approval;
use super::{Selected, batch_question, grant_with};
use crate::failures::MxvFailure;
use crate::question::ending::Screen;
use crate::run_failures::Unfinished;
use crate::testing::write;

#[test]
fn a_secret_that_only_the_later_set_requires_has_a_line_of_its_own_and_counts() {
    let place = two_sets(
        &[("DATABASE_URL", URL, false)],
        &[("DATABASE_URL", URL, true)],
    );

    let list = place.listed().to_string();
    let prompt = batch_question(Screen::TESTED, &place.waiting()).text;

    for text in [&list, &prompt] {
        let lines: Vec<&str> = text.lines().filter(|line| line.contains(URL)).collect();
        assert_eq!(lines.len(), 2, "{text}");
        assert!(!text.contains("listed above for"), "{text}");
    }
    let details = place.listed().showing(RoutineAs::Details).to_string();
    let says: Vec<&str> = details
        .lines()
        .filter(|line| line.contains(" says"))
        .collect();
    assert_eq!(says.len(), 2, "{details}");
    assert!(says[0].ends_with("; it starts without it"), "{details}");
    assert!(says[1].ends_with("\" says"), "{details}");
}

#[test]
fn each_secret_of_a_unit_outside_the_sandbox_says_so_when_the_last_lines_leave_the_unit_out() {
    let place = Place::new();
    let units: Vec<String> = (0..11).map(|index| format!("unit-{index}")).collect();
    let mut manifest = SANDBOXED.to_owned();
    for unit in &units {
        manifest.push_str(&format!(
            "[processes.{unit}]\nargv = [\"true\"]\nstarmap = \"{unit}.toml\"\n"
        ));
    }
    place.workspace("cart", "shop", &manifest);
    place.secrets("cart", "shop", &[("DATABASE_URL", URL, true)]);
    for unit in &units {
        write(place.file("cart", "shop", &format!("{unit}.toml")), "");
    }
    place.grant_permissions();
    for unit in &units {
        let reference = format!("op://acme-staging/shop/{unit}");
        write(
            place.file("cart", "shop", &format!("{unit}.toml")),
            spec(&[("KEY", &reference, true)]),
        );
    }

    let prompt = batch_question(Screen::TESTED, &place.waiting()).text;
    let list = place.listed();

    // The question is longer than the screen, so the details stand above its end.
    let (above, end) = prompt.split_once(". In short:\n").unwrap();
    let end = end.replace("\n  ", " ");
    assert!(
        end.starts_with("  11 of 12 units run outside the sandbox: unit-"),
        "{end}"
    );
    assert!(
        end.contains(" and 6 more, which the list above names a yes lets mxv read 12 secrets\n"),
        "{end}"
    );
    let text = list.to_string();
    for unit in &units {
        let line = format!("    {unit}, outside the sandbox, reads KEY from ");
        assert!(text.contains(&line), "{line}: {text}");
        let heading = format!(
            "\n  {unit}, outside the sandbox, more than it was granted:\n    read KEY from "
        );
        assert!(above.contains(&heading), "{heading}: {above}");
    }
    assert!(text.contains("    api reads DATABASE_URL from "), "{text}");
    assert!(
        above.contains("\n  api, more than it was granted:\n    read DATABASE_URL from "),
        "{above}"
    );
    let rows = serde_json::to_value(&list).unwrap();
    for row in rows["repositories"][0]["secrets"].as_array().unwrap() {
        assert_eq!(row["outside_sandbox"], row["unit"] != "api", "{row}");
    }
}

#[test]
fn the_line_of_secrets_listed_above_names_their_units_and_marks_those_outside_the_sandbox() {
    let shop =
        format!("{SANDBOXED}\n[processes.worker]\nargv = [\"true\"]\nstarmap = \"worker.toml\"\n");
    let place = Place::new();
    for (name, second) in [("cart", "billing"), ("find", "search")] {
        let checkouts = [("shop", "shop", &*shop), (second, second, UNSANDBOXED)];
        place.workspace_of(name, &checkouts);
        let key = "op://acme-staging/shop/key";
        let secrets = [("API_KEY", key, true), ("DATABASE_URL", URL, true)];
        place.secrets(name, "shop", &secrets);
        write(place.file(name, "shop", "worker.toml"), spec(&secrets[..1]));
    }

    let list = place.listed().to_string();
    let tall = Screen::of(Some((80, 60)));
    let prompt = batch_question(tall, &place.waiting()).text;

    for text in [list, prompt] {
        assert!(
            text.contains("    and the 3 secrets listed above for \"billing+shop\": 2 for shop-api; 1 for shop-worker, outside the sandbox\n"),
            "{text}"
        );
    }
}

/// The unit `jobs`, which reads the secrets of `jobs.toml`.
pub(super) const JOBS: &str =
    "[processes.jobs]\nargv = [\"true\"]\npermissions = {}\nstarmap = \"jobs.toml\"\n";

/// Returns the place with two workspaces of `billing` and `shop`. In
/// `checkout` the checkout of `shop` declares the unit `shop-api` inside the
/// sandbox, and in `own` the workspace's own manifest declares one outside it.
/// The unit `billing-jobs` of both reads the secrets of `jobs.toml`.
pub(super) fn one_name_from_two_files_in(checkout: &str, own: &str) -> Place {
    let place = Place::new();
    let billing = ("billing", "billing", JOBS);
    for (name, shop) in [(checkout, SANDBOXED), (own, "")] {
        place.workspace_of(name, &[billing, ("shop", "shop", shop)]);
        write(place.file(name, "billing", "jobs.toml"), "");
    }
    write(
        place.dir.path().join(format!("mxv/{own}/mxv.toml")),
        "[processes.shop-api]\nargv = [\"true\"]\ncwd = \"shop\"\n",
    );
    place
}

/// Returns [`one_name_from_two_files_in`] with the checkout's unit in `cart`
/// and the workspace's own in `cart2`.
fn one_name_from_two_files() -> Place {
    one_name_from_two_files_in("cart", "cart2")
}

#[test]
fn the_question_leaves_out_a_unit_outside_the_sandbox_whose_permissions_the_ask_lacks() {
    let place = one_name_from_two_files();

    let prompt = batch_question(Screen::TESTED, &place.waiting()).text;

    assert!(
        prompt.contains("  shop-api writes \"target\", "),
        "{prompt}"
    );
    assert!(!prompt.contains("outside the sandbox"), "{prompt}");
}

#[test]
fn two_units_of_one_name_each_have_their_own_mark_in_both_orders_of_the_workspaces() {
    for (checkout, own) in [("cart", "cart2"), ("cart2", "cart")] {
        let place = one_name_from_two_files_in(checkout, own);
        for name in ["cart", "cart2"] {
            place.secrets(name, "shop", &[("DATABASE_URL", URL, true)]);
        }

        let prompt = batch_question(Screen::TESTED, &place.waiting()).text;
        let list = place.listed();

        let details = batch_question(Screen::TESTED, &place.waiting());
        let details = details.detailed.unwrap();
        for unit in ["shop-api", "shop-api, outside the sandbox,"] {
            let line = format!("  {unit} reads DATABASE_URL from \"{URL}\" in 1password\n");
            for text in [&prompt, &list.to_string()] {
                assert_eq!(text.matches(&line).count(), 1, "{line}: {text}");
            }
        }
        for name in [checkout, own] {
            let file = place.file(name, "shop", "starmap.toml");
            let line = format!("      \"{}\" says\n", file.display());
            assert_eq!(details.matches(&line).count(), 1, "{line}: {details}");
        }
        // The yes lets the unit leave the sandbox only when its request stands
        // first, because the merge drops the second one.
        assert_eq!(
            prompt.contains("  shop-api would run outside the sandbox, "),
            own == "cart",
            "{checkout}: {prompt}"
        );
        let rows = serde_json::to_value(&list).unwrap();
        for row in rows["repositories"][0]["secrets"].as_array().unwrap() {
            let outside = row["file"].as_str().unwrap().contains(&format!("/{own}/"));
            assert_eq!(row["outside_sandbox"], outside, "{row}");
        }
    }
}

/// The reference of the secret that `billing-jobs` reads in every workspace.
pub(super) const JOB: &str = "op://acme-staging/shop/job";

/// Returns the first input: `billing-jobs` reads JOB_KEY in both workspaces,
/// and each of the two units `shop-api` reads an API_KEY of its own.
pub(super) fn a_secret_in_two_asks() -> Place {
    let place = one_name_from_two_files();
    for (name, key) in [
        ("cart", "op://acme-staging/shop/one"),
        ("cart2", "op://acme-staging/shop/two"),
    ] {
        write(
            place.file(name, "billing", "jobs.toml"),
            spec(&[("JOB_KEY", JOB, true)]),
        );
        place.secrets(name, "shop", &[("API_KEY", key, true)]);
    }
    place
}

/// One entry of a secret grant file: its unit, its variable, its reference and
/// whether the workspace's own manifest declares the unit.
type Entry = (String, String, String, bool);

/// Returns the entries of the secret grant files on disk whose repositories
/// are `count` in number.
fn on_disk(place: &Place, count: usize) -> Vec<Entry> {
    let mut entries = Vec::new();
    for file in place.secret_files() {
        let text = fs::read_to_string(file).unwrap();
        let grant: serde_json::Value = serde_json::from_str(&text).unwrap();
        if grant["paths"].as_array().unwrap().len() != count {
            continue;
        }
        for (unit, reads) in grant["apps"].as_object().unwrap() {
            for read in reads.as_array().unwrap() {
                let text = |field: &str| read[field].as_str().unwrap().to_owned();
                entries.push((
                    unit.clone(),
                    text("variable"),
                    text("reference"),
                    read["from"] == "workspace",
                ));
            }
        }
    }
    entries.sort();
    entries
}

/// Writes the approvals of the repositories `name`, as a yes does, and fails
/// the third write, which is the second secret grant. Returns the message.
fn stopped_at_the_second_secret_grant(place: &Place, name: &str) -> String {
    let waiting = place.waiting();
    let waits = waiting.repositories.iter();
    let mut waits = waits.filter(|waits| waits.repository() == name);
    let (runs, mut writes) = (place.runs(), 0);
    let stopped = waits.next().unwrap().grant_with(&mut |approval| {
        writes += 1;
        match approval {
            _ if writes == 3 => Err(Error::GrantsBusy {
                path: PathBuf::from("/nowhere/lock"),
            }),
            Approval::Permissions(ask) => runs.grant(ask),
            Approval::Secrets(ask) => runs.grant_secrets(ask),
        }
    });
    let stopped = stopped.unwrap_err();
    let failure = Unfinished {
        error: MxvFailure::from(stopped.error),
        granted: Vec::new(),
        left: vec![name.to_owned()],
        first: *stopped.first,
    };
    failure.to_string()
}

#[test]
fn a_secret_that_two_asks_hold_is_printed_counted_and_written_once() {
    let place = a_secret_in_two_asks();
    // A third workspace asks for what both hold, and for one secret more.
    place.workspace_of(
        "cart3",
        &[("billing", "billing", JOBS), ("shop", "shop", "")],
    );
    let own = place.dir.path().join("mxv/cart2/mxv.toml");
    let own = fs::read_to_string(own).unwrap();
    write(place.dir.path().join("mxv/cart3/mxv.toml"), own);
    let more = "op://acme-staging/shop/more";
    write(
        place.file("cart3", "billing", "jobs.toml"),
        spec(&[("JOB_KEY", JOB, false), ("MORE_KEY", more, true)]),
    );
    let two = "op://acme-staging/shop/two";
    place.secrets("cart3", "shop", &[("API_KEY", two, true)]);

    let (code, prompt) = place.grant_all(true, "y\n");

    assert_eq!(code, None, "{prompt}");
    let lines: Vec<&str> = prompt
        .lines()
        .filter(|line| line.contains("op://"))
        .collect();
    let written = on_disk(&place, 2);
    assert_eq!(lines.len(), 4, "{prompt}");
    assert_eq!(written.len(), 4, "{written:?}");
    assert!(!prompt.contains("starts without it"), "{prompt}");
    for (unit, variable, reference, outside) in &written {
        let mark = if *outside {
            ", outside the sandbox,"
        } else {
            ""
        };
        let start = format!("  {unit}{mark} reads {variable} from \"{reference}\" in ");
        let count = lines.iter().filter(|line| line.starts_with(&start)).count();
        assert_eq!(count, 1, "{start}: {prompt}");
    }
    assert!(
        place
            .waiting()
            .repositories
            .iter()
            .all(|waits| waits.secrets().next().is_none())
    );
}

#[test]
fn two_units_of_one_name_and_variable_outside_the_sandbox_are_told_apart_by_their_files() {
    let place = a_secret_in_two_asks();
    write(
        place.file("cart", "shop", "mxv.toml"),
        "[processes.api]\nargv = [\"true\"]\n",
    );

    let message = stopped_at_the_second_secret_grant(&place, "billing+shop");

    let words = |name: &str| {
        let file = place.file(name, "shop", "starmap.toml");
        format!(
            "shop-api, outside the sandbox, reads API_KEY, as \"{}\" says",
            file.display()
        )
    };
    let (granted, left) = message.split_once(" and did not finish granting ").unwrap();
    assert!(granted.contains(&words("cart")), "{message}");
    assert!(left.contains(&words("cart2")), "{message}");
}

#[test]
fn a_second_secret_grant_that_fails_names_the_secrets_granted_and_left() {
    let place = a_secret_in_two_asks();

    let message = stopped_at_the_second_secret_grant(&place, "billing+shop");

    assert!(
        message.ends_with("; mxv granted the permissions of \"billing+shop\", 2 secrets of \"billing+shop\" (billing-jobs reads JOB_KEY; shop-api reads API_KEY) and did not finish granting 1 secret of \"billing+shop\" (shop-api, outside the sandbox, reads API_KEY)"),
        "{message}"
    );
    assert!(!message.contains("op://"), "{message}");
    let written = on_disk(&place, 2);
    let names: Vec<(&str, bool)> = written
        .iter()
        .map(|(unit, _, _, outside)| (unit.as_str(), *outside))
        .collect();
    assert_eq!(names, [("billing-jobs", false), ("shop-api", false)]);
}

#[test]
fn the_names_are_right_when_the_question_shows_the_granted_secrets_as_listed_above() {
    let place = a_secret_in_two_asks();
    // The secrets of cart stand first under these three repositories.
    place.workspace_of(
        "check",
        &[
            ("audit", "audit", ""),
            ("billing", "billing", JOBS),
            ("shop", "shop", SANDBOXED),
        ],
    );
    write(
        place.file("check", "billing", "jobs.toml"),
        spec(&[("JOB_KEY", JOB, true)]),
    );
    let key = "op://acme-staging/shop/one";
    place.secrets("check", "shop", &[("API_KEY", key, true)]);
    let prompt = batch_question(Screen::TESTED, &place.waiting()).text;
    assert!(
        prompt.contains("and the 2 secrets listed above for \"audit+billing+shop\": 1 for billing-jobs; 1 for shop-api\n"),
        "{prompt}"
    );

    let message = stopped_at_the_second_secret_grant(&place, "billing+shop");

    assert!(
        message.contains("(billing-jobs reads JOB_KEY; shop-api reads API_KEY) and did not finish granting 1 secret of \"billing+shop\" (shop-api, outside the sandbox, reads API_KEY)"),
        "{message}"
    );
    let written = on_disk(&place, 2);
    assert_eq!(written.len(), 2, "{written:?}");
    assert!(written.iter().all(|(_, _, _, outside)| !outside));
}

#[test]
fn the_names_are_right_when_the_question_moves_a_granted_secret_to_its_end() {
    let place = Place::new();
    let shop = format!(
        "{SANDBOXED}\n[processes.jobs]\nargv = [\"true\"]\npermissions = {{}}\nstarmap = \"jobs.toml\"\n"
    );
    for (name, second, shop) in [
        ("a", "billing", SANDBOXED),
        ("b", "search", &shop),
        ("c", "search", ""),
    ] {
        place.workspace_of(name, &[(second, second, ""), ("shop", "shop", shop)]);
        place.secrets(name, "shop", &[("DATABASE_URL", URL, true)]);
        write(
            place.file(name, "shop", "jobs.toml"),
            spec(&[("JOB", JOB, true)]),
        );
    }
    write(
        place.dir.path().join("mxv/c/mxv.toml"),
        "[processes.shop-api]\nargv = [\"true\"]\ncwd = \"shop\"\n",
    );

    let message = stopped_at_the_second_secret_grant(&place, "search+shop");

    assert!(
        message.contains("(shop-api reads DATABASE_URL; shop-jobs reads JOB) and did not finish granting 1 secret of \"search+shop\" (shop-api, outside the sandbox, reads DATABASE_URL)"),
        "{message}"
    );
    let written = on_disk(&place, 2);
    let units: Vec<(&str, bool)> = written
        .iter()
        .map(|(unit, _, _, outside)| (unit.as_str(), *outside))
        .collect();
    assert_eq!(units, [("shop-api", false), ("shop-jobs", false)]);
}

#[test]
fn a_grant_file_that_cannot_be_written_names_what_was_granted_before_it() {
    let place = Place::new();
    place.workspace("mail", "mail", UNSANDBOXED);
    place.workspace("cart", "shop", SANDBOXED);
    place.secrets("cart", "shop", &[("DATABASE_URL", URL, true)]);
    place.workspace("zoo", "zoo", UNSANDBOXED);
    place.block_secret_lock("cart");

    let refused = grant_with(
        &mut |_| true,
        Screen::TESTED,
        &mut Vec::new(),
        true,
        &place.runs(),
        &place.store(),
        &Selected::All,
    )
    .unwrap_err();

    let failure = refused.failure();
    let message = failure.to_string();
    assert!(message.contains(".secrets.json.lock\""), "{message}");
    assert!(
        message.ends_with("; mxv granted \"mail\", the permissions of \"shop\" and did not finish granting the secrets of \"shop\", \"zoo\""),
        "{message}"
    );
    assert!(place.covered("mail") && place.covered("cart") && !place.covered("zoo"));
}

impl Place {
    /// Puts a directory where the lock of the secret grant of the workspace
    /// `name` belongs, so that the grant cannot be written, with no grant on
    /// disk.
    fn block_secret_lock(&self, name: &str) {
        let selected = Selected::Named(vec![name.parse().unwrap()]);
        let (code, _) = self.grant(&selected, true, "y\n", &self.runs());
        assert_eq!(code, None);
        let file = self.secret_files().remove(0);
        for file in self.grant_files() {
            fs::remove_file(file).unwrap();
        }
        let lock = file.with_extension("json.lock");
        fs::remove_file(&lock).unwrap();
        fs::create_dir(&lock).unwrap();
    }
}
