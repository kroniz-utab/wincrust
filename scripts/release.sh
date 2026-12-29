#!/usr/bin/env bash
# Release wincrust: merge the stable pull request, build its commit, tag it, publish the assets.
# Usage: scripts/release.sh <pr-number> <version>. See docs/releasing.md.
# Env: CRUSTCOMP_BIN, WINCRUST_SIGNING_KEY (both read by scripts/package.sh).
set -euo pipefail
shopt -s inherit_errexit

repo=kroniz-utab/wincrust

die() {
    echo "release: $*" >&2
    exit 1
}

check_origin() {
    local fetch push url
    fetch="$(git remote get-url --all origin)"
    push="$(git remote get-url --push --all origin)"
    [ -n "$fetch" ] && [ -n "$push" ] || die "origin has no URL"
    for url in $fetch $push; do
        case "${url%.git}" in
            "https://github.com/$repo" | "git@github.com:$repo" | "ssh://git@github.com/$repo") ;;
            *) die "origin is $url, not $repo" ;;
        esac
    done
}

ruleset_id() { # name, looked up in $rulesets
    local id
    id="$(awk -F'\t' -v name="$1" '$1 == name { print $2 }' <<<"$rulesets")"
    [[ $id =~ ^[0-9]+$ ]] || die "no ruleset $1"
    echo "$id"
}
enforce() { gh api -X PUT "repos/$repo/rulesets/$1" -f enforcement="$2" >/dev/null; }
enforcement() { gh api "repos/$repo/rulesets/$1" --jq .enforcement; }

# Runs on every exit once both rulesets were seen active.
restore() {
    local code=$? id now failed=0
    trap '' INT TERM
    set +e
    for id in "$stable_id" "$tag_id"; do
        enforce "$id" active
        now="$(enforcement "$id")"
        if [ "$now" != active ]; then
            echo "release: ruleset $id is NOT RESTORED. Run: gh api -X PUT repos/$repo/rulesets/$id -f enforcement=active" >&2
            failed=1
        fi
    done
    rm -rf "$check"
    if [ "$code" = 0 ]; then code=$failed; fi
    exit "$code"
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

pr_field() { gh pr view "$pr" -R "$repo" --json "$1" --jq "$2"; }

check_version() { # commit
    local manifest
    manifest="$(git show "$1:plugin.toml")"
    grep -qxF "version = \"$version\"" <<<"$manifest" || die "plugin.toml of $1 is not at $version"
}

wait_ci() { # commit: its push run on stable must end green
    local run="" state i
    for ((i = 0; i < 360; i++)); do
        if [ -z "$run" ]; then
            run="$(gh run list -R "$repo" --workflow ci --branch stable --event push --commit "$1" \
                --json databaseId --jq '.[0].databaseId // ""')"
        else
            state="$(gh run view "$run" -R "$repo" --json status,conclusion --jq '.status + " " + .conclusion')"
            case "$state" in
                "completed success") return ;;
                completed*) die "CI of $1 is not green" ;;
            esac
        fi
        sleep 10
    done
    die "gave up waiting for CI of $1"
}

main() {
    [ $# = 2 ] || die "usage: scripts/release.sh <pr-number> <version>"
    pr=$1 version=$2 tag="v$2"
    local archive="wincrust-$2.tar.zst" state base head sha found tagged dirty line id draft back file

    # Nothing is changed until all of this holds.
    check_origin
    rulesets="$(gh api "repos/$repo/rulesets" --jq '.[] | [.name, .id] | @tsv')"
    stable_id="$(ruleset_id phase0-freeze-stable)"
    tag_id="$(ruleset_id phase0-freeze-release-tags)"
    for id in "$stable_id" "$tag_id"; do
        state="$(enforcement "$id")"
        [ "$state" = active ] || die "ruleset $id is '$state', not active"
    done
    dirty="$(git status --porcelain)"
    [ -z "$dirty" ] || die "the checkout is not clean"
    found="$(releases)"
    case "$found" in
        "") ;;
        *true*) die "a draft for $tag exists. Look: gh api repos/$repo/releases --jq '.[] | select(.draft)'. Delete it by hand: gh api -X DELETE repos/$repo/releases/<id>" ;;
        *) die "$tag is already published" ;;
    esac
    tagged="$(remote_tag)"
    state="$(pr_field state .state)"
    base="$(pr_field baseRefName .baseRefName)"
    [ "$base" = stable ] || die "pull request $pr does not target stable"
    git fetch origin
    case "$state" in
        OPEN)
            [ -z "$tagged" ] || die "$tag already exists on $tagged"
            head="$(pr_field headRefOid .headRefOid)"
            check_version "$head"
            gh pr checks "$pr" -R "$repo"
            ;;
        MERGED)
            sha="$(pr_field mergeCommit .mergeCommit.oid)"
            check_version "$sha"
            wait_ci "$sha"
            [ -z "$tagged" ] || [ "$tagged" = "$sha" ] || die "$tag is on $tagged, not on $sha"
            ;;
        *) die "pull request $pr is $state" ;;
    esac

    check="$(mktemp -d)"
    trap restore EXIT
    trap 'exit 130' INT
    trap 'exit 143' TERM

    if [ "$state" = OPEN ]; then
        enforce "$stable_id" disabled
        gh pr merge "$pr" -R "$repo" --merge --match-head-commit "$head"
        enforce "$stable_id" active
        sha="$(pr_field mergeCommit .mergeCommit.oid)"
        git fetch origin
        wait_ci "$sha"
    fi
    [[ $sha =~ ^[0-9a-f]{40}$ ]] || die "no merge commit"
    git merge-base --is-ancestor "$sha" origin/stable

    git switch --detach "$sha"
    rm -rf dist
    docker run --rm --user "$(id -u):$(id -g)" -e CARGO_HOME=/tmp/cargo -v "$PWD":/src -w /src \
        rust:1-alpine sh -ec 'cargo build --release --locked --target x86_64-unknown-linux-musl
            cp "$(rustc --print sysroot)/share/doc/rust/COPYRIGHT-library.html" target/x86_64-unknown-linux-musl/release/'
    scripts/package.sh \
        --archive-base-url "https://github.com/$repo/releases/download/$tag" \
        --output dist/marketplace.toml \
        --target x86_64-unknown-linux-musl \
        --rust-copyright target/x86_64-unknown-linux-musl/release/COPYRIGHT-library.html \
        target/x86_64-unknown-linux-musl/release/wincrust
    awk -v head="## [$version]" '/^## / { on = index($0, head) == 1; next } on' CHANGELOG.md >dist/notes.md
    grep -q '^- ' dist/notes.md || die "CHANGELOG.md has no entry for $version"

    if [ -z "$tagged" ]; then
        git tag -f -a "$tag" -m "wincrust $version" "$sha"
        enforce "$tag_id" disabled
        git push origin "refs/tags/$tag"
        enforce "$tag_id" active
    fi
    tagged="$(remote_tag)"
    [ "$tagged" = "$sha" ] || die "$tag on origin is '$tagged', not $sha"

    gh release create "$tag" -R "$repo" --draft --verify-tag --title "wincrust $version" \
        --notes-file dist/notes.md "dist/$archive" dist/marketplace.toml
    line="$(releases)"
    IFS=$'\t' read -r id draft <<<"$line"
    [[ $id =~ ^[0-9]+$ && $draft = true && $line != *$'\n'* ]] || die "expected one draft for $tag"

    gh release download "$tag" -R "$repo" --dir "$check"
    cmp dist/marketplace.toml "$check/marketplace.toml"
    [ "$(sed -n 's/^sha256 = "\(.*\)"$/\1/p' "$check/marketplace.toml")" = \
        "$(sha256sum "$check/$archive" | cut -d' ' -f1)" ] || die "the catalog digest does not match"
    tar --zstd -xf "$check/$archive" -C "$check"
    for file in LICENSE NOTICE THIRD-PARTY-LICENSES.txt; do
        test -s "$check/$file" || die "$file is missing or empty"
    done
    back="$("$check/wincrust" --version)"
    [ "$back" = "wincrust $version" ] || die "the binary says '$back'"

    gh api -X PATCH "repos/$repo/releases/$id" -F draft=false >/dev/null
    back="$(gh api "repos/$repo/releases/$id" --jq '.draft, ([.assets[].name] | sort | .[])')"
    [ "$back" = $'false\nmarketplace.toml\n'"$archive" ] || die "release $id reads back as: $back"
    echo "published $tag from $sha"
}

# All on one line: the script changes the checkout it is read from.
main "$@"; exit
