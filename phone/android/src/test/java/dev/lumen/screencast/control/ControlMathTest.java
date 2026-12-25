package dev.lumen.screencast.control;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertNull;
import static org.junit.Assert.assertTrue;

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
    public void knowsWhatFillsTheDisplay() {
        assertTrue(ControlMath.fills(1080, 2340, 1080, 2340));
        // The display turned, and Android hasn't told the new size of the app yet.
        assertTrue(ControlMath.fills(1080, 2340, 2340, 1080));
        assertTrue(ControlMath.fills(1079, 2338, 1080, 2340));
        // Split screen, half and half and as far as the divider goes, and a window of its own.
        assertFalse(ControlMath.fills(1080, 1155, 1080, 2340));
        assertFalse(ControlMath.fills(1080, 2100, 1080, 2340));
        assertFalse(ControlMath.fills(1155, 1080, 2340, 1080));
        assertFalse(ControlMath.fills(800, 1000, 1080, 2340));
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
        assertText("helo", 3, ControlMath.deleteBack("hello", 4, 4, false));
        assertText("ho", 1, ControlMath.deleteBack("hello", 1, 4, false));
        assertNull(ControlMath.deleteBack("hello", 0, 0, false));
        assertText("", 0, ControlMath.deleteBack("x", -1, -1, false));
        // An emoji is two UTF-16 units but one character.
        assertText("a", 1, ControlMath.deleteBack("a\uD83D\uDE00", 3, 3, false));
    }

    private static void assertMoves(int anchor, int cursor, TextChange change) {
        assertEquals(anchor, change.anchor);
        assertEquals(cursor, change.cursor);
    }

    @Test
    public void deleteRemovesWhatComesAfter() {
        assertText("hllo", 1, ControlMath.deleteForward("hello", 1, 1, false));
        assertText("ho", 1, ControlMath.deleteForward("hello", 4, 1, false));
        assertNull(ControlMath.deleteForward("hello", 5, 5, false));
        assertText("a", 1, ControlMath.deleteForward("a\uD83D\uDE00", 1, 1, false));
    }

    @Test
    public void ctrlDeletesWholeWords() {
        assertText("one three", 4, ControlMath.deleteBack("one two three", 8, 8, true));
        assertText("one ", 4, ControlMath.deleteBack("one two, ", 9, 9, true));
        assertText("two", 0, ControlMath.deleteForward("one two", 0, 0, true));
        // With a selection, only the selection goes.
        assertText("one ee", 4, ControlMath.deleteBack("one three", 4, 7, true));
    }

    @Test
    public void arrowsMoveTheCursorByCharacters() {
        assertMoves(1, 1, ControlMath.move("a\uD83D\uDE00b", 3, 3, "left", false, false));
        assertMoves(3, 3, ControlMath.move("a\uD83D\uDE00b", 1, 1, "right", false, false));
        assertMoves(0, 0, ControlMath.move("ab", 0, 0, "left", false, false));
        assertMoves(2, 2, ControlMath.move("ab", 2, 2, "right", false, false));
        // No reported cursor: it is at the end.
        assertMoves(1, 1, ControlMath.move("ab", -1, -1, "left", false, false));
        assertNull(ControlMath.move("ab", 0, 0, "volume_up", false, false));
    }

    @Test
    public void ctrlMovesByWordsAndToTheEndsOfTheText() {
        String text = "It's caf\u00E9 time";
        assertMoves(10, 10, ControlMath.move(text, 14, 14, "left", false, true));
        assertMoves(5, 5, ControlMath.move(text, 10, 10, "left", false, true));
        assertMoves(10, 10, ControlMath.move(text, 5, 5, "right", false, true));
        assertMoves(0, 0, ControlMath.move("one\ntwo", 6, 6, "line_start", false, true));
        assertMoves(7, 7, ControlMath.move("one\ntwo", 1, 1, "line_end", false, true));
    }

    @Test
    public void shiftSelectsAndAnArrowLeavesTheSelection() {
        TextChange selected = ControlMath.move("hello", 3, 3, "left", true, false);
        selected = ControlMath.move("hello", selected.anchor, selected.cursor, "left", true, false);
        assertMoves(3, 1, selected);
        assertEquals(1, selected.start());
        assertEquals(3, selected.end());
        // Back the other way, past the anchor.
        for (int i = 0; i < 3; i++) selected = ControlMath.move("hello", selected.anchor, selected.cursor, "right", true, false);
        assertMoves(3, 4, selected);
        assertMoves(1, 1, ControlMath.move("hello", 3, 1, "left", false, false));
        assertMoves(3, 3, ControlMath.move("hello", 3, 1, "right", false, false));
        assertMoves(0, 5, ControlMath.move("hello", 2, 2, "select_all", false, false));
        // Typing replaces a selection made backwards too.
        assertText("hXlo", 2, ControlMath.insert("hello", 3, 1, "X"));
    }

    @Test
    public void upAndDownKeepTheColumn() {
        String text = "first\n2\nthird";
        assertMoves(7, 7, ControlMath.move(text, 12, 12, "up", false, false));
        assertMoves(3, 3, ControlMath.move("first\nsecond", 9, 9, "up", false, false));
        assertMoves(9, 9, ControlMath.move("first\nsecond", 3, 3, "down", false, false));
        // On the first and last line they go to the text's ends.
        assertMoves(0, 0, ControlMath.move(text, 3, 3, "up", false, false));
        assertMoves(13, 13, ControlMath.move(text, 9, 9, "down", false, false));
        // Never into the middle of an emoji.
        assertMoves(0, 0, ControlMath.move("\uD83D\uDE00\nab", 4, 4, "up", false, false));
        assertMoves(6, 6, ControlMath.move(text, 7, 7, "line_start", false, false));
        assertMoves(5, 5, ControlMath.move(text, 1, 1, "line_end", false, false));
    }

    @Test
    public void rememberWhichWayTheSelectionWasMade() {
        TextChange last = new TextChange("hello", 3, 1);
        assertMoves(3, 1, ControlMath.resume(last, "hello", 1, 3));
        // Selected or edited on the phone since.
        assertMoves(0, 3, ControlMath.resume(last, "hello", 0, 3));
        assertMoves(1, 3, ControlMath.resume(last, "jello", 1, 3));
        assertMoves(2, 2, ControlMath.resume(null, "hello", 2, 2));
    }
}
