use super::{CALL_SECONDS, NewTab, States, Tab};
use crate::process;
use anyhow::{Context, Result, bail};
use futures::{StreamExt, stream};
use serde::{Deserialize, de::DeserializeOwned};
use std::collections::BTreeSet;

/// Each call has this option. Without it, a call to a stopped server starts
/// an empty one, with the environment of tissue.
const NO_START: &str = "--autostart=false";

// In a Rex block, `rex` looks for a target only in the session of that block.
// `-s` with the full ID of a pane selects the session that holds the pane now,
// so each call on a pane passes the pane ID two times.

/// The exit status of `rex` for a target that does not exist.
const NOT_FOUND: i32 = 3;

/// The upper bound on the `rex` processes of one badge poll.
const POLL_PROCESSES: usize = 8;

#[derive(Deserialize)]
struct Sessions {
    sessions: Vec<Session>,
}

#[derive(Deserialize)]
struct Session {
    session_id: String,
    label: Option<String>,
}

#[derive(Deserialize)]
struct Created {
    session_id: String,
    initial_windows: Vec<Window>,
}

#[derive(Deserialize)]
struct Window {
    window_id: String,
    block_ids: Vec<String>,
}

#[derive(Deserialize)]
struct ProgramStatus {
    records: Vec<Record>,
}

#[derive(Deserialize)]
struct Record {
    state: String,
}

fn parse<T: DeserializeOwned>(text: &str) -> Result<T> {
    serde_json::from_str(text).context("rex returned unexpected JSON")
}

async fn rex(args: &[&str]) -> Result<String> {
    process::run("rex", args, CALL_SECONDS).await
}

fn tab(session_id: String, window: Window) -> Result<Tab> {
    let pane_id = window.block_ids.into_iter().next();
    Ok(Tab {
        session_id,
        tab_id: window.window_id,
        pane_id: pane_id.context("rex returned no block")?,
    })
}

pub async fn open_tab(new: NewTab<'_>) -> Result<Tab> {
    let list: Sessions = parse(&rex(&["ls", "--json", NO_START]).await?)?;
    let session = list
        .sessions
        .into_iter()
        .find(|session| session.label.as_deref() == Some(new.session));
    let cwd = new.cwd.to_string_lossy();
    if let Some(Session { session_id, .. }) = session {
        let window = rex(&[
            "window",
            "new",
            new.label,
            "-s",
            &session_id,
            "-c",
            &cwd,
            "--env",
            new.env,
            "--focus=false",
            "--json",
            NO_START,
        ])
        .await?;
        tab(session_id, parse(&window)?)
    } else {
        // The first window of the new session takes the agent.
        let created = rex(&[
            "new",
            new.session,
            "-c",
            &cwd,
            "--window",
            new.label,
            "--env",
            new.env,
            "--json",
            NO_START,
        ])
        .await?;
        let created: Created = parse(&created)?;
        let window = created.initial_windows.into_iter().next();
        tab(
            created.session_id,
            window.context("rex returned no window")?,
        )
    }
}

pub async fn run(pane_id: &str, command: &str) -> Result<()> {
    // After `--`, a command that starts with a dash is not an option.
    rex(&[
        "send", "-s", pane_id, "-b", pane_id, NO_START, "--", command,
    ])
    .await?;
    rex(&["send-key", "-s", pane_id, "-b", pane_id, NO_START, "enter"]).await?;
    Ok(())
}

/// Focuses the pane and not the window: the pane keeps its ID when it moves
/// to another window or session.
pub async fn focus(tab: &Tab) -> Result<()> {
    rex(&["focus", "-s", &tab.pane_id, &tab.pane_id, NO_START]).await?;
    Ok(())
}

/// The most urgent state of the records of one terminal. A program can be
/// idle while one of its workers waits for the user.
fn most_urgent(records: &[Record]) -> Option<&'static str> {
    records
        .iter()
        .map(|record| match record.state.as_str() {
            "blocked" => (4, "blocked"),
            "error" => (3, "error"),
            "working" => (2, "working"),
            "done" => (1, "done"),
            // The Rex API says to read an unknown state as idle.
            _ => (0, "idle"),
        })
        .max()
        .map(|(_, state)| state)
}

enum Pane {
    Live(Option<&'static str>),
    Gone,
}

async fn pane(id: &str) -> Result<Pane> {
    let args = [
        "block",
        "call",
        "-s",
        id,
        "-b",
        id,
        NO_START,
        "program_status",
    ];
    let output = process::output("rex", &args, CALL_SECONDS).await?;
    if output.status.code() == Some(NOT_FOUND) {
        return Ok(Pane::Gone);
    }
    if !output.status.success() {
        bail!(
            "rex {} failed: {}",
            args.join(" "),
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    let text = String::from_utf8(output.stdout).context("rex returned invalid UTF-8")?;
    let status: ProgramStatus = parse(&text)?;
    Ok(Pane::Live(most_urgent(&status.records)))
}

/// Rex has no call that lists the state of every block, so each pane takes
/// one call. A failed call does not hide the state of the other panes.
pub async fn states(panes: BTreeSet<String>) -> States {
    let mut results = stream::iter(panes)
        .map(|id| async move {
            let result = pane(&id).await;
            (id, result)
        })
        .buffer_unordered(POLL_PROCESSES);
    let mut states = States::default();
    while let Some((id, result)) = results.next().await {
        match result {
            Ok(Pane::Live(Some(state))) => {
                states.live.insert(id, state.into());
            }
            Ok(Pane::Live(None)) => {}
            Ok(Pane::Gone) => {
                states.gone.insert(id);
            }
            Err(error) => {
                states.failed.get_or_insert(error);
            }
        }
    }
    states
}

#[cfg(test)]
mod tests {
    use super::*;

    fn urgent(states: &[&str]) -> Option<&'static str> {
        let records: Vec<_> = states
            .iter()
            .map(|state| Record {
                state: (*state).into(),
            })
            .collect();
        most_urgent(&records)
    }

    #[test]
    fn the_badge_shows_the_most_urgent_record() {
        assert_eq!(urgent(&[]), None);
        assert_eq!(urgent(&["idle"]), Some("idle"));
        assert_eq!(urgent(&["a later state"]), Some("idle"));
        assert_eq!(urgent(&["idle", "done"]), Some("done"));
        assert_eq!(urgent(&["working", "done"]), Some("working"));
        assert_eq!(urgent(&["error", "working"]), Some("error"));
        assert_eq!(urgent(&["error", "blocked", "idle"]), Some("blocked"));
    }
}
