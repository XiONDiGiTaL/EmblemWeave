#!/bin/sh
# Compile the CSV line-buffer preload helper and run the Linux/WSL baseline capture.
# Environment overrides: REPO_ROOT, WSL_ROOT, ENGINE_DIR, OUT_DIR, LABEL, CSV_SO, CC, PYTHON,
# NXRT_TESTS, GFX_TESTS, SCENE_EXE, SCENE_TEMPLATE, SCENE_TAG, MICRO_REPEATS,
# SCENE_REPEATS, MAX_SECONDS, WALL_START, WALL_END, EXTRA_ARGS.
set -u

CALLER_PWD=$(pwd)
SCRIPT_DIR=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
if [ -z "${REPO_ROOT:-}" ]; then
  REPO_ROOT=$(CDPATH= cd -- "$SCRIPT_DIR/../../../.." && pwd)
else
  case "$REPO_ROOT" in
    /*) ;;
    *) REPO_ROOT="$CALLER_PWD/$REPO_ROOT" ;;
  esac
fi
WSL_ROOT=${WSL_ROOT:-"${HOME:-/root}/ew-native"}
if [ -z "${ENGINE_DIR:-}" ]; then
  ENGINE_DIR="$REPO_ROOT/engine/weavecore"
else
  case "$ENGINE_DIR" in
    /*) ;;
    *) ENGINE_DIR="$CALLER_PWD/$ENGINE_DIR" ;;
  esac
fi
OUT_DIR=${OUT_DIR:-"$REPO_ROOT/work/bench/baseline-$(date +%Y-%m-%d)/linux-wsl"}
LABEL=${LABEL:-linux-wsl-llvmpipe}
CSV_SO=${CSV_SO:-"$REPO_ROOT/work/bench/csv-linebuf.so"}
CC=${CC:-cc}
PYTHON=${PYTHON:-python3}
NXRT_TESTS=${NXRT_TESTS:-"${HOME:-/root}/ew-build/runtime-head/nxrt_tests"}
GFX_TESTS=${GFX_TESTS:-"${HOME:-/root}/ew-build/runtime-gfx-head/nxrt_gfx_tests"}
SCENE_EXE=${SCENE_EXE:-"$WSL_ROOT/build/weavecore-game/weavecore"}
SCENE_TEMPLATE=${SCENE_TEMPLATE:-"$WSL_ROOT/run"}
SCENE_TAG=${SCENE_TAG:-linux-scene}
MICRO_REPEATS=${MICRO_REPEATS:-3}
SCENE_REPEATS=${SCENE_REPEATS:-3}
MAX_SECONDS=${MAX_SECONDS:-85}
WALL_START=${WALL_START:-45}
WALL_END=${WALL_END:-75}
EXTRA_ARGS=${EXTRA_ARGS:-}

case "$OUT_DIR" in
  /*) ;;
  *) OUT_DIR="$CALLER_PWD/$OUT_DIR" ;;
esac
case "$CSV_SO" in
  /*) ;;
  *) CSV_SO="$CALLER_PWD/$CSV_SO" ;;
esac
case "$OUT_DIR" in
  ""|"/"|"$REPO_ROOT"|"$ENGINE_DIR")
    echo "error: unsafe OUT_DIR: $OUT_DIR" >&2
    exit 2
    ;;
esac

if [ ! -f "$ENGINE_DIR/tools/perf/baseline_bench.py" ]; then
  echo "error: baseline_bench.py not found under: $ENGINE_DIR" >&2
  exit 2
fi
for path in "$NXRT_TESTS" "$GFX_TESTS" "$SCENE_EXE" "$SCENE_TEMPLATE"; do
  if [ ! -e "$path" ]; then
    echo "error: missing baseline input: $path" >&2
    exit 2
  fi
done
if ! command -v "$CC" >/dev/null 2>&1; then
  echo "error: C compiler not found: $CC" >&2
  exit 2
fi

rm -rf "$OUT_DIR"
mkdir -p "$OUT_DIR"
mkdir -p "$(dirname -- "$CSV_SO")"
cd "$ENGINE_DIR" || exit 1

"$CC" -shared -fPIC -O2 tools/perf/csv_linebuf.c -o "$CSV_SO" -ldl || exit 1
LD_PRELOAD="$CSV_SO" "$PYTHON" -I tools/perf/baseline_bench.py \
  --label "$LABEL" \
  --out-dir "$OUT_DIR" \
  --project-root . --repo-root "$REPO_ROOT" \
  --nxrt-tests "$NXRT_TESTS" \
  --gfx-tests "$GFX_TESTS" \
  --micro-repeats "$MICRO_REPEATS" \
  --scene-mode wall --scene-max-seconds "$MAX_SECONDS" \
  --scene-wall-start "$WALL_START" --scene-wall-end "$WALL_END" \
  --scene-exe "$SCENE_EXE" \
  --scene-template "$SCENE_TEMPLATE" \
  --scene-repeats "$SCENE_REPEATS" --scene-tag "$SCENE_TAG" \
  $EXTRA_ARGS \
  > "$OUT_DIR/linux-run.log" 2>&1
STATUS=$?
echo LINUX_RUN_EXIT=$STATUS
exit "$STATUS"
