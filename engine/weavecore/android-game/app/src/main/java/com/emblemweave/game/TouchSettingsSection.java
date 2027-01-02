// SPDX-License-Identifier: GPL-3.0-or-later
// Touch-controls settings panel for the game APK import screen.
package com.emblemweave.game;

import android.content.Context;
import android.content.res.ColorStateList;
import android.widget.Button;
import android.widget.CheckBox;
import android.widget.LinearLayout;
import android.widget.TextView;

/**
 * Owns the import screen's "Touch controls" section: the enable checkbox, the
 * reset action and reloading the shared touch-controls.json file on resume.
 * The full in-game settings stay in TouchControlsView.
 */
final class TouchSettingsSection {
    interface Listener {
        void onStatus(String message);
    }

    private final Context context;
    private final Listener listener;
    private final CheckBox enabledBox;
    private TouchControlsConfig config;
    private boolean syncingEnabled;

    TouchSettingsSection(Context context, LinearLayout parent, Listener listener) {
        this.context = context;
        this.listener = listener;
        this.config = TouchControlsConfig.load(context);

        parent.addView(ImportUi.sectionTitle(context, "Touch controls"));

        TextView touchNote = new TextView(context);
        touchNote.setText("On-screen gamepad for play without a physical controller. It hides automatically when a controller is connected. "
                + "In game, tap TOUCH to change size, opacity, dead zone, D-pad and stick clicks, or to drag controls to new positions.");
        touchNote.setTextColor(ImportUi.COLOR_MUTED);
        touchNote.setTextSize(12);
        parent.addView(touchNote);

        enabledBox = new CheckBox(context);
        enabledBox.setText("Show touch controls when no controller is connected");
        enabledBox.setTextColor(ImportUi.COLOR_TEXT);
        enabledBox.setTextSize(14);
        enabledBox.setButtonTintList(ColorStateList.valueOf(ImportUi.COLOR_ACCENT));
        enabledBox.setChecked(config.enabled);
        enabledBox.setOnCheckedChangeListener((buttonView, isChecked) -> {
            if (syncingEnabled) {
                return;
            }
            // Reload first so layout/size changes made in game are kept, then save only the toggle.
            config = TouchControlsConfig.load(context);
            config.enabled = isChecked;
            config.save(context);
            listener.onStatus(isChecked
                    ? "Touch controls enabled."
                    : "Touch controls disabled. Turn them on here or edit touch-controls.json to show them again.");
        });
        parent.addView(enabledBox);

        Button resetButton = ImportUi.makeButton(context, "Reset touch controls to defaults", false);
        resetButton.setOnClickListener(v -> {
            config.resetDefaults();
            config.save(context);
            syncingEnabled = true;
            enabledBox.setChecked(true);
            syncingEnabled = false;
            listener.onStatus("Touch controls reset to defaults.");
        });
        parent.addView(resetButton);
    }

    /** Reloads touch-controls.json after the game Activity may have changed it. */
    void onResume() {
        config = TouchControlsConfig.load(context);
        syncingEnabled = true;
        enabledBox.setChecked(config.enabled);
        syncingEnabled = false;
    }
}
