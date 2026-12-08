#!/usr/bin/env bash
# Build (optional) and install the macOS 10.7 release binary into ~/bin/moco
# on the Mojave and Lion test VMs (and optionally the Merom Core 2 Duo hardware).
#
# Usage:
#   scripts/install-test-vms.sh [--build] [--core2] [--no-sweep] [mojave|lion|lion-white|all]
#
# Environment overrides:
#   MOJAVE_HOST      SSH host alias for Mojave       (default: claudes-mojave)
#   LION_HOST        SSH host alias for Lion VM      (default: claudes-lion)
#   LION_WHITE_HOST  SSH host alias for Lion MacBook (default: claudes-lion-white)
#   REMOTE_REPO      Repo path on Mojave             (default: ~/development/moco)
#   REMOTE_TARGET    Cargo target dir on Mojave      (default: ~/moco-target, or ~/moco-target-107 with --core2)
#   SWEEP_DAYS       Days before cargo-sweep prunes Mojave target (default: 7)

set -euo pipefail

MOJAVE_HOST="${MOJAVE_HOST:-claudes-mojave}"
LION_HOST="${LION_HOST:-claudes-lion}"
LION_WHITE_HOST="${LION_WHITE_HOST:-claudes-lion-white}"
REMOTE_REPO="${REMOTE_REPO:-development/moco}"
REMOTE_TARGET_OVERRIDE="${REMOTE_TARGET:-}"
SWEEP_DAYS="${SWEEP_DAYS:-7}"

DO_BUILD=0
DO_CORE2=0
DO_SWEEP=1
TARGET="all"

while [[ $# -gt 0 ]]; do
    case "$1" in
        --build) DO_BUILD=1; shift ;;
        --core2) DO_CORE2=1; shift ;;
        --no-sweep) DO_SWEEP=0; shift ;;
        mojave|lion|lion-white|all) TARGET="$1"; shift ;;
        -h|--help)
            sed -n '2,14p' "$0" | sed 's/^# \{0,1\}//'
            exit 0
            ;;
        *)
            echo "usage: $0 [--build] [--core2] [--no-sweep] [mojave|lion|lion-white|all]" >&2
            exit 2
            ;;
    esac
done

if [[ "$TARGET" == "lion-white" ]]; then
    DO_CORE2=1
fi

if [[ -n "$REMOTE_TARGET_OVERRIDE" ]]; then
    REMOTE_TARGET="$REMOTE_TARGET_OVERRIDE"
elif [[ "$DO_CORE2" -eq 1 ]]; then
    REMOTE_TARGET="moco-target-107"
else
    REMOTE_TARGET="moco-target"
fi

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/.." && pwd)"

if [[ "$DO_CORE2" -eq 1 ]]; then
    BUILT_REL="$REMOTE_TARGET/x86_64-apple-darwin/release/moco"
else
    BUILT_REL="$REMOTE_TARGET/release/moco"
fi

if [[ "$DO_BUILD" -eq 1 ]]; then
    DESCRIBE="$(git -C "$REPO_ROOT" describe --tags --match 'v[0-9]*' --long --dirty --abbrev=10 --always 2>/dev/null || echo unknown)"
    echo "==> Syncing repo to $MOJAVE_HOST:~/$REMOTE_REPO"
    rsync -az --delete --exclude .git --exclude target "$REPO_ROOT/" "$MOJAVE_HOST:~/$REMOTE_REPO/"
    if [[ "$DO_CORE2" -eq 1 ]]; then
        echo "==> Building 10.7 core2 release binary on $MOJAVE_HOST ($DESCRIBE)"
        ssh "$MOJAVE_HOST" "export PATH=\$HOME/.cargo/bin:\$PATH && cd ~/$REMOTE_REPO && rustup component add rust-src >/dev/null 2>&1 || true && MACOSX_DEPLOYMENT_TARGET=10.7 CARGO_TARGET_DIR=\$HOME/$REMOTE_TARGET RUSTFLAGS='-C target-cpu=core2' RUSTC_BOOTSTRAP=1 MOCO_GIT_DESCRIBE='$DESCRIBE' cargo build --release --locked -p moco -Zbuild-std=std,panic_abort --target x86_64-apple-darwin"
        echo "==> Checking 10.7 / core2 binary on $MOJAVE_HOST"
        ssh "$MOJAVE_HOST" "cd ~/$REMOTE_REPO && scripts/check-macos-binary.sh ~/$BUILT_REL"
    else
        echo "==> Building 10.7 release binary on $MOJAVE_HOST ($DESCRIBE)"
        ssh "$MOJAVE_HOST" "export PATH=\$HOME/.cargo/bin:\$PATH && cd ~/$REMOTE_REPO && MACOSX_DEPLOYMENT_TARGET=10.7 CARGO_TARGET_DIR=\$HOME/$REMOTE_TARGET MOCO_GIT_DESCRIBE='$DESCRIBE' cargo build --release"
        echo "==> Checking deployment target on $MOJAVE_HOST"
        ssh "$MOJAVE_HOST" "otool -l ~/$BUILT_REL | grep -A3 LC_VERSION_MIN_MACOSX"
    fi
    if [[ "$DO_SWEEP" -eq 1 ]]; then
        echo "==> Sweeping stale artifacts in ~/$REMOTE_TARGET on $MOJAVE_HOST (older than ${SWEEP_DAYS}d)"
        ssh "$MOJAVE_HOST" "export PATH=\$HOME/.cargo/bin:\$PATH && if command -v cargo-sweep >/dev/null 2>&1; then cd ~/$REMOTE_REPO && CARGO_TARGET_DIR=\$HOME/$REMOTE_TARGET cargo sweep --time '$SWEEP_DAYS'; else echo 'note: cargo-sweep not installed on $MOJAVE_HOST (install with: cargo install cargo-sweep --locked)'; fi"
    fi
fi

if [[ "$TARGET" == "all" || "$TARGET" == "mojave" ]]; then
    echo "==> Installing ~/bin/moco on $MOJAVE_HOST"
    ssh "$MOJAVE_HOST" "mkdir -p ~/bin && cp ~/$BUILT_REL ~/bin/moco.tmp && chmod 755 ~/bin/moco.tmp && mv -f ~/bin/moco.tmp ~/bin/moco && ~/bin/moco --version"
fi

if [[ "$TARGET" == "all" || "$TARGET" == "lion" ]]; then
    echo "==> Installing ~/bin/moco on $LION_HOST"
    ssh "$LION_HOST" "mkdir -p ~/bin"
    scp -3 "$MOJAVE_HOST:~/$BUILT_REL" "$LION_HOST:~/bin/moco.tmp"
    ssh "$LION_HOST" "chmod 755 ~/bin/moco.tmp && mv -f ~/bin/moco.tmp ~/bin/moco && ~/bin/moco --version"
fi

if [[ "$TARGET" == "lion-white" ]]; then
    echo "==> Installing ~/bin/moco on $LION_WHITE_HOST"
    ssh "$LION_WHITE_HOST" "mkdir -p ~/bin"
    scp -3 "$MOJAVE_HOST:~/$BUILT_REL" "$LION_WHITE_HOST:~/bin/moco.tmp"
    ssh "$LION_WHITE_HOST" "chmod 755 ~/bin/moco.tmp && mv -f ~/bin/moco.tmp ~/bin/moco && ~/bin/moco --version"
fi
