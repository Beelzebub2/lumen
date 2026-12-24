package dev.lumen.screencast.remote;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertTrue;

import java.util.ArrayList;
import java.util.List;
import org.junit.Test;

public class RemoteTest {

    private final List<String> said = new ArrayList<>();
    private float movedX;
    private float scrolledY;
    private final PadGestures pad = new PadGestures(new PadGestures.Pad() {
        @Override
        public void move(float dx, float dy) {
            movedX += dx;
            if (said.isEmpty() || !said.get(said.size() - 1).equals("move")) said.add("move");
        }

        @Override
        public void scroll(float dx, float dy) {
            scrolledY += dy;
            if (said.isEmpty() || !said.get(said.size() - 1).equals("scroll")) said.add("scroll");
        }

        @Override
        public void button(String button, boolean down) {
            said.add(button + (down ? " down" : " up"));
        }

        @Override
        public void held() {
            said.add("held");
        }
    }, 8);
    private final Typed typed = new Typed(new Typed.Keys() {
        @Override
        public void type(String text) {
            said.add("\"" + text + "\"");
        }

        @Override
        public void key(String name) {
            said.add(name);
        }
    });

    @Test
    public void oneFingerMovesAndTapsClick() {
        pad.down(100, 100, 0);
        pad.move(103, 100, 10);
        pad.up(80);
        assertEquals(List.of("left down", "left up"), said);
        said.clear();
        pad.down(100, 100, 2_000);
        for (int step = 1; step <= 10; step++) pad.move(100 + step * 10, 100, 2_000 + step * 10);
        pad.up(2_150);
        assertEquals(List.of("move"), said);
        assertTrue("moved " + movedX, movedX > 90);
    }

    @Test
    public void moreFingersScrollAndClickTheOtherButtons() {
        pad.down(100, 100, 0);
        pad.fingers(2, 120, 100);
        pad.fingers(1, 100, 100);
        pad.up(120);
        assertEquals(List.of("right down", "right up"), said);
        said.clear();
        pad.down(100, 100, 1_000);
        pad.fingers(2, 120, 100);
        pad.move(120, 150, 1_020);
        pad.move(120, 202, 1_040);
        // The finger that stays a moment longer doesn't move the pointer.
        pad.fingers(1, 100, 202);
        pad.move(130, 202, 1_060);
        pad.up(1_080);
        assertEquals(List.of("scroll"), said);
        assertEquals(-2, scrolledY, 0.01);
        said.clear();
        pad.down(100, 100, 3_000);
        pad.fingers(2, 120, 100);
        pad.fingers(3, 140, 100);
        pad.up(3_100);
        assertEquals(List.of("middle down", "middle up"), said);
    }

    @Test
    public void restingOrComingBackDrags() {
        pad.down(100, 100, 0);
        pad.rested(PadGestures.HOLD_MS);
        pad.move(120, 100, 500);
        pad.move(140, 100, 510);
        pad.up(600);
        assertEquals(List.of("left down", "held", "move", "left up"), said);
        said.clear();
        pad.down(100, 100, 2_000);
        pad.up(2_050);
        pad.down(100, 100, 2_150);
        pad.up(2_200);
        assertEquals("a double click", List.of("left down", "left up", "left down", "left up"), said);
        said.clear();
        pad.down(100, 100, 4_000);
        pad.move(130, 100, 4_100);
        pad.rested(4_000 + PadGestures.HOLD_MS);
        pad.up(4_600);
        assertEquals("a finger that moved holds nothing", List.of(), said);
        pad.down(100, 100, 6_000);
        pad.rested(6_000 + PadGestures.HOLD_MS);
        pad.cancel();
        assertEquals(List.of("left down", "held", "left up"), said);
    }

    @Test
    public void guessedWordsAreRewritten() {
        typed.compose("h");
        typed.compose("he");
        typed.compose("hel");
        typed.commit("hello ");
        assertEquals(List.of("\"h\"", "\"e\"", "\"l\"", "\"lo \""), said);
        said.clear();
        typed.compose("teh");
        typed.commit("the");
        assertEquals(List.of("\"teh\"", "backspace", "backspace", "\"he\""), said);
        said.clear();
        typed.commit("a\nb\n");
        assertEquals(List.of("\"a\"", "enter", "\"b\"", "enter"), said);
        said.clear();
        typed.delete(2);
        assertEquals(List.of("backspace", "backspace"), said);
        said.clear();
        typed.compose("\ud83d\ude00");
        typed.compose("\ud83d\ude01");
        assertEquals("one backspace for one emoji", List.of("\"\ud83d\ude00\"", "backspace", "\"\ud83d\ude01\""), said);
    }
}
