package dev.lumen.screencast.remote;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertTrue;

import java.util.ArrayList;
import java.util.List;
import org.junit.Test;

/** Fingers on a PC's screen, and where its picture lies. */
public class ScreenTest {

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
}
