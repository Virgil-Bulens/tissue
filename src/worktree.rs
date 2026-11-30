use crate::{models::Issue, process};
use anyhow::{Context, Result, bail};
use std::{
    collections::HashSet,
    path::{Path, PathBuf},
};

/// `owner/repo` as one path and branch component: `owner-repo`.
fn slug(issue: &Issue) -> String {
    assert!(!issue.repo.is_empty(), "issue has no repo");
    let slug: String = issue
        .repo
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' {
                c
            } else {
                '-'
            }
        })
        .collect();
    debug_assert!(!slug.contains('/'));
    slug
}

pub fn branch_name(issue: &Issue) -> String {
    format!("issue/{}-{}", slug(issue), issue.number)
}

pub fn worktree_path(issue: &Issue, root: &Path) -> PathBuf {
    root.join(format!("{}-issue-{}", slug(issue), issue.number))
}

fn legacy_branch_name(issue: &Issue) -> String {
    format!("issue/{}", issue.number)
}

fn legacy_name(repo: &Path, issue: &Issue) -> String {
    format!(
        "{}-issue-{}",
        repo.file_name().unwrap_or_default().to_string_lossy(),
        issue.number
    )
}

/// The oldest worktree location: next to the checkout, named after it.
pub fn legacy_worktree_path(repo: &Path, issue: &Issue) -> PathBuf {
    repo.parent().unwrap_or(repo).join(legacy_name(repo, issue))
}

/// Each place where the worktree of `issue` can be, with the branch that it
/// must have there.
fn candidates(repo: &Path, issue: &Issue, root: &Path) -> [(PathBuf, String); 3] {
    [
        (worktree_path(issue, root), branch_name(issue)),
        (
            root.join(legacy_name(repo, issue)),
            legacy_branch_name(issue),
        ),
        (legacy_worktree_path(repo, issue), legacy_branch_name(issue)),
    ]
}

/// The worktree of `issue`, if one exists. A directory on a candidate path
/// with another branch belongs to something else, so this fails instead of
/// returning it.
async fn existing(repo: &Path, issue: &Issue, root: &Path) -> Result<Option<PathBuf>> {
    for (path, branch) in candidates(repo, issue, root) {
        if !path.is_dir() {
            continue;
        }
        let actual = git(&path, &["branch", "--show-current"]).await?;
        if actual.trim() != branch {
            bail!(
                "{} is on branch {:?}, not {branch:?}; it is not the worktree of {}",
                path.display(),
                actual.trim(),
                issue.key()
            );
        }
        return Ok(Some(path));
    }
    Ok(None)
}

pub async fn git(repo: &Path, args: &[&str]) -> Result<String> {
    let path = repo.to_string_lossy();
    let mut command = vec!["-C", &path];
    command.extend_from_slice(args);
    process::run("git", &command, 30).await
}

pub async fn ensure(repo: &Path, issue: &Issue, root: &Path) -> Result<PathBuf> {
    if let Some(path) = existing(repo, issue, root).await? {
        return Ok(path);
    }
    let branch = branch_name(issue);
    let path = worktree_path(issue, root);
    std::fs::create_dir_all(root)?;
    let result = process::output(
        "git",
        &[
            "-C",
            &repo.to_string_lossy(),
            "show-ref",
            "--verify",
            "--quiet",
            &format!("refs/heads/{branch}"),
        ],
        30,
    )
    .await?;
    if result.status.success() {
        git(repo, &["worktree", "add", &path.to_string_lossy(), &branch]).await?;
    } else {
        if result.status.code() != Some(1) {
            bail!(
                "cannot check branch: {}",
                String::from_utf8_lossy(&result.stderr)
            );
        }
        git(repo, &["fetch", "origin"]).await?;
        let remote = git(repo, &["ls-remote", "--symref", "origin", "HEAD"]).await?;
        let default = remote
            .lines()
            .find_map(|line| {
                line.strip_prefix("ref: refs/heads/")?
                    .split_whitespace()
                    .next()
            })
            .context("origin has no HEAD ref")?;
        git(
            repo,
            &[
                "worktree",
                "add",
                &path.to_string_lossy(),
                "-b",
                &branch,
                &format!("origin/{default}"),
            ],
        )
        .await?;
    }
    Ok(path)
}

pub async fn remove(repo: &Path, issue: &Issue, root: &Path) -> Result<Option<PathBuf>> {
    let Some(path) = existing(repo, issue, root).await? else {
        return Ok(None);
    };
    if !git(&path, &["status", "--porcelain"])
        .await?
        .trim()
        .is_empty()
    {
        bail!("{} has uncommitted changes", path.display());
    }
    git(
        &path,
        &["rev-parse", "--abbrev-ref", "--symbolic-full-name", "@{u}"],
    )
    .await
    .with_context(|| {
        format!(
            "{} has no upstream; unpublished work is not removed",
            path.display()
        )
    })?;
    let ahead: u64 = git(&path, &["rev-list", "--count", "@{u}..HEAD"])
        .await?
        .trim()
        .parse()?;
    if ahead > 0 {
        bail!("{} has commits not on its upstream", path.display());
    }
    // Ask the worktree for its own repository: a worktree that the removed
    // workspace-root fallback created belongs to another checkout than `repo`.
    let common = git(
        &path,
        &["rev-parse", "--path-format=absolute", "--git-common-dir"],
    )
    .await?;
    process::run(
        "git",
        &[
            "--git-dir",
            common.trim(),
            "worktree",
            "remove",
            &path.to_string_lossy(),
        ],
        30,
    )
    .await?;
    Ok(Some(path))
}

pub fn disappeared(previous: &[Issue], current: &[Issue], failed: &HashSet<String>) -> Vec<Issue> {
    let keys: HashSet<_> = current.iter().map(Issue::key).collect();
    previous
        .iter()
        .filter(|i| !failed.contains(&i.forge) && !keys.contains(&i.key()))
        .cloned()
        .collect()
}
