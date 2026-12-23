#!/usr/bin/env bash
# Refuses a release tag that is not annotated, signed and on main (SECURITY.md
# SEC-047). Usage: verify_release_tag.sh TAG COMMIT, in a checkout that has the
# full history of origin/main, with GITHUB_REPOSITORY and GH_TOKEN set.
#
# It stops mistakes, not an attacker: a tag brings its own copy of this file.
# The tag rulesets decide who can create one.
set -euo pipefail
tag=$1
commit=$2
refuse() {
  echo "::error::$tag is not released: $1"
  exit 1
}

git merge-base --is-ancestor "$commit" refs/remotes/origin/main || refuse "its commit is not on main"

# Read from GitHub, not from the checkout: actions/checkout has replaced
# annotated tags with plain ones before.
ref="$(gh api "repos/$GITHUB_REPOSITORY/git/ref/tags/$tag")"
[ "$(jq -r .object.type <<< "$ref")" = tag ] || refuse "it is not an annotated tag"
object="$(gh api "repos/$GITHUB_REPOSITORY/git/tags/$(jq -r .object.sha <<< "$ref")")"
[ "$(jq -r .object.sha <<< "$object")" = "$commit" ] || refuse "it does not point at $commit"
# The signature covers this name. The ref that carries it can have another one.
[ "$(jq -r .tag <<< "$object")" = "$tag" ] || refuse "it was signed as another version"
[ "$(jq -r '"\(.verification.verified) \(.verification.reason)"' <<< "$object")" = "true valid" ] ||
  refuse "GitHub does not verify its signature ($(jq -r .verification.reason <<< "$object"))"
echo "$tag is annotated, signed and on main"
