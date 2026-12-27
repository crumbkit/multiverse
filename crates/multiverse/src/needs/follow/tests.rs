use std::collections::BTreeMap;
use std::convert::Infallible;
use std::path::PathBuf;

use crate::manifest::deployed::Deployed;
use crate::mirror::RepoOrigin;
use crate::needs::follow::{
    ADDRESS_UNKNOWN, Clash, Consumer, Fetch, Fetched, Holder, Known, NeededState, Walk, WalkNeed,
    follow, walk_needs,
};
use crate::needs::{Need, NeedVariable, Provider};

/// Returns the need `name` of the repository `github.com/acme/<repo>`.
fn need(name: &str, repo: &str) -> Need {
    need_of(name, &format!("github.com/acme/{repo}"))
}

/// Returns the need `name` of the repository with the origin key `key`.
fn need_of(name: &str, key: &str) -> Need {
    Need {
        name: name.to_owned(),
        provider: Provider::Repo(RepoOrigin::parse(key).unwrap()),
        from: "api".to_owned(),
        line: 1,
    }
}

/// Returns the required need `name` of `repo`.
fn required(name: &str, repo: &str) -> WalkNeed {
    WalkNeed {
        need: need(name, repo),
        required: true,
    }
}

/// A provider for each repository name, and each origin key fetched.
#[derive(Default)]
struct Providers {
    /// What a fetch of each repository returns.
    read: BTreeMap<String, Fetched>,
    /// The folder of each origin fetched, in order.
    fetched: Vec<String>,
}

impl Fetch for Providers {
    fn fetch(&mut self, origin: &RepoOrigin) -> Fetched {
        let folder = origin.folder().unwrap();
        self.fetched.push(folder.clone());
        self.read
            .get(&folder)
            .cloned()
            .unwrap_or(Fetched::NoManifest)
    }
}

/// Returns the folder, state and provider folder of each row of the walk
/// from `start` with `providers`, where the workspace has the checkouts
/// `has`, each a folder and the repository it checks out.
fn walked(
    start: &[Consumer],
    has: &[(&str, &str)],
    deployed: &BTreeMap<String, Deployed>,
    providers: &mut Providers,
) -> Vec<(String, String, NeededState, Option<String>)> {
    let has: Vec<(String, PathBuf)> = has
        .iter()
        .map(|(folder, repo)| {
            let origin = RepoOrigin::parse(&format!("github.com/acme/{repo}")).unwrap();
            ((*folder).to_owned(), origin.key().to_path_buf())
        })
        .collect();
    let checkout_of = |origin: &RepoOrigin| {
        has.iter()
            .find(|(_, key)| key == origin.key())
            .map(|(folder, _)| folder.clone())
    };
    let known = Known {
        checkout_of: &checkout_of,
        deployed,
    };
    follow(start, &known, providers)
        .rows
        .into_iter()
        .map(|row| (row.consumer, row.need.name, row.state, row.folder))
        .collect()
}

#[test]
fn a_cycle_of_needs_ends_with_each_provider_fetched_once() {
    let start = [Consumer::new(
        "inbox".to_owned(),
        vec![required("auth", "auth")],
    )];
    let mut providers = Providers::default();
    providers.read.insert(
        "auth".to_owned(),
        Fetched::Needs(vec![required("txn", "txn"), required("inbox", "inbox")]),
    );
    providers.read.insert(
        "txn".to_owned(),
        Fetched::Needs(vec![required("auth", "auth")]),
    );
    let rows = walked(
        &start,
        &[("inbox", "inbox")],
        &BTreeMap::new(),
        &mut providers,
    );
    assert_eq!(providers.fetched, ["auth", "txn"]);
    let states: Vec<(&str, &str, NeededState)> = rows
        .iter()
        .map(|(consumer, need, state, _)| (consumer.as_str(), need.as_str(), *state))
        .collect();
    assert_eq!(
        states,
        [
            ("inbox", "auth", NeededState::WouldAdd),
            ("auth", "txn", NeededState::WouldAdd),
            ("auth", "inbox", NeededState::Present),
            ("txn", "auth", NeededState::WouldAdd),
        ]
    );
}

#[test]
fn optional_deployed_and_contract_needs_are_listed_and_never_fetched() {
    let mut optional = required("billing", "billing");
    optional.required = false;
    let contract = WalkNeed {
        need: Need {
            provider: Provider::Contract("mail.v1".to_owned()),
            ..need("mail", "mail")
        },
        required: true,
    };
    let start = [Consumer::new(
        "inbox".to_owned(),
        vec![optional, contract, required("ledger", "ledger")],
    )];
    let mut deployed = BTreeMap::new();
    deployed.insert(
        "ledger".to_owned(),
        Deployed {
            folder: "ledger".to_owned(),
            repo: None,
            url: None,
            consumers: BTreeMap::new(),
            file: PathBuf::from("mxv.toml"),
            line: 3,
        },
    );
    let mut providers = Providers::default();
    let rows = walked(&start, &[("inbox", "inbox")], &deployed, &mut providers);
    assert!(providers.fetched.is_empty(), "{:?}", providers.fetched);
    let states: Vec<NeededState> = rows.iter().map(|row| row.2).collect();
    assert_eq!(
        states,
        [
            NeededState::Optional,
            NeededState::Contract,
            NeededState::Deployed
        ]
    );
}

#[test]
fn a_checkout_in_another_folder_meets_a_need_by_its_origin_key() {
    let start = [Consumer::new(
        "inbox".to_owned(),
        vec![required("auth", "auth")],
    )];
    let mut providers = Providers::default();
    let rows = walked(
        &start,
        &[("inbox", "inbox"), ("login", "auth")],
        &BTreeMap::new(),
        &mut providers,
    );
    assert!(providers.fetched.is_empty());
    assert_eq!(rows[0].2, NeededState::Present);
    assert_eq!(rows[0].3.as_deref(), Some("login"));
}

#[test]
fn an_unreachable_provider_does_not_stop_the_walk() {
    let start = [Consumer::new(
        "inbox".to_owned(),
        vec![required("auth", "auth"), required("txn", "txn")],
    )];
    let mut providers = Providers::default();
    providers.read.insert(
        "auth".to_owned(),
        Fetched::Unreachable("git could not read from the origin".to_owned()),
    );
    let rows = walked(
        &start,
        &[("inbox", "inbox")],
        &BTreeMap::new(),
        &mut providers,
    );
    assert_eq!(providers.fetched, ["auth", "txn"]);
    assert_eq!(rows[0].2, NeededState::Unreachable);
    assert_eq!(rows[1].2, NeededState::WouldAdd);
}

/// Providers that mxv fetches as `git` alone.
#[derive(Default)]
struct AsGit {
    /// The origins it asked for.
    asked: Vec<String>,
    /// Whether each fetch as `git` fails.
    fails: bool,
}

impl Fetch for AsGit {
    fn fetch(&mut self, origin: &RepoOrigin) -> Fetched {
        self.asked.push(origin.to_string());
        if origin.names_another_user() {
            Fetched::AddressUnknown
        } else if self.fails {
            Fetched::Unreachable("git could not read from the origin".to_owned())
        } else {
            Fetched::NoManifest
        }
    }
}

/// Returns the walk from an `inbox` with a required need of each of `repos`,
/// whose names are `need-0`, `need-1` and so on.
fn walk_as_git(repos: &[&str], providers: &mut AsGit) -> Walk {
    let needs = repos.iter().enumerate().map(|(index, repo)| WalkNeed {
        need: need_of(&format!("need-{index}"), repo),
        required: true,
    });
    let start = [Consumer::new("inbox".to_owned(), needs.collect())];
    let checkout_of = |_: &RepoOrigin| None;
    let deployed = BTreeMap::new();
    let known = Known {
        checkout_of: &checkout_of,
        deployed: &deployed,
    };
    follow(&start, &known, providers)
}

#[test]
fn a_provider_whose_address_is_unknown_is_unreachable_and_the_walk_goes_on() {
    let mut providers = AsGit::default();
    let deploy = "ssh://deploy@github.com/acme/auth";
    let walk = walk_as_git(&[deploy, "github.com/acme/txn"], &mut providers);
    assert_eq!(providers.asked, [deploy, "github.com/acme/txn"]);
    let [auth, txn] = &walk.rows[..] else {
        panic!("{walk:?}");
    };
    assert_eq!(auth.state, NeededState::Unreachable);
    assert!(auth.address_unknown);
    assert_eq!(auth.reason.as_deref(), Some(ADDRESS_UNKNOWN));
    assert_eq!(txn.state, NeededState::WouldAdd);
    assert!(!txn.address_unknown);
    assert_eq!(walk.adds.len(), 1);
}

#[test]
fn a_need_that_mxv_can_fetch_answers_another_spelling_of_its_repository_in_either_order() {
    let deploy = "ssh://deploy@github.com/acme/auth";
    let short = "github.com/acme/auth";
    for repos in [[deploy, short], [short, deploy]] {
        let walk = walk_as_git(&repos, &mut AsGit::default());
        for row in &walk.rows {
            assert_eq!(row.state, NeededState::WouldAdd, "{repos:?}");
            assert_eq!(row.folder.as_deref(), Some("auth"), "{repos:?}");
            assert_eq!(row.reason, None, "{repos:?}");
            assert!(!row.address_unknown, "{repos:?}");
        }
        let added: Vec<String> = walk
            .adds
            .iter()
            .map(|(origin, _)| origin.to_string())
            .collect();
        assert_eq!(added, [short], "{repos:?}");
    }
}

#[test]
fn a_need_whose_address_is_unknown_keeps_its_reason_when_another_spelling_fails() {
    let deploy = "ssh://deploy@github.com/acme/auth";
    let short = "github.com/acme/auth";
    for repos in [[deploy, short], [short, deploy]] {
        let mut providers = AsGit {
            fails: true,
            ..AsGit::default()
        };
        let walk = walk_as_git(&repos, &mut providers);
        assert_eq!(providers.asked, repos);
        for (row, repo) in walk.rows.iter().zip(repos) {
            let reason = if repo == deploy {
                ADDRESS_UNKNOWN
            } else {
                "git could not read from the origin"
            };
            assert_eq!(row.state, NeededState::Unreachable, "{repos:?}");
            assert_eq!(row.reason.as_deref(), Some(reason), "{repos:?}");
            assert_eq!(row.address_unknown, repo == deploy, "{repos:?}");
        }
        assert!(walk.adds.is_empty(), "{repos:?}");
    }
}

#[test]
fn a_need_is_optional_only_when_every_variable_that_binds_it_is_optional() {
    let variable = |need: &str, required: bool| NeedVariable {
        need: need.to_owned(),
        variable: format!("{}_URL", need.to_uppercase()),
        unit: "web".to_owned(),
        file: PathBuf::from("starmap.toml"),
        required,
        url: true,
    };
    let needs = [
        need("auth", "auth"),
        need("billing", "billing"),
        need("txn", "txn"),
    ];
    let bound = [
        variable("auth", false),
        variable("auth", true),
        variable("billing", false),
    ];
    let walked: Vec<(String, bool)> = walk_needs(&needs, &bound)
        .into_iter()
        .map(|walk| (walk.need.name, walk.required))
        .collect();
    assert_eq!(
        walked,
        [
            ("auth".to_owned(), true),
            ("billing".to_owned(), false),
            ("txn".to_owned(), true)
        ]
    );
}

/// Returns the walk from an `inbox` that requires `auth` of
/// `github.com/acme/auth` and `sso` of `github.com/other/auth`, where the
/// workspace has no checkout of either.
fn shared_last_name() -> Walk {
    let start = [Consumer::new(
        "inbox".to_owned(),
        vec![
            required("auth", "auth"),
            WalkNeed {
                need: need_of("sso", "github.com/other/auth"),
                required: true,
            },
        ],
    )];
    let checkout_of = |_: &RepoOrigin| None;
    let deployed = BTreeMap::new();
    let known = Known {
        checkout_of: &checkout_of,
        deployed: &deployed,
    };
    follow(&start, &known, &mut Providers::default())
}

/// Returns the clash of `walk` in a workspace where `folder`, and no other
/// folder, has the holder `holder`.
fn clash_with(walk: &Walk, folder: &str, holder: &Holder) -> Option<Clash> {
    let Ok(clash) =
        walk.clash(|asked| Ok::<_, Infallible>((asked == folder).then(|| holder.clone())));
    clash
}

/// Returns the walk from an `inbox` that requires each repository of `repos`,
/// none of which the workspace has.
fn walk_to(repos: &[&str], providers: &mut Providers) -> Walk {
    let needs = repos.iter().map(|repo| required(repo, repo)).collect();
    let start = [Consumer::new("inbox".to_owned(), needs)];
    let checkout_of = |_: &RepoOrigin| None;
    let deployed = BTreeMap::new();
    let known = Known {
        checkout_of: &checkout_of,
        deployed: &deployed,
    };
    follow(&start, &known, providers)
}

#[test]
fn two_providers_with_one_last_name_clash_on_their_folder() {
    let walk = shared_last_name();
    assert_eq!(
        clash_with(&walk, "inbox", &Holder::Checkout),
        Some(Clash {
            folder: "auth".to_owned(),
            origin: RepoOrigin::parse("github.com/other/auth").unwrap(),
            holder: Holder::Provider(RepoOrigin::parse("github.com/acme/auth").unwrap()),
        })
    );
}

#[test]
fn a_provider_whose_folder_the_workspace_refuses_clashes_for_that_reason() {
    let walk = walk_to(&["auth", "txn"], &mut Providers::default());
    for holder in [
        Holder::Checkout,
        Holder::Path,
        Holder::Invalid("a reason".to_owned()),
    ] {
        assert_eq!(
            clash_with(&walk, "txn", &holder),
            Some(Clash {
                folder: "txn".to_owned(),
                origin: RepoOrigin::parse("github.com/acme/txn").unwrap(),
                holder,
            })
        );
    }
}

#[test]
fn providers_whose_folders_differ_do_not_clash() {
    let walk = walk_to(&["auth", "txn"], &mut Providers::default());
    assert_eq!(walk.adds.len(), 2);
    assert_eq!(clash_with(&walk, "inbox", &Holder::Checkout), None);
}

#[test]
fn a_provider_whose_manifest_does_not_parse_is_added_and_its_needs_are_followed() {
    let mut providers = Providers::default();
    providers.read.insert(
        "auth".to_owned(),
        Fetched::NeedsUnparsed {
            needs: vec![required("txn", "txn")],
            reason: "line 1".to_owned(),
        },
    );
    let walk = walk_to(&["auth"], &mut providers);
    let auth = RepoOrigin::parse("github.com/acme/auth").unwrap();
    assert_eq!(walk.unparsed, [(auth, "line 1".to_owned())]);
    assert_eq!(providers.fetched, ["auth", "txn"]);
    assert_eq!(walk.adds.len(), 2);
}

#[test]
fn a_failed_add_leaves_each_later_provider_not_added_and_gives_the_reason_to_the_others() {
    let mut walk = walk_to(&["auth", "billing", "txn"], &mut Providers::default());
    walk.added("auth");
    walk.not_added("billing", "mxv stopped");
    let rows: Vec<(&str, NeededState, Option<&str>, Option<&str>)> = walk
        .rows
        .iter()
        .map(|row| {
            (
                row.need.name.as_str(),
                row.state,
                row.folder.as_deref(),
                row.reason.as_deref(),
            )
        })
        .collect();
    assert_eq!(
        rows,
        [
            ("auth", NeededState::Added, Some("auth"), None),
            ("billing", NeededState::NotAdded, None, None),
            ("txn", NeededState::NotAdded, None, Some("mxv stopped")),
        ]
    );
}
