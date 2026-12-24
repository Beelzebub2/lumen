package dev.lumen.screencast;

import android.app.Activity;
import android.app.AlertDialog;
import android.content.ContentResolver;
import android.content.Intent;
import android.database.Cursor;
import android.net.Uri;
import android.os.Bundle;
import android.os.ParcelFileDescriptor;
import android.provider.OpenableColumns;
import android.util.Log;
import android.widget.Toast;
import java.util.ArrayList;
import java.util.List;
import java.util.function.Consumer;

/**
 * "Send to PC" in Android's share sheet. Files go to a linked PC's downloads, a link opens in its browser, and other
 * text goes to the linked PCs' clipboards. Shows no window of its own, only which PC when there are several, and a
 * short message saying where it went.
 */
public class ShareActivity extends Activity {

    private static final String TAG = "LumenShare";
    /** As many as a PC shows well. */
    private static final int MOST = 500;

    @Override
    protected void onCreate(Bundle state) {
        super.onCreate(state);
        Intent intent = getIntent();
        List<Uri> files = files(intent);
        CharSequence text = Intent.ACTION_SEND.equals(intent.getAction()) ? intent.getCharSequenceExtra(Intent.EXTRA_TEXT) : null;
        if (!files.isEmpty()) {
            sendFiles(files);
        } else if (text == null || text.toString().trim().isEmpty()) {
            done(getString(R.string.share_nothing));
        } else if (Bridge.isPage(text.toString()) && Bridge.pcsFor(true).length > 0) {
            choose(Bridge.pcsFor(true), pc -> {
                Bridge.pageShared(pc[0], text.toString());
                done(getString(R.string.share_opened, pc[1]));
            });
        } else {
            sendText(text.toString());
        }
    }

    @SuppressWarnings("deprecation")
    private static List<Uri> files(Intent intent) {
        List<Uri> files = new ArrayList<>();
        if (Intent.ACTION_SEND.equals(intent.getAction())) {
            Uri one = intent.getParcelableExtra(Intent.EXTRA_STREAM);
            if (one != null) files.add(one);
        } else if (Intent.ACTION_SEND_MULTIPLE.equals(intent.getAction())) {
            ArrayList<Uri> all = intent.getParcelableArrayListExtra(Intent.EXTRA_STREAM);
            if (all != null) files.addAll(all.subList(0, Math.min(MOST, all.size())));
        }
        // Only what the other app may share: a path could name Lumen's own files.
        files.removeIf(file -> file == null || !ContentResolver.SCHEME_CONTENT.equals(file.getScheme()));
        return files;
    }

    private void sendText(String text) {
        int sent = Bridge.textShared(text);
        if (sent < 0) {
            done(getString(R.string.share_link_off));
        } else if (sent == 0) {
            done(getString(R.string.share_waiting));
        } else {
            done(getResources().getQuantityString(R.plurals.share_sent, sent, sent));
        }
    }

    private void sendFiles(List<Uri> files) {
        String[] pcs = Bridge.pcsFor(false);
        if (pcs.length > 0) {
            choose(pcs, pc -> open(files, pc));
        } else if (Bridge.linkedPcs() > 0) {
            done(getString(R.string.share_old_pc));
        } else {
            open(files, new String[] { "", "" });
        }
    }

    /** Asks which PC when there are several. Each is its ID and its name. */
    private void choose(String[] pcs, Consumer<String[]> then) {
        String[] names = new String[pcs.length];
        for (int index = 0; index < pcs.length; index++) names[index] = pcs[index].split("\n", 2)[1];
        if (pcs.length == 1) {
            then.accept(pcs[0].split("\n", 2));
            return;
        }
        new AlertDialog.Builder(this, android.R.style.Theme_DeviceDefault_Dialog_Alert)
            .setTitle(R.string.share_which)
            .setItems(names, (dialog, index) -> then.accept(pcs[index].split("\n", 2)))
            .setOnCancelListener(dialog -> finish())
            .show();
    }

    /**
     * Opens the files and hands them to Rust. The other app lets this activity read them, and only while it is there.
     * One that is still in the cloud takes a while, so that is off the main thread.
     */
    private void open(List<Uri> files, String[] pc) {
        new Thread(() -> {
            String[] names = new String[files.size()];
            long[] sizes = new long[files.size()];
            int[] opened = new int[files.size()];
            int count = 0;
            for (int index = 0; index < opened.length; index++) {
                Uri file = files.get(index);
                names[index] = "file";
                sizes[index] = -1;
                opened[index] = -1;
                try {
                    describe(file, index, names, sizes);
                    ParcelFileDescriptor descriptor = getContentResolver().openFileDescriptor(file, "r");
                    if (descriptor == null) continue;
                    if (descriptor.getStatSize() >= 0) sizes[index] = descriptor.getStatSize();
                    opened[index] = descriptor.detachFd();
                    count++;
                } catch (Exception e) {
                    Log.w(TAG, "Not opened: " + file, e);
                }
            }
            int told = Bridge.filesShared(pc[0], names, sizes, opened);
            String message;
            if (told < 0) {
                message = getString(R.string.share_link_off);
            } else if (count == 0) {
                message = getString(R.string.share_unreadable);
            } else if (told == 0) {
                message = getString(R.string.share_files_waiting);
            } else {
                message = getResources().getQuantityString(R.plurals.share_files_sent, count, count, pc[1]);
            }
            runOnUiThread(() -> done(message));
        }, "lumen-share").start();
    }

    private void describe(Uri file, int index, String[] names, long[] sizes) {
        String[] columns = { OpenableColumns.DISPLAY_NAME, OpenableColumns.SIZE };
        try (Cursor found = getContentResolver().query(file, columns, null, null, null)) {
            if (found == null || !found.moveToFirst()) return;
            int name = found.getColumnIndex(OpenableColumns.DISPLAY_NAME);
            int size = found.getColumnIndex(OpenableColumns.SIZE);
            if (name >= 0 && !found.isNull(name)) names[index] = found.getString(name);
            if (size >= 0 && !found.isNull(size)) sizes[index] = found.getLong(size);
        } catch (RuntimeException e) {
            Log.w(TAG, "Not described: " + file, e);
        }
    }

    private void done(String message) {
        Toast.makeText(getApplicationContext(), message, Toast.LENGTH_LONG).show();
        finish();
    }
}
