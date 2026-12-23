# Quick start

This guide takes you from no install to your first issue in the inbox. It takes about
10 minutes. The last part adds the agent handoff, which takes 10 minutes more.

## What you need

- Linux x86_64, and a terminal of at least 40 columns and 12 rows.
- An account on at least one forge: GitHub, Forgejo, Gitea, or Codeberg.
- For GitHub: the [`gh`](https://cli.github.com) CLI.
- For the agent handoff: [Rex](https://www.superlogical.com/rex) or
  [herdr](https://github.com/herdrdev/herdr), `git`, and an agent CLI,
  for example Claude Code.

## 1. Install tissue

1. Download the latest release to `/usr/local/bin`:

   ```bash
   sudo curl -fsSLo /usr/local/bin/tissue https://github.com/Virgil-Bulens/tissue/releases/latest/download/tissue
   ```

2. Make the file executable:

   ```bash
   sudo chmod 0755 /usr/local/bin/tissue
   ```

3. Make sure that the install worked:

   ```bash
   tissue --version
   ```

## 2. Write the config file

Write the example config to `~/.config/tissue/config.toml`:

```bash
tissue --init-config
```

The command does not overwrite a file that exists. The example declares three forges:
`forge` (a Forgejo instance), `github`, and `codeberg`. Delete the `[[forge]]` table of
each forge that you do not use.

The config file holds no secrets. Each forge has a `token_cmd`. `tissue` runs this
command at start-up and uses the first line of its output as the token. The command
runs without a shell, so `~`, `$HOME`, and pipes do not work. For those, write
`sh -c '...'`.

## 3. Connect GitHub

1. Sign in with the GitHub CLI:

   ```bash
   gh auth login
   ```

2. In the `github` table, keep `token_cmd = "gh auth token"`.
3. Set `query` to your GitHub user name:

   ```toml
   query = "is:issue is:open user:octocat"
   ```

Without `user:`, the search covers all of github.com. To include the repositories of
an organization, add `org:<name>` to the query.

## 4. Connect Forgejo, Gitea, or Codeberg

1. On the forge, open **Settings** > **Applications**, and generate a new token.
2. Give the token these scopes: `read:user`, `read:repository`, and `write:issue`.
3. Store the token in your secret store, for example `pass`:

   ```bash
   pass insert forgejo/token
   ```

4. In the `forge` table, set `url` to the address of your instance:

   ```toml
   url = "https://forgejo.example.org"
   token_cmd = "pass forgejo/token"
   ```

5. If the forge is public, such as Codeberg, set `query` to your user name:

   ```toml
   query = "owner=your-user"
   ```

Without `query`, the search on a public forge returns the issues of all users. On
Codeberg, this search takes longer than the 15-second request timeout.

## 5. Test the connection

Print the issue list as JSON:

```bash
tissue --dump
```

The output has two fields. `issues` holds every open issue. `errors` holds one entry
for each forge that failed. If `errors` is not empty, correct the `url` or the
`token_cmd` of that forge. Then run the command again.

## 6. Use the inbox

Start the inbox:

```bash
tissue
```

| To do this | Press |
|---|---|
| Move through the list | `↑` `↓` |
| Read the selected issue | `tab`, then `↑` `↓` to scroll |
| Filter the list | `/`, then type |
| Post a comment | `c`, write the text, then `ctrl+s` |
| Create an issue | `n`, select the repository, write the issue, then `ctrl+s` |
| Close the issue | `o`, then `y` |
| Edit the config file | `e`, then `ctrl+s` |
| Quit | `q` |

You can also click a row, scroll with the mouse, and click a key in the footer.

## 7. Hand an issue to an agent

This step is optional.

1. Install [Rex](https://www.superlogical.com/rex) or
   [herdr](https://github.com/herdrdev/herdr), and an agent CLI, for example Claude Code.
2. Start a Rex or herdr session, and run `tissue` inside it.
3. Select an issue, and press `a`.

`tissue` creates a git worktree for the issue under `~/.local/share/tissue/worktrees/`. It clones the
repository first if no local checkout exists. Then it opens a new tab and starts
the agent there. The agent reads the issue and the code, and proposes a scope. It
changes nothing until you agree.

To tell the agent to start at once, add a `ready` label to the issue on the forge.

To use another agent, or to use your own checkouts, read
[Agent handoff](agent-handoff.md) and [Configuration](configuration.md).

## Troubleshooting

| Symptom | Cause and fix |
|---|---|
| A forge is missing from the list | Its token failed. Run `tissue --dump` and read `errors`. |
| A request on Codeberg times out | The search has no scope. Set `query = "owner=your-user"`. |
| The `n` picker shows no Forgejo repositories | The token has no `read:user` or `read:repository` scope. Generate a new token. |
| `a` shows "Not running inside Rex or herdr" | Start Rex or herdr, then start `tissue` in one of its panes. |
