#!/usr/bin/env bash
# Pack dist/wincrust-<version>.tar.zst and regenerate marketplace.toml.
# Usage: scripts/package.sh [BINARY]   (builds a release binary for this host when omitted)
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/.."

version=$(sed -n 's/^version = "\(.*\)"/\1/p' plugin.toml)
[[ "$version" == "$(sed -n '0,/^version/s/^version = "\(.*\)"/\1/p' Cargo.toml)" ]] || {
  echo "plugin.toml and Cargo.toml versions differ" >&2
  exit 1
}
archive="dist/wincrust-$version.tar.zst"

bin="${1:-${CARGO_TARGET_DIR:-target}/release/wincrust}"
[[ $# -gt 0 ]] || cargo build --release --locked
"${CRUSTCOMP_BIN:-crustcomp}" plugin pack . \
  --bin "$bin" --out "$archive"

cat > marketplace.toml <<EOF
[marketplace]
name = "wincrust"
description = "Live WIN telemetry receiver for seedcrust"

[[plugins]]
name = "wincrust"
archive = "$archive"
sha256 = "$(sha256sum "$archive" | cut -d' ' -f1)"
$(grep -E '^(version|description|crustcomp_api|ipc_proto|os|arch|dependencies) = ' plugin.toml)
EOF
