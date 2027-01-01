// SPDX-License-Identifier: GPL-3.0-or-later
// Import screen for the standalone game APK (com.emblemweave.game).
//
// This is the launcher entry. It reuses the launcher's SAF storage rules (SafBridge,
// 512 MiB preflight margin, app-private source/game staging and live/<name>.nup link)
// to accept a .nup package or an extracted dump folder through Android's document
// picker, then validates the staged data with the runtime's nxrt::nup reader and NSO
// header rules before Start game opens EmblemWeaveGameActivity (SDLActivity).
package com.emblemweave.game;

import android.app.Activity;
import android.content.Intent;
import android.content.res.ColorStateList;
import android.graphics.Color;
import android.graphics.Insets;
import android.graphics.Typeface;
import android.os.Build;
import android.os.Bundle;
import android.os.Handler;
import android.os.Looper;
import android.os.StatFs;
import android.system.ErrnoException;
import android.system.Os;
import android.text.SpannableString;
import android.text.Spanned;
import android.text.style.ForegroundColorSpan;
import android.text.style.StyleSpan;
import android.util.Log;
import android.view.View;
import android.view.WindowInsets;
import android.widget.Button;
import android.widget.CheckBox;
import android.widget.LinearLayout;
import android.widget.ScrollView;
import android.widget.TextView;

import org.json.JSONArray;
import org.json.JSONException;
import org.json.JSONObject;

import java.io.File;
import java.io.FileInputStream;
import java.io.FileOutputStream;
import java.io.IOException;
import java.nio.charset.StandardCharsets;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;

public class EmblemWeaveImportActivity extends Activity {
    private static final String TAG = "EmblemWeaveGame";
    private static final String SETTINGS_FILE = "import-settings.json";
    private static final String STAGED_MARKER = "game.staged.json";
    private static final long POLL_MS = 200;

    private static final int PICK_NONE = 0;
    private static final int PICK_NUP = 1;
    private static final int PICK_FOLDER = 2;
    private static final int REOPEN_NUP = 3;
    private static final int PICK_EXEFS = 4;

    private static final int COLOR_BG = 0xFF081838;
    private static final int COLOR_TEXT = 0xFFF2F5FF;
    private static final int COLOR_MUTED = 0xFFB8C2D9;
    private static final int COLOR_OK = 0xFF7EE787;
    private static final int COLOR_WARN = 0xFFFFB454;
    private static final int COLOR_BAD = 0xFFFF6B6B;
    private static final int COLOR_ACCENT = 0xFF3F7FE8;
    private static final int COLOR_BUTTON = 0xFF22345E;

    /**
     * The seekable descriptor of the active .nup package. It is process-wide on
     * purpose: the SDL game Activity reads through source/game/romfs.nup, so the
     * descriptor must stay open while the game runs even if this Activity is
     * destroyed. A fresh process reopens the saved URI and recreates the links
     * before the game starts.
     */
    private static volatile int heldNupFd = -1;
    private static volatile String heldNupLinkName;

    private File dataRoot;
    private File sourceDir;
    private File gameDir;
    private File exefsStageDir;
    private File liveDir;
    private File settingsFile;

    private TouchControlsConfig touchConfig;
    private CheckBox touchEnabledBox;
    private boolean syncingTouchEnabled;
    private SafBridge bridge;
    private ExecutorService worker;
    private Handler handler;

    private TextView sourceView;
    private TextView statusView;
    private TextView folderStatusView;
    private TextView gpuHeadlineView;
    private TextView gpuDetailView;
    private TextView validationHeadlineView;
    private TextView validationDetailView;
    private LinearLayout folderPanel;
    private LinearLayout checksContainer;
    private Button pickNupButton;
    private Button pickFolderButton;
    private Button pickExefsButton;
    private Button stageFolderButton;
    private Button discardFolderButton;
    private Button cancelButton;
    private Button validateAgainButton;
    private Button startButton;

    private boolean destroyed;
    private JSONObject gpuCapability;
    private boolean gpuChecking = true;
    private boolean gpuReady;
    private boolean busy;
    private boolean scanning;
    private boolean staging;
    private boolean validationRunning;
    private long validationGeneration;
    private int pickKind = PICK_NONE;
    private PendingFolder pending;
    private SourceInfo saved;
    private JSONObject validation;

    private static final class SourceInfo {
        String kind = "";
        String uri = "";
        String displayName = "";
        boolean persistent;
        String stagedPath = "";
        long stagedFiles;
        long stagedBytes;
        String linkName = "";

        SourceInfo() {
        }

        SourceInfo(SourceInfo other) {
            kind = other.kind;
            uri = other.uri;
            displayName = other.displayName;
            persistent = other.persistent;
            stagedPath = other.stagedPath;
            stagedFiles = other.stagedFiles;
            stagedBytes = other.stagedBytes;
            linkName = other.linkName;
        }

        JSONObject toJson() throws JSONException {
            JSONObject o = new JSONObject();
            o.put("kind", kind);
            o.put("uri", uri);
            o.put("displayName", displayName);
            o.put("persistent", persistent);
            o.put("stagedPath", stagedPath);
            o.put("stagedFiles", stagedFiles);
            o.put("stagedBytes", stagedBytes);
            o.put("linkName", linkName);
            return o;
        }

        static SourceInfo fromJson(JSONObject o) {
            if (o == null) {
                return null;
            }
            SourceInfo s = new SourceInfo();
            s.kind = o.optString("kind", "");
            s.uri = o.optString("uri", "");
            s.displayName = o.optString("displayName", "");
            s.persistent = o.optBoolean("persistent", false);
            s.stagedPath = o.optString("stagedPath", "");
            s.stagedFiles = o.optLong("stagedFiles", 0);
            s.stagedBytes = o.optLong("stagedBytes", 0);
            s.linkName = o.optString("linkName", "");
            if (!"nup".equals(s.kind) && !"folder".equals(s.kind)) {
                return null;
            }
            if (s.uri.isEmpty() || s.displayName.isEmpty()) {
                return null;
            }
            return s;
        }
    }

    private static final class PendingFolder {
        String uri = "";
        String displayName = "";
        boolean persistent;
        long request = -1;
        long files;
        long bytes;
        long unknown;
        long dirs;
        boolean exefsOnly;
        boolean scanDone;
        boolean preflightOk;
        String preflightHeadline = "";
        String preflightDetail = "";
    }

    private final Runnable pollRunnable = new Runnable() {
        @Override
        public void run() {
            if (destroyed) {
                return;
            }
            pollBridge();
            handler.postDelayed(this, POLL_MS);
        }
    };

    @Override
    protected void onCreate(Bundle savedInstanceState) {
        super.onCreate(savedInstanceState);
        getWindow().setStatusBarColor(COLOR_BG);
        getWindow().setNavigationBarColor(COLOR_BG);

        dataRoot = new File(getFilesDir(), "EmblemWeave");
        sourceDir = new File(dataRoot, "source");
        gameDir = new File(sourceDir, "game");
        exefsStageDir = new File(sourceDir, "exefs-staged");
        liveDir = new File(dataRoot, "live");
        settingsFile = new File(dataRoot, SETTINGS_FILE);
        if (!dataRoot.isDirectory() && !dataRoot.mkdirs()) {
            Log.w(TAG, "could not create " + dataRoot.getAbsolutePath());
        }
        sourceDir.mkdirs();
        liveDir.mkdirs();
        touchConfig = TouchControlsConfig.load(this);

        buildUi();
        bridge = new SafBridge(this);
        worker = Executors.newSingleThreadExecutor(r -> new Thread(r, "emb-import"));
        handler = new Handler(Looper.getMainLooper());

        startGpuProbe();

        saved = loadSettings();
        refreshSourceView();
        renderValidation();
        if (saved != null && "nup".equals(saved.kind)) {
            if (new File(gameDir, "exefs").isDirectory() && new File(gameDir, "romfs.nup").exists() && heldNupFd >= 0) {
                startValidation("Checking the saved .nup source...");
            } else if (new File(gameDir, "exefs").isDirectory()) {
                pickKind = REOPEN_NUP;
                setStatus("Reopening the saved .nup package...");
                refreshButtons();
                bridge.openSavedFile(saved.uri);
            } else {
                setStatus("The saved .nup package is not staged in app storage. Choose the .nup package again.");
            }
        } else if (saved != null && "folder".equals(saved.kind)) {
            if (hasStagedGame() && markerMatches(saved)) {
                startValidation("Checking the saved staged folder...");
            } else {
                setStatus("The saved folder is not staged in app storage. Choose the dump folder again.");
            }
        } else if (hasStagedGame()) {
            startValidation("Checking game data staged in app storage...");
        } else {
            setStatus("No game data imported yet. Choose a .nup package or an extracted dump folder.");
        }
        refreshButtons();
        handler.postDelayed(pollRunnable, POLL_MS);
    }

    @Override
    protected void onResume() {
        super.onResume();
        // The game activity can change touch-controls.json while this screen is in the back stack.
        if (touchConfig != null && touchEnabledBox != null) {
            touchConfig = TouchControlsConfig.load(this);
            syncingTouchEnabled = true;
            touchEnabledBox.setChecked(touchConfig.enabled);
            syncingTouchEnabled = false;
        }
    }

    @Override
    protected void onActivityResult(int requestCode, int resultCode, Intent data) {
        super.onActivityResult(requestCode, resultCode, data);
        if (bridge != null) {
            bridge.onActivityResult(requestCode, resultCode, data);
        }
    }

    @Override
    protected void onDestroy() {
        destroyed = true;
        if (handler != null) {
            handler.removeCallbacksAndMessages(null);
        }
        if (bridge != null) {
            bridge.shutdown();
        }
        if (worker != null) {
            worker.shutdownNow();
        }
        // heldNupFd is deliberately not closed: the SDL game Activity may still be
        // reading source/game/romfs.nup through it in this process.
        super.onDestroy();
    }

    // ---- UI ------------------------------------------------------------------------------------

    private int dp(int value) {
        return Math.round(value * getResources().getDisplayMetrics().density);
    }

    @SuppressWarnings("deprecation")
    private void buildUi() {
        ScrollView scroll = new ScrollView(this);
        scroll.setFillViewport(true);
        scroll.setBackgroundColor(COLOR_BG);

        LinearLayout root = new LinearLayout(this);
        root.setOrientation(LinearLayout.VERTICAL);
        final int pad = dp(20);
        root.setPadding(pad, pad, pad, dp(32));
        // Android 15 (targetSdk 35) enforces edge-to-edge drawing. Keep the content
        // clear of the status bar, camera cutout and navigation bar on every API level.
        root.setOnApplyWindowInsetsListener((v, insets) -> {
            int left = pad;
            int top = pad;
            int right = pad;
            int bottom = dp(20);
            if (Build.VERSION.SDK_INT >= 30) {
                Insets bars = insets.getInsets(WindowInsets.Type.systemBars() | WindowInsets.Type.displayCutout());
                left += bars.left;
                top += bars.top;
                right += bars.right;
                bottom += bars.bottom;
            } else {
                left += insets.getSystemWindowInsetLeft();
                top += insets.getSystemWindowInsetTop();
                right += insets.getSystemWindowInsetRight();
                bottom += insets.getSystemWindowInsetBottom();
            }
            v.setPadding(left, top, right, bottom);
            return insets;
        });
        scroll.addView(root, new ScrollView.LayoutParams(ScrollView.LayoutParams.MATCH_PARENT, ScrollView.LayoutParams.WRAP_CONTENT));

        TextView title = new TextView(this);
        title.setText("EmblemWeave Runtime");
        title.setTextColor(COLOR_TEXT);
        title.setTextSize(24);
        title.setTypeface(Typeface.DEFAULT_BOLD);
        root.addView(title);

        TextView subtitle = new TextView(this);
        subtitle.setText("Import your own game data");
        subtitle.setTextColor(COLOR_MUTED);
        subtitle.setTextSize(15);
        subtitle.setPadding(0, dp(2), 0, dp(10));
        root.addView(subtitle);

        sourceView = new TextView(this);
        sourceView.setTextColor(COLOR_TEXT);
        sourceView.setTextSize(14);
        sourceView.setPadding(0, 0, 0, dp(8));
        root.addView(sourceView);

        root.addView(sectionTitle("Import game data"));

        pickNupButton = makeButton("Choose .nup package", true);
        pickNupButton.setOnClickListener(v -> startPickNup());
        root.addView(pickNupButton);

        pickFolderButton = makeButton("Choose extracted dump folder", false);
        pickFolderButton.setOnClickListener(v -> startPickFolder());
        root.addView(pickFolderButton);

        pickExefsButton = makeButton("Choose prepared ExeFS folder", false);
        pickExefsButton.setOnClickListener(v -> startPickExefs());
        root.addView(pickExefsButton);

        folderPanel = new LinearLayout(this);
        folderPanel.setOrientation(LinearLayout.VERTICAL);
        folderPanel.setVisibility(View.GONE);
        root.addView(folderPanel);

        folderStatusView = new TextView(this);
        folderStatusView.setTextColor(COLOR_TEXT);
        folderStatusView.setTextSize(13);
        folderStatusView.setPadding(0, dp(8), 0, 0);
        folderPanel.addView(folderStatusView);

        stageFolderButton = makeButton("Stage folder into app storage", true);
        stageFolderButton.setVisibility(View.GONE);
        stageFolderButton.setOnClickListener(v -> stagePendingFolder());
        folderPanel.addView(stageFolderButton);

        discardFolderButton = makeButton("Discard folder selection", false);
        discardFolderButton.setVisibility(View.GONE);
        discardFolderButton.setOnClickListener(v -> discardPendingFolder());
        folderPanel.addView(discardFolderButton);

        cancelButton = makeButton("Cancel folder work", false);
        cancelButton.setVisibility(View.GONE);
        cancelButton.setOnClickListener(v -> {
            if (bridge != null) {
                bridge.cancel();
                setStatus("Cancelling folder work...");
            }
            if (cancelButton != null) {
                cancelButton.setEnabled(false);
            }
        });
        folderPanel.addView(cancelButton);

        TextView importNote = new TextView(this);
        importNote.setText("A .nup package is read in place and its ExeFS is copied into app storage. "
                + "An extracted dump folder is copied into app storage after a free-space check. "
                + "The game host needs an uncompressed exefs/main. If a .nup or dump has a ZBIC-compressed main, "
                + "prepare the ExeFS on a PC with tools/nso/prepare_exefs.py, then choose that prepared folder here "
                + "to pair it with the imported game data without copying the whole dump again (or import a prepared dump folder).");
        importNote.setTextColor(COLOR_MUTED);
        importNote.setTextSize(12);
        importNote.setPadding(0, dp(10), 0, dp(6));
        root.addView(importNote);

        root.addView(sectionTitle("Touch controls"));

        TextView touchNote = new TextView(this);
        touchNote.setText("On-screen gamepad for play without a physical controller. It hides automatically when a controller is connected. "
                + "In game, tap TOUCH to change size, opacity, dead zone, D-pad and stick clicks, or to drag controls to new positions.");
        touchNote.setTextColor(COLOR_MUTED);
        touchNote.setTextSize(12);
        root.addView(touchNote);

        touchEnabledBox = new CheckBox(this);
        touchEnabledBox.setText("Show touch controls when no controller is connected");
        touchEnabledBox.setTextColor(COLOR_TEXT);
        touchEnabledBox.setTextSize(14);
        touchEnabledBox.setButtonTintList(ColorStateList.valueOf(COLOR_ACCENT));
        touchEnabledBox.setChecked(touchConfig.enabled);
        touchEnabledBox.setOnCheckedChangeListener((buttonView, isChecked) -> {
            if (syncingTouchEnabled) {
                return;
            }
            // Reload first so layout/size changes made in game are kept, then save only the toggle.
            touchConfig = TouchControlsConfig.load(EmblemWeaveImportActivity.this);
            touchConfig.enabled = isChecked;
            touchConfig.save(EmblemWeaveImportActivity.this);
            setStatus(isChecked
                    ? "Touch controls enabled."
                    : "Touch controls disabled. Turn them on here or edit touch-controls.json to show them again.");
        });
        root.addView(touchEnabledBox);

        Button resetTouchButton = makeButton("Reset touch controls to defaults", false);
        resetTouchButton.setOnClickListener(v -> {
            touchConfig.resetDefaults();
            touchConfig.save(EmblemWeaveImportActivity.this);
            syncingTouchEnabled = true;
            touchEnabledBox.setChecked(true);
            syncingTouchEnabled = false;
            setStatus("Touch controls reset to defaults.");
        });
        root.addView(resetTouchButton);

        root.addView(sectionTitle("Game data checks"));

        validationHeadlineView = new TextView(this);
        validationHeadlineView.setTextColor(COLOR_MUTED);
        validationHeadlineView.setTextSize(16);
        validationHeadlineView.setTypeface(Typeface.DEFAULT_BOLD);
        root.addView(validationHeadlineView);

        validationDetailView = new TextView(this);
        validationDetailView.setTextColor(COLOR_MUTED);
        validationDetailView.setTextSize(13);
        validationDetailView.setPadding(0, dp(2), 0, dp(4));
        root.addView(validationDetailView);

        checksContainer = new LinearLayout(this);
        checksContainer.setOrientation(LinearLayout.VERTICAL);
        root.addView(checksContainer);

        validateAgainButton = makeButton("Validate again", false);
        validateAgainButton.setOnClickListener(v -> {
            if (!isLocked() && pending == null && hasStagedGame()) {
                startValidation("Checking game data...");
            }
        });
        root.addView(validateAgainButton);

        root.addView(sectionTitle("GPU and Vulkan check"));

        gpuHeadlineView = new TextView(this);
        gpuHeadlineView.setTextColor(COLOR_MUTED);
        gpuHeadlineView.setTextSize(16);
        gpuHeadlineView.setTypeface(Typeface.DEFAULT_BOLD);
        root.addView(gpuHeadlineView);

        gpuDetailView = new TextView(this);
        gpuDetailView.setTextColor(COLOR_TEXT);
        gpuDetailView.setTextSize(13);
        gpuDetailView.setLineSpacing(0f, 1.15f);
        gpuDetailView.setPadding(0, dp(2), 0, dp(4));
        gpuDetailView.setTextIsSelectable(true);
        root.addView(gpuDetailView);

        startButton = makeButton("Start game", true);
        startButton.setOnClickListener(v -> startGame());
        root.addView(startButton);

        statusView = new TextView(this);
        statusView.setTextColor(COLOR_MUTED);
        statusView.setTextSize(13);
        statusView.setPadding(0, dp(14), 0, 0);
        statusView.setTextIsSelectable(true);
        root.addView(statusView);

        setContentView(scroll);
    }

    private TextView sectionTitle(String text) {
        TextView view = new TextView(this);
        view.setText(text);
        view.setTextColor(COLOR_TEXT);
        view.setTextSize(17);
        view.setTypeface(Typeface.DEFAULT_BOLD);
        view.setPadding(0, dp(18), 0, dp(4));
        return view;
    }

    private Button makeButton(String text, boolean primary) {
        Button button = new Button(this);
        button.setText(text);
        button.setAllCaps(false);
        button.setTextSize(15);
        button.setTextColor(Color.WHITE);
        button.setBackgroundTintList(ColorStateList.valueOf(primary ? COLOR_ACCENT : COLOR_BUTTON));
        LinearLayout.LayoutParams lp = new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT);
        lp.topMargin = dp(8);
        button.setLayoutParams(lp);
        return button;
    }

    private void addCheckView(String severity, String label, String detail) {
        TextView view = new TextView(this);
        String text = label + ": " + detail;
        SpannableString span = new SpannableString(text);
        span.setSpan(new StyleSpan(Typeface.BOLD), 0, label.length(), Spanned.SPAN_EXCLUSIVE_EXCLUSIVE);
        span.setSpan(new ForegroundColorSpan(colorFor(severity)), 0, span.length(), Spanned.SPAN_EXCLUSIVE_EXCLUSIVE);
        view.setText(span);
        view.setTextSize(13);
        view.setLineSpacing(0f, 1.15f);
        view.setPadding(0, dp(4), 0, dp(4));
        view.setTextIsSelectable(true);
        checksContainer.addView(view);
    }

    private static int colorFor(String severity) {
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

    private void setStatus(String message) {
        if (destroyed || statusView == null) {
            return;
        }
        statusView.setText(message);
        Log.i(TAG, message.replace('\n', ' '));
    }

    // ---- state and action helpers ---------------------------------------------------------------

    private boolean isLocked() {
        return busy || pickKind != PICK_NONE || scanning || staging || validationRunning;
    }

    private boolean hasStagedGame() {
        boolean exefs = new File(gameDir, "exefs").isDirectory();
        File romfs = new File(gameDir, "romfs");
        File nup = new File(gameDir, "romfs.nup");
        return exefs && (romfs.isDirectory() || romfs.isFile() || nup.isFile());
    }

    private boolean activeSourceReady() {
        if (validation == null || !validation.optBoolean("bootable", false)) {
            return false;
        }
        if (saved != null && "nup".equals(saved.kind)) {
            return heldNupFd >= 0 && heldNupLinkName != null && new File(gameDir, "romfs.nup").exists();
        }
        return true;
    }

    private void refreshButtons() {
        if (pickNupButton == null) {
            return;
        }
        boolean locked = isLocked();
        pickNupButton.setEnabled(!locked && pending == null);
        pickFolderButton.setEnabled(!locked && pending == null);
        pickExefsButton.setEnabled(!locked && pending == null && hasStagedGame());

        PendingFolder pf = pending;
        boolean scanReady = pf != null && pf.scanDone && !scanning && !staging;
        stageFolderButton.setText(pf != null && pf.exefsOnly
                ? "Stage prepared ExeFS into app storage" : "Stage folder into app storage");
        stageFolderButton.setVisibility(scanReady ? View.VISIBLE : View.GONE);
        stageFolderButton.setEnabled(scanReady && pf.preflightOk && !busy && !validationRunning);
        discardFolderButton.setVisibility(scanReady ? View.VISIBLE : View.GONE);
        discardFolderButton.setEnabled(scanReady && !busy && !validationRunning);
        cancelButton.setVisibility(scanning || staging ? View.VISIBLE : View.GONE);
        cancelButton.setEnabled(scanning || staging);
        cancelButton.setText(scanning ? "Cancel folder check" : "Cancel staging");

        validateAgainButton.setEnabled(!locked && pending == null && hasStagedGame());
        startButton.setEnabled(!locked && pending == null && gpuReady && activeSourceReady());
    }

    private void refreshSourceView() {
        if (sourceView == null) {
            return;
        }
        if (saved == null) {
            if (hasStagedGame()) {
                sourceView.setText("Current source: game data in app-private storage (staged outside the import screen).");
            } else {
                sourceView.setText("Current source: none");
            }
            return;
        }
        if ("nup".equals(saved.kind)) {
            sourceView.setText("Current source: .nup package \"" + saved.displayName + "\" (read in place"
                    + (saved.persistent ? ", saved access" : ", access for this session only") + ")");
        } else {
            if (hasStagedGame()) {
                sourceView.setText("Current source: staged dump folder \"" + saved.displayName + "\" ("
                        + saved.stagedFiles + " files, " + ImportRules.formatBytes(saved.stagedBytes)
                        + " in app storage" + (saved.persistent ? ", saved access" : ", access for this session only") + ")");
            } else {
                sourceView.setText("Current source: dump folder \"" + saved.displayName + "\" (not staged)");
            }
        }
    }

    private void renderValidation() {
        if (checksContainer == null) {
            return;
        }
        checksContainer.removeAllViews();
        if (validationRunning) {
            validationHeadlineView.setText("Checking game data");
            validationHeadlineView.setTextColor(COLOR_TEXT);
            validationDetailView.setText("Running the staged-data checks in the background...");
            return;
        }
        if (validation == null) {
            validationHeadlineView.setText("No game data checked yet");
            validationHeadlineView.setTextColor(COLOR_MUTED);
            validationDetailView.setText(hasStagedGame()
                    ? "Press Validate again to check the staged data."
                    : "Choose a .nup package or a dump folder to import game data.");
            return;
        }
        String worst = validation.optString("worst", "error");
        String headline = validation.optString("headline", "");
        boolean readable = validation.optBoolean("filesReadable", false);
        boolean bootable = validation.optBoolean("bootable", false);
        JSONArray checks = validation.optJSONArray("checks");
        int count = checks == null ? 0 : checks.length();
        validationHeadlineView.setText(headline);
        validationHeadlineView.setTextColor(colorFor(worst));
        validationDetailView.setText(count + " checks \u00b7 readable files: " + (readable ? "yes" : "no")
                + " \u00b7 bootable inputs: " + (bootable ? "present" : "missing"));
        if (checks != null) {
            for (int i = 0; i < checks.length(); i++) {
                JSONObject check = checks.optJSONObject(i);
                if (check == null) {
                    continue;
                }
                addCheckView(check.optString("severity", "info"), check.optString("label", "Check"),
                        check.optString("detail", ""));
            }
        }
    }

    private void startPickNup() {
        if (isLocked() || pending != null || bridge == null) {
            return;
        }
        pickKind = PICK_NUP;
        setStatus("Choose a .nup package in Android's file picker.");
        refreshButtons();
        bridge.pick(SafBridge.PICK_FILE);
    }

    private void startPickFolder() {
        if (isLocked() || pending != null || bridge == null) {
            return;
        }
        pickKind = PICK_FOLDER;
        setStatus("Choose the folder that holds the extracted game (with exefs and romfs).");
        refreshButtons();
        bridge.pick(SafBridge.PICK_FOLDER);
    }

    private void startPickExefs() {
        if (isLocked() || pending != null || bridge == null) {
            return;
        }
        if (!hasStagedGame()) {
            setStatus("Choose a .nup package or a dump folder first. The prepared ExeFS is paired with the imported game data.");
            refreshButtons();
            return;
        }
        pickKind = PICK_EXEFS;
        setStatus("Choose the PC-prepared ExeFS folder (the folder written by prepare_exefs.py).");
        refreshButtons();
        bridge.pick(SafBridge.PICK_FOLDER);
    }

    private void stagePendingFolder() {
        PendingFolder pf = pending;
        if (pf == null || !pf.scanDone || !pf.preflightOk || isLocked() || bridge == null) {
            return;
        }
        pf.request = -1;
        pf.scanDone = false;
        scanning = false;
        staging = true;
        folderStatusView.setText("Starting the folder copy...");
        stageFolderButton.setVisibility(View.GONE);
        discardFolderButton.setVisibility(View.GONE);
        cancelButton.setVisibility(View.VISIBLE);
        cancelButton.setEnabled(true);
        cancelButton.setText("Cancel staging");
        refreshButtons();
        bridge.stageFolder(pf.uri, pf.exefsOnly ? exefsStageDir.getAbsolutePath() : gameDir.getAbsolutePath());
    }

    private void discardPendingFolder() {
        PendingFolder pf = pending;
        if (pf == null || isLocked()) {
            return;
        }
        releaseFolderGrant(pf);
        pending = null;
        scanning = false;
        staging = false;
        folderPanel.setVisibility(View.GONE);
        setStatus("Folder selection discarded. Nothing was staged.");
        refreshButtons();
    }

    private void releaseFolderGrant(PendingFolder pf) {
        if (pf == null || !pf.persistent || pf.uri.isEmpty() || bridge == null) {
            return;
        }
        if (saved != null && pf.uri.equals(saved.uri)) {
            return;
        }
        bridge.releasePersisted(pf.uri);
    }

    private void startGpuProbe() {
        gpuChecking = true;
        gpuReady = false;
        renderGpuCapability();
        refreshButtons();
        final ExecutorService probeWorker = worker;
        if (probeWorker == null) {
            return;
        }
        probeWorker.execute(() -> {
            final JSONObject report = GpuCapabilityNative.probeReport();
            runOnUiThread(() -> {
                if (destroyed) {
                    return;
                }
                gpuCapability = report;
                gpuReady = report.optBoolean("ok", false);
                gpuChecking = false;
                renderGpuCapability();
                refreshButtons();
                if (!gpuReady) {
                    Log.w(TAG, "GPU capability check failed: " + report.optString("error", ""));
                }
            });
        });
    }

    private void renderGpuCapability() {
        if (gpuHeadlineView == null || gpuDetailView == null) {
            return;
        }
        if (gpuChecking) {
            gpuHeadlineView.setText("Checking GPU and Vulkan support");
            gpuHeadlineView.setTextColor(COLOR_MUTED);
            gpuDetailView.setText("Reading the Android Vulkan loader and GPU features...");
            return;
        }
        JSONObject report = gpuCapability;
        if (report == null) {
            gpuHeadlineView.setText("Vulkan 1.3 GPU unavailable");
            gpuHeadlineView.setTextColor(COLOR_BAD);
            gpuDetailView.setText("Vulkan 1.3 is not available on this device, so the game cannot start.\nReason: the GPU capability probe did not finish.");
            return;
        }
        boolean ok = report.optBoolean("ok", false);
        gpuHeadlineView.setText(ok ? "Vulkan 1.3 GPU ready" : "Vulkan 1.3 GPU unavailable");
        gpuHeadlineView.setTextColor(ok ? COLOR_OK : COLOR_BAD);
        String detail = report.optString("diagnostic", "");
        if (detail.isEmpty()) {
            detail = ok ? report.optString("summary", "") : report.optString("error", "Vulkan 1.3 is not available on this device.");
        }
        gpuDetailView.setTextColor(ok ? COLOR_MUTED : COLOR_TEXT);
        gpuDetailView.setText(detail);
    }

    private void startGame() {
        if (gpuChecking) {
            setStatus("Still checking GPU and Vulkan support. Try again in a moment.");
            refreshButtons();
            return;
        }
        if (!gpuReady) {
            setStatus("Cannot start: Vulkan 1.3 is not available on this device. See the GPU and Vulkan check above.");
            refreshButtons();
            return;
        }
        if (!activeSourceReady()) {
            setStatus("Game data is not ready to start. Check the game data errors first.");
            refreshButtons();
            return;
        }
        setStatus("Starting game...");
        startActivity(new Intent(this, EmblemWeaveGameActivity.class));
    }

    // ---- .nup and folder import workers ---------------------------------------------------------

    private void pollBridge() {
        if (bridge == null || destroyed) {
            return;
        }
        JSONObject poll;
        try {
            poll = new JSONObject(bridge.poll());
            handlePoll(poll);
        } catch (JSONException e) {
            Log.w(TAG, "import poll returned unreadable JSON", e);
        } catch (RuntimeException e) {
            Log.w(TAG, "import poll failed", e);
        }
    }

    private void handlePoll(JSONObject poll) {
        String state = poll.optString("state", "idle");
        if ("file_ready".equals(state)) {
            int fd = poll.optInt("fd", -1);
            if (fd >= 0 && (pickKind == PICK_NUP || pickKind == REOPEN_NUP)) {
                int kind = pickKind;
                pickKind = PICK_NONE;
                String name = poll.optString("name", "selected.nup");
                String uri = poll.optString("uri", "");
                long size = poll.optLong("size", -1);
                boolean persistent = poll.optBoolean("persistent", false);
                SourceInfo oldSaved = saved;
                bridge.ackFile();
                busy = true;
                setStatus(kind == REOPEN_NUP ? "Checking the saved .nup package..." : "Checking the .nup package...");
                refreshButtons();
                final int newFd = fd;
                final int kindForWorker = kind;
                worker.execute(() -> runNupWorker(newFd, name, uri, size, persistent, kindForWorker == REOPEN_NUP, oldSaved));
                return;
            }
        } else if ("folder_ready".equals(state)) {
            if (pickKind == PICK_FOLDER || pickKind == PICK_EXEFS) {
                final boolean exefsOnly = pickKind == PICK_EXEFS;
                pickKind = PICK_NONE;
                String uri = poll.optString("uri", "");
                String name = poll.optString("name", "Selected folder");
                boolean persistent = poll.optBoolean("persistent", false);
                if (uri.isEmpty()) {
                    setStatus("The picker returned no folder address.");
                    refreshButtons();
                    return;
                }
                PendingFolder old = pending;
                if (old != null && !old.uri.equals(uri)) {
                    releaseFolderGrant(old);
                }
                pending = new PendingFolder();
                pending.uri = uri;
                pending.displayName = name.trim().isEmpty() ? "Selected folder" : name;
                pending.persistent = persistent;
                pending.exefsOnly = exefsOnly;
                scanning = true;
                staging = false;
                folderPanel.setVisibility(View.VISIBLE);
                folderStatusView.setText(exefsOnly
                        ? "Checking the prepared ExeFS folder's files and size..."
                        : "Checking the folder's files and size...");
                stageFolderButton.setVisibility(View.GONE);
                discardFolderButton.setVisibility(View.GONE);
                cancelButton.setVisibility(View.VISIBLE);
                cancelButton.setEnabled(true);
                cancelButton.setText("Cancel folder check");
                setStatus(exefsOnly
                        ? "Folder selected. Checking whether it holds a prepared ExeFS..."
                        : "Folder selected. Checking its files and size...");
                refreshButtons();
                bridge.scanFolder(uri);
                // The poll snapshot still holds the previous stage state; do not pair it with the new folder.
                return;
            }
        } else if ("cancelled".equals(state)) {
            if (pickKind != PICK_NONE) {
                pickKind = PICK_NONE;
                setStatus("No source was selected.");
                refreshButtons();
            }
        } else if ("error".equals(state)) {
            if (pickKind != PICK_NONE) {
                int kind = pickKind;
                pickKind = PICK_NONE;
                String err = poll.optString("error", "The document picker failed.");
                if (kind == REOPEN_NUP) {
                    validation = null;
                    renderValidation();
                    setStatus("The saved .nup package could not be reopened: " + err + " Choose the .nup file again.");
                } else {
                    setStatus(err);
                }
                refreshButtons();
            }
        }

        handleFolderStage(poll);
    }

    private void handleFolderStage(JSONObject poll) {
        PendingFolder pf = pending;
        if (pf == null) {
            return;
        }
        String stageUri = poll.optString("stageUri", "");
        long request = poll.optLong("stageRequest", -1);
        if (!pf.uri.equals(stageUri) || request < 0) {
            return;
        }
        if (pf.request < 0) {
            pf.request = request;
        }
        if (pf.request != request) {
            return;
        }
        String stage = poll.optString("stageState", "idle");
        switch (stage) {
            case "scanning":
                scanning = true;
                staging = false;
                folderStatusView.setText("Checking folder... Found " + poll.optLong("scanFiles", 0) + " files ("
                        + ImportRules.formatBytes(poll.optLong("scanBytes", 0)) + ") in "
                        + poll.optLong("scanDirs", 0) + " folders so far. "
                        + poll.optLong("scanUnknown", 0) + " file(s) have no reported size.");
                cancelButton.setVisibility(View.VISIBLE);
                cancelButton.setEnabled(true);
                cancelButton.setText("Cancel folder check");
                refreshButtons();
                break;
            case "scan_done":
                if (!pf.scanDone) {
                    scanning = false;
                    staging = false;
                    pf.scanDone = true;
                    pf.files = poll.optLong("scanFiles", 0);
                    pf.bytes = poll.optLong("scanBytes", 0);
                    pf.unknown = poll.optLong("scanUnknown", 0);
                    pf.dirs = poll.optLong("scanDirs", 0);
                    if (pf.files == 0) {
                        pf.preflightOk = false;
                        pf.preflightHeadline = "The selected folder has no files";
                        pf.preflightDetail = "Choose the folder that holds the extracted game (with exefs and romfs).";
                        folderStatusView.setText(pf.preflightHeadline + "\n" + pf.preflightDetail);
                        setStatus("Folder check finished: the selected folder has no files.");
                    } else {
                        ImportRules.Preflight check = ImportRules.preflightStaging(
                                freeBytes(dataRoot), pf.bytes, pf.unknown);
                        pf.preflightOk = check.ok;
                        pf.preflightHeadline = check.headline;
                        pf.preflightDetail = check.detail;
                        folderStatusView.setText("Folder check finished: " + pf.files + " files ("
                                + ImportRules.formatBytes(pf.bytes) + ") in " + pf.dirs + " folders; "
                                + pf.unknown + " file(s) have no reported size.\n\n" + check.headline + "\n" + check.detail);
                        setStatus(check.ok
                                ? "Folder check finished. Press Stage folder into app storage to copy it."
                                : "Folder check finished, but staging cannot start: " + check.headline);
                    }
                    refreshButtons();
                }
                break;
            case "scan_error":
            case "scan_cancelled":
                scanning = false;
                staging = false;
                String scanErr = poll.optString("stageError", "The folder could not be checked.");
                releaseFolderGrant(pf);
                pending = null;
                folderPanel.setVisibility(View.GONE);
                setStatus(scanErr);
                refreshButtons();
                break;
            case "staging":
                scanning = false;
                staging = true;
                folderStatusView.setText("Staging folder: " + ImportRules.formatBytes(poll.optLong("stageBytes", 0))
                        + " of " + ImportRules.formatBytes(poll.optLong("stageTotal", 0)) + " known copied ("
                        + poll.optLong("stageFiles", 0) + " files). Keep the app open.");
                cancelButton.setVisibility(View.VISIBLE);
                cancelButton.setEnabled(true);
                cancelButton.setText("Cancel staging");
                refreshButtons();
                break;
            case "stage_error":
            case "stage_cancelled":
                scanning = false;
                staging = false;
                String stageErr = poll.optString("stageError", "Folder staging did not complete.");
                releaseFolderGrant(pf);
                pending = null;
                folderPanel.setVisibility(View.GONE);
                setStatus(stageErr);
                refreshButtons();
                break;
            case "staged":
                String stagedPath = poll.optString("stagedPath", "");
                long files = poll.optLong("stageFiles", 0);
                long bytes = poll.optLong("stageBytes", 0);
                scanning = false;
                staging = false;
                pending = null;
                folderPanel.setVisibility(View.GONE);
                if (pf.exefsOnly) {
                    if (!stagedPath.equals(exefsStageDir.getAbsolutePath()) || !exefsStageDir.isDirectory()) {
                        releaseFolderGrant(pf);
                        setStatus("The staged ExeFS folder is missing after the copy finished. Try again.");
                        refreshButtons();
                        break;
                    }
                    if (files == 0) {
                        releaseFolderGrant(pf);
                        setStatus("The prepared ExeFS folder contains no files. Choose it again.");
                        refreshButtons();
                        break;
                    }
                    installStagedExefs(pf);
                    break;
                }
                if (!gameDir.isDirectory() || !stagedPath.equals(gameDir.getAbsolutePath())) {
                    releaseFolderGrant(pf);
                    setStatus("The staged folder is missing after the copy finished. Try the folder again.");
                    refreshButtons();
                    break;
                }
                if (files == 0) {
                    releaseFolderGrant(pf);
                    setStatus("The staged folder contains no files. Choose the extracted game folder again.");
                    refreshButtons();
                    break;
                }
                SourceInfo info = new SourceInfo();
                info.kind = "folder";
                info.uri = pf.uri;
                info.displayName = pf.displayName;
                info.persistent = pf.persistent;
                info.stagedPath = stagedPath;
                info.stagedFiles = files;
                info.stagedBytes = bytes;
                adoptStagedFolder(info);
                break;
            default:
                break;
        }
    }

    private void adoptStagedFolder(SourceInfo info) {
        SourceInfo old = saved;
        closeHeldNup();
        try {
            clearLiveDir();
        } catch (IOException e) {
            Log.w(TAG, "clearing the live folder failed", e);
        }
        String warning = null;
        try {
            writeSettings(info);
        } catch (IOException e) {
            warning = "The folder is staged, but its settings could not be saved: " + e.getMessage();
        }
        try {
            writeMarker(info);
        } catch (IOException e) {
            Log.w(TAG, "writing game.staged.json failed", e);
        }
        saved = info;
        if (old != null && !old.uri.isEmpty() && !old.uri.equals(info.uri) && bridge != null) {
            bridge.releasePersisted(old.uri);
        }
        validation = null;
        refreshSourceView();
        renderValidation();
        startValidation(warning != null ? warning : "Folder staged in app storage. Checking game data...");
    }

    /** Swaps a staged PC-prepared ExeFS into the staged game folder without touching its RomFS. */
    private void installStagedExefs(PendingFolder pf) {
        releaseFolderGrant(pf);
        busy = true;
        setStatus("Installing the prepared ExeFS into the staged game data...");
        refreshButtons();
        worker.execute(() -> {
            String error = null;
            JSONObject resultValidation = null;
            final File target = new File(gameDir, "exefs");
            final File backup = new File(sourceDir, "exefs.old");
            try {
                if (!gameDir.isDirectory()) {
                    throw new IOException("The staged game folder is missing. Choose the .nup package or dump folder again.");
                }
                if (!new File(gameDir, "romfs").isDirectory()
                        && !new File(gameDir, "romfs").isFile()
                        && !new File(gameDir, "romfs.nup").isFile()) {
                    throw new IOException("The staged game folder has no RomFS source. Import the .nup package or dump folder again.");
                }
                File source = new File(exefsStageDir, "exefs");
                if (!new File(source, "main").isFile()) {
                    source = exefsStageDir;
                }
                if (!new File(source, "main").isFile()) {
                    throw new IOException("The selected folder has no main module. Choose the exefs folder written by "
                            + "tools/nso/prepare_exefs.py (it contains main, rtld, sdk, subsdk0, subsdk1 and subsdk2 "
                            + "directly) or a folder with an exefs/main file.");
                }
                if (!ImportRules.deleteTree(backup)) {
                    throw new IOException("Could not remove the previous ExeFS backup in app storage.");
                }
                boolean hadOld = target.isDirectory();
                if (hadOld && !target.renameTo(backup)) {
                    throw new IOException("Could not move the previous ExeFS aside. Free space and try again.");
                }
                if (!source.renameTo(target)) {
                    if (hadOld) {
                        backup.renameTo(target);
                    }
                    throw new IOException("Could not move the prepared ExeFS into place.");
                }
                ImportRules.deleteTree(backup);
                ImportRules.deleteTree(new File(sourceDir, STAGED_MARKER));
                resultValidation = new JSONObject(GameDataNative.validateGameData(gameDir.getAbsolutePath()));
            } catch (Throwable e) {
                error = messageOf(e);
            } finally {
                ImportRules.deleteTree(exefsStageDir);
            }
            final String errorFinal = error;
            final JSONObject validationFinal = resultValidation;
            runOnUiThread(() -> {
                if (destroyed) {
                    return;
                }
                busy = false;
                if (errorFinal != null) {
                    setStatus("Prepared ExeFS could not be installed: " + errorFinal);
                    refreshButtons();
                    return;
                }
                if (validationFinal != null) {
                    validation = validationFinal;
                }
                refreshSourceView();
                renderValidation();
                refreshButtons();
                boolean bootable = validation != null && validation.optBoolean("bootable", false);
                setStatus(bootable
                        ? "Prepared ExeFS installed. The game data is ready. Press Start game to run it."
                        : "Prepared ExeFS installed, but the checks still report errors. Read the checks above.");
            });
        });
    }

    private void runNupWorker(final int fd, final String displayName, final String uri, final long size,
                              final boolean persistent, final boolean reopen, final SourceInfo oldSaved) {
        boolean committed = false;
        boolean liveTouched = false;
        boolean movedOld = false;
        boolean installedNew = false;
        SourceInfo resultInfo = null;
        JSONObject resultValidation = null;
        String error = null;
        String warning = null;
        File backup = new File(sourceDir, "game.old");
        File partial = new File(sourceDir, "game.partial");
        final int oldFd = heldNupFd;
        final String oldLinkName = heldNupLinkName;
        try {
            final String livePath = "/proc/self/fd/" + fd;
            JSONObject info = new JSONObject(GameDataNative.inspectNup(livePath));
            if (!info.optBoolean("ok", false)) {
                throw new IOException(info.optString("error", "The .nup package could not be opened."));
            }
            if (!info.optBoolean("hasExefs", false)) {
                throw new IOException("The .nup package holds no ExeFS files.");
            }
            if (!info.optBoolean("hasMain", false)) {
                throw new IOException("The .nup package has no exefs/main module.");
            }
            if (!info.optBoolean("hasRomfs", false)) {
                throw new IOException("The .nup package holds no RomFS files.");
            }
            if (info.optBoolean("unsafeExefsPath", false)) {
                throw new IOException("The .nup package has an ExeFS path that cannot be stored safely.");
            }
            final long exefsBytes = info.optLong("exefsBytes", 0);
            final long exefsFiles = info.optLong("exefsFiles", 0);
            String linkName;
            if (reopen) {
                if (oldSaved == null || !"nup".equals(oldSaved.kind)) {
                    throw new IOException("There is no saved .nup source to reopen.");
                }
                if (!new File(gameDir, "exefs").isDirectory()) {
                    throw new IOException("The staged ExeFS is missing. Choose the .nup file again.");
                }
                linkName = oldSaved.linkName == null || oldSaved.linkName.isEmpty()
                        ? ImportRules.linkName(displayName) : oldSaved.linkName;
                liveTouched = true;
                installLiveLink(fd, linkName);
                refreshRomfsLink(linkName);
                resultInfo = new SourceInfo(oldSaved);
                if (displayName != null && !displayName.trim().isEmpty()) {
                    resultInfo.displayName = displayName;
                }
                if (!uri.isEmpty()) {
                    resultInfo.uri = uri;
                }
                resultInfo.persistent = oldSaved.persistent || persistent;
                resultInfo.linkName = linkName;
                resultInfo.stagedPath = gameDir.getAbsolutePath();
                try {
                    writeSettings(resultInfo);
                } catch (IOException e) {
                    warning = "The package is ready for now, but its settings could not be saved: " + e.getMessage();
                }
                if (oldFd >= 0 && oldFd != fd) {
                    closeFdQuietly(oldFd);
                }
                heldNupFd = fd;
                heldNupLinkName = linkName;
                committed = true;
            } else {
                ImportRules.Preflight check = ImportRules.preflightValidation(freeBytes(dataRoot), exefsBytes);
                if (!check.ok) {
                    throw new IOException(check.headline + " " + check.detail);
                }
                if (!ImportRules.deleteTree(partial) || !partial.mkdirs()) {
                    throw new IOException("Could not create the partial staging folder.");
                }
                JSONObject extracted = new JSONObject(GameDataNative.extractNupExefs(
                        livePath, new File(partial, "exefs").getAbsolutePath()));
                if (!extracted.optBoolean("ok", false)) {
                    throw new IOException(extracted.optString("error", "Copying the ExeFS failed."));
                }
                long gotFiles = extracted.optLong("files", 0);
                long gotBytes = extracted.optLong("bytes", 0);
                if (gotFiles <= 0 || gotFiles != exefsFiles || gotBytes != exefsBytes) {
                    throw new IOException("The ExeFS copy does not match the package table (copied " + gotFiles
                            + " files, expected " + exefsFiles + ").");
                }
                linkName = ImportRules.linkName(displayName);
                createSymlink("../../live/" + linkName, new File(partial, "romfs.nup"));
                liveTouched = true;
                installLiveLink(fd, linkName);
                ImportRules.deleteTree(backup);
                boolean hadOld = gameDir.exists();
                if (hadOld) {
                    if (!gameDir.renameTo(backup)) {
                        throw new IOException("Could not move the previous staged copy aside. Free space or close apps using it and try again.");
                    }
                    movedOld = true;
                }
                if (!partial.renameTo(gameDir)) {
                    throw new IOException("Could not move the imported copy into place in app storage.");
                }
                installedNew = true;
                ImportRules.deleteTree(backup);
                ImportRules.deleteTree(new File(sourceDir, STAGED_MARKER));
                movedOld = false;
                resultInfo = new SourceInfo();
                resultInfo.kind = "nup";
                resultInfo.uri = uri;
                resultInfo.displayName = displayName == null || displayName.trim().isEmpty()
                        ? "selected.nup" : displayName;
                resultInfo.persistent = persistent
                        || (oldSaved != null && uri.equals(oldSaved.uri) && oldSaved.persistent);
                resultInfo.stagedPath = gameDir.getAbsolutePath();
                resultInfo.stagedFiles = gotFiles;
                resultInfo.stagedBytes = gotBytes;
                resultInfo.linkName = linkName;
                try {
                    writeSettings(resultInfo);
                } catch (IOException e) {
                    warning = "The package is ready for now, but its settings could not be saved: " + e.getMessage();
                }
                if (oldFd >= 0 && oldFd != fd) {
                    closeFdQuietly(oldFd);
                }
                heldNupFd = fd;
                heldNupLinkName = linkName;
                committed = true;
                if (oldSaved != null && !oldSaved.uri.isEmpty() && !oldSaved.uri.equals(uri) && bridge != null) {
                    bridge.releasePersisted(oldSaved.uri);
                }
            }
            try {
                resultValidation = new JSONObject(GameDataNative.validateGameData(gameDir.getAbsolutePath()));
            } catch (Exception ve) {
                resultValidation = localErrorValidation("Validation failed: " + messageOf(ve));
            }
        } catch (Throwable e) {
            error = messageOf(e);
        } finally {
            if (!committed) {
                if (installedNew) {
                    ImportRules.deleteTree(gameDir);
                }
                if (movedOld && backup.exists()) {
                    backup.renameTo(gameDir);
                }
                ImportRules.deleteTree(partial);
                if (liveTouched) {
                    try {
                        if (oldFd >= 0 && oldLinkName != null) {
                            installLiveLink(oldFd, oldLinkName);
                            if (new File(gameDir, "exefs").isDirectory()) {
                                refreshRomfsLink(oldLinkName);
                            }
                        } else {
                            clearLiveDir();
                        }
                    } catch (Exception rollback) {
                        Log.w(TAG, "restoring the previous live link failed", rollback);
                    }
                }
                closeFdQuietly(fd);
                if (persistent && !reopen && bridge != null && (oldSaved == null || !uri.equals(oldSaved.uri))) {
                    bridge.releasePersisted(uri);
                }
            }
        }
        final boolean okFinal = committed;
        final SourceInfo infoFinal = resultInfo;
        final JSONObject validationFinal = resultValidation;
        final String errorFinal = error;
        final String warningFinal = warning;
        final boolean reopenFinal = reopen;
        final long sizeFinal = size;
        runOnUiThread(() -> {
            if (destroyed) {
                return;
            }
            busy = false;
            if (!okFinal) {
                setStatus((reopenFinal ? "The saved .nup package could not be reopened: " : "Import failed: ") + errorFinal);
                refreshButtons();
                return;
            }
            saved = infoFinal;
            if (validationFinal != null) {
                validation = validationFinal;
            }
            refreshSourceView();
            renderValidation();
            String sizeNote = sizeFinal > 0 ? " (" + ImportRules.formatBytes(sizeFinal) + ")" : "";
            boolean bootable = validationFinal != null && validationFinal.optBoolean("bootable", false);
            setStatus(warningFinal != null ? warningFinal
                    : (reopenFinal ? "Saved .nup package reopened. Its ExeFS was not copied again."
                                   : "Package ready" + sizeNote + ". Its ExeFS was copied to app storage and the checks ran."
                                           + (bootable ? "" : " If exefs/main is ZBIC-compressed, press Choose prepared ExeFS folder to pair a PC-prepared ExeFS.")));
            refreshButtons();
        });
    }

    private void startValidation(String message) {
        if (destroyed) {
            return;
        }
        if (!hasStagedGame()) {
            validation = localErrorValidation("No staged game data was found. Import a .nup package or a dump folder.");
            renderValidation();
            refreshButtons();
            return;
        }
        validationGeneration++;
        final long generation = validationGeneration;
        validationRunning = true;
        validation = null;
        setStatus(message);
        renderValidation();
        refreshButtons();
        worker.execute(() -> {
            String result = null;
            try {
                result = GameDataNative.validateGameData(gameDir.getAbsolutePath());
            } catch (Throwable t) {
                Log.w(TAG, "validation failed", t);
            }
            final String text = result;
            runOnUiThread(() -> {
                if (destroyed || generation != validationGeneration) {
                    return;
                }
                validationRunning = false;
                if (text == null) {
                    validation = localErrorValidation("Game-data validation stopped unexpectedly.");
                } else {
                    try {
                        validation = new JSONObject(text);
                    } catch (JSONException e) {
                        validation = localErrorValidation("Game-data validation returned an unreadable result: " + e.getMessage());
                    }
                }
                refreshSourceView();
                renderValidation();
                refreshButtons();
                String headline = validation.optString("headline", "Game data checks finished.");
                setStatus(headline + (validation.optBoolean("bootable", false)
                        ? ". Press Start game to run it." : ". Fix the errors above before starting."));
            });
        });
    }

    // ---- file helpers --------------------------------------------------------------------------

    private static JSONObject localErrorValidation(String message) {
        JSONObject o = new JSONObject();
        try {
            o.put("worst", "error");
            o.put("headline", "Game data has errors");
            o.put("filesReadable", false);
            o.put("bootable", false);
            JSONArray checks = new JSONArray();
            JSONObject check = new JSONObject();
            check.put("severity", "error");
            check.put("label", "Game file");
            check.put("detail", message);
            checks.put(check);
            o.put("checks", checks);
        } catch (JSONException ignored) {
            // JSONObject only rejects non-finite numbers here; every value is a string or boolean.
        }
        return o;
    }

    private SourceInfo loadSettings() {
        JSONObject json = readJsonFile(settingsFile);
        return json == null ? null : SourceInfo.fromJson(json);
    }

    private boolean markerMatches(SourceInfo info) {
        JSONObject json = readJsonFile(new File(sourceDir, STAGED_MARKER));
        SourceInfo marker = json == null ? null : SourceInfo.fromJson(json);
        return marker != null
                && "folder".equals(marker.kind)
                && info.uri.equals(marker.uri)
                && gameDir.getAbsolutePath().equals(marker.stagedPath)
                && new File(gameDir, "exefs").isDirectory();
    }

    private static JSONObject readJsonFile(File file) {
        if (!file.isFile()) {
            return null;
        }
        try (FileInputStream in = new FileInputStream(file)) {
            byte[] data = new byte[(int) Math.min(file.length(), 256 * 1024)];
            int read = 0;
            while (read < data.length) {
                int n = in.read(data, read, data.length - read);
                if (n < 0) {
                    break;
                }
                read += n;
            }
            if (read <= 0) {
                return null;
            }
            return new JSONObject(new String(data, 0, read, StandardCharsets.UTF_8));
        } catch (IOException | JSONException | RuntimeException e) {
            Log.w(TAG, "could not read " + file.getName(), e);
            return null;
        }
    }

    private void writeSettings(SourceInfo info) throws IOException {
        try {
            writeJsonFile(settingsFile, info.toJson());
        } catch (JSONException e) {
            throw new IOException("Could not encode the import settings: " + e.getMessage());
        }
    }

    private void writeMarker(SourceInfo info) throws IOException {
        try {
            writeJsonFile(new File(sourceDir, STAGED_MARKER), info.toJson());
        } catch (JSONException e) {
            throw new IOException("Could not encode the staging record: " + e.getMessage());
        }
    }

    private static void writeJsonFile(File target, JSONObject json) throws IOException {
        File parent = target.getParentFile();
        if (parent != null && !parent.isDirectory() && !parent.mkdirs()) {
            throw new IOException("Could not create " + parent.getAbsolutePath() + ".");
        }
        File temp = new File(target.getParentFile(), target.getName() + ".tmp");
        byte[] bytes;
        try {
            bytes = json.toString(2).getBytes(StandardCharsets.UTF_8);
        } catch (JSONException e) {
            throw new IOException("Could not encode " + target.getName() + ": " + e.getMessage());
        }
        try (FileOutputStream out = new FileOutputStream(temp)) {
            out.write(bytes);
            out.flush();
        }
        if (!temp.renameTo(target)) {
            // On some file systems renameTo does not replace an existing file.
            if (target.exists() && target.delete() && temp.renameTo(target)) {
                return;
            }
            throw new IOException("Could not replace " + target.getAbsolutePath() + ".");
        }
    }

    private Long freeBytes(File path) {
        try {
            StatFs stat = new StatFs(path.getAbsolutePath());
            return stat.getAvailableBytes();
        } catch (RuntimeException e) {
            return null;
        }
    }

    private void clearLiveDir() throws IOException {
        if (!liveDir.isDirectory() && !liveDir.mkdirs()) {
            throw new IOException("Could not create the live folder.");
        }
        File[] entries = liveDir.listFiles();
        if (entries == null) {
            throw new IOException("Could not list the live folder.");
        }
        for (File entry : entries) {
            if (!ImportRules.deleteTree(entry)) {
                throw new IOException("Could not remove " + entry.getName() + " from the live folder.");
            }
        }
    }

    private void installLiveLink(int fd, String linkName) throws IOException {
        clearLiveDir();
        File link = new File(liveDir, linkName);
        createSymlink("/proc/self/fd/" + fd, link);
        if (!link.isFile()) {
            deleteQuietly(link);
            throw new IOException("The selected .nup could not be opened through its file descriptor. Choose the file again or copy it to local device storage.");
        }
    }

    private void refreshRomfsLink(String linkName) throws IOException {
        if (!gameDir.isDirectory()) {
            throw new IOException("The staged game folder is missing.");
        }
        File romfs = new File(gameDir, "romfs.nup");
        deleteQuietly(romfs);
        createSymlink("../../live/" + linkName, romfs);
        if (!romfs.isFile()) {
            throw new IOException("The staged RomFS link could not be created.");
        }
    }

    private static void createSymlink(String target, File link) throws IOException {
        File parent = link.getParentFile();
        if (parent != null && !parent.isDirectory() && !parent.mkdirs()) {
            throw new IOException("Could not create " + parent.getAbsolutePath() + ".");
        }
        try {
            Os.symlink(target, link.getAbsolutePath());
        } catch (ErrnoException e) {
            throw new IOException("Could not create the link " + link.getName() + ": " + e.getMessage());
        }
    }

    private void closeHeldNup() {
        int old = heldNupFd;
        heldNupFd = -1;
        heldNupLinkName = null;
        if (old >= 0) {
            closeFdQuietly(old);
        }
    }

    private static void closeFdQuietly(int fd) {
        if (fd < 0) {
            return;
        }
        try {
            GameDataNative.closeFd(fd);
        } catch (Throwable t) {
            Log.w(TAG, "could not close descriptor " + fd, t);
        }
    }

    private static void deleteQuietly(File file) {
        if (file != null && !ImportRules.deleteTree(file)) {
            Log.w(TAG, "could not delete " + file.getAbsolutePath());
        }
    }

    private static String messageOf(Throwable t) {
        String message = t.getMessage();
        if (message == null || message.isEmpty()) {
            return t.getClass().getSimpleName();
        }
        return message;
    }
}
