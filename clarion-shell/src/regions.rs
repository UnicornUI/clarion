//! De-duplication for the surface input and glass regions.
//!
//! Every `set_input_region` / `set_glass_region` call creates a `wl_region`
//! and commits the surface; the glass path also rebuilds window state and
//! schedules a redraw. Views recompute their animated regions every render,
//! so most calls repeat the region already committed. This cache normalizes
//! to whole surface pixels (the compositor's own grid), reuses its buffers,
//! and reports a change only when the region really moved.

use gpui::{Bounds, Pixels};

type IRect = (i32, i32, i32, i32);

#[derive(Default)]
pub(crate) struct RegionCache {
    committed: Vec<IRect>,
    scratch: Vec<IRect>,
}

impl RegionCache {
    /// Normalizes `region` and returns whether it differs from the last one
    /// passed. The same call also becomes the new committed region.
    pub(crate) fn changed(&mut self, region: &[Bounds<Pixels>]) -> bool {
        self.scratch.clear();
        for bounds in region {
            let x0 = f32::from(bounds.origin.x).floor() as i32;
            let y0 = f32::from(bounds.origin.y).floor() as i32;
            let x1 = (f32::from(bounds.origin.x) + f32::from(bounds.size.width)).ceil() as i32;
            let y1 = (f32::from(bounds.origin.y) + f32::from(bounds.size.height)).ceil() as i32;
            let width = x1.saturating_sub(x0);
            let height = y1.saturating_sub(y0);
            if width > 0 && height > 0 {
                self.scratch.push((x0, y0, width, height));
            }
        }
        // Rect order is not semantic; sorting makes a reordered union a
        // non-change.
        self.scratch.sort_unstable();
        if self.committed == self.scratch {
            return false;
        }
        std::mem::swap(&mut self.committed, &mut self.scratch);
        true
    }
}

/// Commits the surface input region only when it changed. The shared handle
/// lets paint closures (which cannot borrow the view) use the same cache.
pub(crate) fn commit_input(
    cache: &std::rc::Rc<std::cell::RefCell<RegionCache>>,
    window: &gpui::Window,
    region: &[Bounds<Pixels>],
) {
    if cache.borrow_mut().changed(region) {
        window.set_input_region(Some(region));
    }
}

/// Commits the frost region only when it changed.
pub(crate) fn commit_glass(
    cache: &std::rc::Rc<std::cell::RefCell<RegionCache>>,
    window: &gpui::Window,
    region: &[Bounds<Pixels>],
) {
    if cache.borrow_mut().changed(region) {
        window.set_glass_region(Some(region));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{point, px, size};

    fn rect(x: f32, y: f32, w: f32, h: f32) -> Bounds<Pixels> {
        Bounds {
            origin: point(px(x), px(y)),
            size: size(px(w), px(h)),
        }
    }

    #[test]
    fn the_first_region_is_a_change_and_a_repeat_is_not() {
        let mut cache = RegionCache::default();
        let region = [rect(10.0, 20.0, 30.0, 40.0)];
        assert!(cache.changed(&region));
        assert!(!cache.changed(&region));
    }

    #[test]
    fn subpixel_jitter_on_the_same_pixels_is_not_a_change() {
        let mut cache = RegionCache::default();
        assert!(cache.changed(&[rect(10.1, 20.2, 30.0, 40.0)]));
        assert!(
            !cache.changed(&[rect(10.4, 20.1, 29.8, 40.2)]),
            "both land on the same whole-pixel rectangle"
        );
    }

    #[test]
    fn a_moved_added_or_removed_rectangle_is_a_change() {
        let mut cache = RegionCache::default();
        assert!(cache.changed(&[rect(10.0, 20.0, 30.0, 40.0)]));
        assert!(cache.changed(&[rect(11.0, 20.0, 30.0, 40.0)]));
        assert!(cache.changed(&[
            rect(11.0, 20.0, 30.0, 40.0),
            rect(50.0, 20.0, 10.0, 10.0),
        ]));
        assert!(cache.changed(&[rect(11.0, 20.0, 30.0, 40.0)]));
        assert!(cache.changed(&[]));
        assert!(!cache.changed(&[]));
    }

    #[test]
    fn reordered_rectangles_are_the_same_region() {
        let mut cache = RegionCache::default();
        let a = rect(1.0, 2.0, 3.0, 4.0);
        let b = rect(10.0, 20.0, 30.0, 40.0);
        assert!(cache.changed(&[a, b]));
        assert!(!cache.changed(&[b, a]));
    }

    #[test]
    fn empty_rectangles_are_dropped() {
        let mut cache = RegionCache::default();
        assert!(!cache.changed(&[]));
        assert!(!cache.changed(&[rect(10.0, 10.0, 0.0, 10.0)]));
    }
}
