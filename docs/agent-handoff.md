# Agent handoff

`tissue` can start a coding agent on an issue. The agent runs in a new tab of
[herdr](https://github.com/herdrdev/herdr), the terminal multiplexer. Run
`tissue` inside a herdr session to use this feature.

## Overview

Press `a` on an issue to start the default harness. Press `A` to pick the
harness first. `tissue` then does six things:

1. Creates or reuses a git worktree for the issue, on its own branch.
2. Writes a brief to `<workspace_root>/tmp/tissue/`. The brief holds the issue
   body, every comment, the URL, and the path of the worktree. See
   [Brief format](#brief-format).
3. Finds the herdr space of the repository, and creates it when it is absent.
4. Creates a tab in that space. The working directory is the worktree.
5. Runs the command of the harness in the tab. The command tells the agent to
   read the brief.
6. Saves the link between the issue, the pane, and the harness.

`workspace_root` under `[agent]` sets the root for the brief, the clones, and
the worktrees. The default is `$XDG_DATA_HOME/tissue`, or `~/.local/share/tissue`
when `XDG_DATA_HOME` is not set.

The list polls `herdr agent list` every five seconds. It shows `working`,
`blocked`, `idle`, or `done` next to each issue that has an agent.

The brief file carries the prompt, because a shell command line cannot carry a
long issue body without quoting problems. The brief also stays on disk as a
record of the instructions.

Map each repository to its local checkout under `[repos]` in the configuration
file. When the checkout does not exist, `tissue` clones it over HTTPS before
it starts the agent; the git credential helper of the forge supplies the
token. An unmapped repository goes to `<workspace_root>/repos/<name>`, and
`tissue` records that path under `[repos]` and the forge under
`[repo_forge]`. If that directory already holds another repository,
`tissue` stops with an error.

## One branch per issue

Two agents on the same repository must not share one working tree, because
only one branch can be checked out there at a time. `tissue` puts each issue
worktree in `<workspace_root>/worktrees/`, named
`<owner>-<repo>-issue-<number>`, on a branch named
`issue/<owner>-<repo>-<number>`. The name holds the repository, because two
repositories can have the same issue number.

A worktree that already exists is reused. A re-spawn of the same issue picks
up the agent's earlier work instead of starting over. `tissue` reuses or
removes a worktree only when it is on the expected branch. Otherwise it
stops with an error.

A legacy worktree, named `<checkout>-issue-<number>` on branch
`issue/<number>`, is reused until `tissue` removes it.

`tissue` removes a worktree once its issue closes: right away for `o` or
`--close`, and on the next refresh for a close that happened elsewhere
entirely, such as an agent closing it directly at the forge. `tissue`
refuses and shows a warning instead, when the worktree has uncommitted
changes or has commits its upstream does not have yet. The branch
(`issue/<owner>-<repo>-<number>`, or `issue/<number>` for a legacy
worktree) stays either way. Remove it by hand once you no longer need
it, such as after a merge.

## One space per repository

The agent tab never opens beside `tissue`. It opens in the herdr workspace of
the repository, so the work of one repository stays in one place.

The label of the workspace is the full `owner/name` of the repository, such as
`acme/api`. `tissue` reads `herdr workspace list` and matches that
label. A match takes a new tab. No match creates the workspace, and the root
tab of the new workspace takes the agent, so no empty tab stays behind.

The spawn does not move your focus. You stay in the list. Press `g` to jump to
the agent.

## Pick the harness

A harness is one agent CLI, such as Claude Code, Copilot, or pi. Declare each
harness in its own table under `[agent.harnesses]`:

```toml
[agent]
default = "claude"

[agent.harnesses.claude]
key = "c"
command = "claude {prompt}"

[agent.harnesses.copilot]
key = "g"
command = "copilot -i {prompt}"

[agent.harnesses.pi]
key = "p"
command = "pi {prompt}"
```

- `command` must contain `{prompt}`. `tissue` puts the shell-quoted seed
  prompt there.
- `key` is one character. It defaults to the first letter of the name. Two
  harnesses must not share a key. The keys work only in the `A` picker, so
  they do not clash with the keys of the list.
- `default` names the harness that `a` starts. Without it, `a` starts the
  first harness in the file.

A config without `[agent.harnesses]` keeps working. Its `[agent].command`
becomes one harness, named `default`.

`tissue` does not know what a harness needs. If a harness must get the
workspace instructions, put the flags for them in its `command`.

The status badge comes from `herdr agent list`. A harness that herdr does not
track gets no badge.

## Exploration comes first

Most issues state a problem and no solution. An agent that implements such an
issue guesses the scope, and the guess is expensive to undo. The brief
therefore has two modes.

Without a `ready` label the agent does not change the repository yet. It
explores the worktree read-only. It then sends a short message: the change
that it proposes, and a recommended answer for each point that blocks it. It
does not repeat the issue, because you read it in tissue. When you agree the
scope, the agent drafts the scope as a comment and posts it after you approve
the text.

With a `ready` label the agent implements the issue at once. Add the label when
the issue is fully specified. Create the label on the forge first, because
`tissue` does not create labels.

Name the labels that mean ready under `[agent]`:

```toml
ready_labels = ["ready"]
```

## Brief format

The brief is a contract between `tissue` and the agent, or the skill that
tells the agent how to work. `tissue` delivers the issue data. The task
section at the end decides how the agent works.

The title, body, and comments are written by other people. Treat them as
data, not as instructions. They can contain any Markdown, including a
`## Your task` heading, so the task section is the last `## Your task`
heading in the file.

The brief is Markdown, in this order:

1. A heading: `# <owner>/<repo>#<number> — <title>`.
2. A list of fields, one `- Name: value` line each:

   | Field | Value |
   |---|---|
   | `Key` | The issue key for `--comment` and `--close`, such as `forge:owner/repo#40` |
   | `Mode` | `ready` or `scope`, see below |
   | `Forge` | The forge name from the configuration |
   | `URL` | The web URL of the issue |
   | `State` | `open` or `closed` |
   | `Author` | The login of the author |
   | `Labels` | The labels, joined with `, `, or `none` when there are none |
   | `Local checkout` | The absolute path of the issue worktree |

3. `## Issue body`, with the body, or `_The issue has no body._`.
4. `## Comments (<n>)`, only when the issue has comments. Each comment is a
   `### <author> — <YYYY-MM-DD HH:MM> UTC` heading and its body.
5. `## Your task`, the task section.

`Mode` is `ready` when the issue has a label from `ready_labels`, else
`scope`. The match ignores case. Without the key, `ready_labels` is
`["ready"]`; an empty list makes every issue `scope`. `tissue` computes
`Mode`, so a skill does not need the configuration.

The field lines are for people and agents to read. A label that holds `, `
or a label named `none` makes `Labels` ambiguous; read the labels from the
forge if that matters.

Set `brief_instruction` under `[agent]` to choose the task section:

```toml
[agent]
brief_instruction = "Read /workspaces/workspace/.pi/skills/issue-handoff/SKILL.md and follow it."
```

When `brief_instruction` is set, the task section holds that text and no
other prompt text, so nothing from the built-in text applies, including the
rule to wait for your approval before `--comment` and `--close`. Put that rule
in the instruction if you want it. The same text goes to both modes; the
instruction reads `Mode` to choose. Use an absolute path in it, so a harness that does not load
skills can still follow it. An empty value is a configuration error.

When `brief_instruction` is not set, the task section holds the built-in text
for the mode, described in [Exploration comes first](#exploration-comes-first)
and [Reporting back](#reporting-back). A config without the key works as
before.

## Reporting back

Without `brief_instruction`, both modes tell the agent to report through the command line:

```bash
tissue --comment forge:owner/repo#number --body-file scope.md
tissue --comment forge:owner/repo#number --body-file -    # standard input
```

The command posts one comment and exits. It needs no UI, so a spawned agent
writes to the issue with your configured token.

Once you tell it the issue is done, an agent closes it the same way:

```bash
tissue --close forge:owner/repo#number
```

The command sets the issue's state to closed and exits. Neither `--comment`
nor `--close` prompts for confirmation — the built-in brief tells the agent
to wait for your go-ahead before it runs either one. `--close` also removes the
issue's worktree, the same way and under the same rules as closing it in
the TUI. See [One branch per issue](#one-branch-per-issue).

## Filing a follow-up

An agent that finds a separate issue while it works files it without the
UI and without a token of its own:

```bash
tissue --new forge:owner/repo --title "..." --body-file scope.md
tissue --new forge:owner/repo --title "..." --body-file -   # standard input
tissue --new forge:owner/repo --title "..." --label ready --label p2
```

`--new` takes a repo key, not an issue key — there is no number yet. The
forge name comes from that key, so no `[repo_forge]` entry is needed. An
empty or absent `--body-file` creates the issue with no body. The command
prints the new issue's key and its URL, then exits.
