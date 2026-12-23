package dev.lumen.screencast;

import android.content.ContentResolver;
import android.content.Context;
import android.content.Intent;
import android.content.UriPermission;
import android.database.Cursor;
import android.net.Uri;
import android.os.Build;
import android.provider.DocumentsContract;
import android.provider.DocumentsContract.Document;
import android.util.Log;

/** Read-only access to the local Screenshots folder the person picked. */
final class ScreenshotFolder {
    private static final String STORAGE = "com.android.externalstorage.documents";
    private static final int READ = Intent.FLAG_GRANT_READ_URI_PERMISSION;

    private ScreenshotFolder() {
    }

    static Intent picker() {
        String parent = "samsung".equalsIgnoreCase(Build.MANUFACTURER) ? "DCIM" : "Pictures";
        Uri start = DocumentsContract.buildDocumentUri(STORAGE, "primary:" + parent + "/Screenshots");
        return new Intent(Intent.ACTION_OPEN_DOCUMENT_TREE)
            .putExtra(DocumentsContract.EXTRA_INITIAL_URI, start)
            .addFlags(READ | Intent.FLAG_GRANT_PERSISTABLE_URI_PERMISSION);
    }

    private static boolean isScreenshots(Uri uri) {
        if (uri == null || !STORAGE.equals(uri.getAuthority()) || !DocumentsContract.isTreeUri(uri)) return false;
        String id = DocumentsContract.getTreeDocumentId(uri);
        return "Screenshots".equalsIgnoreCase(id.substring(id.lastIndexOf('/') + 1));
    }

    static Uri selected(Context context) {
        for (UriPermission grant : context.getContentResolver().getPersistedUriPermissions()) {
            if (grant.isReadPermission() && isScreenshots(grant.getUri())) return grant.getUri();
        }
        return null;
    }

    static boolean allow(Context context, Uri tree) {
        if (!isScreenshots(tree)) return false;
        try {
            context.getContentResolver().takePersistableUriPermission(tree, READ);
            return true;
        } catch (SecurityException e) {
            return false;
        }
    }

    static void forget(Context context) {
        Uri tree = selected(context);
        if (tree == null) return;
        try {
            context.getContentResolver().releasePersistableUriPermission(tree, READ);
        } catch (SecurityException ignored) {
            // Android already revoked access.
        }
    }

    /** Called on the picture worker. A notification's big picture can be a cropped thumbnail. */
    static byte[] read(Context context, Uri tree, long captureMs, long previousMs) {
        ContentResolver resolver = context.getContentResolver();
        Uri children = DocumentsContract.buildChildDocumentsUriUsingTree(tree, DocumentsContract.getTreeDocumentId(tree));
        String[] columns = {Document.COLUMN_DOCUMENT_ID, Document.COLUMN_DISPLAY_NAME,
            Document.COLUMN_MIME_TYPE, Document.COLUMN_LAST_MODIFIED};
        ScreenshotNotification.Files files = new ScreenshotNotification.Files(captureMs, previousMs);
        try (Cursor cursor = resolver.query(children, columns, null, null, null)) {
            if (cursor == null) return null;
            while (cursor.moveToNext()) {
                files.consider(cursor.getString(0), cursor.getString(1), cursor.getString(2), cursor.getLong(3));
            }
        } catch (RuntimeException e) {
            Log.w("LumenPictures", "Could not check the Screenshots folder", e);
            return null;
        }
        String id = files.match();
        return id == null ? null : ClipPictures.readScreenshot(context, DocumentsContract.buildDocumentUriUsingTree(tree, id));
    }
}
