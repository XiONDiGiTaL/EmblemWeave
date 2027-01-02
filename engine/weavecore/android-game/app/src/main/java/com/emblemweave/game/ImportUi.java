// SPDX-License-Identifier: GPL-3.0-or-later
// Shared colors and small view builders for the game APK import screen.
package com.emblemweave.game;

import android.content.Context;
import android.content.res.ColorStateList;
import android.graphics.Color;
import android.graphics.Typeface;
import android.text.SpannableString;
import android.text.Spanned;
import android.text.style.ForegroundColorSpan;
import android.text.style.StyleSpan;
import android.widget.Button;
import android.widget.LinearLayout;
import android.widget.TextView;

final class ImportUi {
    static final int COLOR_BG = 0xFF081838;
    static final int COLOR_TEXT = 0xFFF2F5FF;
    static final int COLOR_MUTED = 0xFFB8C2D9;
    static final int COLOR_OK = 0xFF7EE787;
    static final int COLOR_WARN = 0xFFFFB454;
    static final int COLOR_BAD = 0xFFFF6B6B;
    static final int COLOR_ACCENT = 0xFF3F7FE8;
    static final int COLOR_BUTTON = 0xFF22345E;

    private ImportUi() {
    }

    static int dp(Context context, int value) {
        return Math.round(value * context.getResources().getDisplayMetrics().density);
    }

    static TextView sectionTitle(Context context, String text) {
        TextView view = new TextView(context);
        view.setText(text);
        view.setTextColor(COLOR_TEXT);
        view.setTextSize(17);
        view.setTypeface(Typeface.DEFAULT_BOLD);
        view.setPadding(0, dp(context, 18), 0, dp(context, 4));
        return view;
    }

    static Button makeButton(Context context, String text, boolean primary) {
        Button button = new Button(context);
        button.setText(text);
        button.setAllCaps(false);
        button.setTextSize(15);
        button.setTextColor(Color.WHITE);
        button.setBackgroundTintList(ColorStateList.valueOf(primary ? COLOR_ACCENT : COLOR_BUTTON));
        LinearLayout.LayoutParams lp = new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT);
        lp.topMargin = dp(context, 8);
        button.setLayoutParams(lp);
        return button;
    }

    static void addCheckView(LinearLayout container, Context context, String severity, String label, String detail) {
        TextView view = new TextView(context);
        String text = label + ": " + detail;
        SpannableString span = new SpannableString(text);
        span.setSpan(new StyleSpan(Typeface.BOLD), 0, label.length(), Spanned.SPAN_EXCLUSIVE_EXCLUSIVE);
        span.setSpan(new ForegroundColorSpan(colorFor(severity)), 0, span.length(), Spanned.SPAN_EXCLUSIVE_EXCLUSIVE);
        view.setText(span);
        view.setTextSize(13);
        view.setLineSpacing(0f, 1.15f);
        view.setPadding(0, dp(context, 4), 0, dp(context, 4));
        view.setTextIsSelectable(true);
        container.addView(view);
    }

    static int colorFor(String severity) {
        if ("error".equals(severity)) {
            return COLOR_BAD;
        }
        if ("warn".equals(severity)) {
            return COLOR_WARN;
        }
        if ("ok".equals(severity)) {
            return COLOR_OK;
        }
        return COLOR_MUTED;
    }
}
