# Development

## Build from source

To build `tissue`, install Rust 1.88 or later through `rustup`, `just`,
and a C compiler. The static release build also needs `musl-tools` (on
Debian/Ubuntu: `sudo apt-get install build-essential musl-tools`):

```bash
just install        # prepares the musl target and fetches Cargo.lock dependencies
just build          # writes dist/tissue
just install-bin    # builds, then installs to /usr/local/bin/tissue
just run            # runs the development build
just test           # Rust unit, integration, and terminal tests
just check          # formatting and Clippy
```

The interface uses Ratatui/Crossterm, with inline text editors and Markdown
rendering. Tokio/Reqwest handle forge requests and subprocesses outside the
rendering loop. TLS uses Rustls and the system CA certificate store.
`Cargo.lock` pins dependencies; builds and release checks use `--locked`.

## Run

```bash
just run
```

To check the adapters without the interface, print the issue list as JSON:

```bash
just dump
```

Use `just dump` first when authentication fails. It gives the error per forge.

## Test

```bash
just test
```

The Rust tests cover configuration and legacy state compatibility, mapping,
filtering, sorting, CLI flags and exit codes, forge requests, approval gates,
and worktree safeguards. Integration tests use loopback mock forge servers,
temporary git repositories, a fake `herdr`, and a fake `rex`; they never access
a real forge or change your checkout. PTY tests exercise the actual binary,
agent handoff, browser-output isolation, and terminal restoration.

`--dump` retains its `{"issues": [...], "errors": [...]}` shape and serializes
both `created` and `updated` as ISO 8601 strings. A failed forge produces an
error without hiding issues returned by the other forges.

Malformed saved agent state now produces an explicit error and is never
silently replaced. Links written before harness selection was introduced
still load, with an empty harness name. Links written before the Rex backend
load as herdr links, with an empty `session_id`.

## Architecture

| Kind | Covers |
|---|---|
| `forgejo` | Forgejo, Gitea, and Codeberg. They share the `/api/v1` surface |
| `gitea` | An alias of `forgejo` |
| `github` | github.com, and GitHub Enterprise through `url` |

The adapters live in `src/forges/`, with shared HTTP and mapping logic in
`src/forges/mod.rs`. An adapter provides the issue list, the comment thread,
the writes, and the repositories that the token can write to. It returns
normalized `Issue` and `Comment` values, never raw JSON to the CLI or UI.
Both adapters paginate the comment thread.

Configuration, agent handoff, and worktree safety live in `src/config.rs`,
`src/agent.rs`, and `src/worktree.rs`. `src/mux/` holds the calls to the
terminal multiplexer, with one backend for herdr and one for Rex. `src/cli.rs`
handles the headless commands; `src/ui/` holds the terminal event loop and rendering.

## Release

The maintainer develops `tissue` on a private Forgejo instance. Each release
goes to that forge, to GitHub, and to crates.io. GitHub gets one snapshot commit for each
release, so the full history stays on the forge.

1. Write the release settings to `.release.env` in the repository root. Git
   ignores this file:

   ```bash
   TISSUE_FORGE_API=https://forgejo.example.org/api/v1
   TISSUE_FORGE_REPO=owner/tissue
   TISSUE_FORGE_TOKEN_CMD="pass forgejo/token"
   TISSUE_GITHUB_REPO=owner/tissue
   TISSUE_GITHUB_NAME="Your Name"
   TISSUE_GITHUB_EMAIL=12345+owner@users.noreply.github.com
   TISSUE_CRATES_TOKEN_CMD="pass crates-io/token"
   ```

2. Update the version in `Cargo.toml`.
3. Run `cargo check` to update `Cargo.lock`.
4. Commit both files, and push.
5. Run the release:

   ```bash
   just release
   ```

The script tests, builds, tags, creates the Forgejo release, and uploads the
binary. Then it pushes the snapshot commit to GitHub and creates the GitHub
release with the same binary. Last, it publishes the crate `tissue-inbox` on
crates.io. If `TISSUE_GITHUB_REPO` is not set, the script skips GitHub. If
`TISSUE_CRATES_TOKEN_CMD` is not set, the script skips crates.io. A variable in
the environment wins over `.release.env`, also when it is empty.

The script stops on a dirty tree, on a branch behind `origin/main`, or on a
version that has a tag. Before a GitHub or crates.io publish, it also stops if
a tracked file names the domain of the forge or the token command. For the host
`forge.example.org`, the domain is `example.org`.
