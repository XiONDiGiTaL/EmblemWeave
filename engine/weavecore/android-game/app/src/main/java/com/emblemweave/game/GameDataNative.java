// SPDX-License-Identifier: GPL-3.0-or-later
// JNI entry points for game-data import. They live in libmain.so (native/src/import_android.cpp)
// and reuse the runtime's nxrt::nup reader and NSO header rules. The paths passed here are
// app-private ASCII paths or /proc/self/fd/<N>; display names never cross JNI.
package com.emblemweave.game;

final class GameDataNative {
    static {
        System.loadLibrary("main");
    }

    private GameDataNative() {
    }

    /** Opens a .nup package through nxrt::nup and returns a JSON summary. */
    static native String inspectNup(String nupPath);

    /** Copies the .nup ExeFS into destDir, checking every path and write. Returns JSON. */
    static native String extractNupExefs(String nupPath, String destDir);

    /** Runs the game-data checks on a staged folder (exefs/ plus romfs or romfs.nup). Returns JSON. */
    static native String validateGameData(String gameDir);

    /** Closes a detached descriptor owned by the import screen. */
    static native void closeFd(int fd);
}
