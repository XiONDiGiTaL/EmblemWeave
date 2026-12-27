package com.emblemweave.android;

import android.app.Activity;
import android.content.ContentResolver;
import android.content.Intent;
import android.database.Cursor;
import android.net.Uri;
import android.os.ParcelFileDescriptor;
import android.provider.DocumentsContract;
import android.provider.OpenableColumns;
import android.system.ErrnoException;
import android.system.Os;
import android.system.OsConstants;
import android.util.Log;

import org.json.JSONObject;

import java.io.File;
import java.io.FileDescriptor;
import java.io.FileOutputStream;
import java.io.IOException;
import java.io.InputStream;
import java.util.ArrayDeque;
import java.util.ArrayList;
import java.util.HashSet;
import java.util.List;
import java.util.Set;

/**
 * Storage Access Framework bridge for the Rust launcher shell.
 *
 * The Rust shell calls the embSaf* methods on MainActivity through JNI. This
 * class owns the Android side:
 *
 *  - ACTION_OPEN_DOCUMENT picks a .nup file and opens it as a seekable file
 *    descriptor (detached and handed to Rust, which owns and closes it);
 *  - ACTION_OPEN_DOCUMENT_TREE picks an extracted folder; scanning reports its
 *    file count and size, and staging copies it into app-private storage with
 *    a 1 MiB stream buffer, cancel support and a partial folder removed on
 *    failure or cancel;
 *  - takePersistableUriPermission keeps read access across restarts where the
 *    provider allows it.
 *
 * All long work runs on a worker thread. poll() returns one JSON object that
 * the Rust side reads with serde_json.
 */
final class SafBridge {
    static final int PICK_FILE = 0;
    static final int PICK_FOLDER = 1;

    private static final int REQUEST_PICK_FILE = 4721;
    private static final int REQUEST_PICK_FOLDER = 4722;
    private static final int COPY_BUFFER_BYTES = 1024 * 1024;
    private static final String TAG = "EmblemWeave";

    private final ContentResolver resolver;
    private final Object lock = new Object();

    private Activity activity;

    // Picker state: idle, picking, file_ready, file_taken, folder_ready, cancelled, error.
    private String state = "idle";
    private String error;
    private String uri;
    private String name;
    private int fd = -1;
    private long size = -1;
    private boolean persistent;

    // Folder scan and staging state:
    // idle, scanning, scan_done, scan_error, scan_cancelled,
    // staging, staged, stage_error, stage_cancelled.
    private String stageState = "idle";
    private String stageError;
    private String scanUri;
    /// Increments for every scan or stage request so stale results cannot be
    /// paired with a newer folder choice or a retry of the same folder.
    private long stageRequest;
    private long scanFiles;
    private long scanBytes;
    private long scanUnknown;
    private long scanDirs;
    private String stagedPath;
    private long stageFiles;
    private long stageBytes;
    private long stageTotal;
    private boolean workerActive;
    private volatile boolean cancelRequested;

    SafBridge(Activity activity) {
        this.activity = activity;
        this.resolver = activity.getApplicationContext().getContentResolver();
    }

    void shutdown() {
        cancelRequested = true;
        synchronized (lock) {
            activity = null;
        }
    }

    // ---- calls from the Rust shell ------------------------------------------------------------

    void pick(int kind) {
        final Activity host;
        synchronized (lock) {
            if (workerActive) {
                state = "error";
                error = "A folder check or copy is running. Cancel it before choosing another source.";
                return;
            }
            state = "picking";
            error = null;
            uri = null;
            name = null;
            fd = -1;
            size = -1;
            persistent = false;
            host = activity;
        }
        if (host == null) {
            synchronized (lock) {
                state = "error";
                error = "The Activity is not available.";
            }
            return;
        }
        host.runOnUiThread(() -> {
            Intent intent;
            int request;
            if (kind == PICK_FILE) {
                intent = new Intent(Intent.ACTION_OPEN_DOCUMENT);
                intent.addCategory(Intent.CATEGORY_OPENABLE);
                intent.setType("*/*");
                request = REQUEST_PICK_FILE;
            } else {
                intent = new Intent(Intent.ACTION_OPEN_DOCUMENT_TREE);
                request = REQUEST_PICK_FOLDER;
            }
            intent.addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION
                    | Intent.FLAG_GRANT_PERSISTABLE_URI_PERMISSION);
            if (kind == PICK_FOLDER) {
                intent.addFlags(Intent.FLAG_GRANT_PREFIX_URI_PERMISSION);
            }
            try {
                host.startActivityForResult(intent, request);
            } catch (RuntimeException e) {
                synchronized (lock) {
                    state = "error";
                    error = "Android could not open the document picker: " + messageOf(e);
                }
            }
        });
    }

    void onActivityResult(int requestCode, int resultCode, Intent data) {
        if (requestCode != REQUEST_PICK_FILE && requestCode != REQUEST_PICK_FOLDER) {
            return;
        }
        boolean folder = requestCode == REQUEST_PICK_FOLDER;
        if (resultCode != Activity.RESULT_OK) {
            synchronized (lock) {
                state = "cancelled";
                error = "No source was selected.";
            }
            return;
        }
        Uri picked = data == null ? null : data.getData();
        if (picked == null) {
            synchronized (lock) {
                state = "error";
                error = "The document picker returned no file.";
            }
            return;
        }
        boolean persisted = takePersistable(picked);
        if (folder) {
            synchronized (lock) {
                uri = picked.toString();
                name = queryTreeName(picked);
                fd = -1;
                size = -1;
                persistent = persisted;
                state = "folder_ready";
                error = null;
            }
        } else {
            openFileDescriptorFor(picked, persisted, false);
        }
    }

    /** Reopens the saved .nup document after a restart. */
    void openSavedFile(String savedUri) {
        Uri picked;
        try {
            picked = Uri.parse(savedUri);
        } catch (RuntimeException e) {
            synchronized (lock) {
                state = "error";
                error = "The saved .nup address is not valid: " + messageOf(e);
            }
            return;
        }
        openFileDescriptorFor(picked, false, true);
    }

    /** Marks the handed-over file descriptor as owned by Rust. */
    void ackFile() {
        synchronized (lock) {
            if ("file_ready".equals(state)) {
                state = "file_taken";
                fd = -1;
            }
        }
    }

    void scanFolder(final String folderUri) {
        final Uri tree;
        try {
            tree = Uri.parse(folderUri);
        } catch (RuntimeException e) {
            setStage("scan_error", "The folder address is not valid: " + messageOf(e));
            return;
        }
        synchronized (lock) {
            if (workerActive) {
                return;
            }
            cancelRequested = false;
            workerActive = true;
            stageRequest++;
            stageState = "scanning";
            stageError = null;
            scanUri = folderUri;
            scanFiles = 0;
            scanBytes = 0;
            scanUnknown = 0;
            scanDirs = 0;
            stagedPath = null;
            stageFiles = 0;
            stageBytes = 0;
            stageTotal = 0;
        }
        Thread worker = new Thread(() -> {
            TreeStats stats = new TreeStats();
            String failure = null;
            boolean cancelled = false;
            try {
                walkTree(tree, false, null, stats);
            } catch (Cancelled e) {
                cancelled = true;
            } catch (Exception e) {
                failure = messageOf(e);
            }
            synchronized (lock) {
                workerActive = false;
                if (cancelled) {
                    stageState = "scan_cancelled";
                    stageError = "Folder check was cancelled.";
                } else if (failure != null) {
                    stageState = "scan_error";
                    stageError = "The folder could not be checked: " + failure;
                } else {
                    scanFiles = stats.files;
                    scanBytes = stats.bytes;
                    scanUnknown = stats.unknown;
                    scanDirs = stats.dirs;
                    stageTotal = stats.bytes;
                    stageState = "scan_done";
                    stageError = null;
                }
            }
        }, "emb-saf-scan");
        worker.start();
    }

    void stageFolder(final String folderUri, final String destPath) {
        final Uri tree;
        final File dest;
        final File partial;
        final File backup;
        try {
            tree = Uri.parse(folderUri);
            dest = new File(destPath);
            File parent = dest.getParentFile();
            if (parent == null) {
                throw new IOException("The staging folder has no parent folder.");
            }
            if (!parent.isDirectory() && !parent.mkdirs()) {
                throw new IOException("Could not create " + parent.getAbsolutePath() + ".");
            }
            partial = new File(parent, dest.getName() + ".partial");
            backup = new File(parent, dest.getName() + ".old");
        } catch (RuntimeException | IOException e) {
            setStage("stage_error", "Folder staging could not start: " + messageOf(e));
            return;
        }
        synchronized (lock) {
            if (workerActive) {
                return;
            }
            cancelRequested = false;
            workerActive = true;
            stageRequest++;
            stageState = "staging";
            stageError = null;
            stageFiles = 0;
            stageBytes = 0;
            if (!folderUri.equals(scanUri)) {
                stageTotal = 0;
            }
            scanUri = folderUri;
            stagedPath = null;
        }
        Thread worker = new Thread(() -> {
            TreeStats stats = new TreeStats();
            String failure = null;
            boolean cancelled = false;
            try {
                if (!deleteTree(partial)) {
                    throw new IOException("Could not remove the partial copy left by an earlier attempt.");
                }
                if (!deleteTree(backup)) {
                    throw new IOException("Could not remove the backup folder left by an earlier attempt.");
                }
                if (!partial.mkdirs() && !partial.isDirectory()) {
                    throw new IOException("Could not create the partial staging folder.");
                }
                walkTree(tree, true, partial, stats);
                // Keep the previous staged copy until the new one is in place.
                boolean hadOld = dest.exists();
                if (hadOld && !dest.renameTo(backup)) {
                    throw new IOException("Could not move the previous staged copy aside at " + backup.getAbsolutePath() + ".");
                }
                if (!partial.renameTo(dest)) {
                    if (hadOld && !backup.renameTo(dest)) {
                        Log.w(TAG, "staged folder restore failed; previous copy remains at " + backup.getAbsolutePath());
                    }
                    throw new IOException("Could not move the staged folder into place at " + dest.getAbsolutePath() + ".");
                }
                if (hadOld && !deleteTree(backup)) {
                    Log.w(TAG, "staged folder replaced but the old backup remains at " + backup.getAbsolutePath());
                }
                synchronized (lock) {
                    workerActive = false;
                    stageState = "staged";
                    stageError = null;
                    stagedPath = dest.getAbsolutePath();
                    stageFiles = stats.files;
                    stageBytes = stats.bytes;
                }
            } catch (Cancelled e) {
                cancelled = true;
            } catch (Exception e) {
                failure = messageOf(e);
            }
            if (cancelled || failure != null) {
                boolean partialRemoved = deleteTree(partial);
                String cleanup = partialRemoved
                        ? " The partial copy was removed."
                        : " The partial copy could not be fully removed; the next staging attempt removes it.";
                synchronized (lock) {
                    workerActive = false;
                    if (cancelled) {
                        stageState = "stage_cancelled";
                        stageError = "Folder staging was cancelled." + cleanup;
                    } else {
                        stageState = "stage_error";
                        stageError = "Folder staging failed: " + failure + cleanup;
                    }
                }
            }
        }, "emb-saf-stage");
        worker.start();
    }

    void cancel() {
        cancelRequested = true;
    }

    String poll() {
        synchronized (lock) {
            JSONObject o = new JSONObject();
            put(o, "state", state);
            put(o, "error", error);
            put(o, "uri", uri);
            put(o, "name", name);
            put(o, "fd", fd);
            put(o, "size", size);
            put(o, "persistent", persistent);
            put(o, "stageState", stageState);
            put(o, "stageError", stageError);
            put(o, "stageUri", scanUri);
            put(o, "stageRequest", stageRequest);
            put(o, "scanFiles", scanFiles);
            put(o, "scanBytes", scanBytes);
            put(o, "scanUnknown", scanUnknown);
            put(o, "scanDirs", scanDirs);
            put(o, "stagedPath", stagedPath);
            put(o, "stageFiles", stageFiles);
            put(o, "stageBytes", stageBytes);
            put(o, "stageTotal", stageTotal);
            return o.toString();
        }
    }

    // ---- picker helpers -----------------------------------------------------------------------

    private boolean takePersistable(Uri picked) {
        try {
            resolver.takePersistableUriPermission(picked, Intent.FLAG_GRANT_READ_URI_PERMISSION);
            return true;
        } catch (RuntimeException e) {
            // Some providers grant only this session's access. The source still
            // works now; the shell tells the user it must be chosen again later.
            return false;
        }
    }

    /** Releases a saved read grant; session-only or already released grants are ignored. */
    void releasePersisted(String savedUri) {
        try {
            releasePersistableQuietly(Uri.parse(savedUri));
        } catch (RuntimeException ignored) {
            // A malformed URI cannot hold a grant.
        }
    }

    private void releasePersistableQuietly(Uri uri) {
        try {
            resolver.releasePersistableUriPermission(uri, Intent.FLAG_GRANT_READ_URI_PERMISSION);
        } catch (RuntimeException ignored) {
            // Session-only grants and grants the provider already dropped throw here.
        }
    }

    private void openFileDescriptorFor(Uri picked, boolean persisted, boolean saved) {
        ParcelFileDescriptor pfd = null;
        try {
            pfd = resolver.openFileDescriptor(picked, "r");
            if (pfd == null) {
                throw new IOException("The provider returned no file descriptor.");
            }
            FileDescriptor fileFd = pfd.getFileDescriptor();
            boolean seekable;
            try {
                Os.lseek(fileFd, 0, OsConstants.SEEK_CUR);
                seekable = true;
            } catch (ErrnoException e) {
                seekable = false;
            }
            if (!seekable) {
                throw new IOException("This provider gives a stream, not a seekable file. Put the .nup file in local device storage (for example Download) and choose it there.");
            }
            long stat = pfd.getStatSize();
            String display = queryDisplayName(picked);
            int rawFd = pfd.detachFd();
            pfd = null; // ownership moves to the Rust shell
            synchronized (lock) {
                uri = picked.toString();
                name = display;
                fd = rawFd;
                size = stat;
                persistent = persisted;
                state = "file_ready";
                error = null;
            }
        } catch (SecurityException e) {
            closeQuietly(pfd);
            if (persisted) {
                releasePersistableQuietly(picked);
            }
            synchronized (lock) {
                state = "error";
                error = saved
                        ? "Permission for the saved .nup file was lost. Choose the .nup file again."
                        : "Android refused access to this file: " + messageOf(e);
            }
        } catch (Exception e) {
            closeQuietly(pfd);
            if (persisted) {
                releasePersistableQuietly(picked);
            }
            synchronized (lock) {
                state = "error";
                error = (saved ? "The saved .nup file could not be opened: " : "The .nup file could not be opened: ") + messageOf(e);
            }
        }
    }

    private String queryTreeName(Uri treeUri) {
        try {
            Uri doc = DocumentsContract.buildDocumentUriUsingTree(treeUri, DocumentsContract.getTreeDocumentId(treeUri));
            String queried = queryDisplayName(doc);
            if (queried != null && !queried.isEmpty()) {
                return queried;
            }
        } catch (RuntimeException ignored) {
            // Fall through to the URI's last segment.
        }
        String last = treeUri.getLastPathSegment();
        return last == null || last.isEmpty() ? "selected folder" : last;
    }

    private String queryDisplayName(Uri docUri) {
        try (Cursor c = resolver.query(docUri, new String[]{OpenableColumns.DISPLAY_NAME}, null, null, null)) {
            if (c != null && c.moveToFirst()) {
                int idx = c.getColumnIndex(OpenableColumns.DISPLAY_NAME);
                if (idx >= 0 && !c.isNull(idx)) {
                    String value = c.getString(idx);
                    if (value != null && !value.isEmpty()) {
                        return value;
                    }
                }
            }
        } catch (RuntimeException ignored) {
            // Fall through to the URI's last segment.
        }
        String last = docUri.getLastPathSegment();
        return last == null || last.isEmpty() ? "selected document" : last;
    }

    // ---- folder tree scan and copy ------------------------------------------------------------

    private static final class TreeStats {
        long files;
        long bytes;
        long unknown;
        long dirs;
    }

    private static final class Doc {
        String id;
        String name;
        boolean dir;
        long size;
    }

    private static final class Cancelled extends Exception {
        Cancelled() {
            super("cancelled");
        }
    }

    private void walkTree(Uri treeUri, boolean copy, File destRoot, TreeStats stats)
            throws IOException, Cancelled {
        final String rootId;
        try {
            rootId = DocumentsContract.getTreeDocumentId(treeUri);
        } catch (RuntimeException e) {
            throw new IOException("The selected item is not a folder tree: " + messageOf(e));
        }
        final String rootPrefix = copy ? destRoot.getCanonicalPath() + File.separator : "";
        ArrayDeque<String[]> stack = new ArrayDeque<>();
        stack.push(new String[]{rootId, ""});
        Set<String> visited = new HashSet<>();
        visited.add(rootId);
        while (!stack.isEmpty()) {
            checkCancelled();
            String[] node = stack.pop();
            List<Doc> children = listChildren(treeUri, node[0]);
            for (Doc doc : children) {
                checkCancelled();
                if (doc.name == null || doc.name.isEmpty() || ".".equals(doc.name) || "..".equals(doc.name)
                        || doc.name.indexOf('/') >= 0 || doc.name.indexOf('\\') >= 0 || doc.name.indexOf('\0') >= 0) {
                    throw new IOException("The folder contains a name that cannot be stored safely: " + printable(doc.name) + ".");
                }
                String rel = node[1].isEmpty() ? doc.name : node[1] + "/" + doc.name;
                if (doc.dir) {
                    if (!visited.add(doc.id)) {
                        throw new IOException("The folder tree repeats a folder at " + rel + ". The provider's listing cannot be copied safely.");
                    }
                    stats.dirs++;
                    stack.push(new String[]{doc.id, rel});
                    if (copy) {
                        File sub = new File(destRoot, rel);
                        String canonical = sub.getCanonicalPath();
                        if (!canonical.equals(rootPrefix.substring(0, rootPrefix.length() - 1)) && !canonical.startsWith(rootPrefix)) {
                            throw new IOException("A folder entry escapes the staging folder: " + rel + ".");
                        }
                        if (!sub.isDirectory() && !sub.mkdirs()) {
                            throw new IOException("Could not create the folder " + rel + " in app storage.");
                        }
                    }
                    publish(copy, stats);
                } else if (!copy) {
                    stats.files++;
                    if (doc.size >= 0) {
                        stats.bytes += doc.size;
                    } else {
                        stats.unknown++;
                    }
                    publish(false, stats);
                } else {
                    File out = new File(destRoot, rel);
                    String canonical = out.getCanonicalPath();
                    if (!canonical.startsWith(rootPrefix)) {
                        throw new IOException("A file entry escapes the staging folder: " + rel + ".");
                    }
                    File parent = out.getParentFile();
                    if (parent != null && !parent.isDirectory() && !parent.mkdirs()) {
                        throw new IOException("Could not create the folder for " + rel + " in app storage.");
                    }
                    if (out.exists()) {
                        throw new IOException("The folder contains two files named " + rel + ". Rename one in the source folder and try again.");
                    }
                    Uri docUri = DocumentsContract.buildDocumentUriUsingTree(treeUri, doc.id);
                    copyDocument(docUri, out, stats);
                }
            }
        }
    }

    private List<Doc> listChildren(Uri treeUri, String parentId) throws IOException {
        Uri childrenUri = DocumentsContract.buildChildDocumentsUriUsingTree(treeUri, parentId);
        String[] projection = {
                DocumentsContract.Document.COLUMN_DOCUMENT_ID,
                DocumentsContract.Document.COLUMN_DISPLAY_NAME,
                DocumentsContract.Document.COLUMN_MIME_TYPE,
                DocumentsContract.Document.COLUMN_SIZE,
        };
        List<Doc> out = new ArrayList<>();
        Cursor cursor = null;
        try {
            cursor = resolver.query(childrenUri, projection, null, null, null);
            if (cursor == null) {
                throw new IOException("The provider returned no folder listing.");
            }
            int idIdx = cursor.getColumnIndexOrThrow(DocumentsContract.Document.COLUMN_DOCUMENT_ID);
            int nameIdx = cursor.getColumnIndexOrThrow(DocumentsContract.Document.COLUMN_DISPLAY_NAME);
            int mimeIdx = cursor.getColumnIndexOrThrow(DocumentsContract.Document.COLUMN_MIME_TYPE);
            int sizeIdx = cursor.getColumnIndexOrThrow(DocumentsContract.Document.COLUMN_SIZE);
            while (cursor.moveToNext()) {
                if (cursor.isNull(idIdx)) {
                    continue;
                }
                Doc doc = new Doc();
                doc.id = cursor.getString(idIdx);
                doc.name = cursor.isNull(nameIdx) ? null : cursor.getString(nameIdx);
                String mime = cursor.isNull(mimeIdx) ? "" : cursor.getString(mimeIdx);
                doc.dir = DocumentsContract.Document.MIME_TYPE_DIR.equals(mime);
                doc.size = cursor.isNull(sizeIdx) ? -1 : cursor.getLong(sizeIdx);
                out.add(doc);
            }
        } catch (SecurityException e) {
            throw new IOException("Access to the saved folder was lost. Choose the folder again. (" + messageOf(e) + ")");
        } catch (RuntimeException e) {
            throw new IOException("The provider refused to list the folder: " + messageOf(e));
        } finally {
            if (cursor != null) {
                try {
                    cursor.close();
                } catch (RuntimeException ignored) {
                    // Nothing useful to do with a close failure.
                }
            }
        }
        return out;
    }

    private void copyDocument(Uri docUri, File out, TreeStats stats) throws IOException, Cancelled {
        InputStream in = null;
        FileOutputStream os = null;
        stats.files++;
        try {
            try {
                in = resolver.openInputStream(docUri);
            } catch (SecurityException e) {
                throw new IOException("Access to the saved folder was lost while copying " + out.getName() + ". Choose the folder again.");
            }
            if (in == null) {
                throw new IOException("The provider returned no data for " + out.getName() + ".");
            }
            os = new FileOutputStream(out);
            byte[] buffer = new byte[COPY_BUFFER_BYTES];
            for (;;) {
                checkCancelled();
                int n = in.read(buffer);
                if (n < 0) {
                    break;
                }
                if (n == 0) {
                    continue;
                }
                os.write(buffer, 0, n);
                stats.bytes += n;
                publish(true, stats);
            }
        } catch (Cancelled e) {
            throw e;
        } catch (IOException e) {
            throw new IOException("Copying " + out.getName() + " failed: " + messageOf(e));
        } finally {
            closeQuietly(os);
            closeQuietly(in);
        }
    }

    private void publish(boolean copy, TreeStats stats) {
        synchronized (lock) {
            if (copy) {
                stageFiles = stats.files;
                stageBytes = stats.bytes;
            } else {
                scanFiles = stats.files;
                scanBytes = stats.bytes;
                scanUnknown = stats.unknown;
                scanDirs = stats.dirs;
            }
        }
    }

    private void checkCancelled() throws Cancelled {
        if (cancelRequested || Thread.currentThread().isInterrupted()) {
            throw new Cancelled();
        }
    }

    private void setStage(String newState, String message) {
        synchronized (lock) {
            stageState = newState;
            stageError = message;
        }
    }

    // ---- small helpers ------------------------------------------------------------------------

    private static boolean deleteTree(File file) {
        if (!file.exists()) {
            return true;
        }
        File[] children = file.listFiles();
        if (children != null) {
            for (File child : children) {
                deleteTree(child);
            }
        }
        return file.delete();
    }

    private static void closeQuietly(ParcelFileDescriptor pfd) {
        if (pfd != null) {
            try {
                pfd.close();
            } catch (IOException ignored) {
                // Closing a failed descriptor must not hide the real error.
            }
        }
    }

    private static void closeQuietly(InputStream in) {
        if (in != null) {
            try {
                in.close();
            } catch (IOException ignored) {
                // Closing a failed stream must not hide the real error.
            }
        }
    }

    private static void closeQuietly(FileOutputStream out) {
        if (out != null) {
            try {
                out.close();
            } catch (IOException ignored) {
                // Closing a failed stream must not hide the real error.
            }
        }
    }

    private static String printable(String value) {
        if (value == null) {
            return "(no name)";
        }
        StringBuilder b = new StringBuilder();
        for (int i = 0; i < value.length() && i < 80; i++) {
            char c = value.charAt(i);
            b.append(Character.isISOControl(c) ? '?' : c);
        }
        return b.toString();
    }

    private static String messageOf(Throwable t) {
        String message = t.getMessage();
        if (message == null || message.isEmpty()) {
            return t.getClass().getSimpleName();
        }
        return message;
    }

    private static void put(JSONObject o, String key, Object value) {
        try {
            o.put(key, value == null ? JSONObject.NULL : value);
        } catch (Exception ignored) {
            // A JSON key that cannot be stored would be a programming error; poll must still answer.
        }
    }
}
