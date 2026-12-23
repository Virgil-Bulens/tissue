use super::*;
use ratatui::backend::TestBackend;
use std::collections::BTreeMap;

fn app() -> App {
    let config = config::parse("[[forge]]\nname='forge'\nkind='forgejo'\nurl='http://127.0.0.1:1'\ntoken_cmd='true'\n[agent.harnesses.pi]\ncommand='pi {prompt}'\n", None).unwrap();
    let (sender, _) = mpsc::unbounded_channel();
    let mut app = App::new(config, Forges::default(), sender);
    let mut a = Issue::from_key("forge:owner/repo#1").unwrap();
    a.title = "First issue".into();
    a.body = "# A heading\n\nSome **bold** Markdown and a [link](https://example.com).\n\n- item\n"
        .into();
    let mut b = a.clone();
    b.number = 2;
    b.title = "Second issue".into();
    app.issues = vec![a, b];
    app.apply_filter();
    app
}

fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

fn draw(app: &mut App, width: u16, height: u16) -> Terminal<TestBackend> {
    let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
    terminal.draw(|frame| app.draw(frame)).unwrap();
    terminal
}

#[tokio::test]
async fn navigation_filter_sort_and_focus() {
    let mut app = app();
    assert_eq!(app.current().unwrap().number, 1);
    app.key(key(KeyCode::Down));
    assert_eq!(app.current().unwrap().number, 2);
    app.key(key(KeyCode::Up));
    assert_eq!(app.current().unwrap().number, 1);
    app.key(key(KeyCode::Char('/')));
    app.paste("second");
    assert_eq!(app.shown.len(), 1);
    assert_eq!(app.current().unwrap().number, 2);
    app.key(key(KeyCode::Enter));
    assert!(app.focus == Focus::List);
    app.key(key(KeyCode::Tab));
    assert!(app.focus == Focus::Detail);
    app.key(key(KeyCode::Tab));
    assert!(app.focus == Focus::List);
    for expected in ["repo", "number", "created", "updated"] {
        app.key(key(KeyCode::Char('s')));
        assert_eq!(app.sort.name(), expected);
    }
    // Forges::default() has no failed forge, so `r` refreshes in place.
    app.key(key(KeyCode::Char('r')));
    assert_eq!(app.reconnect, None);
    assert!(app.refreshing);
}

#[tokio::test]
async fn refresh_hands_the_terminal_back_only_for_a_failed_forge() {
    let mut app = app();
    let config = config::parse(
        "[[forge]]\nname='forge'\nkind='forgejo'\nurl='http://127.0.0.1:1'\ntoken_cmd='false'\n",
        None,
    )
    .unwrap();
    app.forges = Forges::connect(&config).await;
    assert!(app.forges.failed());
    app.key(key(KeyCode::Char('r')));
    assert_eq!(app.reconnect, Some(Reconnect::Failed));
    assert!(!app.refreshing);
    app.reconnected(Forges::default());
    assert_eq!(app.reconnect, None);
    assert!(app.refreshing);
}

#[tokio::test]
async fn close_confirmation_and_cancel_are_not_writes() {
    let mut app = app();
    for cancel in [KeyCode::Esc, KeyCode::Char('n')] {
        app.key(key(KeyCode::Char('o')));
        assert!(matches!(app.modal, Some(Modal::Confirm(_))));
        assert!(!app.writing);
        app.key(key(cancel));
        assert!(app.modal.is_none());
        assert!(!app.writing);
    }
    app.key(key(KeyCode::Char('o')));
    app.key(key(KeyCode::Enter));
    assert!(app.writing);
    app.key(key(KeyCode::Char('q')));
    assert!(!app.quit);
    app.message(Message::Write(Err(anyhow::anyhow!("failure"))));
    assert!(!app.writing);
    app.key(key(KeyCode::Char('q')));
    assert!(app.quit);
}

#[tokio::test]
async fn inline_composition_validation_paste_and_cancellation() {
    let mut app = app();
    app.compose_new("forge".into(), "owner/repo".into());
    app.key(KeyEvent::new(KeyCode::Char('s'), KeyModifiers::CONTROL));
    assert!(matches!(app.modal, Some(Modal::Editor(_))));
    assert!(!app.writing);
    app.paste("Title\nwithout a newline");
    app.key(key(KeyCode::Tab));
    app.paste("Body\nwith multiple lines");
    let Some(Modal::Editor(editor)) = &app.modal else {
        panic!("no editor");
    };
    assert_eq!(editor.title.lines(), &["Title without a newline"]);
    assert_eq!(editor.body.lines(), &["Body", "with multiple lines"]);
    app.key(key(KeyCode::Esc));
    assert!(app.modal.is_none());
    assert!(!app.writing);
    app.action('c');
    assert!(matches!(app.modal, Some(Modal::Editor(_))));
    app.key(KeyEvent::new(KeyCode::Char('s'), KeyModifiers::CONTROL));
    assert!(app.modal.is_none());
    assert!(!app.writing);
    app.action('c');
    app.paste("comment");
    app.key(KeyEvent::new(KeyCode::Char('s'), KeyModifiers::CONTROL));
    assert!(app.writing);
}

#[tokio::test]
async fn picker_allows_unlisted_repos_and_disambiguates_forges() {
    let mut app = app();
    app.modal = Some(Modal::Repo(Picker::new(
        "Repos",
        vec!["a/one".into(), "a/two".into()],
        None,
    )));
    app.paste("unlisted/repo");
    app.key(key(KeyCode::Enter));
    let Some(Modal::Editor(editor)) = app.modal.take() else {
        panic!("no editor");
    };
    assert!(matches!(editor.kind, EditKind::New { repo, .. } if repo == "unlisted/repo"));
    app.repo_index = Some(BTreeMap::from([(
        "a/one".into(),
        vec!["forge".into(), "github".into()],
    )]));
    app.choose_repo("a/one".into());
    assert!(matches!(app.modal, Some(Modal::Forge(_))));
    app.key(key(KeyCode::Down));
    app.key(key(KeyCode::Enter));
    let Some(Modal::Editor(editor)) = app.modal.take() else {
        panic!("no editor");
    };
    assert!(matches!(editor.kind, EditKind::New { forge, .. } if forge == "github"));
}

#[tokio::test]
async fn selection_survives_reordering_and_stale_fetches_are_ignored() {
    let mut app = app();
    app.move_selection(1);
    app.issues.reverse();
    app.apply_filter();
    assert_eq!(app.current().unwrap().number, 2);
    app.generation = 2;
    app.message(Message::Inbox(1, Inbox::default()));
    assert_eq!(app.issues.len(), 2);
    app.message(Message::Comments(
        1,
        app.current().unwrap().key(),
        Ok(vec![]),
    ));
    assert_eq!(app.current().unwrap().number, 2);
}

#[tokio::test]
async fn errors_are_visible_and_failed_forges_do_not_schedule_cleanup() {
    let mut app = app();
    app.message(Message::Inbox(
        0,
        Inbox {
            issues: vec![],
            errors: vec!["forge: unavailable".into()],
            failed_forges: HashSet::from(["forge".into()]),
        },
    ));
    assert!(app.jobs.is_empty());
    assert!(app.notices.back().unwrap().0.contains("unavailable"));
    app.message(Message::Badges(Err(anyhow::anyhow!("bad herdr JSON"))));
    assert!(app.notices.back().unwrap().0.contains("bad herdr JSON"));
}

#[tokio::test]
async fn keyboard_and_mouse_harness_picker() {
    let mut first = app();
    first.action('A');
    assert!(matches!(first.modal, Some(Modal::Harness(_))));
    first.key(key(KeyCode::Esc));
    assert!(first.spawning.is_empty());
    first.action('A');
    first.key(key(KeyCode::Enter));
    assert!(first.spawning.contains("forge:owner/repo#1"));
    let mut app = app();
    app.action('A');
    draw(&mut app, 100, 30);
    let rect = app.modal_hits[0].0;
    app.mouse(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: rect.x,
        row: rect.y,
        modifiers: KeyModifiers::NONE,
    });
    assert!(app.spawning.contains("forge:owner/repo#1"));
}

#[tokio::test]
async fn rendering_mouse_footer_filter_and_list() {
    let mut app = app();
    let terminal = draw(&mut app, 120, 30);
    let contents: String = terminal
        .backend()
        .buffer()
        .content
        .iter()
        .map(|c| c.symbol())
        .collect();
    assert!(contents.contains("First issue"));
    assert!(contents.contains("A heading"));
    assert!(contents.contains("Some bold"));
    assert!(contents.contains("example.com"));
    let rect = app.footer_hits.iter().find(|(_, k)| *k == '/').unwrap().0;
    app.mouse(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: rect.x,
        row: rect.y,
        modifiers: KeyModifiers::NONE,
    });
    assert!(app.focus == Focus::Filter);
    app.key(key(KeyCode::Esc));
    let row = app.list_rect.y + 3;
    app.mouse(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: app.list_rect.x + 2,
        row,
        modifiers: KeyModifiers::NONE,
    });
    assert_eq!(app.current().unwrap().number, 2);
    app.action('o');
    draw(&mut app, 120, 30);
    let rect = app.modal_hits[1].0;
    app.mouse(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: rect.x,
        row: rect.y,
        modifiers: KeyModifiers::NONE,
    });
    assert!(app.modal.is_none());
    assert!(!app.writing);
}

#[tokio::test]
async fn every_modal_renders_at_small_and_normal_sizes() {
    let mut app = app();
    for (width, height) in [(120, 40), (40, 12), (30, 12), (8, 5), (1, 1)] {
        for key in ['A', 'o', 'c'] {
            app.modal = None;
            app.action(key);
            draw(&mut app, width, height);
        }

        app.modal = Some(Modal::Repo(Picker::new("Repos", vec!["a/b".into()], None)));
        draw(&mut app, width, height);
        app.compose_new("forge".into(), "owner/repo".into());
        draw(&mut app, width, height);
    }
}

#[tokio::test]
async fn config_editor_keeps_invalid_changes_and_reload_invalidates_fetches() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("config.toml");
    let original =
        "[[forge]]\nname='forge'\nkind='forgejo'\nurl='http://127.0.0.1:1'\ntoken_cmd='true'\n";
    fs::write(&path, original).unwrap();
    let mut app = app();
    app.config.source = Some(path.clone());
    app.action('e');
    let Some(Modal::Editor(mut editor)) = app.modal.take() else {
        panic!("no config editor");
    };
    editor.body = TextArea::from(["invalid toml [[["]);
    app.submit_editor(editor);
    assert!(matches!(app.modal, Some(Modal::Editor(_))));
    assert_eq!(fs::read_to_string(&path).unwrap(), original);
    let Some(Modal::Editor(mut editor)) = app.modal.take() else {
        panic!("no config editor");
    };
    editor.body = TextArea::from(original.split('\n'));
    app.repo_index = Some(RepoIndex::new());
    app.submit_editor(editor);
    assert!(app.modal.is_none());
    assert!(app.repo_index.is_none());
    assert_eq!(app.reconnect, Some(Reconnect::All));
    assert_eq!(app.generation, 0);
    app.reconnected(Forges::default());
    assert_eq!(app.reconnect, None);
    assert!(app.refreshing);
    assert_eq!(app.generation, 1);
    assert_eq!(fs::read_to_string(&path).unwrap(), original);
}

#[tokio::test]
async fn footer_mouse_actions_remain_available_in_narrow_windows() {
    let mut app = app();
    draw(&mut app, 40, 20);
    assert_eq!(app.footer_hits.len(), ACTIONS.len());
}

#[tokio::test]
async fn copying_in_an_editor_does_not_quit_or_discard_the_draft() {
    let mut app = app();
    app.action('c');
    app.paste("draft");
    app.key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL));
    assert!(!app.quit);
    let Some(Modal::Editor(editor)) = app.modal.as_ref() else {
        panic!("draft discarded");
    };
    assert_eq!(editor.body.lines(), &["draft"]);
}

#[test]
fn mouse_positions_account_for_unicode_and_scrolled_editors() {
    let mut input = TextArea::from(["zero", "一ab", "two", "three"]);
    let area = Rect::new(10, 10, 20, 4);
    place_cursor(&mut input, area, (1, 0), Position::new(14, 11));
    assert_eq!(input.cursor(), (1, 2));
    place_cursor(&mut input, area, (2, 1), Position::new(12, 11));
    assert_eq!(input.cursor(), (2, 2));
}

#[test]
fn markdown_supports_tables_lists_and_tasks() {
    let rendered = markdown::render(
        "# Heading\n\n**bold** _italic_ ~~gone~~ `code`\n\n1. one\n2. two\n\n- [x] checked\n\n| a | b |\n|---|---|\n| c | d |\n\n```rust\nlet x = 1;\n```\n",
    );
    let text = rendered
        .lines
        .iter()
        .map(|l| {
            l.spans
                .iter()
                .map(|s| s.content.as_ref())
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n");
    for needle in [
        "Heading",
        "bold",
        "italic",
        "gone",
        "code",
        "1. one",
        "2. two",
        "[x] checked",
        "a | b",
        "c | d",
        "let x = 1;",
    ] {
        assert!(text.contains(needle), "{needle} in {text}");
    }
    assert!(
        rendered
            .lines
            .iter()
            .flat_map(|l| &l.spans)
            .any(|s| s.style.add_modifier.contains(Modifier::BOLD))
    );
}
