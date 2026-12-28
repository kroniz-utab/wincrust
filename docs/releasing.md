# Releasing wincrust

These steps are **not automated**: no CI job builds or publishes a wincrust release. A maintainer runs them. The example is 0.1.0.

Release `crustcomp` and `seedcrust` first: the last step installs both.

You need Linux `x86_64`, Docker, `cargo`, `python3` 3.11 or later, `openssl`, `zstd`, `gh` and a `crustcomp` 0.1.0.

## 1. Set the version (pull request to `development`)

```bash
git switch -c release-0.1.0 origin/development
sed -i '0,/^version = .*/s//version = "0.1.0"/' Cargo.toml plugin.toml
cargo update --workspace            # writes the version into Cargo.lock
cargo build --release --locked
scripts/package.sh                  # writes the version and digest into marketplace.toml
grep -rn '0\.1\.0-dev' Cargo.toml Cargo.lock plugin.toml marketplace.toml   # prints nothing
```

In `CHANGELOG.md`, rename `## [Unreleased]` to `## [0.1.0]` and add for operators: a node on a `0.1.x` nightly that sorts above this release, or a letter-suffix one such as `0.1.4b-nightly`, needs `--allow-downgrade` once and a restart:

```bash
crustcomp plugin upgrade wincrust@wincrust --allow-downgrade
crustcomp stop wincrust && crustcomp start wincrust
```

Run the checks in [CONTRIBUTING.md](../CONTRIBUTING.md) and the full `cargo test --locked` (see [README.md](../README.md)), then open the pull request.

## 2. Promote

Open a pull request from `development` to `nightly`, then one from `nightly` to `stable`. Merge both with a merge commit, not squash or rebase.

If the pre-release freeze rulesets (`phase0-freeze-stable`, `phase0-freeze-release-tags`) are still active, they refuse the `stable` merge and the tag. A maintainer disables them first.

## 3. Build from `stable`

```bash
git fetch origin
git switch --detach origin/stable
test -z "$(git status --porcelain)"           # a clean checkout
rm -rf dist
docker run --rm --user "$(id -u):$(id -g)" -e CARGO_HOME=/tmp/cargo \
  -v "$PWD":/src -w /src \
  rust:1-alpine sh -ec 'cargo build --release --locked --target x86_64-unknown-linux-musl
    cp "$(rustc --print sysroot)/share/doc/rust/COPYRIGHT-library.html" target/x86_64-unknown-linux-musl/release/'
scripts/package.sh \
  --archive-base-url https://github.com/kroniz-utab/wincrust/releases/download/v0.1.0 \
  --output dist/marketplace.toml \
  --target x86_64-unknown-linux-musl \
  --rust-copyright target/x86_64-unknown-linux-musl/release/COPYRIGHT-library.html \
  target/x86_64-unknown-linux-musl/release/wincrust
```

Set `CRUSTCOMP_BIN` if the `crustcomp` to pack with is not in `PATH`.

**Signing is optional.** To sign, add `--sign-key ~/wincrust-signing.pem` to `scripts/package.sh`; the last line then says `signed`, not `UNSIGNED`. Read [Menandatangani katalog](../README.md#menandatangani-katalog) first: after one signed release, every later one must be signed with the same key.

## 4. Check, tag and publish

```bash
tar --zstd -tf dist/wincrust-0.1.0.tar.zst     # LICENSE, NOTICE, THIRD-PARTY-LICENSES.txt, plugin.toml, wincrust
grep -E '^(version|archive|sha256)' dist/marketplace.toml
sha256sum dist/wincrust-0.1.0.tar.zst          # the same digest
git tag -a v0.1.0 -m "wincrust 0.1.0" origin/stable
git push origin v0.1.0
awk '/^## / { on = index($0, "## [0.1.0]") == 1; next } on' CHANGELOG.md > dist/notes.md
gh release create v0.1.0 --verify-tag --title "wincrust 0.1.0" --notes-file dist/notes.md \
  dist/wincrust-0.1.0.tar.zst dist/marketplace.toml
```

## 5. Verify from the release URL

In a new, temporary root, on a machine where no other node uses the default ports:

```bash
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
crustcomp stop --remove-shm
rm -rf "$CRUSTCOMP_ROOT"
unset CRUSTCOMP_ROOT
```
