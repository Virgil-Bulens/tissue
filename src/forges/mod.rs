mod forgejo;
mod github;

use crate::{
    config::{Config, ForgeConfig},
    models::{Comment, Issue, parse_time},
    process,
};
use anyhow::{Context, Result, anyhow, bail};
use futures::future::join_all;
use reqwest::{
    Client, Method,
    header::{AUTHORIZATION, HeaderMap, HeaderValue},
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashSet},
    time::Duration,
};

pub type RepoIndex = BTreeMap<String, Vec<String>>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    GitHub,
    Forgejo,
}

#[derive(Clone)]
pub struct Forge {
    cfg: ForgeConfig,
    kind: Kind,
    base: String,
    client: Client,
}

#[derive(Deserialize)]
struct User {
    login: Option<String>,
}
#[derive(Deserialize)]
struct Label {
    name: String,
}
#[derive(Deserialize)]
struct Repository {
    full_name: String,
}

#[derive(Deserialize)]
struct RawIssue {
    number: u64,
    title: Option<String>,
    body: Option<String>,
    state: Option<String>,
    user: Option<User>,
    labels: Option<Vec<Label>>,
    comments: Option<u64>,
    html_url: Option<String>,
    updated_at: Option<String>,
    created_at: Option<String>,
    pull_request: Option<Value>,
    repository: Option<Repository>,
    repository_url: Option<String>,
}

#[derive(Deserialize)]
struct RawComment {
    user: Option<User>,
    created_at: Option<String>,
    body: Option<String>,
}

/// One client per configured forge, each with its token already read.
///
/// The UI builds this once before it takes over the terminal. A config save
/// builds it again, and a refresh rebuilds only the forges that failed. A
/// `token_cmd` such as `pass` can open a pinentry prompt on the terminal, and
/// several concurrent `gpg` decryptions can open one even while the key is
/// cached (issue #43).
#[derive(Clone, Default)]
pub struct Forges {
    built: BTreeMap<String, Result<Forge, String>>,
}

impl Forges {
    /// Runs each `token_cmd` in turn, never two at once. A failed forge keeps
    /// its error, so the other forges still work.
    pub async fn connect(config: &Config) -> Self {
        Self::default().retry(config).await
    }

    /// True when at least one forge could not read its token.
    pub fn failed(&self) -> bool {
        self.built.values().any(Result::is_err)
    }

    /// Like `connect`, but a forge that already works keeps its client and
    /// its `token_cmd` does not run, so a refresh prompts only for a forge
    /// that failed (issue #46).
    pub async fn retry(&self, config: &Config) -> Self {
        let mut built = BTreeMap::new();
        for cfg in &config.forges {
            // `Config::forge` returns the first entry with a name, so a later
            // duplicate is never used and its token_cmd never runs.
            if built.contains_key(&cfg.name) {
                continue;
            }
            let forge = match self.built.get(&cfg.name) {
                Some(Ok(forge)) => Ok(forge.clone()),
                _ => Forge::build(cfg)
                    .await
                    .map_err(|error| format!("{error:#}")),
            };
            built.insert(cfg.name.clone(), forge);
        }
        assert!(built.len() <= config.forges.len());
        assert!(config.forges.iter().all(|f| built.contains_key(&f.name)));
        Self { built }
    }

    pub fn get(&self, name: &str) -> Result<Forge> {
        match self.built.get(name) {
            Some(Ok(forge)) => {
                assert_eq!(forge.cfg.name, name);
                Ok(forge.clone())
            }
            Some(Err(error)) => Err(anyhow!("{error}")),
            None => bail!("no forge named '{name}'"),
        }
    }
}

#[derive(Default)]
pub struct Inbox {
    pub issues: Vec<Issue>,
    pub errors: Vec<String>,
    pub failed_forges: HashSet<String>,
}

impl Forge {
    pub async fn build(cfg: &ForgeConfig) -> Result<Self> {
        let kind = match cfg.kind.to_lowercase().as_str() {
            "github" => Kind::GitHub,
            "forgejo" | "gitea" => Kind::Forgejo,
            other => bail!("Unknown forge kind {other:?}. Known kinds: forgejo, gitea, github"),
        };
        let token = process::token(&cfg.token_cmd).await?;
        let mut headers = HeaderMap::new();
        let mut auth = HeaderValue::from_str(&format!(
            "{} {token}",
            if kind == Kind::GitHub {
                "Bearer"
            } else {
                "token"
            }
        ))
        .context("invalid token header")?;
        auth.set_sensitive(true);
        headers.insert(AUTHORIZATION, auth);
        headers.insert(
            "Accept",
            HeaderValue::from_static(if kind == Kind::GitHub {
                "application/vnd.github+json"
            } else {
                "application/json"
            }),
        );
        if kind == Kind::GitHub {
            headers.insert(
                "X-GitHub-Api-Version",
                HeaderValue::from_static("2022-11-28"),
            );
        }
        let base = match kind {
            Kind::GitHub => {
                if cfg.url.is_empty() {
                    "https://api.github.com".into()
                } else {
                    cfg.url.clone()
                }
            }
            Kind::Forgejo => format!("{}/api/v1", cfg.url),
        };
        url::Url::parse(&base).context("invalid forge URL")?;
        Ok(Self {
            cfg: cfg.clone(),
            kind,
            base,
            client: Client::builder()
                .default_headers(headers)
                .user_agent(concat!("tissue/", env!("CARGO_PKG_VERSION")))
                .timeout(Duration::from_secs(15))
                .connect_timeout(Duration::from_secs(8))
                .build()?,
        })
    }

    fn request(&self, method: Method, path: &str) -> reqwest::RequestBuilder {
        self.client.request(
            method,
            format!("{}{}", self.base.trim_end_matches('/'), path),
        )
    }

    async fn get(&self, path: &str, query: &[(String, String)]) -> Result<Value> {
        Ok(self
            .request(Method::GET, path)
            .query(query)
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?)
    }

    fn issue(&self, value: Value, repo: Option<&str>, title: &str, body: &str) -> Result<Issue> {
        let raw: RawIssue = serde_json::from_value(value).context("invalid issue payload")?;
        let repo = match repo {
            Some(repo) => repo.to_owned(),
            None => match self.kind {
                Kind::Forgejo => raw.repository.context("issue has no repository")?.full_name,
                Kind::GitHub => github::repo_from_url(
                    raw.repository_url
                        .as_deref()
                        .context("issue has no repository URL")?,
                )?,
            },
        };
        Ok(Issue {
            forge: self.cfg.name.clone(),
            repo,
            number: raw.number,
            title: raw
                .title
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| title.into()),
            body: raw
                .body
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| body.into()),
            state: raw
                .state
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "open".into()),
            author: raw.user.and_then(|u| u.login).unwrap_or_else(|| "?".into()),
            labels: raw
                .labels
                .unwrap_or_default()
                .into_iter()
                .map(|l| l.name)
                .collect(),
            comment_count: raw.comments.unwrap_or(0),
            url: raw.html_url.unwrap_or_default(),
            updated: parse_time(raw.updated_at.as_deref())?,
            created: parse_time(raw.created_at.as_deref())?,
            is_pull: raw.pull_request.is_some(),
        })
    }

    fn comment(value: Value) -> Result<Comment> {
        let raw: RawComment = serde_json::from_value(value).context("invalid comment payload")?;
        Ok(Comment {
            author: raw.user.and_then(|u| u.login).unwrap_or_else(|| "?".into()),
            created: parse_time(raw.created_at.as_deref())?,
            body: raw.body.unwrap_or_default(),
        })
    }

    pub async fn list_issues(&self) -> Result<Vec<Issue>> {
        match self.kind {
            Kind::GitHub => self.github_issues().await,
            Kind::Forgejo => self.forgejo_issues().await,
        }
    }

    fn page_query(&self, page: u64) -> Vec<(String, String)> {
        vec![
            (
                if self.kind == Kind::GitHub {
                    "per_page"
                } else {
                    "limit"
                }
                .into(),
                self.page_limit().to_string(),
            ),
            ("page".into(), page.to_string()),
        ]
    }

    fn page_limit(&self) -> usize {
        if self.kind == Kind::GitHub { 100 } else { 50 }
    }

    pub async fn comments(&self, issue: &Issue) -> Result<Vec<Comment>> {
        let mut comments = vec![];
        for page in 1.. {
            let batch = self
                .get(
                    &format!("/repos/{}/issues/{}/comments", issue.repo, issue.number),
                    &self.page_query(page),
                )
                .await?;
            let batch = batch.as_array().context("invalid comments payload")?;
            comments.extend(
                batch
                    .iter()
                    .cloned()
                    .map(Self::comment)
                    .collect::<Result<Vec<_>>>()?,
            );
            if batch.len() < self.page_limit() {
                break;
            }
        }
        Ok(comments)
    }

    pub async fn add_comment(&self, issue: &Issue, body: &str) -> Result<Comment> {
        let value = self
            .request(
                Method::POST,
                &format!("/repos/{}/issues/{}/comments", issue.repo, issue.number),
            )
            .json(&json!({"body": body}))
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        Self::comment(value)
    }

    pub async fn set_state(&self, issue: &Issue, state: &str) -> Result<()> {
        self.request(
            Method::PATCH,
            &format!("/repos/{}/issues/{}", issue.repo, issue.number),
        )
        .json(&json!({"state": state}))
        .send()
        .await?
        .error_for_status()?;
        Ok(())
    }

    pub async fn create_issue(
        &self,
        repo: &str,
        title: &str,
        body: &str,
        labels: &[String],
    ) -> Result<Issue> {
        let mut payload = json!({"title": title, "body": body});
        if !labels.is_empty() {
            payload["labels"] = match self.kind {
                Kind::GitHub => json!(labels),
                Kind::Forgejo => json!(self.label_ids(repo, labels).await?),
            };
        }
        let value = self
            .request(Method::POST, &format!("/repos/{repo}/issues"))
            .json(&payload)
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        self.issue(value, Some(repo), title, body)
    }

    pub async fn list_repos(&self) -> Result<Vec<String>> {
        let mut repos = vec![];
        for page in 1.. {
            let mut query = self.page_query(page);
            if self.kind == Kind::GitHub {
                query.extend([
                    (
                        "affiliation".into(),
                        "owner,collaborator,organization_member".into(),
                    ),
                    ("sort".into(), "pushed".into()),
                ]);
            }
            let response = self
                .request(Method::GET, "/user/repos")
                .query(&query)
                .send()
                .await?;
            if self.kind == Kind::Forgejo && response.status() == reqwest::StatusCode::FORBIDDEN {
                return Ok(vec![]);
            }
            let value: Value = response.error_for_status()?.json().await?;
            let batch = value.as_array().context("invalid repository payload")?;
            repos.extend(push_repos(batch));
            if batch.len() < self.page_limit() {
                break;
            }
        }
        Ok(repos)
    }
}

pub fn push_repos(batch: &[Value]) -> Vec<String> {
    batch
        .iter()
        .filter(|r| r["permissions"]["push"] == true)
        .filter_map(|r| {
            r["full_name"]
                .as_str()
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
        })
        .collect()
}

pub fn visible(issue: &Issue, config: &Config) -> bool {
    !(config.hide_pulls && issue.is_pull
        || config.hide_authors.contains(&issue.author.to_lowercase()))
}

pub async fn fetch_all(config: &Config, forges: &Forges) -> Inbox {
    let results = join_all(config.forges.iter().map(|cfg| async move {
        let result = async { forges.get(&cfg.name)?.list_issues().await }.await;
        (cfg.name.clone(), result)
    }))
    .await;
    let mut inbox = Inbox::default();
    for (name, result) in results {
        match result {
            Ok(issues) => inbox
                .issues
                .extend(issues.into_iter().filter(|i| visible(i, config))),
            Err(error) => {
                inbox.failed_forges.insert(name.clone());
                inbox.errors.push(format!("{name}: {error:#}"));
            }
        }
    }
    inbox
}

pub fn repo_index(config: &Config, mut discovered: RepoIndex) -> RepoIndex {
    for (repo, forge) in &config.repo_forges {
        discovered.insert(repo.clone(), vec![forge.clone()]);
    }
    discovered
}

pub async fn fetch_repos(config: &Config, forges: &Forges) -> (RepoIndex, Vec<String>) {
    let results = join_all(config.forges.iter().map(|cfg| async move {
        (
            cfg.name.clone(),
            async { forges.get(&cfg.name)?.list_repos().await }.await,
        )
    }))
    .await;
    let mut index = RepoIndex::new();
    let mut errors = vec![];
    for (name, result) in results {
        match result {
            Ok(repos) => {
                for repo in repos {
                    let names = index.entry(repo).or_default();
                    if !names.contains(&name) {
                        names.push(name.clone());
                    }
                }
            }
            Err(error) => errors.push(format!("{name}: {error:#}")),
        }
    }
    (repo_index(config, index), errors)
}
