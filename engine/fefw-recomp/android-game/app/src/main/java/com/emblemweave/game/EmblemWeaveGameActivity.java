// SPDX-License-Identifier: GPL-3.0-or-later
// SDLActivity host for the fefw-recomp Android runtime + graphics shell. It is deliberately separate from the Rust launcher
// shell (android/, com.emblemweave.android): a different package, native library and Gradle project.
//
// On-screen touch controls are drawn above SDLSurface by TouchControlsView and drive an Android-only SDL virtual gamepad
// (TouchPadNative). They are hidden and the virtual pad is detached while a physical controller is connected or the
// activity is paused, so the existing platform gamepad path only sees the physical controller in that case.
package com.emblemweave.game;

import android.app.AlertDialog;
import android.content.Context;
import android.hardware.input.InputManager;
import android.os.Bundle;
import android.os.Handler;
import android.os.Looper;
import android.util.Log;
import android.view.InputDevice;
import android.view.ViewGroup;
import android.widget.RelativeLayout;

import org.json.JSONObject;
import org.libsdl.app.SDLActivity;

public class EmblemWeaveGameActivity extends SDLActivity implements TouchControlsView.Listener {
    private static final String TAG = "EmblemWeaveGame";
    private static final long TOUCH_PAD_RETRY_MS = 150;

    private final Handler handler = new Handler(Looper.getMainLooper());
    private InputManager inputManager;
    private TouchControlsView touchControls;
    private boolean resumed;
    private boolean destroyed;
    private boolean gpuBlocked;
    private boolean hasPhysicalController;

    private final InputManager.InputDeviceListener deviceListener = new InputManager.InputDeviceListener() {
        @Override
        public void onInputDeviceAdded(int deviceId) {
            refreshControllerState();
        }

        @Override
        public void onInputDeviceRemoved(int deviceId) {
            refreshControllerState();
        }

        @Override
        public void onInputDeviceChanged(int deviceId) {
            refreshControllerState();
        }
    };

    /**
     * SDL initializes the joystick/gamepad subsystem inside platform::init(), after this activity
     * has resumed. Retry setActive(true) until the Android-only virtual pad could be attached.
     */
    private final Runnable touchPadRetry = new Runnable() {
        @Override
        public void run() {
            if (destroyed || !wantTouchControls()) {
                return;
            }
            TouchPadNative.setActive(true);
            if (!TouchPadNative.isReady()) {
                handler.postDelayed(this, TOUCH_PAD_RETRY_MS);
            }
        }
    };

    // SDL3 is linked statically into libmain.so together with nxrt and nxrt_gfx, so only "main" is loaded. SDLActivity then
    // calls SDL_main() in that library (the default getMainSharedObject/getMainFunction use the last library and "SDL_main").
    @Override
    protected String[] getLibraries() {
        return new String[] { "main" };
    }

    @Override
    protected void onCreate(Bundle savedInstanceState) {
        super.onCreate(savedInstanceState);
        final JSONObject gpu = GpuCapabilityNative.probeReport();
        if (!gpu.optBoolean("ok", false)) {
            gpuBlocked = true;
            String detail = gpu.optString("diagnostic", gpu.optString("error", "Vulkan 1.3 is not available on this device."));
            Log.e(TAG, "GPU capability check failed: " + gpu.optString("error", "Vulkan 1.3 is unavailable"));
            new AlertDialog.Builder(this)
                    .setTitle("Cannot start the game")
                    .setMessage(detail)
                    .setCancelable(false)
                    .setPositiveButton("Close", (dialog, which) -> finish())
                    .show();
            return;
        }
        inputManager = (InputManager) getSystemService(Context.INPUT_SERVICE);
        touchControls = new TouchControlsView(this);
        touchControls.setListener(this);
        if (mLayout != null) {
            RelativeLayout.LayoutParams lp = new RelativeLayout.LayoutParams(
                    ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.MATCH_PARENT);
            mLayout.addView(touchControls, lp);
        } else {
            Log.w(TAG, "SDLActivity layout is missing; touch controls were not attached");
        }
        refreshControllerState();
    }

    // SDLActivity starts the native thread from its lifecycle/surface callbacks. When the GPU check failed, this
    // hook stops SDL_main from starting while all Activity lifecycle supercalls still run normally.
    @Override
    protected boolean canStartNativeThread() {
        return !gpuBlocked;
    }

    @Override
    protected void onResume() {
        super.onResume();
        if (gpuBlocked) {
            return;
        }
        resumed = true;
        if (inputManager != null) {
            try {
                inputManager.registerInputDeviceListener(deviceListener, handler);
            } catch (RuntimeException e) {
                Log.w(TAG, "could not register the input device listener", e);
            }
        }
        refreshControllerState();
    }

    @Override
    protected void onPause() {
        resumed = false;
        handler.removeCallbacks(touchPadRetry);
        if (!gpuBlocked) {
            if (inputManager != null) {
                try {
                    inputManager.unregisterInputDeviceListener(deviceListener);
                } catch (RuntimeException e) {
                    Log.w(TAG, "could not unregister the input device listener", e);
                }
            }
            if (touchControls != null) {
                touchControls.onHostPause();
            }
            TouchPadNative.setActive(false);
        }
        super.onPause();
    }

    @Override
    protected void onDestroy() {
        destroyed = true;
        handler.removeCallbacks(touchPadRetry);
        if (inputManager != null) {
            try {
                inputManager.unregisterInputDeviceListener(deviceListener);
            } catch (RuntimeException ignored) {
                // Already unregistered in onPause.
            }
        }
        if (touchControls != null) {
            touchControls.shutdown();
            touchControls = null;
        }
        super.onDestroy();
    }

    @Override
    public void onWindowFocusChanged(boolean hasFocus) {
        super.onWindowFocusChanged(hasFocus);
        if (!gpuBlocked && !hasFocus && touchControls != null) {
            // Do not leave a virtual button or stick held while a system window or the settings dialog has focus.
            touchControls.releaseAllInput();
        }
    }

    @Override
    public void onTouchConfigChanged() {
        refreshControllerState();
    }

    private boolean wantTouchControls() {
        return resumed && !hasPhysicalController && touchControls != null && touchControls.getConfig().enabled;
    }

    private void refreshControllerState() {
        String physical = physicalControllerName();
        boolean now = physical != null;
        if (now != hasPhysicalController) {
            hasPhysicalController = now;
            if (now) {
                Log.i(TAG, "Physical controller connected (" + physical + "): hiding touch controls");
            } else {
                Log.i(TAG, "Physical controller disconnected: touch controls available again");
            }
        }
        applyOverlayState();
    }

    private void applyOverlayState() {
        if (touchControls == null || destroyed) {
            return;
        }
        boolean want = wantTouchControls();
        if (!want) {
            handler.removeCallbacks(touchPadRetry);
            touchControls.setOverlayActive(false);
            TouchPadNative.setActive(false);
            return;
        }
        touchControls.setOverlayActive(true);
        TouchPadNative.setActive(true);
        handler.removeCallbacks(touchPadRetry);
        if (!TouchPadNative.isReady()) {
            handler.postDelayed(touchPadRetry, TOUCH_PAD_RETRY_MS);
        }
    }

    /**
     * Returns the name of a connected physical gamepad/joystick, or null when only the touchscreen
     * and other non-controller devices are present. SDL's Android joystick driver sees the same
     * devices. The app's virtual pad is native SDL state, not an Android InputDevice.
     */
    private String physicalControllerName() {
        if (inputManager == null) {
            return null;
        }
        int[] ids;
        try {
            ids = inputManager.getInputDeviceIds();
        } catch (RuntimeException e) {
            return null;
        }
        if (ids == null) {
            return null;
        }
        for (int id : ids) {
            InputDevice device;
            try {
                device = inputManager.getInputDevice(id);
            } catch (RuntimeException e) {
                continue;
            }
            if (device == null) {
                continue;
            }
            int sources = device.getSources();
            boolean gamepad = (sources & InputDevice.SOURCE_GAMEPAD) == InputDevice.SOURCE_GAMEPAD;
            boolean joystick = (sources & InputDevice.SOURCE_CLASS_JOYSTICK) != 0;
            if (gamepad || joystick) {
                String name = device.getName();
                return name != null && !name.isEmpty() ? name : "controller";
            }
        }
        return null;
    }
}
