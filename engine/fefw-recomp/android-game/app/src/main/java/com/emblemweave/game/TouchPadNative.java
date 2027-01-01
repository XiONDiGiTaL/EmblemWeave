// SPDX-License-Identifier: GPL-3.0-or-later
// JNI bridge from the on-screen touch controls to the Android-only SDL virtual gamepad
// (native/src/touch_android.cpp). Touch controls drive a virtual Xbox-layout pad so the existing
// platform gamepad path, pad mapping and prompt style settings work unchanged.
package com.emblemweave.game;

final class TouchPadNative {
    // Control ids shared with native/src/touch_android.cpp.
    static final int CONTROL_SOUTH = 0;       // A (bottom face button)
    static final int CONTROL_EAST = 1;        // B (right face button)
    static final int CONTROL_WEST = 2;        // X (left face button)
    static final int CONTROL_NORTH = 3;       // Y (top face button)
    static final int CONTROL_BACK = 4;        // Minus
    static final int CONTROL_START = 5;       // Plus
    static final int CONTROL_LEFT_STICK = 6;  // L3
    static final int CONTROL_RIGHT_STICK = 7; // R3
    static final int CONTROL_LEFT_SHOULDER = 8;   // L
    static final int CONTROL_RIGHT_SHOULDER = 9;  // R
    static final int CONTROL_LEFT_TRIGGER = 10;   // ZL
    static final int CONTROL_RIGHT_TRIGGER = 11;  // ZR
    static final int CONTROL_DPAD_UP = 12;
    static final int CONTROL_DPAD_DOWN = 13;
    static final int CONTROL_DPAD_LEFT = 14;
    static final int CONTROL_DPAD_RIGHT = 15;
    static final int CONTROL_COUNT = 16;

    private TouchPadNative() {
    }

    static boolean isReady() {
        return nativeIsReady();
    }

    static void setButton(int control, boolean down) {
        nativeSetButton(control, down);
    }

    static void setStick(int stick, float x, float y) {
        nativeSetStick(stick, x, y);
    }

    /** Enables or detaches the virtual gamepad. Safe before SDL has initialized the joystick subsystem. */
    static void setActive(boolean active) {
        nativeSetActive(active);
    }

    /** Releases every held button and centers both sticks. */
    static void reset() {
        nativeReset();
    }

    private static native boolean nativeIsReady();

    private static native void nativeSetButton(int control, boolean down);

    private static native void nativeSetStick(int stick, float x, float y);

    private static native void nativeSetActive(boolean active);

    private static native void nativeReset();
}
