#!/bin/sh
# Releases <version> (e.g. 0.2.0) from a clean main: sets it in Cargo.toml and Cargo.lock, writes CHANGELOG.md,
# commits, tags v<version> and pushes both; .github/workflows/release.yml then builds and publishes the release.
# Usage: tools/release.sh <version>
set -eu
version=${1:?usage: tools/release.sh <version>}
tag=v$version
cd "$(git rev-parse --show-toplevel)"

[ "$(git branch --show-current)" = main ] || { echo "release from main" >&2; exit 1; }
[ -z "$(git status --porcelain --untracked-files=no)" ] || { echo "commit or stash your changes first" >&2; exit 1; }
! git rev-parse -q --verify "refs/tags/$tag" >/dev/null || { echo "$tag already exists" >&2; exit 1; }

sed -i "0,/^version = \".*\"/s//version = \"$version\"/" Cargo.toml
cargo update --workspace --quiet
tools/changelog.sh "$tag" >CHANGELOG.md
git add Cargo.toml Cargo.lock CHANGELOG.md
git commit --quiet -m "Release $version"
git tag -m "Kanso $version" "$tag"
git push origin main "$tag"
