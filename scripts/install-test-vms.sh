#!/usr/bin/env bash
# Build (optional) and install the macOS 10.7 release binary into ~/bin/moco
# on the Mojave and Lion test VMs.
#
# Usage:
#   scripts/install-test-vms.sh [--build] [mojave|lion|all]
#
# Environment overrides:
#   MOJAVE_HOST   SSH host alias for Mojave (default: claudes-mojave)
#   LION_HOST     SSH host alias for Lion   (default: claudes-lion)
#   REMOTE_REPO   Repo path on Mojave       (default: ~/development/moco)
#   REMOTE_TARGET Cargo target dir on Mojave (default: ~/moco-target)

set -euo pipefail

MOJAVE_HOST="${MOJAVE_HOST:-claudes-mojave}"
LION_HOST="${LION_HOST:-claudes-lion}"
REMOTE_REPO="${REMOTE_REPO:-development/moco}"
REMOTE_TARGET="${REMOTE_TARGET:-moco-target}"

DO_BUILD=0
TARGET="all"

while [[ $# -gt 0 ]]; do
    case "$1" in
        --build) DO_BUILD=1; shift ;;
        mojave|lion|all) TARGET="$1"; shift ;;
        -h|--help)
            sed -n '2,12p' "$0" | sed 's/^# \{0,1\}//'
            exit 0
            ;;
        *)
            echo "usage: $0 [--build] [mojave|lion|all]" >&2
            exit 2
            ;;
    esac
done

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/.." && pwd)"

if [[ "$DO_BUILD" -eq 1 ]]; then
    DESCRIBE="$(git -C "$REPO_ROOT" describe --tags --match 'v[0-9]*' --long --dirty --abbrev=10 --always 2>/dev/null || echo unknown)"
    echo "==> Syncing repo to $MOJAVE_HOST:~/$REMOTE_REPO"
    rsync -az --delete --exclude .git --exclude target "$REPO_ROOT/" "$MOJAVE_HOST:~/$REMOTE_REPO/"
    echo "==> Building 10.7 release binary on $MOJAVE_HOST ($DESCRIBE)"
    ssh "$MOJAVE_HOST" "export PATH=\$HOME/.cargo/bin:\$PATH && cd ~/$REMOTE_REPO && MACOSX_DEPLOYMENT_TARGET=10.7 CARGO_TARGET_DIR=\$HOME/$REMOTE_TARGET MOCO_GIT_DESCRIBE='$DESCRIBE' cargo build --release"
    echo "==> Checking deployment target on $MOJAVE_HOST"
    ssh "$MOJAVE_HOST" "otool -l ~/$REMOTE_TARGET/release/moco | grep -A3 LC_VERSION_MIN_MACOSX"
fi

if [[ "$TARGET" == "all" || "$TARGET" == "mojave" ]]; then
    echo "==> Installing ~/bin/moco on $MOJAVE_HOST"
    ssh "$MOJAVE_HOST" "mkdir -p ~/bin && cp ~/$REMOTE_TARGET/release/moco ~/bin/moco.tmp && chmod 755 ~/bin/moco.tmp && mv -f ~/bin/moco.tmp ~/bin/moco && ~/bin/moco --version"
fi

if [[ "$TARGET" == "all" || "$TARGET" == "lion" ]]; then
    echo "==> Installing ~/bin/moco on $LION_HOST"
    ssh "$LION_HOST" "mkdir -p ~/bin"
    scp -3 "$MOJAVE_HOST:~/$REMOTE_TARGET/release/moco" "$LION_HOST:~/bin/moco.tmp"
    ssh "$LION_HOST" "chmod 755 ~/bin/moco.tmp && mv -f ~/bin/moco.tmp ~/bin/moco && ~/bin/moco --version"
fi
