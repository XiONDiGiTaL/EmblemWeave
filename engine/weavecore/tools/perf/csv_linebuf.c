/* SPDX-License-Identifier: GPL-3.0-or-later
 * Line-buffer CSV files opened for writing by a child process.
 *
 * The Linux deadline path ends weavecore with _Exit(124), which skips stdio buffer
 * flushes.  scene_bench wall mode needs the frame CSV rows written up to the
 * deadline, and the engine has no CSV flush hook.  Preload this helper for the
 * capture process (it does not change the engine):
 *
 *   cc -shared -fPIC -O2 tools/perf/csv_linebuf.c -o /tmp/ew-csv-linebuf.so -ldl
 *   LD_PRELOAD=/tmp/ew-csv-linebuf.so python3 -I tools/perf/baseline_bench.py ...
 *
 * Only files whose path ends in ".csv" and whose mode contains 'w' or 'a' get
 * line buffering; every other stdio stream is left unchanged.
 */
#define _GNU_SOURCE
#include <dlfcn.h>
#include <stdio.h>
#include <string.h>

static void maybe_linebuf(FILE* stream, const char* path, const char* mode) {
    if (stream == NULL || path == NULL || mode == NULL) return;
    const size_t path_len = strlen(path);
    if (path_len < 4 || strcmp(path + path_len - 4, ".csv") != 0) return;
    if (strchr(mode, 'w') == NULL && strchr(mode, 'a') == NULL) return;
    setvbuf(stream, NULL, _IOLBF, 0);
}

FILE* fopen(const char* path, const char* mode) {
    static FILE* (*real_fopen)(const char*, const char*);
    if (real_fopen == NULL) real_fopen = (FILE* (*)(const char*, const char*))dlsym(RTLD_NEXT, "fopen");
    if (real_fopen == NULL) return NULL;
    FILE* stream = real_fopen(path, mode);
    maybe_linebuf(stream, path, mode);
    return stream;
}

FILE* fopen64(const char* path, const char* mode) {
    static FILE* (*real_fopen64)(const char*, const char*);
    if (real_fopen64 == NULL) real_fopen64 = (FILE* (*)(const char*, const char*))dlsym(RTLD_NEXT, "fopen64");
    if (real_fopen64 == NULL) return fopen(path, mode);
    FILE* stream = real_fopen64(path, mode);
    maybe_linebuf(stream, path, mode);
    return stream;
}
