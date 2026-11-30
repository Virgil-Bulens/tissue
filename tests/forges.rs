mod support;
use serde_json::json;
use support::{Server, raw_issue};
use tissue::{
    config,
    forges::{self, Forge, Forges},
    models::Issue,
};

#[tokio::test]
async fn issue_search_pagination_scope_and_auth_for_both_forges() {
    for kind in ["github", "forgejo", "gitea"] {
        let github = kind == "github";
        let limit = if github { 100 } else { 50 };
        let server = Server::new(move |r| {
            let page = r.query().get("page").unwrap().parse::<u64>().unwrap();
            let items: Vec<_> = if page == 1 {
                (1..=limit).map(raw_issue).collect()
            } else {
                vec![raw_issue(limit + 1)]
            };
            (
                200,
                if github {
                    json!({"items":items})
                } else {
                    json!(items)
                },
            )
        });
        let query = if github {
            "is:issue is:open user:me"
        } else {
            "owner=me&created=true"
        };
        let config =
            config::parse(&format!("{}query='{query}'\n", server.config(kind)), None).unwrap();
        let forge = Forge::build(&config.forges[0]).await.unwrap();
        let issues = forge.list_issues().await.unwrap();
        assert_eq!(issues.len() as u64, limit + 1);
        assert_eq!(issues[0].key(), "forge:owner/repo#1");
        assert_eq!(issues[0].labels, ["ready"]);
        let requests = server.requests.lock().unwrap();
        assert_eq!(requests.len(), 2);
        let request = &requests[0];
        assert_eq!(
            request.headers["authorization"],
            if github {
                "Bearer test-token"
            } else {
                "token test-token"
            }
        );
        let params = request.query();
        if github {
            assert!(request.path.starts_with("/search/issues?"));
            assert_eq!(params["q"], query);
            assert_eq!(request.headers["x-github-api-version"], "2022-11-28");
        } else {
            assert!(request.path.starts_with("/api/v1/repos/issues/search?"));
            assert_eq!(params["owner"], "me");
            assert_eq!(params["created"], "true");
            assert_eq!(params["type"], "issues");
            assert_eq!(params["state"], "open");
        }
    }
}

#[tokio::test]
async fn comments_are_paginated_and_writes_have_correct_payloads() {
    for kind in ["github", "forgejo"] {
        let limit = if kind == "github" { 100 } else { 50 };
        let server = Server::new(move |r| {
            if r.method == "PATCH" {
                return (200, json!({}));
            }
            if r.method == "POST" {
                return (
                    201,
                    json!({"user":{"login":"alice"},"created_at":"2026-10-01T12:00:00Z","body":r.body["body"]}),
                );
            }
            let count = if r.query()["page"] == "1" { limit } else { 1 };
            (200, json!((0..count).map(|n| json!({"user":{"login":"reviewer"},"created_at":"2026-10-01T12:00:00Z","body":format!("comment {n}")})).collect::<Vec<_>>()))
        });
        let config = config::parse(&server.config(kind), None).unwrap();
        let forge = Forge::build(&config.forges[0]).await.unwrap();
        let issue = Issue::from_key("forge:owner/repo#7").unwrap();
        assert_eq!(forge.comments(&issue).await.unwrap().len(), limit + 1);
        assert_eq!(
            forge
                .add_comment(&issue, "approved report")
                .await
                .unwrap()
                .body,
            "approved report"
        );
        forge.set_state(&issue, "closed").await.unwrap();
        forge.set_state(&issue, "open").await.unwrap();
        let requests = server.requests.lock().unwrap();
        assert_eq!(requests[2].body, json!({"body":"approved report"}));
        assert_eq!(requests[3].body, json!({"state":"closed"}));
        assert_eq!(requests[4].body, json!({"state":"open"}));
    }
}

#[tokio::test]
async fn create_maps_labels_and_preserves_fallback_text() {
    for kind in ["github", "forgejo"] {
        let server = Server::new(|r| {
            if r.method == "GET" {
                return (200, json!([{"name":"ready","id":3},{"name":"p2","id":4}]));
            }
            (
                201,
                json!({"number":8,"title":null,"body":null,"user":null,"labels":null,"comments":null,"updated_at":null,"created_at":null}),
            )
        });
        let config = config::parse(&server.config(kind), None).unwrap();
        let forge = Forge::build(&config.forges[0]).await.unwrap();
        let issue = forge
            .create_issue(
                "owner/repo",
                "Title",
                "Body",
                &["Ready".into(), "p2".into()],
            )
            .await
            .unwrap();
        assert_eq!(issue.title, "Title");
        assert_eq!(issue.body, "Body");
        assert_eq!(issue.repo, "owner/repo");
        assert_eq!(issue.author, "?");
        assert_eq!(issue.created.timestamp(), 0);
        {
            let requests = server.requests.lock().unwrap();
            let request = requests.last().unwrap();
            assert_eq!(
                request.body["labels"],
                if kind == "github" {
                    json!(["Ready", "p2"])
                } else {
                    json!([3, 4])
                }
            );
        }
        if kind == "forgejo" {
            assert!(
                forge
                    .create_issue("owner/repo", "Title", "", &["missing".into()])
                    .await
                    .is_err()
            );
            assert_eq!(
                server
                    .requests
                    .lock()
                    .unwrap()
                    .iter()
                    .filter(|r| r.method == "POST")
                    .count(),
                1
            );
        }
    }
}

#[tokio::test]
async fn repository_discovery_and_forbidden_scope_behavior() {
    for kind in ["github", "forgejo"] {
        let server = Server::new(|_| {
            (
                200,
                json!([
                    {"full_name":"a/empty","permissions":{"push":true}},
                    {"full_name":"a/read-only","permissions":{"push":false}},
                    {"full_name":"a/unspecified"},
                ]),
            )
        });
        let config = config::parse(&server.config(kind), None).unwrap();
        assert_eq!(
            Forge::build(&config.forges[0])
                .await
                .unwrap()
                .list_repos()
                .await
                .unwrap(),
            ["a/empty"]
        );
        let (index, errors) = forges::fetch_repos(&config, &Forges::connect(&config).await).await;
        assert!(errors.is_empty());
        assert_eq!(index["a/empty"], ["forge"]);
    }
    for status in [403, 500] {
        let server = Server::new(move |_| (status, json!({"message":"no"})));
        let config = config::parse(&server.config("forgejo"), None).unwrap();
        let result = Forge::build(&config.forges[0])
            .await
            .unwrap()
            .list_repos()
            .await;
        if status == 403 {
            assert!(result.unwrap().is_empty());
        } else {
            assert!(result.is_err());
        }
        let config = config::parse(&server.config("github"), None).unwrap();
        assert!(
            Forge::build(&config.forges[0])
                .await
                .unwrap()
                .list_repos()
                .await
                .is_err()
        );
    }
}

#[tokio::test]
async fn partial_forge_errors_do_not_hide_good_issues() {
    let good = Server::new(|_| (200, json!([raw_issue(1)])));
    let bad = Server::new(|_| (500, json!({"message":"down"})));
    let text = format!(
        "{}{}",
        good.config("forgejo"),
        bad.config("forgejo")
            .replace("name='forge'", "name='failed'")
    );
    let config = config::parse(&text, None).unwrap();
    let inbox = forges::fetch_all(&config, &Forges::connect(&config).await).await;
    assert_eq!(inbox.issues.len(), 1);
    assert_eq!(inbox.errors.len(), 1);
    assert!(inbox.failed_forges.contains("failed"));
}

#[tokio::test]
async fn malformed_payloads_and_unknown_adapters_fail_explicitly() {
    let server = Server::new(|_| (200, json!({"unexpected":"shape"})));
    let config = config::parse(&server.config("forgejo"), None).unwrap();
    let forge = Forge::build(&config.forges[0]).await.unwrap();
    assert!(forge.list_issues().await.is_err());
    assert!(
        forge
            .comments(&Issue::from_key("forge:a/b#1").unwrap())
            .await
            .is_err()
    );
    assert!(forge.list_repos().await.is_err());
    let config = config::parse(&server.config("unknown"), None).unwrap();
    assert!(Forge::build(&config.forges[0]).await.is_err());
}

#[tokio::test]
async fn connect_reads_each_token_once_and_never_two_at_once() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().display();
    // mkdir fails while another token_cmd holds the lock, so a concurrent
    // run fails its forge instead of passing unnoticed.
    let token = |name: &str| {
        format!(
            "sh -c 'mkdir {dir}/lock || exit 1; echo {name} >> {dir}/log; sleep 0.2; rmdir {dir}/lock; echo token-{name}'"
        )
    };
    let entry = |name: &str, command: &str| {
        format!(
            "[[forge]]\nname='{name}'\nkind='forgejo'\nurl='http://127.0.0.1:1'\ntoken_cmd=\"{command}\"\n"
        )
    };
    let text = [
        entry("a", &token("a")),
        entry("b", &token("b")),
        entry("bad", "false"),
        entry("a", &token("duplicate")),
    ]
    .concat();
    let config = config::parse(&text, None).unwrap();
    let forges = Forges::connect(&config).await;
    assert_eq!(
        std::fs::read_to_string(temp.path().join("log")).unwrap(),
        "a\nb\n"
    );
    assert!(forges.get("a").is_ok());
    assert!(forges.get("b").is_ok());
    let error = format!("{:#}", forges.get("bad").err().unwrap());
    assert!(error.contains("token_cmd failed"), "{error}");
    let error = format!("{:#}", forges.get("missing").err().unwrap());
    assert!(error.contains("no forge named 'missing'"), "{error}");
    assert!(Forges::default().get("a").is_err());
}

#[tokio::test]
async fn retry_reads_only_the_tokens_that_failed() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().display();
    // "good" always works. "flaky" fails until the file `ready` exists.
    let good = format!("sh -c 'echo good >> {dir}/log; echo token-good'");
    let flaky = format!("sh -c 'echo flaky >> {dir}/log; test -e {dir}/ready && echo token-flaky'");
    let text = format!(
        "[[forge]]\nname='good'\nkind='forgejo'\nurl='http://127.0.0.1:1'\ntoken_cmd=\"{good}\"\n\
         [[forge]]\nname='flaky'\nkind='forgejo'\nurl='http://127.0.0.1:1'\ntoken_cmd=\"{flaky}\"\n"
    );
    let config = config::parse(&text, None).unwrap();
    let log = || std::fs::read_to_string(temp.path().join("log")).unwrap();

    let first = Forges::connect(&config).await;
    assert_eq!(log(), "good\nflaky\n");
    assert!(first.failed());
    assert!(first.get("good").is_ok());
    assert!(first.get("flaky").is_err());

    // Still failing: only the failed forge runs its token_cmd again.
    let second = first.retry(&config).await;
    assert_eq!(log(), "good\nflaky\nflaky\n");
    assert!(second.failed());

    std::fs::write(temp.path().join("ready"), "").unwrap();
    let third = second.retry(&config).await;
    assert_eq!(log(), "good\nflaky\nflaky\nflaky\n");
    assert!(!third.failed());
    assert!(third.get("flaky").is_ok());

    // Nothing failed: a retry runs no token_cmd at all.
    let fourth = third.retry(&config).await;
    assert_eq!(log(), "good\nflaky\nflaky\nflaky\n");
    assert!(!fourth.failed());
    assert!(!Forges::default().failed());
}
