package dev.lumen.screencast.control;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertTrue;

import org.junit.Test;

public class EnabledServicesTest {

    private static final String APP = "dev.lumen.screencast";
    private static final String SERVICE = "dev.lumen.screencast.control.ControlService";
    private static final String LUMEN = APP + "/" + SERVICE;
    private static final String READER = "com.example.reader/.ReaderService";

    private static boolean has(String list) {
        return EnabledServices.has(list, APP, SERVICE);
    }

    private static String with(String list) {
        return EnabledServices.with(list, APP, SERVICE);
    }

    private static String without(String list) {
        return EnabledServices.without(list, APP, SERVICE);
    }

    @Test
    public void lumenIsFoundHoweverItIsWritten() {
        assertTrue(has(LUMEN));
        assertTrue(has(READER + ":" + LUMEN));
        assertTrue(has(APP + "/.control.ControlService:" + READER));
    }

    @Test
    public void otherServicesAreNotLumen() {
        assertFalse(has(null));
        assertFalse(has(""));
        assertFalse(has(READER));
        assertFalse("a test build is an app of its own", has("dev.lumen.screencast.debug/" + SERVICE));
        assertFalse(has(APP + "/dev.lumen.screencast.Other"));
        assertFalse(has(APP));
    }

    @Test
    public void playHasItsOwnPackageButKeepsTheClassNamespace() {
        String play = "uk.rrmtools.phonedesksync";
        String component = play + "/" + SERVICE;
        assertTrue(EnabledServices.has(component, play, SERVICE));
        assertFalse(EnabledServices.has(LUMEN, play, SERVICE));
        assertFalse(EnabledServices.has(play + "/.control.ControlService", play, SERVICE));
        assertFalse(has(component));
        assertEquals(component, without(LUMEN + ":" + component));
        assertEquals(LUMEN, EnabledServices.without(LUMEN + ":" + component, play, SERVICE));
    }

    @Test
    public void turningOnKeepsTheOthers() {
        assertEquals(LUMEN, with(null));
        assertEquals(LUMEN, with(""));
        assertEquals(READER + ":" + LUMEN, with(READER));
        assertEquals("on already", LUMEN + ":" + READER, with(LUMEN + ":" + READER));
    }

    @Test
    public void turningOffKeepsTheOthers() {
        assertEquals("", without(null));
        assertEquals("", without(LUMEN));
        assertEquals(READER + ":a.b/c.D", without(READER + ":" + LUMEN + ":a.b/c.D"));
        assertEquals(READER, without(APP + "/.control.ControlService:" + READER));
    }
}
