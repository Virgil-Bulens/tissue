set shell := ["bash", "-cu"]

target := "x86_64-unknown-linux-musl"

# Prepare the release target and fetch the locked dependencies.
install:
    rustup target add {{target}}
    cargo fetch --locked --quiet

# Run the inbox.
run:
    cargo run --locked --quiet

# Run the tests.
test:
    cargo test --locked --quiet

# Check formatting and lint every target.
check:
    cargo fmt --all --check
    cargo clippy --locked --all-targets --all-features --quiet -- -D warnings

# Build the single-file executable into dist/tissue.
build:
    cargo build --locked --release --target {{target}} --quiet
    mkdir -p dist
    install -m 0755 target/{{target}}/release/tissue dist/tissue
    @echo "built dist/tissue ($(du -h dist/tissue | cut -f1))"

# Build, then replace the installed binary. Use this while you develop.
install-bin: build
    sudo install -m 0755 dist/tissue /usr/local/bin/tissue
    @tissue --version

# Tag the commit, build, and publish the binary on the forge and on GitHub.
# The settings come from .release.env. See scripts/release.sh.
# The version comes from Cargo.toml. Bump it and commit first.
release:
    ./scripts/release.sh

# Print the normalised issue list as JSON and exit. No UI.
dump:
    cargo run --locked --quiet -- --dump

# Install the pinned Verus for the current user, under ~/.local.
verus-install:
    ./scripts/install-verus.sh

# Prove the issue key parser and the repository name check with Verus.
verify-verus:
    verus --crate-type=lib src/key.rs
    verus --crate-type=lib src/dirname.rs
