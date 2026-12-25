package dev.lumen.screencast;

import android.app.WallpaperColors;
import android.app.WallpaperManager;
import android.content.Context;
import android.graphics.Bitmap;
import android.graphics.Color;
import android.graphics.drawable.BitmapDrawable;
import android.graphics.drawable.Drawable;
import android.hardware.display.DisplayManager;
import android.os.Build;
import android.os.Handler;
import android.os.Looper;
import android.util.DisplayMetrics;
import android.util.Log;
import android.view.Display;
import java.io.ByteArrayOutputStream;

/**
 * The home screen's wallpaper, for the PCs that draw this phone. Rust has checked that the person shows it to them;
 * Android's permission is checked here. A live wallpaper has no picture: PCs then go by its colours.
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
        Integer now = number(context);
        if (now == null || !number.equals(now.toString())) return null;
        WallpaperManager manager = WallpaperManager.getInstance(context);
        try {
            // Android would answer with an earlier wallpaper, or its own.
            if (manager.getWallpaperInfo() != null) return null;
            Drawable drawable = manager.getDrawable();
            Bitmap whole = drawable instanceof BitmapDrawable ? ((BitmapDrawable) drawable).getBitmap() : null;
            if (whole == null || Build.VERSION.SDK_INT == 33 && !shows(manager, whole)) return null;
            ByteArrayOutputStream file = new ByteArrayOutputStream(64 * 1024);
            upright(context, whole, side).compress(Bitmap.CompressFormat.JPEG, 85, file);
            return file.toByteArray();
        } catch (RuntimeException | OutOfMemoryError e) {
            Log.w(TAG, "Could not read the wallpaper", e);
            return null;
        } finally {
            manager.forgetLoadedWallpaper();
        }
    }

    /**
     * Whether the wallpaper on the screen is this picture. Android 13 does not tell apps about live wallpapers, but it
     * takes the colours of any other from its picture.
     */
    private static boolean shows(WallpaperManager manager, Bitmap picture) {
        WallpaperColors colors = manager.getWallpaperColors(WallpaperManager.FLAG_SYSTEM);
        if (colors == null) return false;
        int shown = colors.getPrimaryColor().toArgb(), here = WallpaperColors.fromBitmap(picture).getPrimaryColor().toArgb();
        return Math.abs(Color.red(shown) - Color.red(here)) + Math.abs(Color.green(shown) - Color.green(here))
            + Math.abs(Color.blue(shown) - Color.blue(here)) <= SAME;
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
            picture = Bitmap.createScaledBitmap(picture, Math.max(1, Math.round((float) width * down / height)), down, true);
        }
        return picture;
    }
}
