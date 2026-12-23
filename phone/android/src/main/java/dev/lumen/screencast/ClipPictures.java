package dev.lumen.screencast;

import android.content.ContentProvider;
import android.content.ContentResolver;
import android.content.ContentValues;
import android.content.Context;
import android.content.res.AssetFileDescriptor;
import android.database.Cursor;
import android.database.MatrixCursor;
import android.graphics.Bitmap;
import android.graphics.Canvas;
import android.graphics.Color;
import android.graphics.ImageDecoder;
import android.graphics.drawable.BitmapDrawable;
import android.graphics.drawable.Drawable;
import android.graphics.drawable.Icon;
import android.net.Uri;
import android.os.ParcelFileDescriptor;
import android.provider.OpenableColumns;
import android.util.Log;
import java.io.ByteArrayOutputStream;
import java.io.File;
import java.io.FileNotFoundException;
import java.io.FileOutputStream;
import java.io.IOException;
import java.io.InputStream;
import java.nio.ByteBuffer;
import java.util.Arrays;
import java.util.Comparator;
import java.util.concurrent.atomic.AtomicInteger;

/**
 * Copied pictures. The clipboard holds only a picture's address, so a PC's picture is kept in the app's cache and
 * handed to the app that pastes it, which Android lets read it then.
 */
public class ClipPictures extends ContentProvider {

    private static final String TAG = "LumenPictures";
    /** MAX_PICTURE in lumen-link: the largest file that fits in a message. */
    private static final int MAX_FILE = 700 * 1024;
    /** The largest file read to shrink it. */
    private static final int MAX_READ = 48 * 1024 * 1024;
    private static final int LONGEST_SIDE = 2048;
    private static final int JPEG_QUALITY = 90;
    private static final int JPEG_FALLBACK_QUALITY = 82;
    /** An app may still be pasting an earlier picture. */
    private static final int KEPT = 4;
    private static final AtomicInteger keepSeq = new AtomicInteger();

    static String authority(Context context) {
        return context.getPackageName() + ".clip";
    }

    /** Keeps a PNG or JPEG file from a PC. Returns its address for the clipboard, or null when it can't be kept. */
    static Uri keep(Context context, byte[] file) {
        File dir = dir(context);
        dir.mkdirs();
        String name = System.currentTimeMillis() + "-" + keepSeq.incrementAndGet() + (isPng(file) ? ".png" : ".jpg");
        try (FileOutputStream out = new FileOutputStream(new File(dir, name))) {
            out.write(file);
        } catch (IOException e) {
            Log.w(TAG, "Could not keep a PC's picture", e);
            return null;
        }
        File[] kept = dir.listFiles();
        if (kept != null && kept.length > KEPT) {
            Arrays.sort(kept, Comparator.comparing(File::getName));
            for (int i = 0; i < kept.length - KEPT; i++) kept[i].delete();
        }
        return new Uri.Builder().scheme("content").authority(authority(context)).path(name).build();
    }

    /** The copied picture at `address` as a file small enough to send, or null when it can't be read. */
    static byte[] read(Context context, Uri address) {
        return read(context, address, true);
    }

    static byte[] read(Context context, Uri address, boolean allowAlpha) {
        try {
            byte[] file = openWithRetry(context, address);
            if (file == null) return null;
            // Photos are always written anew: upright, and without the place they were taken at.
            if (file.length <= MAX_FILE && isPng(file)) return file;
            boolean[] isJpeg = {false};
            Bitmap decoded = ImageDecoder.decodeBitmap(ImageDecoder.createSource(ByteBuffer.wrap(file)), (decoder, info, source) -> {
                decoder.setAllocator(ImageDecoder.ALLOCATOR_SOFTWARE);
                isJpeg[0] = "image/jpeg".equalsIgnoreCase(info.getMimeType());
                int width = info.getSize().getWidth(), height = info.getSize().getHeight();
                float scale = (float) LONGEST_SIDE / Math.max(width, height);
                if (scale < 1) decoder.setTargetSize(Math.max(1, Math.round(width * scale)), Math.max(1, Math.round(height * scale)));
            });
            return shrink(decoded, allowAlpha && !isJpeg[0], true);
        } catch (IOException | RuntimeException | OutOfMemoryError e) {
            // The app that copied it may be gone, or refuse.
            Log.w(TAG, "Could not read a copied picture", e);
            return null;
        }
    }

    /** Reads and compresses a screenshot image carried by a notification's picture icon or fallback bitmap. */
    static byte[] readNotificationPicture(Context context, Icon icon, Bitmap fallback) {
        if (icon != null) {
            try {
                int type = icon.getType();
                if (type == Icon.TYPE_URI || type == Icon.TYPE_URI_ADAPTIVE_BITMAP) {
                    byte[] bytes = read(context, icon.getUri(), false);
                    if (bytes != null) return bytes;
                }
                Drawable drawable = icon.loadDrawable(context);
                if (drawable instanceof BitmapDrawable) {
                    byte[] bytes = encode(((BitmapDrawable) drawable).getBitmap(), false);
                    if (bytes != null) return bytes;
                } else if (drawable != null) {
                    int width = drawable.getIntrinsicWidth(), height = drawable.getIntrinsicHeight();
                    if (width > 0 && height > 0) {
                        float scale = (float) LONGEST_SIDE / Math.max(width, height);
                        if (scale < 1) {
                            width = Math.max(1, Math.round(width * scale));
                            height = Math.max(1, Math.round(height * scale));
                        }
                        Bitmap rendered = Bitmap.createBitmap(width, height, Bitmap.Config.ARGB_8888);
                        Canvas canvas = new Canvas(rendered);
                        drawable.setBounds(0, 0, width, height);
                        drawable.draw(canvas);
                        return shrink(rendered, false, true);
                    }
                }
            } catch (RuntimeException | OutOfMemoryError e) {
                Log.w(TAG, "Could not load notification picture icon", e);
            }
        }
        if (fallback != null) {
            return encode(fallback, false);
        }
        Log.w(TAG, "Could not read screenshot picture from notification");
        return null;
    }

    /** Encodes a caller-owned bitmap without recycling it. */
    static byte[] encode(Bitmap source, boolean allowAlpha) {
        if (source == null || source.isRecycled() || source.getWidth() <= 0 || source.getHeight() <= 0) return null;
        Bitmap work = source;
        try {
            if (work.getConfig() == Bitmap.Config.HARDWARE) {
                Bitmap copy = work.copy(Bitmap.Config.ARGB_8888, false);
                if (copy == null) return null;
                work = copy;
            }
            int width = work.getWidth(), height = work.getHeight();
            float scale = (float) LONGEST_SIDE / Math.max(width, height);
            if (scale < 1) {
                Bitmap scaled = Bitmap.createScaledBitmap(work, Math.max(1, Math.round(width * scale)), Math.max(1, Math.round(height * scale)), true);
                if (scaled != work && work != source) {
                    work.recycle();
                }
                work = scaled;
            }
            return shrink(work, allowAlpha, work != source);
        } catch (RuntimeException | OutOfMemoryError e) {
            if (work != source && !work.isRecycled()) work.recycle();
            Log.w(TAG, "Could not encode bitmap", e);
            return null;
        }
    }

    private static byte[] openOnce(Context context, Uri address) throws IOException {
        ContentResolver resolver = context.getContentResolver();
        try (InputStream in = resolver.openInputStream(address)) {
            return in == null ? null : readAll(in);
        } catch (FileNotFoundException first) {
            String mime = null;
            try {
                mime = resolver.getType(address);
            } catch (RuntimeException ignored) {
                // Fall back to wildcard image MIME type below.
            }
            String filter = mime != null && mime.startsWith("image/") ? mime : "image/*";
            try (AssetFileDescriptor afd = resolver.openTypedAssetFileDescriptor(address, filter, null)) {
                if (afd == null) throw first;
                try (InputStream in = afd.createInputStream()) {
                    return in == null ? null : readAll(in);
                }
            } catch (IOException | RuntimeException fallbackFailed) {
                first.addSuppressed(fallbackFailed);
                throw first;
            }
        }
    }

    private static byte[] openWithRetry(Context context, Uri address) throws IOException {
        long[] waitsMs = {100, 200};
        for (int attempt = 0; attempt <= waitsMs.length; attempt++) {
            try {
                byte[] file = openOnce(context, address);
                if (file != null && file.length > 0) return file;
            } catch (IOException | SecurityException e) {
                if (attempt == waitsMs.length) throw e;
            }
            if (attempt < waitsMs.length) {
                try {
                    Thread.sleep(waitsMs[attempt]);
                } catch (InterruptedException ignored) {
                    Thread.currentThread().interrupt();
                    return null;
                }
            }
        }
        return null;
    }

    private static Bitmap onWhite(Bitmap source) {
        Bitmap opaque = Bitmap.createBitmap(source.getWidth(), source.getHeight(), Bitmap.Config.ARGB_8888);
        Canvas canvas = new Canvas(opaque);
        canvas.drawColor(Color.WHITE);
        canvas.drawBitmap(source, 0, 0, null);
        return opaque;
    }

    private static byte[] shrink(Bitmap picture, boolean allowAlpha, boolean recycleInput) {
        Bitmap current = picture;
        try {
            Bitmap.CompressFormat format = allowAlpha && seeThrough(current) ? Bitmap.CompressFormat.PNG : Bitmap.CompressFormat.JPEG;
            int quality = JPEG_QUALITY;
            int pngTries = 0;
            ByteArrayOutputStream out = new ByteArrayOutputStream();
            for (int tries = 0; tries < 8; tries++) {
                out.reset();
                if (!current.compress(format, quality, out)) return null;
                if (out.size() <= MAX_FILE) return out.toByteArray();
                if (format == Bitmap.CompressFormat.PNG) {
                    pngTries++;
                    if (pngTries >= 2) {
                        Bitmap opaque = onWhite(current);
                        if (opaque != current) {
                            if (recycleInput || current != picture) current.recycle();
                            current = opaque;
                        }
                        format = Bitmap.CompressFormat.JPEG;
                        quality = JPEG_QUALITY;
                        continue;
                    }
                } else if (quality == JPEG_QUALITY && out.size() <= MAX_FILE * 2) {
                    quality = JPEG_FALLBACK_QUALITY;
                    continue;
                }
                // A picture's file shrinks about as its area does.
                double scale = Math.sqrt((double) MAX_FILE / out.size()) * 0.95;
                int width = Math.max(1, (int) (current.getWidth() * scale)), height = Math.max(1, (int) (current.getHeight() * scale));
                Bitmap next = Bitmap.createScaledBitmap(current, width, height, true);
                if (next != current) {
                    if (recycleInput || current != picture) current.recycle();
                    current = next;
                }
            }
            return null;
        } finally {
            if ((recycleInput || current != picture) && !current.isRecycled()) current.recycle();
        }
    }

    /** Screenshots have an alpha channel too, with nothing in it. */
    private static boolean seeThrough(Bitmap picture) {
        if (!picture.hasAlpha()) return false;
        int[] row = new int[picture.getWidth()];
        for (int y = 0; y < picture.getHeight(); y++) {
            picture.getPixels(row, 0, row.length, 0, y, row.length, 1);
            for (int pixel : row) {
                if (pixel >>> 24 != 255) return true;
            }
        }
        return false;
    }

    private static byte[] readAll(InputStream in) throws IOException {
        ByteArrayOutputStream out = new ByteArrayOutputStream();
        byte[] part = new byte[64 * 1024];
        for (int read = in.read(part); read >= 0; read = in.read(part)) {
            out.write(part, 0, read);
            if (out.size() > MAX_READ) return null;
        }
        return out.toByteArray();
    }

    private static boolean isPng(byte[] file) {
        return file.length > 8 && file[0] == (byte) 0x89 && file[1] == 'P' && file[2] == 'N' && file[3] == 'G';
    }

    private static File dir(Context context) {
        return new File(context.getCacheDir(), "clip");
    }

    /** The kept file an address names, by its last part alone, so no address reaches outside the folder. */
    private File file(Uri address) throws FileNotFoundException {
        String name = address.getLastPathSegment();
        if (name == null || !name.matches("[0-9]+(-[0-9]+)?\\.(png|jpg)")) throw new FileNotFoundException(String.valueOf(address));
        return new File(dir(getContext()), name);
    }

    @Override
    public boolean onCreate() {
        return true;
    }

    @Override
    public ParcelFileDescriptor openFile(Uri address, String mode) throws FileNotFoundException {
        if (!"r".equals(mode)) throw new SecurityException("Read only");
        return ParcelFileDescriptor.open(file(address), ParcelFileDescriptor.MODE_READ_ONLY);
    }

    @Override
    public String getType(Uri address) {
        String name = address.getLastPathSegment();
        return name != null && name.endsWith(".png") ? "image/png" : "image/jpeg";
    }

    @Override
    public Cursor query(Uri address, String[] columns, String selection, String[] args, String order) {
        String[] asked = columns != null ? columns : new String[] {OpenableColumns.DISPLAY_NAME, OpenableColumns.SIZE};
        MatrixCursor cursor = new MatrixCursor(asked, 1);
        try {
            File file = file(address);
            Object[] row = new Object[asked.length];
            for (int i = 0; i < asked.length; i++) {
                if (OpenableColumns.DISPLAY_NAME.equals(asked[i])) row[i] = file.getName();
                if (OpenableColumns.SIZE.equals(asked[i])) row[i] = file.length();
            }
            cursor.addRow(row);
        } catch (FileNotFoundException e) {
            // No such picture: no row.
        }
        return cursor;
    }

    @Override
    public Uri insert(Uri address, ContentValues values) {
        throw new UnsupportedOperationException();
    }

    @Override
    public int delete(Uri address, String selection, String[] args) {
        throw new UnsupportedOperationException();
    }

    @Override
    public int update(Uri address, ContentValues values, String selection, String[] args) {
        throw new UnsupportedOperationException();
    }
}
