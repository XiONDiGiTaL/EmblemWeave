// SPDX-License-Identifier: GPL-3.0-or-later
// SDLActivity host for the fefw-recomp Android runtime + graphics shell. It is deliberately separate from the Rust launcher
// shell (android/, com.emblemweave.android): a different package, native library and Gradle project.
package com.emblemweave.game;

import org.libsdl.app.SDLActivity;

public class EmblemWeaveGameActivity extends SDLActivity {
    // SDL3 is linked statically into libmain.so together with nxrt and nxrt_gfx, so only "main" is loaded. SDLActivity then
    // calls SDL_main() in that library (the default getMainSharedObject/getMainFunction use the last library and "SDL_main").
    @Override
    protected String[] getLibraries() {
        return new String[] { "main" };
    }
}
