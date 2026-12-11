#!/usr/bin/env bash
# Writes the AUR packages of a release into <out dir>/kanso-tui-bin and <out dir>/kanso-tui-git, from
# packaging/aur: kanso-tui-bin with pkgver and the checksum of the release's binary tarball pinned, kanso-tui-git
# with pkgver set to the release (its pkgver() moves it on from there).
# Usage: tools/aur.sh <version, e.g. 0.1.0> <sha256 of kanso-<version>-x86_64-linux.tar.gz> <out dir>
set -euo pipefail
cd "$(dirname "$0")/.."
version=$1 sha256=$2 out=$3
[[ $version =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || { echo "version must look like 0.1.0, got '$version'" >&2; exit 1; }
[[ $sha256 =~ ^[0-9a-f]{64}$ ]] || { echo "not a sha256: '$sha256'" >&2; exit 1; }

for pkg in kanso-tui-bin kanso-tui-git; do
	mkdir -p "$out/$pkg"
	sed -e "s/^pkgver=.*/pkgver=$version/" -e 's/^pkgrel=.*/pkgrel=1/' \
		"packaging/aur/$pkg/PKGBUILD" >"$out/$pkg/PKGBUILD"
	grep -q "^pkgver=$version\$" "$out/$pkg/PKGBUILD" || { echo "$pkg: pkgver was not pinned" >&2; exit 1; }
done

bin="$out/kanso-tui-bin/PKGBUILD"
sed -i "s/^sha256sums=.*/sha256sums=('$sha256')/" "$bin"
grep -q "^sha256sums=('$sha256')\$" "$bin" || { echo "kanso-tui-bin: the checksum was not pinned" >&2; exit 1; }
