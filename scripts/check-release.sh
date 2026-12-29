#!/usr/bin/env bash
# Install seedcrust and wincrust from their published Marketplaces into a temporary root, start
# them and require both healthy. Uses the default ports, so run it where no node is running.
# Usage: scripts/check-release.sh <crustcomp> <version>
# SEEDCRUST_MARKETPLACE and WINCRUST_MARKETPLACE override the sources.
set -euo pipefail
crustcomp="${1:?usage: check-release.sh <crustcomp> <version>}"
version="${2:?usage: check-release.sh <crustcomp> <version>}"
base=https://github.com/kroniz-utab
CRUSTCOMP_ROOT="$(mktemp -d)"
export CRUSTCOMP_ROOT
trap '"$crustcomp" stop || true; rm -rf "$CRUSTCOMP_ROOT"' EXIT

"$crustcomp" init
"$crustcomp" marketplace add seedcrust "${SEEDCRUST_MARKETPLACE:-$base/seedcrust/releases/latest/download}"
"$crustcomp" marketplace add wincrust "${WINCRUST_MARKETPLACE:-$base/wincrust/releases/latest/download}"
"$crustcomp" plugin install seedcrust@seedcrust
"$crustcomp" plugin install wincrust@wincrust
installed="$("$CRUSTCOMP_ROOT/plugins/wincrust/wincrust" --version)"
[ "$installed" = "wincrust $version" ] || { echo "installed '$installed', not wincrust $version" >&2; exit 1; }
"$crustcomp" enable seedcrust wincrust
"$crustcomp" start seedcrust wincrust

for _ in $(seq 30); do
    sleep 1
    status="$("$crustcomp" status)"
    if grep -qE '^seedcrust .*healthy=true' <<<"$status" && grep -qE '^wincrust .*healthy=true' <<<"$status"; then
        echo "$status"
        exit 0
    fi
done
echo "not healthy after 30 s:" >&2
echo "$status" >&2
"$crustcomp" logs wincrust >&2 || true
exit 1
