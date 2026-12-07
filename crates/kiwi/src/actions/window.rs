use kiwi_core::{Resize, Snap};
use objc2_core_foundation::CGRect;
use std::collections::{HashMap, HashSet};
use std::sync::Mutex;
use tracing::{error, info};

const MAX_ENTRIES: usize = 256;

#[derive(Default)]
pub(crate) struct WindowHistory {
    frames: Mutex<HashMap<u32, CGRect>>,
    snaps: Mutex<HashMap<u32, (Snap, CGRect)>>,
}

impl WindowHistory {
    pub(crate) fn clear(&self) {
        self.frames
            .lock()
            .expect("window history lock poisoned")
            .clear();
        self.snaps
            .lock()
            .expect("snap history lock poisoned")
            .clear();
    }

    pub(crate) fn snap_for(&self, id: u32, frame: CGRect) -> Option<Snap> {
        let mut snaps = self.snaps.lock().expect("snap history lock poisoned");
        let (snap, remembered) = snaps.get(&id)?;
        if crate::window_movement::frames_match(frame, *remembered) {
            return Some(snap.clone());
        }
        snaps.remove(&id);
        None
    }

    pub(crate) fn remember_snap(&self, id: u32, snap: Snap, frame: CGRect) {
        let mut snaps = self.snaps.lock().expect("snap history lock poisoned");
        if snaps.len() >= MAX_ENTRIES && !snaps.contains_key(&id) {
            snaps.clear();
        }
        snaps.insert(id, (snap, frame));
    }

    fn forget_snap(&self, id: u32) {
        self.snaps
            .lock()
            .expect("snap history lock poisoned")
            .remove(&id);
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
        windows.forget_snap(focused.id);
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
        if let Some(current) =
            crate::window::get_focused_window().filter(|window| window.id == focused.id)
        {
            windows.remember_snap(focused.id, side.clone(), current.frame);
        }
        info!("Snapped window to {side:?}");
    }
}

pub(super) fn resize(windows: &WindowHistory, resize: &Resize) {
    let focused = match crate::window::get_focused_window() {
        Some(window) => window,
        None => return,
    };
    windows.forget_snap(focused.id);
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
    fn remembered_snap_is_discarded_after_manual_frame_change() {
        use super::WindowHistory;
        use kiwi_core::Snap;
        let history = WindowHistory::default();
        let frame = CGRect::new(CGPoint::new(20.0, 20.0), CGSize::new(600.0, 400.0));
        history.remember_snap(3, Snap::LeftHalf, frame);
        assert_eq!(history.snap_for(3, frame), Some(Snap::LeftHalf));
        let moved = CGRect::new(CGPoint::new(50.0, 20.0), frame.size);
        assert_eq!(history.snap_for(3, moved), None);
        assert_eq!(history.snap_for(3, frame), None);
    }

    #[test]
    fn removes_stale_frames_and_enforces_capacity() {
        let frame = CGRect::new(CGPoint::new(0.0, 0.0), CGSize::new(100.0, 100.0));
        let mut frames = HashMap::from([(1, frame), (2, frame), (3, frame)]);
        trim(&mut frames, &HashSet::from([1, 3]), 1);
        assert_eq!(frames.len(), 1);
        assert!(!frames.contains_key(&2));
    }
}
