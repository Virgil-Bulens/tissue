use clap::Parser;
use serde_json::json;
use std::{collections::BTreeMap, ffi::OsStr, fs, path::Path};
use tissue::{
    agent::{self, Mode, Task},
    cli, config, forges,
    models::{Comment, Issue, Sort, from_repo_key, parse_time, valid_repo},
    mux::Backend,
    process, ui, worktree,
};

const MINIMAL: &str =
    "[[forge]]\nname='forge'\nkind='forgejo'\nurl='https://forge.example.org/'\ntoken_cmd='true'\n";
const HARNESSES: &str = "[agent]\ndefault='pi'\n[agent.harnesses.claude]\nkey='c'\ncommand='just d {prompt}'\n[agent.harnesses.copilot]\nkey='g'\ncommand='copilot -i {prompt}'\n[agent.harnesses.pi]\ncommand='pi {prompt}'\n";

fn issue() -> Issue {
    let mut issue = Issue::from_key("forge:acme/home-server#40").unwrap();
    issue.title = "Health data warehouse".into();
    issue.body = "Ingest ring data.".into();
    issue.author = "alice".into();
    issue.labels = vec!["p2".into(), "service".into()];
    issue.url = "https://forge.example.org/acme/home-server/issues/40".into();
    issue.updated = parse_time(Some("2026-09-20T12:00:00+00:00")).unwrap();
    issue.created = issue.updated;
    issue
}

#[test]
fn keys_and_repository_validation() {
    let issue = issue();
    assert_eq!(issue.key(), "forge:acme/home-server#40");
    assert_eq!(issue.short_repo(), "home-server");
    assert_eq!(
        from_repo_key("forge:acme/tissue").unwrap(),
        ("forge".into(), "acme/tissue".into())
    );
    for key in [
        "",
        "tissue#7",
        "forge:tissue#7",
        "forge:a/b",
        "forge:a/b#x",
        "forge:a/b/c#7",
        "forge:a/b#7 extra",
        "forge:a/b#-1",
    ] {
        assert!(Issue::from_key(key).is_err(), "{key}");
    }
    for key in ["", "tissue", "forge:tissue", "forge:a/b#7", "forge:a/b/c"] {
        assert!(from_repo_key(key).is_err(), "{key}");
    }
    for repo in ["a/b", " a/b ", "octo-org/widgets"] {
        assert!(valid_repo(repo));
    }
    for repo in ["", "a", "a/b/c", "/b", "a/", "a /b", "a/ b", "  "] {
        assert!(!valid_repo(repo));
    }
}

#[test]
fn model_json_and_timestamps() {
    let issue = issue();
    let value = serde_json::to_value(&issue).unwrap();
    assert_eq!(value["updated"], "2026-09-20T12:00:00+00:00");
    assert_eq!(value["created"], value["updated"]);
    assert_eq!(serde_json::from_value::<Issue>(value).unwrap(), issue);
    assert_eq!(parse_time(None).unwrap().timestamp(), 0);
    assert_eq!(parse_time(Some("")).unwrap().timestamp(), 0);
    assert!(parse_time(Some("nonsense")).is_err());
    assert_eq!(
        parse_time(Some("2026-10-01T12:00:00Z"))
            .unwrap()
            .timestamp(),
        1790856000
    );
}

#[test]
fn filters_and_writable_repository_mapping() {
    let config = config::parse(
        &format!("{MINIMAL}[filters]\nhide_authors=['Renovate']\n"),
        None,
    )
    .unwrap();
    let mut issue = issue();
    assert!(forges::visible(&issue, &config));
    issue.author = "renovate".into();
    assert!(!forges::visible(&issue, &config));
    issue.author = "alice".into();
    issue.is_pull = true;
    assert!(!forges::visible(&issue, &config));
    let config = config::parse(&format!("{MINIMAL}[filters]\nhide_pulls=false\n"), None).unwrap();
    assert!(forges::visible(&issue, &config));
    assert_eq!(
        forges::push_repos(&[
            json!({"full_name":"a/one","permissions":{"push":true}}),
            json!({"full_name":"a/two","permissions":{"push":false}}),
            json!({"full_name":"a/three"}),
            json!({"permissions":{"push":true}}),
        ]),
        vec!["a/one"]
    );
}

#[test]
fn config_defaults_and_source_diagnostics() {
    let config = config::parse(MINIMAL, None).unwrap();
    assert_eq!(config.forges.len(), 1);
    assert_eq!(config.forges[0].url, "https://forge.example.org");
    assert!(config.source.is_none());
    assert_eq!(config.ready_labels, vec!["ready"]);
    assert_eq!(config.brief_instruction, None);
    assert_eq!(Task::from_config(&config), Task::BuiltIn);
    let config = config::parse(
        &format!("{MINIMAL}[agent]\nbrief_instruction='Read /x/SKILL.md.'\n"),
        None,
    )
    .unwrap();
    assert_eq!(
        config.brief_instruction.as_deref(),
        Some("Read /x/SKILL.md.")
    );
    assert_eq!(
        Task::from_config(&config),
        Task::Instruction("Read /x/SKILL.md.")
    );
    for bad in [
        "brief_instruction=' '",
        "brief_instruction=''",
        "brief_instruction=3",
    ] {
        assert!(config::parse(&format!("{MINIMAL}[agent]\n{bad}\n"), None).is_err());
    }
    let config = config::parse(MINIMAL, None).unwrap();
    // Without workspace_root, tissue works under the XDG data home.
    let root = default_root();
    assert_eq!(config.workspace_root, root);
    assert_eq!(
        config.repo_path("unknown/repo").unwrap(),
        root.join("repos/repo")
    );
    assert_eq!(
        config.checkout("unknown/repo").unwrap(),
        config::Checkout::Default(root.join("repos/repo"))
    );
    for unsafe_repo in [
        "unknown/..",
        "unknown/.",
        "unknown/",
        "norepo",
        "a/b/c",
        "a/x y",
        "a/\u{e9}",
    ] {
        assert!(config.checkout(unsafe_repo).is_err(), "{unsafe_repo}");
    }
    assert_eq!(
        config.forges[0].clone_url("alice/tissue").unwrap(),
        "https://forge.example.org/alice/tissue.git"
    );
    let github = config::ForgeConfig {
        name: "github".into(),
        kind: "github".into(),
        url: "https://api.github.com".into(),
        token_cmd: "true".into(),
        query: String::new(),
    };
    assert_eq!(
        github.clone_url("octo-org/widgets").unwrap(),
        "https://github.com/octo-org/widgets.git"
    );
    assert_eq!(config.worktree_root(), root.join("worktrees"));
    assert_eq!(config.brief_dir(), root.join("tmp/tissue"));
    assert!(
        format!(
            "{:#}",
            config::parse("", Some("/scope/config.toml".into())).unwrap_err()
        )
        .contains("/scope/config.toml")
    );
    assert!(
        format!(
            "{:#}",
            config::parse("this is not toml [[[", None).unwrap_err()
        )
        .contains("Invalid TOML")
    );
    assert!(config::parse("[[forge]]\nname='forge'\n", None).is_err());
    assert!(config::parse("forge=[]", None).is_err());
    for entry in ["agent='bad'\n", "filters='bad'\n"] {
        assert!(config::parse(&format!("{entry}{MINIMAL}"), None).is_err());
    }
    assert!(config::parse(&format!("{MINIMAL}[filters]\nhide_pulls='false'\n"), None).is_err());
}

#[test]
fn harness_configuration_and_validation() {
    let config = config::parse(&format!("{MINIMAL}{HARNESSES}"), None).unwrap();
    assert_eq!(
        config
            .harnesses
            .iter()
            .map(|h| h.name.as_str())
            .collect::<Vec<_>>(),
        ["claude", "copilot", "pi"]
    );
    assert_eq!(config.harnesses[2].key, 'p');
    assert_eq!(config.harness().name, "pi");
    let config = config::parse(
        &format!("{MINIMAL}{}", HARNESSES.replace("default='pi'\n", "")),
        None,
    )
    .unwrap();
    assert_eq!(config.harness().name, "claude");
    let config = config::parse(
        &format!("{MINIMAL}[agent]\ncommand='just d {{prompt}}'\n"),
        None,
    )
    .unwrap();
    assert_eq!(config.harness().name, "default");
    assert_eq!(config.harness().command, "just d {prompt}");
    for text in [
        HARNESSES.replace("key='g'", "key='c'"),
        HARNESSES.replace("key='g'", "key='gh'"),
        HARNESSES.replace("key='g'", "key=' '"),
        HARNESSES.replace("command='pi {prompt}'", "command='pi'"),
        HARNESSES.replace("command='pi {prompt}'", ""),
        HARNESSES.replace("default='pi'", "default='unknown'"),
        "[agent]\nharnesses='wrong'".into(),
    ] {
        assert!(
            config::parse(&format!("{MINIMAL}{text}"), None).is_err(),
            "{text}"
        );
    }
}

#[test]
fn save_validates_without_destroying_edits() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("config.toml");
    let saved = config::save(&path, MINIMAL).unwrap();
    assert_eq!(saved.source.as_deref(), Some(path.as_path()));
    assert_eq!(config::load(Some(&path)).unwrap().forges, saved.forges);
    assert!(config::save(&path, "wrong = [[[").is_err());
    assert_eq!(fs::read_to_string(&path).unwrap(), MINIMAL);
}

#[test]
fn remote_urls_and_git_roots() {
    for (url, host, repo) in [
        (
            "git@forge.example.org:alice/tissue.git",
            "forge.example.org",
            "alice/tissue",
        ),
        (
            "git@forge.example.org:alice/tissue",
            "forge.example.org",
            "alice/tissue",
        ),
        (
            "ssh://git@forge.example.org:2222/alice/tissue.git",
            "forge.example.org",
            "alice/tissue",
        ),
        (
            "https://github.com/octo-org/widgets",
            "github.com",
            "octo-org/widgets",
        ),
    ] {
        assert_eq!(
            config::parse_remote_url(url),
            Some((host.into(), repo.into()))
        );
    }
    for url in ["", "nonsense", "git@host:onlyname"] {
        assert!(config::parse_remote_url(url).is_none());
    }
    let mut config = config::parse(MINIMAL, None).unwrap();
    config.forges[0].kind = "github".into();
    config.forges[0].url = "https://api.github.com".into();
    assert_eq!(config.forges[0].host().unwrap(), "github.com");
    let temp = tempfile::tempdir().unwrap();
    let sub = temp.path().join("sub");
    fs::create_dir(&sub).unwrap();
    assert!(config::find_git_root(&sub).is_none());
    fs::write(temp.path().join(".git"), "gitdir: /somewhere").unwrap();
    assert_eq!(config::find_git_root(&sub).unwrap(), temp.path());
    let paths = config::candidate_paths(&sub);
    assert_eq!(
        &paths[..2],
        [sub.join("config.toml"), temp.path().join("config.toml")]
    );
    assert_eq!(
        config::candidate_paths(temp.path())
            .iter()
            .filter(|p| *p == &temp.path().join("config.toml"))
            .count(),
        1
    );
}

#[test]
fn repo_index_overrides_discovery() {
    let mut config = config::parse(MINIMAL, None).unwrap();
    config.repo_forges.insert("z/repo".into(), "forge".into());
    let index = forges::repo_index(
        &config,
        BTreeMap::from([
            ("a/empty".into(), vec!["forge".into()]),
            ("z/repo".into(), vec!["github".into(), "forge".into()]),
            ("same/name".into(), vec!["github".into(), "forge".into()]),
        ]),
    );
    assert_eq!(index["z/repo"], vec!["forge"]);
    assert_eq!(index["same/name"], vec!["github", "forge"]);
    assert_eq!(
        index.keys().map(String::as_str).collect::<Vec<_>>(),
        ["a/empty", "same/name", "z/repo"]
    );
}

#[test]
fn sort_cycle_filter_and_stable_ties() {
    let mut a = issue();
    a.number = 31;
    a.repo = "alice/tissue".into();
    let mut b = issue();
    b.number = 121;
    b.repo = "Acme/home-server".into();
    b.updated = parse_time(Some("2026-09-25T00:00:00Z")).unwrap();
    b.created = parse_time(Some("2026-08-01T00:00:00Z")).unwrap();
    let mut c = issue();
    c.number = 4;
    c.repo = "acme/aerial-web".into();
    c.updated = parse_time(Some("2026-09-10T00:00:00Z")).unwrap();
    c.created = parse_time(Some("2026-10-01T00:00:00Z")).unwrap();
    let original = vec![a, b, c];
    for (sort, expected) in [
        (Sort::Updated, vec![121, 31, 4]),
        (Sort::Created, vec![4, 31, 121]),
        (Sort::Repo, vec![4, 121, 31]),
        (Sort::Number, vec![4, 31, 121]),
    ] {
        let mut sorted = original.clone();
        sort.apply(&mut sorted);
        assert_eq!(
            sorted.iter().map(|i| i.number).collect::<Vec<_>>(),
            expected
        );
    }
    assert!(original[1].matches("ACME service"));
    assert!(!original[1].matches("acme missing"));
    let mut sort = Sort::default();
    for name in ["repo", "number", "created", "updated"] {
        sort = sort.next();
        assert_eq!(sort.name(), name);
    }
    let mut tie = vec![issue(), issue()];
    tie[1].title = "second".into();
    Sort::Updated.apply(&mut tie);
    assert_eq!(tie[1].title, "second");
}

#[test]
fn briefs_preserve_modes_threads_and_approval_gates() {
    let issue = issue();
    let comment = Comment {
        author: "reviewer".into(),
        created: issue.created,
        body: "Scope review.".into(),
    };
    for (mode, name) in [(Mode::Scope, "scope"), (Mode::Ready, "ready")] {
        let ready = mode == Mode::Ready;
        let text = agent::brief_text(
            &issue,
            std::slice::from_ref(&comment),
            Path::new("/repo"),
            mode,
            Task::BuiltIn,
        );
        assert!(text.contains(&issue.url));
        assert!(text.contains("- Key: forge:acme/home-server#40\n"));
        assert!(text.contains(&format!("- Mode: {name}\n")));
        assert!(text.contains("Ingest ring data."));
        assert!(text.contains("Scope review."));
        assert!(text.contains("## Comments (1)"));
        assert!(text.contains("tissue --comment forge:acme/home-server#40 --body-file"));
        assert!(text.contains("After the user approves the exact text, post it:"));
        assert!(text.contains("tissue --close forge:acme/home-server#40"));
        assert_eq!(text.contains("agree the scope with the user"), !ready);
        assert_eq!(text.contains("Do the work that the issue asks for"), ready);

        // With brief_instruction, the brief holds the data only. The seed
        // prompt carries the instruction, apart from text by other people.
        let instruction = "Read /skills/issue-handoff/SKILL.md and follow it.";
        let text = agent::brief_text(
            &issue,
            std::slice::from_ref(&comment),
            Path::new("/repo"),
            mode,
            Task::Instruction(instruction),
        );
        assert!(text.contains(&issue.url));
        assert!(text.contains("- Key: forge:acme/home-server#40\n"));
        assert!(text.contains(&format!("- Mode: {name}\n")));
        assert!(text.contains("- Worktree: /repo\n"));
        assert!(!text.contains("Local checkout"));
        assert!(text.contains("Ingest ring data."));
        assert!(text.ends_with(
            "## Comments (1)\n\n### reviewer — 2026-09-20 12:00 UTC\n\nScope review.\n"
        ));
        assert!(!text.contains("## Your task"));
        assert!(!text.contains("SKILL.md"));
        assert!(!text.contains("tissue --comment"));
        assert!(!text.contains("tissue --close"));
        assert!(!text.contains("agree the scope"));
        assert!(!text.contains("Do the work"));
    }
    // write_brief takes the mode from ready_labels and the task from the config.
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().display();
    let scope_text = "agree the scope with the user";
    let work_text = "Do the work that the issue asks for";
    let instruction = "## Issue body";
    let instructed = "brief_instruction='Follow /s.md.'\n";
    let specced = "ready_labels=['specced']\n";
    for (extra, label, mode, task) in [
        ("", None, "scope", scope_text),
        ("", Some("ready"), "ready", work_text),
        (specced, Some("ready"), "scope", scope_text),
        (specced, Some("specced"), "ready", work_text),
        (instructed, None, "scope", instruction),
        (instructed, Some("ready"), "ready", instruction),
    ] {
        let config = config::parse(
            &format!("{MINIMAL}[agent]\nworkspace_root='{root}'\n{extra}"),
            None,
        )
        .unwrap();
        let mut subject = issue.clone();
        subject.labels = label.into_iter().map(String::from).collect();
        let path = agent::write_brief(&subject, &[], &config, Path::new("/repo")).unwrap();
        assert!(path.starts_with(temp.path().join("tmp/tissue")));
        let text = fs::read_to_string(&path).unwrap();
        assert!(
            text.contains(&format!("- Mode: {mode}\n")),
            "{extra} {label:?}"
        );
        assert!(text.contains(task), "{extra} {label:?}");
        assert_eq!(text.contains("tissue --close"), task != instruction);
        assert_eq!(text.contains("## Your task"), task != instruction);
        assert!(!text.contains("Follow /s.md."));
    }
    let mut labelled = issue.clone();
    labelled.labels = vec!["Ready".into()];
    let ready_labels = vec!["ready".to_owned()];
    assert_eq!(Mode::of(&issue, &ready_labels), Mode::Scope);
    assert_eq!(Mode::of(&labelled, &ready_labels), Mode::Ready);
    assert!(!agent::is_ready(&issue, &["ready".into()]));
    let mut issue = issue;
    issue.labels = vec!["Ready".into()];
    assert!(agent::is_ready(&issue, &["ready".into()]));
    assert!(!agent::is_ready(&issue, &["specced".into()]));
    issue.labels = vec!["specced".into()];
    assert!(agent::is_ready(&issue, &["specced".into()]));
    issue.labels = vec!["PRÊT".into()];
    assert!(agent::is_ready(&issue, &["prêt".into()]));
}

#[test]
fn command_quoting_slug_and_labels() {
    let path = Path::new("/tmp/a'b brief.md");
    let command = agent::build_command("copilot -i {prompt}", path, Task::BuiltIn).unwrap();
    assert_eq!(
        shlex::split(&command).unwrap()[2],
        "Read /tmp/a'b brief.md and follow the task section at the end of it."
    );
    assert!(!command.contains("work the issue"));
    // The instruction rides in the seed prompt, on one line.
    let task = Task::Instruction("  Read /s/SKILL.md\n  and follow it.\n");
    let command = agent::build_command("pi {prompt}", path, task).unwrap();
    assert_eq!(
        shlex::split(&command).unwrap(),
        [
            "pi",
            "Read the issue brief at /tmp/a'b brief.md. Read /s/SKILL.md and follow it."
        ]
    );
    assert!(!command.contains('\n'));
    // Only line breaks fold; the spaces inside a line stay.
    let task = Task::Instruction("Run printf 'a  b'\r\n\n  then stop.");
    let command = agent::build_command("pi {prompt}", path, task).unwrap();
    assert!(command.contains("Run printf '\"'\"'a  b'\"'\"' then stop."));
    // A line break in the brief path is an error, not a panic.
    let broken = Path::new("/tmp/a\nb/brief.md");
    assert!(agent::build_command("pi {prompt}", broken, Task::BuiltIn).is_err());
    assert!(agent::build_command("pi {prompt}", broken, task).is_err());
    assert!(agent::build_command("just d", path, Task::BuiltIn).is_err());
    assert!(agent::build_command("just d", path, task).is_err());
    assert_eq!(
        agent::slug("Health data warehouse: Colmi R02!", 32),
        "health-data-warehouse-colmi-r02"
    );
    assert_eq!(agent::slug("", 32), "issue");
    assert!(!agent::slug("a/b/c", 32).contains('/'));
    let mut issue = issue();
    assert_eq!(agent::tab_label(&issue, 32), "#40 Health data warehouse");
    issue.title = "a\n b\tc".into();
    assert_eq!(agent::tab_label(&issue, 32), "#40 a b c");
    issue.title = "a very long issue title that must not overflow".into();
    let label = agent::tab_label(&issue, 32);
    assert!(label.chars().count() <= 32);
    assert!(label.ends_with('…'));
    assert_eq!(agent::tab_label(&issue, 3), "#40");
    issue.title = "   ".into();
    assert_eq!(agent::tab_label(&issue, 32), "#40");
}

#[test]
fn brief_writing_and_legacy_atomic_link_storage() {
    let temp = tempfile::tempdir().unwrap();
    let mut config = config::parse(MINIMAL, None).unwrap();
    config.workspace_root = temp.path().into();
    let mut issue = issue();
    let path = agent::write_brief(&issue, &[], &config, Path::new("/isolated/repo")).unwrap();
    assert!(
        fs::read_to_string(&path)
            .unwrap()
            .contains("Explore `/isolated/repo` read-only.")
    );
    issue.labels = vec!["ready".into()];
    agent::write_brief(&issue, &[], &config, Path::new("/isolated/repo")).unwrap();
    assert!(
        !fs::read_to_string(&path)
            .unwrap()
            .contains("agree the scope")
    );
    let state = temp.path().join("links.json");
    fs::write(
        &state,
        r#"{"k":{"issue_key":"k","pane_id":"p","tab_id":"t","brief":"b","created":"c"}}"#,
    )
    .unwrap();
    let legacy = &agent::load_links(&state).unwrap()["k"];
    assert_eq!(legacy.harness, "");
    assert_eq!(legacy.backend, Backend::Herdr);
    assert_eq!(legacy.session_id, "");
    let link = agent::Link {
        issue_key: issue.key(),
        backend: Backend::Rex,
        session_id: "session:1".into(),
        pane_id: "w1:p1".into(),
        tab_id: "w1:t1".into(),
        brief: path.display().to_string(),
        created: "now".into(),
        harness: "pi".into(),
    };
    agent::save_link(&link, &state).unwrap();
    let links = agent::load_links(&state).unwrap();
    assert_eq!(links.len(), 2);
    assert_eq!(links[&issue.key()], link);
    fs::write(&state, "invalid json").unwrap();
    assert!(agent::save_link(&link, &state).is_err());
    assert_eq!(fs::read_to_string(&state).unwrap(), "invalid json");
    assert!(
        agent::load_links(&temp.path().join("missing"))
            .unwrap()
            .is_empty()
    );
}

#[test]
fn cli_argument_compatibility() {
    let args = cli::Args::try_parse_from(["tissue"]).unwrap();
    assert!(args.new.is_none());
    let args = cli::Args::try_parse_from(["tissue", "--new", "--title", "Add a thing"]).unwrap();
    assert_eq!(args.new.as_deref(), Some(""));
    let args = cli::Args::try_parse_from([
        "tissue",
        "--new",
        "forge:a/b",
        "--title",
        "Title",
        "--label",
        "ready",
        "--label",
        "p2",
    ])
    .unwrap();
    assert_eq!(args.new.as_deref(), Some("forge:a/b"));
    assert_eq!(args.label, ["ready", "p2"]);
    let args = cli::Args::try_parse_from(["tissue", "--close", "#40"]).unwrap();
    assert_eq!(args.close.as_deref(), Some("#40"));
    let args =
        cli::Args::try_parse_from(["tissue", "--comment", "forge:a/b#1", "--body-file", "-"])
            .unwrap();
    assert_eq!(args.body_file.as_deref(), Some("-"));
}

#[test]
fn config_seeding_and_body_files() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("nested/config.toml");
    cli::init_config(&path).unwrap();
    assert!(config::load(Some(&path)).is_ok());
    fs::write(&path, "# local edit").unwrap();
    cli::init_config(&path).unwrap();
    assert_eq!(fs::read_to_string(&path).unwrap(), "# local edit");
    assert_eq!(
        cli::read_body(path.to_str().unwrap()).unwrap(),
        "# local edit"
    );
    assert!(cli::read_body(temp.path().join("missing").to_str().unwrap()).is_err());
}

#[test]
fn detail_has_full_thread_and_distinct_loading_errors() {
    let mut issue = issue();
    issue.comment_count = 2;
    assert!(ui::detail_markdown(&issue, None, None).contains("Loading 2 comments"));
    assert!(ui::detail_markdown(&issue, Some(&[]), None).contains("No comments"));
    let comments = [
        Comment {
            author: "a".into(),
            created: issue.created,
            body: "one".into(),
        },
        Comment {
            author: "b".into(),
            created: issue.created,
            body: "two".into(),
        },
    ];
    let detail = ui::detail_markdown(&issue, Some(&comments), None);
    assert!(detail.contains("one") && detail.contains("two"));
    let detail = ui::detail_markdown(&issue, None, Some("connection failed"));
    assert!(detail.contains("connection failed") && detail.contains("retry"));
    assert!(!detail.contains("No comments"));
}

#[tokio::test]
async fn tokens_and_process_errors() {
    assert_eq!(
        process::token("printf 'token\\nignored\\n'").await.unwrap(),
        "token"
    );
    assert_eq!(process::token("printf '%s' 'a b'").await.unwrap(), "a b");
    for command in [
        "true",
        "false",
        "missing-tissue-command",
        "printf 'unclosed",
        "",
    ] {
        assert!(process::token(command).await.is_err(), "{command}");
    }
    assert!(process::run("sleep", &["2"], 0).await.is_err());
}

#[test]
fn closed_detection_skips_failed_forges() {
    let a = issue();
    let mut b = a.clone();
    b.forge = "github".into();
    assert_eq!(
        worktree::disappeared(
            &[a.clone(), b.clone()],
            std::slice::from_ref(&a),
            &std::collections::HashSet::new()
        ),
        [b.clone()]
    );
    assert!(
        worktree::disappeared(
            &[a.clone(), b],
            &[a],
            &std::collections::HashSet::from(["github".into()])
        )
        .is_empty()
    );
}

#[test]
fn example_config_parses_and_is_generic() {
    let config = config::parse(config::EXAMPLE, None).unwrap();
    assert_eq!(
        config
            .forges
            .iter()
            .map(|f| f.name.as_str())
            .collect::<Vec<_>>(),
        ["forge", "github", "codeberg"]
    );
    assert_eq!(config.default_harness, "claude");
    assert!(config.repo_paths.is_empty());
    assert!(config.repo_forges.is_empty());
    assert_eq!(config.workspace_root, default_root());
    assert!(!config::EXAMPLE.contains("\nworkspace_root"));
    for personal in ["/workspaces/", "Virgil", "sad_brahmagupta"] {
        assert!(!config::EXAMPLE.contains(personal), "{personal}");
    }
}

/// `$XDG_DATA_HOME/tissue`, or `$HOME/.local/share/tissue`, as the XDG Base
/// Directory specification defines the data home.
fn default_root() -> std::path::PathBuf {
    match std::env::var("XDG_DATA_HOME") {
        Ok(dir) if !dir.is_empty() => Path::new(&dir).join("tissue"),
        _ => Path::new(&std::env::var("HOME").unwrap()).join(".local/share/tissue"),
    }
}

#[test]
fn rex_wins_over_herdr_and_an_empty_variable_selects_nothing() {
    let rex = Some(OsStr::new("block:1"));
    let herdr = Some(OsStr::new("w1"));
    let empty = Some(OsStr::new(""));
    for (rex_block, herdr_workspace, expected) in [
        (None, None, None),
        (None, empty, None),
        (None, herdr, Some(Backend::Herdr)),
        (empty, None, None),
        (empty, empty, None),
        (empty, herdr, Some(Backend::Herdr)),
        (rex, None, Some(Backend::Rex)),
        (rex, empty, Some(Backend::Rex)),
        (rex, herdr, Some(Backend::Rex)),
    ] {
        assert_eq!(Backend::select(rex_block, herdr_workspace), expected);
    }
}
