//! The whole texts of the question, of what `d` prints and of the list. Every
//! reference is made up, and nothing reads one.

use super::secret_tests::{spec, two_combinations};
use super::tests::{API, Place};
use super::{GrantList, Selected, batch_question, question, waiting};
use crate::question::ending::Screen;
use crate::testing::{Answers, write};

/// The reference of the secret of `api`.
const KEY: &str = "op://shop/stripe/key";

impl Place {
    /// Creates the workspace `name` of the shop with one optional secret.
    fn shop(&self, name: &str) {
        self.workspace(name, "shop", API);
        self.secrets(name, "shop", &[("STRIPE_KEY", KEY, false)]);
    }

    /// Returns the list with every detail.
    fn verbose(&self) -> String {
        self.listed().verbose(true).to_string()
    }
}

#[test]
fn the_question_names_each_secret_and_the_batch_question_matches() {
    let place = Place::new();
    place.shop("cart");
    place.shop("cart-2");
    let waiting = place.waiting();

    let one = question(Screen::TESTED, &waiting.repositories);
    let batch = batch_question(Screen::TESTED, &waiting);

    assert_eq!(
        one.text,
        "\"shop\" asks to read secrets:\n\n  api reads STRIPE_KEY from \"op://shop/stripe/key\" in 1password\n\nA yes covers every workspace that contains \"shop\", later ones too.\nType d for details.\nGrant this?"
    );
    assert_eq!(batch, one);
}

#[test]
fn a_d_prints_every_detail_and_the_question_again() {
    let place = Place::new();
    place.shop("cart");
    place.shop("cart-2");
    let asked = question(Screen::TESTED, &place.waiting().repositories);

    let file = place.file("cart", "shop", "starmap.toml");
    let details = format!(
        r#"Repository "shop" ("/nowhere/shop"), workspaces cart and cart-2

Needs your yes:
  api:
    read STRIPE_KEY from "op://shop/stripe/key" in 1password, as
      "{}" says; it starts without it"#,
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
fn a_yes_after_a_d_grants_the_secret() {
    let place = Place::new();
    place.shop("cart");
    let (code, prompt) = place.grant_all(true, "d\ny\n");
    assert_eq!(code, None, "{prompt}");
    assert_eq!(prompt.matches("Grant this? [y/N] ").count(), 2, "{prompt}");
    assert!(place.waiting().repositories.is_empty());
    assert_eq!(place.secret_files().len(), 1);
}

#[test]
fn two_repositories_share_one_question_and_a_wide_line_breaks_between_words() {
    let place = Place::new();
    place.shop("cart");
    place.workspace("find", "search", "[processes.indexer]\nargv = [\"true\"]\n");
    place.secrets(
        "find",
        "search",
        &[("SEARCH_KEY", "op://search/index/key", true)],
    );

    let asked = batch_question(Screen::TESTED, &place.waiting());
    let list = place.listed().to_string();

    assert_eq!(
        asked.text,
        "2 repositories ask to read secrets:\n\n  \"search\", for find\n    indexer reads SEARCH_KEY from \"op://search/index/key\" in 1password\n  \"shop\", for cart\n    api reads STRIPE_KEY from \"op://shop/stripe/key\" in 1password\n\nA yes covers every workspace that contains one of these repositories, later\nones too.\nType d for details.\nGrant all of this?"
    );
    assert_eq!(
        list,
        "2 repositories wait for a person's grant (2 workspaces):\n\n  \"search\", workspace find\n    indexer reads SEARCH_KEY from \"op://search/index/key\" in 1password\n  \"shop\", workspace cart\n    api reads STRIPE_KEY from \"op://shop/stripe/key\" in 1password\n\nA person grants these at a terminal with: mxv grant --all"
    );
}

#[test]
fn two_repositories_of_one_name_show_their_paths() {
    let place = Place::new();
    for (name, folder) in [("one", "a/shop"), ("two", "b/shop")] {
        place.workspace_of(name, &[("shop", folder, API)]);
        place.secrets(name, "shop", &[("STRIPE_KEY", KEY, true)]);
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
    place.secrets("cart", "shop", &[("STRIPE_KEY", KEY, true)]);
    let waiting = place.waiting();

    for (columns, rows) in [(80, 24), (60, 24), (40, 24), (40, 16), (200, 30)] {
        let screen = Screen::of(Some((columns, rows)));
        let text = question(screen, &waiting.repositories).text;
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
        assert!(end.contains("a yes lets mxv read 30 secrets"), "{end}");
        assert!(text.contains("a-unit-with-a-rather-long-name-29:"));
    }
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
fn the_summary_of_a_small_screen_counts_a_task_and_secrets() {
    let place = Place::new();
    place.workspace(
        "find",
        "search",
        "[processes.api]\nargv = [\"true\"]\n\n[tasks.report]\nargv = [\"true\"]\nsecrets = [\"REPORT_KEY\"]\nstarmap = \"task.toml\"\n",
    );
    write(
        place.file("find", "search", "task.toml"),
        spec(&[("REPORT_KEY", KEY, true)]),
    );
    place.secrets("find", "search", &[("API_KEY", KEY, true)]);

    let screen = Screen::of(Some((80, 8)));
    let text = question(screen, &place.waiting().repositories).text;

    assert!(
        text.ends_with("\n\n\"search\" asks to read secrets. In short:\n  1 unit: api\n  1 task: the task report\n  a yes lets mxv read 2 secrets\n\nA yes covers every workspace that contains \"search\", later ones too.\nGrant this?"),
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
    // 1 for billing, 1 for search, 1 (shared across cart and find) for shop
    assert!(end.contains("\n  a yes lets mxv read 3 secrets\n"), "{end}");
}
