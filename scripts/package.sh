#!/usr/bin/env bash
# Pack dist/wincrust-<version>.tar.zst and regenerate marketplace.toml.
# Usage: scripts/package.sh [--archive-base-url <url>] [--output <path>] [--dist-dir <dir>] [--skip-build] [BINARY]
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/.."

ARCHIVE_BASE_URL="${WINCRUST_ARCHIVE_BASE_URL:-}"
OUT_MANIFEST="marketplace.toml"
DIST_DIR="dist"
SKIP_BUILD=0
bin=""

while [[ $# -gt 0 ]]; do
  case "$1" in
    --archive-base-url)
      ARCHIVE_BASE_URL="${2:?missing URL for --archive-base-url}"
      shift 2
      ;;
    --archive-base-url=*)
      ARCHIVE_BASE_URL="${1#*=}"
      shift
      ;;
    --output)
      OUT_MANIFEST="${2:?missing path for --output}"
      shift 2
      ;;
    --output=*)
      OUT_MANIFEST="${1#*=}"
      shift
      ;;
    --dist-dir)
      DIST_DIR="${2:?missing dir for --dist-dir}"
      shift 2
      ;;
    --dist-dir=*)
      DIST_DIR="${1#*=}"
      shift
      ;;
    --skip-build)
      SKIP_BUILD=1
      shift
      ;;
    -h|--help)
      echo "Usage: $0 [--archive-base-url <url>] [--output <path>] [--dist-dir <dir>] [--skip-build] [BINARY]"
      exit 0
      ;;
    -*)
      echo "unknown argument: $1" >&2
      exit 1
      ;;
    *)
      bin="$1"
      shift
      ;;
  esac
done

if [[ -n "$ARCHIVE_BASE_URL" ]]; then
  while [[ "$ARCHIVE_BASE_URL" == */ ]]; do
    ARCHIVE_BASE_URL="${ARCHIVE_BASE_URL%/}"
  done
  if [[ ! "$ARCHIVE_BASE_URL" =~ ^https?://[^/]+ ]]; then
    echo "invalid --archive-base-url '$ARCHIVE_BASE_URL': expected http:// or https:// base URL" >&2
    exit 1
  fi
fi

version=$(sed -n 's/^version = "\(.*\)"/\1/p' plugin.toml)
[[ "$version" == "$(sed -n '0,/^version/s/^version = "\(.*\)"/\1/p' Cargo.toml)" ]] || {
  echo "plugin.toml and Cargo.toml versions differ" >&2
  exit 1
}

archive_name="wincrust-$version.tar.zst"
archive="$DIST_DIR/$archive_name"
if [[ -n "$ARCHIVE_BASE_URL" ]]; then
  archive_ref="$ARCHIVE_BASE_URL/$archive_name"
else
  archive_ref="dist/$archive_name"
fi

if [[ -z "$bin" ]]; then
  bin="${CARGO_TARGET_DIR:-target}/release/wincrust"
  [[ "$SKIP_BUILD" -eq 1 ]] || cargo build --release --locked
fi
mkdir -p "$DIST_DIR" "$(dirname "$OUT_MANIFEST")"
"${CRUSTCOMP_BIN:-crustcomp}" plugin pack . \
  --bin "$bin" --out "$archive"

# The catalog names the archive it was packed with: a relative dist/ path for a local
# Marketplace, or an absolute release URL with --archive-base-url. A git checkout cannot
# be the Marketplace: it is read as a Git Marketplace, clones only committed files, and
# dist/ is ignored.
cat > "$OUT_MANIFEST" <<EOF
[marketplace]
name = "wincrust"
description = "Live WIN telemetry receiver for seedcrust"

[[plugins]]
name = "wincrust"
archive = "$archive_ref"
sha256 = "$(sha256sum "$archive" | cut -d' ' -f1)"
$(grep -E '^(version|description|crustcomp_api|ipc_proto|os|arch|dependencies) = ' plugin.toml)
EOF

# Read the catalog back the way crustcomp does, and check it against the archive on disk.
python3 - "$OUT_MANIFEST" "$archive" "$archive_ref" <<'PY'
import hashlib, sys, tomllib

manifest_path, archive_path, archive_ref = sys.argv[1:4]
with open(manifest_path, "rb") as f:
    catalog = tomllib.load(f)
with open("plugin.toml", "rb") as f:
    plugin = tomllib.load(f)

assert catalog["marketplace"]["name"] == "wincrust"
entry, = catalog["plugins"]
assert entry["name"] == plugin["name"]
for key in ("version", "crustcomp_api", "ipc_proto", "os", "arch", "dependencies"):
    assert entry[key] == plugin[key], f"{key} mismatch: {entry[key]} != {plugin[key]}"
assert entry["archive"] == archive_ref, f"archive mismatch: {entry['archive']} != {archive_ref}"
with open(archive_path, "rb") as f:
    digest = hashlib.sha256(f.read()).hexdigest()
assert entry["sha256"] == digest, f"sha256 mismatch: {entry['sha256']} != {digest}"
PY

echo "Updated $OUT_MANIFEST"
