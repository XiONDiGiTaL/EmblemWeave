package com.emblemweave.android;

import android.content.Intent;
import android.os.Bundle;

import com.emblemweave.saf.SafBridge;
import com.google.androidgamesdk.GameActivity;

/**
 * EmblemWeave's launcher Activity.
 *
 * GameActivity is the android-activity/winit GameActivity base class: onCreate
 * loads {@code libemblemweave_android.so} (the Rust cdylib named in the manifest
 * meta-data) and calls its {@code android_main} entry point on a native thread.
 *
 * The embSaf* methods are called from the Rust shell through JNI. They forward
 * to the shared {@link SafBridge}, which owns the Storage Access Framework
 * picker, saved URI permissions, seekable .nup access and folder staging.
 */
public class MainActivity extends GameActivity {
    static {
        // Load the NDK-built runtime platform layer into this process. The Rust
        // shell also dlopens it by soname from the same app namespace.
        System.loadLibrary("weavecore");
    }

    private SafBridge saf;

    @Override
    protected void onCreate(Bundle savedInstanceState) {
        // Create the bridge before super.onCreate: GameActivity starts the
        // native thread there, and the Rust shell polls the bridge at startup.
        saf = new SafBridge(this, "EmblemWeave");
        super.onCreate(savedInstanceState);
    }

    @Override
    protected void onActivityResult(int requestCode, int resultCode, Intent data) {
        super.onActivityResult(requestCode, resultCode, data);
        if (saf != null) {
            saf.onActivityResult(requestCode, resultCode, data);
        }
    }

    @Override
    protected void onDestroy() {
        if (saf != null) {
            saf.shutdown();
        }
        super.onDestroy();
    }

    public void embSafPick(int kind) {
        if (saf != null) {
            saf.pick(kind);
        }
    }

    public void embSafOpenFile(String uri) {
        if (saf != null) {
            saf.openSavedFile(uri);
        }
    }

    public void embSafAckFile() {
        if (saf != null) {
            saf.ackFile();
        }
    }

    public String embSafPoll() {
        if (saf == null) {
            return "{\"state\":\"error\",\"error\":\"The document bridge is not ready.\"}";
        }
        return saf.poll();
    }

    public void embSafScanFolder(String uri) {
        if (saf != null) {
            saf.scanFolder(uri);
        }
    }

    public void embSafStageFolder(String uri, String dest) {
        if (saf != null) {
            saf.stageFolder(uri, dest);
        }
    }

    public void embSafCancel() {
        if (saf != null) {
            saf.cancel();
        }
    }

    public void embSafRelease(String uri) {
        if (saf != null) {
            saf.releasePersisted(uri);
        }
    }
}
