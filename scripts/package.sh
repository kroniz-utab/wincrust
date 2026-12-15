#!/usr/bin/env bash
# Pack dist/wincrust-<version>.tar.zst and regenerate dist/marketplace.toml.
# Usage: scripts/package.sh [BINARY]   (builds a release binary for this host when omitted)
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/.."

version=$(sed -n 's/^version = "\(.*\)"/\1/p' plugin.toml)
[[ "$version" == "$(sed -n '0,/^version/s/^version = "\(.*\)"/\1/p' Cargo.toml)" ]] || {
  echo "plugin.toml and Cargo.toml versions differ" >&2
  exit 1
}
dist="dist"
archive="$dist/wincrust-$version.tar.zst"

bin="${1:-${CARGO_TARGET_DIR:-target}/release/wincrust}"
[[ $# -gt 0 ]] || cargo build --release --locked
mkdir -p "$dist"
"${CRUSTCOMP_BIN:-crustcomp}" plugin pack . \
  --bin "$bin" --out "$archive"

# The catalog sits next to the archive it names, so `crustcomp marketplace add wincrust dist`
# always sees a matching pair. The repository root cannot be the Marketplace: a git checkout is
# read as a Git Marketplace, which clones only committed files, and dist/ is ignored.
cat > "$dist/marketplace.toml" <<EOF
[marketplace]
name = "wincrust"
description = "Live WIN telemetry receiver for seedcrust"

[[plugins]]
name = "wincrust"
archive = "$(basename "$archive")"
sha256 = "$(sha256sum "$archive" | cut -d' ' -f1)"
$(grep -E '^(version|description|crustcomp_api|ipc_proto|os|arch|dependencies) = ' plugin.toml)
EOF
