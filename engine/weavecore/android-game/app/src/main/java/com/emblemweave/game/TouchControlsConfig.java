// SPDX-License-Identifier: GPL-3.0-or-later
// Persistent settings for the on-screen touch controls. Stored as JSON in
// files/EmblemWeave/touch-controls.json, the same app-private folder the import screen uses.
package com.emblemweave.game;

import android.content.Context;
import android.util.Log;

import org.json.JSONException;
import org.json.JSONObject;

import java.io.File;
import java.io.FileOutputStream;
import java.io.IOException;
import java.nio.charset.StandardCharsets;
import java.util.LinkedHashMap;
import java.util.Map;

final class TouchControlsConfig {
    private static final String TAG = "EmblemWeaveGame";
    private static final String FILE_NAME = "touch-controls.json";

    static final float DEFAULT_OPACITY = 0.60f;
    static final float DEFAULT_SCALE = 1.00f;
    static final float DEFAULT_DEAD_ZONE = 0.05f;

    static final String MOVE = "move";
    static final String LOOK = "look";
    static final String FACE = "face";
    static final String ZL = "zl";
    static final String L = "l";
    static final String R = "r";
    static final String ZR = "zr";
    static final String MINUS = "minus";
    static final String PLUS = "plus";
    static final String DPAD = "dpad";
    static final String L3 = "l3";
    static final String R3 = "r3";

    static final String[] POSITION_KEYS = {MOVE, LOOK, FACE, ZL, L, R, ZR, MINUS, PLUS, DPAD, L3, R3};

    boolean enabled = true;
    float opacity = DEFAULT_OPACITY;
    float scale = DEFAULT_SCALE;
    boolean mirror = false;
    boolean showDpad = false;
    boolean showStickClicks = false;
    float deadZone = DEFAULT_DEAD_ZONE;
    final Map<String, float[]> positions = defaultPositions();

    static LinkedHashMap<String, float[]> defaultPositions() {
        LinkedHashMap<String, float[]> p = new LinkedHashMap<>();
        p.put(MOVE, new float[] {0.150f, 0.680f});
        p.put(LOOK, new float[] {0.840f, 0.700f});
        p.put(FACE, new float[] {0.840f, 0.320f});
        p.put(ZL, new float[] {0.080f, 0.095f});
        p.put(L, new float[] {0.200f, 0.095f});
        p.put(R, new float[] {0.800f, 0.095f});
        p.put(ZR, new float[] {0.920f, 0.095f});
        p.put(MINUS, new float[] {0.445f, 0.085f});
        p.put(PLUS, new float[] {0.555f, 0.085f});
        p.put(DPAD, new float[] {0.385f, 0.720f});
        p.put(L3, new float[] {0.070f, 0.885f});
        p.put(R3, new float[] {0.930f, 0.885f});
        return p;
    }

    static float[] defaultPosition(String key) {
        float[] p = defaultPositions().get(key);
        return p != null ? p : new float[] {0.5f, 0.5f};
    }

    void resetDefaults() {
        enabled = true;
        opacity = DEFAULT_OPACITY;
        scale = DEFAULT_SCALE;
        mirror = false;
        showDpad = false;
        showStickClicks = false;
        deadZone = DEFAULT_DEAD_ZONE;
        positions.clear();
        for (Map.Entry<String, float[]> e : defaultPositions().entrySet()) {
            positions.put(e.getKey(), new float[] {e.getValue()[0], e.getValue()[1]});
        }
    }

    static File fileFor(Context context) {
        return new File(new File(context.getFilesDir(), "EmblemWeave"), FILE_NAME);
    }

    static TouchControlsConfig load(Context context) {
        TouchControlsConfig cfg = new TouchControlsConfig();
        File file = fileFor(context);
        if (!file.isFile()) {
            return cfg;
        }
        try {
            String text = readFile(file);
            JSONObject root = new JSONObject(text);
            cfg.enabled = root.optBoolean("enabled", cfg.enabled);
            cfg.opacity = readClamped(root, "opacity", cfg.opacity, 0.20f, 1.00f);
            cfg.scale = readClamped(root, "scale", cfg.scale, 0.70f, 1.50f);
            cfg.mirror = root.optBoolean("mirror", cfg.mirror);
            cfg.showDpad = root.optBoolean("showDpad", cfg.showDpad);
            cfg.showStickClicks = root.optBoolean("showStickClicks", cfg.showStickClicks);
            cfg.deadZone = readClamped(root, "deadZone", cfg.deadZone, 0.0f, 0.35f);
            JSONObject pos = root.optJSONObject("positions");
            LinkedHashMap<String, float[]> defaults = defaultPositions();
            cfg.positions.clear();
            for (String key : POSITION_KEYS) {
                float[] def = defaults.get(key);
                float x = def[0];
                float y = def[1];
                JSONObject p = pos != null ? pos.optJSONObject(key) : null;
                if (p != null) {
                    double px = p.optDouble("x", x);
                    double py = p.optDouble("y", y);
                    if (Double.isFinite(px) && Double.isFinite(py)) {
                        x = clamp((float) px, 0.02f, 0.98f);
                        y = clamp((float) py, 0.02f, 0.98f);
                    }
                }
                cfg.positions.put(key, new float[] {x, y});
            }
        } catch (IOException | JSONException | RuntimeException e) {
            Log.w(TAG, "touch-controls.json could not be read; using defaults: " + e.getMessage());
            cfg.resetDefaults();
        }
        return cfg;
    }

    void save(Context context) {
        File file = fileFor(context);
        File parent = file.getParentFile();
        if (parent != null && !parent.isDirectory() && !parent.mkdirs()) {
            Log.w(TAG, "could not create " + parent.getAbsolutePath() + " for touch controls");
            return;
        }
        try {
            JSONObject root = new JSONObject();
            root.put("enabled", enabled);
            root.put("opacity", Math.round(opacity * 1000f) / 1000f);
            root.put("scale", Math.round(scale * 1000f) / 1000f);
            root.put("mirror", mirror);
            root.put("showDpad", showDpad);
            root.put("showStickClicks", showStickClicks);
            root.put("deadZone", Math.round(deadZone * 1000f) / 1000f);
            JSONObject pos = new JSONObject();
            for (String key : POSITION_KEYS) {
                float[] p = positions.get(key);
                if (p == null) {
                    p = defaultPosition(key);
                }
                JSONObject o = new JSONObject();
                o.put("x", Math.round(p[0] * 10000f) / 10000f);
                o.put("y", Math.round(p[1] * 10000f) / 10000f);
                pos.put(key, o);
            }
            root.put("positions", pos);
            byte[] bytes = root.toString(2).getBytes(StandardCharsets.UTF_8);
            File tmp = new File(parent, FILE_NAME + ".tmp");
            try (FileOutputStream out = new FileOutputStream(tmp)) {
                out.write(bytes);
                out.getFD().sync();
            }
            if (!tmp.renameTo(file)) {
                try (FileOutputStream out = new FileOutputStream(file)) {
                    out.write(bytes);
                }
                // Best-effort cleanup of the temporary file.
                //noinspection ResultOfMethodCallIgnored
                tmp.delete();
            }
        } catch (IOException | JSONException e) {
            Log.w(TAG, "touch-controls.json could not be saved: " + e.getMessage());
        }
    }

    private static String readFile(File file) throws IOException {
        try (java.io.FileInputStream in = new java.io.FileInputStream(file)) {
            byte[] data = new byte[(int) Math.min(file.length(), 256 * 1024)];
            int off = 0;
            while (off < data.length) {
                int n = in.read(data, off, data.length - off);
                if (n < 0) {
                    break;
                }
                off += n;
            }
            return new String(data, 0, off, StandardCharsets.UTF_8);
        }
    }

    private static float clamp(float v, float lo, float hi) {
        return Math.max(lo, Math.min(hi, v));
    }

    private static float readClamped(JSONObject root, String key, float fallback, float lo, float hi) {
        double v = root.optDouble(key, fallback);
        if (!Double.isFinite(v)) {
            return fallback;
        }
        return (float) Math.max(lo, Math.min(hi, v));
    }
}
