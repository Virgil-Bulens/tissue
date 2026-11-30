use anyhow::{Context, Result, bail};
use std::{
    process::{Output, Stdio},
    time::Duration,
};
use tokio::process::Command;

pub async fn output(program: &str, args: &[&str], seconds: u64) -> Result<Output> {
    tokio::time::timeout(
        Duration::from_secs(seconds),
        Command::new(program)
            .args(args)
            .stdin(Stdio::null())
            .kill_on_drop(true)
            .output(),
    )
    .await
    .with_context(|| format!("{program} timed out"))?
    .with_context(|| format!("cannot run {program}"))
}

pub async fn run(program: &str, args: &[&str], seconds: u64) -> Result<String> {
    let result = output(program, args, seconds).await?;
    if !result.status.success() {
        bail!(
            "{program} {} failed: {}",
            args.join(" "),
            String::from_utf8_lossy(&result.stderr).trim()
        );
    }
    String::from_utf8(result.stdout).with_context(|| format!("{program} returned invalid UTF-8"))
}

pub async fn token(command: &str) -> Result<String> {
    let args = shlex::split(command).context("invalid quoting in token_cmd")?;
    let (program, args) = args.split_first().context("token_cmd is empty")?;
    let args: Vec<_> = args.iter().map(String::as_str).collect();
    let output = run(program, &args, 30).await.context("token_cmd failed")?;
    output
        .trim()
        .lines()
        .next()
        .filter(|line| !line.is_empty())
        .map(str::to_owned)
        .context("token_cmd returned nothing")
}
