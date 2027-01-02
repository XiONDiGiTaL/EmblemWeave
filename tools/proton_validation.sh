#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-only
#
# Proton Play validation harness.
#
# Play on Linux is the one path that cannot be tested on a Windows machine or a
# CI runner: it needs a real Steam installation, a real Proton, and a GPU. This
# script does the mechanical half of that test -- it sets up an isolated copy of
# the launcher, starts it, and afterwards pulls the three things that show the
# run happened into a report a maintainer can read:
#
#   1. emblemweave.ini        the run configuration the launcher wrote for the game
#   2. weavecore.log        the `gfx: first frame presented: ...` line, plus fps and
#                      every error line
#   3. data/save       a before/after manifest of the save folder, so a save
#                      made in game is visible as a changed or new file
#
# The human part is the GUI: choosing the game folder, pressing Play, playing
# far enough to save, and quitting. See docs/PROTON_VALIDATION.md.
#
# Nothing here touches your real EmblemWeave data folder. The launcher is
# copied into a scratch directory with a `portable.txt` marker, so its settings,
# run folder and saves all land in that scratch directory. The engine is read
# from the install you point at (EW_ENGINE), never modified.
#
# Usage:
#   tools/proton_validation.sh                 run preflight, play, collect
#   tools/proton_validation.sh preflight       check the machine, change nothing
#   tools/proton_validation.sh collect [DIR]   re-collect into an earlier DIR
#   tools/proton_validation.sh self-test       exercise the parser on fake data
#
# Options:
#   --install DIR   the extracted release (holds EmblemWeave and engine/);
#                   defaults to this script's parent directory
#   --out DIR       where the report goes; defaults to
#                   ./emblemweave-proton-validation-<timestamp>
#
# Exit status: 0 the collected evidence passes, 1 it does not, 2 cannot run.

set -u
shopt -s nullglob

PROG=${0##*/}
FIRST_FRAME='first frame presented:'
FPS_MARK='gfx: fps '

MODE=run
INSTALL=''
OUT=''
POSITIONAL=''

die() { printf '%s: %s\n' "$PROG" "$*" >&2; exit 2; }
warn() { printf '%s: %s\n' "$PROG" "$*" >&2; }
say() { printf '%s\n' "$*"; }
blank() { printf '\n'; }
rule() { printf '%s\n' '------------------------------------------------------------------------'; }

usage() {
    cat <<'TEXT'
Proton Play validation harness.

Usage:
  tools/proton_validation.sh                 run preflight, play, collect
  tools/proton_validation.sh preflight       check the machine, change nothing
  tools/proton_validation.sh collect [DIR]   re-collect into an earlier DIR
  tools/proton_validation.sh self-test       exercise the parser on fake data

Options:
  --install DIR   the extracted release (holds EmblemWeave and engine/);
                  defaults to this script's parent directory
  --out DIR       where the report goes; defaults to
                  ./emblemweave-proton-validation-<timestamp>

Exit status: 0 the collected evidence passes, 1 it does not, 2 cannot run.
TEXT
}

# --- argument parsing --------------------------------------------------------

while [ $# -gt 0 ]; do
    case "$1" in
        preflight|run|collect|self-test) MODE=$1; shift ;;
        --install) [ $# -ge 2 ] || die "--install needs a directory"; INSTALL=$2; shift 2 ;;
        --out) [ $# -ge 2 ] || die "--out needs a directory"; OUT=$2; shift 2 ;;
        -h|--help) usage; exit 0 ;;
        --) shift; break ;;
        *)
            case "$1" in
                -*) die "unknown argument: $1 (try --help)" ;;
                *)
                    if [ -n "$POSITIONAL" ]; then
                        die "unexpected second argument: $1"
                    fi
                    POSITIONAL=$1; shift
                    ;;
            esac
            ;;
    esac
done

here=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd -P) || die "cannot find the script's directory"

if [ -z "$INSTALL" ]; then
    # From a checkout the script sits in tools/, so the release layout is one up.
    # From a release archive the script is not shipped; run it from anywhere with
    # --install. Falling back to the working directory keeps that usable.
    if { [ -d "$here/../engine/weavecore" ] || [ -d "$here/../engine/fefw-recomp" ]; } && { [ -x "$here/../EmblemWeave" ] || [ -x "$here/../target/release/EmblemWeave" ]; }; then
        INSTALL=$(CDPATH= cd -- "$here/.." && pwd -P)
        [ -x "$INSTALL/EmblemWeave" ] || LAUNCHER=$INSTALL/target/release/EmblemWeave
    else
        INSTALL=$PWD
        LAUNCHER=$INSTALL/EmblemWeave
    fi
fi
LAUNCHER=${LAUNCHER:-$INSTALL/EmblemWeave}
if [ -d "$INSTALL/engine/weavecore" ] && [ -f "$INSTALL/engine/weavecore/recomp/CMakeLists.txt" ] && [ -f "$INSTALL/engine/weavecore/runtime/CMakeLists.txt" ]; then
    ENGINE=$INSTALL/engine/weavecore
else
    ENGINE=$INSTALL/engine/fefw-recomp
fi

# --- helpers -----------------------------------------------------------------

# One line per file: short hash, size, relative path. Sorted, so the before and
# after manifests line up under awk.
manifest() {
    local root=$1
    [ -d "$root" ] || return 0
    (
        cd "$root" || return 0
        find . -type f -printf '%P\t%s\n' 2>/dev/null | LC_ALL=C sort |
            while IFS=$'\t' read -r rel size; do
                [ -n "$rel" ] || continue
                printf '%s\t%s\t%s\n' "$(sha256sum -- "$rel" 2>/dev/null | cut -c1-16)" "$size" "$rel"
            done
    )
}

# ADDED / CHANGED / REMOVED between two manifests, by path.
save_diff() {
    local before=$1 after=$2
    awk -F'\t' '
        FNR == NR { old[$3] = $1; next }
        { seen[$3] = 1
          if (!($3 in old))      print "ADDED\t" $3
          else if (old[$3] != $1) print "CHANGED\t" $3 }
        END { for (p in old) if (!(p in seen)) print "REMOVED\t" p }
    ' "$before" "$after" | LC_ALL=C sort -k2
}

count_kind() { awk -F'\t' -v k="$1" '$1 == k' "$2" 2>/dev/null | wc -l | tr -d ' '; }

# Z:\home\me\data -> /home/me/data, the way the ini spells host paths.
z_to_posix() {
    sed -e 's/^[Zz]://' -e 's#\\#/#g' -e 's#^\([A-Za-z]\)/#/\1/#' <<<"$1"
}

ini_value() { # file section key
    awk -v want_s="[$2]" -v want_k="$3" '
        $0 == want_s { inside = 1; next }
        /^\[/ { inside = 0 }
        inside && $0 ~ ("^" want_k "[ \t]*=") {
            v = substr($0, index($0, "=") + 1)
            sub(/^[ \t]+/, "", v); sub(/[ \t\r]+$/, "", v); print v; exit
        }
    ' "$1" 2>/dev/null
}

find_steam_roots() {
    local p seen=''
    for p in "$HOME/.steam/steam" "$HOME/.steam/root" "$HOME/.local/share/Steam" \
             "$HOME/.var/app/com.valvesoftware.Steam/.local/share/Steam" \
             "$HOME/snap/steam/common/.local/share/Steam"; do
        [ -d "$p/steamapps" ] || continue
        case " $seen " in *" $p "*) continue ;; esac
        seen="$seen $p"
        printf '%s\n' "$p"
    done
}

find_protons() {
    local root d
    while IFS= read -r root; do
        for d in "$root"/steamapps/common/Proton*; do
            [ -d "$d" ] || continue
            [ -x "$d/proton" ] || continue
            printf '%s\n' "$d"
        done
    done < <(find_steam_roots)
    for d in "$HOME/.steam/root/compatibilitytools.d"/* "$HOME/.local/share/Steam/compatibilitytools.d"/*; do
        [ -x "$d/proton" ] && printf '%s\n' "$d"
    done
}

# A launcher that is already open: its pid, the name the kernel has for it, and its image. The harness starts its own copy with
# its own data folder, but a second instance would still share the Proton prefix and the engine's cache folders, so a failure
# could belong to either run. Matches the Linux binary and the Windows one (under Proton the image is EmblemWeave.exe). Never
# matches this script: its comm is bash, and $$ and $PPID are skipped.
running_launchers() {
    local d pid name exe
    for d in /proc/[0-9]*; do
        [ -d "$d" ] || continue
        pid=${d#/proc/}
        case "$pid" in "$$"|"$PPID") continue ;; esac
        name=$(cat "$d/comm" 2>/dev/null) || continue
        exe=$(readlink "$d/exe" 2>/dev/null)
        case "$name" in
            EmblemWeave|EmblemWeave.exe) printf '%s\t%s\t%s\n' "$pid" "$name" "$exe"; continue ;;
        esac
        case "${exe##*/}" in
            EmblemWeave|EmblemWeave.exe) printf '%s\t%s\t%s\n' "$pid" "${exe##*/}" "$exe" ;;
        esac
    done
}

find_umu() {
    local c
    for c in "$(command -v umu-run 2>/dev/null)" "$HOME/.local/share/umu/umu-run" /usr/bin/umu-run; do
        [ -n "$c" ] && [ -x "$c" ] && { printf '%s\n' "$c"; return 0; }
    done
    return 1
}

gpu_driver() {
    local d
    for d in /sys/class/drm/card[0-9]/device/driver; do
        [ -e "$d" ] && readlink -f "$d" 2>/dev/null && return 0
    done
    return 1
}

vulkan_devices() {
    if command -v vulkaninfo >/dev/null 2>&1; then
        vulkaninfo --summary 2>/dev/null | awk -F'= ' '/deviceName/ { gsub(/^[ \t]+|[ \t]+$/, "", $2); print $2 }' | sort -u
    elif [ -d /usr/share/vulkan/icd.d ]; then
        for f in /usr/share/vulkan/icd.d/*.json; do
            sed -n 's/.*"library_path"[^:]*: *"\([^"]*\)".*/driver: \1/p' "$f" 2>/dev/null
        done | sort -u
    fi
}

# --- preflight ---------------------------------------------------------------

preflight() {
    local problems=0
    say "EmblemWeave: Proton Play preflight"
    rule

    say "system"
    say "  kernel:  $(uname -sr)"
    if [ -r /etc/os-release ]; then
        say "  distro:  $(. /etc/os-release 2>/dev/null; printf '%s' "${PRETTY_NAME:-${NAME:-unknown}}")"
    fi
    say "  session: ${XDG_SESSION_TYPE:-unknown}  DISPLAY=${DISPLAY:-unset}  WAYLAND_DISPLAY=${WAYLAND_DISPLAY:-unset}"
    if [ -z "${DISPLAY:-}" ] && [ -z "${WAYLAND_DISPLAY:-}" ]; then
        say "  ! no display: run this from a desktop session, not over ssh"
        problems=$((problems + 1))
    fi
    say "  gpu:     $(gpu_driver || echo 'no /sys/class/drm entry')"

    say "vulkan"
    local devs
    devs=$(vulkan_devices)
    if [ -n "$devs" ]; then
        while IFS= read -r d; do say "  $d"; done <<<"$devs"
    else
        say "  ! no Vulkan device listed; the game cannot present a frame without one"
        problems=$((problems + 1))
    fi

    say "steam"
    local roots root
    roots=$(find_steam_roots)
    if [ -z "$roots" ]; then
        say "  ! no Steam library found in the usual places"
        problems=$((problems + 1))
    else
        while IFS= read -r root; do say "  library: $root"; done <<<"$roots"
    fi

    say "proton"
    local protons n=0
    protons=$(find_protons)
    if [ -n "$protons" ]; then
        while IFS= read -r p; do say "  $(basename "$p")  ($p)"; n=$((n + 1)); done <<<"$protons"
    fi
    local umu
    umu=$(find_umu || true)
    [ -n "$umu" ] && say "  umu-run: $umu"
    command -v wine >/dev/null 2>&1 && say "  wine:    $(command -v wine)"
    if [ "$n" -eq 0 ] && [ -z "$umu" ] && ! command -v wine >/dev/null 2>&1; then
        say "  ! no Proton, umu-run or wine: Play will report that it found no runner"
        problems=$((problems + 1))
    fi
    if [ -n "${EMBLEMWEAVE_LINUX_RUNNER:-}" ]; then
        say "  forced: EMBLEMWEAVE_LINUX_RUNNER=$EMBLEMWEAVE_LINUX_RUNNER"
    fi

    say "install"
    if [ -x "$LAUNCHER" ]; then
        local kind
        kind=$(file -b "$LAUNCHER" 2>/dev/null)
        say "  launcher: $LAUNCHER"
        [ -n "$kind" ] && say "            ${kind:0:90}"
        case "$kind" in
            *ELF*) ;;
            *PE32*|*MS-DOS*)
                say "  ! that is a Windows build: extract the -linux-x64-launcher archive, or point --install at it"
                problems=$((problems + 1))
                ;;
        esac
    else
        say "  ! no executable EmblemWeave in $INSTALL (pass --install DIR)"
        problems=$((problems + 1))
    fi
    if [ -d "$ENGINE/game-build" ]; then
        say "  engine:   $ENGINE"
        game_exe=""
        for candidate in \
            "$ENGINE/game-build/weavecore/build/release/weavecore.exe" \
            "$ENGINE/game-build/weavecore/build/release/weavecore.exe" \
            "$ENGINE/game-build/weavecore/build/release/fefw.exe" \
            "$ENGINE/game-build/fefw/build/release/weavecore.exe" \
            "$ENGINE/game-build/fefw/build/release/fefw.exe"; do
            if [ -f "$candidate" ]; then game_exe=$candidate; break; fi
        done
        if [ -n "$game_exe" ]; then
            say "            $(basename "$game_exe") present"
        else
            say "  ! weavecore.exe is missing: this build is the launcher only, so Play cannot start the game"
            problems=$((problems + 1))
        fi
    else
        say "  ! no engine/weavecore (or legacy engine/fefw-recomp) with game-build in $INSTALL"
        problems=$((problems + 1))
    fi

    say "running"
    local running
    running=$(running_launchers)
    if [ -n "$running" ]; then
        while IFS=$'\t' read -r pid name exe; do
            say "  already open: pid $pid ($name) $exe"
        done <<<"$running"
        say "  ! the harness starts its own copy only once that one is closed"
    else
        say "  no other EmblemWeave launcher"
    fi

    say "space"
    local probe=${OUT:-$PWD}
    say "  $(df -h "$probe" 2>/dev/null | awk 'NR == 2 { print $4 " free on " $6 }')"

    blank
    rule
    if [ "$problems" -eq 0 ]; then
        say "preflight: ready."
        return 0
    fi
    say "preflight: $problems problem(s) above. Fix them before the run, or expect Play to fail."
    return 1
}

# --- the play run ------------------------------------------------------------

prepare_out() {
    local stamp
    stamp=$(date +%Y%m%d-%H%M%S)
    if [ -z "$OUT" ]; then
        OUT=$PWD/emblemweave-proton-validation-$stamp
    fi
    mkdir -p "$OUT/install/data" || die "cannot create $OUT"
    OUT=$(CDPATH= cd -- "$OUT" && pwd -P)
}

launch() {
    local inst=$OUT/install
    install -m 755 -- "$LAUNCHER" "$inst/EmblemWeave" || die "cannot copy the launcher into $inst"
    : >"$inst/portable.txt"

    say "Scratch install: $inst"
    say "  settings, run folder and saves stay inside it; your real data folder is not used."
    say "  engine: $ENGINE (read from the install, not copied)"
    blank
    say "Now, in the launcher window that opens:"
    say "  1. Game Setup: pick the folder that holds exefs/, romfs/ and control.nacp."
    say "  2. Overview: press Play. The game should open through Proton."
    say "  3. In game: load a route (or start one), save to a slot, return to the title, quit."
    say "  4. Close the launcher window. This terminal then writes the report."
    blank
    say "Leave this terminal open. Ctrl-C aborts without a report."
    blank
    rule

    EW_ENGINE=$ENGINE "$inst/EmblemWeave" >"$OUT/launcher-stdout.log" 2>&1
    local rc=$?
    printf '%s\n' "$rc" >"$OUT/exit-code"
    return "$rc"
}

snapshot_before() {
    manifest "$OUT/install/data/save" >"$OUT/saves-before.txt"
    say "saves before: $(wc -l <"$OUT/saves-before.txt" | tr -d ' ') file(s) recorded"
}

# --- collection --------------------------------------------------------------

collect() {
    local dir=$1
    local data=$dir/install/data
    local play=$data/play
    local ini=$play/emblemweave.ini
    local log=$play/weavecore.log
    local save=$data/save
    local report=$dir/report.md
    local rc
    rc=$(cat "$dir/exit-code" 2>/dev/null || echo 'unknown')

    manifest "$save" >"$dir/saves-after.txt"
    save_diff "$dir/saves-before.txt" "$dir/saves-after.txt" >"$dir/saves-diff.txt"

    # 1. the run configuration
    local have_ini=no save_dir_raw='' built_by='' host_save
    if [ -f "$ini" ]; then
        have_ini=yes
        cp -- "$ini" "$dir/emblemweave.ini" 2>/dev/null || true
        save_dir_raw=$(ini_value "$ini" fs save_dir)
        built_by=$(ini_value "$ini" engine built_by)
    fi

    # 2. the log
    local have_log=no first_frame='' fps_last='' fps_count=0 err_count=0
    if [ -s "$log" ]; then
        have_log=yes
        gzip -c -- "$log" >"$dir/weavecore.log.gz" 2>/dev/null || cp -- "$log" "$dir/weavecore.log"
        first_frame=$(grep -m1 -F "$FIRST_FRAME" "$log" 2>/dev/null)
        fps_last=$(grep -F "$FPS_MARK" "$log" 2>/dev/null | tail -n 1)
        fps_count=$(grep -c -F "$FPS_MARK" "$log" 2>/dev/null || true)
        err_count=$(grep -c -E '^\[[^]]* E [^]]*\]' "$log" 2>/dev/null || true)
        grep -E '^\[[^]]* E [^]]*\]' "$log" 2>/dev/null | head -n 20 >"$dir/weavecore.log.errors.txt"
        tail -n 30 "$log" >"$dir/weavecore.log.tail.txt" 2>/dev/null
    fi
    if [ -f "$dir/launcher-stdout.log" ]; then
        grep -i -E 'proton|umu|wine|runner' "$dir/launcher-stdout.log" 2>/dev/null | head -n 10 >"$dir/launcher-runner.txt"
    fi

    # 3. the save round-trip
    local added changed removed
    added=$(count_kind ADDED "$dir/saves-diff.txt")
    changed=$(count_kind CHANGED "$dir/saves-diff.txt")
    removed=$(count_kind REMOVED "$dir/saves-diff.txt")
    local backups=0
    grep -q 'backups/' "$dir/saves-diff.txt" 2>/dev/null && backups=1

    # verdicts, stated one at a time so a partial run still says what it proved
    local v_play v_frame v_save overall
    if [ "$have_log" = yes ]; then
        v_play="PASS: the game wrote weavecore.log, so Play started it"
    elif [ "$rc" = 0 ] && [ "$have_ini" = yes ]; then
        v_play="FAIL: the launcher exited 0 but the game wrote no weavecore.log; Play never started it"
    else
        v_play="FAIL: no weavecore.log and the launcher exited $rc; read launcher-stdout.log"
    fi
    if [ -n "$first_frame" ]; then
        v_frame="PASS: $first_frame"
    elif [ "$have_log" = yes ]; then
        v_frame="FAIL: weavecore.log exists but has no '$FIRST_FRAME' line; the game never presented a frame"
    else
        v_frame="INCOMPLETE: no log to read"
    fi
    if [ "$added" -gt 0 ] || [ "$changed" -gt 0 ]; then
        v_save="PASS: $added new and $changed changed file(s) under data/save"
    elif [ "$have_log" = yes ]; then
        v_save="FAIL: the game ran but wrote nothing to data/save; check that fs.save_dir was the launcher folder and that you saved"
    else
        v_save="INCOMPLETE: no game run to judge"
    fi
    case "$v_play$v_frame$v_save" in
        PASS*PASS*PASS*) overall=PASS ;;
        *INCOMPLETE*) overall=INCOMPLETE ;;
        *) overall=FAIL ;;
    esac

    # --- report
    {
        printf '# EmblemWeave Proton validation: %s\n\n' "${dir##*/}"
        printf '**Verdict: %s**\n\n' "$overall"
        printf '| check | result |\n|---|---|\n'
        printf '| Play started the game | %s |\n' "$v_play"
        printf '| First frame presented | %s |\n' "$v_frame"
        printf '| Save round-trip | %s |\n\n' "$v_save"

        printf '## Environment\n\n```\n'
        [ -f "$dir/env.txt" ] && cat "$dir/env.txt"
        printf '```\n\n'

        printf '## 1. Run configuration\n\n'
        if [ "$have_ini" = yes ]; then
            printf '`emblemweave.ini` was written by the launcher; a copy is in this folder.\n\n'
            printf -- '- version that wrote it: `%s`\n' "${built_by:-unknown}"
            printf -- '- `fs.save_dir`: `%s`\n' "${save_dir_raw:-missing}"
            if [ -n "$save_dir_raw" ]; then
                host_save=$(z_to_posix "$save_dir_raw")
                if [ -n "$host_save" ]; then
                    printf -- '- that is `%s` on the host\n' "$host_save"
                    if [ "$host_save" = "$save" ]; then
                        printf -- '- the same folder this harness watched, so an in-game save appears in the diff below\n'
                    else
                        printf -- '- NOT the folder this harness watched (`%s`)\n' "$save"
                        printf -- '- if the save diff below is empty, this path is the first thing to check\n'
                    fi
                else
                    printf -- '- `%s` holds no path, so the game had nowhere to save\n' "$save_dir_raw"
                fi
            else
                printf -- '- `fs.save_dir` is absent from the ini\n'
            fi
        else
            printf 'No `emblemweave.ini` at `%s`: the run configuration was never written.\n' "$play"
        fi
        printf '\n'

        printf '## 2. First frame\n\n'
        if [ -n "$first_frame" ]; then
            printf '```\n%s\n```\n\n' "$first_frame"
            printf 'That line is written by the present path after the first successful `vkQueuePresentKHR`.\n\n'
        elif [ "$have_log" = yes ]; then
            printf 'No `%s` line in the log.\n\n' "$FIRST_FRAME"
        else
            printf 'No `weavecore.log` at `%s`.\n\n' "$log"
        fi
        if [ "$have_log" = yes ]; then
            printf -- '- fps lines: %s\n' "$fps_count"
            [ -n "$fps_last" ] && printf -- '- last fps line: `%s`\n' "$fps_last"
            printf -- '- error-level lines: %s\n' "$err_count"
            if [ "$err_count" -gt 0 ]; then
                printf '\nFirst error lines:\n\n```\n'
                head -n 5 "$dir/weavecore.log.errors.txt" 2>/dev/null
                printf '```\n'
            fi
            printf '\n'
        fi

        printf '## 3. Save round-trip\n\n'
        printf 'Watched `%s` before and after the run.\n\n' "$save"
        printf '| added | changed | removed |\n|---|---|---|\n| %s | %s | %s |\n\n' "$added" "$changed" "$removed"
        if [ -s "$dir/saves-diff.txt" ]; then
            printf '```\n'
            head -n 40 "$dir/saves-diff.txt"
            [ "$(wc -l <"$dir/saves-diff.txt")" -gt 40 ] && printf '... (full list in saves-diff.txt)\n'
            printf '```\n\n'
        fi
        if [ "$backups" -eq 1 ]; then
            printf 'A `backups/` entry changed. That means an import or backup ran during the session; say so when you report, because it is not a plain in-game save.\n\n'
        fi

        printf '## Launcher\n\n'
        printf -- '- exit code: `%s`\n' "$rc"
        if [ -s "$dir/launcher-runner.txt" ]; then
            printf -- '- runner lines from the launcher output:\n\n```\n'
            cat "$dir/launcher-runner.txt"
            printf '```\n'
        fi
        printf '\n'

        printf '## What this does not prove\n\n'
        printf 'A pass covers Play, presentation and one save. It says nothing about audio, controller input, frame pacing over a long session, or Steam Deck Game Mode.\n\n'
        printf '`emblemweave.ini`, `weavecore.log` and this report contain your local folder paths. Read them before attaching them anywhere public.\n'
    } >"$report"

    # --- bundle
    local bundle=$dir.tar.gz
    tar -czf "$bundle" -C "$(dirname -- "$dir")" "$(basename -- "$dir")" 2>/dev/null ||
        say "note: could not write $bundle; the folder itself is complete"

    blank
    rule
    say "Play started:   $v_play"
    say "First frame:    $v_frame"
    say "Save round-trip:$v_save"
    rule
    say "Verdict: $overall"
    say "report:  $report"
    [ -f "$bundle" ] && say "bundle:  $bundle"
    blank
    say "Attach the bundle to the Linux port issue, or paste the three result lines and the first-frame line."

    [ "$overall" = PASS ] && return 0
    return 1
}

# --- self-test ---------------------------------------------------------------
# Exercises the collectors and the verdicts on fabricated data, so the harness
# can be checked on a machine with no Steam. Never touches a real install.

self_test() {
    local t
    t=$(mktemp -d) || die "mktemp failed"
    local ok=0
    local cases='pass noframe nosave'
    local case_name

    for case_name in $cases; do
        local d=$t/$case_name
        mkdir -p "$d/install/data/play" "$d/install/data/save/000"
        : >"$d/install/data/save/000/Global"
        printf '0\n' >"$d/exit-code"
        printf 'kernel: test\n' >"$d/env.txt"
        {
            printf '[log]\npath = weavecore.log\n[fs]\nexefs = Z:\\game\\exefs\nromfs = Z:\\game\\romfs\n'
            printf 'save_dir = Z:%s\n[engine]\nbuilt_by = 0.0.0-test\n' "$(sed 's#/#\\#g' <<<"$d/install/data/save")"
        } >"$d/install/data/play/emblemweave.ini"
        printf '[  0.100000 I t1 gfx] gfx: swapchain 1280x720\n' >"$d/install/data/play/weavecore.log"
        # The before manifest is the real pre-run state, so an untouched folder
        # must not look like a save. Only `Auto` is written by the notional game.
        manifest "$d/install/data/save" >"$d/saves-before.txt"
        if [ "$case_name" != noframe ]; then
            printf '[  1.250000 I t1 nvn-render] gfx: first frame presented: 1280x720, format 44, present mode immediate, frame 1\n' \
                >>"$d/install/data/play/weavecore.log"
            printf '[  2.250000 I t1 nvn-render] gfx: fps 60.0, present pass GPU 2.100 ms avg\n' \
                >>"$d/install/data/play/weavecore.log"
        fi
        if [ "$case_name" != nosave ]; then
            printf 'save-written\n' >"$d/install/data/save/000/Auto"
        fi

        collect "$d" >/dev/null 2>&1
        local want got
        case "$case_name" in
            pass) want=PASS ;;
            noframe|nosave) want=FAIL ;;
        esac
        got=$(sed -n 's/^\*\*Verdict: \(.*\)\*\*$/\1/p' "$d/report.md")
        if [ "$got" = "$want" ] && [ -f "$d/emblemweave.ini" ]; then
            say "self-test $case_name: ok ($got)"
        else
            say "self-test $case_name: FAILED (wanted $want, got '${got:-nothing}')"
            ok=1
        fi
    done

    # A log with the frame line must produce it verbatim in the report.
    if grep -q 'first frame presented: 1280x720, format 44' "$t/pass/report.md"; then
        say "self-test frame line: ok"
    else
        say "self-test frame line: FAILED"
        ok=1
    fi

    # A launcher that is already running must stop `run` before it creates anything: exit 2, no report directory. The fake is
    # a copy of sh under the launcher's name running a slow loop, so /proc/<pid>/comm is what the guard looks for and it stays
    # alive for the whole check; nothing here touches a real install or the real data folder.
    local fake=$t/already-running
    mkdir -p "$fake/install"
    if [ ! -d /proc/1 ] || [ -z "$(command -v sh 2>/dev/null)" ]; then
        say "self-test already-running: skipped (needs /proc and a shell)"
    elif ! cp "$(command -v sh)" "$fake/EmblemWeave" 2>/dev/null; then
        say "self-test already-running: skipped (cannot copy the shell binary)"
    else
        "$fake/EmblemWeave" -c 'while :; do sleep 1; done' &
        local fake_pid=$!
        local i
        for i in 1 2 3 4 5 6 7 8 9 10; do
            [ "$(cat "/proc/$fake_pid/comm" 2>/dev/null)" = EmblemWeave ] && break
            sleep 0.1
        done
        bash "$0" run --install "$fake/install" --out "$fake/out" >"$fake/output.txt" 2>&1
        local rc=$?
        kill "$fake_pid" 2>/dev/null
        wait "$fake_pid" 2>/dev/null
        if [ "$rc" -eq 2 ] && [ ! -e "$fake/out" ] && grep -q 'already running' "$fake/output.txt"; then
            say "self-test already-running: ok (exit 2, no report)"
        else
            say "self-test already-running: FAILED (exit $rc, report $([ -e "$fake/out" ] && echo written || echo absent), message $([ -s "$fake/output.txt" ] && echo present || echo missing))"
            ok=1
        fi
    fi

    rm -rf -- "$t"
    return "$ok"
}

# --- main --------------------------------------------------------------------

case "$MODE" in
    self-test)
        self_test
        ;;
    preflight)
        preflight
        ;;
    collect)
        target=${POSITIONAL:-$OUT}
        [ -n "$target" ] && [ -d "$target" ] || die "collect needs the report directory created by a run"
        collect "$target"
        ;;
    run)
        # Refuse before anything is created or collected: with another launcher open, a failure in this run could just as
        # easily belong to that one, and a report saying Play failed would be wrong.
        running=$(running_launchers)
        if [ -n "$running" ]; then
            warn "an EmblemWeave launcher is already running:"
            while IFS=$'\t' read -r pid name exe; do
                printf '  pid %s  %s  %s\n' "$pid" "$name" "$exe" >&2
            done <<<"$running"
            warn "close it and run this again. The harness would start a second copy with its own data folder, but the two"
            warn "would share the Proton prefix and the engine's cache folders, so a failure could belong to either one."
            warn "nothing was started and no report was written."
            exit 2
        fi
        prepare_out
        preflight >"$OUT/env.txt" 2>&1
        pf=$?
        cat "$OUT/env.txt"
        if [ "$pf" -ne 0 ]; then
            blank
            die "preflight found problems (listed above); fix them, or run 'preflight' alone to read the detail"
        fi
        snapshot_before
        launch || say "the launcher exited with code $(cat "$OUT/exit-code" 2>/dev/null); collecting the evidence anyway"
        collect "$OUT"
        ;;
esac
