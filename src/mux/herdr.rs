use super::{CALL_SECONDS, NewTab, States, Tab};
use crate::process;
use anyhow::{Context, Result};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

async fn herdr(args: &[&str]) -> Result<Value> {
    let text = process::run("herdr", args, CALL_SECONDS).await?;
    if text.trim().is_empty() {
        return Ok(serde_json::json!({}));
    }
    serde_json::from_str(&text).context("herdr returned no JSON")
}

fn workspace_id(value: &Value) -> Result<String> {
    Ok(value["result"]["tab"]["workspace_id"]
        .as_str()
        .context("herdr returned no workspace")?
        .into())
}

fn tab(value: &Value) -> Result<Tab> {
    let result = &value["result"];
    Ok(Tab {
        session_id: workspace_id(value)?,
        tab_id: result["tab"]["tab_id"]
            .as_str()
            .context("herdr returned no tab")?
            .into(),
        pane_id: result["root_pane"]["pane_id"]
            .as_str()
            .context("herdr returned no pane")?
            .into(),
    })
}

pub async fn open_tab(new: NewTab<'_>) -> Result<Tab> {
    let payload = herdr(&["workspace", "list"]).await?;
    let workspaces = payload["result"]["workspaces"]
        .as_array()
        .context("herdr returned no workspace list")?;
    let workspace = workspaces
        .iter()
        .find(|w| w["label"].as_str() == Some(new.session))
        .and_then(|w| w["workspace_id"].as_str());
    let cwd = new.cwd.to_string_lossy();
    if let Some(workspace) = workspace {
        tab(&herdr(&[
            "tab",
            "create",
            "--workspace",
            workspace,
            "--cwd",
            &cwd,
            "--label",
            new.label,
            "--env",
            new.env,
            "--no-focus",
        ])
        .await?)
    } else {
        // The root tab of the new workspace takes the agent.
        let tab = tab(&herdr(&[
            "workspace",
            "create",
            "--cwd",
            &cwd,
            "--label",
            new.session,
            "--env",
            new.env,
            "--no-focus",
        ])
        .await?)?;
        herdr(&["tab", "rename", &tab.tab_id, new.label]).await?;
        Ok(tab)
    }
}

pub async fn run(pane_id: &str, command: &str) -> Result<()> {
    herdr(&["pane", "run", pane_id, command]).await?;
    Ok(())
}

pub async fn focus(tab: &Tab) -> Result<()> {
    // A link from tissue 0.21 or earlier has no workspace.
    let workspace = if tab.session_id.is_empty() {
        workspace_id(&herdr(&["tab", "get", &tab.tab_id]).await?)?
    } else {
        tab.session_id.clone()
    };
    herdr(&["workspace", "focus", &workspace]).await?;
    herdr(&["tab", "focus", &tab.tab_id]).await?;
    Ok(())
}

/// One call lists every agent, so a closed pane costs nothing and `gone`
/// stays empty.
pub async fn states(panes: &BTreeSet<String>) -> Result<States> {
    let payload = herdr(&["agent", "list"]).await?;
    let live: BTreeMap<_, _> = payload["result"]["agents"]
        .as_array()
        .context("herdr returned no agent list")?
        .iter()
        .filter_map(|agent| {
            let pane = agent["pane_id"].as_str()?;
            let state = agent["agent_status"].as_str().unwrap_or("unknown");
            panes
                .contains(pane)
                .then(|| (pane.to_owned(), state.to_owned()))
        })
        .collect();
    Ok(States {
        live,
        ..States::default()
    })
}
