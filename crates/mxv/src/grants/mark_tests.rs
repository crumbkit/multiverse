//! Tests of the mark `outside the sandbox`. An approval has it when any unit
//! that its grant entry covers runs there: by a manifest that the command read,
//! by the permissions of the question, or by the permission grant on disk. Each
//! place that prints the mark is read: `mxv grant NAME`, `mxv grant --all`,
//! `mxv grant --list` and `mxv up`.

use super::stopped_tests::stopped;
use super::tests::Place;
use super::{GrantList, Selected, batch_question, waiting};
use crate::processes::tests::question_of_up;
use crate::question::ending::Screen;
use crate::testing::write;

/// The reference that the units read.
const KEY: &str = "op://acme-staging/app/key";

/// Two workspaces of one set of repositories, whose unit `api` one of them
/// runs inside the sandbox and the other outside it.
#[derive(Clone, Copy)]
struct Case {
    /// Whether the set has a second repository.
    several: bool,
    /// The workspace that runs the unit inside the sandbox. It reads KEY.
    inside: &'static str,
    /// The workspace that runs it outside.
    outside: &'static str,
    /// Whether the second unit comes from the workspace's own manifest in
    /// place of the checkout's.
    own: bool,
    /// Whether the second unit reads KEY too.
    reads: bool,
}

impl Case {
    /// Returns the case for each order of the workspaces, with one checkout and
    /// with several.
    fn each(own: bool, reads: bool) -> Vec<Self> {
        let mut cases = Vec::new();
        for several in [false, true] {
            for (inside, outside) in [("a", "b"), ("b", "a")] {
                cases.push(Self {
                    several,
                    inside,
                    outside,
                    own,
                    reads,
                });
            }
        }
        cases
    }

    /// Returns the unit's name in the question.
    fn unit(self) -> &'static str {
        if self.several { "app-api" } else { "api" }
    }

    /// Returns the name of the set in the question.
    fn set(self) -> &'static str {
        if self.several { "app+lib" } else { "app" }
    }

    /// Creates the two workspaces.
    fn place(self) -> Place {
        let place = Place::new();
        let api = "[processes.api]\nargv = [\"true\"]\n";
        let inside = format!("{api}permissions = {{ write = [\"target\"] }}\n");
        for (name, manifest) in [(self.inside, &*inside), (self.outside, api)] {
            let own = self.own && name == self.outside;
            let manifest = if own { "" } else { manifest };
            let mut checkouts = vec![("app", "app", manifest)];
            if self.several {
                checkouts.push(("lib", "lib", ""));
            }
            place.workspace_of(name, &checkouts);
            if own {
                let cwd = if self.several { "cwd = \"app\"\n" } else { "" };
                write(
                    place.dir.path().join("mxv").join(name).join("mxv.toml"),
                    format!("[processes.{}]\nargv = [\"true\"]\n{cwd}", self.unit()),
                );
            }
        }
        place
    }

    /// Writes the secrets, so that an earlier yes held permissions alone.
    fn add_secrets(self, place: &Place) {
        place.secrets(self.inside, "app", &[("KEY", KEY, false)]);
        if self.reads {
            place.secrets(self.outside, "app", &[("KEY", KEY, true)]);
        }
    }

    /// Grants the permissions of the unit outside the sandbox, as an earlier
    /// yes did, and then writes the secrets.
    fn granted_before(self) -> Place {
        let place = self.place();
        let (code, _) = place.grant(&selected(self.outside), true, "y\n", &place.runs());
        assert_eq!(code, None);
        self.add_secrets(&place);
        place
    }

    /// Checks what `text`, a question or a list, says of the approval of KEY.
    fn check(self, text: &str, marked: bool, at: &str) {
        let case = format!(
            "{at}, several {}, outside in {}: {text}",
            self.several, self.outside
        );
        let mark = if marked { ", outside the sandbox," } else { "" };
        let line = format!("{}{mark} reads KEY from ", self.unit());
        assert_eq!(text.matches(&line).count(), 1, "{case}");
        assert_eq!(text.matches(" reads KEY from ").count(), 1, "{case}");
    }

    /// Checks the last lines of `text`, whose unit is the one entry of its set,
    /// with `count` as the sentence about the units.
    fn check_ending(self, text: &str, of: bool, count: &str, at: &str) {
        let of = if of {
            format!(" of \"{}\"", self.set())
        } else {
            String::new()
        };
        let place = if count.is_empty() { "in" } else { "outside" };
        let read = if count.is_empty() {
            "A yes lets mxv read 1 secret.".to_owned()
        } else {
            format!("{count}, and a yes lets mxv read 1 secret.")
        };
        let ending = format!(
            "In short:\n  {}{of}, {place} the sandbox, reads 1 secret\n{read}\n",
            self.unit()
        );
        assert!(
            text.contains(&ending),
            "{at}, several {}, outside in {}: {text}",
            self.several,
            self.outside
        );
    }
}

/// Returns the selection of the workspace `name`.
fn selected(name: &str) -> Selected {
    Selected::Named(vec![name.parse().unwrap()])
}

/// Returns the question of `mxv grant` for `selected`.
fn grant(place: &Place, selected: &Selected) -> String {
    let waiting = waiting(&place.runs(), &place.store(), selected, true).unwrap();
    batch_question(Screen::TESTED, &waiting)
}

/// Returns the question of `mxv up` in the workspace `name`.
fn up(place: &Place, name: &str) -> String {
    let store = place.store();
    let workspace = store.read(&name.parse().unwrap()).unwrap().unwrap();
    question_of_up(place.runs(), store, workspace)
}

/// Returns the list for `selected`, and its one secret's `outside_sandbox`.
fn list(place: &Place, selected: &Selected) -> (String, bool) {
    let waiting = waiting(&place.runs(), &place.store(), selected, false).unwrap();
    let list = GrantList::new(waiting, false, selected);
    let json = serde_json::to_value(&list).unwrap();
    let secrets = json["repositories"][0]["secrets"].as_array().unwrap();
    assert_eq!(secrets.len(), 1, "{json}");
    let outside = secrets[0]["outside_sandbox"].as_bool().unwrap();
    (list.to_string(), outside)
}

/// The count when the yes gives no unit the permission to leave the sandbox.
const RUNS: &str = "1 of 1 unit runs outside the sandbox";

/// The count when it does.
const WOULD: &str = "1 of 1 unit would run outside the sandbox";

#[test]
fn a_permission_granted_before_marks_the_approval_in_all_four_places() {
    for (own, reads) in [(false, true), (false, false), (true, true), (true, false)] {
        for case in Case::each(own, reads) {
            if own && case.several {
                // The entry on disk names another file.
                continue;
            }
            let place = case.granted_before();
            let named = selected(case.inside);
            for (text, of, at) in [
                (grant(&place, &named), true, "mxv grant NAME"),
                (grant(&place, &Selected::All), true, "mxv grant --all"),
                (up(&place, case.inside), false, "mxv up"),
            ] {
                case.check(&text, true, at);
                case.check_ending(&text, of, RUNS, at);
            }
            for selected in [&named, &Selected::All] {
                let (text, outside) = list(&place, selected);
                case.check(&text, true, "mxv grant --list");
                assert!(outside, "{text}");
            }
        }
    }
}

#[test]
fn a_permission_granted_before_marks_the_secret_in_the_failure() {
    for (first, second) in [("a", "c"), ("c", "a")] {
        let case = Case {
            several: true,
            inside: first,
            outside: "b",
            own: false,
            reads: false,
        };
        let place = case.granted_before();
        // Another file declares a second unit of the name, inside the sandbox,
        // so the set has two secret grants. No command reads the workspace b.
        place.workspace_of(second, &[("app", "app", ""), ("lib", "lib", "")]);
        place.secrets(second, "app", &[("KEY", KEY, true)]);
        write(
            place.dir.path().join("mxv").join(second).join("mxv.toml"),
            "[processes.app-api]\nargv = [\"true\"]\ncwd = \"app\"\npermissions = {}\n",
        );
        let named = Selected::Named(vec![first.parse().unwrap(), second.parse().unwrap()]);
        let waiting = waiting(&place.runs(), &place.store(), &named, true).unwrap();

        let failure = stopped(&place, &waiting.repositories[0], 3).unwrap();

        let message = failure.to_string();
        let marked = "1 secret of \"app+lib\" (app-api, outside the sandbox, reads KEY)";
        let plain = "1 secret of \"app+lib\" (app-api reads KEY)";
        let (granted, left) = if first == "a" {
            (marked, plain)
        } else {
            (plain, marked)
        };
        let words = format!("{granted} and did not finish granting {left}");
        assert!(message.ends_with(&words), "{message}");
    }
}

#[test]
fn a_permission_granted_before_to_a_unit_of_another_file_gives_no_mark() {
    for case in Case::each(true, true) {
        if !case.several {
            continue;
        }
        let place = case.granted_before();
        let named = selected(case.inside);

        for (text, of, at) in [
            (grant(&place, &named), true, "mxv grant NAME"),
            (up(&place, case.inside), false, "mxv up"),
        ] {
            case.check(&text, false, at);
            case.check_ending(&text, of, "", at);
        }
        let (text, outside) = list(&place, &named);
        case.check(&text, false, "mxv grant --list");
        assert!(!outside, "{text}");
    }
}

#[test]
fn a_unit_that_a_manifest_runs_outside_marks_the_approval_without_reading_a_secret() {
    for own in [false, true] {
        for case in Case::each(own, false) {
            if own && case.several {
                // The two files have an approval each.
                continue;
            }
            let place = case.place();
            case.add_secrets(&place);

            let text = grant(&place, &Selected::All);
            let (listed, outside) = list(&place, &Selected::All);

            case.check(&text, true, "mxv grant --all");
            // The merge keeps the request of the first file, so the yes lets
            // the unit leave the sandbox only when that is the one outside.
            let kept = !own || case.outside == "a";
            let count = if kept { WOULD } else { RUNS };
            case.check_ending(&text, true, count, "mxv grant --all");
            assert_eq!(
                text.contains("run outside the sandbox, with everything"),
                kept,
                "{text}"
            );
            case.check(&listed, true, "mxv grant --list");
            assert!(outside, "{listed}");
        }
    }
}

#[test]
fn a_workspace_that_waits_for_nothing_or_is_left_out_still_marks_the_approval() {
    let case = Case {
        several: false,
        inside: "a",
        outside: "b",
        own: false,
        reads: false,
    };
    let place = case.place();
    case.add_secrets(&place);
    // The secrets of b cannot be planned, so the list leaves b out.
    write(place.file("b", "app", "starmap.toml"), "[variables.KEY\n");

    let (text, outside) = list(&place, &Selected::All);

    assert!(text.starts_with("Skipped b: "), "{text}");
    case.check(&text, true, "mxv grant --list");
    assert!(outside, "{text}");
}

#[test]
fn a_permission_that_the_question_asks_for_marks_the_approval() {
    for own in [false, true] {
        for case in Case::each(own, true) {
            let place = case.place();
            case.add_secrets(&place);
            let named = selected(case.outside);

            for (text, of, at) in [
                (grant(&place, &named), true, "mxv grant NAME"),
                (up(&place, case.outside), false, "mxv up"),
            ] {
                case.check(&text, true, at);
                case.check_ending(&text, of, WOULD, at);
            }
        }
    }
}

#[test]
fn two_files_of_a_set_with_several_checkouts_keep_an_entry_each() {
    for case in Case::each(true, true) {
        if !case.several {
            continue;
        }
        let place = case.place();
        case.add_secrets(&place);

        let text = grant(&place, &Selected::All);

        for entry in [
            "  app-api of \"app+lib\", outside the sandbox, reads 1 secret\n",
            "  app-api of \"app+lib\", in the sandbox, reads 1 secret\n",
        ] {
            assert_eq!(text.matches(entry).count(), 1, "{text}");
        }
        assert!(
            text.contains("and a yes lets mxv read 2 secrets."),
            "{text}"
        );
        // Only the request of the first file stands above.
        let count = if case.outside == "a" {
            "1 of 2 units would run outside the sandbox"
        } else {
            "1 of 2 units runs outside the sandbox"
        };
        assert!(text.contains(count), "{text}");
    }
}
