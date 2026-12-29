# Releasing wincrust

These steps are **not automated**: no CI job builds or publishes a wincrust release. A maintainer runs them. The example is 0.1.0.

Run each block of steps 1 and 4 as one bash script, not line by line in your shell: it starts with `set -euo pipefail`, so the first failed command ends it.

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

In a clean checkout whose `origin` is `kroniz-utab/wincrust`, with the number of the `stable` pull request and the version:

```bash
scripts/release.sh 42 0.1.0
```

The script:

1. Changes nothing until `origin` is right, both rulesets (`phase0-freeze-stable`, `phase0-freeze-release-tags`) are `active`, no release or draft exists for the tag and the checks of the pull request are green.
2. Merges the pull request and waits for green CI of exactly the merge commit.
3. Builds and packs that commit, tags it, pushes the tag and reads it back.
4. Creates a draft release, downloads and checks the assets, publishes it and reads it back.

It disables a ruleset only for the merge and for the tag push, and **restores both when it ends, also after a failure**. If it prints `NOT RESTORED`, run the command it shows. After an interruption that gave it no chance to run (power loss, `kill -9`), check them yourself:

```bash
gh api repos/kroniz-utab/wincrust/rulesets --jq '.[] | .name + " " + .enforcement'
```

After a failure, fix the cause and run the same command again: a merged pull request and a tag on the right commit are accepted. A leftover draft stops the script, which tells you how to look at it and delete it. A fix in the code needs a new pull request and promotion; a tag that is already on GitHub then has to be removed by hand first, so decide that with care.

`git switch` leaves the checkout on the released commit. Set `CRUSTCOMP_BIN` if the `crustcomp` to pack with is not in `PATH`.

**Signing is optional.** To sign, set `WINCRUST_SIGNING_KEY=$HOME/wincrust-signing.pem` for the script; `scripts/package.sh` then says `signed`, not `UNSIGNED`. Read [Menandatangani katalog](../README.md#menandatangani-katalog) first: after one signed release, every later one must be signed with the same key.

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
