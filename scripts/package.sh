#!/usr/bin/env bash
# Pack dist/wincrust-<version>.tar.zst and regenerate marketplace.toml.
# Usage: scripts/package.sh [--sign-key <ed25519-private-key.pem>] [--archive-base-url <url>] [--output <path>] [--dist-dir <dir>] [--skip-build] [BINARY]
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/.."

SIGN_KEY="${WINCRUST_SIGNING_KEY:-}"
ARCHIVE_BASE_URL="${WINCRUST_ARCHIVE_BASE_URL:-}"
OUT_MANIFEST="marketplace.toml"
DIST_DIR="dist"
SKIP_BUILD=0
bin=""

while [[ $# -gt 0 ]]; do
  case "$1" in
    --sign-key)
      SIGN_KEY="${2:?missing path for --sign-key}"
      shift 2
      ;;
    --sign-key=*)
      SIGN_KEY="${1#*=}"
      : "${SIGN_KEY:?missing path for --sign-key}"
      shift
      ;;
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
      echo "Usage: $0 [--sign-key <ed25519-private-key.pem>] [--archive-base-url <url>] [--output <path>] [--dist-dir <dir>] [--skip-build] [BINARY]"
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

# Check the key before anything is written. Errors do not repeat the value: it could be the key
# itself, pasted by mistake. The catalog carries the raw 32-byte public
# key: what follows the fixed Ed25519 DER prefix.
public_key=""
public_key_line=""
if [[ -n "$SIGN_KEY" ]]; then
  der=$(openssl pkey -in "$SIGN_KEY" -pubout -outform DER 2>/dev/null | od -An -tx1 -v | tr -d ' \n') || {
    echo "cannot read the signing key; pass the path of a PEM file" >&2
    exit 1
  }
  [[ "$der" == 302a300506032b6570032100* ]] || {
    echo "the signing key is not an Ed25519 private key" >&2
    exit 1
  }
  public_key="${der:24}"
  public_key_line=$'\n'"public_key = \"$public_key\""
fi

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

# The texts of what is linked into the binary, including the Rust standard library. A static
# binary is the musl build, which links musl too.
third_party="$DIST_DIR/THIRD-PARTY-LICENSES.txt"
target="$(rustc -vV | sed -n 's/^host: //p')"
runtime_notices=("$(rustc --print sysroot)/share/doc/rust/COPYRIGHT-library.html")
# ldd exits with 1 for some static binaries, so keep its status out of the test.
if [[ "$(ldd "$bin" 2>&1 || true)" =~ statically\ linked|not\ a\ dynamic\ executable ]]; then
  target=x86_64-unknown-linux-musl
  runtime_notices+=(scripts/licenses/musl-COPYRIGHT)
fi
cargo metadata --locked --format-version 1 --filter-platform "$target" > "$DIST_DIR/metadata.json"
python3 -I scripts/third-party-licenses.py --title "Third-party software in the wincrust binary" \
  "$DIST_DIR/metadata.json" "$third_party" "${runtime_notices[@]}"
rm "$DIST_DIR/metadata.json"

"${CRUSTCOMP_BIN:-crustcomp}" plugin pack . \
  --bin "$bin" --out "$archive" \
  --license LICENSE --notice NOTICE --third-party-licenses "$third_party"
for file in LICENSE NOTICE THIRD-PARTY-LICENSES.txt; do
  if ! tar --zstd -xOf "$archive" "$file" | grep '[^[:space:]]' >/dev/null; then
    echo "$archive: $file is missing or empty" >&2
    exit 1
  fi
done

signature_line=""
if [[ -n "$SIGN_KEY" ]]; then
  signature=$(openssl pkeyutl -sign -rawin -inkey "$SIGN_KEY" -in "$archive" | od -An -tx1 -v | tr -d ' \n')
  signature_line=$'\n'"signature = \"$signature\""
fi

# The catalog names the archive it was packed with: a relative dist/ path for a local
# Marketplace, or an absolute release URL with --archive-base-url. A git checkout cannot
# be the Marketplace: it is read as a Git Marketplace, clones only committed files, and
# dist/ is ignored.
new_manifest="$DIST_DIR/marketplace.toml.new"
cat > "$new_manifest" <<EOF
[marketplace]
name = "wincrust"
description = "Live WIN telemetry receiver for seedcrust"$public_key_line

[[plugins]]
name = "wincrust"
archive = "$archive_ref"
sha256 = "$(sha256sum "$archive" | cut -d' ' -f1)"$signature_line
$(grep -E '^(version|description|crustcomp_api|ipc_proto|os|arch|dependencies) = ' plugin.toml)
EOF

# Read the catalog back the way crustcomp does, and check it against the archive on disk
# before it replaces the old one.
python3 - "$new_manifest" "$archive" "$archive_ref" "$public_key" <<'PY'
import hashlib, subprocess, sys, tempfile, tomllib

manifest_path, archive_path, archive_ref, public_key = sys.argv[1:5]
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
assert catalog["marketplace"].get("public_key", "") == public_key, "public_key mismatch"
if public_key:
    with tempfile.NamedTemporaryFile() as pub, tempfile.NamedTemporaryFile() as sig:
        pub.write(bytes.fromhex("302a300506032b6570032100" + public_key))
        sig.write(bytes.fromhex(entry["signature"]))
        pub.flush()
        sig.flush()
        subprocess.run(
            ["openssl", "pkeyutl", "-verify", "-pubin", "-keyform", "DER", "-inkey", pub.name,
             "-rawin", "-in", archive_path, "-sigfile", sig.name],
            check=True, capture_output=True,
        )
else:
    assert "signature" not in entry, "signature in an unsigned catalog"
PY
mv "$new_manifest" "$OUT_MANIFEST"

echo "Updated $OUT_MANIFEST ($([[ -n "$SIGN_KEY" ]] && echo signed || echo UNSIGNED))"
