<div align="center">

# tissue

**One terminal inbox for every issue on Forgejo, Gitea, Codeberg, and GitHub.**<br>
Read, comment, open, and close issues without a web browser.<br>
Hand an issue to a coding agent with one key.

[![Release](https://img.shields.io/github/v/release/Virgil-Bulens/tissue?color=8ab4f8)](https://github.com/Virgil-Bulens/tissue/releases/latest)
[![Licence: MIT](https://img.shields.io/badge/licence-MIT-a8d5a2)](LICENSE)
[![Rust 1.88+](https://img.shields.io/badge/rust-1.88%2B-e8cf8f)](https://www.rust-lang.org)
[![Platform: Linux x86_64](https://img.shields.io/badge/platform-linux%20x86__64-a0a0a0)](#install)

<img src="docs/demo.gif" alt="A tissue session in five steps. The inbox shows issues from Forgejo and GitHub in one list. A filter narrows the list. A comment goes to an issue. An agent starts on the issue, and the list marks it. An issue closes after a confirmation." width="100%">

[Quick start](docs/quick-start.md) ·
[Configuration](docs/configuration.md) ·
[Agent handoff](docs/agent-handoff.md) ·
[Development](docs/development.md)

</div>

## Why tissue

Your issues live on more than one forge. Each forge has its own web interface, its own
notifications, and its own tab in your browser. `tissue` puts all open issues in one
list in the terminal, next to your code.

## Features

- **One list for all forges.** `tissue` reads Forgejo, Gitea, Codeberg, and GitHub,
  and sorts all open issues in one list.
- **Less noise.** `tissue` hides bot authors, such as Renovate and Dependabot, and
  hides pull requests.
- **Full thread.** The reading pane shows the issue body as Markdown, with every
  comment.
- **Writes from the keyboard.** Post a comment, open or close an issue, and create
  a new issue in any repository that your token can write to.
- **Agent handoff.** Press `a`, and `tissue` starts Claude Code, Copilot, or another
  agent CLI on the issue. The agent gets its own git worktree and its own tab in
  [Rex](https://www.superlogical.com/rex) or
  [herdr](https://github.com/herdrdev/herdr). The list shows the state of the agent.
- **No secrets on disk.** Each forge reads its token from a command, for example
  `gh auth token` or `pass forgejo/token`.
- **One file.** The release is one statically linked binary, with no runtime.
- **Mouse support.** Click a row, scroll the reading pane, and click a key in the
  footer.

## Install

`tissue` runs on Linux x86_64. Download the latest release and put it on your `PATH`:

```bash
sudo curl -fsSLo /usr/local/bin/tissue https://github.com/Virgil-Bulens/tissue/releases/latest/download/tissue
sudo chmod 0755 /usr/local/bin/tissue
```

With a Rust toolchain (1.88 or later), you can install from crates.io:

```bash
cargo install tissue-inbox
```

The crate is `tissue-inbox`, and the command is `tissue`. To build from a checkout,
read [Development](docs/development.md).

## Quick start

1. Write the example config to `~/.config/tissue/config.toml`:

   ```bash
   tissue --init-config
   ```

2. Open the config file. Set the URL, the token command, and the search scope of each
   forge. Remove the forges that you do not use.
3. Make sure that each token works. The command prints the issue list as JSON, or one
   error for each forge:

   ```bash
   tissue --dump
   ```

4. Start the inbox:

   ```bash
   tissue
   ```

The [quick start guide](docs/quick-start.md) gives each step in full, with the token
setup for GitHub and Forgejo.

## Keys

| Key | Action |
|---|---|
| `↑` `↓` | Move through the list |
| `tab` | Move the focus between the list and the reading pane |
| `/` | Filter by repository, title, label, or author |
| `s` | Change the sort order: updated, repository, number, created |
| `c` | Write a comment, then post it |
| `n` | Write a new issue, then create it |
| `o` | Close or reopen the issue. A close asks for confirmation first |
| `a` | Start the default agent on the issue |
| `A` | Select the agent, then start it |
| `g` | Go to the tab of the agent |
| `b` | Open the issue in a web browser |
| `e` | Edit the config file, then reload it |
| `r` | Refresh |
| `q` | Quit |

In an editor, `ctrl+s` saves and `escape` cancels.

## Agent handoff

Run `tissue` inside a [Rex](https://www.superlogical.com/rex) or
[herdr](https://github.com/herdrdev/herdr) session. Then press `a` on an issue:

1. `tissue` creates a git worktree for the issue, on its own branch.
2. `tissue` writes a brief with the issue body and every comment.
3. `tissue` opens a tab in the Rex session or the herdr workspace of the repository, and
   starts the agent there.
4. The agent reads the code and proposes a scope. It changes nothing until you agree.
5. The agent posts the agreed scope to the issue, after you approve the text.

An issue with a `ready` label skips the proposal, and the agent starts the work at once.
[Agent handoff](docs/agent-handoff.md) describes the harness setup, the worktree rules,
and the commands that the agent uses.

## Command line

The same writes work without the interface. Agents use these commands to report back:

```bash
tissue --comment forge:owner/repo#42 --body-file report.md
tissue --close forge:owner/repo#42
tissue --new forge:owner/repo --title "Follow-up" --body-file body.md --label bug
tissue --dump    # print every open issue as JSON
```

## Licence

MIT. See [LICENSE](LICENSE).
