package dev.lumen.screencast.control

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class ControlMathTest {

    @Test
    fun mapsViewerPlacesOntoTheDisplay() {
        assertEquals(Spot(540f, 585f), ControlMath.toDisplay(0.5, 0.25, 1080, 2340))
        // Places past the picture's edges stay on the display.
        assertEquals(Spot(1079f, 0f), ControlMath.toDisplay(1.2, -0.1, 1080, 2340))
        assertNull(ControlMath.toDisplay(Double.NaN, 0.5, 1080, 2340))
        assertNull(ControlMath.toDisplay(0.5, 0.5, 0, 2340))
    }

    @Test
    fun scrollsAsADragTheOtherWay() {
        // Scrolling down moves the content up, so the finger moves up.
        val (start, end) = ControlMath.scrollDrag(Spot(540f, 1170f), 0f, 300f, 1080, 2340)!!
        assertEquals(Spot(540f, 1170f), start)
        assertEquals(Spot(540f, 870f), end)
    }

    @Test
    fun keepsScrollDragsClearOfTheEdges() {
        // Near the bottom, a drag downwards starts higher so it ends before the edge (8 % of 2340 is 187.2).
        val (start, end) = ControlMath.scrollDrag(Spot(540f, 2300f), 0f, -500f, 1080, 2340)!!
        assertEquals(1652.8f, start.y, 0.01f)
        assertEquals(2152.8f, end.y, 0.01f)

        // A drag longer than the room left is shortened to fit between the margins.
        val (longStart, longEnd) = ControlMath.scrollDrag(Spot(540f, 1170f), 0f, 5000f, 1080, 2340)!!
        assertEquals(2152.8f, longStart.y, 0.01f)
        assertEquals(187.2f, longEnd.y, 0.01f)

        // Sideways drags keep away from the side edges, where Android's back gesture lives.
        val (sideStart, sideEnd) = ControlMath.scrollDrag(Spot(10f, 1170f), 200f, 0f, 1080, 2340)!!
        assertEquals(286.4f, sideStart.x, 0.01f)
        assertEquals(86.4f, sideEnd.x, 0.01f)
    }

    @Test
    fun addsTheTouchSlopToScrollDrags() {
        // Apps keep the first 24 px of a drag to tell it from a tap, so a 300 px scroll drags 324 px.
        val (start, end) = ControlMath.scrollDrag(Spot(540f, 1170f), 0f, 300f, 1080, 2340, slop = 24f)!!
        assertEquals(1170f, start.y, 0.01f)
        assertEquals(846f, end.y, 0.01f)
        // Diagonal scrolls stretch along their own direction.
        val (diagonalStart, diagonalEnd) = ControlMath.scrollDrag(Spot(540f, 1170f), 300f, 400f, 1080, 2340, slop = 50f)!!
        assertEquals(-330f, diagonalEnd.x - diagonalStart.x, 0.01f)
        assertEquals(-440f, diagonalEnd.y - diagonalStart.y, 0.01f)
    }

    @Test
    fun ignoresScrollsThatMoveNothing() {
        assertNull(ControlMath.scrollDrag(Spot(540f, 1170f), 0f, 0f, 1080, 2340))
        assertNull(ControlMath.scrollDrag(Spot(540f, 1170f), 0f, Float.NaN, 1080, 2340))
    }

    @Test
    fun typesAtTheCursorOrOverTheSelection() {
        assertEquals(TextChange("held", 3), ControlMath.insert("hed", 2, 2, "l"))
        assertEquals(TextChange("hi there", 8), ControlMath.insert("hi you", 3, 6, "there"))
        // Selections given backwards still work.
        assertEquals(TextChange("hi there", 8), ControlMath.insert("hi you", 6, 3, "there"))
        // No reported cursor: type at the end.
        assertEquals(TextChange("hello", 5), ControlMath.insert("hell", -1, -1, "o"))
    }

    @Test
    fun backspaceRemovesOneCharacterOrTheSelection() {
        assertEquals(TextChange("helo", 3), ControlMath.deleteBack("hello", 4, 4))
        assertEquals(TextChange("ho", 1), ControlMath.deleteBack("hello", 1, 4))
        assertNull(ControlMath.deleteBack("hello", 0, 0))
        assertEquals(TextChange("", 0), ControlMath.deleteBack("x", -1, -1))
        // An emoji is two UTF-16 units but one character.
        assertEquals(TextChange("a", 1), ControlMath.deleteBack("a😀", 3, 3))
    }

    @Test
    fun keepsOnlyTypeableCharacters() {
        assertEquals("line one\nline two\tend", ControlMath.typeable("line one\r\nline two\tend\u0007", 100))
        // The limit never splits a character in two.
        assertEquals("ab", ControlMath.typeable("ab😀", 3))
        assertEquals("ab😀", ControlMath.typeable("ab😀c", 4))
    }
}
