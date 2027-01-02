package dev.lumen.screencast;

import android.Manifest;
import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.app.PendingIntent;
import android.content.ActivityNotFoundException;
import android.content.ContentResolver;
import android.content.ContentUris;
import android.content.ContentValues;
import android.content.Context;
import android.content.Intent;
import android.content.pm.PackageManager;
import android.database.Cursor;
import android.graphics.Bitmap;
import android.graphics.ImageDecoder;
import android.media.MediaMetadataRetriever;
import android.net.Uri;
import android.os.Build;
import android.os.Environment;
import android.os.Handler;
import android.os.Looper;
import android.os.ParcelFileDescriptor;
import android.os.StatFs;
import android.os.storage.StorageManager;
import android.os.storage.StorageVolume;
import android.provider.MediaStore;
import android.util.Log;
import android.util.Size;
import android.webkit.MimeTypeMap;
import java.io.ByteArrayOutputStream;
import java.io.File;
import java.io.IOException;
import java.util.HashMap;
import java.util.Locale;
import java.util.Map;
import org.json.JSONArray;
import org.json.JSONException;
import org.json.JSONObject;

/**
 * Files a PC sends, which go to a folder of their own in Download, and the photos and folders it may look through. Rust asks, on its own
 * threads, and has checked Lumen's settings; Android checks its permissions here. Answers are JSON: what was asked for,
 * or {"why": …} with a reason lumen-link knows.
 */
final class PhoneFiles {

    private static final String TAG = "LumenFiles";
    private static final String FOLDER = BuildConfig.RECEIVED_FOLDER;
    private static final String MOVING_CHANNEL = "files";
    private static final String DONE_CHANNEL = "files_done";
    private static final int MOVING_NOTIFICATION = 7;
    private static final int DONE_NOTIFICATION = 8;
    /** Files that arrive this soon after each other share a notification. */
    private static final long TOGETHER_MS = 6_000;
    /** The largest thumbnails that Android keeps, about: it answers with one of these when asked for more. */
    private static final int THUMBNAIL_SIDE = 512;

    private static final Handler main = new Handler(Looper.getMainLooper());
    /** Files on their way, by Rust's number: how the notification describes them. Main thread only. */
    private static final Map<Long, String> moving = new HashMap<>();
    private static int arrived;
    private static long arrivedAt;
    private static volatile Uri kept;

    private PhoneFiles() {
    }

    static String no(String why, String detail) {
        try {
            return new JSONObject().put("why", why).put("detail", detail == null ? "" : detail).toString();
        } catch (JSONException impossible) {
            return "{\"why\":\"failed\"}";
        }
    }

    static String failed(Exception e) {
        Log.w(TAG, "Not done", e);
        return no(e instanceof SecurityException ? "not-allowed" : "failed", e.getMessage());
    }

    // Files from a PC.

    /** Starts a file in Download/FOLDER: {"fd", "uri"}. Other apps don't see it until it is kept. */
    static String create(Context context, String json) {
        ContentResolver resolver = context.getContentResolver();
        Uri uri = null;
        try {
            JSONObject about = new JSONObject(json);
            String name = about.getString("name");
            String folder = about.getString("folder");
            if (room(Environment.getExternalStorageDirectory().getPath()) < about.getLong("size")) return no("full", null);
            ContentValues values = new ContentValues();
            values.put(MediaStore.MediaColumns.DISPLAY_NAME, name);
            values.put(MediaStore.MediaColumns.MIME_TYPE, type(name));
            values.put(MediaStore.MediaColumns.RELATIVE_PATH,
                Environment.DIRECTORY_DOWNLOADS + "/" + FOLDER + (folder.isEmpty() ? "" : "/" + folder));
            values.put(MediaStore.MediaColumns.IS_PENDING, 1);
            uri = resolver.insert(MediaStore.Downloads.EXTERNAL_CONTENT_URI, values);
            if (uri == null) return no("failed", "Android made no file");
            ParcelFileDescriptor file = resolver.openFileDescriptor(uri, "w");
            if (file == null) throw new IOException("Android opened no file");
            return new JSONObject().put("fd", file.detachFd()).put("uri", uri.toString()).toString();
        } catch (Exception e) {
            if (uri != null) drop(context, uri.toString());
            return failed(e);
        }
    }

    /** All of the file is there: shows it to other apps. Returns the name it got: {"name"}. */
    static String keep(Context context, String address) {
        Uri uri = Uri.parse(address);
        try {
            ContentValues values = new ContentValues();
            values.put(MediaStore.MediaColumns.IS_PENDING, 0);
            if (context.getContentResolver().update(uri, values, null, null) < 1) return no("gone", null);
            kept = uri;
            String name = "";
            try (Cursor cursor = context.getContentResolver().query(uri, new String[] { MediaStore.MediaColumns.DISPLAY_NAME }, null, null, null)) {
                if (cursor != null && cursor.moveToFirst()) name = cursor.getString(0);
            }
            return new JSONObject().put("name", name).toString();
        } catch (Exception e) {
            return failed(e);
        }
    }

    static void drop(Context context, String address) {
        try {
            context.getContentResolver().delete(Uri.parse(address), null, null);
        } catch (RuntimeException e) {
            Log.w(TAG, "Half a file is left", e);
        }
    }

    private static String type(String name) {
        int dot = name.lastIndexOf('.');
        String known = dot < 0 ? null : MimeTypeMap.getSingleton().getMimeTypeFromExtension(name.substring(dot + 1).toLowerCase(Locale.ROOT));
        return known == null ? "application/octet-stream" : known;
    }

    /** How many bytes fit in the storage that `path` is in. */
    static long room(String path) {
        try {
            return new StatFs(path).getAvailableBytes();
        } catch (IllegalArgumentException e) {
            return Long.MAX_VALUE;
        }
    }

    // The storage.

    static boolean allowed(Context context, String what) {
        switch (what) {
            case "photos":
                if (Build.VERSION.SDK_INT >= 34 && has(context, Manifest.permission.READ_MEDIA_VISUAL_USER_SELECTED)) return true;
                return has(context, Build.VERSION.SDK_INT >= 33 ? Manifest.permission.READ_MEDIA_IMAGES : Manifest.permission.READ_EXTERNAL_STORAGE);
            case "storage":
                return Build.VERSION.SDK_INT >= 30 ? Environment.isExternalStorageManager() : has(context, Manifest.permission.WRITE_EXTERNAL_STORAGE);
            case "wallpaper":
                // All-files special access is requested for remote file management, not for wallpaper.
                if (BuildConfig.PLAY_DISTRIBUTION && Build.VERSION.SDK_INT >= 33) return false;
                // From Android 13 on, only what may read every file may read the wallpaper.
                return Build.VERSION.SDK_INT >= 33 ? Environment.isExternalStorageManager() : has(context, Manifest.permission.READ_EXTERNAL_STORAGE);
            case "texts":
                return has(context, Manifest.permission.READ_SMS) && has(context, Manifest.permission.SEND_SMS);
            case "calls":
                return has(context, Manifest.permission.READ_PHONE_STATE) && has(context, Manifest.permission.ANSWER_PHONE_CALLS);
            default:
                return false;
        }
    }

    static boolean has(Context context, String permission) {
        return context.checkSelfPermission(permission) == PackageManager.PERMISSION_GRANTED;
    }

    /** What to ask Android for. A PC works with less: without the call log it shows no numbers, for one. */
    static String[] permissions(String what) {
        switch (what) {
            case "photos":
                if (Build.VERSION.SDK_INT >= 34) {
                    return new String[] { Manifest.permission.READ_MEDIA_IMAGES, Manifest.permission.READ_MEDIA_VIDEO,
                        Manifest.permission.READ_MEDIA_VISUAL_USER_SELECTED };
                }
                if (Build.VERSION.SDK_INT >= 33) return new String[] { Manifest.permission.READ_MEDIA_IMAGES, Manifest.permission.READ_MEDIA_VIDEO };
                return new String[] { Manifest.permission.READ_EXTERNAL_STORAGE };
            case "storage":
                return new String[] { Manifest.permission.READ_EXTERNAL_STORAGE, Manifest.permission.WRITE_EXTERNAL_STORAGE };
            case "wallpaper":
                return new String[] { Manifest.permission.READ_EXTERNAL_STORAGE };
            case "texts":
                return new String[] { Manifest.permission.READ_SMS, Manifest.permission.SEND_SMS, Manifest.permission.READ_CONTACTS };
            case "calls":
                return new String[] { Manifest.permission.READ_PHONE_STATE, Manifest.permission.READ_CALL_LOG, Manifest.permission.ANSWER_PHONE_CALLS,
                    Manifest.permission.CALL_PHONE, Manifest.permission.READ_CONTACTS };
            default:
                return new String[0];
        }
    }

    /** The phone's own storage and its memory cards: {"places": [[name, path], …]}. */
    static String places(Context context) {
        if (!allowed(context, "storage")) return no("not-allowed", null);
        try {
            JSONArray places = new JSONArray();
            for (StorageVolume volume : context.getSystemService(StorageManager.class).getStorageVolumes()) {
                File folder = Build.VERSION.SDK_INT >= 30 ? volume.getDirectory() : volume.isPrimary() ? Environment.getExternalStorageDirectory() : null;
                if (folder != null && Environment.MEDIA_MOUNTED.equals(volume.getState())) {
                    places.put(new JSONArray().put(volume.getDescription(context)).put(folder.getPath()));
                }
            }
            return new JSONObject().put("places", places).toString();
        } catch (Exception e) {
            return failed(e);
        }
    }

    // Photos and videos.

    private static final String[] PHOTO = {
        MediaStore.Files.FileColumns._ID,
        MediaStore.MediaColumns.DISPLAY_NAME,
        MediaStore.MediaColumns.DATE_TAKEN,
        MediaStore.MediaColumns.DATE_ADDED,
        MediaStore.MediaColumns.WIDTH,
        MediaStore.MediaColumns.HEIGHT,
        MediaStore.MediaColumns.SIZE,
        MediaStore.MediaColumns.DURATION,
        MediaStore.Files.FileColumns.MEDIA_TYPE,
        MediaStore.MediaColumns.ORIENTATION,
    };

    /** The newest photos and videos, or the ones older than `before`: {"photos", "more"}. */
    static String photos(Context context, String before, String count) {
        if (!allowed(context, "photos")) return no("not-allowed", null);
        Uri files = MediaStore.Files.getContentUri(MediaStore.VOLUME_EXTERNAL);
        String kind = MediaStore.Files.FileColumns.MEDIA_TYPE + " IN (" + MediaStore.Files.FileColumns.MEDIA_TYPE_IMAGE + ","
            + MediaStore.Files.FileColumns.MEDIA_TYPE_VIDEO + ")";
        // Newest by when they came to the phone: a photo from years ago that was sent today is a recent one.
        String order = MediaStore.MediaColumns.DATE_ADDED + " DESC, " + MediaStore.Files.FileColumns._ID + " DESC";
        String[] args = null;
        try {
            if (!before.isEmpty()) {
                long id = Long.parseLong(before);
                long added;
                try (Cursor last = context.getContentResolver().query(ContentUris.withAppendedId(files, id),
                        new String[] { MediaStore.MediaColumns.DATE_ADDED }, null, null, null)) {
                    if (last == null || !last.moveToFirst()) return no("gone", null);
                    added = last.getLong(0);
                }
                String date = MediaStore.MediaColumns.DATE_ADDED;
                kind += " AND (" + date + " < ? OR (" + date + " = ? AND " + MediaStore.Files.FileColumns._ID + " < ?))";
                args = new String[] { Long.toString(added), Long.toString(added), Long.toString(id) };
            }
            int most = Integer.parseInt(count);
            JSONArray photos = new JSONArray();
            boolean more = false;
            try (Cursor found = context.getContentResolver().query(files, PHOTO, kind, args, order)) {
                while (found != null && found.moveToNext()) {
                    if (photos.length() >= most) {
                        more = true;
                        break;
                    }
                    long taken = found.getLong(2);
                    boolean turned = found.getInt(9) % 180 != 0;
                    boolean video = found.getInt(8) == MediaStore.Files.FileColumns.MEDIA_TYPE_VIDEO;
                    JSONObject photo = new JSONObject()
                        .put("id", Long.toString(found.getLong(0)))
                        .put("name", found.isNull(1) ? "" : found.getString(1))
                        .put("time", taken > 0 ? taken : Math.max(0, found.getLong(3)) * 1000)
                        .put("width", Math.max(0, found.getInt(turned ? 5 : 4)))
                        .put("height", Math.max(0, found.getInt(turned ? 4 : 5)))
                        .put("size", Math.max(0, found.getLong(6)));
                    if (video) photo.put("video", Math.max(0, found.getLong(7)));
                    photos.put(photo);
                }
            }
            return new JSONObject().put("photos", photos).put("more", more).toString();
        } catch (Exception e) {
            return failed(e);
        }
    }

    private static Uri photo(String id) {
        return ContentUris.withAppendedId(MediaStore.Files.getContentUri(MediaStore.VOLUME_EXTERNAL), Long.parseLong(id));
    }

    /** Opens a photo or video: {"fd", "name", "size", "modified"}. */
    static String open(Context context, String id) {
        try {
            Uri uri = photo(id);
            JSONObject about = new JSONObject();
            String[] columns = { MediaStore.MediaColumns.DISPLAY_NAME, MediaStore.MediaColumns.DATE_MODIFIED, MediaStore.Files.FileColumns.MEDIA_TYPE };
            try (Cursor found = context.getContentResolver().query(uri, columns, null, null, null)) {
                if (found == null || !found.moveToFirst()) return no("gone", null);
                int kind = found.getInt(2);
                // Only what the gallery shows: other files are behind a setting of their own.
                if (kind != MediaStore.Files.FileColumns.MEDIA_TYPE_IMAGE && kind != MediaStore.Files.FileColumns.MEDIA_TYPE_VIDEO) return no("gone", null);
                about.put("name", found.getString(0)).put("modified", Math.max(0, found.getLong(1)) * 1000);
            }
            ParcelFileDescriptor file = context.getContentResolver().openFileDescriptor(uri, "r");
            if (file == null) return no("gone", null);
            if (file.getStatSize() >= 0) about.put("size", file.getStatSize());
            return about.put("fd", file.detachFd()).toString();
        } catch (java.io.FileNotFoundException e) {
            return no("gone", null);
        } catch (Exception e) {
            return failed(e);
        }
    }

    /** A JPEG of a photo or video that fits in a square of `side` pixels; null when there is none. */
    static byte[] thumbnail(Context context, String id, int side) {
        try {
            Bitmap picture = side > THUMBNAIL_SIDE ? large(context, id, side) : null;
            if (picture == null) picture = context.getContentResolver().loadThumbnail(photo(id), new Size(side, side), null);
            ByteArrayOutputStream file = new ByteArrayOutputStream(32 * 1024);
            picture.compress(Bitmap.CompressFormat.JPEG, 82, file);
            picture.recycle();
            return file.toByteArray();
        } catch (IOException | RuntimeException | OutOfMemoryError e) {
            return null;
        }
    }

    /**
     * The picture itself, upright and made to fit, for a side that Android's thumbnails are too small for. Null for what
     * can't be read this way, such as some raw photos.
     */
    private static Bitmap large(Context context, String id, int side) {
        Uri uri = photo(id);
        ContentResolver resolver = context.getContentResolver();
        try {
            String type = resolver.getType(uri);
            if (type != null && type.startsWith("video/")) {
                MediaMetadataRetriever video = new MediaMetadataRetriever();
                try {
                    video.setDataSource(context, uri);
                    return video.getScaledFrameAtTime(-1, MediaMetadataRetriever.OPTION_CLOSEST_SYNC, side, side);
                } finally {
                    video.release();
                }
            }
            return ImageDecoder.decodeBitmap(ImageDecoder.createSource(resolver, uri), (decoder, info, source) -> {
                decoder.setAllocator(ImageDecoder.ALLOCATOR_SOFTWARE);
                int width = info.getSize().getWidth(), height = info.getSize().getHeight();
                float scale = (float) side / Math.max(width, height);
                if (scale < 1) decoder.setTargetSize(Math.max(1, Math.round(width * scale)), Math.max(1, Math.round(height * scale)));
            });
        } catch (IOException | RuntimeException | OutOfMemoryError e) {
            Log.w(TAG, "Could not make a large picture", e);
            return null;
        }
    }

    // What the notifications say.

    private static void channels(Context context) {
        NotificationManager manager = context.getSystemService(NotificationManager.class);
        NotificationChannel going = new NotificationChannel(MOVING_CHANNEL, context.getString(R.string.files_channel_name), NotificationManager.IMPORTANCE_LOW);
        going.setDescription(context.getString(R.string.files_channel_description));
        manager.createNotificationChannel(going);
        NotificationChannel done = new NotificationChannel(DONE_CHANNEL, context.getString(R.string.files_done_channel_name),
            NotificationManager.IMPORTANCE_DEFAULT);
        done.setDescription(context.getString(R.string.files_done_channel_description));
        manager.createNotificationChannel(done);
    }

    /** How a file goes: `state` is 0 while it moves, `percent` of it (-1 when unknown), 1 once done, 2 when it failed. */
    static void transfer(Context context, long number, String pc, String name, boolean incoming, int percent, int state) {
        Uri file = state == 1 && incoming ? kept : null;
        main.post(() -> {
            NotificationManager manager = context.getSystemService(NotificationManager.class);
            channels(context);
            if (state == 0) {
                moving.put(number, name);
                String title = moving.size() == 1 ? name : context.getResources().getQuantityString(R.plurals.files_moving, moving.size(), moving.size());
                Notification.Builder notice = new Notification.Builder(context, MOVING_CHANNEL)
                    .setSmallIcon(R.drawable.ic_stat_lumen)
                    .setContentTitle(title)
                    .setContentText(context.getString(incoming ? R.string.files_from : R.string.files_to, pc))
                    .setOngoing(true)
                    .setOnlyAlertOnce(true)
                    .setProgress(100, Math.max(0, percent), percent < 0);
                manager.notify(MOVING_NOTIFICATION, notice.build());
                return;
            }
            moving.remove(number);
            if (moving.isEmpty()) manager.cancel(MOVING_NOTIFICATION);
            if (!incoming || state != 1) return;
            long now = System.currentTimeMillis();
            arrived = now - arrivedAt < TOGETHER_MS ? arrived + 1 : 1;
            arrivedAt = now;
            String title = arrived == 1 ? name : context.getResources().getQuantityString(R.plurals.files_arrived, arrived, arrived);
            Notification.Builder notice = new Notification.Builder(context, DONE_CHANNEL)
                .setSmallIcon(R.drawable.ic_stat_lumen)
                .setContentTitle(title)
                .setContentText(context.getString(R.string.files_saved, pc, FOLDER))
                .setAutoCancel(true)
                .setOnlyAlertOnce(arrived > 1)
                .setContentIntent(PendingIntent.getActivity(context, DONE_NOTIFICATION, viewer(context, arrived == 1 ? file : null),
                    PendingIntent.FLAG_UPDATE_CURRENT | PendingIntent.FLAG_IMMUTABLE));
            manager.notify(DONE_NOTIFICATION, notice.build());
        });
    }

    /** Opens the file that came, or the downloads when there are several or nothing opens it. */
    private static Intent viewer(Context context, Uri file) {
        if (file != null) {
            Intent view = new Intent(Intent.ACTION_VIEW)
                .setDataAndType(file, context.getContentResolver().getType(file))
                .addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION | Intent.FLAG_ACTIVITY_NEW_TASK);
            try {
                if (view.resolveActivity(context.getPackageManager()) != null) return view;
            } catch (ActivityNotFoundException ignored) {
                // Then the downloads.
            }
        }
        return new Intent(android.app.DownloadManager.ACTION_VIEW_DOWNLOADS).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK);
    }
}
