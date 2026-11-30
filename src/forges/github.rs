use super::Forge;
use crate::models::Issue;
use anyhow::{Context, Result};

pub fn repo_from_url(url: &str) -> Result<String> {
    let (_, repo) = url
        .split_once("/repos/")
        .context("invalid GitHub repository URL")?;
    Ok(repo.into())
}

impl Forge {
    pub(super) async fn github_issues(&self) -> Result<Vec<Issue>> {
        let mut issues = vec![];
        for page in 1.. {
            let mut query = self.page_query(page);
            query.push((
                "q".into(),
                if self.cfg.query.is_empty() {
                    "is:issue is:open".into()
                } else {
                    self.cfg.query.clone()
                },
            ));
            let value = self.get("/search/issues", &query).await?;
            let batch = value["items"]
                .as_array()
                .context("invalid GitHub search payload")?;
            issues.extend(
                batch
                    .iter()
                    .cloned()
                    .map(|raw| self.issue(raw, None, "", ""))
                    .collect::<Result<Vec<_>>>()?,
            );
            if batch.len() < self.page_limit() {
                break;
            }
        }
        Ok(issues)
    }
}
