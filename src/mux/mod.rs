//! The terminal multiplexer that runs the agents: herdr or Rex.
//!
//! This module is the only one that knows the two CLIs. The rest of tissue
//! uses [`Backend`] and never reads the form of an ID.

mod herdr;
mod rex;

use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    env,
    ffi::OsStr,
    path::Path,
};

/// The upper bound on one call to a multiplexer CLI.
const CALL_SECONDS: u64 = 20;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Backend {
    /// The default, because a link from tissue 0.21 or earlier has no backend.
    #[default]
    Herdr,
    Rex,
}

/// The tab of one agent. Each ID is opaque outside its backend.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tab {
    /// The herdr workspace or the Rex session that holds the tab.
    pub session_id: String,
    pub tab_id: String,
    pub pane_id: String,
}

/// What to open for one agent.
#[derive(Clone, Copy, Debug)]
pub struct NewTab<'a> {
    /// The label of the workspace or session. An absent one is created.
    pub session: &'a str,
    pub label: &'a str,
    pub cwd: &'a Path,
    /// One `NAME=VALUE` pair for the shell of the tab.
    pub env: &'a str,
}

/// The result of one poll.
#[derive(Debug, Default)]
pub struct States {
    /// The agent state of each pane that has one.
    pub live: BTreeMap<String, String>,
    /// The panes that are closed.
    pub gone: BTreeSet<String>,
    /// The first error of a single pane. The other panes keep their state.
    pub failed: Option<anyhow::Error>,
}

impl Backend {
    /// The multiplexer that this process runs in.
    pub fn current() -> Option<Self> {
        Self::select(
            env::var_os("REX_BLOCK").as_deref(),
            env::var_os("HERDR_WORKSPACE_ID").as_deref(),
        )
    }

    /// Rex wins. A Rex server that starts in a herdr pane gives the herdr
    /// variables to each of its blocks.
    pub fn select(rex_block: Option<&OsStr>, herdr_workspace: Option<&OsStr>) -> Option<Self> {
        let set = |value: Option<&OsStr>| value.is_some_and(|value| !value.is_empty());
        if set(rex_block) {
            Some(Self::Rex)
        } else if set(herdr_workspace) {
            Some(Self::Herdr)
        } else {
            None
        }
    }

    /// Opens a tab with a shell, and does not move the focus.
    pub async fn open_tab(self, new: NewTab<'_>) -> Result<Tab> {
        assert!(!new.session.is_empty() && !new.label.is_empty());
        assert!(new.env.contains('='));
        let tab = match self {
            Self::Herdr => herdr::open_tab(new).await,
            Self::Rex => rex::open_tab(new).await,
        }?;
        assert!(!tab.pane_id.is_empty() && !tab.tab_id.is_empty());
        Ok(tab)
    }

    /// Types the command in the shell of the pane, and submits it.
    pub async fn run(self, pane_id: &str, command: &str) -> Result<()> {
        match self {
            Self::Herdr => herdr::run(pane_id, command).await,
            Self::Rex => rex::run(pane_id, command).await,
        }
    }

    pub async fn focus(self, tab: &Tab) -> Result<()> {
        match self {
            Self::Herdr => herdr::focus(tab).await,
            Self::Rex => rex::focus(tab).await,
        }
    }

    /// Reads the agent state of `panes`.
    pub async fn states(self, panes: BTreeSet<String>) -> Result<States> {
        match self {
            Self::Herdr => herdr::states(&panes).await,
            Self::Rex => Ok(rex::states(panes).await),
        }
    }
}
