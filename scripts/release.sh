#!/usr/bin/env bash
# Cut a tissue release: tag the commit, build the binary, publish it as a
# Forgejo release asset, and publish a snapshot of the release on GitHub.
#
# The version comes from Cargo.toml. To release a new version, update it and
# Cargo.lock, commit, push, then run this script.
#
# The script reads its settings from the environment. It also loads
# .release.env from the repository root when that file exists. Git ignores
# .release.env, so the settings of a maintainer stay out of the repository.
# A variable that is set in the environment wins over the file.
#
#   TISSUE_FORGE_API          Forgejo API base, for example https://forgejo.example.org/api/v1
#   TISSUE_FORGE_REPO         owner/name of the repository on the forge
#   TISSUE_FORGE_TOKEN_CMD    command that prints the Forgejo token
#   TISSUE_GITHUB_REPO        optional: owner/name on GitHub. Unset skips GitHub.
#   TISSUE_GITHUB_NAME        author name of the GitHub snapshot commit
#   TISSUE_GITHUB_EMAIL       author email of the GitHub snapshot commit
#   TISSUE_CRATES_TOKEN_CMD   optional: command that prints the crates.io token.
#                             Unset skips crates.io.
#
# GitHub gets one snapshot commit for each release, on top of the previous
# snapshot. The full history stays on the forge.
#
# Usage: just release
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$root"

fail() {
	printf 'release: %s\n' "$1" >&2
	exit 1
}

# A variable in the environment wins over .release.env, also when it is empty.
# For example, TISSUE_GITHUB_REPO= just release skips GitHub.
if [[ -f .release.env ]]; then
	preset=""
	names=("${!TISSUE_@}")
	if ((${#names[@]})); then
		preset="$(declare -p "${names[@]}")"
	fi
	# shellcheck source=/dev/null
	source .release.env
	eval "$preset"
fi

: "${TISSUE_FORGE_API:?set TISSUE_FORGE_API, for example https://forgejo.example.org/api/v1}"
: "${TISSUE_FORGE_REPO:?set TISSUE_FORGE_REPO, for example owner/tissue}"
: "${TISSUE_FORGE_TOKEN_CMD:?set TISSUE_FORGE_TOKEN_CMD, for example \"pass forgejo/token\"}"
github_repo="${TISSUE_GITHUB_REPO:-}"
crates_token_cmd="${TISSUE_CRATES_TOKEN_CMD:-}"
if [[ -n "$github_repo" ]]; then
	: "${TISSUE_GITHUB_NAME:?set TISSUE_GITHUB_NAME, the author name of the GitHub commit}"
	: "${TISSUE_GITHUB_EMAIL:?set TISSUE_GITHUB_EMAIL, the author email of the GitHub commit}"
fi

api="${TISSUE_FORGE_API%/}"
forge_web="${api%/api/v1}"
forge_host="${api#*://}"
forge_host="${forge_host%%/*}"
forge_host="${forge_host%%:*}"
[[ -n "$forge_host" ]] || fail "cannot read the host from TISSUE_FORGE_API"
# The guard also looks for the parent domain: forge.example.org gives example.org.
forge_domain="$forge_host"
if [[ "$forge_host" == *.*.* ]]; then
	forge_domain="${forge_host#*.}"
fi

# ── preflight ────────────────────────────────────────────────────────────

version="$(cargo metadata --locked --no-deps --format-version 1 | jq -r '.packages[] | select(.name == "tissue-inbox") | .version')"
[[ -n "$version" && "$version" != "null" ]] || fail "cannot read version from Cargo.toml"
tag="v${version}"

[[ -z "$(git status --porcelain)" ]] || fail "working tree is not clean"

git fetch --quiet origin main
[[ "$(git rev-parse HEAD)" == "$(git rev-parse origin/main)" ]] ||
	fail "HEAD is not origin/main. Push first."

if git rev-parse -q --verify "refs/tags/${tag}" >/dev/null; then
	fail "tag ${tag} exists. Bump the Cargo.toml version first."
fi

token="$(bash -c "$TISSUE_FORGE_TOKEN_CMD" | head -n1)"
[[ -n "$token" ]] || fail "no Forgejo token"

if curl -fsS -H "Authorization: token ${token}" \
	"${api}/repos/${TISSUE_FORGE_REPO}/releases/tags/${tag}" >/dev/null 2>&1; then
	fail "release ${tag} exists"
fi

if [[ -n "$crates_token_cmd" ]]; then
	crates_token="$(bash -c "$crates_token_cmd" | head -n1)"
	[[ -n "$crates_token" ]] || fail "no crates.io token"
	if curl -fsS -A "tissue-release" "https://crates.io/api/v1/crates/tissue-inbox/${version}" >/dev/null 2>&1; then
		fail "tissue-inbox ${version} exists on crates.io"
	fi
fi

if [[ -n "$github_repo" ]]; then
	gh auth status --hostname github.com >/dev/null 2>&1 ||
		fail "gh is not signed in to github.com"
	if gh release view "$tag" --repo "$github_repo" >/dev/null 2>&1; then
		fail "GitHub release ${tag} exists"
	fi
fi

if [[ -n "$github_repo" || -n "$crates_token_cmd" ]]; then
	# The public tree must not name the domain of the private forge or its
	# token command.
	status=0
	leaks="$(git grep -I -l -F -e "$forge_domain" -e "$TISSUE_FORGE_TOKEN_CMD" HEAD --)" || status=$?
	case "$status" in
	0) fail "these files name ${forge_domain} or the token command: ${leaks//HEAD:/}" ;;
	1) ;;
	*) fail "git grep failed with status ${status}" ;;
	esac
fi

# ── test and build ───────────────────────────────────────────────────────

printf 'release: testing %s\n' "$tag"
just check
just test

printf 'release: building %s\n' "$tag"
just build

built="$(./dist/tissue --version)"
[[ "$built" == "$version" ]] ||
	fail "binary reports ${built}, expected ${version}"

# ── publish on the forge ─────────────────────────────────────────────────

printf 'release: tagging %s\n' "$tag"
git tag -a "$tag" -m "tissue ${version}"
git push --quiet origin "$tag"

printf 'release: creating release %s\n' "$tag"
release_id="$(curl -fsS -X POST \
	-H "Authorization: token ${token}" \
	-H "Content-Type: application/json" \
	-d "$(printf '{"tag_name":"%s","name":"tissue %s","draft":false,"prerelease":false}' "$tag" "$version")" \
	"${api}/repos/${TISSUE_FORGE_REPO}/releases" | jq -r '.id')"
[[ -n "$release_id" && "$release_id" != "null" ]] || fail "release creation failed"

printf 'release: uploading asset\n'
curl -fsS -X POST \
	-H "Authorization: token ${token}" \
	-F "attachment=@dist/tissue" \
	"${api}/repos/${TISSUE_FORGE_REPO}/releases/${release_id}/assets?name=tissue" >/dev/null

printf 'release: published %s/%s/releases/download/%s/tissue\n' "$forge_web" "$TISSUE_FORGE_REPO" "$tag"

# ── publish on GitHub ────────────────────────────────────────────────────

if [[ -n "$github_repo" ]]; then
	printf 'release: publishing %s on GitHub\n' "$tag"
	github_url="https://github.com/${github_repo}.git"
	parent=()
	head="$(git ls-remote "$github_url" refs/heads/main | cut -f1)"
	if [[ -n "$head" ]]; then
		git fetch --quiet "$github_url" main
		parent=(-p "$head")
	fi
	previous="$(git describe --tags --abbrev=0 "${tag}^" 2>/dev/null || true)"
	notes="$(git log --no-merges --format='- %s' "${previous:+${previous}..}${tag}")"
	snapshot="$(GIT_AUTHOR_NAME="$TISSUE_GITHUB_NAME" GIT_AUTHOR_EMAIL="$TISSUE_GITHUB_EMAIL" \
		GIT_COMMITTER_NAME="$TISSUE_GITHUB_NAME" GIT_COMMITTER_EMAIL="$TISSUE_GITHUB_EMAIL" \
		git commit-tree "${tag}^{tree}" "${parent[@]}" -m "tissue ${version}")"
	git push --quiet "$github_url" "${snapshot}:refs/heads/main"
	gh release create "$tag" dist/tissue --repo "$github_repo" --target "$snapshot" \
		--title "tissue ${version}" --notes "$notes"
	printf 'release: published https://github.com/%s/releases/tag/%s\n' "$github_repo" "$tag"
fi

# ── publish on crates.io ─────────────────────────────────────────────────

if [[ -n "$crates_token_cmd" ]]; then
	printf 'release: publishing tissue-inbox %s on crates.io\n' "$version"
	CARGO_REGISTRY_TOKEN="$crates_token" cargo publish --locked --quiet
	printf 'release: published https://crates.io/crates/tissue-inbox/%s\n' "$version"
fi
