#!/bin/sh
# Stage current engine headers into the WSL build source tree and build the game.
# Environment overrides: REPO_ROOT, SOURCE_DIR, WSL_ROOT, BUILD_DIR, STAGE_SRC,
# BACKUP_INCLUDE, GAME_TARGET, JOBS, LOG_FILE.
set -u

SCRIPT_DIR=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
REPO_ROOT=${REPO_ROOT:-$(CDPATH= cd -- "$SCRIPT_DIR/../../../.." && pwd)}
SOURCE_DIR=${SOURCE_DIR:-"$REPO_ROOT/engine/weavecore"}
WSL_ROOT=${WSL_ROOT:-"${HOME:-/root}/ew-native"}
BUILD_DIR=${BUILD_DIR:-"$WSL_ROOT/build/weavecore-game"}
GAME_TARGET=${GAME_TARGET:-weavecore}
JOBS=${JOBS:-12}
LOG_FILE=${LOG_FILE:-"$WSL_ROOT/ew-baseline-game-build.log"}
BACKUP_INCLUDE=${BACKUP_INCLUDE:-"$WSL_ROOT/recomp-include-orig"}

if [ ! -d "$SOURCE_DIR/recomp/include" ]; then
  echo "error: current recomp/include not found under: $SOURCE_DIR" >&2
  exit 2
fi
if [ ! -f "$BUILD_DIR/CMakeCache.txt" ]; then
  echo "error: WSL game build directory is not configured: $BUILD_DIR" >&2
  exit 2
fi

STAGE_SRC=${STAGE_SRC:-}
if [ -z "$STAGE_SRC" ]; then
  STAGE_SRC=$(sed -n 's/^CMAKE_HOME_DIRECTORY:INTERNAL=//p' "$BUILD_DIR/CMakeCache.txt" | head -n 1)
fi
if [ -n "$STAGE_SRC" ]; then
  STAGE_ROOT=$(printf '%s\n' "$STAGE_SRC" | sed 's#/game-build/.*$##')
else
  STAGE_ROOT="$WSL_ROOT/src-weavecore"
fi
if [ ! -d "$STAGE_ROOT/recomp/include" ]; then
  echo "error: staged recomp/include not found under: $STAGE_ROOT" >&2
  exit 2
fi

if [ ! -d "$BACKUP_INCLUDE" ]; then
  cp -a "$STAGE_ROOT/recomp/include" "$BACKUP_INCLUDE" || exit 1
fi
echo "=== staging current recomp headers ==="
cp -a "$SOURCE_DIR/recomp/include/." "$STAGE_ROOT/recomp/include/" || exit 1

echo "=== building $GAME_TARGET from $BUILD_DIR ==="
if mkdir -p "$(dirname -- "$LOG_FILE")" && cmake --build "$BUILD_DIR" --target "$GAME_TARGET" -j "$JOBS" > "$LOG_FILE" 2>&1; then
  echo GAME_BUILD_EXIT=0
  exit 0
else
  STATUS=$?
  echo GAME_BUILD_EXIT=$STATUS
  exit "$STATUS"
fi
