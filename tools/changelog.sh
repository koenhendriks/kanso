#!/bin/sh
# Prints CHANGELOG.md: for every vX.Y.Z tag, newest first, its notes from docs/releases/<tag>.md when
# written, else the commits since the tag before it.
# With <tag>, the commits not tagged yet are listed first as that release (tools/release.sh passes the one it is about to make).
# Usage: tools/changelog.sh [<upcoming tag>]
set -eu
upcoming=${1:-}
tags=$(mktemp)
trap 'rm -f "$tags"' EXIT

# "ref tag" pairs, newest first.
{
	if [ -n "$upcoming" ]; then echo "HEAD $upcoming"; fi
	git tag --list 'v[0-9]*.[0-9]*.[0-9]*' --sort=-version:refname | grep -vx "$upcoming" | while read -r tag; do echo "$tag $tag"; done
} >"$tags"

echo "# Changelog"
echo
echo "What changed in each release (\`tools/changelog.sh\`): its notes in \`docs/releases\`, or the commits between the release tags."
previous_ref=""
tac "$tags" | while read -r ref tag; do
	range=${previous_ref:+$previous_ref..}$ref
	echo "$tag $(git log -1 --format=%cs "$ref") $range"
	previous_ref=$ref
done | tac | while read -r tag date range; do
	echo
	echo "## ${tag#v} ($date)"
	echo
	if [ -f "docs/releases/$tag.md" ]; then
		# One level down, under the release's own heading.
		sed 's/^#/##/' "docs/releases/$tag.md"
	else
		git log --no-merges --invert-grep --grep='^Release [0-9]' --pretty='- %s' "$range"
	fi
done
