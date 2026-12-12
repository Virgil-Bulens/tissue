use crate::{dirname, process};
use anyhow::{Context, Result, bail};
use std::{
    collections::{BTreeMap, HashSet},
    env, fs,
    path::{Path, PathBuf},
};
use toml::Value;
use url::Url;

pub const EXAMPLE: &str = include_str!("../config.example.toml");

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ForgeConfig {
    pub name: String,
    pub kind: String,
    pub url: String,
    pub token_cmd: String,
    pub query: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Harness {
    pub name: String,
    pub key: char,
    pub command: String,
}

#[derive(Clone, Debug)]
pub struct Config {
    pub forges: Vec<ForgeConfig>,
    pub hide_authors: HashSet<String>,
    pub hide_pulls: bool,
    pub harnesses: Vec<Harness>,
    pub default_harness: String,
    pub ready_labels: Vec<String>,
    /// Replaces the built-in task text when set. It goes in the seed prompt.
    pub brief_instruction: Option<String>,
    pub workspace_root: PathBuf,
    pub repo_paths: BTreeMap<String, String>,
    pub repo_forges: BTreeMap<String, String>,
    pub source: Option<PathBuf>,
}

fn string(value: &Value, key: &str, default: &str) -> Result<String> {
    match value.get(key) {
        Some(value) => value
            .as_str()
            .map(str::to_owned)
            .with_context(|| format!("{key} must be a string")),
        None => Ok(default.into()),
    }
}

fn strings(value: Option<&Value>, default: &[&str]) -> Result<Vec<String>> {
    match value {
        None => Ok(default.iter().map(|s| (*s).into()).collect()),
        Some(value) => value
            .as_array()
            .context("expected an array")?
            .iter()
            .map(|v| v.as_str().map(str::to_owned).context("expected a string"))
            .collect(),
    }
}

fn mapping(value: Option<&Value>) -> Result<BTreeMap<String, String>> {
    match value {
        None => Ok(BTreeMap::new()),
        Some(value) => value
            .as_table()
            .context("expected a table")?
            .iter()
            .map(|(key, value)| {
                Ok((
                    key.clone(),
                    value.as_str().context("expected a string")?.into(),
                ))
            })
            .collect(),
    }
}

pub fn expand_home(path: &str) -> PathBuf {
    if (path == "~" || path.starts_with("~/"))
        && let Some(home) = env::var_os("HOME")
    {
        return PathBuf::from(home).join(path.strip_prefix("~/").unwrap_or(""));
    }
    PathBuf::from(path)
}

pub fn user_config_path() -> PathBuf {
    env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| expand_home("~/.config"))
        .join("tissue/config.toml")
}

/// The default `workspace_root`: `$XDG_DATA_HOME/tissue`, or
/// `~/.local/share/tissue`. A directory under the data home never collides
/// with a checkout or a binary named `tissue` in the home directory.
pub fn data_dir() -> PathBuf {
    env::var_os("XDG_DATA_HOME")
        .filter(|dir| !dir.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| expand_home("~/.local/share"))
        .join("tissue")
}

pub fn state_path() -> PathBuf {
    env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| expand_home("~/.local/state"))
        .join("tissue/links.json")
}

pub fn find_git_root(start: &Path) -> Option<PathBuf> {
    start
        .ancestors()
        .find(|path| path.join(".git").exists())
        .map(Path::to_owned)
}

pub fn candidate_paths(cwd: &Path) -> Vec<PathBuf> {
    let mut candidates = vec![cwd.join("config.toml")];
    if let Some(root) = find_git_root(cwd) {
        candidates.push(root.join("config.toml"));
    }
    candidates.push(user_config_path());
    let mut seen = HashSet::new();
    candidates.retain(|path| seen.insert(path.clone()));
    candidates
}

pub fn load(path: Option<&Path>) -> Result<Config> {
    let path = match path {
        Some(path) => path.to_owned(),
        None => {
            let candidates = candidate_paths(&env::current_dir()?);
            candidates
                .iter()
                .find(|p| p.is_file())
                .cloned()
                .with_context(|| {
                    format!(
                        "No config.toml found. Run tissue --init-config, or create one of:\n  {}",
                        candidates
                            .iter()
                            .map(|p| p.display().to_string())
                            .collect::<Vec<_>>()
                            .join("\n  ")
                    )
                })?
        }
    };
    parse(
        &fs::read_to_string(&path).with_context(|| format!("cannot read {}", path.display()))?,
        Some(path),
    )
}

pub fn parse(text: &str, path: Option<PathBuf>) -> Result<Config> {
    let source = path
        .as_ref()
        .map_or_else(|| "config".into(), |p| p.display().to_string());
    let raw: Value = text.parse().context("Invalid TOML")?;
    let entries = raw
        .get("forge")
        .and_then(Value::as_array)
        .with_context(|| format!("{source}: no [[forge]] entries"))?;
    if entries.is_empty() {
        bail!("{source}: no [[forge]] entries");
    }
    let mut forges = vec![];
    for entry in entries {
        for key in ["name", "kind", "url", "token_cmd"] {
            if entry.get(key).is_none() {
                bail!("{source}: forge entry misses {key}");
            }
        }
        forges.push(ForgeConfig {
            name: string(entry, "name", "")?,
            kind: string(entry, "kind", "")?,
            url: string(entry, "url", "")?.trim_end_matches('/').into(),
            token_cmd: string(entry, "token_cmd", "")?,
            query: string(entry, "query", "")?,
        });
    }
    let empty = Value::Table(Default::default());
    let agent = raw.get("agent").unwrap_or(&empty);
    let filters = raw.get("filters").unwrap_or(&empty);
    agent.as_table().context("agent must be a table")?;
    filters.as_table().context("filters must be a table")?;
    let mut harnesses = vec![];
    let mut keys = HashSet::new();
    if let Some(h) = agent.get("harnesses") {
        for (name, entry) in h.as_table().context("agent.harnesses must be a table")? {
            if entry.get("command").is_none() {
                bail!("{source}: harness {name} misses command");
            }
            let command = string(entry, "command", "")?;
            if !command.contains("{prompt}") {
                bail!("{source}: harness {name} command misses {{prompt}}");
            }
            let key = string(entry, "key", &name.chars().take(1).collect::<String>())?;
            let chars: Vec<_> = key.chars().collect();
            if chars.len() != 1 || chars[0].is_control() || chars[0].is_whitespace() {
                bail!("{source}: harness {name} key must be one character");
            }
            if !keys.insert(chars[0]) {
                bail!("{source}: harnesses share key {key}");
            }
            harnesses.push(Harness {
                name: name.clone(),
                key: chars[0],
                command,
            });
        }
    }
    let default_harness = string(agent, "default", "")?;
    if !default_harness.is_empty()
        && !harnesses.is_empty()
        && !harnesses.iter().any(|h| h.name == default_harness)
    {
        bail!("{source}: agent.default names no harness: {default_harness}");
    }
    if harnesses.is_empty() {
        harnesses.push(Harness {
            name: "default".into(),
            key: 'd',
            command: string(agent, "command", "just d")?,
        });
    }
    Ok(Config {
        forges,
        hide_authors: strings(filters.get("hide_authors"), &[])?
            .into_iter()
            .map(|s| s.to_lowercase())
            .collect(),
        hide_pulls: filters
            .get("hide_pulls")
            .map(|v| v.as_bool().context("hide_pulls must be a boolean"))
            .transpose()?
            .unwrap_or(true),
        harnesses,
        default_harness,
        ready_labels: strings(agent.get("ready_labels"), &["ready"])?
            .into_iter()
            .map(|s| s.to_lowercase())
            .collect(),
        brief_instruction: match agent.get("brief_instruction") {
            None => None,
            Some(_) => {
                let instruction = string(agent, "brief_instruction", "")?;
                if instruction.trim().is_empty() {
                    bail!("{source}: agent.brief_instruction must not be empty");
                }
                Some(instruction)
            }
        },
        workspace_root: match agent.get("workspace_root") {
            Some(_) => expand_home(&string(agent, "workspace_root", "")?),
            None => data_dir(),
        },
        repo_paths: mapping(raw.get("repos"))?,
        repo_forges: mapping(raw.get("repo_forge"))?,
        source: path,
    })
}

pub fn save(path: &Path, text: &str) -> Result<Config> {
    let config = parse(text, Some(path.to_owned()))?;
    fs::write(path, text).with_context(|| format!("cannot write {}", path.display()))?;
    Ok(config)
}

pub fn parse_remote_url(url: &str) -> Option<(String, String)> {
    let url = url.trim();
    let (host, path) = if url.contains("://") {
        let parsed = Url::parse(url).ok()?;
        (parsed.host_str()?.to_owned(), parsed.path().to_owned())
    } else {
        let (host, path) = url.split_once(':')?;
        (host.rsplit('@').next()?.into(), path.into())
    };
    if host.is_empty() {
        return None;
    }
    let path = path.trim_matches('/');
    let path = path.strip_suffix(".git").unwrap_or(path);
    let parts: Vec<_> = path.split('/').filter(|p| !p.is_empty()).collect();
    if parts.len() < 2 {
        return None;
    }
    Some((host, parts[parts.len() - 2..].join("/")))
}

impl ForgeConfig {
    /// The HTTPS URL that `git clone` takes for `repo` on this forge.
    pub fn clone_url(&self, repo: &str) -> Result<String> {
        assert!(repo.contains('/'), "repo has no owner: {repo:?}");
        let base = if self.kind.eq_ignore_ascii_case("github") {
            format!(
                "https://{}",
                self.host()
                    .with_context(|| format!("forge {} has no host", self.name))?
            )
        } else {
            self.url.clone()
        };
        Ok(format!("{}/{repo}.git", base.trim_end_matches('/')))
    }

    pub fn host(&self) -> Option<String> {
        let parsed = Url::parse(&self.url).ok()?;
        let host = parsed.host_str()?;
        Some(
            if self.kind.eq_ignore_ascii_case("github") && host == "api.github.com" {
                "github.com"
            } else {
                host
            }
            .into(),
        )
    }
}

/// The local checkout of a repository.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Checkout {
    /// Mapped under `[repos]`.
    Mapped(PathBuf),
    /// Not mapped: `<workspace_root>/repos/<name>`. `tissue` clones it there
    /// and records the path under `[repos]`.
    Default(PathBuf),
}

impl Checkout {
    pub fn path(&self) -> &Path {
        match self {
            Self::Mapped(path) | Self::Default(path) => path,
        }
    }
}

/// The name part of `owner/name`, checked to be one safe path component.
fn repo_name(repo: &str) -> Result<&str> {
    let name = repo
        .split_once('/')
        .map(|(_, name)| name)
        .with_context(|| format!("Not a repo: {repo:?}. Expected owner/name."))?;
    if !dirname::is_dir_name(name.as_bytes()) {
        bail!("Repo name {name:?} is not a safe directory name.");
    }
    debug_assert!(!name.contains('/') && name != "." && name != "..");
    Ok(name)
}

/// Write `repo` = `path` under `[repos]` and `repo` = `forge` under
/// `[repo_forge]` in the configuration file at `source`. Comments and other
/// entries stay as they are.
pub fn record_repo(source: &Path, repo: &str, path: &Path, forge: &str) -> Result<()> {
    assert!(!repo.is_empty() && !forge.is_empty());
    let mut doc: toml_edit::DocumentMut = fs::read_to_string(source)
        .with_context(|| format!("cannot read {}", source.display()))?
        .parse()?;
    for (table, value) in [
        ("repos", path.to_string_lossy().into_owned()),
        ("repo_forge", forge.to_owned()),
    ] {
        if !doc.contains_key(table) {
            doc[table] = toml_edit::Item::Table(toml_edit::Table::new());
        }
        doc[table][repo] = toml_edit::value(value);
    }
    fs::write(source, doc.to_string())
        .with_context(|| format!("cannot record repository mapping in {}", source.display()))
}

impl Config {
    pub fn repo_path(&self, repo: &str) -> Result<PathBuf> {
        Ok(self.checkout(repo)?.path().to_path_buf())
    }

    pub fn checkout(&self, repo: &str) -> Result<Checkout> {
        if let Some(path) = self.repo_paths.get(repo) {
            return Ok(Checkout::Mapped(expand_home(path)));
        }
        let path = self.workspace_root.join("repos").join(repo_name(repo)?);
        assert!(path.starts_with(&self.workspace_root));
        Ok(Checkout::Default(path))
    }

    pub fn harness(&self) -> &Harness {
        self.harnesses
            .iter()
            .find(|h| h.name == self.default_harness)
            .unwrap_or(&self.harnesses[0])
    }

    pub fn forge(&self, name: &str) -> Result<&ForgeConfig> {
        self.forges
            .iter()
            .find(|f| f.name == name)
            .with_context(|| {
                format!(
                    "no forge named '{name}'. Configured: {}",
                    self.forges
                        .iter()
                        .map(|f| f.name.as_str())
                        .collect::<Vec<_>>()
                        .join(", ")
                )
            })
    }

    pub fn brief_dir(&self) -> PathBuf {
        self.workspace_root.join("tmp/tissue")
    }
    pub fn worktree_root(&self) -> PathBuf {
        self.workspace_root.join("worktrees")
    }

    pub async fn recognize(&mut self, cwd: &Path) -> Result<Option<(String, String)>> {
        let Some(root) = find_git_root(cwd) else {
            return Ok(None);
        };
        let root = root.canonicalize()?;
        for (repo, path) in &self.repo_paths {
            if expand_home(path).canonicalize().ok().as_ref() == Some(&root)
                && let Some(forge) = self.repo_forges.get(repo)
                && self.forges.iter().any(|f| &f.name == forge)
            {
                return Ok(Some((forge.clone(), repo.clone())));
            }
        }
        let result = process::output(
            "git",
            &["-C", &root.to_string_lossy(), "remote", "get-url", "origin"],
            10,
        )
        .await?;
        if !result.status.success() {
            let error = String::from_utf8_lossy(&result.stderr);
            if result.status.code() == Some(2) {
                return Ok(None);
            }
            bail!("cannot read origin: {}", error.trim());
        }
        let Some((host, repo)) = parse_remote_url(&String::from_utf8(result.stdout)?) else {
            return Ok(None);
        };
        let Some(forge) = self
            .forges
            .iter()
            .find(|f| f.host().as_ref() == Some(&host))
            .map(|f| f.name.clone())
        else {
            return Ok(None);
        };
        if let Some(path) = &self.source {
            record_repo(path, &repo, &root, &forge)?;
        }
        self.repo_paths
            .insert(repo.clone(), root.to_string_lossy().into_owned());
        self.repo_forges.insert(repo.clone(), forge.clone());
        Ok(Some((forge, repo)))
    }
}
