// SPDX-License-Identifier: GPL-3.0-or-later
// Platform rules for Android game-data import, ported from the launcher's
// apps/emblemweave/src/saf.rs: free-space preflight arithmetic and safe link
// names. Keeping the same numbers and messages makes the import screen's
// storage checks match the launcher's Storage tab.
package com.emblemweave.game;

import android.system.ErrnoException;
import android.system.Os;
import android.system.OsConstants;
import android.system.StructStat;

import java.io.File;
import java.util.Locale;

final class ImportRules {
    /** Free space kept beyond the bytes a folder staging or ExeFS copy needs. */
    static final long PREFLIGHT_MARGIN = 512L * 1024L * 1024L;

    private ImportRules() {
    }

    static final class Preflight {
        final boolean ok;
        final String headline;
        final String detail;

        Preflight(boolean ok, String headline, String detail) {
            this.ok = ok;
            this.headline = headline;
            this.detail = detail;
        }
    }

    static String formatBytes(long bytes) {
        final double kib = 1024.0;
        final double mib = kib * 1024.0;
        final double gib = mib * 1024.0;
        final double value = (double) bytes;
        if (value >= gib) {
            return String.format(Locale.ROOT, "%.2f GiB", value / gib);
        }
        if (value >= mib) {
            return String.format(Locale.ROOT, "%.1f MiB", value / mib);
        }
        if (value >= kib) {
            return String.format(Locale.ROOT, "%.1f KiB", value / kib);
        }
        return bytes + " B";
    }

    /** Preflight for copying an extracted dump folder into app-private storage. */
    static Preflight preflightStaging(Long freeBytes, long knownTotalBytes, long unknownFiles) {
        final long needed;
        final String unknownNote = unknownFiles > 0
                ? " " + unknownFiles + " file(s) do not report a size, so the copy may be larger; staging stops with an error if storage runs out."
                : "";
        if (freeBytes == null) {
            return new Preflight(false, "Free space is unknown",
                    "The app could not read the free space of its private storage, so it did not start a copy.");
        }
        final long free = freeBytes;
        if (knownTotalBytes > Long.MAX_VALUE - PREFLIGHT_MARGIN) {
            return new Preflight(false, "Folder size is too large to stage",
                    "The provider reports " + formatBytes(knownTotalBytes)
                            + ", which overflows the space check. This folder cannot be staged." + unknownNote);
        }
        needed = knownTotalBytes + PREFLIGHT_MARGIN;
        if (free < needed) {
            return new Preflight(false, "Not enough free space to stage this folder",
                    "The folder reports " + formatBytes(knownTotalBytes) + ", and staging keeps "
                            + formatBytes(PREFLIGHT_MARGIN) + " free as working margin. App storage has "
                            + formatBytes(free) + " free. Free space, or choose a .nup package to read in place."
                            + unknownNote);
        }
        return new Preflight(true, "This folder fits in app storage",
                "Staging copies " + formatBytes(knownTotalBytes) + " into app storage and keeps "
                        + formatBytes(PREFLIGHT_MARGIN) + " free as working margin. App storage has "
                        + formatBytes(free) + " free." + unknownNote);
    }

    /**
     * Preflight for a .nup package. The package is read in place through a
     * seekable file descriptor; the import copies the ExeFS into app storage
     * (workingBytes) and keeps the margin free beside it.
     */
    static Preflight preflightValidation(Long freeBytes, long workingBytes) {
        if (freeBytes == null) {
            return new Preflight(false, "Free space is unknown",
                    "The app could not read the free space of its private storage, so validation cannot check room for its working files.");
        }
        final long free = freeBytes;
        if (workingBytes > Long.MAX_VALUE - PREFLIGHT_MARGIN) {
            return new Preflight(false, "Working files are too large to validate",
                    "The package needs " + formatBytes(workingBytes) + " of working files, which overflows the space check.");
        }
        final long needed = workingBytes + PREFLIGHT_MARGIN;
        if (free < needed) {
            return new Preflight(false, "Not enough free space to import this package",
                    "The .nup package is read in place, but the import copies its ExeFS into app storage: about "
                            + formatBytes(workingBytes) + " of working files plus " + formatBytes(PREFLIGHT_MARGIN)
                            + " kept free as margin. App storage has " + formatBytes(free) + " free.");
        }
        return new Preflight(true, "There is room to import this package",
                "The .nup package is not copied. The import copies its ExeFS into app storage: about "
                        + formatBytes(workingBytes) + " of working files plus " + formatBytes(PREFLIGHT_MARGIN)
                        + " kept free as margin; app storage has " + formatBytes(free) + " free.");
    }

    /** Safe link name for a selected .nup document, matching the launcher's saf::link_name. */
    static String linkName(String displayName) {
        String leaf = displayName == null ? "" : displayName;
        int cut = Math.max(leaf.lastIndexOf('/'), leaf.lastIndexOf('\\'));
        if (cut >= 0) {
            leaf = leaf.substring(cut + 1);
        }
        leaf = leaf.trim();
        StringBuilder cleaned = new StringBuilder();
        for (int i = 0; i < leaf.length(); i++) {
            char c = leaf.charAt(i);
            if (Character.isISOControl(c) || c == '/' || c == '\\' || c == ':' || c == '\0') {
                cleaned.append('_');
            } else {
                cleaned.append(c);
            }
        }
        String name = cleaned.toString();
        int start = 0;
        int end = name.length();
        while (start < end && (name.charAt(start) == '.' || Character.isWhitespace(name.charAt(start)))) {
            start++;
        }
        while (end > start && (name.charAt(end - 1) == '.' || Character.isWhitespace(name.charAt(end - 1)))) {
            end--;
        }
        name = name.substring(start, end);
        if (name.isEmpty()) {
            name = "selected.nup";
        }
        if (!name.toLowerCase(Locale.ROOT).endsWith(".nup")) {
            name = name + ".nup";
        }
        if (name.length() > 96) {
            String stem = name.substring(0, 92);
            int s = stem.length();
            while (s > 0 && (stem.charAt(s - 1) == '.' || Character.isWhitespace(stem.charAt(s - 1)))) {
                s--;
            }
            name = stem.substring(0, s) + ".nup";
        }
        return name;
    }

    /** True only when the path itself is a symbolic link (a dangling link counts). */
    static boolean isSymlink(File file) {
        if (file == null) {
            return false;
        }
        try {
            StructStat st = Os.lstat(file.getAbsolutePath());
            return (st.st_mode & OsConstants.S_IFMT) == OsConstants.S_IFLNK;
        } catch (ErrnoException e) {
            return false;
        }
    }

    private static boolean existsNoFollow(File file) {
        try {
            Os.lstat(file.getAbsolutePath());
            return true;
        } catch (ErrnoException e) {
            return false;
        }
    }

    /**
     * Deletes a file, symbolic link or directory tree without following symlinks.
     * Dangling links are removed like any other link, and a missing path counts
     * as already deleted. Returns false only when an entry remains.
     */
    static boolean deleteTree(File file) {
        if (file == null) {
            return true;
        }
        final String path = file.getAbsolutePath();
        final StructStat st;
        try {
            st = Os.lstat(path);
        } catch (ErrnoException e) {
            return e.errno == OsConstants.ENOENT || e.errno == OsConstants.ENOTDIR;
        }
        final boolean dir = (st.st_mode & OsConstants.S_IFMT) == OsConstants.S_IFDIR;
        final boolean link = (st.st_mode & OsConstants.S_IFMT) == OsConstants.S_IFLNK;
        if (dir && !link) {
            File[] children = file.listFiles();
            if (children != null) {
                for (File child : children) {
                    if (!deleteTree(child)) {
                        return false;
                    }
                }
            }
        }
        return file.delete() || !existsNoFollow(file);
    }
}
