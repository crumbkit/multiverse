//! The whole texts of the question, of what `d` prints and of the list, for a
//! repository with routine access beside what needs a yes. Every reference is
//! made up, and nothing reads one.

use std::path::Path;

use super::list::RoutineAs;
use super::secret_tests::{spec, two_combinations};
use super::tests::{Place, UNSANDBOXED};
use super::{GrantList, Selected, batch_question, question, waiting};
use crate::question::ending::Screen;
use crate::testing::{Answers, write};

/// The reference of the secret of `api`.
const KEY: &str = "op://shop/stripe/key";

/// The units of the shop. `api`, `web` and `worker` have nine routine
/// permissions together, and `jobs` runs outside the sandbox.
const SHOP: &str = r#"ports = ["api", "web"]

[processes.api]
argv = ["true"]
listen = "api"
ports = { PORT = "api" }
depends_on = ["db"]
permissions = { write = ["target", "vendor/lib/.git/hooks"], listen = ["api"], connect = ["db"] }

[processes.web]
argv = ["true"]
listen = "web"
ports = { PORT = "web" }
depends_on = ["api"]
starmap = "web.toml"
permissions = { write = ["web/node_modules/.vite"], listen = ["web"], connect = ["api"] }

[processes.worker]
argv = ["true"]
depends_on = ["api", "db"]
starmap = "web.toml"
permissions = { write = ["target"], connect = ["api", "db"] }

[processes.jobs]
argv = ["true"]
starmap = "web.toml"

[processes.db]
argv = ["true"]
starmap = "web.toml"
permissions = {}
"#;

/// What [`SHOP`] waits for, as the short question prints it.
const LINES: [&str; 3] = [
    "jobs would run outside the sandbox, with everything your account can reach",
    "api reads STRIPE_KEY from \"op://shop/stripe/key\" in 1password",
    "api writes \"vendor/lib/.git/hooks\", in a .git folder, whose hooks git runs",
];

impl Place {
    /// Makes the checkout `repository` of the workspace `name` a repository that
    /// ignores the build folders.
    fn ignoring(&self, name: &str, repository: &str) {
        let checkout = self.file(name, repository, ".gitignore");
        write(&checkout, "target/\nnode_modules/\n");
        init(checkout.parent().unwrap());
    }

    /// Creates the workspace `name` of the shop.
    fn shop(&self, name: &str) {
        self.workspace(name, "shop", SHOP);
        self.ignoring(name, "shop");
        self.secrets(name, "shop", &[("STRIPE_KEY", KEY, false)]);
        write(self.file(name, "shop", "web.toml"), "");
    }

    /// Returns the list with every detail.
    fn verbose(&self) -> String {
        self.listed().showing(RoutineAs::Details).to_string()
    }
}

/// Makes `dir` a git repository.
fn init(dir: &Path) {
    #[expect(
        clippy::disallowed_methods,
        reason = "no limit: the test makes an empty repository with git, and a git that hangs holds up only the test"
    )]
    let made = std::process::Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["init", "--quiet"])
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .unwrap();
    assert!(made.status.success(), "{made:?}");
}

/// Returns the short question about `lines` of the shop, whose units have
/// `routine` routine permissions.
fn short(lines: &[&str], routine: usize) -> String {
    let lines: Vec<String> = lines.iter().map(|line| format!("  {line}\n")).collect();
    format!(
        "\"shop\" asks for access that leaves its workspace:\n\n{}\n{routine} routine permissions inside the workspace need no yes.\nA yes covers every workspace that contains \"shop\", later ones too.\nType d for details.\nGrant this?",
        lines.concat()
    )
}

#[test]
fn the_question_names_what_leaves_the_workspace_and_counts_the_rest() {
    let place = Place::new();
    place.shop("cart");
    place.shop("cart-2");
    let waiting = place.waiting();

    let one = question(Screen::TESTED, &waiting.repositories);
    let batch = batch_question(Screen::TESTED, &waiting);

    assert_eq!(one.text, short(&LINES, 10));
    assert_eq!(batch, one);
}

#[test]
fn a_d_prints_every_detail_with_the_routine_access_and_the_question_again() {
    let place = Place::new();
    place.shop("cart");
    place.shop("cart-2");
    let asked = question(Screen::TESTED, &place.waiting().repositories);

    let file = place.file("cart", "shop", "starmap.toml");
    let details = format!(
        r#"Repository "shop" ("/nowhere/shop"), workspaces cart and cart-2

Needs your yes:
  jobs, nothing granted before:
    run outside the sandbox, with everything your account can reach
  api, nothing granted before:
    write to "vendor/lib/.git/hooks" in its checkout
    read STRIPE_KEY from "op://shop/stripe/key" in 1password, as
      "{}" says; it starts without it

Routine, needs no yes:
  api:
    write to "target" in its checkout
    listen on the port api
    connect to db
  db:
    run in the sandbox, writing only its own state and temporary directories
  web:
    write to "web/node_modules/.vite" in its checkout
    listen on the port web
    connect to api
  worker:
    write to "target" in its checkout
    connect to api
    connect to db"#,
        file.display()
    );
    assert_eq!(
        asked.detailed.as_deref(),
        Some(format!("{details}\n\n{}", asked.text).as_str())
    );
    assert_eq!(
        place.verbose(),
        format!(
            "1 repository waits for a person's grant (2 workspaces):\n\n{details}\n\nA person grants these at a terminal with: mxv grant --all"
        )
    );
}

#[test]
fn a_yes_after_a_d_writes_only_what_the_question_named() {
    let place = Place::new();
    place.shop("cart");
    let (code, prompt) = place.grant_all(true, "d\ny\n");
    assert_eq!(code, None, "{prompt}");
    assert_eq!(prompt.matches("Grant this? [y/N] ").count(), 2, "{prompt}");
    assert!(place.waiting().repositories.is_empty());

    let file = place
        .grant_files()
        .into_iter()
        .find(|file| !file.to_string_lossy().ends_with(".secrets.json"))
        .unwrap();
    #[expect(
        clippy::disallowed_methods,
        reason = "the test reads the grant file that the yes wrote"
    )]
    let grant = std::fs::read_to_string(file).unwrap();
    let grant: serde_json::Value = serde_json::from_str(&grant).unwrap();

    assert_eq!(
        grant["apps"],
        serde_json::json!({
            "api": {
                "write": ["vendor/lib/.git/hooks"],
                "listen": [],
                "connect": [],
                "secrets": ["STRIPE_KEY"],
            },
            "jobs": {"unsandboxed": true},
        })
    );
}

#[test]
fn two_repositories_share_one_question_and_a_wide_line_breaks_between_words() {
    let place = Place::new();
    place.shop("cart");
    place.workspace(
        "find",
        "search",
        "[processes.indexer]\nargv = [\"true\"]\npermissions = { write = [\"data\"] }\n",
    );

    let asked = batch_question(Screen::TESTED, &place.waiting());
    let list = place.listed().to_string();

    let shop: String = LINES.iter().map(|line| format!("    {line}\n")).collect();
    assert_eq!(
        asked.text,
        format!(
            "2 repositories ask for access that leaves their workspaces:\n\n  \"search\", for find\n    indexer writes \"data\", which is not a build folder\n  \"shop\", for cart\n{shop}\n10 routine permissions inside the workspaces need no yes.\nA yes covers every workspace that contains one of these repositories, later\nones too.\nType d for details.\nGrant all of this?"
        )
    );
    assert_eq!(
        list,
        format!(
            "2 repositories wait for a person's grant (2 workspaces):\n\n  \"search\", workspace find\n    indexer writes \"data\", which is not a build folder\n  \"shop\", workspace cart\n{shop}\n10 routine permissions need no yes; add --verbose to list them.\nA person grants these at a terminal with: mxv grant --all"
        )
    );
}

#[test]
fn two_repositories_of_one_name_show_their_paths() {
    let place = Place::new();
    for (name, folder) in [("one", "a/shop"), ("two", "b/shop")] {
        place.workspace_of(name, &[("shop", folder, UNSANDBOXED)]);
    }

    let asked = batch_question(Screen::TESTED, &place.waiting()).text;
    let list = place.listed().to_string();

    assert!(
        asked.contains("\n  \"shop\" (\"/nowhere/a/shop\"), for one\n"),
        "{asked}"
    );
    assert!(
        list.contains("\n  \"shop\" (\"/nowhere/b/shop\"), workspace two\n"),
        "{list}"
    );
}

#[test]
fn a_question_longer_than_the_screen_prints_every_detail_first_and_ends_with_numbers() {
    let place = Place::new();
    let mut manifest = SHOP.replace("[processes.jobs]", "[processes.job-01]");
    for index in 2..=12 {
        manifest.push_str(&format!(
            "[processes.job-{index:02}]\nargv = [\"true\"]\nstarmap = \"web.toml\"\n"
        ));
    }
    place.workspace("cart", "shop", &manifest);
    place.ignoring("cart", "shop");
    let secrets = [
        ("ONE", "op://shop/one/key", true),
        ("TWO", "op://shop/two/key", true),
        ("THREE", "op://shop/three/key", true),
    ];
    write(place.file("cart", "shop", "starmap.toml"), spec(&secrets));
    write(place.file("cart", "shop", "web.toml"), "");

    let asked = question(Screen::of(Some((80, 20))), &place.waiting().repositories);

    let (above, end) = asked
        .text
        .split_once("\n\n\"shop\" asks for access")
        .unwrap();
    assert_eq!(
        end,
        " that leaves its workspace. In short:\n  12 of 13 units would run outside the sandbox: job-01, job-02, job-03, job-04,\n  job-05 and 7 more, which the list above names\n  a yes lets mxv read 3 secrets\n  1 write outside the build folders\n\n10 routine permissions inside the workspace need no yes.\nA yes covers every workspace that contains \"shop\", later ones too.\nGrant this?"
    );
    for index in 1..=12 {
        let unit = format!(
            "\n  job-{index:02}, nothing granted before:\n    run outside the sandbox, with everything your account can reach\n"
        );
        assert!(above.contains(&unit), "{unit}: {above}");
    }
    for (variable, reference, _) in secrets {
        let read = format!("\n    read {variable} from \"{reference}\" in 1password, as\n");
        assert!(above.contains(&read), "{read}: {above}");
    }
    assert!(above.contains("\n    write to \"vendor/lib/.git/hooks\" in its checkout\n"));
    assert!(above.contains("\nRoutine, needs no yes:\n"));
}

#[test]
fn the_end_of_a_long_question_fits_the_screen_at_every_size() {
    let place = Place::new();
    let mut manifest = String::new();
    for index in 0..30 {
        manifest.push_str(&format!(
            "[processes.a-unit-with-a-rather-long-name-{index:02}]\nargv = [\"true\"]\n"
        ));
    }
    let long = "本棚の".repeat(60);
    place.workspace_of("cart", &[("shop", &*long, &*manifest)]);
    let waiting = place.waiting();

    for (columns, rows) in [(80, 24), (60, 24), (40, 24), (40, 16), (200, 30)] {
        let screen = Screen::of(Some((columns, rows)));
        let text = question(screen, &waiting.repositories).text;
        // The end is the summary and the lines that ask, with an empty line
        // before each.
        let blocks: Vec<&str> = text.rsplitn(3, "\n\n").collect();
        let end = format!("{}\n\n{}", blocks[1], blocks[0]);
        let shown: usize = format!("{end} [y/N] ")
            .lines()
            .map(|line| {
                let width: usize = line.chars().map(|c| if c.is_ascii() { 1 } else { 2 }).sum();
                width.div_ceil(usize::from(columns)).max(1)
            })
            .sum();
        assert!(shown <= usize::from(rows), "{columns}x{rows}: {end}");
        assert!(end.contains("30 of 30 units would run outside"), "{end}");
        assert!(text.contains("a-unit-with-a-rather-long-name-29, nothing granted before:"));
    }
}

#[test]
fn a_workspace_with_only_routine_access_waits_for_nothing_and_the_list_counts_it() {
    let place = Place::new();
    place.workspace(
        "cart",
        "shop",
        "[processes.api]\nargv = [\"true\"]\npermissions = { write = [\"target\"] }\n\n[processes.web]\nargv = [\"true\"]\npermissions = { write = [\"target\", \"node_modules\"] }\n",
    );
    place.ignoring("cart", "shop");

    let nothing = "No repository waits for a person's grant of permissions or secrets.";
    assert_eq!(
        place.listed().to_string(),
        format!("{nothing}\n3 routine permissions need no yes; add --verbose to list them.")
    );
    assert_eq!(
        place.verbose(),
        format!(
            "{nothing}\n\nRepository \"shop\" (\"/nowhere/shop\"), workspace cart\n\nRoutine, needs no yes:\n  api:\n    write to \"target\" in its checkout\n  web:\n    write to \"node_modules\" in its checkout\n    write to \"target\" in its checkout"
        )
    );
    let json = serde_json::to_value(place.listed()).unwrap();
    assert_eq!(json["repositories"], serde_json::json!([]));
    assert_eq!(
        json["routine"],
        serde_json::json!([{
            "repository": "shop",
            "paths": ["/nowhere/shop"],
            "workspaces": ["cart"],
            "units": [
                {"unit": "api", "permissions": ["write to \"target\" in its checkout"]},
                {"unit": "web", "permissions": [
                    "write to \"node_modules\" in its checkout",
                    "write to \"target\" in its checkout",
                ]},
            ],
        }])
    );
    // Without a person nothing is refused, and nothing is written.
    let (code, prompt) = place.grant_all(false, "");
    assert_eq!((code, prompt.as_str()), (None, ""));
    assert!(place.grant_files().is_empty());
}

#[test]
fn a_write_that_one_workspace_asks_about_is_not_counted_as_routine_in_another() {
    let place = Place::new();
    let manifest = "[processes.api]\nargv = [\"true\"]\npermissions = { write = [\"target\", \"node_modules\"] }\n";
    place.workspace("cart", "shop", manifest);
    place.ignoring("cart", "shop");
    place.workspace("find", "shop", manifest);
    let rules = place.file("find", "shop", ".gitignore");
    write(&rules, "node_modules/\n");
    init(rules.parent().unwrap());

    let list = place.listed().to_string();

    assert_eq!(
        list,
        "1 repository waits for a person's grant (1 workspace):\n\n  \"shop\", workspace find\n    api writes \"target\", which the repository does not ignore\n\n1 routine permission needs no yes; add --verbose to list it.\nA person grants these at a terminal with: mxv grant --all"
    );
}

#[test]
fn a_secret_that_mxv_keeps_itself_has_a_line_without_a_place() {
    let place = Place::new();
    place.workspace(
        "cart",
        "shop",
        "[processes.api]\nargv = [\"true\"]\npermissions = {}\n",
    );
    write(
        place.file("cart", "shop", "starmap.toml"),
        "[variables.SESSION_KEY]\npurpose = \"One.\"\ntype = \"string\"\nunset = \"required\"\nshow = \"withheld\"\nsource = \"generated\"\n",
    );

    let asked = question(Screen::TESTED, &place.waiting().repositories);

    assert!(
        asked
            .text
            .contains("\n  api receives the secret SESSION_KEY\n"),
        "{}",
        asked.text
    );
    let details = asked.detailed.unwrap();
    assert!(
        details.contains("\n    receive the secret SESSION_KEY\n"),
        "{details}"
    );
}

#[test]
fn a_no_after_a_d_grants_nothing() {
    let place = Place::new();
    place.shop("cart");
    let waiting = waiting(&place.runs(), &place.store(), &Selected::All, true).unwrap();
    let mut person = Answers::new("d\nd\nn\n");

    assert!(!person.ask(batch_question(Screen::TESTED, &waiting)));

    assert_eq!(person.shown().matches("Needs your yes:").count(), 2);
    let list = GrantList::new(waiting, false, &Selected::All);
    assert!(!list.granted);
    assert!(place.grant_files().is_empty());
}

#[test]
fn the_summary_of_a_small_screen_counts_a_task_and_a_secret_that_a_unit_receives() {
    let place = Place::new();
    place.workspace(
        "find",
        "search",
        "[processes.api]\nargv = [\"true\"]\npermissions = {}\n\n[processes.web]\nargv = [\"true\"]\npermissions = { write = [\"data\"] }\nstarmap = \"none.toml\"\n\n[tasks.report]\nargv = [\"true\"]\nsecrets = [\"REPORT_KEY\"]\nstarmap = \"task.toml\"\n",
    );
    write(place.file("find", "search", "none.toml"), "");
    write(
        place.file("find", "search", "task.toml"),
        spec(&[("REPORT_KEY", KEY, true)]),
    );
    write(
        place.file("find", "search", "starmap.toml"),
        "[variables.SESSION_KEY]\npurpose = \"One.\"\ntype = \"string\"\nunset = \"required\"\nshow = \"withheld\"\nsource = \"generated\"\n",
    );

    let screen = Screen::of(Some((80, 8)));
    let text = question(screen, &place.waiting().repositories).text;

    assert!(
        text.ends_with("\n\n\"search\" asks for access that leaves its workspace. In short:\n  1 task runs outside the sandbox: the task report\n  a yes lets mxv read 1 secret\n  a yes lets units receive 1 secret\n  1 write outside the build folders\n\nA yes covers every workspace that contains \"search\", later ones too.\nGrant this?"),
        "{text}"
    );
}

#[test]
fn the_summary_counts_a_secret_that_two_combinations_of_repositories_share_once() {
    let secrets = [("API_KEY", KEY, true)];
    let place = two_combinations(&secrets, &secrets);

    let screen = Screen::of(Some((80, 10)));
    let text = batch_question(screen, &place.waiting()).text;

    let (_, end) = text.split_once(". In short:\n").unwrap();
    assert!(
        end.starts_with("  2 of 3 units would run outside the sandbox"),
        "{end}"
    );
    assert!(end.contains("\n  a yes lets mxv read 1 secret\n"), "{end}");
}
