package dev.lumen.screencast;

import static org.junit.Assert.assertEquals;

import org.junit.Test;

public class ReceivedFolderTest {
    /** phone/src/data.rs tells people the same name. Files already saved would be left behind if it changed. */
    @Test
    public void playSavesFilesUnderTheNameOfTheApp() {
        assertEquals("PhoneDeskSync", BuildConfig.RECEIVED_FOLDER);
    }
}
