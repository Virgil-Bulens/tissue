use super::Forge;
use crate::models::Issue;
use anyhow::{Context, Result};
use std::collections::BTreeMap;

impl Forge {
    pub(super) async fn forgejo_issues(&self) -> Result<Vec<Issue>> {
        let scope: Vec<_> = url::form_urlencoded::parse(self.cfg.query.as_bytes())
            .filter(|(_, value)| !value.is_empty())
            .map(|(key, value)| (key.into_owned(), value.into_owned()))
            .collect();
        let mut issues = vec![];
        for page in 1.. {
            let mut query = vec![
                ("state".into(), "open".into()),
                ("type".into(), "issues".into()),
            ];
            query.extend(self.page_query(page));
            query.extend(scope.clone());
            let value = self.get("/repos/issues/search", &query).await?;
            let batch = value.as_array().context("invalid Forgejo search payload")?;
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

    pub(super) async fn label_ids(&self, repo: &str, names: &[String]) -> Result<Vec<u64>> {
        let mut by_name = BTreeMap::new();
        for page in 1.. {
            let value = self
                .get(&format!("/repos/{repo}/labels"), &self.page_query(page))
                .await?;
            let batch = value.as_array().context("invalid labels payload")?;
            for raw in batch {
                by_name.insert(
                    raw["name"]
                        .as_str()
                        .context("label has no name")?
                        .to_lowercase(),
                    raw["id"].as_u64().context("label has no ID")?,
                );
            }
            if batch.len() < self.page_limit() {
                break;
            }
        }
        names
            .iter()
            .map(|name| {
                by_name.get(&name.to_lowercase()).copied().with_context(|| {
                    format!(
                        "no label named '{name}' on {repo}. Known: {}",
                        by_name.keys().cloned().collect::<Vec<_>>().join(", ")
                    )
                })
            })
            .collect()
    }
}
