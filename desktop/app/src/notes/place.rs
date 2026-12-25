//! Where on the screen Lumen's small windows go: cards one above another in a corner, and the menu next to its icon.
//! Everything here is in physical pixels, and leaves the taskbar and the desktop's panels free.

use lumen_kit::system::{self, Area};
use winit::dpi::{PhysicalPosition, PhysicalSize};
use winit::event_loop::ActiveEventLoop;
use winit::monitor::MonitorHandle;

use crate::store::Corner;

/// The part of the main display that windows may use, and how many pixels a point has there.
pub fn main_display(event_loop: &ActiveEventLoop) -> Option<(Area, f32)> {
    let monitor = event_loop.primary_monitor().or_else(|| event_loop.available_monitors().next())?;
    Some((system::usable_area(&monitor)?, monitor.scale_factor() as f32))
}

/// The same for the display that `at` is on.
pub fn display_at(event_loop: &ActiveEventLoop, at: PhysicalPosition<i32>) -> Option<(Area, f32)> {
    let holds = |monitor: &MonitorHandle| {
        let (from, size) = (monitor.position(), monitor.size());
        (from.x..from.x + size.width as i32).contains(&at.x) && (from.y..from.y + size.height as i32).contains(&at.y)
    };
    match event_loop.available_monitors().find(holds) {
        Some(monitor) => Some((system::usable_area(&monitor)?, monitor.scale_factor() as f32)),
        None => main_display(event_loop),
    }
}

/// Distances around cards, in pixels.
#[derive(Clone, Copy)]
pub struct Gaps {
    /// From the screen's edges.
    pub edge: i32,
    /// Between two cards.
    pub between: i32,
}

/// Where a card is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Spot {
    pub at: PhysicalPosition<i32>,
    /// How far it is from the edge that its corner is at.
    pub near: i32,
}

/// Where each card goes, the first one nearest to the corner. One that says how far it is from there now comes no
/// nearer. A card that no longer fits above the others gets `None`.
pub fn stack(area: Area, corner: Corner, gaps: Gaps, cards: &[(PhysicalSize<u32>, Option<i32>)]) -> Vec<Option<Spot>> {
    let mut used = gaps.edge;
    let place = |(size, held): &(PhysicalSize<u32>, Option<i32>)| {
        let (width, height) = (size.width as i32, size.height as i32);
        let near = held.unwrap_or(0).max(used);
        if near > gaps.edge && near + height > area.bottom - area.top - gaps.edge {
            return None;
        }
        let x = if corner.is_left() { area.left + gaps.edge } else { area.right - gaps.edge - width };
        let y = if corner.is_top() { area.top + near } else { area.bottom - near - height };
        used = near + height + gaps.between;
        Some(Spot { at: PhysicalPosition::new(x, y), near })
    };
    cards.iter().map(place).collect()
}

/// Where a menu of this size goes for an icon at `at`: right above it, or below it when the icon is in the upper half of
/// the screen, and never past an edge. The second value says whether it is below.
pub fn by_icon(area: Area, at: PhysicalPosition<i32>, edge: i32, size: PhysicalSize<u32>) -> (PhysicalPosition<i32>, bool) {
    let (width, height) = (size.width as i32, size.height as i32);
    let below = at.y < (area.top + area.bottom) / 2;
    let x = (at.x - width / 2).min(area.right - edge - width).max(area.left + edge);
    // An icon outside this area is on the taskbar, and the menu starts right at its edge.
    let y = if below { at.y.max(area.top + edge).min(area.bottom - edge - height) } else { at.y.min(area.bottom - edge) - height };
    (PhysicalPosition::new(x, y.max(area.top + edge)), below)
}

#[cfg(test)]
mod tests {
    use super::*;

    const GAPS: Gaps = Gaps { edge: 10, between: 5 };

    fn area() -> Area {
        Area { left: 0, top: 0, right: 1000, bottom: 500 }
    }

    fn at(x: i32, y: i32) -> PhysicalPosition<i32> {
        PhysicalPosition::new(x, y)
    }

    fn size(width: u32, height: u32) -> PhysicalSize<u32> {
        PhysicalSize::new(width, height)
    }

    fn places(corner: Corner, cards: &[(PhysicalSize<u32>, Option<i32>)]) -> Vec<Option<PhysicalPosition<i32>>> {
        stack(area(), corner, GAPS, cards).into_iter().map(|spot| spot.map(|spot| spot.at)).collect()
    }

    #[test]
    fn cards_grow_away_from_their_corner() {
        let cards = [(size(300, 100), None), (size(300, 60), None)];
        assert_eq!(places(Corner::BottomRight, &cards), [Some(at(690, 390)), Some(at(690, 325))]);
        assert_eq!(places(Corner::TopLeft, &cards), [Some(at(10, 10)), Some(at(10, 115))]);
    }

    #[test]
    fn a_card_stays_under_the_pointer_when_the_one_next_to_it_leaves() {
        // The first card left, and the second one is held where it was; a new one goes above it.
        let cards = [(size(300, 60), Some(115)), (size(300, 80), None)];
        let spots = stack(area(), Corner::BottomRight, GAPS, &cards);
        assert_eq!(spots.iter().map(|spot| spot.unwrap().near).collect::<Vec<_>>(), [115, 180]);
        // One that grew pushes the next one away all the same.
        let cards = [(size(300, 90), Some(10)), (size(300, 80), Some(75))];
        assert_eq!(stack(area(), Corner::BottomRight, GAPS, &cards)[1].unwrap().near, 105);
    }

    #[test]
    fn a_card_that_does_not_fit_has_no_place() {
        let cards = [(size(300, 200), None); 3];
        assert_eq!(places(Corner::TopRight, &cards)[2], None);
        // The first one always shows, however small the screen is.
        assert!(places(Corner::TopRight, &[(size(300, 900), None)])[0].is_some());
    }

    #[test]
    fn the_menu_stays_on_the_screen() {
        // The taskbar is below this area, with the icon on it.
        assert_eq!(by_icon(area(), at(950, 520), 10, size(200, 300)), (at(790, 190), false));
        assert_eq!(by_icon(area(), at(500, 520), 10, size(200, 300)), (at(400, 190), false));
        assert_eq!(by_icon(area(), at(5, -20), 10, size(200, 300)), (at(10, 10), true));
        assert_eq!(by_icon(area(), at(500, 520), 10, size(200, 900)).0.y, 10);
    }
}
