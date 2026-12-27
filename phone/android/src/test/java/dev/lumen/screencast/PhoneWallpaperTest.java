package dev.lumen.screencast;

import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertTrue;

import android.content.pm.ApplicationInfo;
import org.junit.Test;

public class PhoneWallpaperTest {

    @Test
    public void sameColorUsesTotalRgbDistanceAndIgnoresAlpha() {
        assertTrue(PhoneWallpaper.sameColor(0xFF2C2E45, 0xFF2C2E45));
        assertTrue(PhoneWallpaper.sameColor(0xFF000000, 0xFF1E1E1E)); // diff == 90
        assertFalse(PhoneWallpaper.sameColor(0xFF000000, 0xFF1F1E1E)); // diff == 91
        assertTrue(PhoneWallpaper.sameColor(0x00102030, 0xFF102030));
    }

    @Test
    public void isSystemFlagsMatchesSystemAndUpdatedSystemApps() {
        assertTrue(PhoneWallpaper.isSystemFlags(ApplicationInfo.FLAG_SYSTEM));
        assertTrue(PhoneWallpaper.isSystemFlags(ApplicationInfo.FLAG_SYSTEM | ApplicationInfo.FLAG_UPDATED_SYSTEM_APP));
        assertFalse(PhoneWallpaper.isSystemFlags(0));
    }
}
