package dev.lumen.screencast.remote;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertTrue;

import java.util.ArrayList;
import java.util.List;
import org.junit.Test;

/** Fingers on a PC's screen, and where its picture lies. */
public class ScreenTest {
    @Test
    public void cursorReportIsConsumedOnceAcrossRepeatedStateAndNewSessions() {
        CursorReport reports = new CursorReport();
        assertFalse(reports.take(0));
        assertFalse(reports.take(-1));
        assertTrue(reports.take(1));
        assertFalse(reports.take(1));
        assertTrue(reports.take(2));
        assertFalse(reports.take(1));
        assertFalse(reports.take(2));
        // A genuine later report may be for the same screen or a new session.
        assertTrue(reports.take(100));
        assertFalse(reports.take(100));
        // A new activity can consume its current report once.
        assertTrue(new CursorReport().take(100));
    }


    private final List<String> said = new ArrayList<>();
    private final Zoom zoom = new Zoom();
    private final TouchGestures touch = new TouchGestures(new TouchGestures.Screen() {
        @Override
        public void point(float x, float y) {
            said.add("at " + Math.round(x) + " " + Math.round(y));
        }

        @Override
        public void button(String button, boolean down) {
            said.add(button + (down ? " down" : " up"));
        }

        @Override
        public void scroll(float dx, float dy) {
            said.add("scroll " + Math.round(dx * 10) / 10f + " " + Math.round(dy * 10) / 10f);
        }

        @Override
        public void zoom(float factor, float x, float y, float dx, float dy) {
            said.add("zoom " + factor + " by " + Math.round(dx) + " " + Math.round(dy));
        }

        @Override
        public void held() {
            said.add("held");
        }
    }, 8);

    @Test
    public void aTapClicksWhereItLandsAndTwoAreADoubleClickInOnePlace() {
        touch.down(100, 50, 0);
        touch.move(104, 52);
        touch.up(90);
        assertEquals(List.of("at 100 50", "left down", "left up"), said);
        said.clear();
        touch.down(110, 58, 250);
        touch.up(300);
        assertEquals(List.of("at 100 50", "left down", "left up"), said);
        said.clear();
        touch.down(112, 58, 450);
        touch.up(500);
        assertEquals("the third is a tap of its own", "at 112 58", said.get(0));
        said.clear();
        touch.down(300, 58, 600);
        touch.up(650);
        assertEquals("too far away for a double one", "at 300 58", said.get(0));
    }

    @Test
    public void aFingerThatMovesScrollsWhatItBeganOn() {
        touch.setNotch(20);
        touch.down(100, 300, 0);
        touch.move(100, 290);
        touch.move(100, 250);
        touch.up(200);
        assertEquals(List.of("at 100 300", "scroll 0.0 2.0"), said);
    }

    @Test
    public void aFingerThatRestsIsARightClickAndDragsWhenItMovesThen() {
        touch.down(100, 100, 0);
        touch.rested(300);
        touch.rested(455);
        touch.up(700);
        assertEquals(List.of("held", "at 100 100", "right down", "right up"), said);
        said.clear();
        touch.down(100, 100, 2_000);
        touch.rested(2_460);
        touch.move(103, 100);
        touch.move(140, 100);
        touch.move(180, 120);
        touch.up(3_000);
        assertEquals(List.of("held", "at 100 100", "left down", "at 140 100", "at 180 120", "left up"), said);
    }

    @Test
    public void twoFingersZoomAndThePcHearsNothing() {
        touch.down(100, 100, 0);
        touch.two(150, 100, 100);
        touch.moveTwo(160, 100, 150);
        touch.move(400, 400);
        touch.rested(500);
        touch.up(600);
        assertEquals(List.of("zoom 1.5 by 10 0"), said);
    }

    @Test
    public void nothingStaysPressed() {
        for (int way = 0; way < 2; way++) {
            said.clear();
            touch.down(100, 100, 0);
            touch.rested(500);
            touch.move(140, 100);
            if (way == 0) {
                touch.cancel();
            } else {
                touch.two(150, 100, 100);
            }
            assertEquals("left up", said.get(said.size() - 1));
            said.clear();
            touch.up(900);
            assertTrue(said.isEmpty());
        }
    }

    @Test
    public void thePictureFitsAndAPlaceOnItIsThePcs() {
        zoom.fit(2000, 1000, 1920, 1080);
        assertEquals(1000, zoom.height(), 0.01);
        assertEquals((2000 - 1777.78) / 2, zoom.left(), 0.01);
        assertEquals(0.5, zoom.x(1000), 0.0001);
        assertEquals(0, zoom.y(0), 0.0001);
        assertTrue("beside it", zoom.x(10) < 0);
    }

    @Test
    public void zoomingKeepsWhatIsUnderTheFingers() {
        zoom.fit(1920, 1080, 1920, 1080);
        float x = zoom.x(600);
        float y = zoom.y(300);
        zoom.change(2, 600, 300, 0, 0);
        assertEquals(x, zoom.x(600), 0.0001);
        assertEquals(y, zoom.y(300), 0.0001);
        assertEquals(2, zoom.scale(), 0.0001);
        zoom.change(1, 600, 300, 100, 0);
        assertEquals("moved along with them", x, zoom.x(700), 0.0001);
        zoom.change(1, 600, 300, 9_000, 9_000);
        assertEquals("never past its edge", 0, zoom.x(0), 0.0001);
        zoom.change(0.01f, 600, 300, 0, 0);
        assertEquals("and never smaller than all of it", 1, zoom.factor(), 0.0001);
        assertEquals(0, zoom.left(), 0.0001);
        zoom.change(100, 0, 0, 0, 0);
        assertEquals(Zoom.MOST, zoom.factor(), 0.0001);
    }

    @Test
    public void whatTheKeyboardWouldCoverComesUp() {
        zoom.fit(1920, 1080, 1920, 1080);
        zoom.show(0.9f, 500);
        assertEquals(0.9f, zoom.y(250), 0.001);
        zoom.settle();
        assertEquals(0, zoom.top(), 0.0001);
        zoom.show(0.2f, 500);
        assertEquals("it showed already", 0, zoom.top(), 0.0001);
    }

    @Test
    public void turningThePhoneKeepsTheMiddleAndAnotherScreenStartsWhole() {
        zoom.fit(1920, 1080, 1920, 1080);
        zoom.change(3, 1920, 1080, 0, 0);
        float x = zoom.x(960);
        zoom.fit(1080, 1920, 1920, 1080);
        assertEquals(x, zoom.x(540), 0.0001);
        assertEquals(3, zoom.factor(), 0.0001);
        zoom.fit(1080, 1920, 1280, 1024);
        assertEquals(1, zoom.factor(), 0.0001);
    }

    private TrackpadGestures newTrackpad(List<String> events, float[] moved, float[] scrolled) {
        return new TrackpadGestures(new TrackpadGestures.Pad() {
            @Override
            public void move(float dx, float dy) {
                moved[0] += dx;
                moved[1] += dy;
                if (events.isEmpty() || !events.get(events.size() - 1).equals("move")) events.add("move");
            }

            @Override
            public void scroll(float dx, float dy) {
                scrolled[0] += dx;
                scrolled[1] += dy;
                if (events.isEmpty() || !events.get(events.size() - 1).equals("scroll")) events.add("scroll");
            }

            @Override
            public void button(String button, boolean down) {
                events.add(button + (down ? " down" : " up"));
            }

            @Override
            public void zoom(float factor, float x, float y, float dx, float dy) {
                events.add("zoom " + (Math.round(factor * 100) / 100f) + " by " + Math.round(dx) + " " + Math.round(dy));
            }

            @Override
            public void held() {
                events.add("held");
            }
        }, 8);
    }

    @Test
    public void trackpadOneFingerClicksDoubleClicksAndMovesRelatively() {
        List<String> events = new ArrayList<>();
        float[] moved = new float[2];
        TrackpadGestures pad = newTrackpad(events, moved, new float[2]);

        // Single tap and quick double tap.
        pad.down(100, 100, 0);
        pad.move(103, 102, 0, 20);
        pad.up(80);
        assertEquals(List.of("left down", "left up"), events);
        events.clear();
        pad.down(100, 100, 180);
        pad.up(240);
        assertEquals(List.of("left down", "left up"), events);

        // Relative move with acceleration after slop is crossed.
        events.clear();
        pad.down(100, 100, 2_000);
        for (int step = 1; step <= 6; step++) pad.move(100 + step * 10, 100, 0, 2_000 + step * 10);
        pad.up(2_120);
        assertEquals(List.of("move"), events);
        assertTrue("expected accelerated relative move > 50, got " + moved[0], moved[0] > 50);
    }

    @Test
    public void trackpadTapDragAndHoldDragReleaseCleanly() {
        List<String> events = new ArrayList<>();
        float[] moved = new float[2];
        TrackpadGestures pad = newTrackpad(events, moved, new float[2]);

        // Double-tap and drag.
        pad.down(50, 50, 0);
        pad.up(40);
        pad.down(50, 50, 150);
        pad.move(65, 50, 0, 180);
        pad.move(90, 50, 0, 200);
        pad.up(260);
        assertEquals(List.of("left down", "left up", "left down", "move", "left up"), events);

        // Hold drag released when a second finger lands.
        events.clear();
        pad.down(50, 50, 2_000);
        pad.rested(2_000 + TrackpadGestures.HOLD_MS);
        pad.move(70, 50, 0, 2_500);
        pad.move(90, 50, 0, 2_520);
        pad.fingers(2, 80, 50, 40);
        pad.up(2_600);
        assertEquals(List.of("left down", "held", "move", "left up"), events);

        // Hold drag released on cancel.
        events.clear();
        pad.down(50, 50, 4_000);
        pad.rested(4_000 + TrackpadGestures.HOLD_MS);
        pad.cancel();
        assertEquals(List.of("left down", "held", "left up"), events);
    }

    @Test
    public void trackpadMultiFingerTapsScrollPinchAndPan() {
        List<String> events = new ArrayList<>();
        float[] scrolled = new float[2];
        TrackpadGestures pad = newTrackpad(events, new float[2], scrolled);

        // Two-finger tap -> right click.
        pad.down(100, 100, 0);
        pad.fingers(2, 120, 100, 60);
        pad.fingers(1, 100, 100, 0);
        pad.up(120);
        assertEquals(List.of("right down", "right up"), events);

        // Three-finger tap -> middle click.
        events.clear();
        pad.down(100, 100, 1_000);
        pad.fingers(2, 120, 100, 60);
        pad.fingers(3, 140, 100, 60);
        pad.up(1_120);
        assertEquals(List.of("middle down", "middle up"), events);

        // Two-finger parallel scroll; lifting one finger does not move cursor.
        events.clear();
        pad.down(100, 100, 2_000);
        pad.fingers(2, 120, 100, 60);
        pad.move(120, 120, 60, 2_020);
        pad.move(120, 160, 60, 2_040);
        pad.fingers(1, 100, 160, 0);
        pad.move(140, 160, 0, 2_060);
        pad.up(2_080);
        assertEquals(List.of("scroll"), events);
        assertEquals(-2f, scrolled[1], 0.01f);

        // Two-finger pinch zoom.
        events.clear();
        pad.down(100, 100, 3_000);
        pad.fingers(2, 150, 100, 100);
        pad.move(150, 100, 130, 3_020);
        pad.move(160, 100, 195, 3_040);
        pad.up(3_060);
        assertEquals(List.of("zoom 1.5 by 10 0"), events);

        // Three-finger viewport pan.
        events.clear();
        pad.down(100, 100, 4_000);
        pad.fingers(2, 120, 100, 60);
        pad.fingers(3, 140, 100, 60);
        pad.move(160, 100, 60, 4_020);
        pad.move(190, 120, 60, 4_040);
        pad.up(4_060);
        assertEquals(List.of("zoom 1.0 by 30 20"), events);
    }

    @Test
    public void trackpadFollowsPointerInPortraitAndClampsAtEdges() {
        zoom.fit(1080, 1920, 1920, 1080);
        zoom.change(3, 540, 960, 0, 0);
        // Move right from the middle: viewport follows so pointer stays centered.
        zoom.follow(0.5f, 0.5f, 0.6f, 0.5f, 1920);
        assertEquals(0.6f, zoom.x(540), 0.001f);
        // Keep moving to the right edge: viewport stops at edge, pointer reaches 1.0.
        zoom.follow(0.6f, 0.5f, 1.0f, 0.5f, 1920);
        assertEquals(1.0f, zoom.x(1080), 0.001f);
        assertTrue(zoom.x(540) < 1.0f);
        // Moving back left while right of center does not yank the camera immediately.
        float clampedLeft = zoom.left();
        zoom.follow(1.0f, 0.5f, 0.95f, 0.5f, 1920);
        assertEquals(clampedLeft, zoom.left(), 0.001f);
        // Crossing back past the left edge pans and clamps cleanly.
        zoom.follow(0.95f, 0.5f, 0.0f, 0.5f, 1920);
        assertEquals(0.0f, zoom.x(0), 0.001f);
    }

    @Test
    public void trackpadFollowsPointerInLandscapeAndLeavesUnzoomedAlone() {
        zoom.fit(1920, 1080, 1920, 1080);
        zoom.follow(0.5f, 0.5f, 0.9f, 0.9f, 1080);
        assertEquals(0f, zoom.left(), 0.001f);
        assertEquals(0f, zoom.top(), 0.001f);

        zoom.change(2, 960, 540, 0, 0);
        zoom.follow(0.5f, 0.5f, 0.65f, 0.65f, 1080);
        assertEquals(0.65f, zoom.x(960), 0.001f);
        assertEquals(0.65f, zoom.y(540), 0.001f);
        zoom.follow(0.65f, 0.65f, 1.0f, 1.0f, 1080);
        assertEquals(1.0f, zoom.x(1920), 0.001f);
        assertEquals(1.0f, zoom.y(1080), 0.001f);
        zoom.follow(1.0f, 1.0f, 0.0f, 0.0f, 1080);
        assertEquals(0.0f, zoom.x(0), 0.001f);
        assertEquals(0.0f, zoom.y(0), 0.001f);
    }

    @Test
    public void trackpadFollowRespectsKeyboardHeightAndReanchorsOffscreenPointer() {
        zoom.fit(1920, 1080, 1920, 1080);
        // Unzoomed with keyboard covering the bottom half: stays put while above the visible middle, then pans.
        zoom.follow(0.5f, 0.1f, 0.5f, 0.2f, 540);
        assertEquals(0f, zoom.top(), 0.001f);
        zoom.follow(0.5f, 0.2f, 0.5f, 0.3f, 540);
        assertEquals(0.3f, zoom.y(270), 0.001f);

        // Zoomed in with keyboard covering the bottom half: vertical camera follows above keyboard.
        zoom.fit(1920, 1080, 1920, 1080);
        zoom.change(2, 960, 540, 0, 0);
        zoom.follow(0.5f, 0.375f, 0.5f, 0.45f, 540);
        assertEquals(0.45f, zoom.y(270), 0.001f);

        // Off-center pinch followed by a small drag from the visible center does not jump.
        Zoom pinched = new Zoom();
        pinched.fit(1920, 1080, 1920, 1080);
        pinched.change(3, 1920, 1080, 0, 0);
        assertTrue(!pinched.visible(0.1f, 0.1f, 1080));
        float cx = pinched.viewCenterX();
        float cy = pinched.viewCenterY(1080);
        float beforeLeft = pinched.left();
        float beforeTop = pinched.top();
        pinched.follow(cx, cy, cx - 0.01f, cy - 0.01f, 1080);
        assertEquals(cx - 0.01f, pinched.x(960), 0.002f);
        assertEquals(cy - 0.01f, pinched.y(540), 0.002f);
        assertTrue(Math.abs(pinched.left() - beforeLeft) < 60f);
        assertTrue(Math.abs(pinched.top() - beforeTop) < 40f);
    }

    @Test
    public void trackpadSmoothsJitterAndUsesPrecisionAtLowSpeed() {
        List<String> events = new ArrayList<>();
        float[] slowMoved = new float[2];
        TrackpadGestures slow = newTrackpad(events, slowMoved, new float[2]);
        slow.down(0, 0, 0);
        slow.move(10, 0, 0, 100);
        slow.move(11, 0, 0, 150);
        slow.up(200);
        // 1 dp in 50 ms = 20 dp/s -> 0.85x precision curve (less than 1.0 + residual past slop).
        float expectedSlow = (10f - 8f) * 0.85f + 1f * 0.85f;
        assertEquals(expectedSlow, slowMoved[0], 0.05f);

        events.clear();
        float[] smoothMoved = new float[2];
        TrackpadGestures smooth = newTrackpad(events, smoothMoved, new float[2]);
        smooth.down(0, 0, 0);
        smooth.move(12, 0, 0, 16);
        smooth.move(14, 0, 0, 32);
        float beforeSpike = smoothMoved[0];
        // A single short-dt quantization burst (1 ms -> clamped to 4 ms) should be damped by EMA instead of jumping to max 3.5x.
        smooth.move(18, 0, 0, 33);
        float spikeDelta = smoothMoved[0] - beforeSpike;
        assertTrue("expected EMA-smoothed delta < 12, got " + spikeDelta, spikeDelta < 12f);
        assertTrue("expected smooth delta > 4, got " + spikeDelta, spikeDelta > 4f);
        smooth.up(60);
    }
}
