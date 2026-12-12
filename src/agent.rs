use crate::{
    config::{self, Config, Harness},
    models::{Comment, Issue},
    process, worktree,
};
use anyhow::{Context, Result, bail};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::BTreeMap,
    env, fs,
    io::Write,
    path::{Path, PathBuf},
};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Link {
    pub issue_key: String,
    pub pane_id: String,
    pub tab_id: String,
    pub brief: String,
    pub created: String,
    #[serde(default)]
    pub harness: String,
}

pub fn in_herdr() -> bool {
    env::var_os("HERDR_WORKSPACE_ID").is_some_and(|s| !s.is_empty())
}

async fn herdr(args: &[&str]) -> Result<Value> {
    let text = process::run("herdr", args, 20).await?;
    if text.trim().is_empty() {
        return Ok(serde_json::json!({}));
    }
    serde_json::from_str(&text).context("herdr returned no JSON")
}

pub fn workspace_of(tab: &str) -> Option<&str> {
    tab.split_once(':').map(|(workspace, _)| workspace)
}

pub async fn focus(link: &Link) -> Result<()> {
    if let Some(workspace) = workspace_of(&link.tab_id) {
        herdr(&["workspace", "focus", workspace]).await?;
    }
    herdr(&["tab", "focus", &link.tab_id]).await?;
    Ok(())
}

pub fn slug(text: &str, limit: usize) -> String {
    let cleaned: String = text
        .chars()
        .filter(|c| c.is_alphanumeric() || c.is_whitespace() || matches!(c, '_' | '-'))
        .collect();
    let value: String = cleaned
        .split_whitespace()
        .collect::<Vec<_>>()
        .join("-")
        .to_lowercase()
        .chars()
        .take(limit)
        .collect();
    let value = value.trim_matches('-');
    if value.is_empty() {
        "issue".into()
    } else {
        value.into()
    }
}

pub fn tab_label(issue: &Issue, limit: usize) -> String {
    let prefix = format!("#{}", issue.number);
    let title = issue.title.split_whitespace().collect::<Vec<_>>().join(" ");
    if title.is_empty() || prefix.chars().count() + 2 >= limit {
        return prefix;
    }
    let label = format!("{prefix} {title}");
    if label.chars().count() <= limit {
        return label;
    }
    format!(
        "{prefix} {}…",
        title
            .chars()
            .take(limit - prefix.chars().count() - 2)
            .collect::<String>()
            .trim_end()
    )
}

pub fn is_ready(issue: &Issue, labels: &[String]) -> bool {
    issue.labels.iter().any(|label| {
        labels
            .iter()
            .any(|wanted| wanted.to_lowercase() == label.to_lowercase())
    })
}

/// How the agent starts: implement at once, or agree the scope first.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// The issue has a label from `ready_labels`.
    Ready,
    /// The issue has no ready label.
    Scope,
}

impl Mode {
    pub fn of(issue: &Issue, ready_labels: &[String]) -> Self {
        if is_ready(issue, ready_labels) {
            Self::Ready
        } else {
            Self::Scope
        }
    }

    /// The value of the `Mode` field in the brief. Part of the brief contract.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ready => "ready",
            Self::Scope => "scope",
        }
    }
}

/// How the agent learns its task.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Task<'a> {
    /// The built-in prompt text for the mode, as the task section at the
    /// end of the brief.
    BuiltIn,
    /// The configured `brief_instruction`, and no other prompt text. It goes
    /// in the seed prompt, so the brief holds only the issue data.
    Instruction(&'a str),
}

impl<'a> Task<'a> {
    pub fn from_config(config: &'a Config) -> Self {
        config
            .brief_instruction
            .as_deref()
            .map_or(Self::BuiltIn, Self::Instruction)
    }
}

pub fn brief_text(
    issue: &Issue,
    comments: &[Comment],
    repo: &Path,
    mode: Mode,
    task: Task,
) -> String {
    let mut text = format!(
        "# {}#{} — {}\n\n- Key: {}\n- Mode: {}\n- Forge: {}\n- URL: {}\n- State: {}\n- Author: {}\n- Labels: {}\n- Worktree: {}\n\n## Issue body\n\n{}\n\n",
        issue.repo,
        issue.number,
        issue.title,
        issue.key(),
        mode.as_str(),
        issue.forge,
        issue.url,
        issue.state,
        issue.author,
        if issue.labels.is_empty() {
            "none".into()
        } else {
            issue.labels.join(", ")
        },
        repo.display(),
        if issue.body.trim().is_empty() {
            "_The issue has no body._"
        } else {
            issue.body.trim()
        }
    );
    if !comments.is_empty() {
        text.push_str(&format!("## Comments ({})\n\n", comments.len()));
        for comment in comments {
            text.push_str(&format!(
                "### {} — {}\n\n{}\n\n",
                comment.author,
                comment
                    .created
                    .with_timezone(&Utc)
                    .format("%Y-%m-%d %H:%M UTC"),
                if comment.body.trim().is_empty() {
                    "_empty_"
                } else {
                    comment.body.trim()
                }
            ));
        }
    }
    match task {
        Task::Instruction(_) => {
            text.truncate(text.trim_end().len());
            text.push('\n');
        }
        Task::BuiltIn => {
            let prompt = match mode {
                Mode::Ready => include_str!("prompts/work.txt"),
                Mode::Scope => include_str!("prompts/discuss.txt"),
            };
            text.push_str(
                &prompt
                    .replace("{repo_path}", &repo.display().to_string())
                    .replace("{key}", &issue.key()),
            );
        }
    }
    text
}

pub fn write_brief(
    issue: &Issue,
    comments: &[Comment],
    config: &Config,
    repo: &Path,
) -> Result<PathBuf> {
    let directory = config.brief_dir();
    fs::create_dir_all(&directory)?;
    let path = directory.join(format!(
        "{}-{}-{}.md",
        slug(&issue.forge, 16),
        slug(issue.short_repo(), 24),
        issue.number
    ));
    fs::write(
        &path,
        brief_text(
            issue,
            comments,
            repo,
            Mode::of(issue, &config.ready_labels),
            Task::from_config(config),
        ),
    )?;
    Ok(path)
}

/// The harness command with the shell-quoted seed prompt in place of
/// `{prompt}`. The seed prompt is one line, so a pane that types it in
/// submits it whole.
pub fn build_command(template: &str, brief: &Path, task: Task) -> Result<String> {
    if !template.contains("{prompt}") {
        bail!("agent.command must contain the {{prompt}} placeholder");
    }
    let prompt = match task {
        Task::BuiltIn => format!(
            "Read {} and follow the task section at the end of it.",
            brief.display()
        ),
        Task::Instruction(instruction) => {
            let instruction = instruction
                .lines()
                .map(str::trim)
                .filter(|line| !line.is_empty())
                .collect::<Vec<_>>()
                .join(" ");
            assert!(
                !instruction.is_empty(),
                "config rejects an empty brief_instruction"
            );
            format!("Read the issue brief at {}. {instruction}", brief.display())
        }
    };
    if prompt.contains(['\n', '\r']) {
        bail!("the brief path {} holds a line break", brief.display());
    }
    // Always quote the prompt, including apostrophes in the brief path.
    let quoted = format!("'{}'", prompt.replace('\'', "'\"'\"'"));
    Ok(template.replace("{prompt}", &quoted))
}

fn tab_ids(value: &Value) -> Result<(String, String)> {
    let result = &value["result"];
    Ok((
        result["root_pane"]["pane_id"]
            .as_str()
            .context("herdr returned no pane")?
            .into(),
        result["tab"]["tab_id"]
            .as_str()
            .context("herdr returned no tab")?
            .into(),
    ))
}

pub async fn open_tab(issue: &Issue, cwd: &Path) -> Result<(String, String)> {
    let payload = herdr(&["workspace", "list"]).await?;
    let workspaces = payload["result"]["workspaces"]
        .as_array()
        .context("herdr returned no workspace list")?;
    let workspace = workspaces
        .iter()
        .find(|w| w["label"].as_str() == Some(&issue.repo))
        .and_then(|w| w["workspace_id"].as_str());
    let label = tab_label(issue, 32);
    let env = format!("TISSUE_ISSUE={}", issue.key());
    let cwd = cwd.to_string_lossy();
    if let Some(workspace) = workspace {
        tab_ids(
            &herdr(&[
                "tab",
                "create",
                "--workspace",
                workspace,
                "--cwd",
                &cwd,
                "--label",
                &label,
                "--env",
                &env,
                "--no-focus",
            ])
            .await?,
        )
    } else {
        let ids = tab_ids(
            &herdr(&[
                "workspace",
                "create",
                "--cwd",
                &cwd,
                "--label",
                &issue.repo,
                "--env",
                &env,
                "--no-focus",
            ])
            .await?,
        )?;
        herdr(&["tab", "rename", &ids.1, &label]).await?;
        Ok(ids)
    }
}

pub fn load_links(path: &Path) -> Result<BTreeMap<String, Link>> {
    match fs::read_to_string(path) {
        Ok(text) => serde_json::from_str(&text)
            .with_context(|| format!("invalid agent state in {}", path.display())),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(BTreeMap::new()),
        Err(error) => Err(error).with_context(|| format!("cannot read {}", path.display())),
    }
}

pub fn save_link(link: &Link, path: &Path) -> Result<()> {
    let mut links = load_links(path)?;
    links.insert(link.issue_key.clone(), link.clone());
    let directory = path.parent().context("agent state path has no parent")?;
    fs::create_dir_all(directory)?;
    let mut temporary = tempfile::NamedTempFile::new_in(directory)?;
    temporary.write_all(serde_json::to_string_pretty(&links)?.as_bytes())?;
    temporary.as_file().sync_all()?;
    temporary.persist(path).context("cannot save agent state")?;
    Ok(())
}

/// The local checkout of the repository of `issue`. A missing checkout is
/// cloned. An unmapped checkout must hold that repository, and its path is
/// recorded under `[repos]` in the configuration file.
pub async fn checkout(config: &Config, issue: &Issue) -> Result<PathBuf> {
    let checkout = config.checkout(&issue.repo)?;
    let path = checkout.path();
    let forge = config.forge(&issue.forge)?;
    if path.exists() {
        if !path.is_dir() {
            bail!("{} exists and is not a directory", path.display());
        }
        if let config::Checkout::Default(_) = checkout {
            let origin = worktree::git(path, &["remote", "get-url", "origin"])
                .await
                .with_context(|| format!("cannot read the origin of {}", path.display()))?;
            let wanted = (forge.host(), issue.repo.to_lowercase());
            let actual = config::parse_remote_url(&origin)
                .map(|(host, repo)| (Some(host), repo.to_lowercase()));
            if actual.as_ref() != Some(&wanted) {
                bail!(
                    "{} holds {}, not {}",
                    path.display(),
                    origin.trim(),
                    issue.repo
                );
            }
        }
    } else {
        let parent = path.parent().context("checkout path has no parent")?;
        fs::create_dir_all(parent)
            .with_context(|| format!("cannot create {}", parent.display()))?;
        let url = forge.clone_url(&issue.repo)?;
        process::run(
            "git",
            &["clone", "--quiet", "--", &url, &path.to_string_lossy()],
            CLONE_SECONDS,
        )
        .await
        .with_context(|| format!("cannot clone {url} into {}", path.display()))?;
    }
    assert!(path.is_dir());
    if let (config::Checkout::Default(_), Some(source)) = (&checkout, &config.source) {
        config::record_repo(source, &issue.repo, path, &forge.name)?;
    }
    Ok(path.to_path_buf())
}

/// The upper bound on one `git clone`. A large repository on a slow link
/// takes minutes; a hung clone ends here.
const CLONE_SECONDS: u64 = 600;

pub async fn spawn(
    issue: &Issue,
    comments: &[Comment],
    config: &Config,
    harness: &Harness,
) -> Result<Link> {
    if !in_herdr() {
        bail!("Not running inside herdr. Start tissue from a herdr pane.");
    }
    load_links(&config::state_path())?;
    // Check the template before cloning, or creating a worktree or a tab.
    let task = Task::from_config(config);
    build_command(&harness.command, &config.brief_dir().join("brief.md"), task)?;
    let repo = checkout(config, issue).await?;
    let cwd = worktree::ensure(&repo, issue, &config.worktree_root()).await?;
    let brief = write_brief(issue, comments, config, &cwd)?;
    let (pane_id, tab_id) = open_tab(issue, &cwd).await?;
    herdr(&[
        "pane",
        "run",
        &pane_id,
        &build_command(&harness.command, &brief, task)?,
    ])
    .await?;
    let link = Link {
        issue_key: issue.key(),
        pane_id,
        tab_id,
        brief: brief.display().to_string(),
        created: Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, false),
        harness: harness.name.clone(),
    };
    save_link(&link, &config::state_path())?;
    Ok(link)
}

pub async fn badges() -> Result<BTreeMap<String, String>> {
    if !in_herdr() {
        return Ok(BTreeMap::new());
    }
    let payload = herdr(&["agent", "list"]).await?;
    let agents = payload["result"]["agents"]
        .as_array()
        .context("herdr returned no agent list")?;
    let live: BTreeMap<_, _> = agents
        .iter()
        .filter_map(|a| {
            a["pane_id"].as_str().map(|pane| {
                (
                    pane.to_owned(),
                    a["agent_status"].as_str().unwrap_or("unknown").to_owned(),
                )
            })
        })
        .collect();
    Ok(load_links(&config::state_path())?
        .into_iter()
        .filter_map(|(key, link)| live.get(&link.pane_id).map(|status| (key, status.clone())))
        .collect())
}
