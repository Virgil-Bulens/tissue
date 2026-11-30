use crate::key;
use anyhow::Result;
use chrono::{DateTime, FixedOffset, SecondsFormat, Utc};
use serde::{Deserialize, Serialize, Serializer};

fn timestamp<S: Serializer>(
    time: &DateTime<FixedOffset>,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    serializer.serialize_str(&time.to_rfc3339_opts(SecondsFormat::AutoSi, false))
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Comment {
    pub author: String,
    #[serde(serialize_with = "timestamp")]
    pub created: DateTime<FixedOffset>,
    pub body: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Issue {
    pub forge: String,
    pub repo: String,
    pub number: u64,
    pub title: String,
    pub body: String,
    pub state: String,
    pub author: String,
    pub labels: Vec<String>,
    pub comment_count: u64,
    pub url: String,
    #[serde(serialize_with = "timestamp")]
    pub updated: DateTime<FixedOffset>,
    #[serde(serialize_with = "timestamp")]
    pub created: DateTime<FixedOffset>,
    pub is_pull: bool,
}

impl Issue {
    pub fn key(&self) -> String {
        format!("{}:{}#{}", self.forge, self.repo, self.number)
    }

    pub fn short_repo(&self) -> &str {
        self.repo
            .split_once('/')
            .map_or(&self.repo, |(_, repo)| repo)
    }

    pub fn from_key(key: &str) -> Result<Self> {
        let bad = || format!("Not an issue key: {key:?}. Expected forge:owner/repo#number.");
        let trimmed = key.trim();
        let (hash, number) =
            key::split_number(trimmed.as_bytes()).ok_or_else(|| anyhow::anyhow!(bad()))?;
        let repo_key = trimmed
            .get(..hash)
            .expect("the hash is ASCII, so it is a char boundary");
        let (forge, repo) = from_repo_key(repo_key).map_err(|_| anyhow::anyhow!(bad()))?;
        Ok(Self {
            forge,
            repo,
            number,
            title: String::new(),
            body: String::new(),
            state: "open".into(),
            author: String::new(),
            labels: vec![],
            comment_count: 0,
            url: String::new(),
            updated: DateTime::UNIX_EPOCH.fixed_offset(),
            created: DateTime::UNIX_EPOCH.fixed_offset(),
            is_pull: false,
        })
    }

    pub fn matches(&self, needle: &str) -> bool {
        let haystack = format!(
            "{} {} {} {}",
            self.repo,
            self.title,
            self.author,
            self.labels.join(" ")
        )
        .to_lowercase();
        needle
            .to_lowercase()
            .split_whitespace()
            .all(|word| haystack.contains(word))
    }
}

pub fn from_repo_key(key: &str) -> Result<(String, String)> {
    let bad = || format!("Not a repo key: {key:?}. Expected forge:owner/repo.");
    let trimmed = key.trim();
    let (colon, _) =
        key::split_repo_key(trimmed.as_bytes()).ok_or_else(|| anyhow::anyhow!(bad()))?;
    let forge = trimmed
        .get(..colon)
        .expect("the colon is ASCII, so it is a char boundary");
    let repo = trimmed
        .get(colon + 1..)
        .expect("the colon is ASCII, so the next byte is a char boundary");
    Ok((forge.into(), repo.into()))
}

pub fn valid_repo(text: &str) -> bool {
    let parts: Vec<_> = text.trim().split('/').collect();
    parts.len() == 2
        && parts
            .iter()
            .all(|p| !p.is_empty() && !p.chars().any(char::is_whitespace))
}

pub fn parse_time(value: Option<&str>) -> Result<DateTime<FixedOffset>> {
    match value.filter(|v| !v.is_empty()) {
        Some(value) => Ok(DateTime::parse_from_rfc3339(value)?),
        None => Ok(DateTime::UNIX_EPOCH.fixed_offset()),
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Sort {
    #[default]
    Updated,
    Repo,
    Number,
    Created,
}

impl Sort {
    pub fn name(self) -> &'static str {
        match self {
            Self::Updated => "updated",
            Self::Repo => "repo",
            Self::Number => "number",
            Self::Created => "created",
        }
    }

    pub fn next(self) -> Self {
        match self {
            Self::Updated => Self::Repo,
            Self::Repo => Self::Number,
            Self::Number => Self::Created,
            Self::Created => Self::Updated,
        }
    }

    pub fn apply(self, issues: &mut [Issue]) {
        issues.sort_by(|a, b| match self {
            Self::Updated => b.updated.cmp(&a.updated),
            Self::Created => b.created.cmp(&a.created),
            Self::Repo => (a.repo.to_lowercase(), a.number).cmp(&(b.repo.to_lowercase(), b.number)),
            Self::Number => {
                (a.number, a.repo.to_lowercase()).cmp(&(b.number, b.repo.to_lowercase()))
            }
        });
    }
}

pub fn age(moment: DateTime<FixedOffset>) -> String {
    let seconds = (Utc::now() - moment.with_timezone(&Utc))
        .num_seconds()
        .max(0);
    if seconds < 3600 {
        format!("{}m", seconds / 60)
    } else if seconds < 86400 {
        format!("{}h", seconds / 3600)
    } else {
        format!("{}d", seconds / 86400)
    }
}
