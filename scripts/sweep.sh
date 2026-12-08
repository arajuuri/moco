#!/usr/bin/env bash
# Clean stale Rust build artifacts with cargo-sweep.
#
# Usage:
#   scripts/sweep.sh [--days N] [--dry-run] [--target DIR]...
#
# Options:
#   -t, --days N      Delete artifacts older than N days (default: 7, or SWEEP_DAYS)
#   -d, --dry-run     Show what would be deleted without removing files
#       --target DIR  Sweep only the given target directory (repeatable)
#   -h, --help        Show this help
#
# Without --target, sweeps the repo tree (including worktrees), $CARGO_TARGET_DIR,
# and the standard moco target directories under ~/.cache and ~.

set -euo pipefail

DAYS="${SWEEP_DAYS:-7}"
DRY_RUN=0
TARGETS=()

while [[ $# -gt 0 ]]; do
    case "$1" in
        -t|--days)
            [[ $# -ge 2 ]] || { echo "error: $1 requires a number" >&2; exit 2; }
            DAYS="$2"
            shift 2
            ;;
        -d|--dry-run)
            DRY_RUN=1
            shift
            ;;
        --target)
            [[ $# -ge 2 ]] || { echo "error: $1 requires a directory" >&2; exit 2; }
            TARGETS+=("$2")
            shift 2
            ;;
        -h|--help)
            sed -n '2,15p' "$0" | sed 's/^# \{0,1\}//'
            exit 0
            ;;
        *)
            echo "error: unknown option $1 (try --help)" >&2
            exit 2
            ;;
    esac
done

CARGO_BIN="${CARGO_HOME:-$HOME/.cargo}/bin"
if [[ -d "$CARGO_BIN" && ":$PATH:" != *":$CARGO_BIN:"* ]]; then
    export PATH="$CARGO_BIN:$PATH"
fi

if ! command -v cargo-sweep >/dev/null 2>&1; then
    echo "error: cargo-sweep is not installed. Install it with:" >&2
    echo "  cargo install cargo-sweep --locked" >&2
    exit 1
fi

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/.." && pwd)"

SWEEP_ARGS=(--time "$DAYS")
if [[ "$DRY_RUN" -eq 1 ]]; then
    SWEEP_ARGS+=(--dry-run)
fi

sweep_target_dir() {
    local dir="$1"
    [[ -d "$dir" ]] || return 0
    echo "==> Sweeping $dir (older than ${DAYS}d)"
    (cd "$REPO_ROOT" && CARGO_TARGET_DIR="$dir" cargo sweep "${SWEEP_ARGS[@]}")
}

if [[ ${#TARGETS[@]} -gt 0 ]]; then
    for dir in "${TARGETS[@]}"; do
        if [[ ! -d "$dir" ]]; then
            echo "warning: target directory does not exist: $dir" >&2
            continue
        fi
        sweep_target_dir "$dir"
    done
    exit 0
fi

echo "==> Sweeping Rust projects under $REPO_ROOT (older than ${DAYS}d)"
env -u CARGO_TARGET_DIR cargo sweep --recursive --hidden "${SWEEP_ARGS[@]}" "$REPO_ROOT"

# Collect out-of-tree target directories, deduplicated by canonical path.
CANDIDATES=()
if [[ -n "${CARGO_TARGET_DIR:-}" ]]; then
    CANDIDATES+=("$CARGO_TARGET_DIR")
fi
for pattern in \
    "$HOME/.cache/moco-target" \
    "$HOME/.cache/moco-target-"* \
    "$HOME/.cache/moco/target" \
    "$HOME/moco-target" \
    "$HOME/moco-target-"*
do
    [[ -d "$pattern" ]] && CANDIDATES+=("$pattern")
done

SEEN_FILE="$(mktemp)"
trap 'rm -f "$SEEN_FILE"' EXIT

for dir in "${CANDIDATES[@]}"; do
    canon="$(cd "$dir" && pwd -P)"
    # Skip repo-local target already covered by --recursive above.
    if [[ "$canon" == "$REPO_ROOT/target" ]]; then
        continue
    fi
    if grep -Fxq "$canon" "$SEEN_FILE" 2>/dev/null; then
        continue
    fi
    printf '%s\n' "$canon" >> "$SEEN_FILE"
    sweep_target_dir "$canon"
done
