mod markdown;
#[cfg(test)]
mod tests;

use crate::{
    agent, cli,
    config::{self, Config, Harness},
    forges::{self, Forges, Inbox, RepoIndex},
    models::{Comment, Issue, Sort, age, valid_repo},
    worktree,
};
use anyhow::{Context, Result, bail};
use crossterm::{
    event::{
        DisableBracketedPaste, DisableMouseCapture, EnableBracketedPaste, EnableMouseCapture,
        Event, EventStream, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEvent,
        MouseEventKind,
    },
    execute,
    terminal::{EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode},
};
use futures::StreamExt;
use ratatui::{
    Frame, Terminal,
    backend::CrosstermBackend,
    layout::{Constraint, Direction, Layout, Position, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Text},
    widgets::{
        Block, Borders, Clear, List, ListItem, ListState, Paragraph, Row, Table, TableState, Wrap,
    },
};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    env, fs,
    io::{self, Stdout, Write},
    path::PathBuf,
    process::Stdio,
    time::{Duration, Instant},
};
use tokio::{sync::mpsc, task::JoinHandle};
use tui_textarea::TextArea;

const ACTIONS: &[(char, &str)] = &[
    ('r', "Refresh"),
    ('a', "Agent"),
    ('A', "Pick agent"),
    ('c', "Comment"),
    ('n', "New"),
    ('o', "Open/Close"),
    ('g', "Go to agent"),
    ('b', "Browser"),
    ('e', "Config"),
    ('s', "Sort"),
    ('/', "Filter"),
    ('q', "Quit"),
];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Focus {
    List,
    Filter,
    Detail,
}

struct Picker {
    title: String,
    items: Vec<String>,
    input: TextArea<'static>,
    selected: ListState,
    list_focus: bool,
    loading: bool,
    repo: Option<String>,
}

impl Picker {
    fn new(title: &str, items: Vec<String>, repo: Option<String>) -> Self {
        let mut input = TextArea::default();
        input.set_placeholder_text("owner/name");
        let mut selected = ListState::default();
        if !items.is_empty() {
            selected.select(Some(0));
        }
        Self {
            title: title.into(),
            items,
            input,
            selected,
            list_focus: repo.is_some(),
            loading: false,
            repo,
        }
    }

    fn shown(&self) -> Vec<String> {
        let needle = self.input.lines().join("").to_lowercase();
        self.items
            .iter()
            .filter(|i| i.to_lowercase().contains(&needle))
            .cloned()
            .collect()
    }
}

enum EditKind {
    Comment(Issue),
    New { forge: String, repo: String },
    Config(PathBuf),
}

struct Editor {
    kind: EditKind,
    title: TextArea<'static>,
    body: TextArea<'static>,
    title_focus: bool,
}

enum Modal {
    Repo(Picker),
    Forge(Picker),
    Harness(Issue),
    Confirm(Issue),
    Editor(Box<Editor>),
}

enum WriteResult {
    Comment(Issue, Comment),
    Created(Issue),
    State(Issue),
}

enum Message {
    Inbox(u64, Inbox),
    Comments(u64, String, Result<Vec<Comment>>),
    Repos(
        u64,
        Config,
        Result<Option<(String, String)>>,
        RepoIndex,
        Vec<String>,
    ),
    Badges(Result<agent::Badges>),
    Spawn(String, String, Result<agent::Link>),
    Write(Result<WriteResult>),
    Cleanup(Vec<String>),
    Browser(Result<()>),
    Focus(Result<()>),
}

/// Which tokens to read again, with the terminal handed back.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Reconnect {
    /// A refresh: only the forges whose token failed (issue #46).
    Failed,
    /// A config save: every forge, since a `token_cmd` may have changed.
    All,
}

pub struct App {
    config: Config,
    forges: Forges,
    /// Set by a refresh with a failed forge or by a config save: read tokens
    /// again, with the terminal handed back so a pinentry prompt cannot
    /// corrupt the TUI.
    reconnect: Option<Reconnect>,
    issues: Vec<Issue>,
    shown: Vec<Issue>,
    selected: TableState,
    filter: TextArea<'static>,
    focus: Focus,
    sort: Sort,
    comments: HashMap<String, Vec<Comment>>,
    comment_errors: HashMap<String, String>,
    pending_comments: HashSet<String>,
    badges: agent::Badges,
    repo_index: Option<RepoIndex>,
    detail: Text<'static>,
    detail_key: Option<String>,
    detail_scroll: u16,
    detail_height: usize,
    modal: Option<Modal>,
    notices: VecDeque<(String, bool, Instant)>,
    generation: u64,
    refreshing: bool,
    writing: bool,
    spawning: HashSet<String>,
    polling: bool,
    quit: bool,
    jobs: Vec<JoinHandle<()>>,
    sender: mpsc::UnboundedSender<Message>,
    list_rect: Rect,
    detail_rect: Rect,
    filter_rect: Rect,
    footer_hits: Vec<(Rect, char)>,
    modal_hits: Vec<(Rect, usize)>,
    input_rect: Rect,
    title_rect: Rect,
    body_rect: Rect,
    filter_origin: (usize, usize),
    input_origin: (usize, usize),
    title_origin: (usize, usize),
    body_origin: (usize, usize),
}

impl App {
    fn new(config: Config, forges: Forges, sender: mpsc::UnboundedSender<Message>) -> Self {
        Self {
            config,
            forges,
            reconnect: None,
            issues: vec![],
            shown: vec![],
            selected: TableState::default(),
            filter: TextArea::default(),
            focus: Focus::List,
            sort: Sort::default(),
            comments: HashMap::new(),
            comment_errors: HashMap::new(),
            pending_comments: HashSet::new(),
            badges: agent::Badges::default(),
            repo_index: None,
            detail: Text::from("Select an issue."),
            detail_key: None,
            detail_scroll: 0,
            detail_height: 0,
            modal: None,
            notices: VecDeque::new(),
            generation: 0,
            refreshing: false,
            writing: false,
            spawning: HashSet::new(),
            polling: false,
            quit: false,
            jobs: vec![],
            sender,
            list_rect: Rect::default(),
            detail_rect: Rect::default(),
            filter_rect: Rect::default(),
            footer_hits: vec![],
            modal_hits: vec![],
            input_rect: Rect::default(),
            title_rect: Rect::default(),
            body_rect: Rect::default(),
            filter_origin: (0, 0),
            input_origin: (0, 0),
            title_origin: (0, 0),
            body_origin: (0, 0),
        }
    }

    fn job(&mut self, future: impl std::future::Future<Output = Message> + Send + 'static) {
        let sender = self.sender.clone();
        self.jobs.retain(|job| !job.is_finished());
        self.jobs.push(tokio::spawn(async move {
            // The receiver is gone only when the UI is shutting down.
            let _ = sender.send(future.await);
        }));
    }

    fn notice(&mut self, message: impl Into<String>, error: bool) {
        self.notices
            .push_back((message.into(), error, Instant::now()));
        while self.notices.len() > 8 {
            self.notices.pop_front();
        }
    }

    fn current(&self) -> Option<&Issue> {
        self.selected.selected().and_then(|i| self.shown.get(i))
    }

    fn apply_filter(&mut self) {
        let previous = self.current().map(Issue::key);
        let needle = self.filter.lines().join("");
        self.shown = self
            .issues
            .iter()
            .filter(|i| i.matches(&needle))
            .cloned()
            .collect();
        self.sort.apply(&mut self.shown);
        let index = previous.and_then(|key| self.shown.iter().position(|i| i.key() == key));
        self.selected
            .select(index.or_else(|| (!self.shown.is_empty()).then_some(0)));
        self.update_detail();
    }

    fn update_detail(&mut self) {
        let current = self.current().cloned();
        let key = current.as_ref().map(Issue::key);
        if self.detail_key != key {
            self.detail_scroll = 0;
            self.detail_key = key.clone();
        }
        let Some(issue) = current else {
            self.detail = Text::from("Select an issue.");
            return;
        };
        let key = issue.key();
        if !self.comments.contains_key(&key)
            && !self.pending_comments.contains(&key)
            && !self.comment_errors.contains_key(&key)
        {
            if issue.comment_count == 0 {
                self.comments.insert(key.clone(), vec![]);
            } else {
                self.pending_comments.insert(key.clone());
                let forge = self.forges.get(&issue.forge);
                let generation = self.generation;
                let request_key = key.clone();
                let target = issue.clone();
                self.job(async move {
                    let result = async { forge?.comments(&target).await }.await;
                    Message::Comments(generation, request_key, result)
                });
            }
        }
        self.detail = markdown::render(&detail_markdown(
            &issue,
            self.comments.get(&key).map(Vec::as_slice),
            self.comment_errors.get(&key).map(String::as_str),
        ));
    }

    fn reconnected(&mut self, forges: Forges) {
        assert!(self.reconnect.is_some());
        self.reconnect = None;
        self.forges = forges;
        self.refresh();
        assert!(self.refreshing);
    }

    fn refresh(&mut self) {
        self.generation += 1;
        self.refreshing = true;
        let generation = self.generation;
        let config = self.config.clone();
        let forges = self.forges.clone();
        self.job(
            async move { Message::Inbox(generation, forges::fetch_all(&config, &forges).await) },
        );
    }

    fn poll(&mut self) {
        if self.polling {
            return;
        }
        self.polling = true;
        let gone = self.badges.gone.clone();
        self.job(async move { Message::Badges(agent::badges(gone).await) });
    }

    fn move_selection(&mut self, amount: isize) {
        if self.shown.is_empty() {
            return;
        }
        let current = self.selected.selected().unwrap_or(0);
        self.selected.select(Some(
            current
                .saturating_add_signed(amount)
                .min(self.shown.len() - 1),
        ));
        self.update_detail();
    }

    fn scroll_detail(&mut self, amount: i16) {
        let max = self
            .detail_height
            .saturating_sub(self.detail_rect.height.saturating_sub(2).into())
            .min(usize::from(u16::MAX)) as u16;
        self.detail_scroll = self.detail_scroll.saturating_add_signed(amount).min(max);
    }

    fn new_issue(&mut self) {
        let seed = forges::repo_index(&self.config, RepoIndex::new());
        let index = self.repo_index.as_ref().unwrap_or(&seed);
        let mut picker = Picker::new(
            "New issue — pick a repo, or type owner/name",
            index.keys().cloned().collect(),
            None,
        );
        picker.loading = self.repo_index.is_none();
        self.modal = Some(Modal::Repo(picker));
        let mut config = self.config.clone();
        let forges = self.forges.clone();
        let generation = self.generation;
        self.job(async move {
            let recognized = match env::current_dir() {
                Ok(cwd) => config.recognize(&cwd).await,
                Err(error) => Err(error.into()),
            };
            let (index, errors) = forges::fetch_repos(&config, &forges).await;
            Message::Repos(generation, config, recognized, index, errors)
        });
    }

    fn choose_repo(&mut self, repo: String) {
        let names = self
            .repo_index
            .as_ref()
            .and_then(|i| i.get(&repo))
            .cloned()
            .or_else(|| self.config.repo_forges.get(&repo).map(|f| vec![f.clone()]))
            .unwrap_or_else(|| self.config.forges.iter().map(|f| f.name.clone()).collect());
        if names.len() == 1 {
            self.compose_new(names[0].clone(), repo);
        } else {
            self.modal = Some(Modal::Forge(Picker::new(
                &format!("Which forge holds {repo}?"),
                names,
                Some(repo),
            )));
        }
    }

    fn compose_new(&mut self, forge: String, repo: String) {
        self.modal = Some(Modal::Editor(Box::new(Editor {
            kind: EditKind::New { forge, repo },
            title: TextArea::default(),
            body: TextArea::default(),
            title_focus: true,
        })));
    }

    fn start_agent(&mut self, issue: Issue, harness: Harness) {
        let key = issue.key();
        if !self.spawning.insert(key.clone()) {
            self.notice("An agent is already being started on this issue.", true);
            return;
        }
        let config = self.config.clone();
        let forge = self.forges.get(&issue.forge);
        let name = harness.name.clone();
        self.notice(format!("Starting {name} on {key}…"), false);
        self.job(async move {
            let result = async {
                agent::backend()?;
                let comments = forge?.comments(&issue).await?;
                agent::spawn(&issue, &comments, &config, &harness).await
            }
            .await;
            Message::Spawn(key, name, result)
        });
    }

    fn set_state(&mut self, issue: Issue) {
        if self.writing {
            self.notice("An issue write is already in progress.", true);
            return;
        }
        self.writing = true;
        let forge = self.forges.get(&issue.forge);
        self.job(async move {
            let result = async {
                let state = if issue.state == "open" {
                    "closed"
                } else {
                    "open"
                };
                forge?.set_state(&issue, state).await?;
                let mut changed = issue;
                changed.state = state.into();
                Ok(WriteResult::State(changed))
            }
            .await;
            Message::Write(result)
        });
    }

    fn action(&mut self, key: char) {
        match key {
            'q' => {
                if self.writing {
                    self.notice("Wait for the issue write to finish before quitting.", true);
                } else {
                    self.quit = true;
                }
            }
            'r' => {
                if self.forges.failed() {
                    self.reconnect = Some(Reconnect::Failed);
                } else {
                    self.refresh();
                }
            }
            '/' => self.focus = Focus::Filter,
            's' => {
                self.sort = self.sort.next();
                self.apply_filter();
            }
            'n' => self.new_issue(),
            'e' => {
                let result = self
                    .config
                    .source
                    .clone()
                    .context("No config file to edit.")
                    .and_then(|path| Ok((fs::read_to_string(&path)?, path)));
                match result {
                    Ok((text, path)) => {
                        self.modal = Some(Modal::Editor(Box::new(Editor {
                            kind: EditKind::Config(path),
                            title: TextArea::default(),
                            body: TextArea::from(text.split('\n')),
                            title_focus: false,
                        })))
                    }
                    Err(error) => self.notice(format!("Config not read: {error:#}"), true),
                }
            }
            _ => {
                let Some(issue) = self.current().cloned() else {
                    return;
                };
                match key {
                    'a' => self.start_agent(issue, self.config.harness().clone()),
                    'A' => self.modal = Some(Modal::Harness(issue)),
                    'c' => {
                        self.modal = Some(Modal::Editor(Box::new(Editor {
                            kind: EditKind::Comment(issue),
                            title: TextArea::default(),
                            body: TextArea::default(),
                            title_focus: false,
                        })))
                    }
                    'o' => {
                        if issue.state == "open" {
                            self.modal = Some(Modal::Confirm(issue));
                        } else {
                            self.set_state(issue);
                        }
                    }
                    'b' => {
                        let url = issue.url;
                        self.job(async move {
                            Message::Browser(
                                open_browser(&url)
                                    .await
                                    .with_context(|| format!("Open this URL: {url}")),
                            )
                        });
                    }
                    'g' => self.job(async move {
                        Message::Focus(
                            async {
                                let links = agent::load_links(&config::state_path())?;
                                let link = links
                                    .get(&issue.key())
                                    .context("No agent runs on this issue.")?;
                                agent::focus(link).await
                            }
                            .await,
                        )
                    }),
                    _ => {}
                }
            }
        }
    }

    fn submit_editor(&mut self, editor: Box<Editor>) {
        let body = editor.body.lines().join("\n");
        if let EditKind::Config(path) = &editor.kind {
            match config::save(path, &body) {
                Ok(config) => {
                    self.config = config;
                    self.repo_index = None;
                    self.notice(format!("Saved {}", path.display()), false);
                    self.reconnect = Some(Reconnect::All);
                }
                Err(error) => {
                    self.notice(format!("Config not saved: {error:#}"), true);
                    self.modal = Some(Modal::Editor(editor));
                }
            }
            return;
        }
        if self.writing {
            self.notice("An issue write is already in progress.", true);
            self.modal = Some(Modal::Editor(editor));
            return;
        }
        let title = editor.title.lines().join("");
        if matches!(editor.kind, EditKind::New { .. }) && title.trim().is_empty() {
            self.notice("Title is required.", true);
            self.modal = Some(Modal::Editor(editor));
            return;
        }
        if matches!(editor.kind, EditKind::Comment(_)) && body.trim().is_empty() {
            return;
        }
        let forges = self.forges.clone();
        self.writing = true;
        self.job(async move {
            Message::Write(
                async {
                    match editor.kind {
                        EditKind::Comment(issue) => {
                            let comment = forges
                                .get(&issue.forge)?
                                .add_comment(&issue, body.trim())
                                .await?;
                            Ok(WriteResult::Comment(issue, comment))
                        }
                        EditKind::New { forge, repo } => Ok(WriteResult::Created(
                            forges
                                .get(&forge)?
                                .create_issue(&repo, title.trim(), body.trim(), &[])
                                .await?,
                        )),
                        EditKind::Config(_) => unreachable!(),
                    }
                }
                .await,
            )
        });
    }

    fn key(&mut self, key: KeyEvent) {
        if key.kind == KeyEventKind::Release {
            return;
        }
        if key.code == KeyCode::Char('c')
            && key.modifiers.contains(KeyModifiers::CONTROL)
            && !matches!(self.modal, Some(Modal::Editor(_)))
        {
            self.quit = true;
            return;
        }
        if let Some(modal) = self.modal.take() {
            if key.code == KeyCode::Esc {
                return;
            }
            match modal {
                Modal::Confirm(issue) => match key.code {
                    KeyCode::Char('y') | KeyCode::Enter => self.set_state(issue),
                    KeyCode::Char('n') => {}
                    _ => self.modal = Some(Modal::Confirm(issue)),
                },
                Modal::Harness(issue) => {
                    let chosen = if key.code == KeyCode::Enter {
                        Some(self.config.harness().clone())
                    } else if let KeyCode::Char(key) = key.code {
                        self.config.harnesses.iter().find(|h| h.key == key).cloned()
                    } else {
                        None
                    };
                    if let Some(harness) = chosen {
                        self.start_agent(issue, harness);
                    } else {
                        self.modal = Some(Modal::Harness(issue));
                    }
                }
                Modal::Editor(mut editor) => {
                    if key.code == KeyCode::Char('s')
                        && key.modifiers.contains(KeyModifiers::CONTROL)
                    {
                        self.submit_editor(editor);
                        return;
                    }
                    if matches!(editor.kind, EditKind::New { .. })
                        && matches!(key.code, KeyCode::Tab | KeyCode::BackTab)
                    {
                        editor.title_focus = !editor.title_focus;
                    } else if editor.title_focus {
                        if key.code == KeyCode::Enter {
                            editor.title_focus = false;
                        } else {
                            single_line_input(&mut editor.title, key);
                        }
                    } else {
                        editor.body.input(key);
                    }
                    self.modal = Some(Modal::Editor(editor));
                }
                Modal::Repo(mut picker) | Modal::Forge(mut picker) => {
                    let is_repo = picker.repo.is_none();
                    let shown = picker.shown();
                    if key.code == KeyCode::Enter {
                        let typed = picker.input.lines().join("");
                        let chosen = if is_repo && !picker.list_focus && valid_repo(&typed) {
                            Some(typed.trim().into())
                        } else if picker.list_focus {
                            picker
                                .selected
                                .selected()
                                .and_then(|i| shown.get(i).cloned())
                        } else if shown.len() == 1 {
                            Some(shown[0].clone())
                        } else {
                            None
                        };
                        if let Some(chosen) = chosen {
                            if let Some(repo) = picker.repo {
                                self.compose_new(chosen, repo);
                            } else {
                                self.choose_repo(chosen);
                            }
                            return;
                        }
                        self.notice(
                            if is_repo {
                                "Type a repo as owner/name."
                            } else {
                                "Select a forge."
                            },
                            true,
                        );
                    } else if matches!(key.code, KeyCode::Down | KeyCode::Up) {
                        if picker.list_focus {
                            let amount = if key.code == KeyCode::Down { 1 } else { -1 };
                            if !shown.is_empty() {
                                picker.selected.select(Some(
                                    picker
                                        .selected
                                        .selected()
                                        .unwrap_or(0)
                                        .saturating_add_signed(amount)
                                        .min(shown.len() - 1),
                                ));
                            }
                        } else {
                            picker.list_focus = true;
                        }
                    } else if matches!(key.code, KeyCode::Tab | KeyCode::BackTab) && is_repo {
                        picker.list_focus = !picker.list_focus;
                    } else if is_repo {
                        picker.list_focus = false;
                        single_line_input(&mut picker.input, key);
                        picker
                            .selected
                            .select((!picker.shown().is_empty()).then_some(0));
                    }
                    self.modal = Some(if is_repo {
                        Modal::Repo(picker)
                    } else {
                        Modal::Forge(picker)
                    });
                }
            }
            return;
        }
        if self.focus == Focus::Filter {
            match key.code {
                KeyCode::Enter | KeyCode::Esc | KeyCode::Down | KeyCode::Tab => {
                    self.focus = Focus::List
                }
                _ => {
                    single_line_input(&mut self.filter, key);
                    self.apply_filter();
                }
            }
            return;
        }
        match key.code {
            KeyCode::Tab | KeyCode::BackTab => {
                self.focus = if self.focus == Focus::List {
                    Focus::Detail
                } else {
                    Focus::List
                }
            }
            KeyCode::Down => {
                if self.focus == Focus::Detail {
                    self.scroll_detail(1);
                } else {
                    self.move_selection(1);
                }
            }
            KeyCode::Up => {
                if self.focus == Focus::Detail {
                    self.scroll_detail(-1);
                } else {
                    self.move_selection(-1);
                }
            }
            KeyCode::PageDown => {
                if self.focus == Focus::Detail {
                    self.scroll_detail(self.detail_rect.height as i16);
                } else {
                    self.move_selection(self.list_rect.height as isize);
                }
            }
            KeyCode::PageUp => {
                if self.focus == Focus::Detail {
                    self.scroll_detail(-(self.detail_rect.height as i16));
                } else {
                    self.move_selection(-(self.list_rect.height as isize));
                }
            }
            KeyCode::Home => {
                if self.focus == Focus::Detail {
                    self.detail_scroll = 0;
                } else {
                    self.move_selection(-(self.shown.len() as isize));
                }
            }
            KeyCode::End => {
                if self.focus == Focus::Detail {
                    self.scroll_detail(i16::MAX);
                } else {
                    self.move_selection(self.shown.len() as isize);
                }
            }
            KeyCode::Char(key) => self.action(key),
            _ => {}
        }
    }

    fn mouse(&mut self, event: MouseEvent) {
        let position = Position::new(event.column, event.row);
        if self.modal.is_some() {
            if event.kind == MouseEventKind::Down(MouseButton::Left) {
                if let Some((_, index)) = self
                    .modal_hits
                    .iter()
                    .find(|(rect, _)| rect.contains(position))
                    .copied()
                {
                    match self.modal.take() {
                        Some(Modal::Harness(issue)) => {
                            if let Some(harness) = self.config.harnesses.get(index).cloned() {
                                self.start_agent(issue, harness);
                            }
                        }
                        Some(Modal::Confirm(issue)) => {
                            if index == 0 {
                                self.set_state(issue);
                            }
                        }
                        Some(Modal::Repo(mut picker)) | Some(Modal::Forge(mut picker)) => {
                            if let Some(chosen) = picker.shown().get(index).cloned() {
                                if let Some(repo) = picker.repo {
                                    self.compose_new(chosen, repo);
                                } else {
                                    self.choose_repo(chosen);
                                }
                            } else {
                                picker.selected.select(None);
                                self.modal = Some(if picker.repo.is_some() {
                                    Modal::Forge(picker)
                                } else {
                                    Modal::Repo(picker)
                                });
                            }
                        }
                        modal => self.modal = modal,
                    }
                } else if let Some(modal) = self.modal.as_mut() {
                    match modal {
                        Modal::Repo(picker) if self.input_rect.contains(position) => {
                            picker.list_focus = false;
                            place_cursor(
                                &mut picker.input,
                                self.input_rect,
                                self.input_origin,
                                position,
                            );
                        }
                        Modal::Editor(editor) => {
                            if self.title_rect.contains(position)
                                && matches!(editor.kind, EditKind::New { .. })
                            {
                                editor.title_focus = true;
                                place_cursor(
                                    &mut editor.title,
                                    self.title_rect,
                                    self.title_origin,
                                    position,
                                );
                            } else if self.body_rect.contains(position) {
                                editor.title_focus = false;
                                place_cursor(
                                    &mut editor.body,
                                    self.body_rect,
                                    self.body_origin,
                                    position,
                                );
                            }
                        }
                        _ => {}
                    }
                }
            } else if matches!(
                event.kind,
                MouseEventKind::ScrollDown | MouseEventKind::ScrollUp
            ) {
                let amount = if event.kind == MouseEventKind::ScrollDown {
                    1
                } else {
                    -1
                };
                match self.modal.as_mut() {
                    Some(Modal::Repo(picker) | Modal::Forge(picker)) => {
                        let count = picker.shown().len();
                        if count > 0 {
                            picker.selected.select(Some(
                                picker
                                    .selected
                                    .selected()
                                    .unwrap_or(0)
                                    .saturating_add_signed(amount)
                                    .min(count - 1),
                            ));
                        }
                    }
                    Some(Modal::Editor(editor)) => {
                        editor.title_focus = false;
                        editor.body.scroll((if amount > 0 { 3 } else { -3 }, 0));
                    }
                    _ => {}
                }
            }
            return;
        }
        match event.kind {
            MouseEventKind::Down(MouseButton::Left) => {
                if let Some((_, key)) = self
                    .footer_hits
                    .iter()
                    .find(|(rect, _)| rect.contains(position))
                    .copied()
                {
                    self.action(key);
                } else if self.filter_rect.contains(position) {
                    self.focus = Focus::Filter;
                    place_cursor(
                        &mut self.filter,
                        self.filter_rect,
                        self.filter_origin,
                        position,
                    );
                } else if self.detail_rect.contains(position) {
                    self.focus = Focus::Detail;
                } else if self.list_rect.contains(position) {
                    self.focus = Focus::List;
                    let row = usize::from(event.row.saturating_sub(self.list_rect.y + 2))
                        + self.selected.offset();
                    if row < self.shown.len() {
                        self.selected.select(Some(row));
                        self.update_detail();
                    }
                }
            }
            MouseEventKind::ScrollDown | MouseEventKind::ScrollUp => {
                let down = event.kind == MouseEventKind::ScrollDown;
                if self.detail_rect.contains(position) {
                    self.scroll_detail(if down { 3 } else { -3 });
                } else if self.list_rect.contains(position) {
                    self.move_selection(if down { 1 } else { -1 });
                }
            }
            _ => {}
        }
    }

    fn paste(&mut self, text: &str) {
        match self.modal.as_mut() {
            Some(Modal::Editor(editor)) => {
                if editor.title_focus {
                    editor.title.insert_str(text.replace(['\n', '\r'], " "));
                } else {
                    editor.body.insert_str(text);
                }
            }
            Some(Modal::Repo(picker)) => {
                picker.input.insert_str(text.replace(['\n', '\r'], " "));
                picker.list_focus = false;
                picker
                    .selected
                    .select((!picker.shown().is_empty()).then_some(0));
            }
            _ => {
                if self.focus == Focus::Filter {
                    self.filter.insert_str(text.replace(['\n', '\r'], " "));
                    self.apply_filter();
                }
            }
        }
    }

    fn message(&mut self, message: Message) {
        match message {
            Message::Inbox(generation, inbox) if generation == self.generation => {
                self.refreshing = false;
                let closed =
                    worktree::disappeared(&self.issues, &inbox.issues, &inbox.failed_forges);
                self.issues = inbox.issues;
                self.comments.clear();
                self.pending_comments.clear();
                self.comment_errors.clear();
                for error in inbox.errors {
                    self.notice(error, true);
                }
                self.apply_filter();
                if !closed.is_empty() {
                    let config = self.config.clone();
                    self.job(async move {
                        let mut messages = vec![];
                        for issue in closed {
                            if let Some(message) = cli::cleanup(&config, &issue).await {
                                messages.push(message);
                            }
                        }
                        Message::Cleanup(messages)
                    });
                }
            }
            Message::Comments(generation, key, result) if generation == self.generation => {
                self.pending_comments.remove(&key);
                match result {
                    Ok(comments) => {
                        self.comments.insert(key, comments);
                    }
                    Err(error) => {
                        let message = format!("Comments failed: {error:#}");
                        self.comment_errors.insert(key, message.clone());
                        self.notice(message, true);
                    }
                }
                self.update_detail();
            }
            Message::Repos(generation, config, recognized, index, errors)
                if generation == self.generation =>
            {
                self.config = config;
                for error in errors {
                    self.notice(format!("Repo list failed: {error}"), true);
                }
                let default = match recognized {
                    Ok(recognized) => recognized.map(|(_, repo)| repo),
                    Err(error) => {
                        self.notice(format!("Repository recognition failed: {error:#}"), true);
                        None
                    }
                };
                if let Some(Modal::Repo(picker)) = self.modal.as_mut() {
                    if picker.input.lines().join("").is_empty()
                        && let Some(default) = default
                    {
                        picker.input.insert_str(default);
                    }
                    picker.items = index.keys().cloned().collect();
                    picker.loading = false;
                    picker
                        .selected
                        .select((!picker.shown().is_empty()).then_some(0));
                }
                self.repo_index = Some(index);
            }
            Message::Badges(result) => {
                self.polling = false;
                match result {
                    Ok(mut badges) => {
                        if let Some(error) = badges.failed.take() {
                            self.notice(format!("Agent status failed: {error:#}"), true);
                        }
                        self.badges = badges;
                    }
                    Err(error) => self.notice(format!("Agent status failed: {error:#}"), true),
                }
            }
            Message::Spawn(key, name, result) => {
                self.spawning.remove(&key);
                match result {
                    Ok(link) => {
                        self.badges.states.insert(key, "working".into());
                        self.notice(format!("Agent ({name}) in tab {}.", link.tab_id), false);
                    }
                    Err(error) => self.notice(format!("Agent failed: {error:#}"), true),
                }
            }
            Message::Write(result) => {
                self.writing = false;
                match result {
                    Ok(WriteResult::Created(issue)) => {
                        self.notice(format!("Created {}#{}.", issue.repo, issue.number), false);
                        self.issues.push(issue);
                        self.apply_filter();
                    }
                    Ok(WriteResult::Comment(issue, comment)) => {
                        let key = issue.key();
                        if let Some(comments) = self.comments.get_mut(&key) {
                            comments.push(comment);
                        } else {
                            self.pending_comments.remove(&key);
                            self.comment_errors.remove(&key);
                        }
                        if let Some(stored) = self.issues.iter_mut().find(|i| i.key() == key) {
                            stored.comment_count += 1;
                        }
                        self.apply_filter();
                        self.notice(
                            format!("Commented on {}#{}.", issue.repo, issue.number),
                            false,
                        );
                        self.refresh();
                    }
                    Ok(WriteResult::State(issue)) => {
                        self.notice(
                            format!("{}#{} is {}.", issue.repo, issue.number, issue.state),
                            false,
                        );
                        if issue.state == "closed" {
                            self.issues.retain(|stored| stored.key() != issue.key());
                            let config = self.config.clone();
                            self.job(async move {
                                Message::Cleanup(
                                    cli::cleanup(&config, &issue).await.into_iter().collect(),
                                )
                            });
                        }
                        self.refresh();
                    }
                    Err(error) => self.notice(format!("Issue write failed: {error:#}"), true),
                }
            }
            Message::Cleanup(messages) => {
                for message in messages {
                    let error = message.starts_with("worktree not removed");
                    self.notice(message, error);
                }
            }
            Message::Browser(Err(error)) | Message::Focus(Err(error)) => {
                self.notice(format!("{error:#}"), true)
            }
            Message::Focus(Ok(())) => self.quit = true,
            _ => {}
        }
    }

    fn draw(&mut self, frame: &mut Frame) {
        if frame.area().width < 40 || frame.area().height < 12 {
            self.list_rect = Rect::default();
            self.detail_rect = Rect::default();
            self.filter_rect = Rect::default();
            self.footer_hits.clear();
            self.modal_hits.clear();
            self.input_rect = Rect::default();
            self.title_rect = Rect::default();
            self.body_rect = Rect::default();
            frame.render_widget(
                Paragraph::new("Resize the terminal to at least 40 × 12.")
                    .wrap(Wrap { trim: true }),
                frame.area(),
            );
            return;
        }
        let mut footer_rows = 1;
        let mut footer_width = 0;
        for &(key, label) in ACTIONS {
            let width =
                unicode_width::UnicodeWidthStr::width(format!(" {key} {label} ").as_str()) as u16;
            if footer_width + width > frame.area().width {
                footer_rows += 1;
                footer_width = 0;
            }
            footer_width += width;
        }
        let areas = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(1),
                Constraint::Length(3),
                Constraint::Min(3),
                Constraint::Length(footer_rows),
                Constraint::Length(2),
            ])
            .split(frame.area());
        let header = format!(
            " tissue  {} open · sort: {}{}{}    {}",
            self.shown.len(),
            self.sort.name(),
            if self.refreshing {
                " · loading…"
            } else {
                ""
            },
            if self.writing { " · writing…" } else { "" },
            chrono::Local::now().format("%H:%M")
        );
        frame.render_widget(
            Paragraph::new(header).style(
                Style::default()
                    .fg(Color::Cyan)
                    .add_modifier(Modifier::BOLD),
            ),
            areas[0],
        );
        self.filter_rect = areas[1];
        self.filter.set_block(block(
            "Filter by repo, title, label, or author",
            self.focus == Focus::Filter,
        ));
        self.filter
            .set_cursor_style(cursor_style(self.focus == Focus::Filter));
        frame.render_widget(&self.filter, areas[1]);
        if self.focus == Focus::Filter {
            self.filter_origin = viewport_origin(frame, &self.filter, areas[1]);
        }
        let body = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Percentage(48), Constraint::Percentage(52)])
            .split(areas[2]);
        self.list_rect = body[0];
        self.detail_rect = body[1];
        let rows = self.shown.iter().map(|issue| {
            let badge = match self.badges.states.get(&issue.key()).map(String::as_str) {
                Some("working") => "●",
                Some("blocked") => "▲",
                Some("idle") => "○",
                Some("done") => "✓",
                Some("error") => "✗",
                _ => "",
            };
            Row::new(vec![
                badge.into(),
                issue.short_repo().into(),
                issue.number.to_string(),
                issue.title.clone(),
                age(issue.updated),
            ])
        });
        let table = Table::new(
            rows,
            [
                Constraint::Length(2),
                Constraint::Percentage(25),
                Constraint::Length(5),
                Constraint::Min(3),
                Constraint::Length(4),
            ],
        )
        .header(
            Row::new(["", "Repo", "#", "Title", "Age"])
                .style(Style::default().add_modifier(Modifier::BOLD)),
        )
        .block(block("Issues", self.focus == Focus::List))
        .row_highlight_style(
            Style::default()
                .bg(Color::DarkGray)
                .add_modifier(Modifier::BOLD),
        );
        frame.render_stateful_widget(table, body[0], &mut self.selected);
        let paragraph = Paragraph::new(self.detail.clone()).wrap(Wrap { trim: false });
        self.detail_height = paragraph.line_count(body[1].width.saturating_sub(2));
        frame.render_widget(
            paragraph
                .block(block(
                    "Issue and comments · tab to scroll",
                    self.focus == Focus::Detail,
                ))
                .scroll((self.detail_scroll, 0)),
            body[1],
        );
        self.footer_hits.clear();
        let mut x = areas[3].x;
        let mut y = areas[3].y;
        for &(key, label) in ACTIONS {
            let text = format!(" {key} {label} ");
            let width = unicode_width::UnicodeWidthStr::width(text.as_str()) as u16;
            if x + width > areas[3].right() {
                x = areas[3].x;
                y += 1;
            }
            if y >= areas[3].bottom() {
                break;
            }
            let rect = Rect::new(x, y, width.min(areas[3].width), 1);
            frame.render_widget(
                Paragraph::new(text).style(Style::default().fg(Color::Cyan)),
                rect,
            );
            self.footer_hits.push((rect, key));
            x += width;
        }
        while self
            .notices
            .front()
            .is_some_and(|(_, _, at)| at.elapsed() > Duration::from_secs(15))
        {
            self.notices.pop_front();
        }
        let notices: Vec<_> = self
            .notices
            .iter()
            .rev()
            .take(2)
            .rev()
            .map(|(message, error, _)| {
                Line::styled(
                    message.clone(),
                    Style::default().fg(if *error { Color::Red } else { Color::Green }),
                )
            })
            .collect();
        frame.render_widget(Paragraph::new(notices), areas[4]);
        self.draw_modal(frame);
    }

    fn draw_modal(&mut self, frame: &mut Frame) {
        self.modal_hits.clear();
        self.input_rect = Rect::default();
        self.title_rect = Rect::default();
        self.body_rect = Rect::default();
        let Some(modal) = self.modal.as_mut() else {
            return;
        };
        let editor = matches!(modal, Modal::Editor(_));
        let area = centered(
            frame.area(),
            if editor { 90 } else { 70 },
            if editor { 85 } else { 65 },
        );
        frame.render_widget(Clear, area);
        let title = match modal {
            Modal::Repo(p) | Modal::Forge(p) => format!(
                "{}{}",
                p.title,
                if p.loading { " (reading repos…)" } else { "" }
            ),
            Modal::Harness(issue) => format!("Start an agent on #{}", issue.number),
            Modal::Confirm(issue) => format!("Close {}#{}?", issue.repo, issue.number),
            Modal::Editor(e) => match &e.kind {
                EditKind::Comment(issue) => format!(
                    "Comment on {}#{} — {}",
                    issue.repo, issue.number, issue.title
                ),
                EditKind::New { repo, .. } => format!("New issue in {repo}"),
                EditKind::Config(path) => format!("Edit {}", path.display()),
            },
        };
        let outer = block(&title, true);
        let inner = outer.inner(area);
        frame.render_widget(outer, area);
        match modal {
            Modal::Editor(editor) => {
                let has_title = matches!(editor.kind, EditKind::New { .. });
                let areas = Layout::default()
                    .direction(Direction::Vertical)
                    .constraints([
                        Constraint::Length(if has_title { 3 } else { 0 }),
                        Constraint::Min(1),
                        Constraint::Length(1),
                    ])
                    .split(inner);
                self.title_rect = areas[0];
                self.body_rect = areas[1];
                if has_title {
                    editor.title.set_block(block("Title", editor.title_focus));
                    editor
                        .title
                        .set_cursor_style(cursor_style(editor.title_focus));
                    frame.render_widget(&editor.title, areas[0]);
                    if editor.title_focus {
                        self.title_origin = viewport_origin(frame, &editor.title, areas[0]);
                    }
                }
                editor.body.set_block(block(
                    if matches!(editor.kind, EditKind::Config(_)) {
                        "TOML"
                    } else {
                        "Body"
                    },
                    !editor.title_focus,
                ));
                editor
                    .body
                    .set_cursor_style(cursor_style(!editor.title_focus));
                frame.render_widget(&editor.body, areas[1]);
                if !editor.title_focus {
                    self.body_origin = viewport_origin(frame, &editor.body, areas[1]);
                }
                frame.render_widget(
                    Paragraph::new("ctrl+s submit/save · tab title/body · escape cancel"),
                    areas[2],
                );
            }
            Modal::Repo(picker) | Modal::Forge(picker) => {
                let has_input = picker.repo.is_none();
                let areas = Layout::default()
                    .direction(Direction::Vertical)
                    .constraints([
                        Constraint::Length(if has_input { 3 } else { 0 }),
                        Constraint::Min(1),
                        Constraint::Length(1),
                    ])
                    .split(inner);
                self.input_rect = areas[0];
                if has_input {
                    picker
                        .input
                        .set_block(block("Repository", !picker.list_focus));
                    picker
                        .input
                        .set_cursor_style(cursor_style(!picker.list_focus));
                    frame.render_widget(&picker.input, areas[0]);
                    if !picker.list_focus {
                        self.input_origin = viewport_origin(frame, &picker.input, areas[0]);
                    }
                }
                let shown = picker.shown();
                let list = List::new(shown.iter().map(|s| ListItem::new(s.clone())))
                    .highlight_style(Style::default().bg(Color::DarkGray));
                frame.render_stateful_widget(list, areas[1], &mut picker.selected);
                for row in 0..areas[1].height {
                    let index = picker.selected.offset() + usize::from(row);
                    if index < shown.len() {
                        self.modal_hits.push((
                            Rect::new(areas[1].x, areas[1].y + row, areas[1].width, 1),
                            index,
                        ));
                    }
                }
                frame.render_widget(
                    Paragraph::new("enter accept · ↑↓ list · tab input/list · escape cancel"),
                    areas[2],
                );
            }
            Modal::Harness(_) => {
                for (i, harness) in self
                    .config
                    .harnesses
                    .iter()
                    .enumerate()
                    .take(inner.height.saturating_sub(1).into())
                {
                    let rect = Rect::new(inner.x, inner.y + i as u16, inner.width, 1);
                    let text = format!(
                        " {}  {}{}",
                        harness.key,
                        harness.name,
                        if harness == self.config.harness() {
                            "  (default)"
                        } else {
                            ""
                        }
                    );
                    frame.render_widget(Paragraph::new(text), rect);
                    self.modal_hits.push((rect, i));
                }
                frame.render_widget(
                    Paragraph::new("key start · enter default · escape cancel"),
                    Rect::new(inner.x, inner.bottom().saturating_sub(1), inner.width, 1),
                );
            }
            Modal::Confirm(issue) => {
                frame.render_widget(
                    Paragraph::new(issue.title.clone()),
                    Rect::new(inner.x, inner.y, inner.width, 1),
                );
                let yes = Rect::new(inner.x, inner.y.saturating_add(2), 20.min(inner.width), 1);
                let no = Rect::new(inner.x, inner.y.saturating_add(3), 20.min(inner.width), 1);
                frame.render_widget(
                    Paragraph::new("[y / enter] Close").style(Style::default().fg(Color::Red)),
                    yes,
                );
                frame.render_widget(Paragraph::new("[n / escape] Cancel"), no);
                self.modal_hits.extend([(yes, 0), (no, 1)]);
            }
        }
    }
}

impl Drop for App {
    fn drop(&mut self) {
        for job in &self.jobs {
            job.abort();
        }
    }
}

fn single_line_input(input: &mut TextArea<'static>, key: KeyEvent) {
    if !matches!(key.code, KeyCode::Enter)
        && !(key.modifiers.contains(KeyModifiers::CONTROL)
            && matches!(key.code, KeyCode::Char('m' | 'j')))
    {
        input.input(key);
    }
}

fn viewport_origin(frame: &mut Frame, input: &TextArea<'static>, area: Rect) -> (usize, usize) {
    // TextArea has no public viewport accessor. Infer its origin from the
    // rendered cursor so mouse positioning also works after scrolling.
    let (row, col) = input.cursor();
    let prefix: String = input.lines()[row].chars().take(col).collect();
    let width = unicode_width::UnicodeWidthStr::width(prefix.as_str());
    for y in area.y.saturating_add(1)..area.bottom().saturating_sub(1) {
        for x in area.x.saturating_add(1)..area.right().saturating_sub(1) {
            if frame.buffer_mut()[(x, y)]
                .modifier
                .contains(Modifier::REVERSED)
            {
                return (
                    row.saturating_sub(usize::from(y - area.y - 1)),
                    width.saturating_sub(usize::from(x - area.x - 1)),
                );
            }
        }
    }
    (0, 0)
}

fn place_cursor(
    input: &mut TextArea<'static>,
    area: Rect,
    origin: (usize, usize),
    position: Position,
) {
    let row = (origin.0 + usize::from(position.y.saturating_sub(area.y + 1)))
        .min(input.lines().len() - 1);
    let target = origin.1 + usize::from(position.x.saturating_sub(area.x + 1));
    let mut width = 0;
    let mut column = 0;
    for ch in input.lines()[row].chars() {
        let next = width + unicode_width::UnicodeWidthChar::width(ch).unwrap_or(0);
        if next > target {
            break;
        }
        width = next;
        column += 1;
    }
    input.move_cursor(tui_textarea::CursorMove::Jump(
        row.min(usize::from(u16::MAX)) as u16,
        column.min(usize::from(u16::MAX)) as u16,
    ));
}

fn cursor_style(focused: bool) -> Style {
    if focused {
        Style::default().add_modifier(Modifier::REVERSED)
    } else {
        Style::default()
    }
}

fn block(title: &str, focused: bool) -> Block<'static> {
    Block::default()
        .borders(Borders::ALL)
        .title(title.to_owned())
        .border_style(Style::default().fg(if focused {
            Color::Cyan
        } else {
            Color::DarkGray
        }))
}

fn centered(area: Rect, width: u16, height: u16) -> Rect {
    let w = area.width.saturating_mul(width) / 100;
    let h = area.height.saturating_mul(height) / 100;
    Rect::new(
        area.x + (area.width - w) / 2,
        area.y + (area.height - h) / 2,
        w,
        h,
    )
}

pub fn detail_markdown(issue: &Issue, comments: Option<&[Comment]>, error: Option<&str>) -> String {
    let labels = issue
        .labels
        .iter()
        .map(|l| format!("`{l}`"))
        .collect::<Vec<_>>()
        .join(" · ");
    let mut text = format!(
        "# {}\n\n**{}#{}** · {} · {} · {}\n\n{}\n\n{}\n\n---\n\n",
        issue.title,
        issue.repo,
        issue.number,
        issue.state,
        issue.author,
        issue.forge,
        labels,
        if issue.body.trim().is_empty() {
            "_The issue has no body._"
        } else {
            issue.body.trim()
        }
    );
    if let Some(error) = error {
        text.push_str(&format!("{error}\n\nPress r to retry.\n"));
    } else if let Some(comments) = comments {
        if comments.is_empty() {
            text.push_str("_No comments._");
        }
        for comment in comments {
            text.push_str(&format!(
                "**{}** · {}\n\n{}\n\n---\n\n",
                comment.author,
                comment.created.format("%Y-%m-%d %H:%M"),
                if comment.body.trim().is_empty() {
                    "_empty_"
                } else {
                    comment.body.trim()
                }
            ));
        }
    } else {
        text.push_str(&format!("_Loading {} comments…_", issue.comment_count));
    }
    text
}

pub async fn open_browser(url: &str) -> Result<()> {
    let command = env::var("BROWSER").unwrap_or_else(|_| "xdg-open".into());
    let mut args = shlex::split(&command).context("invalid quoting in BROWSER")?;
    if args.is_empty() {
        bail!("BROWSER is empty");
    }
    let mut replaced = false;
    for arg in &mut args {
        if arg.contains("%s") {
            *arg = arg.replace("%s", url);
            replaced = true;
        }
    }
    if !replaced {
        args.push(url.into());
    }
    let result = tokio::time::timeout(
        Duration::from_secs(10),
        tokio::process::Command::new(&args[0])
            .args(&args[1..])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .status(),
    )
    .await
    .context("browser timed out")??;
    if !result.success() {
        bail!("browser failed ({result})");
    }
    Ok(())
}

struct TerminalGuard {
    active: bool,
}

impl TerminalGuard {
    fn restore(&mut self) -> Result<()> {
        if !self.active {
            return Ok(());
        }
        self.active = false;
        leave_terminal()
    }
}

fn enter_terminal() -> Result<()> {
    enable_raw_mode().context("cannot enter terminal mode")?;
    execute!(
        io::stdout(),
        EnterAlternateScreen,
        EnableMouseCapture,
        EnableBracketedPaste
    )?;
    Ok(())
}

fn leave_terminal() -> Result<()> {
    let commands = execute!(
        io::stdout(),
        DisableMouseCapture,
        DisableBracketedPaste,
        LeaveAlternateScreen,
        crossterm::cursor::Show
    );
    let raw = disable_raw_mode();
    commands?;
    raw?;
    Ok(())
}

impl Drop for TerminalGuard {
    fn drop(&mut self) {
        if let Err(error) = self.restore() {
            eprintln!("tissue: terminal cleanup failed: {error}");
        }
    }
}

pub async fn run(config: Config, forges: Forges) -> Result<()> {
    let mut guard = TerminalGuard { active: true };
    enter_terminal()?;
    let previous_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let mut guard = TerminalGuard { active: true };
        if let Err(error) = guard.restore() {
            eprintln!("tissue: terminal cleanup failed: {error}");
        }
        previous_hook(info);
    }));
    let mut terminal = Terminal::new(CrosstermBackend::new(io::stdout()))?;
    let result = event_loop(&mut terminal, config, forges).await;
    io::stdout().flush()?;
    guard.restore()?;
    result
}

async fn event_loop(
    terminal: &mut Terminal<CrosstermBackend<Stdout>>,
    config: Config,
    forges: Forges,
) -> Result<()> {
    let (sender, mut receiver) = mpsc::unbounded_channel();
    let mut app = App::new(config, forges, sender);
    let mut events = EventStream::new();
    let mut tick = tokio::time::interval(Duration::from_millis(100));
    let mut badges = tokio::time::interval(Duration::from_secs(5));
    let mut terminate = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
    app.refresh();
    while !app.quit {
        terminal.draw(|frame| app.draw(frame))?;
        tokio::select! {
            event = events.next() => match event {
                Some(Ok(Event::Key(key))) => app.key(key),
                Some(Ok(Event::Mouse(mouse))) => app.mouse(mouse),
                Some(Ok(Event::Paste(text))) => app.paste(&text),
                Some(Ok(_)) => {},
                Some(Err(error)) => return Err(error.into()),
                None => break,
            },
            Some(message) = receiver.recv() => app.message(message),
            _ = badges.tick() => app.poll(),
            _ = tick.tick() => {},
            result = tokio::signal::ctrl_c() => { result?; break; },
            _ = terminate.recv() => break,
        }
        if let Some(scope) = app.reconnect {
            // token_cmd may prompt (pass opens pinentry on GPG_TTY). Hand the
            // terminal back while it runs, then take it again and redraw.
            // Dropping the event stream stops its reader thread, so it
            // cannot take the keys typed into the prompt.
            drop(events);
            leave_terminal()?;
            let forges = match scope {
                Reconnect::Failed => app.forges.retry(&app.config).await,
                Reconnect::All => Forges::connect(&app.config).await,
            };
            enter_terminal()?;
            events = EventStream::new();
            terminal.clear()?;
            app.reconnected(forges);
        }
    }
    Ok(())
}
