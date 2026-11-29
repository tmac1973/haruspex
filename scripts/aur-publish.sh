#!/bin/bash
# Publishes packaging/aur/haruspex-bin/PKGBUILD to the AUR for a release tag.
# Run by .github/workflows/aur.yml in an archlinux container, as root (it
# creates a user for makepkg, which refuses root).
#
# Sets pkgver to the tag and the checksum to the .deb's GitHub asset digest,
# so nothing is downloaded. When the AUR already has this pkgver and the
# PKGBUILD changed anyway (a dependency fix), pkgrel goes up by one.
#
# Needs: AUR_SSH_KEY (private key of the AUR account), GH_TOKEN.
#
# Usage: ./scripts/aur-publish.sh <tag> [--dry-run]
#   --dry-run  clones and builds the commit, prints its diff, pushes nothing

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
PROJECT_ROOT="$(dirname "$SCRIPT_DIR")"
PKGBUILD_SRC="$PROJECT_ROOT/packaging/aur/haruspex-bin/PKGBUILD"
REPO="${GITHUB_REPOSITORY:-tmac1973/haruspex}"
AUR_PUSH="ssh://aur@aur.archlinux.org/haruspex-bin.git"
AUR_CLONE="https://aur.archlinux.org/haruspex-bin.git"
# From https://aur.archlinux.org (SHA256:RFzBCUItH9LZS0cKB5UE6ceAYhBD5C8GeOBip8Z11+4).
AUR_HOST_KEY="aur.archlinux.org ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIEuBKrPzbawxA/k2g6NcyV5jmqwJ2s+zpgZGZ7tpLIcN"

TAG=""
DRY_RUN=0
while [[ $# -gt 0 ]]; do
    case $1 in
        --dry-run) DRY_RUN=1; shift ;;
        -*) echo "Unknown arg: $1"; exit 1 ;;
        *) TAG="$1"; shift ;;
    esac
done
[[ "$TAG" =~ ^v[0-9]+\.[0-9]+\.[0-9]+$ ]] || { echo "Usage: $0 vX.Y.Z [--dry-run]"; exit 1; }
VER="${TAG#v}"
DEB="Haruspex_${VER}_amd64.deb"

SHA=$(curl -fsSL -H "Authorization: Bearer $GH_TOKEN" \
    "https://api.github.com/repos/$REPO/releases/tags/$TAG" \
    | jq -r --arg n "$DEB" '.assets[] | select(.name == $n) | .digest // empty' \
    | sed 's/^sha256://')
[[ "$SHA" =~ ^[0-9a-f]{64}$ ]] || { echo "No sha256 digest for $DEB on $TAG"; exit 1; }

WORK=$(mktemp -d)
trap 'rm -rf "$WORK"' EXIT
mkdir -p ~/.ssh
echo "$AUR_HOST_KEY" > ~/.ssh/known_hosts
if [ -n "${AUR_SSH_KEY:-}" ]; then
    printf '%s\n' "$AUR_SSH_KEY" > ~/.ssh/aur
    chmod 600 ~/.ssh/aur
    export GIT_SSH_COMMAND="ssh -i $HOME/.ssh/aur -o IdentitiesOnly=yes"
fi

# Cloned over HTTPS so --dry-run needs no key. A package that doesn't exist
# yet clones as an empty repo; the first push creates it.
git config --global --add safe.directory "$WORK/aur"
git clone -q "$AUR_CLONE" "$WORK/aur"
cd "$WORK/aur"
old_ver=$(sed -n 's/^\tpkgver = //p' .SRCINFO 2>/dev/null || true)
old_rel=$(sed -n 's/^\tpkgrel = //p' .SRCINFO 2>/dev/null || true)

write_pkgbuild() {
    sed -e "s/^pkgver=.*/pkgver=$VER/" \
        -e "s/^pkgrel=.*/pkgrel=$1/" \
        -e "s/^sha256sums=.*/sha256sums=('$SHA')/" \
        "$PKGBUILD_SRC" > PKGBUILD
}
write_pkgbuild 1
if [ "$old_ver" = "$VER" ]; then
    # Same version: compare with the AUR's pkgrel, then bump if it differs.
    write_pkgbuild "$old_rel"
    if ! git diff --quiet -- PKGBUILD; then
        write_pkgbuild "$((old_rel + 1))"
    fi
fi

id -u builder >/dev/null 2>&1 || useradd -m builder
chown -R builder "$WORK"
su builder -c "cd '$WORK/aur' && makepkg --printsrcinfo" > .SRCINFO

git add PKGBUILD .SRCINFO
if git diff --cached --quiet; then
    echo "AUR already has haruspex-bin $VER with this PKGBUILD"
    exit 0
fi
new_rel=$(sed -n 's/^\tpkgrel = //p' .SRCINFO)
git -c user.name='github-actions[bot]' \
    -c user.email='41898282+github-actions[bot]@users.noreply.github.com' \
    commit -q -m "Update to $VER-$new_rel"
if [ "$DRY_RUN" = 1 ]; then
    git show --stat HEAD
    git show HEAD -- PKGBUILD
    exit 0
fi
git push -q "$AUR_PUSH" HEAD:master
echo "Pushed haruspex-bin $VER-$new_rel to the AUR"
