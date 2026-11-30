use crate::{
    config,
    forges::{self, Forge, Forges},
    models::{Issue, from_repo_key},
    ui, worktree,
};
use anyhow::{Context, Result, bail};
use clap::Parser;
use serde_json::json;
use std::{
    env,
    fs::{self, OpenOptions},
    io::{Read, Write},
    path::{Path, PathBuf},
};

#[derive(Debug, Parser)]
#[command(
    name = "tissue",
    disable_version_flag = true,
    about = "Terminal issue inbox for Forgejo and GitHub"
)]
pub struct Args {
    #[arg(long, help = "Print the version and exit")]
    pub version: bool,
    #[arg(long)]
    pub config: Option<PathBuf>,
    #[arg(long, help = "Print the normalized issue list as JSON and exit")]
    pub dump: bool,
    #[arg(long, value_name = "ISSUE_KEY")]
    pub comment: Option<String>,
    #[arg(long, value_name = "PATH", help = "Body file; - reads standard input")]
    pub body_file: Option<String>,
    #[arg(long, value_name = "ISSUE_KEY")]
    pub close: Option<String>,
    #[arg(long, value_name = "REPO_KEY", num_args = 0..=1, default_missing_value = "")]
    pub new: Option<String>,
    #[arg(long)]
    pub title: Option<String>,
    #[arg(long)]
    pub label: Vec<String>,
    #[arg(long)]
    pub init_config: bool,
    #[arg(long)]
    pub init_config_repo: bool,
}

pub fn init_config(target: &Path) -> Result<()> {
    if target.is_file() {
        println!("tissue: {} exists, left unchanged", target.display());
        return Ok(());
    }
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent)?;
    }
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(target)
        .with_context(|| format!("cannot create {}", target.display()))?;
    file.write_all(config::EXAMPLE.as_bytes())?;
    println!("tissue: wrote {}", target.display());
    Ok(())
}

pub async fn resolve_key(config: &mut config::Config, key: &str, cwd: &Path) -> Result<String> {
    let key = key.trim();
    if let Some(number) = key.strip_prefix('#')
        && !number.is_empty()
        && number.bytes().all(|c| c.is_ascii_digit())
        && let Some((forge, repo)) = config.recognize(cwd).await?
    {
        return Ok(format!("{forge}:{repo}#{number}"));
    }
    Ok(key.into())
}

pub fn read_body(source: &str) -> Result<String> {
    if source == "-" {
        let mut body = String::new();
        std::io::stdin().read_to_string(&mut body)?;
        Ok(body)
    } else {
        fs::read_to_string(source).with_context(|| format!("cannot read {source}"))
    }
}

pub async fn cleanup(config: &config::Config, issue: &Issue) -> Option<String> {
    let removed = match config.checkout(&issue.repo) {
        Ok(checkout) => worktree::remove(checkout.path(), issue, &config.worktree_root()).await,
        Err(error) => Err(error),
    };
    match removed {
        Ok(Some(path)) => Some(format!("removed worktree {}", path.display())),
        Ok(None) => None,
        Err(error) => Some(format!("worktree not removed: {error:#}")),
    }
}

fn failure(action: &str, key: &str, error: anyhow::Error) -> i32 {
    eprintln!("tissue: {action} failed on {key}: {error:#}");
    1
}

pub async fn run(args: Args) -> Result<i32> {
    if args.version {
        println!("{}", env!("CARGO_PKG_VERSION"));
        return Ok(0);
    }
    if args.init_config {
        init_config(&config::user_config_path())?;
        return Ok(0);
    }
    let cwd = env::current_dir()?;
    if args.init_config_repo {
        let root = config::find_git_root(&cwd).context("not inside a git repo")?;
        init_config(&root.join("config.toml"))?;
        return Ok(0);
    }
    let mut config = config::load(args.config.as_deref())?;
    if let Some(key) = args.comment {
        let source = args.body_file.context("--comment needs --body-file")?;
        let key = resolve_key(&mut config, &key, &cwd).await?;
        let issue = Issue::from_key(&key)?;
        let cfg = config.forge(&issue.forge)?;
        let body = read_body(&source)?;
        if body.trim().is_empty() {
            bail!("{source} is empty");
        }
        let forge = Forge::build(cfg).await?;
        return Ok(match forge.add_comment(&issue, &body).await {
            Ok(comment) => {
                println!(
                    "tissue: commented on {key} as {} at {}",
                    comment.author,
                    comment.created.format("%Y-%m-%d %H:%M")
                );
                0
            }
            Err(error) => failure("comment", &key, error),
        });
    }
    if let Some(key) = args.close {
        let key = resolve_key(&mut config, &key, &cwd).await?;
        let issue = Issue::from_key(&key)?;
        let forge = Forge::build(config.forge(&issue.forge)?).await?;
        return Ok(match forge.set_state(&issue, "closed").await {
            Ok(()) => {
                println!("tissue: closed {key}");
                if let Some(message) = cleanup(&config, &issue).await {
                    if message.starts_with("worktree not removed") {
                        eprintln!("tissue: {message}");
                    } else {
                        println!("tissue: {message}");
                    }
                }
                0
            }
            Err(error) => failure("close", &key, error),
        });
    }
    if let Some(key) = args.new {
        let title = args
            .title
            .filter(|s| !s.is_empty())
            .context("--new needs --title")?;
        let (name, repo) = if key.is_empty() {
            config
                .recognize(&cwd)
                .await?
                .context("--new needs forge:owner/repo (not run inside a recognized checkout)")?
        } else {
            from_repo_key(&key)?
        };
        let body = args
            .body_file
            .as_deref()
            .map(read_body)
            .transpose()?
            .unwrap_or_default();
        let forge = Forge::build(config.forge(&name)?).await?;
        return Ok(
            match forge.create_issue(&repo, &title, &body, &args.label).await {
                Ok(issue) => {
                    println!("tissue: created {} {}", issue.key(), issue.url);
                    0
                }
                Err(error) => failure("create", &format!("{name}:{repo}"), error),
            },
        );
    }
    if args.dump {
        let inbox = forges::fetch_all(&config, &Forges::connect(&config).await).await;
        println!(
            "{}",
            serde_json::to_string_pretty(&json!({"issues": inbox.issues, "errors": inbox.errors}))?
        );
        return Ok(if inbox.errors.is_empty() { 0 } else { 1 });
    }
    // Read every token before the TUI owns the terminal, so a pinentry
    // prompt from token_cmd draws on a normal terminal.
    let forges = Forges::connect(&config).await;
    ui::run(config, forges).await?;
    Ok(0)
}
