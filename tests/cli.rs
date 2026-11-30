mod support;
use serde_json::json;
use std::{
    fs,
    io::Write,
    process::{Command, Output, Stdio},
};
use support::{Server, raw_issue};

fn command(dir: &std::path::Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_tissue"));
    command
        .current_dir(dir)
        .env("HOME", dir)
        .env("XDG_CONFIG_HOME", dir.join("user-config"))
        .env("XDG_STATE_HOME", dir.join("state"));
    command
}

fn run(dir: &std::path::Path, args: &[&str], input: Option<&str>) -> Output {
    let mut child = command(dir)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    if let Some(input) = input {
        child
            .stdin
            .take()
            .unwrap()
            .write_all(input.as_bytes())
            .unwrap();
    }
    child.wait_with_output().unwrap()
}

#[test]
fn version_help_init_and_configuration_errors() {
    let temp = tempfile::tempdir().unwrap();
    let out = run(temp.path(), &["--version"], None);
    assert!(out.status.success());
    assert_eq!(
        String::from_utf8(out.stdout).unwrap().trim(),
        env!("CARGO_PKG_VERSION")
    );
    let out = run(temp.path(), &["--help"], None);
    assert!(out.status.success());
    assert!(
        String::from_utf8(out.stdout)
            .unwrap()
            .contains("--init-config-repo")
    );
    assert_eq!(run(temp.path(), &["--dump"], None).status.code(), Some(2));
    assert_eq!(
        run(temp.path(), &["--init-config-repo"], None)
            .status
            .code(),
        Some(2)
    );
    assert!(run(temp.path(), &["--init-config"], None).status.success());
    let path = temp.path().join("user-config/tissue/config.toml");
    assert!(path.exists());
    fs::write(&path, "# custom\n").unwrap();
    assert!(run(temp.path(), &["--init-config"], None).status.success());
    assert_eq!(fs::read_to_string(&path).unwrap(), "# custom\n");
    fs::write(temp.path().join(".git"), "gitdir: somewhere").unwrap();
    assert!(
        run(temp.path(), &["--init-config-repo"], None)
            .status
            .success()
    );
    assert!(temp.path().join("config.toml").exists());
}

#[test]
fn dump_serializes_every_field_and_reports_partial_errors() {
    let server = Server::new(|_| (200, json!([raw_issue(9)])));
    let temp = tempfile::tempdir().unwrap();
    fs::write(temp.path().join("config.toml"), server.config("forgejo")).unwrap();
    let out = run(temp.path(), &["--dump"], None);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let value: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(value["issues"].as_array().unwrap().len(), 1);
    assert_eq!(value["issues"][0].as_object().unwrap().len(), 13);
    assert_eq!(value["issues"][0]["created"], "2026-09-01T12:00:00+00:00");
    assert_eq!(value["issues"][0]["updated"], "2026-10-01T12:00:00+00:00");
    assert!(value["errors"].as_array().unwrap().is_empty());
    let bad = Server::new(|_| (500, json!({})));
    fs::write(
        temp.path().join("config.toml"),
        format!(
            "{}{}",
            server.config("forgejo"),
            bad.config("forgejo").replace("name='forge'", "name='bad'")
        ),
    )
    .unwrap();
    let out = run(temp.path(), &["--dump"], None);
    assert_eq!(out.status.code(), Some(1));
    let value: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(value["issues"].as_array().unwrap().len(), 1);
    assert_eq!(value["errors"].as_array().unwrap().len(), 1);
}

#[test]
fn headless_writes_accept_stdin_files_and_repeated_labels() {
    let server = Server::new(|r| match r.method.as_str() {
        "POST" if r.path.ends_with("/comments") => (
            201,
            json!({"user":{"login":"alice"},"created_at":"2026-10-01T12:00:00Z","body":r.body["body"]}),
        ),
        "POST" => (201, raw_issue(10)),
        "PATCH" => (200, json!({})),
        _ => (404, json!({})),
    });
    let temp = tempfile::tempdir().unwrap();
    fs::write(temp.path().join("config.toml"), server.config("github")).unwrap();
    let body = temp.path().join("body.md");
    fs::write(&body, "file body\n").unwrap();
    for (source, input) in [("-", Some("stdin report\n")), ("body.md", None)] {
        let out = run(
            temp.path(),
            &["--comment", "forge:owner/repo#7", "--body-file", source],
            input,
        );
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(
            String::from_utf8(out.stdout)
                .unwrap()
                .contains("commented on forge:owner/repo#7 as alice")
        );
    }
    let out = run(
        temp.path(),
        &[
            "--new",
            "forge:owner/repo",
            "--title",
            "Title",
            "--body-file",
            "-",
            "--label",
            "ready",
            "--label",
            "p2",
        ],
        Some("new body"),
    );
    assert!(out.status.success());
    assert!(
        String::from_utf8(out.stdout)
            .unwrap()
            .contains("created forge:owner/repo#10")
    );
    assert!(
        run(
            temp.path(),
            &["--new", "forge:owner/repo", "--title", "Empty body"],
            None
        )
        .status
        .success()
    );
    assert!(
        run(temp.path(), &["--close", "forge:owner/repo#7"], None)
            .status
            .success()
    );
    let records = server.requests.lock().unwrap();
    assert_eq!(records[0].headers["authorization"], "Bearer test-token");
    assert!(records[0].query().is_empty());
    assert_eq!(records[0].body["body"], "stdin report\n");
    assert_eq!(records[1].body["body"], "file body\n");
    assert_eq!(
        records[2].body,
        json!({"title":"Title","body":"new body","labels":["ready","p2"]})
    );
    assert_eq!(records[3].body, json!({"title":"Empty body","body":""}));
    assert_eq!(records[4].body, json!({"state":"closed"}));
}

#[test]
fn invalid_writes_have_no_network_side_effects() {
    let server = Server::new(|_| (500, json!({})));
    let temp = tempfile::tempdir().unwrap();
    fs::write(temp.path().join("config.toml"), server.config("github")).unwrap();
    for args in [
        vec!["--new", "forge:a/b"],
        vec!["--new", "--title", "Title"],
        vec!["--new", "not-a-key", "--title", "Title"],
        vec!["--new", "unknown:a/b", "--title", "Title"],
        vec!["--close", "not-a-key"],
        vec!["--close", "unknown:a/b#1"],
        vec!["--comment", "forge:a/b#1"],
        vec!["--comment", "forge:a/b#1", "--body-file", "missing"],
    ] {
        assert_eq!(
            run(temp.path(), &args, None).status.code(),
            Some(2),
            "{args:?}"
        );
    }
    assert_eq!(
        run(
            temp.path(),
            &["--comment", "forge:a/b#1", "--body-file", "-"],
            Some("  ")
        )
        .status
        .code(),
        Some(2)
    );
    assert!(server.requests.lock().unwrap().is_empty());
}

#[test]
fn network_failures_use_exit_one_and_explicit_errors() {
    let server = Server::new(|_| (500, json!({"message":"failed"})));
    let temp = tempfile::tempdir().unwrap();
    fs::write(temp.path().join("config.toml"), server.config("github")).unwrap();
    for args in [
        vec!["--close", "forge:a/b#1"],
        vec!["--new", "forge:a/b", "--title", "Title"],
        vec!["--comment", "forge:a/b#1", "--body-file", "-"],
    ] {
        let out = run(temp.path(), &args, Some("body"));
        assert_eq!(out.status.code(), Some(1));
        assert!(String::from_utf8(out.stderr).unwrap().contains("failed on"));
    }
}

#[test]
fn recognized_repository_supports_bare_cli_keys() {
    let server = Server::new(|r| match r.method.as_str() {
        "POST" if r.path.ends_with("/comments") => {
            (201, json!({"user":{"login":"alice"},"body":r.body["body"]}))
        }
        "POST" => (201, raw_issue(10)),
        _ => (200, json!({})),
    });
    let temp = tempfile::tempdir().unwrap();
    assert!(
        Command::new("git")
            .args(["init", "-q", "-b", "main"])
            .current_dir(temp.path())
            .status()
            .unwrap()
            .success()
    );
    let text = format!(
        "{}[repos]\n'owner/repo'='{}'\n[repo_forge]\n'owner/repo'='forge'\n",
        server.config("github"),
        temp.path().display()
    );
    fs::write(temp.path().join("config.toml"), text).unwrap();
    assert!(run(temp.path(), &["--close", "#7"], None).status.success());
    assert!(
        run(
            temp.path(),
            &["--comment", "#7", "--body-file", "-"],
            Some("report")
        )
        .status
        .success()
    );
    assert!(
        run(temp.path(), &["--new", "--title", "Title"], None)
            .status
            .success()
    );
    let records = server.requests.lock().unwrap();
    assert!(records[0].path.ends_with("/repos/owner/repo/issues/7"));
    assert!(
        records[1]
            .path
            .ends_with("/repos/owner/repo/issues/7/comments")
    );
    assert!(records[2].path.ends_with("/repos/owner/repo/issues"));
}
