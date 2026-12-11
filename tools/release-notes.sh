#!/bin/sh
# Prints release notes for <tag>: the commits since the previous vX.Y.Z tag, install instructions and a compare link.
# Used by .github/workflows/release.yml; needs the full history (fetch depth 0).
# Usage: tools/release-notes.sh <tag> <compare URL prefix, e.g. https://github.com/owner/repo/compare>
set -eu
tag=$1 compare=$2
previous=$(git describe --tags --abbrev=0 --match 'v[0-9]*.[0-9]*.[0-9]*' "$tag^" 2>/dev/null || true)
range=${previous:+$previous..}$tag
version=${tag#v}

echo "## Changes"
echo
git log --no-merges --invert-grep --grep='^Release [0-9]' --pretty='- %s (%h)' "$range"
echo
echo "## Install"
echo
echo "Arch Linux and Omarchy: \`yay -S kanso-tui-bin\` for this build, or \`yay -S kanso-tui-git\` to build the latest commit, from the AUR ([kanso-tui-bin](https://aur.archlinux.org/packages/kanso-tui-bin), [kanso-tui-git](https://aur.archlinux.org/packages/kanso-tui-git))."
echo
echo "Other Linux on x86_64: download \`kanso-$version-x86_64-linux.tar.gz\` below and put \`kanso\` on your \`PATH\`. It needs the D-Bus library (\`libdbus-1-3\` on Debian and Ubuntu)."
echo
echo "From source: \`cargo install --git https://github.com/koenhendriks/kanso --tag $tag --locked\`."
if [ -n "$previous" ]; then
	echo
	echo "**Full changelog:** $compare/$previous...$tag"
fi
