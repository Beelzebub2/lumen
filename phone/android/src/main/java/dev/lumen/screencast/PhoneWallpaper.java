package dev.lumen.screencast;

import android.app.WallpaperColors;
import android.app.WallpaperInfo;
import android.app.WallpaperManager;
import android.content.Context;
import android.content.pm.ApplicationInfo;
import android.content.pm.ServiceInfo;
import android.graphics.Bitmap;
import android.graphics.BitmapFactory;
import android.graphics.drawable.BitmapDrawable;
import android.graphics.drawable.Drawable;
import android.hardware.display.DisplayManager;
import android.os.Build;
import android.os.Handler;
import android.os.Looper;
import android.os.ParcelFileDescriptor;
import android.util.DisplayMetrics;
import android.util.Log;
import android.view.Display;
import java.io.ByteArrayOutputStream;
import java.io.IOException;
import java.nio.ByteBuffer;

/**
 * The home screen's wallpaper, for the PCs that draw this phone. Rust has checked that the person shows it to them;
 * Android's permission is checked here. A third-party live wallpaper has no picture: PCs then go by its colours.
 */
final class PhoneWallpaper {

    private static final String TAG = "LumenWallpaper";
    /** How far apart the main colours of a picture and of the wallpaper may be when they are the same: red, green and blue together. */
    private static final int SAME = 90;

    private PhoneWallpaper() {
    }

    /** Tells Rust whenever the wallpaper changes, for as long as Lumen runs. */
    static void watch(Context context) {
        WallpaperManager.getInstance(context).addOnColorsChangedListener((colors, which) -> {
            if ((which & WallpaperManager.FLAG_SYSTEM) != 0) Bridge.wallpaperChanged();
        }, new Handler(Looper.getMainLooper()));
    }

    /** Android's number for the wallpaper, another one each time it is set. Null while Lumen may not read it. */
    static Integer number(Context context) {
        if (!PhoneFiles.allowed(context, "wallpaper")) return null;
        // Below zero when the person never set one, and the phone shows its maker's.
        return Math.max(0, WallpaperManager.getInstance(context).getWallpaperId(WallpaperManager.FLAG_SYSTEM));
    }

    /**
     * The wallpaper with this number as a JPEG: the middle of it in the shape of the upright screen, at most `side`
     * pixels tall. Null when there is another one by now, or no picture of it.
     */
    static byte[] picture(Context context, String number, int side) {
        return render(context, number, side, false);
    }

    /**
     * The wallpaper with this number as premultiplied ARGB_8888 RGBA bytes preceded by big-endian width and height
     * (8-byte header), at most `side` pixels tall. Null when there is another one by now, or no picture of it.
     */
    static byte[] pixels(Context context, String number, int side) {
        return render(context, number, side, true);
    }

    /** Decodes a JPEG or PNG into 8-byte [width, height] big-endian header + premultiplied ARGB_8888 RGBA, capped at `side`. */
    static byte[] decodePicture(byte[] file, int side) {
        if (file == null || file.length == 0 || side <= 0) return null;
        Bitmap decoded = null;
        Bitmap scaled = null;
        try {
            BitmapFactory.Options options = new BitmapFactory.Options();
            options.inPreferredConfig = Bitmap.Config.ARGB_8888;
            decoded = BitmapFactory.decodeByteArray(file, 0, file.length, options);
            if (decoded == null) return null;
            int width = decoded.getWidth();
            int height = decoded.getHeight();
            int longest = Math.max(width, height);
            if (longest > side) {
                int newW = Math.max(1, Math.round((float) width * side / longest));
                int newH = Math.max(1, Math.round((float) height * side / longest));
                scaled = Bitmap.createScaledBitmap(decoded, newW, newH, true);
            } else {
                scaled = decoded;
            }
            return toRgba(scaled);
        } catch (RuntimeException | OutOfMemoryError e) {
            Log.w(TAG, "Could not decode picture", e);
            return null;
        } finally {
            if (scaled != null && scaled != decoded && !scaled.isRecycled()) scaled.recycle();
            if (decoded != null && !decoded.isRecycled()) decoded.recycle();
        }
    }

    private static byte[] toRgba(Bitmap bitmap) {
        Bitmap owned = null;
        Bitmap source = bitmap;
        try {
            if (source.getConfig() != Bitmap.Config.ARGB_8888) {
                owned = source.copy(Bitmap.Config.ARGB_8888, false);
                if (owned == null) return null;
                source = owned;
            }
            int width = source.getWidth();
            int height = source.getHeight();
            long bytes = (long) width * height * 4L;
            if (width <= 0 || height <= 0 || source.getByteCount() != bytes) return null;
            byte[] out = new byte[8 + (int) bytes];
            ByteBuffer buffer = ByteBuffer.wrap(out);
            buffer.putInt(width);
            buffer.putInt(height);
            source.copyPixelsToBuffer(buffer);
            return out;
        } finally {
            if (owned != null && !owned.isRecycled()) owned.recycle();
        }
    }

    private static byte[] render(Context context, String number, int side, boolean raw) {
        Integer now = number(context);
        if (now == null || !number.equals(now.toString())) return null;
        WallpaperManager manager = WallpaperManager.getInstance(context);
        Bitmap owned = null;
        Bitmap whole = null;
        Bitmap scaled = null;
        try {
            WallpaperInfo info = manager.getWallpaperInfo();
            if (info == null) {
                Drawable drawable = manager.getDrawable();
                whole = drawable instanceof BitmapDrawable ? ((BitmapDrawable) drawable).getBitmap() : null;
                if (whole == null || Build.VERSION.SDK_INT == 33 && !shows(manager, whole)) return null;
            } else {
                // Only system live wallpapers (e.g. Samsung's pre-rendered Infinity wallpaper) expose a usable thumbnail file.
                if (!isSystemWallpaper(info)) return null;
                owned = readWallpaperFile(manager, WallpaperManager.FLAG_SYSTEM);
                whole = owned;
                if (whole == null) return null;
                WallpaperColors colors = manager.getWallpaperColors(WallpaperManager.FLAG_SYSTEM);
                if (colors != null && !matches(colors, whole)) return null;
            }
            if (whole.getConfig() == Bitmap.Config.HARDWARE) {
                Bitmap copy = whole.copy(Bitmap.Config.ARGB_8888, false);
                if (owned != null) owned.recycle();
                owned = copy;
                whole = copy;
                if (whole == null) return null;
            }
            scaled = upright(context, whole, side);
            if (!raw) {
                ByteArrayOutputStream file = new ByteArrayOutputStream(64 * 1024);
                scaled.compress(Bitmap.CompressFormat.JPEG, 85, file);
                return file.toByteArray();
            }
            return toRgba(scaled);
        } catch (RuntimeException | OutOfMemoryError e) {
            Log.w(TAG, "Could not read the wallpaper", e);
            return null;
        } finally {
            if (scaled != null && scaled != owned && scaled != whole && !scaled.isRecycled()) scaled.recycle();
            if (owned != null && !owned.isRecycled()) owned.recycle();
            manager.forgetLoadedWallpaper();
        }
    }

    /** Whether two ARGB colours are close enough to come from the same wallpaper (alpha ignored). */
    static boolean sameColor(int a, int b) {
        return Math.abs(((a >> 16) & 0xff) - ((b >> 16) & 0xff))
            + Math.abs(((a >> 8) & 0xff) - ((b >> 8) & 0xff))
            + Math.abs((a & 0xff) - (b & 0xff)) <= SAME;
    }

    static boolean isSystemFlags(int applicationFlags) {
        return (applicationFlags & ApplicationInfo.FLAG_SYSTEM) != 0;
    }

    private static boolean isSystemWallpaper(WallpaperInfo info) {
        ServiceInfo service = info.getServiceInfo();
        return service != null && service.applicationInfo != null && isSystemFlags(service.applicationInfo.flags);
    }

    private static Bitmap readWallpaperFile(WallpaperManager manager, int which) {
        try (ParcelFileDescriptor file = manager.getWallpaperFile(which)) {
            return file == null ? null : BitmapFactory.decodeFileDescriptor(file.getFileDescriptor());
        } catch (IOException e) {
            Log.w(TAG, "Could not read the wallpaper file", e);
            return null;
        }
    }

    /**
     * Whether the wallpaper on the screen is this picture. Android 13 does not tell apps about live wallpapers, but it
     * takes the colours of any other from its picture.
     */
    private static boolean shows(WallpaperManager manager, Bitmap picture) {
        WallpaperColors colors = manager.getWallpaperColors(WallpaperManager.FLAG_SYSTEM);
        return colors != null && matches(colors, picture);
    }

    private static boolean matches(WallpaperColors colors, Bitmap picture) {
        return sameColor(colors.getPrimaryColor().toArgb(), WallpaperColors.fromBitmap(picture).getPrimaryColor().toArgb());
    }

    private static Bitmap upright(Context context, Bitmap whole, int side) {
        Display display = context.getSystemService(DisplayManager.class).getDisplay(Display.DEFAULT_DISPLAY);
        DisplayMetrics screen = new DisplayMetrics();
        display.getRealMetrics(screen);
        float shape = (float) Math.min(screen.widthPixels, screen.heightPixels) / Math.max(screen.widthPixels, screen.heightPixels);
        int width = Math.max(1, Math.min(whole.getWidth(), Math.round(whole.getHeight() * shape)));
        int height = Math.max(1, Math.min(whole.getHeight(), Math.round(whole.getWidth() / shape)));
        Bitmap picture = Bitmap.createBitmap(whole, (whole.getWidth() - width) / 2, (whole.getHeight() - height) / 2, width, height);
        // By halves, because making it much smaller at once skips pixels.
        while (picture.getHeight() > side) {
            int down = Math.max(side, picture.getHeight() / 2);
            Bitmap previous = picture;
            picture = Bitmap.createScaledBitmap(previous, Math.max(1, Math.round((float) width * down / height)), down, true);
            if (previous != whole) previous.recycle();
        }
        return picture;
    }
}
