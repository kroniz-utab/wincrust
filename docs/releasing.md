# Releasing wincrust

Merging a pull request into `stable` publishes. The `ci` workflow of that push tests, builds the static binary, packs it and runs `scripts/publish-release.sh`: it creates the tag `v<version>` (the version in `Cargo.toml`) and a draft release, downloads the assets back, checks them and publishes. Then the `verify-release` job installs `seedcrust` and `wincrust` from their public URLs, starts them and requires both healthy. Pull requests and other branches run the same build, pack and asset checks without publishing.

Release `crustcomp` and `seedcrust` first: CI packs with `crustcomp` and tests against both.

## Steps

The example is 0.1.0.

1. Pull request to `development`: set the version in `Cargo.toml` and `plugin.toml`, run `cargo update --workspace`, run `scripts/package.sh` to update `marketplace.toml`, and write the `## [0.1.0]` entry in `CHANGELOG.md`. That entry is the text of the release, so write it for operators (`scripts/release-notes.sh` prints it).
2. Check that the tag is free: `git ls-remote origin refs/tags/v0.1.0` prints nothing.
3. Open a promotion pull request from `development` to `stable`. Wait for green CI and merge it with a **merge commit**, not squash or rebase. `nightly` is not part of the release path.
4. Watch the `release` and `verify-release` jobs of the push to `stable`.
5. Open a pull request in [crustcomp-plugins](https://github.com/kroniz-utab/crustcomp-plugins) that sets the new `version`, `archive` URL and `sha256` of `wincrust`. Copy the entry from the released `marketplace.toml`. Until it is merged, `crustcomp plugin install wincrust` does not give the new version.

The release has two assets: `marketplace.toml` and `wincrust-<version>.tar.zst`. The catalog is not signed.

## After a failure

The job is red. Nothing is deleted automatically.

- A passing fault (network, GitHub): re-run the failed jobs.
- A draft is left: it is not public. Look at it, delete it by hand, then re-run:

  ```bash
  gh api repos/kroniz-utab/wincrust/releases --jq '.[] | select(.draft)'
  gh api -X DELETE repos/kroniz-utab/wincrust/releases/<id>
  ```

- The release is published but a later check failed: re-run the failed jobs. `release` downloads and checks the published assets again and publishes nothing; `verify-release` installs them again. If the release itself is broken, release a higher version.
- The code needs a fix: open a new pull request and promote again. A tag `v*` cannot be moved or deleted, so if the tag already exists, raise the version. A push to `stable` with a version that is already tagged on another commit publishes nothing and leaves a warning.
