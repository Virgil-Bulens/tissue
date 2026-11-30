# Configuration

This page is the reference for `config.toml`. For a first setup, read the
[quick start guide](quick-start.md).

## Config file

The binary carries the example config. Write it to your user config:

```bash
tissue --init-config
```

Or write it to the root of the git repo you are in, so it travels with that
repo instead of staying local to your machine:

```bash
tissue --init-config-repo
```

Neither command overwrites, so a local edit always survives.

`tissue` reads the first file that it finds:

1. `./config.toml`
2. `<repo root>/config.toml`
3. `~/.config/tissue/config.toml`

`<repo root>` is the nearest ancestor of the current directory that holds
`.git`. This also works from a worktree, where `.git` is a file, not a
directory.

The configuration file holds no secrets. Each forge declares a `token_cmd`.
The command runs at start-up, before the interface takes over the terminal,
and its first output line becomes the token. The command runs without a shell. `tissue`
splits it into words like a shell, but `~`, `$VARIABLES`, pipes, and redirections
do not work. For those, write `sh -c '...'`. Tissue keeps the token for the
session, and `r` reuses it. A saved config runs every command again, one at
a time, with the terminal handed back, so a `pass` passphrase prompt shows on
a normal screen. `r` does the same, but only for a forge whose command failed.
A token that stops working during a session needs a restart or a saved config.
The credentials stay in your secret store, for example `pass` or `gh`.

## Scope the issue search

Each forge accepts an optional `query` key that limits the issue list.

- A `github` forge uses the value as the GitHub search string. The default is
  `is:issue is:open`.
- A `forgejo` forge adds the value to the `/repos/issues/search` call. The
  value is a Gitea search query string, for example `owner=<user>` or
  `created=true`.

Without a scope, the search returns every issue that the token can read. On a
private Forgejo instance, that is your own work. On a public host, such as
Codeberg or github.com, it is the whole site. On Codeberg, the unscoped call
ran into the 15-second request timeout. Set `query` for each public host.

## The repo picker

The `n` key asks each forge for the repositories that the token can write to.
The picker holds that list, plus every `[repo_forge]` entry. A repository with
no open issue is in the list, because the list does not come from the inbox.

You can also type a name that no list holds. The input box takes `owner/name`
and creates the issue there.

A Forgejo token needs the `read:user` and `read:repository` scopes for this
call, because every `/user/*` route checks the user scope. Without them
the forge answers `403`. `tissue` then lists no repositories from that
forge and shows no warning. Map its repositories under `[repo_forge]`, or type
the `owner/name`. Any other error still shows a warning.

`tissue` asks which forge owns a repository only when two forges hold the same
name. To settle it in advance, map the repository under `[repo_forge]`:

```toml
[repo_forge]
"acme/api" = "forge"
```

## Recognizing the repo you're in

`tissue` can tell which repo it was started inside of. It tries the
`[repos]`/`[repo_forge]` mapping first, matching your current directory's git
root against a `[repos]` path. Without a match there, it reads the checkout's
`origin` remote and matches its host against a configured forge's `url`. A
match found this way is written into `[repos]`/`[repo_forge]` in the config
file that was loaded, so the next run resolves it at the cheaper, first step.
If recording the mapping fails, tissue reports the error rather than silently
claiming it was saved.

A recognized repo pre-fills the `n` picker's input box, and lets three CLI
flags drop the repo:

```bash
tissue --comment "#29" --body-file scope.md   # instead of forge:owner/repo#29
tissue --close "#29"
tissue --new --title "..." --body-file scope.md   # instead of --new forge:owner/repo
```

Outside a recognized checkout, all three still need the full key.

## Full example

`tissue --init-config` writes [`config.example.toml`](../config.example.toml).
The comments in that file describe each key.
