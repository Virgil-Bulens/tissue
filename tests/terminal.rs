mod support;
use portable_pty::{Child, CommandBuilder, MasterPty, PtySize, native_pty_system};
use serde_json::json;
use std::{
    fs,
    io::{Read, Write},
    os::unix::fs::PermissionsExt,
    path::Path,
    process::Command,
    sync::{Arc, Mutex},
    thread,
    time::{Duration, Instant},
};
use support::{Server, raw_issue};

struct Session {
    master: Box<dyn MasterPty>,
    child: Box<dyn Child + Send + Sync>,
    writer: Box<dyn Write + Send>,
    output: Arc<Mutex<Vec<u8>>>,
    reader: Option<thread::JoinHandle<()>>,
    original_termios: String,
}

fn terminal_settings(master: &dyn MasterPty) -> String {
    let settings = master.get_termios().unwrap();
    // Linux's TIOCGETS fills 19 control characters. The rest of musl's
    // larger termios structure is padding, not terminal state.
    format!(
        "{:?} {:?} {:?} {:?} {:?}",
        settings.input_flags,
        settings.output_flags,
        settings.control_flags,
        settings.local_flags,
        &settings.control_chars[..19],
    )
}

impl Session {
    fn start(dir: &Path, env: &[(&str, String)]) -> Self {
        let pair = native_pty_system()
            .openpty(PtySize {
                rows: 30,
                cols: 120,
                pixel_width: 0,
                pixel_height: 0,
            })
            .unwrap();
        let original_termios = terminal_settings(pair.master.as_ref());
        let mut command = CommandBuilder::new(env!("CARGO_BIN_EXE_tissue"));
        command.cwd(dir);
        command.env("TERM", "xterm-256color");
        command.env("HOME", dir);
        command.env("XDG_CONFIG_HOME", dir.join("user-config"));
        command.env("XDG_STATE_HOME", dir.join("state"));
        command.env("HERDR_WORKSPACE_ID", "");
        for (key, value) in env {
            command.env(key, value);
        }
        let child = pair.slave.spawn_command(command).unwrap();
        drop(pair.slave);
        let mut reader = pair.master.try_clone_reader().unwrap();
        let writer = pair.master.take_writer().unwrap();
        let output = Arc::new(Mutex::new(vec![]));
        let records = output.clone();
        let reader = thread::spawn(move || {
            let mut data = [0; 4096];
            loop {
                match reader.read(&mut data) {
                    Ok(0) => break,
                    Ok(count) => records.lock().unwrap().extend_from_slice(&data[..count]),
                    Err(error) if error.raw_os_error() == Some(5) => break,
                    Err(error) => panic!("PTY read failed: {error}"),
                }
            }
        });
        Self {
            master: pair.master,
            child,
            writer,
            output,
            reader: Some(reader),
            original_termios,
        }
    }

    fn text(&self) -> String {
        String::from_utf8_lossy(&self.output.lock().unwrap()).into_owned()
    }

    fn screen(&self) -> String {
        let mut parser = vt100::Parser::new(30, 120, 0);
        parser.process(&self.output.lock().unwrap());
        parser.screen().contents()
    }

    fn send(&mut self, input: &str) {
        self.writer.write_all(input.as_bytes()).unwrap();
        self.writer.flush().unwrap();
        thread::sleep(Duration::from_millis(120));
    }

    fn until(&self, check: impl Fn() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while !check() {
            assert!(
                Instant::now() < deadline,
                "timed out; output: {}",
                self.text()
            );
            thread::sleep(Duration::from_millis(20));
        }
    }

    fn finish(&mut self) {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            if let Some(status) = self.child.try_wait().unwrap() {
                assert!(status.success(), "{}", self.text());
                break;
            }
            assert!(
                Instant::now() < deadline,
                "child failed to exit: {}",
                self.text()
            );
            thread::sleep(Duration::from_millis(20));
        }
        self.reader.take().unwrap().join().unwrap();
        let text = self.text();
        assert!(text.contains("\x1b[?1049h"), "alternate screen not enabled");
        assert!(
            text.contains("\x1b[?1049l"),
            "alternate screen not restored"
        );
        assert!(text.contains("\x1b[?1006l"), "mouse capture not disabled");
        assert!(text.contains("\x1b[?2004l"), "bracketed paste not disabled");
        assert_eq!(
            terminal_settings(self.master.as_ref()),
            self.original_termios,
            "raw terminal flags were not restored"
        );
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        if self.child.try_wait().unwrap().is_none() {
            self.child.kill().unwrap();
            self.child.wait().unwrap();
        }
        if let Some(reader) = self.reader.take() {
            reader.join().unwrap();
        }
    }
}

fn server(ready: bool) -> Server {
    Server::new(move |r| {
        if r.path.contains("/comments") {
            return (
                200,
                json!([
                    {"user":{"login":"reviewer"},"body":"First thread entry.","created_at":"2026-10-01T12:00:00Z"},
                    {"user":{"login":"alice"},"body":"Full thread later.","created_at":"2026-10-01T13:00:00Z"},
                ]),
            );
        }
        let mut issue = raw_issue(1);
        if !ready {
            issue["labels"] = json!([]);
        }
        (200, json!([issue]))
    })
}

#[test]
fn actual_terminal_reads_threads_edits_filters_and_restores_on_quit() {
    let server = server(false);
    let temp = tempfile::tempdir().unwrap();
    fs::write(temp.path().join("config.toml"), server.config("forgejo")).unwrap();
    let mut session = Session::start(temp.path(), &[]);
    session.until(|| session.screen().contains("Full thread later."));
    session.send("/");
    session.send("\x1b[200~nomatch\x1b[201~");
    session.until(|| session.screen().contains("0 open"));
    session.send("\x1b");
    session.send("q");
    session.finish();
    let requests = server.requests.lock().unwrap();
    assert!(
        requests
            .iter()
            .all(|r| r.headers["authorization"] == "token test-token")
    );
    assert!(requests[0].query().contains_key("limit"));
    assert!(requests.iter().all(|r| r.method == "GET"));
    assert!(requests.iter().all(|r| r.body.is_null()));
}

#[test]
fn terminal_restores_on_control_c_and_sigterm() {
    for signal in [false, true] {
        let server = server(false);
        let temp = tempfile::tempdir().unwrap();
        fs::write(temp.path().join("config.toml"), server.config("forgejo")).unwrap();
        let mut session = Session::start(temp.path(), &[]);
        session.until(|| session.screen().contains("Issue 1"));
        if signal {
            assert!(
                Command::new("kill")
                    .arg("-TERM")
                    .arg(session.child.process_id().unwrap().to_string())
                    .status()
                    .unwrap()
                    .success()
            );
        } else {
            session.send("\x03");
        }
        session.finish();
    }
}

#[test]
fn browser_output_cannot_corrupt_the_tui() {
    let server = server(false);
    let temp = tempfile::tempdir().unwrap();
    fs::write(temp.path().join("config.toml"), server.config("forgejo")).unwrap();
    let mut session = Session::start(
        temp.path(),
        &[(
            "BROWSER",
            "sh -c 'printf leak-out; printf leak-err >&2; exit 1'".into(),
        )],
    );
    session.until(|| session.screen().contains("Issue 1"));
    session.send("b");
    session.until(|| session.screen().contains("browser failed"));
    assert!(!session.text().contains("leak-out"));
    assert!(!session.text().contains("leak-err"));
    session.send("q");
    session.finish();
}

#[test]
fn terminal_mouse_comment_new_issue_and_close_confirmation() {
    let closed = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let created = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let posted = Arc::new(Mutex::new(String::new()));
    let closed_server = closed.clone();
    let created_server = created.clone();
    let posted_server = posted.clone();
    let server = Server::new(move |request| {
        if request.method == "PATCH" {
            closed_server.store(true, std::sync::atomic::Ordering::Relaxed);
            return (200, json!({}));
        }
        if request.path.contains("/comments") {
            let comment = json!({"user":{"login":"alice"},"body":posted_server.lock().unwrap().clone(),"created_at":"2026-10-01T12:00:00Z"});
            if request.method == "POST" {
                *posted_server.lock().unwrap() = request.body["body"].as_str().unwrap().into();
                return (
                    201,
                    json!({"user":{"login":"alice"},"body":request.body["body"],"created_at":"2026-10-01T12:00:00Z"}),
                );
            }
            return (200, json!([comment]));
        }
        if request.method == "POST" {
            created_server.store(true, std::sync::atomic::Ordering::Relaxed);
            return (201, raw_issue(2));
        }
        if request.path.contains("/user/repos") {
            return (
                200,
                json!([{"full_name":"owner/repo","permissions":{"push":true}}]),
            );
        }
        let mut issues = vec![];
        if !closed_server.load(std::sync::atomic::Ordering::Relaxed) {
            let mut first = raw_issue(1);
            first["comments"] = json!(if posted_server.lock().unwrap().is_empty() {
                0
            } else {
                1
            });
            issues.push(first);
        }
        if created_server.load(std::sync::atomic::Ordering::Relaxed) {
            issues.push(raw_issue(2));
        }
        (200, json!(issues))
    });
    let temp = tempfile::tempdir().unwrap();
    fs::write(temp.path().join("config.toml"), server.config("forgejo")).unwrap();
    let mut session = Session::start(temp.path(), &[]);
    session.until(|| session.screen().contains("Issue 1"));
    session.send("\x1b[<0;36;27M\x1b[<0;36;27m");
    session.until(|| session.screen().contains("Comment on owner/repo#1"));
    session.send("\x1b[200~report\nsecond line\x1b[201~");
    session.send("\x13");
    session.until(|| session.screen().contains("Commented on owner/repo#1"));
    assert_eq!(*posted.lock().unwrap(), "report\nsecond line");
    session.send("n");
    session.until(|| session.screen().contains("New issue"));
    session.send("\x1b[200~owner/repo\x1b[201~");
    session.send("\r");
    session.until(|| session.screen().contains("New issue in owner/repo"));
    session.send("Title");
    session.send("\t");
    session.send("\x1b[200~body text\x1b[201~");
    session.send("\x13");
    session.until(|| created.load(std::sync::atomic::Ordering::Relaxed));
    session.until(|| session.screen().contains("Created owner/repo#2"));
    session.send("o");
    session.until(|| session.screen().contains("Close owner/repo#1?"));
    assert!(!closed.load(std::sync::atomic::Ordering::Relaxed));
    session.send("\x1b");
    assert!(!closed.load(std::sync::atomic::Ordering::Relaxed));
    session.send("o");
    session.until(|| session.screen().contains("Close owner/repo#1?"));
    session.send("y");
    session.until(|| closed.load(std::sync::atomic::Ordering::Relaxed));
    session.until(|| session.screen().contains("owner/repo#1 is closed"));
    session.send("q");
    session.finish();
    let requests = server.requests.lock().unwrap();
    let new = requests
        .iter()
        .find(|r| r.method == "POST" && !r.path.contains("/comments"))
        .unwrap();
    assert_eq!(new.body, json!({"title":"Title","body":"body text"}));
    assert_eq!(requests.iter().filter(|r| r.method == "PATCH").count(), 1);
}

fn git(dir: &Path, args: &[&str]) {
    let out = Command::new("git")
        .current_dir(dir)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .args(args)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

#[test]
fn agent_handoff_reuses_or_creates_repository_workspace_with_full_briefs() {
    for existing in [false, true] {
        let server = server(existing);
        let temp = tempfile::tempdir().unwrap();
        let repo = temp.path().join("repo");
        fs::create_dir(&repo).unwrap();
        git(&repo, &["init", "-q", "-b", "main"]);
        git(&repo, &["config", "user.name", "Test"]);
        git(&repo, &["config", "user.email", "test@example.com"]);
        fs::write(repo.join("README"), "initial").unwrap();
        git(&repo, &["add", "."]);
        git(&repo, &["commit", "-q", "-m", "init"]);
        let remote = temp.path().join("origin.git");
        git(
            temp.path(),
            &[
                "init",
                "-q",
                "--bare",
                "-b",
                "main",
                remote.to_str().unwrap(),
            ],
        );
        git(
            &repo,
            &["remote", "add", "origin", remote.to_str().unwrap()],
        );
        git(&repo, &["push", "-q", "origin", "main"]);
        let bin = temp.path().join("bin");
        fs::create_dir(&bin).unwrap();
        let herdr = bin.join("herdr");
        fs::write(&herdr, include_str!("fixtures/herdr")).unwrap();
        fs::set_permissions(&herdr, fs::Permissions::from_mode(0o755)).unwrap();
        let log = temp.path().join("herdr.log");
        let config = format!(
            "{}[agent]\ndefault='pi'\nworkspace_root='{}'\n[agent.harnesses.claude]\ncommand='claude {{prompt}}'\n[agent.harnesses.pi]\ncommand='pi {{prompt}}'\n[repos]\n'owner/repo'='{}'\n",
            server.config("forgejo"),
            temp.path().display(),
            repo.display()
        );
        fs::write(temp.path().join("config.toml"), config).unwrap();
        let mut session = Session::start(
            temp.path(),
            &[
                ("HERDR_WORKSPACE_ID", "w0".into()),
                ("HERDR_TEST_LOG", log.display().to_string()),
                (
                    "HERDR_TEST_EXISTING",
                    if existing { "yes" } else { "no" }.into(),
                ),
                (
                    "PATH",
                    format!("{}:{}", bin.display(), std::env::var("PATH").unwrap()),
                ),
                ("GIT_CONFIG_GLOBAL", "/dev/null".into()),
            ],
        );
        session.until(|| session.screen().contains("Full thread later."));
        session.send("A");
        session.until(|| session.screen().contains("Start an agent on #1"));
        session.send("p");
        let state = temp.path().join("state/tissue/links.json");
        session.until(|| state.exists());
        let links: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(state).unwrap()).unwrap();
        assert_eq!(links["forge:owner/repo#1"]["harness"], "pi");
        let brief =
            fs::read_to_string(links["forge:owner/repo#1"]["brief"].as_str().unwrap()).unwrap();
        assert!(brief.contains("First thread entry.") && brief.contains("Full thread later."));
        assert!(
            brief.contains(
                temp.path()
                    .join("worktrees/owner-repo-issue-1")
                    .to_str()
                    .unwrap()
            )
        );
        assert_eq!(brief.contains("agree the scope with the user"), !existing);
        assert!(brief.contains("After the user approves the exact text, post it:"));
        let calls = fs::read_to_string(&log).unwrap();
        assert!(calls.contains("pane run") && calls.contains(" pi "));
        assert!(calls.contains("--no-focus"));
        if existing {
            assert!(calls.contains("tab create --workspace w3"));
            assert!(!calls.contains("workspace create"));
        } else {
            assert!(calls.contains("workspace create"));
            assert!(calls.contains("tab rename w7:t1 #1 Issue 1"));
        }
        session.until(|| session.screen().contains("Agent (pi)"));
        session.send("g");
        session.finish();
        let calls = fs::read_to_string(&log).unwrap();
        let workspace = if existing { "w3" } else { "w7" };
        assert!(calls.contains(&format!(
            "workspace focus {workspace}\ntab focus {workspace}:"
        )));
    }
}

#[test]
fn rapid_scrolling_and_refresh_read_the_token_once() {
    let server = Server::new(|r| {
        if r.path.contains("/comments") {
            let number = r.path.split('/').nth_back(1).unwrap().to_owned();
            return (
                200,
                json!([{"user":{"login":"reviewer"},"body":format!("Comment on {number}."),"created_at":"2026-10-01T12:00:00Z"}]),
            );
        }
        (200, json!((1..=6).map(raw_issue).collect::<Vec<_>>()))
    });
    let temp = tempfile::tempdir().unwrap();
    let log = temp.path().join("token.log");
    let config = server.config("forgejo").replace(
        "token_cmd=\"printf 'test-token\\\\n'\"",
        &format!(
            "token_cmd=\"sh -c 'echo run >> {}; echo test-token'\"",
            log.display()
        ),
    );
    fs::write(temp.path().join("config.toml"), config).unwrap();
    let runs = || fs::read_to_string(&log).unwrap_or_default().lines().count();
    let lists = || {
        server
            .requests
            .lock()
            .unwrap()
            .iter()
            .filter(|r| !r.path.contains("/comments"))
            .count()
    };
    let mut session = Session::start(temp.path(), &[]);
    session.until(|| session.screen().contains("Comment on 1."));
    // Six arrows in one write: the selection passes every issue before the
    // first comment request returns.
    session.send(&"\x1b[B".repeat(6));
    session.until(|| session.screen().contains("Comment on 6."));
    assert_eq!(runs(), 1);
    let before = lists();
    session.send("r");
    session.until(|| lists() > before);
    session.until(|| session.screen().contains("Comment on"));
    // Issue #46: the refresh reuses the token and never leaves the
    // alternate screen, so the TUI does not seem to close.
    assert_eq!(runs(), 1);
    assert!(!session.text().contains("\x1b[?1049l"));
    session.send("q");
    session.finish();
    assert_eq!(runs(), 1);
    let requests = server.requests.lock().unwrap();
    assert!(
        requests
            .iter()
            .filter(|r| r.path.contains("/comments"))
            .count()
            >= 6
    );
    assert!(
        requests
            .iter()
            .all(|r| r.headers["authorization"] == "token test-token")
    );
}
