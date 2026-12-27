package com.emblemweave.android;

import com.google.androidgamesdk.GameActivity;

/**
 * EmblemWeave's launcher Activity.
 *
 * GameActivity is the android-activity/winit GameActivity base class: onCreate
 * loads {@code libemblemweave_android.so} (the Rust cdylib named in the manifest
 * meta-data) and calls its {@code android_main} entry point on a native thread.
 */
public class MainActivity extends GameActivity {
    static {
        // Load the NDK-built runtime platform layer into this process. The Rust
        // shell also dlopens it by soname from the same app namespace.
        System.loadLibrary("fefw_rt");
    }
}
