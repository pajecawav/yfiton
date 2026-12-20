#!/usr/bin/env bash
set -euo pipefail

if [[ $# != 4 ]]; then
    printf 'Usage: %s vVERSION CI_RUN_ID OPENPGP_FINGERPRINT OUTPUT_DIR\n' "$0" >&2
    exit 2
fi

die() { printf '%s\n' "$*" >&2; exit 1; }

tag=$1
run_id=$2
fingerprint=${3^^}
output=$4
repo=pajecawav/yfiton
[[ $tag =~ ^v[0-9]+\.[0-9]+\.[0-9]+$ ]] || die 'Expected a version tag such as v0.2.0.'
[[ $run_id =~ ^[0-9]+$ ]] || die 'Expected a numeric GitHub Actions run ID.'
[[ $fingerprint =~ ^([0-9A-F]{40}|[0-9A-F]{64})$ ]] || die 'Use the full OpenPGP primary key fingerprint.'
[[ ! -e $output && ! -L $output ]] || die "Output path already exists: $output"
for cmd in gh jq gpg makepkg bsdtar sha256sum; do
    command -v "$cmd" >/dev/null || die "Missing command: $cmd"
done

if [[ -t 0 ]]; then
    GPG_TTY=$(tty)
    export GPG_TTY
fi

sha=$(gh api "repos/$repo/commits/refs/tags/$tag" --jq .sha)
[[ $sha =~ ^[0-9a-f]{40}$ ]] || die "Could not resolve $tag to a Git commit."
run=$(gh run view "$run_id" --repo "$repo" --json conclusion,event,headBranch,headSha,workflowName)
jq -e --arg tag "$tag" --arg sha "$sha" '
    .conclusion == "success" and .event == "push" and .workflowName == "CI"
    and .headBranch == $tag and .headSha == $sha
' <<< "$run" >/dev/null || die "Run $run_id is not a successful CI push for $tag at $sha."

mkdir -- "$output"
output=$(cd -- "$output" && pwd)
mkdir -- "$output/release" "$output/aur"
gh run download "$run_id" --repo "$repo" --name yfiton-manjaro-x86_64 --dir "$output/release"

version=${tag#v}
shopt -s nullglob
packages=("$output/release/yfiton-$version-"*-x86_64.pkg.tar.zst)
[[ ${#packages[@]} == 1 ]] || die "Expected one x86_64 yfiton package for $version."
package=${packages[0]}
asset=${package##*/}
pkgrel=${asset#"yfiton-$version-"}
pkgrel=${pkgrel%-x86_64.pkg.tar.zst}
[[ $pkgrel =~ ^[0-9]+(\.[0-9]+)?$ ]] || die "Unexpected package release: $pkgrel"
source_archive="$output/release/yfiton-source-$sha.tar.gz"
[[ -s $source_archive ]] || die "Missing source archive for $sha."

metadata=$(bsdtar -xOf "$package" .PKGINFO)
grep -Fxq 'pkgname = yfiton' <<< "$metadata" || die 'Unexpected package name.'
grep -Fxq "pkgver = $version-$pkgrel" <<< "$metadata" || die 'Package version does not match its filename.'
grep -Fxq 'arch = x86_64' <<< "$metadata" || die 'Unexpected package architecture.'

for file in "$package" "$source_archive"; do
    gpg --local-user "$fingerprint" --output "$file.sig" --detach-sign "$file"
    gpg --batch --assert-signer "$fingerprint" --verify "$file.sig" "$file"
done
gpg --armor --export "$fingerprint" > "$output/release/yfiton-signing-key.asc"
checksum=$(sha256sum < "$package")
checksum=${checksum%% *}

cat > "$output/aur/PKGBUILD" <<EOF
# Maintainer: pajecawav <pajecawav@users.noreply.github.com>
pkgname=yfiton-bin
pkgver=$version
pkgrel=1
pkgdesc='Wayland notification daemon and control center in Rust (prebuilt)'
arch=('x86_64')
url='https://github.com/$repo'
license=('GPL-3.0-only')
depends=('gtk4>=4.16' 'libadwaita>=1.6' 'gtk4-layer-shell' 'libpulse')
provides=("yfiton=\$pkgver")
conflicts=('yfiton')
options=('!strip' '!debug')
_asset='$asset'
source=("\$url/releases/download/v\$pkgver/\$_asset"
        "\$url/releases/download/v\$pkgver/\$_asset.sig")
noextract=("\$_asset")
sha256sums=('$checksum' 'SKIP')
validpgpkeys=('$fingerprint')

package() {
  bsdtar -xf "\$srcdir/\$_asset" -C "\$pkgdir" usr
}
EOF

(
    cd -- "$output/aur"
    makepkg --printsrcinfo > .SRCINFO
    SRCDEST="$output/release" makepkg --verifysource
)
printf '\nRelease assets: %s/release\nAUR recipe: %s/aur\nNothing was published.\n' "$output" "$output"
