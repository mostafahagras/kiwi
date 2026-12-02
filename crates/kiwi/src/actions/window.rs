use kiwi_core::{Resize, Snap};
use objc2_core_foundation::CGRect;
use std::collections::{HashMap, HashSet};
use std::sync::Mutex;
use tracing::{error, info};

const MAX_ENTRIES: usize = 256;

#[derive(Default)]
pub(crate) struct WindowHistory {
    frames: Mutex<HashMap<u32, CGRect>>,
}

impl WindowHistory {
    pub(crate) fn clear(&self) {
        self.frames
            .lock()
            .expect("window history lock poisoned")
            .clear();
    }

    fn restored_frame(&self, id: u32) -> Option<CGRect> {
        self.frames
            .lock()
            .expect("window history lock poisoned")
            .get(&id)
            .copied()
    }

    fn remember_frame(&self, id: u32, frame: CGRect) {
        let live_ids = crate::window::list::current_window_ids()
            .into_iter()
            .collect();
        let mut frames = self.frames.lock().expect("window history lock poisoned");
        frames.entry(id).or_insert(frame);
        trim(&mut frames, &live_ids, MAX_ENTRIES);
    }
}

fn trim(frames: &mut HashMap<u32, CGRect>, live_ids: &HashSet<u32>, max_entries: usize) {
    frames.retain(|id, _| live_ids.contains(id));
    while frames.len() > max_entries {
        let Some(id) = frames.keys().next().copied() else {
            break;
        };
        frames.remove(&id);
    }
}

pub(super) fn snap(windows: &WindowHistory, side: &Snap) {
    let focused = match crate::window::get_focused_window() {
        Some(window) => window,
        None => return,
    };

    if *side == Snap::Restore {
        if let Some(previous) = windows.restored_frame(focused.id) {
            crate::window::set_focused_window_bounds(
                previous.origin.x,
                previous.origin.y,
                previous.size.width,
                previous.size.height,
            );
        }
        return;
    }

    if *side == Snap::Fullscreen && crate::window::ops::toggle_native_fullscreen() {
        return;
    }

    windows.remember_frame(focused.id, focused.frame);
    let Some(display) = crate::window::display::visible_bounds_for_window(focused.frame) else {
        error!("Failed to determine visible display bounds for the focused window");
        return;
    };
    let Some(target) = crate::window::layout::snap_target(side, display, focused.frame) else {
        return;
    };

    if crate::window::set_focused_window_bounds(
        target.origin.x,
        target.origin.y,
        target.size.width,
        target.size.height,
    ) {
        info!("Snapped window to {side:?}");
    }
}

pub(super) fn resize(resize: &Resize) {
    let focused = match crate::window::get_focused_window() {
        Some(window) => window,
        None => return,
    };
    let target = crate::window::layout::resize_target(resize, focused.frame);

    if crate::window::set_focused_window_bounds(
        target.origin.x,
        target.origin.y,
        target.size.width,
        target.size.height,
    ) {
        info!("Resized window to {resize:?}");
    }
}

#[cfg(test)]
mod tests {
    use super::trim;
    use objc2_core_foundation::{CGPoint, CGRect, CGSize};
    use std::collections::{HashMap, HashSet};

    #[test]
    fn removes_stale_frames_and_enforces_capacity() {
        let frame = CGRect::new(CGPoint::new(0.0, 0.0), CGSize::new(100.0, 100.0));
        let mut frames = HashMap::from([(1, frame), (2, frame), (3, frame)]);
        trim(&mut frames, &HashSet::from([1, 3]), 1);
        assert_eq!(frames.len(), 1);
        assert!(!frames.contains_key(&2));
    }
}
