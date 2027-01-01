// SPDX-License-Identifier: GPL-3.0-or-later
// On-screen touch controls drawn over SDLSurface. Touches that start on a control are consumed
// and translated into virtual gamepad state (TouchPadNative); touches elsewhere return false so
// SDLSurface receives them as before. A TOUCH pill opens a settings dialog; "Move controls..."
// enters drag-to-reposition edit mode.
package com.emblemweave.game;

import android.app.AlertDialog;
import android.content.Context;
import android.graphics.Canvas;
import android.graphics.Insets;
import android.graphics.Paint;
import android.graphics.Path;
import android.graphics.RectF;
import android.graphics.Typeface;
import android.os.Build;
import android.util.SparseArray;
import android.view.MotionEvent;
import android.view.View;
import android.view.WindowInsets;
import android.widget.Button;
import android.widget.CheckBox;
import android.widget.LinearLayout;
import android.widget.ScrollView;
import android.widget.SeekBar;
import android.widget.TextView;

final class TouchControlsView extends View {
    interface Listener {
        void onTouchConfigChanged();
    }

    private static final int COLOR_ACCENT = 0xFF3F7FE8;
    private static final int COLOR_ACCENT_BRIGHT = 0xFF8AB8FF;
    private static final int COLOR_DARK = 0xFF081838;
    private static final int COLOR_TEXT = 0xFFFFFFFF;
    private static final int COLOR_EDIT = 0xFFFFD166;
    private static final int COLOR_DIALOG_TEXT = 0xFFF2F5FF;

    private static final int ROLE_BUTTON = 1;
    private static final int ROLE_DPAD = 2;
    private static final int ROLE_LEFT_STICK = 3;
    private static final int ROLE_RIGHT_STICK = 4;
    private static final int ROLE_SETTINGS = 5;

    private static final int FACE_SOUTH = 0;
    private static final int FACE_EAST = 1;
    private static final int FACE_WEST = 2;
    private static final int FACE_NORTH = 3;
    private static final int[] FACE_CONTROLS = {
            TouchPadNative.CONTROL_SOUTH, TouchPadNative.CONTROL_EAST,
            TouchPadNative.CONTROL_WEST, TouchPadNative.CONTROL_NORTH
    };
    private static final String[] FACE_LABELS = {"A", "B", "X", "Y"};

    private static final String[] SHOULDER_KEYS = {
            TouchControlsConfig.ZL, TouchControlsConfig.L, TouchControlsConfig.R, TouchControlsConfig.ZR
    };
    private static final int[] SHOULDER_CONTROLS = {
            TouchPadNative.CONTROL_LEFT_TRIGGER, TouchPadNative.CONTROL_LEFT_SHOULDER,
            TouchPadNative.CONTROL_RIGHT_SHOULDER, TouchPadNative.CONTROL_RIGHT_TRIGGER
    };
    private static final String[] SHOULDER_LABELS = {"ZL", "L", "R", "ZR"};

    // D-pad mask bit order: left, right, up, down.
    private static final int[] DPAD_CONTROLS = {
            TouchPadNative.CONTROL_DPAD_LEFT, TouchPadNative.CONTROL_DPAD_RIGHT,
            TouchPadNative.CONTROL_DPAD_UP, TouchPadNative.CONTROL_DPAD_DOWN
    };

    private interface IntSetter {
        void set(int value);
    }

    private static final class Pointer {
        int role;
        int control;
        boolean pressed;
        int dpadMask;
    }

    private final TouchControlsConfig config;
    private Listener listener;

    private final Paint fillPaint = new Paint(Paint.ANTI_ALIAS_FLAG);
    private final Paint strokePaint = new Paint(Paint.ANTI_ALIAS_FLAG);
    private final Paint textPaint = new Paint(Paint.ANTI_ALIAS_FLAG);
    private final RectF tmpRect = new RectF();
    private final Path tmpPath = new Path();

    private final SparseArray<Pointer> pointers = new SparseArray<>();
    private final int[] buttonHolds = new int[TouchPadNative.CONTROL_COUNT];

    private float leftStickX;
    private float leftStickY;
    private float rightStickX;
    private float rightStickY;
    private int leftStickPointer = -1;
    private int rightStickPointer = -1;

    private int insetLeft;
    private int insetTop;
    private int insetRight;
    private int insetBottom;

    private boolean editMode;
    private String dragKey;
    private int dragPointer = -1;
    private float dragOffsetX;
    private float dragOffsetY;
    private int editSettingsPointer = -1;

    private boolean dialogShowing;
    private boolean enterEditAfterDismiss;
    private boolean destroyed;
    private AlertDialog settingsDialog;

    TouchControlsView(Context context) {
        super(context);
        config = TouchControlsConfig.load(context);
        setWillNotDraw(false);
        setFocusable(false);
        setClickable(false);
        fillPaint.setStyle(Paint.Style.FILL);
        strokePaint.setStyle(Paint.Style.STROKE);
        strokePaint.setStrokeCap(Paint.Cap.ROUND);
        strokePaint.setStrokeJoin(Paint.Join.ROUND);
        textPaint.setTextAlign(Paint.Align.CENTER);
        textPaint.setTypeface(Typeface.DEFAULT_BOLD);
    }

    void setListener(Listener listener) {
        this.listener = listener;
    }

    TouchControlsConfig getConfig() {
        return config;
    }

    private void notifyConfigChanged() {
        invalidate();
        if (listener != null && !destroyed) {
            listener.onTouchConfigChanged();
        }
    }

    void saveConfig() {
        if (!destroyed) {
            config.save(getContext());
        }
    }

    /** Hides/shows the overlay and releases all held input when it becomes inactive. */
    void setOverlayActive(boolean active) {
        if (!active) {
            releaseAllInput(true);
            if (editMode) {
                editMode = false;
                dragKey = null;
                dragPointer = -1;
                editSettingsPointer = -1;
                saveConfig();
            }
        }
        setVisibility(active ? VISIBLE : GONE);
        invalidate();
    }

    void releaseAllInput() {
        releaseAllInput(true);
    }

    private void releaseAllInput(boolean resetNative) {
        pointers.clear();
        for (int i = 0; i < buttonHolds.length; ++i) {
            buttonHolds[i] = 0;
        }
        leftStickPointer = -1;
        rightStickPointer = -1;
        leftStickX = 0f;
        leftStickY = 0f;
        rightStickX = 0f;
        rightStickY = 0f;
        if (resetNative) {
            TouchPadNative.reset();
        }
        invalidate();
    }

    void onHostPause() {
        releaseAllInput(true);
        if (editMode) {
            editMode = false;
            dragKey = null;
            dragPointer = -1;
            editSettingsPointer = -1;
            saveConfig();
        }
    }

    void shutdown() {
        destroyed = true;
        if (settingsDialog != null) {
            settingsDialog.dismiss();
            settingsDialog = null;
        }
        dialogShowing = false;
        releaseAllInput(false);
    }

    // ---- window insets and coordinates ------------------------------------------------------------

    @Override
    public void onAttachedToWindow() {
        super.onAttachedToWindow();
        requestApplyInsets();
    }

    @Override
    @SuppressWarnings("deprecation")
    public WindowInsets onApplyWindowInsets(WindowInsets insets) {
        int l = 0;
        int t = 0;
        int r = 0;
        int b = 0;
        if (Build.VERSION.SDK_INT >= 30) {
            Insets bars = insets.getInsets(WindowInsets.Type.systemBars() | WindowInsets.Type.displayCutout());
            l = bars.left;
            t = bars.top;
            r = bars.right;
            b = bars.bottom;
        } else {
            l = insets.getSystemWindowInsetLeft();
            t = insets.getSystemWindowInsetTop();
            r = insets.getSystemWindowInsetRight();
            b = insets.getSystemWindowInsetBottom();
        }
        if (l != insetLeft || t != insetTop || r != insetRight || b != insetBottom) {
            insetLeft = l;
            insetTop = t;
            insetRight = r;
            insetBottom = b;
            invalidate();
        }
        return insets;
    }

    private float safeWidth() {
        return Math.max(1f, getWidth() - insetLeft - insetRight);
    }

    private float safeHeight() {
        return Math.max(1f, getHeight() - insetTop - insetBottom);
    }

    private float unit() {
        return Math.min(safeWidth(), safeHeight());
    }

    private float px(String key) {
        float[] p = config.positions.get(key);
        if (p == null) {
            p = TouchControlsConfig.defaultPosition(key);
        }
        float nx = config.mirror ? 1f - p[0] : p[0];
        return insetLeft + nx * safeWidth();
    }

    private float py(String key) {
        float[] p = config.positions.get(key);
        if (p == null) {
            p = TouchControlsConfig.defaultPosition(key);
        }
        return insetTop + p[1] * safeHeight();
    }

    private float stickRadius(boolean right) {
        return (right ? 0.140f : 0.155f) * unit() * config.scale;
    }

    private float stickKnobRadius(boolean right) {
        return (right ? 0.056f : 0.062f) * unit() * config.scale;
    }

    private float clusterRadius() {
        return 0.095f * unit() * config.scale;
    }

    private float faceRadius() {
        return 0.047f * unit() * config.scale;
    }

    private float pillHalfWidth() {
        return 0.0575f * unit() * config.scale;
    }

    private float pillHalfHeight() {
        return 0.033f * unit() * config.scale;
    }

    private float roundRadius() {
        return 0.037f * unit() * config.scale;
    }

    private float dpadCell() {
        return 0.062f * unit() * config.scale;
    }

    private float settingsWidth() {
        return 0.20f * unit();
    }

    private float settingsHeight() {
        return 0.068f * unit();
    }

    private float settingsCx() {
        return insetLeft + safeWidth() * 0.5f;
    }

    private float settingsCy() {
        return insetTop + safeHeight() * 0.945f;
    }

    private float faceX(int pos) {
        float cx = px(TouchControlsConfig.FACE);
        if (pos == FACE_EAST) return cx + clusterRadius();
        if (pos == FACE_WEST) return cx - clusterRadius();
        return cx;
    }

    private float faceY(int pos) {
        float cy = py(TouchControlsConfig.FACE);
        if (pos == FACE_SOUTH) return cy + clusterRadius();
        if (pos == FACE_NORTH) return cy - clusterRadius();
        return cy;
    }

    private void shoulderRect(String key, RectF out) {
        float cx = px(key);
        float cy = py(key);
        float hw = pillHalfWidth();
        float hh = pillHalfHeight();
        out.set(cx - hw, cy - hh, cx + hw, cy + hh);
    }

    private boolean insideSettingsPill(float x, float y) {
        float hw = settingsWidth() * 0.5f + Math.max(4f, unit() * 0.012f);
        float hh = settingsHeight() * 0.5f + Math.max(4f, unit() * 0.012f);
        return Math.abs(x - settingsCx()) <= hw && Math.abs(y - settingsCy()) <= hh;
    }

    private static float dist2(float x1, float y1, float x2, float y2) {
        float dx = x1 - x2;
        float dy = y1 - y2;
        return dx * dx + dy * dy;
    }

    private static float clamp(float v, float lo, float hi) {
        return Math.max(lo, Math.min(hi, v));
    }

    // ---- drawing ----------------------------------------------------------------------------------

    private float op() {
        return clamp(config.opacity, 0.20f, 1.00f);
    }

    private static int withAlpha(float alpha, int rgb) {
        int a = Math.round(clamp(alpha, 0f, 1f) * 255f);
        return (a << 24) | (rgb & 0x00FFFFFF);
    }

    private int fillColor(boolean pressed) {
        float base = op();
        if (pressed) {
            return withAlpha(Math.min(1f, base * 1.18f) * 0.84f, COLOR_ACCENT_BRIGHT);
        }
        return withAlpha(base * 0.44f, COLOR_ACCENT);
    }

    private int strokeColor(boolean pressed) {
        float base = op();
        if (pressed) {
            return withAlpha(Math.min(1f, base * 1.35f), COLOR_TEXT);
        }
        return withAlpha(Math.min(1f, base * 0.98f), COLOR_ACCENT_BRIGHT);
    }

    private int textColor() {
        return withAlpha(Math.min(1f, op() * 1.45f), COLOR_TEXT);
    }

    private int darkFillColor() {
        return withAlpha(op() * 0.48f, COLOR_DARK);
    }

    private boolean isControlVisible(String key) {
        if (TouchControlsConfig.DPAD.equals(key)) {
            return config.showDpad;
        }
        if (TouchControlsConfig.L3.equals(key) || TouchControlsConfig.R3.equals(key)) {
            return config.showStickClicks;
        }
        return true;
    }

    @Override
    protected void onDraw(Canvas canvas) {
        super.onDraw(canvas);
        if (getWidth() <= 0 || getHeight() <= 0) {
            return;
        }
        if (!config.enabled && !editMode) {
            return;
        }
        strokePaint.setStrokeWidth(Math.max(2f, unit() * 0.0045f));
        textPaint.setTypeface(Typeface.DEFAULT_BOLD);

        drawStick(canvas, TouchControlsConfig.MOVE, false, leftStickX, leftStickY, leftStickPointer >= 0);
        drawStick(canvas, TouchControlsConfig.LOOK, true, rightStickX, rightStickY, rightStickPointer >= 0);
        if (config.showDpad) {
            drawDpad(canvas);
        }
        for (int i = 0; i < SHOULDER_KEYS.length; ++i) {
            drawShoulder(canvas, SHOULDER_KEYS[i], SHOULDER_LABELS[i], SHOULDER_CONTROLS[i]);
        }
        drawRoundButton(canvas, TouchControlsConfig.MINUS, "-", TouchPadNative.CONTROL_BACK);
        drawRoundButton(canvas, TouchControlsConfig.PLUS, "+", TouchPadNative.CONTROL_START);
        for (int pos = 0; pos < 4; ++pos) {
            drawFaceButton(canvas, pos);
        }
        if (config.showStickClicks) {
            drawRoundButton(canvas, TouchControlsConfig.L3, "L3", TouchPadNative.CONTROL_LEFT_STICK);
            drawRoundButton(canvas, TouchControlsConfig.R3, "R3", TouchPadNative.CONTROL_RIGHT_STICK);
        }
        drawSettingsPill(canvas);
        if (editMode) {
            drawEditHandles(canvas);
        }
    }

    private void drawStick(Canvas canvas, String key, boolean right, float vx, float vy, boolean active) {
        float cx = px(key);
        float cy = py(key);
        float r = stickRadius(right);
        float kr = stickKnobRadius(right);
        fillPaint.setColor(darkFillColor());
        canvas.drawCircle(cx, cy, r, fillPaint);
        strokePaint.setColor(strokeColor(active));
        canvas.drawCircle(cx, cy, r, strokePaint);

        float kx = cx + vx * (r - kr);
        float ky = cy + vy * (r - kr);
        float base = op();
        fillPaint.setColor(active
                ? withAlpha(Math.min(1f, base * 1.30f) * 0.78f, COLOR_ACCENT_BRIGHT)
                : withAlpha(Math.min(1f, base * 1.15f) * 0.55f, COLOR_ACCENT));
        canvas.drawCircle(kx, ky, kr, fillPaint);
        strokePaint.setColor(active ? withAlpha(1f, COLOR_TEXT) : strokeColor(false));
        canvas.drawCircle(kx, ky, kr, strokePaint);
    }

    private void drawShoulder(Canvas canvas, String key, String label, int control) {
        shoulderRect(key, tmpRect);
        boolean down = buttonHolds[control] > 0;
        float radius = tmpRect.height() * 0.5f;
        fillPaint.setColor(fillColor(down));
        canvas.drawRoundRect(tmpRect, radius, radius, fillPaint);
        strokePaint.setColor(strokeColor(down));
        canvas.drawRoundRect(tmpRect, radius, radius, strokePaint);
        textPaint.setColor(textColor());
        textPaint.setTextSize(pillHalfHeight() * 0.98f);
        drawCenteredText(canvas, label, tmpRect.centerX(), tmpRect.centerY());
    }

    private void drawRoundButton(Canvas canvas, String key, String label, int control) {
        float cx = px(key);
        float cy = py(key);
        float radius = roundRadius();
        boolean down = buttonHolds[control] > 0;
        fillPaint.setColor(fillColor(down));
        canvas.drawCircle(cx, cy, radius, fillPaint);
        strokePaint.setColor(strokeColor(down));
        canvas.drawCircle(cx, cy, radius, strokePaint);
        textPaint.setColor(textColor());
        textPaint.setTextSize(radius * 0.98f);
        drawCenteredText(canvas, label, cx, cy);
    }

    private void drawFaceButton(Canvas canvas, int pos) {
        float cx = faceX(pos);
        float cy = faceY(pos);
        float radius = faceRadius();
        int control = FACE_CONTROLS[pos];
        boolean down = buttonHolds[control] > 0;
        fillPaint.setColor(fillColor(down));
        canvas.drawCircle(cx, cy, radius, fillPaint);
        strokePaint.setColor(strokeColor(down));
        canvas.drawCircle(cx, cy, radius, strokePaint);
        textPaint.setColor(textColor());
        textPaint.setTextSize(radius * 1.02f);
        drawCenteredText(canvas, FACE_LABELS[pos], cx, cy);
    }

    private void drawDpad(Canvas canvas) {
        float cx = px(TouchControlsConfig.DPAD);
        float cy = py(TouchControlsConfig.DPAD);
        float c = dpadCell();
        float size = c * 0.92f;
        float radius = c * 0.22f;
        float[] xs = {cx - c, cx + c, cx, cx};
        float[] ys = {cy, cy, cy - c, cy + c};
        for (int bit = 0; bit < 4; ++bit) {
            boolean down = buttonHolds[DPAD_CONTROLS[bit]] > 0;
            tmpRect.set(xs[bit] - size * 0.5f, ys[bit] - size * 0.5f, xs[bit] + size * 0.5f, ys[bit] + size * 0.5f);
            fillPaint.setColor(fillColor(down));
            canvas.drawRoundRect(tmpRect, radius, radius, fillPaint);
            strokePaint.setColor(strokeColor(down));
            canvas.drawRoundRect(tmpRect, radius, radius, strokePaint);
            drawDpadArrow(canvas, xs[bit], ys[bit], bit, c);
        }
        // Small center hub.
        fillPaint.setColor(darkFillColor());
        canvas.drawCircle(cx, cy, c * 0.14f, fillPaint);
        strokePaint.setColor(strokeColor(false));
        canvas.drawCircle(cx, cy, c * 0.14f, strokePaint);
    }

    private void drawDpadArrow(Canvas canvas, float cx, float cy, int bit, float c) {
        tmpPath.reset();
        if (bit == 0) {          // left
            tmpPath.moveTo(cx - c * 0.20f, cy);
            tmpPath.lineTo(cx + c * 0.12f, cy - c * 0.20f);
            tmpPath.lineTo(cx + c * 0.12f, cy + c * 0.20f);
        } else if (bit == 1) {   // right
            tmpPath.moveTo(cx + c * 0.20f, cy);
            tmpPath.lineTo(cx - c * 0.12f, cy - c * 0.20f);
            tmpPath.lineTo(cx - c * 0.12f, cy + c * 0.20f);
        } else if (bit == 2) {   // up
            tmpPath.moveTo(cx, cy - c * 0.20f);
            tmpPath.lineTo(cx - c * 0.20f, cy + c * 0.12f);
            tmpPath.lineTo(cx + c * 0.20f, cy + c * 0.12f);
        } else {                 // down
            tmpPath.moveTo(cx, cy + c * 0.20f);
            tmpPath.lineTo(cx - c * 0.20f, cy - c * 0.12f);
            tmpPath.lineTo(cx + c * 0.20f, cy - c * 0.12f);
        }
        tmpPath.close();
        fillPaint.setColor(textColor());
        canvas.drawPath(tmpPath, fillPaint);
    }

    private void drawSettingsPill(Canvas canvas) {
        float cx = settingsCx();
        float cy = settingsCy();
        float hw = settingsWidth() * 0.5f;
        float hh = settingsHeight() * 0.5f;
        tmpRect.set(cx - hw, cy - hh, cx + hw, cy + hh);
        boolean pressed;
        String label;
        if (editMode) {
            pressed = editSettingsPointer >= 0;
            label = "DONE";
            // Keep the edit-mode finish button readable even at low opacity.
            fillPaint.setColor(withAlpha(0.82f, COLOR_DARK));
            strokePaint.setColor(pressed ? withAlpha(1f, COLOR_EDIT) : withAlpha(0.95f, COLOR_EDIT));
        } else {
            pressed = settingsPointerActive();
            label = "TOUCH";
            fillPaint.setColor(pressed ? fillColor(true) : darkFillColor());
            strokePaint.setColor(strokeColor(pressed));
        }
        float radius = hh;
        canvas.drawRoundRect(tmpRect, radius, radius, fillPaint);
        canvas.drawRoundRect(tmpRect, radius, radius, strokePaint);
        textPaint.setColor(withAlpha(editMode ? 0.98f : Math.min(1f, op() * 1.45f), COLOR_TEXT));
        textPaint.setTextSize(hh * 0.86f);
        drawCenteredText(canvas, label, cx, cy);
    }

    private boolean settingsPointerActive() {
        for (int i = 0; i < pointers.size(); ++i) {
            if (pointers.valueAt(i).role == ROLE_SETTINGS) {
                return true;
            }
        }
        return false;
    }

    private void drawEditHandles(Canvas canvas) {
        float dot = Math.max(3f, unit() * 0.007f);
        for (String key : TouchControlsConfig.POSITION_KEYS) {
            if (!isControlVisible(key)) {
                continue;
            }
            fillPaint.setColor(withAlpha(0.9f, key.equals(dragKey) ? COLOR_EDIT : COLOR_TEXT));
            canvas.drawCircle(px(key), py(key), dot, fillPaint);
        }
    }

    private void drawCenteredText(Canvas canvas, String text, float cx, float cy) {
        Paint.FontMetrics fm = textPaint.getFontMetrics();
        canvas.drawText(text, cx, cy - (fm.ascent + fm.descent) * 0.5f, textPaint);
    }

    // ---- normal touch handling --------------------------------------------------------------------

    @Override
    public boolean onTouchEvent(MotionEvent event) {
        if (destroyed || (!config.enabled && !editMode)) {
            return false;
        }
        if (editMode) {
            return handleEditTouch(event);
        }
        final int action = event.getActionMasked();
        switch (action) {
            case MotionEvent.ACTION_DOWN: {
                boolean hit = handleDown(event.getPointerId(0), event.getX(0), event.getY(0));
                if (hit) {
                    invalidate();
                    return true;
                }
                // Not on a control: let SDLSurface below receive this touch.
                return false;
            }
            case MotionEvent.ACTION_POINTER_DOWN: {
                int idx = event.getActionIndex();
                handleDown(event.getPointerId(idx), event.getX(idx), event.getY(idx));
                invalidate();
                return true;
            }
            case MotionEvent.ACTION_MOVE: {
                for (int i = 0; i < event.getPointerCount(); ++i) {
                    int id = event.getPointerId(i);
                    if (pointers.get(id) != null) {
                        handleMove(id, event.getX(i), event.getY(i));
                    }
                }
                return true;
            }
            case MotionEvent.ACTION_POINTER_UP: {
                int idx = event.getActionIndex();
                handleUp(event.getPointerId(idx), event.getX(idx), event.getY(idx));
                return true;
            }
            case MotionEvent.ACTION_UP: {
                handleUp(event.getPointerId(0), event.getX(0), event.getY(0));
                return true;
            }
            case MotionEvent.ACTION_CANCEL: {
                releaseAllInput(true);
                return true;
            }
            default:
                return pointers.size() > 0 || action == MotionEvent.ACTION_OUTSIDE;
        }
    }

    private boolean handleDown(int id, float x, float y) {
        if (dialogShowing) {
            return false;
        }
        if (insideSettingsPill(x, y)) {
            Pointer p = new Pointer();
            p.role = ROLE_SETTINGS;
            pointers.put(id, p);
            return true;
        }
        if (config.showStickClicks) {
            if (within(x, y, px(TouchControlsConfig.L3), py(TouchControlsConfig.L3), roundRadius() * 1.38f)) {
                addButtonPointer(id, TouchPadNative.CONTROL_LEFT_STICK);
                return true;
            }
            if (within(x, y, px(TouchControlsConfig.R3), py(TouchControlsConfig.R3), roundRadius() * 1.38f)) {
                addButtonPointer(id, TouchPadNative.CONTROL_RIGHT_STICK);
                return true;
            }
        }
        int facePos = faceHit(x, y);
        if (facePos >= 0) {
            addButtonPointer(id, FACE_CONTROLS[facePos]);
            return true;
        }
        for (int i = 0; i < SHOULDER_KEYS.length; ++i) {
            shoulderRect(SHOULDER_KEYS[i], tmpRect);
            float pad = pillHalfHeight() * 0.18f;
            tmpRect.inset(-pad, -pad);
            if (tmpRect.contains(x, y)) {
                addButtonPointer(id, SHOULDER_CONTROLS[i]);
                return true;
            }
        }
        if (within(x, y, px(TouchControlsConfig.MINUS), py(TouchControlsConfig.MINUS), roundRadius() * 1.38f)) {
            addButtonPointer(id, TouchPadNative.CONTROL_BACK);
            return true;
        }
        if (within(x, y, px(TouchControlsConfig.PLUS), py(TouchControlsConfig.PLUS), roundRadius() * 1.38f)) {
            addButtonPointer(id, TouchPadNative.CONTROL_START);
            return true;
        }
        if (config.showDpad && dpadHit(x, y)) {
            Pointer p = new Pointer();
            p.role = ROLE_DPAD;
            p.dpadMask = dpadMaskAt(x, y);
            pointers.put(id, p);
            applyDpadMask(p, p.dpadMask);
            return true;
        }
        if (leftStickPointer < 0
                && within(x, y, px(TouchControlsConfig.MOVE), py(TouchControlsConfig.MOVE), stickRadius(false) * 1.12f)) {
            leftStickPointer = id;
            Pointer p = new Pointer();
            p.role = ROLE_LEFT_STICK;
            pointers.put(id, p);
            updateStick(ROLE_LEFT_STICK, x, y);
            return true;
        }
        if (rightStickPointer < 0
                && within(x, y, px(TouchControlsConfig.LOOK), py(TouchControlsConfig.LOOK), stickRadius(true) * 1.12f)) {
            rightStickPointer = id;
            Pointer p = new Pointer();
            p.role = ROLE_RIGHT_STICK;
            pointers.put(id, p);
            updateStick(ROLE_RIGHT_STICK, x, y);
            return true;
        }
        return false;
    }

    private void addButtonPointer(int id, int control) {
        Pointer p = new Pointer();
        p.role = ROLE_BUTTON;
        p.control = control;
        p.pressed = true;
        pointers.put(id, p);
        pressButton(control);
    }

    private boolean within(float x, float y, float cx, float cy, float radius) {
        return dist2(x, y, cx, cy) <= radius * radius;
    }

    private int faceHit(float x, float y) {
        float hit = faceRadius() * 1.24f;
        float hit2 = hit * hit;
        int best = -1;
        float bestD = Float.MAX_VALUE;
        for (int pos = 0; pos < 4; ++pos) {
            float d = dist2(x, y, faceX(pos), faceY(pos));
            if (d <= hit2 && d < bestD) {
                bestD = d;
                best = pos;
            }
        }
        return best;
    }

    private boolean dpadHit(float x, float y) {
        float dx = x - px(TouchControlsConfig.DPAD);
        float dy = y - py(TouchControlsConfig.DPAD);
        float half = dpadCell() * 1.55f;
        return Math.abs(dx) <= half && Math.abs(dy) <= half;
    }

    private int dpadMaskAt(float x, float y) {
        float dx = x - px(TouchControlsConfig.DPAD);
        float dy = y - py(TouchControlsConfig.DPAD);
        float threshold = dpadCell() * 0.35f;
        int mask = 0;
        if (dx < -threshold) mask |= 1;
        if (dx > threshold) mask |= 2;
        if (dy < -threshold) mask |= 4;
        if (dy > threshold) mask |= 8;
        return mask;
    }

    private void applyDpadMask(Pointer p, int newMask) {
        int old = p.dpadMask;
        int changed = old ^ newMask;
        for (int bit = 0; bit < 4; ++bit) {
            if ((changed & (1 << bit)) == 0) {
                continue;
            }
            if ((newMask & (1 << bit)) != 0) {
                pressButton(DPAD_CONTROLS[bit]);
            } else {
                releaseButton(DPAD_CONTROLS[bit]);
            }
        }
        p.dpadMask = newMask;
    }

    private boolean controlHitAt(int control, float x, float y) {
        for (int pos = 0; pos < 4; ++pos) {
            if (FACE_CONTROLS[pos] == control) {
                return within(x, y, faceX(pos), faceY(pos), faceRadius() * 1.36f);
            }
        }
        for (int i = 0; i < SHOULDER_KEYS.length; ++i) {
            if (SHOULDER_CONTROLS[i] == control) {
                shoulderRect(SHOULDER_KEYS[i], tmpRect);
                float pad = pillHalfHeight() * 0.24f;
                tmpRect.inset(-pad, -pad);
                return tmpRect.contains(x, y);
            }
        }
        if (control == TouchPadNative.CONTROL_BACK) {
            return within(x, y, px(TouchControlsConfig.MINUS), py(TouchControlsConfig.MINUS), roundRadius() * 1.46f);
        }
        if (control == TouchPadNative.CONTROL_START) {
            return within(x, y, px(TouchControlsConfig.PLUS), py(TouchControlsConfig.PLUS), roundRadius() * 1.46f);
        }
        if (control == TouchPadNative.CONTROL_LEFT_STICK) {
            return within(x, y, px(TouchControlsConfig.L3), py(TouchControlsConfig.L3), roundRadius() * 1.46f);
        }
        if (control == TouchPadNative.CONTROL_RIGHT_STICK) {
            return within(x, y, px(TouchControlsConfig.R3), py(TouchControlsConfig.R3), roundRadius() * 1.46f);
        }
        return false;
    }

    private void pressButton(int control) {
        if (control < 0 || control >= TouchPadNative.CONTROL_COUNT) {
            return;
        }
        if (buttonHolds[control]++ == 0) {
            TouchPadNative.setButton(control, true);
        }
        invalidate();
    }

    private void releaseButton(int control) {
        if (control < 0 || control >= TouchPadNative.CONTROL_COUNT) {
            return;
        }
        if (buttonHolds[control] > 0 && --buttonHolds[control] == 0) {
            TouchPadNative.setButton(control, false);
        }
        invalidate();
    }

    private void updateStick(int role, float x, float y) {
        boolean right = role == ROLE_RIGHT_STICK;
        String key = right ? TouchControlsConfig.LOOK : TouchControlsConfig.MOVE;
        float dx = x - px(key);
        float dy = y - py(key);
        float r = stickRadius(right);
        float len = (float) Math.sqrt(dx * dx + dy * dy);
        float nx = 0f;
        float ny = 0f;
        if (len > 0f && r > 0f) {
            float mag = Math.min(1f, len / r);
            float dz = clamp(config.deadZone, 0f, 0.35f);
            float out = mag <= dz ? 0f : (mag - dz) / (1f - dz);
            nx = dx / len * out;
            ny = dy / len * out;
        }
        if (right) {
            rightStickX = nx;
            rightStickY = ny;
        } else {
            leftStickX = nx;
            leftStickY = ny;
        }
        TouchPadNative.setStick(right ? 1 : 0, nx, ny);
        invalidate();
    }

    private void handleMove(int id, float x, float y) {
        Pointer p = pointers.get(id);
        if (p == null) {
            return;
        }
        switch (p.role) {
            case ROLE_BUTTON: {
                boolean inside = controlHitAt(p.control, x, y);
                if (inside != p.pressed) {
                    if (inside) {
                        pressButton(p.control);
                    } else {
                        releaseButton(p.control);
                    }
                    p.pressed = inside;
                    invalidate();
                }
                break;
            }
            case ROLE_DPAD: {
                int mask = dpadMaskAt(x, y);
                if (mask != p.dpadMask) {
                    applyDpadMask(p, mask);
                    invalidate();
                }
                break;
            }
            case ROLE_LEFT_STICK:
                updateStick(ROLE_LEFT_STICK, x, y);
                break;
            case ROLE_RIGHT_STICK:
                updateStick(ROLE_RIGHT_STICK, x, y);
                break;
            default:
                break;
        }
    }

    private void handleUp(int id, float x, float y) {
        Pointer p = pointers.get(id);
        if (p == null) {
            return;
        }
        pointers.remove(id);
        switch (p.role) {
            case ROLE_BUTTON:
                if (p.pressed) {
                    releaseButton(p.control);
                }
                break;
            case ROLE_DPAD:
                applyDpadMask(p, 0);
                break;
            case ROLE_LEFT_STICK:
                if (leftStickPointer == id) {
                    leftStickPointer = -1;
                    leftStickX = 0f;
                    leftStickY = 0f;
                    TouchPadNative.setStick(0, 0f, 0f);
                }
                break;
            case ROLE_RIGHT_STICK:
                if (rightStickPointer == id) {
                    rightStickPointer = -1;
                    rightStickX = 0f;
                    rightStickY = 0f;
                    TouchPadNative.setStick(1, 0f, 0f);
                }
                break;
            case ROLE_SETTINGS:
                if (insideSettingsPill(x, y)) {
                    openSettings();
                    return;
                }
                break;
            default:
                break;
        }
        invalidate();
    }

    // ---- edit mode --------------------------------------------------------------------------------

    private void enterEditMode() {
        if (destroyed) {
            return;
        }
        releaseAllInput(true);
        editMode = true;
        dragKey = null;
        dragPointer = -1;
        editSettingsPointer = -1;
        invalidate();
    }

    private void exitEditMode() {
        if (!editMode) {
            return;
        }
        editMode = false;
        dragKey = null;
        dragPointer = -1;
        editSettingsPointer = -1;
        saveConfig();
        notifyConfigChanged();
        invalidate();
    }

    private boolean handleEditTouch(MotionEvent event) {
        final int action = event.getActionMasked();
        switch (action) {
            case MotionEvent.ACTION_DOWN: {
                int id = event.getPointerId(0);
                float x = event.getX(0);
                float y = event.getY(0);
                if (insideSettingsPill(x, y)) {
                    editSettingsPointer = id;
                    return true;
                }
                String key = pickEditControl(x, y);
                if (key != null) {
                    dragKey = key;
                    dragPointer = id;
                    dragOffsetX = x - px(key);
                    dragOffsetY = y - py(key);
                }
                invalidate();
                return true;
            }
            case MotionEvent.ACTION_MOVE: {
                if (dragKey != null && dragPointer >= 0) {
                    int idx = event.findPointerIndex(dragPointer);
                    if (idx >= 0) {
                        updateDrag(event.getX(idx), event.getY(idx));
                    }
                }
                return true;
            }
            case MotionEvent.ACTION_POINTER_UP:
            case MotionEvent.ACTION_UP: {
                int idx = event.getActionIndex();
                int id = event.getPointerId(idx);
                float x = event.getX(idx);
                float y = event.getY(idx);
                if (id == editSettingsPointer) {
                    editSettingsPointer = -1;
                    if (action == MotionEvent.ACTION_UP && insideSettingsPill(x, y)) {
                        exitEditMode();
                    }
                    invalidate();
                    return true;
                }
                if (id == dragPointer) {
                    dragKey = null;
                    dragPointer = -1;
                    saveConfig();
                    invalidate();
                }
                return true;
            }
            case MotionEvent.ACTION_CANCEL: {
                dragKey = null;
                dragPointer = -1;
                editSettingsPointer = -1;
                saveConfig();
                invalidate();
                return true;
            }
            default:
                return true;
        }
    }

    private String pickEditControl(float x, float y) {
        if (config.showStickClicks) {
            if (within(x, y, px(TouchControlsConfig.L3), py(TouchControlsConfig.L3), roundRadius() * 1.45f)) {
                return TouchControlsConfig.L3;
            }
            if (within(x, y, px(TouchControlsConfig.R3), py(TouchControlsConfig.R3), roundRadius() * 1.45f)) {
                return TouchControlsConfig.R3;
            }
        }
        if (within(x, y, px(TouchControlsConfig.FACE), py(TouchControlsConfig.FACE), clusterRadius() + faceRadius() * 0.85f)) {
            return TouchControlsConfig.FACE;
        }
        for (String key : SHOULDER_KEYS) {
            shoulderRect(key, tmpRect);
            float pad = pillHalfHeight() * 0.25f;
            tmpRect.inset(-pad, -pad);
            if (tmpRect.contains(x, y)) {
                return key;
            }
        }
        if (within(x, y, px(TouchControlsConfig.MINUS), py(TouchControlsConfig.MINUS), roundRadius() * 1.45f)) {
            return TouchControlsConfig.MINUS;
        }
        if (within(x, y, px(TouchControlsConfig.PLUS), py(TouchControlsConfig.PLUS), roundRadius() * 1.45f)) {
            return TouchControlsConfig.PLUS;
        }
        if (config.showDpad && dpadHit(x, y)) {
            return TouchControlsConfig.DPAD;
        }
        if (within(x, y, px(TouchControlsConfig.MOVE), py(TouchControlsConfig.MOVE), stickRadius(false) * 1.12f)) {
            return TouchControlsConfig.MOVE;
        }
        if (within(x, y, px(TouchControlsConfig.LOOK), py(TouchControlsConfig.LOOK), stickRadius(true) * 1.12f)) {
            return TouchControlsConfig.LOOK;
        }
        return null;
    }

    private float halfExtentXU(String key) {
        if (TouchControlsConfig.MOVE.equals(key)) {
            return stickRadius(false) * 1.05f;
        }
        if (TouchControlsConfig.LOOK.equals(key)) {
            return stickRadius(true) * 1.05f;
        }
        if (TouchControlsConfig.FACE.equals(key)) {
            return clusterRadius() + faceRadius() * 1.10f;
        }
        if (TouchControlsConfig.DPAD.equals(key)) {
            return dpadCell() * 1.55f;
        }
        if (TouchControlsConfig.MINUS.equals(key) || TouchControlsConfig.PLUS.equals(key)
                || TouchControlsConfig.L3.equals(key) || TouchControlsConfig.R3.equals(key)) {
            return roundRadius() * 1.38f;
        }
        return pillHalfWidth();
    }

    private float halfExtentYU(String key) {
        if (TouchControlsConfig.MOVE.equals(key) || TouchControlsConfig.LOOK.equals(key)
                || TouchControlsConfig.FACE.equals(key) || TouchControlsConfig.DPAD.equals(key)
                || TouchControlsConfig.MINUS.equals(key) || TouchControlsConfig.PLUS.equals(key)
                || TouchControlsConfig.L3.equals(key) || TouchControlsConfig.R3.equals(key)) {
            return halfExtentXU(key);
        }
        return pillHalfHeight();
    }

    private void updateDrag(float x, float y) {
        if (dragKey == null) {
            return;
        }
        float sw = safeWidth();
        float sh = safeHeight();
        float ex = (x - insetLeft) / sw;
        float ey = (y - insetTop) / sh;
        float hx = Math.min(0.45f, halfExtentXU(dragKey) / sw);
        float hy = Math.min(0.45f, halfExtentYU(dragKey) / sh);
        ex = clamp(ex, hx, 1f - hx);
        ey = clamp(ey, hy, 1f - hy);
        float storedX = config.mirror ? 1f - ex : ex;
        float[] p = config.positions.get(dragKey);
        if (p == null) {
            p = new float[] {storedX, ey};
            config.positions.put(dragKey, p);
        } else {
            p[0] = storedX;
            p[1] = ey;
        }
        invalidate();
    }

    // ---- settings dialog --------------------------------------------------------------------------

    private int dp(int value) {
        return Math.round(value * getResources().getDisplayMetrics().density);
    }

    private void openSettings() {
        if (dialogShowing || destroyed) {
            return;
        }
        releaseAllInput(true);
        final Context ctx = getContext();
        AlertDialog.Builder builder = new AlertDialog.Builder(ctx);
        builder.setTitle("Touch controls");

        LinearLayout content = new LinearLayout(ctx);
        content.setOrientation(LinearLayout.VERTICAL);
        int side = dp(22);
        content.setPadding(side, dp(4), side, dp(8));

        CheckBox enabledBox = new CheckBox(ctx);
        enabledBox.setText("Show touch controls when no controller is connected");
        enabledBox.setTextColor(COLOR_DIALOG_TEXT);
        enabledBox.setTextSize(14);
        enabledBox.setChecked(config.enabled);
        enabledBox.setOnCheckedChangeListener((buttonView, isChecked) -> {
            config.enabled = isChecked;
            notifyConfigChanged();
        });
        content.addView(enabledBox);

        addSeekRow(content, "Size", 70, 150, Math.round(config.scale * 100f), value -> {
            config.scale = value / 100f;
            notifyConfigChanged();
        });
        addSeekRow(content, "Opacity", 20, 100, Math.round(config.opacity * 100f), value -> {
            config.opacity = value / 100f;
            notifyConfigChanged();
        });
        addSeekRow(content, "Touch dead zone", 0, 35, Math.round(config.deadZone * 100f), value -> {
            config.deadZone = value / 100f;
            notifyConfigChanged();
        });

        CheckBox mirrorBox = new CheckBox(ctx);
        mirrorBox.setText("Mirror layout for left-handed play");
        mirrorBox.setTextColor(COLOR_DIALOG_TEXT);
        mirrorBox.setTextSize(14);
        mirrorBox.setChecked(config.mirror);
        mirrorBox.setOnCheckedChangeListener((buttonView, isChecked) -> {
            config.mirror = isChecked;
            notifyConfigChanged();
        });
        content.addView(mirrorBox);

        CheckBox dpadBox = new CheckBox(ctx);
        dpadBox.setText("Show D-pad");
        dpadBox.setTextColor(COLOR_DIALOG_TEXT);
        dpadBox.setTextSize(14);
        dpadBox.setChecked(config.showDpad);
        dpadBox.setOnCheckedChangeListener((buttonView, isChecked) -> {
            config.showDpad = isChecked;
            notifyConfigChanged();
        });
        content.addView(dpadBox);

        CheckBox clicksBox = new CheckBox(ctx);
        clicksBox.setText("Show L3 / R3 stick clicks");
        clicksBox.setTextColor(COLOR_DIALOG_TEXT);
        clicksBox.setTextSize(14);
        clicksBox.setChecked(config.showStickClicks);
        clicksBox.setOnCheckedChangeListener((buttonView, isChecked) -> {
            config.showStickClicks = isChecked;
            notifyConfigChanged();
        });
        content.addView(clicksBox);

        TextView hint = new TextView(ctx);
        hint.setText("The layout, size, opacity and dead zone are saved in touch-controls.json. "
                + "If the overlay is hidden, enable it again on the import screen or edit that file.");
        hint.setTextColor(0xFFB8C2D9);
        hint.setTextSize(12);
        hint.setPadding(0, dp(10), 0, 0);
        content.addView(hint);

        Button moveButton = new Button(ctx);
        moveButton.setText("Move controls...");
        moveButton.setAllCaps(false);
        moveButton.setTextColor(COLOR_DIALOG_TEXT);
        moveButton.setTextSize(14);
        LinearLayout.LayoutParams moveLp = new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT);
        moveLp.topMargin = dp(10);
        content.addView(moveButton, moveLp);
        moveButton.setOnClickListener(v -> {
            config.enabled = true;
            enabledBox.setChecked(true);
            notifyConfigChanged();
            enterEditAfterDismiss = true;
            if (settingsDialog != null) {
                settingsDialog.dismiss();
            }
        });

        Button resetButton = new Button(ctx);
        resetButton.setText("Reset defaults");
        resetButton.setAllCaps(false);
        resetButton.setTextColor(COLOR_DIALOG_TEXT);
        resetButton.setTextSize(14);
        LinearLayout.LayoutParams resetLp = new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT);
        resetLp.topMargin = dp(2);
        content.addView(resetButton, resetLp);
        resetButton.setOnClickListener(v -> {
            config.resetDefaults();
            notifyConfigChanged();
            if (settingsDialog != null) {
                settingsDialog.dismiss();
            }
        });

        ScrollView scroll = new ScrollView(ctx);
        scroll.addView(content, new ScrollView.LayoutParams(
                ScrollView.LayoutParams.MATCH_PARENT, ScrollView.LayoutParams.WRAP_CONTENT));
        builder.setView(scroll);
        builder.setPositiveButton("Done", (dialog, which) -> dialog.dismiss());

        final AlertDialog dialog = builder.create();
        settingsDialog = dialog;
        dialogShowing = true;
        dialog.setOnDismissListener(d -> {
            dialogShowing = false;
            settingsDialog = null;
            if (destroyed) {
                return;
            }
            saveConfig();
            notifyConfigChanged();
            if (enterEditAfterDismiss) {
                enterEditAfterDismiss = false;
                enterEditMode();
            }
        });
        dialog.show();
    }

    private void addSeekRow(LinearLayout parent, String label, int min, int max, int value, IntSetter onChange) {
        Context ctx = parent.getContext();
        TextView title = new TextView(ctx);
        title.setTextColor(COLOR_DIALOG_TEXT);
        title.setTextSize(14);
        title.setText(label + ": " + value + "%");
        LinearLayout.LayoutParams titleLp = new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT);
        titleLp.topMargin = dp(10);
        parent.addView(title, titleLp);

        SeekBar bar = new SeekBar(ctx);
        bar.setMax(max - min);
        bar.setProgress(Math.max(0, Math.min(max - min, value - min)));
        bar.setOnSeekBarChangeListener(new SeekBar.OnSeekBarChangeListener() {
            @Override
            public void onProgressChanged(SeekBar seekBar, int progress, boolean fromUser) {
                int v = min + progress;
                title.setText(label + ": " + v + "%");
                if (fromUser) {
                    onChange.set(v);
                }
            }

            @Override
            public void onStartTrackingTouch(SeekBar seekBar) {
            }

            @Override
            public void onStopTrackingTouch(SeekBar seekBar) {
            }
        });
        parent.addView(bar, new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT));
    }
}
