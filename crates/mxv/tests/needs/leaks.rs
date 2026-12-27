//! Sentinel tests of the manifest's messages: each case writes an invented
//! secret where a name or a value of `mxv.toml` belongs, and checks that
//! `mxv needs`, `mxv up`, `mxv status` and `mxv show` print none of it in
//! text or JSON mode, while they still report the check that refused or
//! warned about it.

use super::{Setup, single, streams, write_text};

/// One manifest that mxv refuses, or warns about, at a check whose message
/// could quote a name or a value of the file.
struct Case {
    /// What the case pins.
    label: &'static str,
    /// The checkout's `mxv.toml`.
    manifest: String,
    /// Text that the output of the command that [`Case::reached_by`] names
    /// holds when the case reaches the check it pins.
    reached: &'static str,
    /// The invented secret, which no output may hold, or `None` for a twin
    /// case, which shows that a quotable name is still printed.
    sentinel: Option<&'static str>,
    /// Other files of the checkout, by their path relative to it. A path
    /// that ends in `/` is made as an empty directory.
    files: Vec<(&'static str, String)>,
    /// The `[deployed.*]` tables of the workspace manifest that the case
    /// runs under, when it has its own. That manifest also holds
    /// [`Case::manifest`].
    workspace: Option<String>,
    /// The command whose output shows that the case reached its check:
    /// `mxv needs`, or `mxv up` for a check that only a start reaches.
    reached_by: &'static str,
    /// The commands that print the sentinel as a fact of a healthy row,
    /// which the plan records as an accepted limit, and that must print it.
    printed_by: &'static [&'static str],
}

impl Case {
    fn new(
        label: &'static str,
        manifest: &str,
        reached: &'static str,
        sentinel: &'static str,
    ) -> Self {
        Self {
            label,
            manifest: manifest.to_owned(),
            reached,
            sentinel: Some(sentinel),
            files: Vec::new(),
            workspace: None,
            reached_by: "mxv needs",
            printed_by: &[],
        }
    }

    /// Returns a twin case, whose check prints `reached`, the quoted name.
    fn twin(label: &'static str, manifest: &str, reached: &'static str) -> Self {
        Self {
            sentinel: None,
            ..Self::new(label, manifest, reached, "")
        }
    }

    /// Returns the case with the file `path` of the checkout holding `text`.
    fn with_file(mut self, path: &'static str, text: &str) -> Self {
        self.files.push((path, text.to_owned()));
        self
    }

    /// Returns the case run under a workspace manifest that adds `text` to
    /// its manifest.
    fn under(mut self, text: &str) -> Self {
        self.workspace = Some(text.to_owned());
        self
    }

    /// Returns the case whose check only `mxv up` reaches.
    const fn reached_by_up(mut self) -> Self {
        self.reached_by = "mxv up";
        self
    }

    /// Returns the case whose sentinel `commands` print as a fact.
    const fn printed_by(mut self, commands: &'static [&'static str]) -> Self {
        self.printed_by = commands;
        self
    }
}

/// A container that the manifest of a case can extend.
const DB: &str =
    "ports = [\"pg\"]\n[containers.db]\nimage = \"postgres:16.4\"\nports = { 5432 = \"pg\" }\n";

/// Returns what `mxv` printed on standard output and standard error for
/// `args`, in text mode and in JSON mode, joined.
fn said(setup: &Setup, args: &[&str]) -> String {
    let mut all = String::new();
    for json in [false, true] {
        let mut command = setup.command(args);
        if json {
            command = command.arg("--json");
        }
        let output = command.output().unwrap();
        all.push_str(&String::from_utf8_lossy(&output.stdout));
        all.push_str(&String::from_utf8_lossy(&output.stderr));
    }
    all
}

/// Runs each of `cases` in one workspace and returns a line for each case
/// that printed its sentinel or did not reach its check. `workspace`, when
/// given, is the workspace manifest that every case runs under.
fn problems(cases: &[Case], workspace: Option<&str>) -> Vec<String> {
    let setup = Setup::new();
    setup.repository("shelf", &[("mxv.toml", &single(""))]);
    let dir = setup.workspace(&["shelf"]);
    setup.origin("shelf", "https://github.com/acme/shelf");
    if let Some(text) = workspace {
        write_text(&dir.join("mxv.toml"), text);
    }
    let checkout = dir.join("shelf");
    assert!(
        checkout.join("mxv.toml").is_file(),
        "{}",
        checkout.display()
    );
    let mut problems = Vec::new();
    for case in cases {
        for path in [
            setup.root().join("shelf/mxv.toml"),
            checkout.join("mxv.toml"),
        ] {
            write_text(&path, &case.manifest);
        }
        for base in [setup.root().join("shelf"), checkout.clone()] {
            for (path, text) in &case.files {
                if let Some(directory) = path.strip_suffix('/') {
                    std::fs::create_dir_all(base.join(directory)).unwrap();
                } else {
                    write_text(&base.join(path), text);
                }
            }
        }
        // A workspace of one checkout reads its workspace manifest in place
        // of the checkout's file, so a case's own workspace manifest holds
        // the checkout's manifest too.
        if let Some(text) = &case.workspace {
            write_text(&dir.join("mxv.toml"), &format!("{}\n{text}", case.manifest));
        }
        let (_, _, needs) = streams(&setup, &["needs", "--repo", "shelf"]);
        let needs: String = needs.into_iter().map(|(_, text)| text).collect();
        let outputs = [
            ("mxv needs", needs),
            (
                "mxv up",
                said(&setup, &["up", "-w", "triage", "--no-input"]),
            ),
            ("mxv status", said(&setup, &["status", "-w", "triage"])),
            ("mxv show", said(&setup, &["show", "triage"])),
        ];
        for (command, text) in &outputs {
            if *command == case.reached_by && !text.contains(case.reached) {
                problems.push(format!(
                    "{}: {command} did not reach the check, which prints {:?}: {text}",
                    case.label, case.reached
                ));
            }
            let Some(sentinel) = case.sentinel else {
                continue;
            };
            let printed = text.contains(sentinel);
            if case.printed_by.contains(command) {
                if !printed {
                    problems.push(format!(
                        "{}: {command} did not print {sentinel}, which it prints as a fact: {text}",
                        case.label
                    ));
                }
            } else if printed {
                problems.push(format!(
                    "{}: {command} printed {sentinel}: {text}",
                    case.label
                ));
            }
        }
        let _ = said(&setup, &["down", "-w", "triage"]);
        for base in [setup.root().join("shelf"), checkout.clone()] {
            for (path, _) in &case.files {
                let top = base.join(path.split('/').next().unwrap_or(path));
                let _ = std::fs::remove_dir_all(&top).or_else(|_| std::fs::remove_file(&top));
            }
        }
        if case.workspace.is_some() {
            match workspace {
                Some(text) => write_text(&dir.join("mxv.toml"), text),
                None => {
                    let _ = std::fs::remove_file(dir.join("mxv.toml"));
                }
            }
        }
    }
    problems
}

/// Asserts that no case of `cases` printed its sentinel, and that each
/// reached its check.
fn assert_quiet(cases: &[Case], workspace: Option<&str>) {
    let problems = problems(cases, workspace);
    assert!(problems.is_empty(), "{}", problems.join("\n\n"));
}

#[test]
fn no_name_of_a_unit_task_secret_port_route_volume_or_key_that_is_not_plain_reaches_needs_up_status_or_show()
 {
    assert_quiet(
        &[
            Case::new(
                "process name",
                "[processes.\"op://Vault/Item/FAKESECRET50\"]\nargv = [\"sh\"]\n",
                "is not a process name",
                "FAKESECRET50",
            ),
            Case::new(
                "process name with a password",
                "[processes.\"https://u:FAKEPASS51@h.example.com\"]\nargv = [\"sh\"]\n",
                "is not a process name",
                "FAKEPASS51",
            ),
            Case::new(
                "container name",
                "[containers.\"op://V/I/FAKESECRET52\"]\nimage = \"postgres:16.4\"\n",
                "is not a container name",
                "FAKESECRET52",
            ),
            Case::new(
                "task name",
                &single("[tasks.\"op://V/FAKESECRET70\"]\nargv = [\"sh\"]\n"),
                "is not a task name",
                "FAKESECRET70",
            ),
            Case::new(
                "secret name",
                &single(
                    "[secrets.\"op://Vault/FAKESECRET34\"]\ncheck = [\"true\"]\nsign_in = \"true\"\n",
                ),
                "is not a secret name",
                "FAKESECRET34",
            ),
            Case::new(
                "secret name without slashes",
                &single("[secrets.\"op:FAKESECRET59\"]\ncheck = [\"true\"]\nsign_in = \"true\"\n"),
                "is not a secret name",
                "FAKESECRET59",
            ),
            Case::new(
                "port name",
                &format!("ports = [\"op://V/I/FAKESECRET56\"]\n{}", single("")),
                "is not a port name",
                "FAKESECRET56",
            ),
            Case::new(
                "port declared twice",
                &format!(
                    "ports = [\"ghp_FAKESECRET58\", \"ghp_FAKESECRET58\"]\n{}",
                    single("")
                ),
                "is declared twice",
                "FAKESECRET58",
            ),
            Case::new(
                "route that names no port",
                &format!("routes = [\"op://FAKESECRET57\"]\n{}", single("")),
                "is not a name in `ports`",
                "FAKESECRET57",
            ),
            Case::new(
                "route declared twice",
                &format!(
                    "ports = [\"GHP_FAKEROUTE71abc\"]\nroutes = [\"GHP_FAKEROUTE71abc\", \"GHP_FAKEROUTE71abc\"]\n{}",
                    single("")
                ),
                "is declared twice",
                "FAKEROUTE71",
            ),
            Case::new(
                "volume name",
                &format!("{DB}volumes = {{ \"op://V/FAKESECRET61\" = \"/data\" }}\n"),
                "is not a volume name",
                "FAKESECRET61",
            ),
            Case::new(
                "container port key",
                "ports = [\"pg\"]\n[containers.db]\nimage = \"postgres:16.4\"\nports = { \"op://V/FAKESECRET62\" = \"pg\" }\n",
                "is not a container port",
                "FAKESECRET62",
            ),
            Case::new(
                "env key",
                &single("[processes.web.env]\n\"op://V/FAKESECRET111\" = \"x\"\n"),
                "is not an environment variable name",
                "FAKESECRET111",
            ),
            Case::new(
                "deployed consumer key",
                &single(
                    "[deployed.auth]\nurl = \"https://auth.acme.example\"\n[deployed.auth.consumers.\"op://V/FAKESECRET65\"]\nAUTH_URL = { url = \"https://auth.acme.example\" }\n",
                ),
                "is not `<checkout>/<unit>`",
                "FAKESECRET65",
            ),
            Case::new(
                "deployed variable name",
                &single(
                    "[deployed.auth]\nurl = \"https://auth.acme.example\"\n[deployed.auth.consumers.web]\n\"op://V/FAKESECRET66\" = { url = \"https://auth.acme.example\" }\n",
                ),
                "is not a variable name",
                "FAKESECRET66",
            ),
        ],
        None,
    );
}

#[test]
fn no_value_that_fails_its_check_reaches_needs_up_status_or_show() {
    let process =
        |keys: &str| format!("ports = [\"http\"]\n[processes.web]\nargv = [\"sh\"]\n{keys}");
    assert_quiet(
        &[
            Case::new(
                "image that is not a reference",
                "[containers.db]\nimage = \"op://Vault/Item/FAKEIMG3\"\n",
                "image",
                "FAKEIMG3",
            ),
            Case::new(
                "image with a password",
                "[containers.db]\nimage = \"user:FAKEPASS53@registry.example.com/img:latest\"\n",
                "image",
                "FAKEPASS53",
            ),
            Case::new(
                "unpinned image",
                "[containers.db]\nimage = \"ghcr.io/acme/FAKEIMAGE77:latest\"\n",
                "is not pinned",
                "FAKEIMAGE77",
            ),
            Case::new(
                "depends_on",
                &process("depends_on = [\"op:FAKESECRET107\"]\n"),
                "which the manifest does not declare",
                "FAKESECRET107",
            ),
            Case::new(
                "depends_on with a slash",
                &process("depends_on = [\"op://V/FAKESECRET109\"]\n"),
                "which is not `<checkout>/<unit>` with two valid names",
                "FAKESECRET109",
            ),
            Case::new(
                "depends_on of another checkout",
                &process("depends_on = [\"FakeSecret110/api\"]\n"),
                "and the workspace has no checkout",
                "FakeSecret110",
            )
            .reached_by_up(),
            Case::new(
                "listen",
                &process("listen = \"op://V/FAKESECRET105\"\n"),
                "which `ports` does not declare",
                "FAKESECRET105",
            ),
            Case::new(
                "port reference of a process's ports",
                &process("ports = { PORT = \"op://V/FAKESECRET106\" }\n"),
                "which `ports` does not declare",
                "FAKESECRET106",
            ),
            Case::new(
                "port placeholder of an env value",
                &process("env = { URL = \"http://localhost:{port.FAKE_SECRET78x}\" }\n"),
                "which `ports` does not declare",
                "FAKE_SECRET78x",
            ),
            Case::new(
                "readiness port",
                &process("ready = { port = \"op://V/FAKESECRET79\" }\n"),
                "names the port",
                "FAKESECRET79",
            ),
            Case::new(
                "cwd",
                &process("cwd = \"/op:/FAKECWD9\"\n"),
                "is not a relative path inside the repository",
                "FAKECWD9",
            ),
            Case::new(
                "task dir",
                &single("[tasks.check]\nargv = [\"sh\"]\ndir = \"/op:/FAKEDIR74\"\n"),
                "is not a relative path inside the repository",
                "FAKEDIR74",
            ),
            Case::new(
                "volume mount",
                &format!("{DB}volumes = {{ data = \"https://u:FAKEPASS60@x\" }}\n"),
                "mounts at",
                "FAKEPASS60",
            ),
            Case::new(
                "container owner",
                &format!("{DB}volumes = {{ data = \"/data\" }}\nowner = \"op:FAKEOWNER75\"\n"),
                "is not `keep`",
                "FAKEOWNER75",
            ),
            Case::new(
                "permissions write path",
                &process("permissions = { write = [\"/u:FAKEPASS80@h/x\"] }\n"),
                "write path",
                "FAKEPASS80",
            ),
            Case::new(
                "disposable glob",
                &format!("disposable = [\"/op:/FAKEGLOB81/**\"]\n{}", single("")),
                "disposable glob",
                "FAKEGLOB81",
            ),
            Case::new(
                "clone_on_new glob",
                &format!("clone_on_new = [\"/op:/FAKEGLOB82/**\"]\n{}", single("")),
                "clone_on_new glob",
                "FAKEGLOB82",
            ),
        ],
        None,
    );
}

#[test]
fn no_starmap_path_that_is_not_plain_reaches_the_message_the_hint_or_the_file_field() {
    assert_quiet(
        &[
            Case::new(
                "missing starmap file named by a secret reference",
                &single("").replace(
                    "[processes.web]\n",
                    "[processes.web]\nstarmap = \"op://Vault/FAKESTAR6\"\n",
                ),
                "starmap file",
                "FAKESTAR6",
            ),
            Case::new(
                "starmap path with a password",
                &single("").replace(
                    "[processes.web]\n",
                    "[processes.web]\nstarmap = \"https:/u:FAKEPASS100@h/starmap.toml\"\n",
                ),
                "starmap file",
                "FAKEPASS100",
            ),
            Case::new(
                "starmap path that leaves the checkout",
                &single("").replace(
                    "[processes.web]\n",
                    "[processes.web]\nstarmap = \"/op:/FAKESECRET99/starmap.toml\"\n",
                ),
                "starmap file",
                "FAKESECRET99",
            ),
        ],
        None,
    );
}

#[test]
fn a_unit_name_that_phase_cannot_run_is_not_quoted_when_it_is_token_shaped() {
    assert_quiet(
        &[Case::new(
            "unit name with upper case",
            "[processes.GHP_FAKEUNITNAMETOKEN0123456789abcdef]\nargv = [\"sh\"]\n",
            "mxv::manifest::unit_name",
            "FAKEUNITNAMETOKEN",
        )],
        None,
    );
}

#[test]
fn no_deployed_folder_of_a_checkout_s_manifest_that_is_not_a_plain_name_reaches_a_warning_or_a_refusal()
 {
    assert_quiet(
        &[
            Case::new(
                "dropped table",
                &single("[deployed.\"u:FAKEPASS63@host\"]\nurl = \"https://example.com\"\n"),
                "deployed",
                "FAKEPASS63",
            ),
            Case::new(
                "dropped table with a token-shaped folder",
                &single("[deployed.GHP_FAKEFOLDER72abc]\nurl = \"https://example.com\"\n"),
                "deployed",
                "FAKEFOLDER72",
            ),
            Case::new(
                "url refusal",
                &single("[deployed.\"u:FAKEPASS160@host\"]\nurl = \"ftp://x\"\n"),
                "deployed",
                "FAKEPASS160",
            ),
            Case::new(
                "repo refusal",
                &single("[deployed.\"op:FAKESECRET161\"]\nrepo = \"not a repo\"\n"),
                "deployed",
                "FAKESECRET161",
            ),
            Case::new(
                "consumer url refusal",
                &single(
                    "[deployed.\"op:FAKESECRET162\".consumers.web]\nAUTH_URL = { url = \"ftp://x\" }\n",
                ),
                "deployed",
                "FAKESECRET162",
            ),
            Case::new(
                "url refusal of a token-shaped folder",
                &single("[deployed.GHP_FAKEFOLDER163abc]\nurl = \"ftp://x\"\n"),
                "deployed",
                "FAKEFOLDER163",
            ),
        ],
        None,
    );
}

#[test]
fn a_workspace_deployed_folder_that_is_not_a_folder_name_is_refused_and_status_prints_none_of_it() {
    assert_quiet(
        &[Case::new(
            "workspace deployed folder",
            &single(""),
            "\"needs\"",
            "FAKEPASS122",
        )],
        Some("[deployed.\"FAKEPASS122@disp\"]\nurl = \"https://example.com\"\n"),
    );
}

#[test]
fn no_token_shaped_key_reaches_a_key_path_an_unknown_key_or_a_needs_warning() {
    assert_quiet(
        &[
            Case::new(
                "mixed-case env key in a key path",
                &single("[processes.web.env]\ntok_FAKESECRETabcdefABCDEF0123456789abcd = 5\n"),
                "toml::invalid_type",
                "FAKESECRETabcdef",
            ),
            Case::new(
                "mixed-case env table in a key path",
                &single("[processes.web.env.ghp_FAKESECRETtbl]\nx = 1\n"),
                "toml::invalid_type",
                "FAKESECRETtbl",
            ),
            Case::new(
                "quoted key with a '/' in a key path",
                &single("[processes.web.env]\n\"fake.secret/path73\" = 5\n"),
                "toml::invalid_type",
                "path73",
            ),
            Case::new(
                "long lowercase unknown key",
                &format!(
                    "fakesecret0123456789abcdef0123456789abcdef = 1\n{}",
                    single("")
                ),
                "unknown key",
                "fakesecret0123456789",
            ),
            Case::new(
                "long lowercase key of a need",
                &single(
                    "[needs.d]\nrepo = \"github.com/acme/d\"\nfrom = \"http\"\nfakesecret0123456789abcdef0123456789abcdef = \"x\"\n",
                ),
                "mxv::needs::invalid",
                "fakesecret0123456789",
            ),
        ],
        None,
    );
}

#[test]
fn no_service_name_kind_resource_or_needed_service_that_is_not_plain_reaches_needs_up_status_or_show()
 {
    let service = |body: &str| single(&format!("[service.store]\nkind = \"s3\"\n{body}"));
    assert_quiet(
        &[
            Case::new(
                "service name",
                &single("[service.\"op://V/I/FAKESECRET54\"]\nkind = \"s3\"\n"),
                "is not a service name",
                "FAKESECRET54",
            ),
            Case::new(
                "service kind",
                &single("[service.store]\nkind = \"op://V/I/FAKESECRET55\"\n"),
                "is not one of dynamodb",
                "FAKESECRET55",
            ),
            Case::new(
                "bucket name",
                &service("buckets = [\"op://V/FAKESECRET90\"]\n"),
                "is not a bucket name",
                "FAKESECRET90",
            ),
            Case::new(
                "bucket declared twice",
                &service(
                    "buckets = [\"fakebucketsecret0123456789abcdef91\", \"fakebucketsecret0123456789abcdef91\"]\n",
                ),
                "twice",
                "fakebucketsecret0123",
            ),
            Case::new(
                "key name",
                &single("[service.vault]\nkind = \"kms\"\nkeys = [\"op://V/FAKESECRET92\"]\n"),
                "is not a key name",
                "FAKESECRET92",
            ),
            Case::new(
                "table name",
                &single(
                    "[service.db]\nkind = \"dynamodb\"\n[service.db.tables.\"op://V/FAKESECRET93\"]\nhash = \"pk:S\"\n",
                ),
                "is not a table name",
                "FAKESECRET93",
            ),
            Case::new(
                "index name",
                &single(
                    "[service.db]\nkind = \"dynamodb\"\n[service.db.tables.orders]\nhash = \"pk:S\"\n[service.db.tables.orders.indexes.\"op://V/FAKESECRET94\"]\nhash = \"sk:S\"\n",
                ),
                "is not an index name",
                "FAKESECRET94",
            ),
            Case::new(
                "table key attribute",
                &single(
                    "[service.db]\nkind = \"dynamodb\"\n[service.db.tables.orders]\nhash = \"op://V/FAKESECRET95\"\n",
                ),
                "is not `<attribute>:<type>`",
                "FAKESECRET95",
            ),
            Case::new(
                "table name in a later message",
                &single(
                    "[service.db]\nkind = \"dynamodb\"\n[service.db.tables.GHP_FAKETABLE96abc]\nhash = \"pk:S\"\nrange = \"pk:N\"\n",
                ),
                "two types",
                "FAKETABLE96",
            ),
            Case::new(
                "queue name",
                &single(
                    "[service.jobs]\nkind = \"sqs\"\n[service.jobs.queues.\"op://V/FAKESECRET97\"]\n",
                ),
                "is not a queue name",
                "FAKESECRET97",
            ),
            Case::new(
                "role name",
                &single(
                    "[service.identity]\nkind = \"sts\"\n[service.identity.roles.\"op://V/FAKESECRET163\"]\n",
                ),
                "is not a role name",
                "FAKESECRET163",
            ),
            Case::new(
                "needed service of a process",
                &single("").replace(
                    "[processes.web]\n",
                    "[processes.web]\nneeds = [\"op://V/FAKESECRET104\"]\n",
                ),
                "which the manifest does not declare",
                "FAKESECRET104",
            ),
            Case::new(
                "service needed twice",
                &format!(
                    "[service.GHP_FAKESVC98abc]\nkind = \"s3\"\n\n{}",
                    single("").replace(
                        "[processes.web]\n",
                        "[processes.web]\nneeds = [\"GHP_FAKESVC98abc\", \"GHP_FAKESVC98abc\"]\n",
                    )
                ),
                "twice",
                "FAKESVC98",
            ),
            Case::new(
                "needed service of a task",
                &single("[tasks.check]\nargv = [\"sh\"]\nneeds = [\"op://V/FAKESECRET108\"]\n"),
                "which the manifest does not declare",
                "FAKESECRET108",
            ),
        ],
        None,
    );
}

/// A `[deployed.*]` folder that `is_folder` accepts and that is not
/// quotable, because it mixes upper and lower case and is longer than 32
/// bytes, as a token typed where a folder belongs would be.
const FOLDER: &str = "tok_FAKEDEPLOYEDfolderABC0123456789";

/// Returns a workspace manifest whose table `[deployed.<folder>]` matches
/// the repository `github.com/acme/auth` and holds `body`, with
/// `consumers` as the entries of its consumer `shelf/web`.
fn deployed(folder: &str, body: &str, consumers: &str) -> String {
    format!(
        "[deployed.{folder}]\nrepo = \"github.com/acme/auth\"\n{body}\n[deployed.{folder}.consumers.\"shelf/web\"]\n{consumers}"
    )
}

/// Returns a starmap file entry that declares `name` as `unset` and
/// provided with `bind`.
fn provided_entry(name: &str, unset: &str, bind: &str) -> String {
    format!(
        "[variables.{name}]\npurpose = \"A value of the auth service.\"\ntype = \"string\"\nunset = \"{unset}\"\nshow = \"shown\"\nsource = \"provided\"\nbind = {bind}\n"
    )
}

/// A starmap file that declares `API_TOKEN` as a setting, and not as a
/// secret.
const SETTING: &str = "[variables.API_TOKEN]\npurpose = \"A token.\"\ntype = \"string\"\nunset = \"optional\"\nshow = \"shown\"\nsource = \"setting\"\n";

/// `mxv status` prints the folder of each `[deployed.*]` table as a fact
/// of a healthy row, which the plan records as an accepted limit, so each
/// case below lets status print it and requires that it does.
#[test]
fn no_deployed_folder_that_is_not_quotable_reaches_a_refusal_or_a_note_and_status_prints_it() {
    let need = single("[needs.auth]\nrepo = \"github.com/acme/auth\"\nfrom = \"http\"\n");
    let url_bind = r#"{ provided = "multiverse/url", need = "auth" }"#;
    let no_url = deployed(
        FOLDER,
        "",
        "OTHER_URL = { url = \"https://auth.acme.example/other\" }\n",
    );
    assert_quiet(
        &[
            Case::new(
                "a secret entry that the starmap file does not declare as a secret",
                &single(""),
                "a secret reference",
                FOLDER,
            )
            .with_file("starmap.toml", SETTING)
            .under(&deployed(
                FOLDER,
                "url = \"https://auth.acme.example\"\n",
                "API_TOKEN = { secret = \"op://vault/item/field\" }\n",
            ))
            .reached_by_up()
            .printed_by(&["mxv status"]),
            Case::new(
                "a port bind to a deployed provider",
                &need,
                "as deployed",
                FOLDER,
            )
            .with_file(
                "starmap.toml",
                &provided_entry(
                    "AUTH_PORT",
                    "required",
                    r#"{ provided = "multiverse/port", need = "auth" }"#,
                ),
            )
            .under(&deployed(
                FOLDER,
                "url = \"https://auth.acme.example\"\n",
                "",
            ))
            .reached_by_up()
            .printed_by(&["mxv status"]),
            Case::twin(
                "a port bind to a quotable deployed provider",
                &need,
                "marks `auth` as deployed",
            )
            .with_file(
                "starmap.toml",
                &provided_entry(
                    "AUTH_PORT",
                    "required",
                    r#"{ provided = "multiverse/port", need = "auth" }"#,
                ),
            )
            .under(&deployed(
                "auth",
                "url = \"https://auth.acme.example\"\n",
                "",
            ))
            .reached_by_up(),
            Case::new(
                "a required url bind to a table that gives no URL",
                &need,
                "gives no URL",
                FOLDER,
            )
            .with_file(
                "starmap.toml",
                &provided_entry("AUTH_URL", "required", url_bind),
            )
            .under(&no_url)
            .reached_by_up()
            .printed_by(&["mxv status"]),
            Case::twin(
                "a required url bind to a quotable table that gives no URL",
                &need,
                "binds AUTH_URL to the need \"auth\", and [deployed.auth] of",
            )
            .with_file(
                "starmap.toml",
                &provided_entry("AUTH_URL", "required", url_bind),
            )
            .under(&deployed(
                "auth",
                "",
                "OTHER_URL = { url = \"https://auth.acme.example/other\" }\n",
            ))
            .reached_by_up(),
            Case::new(
                "an optional url bind to a table that gives no URL",
                &need,
                "left AUTH_URL unset",
                FOLDER,
            )
            .with_file(
                "starmap.toml",
                &provided_entry("AUTH_URL", "optional", url_bind),
            )
            .under(&no_url)
            .reached_by_up()
            .printed_by(&["mxv status"]),
            Case::twin(
                "a quotable folder in a secret refusal",
                &single(""),
                "[deployed.auth] of",
            )
            .with_file("starmap.toml", SETTING)
            .under(&deployed(
                "auth",
                "url = \"https://auth.acme.example\"\n",
                "API_TOKEN = { secret = \"op://vault/item/field\" }\n",
            ))
            .reached_by_up(),
            Case::twin(
                "a quotable folder in a skip note",
                &need,
                "because [deployed.auth] of",
            )
            .with_file(
                "starmap.toml",
                &provided_entry("AUTH_URL", "optional", url_bind),
            )
            .under(&deployed(
                "auth",
                "",
                "OTHER_URL = { url = \"https://auth.acme.example/other\" }\n",
            ))
            .reached_by_up(),
        ],
        None,
    );
}

#[test]
fn no_port_variable_starmap_path_or_log_pattern_that_is_not_quotable_reaches_a_message_or_a_field()
{
    let port = "tok_FAKEPortABCdef0123456789abcdefXYZ";
    let listen = |name: &str| {
        format!("ports = [\"{name}\"]\n[processes.web]\nargv = [\"sh\"]\nlisten = \"{name}\"\n")
    };
    let starmap = |path: &str| {
        single("").replace(
            "[processes.web]\n",
            &format!("[processes.web]\nstarmap = \"{path}\"\n"),
        )
    };
    let store = "[service.store]\nkind = \"s3\"\n";
    let needs_store = |env: &str| {
        format!(
            "{store}\n{}",
            single(&format!("[processes.web.env]\n{env}")).replace(
                "[processes.web]\n",
                "[processes.web]\nneeds = [\"store\"]\n",
            )
        )
    };
    let long = format!(
        "fakesplitaaaa1111/{}/starmap.toml",
        ["bbbb2222cccc3333dddd4444"; 4].join("/")
    );
    let ready = |pattern: &str| {
        format!(
            "[processes.web]\nargv = [\"sh\", \"-c\", \"exec sleep 60\"]\nready = {{ log = \"{pattern}\", timeout_seconds = 1 }}\n"
        )
    };
    let both = |name: &str| {
        format!(
            "{store}[service.store.env]\n{name} = \"x\"\n\n{}",
            single(&format!("[processes.web.env]\n{name} = \"y\"\n")).replace(
                "[processes.web]\n",
                "[processes.web]\nneeds = [\"store\"]\n"
            )
        )
    };
    assert_quiet(
        &[
            Case::new(
                "listen hint of a port that is not quotable",
                &listen(port),
                "listens on",
                "FAKEPortABC",
            ),
            Case::twin(
                "listen hint of a quotable port",
                &listen("http"),
                "`{port.http}`",
            ),
            Case::new(
                "a cwd whose starmap.toml is a directory",
                &single("").replace(
                    "[processes.web]\n",
                    "[processes.web]\ncwd = \"op:FAKECWD3\"\n",
                ),
                "mxv::manifest::starmap_invalid",
                "FAKECWD3",
            )
            .with_file("op:FAKECWD3/starmap.toml/", ""),
            Case::twin(
                "a quotable cwd whose starmap.toml is a directory",
                &single("").replace("[processes.web]\n", "[processes.web]\ncwd = \"site\"\n"),
                "`site/starmap.toml` of `web` is not a regular file",
            )
            .with_file("site/starmap.toml/", ""),
            Case::new(
                "a starmap file that does not parse",
                &starmap("op:FAKESM1/starmap.toml"),
                "mxv::manifest::starmap_invalid",
                "FAKESM1",
            )
            .with_file("op:FAKESM1/starmap.toml", "not = [toml"),
            Case::twin(
                "a quotable starmap file that does not parse",
                &starmap("cli/starmap.toml"),
                "`cli/starmap.toml`",
            )
            .with_file("cli/starmap.toml", "not = [toml"),
            Case::new(
                "a starmap path longer than 104 bytes",
                &starmap(&long),
                "starmap file",
                "bbbb2222cccc3333",
            ),
            Case::new(
                "an AWS_ variable of a process that needs a service",
                &needs_store("AWS_FAKEenvTOKENabcdefABCDEF0123456789 = \"x\"\n"),
                "receives only the AWS_ variables",
                "FAKEenvTOKEN",
            ),
            Case::twin(
                "a quotable AWS_ variable of a process that needs a service",
                &needs_store("AWS_PROFILE = \"x\"\n"),
                "sets `AWS_PROFILE`",
            ),
            Case::new(
                "an AWS_ variable of a service",
                &format!(
                    "{store}[service.store.env]\nAWS_FAKEsvcTOKENabcdefABCDEF0123456789 = \"x\"\n\n{}",
                    single("")
                ),
                "which mxv sets itself",
                "FAKEsvcTOKEN",
            ),
            Case::twin(
                "a quotable AWS_ variable of a service",
                &format!(
                    "{store}[service.store.env]\nAWS_PROFILE = \"x\"\n\n{}",
                    single("")
                ),
                "sets `AWS_PROFILE`, which mxv sets itself",
            ),
            Case::new(
                "a variable that a process and its service both set",
                &both("Fake_BOTHtokenABCdef0123456789xyz"),
                "also sets",
                "BOTHtoken",
            ),
            Case::twin(
                "a quotable variable that a process and its service both set",
                &both("SHARED_NAME"),
                "sets `SHARED_NAME`, which the service `store` that it needs also sets",
            ),
            Case::new(
                "a ready log pattern that is not quotable",
                &ready("tok_FAKEREADYabcdefABCDEF0123456789"),
                "mxv::process::not_ready",
                "FAKEREADY",
            )
            .reached_by_up(),
            Case::twin(
                "a quotable ready log pattern",
                &ready("never-ready"),
                "`never-ready`",
            )
            .reached_by_up(),
        ],
        None,
    );
}

/// `mxv status` prints the consumer variables of each `[deployed.*]` table
/// as facts of a healthy row, which the plan records as an accepted limit,
/// so the token-shaped case lets status print its variable and requires it.
#[test]
fn no_consumer_variable_that_is_not_quotable_reaches_a_deployed_secret_refusal() {
    // A token-shaped consumer variable of a deployed table, joined from
    // pieces so that the source holds no whole token.
    let shaped = ["ghp_FAKEvar", "TOK", "EN", "abcdefABCDEF0123456789"].concat();
    assert_quiet(
        &[
            Case::new(
                "a token-shaped variable in a deployed secret refusal",
                &single(""),
                "a secret reference, and the starmap file `starmap.toml` does not declare (not quoted)",
                "FAKEvarTOKEN",
            )
            .with_file("starmap.toml", SETTING)
            .under(&deployed(
                "auth",
                "url = \"https://auth.acme.example\"\n",
                &format!("{shaped} = {{ secret = \"op://vault/item/field\" }}\n"),
            ))
            .reached_by_up()
            .printed_by(&["mxv status"]),
            Case::twin(
                "a quotable variable and starmap file in a deployed secret refusal",
                &single(""),
                "gives `API_TOKEN` of `shelf/web` a secret reference, and the starmap file `starmap.toml` does not declare `API_TOKEN`",
            )
            .with_file("starmap.toml", SETTING)
            .under(&deployed(
                "auth",
                "url = \"https://auth.acme.example\"\n",
                "API_TOKEN = { secret = \"op://vault/item/field\" }\n",
            ))
            .reached_by_up(),
        ],
        None,
    );
}

/// The healthy rows of `mxv needs` print a contract, a socket path, a
/// unit name and the names of ports and routes, because they are the facts
/// that the command exists to print, and phase's "could not start" message
/// prints the program of a process that is missing. Each check refuses a
/// value with a scheme, a ':', an '@', a '?', a '#' or a space, so neither
/// a secret reference nor a URL with a password reaches a row. A token
/// typed where such a name belongs, made only of the characters the name
/// takes, is printed: a character check cannot tell it from a name. This
/// test pins both halves of that limit.
#[test]
fn a_contract_a_socket_path_a_unit_port_or_route_name_and_a_program_print_only_values_inside_their_character_sets()
 {
    let setup = Setup::new();
    let manifest = single(
        "[needs.refused-contract]\ncontract = \"op://V/FAKESECRET83\"\nfrom = \"http\"\n\n[needs.token-contract]\ncontract = \"ghp_FAKETOKEN82contract\"\nfrom = \"http\"\n\n[provides.refused-path]\nkind = \"socket\"\nunit = \"web\"\npath = \"https://u:FAKEPASS88@h/x.sock\"\n\n[provides.token-path]\nkind = \"socket\"\nunit = \"web\"\npath = \"api.example.com/v1/FAKETOKEN89token\"\n",
    )
    .replace("[processes.web]", "[processes.ghp_faketoken90name]")
    .replace("unit = \"web\"", "unit = \"ghp_faketoken90name\"");
    let manifest = format!(
        "ports = [\"tok_FAKETOKEN91portABCdef0123456789\"]\nroutes = [\"tok_FAKETOKEN91portABCdef0123456789\"]\n{manifest}"
    );
    setup.repository("shelf", &[("mxv.toml", &manifest)]);
    setup.origin("shelf", "https://github.com/acme/shelf");
    let (exit, document, needs) = streams(&setup, &["needs", "--repo", "shelf"]);
    assert_eq!(exit, 0, "{document}");
    for (stream, text) in &needs {
        for refused in ["FAKESECRET83", "FAKEPASS88", "op://"] {
            assert!(!text.contains(refused), "{refused} in {stream}: {text}");
        }
    }
    let printed = document.to_string();
    for token in [
        "ghp_FAKETOKEN82contract",
        "FAKETOKEN89token",
        "ghp_faketoken90name",
        "tok_FAKETOKEN91portABCdef0123456789",
    ] {
        assert!(printed.contains(token), "{token} is not printed: {printed}");
    }
    let program = "/nonexistent/fakeprogram92/tok_FAKETOKEN92programABCdef";
    setup.repository(
        "spool",
        &[(
            "mxv.toml",
            &format!("[processes.web]\nargv = [\"{program}\"]\n"),
        )],
    );
    let _ = setup.workspace(&["spool"]);
    let started = said(&setup, &["up", "-w", "triage", "--no-input"]);
    assert!(
        started.contains("FAKETOKEN92program"),
        "the missing program is not printed: {started}"
    );
}
