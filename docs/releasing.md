# Releasing wincrust

These steps are **not automated**: no CI job builds or publishes a wincrust release. A maintainer runs them. The example is 0.1.0.

Run each block as one bash script, not line by line in your shell: it starts with `set -euo pipefail`, so the first failed command ends it.

Release `crustcomp` and `seedcrust` first: the last step installs both.

You need Linux `x86_64`, Docker, `cargo`, `python3` 3.11 or later, `openssl`, `zstd`, `gh` with admin rights on the repository and a `crustcomp` 0.1.0.

## 1. Set the version (pull request to `development`)

```bash
set -euo pipefail
git switch -c release-0.1.0 origin/development
sed -i '0,/^version = .*/s//version = "0.1.0"/' Cargo.toml plugin.toml
cargo update --workspace            # writes the version into Cargo.lock
cargo build --release --locked
scripts/package.sh                  # writes the version and digest into marketplace.toml
if grep -rn '0\.1\.0-dev' Cargo.toml Cargo.lock plugin.toml marketplace.toml; then
  echo "old version left" >&2; exit 1
fi
```

In `CHANGELOG.md`, rename `## [Unreleased]` to `## [0.1.0]` and add for operators: a node on a `0.1.x` nightly that sorts above this release, or a letter-suffix one such as `0.1.4b-nightly`, needs `--allow-downgrade` once and a restart:

```bash
crustcomp plugin upgrade wincrust@wincrust --allow-downgrade
crustcomp stop wincrust && crustcomp start wincrust
```

Run the checks in [CONTRIBUTING.md](../CONTRIBUTING.md) and the full `cargo test --locked` (see [README.md](../README.md)), then open the pull request.

## 2. Promote to `nightly`

Open a pull request from `development` to `nightly` and merge it with a **merge commit**, not squash or rebase. Then open one from `nightly` to `stable`, wait for its CI and do **not** merge it by hand: step 3 does.

## 3. Merge, build, tag and publish

Save this block outside the checkout as `release.sh` and run it in the checkout with the number of the `stable` pull request: `bash ~/release.sh 42`.

It locks one commit, the `stable` merge commit, and does everything for exactly that commit. The rulesets `phase0-freeze-stable` and `phase0-freeze-release-tags` must be disabled for the merge and for the tag. The script disables each only for that step and **restores both, also when something fails**.

```bash
set -euo pipefail
version=0.1.0
tag="v$version"
repo=kroniz-utab/wincrust
pr="$1"

ruleset() { # name active|disabled
  local id
  id="$(gh api "repos/$repo/rulesets" --jq ".[] | select(.name == \"$1\") | .id")"
  gh api -X PUT "repos/$repo/rulesets/$id" -f enforcement="$2" --jq '.name + " " + .enforcement'
}
restore() {
  local failed=0
  ruleset phase0-freeze-stable active || failed=1
  ruleset phase0-freeze-release-tags active || failed=1
  [ "$failed" = 0 ] || echo "RESTORE THE RULESETS BY HAND: https://github.com/$repo/rules" >&2
}
check="$(mktemp -d)"
trap 'restore; rm -rf "$check"' EXIT

test -z "$(git status --porcelain)"           # a clean checkout

# Merge, unless an earlier run of this script did.
if [ "$(gh pr view "$pr" -R "$repo" --json state --jq .state)" != MERGED ]; then
  ruleset phase0-freeze-stable disabled
  gh pr merge "$pr" -R "$repo" --merge
  ruleset phase0-freeze-stable active
fi
sha="$(gh pr view "$pr" -R "$repo" --json mergeCommit --jq .mergeCommit.oid)"
git fetch origin stable
git merge-base --is-ancestor "$sha" origin/stable

# CI must be green for exactly this commit.
run=""
for _ in $(seq 60); do
  run="$(gh run list -R "$repo" --workflow ci --branch stable --event push --commit "$sha" \
    --json databaseId --jq '.[0].databaseId // ""')"
  [ -z "$run" ] || break
  sleep 5
done
test -n "$run"
gh run watch "$run" -R "$repo" --exit-status

git switch --detach "$sha"
rm -rf dist
docker run --rm --user "$(id -u):$(id -g)" -e CARGO_HOME=/tmp/cargo \
  -v "$PWD":/src -w /src \
  rust:1-alpine sh -ec 'cargo build --release --locked --target x86_64-unknown-linux-musl
    cp "$(rustc --print sysroot)/share/doc/rust/COPYRIGHT-library.html" target/x86_64-unknown-linux-musl/release/'
scripts/package.sh \
  --archive-base-url "https://github.com/$repo/releases/download/$tag" \
  --output dist/marketplace.toml \
  --target x86_64-unknown-linux-musl \
  --rust-copyright target/x86_64-unknown-linux-musl/release/COPYRIGHT-library.html \
  target/x86_64-unknown-linux-musl/release/wincrust
awk -v head="## [$version]" '/^## / { on = index($0, head) == 1; next } on' CHANGELOG.md > dist/notes.md
grep -q '^- ' dist/notes.md

# The tag, on the locked commit, read back from GitHub.
remote_tag() { git ls-remote origin "refs/tags/$tag^{}" | cut -f 1; }
if [ -z "$(remote_tag)" ]; then
  git tag -f -a "$tag" -m "wincrust $version" "$sha"
  ruleset phase0-freeze-release-tags disabled
  git push origin "refs/tags/$tag"
  ruleset phase0-freeze-release-tags active
fi
[ "$(remote_tag)" = "$sha" ]

# A draft first. A published release is never touched; a draft of a failed run is replaced.
draft="$(gh release view "$tag" -R "$repo" --json isDraft --jq .isDraft 2>/dev/null || true)"
if [ "$draft" = false ]; then echo "$tag is already published" >&2; exit 1; fi
if [ "$draft" = true ]; then gh release delete "$tag" -R "$repo" --yes; fi
gh release create "$tag" -R "$repo" --draft --verify-tag --title "wincrust $version" \
  --notes-file dist/notes.md "dist/wincrust-$version.tar.zst" dist/marketplace.toml

# Check what GitHub holds, then publish.
gh release download "$tag" -R "$repo" --dir "$check"
cmp dist/marketplace.toml "$check/marketplace.toml"
[ "$(sed -n 's/^sha256 = "\(.*\)"$/\1/p' "$check/marketplace.toml")" = \
  "$(sha256sum "$check/wincrust-$version.tar.zst" | cut -d' ' -f1)" ]
tar --zstd -xf "$check/wincrust-$version.tar.zst" -C "$check"
for file in LICENSE NOTICE THIRD-PARTY-LICENSES.txt; do test -s "$check/$file"; done
[ "$("$check/wincrust" --version)" = "wincrust $version" ]
gh release edit "$tag" -R "$repo" --draft=false
echo "published $tag from $sha"
```

Set `CRUSTCOMP_BIN` if the `crustcomp` to pack with is not in `PATH`.

If it fails, a draft may be left, which only maintainers see. Fix the cause and run the script again with the same number. A fix in the code needs a new pull request and promotion; a tag that is already on GitHub then has to be removed by hand first, so decide that with care. After any failure check the rulesets:

```bash
gh api repos/kroniz-utab/wincrust/rulesets --jq '.[] | .name + " " + .enforcement'
```

**Signing is optional.** To sign, run the script with `WINCRUST_SIGNING_KEY=$HOME/wincrust-signing.pem`; `scripts/package.sh` then says `signed`, not `UNSIGNED`. Read [Menandatangani katalog](../README.md#menandatangani-katalog) first: after one signed release, every later one must be signed with the same key.

## 4. Verify from the release URL

In a new, temporary root, on a machine where no other node uses the default ports:

```bash
set -euo pipefail
export CRUSTCOMP_ROOT="$(mktemp -d)"
crustcomp init
crustcomp marketplace add seedcrust https://github.com/kroniz-utab/seedcrust/releases/download/v0.1.0
crustcomp plugin install seedcrust@seedcrust
crustcomp marketplace add wincrust https://github.com/kroniz-utab/wincrust/releases/download/v0.1.0
crustcomp plugin install wincrust@wincrust
crustcomp enable seedcrust wincrust
crustcomp start seedcrust wincrust
crustcomp status                                # both running and healthy
"$CRUSTCOMP_ROOT/plugins/wincrust/wincrust" --version
crustcomp stop
rm -rf "$CRUSTCOMP_ROOT"
unset CRUSTCOMP_ROOT
```

If a command fails, stop the node with `crustcomp stop` while `CRUSTCOMP_ROOT` still names the temporary root. Its shared memory directory in `/dev/shm` stays until the next reboot.
