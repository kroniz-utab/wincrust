# Changelog

The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/).

## [Unreleased]

### Fixed

- `wincrust --version` (or `-V`) prints the version. It used to start the daemon.

### Changed

- The Plugin archive carries `LICENSE`, `NOTICE` and `THIRD-PARTY-LICENSES.txt`. `scripts/package.sh` needs a `crustcomp` whose `plugin pack` has these options.
- Added `NOTICE`, `PROVENANCE.md`, `CONTRIBUTING.md`, `SECURITY.md` and a licence check in CI.
