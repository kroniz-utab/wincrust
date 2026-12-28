#!/usr/bin/env bash
# Pack dist/wincrust-<version>.tar.zst and regenerate marketplace.toml.
# Usage: scripts/package.sh [--sign-key <ed25519-private-key.pem>] [--archive-base-url <url>] [--output <path>] [--dist-dir <dir>] [--skip-build] [--target <triple> --rust-copyright <file>] [BINARY]
# A BINARY or --skip-build needs --target and --rust-copyright: those of the build that made it.
# Whoever packs a prebuilt binary is responsible for passing the file of the same build.
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/.."

SIGN_KEY="${WINCRUST_SIGNING_KEY:-}"
ARCHIVE_BASE_URL="${WINCRUST_ARCHIVE_BASE_URL:-}"
OUT_MANIFEST="marketplace.toml"
DIST_DIR="dist"
SKIP_BUILD=0
TARGET=""
RUST_COPYRIGHT=""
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
    --target)
      TARGET="${2:?missing triple for --target}"
      shift 2
      ;;
    --target=*)
      TARGET="${1#*=}"
      shift
      ;;
    --rust-copyright)
      RUST_COPYRIGHT="${2:?missing path for --rust-copyright}"
      shift 2
      ;;
    --rust-copyright=*)
      RUST_COPYRIGHT="${1#*=}"
      shift
      ;;
    -h|--help)
      echo "Usage: $0 [--sign-key <ed25519-private-key.pem>] [--archive-base-url <url>] [--output <path>] [--dist-dir <dir>] [--skip-build] [--target <triple> --rust-copyright <file>] [BINARY]"
      echo "Whoever packs a prebuilt binary is responsible for passing the file of the same build."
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

# Refuses a binary that is not what $2 says, so that the notices match what was linked. Reads the
# ELF program headers: the loader path, or for a static binary the ABI note that only glibc leaves.
check_target() {
  python3 -I - "$1" "$2" <<'PY'
import struct, sys

path, target = sys.argv[1:]
with open(path, "rb") as f:
    data = f.read()
if data[:6] != b"\x7fELF\x02\x01":
    sys.exit(f"{path}: not a 64-bit little-endian ELF file, so its target cannot be determined")
arch = {62: "x86_64", 183: "aarch64"}.get(struct.unpack_from("<H", data, 18)[0])
headers = struct.unpack_from("<Q", data, 32)[0]
size, count = struct.unpack_from("<HH", data, 54)
loader, glibc_note = b"", False
for i in range(count):
    kind, _, offset = struct.unpack_from("<IIQ", data, headers + i * size)
    length = struct.unpack_from("<Q", data, headers + i * size + 32)[0]
    segment = data[offset:offset + length]
    if kind == 3:  # PT_INTERP
        loader = segment
    elif kind == 4:  # PT_NOTE: NT_GNU_ABI_TAG
        glibc_note |= struct.pack("<III4s", 4, 16, 1, b"GNU\0") in segment
if loader:
    libc = "musl" if b"ld-musl" in loader else "gnu"
else:
    libc = "gnu" if glibc_note else "musl"
if arch is None or not (target.startswith(f"{arch}-") and target.endswith(f"-linux-{libc}")):
    sys.exit(f"{path}: this is a {arch} {libc} binary, not a {target} one")
PY
}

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

# The notices must be those of the build that made the binary. Only a build made here tells them.
if [[ -n "$bin" || "$SKIP_BUILD" -eq 1 ]]; then
  [[ -n "$TARGET" && -n "$RUST_COPYRIGHT" ]] || {
    echo "this binary was built elsewhere: pass --target <triple> and --rust-copyright <COPYRIGHT-library.html> of that build" >&2
    exit 1
  }
else
  [[ -z "$TARGET$RUST_COPYRIGHT" ]] || {
    echo "--target and --rust-copyright are only for a prebuilt binary" >&2
    exit 1
  }
  TARGET="$(rustc -vV | sed -n 's/^host: //p')"
  RUST_COPYRIGHT="$(rustc --print sysroot)/share/doc/rust/COPYRIGHT-library.html"
fi
[[ -f "$RUST_COPYRIGHT" ]] || {
  echo "no such file: $RUST_COPYRIGHT" >&2
  exit 1
}
# The real document is over a megabyte.
if ! grep -qF '<title>Copyright notices for The Rust Standard Library</title>' "$RUST_COPYRIGHT" ||
  (($(stat -c%s "$RUST_COPYRIGHT") < 100000)); then
  echo "$RUST_COPYRIGHT is not the Rust standard library copyright document (COPYRIGHT-library.html)" >&2
  exit 1
fi
runtime_notices=("$RUST_COPYRIGHT")
if [[ "$TARGET" == *-musl* ]]; then
  runtime_notices+=(scripts/licenses/musl-COPYRIGHT)
fi
if [[ -z "$bin" ]]; then
  bin="${CARGO_TARGET_DIR:-target}/release/wincrust"
  [[ "$SKIP_BUILD" -eq 1 ]] || cargo build --release --locked
fi
mkdir -p "$DIST_DIR" "$(dirname "$OUT_MANIFEST")"

# The texts of what is linked into the binary, including the Rust standard library and, for a
# musl build, musl.
check_target "$bin" "$TARGET"
third_party="$DIST_DIR/THIRD-PARTY-LICENSES.txt"
cargo metadata --locked --format-version 1 --filter-platform "$TARGET" > "$DIST_DIR/metadata.json"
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
