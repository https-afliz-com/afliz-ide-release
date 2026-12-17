#!/usr/bin/env bash
# Starts koy-gateway and the shell together for local development —
# automates the two-terminal sequence in the root README.md's own
# Quickstart. Ctrl+C stops both.
#
# Usage: scripts/dev.sh [--workspace <path>] [--target browser|electron]
#   --workspace   Git repo the gateway serves (default: this repo itself)
#   --target      Which shell target to start (default: browser — the
#                 headless-friendly one; electron needs a real display)
#
# Prerequisites this script does NOT do for you (see README.md's
# Quickstart/§5.3): `apps/shell`'s own `pnpm install` (+ this workspace's
# postinstall) and building koy-shell + the chosen target at least once.
# It checks for both and fails with a specific, actionable message rather
# than guessing or silently building them itself.
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/.." && pwd)"

WORKSPACE="$REPO_ROOT"
TARGET="browser"

while [ $# -gt 0 ]; do
  case "$1" in
    --workspace)
      WORKSPACE="$2"
      shift 2
      ;;
    --target)
      TARGET="$2"
      shift 2
      ;;
    -h|--help)
      echo "Usage: $0 [--workspace <path>] [--target browser|electron]"
      exit 0
      ;;
    *)
      echo "error: unknown argument: $1" >&2
      exit 1
      ;;
  esac
done

if [ "$TARGET" != "browser" ] && [ "$TARGET" != "electron" ]; then
  echo "error: --target must be 'browser' or 'electron', got '$TARGET'" >&2
  exit 1
fi

if [ ! -d "$WORKSPACE" ]; then
  echo "error: workspace directory does not exist: $WORKSPACE" >&2
  exit 1
fi
WORKSPACE="$(cd "$WORKSPACE" && pwd)"
if [ ! -d "$WORKSPACE/.git" ]; then
  echo "error: $WORKSPACE is not a git repository — the gateway needs one as its workspace (see Troubleshooting #3)" >&2
  exit 1
fi

SHELL_DIR="$REPO_ROOT/apps/shell"
if [ ! -d "$SHELL_DIR/node_modules" ]; then
  echo "error: apps/shell has no node_modules yet — run the Quickstart's pnpm install sequence first" >&2
  exit 1
fi
if [ ! -d "$SHELL_DIR/extensions/koy-shell/lib" ]; then
  echo "error: koy-shell hasn't been built yet — run: (cd apps/shell && pnpm --filter koy-shell build)" >&2
  exit 1
fi
if [ ! -d "$SHELL_DIR/$TARGET-app/lib" ]; then
  echo "error: $TARGET-app hasn't been built yet — run: (cd apps/shell && pnpm --filter $TARGET-app prepare)" >&2
  exit 1
fi

GATEWAY_PID=""
SHELL_PID=""

cleanup() {
  echo ""
  echo "==> Stopping..."
  [ -n "$SHELL_PID" ] && kill "$SHELL_PID" 2>/dev/null || true
  [ -n "$GATEWAY_PID" ] && kill "$GATEWAY_PID" 2>/dev/null || true
  wait 2>/dev/null || true
}
trap cleanup EXIT INT TERM

RUNTIME_FILE="$WORKSPACE/.koy/gateway.runtime.json"
# A stale file from a previous (now-dead) gateway process would otherwise
# race with the fresh one this script is about to start — remove it so
# the wait loop below only ever observes this run's own file.
rm -f "$RUNTIME_FILE"

# Built first and run directly, deliberately not `go run ./cmd/koy-gateway`
# — `go run` doesn't exec-replace itself with the compiled binary, it runs
# it as a *child* process and waits, so killing `go run`'s own PID (what
# `$!` below would capture) can leave that child running as an orphan
# (verified directly: it did, in exactly this script, before this fix).
# Building to a temp binary and running it directly means there's only
# one real process to track and kill.
GATEWAY_BIN="$(mktemp -d)/koy-gateway"
echo "==> Building koy-gateway"
( cd "$REPO_ROOT/apps/gateway" && go build -o "$GATEWAY_BIN" ./cmd/koy-gateway )

echo "==> Starting koy-gateway against $WORKSPACE"
"$GATEWAY_BIN" --workspace "$WORKSPACE" &
GATEWAY_PID=$!

echo "==> Waiting for the gateway to write $RUNTIME_FILE"
for _ in $(seq 1 60); do
  if [ -f "$RUNTIME_FILE" ]; then
    break
  fi
  if ! kill -0 "$GATEWAY_PID" 2>/dev/null; then
    echo "error: gateway process exited before it started listening — check its output above" >&2
    exit 1
  fi
  sleep 0.5
done
if [ ! -f "$RUNTIME_FILE" ]; then
  echo "error: gateway never wrote $RUNTIME_FILE after 30s" >&2
  exit 1
fi
echo "==> Gateway is up: $(cat "$RUNTIME_FILE")"

echo "==> Starting the shell ($TARGET target)"
( cd "$SHELL_DIR" && exec pnpm --filter "$TARGET-app" start ) &
SHELL_PID=$!

wait "$SHELL_PID"
