// SPDX-License-Identifier: GPL-3.0-or-later
// GPU and Vulkan status panel and start gate for the game APK import screen.
package com.emblemweave.game;

import android.app.Activity;
import android.graphics.Typeface;
import android.util.Log;
import android.view.View;
import android.widget.LinearLayout;
import android.widget.TextView;

import org.json.JSONObject;

import java.util.concurrent.Executor;

/**
 * Owns the "GPU and Vulkan check" section: its views, the background capability
 * probe and the Start game gate. EmblemWeaveImportActivity only adds this
 * section to its page and asks whether the GPU is ready.
 */
final class GpuStatusSection {
    interface Listener {
        void onGpuStateChanged();
    }

    private final Activity activity;
    private final String tag;
    private final Listener listener;
    private final TextView headlineView;
    private final TextView detailView;
    private JSONObject report;
    private boolean checking = true;
    private boolean ready;

    GpuStatusSection(Activity activity, LinearLayout parent, String logTag, Listener listener) {
        this.activity = activity;
        this.tag = logTag;
        this.listener = listener;

        parent.addView(ImportUi.sectionTitle(activity, "GPU and Vulkan check"));

        headlineView = new TextView(activity);
        headlineView.setTextColor(ImportUi.COLOR_MUTED);
        headlineView.setTextSize(16);
        headlineView.setTypeface(Typeface.DEFAULT_BOLD);
        parent.addView(headlineView);

        detailView = new TextView(activity);
        detailView.setTextColor(ImportUi.COLOR_TEXT);
        detailView.setTextSize(13);
        detailView.setLineSpacing(0f, 1.15f);
        detailView.setPadding(0, ImportUi.dp(activity, 2), 0, ImportUi.dp(activity, 4));
        detailView.setTextIsSelectable(true);
        parent.addView(detailView);
        render();
    }

    void startProbe(Executor worker) {
        checking = true;
        ready = false;
        render();
        worker.execute(() -> {
            final JSONObject result = GpuCapabilityNative.probeReport();
            activity.runOnUiThread(() -> {
                if (activity.isDestroyed()) {
                    return;
                }
                report = result;
                ready = result.optBoolean("ok", false);
                checking = false;
                render();
                if (!ready) {
                    Log.w(tag, "GPU capability check failed: " + result.optString("error", ""));
                }
                listener.onGpuStateChanged();
            });
        });
    }

    boolean isReady() {
        return ready && !checking;
    }

    /** Returns the message that blocks Start game, or null when the GPU is ready. */
    String startBlockedMessage() {
        if (checking) {
            return "Still checking GPU and Vulkan support. Try again in a moment.";
        }
        if (!ready) {
            return "Cannot start: Vulkan 1.3 is not available on this device. See the GPU and Vulkan check above.";
        }
        return null;
    }

    private void render() {
        if (checking) {
            headlineView.setText("Checking GPU and Vulkan support");
            headlineView.setTextColor(ImportUi.COLOR_MUTED);
            detailView.setText("Reading the Android Vulkan loader and GPU features...");
            return;
        }
        JSONObject current = report;
        if (current == null) {
            headlineView.setText("Vulkan 1.3 GPU unavailable");
            headlineView.setTextColor(ImportUi.COLOR_BAD);
            detailView.setText("Vulkan 1.3 is not available on this device, so the game cannot start.\nReason: the GPU capability probe did not finish.");
            return;
        }
        boolean ok = current.optBoolean("ok", false);
        headlineView.setText(ok ? "Vulkan 1.3 GPU ready" : "Vulkan 1.3 GPU unavailable");
        headlineView.setTextColor(ok ? ImportUi.COLOR_OK : ImportUi.COLOR_BAD);
        String detail = current.optString("diagnostic", "");
        if (detail.isEmpty()) {
            detail = ok ? current.optString("summary", "")
                    : current.optString("error", "Vulkan 1.3 is not available on this device.");
        }
        detailView.setTextColor(ok ? ImportUi.COLOR_MUTED : ImportUi.COLOR_TEXT);
        detailView.setText(detail);
    }
}
