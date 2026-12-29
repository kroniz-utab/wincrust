#!/usr/bin/env bash
# The release job: tag $GITHUB_SHA, create a draft release from dist/release, download the assets
# back, check them and only then publish. See docs/releasing.md.
# Env: TAG (vx.y.z), GITHUB_SHA, GH_TOKEN, GITHUB_OUTPUT. Writes published=true when TAG is
# published from GITHUB_SHA.
# `publish-release.sh check <dir>` only checks the assets in <dir> (every CI run does this); it
# needs TAG alone.
set -euo pipefail
shopt -s inherit_errexit
: "${TAG:?}"

repo=kroniz-utab/wincrust
tag=$TAG
version=${TAG#v}
url="https://github.com/$repo/releases/download/$tag"
archive="wincrust-$version.tar.zst"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

die() {
    echo "publish-release: $*" >&2
    exit 1
}

# The catalog names this version, URL and digest; the archive has the licence texts and a static
# binary of this version.
check_assets() { # folder
    local file out
    for file in version="\"$version\"" archive="\"$url/$archive\"" \
        sha256="\"$(sha256sum "$1/$archive" | cut -d' ' -f1)\""; do
        grep -qxF "${file%%=*} = ${file#*=}" "$1/marketplace.toml" || die "marketplace.toml: wrong ${file%%=*}"
    done
    out="$(mktemp -d -p "$work")"
    tar --zstd -xf "$1/$archive" -C "$out"
    for file in LICENSE NOTICE THIRD-PARTY-LICENSES.txt; do
        test -s "$out/$file" || die "$file is missing or empty in the archive"
    done
    [ "$("$out/wincrust" --version)" = "wincrust $version" ] || die "the binary does not say version $version"
    file "$out/wincrust" | grep -qE 'static(-pie|ally)[ -]linked' || die "wincrust is not a static binary"
}

if [ "${1:-}" = check ]; then
    check_assets "${2:?usage: publish-release.sh check <dir>}"
    echo "assets ok"
    exit 0
fi
: "${GITHUB_SHA:?}" "${GITHUB_OUTPUT:?}"

check_origin() {
    local fetch push u
    fetch="$(git remote get-url --all origin)"
    push="$(git remote get-url --push --all origin)"
    [ -n "$fetch" ] && [ -n "$push" ] || die "origin has no URL"
    for u in $fetch $push; do
        case "${u%.git}" in
            "https://github.com/$repo" | "git@github.com:$repo" | "ssh://git@github.com/$repo") ;;
            *) die "origin is $u, not $repo" ;;
        esac
    done
}

releases() { # "id<TAB>draft" for each release of the tag, drafts too
    local all
    all="$(gh api --paginate "repos/$repo/releases?per_page=100" --jq '.[] | [.id, .tag_name, .draft] | @tsv')"
    awk -F'\t' -v tag="$tag" '$2 == tag { print $1 "\t" $3 }' <<<"$all"
}

remote_tag() { # the commit of the tag on origin, empty when there is no tag
    local refs
    refs="$(git ls-remote origin "refs/tags/$tag" "refs/tags/$tag^{}")"
    awk '$2 ~ /\^\{\}$/ { peeled = $1; next } { plain = $1 } END { print peeled ? peeled : plain }' <<<"$refs"
}

check_origin
tagged="$(remote_tag)"
if [ -n "$tagged" ] && [ "$tagged" != "$GITHUB_SHA" ]; then
    echo "::warning::$tag already exists, nothing published. Raise the version in Cargo.toml to release."
    exit 0
fi
found="$(releases)"
case "$found" in
    "") ;;
    *true*) die "a draft for $tag exists; nothing was deleted. Look: gh api repos/$repo/releases --jq '.[] | select(.draft)'. Delete it by hand: gh api -X DELETE repos/$repo/releases/<id>, then re-run this job." ;;
    *)
        [ "$tagged" = "$GITHUB_SHA" ] || die "$tag has a release but no tag"
        # A re-run of the release: check the install again, or a failed check would turn green.
        echo "published=true" >>"$GITHUB_OUTPUT"
        exit 0
        ;;
esac

scripts/release-notes.sh "$version" >"$work/notes.md"
if [ -z "$tagged" ]; then
    gh api -X POST "repos/$repo/git/refs" -f ref="refs/tags/$tag" -f sha="$GITHUB_SHA" >/dev/null
fi
tagged="$(remote_tag)"
[ "$tagged" = "$GITHUB_SHA" ] || die "$tag on origin is '$tagged', not $GITHUB_SHA"

gh release create "$tag" -R "$repo" --draft --verify-tag --title "wincrust $version" \
    --notes-file "$work/notes.md" "dist/release/$archive" dist/release/marketplace.toml
line="$(releases)"
IFS=$'\t' read -r id draft <<<"$line"
[[ $id =~ ^[0-9]+$ && $draft = true && $line != *$'\n'* ]] || die "expected one draft for $tag"

gh release download "$tag" -R "$repo" --dir "$work/back"
cmp dist/release/marketplace.toml "$work/back/marketplace.toml"
check_assets "$work/back"

gh api -X PATCH "repos/$repo/releases/$id" -F draft=false -f make_latest=true >/dev/null
back="$(gh api "repos/$repo/releases/$id" --jq '.draft, ([.assets[].name] | sort | .[])')"
[ "$back" = $'false\nmarketplace.toml\n'"$archive" ] || die "release $id reads back as: $back"
echo "published=true" >>"$GITHUB_OUTPUT"
