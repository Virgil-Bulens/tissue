use std::{
    fs,
    path::{Path, PathBuf},
};
use tissue::{
    agent, cli, config,
    models::Issue,
    worktree::{self, git},
};

const MINIMAL: &str =
    "[[forge]]\nname='forge'\nkind='forgejo'\nurl='https://forge.example.org'\ntoken_cmd='true'\n";

async fn repository(root: &Path) -> (PathBuf, PathBuf) {
    let repo = root.join("repo");
    fs::create_dir(&repo).unwrap();
    git(&repo, &["init", "-q", "-b", "main"]).await.unwrap();
    git(&repo, &["config", "user.name", "Test"]).await.unwrap();
    git(&repo, &["config", "user.email", "test@example.com"])
        .await
        .unwrap();
    fs::write(repo.join("README.md"), "test\n").unwrap();
    git(&repo, &["add", "."]).await.unwrap();
    git(&repo, &["commit", "-q", "-m", "init"]).await.unwrap();
    let remote = root.join("origin.git");
    fs::create_dir(&remote).unwrap();
    git(&remote, &["init", "-q", "--bare", "-b", "main"])
        .await
        .unwrap();
    git(
        &repo,
        &["remote", "add", "origin", remote.to_str().unwrap()],
    )
    .await
    .unwrap();
    git(&repo, &["push", "-q", "origin", "main"]).await.unwrap();
    (repo, remote)
}

fn issue() -> Issue {
    Issue::from_key("forge:owner/repo#13").unwrap()
}

async fn branch(path: &Path) -> String {
    git(path, &["branch", "--show-current"])
        .await
        .unwrap()
        .trim()
        .to_string()
}

#[tokio::test]
async fn creates_from_remote_not_local_head_and_reuses_work() {
    let temp = tempfile::tempdir().unwrap();
    let (repo, _) = repository(temp.path()).await;
    fs::write(repo.join("local-only"), "wip").unwrap();
    git(&repo, &["add", "."]).await.unwrap();
    git(&repo, &["commit", "-q", "-m", "local only"])
        .await
        .unwrap();
    let root = temp.path().join("worktrees");
    let checkout = repo.clone();
    let path = worktree::ensure(&checkout, &issue(), &root).await.unwrap();
    assert_eq!(path, root.join("owner-repo-issue-13"));
    assert_eq!(
        git(&path, &["rev-parse", "HEAD"]).await.unwrap(),
        git(&repo, &["rev-parse", "origin/main"]).await.unwrap()
    );
    assert_eq!(branch(&path).await, "issue/owner-repo-13");
    assert!(!path.join("local-only").exists());
    fs::write(path.join("marker"), "mine").unwrap();
    assert_eq!(
        worktree::ensure(&checkout, &issue(), &root).await.unwrap(),
        path
    );
    assert_eq!(fs::read_to_string(path.join("marker")).unwrap(), "mine");
}

#[tokio::test]
async fn reuses_legacy_worktrees_and_existing_unpublished_branches() {
    let temp = tempfile::tempdir().unwrap();
    let (repo, _) = repository(temp.path()).await;
    let root = temp.path().join("worktrees");
    let checkout = repo.clone();
    let legacy = temp.path().join("repo-issue-13");
    assert_eq!(worktree::legacy_worktree_path(&repo, &issue()), legacy);
    git(
        &repo,
        &[
            "worktree",
            "add",
            legacy.to_str().unwrap(),
            "-b",
            "issue/13",
        ],
    )
    .await
    .unwrap();
    assert_eq!(
        worktree::ensure(&checkout, &issue(), &root).await.unwrap(),
        legacy
    );
    assert!(!root.exists());
    assert!(config::find_git_root(&legacy).is_some());

    let rooted = root.join("repo-issue-12");
    let twelve = Issue::from_key("forge:owner/repo#12").unwrap();
    git(
        &repo,
        &[
            "worktree",
            "add",
            rooted.to_str().unwrap(),
            "-b",
            "issue/12",
        ],
    )
    .await
    .unwrap();
    assert_eq!(
        worktree::ensure(&checkout, &twelve, &root).await.unwrap(),
        rooted
    );

    let other = Issue::from_key("forge:owner/repo#14").unwrap();
    git(&repo, &["branch", "issue/owner-repo-14"])
        .await
        .unwrap();
    git(&repo, &["remote", "remove", "origin"]).await.unwrap();
    let path = worktree::ensure(&checkout, &other, &root).await.unwrap();
    assert_eq!(branch(&path).await, "issue/owner-repo-14");
}

#[tokio::test]
async fn removes_a_worktree_that_another_checkout_owns() {
    // A worktree that the removed workspace-root fallback created belongs to
    // that checkout, not to the new default checkout, which may not exist.
    let temp = tempfile::tempdir().unwrap();
    let (repo, _) = repository(temp.path()).await;
    let root = temp.path().join("worktrees");
    let path = worktree::ensure(&repo, &issue(), &root).await.unwrap();
    git(
        &path,
        &["push", "-q", "-u", "origin", "issue/owner-repo-13"],
    )
    .await
    .unwrap();
    let missing = temp.path().join("repos/repo");
    assert_eq!(
        worktree::remove(&missing, &issue(), &root).await.unwrap(),
        Some(path.clone())
    );
    assert!(!path.exists());
}

#[tokio::test]
async fn refuses_a_worktree_on_another_branch() {
    let temp = tempfile::tempdir().unwrap();
    let (repo, _) = repository(temp.path()).await;
    let root = temp.path().join("worktrees");
    let checkout = repo.clone();
    let path = root.join("owner-repo-issue-13");
    git(
        &repo,
        &["worktree", "add", path.to_str().unwrap(), "-b", "issue/99"],
    )
    .await
    .unwrap();
    git(&path, &["push", "-q", "-u", "origin", "issue/99"])
        .await
        .unwrap();
    let error = worktree::ensure(&checkout, &issue(), &root)
        .await
        .unwrap_err()
        .to_string();
    assert!(error.contains("issue/99"), "{error}");
    assert!(worktree::remove(&checkout, &issue(), &root).await.is_err());
    assert!(path.is_dir());

    // A legacy name on a branch other than issue/<n> is refused too.
    let legacy = worktree::legacy_worktree_path(&repo, &issue());
    git(
        &repo,
        &[
            "worktree",
            "add",
            legacy.to_str().unwrap(),
            "-b",
            "issue/98",
        ],
    )
    .await
    .unwrap();
    fs::remove_dir_all(&path).unwrap();
    git(&repo, &["worktree", "prune"]).await.unwrap();
    assert!(worktree::ensure(&checkout, &issue(), &root).await.is_err());
}

#[tokio::test]
async fn switches_a_clean_published_worktree_back_to_its_branch() {
    let temp = tempfile::tempdir().unwrap();
    let (repo, _) = repository(temp.path()).await;
    let root = temp.path().join("worktrees");
    let path = worktree::ensure(&repo, &issue(), &root).await.unwrap();
    git(&path, &["switch", "-q", "-c", "other"]).await.unwrap();
    fs::write(path.join("other"), "work").unwrap();
    git(&path, &["add", "."]).await.unwrap();
    git(&path, &["commit", "-q", "-m", "other work"])
        .await
        .unwrap();
    git(&path, &["push", "-q", "-u", "origin", "other"])
        .await
        .unwrap();
    assert_eq!(
        worktree::ensure(&repo, &issue(), &root).await.unwrap(),
        path
    );
    assert_eq!(branch(&path).await, "issue/owner-repo-13");
    assert!(!path.join("other").exists());
    // The other branch stays.
    assert!(
        !git(&repo, &["branch", "--list", "other"])
            .await
            .unwrap()
            .trim()
            .is_empty()
    );
}

#[tokio::test]
async fn keeps_a_worktree_on_another_branch_with_unpublished_work() {
    let temp = tempfile::tempdir().unwrap();
    let (repo, _) = repository(temp.path()).await;
    let root = temp.path().join("worktrees");
    let path = worktree::ensure(&repo, &issue(), &root).await.unwrap();
    git(&path, &["switch", "-q", "-c", "other"]).await.unwrap();

    fs::write(path.join("dirty"), "wip").unwrap();
    let error = worktree::ensure(&repo, &issue(), &root)
        .await
        .unwrap_err()
        .to_string();
    assert!(error.contains("uncommitted"), "{error}");
    assert_eq!(branch(&path).await, "other");

    git(&path, &["add", "."]).await.unwrap();
    git(&path, &["commit", "-q", "-m", "unpublished"])
        .await
        .unwrap();
    let error = worktree::ensure(&repo, &issue(), &root)
        .await
        .unwrap_err()
        .to_string();
    assert!(error.contains("on no remote"), "{error}");
    assert_eq!(branch(&path).await, "other");

    // A worktree on another branch is never removed, even when it is clean.
    git(&path, &["push", "-q", "-u", "origin", "other"])
        .await
        .unwrap();
    assert!(worktree::remove(&repo, &issue(), &root).await.is_err());
    assert!(path.is_dir());
}

#[tokio::test]
async fn fetch_failure_is_explicit() {
    let temp = tempfile::tempdir().unwrap();
    let (repo, _) = repository(temp.path()).await;
    git(
        &repo,
        &[
            "remote",
            "set-url",
            "origin",
            temp.path().join("missing").to_str().unwrap(),
        ],
    )
    .await
    .unwrap();
    assert!(
        worktree::ensure(&repo, &issue(), &temp.path().join("worktrees"))
            .await
            .is_err()
    );
}

#[tokio::test]
async fn cleanup_requires_clean_published_work_and_keeps_the_branch() {
    let temp = tempfile::tempdir().unwrap();
    let (repo, _) = repository(temp.path()).await;
    let root = temp.path().join("worktrees");
    assert!(
        worktree::remove(&repo, &issue(), &root)
            .await
            .unwrap()
            .is_none()
    );
    let path = worktree::ensure(&repo, &issue(), &root).await.unwrap();
    git(&path, &["branch", "--unset-upstream"]).await.unwrap();
    assert!(worktree::remove(&repo, &issue(), &root).await.is_err());
    assert!(path.is_dir());
    git(
        &path,
        &["push", "-q", "-u", "origin", "issue/owner-repo-13"],
    )
    .await
    .unwrap();
    fs::write(path.join("dirty"), "wip").unwrap();
    assert!(worktree::remove(&repo, &issue(), &root).await.is_err());
    fs::remove_file(path.join("dirty")).unwrap();
    fs::write(path.join("work"), "done").unwrap();
    git(&path, &["add", "."]).await.unwrap();
    git(&path, &["commit", "-q", "-m", "unpublished"])
        .await
        .unwrap();
    assert!(worktree::remove(&repo, &issue(), &root).await.is_err());
    assert!(path.is_dir());
    git(&path, &["push", "-q"]).await.unwrap();
    assert_eq!(
        worktree::remove(&repo, &issue(), &root).await.unwrap(),
        Some(path.clone())
    );
    assert!(!path.exists());
    assert!(
        !git(&repo, &["branch", "--list", "issue/owner-repo-13"])
            .await
            .unwrap()
            .trim()
            .is_empty()
    );
}

#[tokio::test]
async fn recognition_preserves_config_comments_and_resolves_bare_keys() {
    let temp = tempfile::tempdir().unwrap();
    let (repo, _) = repository(temp.path()).await;
    git(
        &repo,
        &[
            "remote",
            "set-url",
            "origin",
            "git@forge.example.org:alice/tissue.git",
        ],
    )
    .await
    .unwrap();
    let path = temp.path().join("config.toml");
    let text =
        format!("# keep this comment\n{MINIMAL}\n[repos]\n# local checkouts\n[repo_forge]\n");
    fs::write(&path, &text).unwrap();
    let mut config = config::parse(&text, Some(path.clone())).unwrap();
    assert_eq!(
        config.recognize(&repo).await.unwrap(),
        Some(("forge".into(), "alice/tissue".into()))
    );
    let recorded = fs::read_to_string(&path).unwrap();
    assert!(recorded.contains("# keep this comment") && recorded.contains("# local checkouts"));
    let mut reloaded = config::load(Some(&path)).unwrap();
    assert_eq!(
        reloaded.repo_path("alice/tissue").unwrap(),
        repo.canonicalize().unwrap()
    );
    assert_eq!(
        cli::resolve_key(&mut reloaded, "#29", &repo).await.unwrap(),
        "forge:alice/tissue#29"
    );
    assert_eq!(
        cli::resolve_key(&mut reloaded, "forge:owner/repo#40", &repo)
            .await
            .unwrap(),
        "forge:owner/repo#40"
    );
    assert_eq!(
        cli::resolve_key(&mut reloaded, "#29", temp.path())
            .await
            .unwrap(),
        "#29"
    );
}

#[tokio::test]
async fn unmapped_or_missing_remote_does_not_infer_repo() {
    let temp = tempfile::tempdir().unwrap();
    let (repo, _) = repository(temp.path()).await;
    let mut config = config::parse(MINIMAL, None).unwrap();
    assert!(config.recognize(&repo).await.unwrap().is_none());
    git(&repo, &["remote", "remove", "origin"]).await.unwrap();
    assert!(config.recognize(&repo).await.unwrap().is_none());
    assert!(config.recognize(temp.path()).await.unwrap().is_none());
}

#[tokio::test]
async fn cleanup_warns_without_claiming_the_close_failed() {
    let temp = tempfile::tempdir().unwrap();
    let (repo, _) = repository(temp.path()).await;
    let mut config = config::parse(MINIMAL, None).unwrap();
    config.workspace_root = temp.path().into();
    config
        .repo_paths
        .insert("owner/repo".into(), repo.display().to_string());
    assert!(cli::cleanup(&config, &issue()).await.is_none());
    let path = worktree::ensure(&repo, &issue(), &config.worktree_root())
        .await
        .unwrap();
    fs::write(path.join("dirty"), "wip").unwrap();
    assert!(
        cli::cleanup(&config, &issue())
            .await
            .unwrap()
            .starts_with("worktree not removed")
    );
    assert!(path.exists());
}

/// A configuration file whose forge serves `owner/repo` from a local bare
/// repository, so `git clone` needs no network.
fn clone_config(temp: &Path, remote_root: &Path) -> config::Config {
    let path = temp.join("config.toml");
    let text = format!(
        "# keep\n[[forge]]\nname='forge'\nkind='forgejo'\nurl='file://{}'\ntoken_cmd='true'\n[agent]\nworkspace_root='{}'\n",
        remote_root.display(),
        temp.join("ws").display()
    );
    fs::write(&path, &text).unwrap();
    config::parse(&text, Some(path)).unwrap()
}

async fn published(temp: &Path) -> PathBuf {
    let (_, remote) = repository(temp).await;
    let root = temp.join("served");
    fs::create_dir_all(root.join("owner")).unwrap();
    fs::rename(&remote, root.join("owner/repo.git")).unwrap();
    root
}

#[tokio::test]
async fn clones_a_missing_unmapped_checkout_and_records_it() {
    let temp = tempfile::tempdir().unwrap();
    let served = published(temp.path()).await;
    let config = clone_config(temp.path(), &served);
    let expected = temp.path().join("ws/repos/repo");
    assert!(!expected.exists());
    let path = agent::checkout(&config, &issue()).await.unwrap();
    assert_eq!(path, expected);
    assert!(path.join("README.md").is_file());
    let reloaded = config::load(config.source.as_deref()).unwrap();
    assert!(
        fs::read_to_string(config.source.as_ref().unwrap())
            .unwrap()
            .starts_with("# keep")
    );
    assert_eq!(reloaded.repo_path("owner/repo").unwrap(), expected);
    assert_eq!(
        reloaded.repo_forges.get("owner/repo").map(String::as_str),
        Some("forge")
    );
    // A second call reuses the mapped checkout.
    assert_eq!(
        agent::checkout(&reloaded, &issue()).await.unwrap(),
        expected
    );
}

#[tokio::test]
async fn clones_a_missing_mapped_checkout_into_its_path() {
    let temp = tempfile::tempdir().unwrap();
    let served = published(temp.path()).await;
    let mut config = clone_config(temp.path(), &served);
    let mapped = temp.path().join("elsewhere/mine");
    config
        .repo_paths
        .insert("owner/repo".into(), mapped.display().to_string());
    assert_eq!(agent::checkout(&config, &issue()).await.unwrap(), mapped);
    assert!(mapped.join("README.md").is_file());
    assert!(!temp.path().join("ws/repos/repo").exists());
}

#[tokio::test]
async fn refuses_an_unmapped_checkout_that_holds_another_repo() {
    let temp = tempfile::tempdir().unwrap();
    let mut config = config::parse(MINIMAL, None).unwrap();
    config.workspace_root = temp.path().into();
    let (repo, _) = repository(temp.path()).await;
    let target = temp.path().join("repos/repo");
    fs::create_dir_all(target.parent().unwrap()).unwrap();
    fs::rename(&repo, &target).unwrap();
    git(
        &target,
        &[
            "remote",
            "set-url",
            "origin",
            "https://forge.example.org/other/repo.git",
        ],
    )
    .await
    .unwrap();
    let error = agent::checkout(&config, &issue()).await.unwrap_err();
    assert!(error.to_string().contains("other/repo"), "{error:#}");

    git(
        &target,
        &[
            "remote",
            "set-url",
            "origin",
            "ssh://git@forge.example.org:2222/Owner/Repo.git",
        ],
    )
    .await
    .unwrap();
    assert_eq!(agent::checkout(&config, &issue()).await.unwrap(), target);
}

#[tokio::test]
async fn clone_failure_is_explicit_and_records_nothing() {
    let temp = tempfile::tempdir().unwrap();
    let config = clone_config(temp.path(), &temp.path().join("nothing"));
    let before = fs::read_to_string(config.source.as_ref().unwrap()).unwrap();
    let error = agent::checkout(&config, &issue()).await.unwrap_err();
    assert!(format!("{error:#}").contains("cannot clone"), "{error:#}");
    assert!(!temp.path().join("ws/repos/repo").exists());
    assert_eq!(
        fs::read_to_string(config.source.as_ref().unwrap()).unwrap(),
        before
    );
}
