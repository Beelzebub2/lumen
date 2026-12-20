package dev.lumen.screencast.control;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertNull;

import dev.lumen.screencast.control.ControlMath.Drag;
import dev.lumen.screencast.control.ControlMath.Spot;
import dev.lumen.screencast.control.ControlMath.TextChange;
import org.junit.Test;

public class ControlMathTest {

    private static void assertSpot(float x, float y, Spot spot) {
        assertEquals(x, spot.x, 0.01f);
        assertEquals(y, spot.y, 0.01f);
    }

    private static void assertText(String text, int cursor, TextChange change) {
        assertEquals(text, change.text);
        assertEquals(cursor, change.cursor);
    }

    private static Drag scroll(float x, float y, float dx, float dy, float slop) {
        return ControlMath.scrollDrag(new Spot(x, y), dx, dy, 1080, 2340, slop);
    }

    @Test
    public void mapsViewerPlacesOntoTheDisplay() {
        assertSpot(540f, 585f, ControlMath.toDisplay(0.5, 0.25, 1080, 2340));
        // Places past the picture's edges stay on the display.
        assertSpot(1079f, 0f, ControlMath.toDisplay(1.2, -0.1, 1080, 2340));
        assertNull(ControlMath.toDisplay(Double.NaN, 0.5, 1080, 2340));
        assertNull(ControlMath.toDisplay(0.5, 0.5, 0, 2340));
    }

    @Test
    public void scrollsAsADragTheOtherWay() {
        // Scrolling down moves the content up, so the finger moves up.
        Drag drag = scroll(540f, 1170f, 0f, 300f, 0f);
        assertSpot(540f, 1170f, drag.from);
        assertSpot(540f, 870f, drag.to);
    }

    @Test
    public void keepsScrollDragsClearOfTheEdges() {
        // Near the bottom, a drag downwards starts higher so it ends before the edge (8 % of 2340 is 187.2).
        Drag low = scroll(540f, 2300f, 0f, -500f, 0f);
        assertEquals(1652.8f, low.from.y, 0.01f);
        assertEquals(2152.8f, low.to.y, 0.01f);
        // A drag longer than the room left is shortened to fit between the margins.
        Drag tall = scroll(540f, 1170f, 0f, 5000f, 0f);
        assertEquals(2152.8f, tall.from.y, 0.01f);
        assertEquals(187.2f, tall.to.y, 0.01f);
        // Sideways drags keep away from the side edges, where Android's back gesture lives.
        Drag side = scroll(10f, 1170f, 200f, 0f, 0f);
        assertEquals(286.4f, side.from.x, 0.01f);
        assertEquals(86.4f, side.to.x, 0.01f);
    }

    @Test
    public void addsTheTouchSlopToScrollDrags() {
        // Apps keep the first 24 px of a drag to tell it from a tap, so a 300 px scroll drags 324 px.
        Drag drag = scroll(540f, 1170f, 0f, 300f, 24f);
        assertEquals(1170f, drag.from.y, 0.01f);
        assertEquals(846f, drag.to.y, 0.01f);
        // Diagonal scrolls stretch along their own direction.
        Drag diagonal = scroll(540f, 1170f, 300f, 400f, 50f);
        assertEquals(-330f, diagonal.to.x - diagonal.from.x, 0.01f);
        assertEquals(-440f, diagonal.to.y - diagonal.from.y, 0.01f);
    }

    @Test
    public void ignoresScrollsThatMoveNothing() {
        assertNull(scroll(540f, 1170f, 0f, 0f, 0f));
        assertNull(scroll(540f, 1170f, 0f, Float.NaN, 0f));
    }

    @Test
    public void typesAtTheCursorOrOverTheSelection() {
        assertText("held", 3, ControlMath.insert("hed", 2, 2, "l"));
        assertText("hi there", 8, ControlMath.insert("hi you", 3, 6, "there"));
        // Selections given backwards still work.
        assertText("hi there", 8, ControlMath.insert("hi you", 6, 3, "there"));
        // No reported cursor: type at the end.
        assertText("hello", 5, ControlMath.insert("hell", -1, -1, "o"));
    }

    @Test
    public void backspaceRemovesOneCharacterOrTheSelection() {
        assertText("helo", 3, ControlMath.deleteBack("hello", 4, 4));
        assertText("ho", 1, ControlMath.deleteBack("hello", 1, 4));
        assertNull(ControlMath.deleteBack("hello", 0, 0));
        assertText("", 0, ControlMath.deleteBack("x", -1, -1));
        // An emoji is two UTF-16 units but one character.
        assertText("a", 1, ControlMath.deleteBack("a\uD83D\uDE00", 3, 3));
    }
}
