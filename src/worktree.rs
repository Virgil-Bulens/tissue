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

/// A directory on a candidate path, with the branch that it must have and
/// the branch that it has.
struct Found {
    path: PathBuf,
    expected: String,
    actual: String,
}

/// The first candidate path that is a directory.
async fn locate(repo: &Path, issue: &Issue, root: &Path) -> Result<Option<Found>> {
    for (path, expected) in candidates(repo, issue, root) {
        if !path.is_dir() {
            continue;
        }
        let actual = git(&path, &["branch", "--show-current"])
            .await?
            .trim()
            .to_owned();
        return Ok(Some(Found {
            path,
            expected,
            actual,
        }));
    }
    Ok(None)
}

fn foreign(found: &Found, issue: &Issue) -> String {
    format!(
        "{} is on branch {:?}, not {:?}; it is not the worktree of {}",
        found.path.display(),
        found.actual,
        found.expected,
        issue.key()
    )
}

/// The worktree of `issue`, if one exists. A directory on a candidate path
/// with another branch belongs to something else, so this fails instead of
/// returning it.
async fn existing(repo: &Path, issue: &Issue, root: &Path) -> Result<Option<PathBuf>> {
    match locate(repo, issue, root).await? {
        None => Ok(None),
        Some(found) if found.actual == found.expected => Ok(Some(found.path)),
        Some(found) => bail!("{}", foreign(&found, issue)),
    }
}

/// Switch the worktree of `issue` back to its own branch, after an agent
/// switched it to another branch. The switch loses no work: the worktree
/// must have no uncommitted changes, and each commit of `HEAD` must be on a
/// remote. Otherwise this fails and changes nothing.
async fn switch_back(found: &Found, issue: &Issue) -> Result<()> {
    assert_ne!(found.actual, found.expected);
    let path = &found.path;
    if !git(path, &["status", "--porcelain"])
        .await?
        .trim()
        .is_empty()
    {
        bail!("{}, and it has uncommitted changes", foreign(found, issue));
    }
    let unpublished: u64 = git(path, &["rev-list", "--count", "HEAD", "--not", "--remotes"])
        .await?
        .trim()
        .parse()?;
    if unpublished > 0 {
        bail!(
            "{}, and {unpublished} of its commits are on no remote",
            foreign(found, issue)
        );
    }
    git(path, &["switch", "--quiet", &found.expected])
        .await
        .with_context(|| foreign(found, issue))?;
    let actual = git(path, &["branch", "--show-current"]).await?;
    assert_eq!(
        actual.trim(),
        found.expected,
        "git switch left another branch"
    );
    Ok(())
}

pub async fn git(repo: &Path, args: &[&str]) -> Result<String> {
    let path = repo.to_string_lossy();
    let mut command = vec!["-C", &path];
    command.extend_from_slice(args);
    process::run("git", &command, 30).await
}

pub async fn ensure(repo: &Path, issue: &Issue, root: &Path) -> Result<PathBuf> {
    if let Some(found) = locate(repo, issue, root).await? {
        if found.actual != found.expected {
            switch_back(&found, issue).await?;
        }
        return Ok(found.path);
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
