// SPDX-License-Identifier: GPL-3.0-or-later
// JNI wrapper for the Android-only GPU / Vulkan capability probe in libmain.so
// (native/src/gpu_android.cpp). probeReport() never throws: a missing or broken library is
// returned as an unavailable-GPU report so both screens can show a clear diagnostic.
package com.emblemweave.game;

import org.json.JSONException;
import org.json.JSONObject;

final class GpuCapabilityNative {
    static {
        System.loadLibrary("main");
    }

    private GpuCapabilityNative() {
    }

    private static native String nativeProbe();

    static JSONObject probeReport() {
        try {
            String json = nativeProbe();
            JSONObject report = new JSONObject(json);
            if (!(report.opt("ok") instanceof Boolean)) {
                throw new JSONException("missing ok field");
            }
            return report;
        } catch (Throwable t) {
            JSONObject report = new JSONObject();
            String reason = "the GPU capability probe failed: " + t;
            try {
                report.put("ok", false);
                report.put("loaderFound", false);
                report.put("error", reason);
                report.put("summary", "");
                report.put("diagnostic", "Vulkan 1.3 is not available on this device, so the game cannot start.\nReason: " + reason);
                report.put("devices", new org.json.JSONArray());
            } catch (JSONException ignored) {
                // JSONObject.put(String, Object) only fails for non-finite numbers; none are used above.
            }
            return report;
        }
    }
}
