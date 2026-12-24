package dev.lumen.screencast;

import android.app.Notification;
import android.app.Person;
import android.content.Context;
import android.graphics.Bitmap;
import android.graphics.Canvas;
import android.graphics.Color;
import android.graphics.ImageDecoder;
import android.graphics.drawable.BitmapDrawable;
import android.graphics.drawable.Drawable;
import android.graphics.drawable.Icon;
import android.media.MediaMetadata;
import android.media.session.MediaController;
import android.media.session.MediaSession;
import android.net.Uri;
import android.os.Build;
import android.os.Bundle;
import android.os.Parcelable;
import android.util.Log;
import java.io.ByteArrayOutputStream;
import java.io.IOException;

/**
 * The pictures in notifications, as small files for linked PCs: who one is from, what it shows, and a player's buttons.
 * Reading them takes a while, so never on Android's own thread. A picture that can't be read is left out.
 */
final class NotificationPictures {

    private static final String TAG = "NotificationPictures";
    private static final int AVATAR = 96;
    private static final int BUTTON = 48;
    /** The longest side of what a notification shows, and its largest file, as lumen-link has it (MAX_SHOWN). */
    private static final int SHOWN = 640;
    private static final int SHOWN_BYTES = 300 * 1024;

    private NotificationPictures() {
    }

    /** Who it is from: the caller, the chat or the person who wrote last, or a record's cover. */
    static byte[] avatar(Context context, Notification notification, String kind) {
        try {
            Bundle extras = notification.extras;
            Icon icon = iconOf(parcelable(extras, "android.callPerson", Person.class));
            if (icon == null) icon = parcelable(extras, "android.conversationIcon", Icon.class);
            Icon writer = iconOf(newestWriter(extras));
            boolean group = extras.getBoolean(Notification.EXTRA_IS_GROUP_CONVERSATION);
            if (icon == null && !group) icon = writer;
            if (icon == null) icon = notification.getLargeIcon();
            if (icon == null) icon = writer;
            Drawable drawable = icon == null ? null : icon.loadDrawable(context);
            if (drawable == null && kind.equals(NotificationKind.PLAYER)) drawable = cover(context, extras);
            return drawable == null ? null : png(square(context, drawable, AVATAR));
        } catch (RuntimeException | OutOfMemoryError e) {
            Log.i(TAG, "No picture of who a notification is from: " + e.getClass().getSimpleName());
            return null;
        }
    }

    /** What it shows: its large picture, or the one in the newest message of a chat. */
    static byte[] shown(Context context, Notification notification) {
        try {
            Bundle extras = notification.extras;
            Bitmap bitmap = parcelable(extras, Notification.EXTRA_PICTURE, Bitmap.class);
            if (bitmap == null) {
                Icon icon = parcelable(extras, "android.pictureIcon", Icon.class);
                Drawable drawable = icon == null ? null : icon.loadDrawable(context);
                if (drawable instanceof BitmapDrawable) bitmap = ((BitmapDrawable) drawable).getBitmap();
            }
            if (bitmap == null) bitmap = newestPicture(context, extras);
            return bitmap == null ? null : jpeg(bitmap);
        } catch (IOException | RuntimeException | OutOfMemoryError e) {
            Log.i(TAG, "No picture in a notification: " + e.getClass().getSimpleName());
            return null;
        }
    }

    /** A player's button, white on nothing. */
    static byte[] button(Context context, Icon icon) {
        try {
            Drawable drawable = icon == null ? null : icon.loadDrawable(context);
            if (drawable == null) return null;
            drawable = drawable.mutate();
            drawable.setTint(Color.WHITE);
            return png(square(context, drawable, BUTTON));
        } catch (RuntimeException | OutOfMemoryError e) {
            return null;
        }
    }

    /** What a player says it plays. Some leave it to that, and keep it out of their notification. */
    static MediaMetadata playing(Context context, Bundle extras) {
        MediaSession.Token session = parcelable(extras, Notification.EXTRA_MEDIA_SESSION, MediaSession.Token.class);
        if (session == null) return null;
        try {
            return new MediaController(context, session).getMetadata();
        } catch (RuntimeException e) {
            return null;
        }
    }

    private static Drawable cover(Context context, Bundle extras) {
        MediaMetadata playing = playing(context, extras);
        if (playing == null) return null;
        for (String key : new String[] { MediaMetadata.METADATA_KEY_ART, MediaMetadata.METADATA_KEY_ALBUM_ART, MediaMetadata.METADATA_KEY_DISPLAY_ICON }) {
            Bitmap bitmap = playing.getBitmap(key);
            if (bitmap != null) return new BitmapDrawable(context.getResources(), bitmap);
        }
        return null;
    }

    private static Icon iconOf(Person person) {
        return person == null ? null : person.getIcon();
    }

    private static Bundle newestMessage(Bundle extras) {
        Parcelable[] messages = extras.getParcelableArray(Notification.EXTRA_MESSAGES);
        if (messages == null || messages.length == 0) return null;
        Parcelable newest = messages[messages.length - 1];
        return newest instanceof Bundle ? (Bundle) newest : null;
    }

    private static Person newestWriter(Bundle extras) {
        Bundle message = newestMessage(extras);
        return message == null ? null : parcelable(message, "sender_person", Person.class);
    }

    private static Bitmap newestPicture(Context context, Bundle extras) throws IOException {
        Bundle message = newestMessage(extras);
        String type = message == null ? null : message.getString("type");
        Uri uri = message == null ? null : parcelable(message, "uri", Uri.class);
        if (type == null || uri == null || !type.startsWith("image/")) return null;
        // Android lets Lumen read what the notification points at.
        return ImageDecoder.decodeBitmap(ImageDecoder.createSource(context.getContentResolver(), uri), (decoder, info, source) -> {
            decoder.setAllocator(ImageDecoder.ALLOCATOR_SOFTWARE);
            int longest = Math.max(info.getSize().getWidth(), info.getSize().getHeight());
            if (longest > SHOWN) decoder.setTargetSampleSize(Math.max(1, longest / SHOWN));
        });
    }

    /** Draws it to fill a square. What is longer loses its ends. */
    private static Bitmap square(Context context, Drawable drawable, int side) {
        if (drawable instanceof BitmapDrawable) {
            Bitmap bitmap = ((BitmapDrawable) drawable).getBitmap();
            // Shrinking a lot at once would skip most of it.
            if (bitmap != null && Math.min(bitmap.getWidth(), bitmap.getHeight()) >= 2 * side) {
                bitmap = readable(bitmap);
                while (Math.min(bitmap.getWidth(), bitmap.getHeight()) >= 2 * side) {
                    bitmap = Bitmap.createScaledBitmap(bitmap, bitmap.getWidth() / 2, bitmap.getHeight() / 2, true);
                }
                drawable = new BitmapDrawable(context.getResources(), bitmap);
            } else if (bitmap != null && bitmap.getConfig() == Bitmap.Config.HARDWARE) {
                drawable = new BitmapDrawable(context.getResources(), readable(bitmap));
            }
        }
        int across = Math.max(1, drawable.getIntrinsicWidth());
        int down = Math.max(1, drawable.getIntrinsicHeight());
        float scale = Math.max(side / (float) across, side / (float) down);
        int width = Math.round(across * scale);
        int height = Math.round(down * scale);
        Bitmap square = Bitmap.createBitmap(side, side, Bitmap.Config.ARGB_8888);
        drawable.setFilterBitmap(true);
        drawable.setBounds((side - width) / 2, (side - height) / 2, (side - width) / 2 + width, (side - height) / 2 + height);
        drawable.draw(new Canvas(square));
        return square;
    }

    /** A picture in the graphics memory can't be drawn from. */
    private static Bitmap readable(Bitmap bitmap) {
        return bitmap.getConfig() == Bitmap.Config.HARDWARE ? bitmap.copy(Bitmap.Config.ARGB_8888, false) : bitmap;
    }

    private static byte[] jpeg(Bitmap bitmap) {
        bitmap = readable(bitmap);
        float scale = Math.min(1f, SHOWN / (float) Math.max(bitmap.getWidth(), bitmap.getHeight()));
        int width = Math.max(1, Math.round(bitmap.getWidth() * scale));
        int height = Math.max(1, Math.round(bitmap.getHeight() * scale));
        while (bitmap.getWidth() >= 2 * width && bitmap.getHeight() >= 2 * height) {
            bitmap = Bitmap.createScaledBitmap(bitmap, bitmap.getWidth() / 2, bitmap.getHeight() / 2, true);
        }
        Bitmap flat = Bitmap.createBitmap(width, height, Bitmap.Config.ARGB_8888);
        Canvas canvas = new Canvas(flat);
        // JPEG has no see-through parts.
        canvas.drawColor(Color.WHITE);
        canvas.drawBitmap(Bitmap.createScaledBitmap(bitmap, width, height, true), 0, 0, null);
        for (int quality = 82; quality > 30; quality -= 15) {
            ByteArrayOutputStream file = new ByteArrayOutputStream();
            flat.compress(Bitmap.CompressFormat.JPEG, quality, file);
            if (file.size() <= SHOWN_BYTES) return file.toByteArray();
        }
        return null;
    }

    private static byte[] png(Bitmap bitmap) {
        ByteArrayOutputStream file = new ByteArrayOutputStream();
        bitmap.compress(Bitmap.CompressFormat.PNG, 100, file);
        return file.toByteArray();
    }

    @SuppressWarnings("deprecation")
    static <T extends Parcelable> T parcelable(Bundle extras, String key, Class<T> type) {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) return extras.getParcelable(key, type);
        Parcelable value = extras.getParcelable(key);
        return type.isInstance(value) ? type.cast(value) : null;
    }
}
