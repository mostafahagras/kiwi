use kiwi_core::{Resize, Snap};
use objc2_core_foundation::{CGPoint, CGRect, CGSize};

fn frame(x: f64, y: f64, width: f64, height: f64) -> CGRect {
    CGRect::new(CGPoint::new(x, y), CGSize::new(width, height))
}

/// Calculates a snap target without invoking Accessibility APIs.
///
/// `Fullscreen` and `Restore` require runtime state and therefore return
/// `None`; callers handle those modes before requesting a geometric target.
pub fn snap_target(side: &Snap, display: CGRect, current: CGRect) -> Option<CGRect> {
    let sw = display.size.width;
    let sh = display.size.height;
    let sx = display.origin.x;
    let sy = display.origin.y;
    let cw = current.size.width;
    let ch = current.size.height;
    let cx = current.origin.x;
    let cy = current.origin.y;

    let target = match side {
        Snap::Maximize => (sx, sy, sw, sh),
        Snap::AlmostMaximize => {
            let margin = 20.0;
            (
                sx + margin,
                sy + margin,
                sw - 2.0 * margin,
                sh - 2.0 * margin,
            )
        }
        Snap::MaximizeWidth => (sx, cy, sw, ch),
        Snap::MaximizeHeight => (cx, sy, cw, sh),
        Snap::LeftHalf => (sx, sy, sw / 2.0, sh),
        Snap::CenterHalf => (sx + sw / 4.0, sy, sw / 2.0, sh),
        Snap::RightHalf => (sx + sw / 2.0, sy, sw / 2.0, sh),
        Snap::FirstThird => (sx, sy, sw / 3.0, sh),
        Snap::CenterThird => (sx + sw / 3.0, sy, sw / 3.0, sh),
        Snap::LastThird => (sx + 2.0 * sw / 3.0, sy, sw / 3.0, sh),
        Snap::FirstFourth => (sx, sy, sw / 4.0, sh),
        Snap::SecondFourth => (sx + sw / 4.0, sy, sw / 4.0, sh),
        Snap::ThirdFourth => (sx + sw / 2.0, sy, sw / 4.0, sh),
        Snap::LastFourth => (sx + 3.0 * sw / 4.0, sy, sw / 4.0, sh),
        Snap::TopHalf => (sx, sy, sw, sh / 2.0),
        Snap::MiddleHalf => (sx, sy + sh / 4.0, sw, sh / 2.0),
        Snap::BottomHalf => (sx, sy + sh / 2.0, sw, sh / 2.0),
        Snap::TopThird => (sx, sy, sw, sh / 3.0),
        Snap::MiddleThird => (sx, sy + sh / 3.0, sw, sh / 3.0),
        Snap::BottomThird => (sx, sy + 2.0 * sh / 3.0, sw, sh / 3.0),
        Snap::TopLeftQuarter => (sx, sy, sw / 2.0, sh / 2.0),
        Snap::TopCenterQuarter => (sx + sw / 4.0, sy, sw / 2.0, sh / 2.0),
        Snap::TopRightQuarter => (sx + sw / 2.0, sy, sw / 2.0, sh / 2.0),
        Snap::MiddleLeftQuarter => (sx, sy + sh / 4.0, sw / 2.0, sh / 2.0),
        Snap::MiddleRightQuarter => (sx + sw / 2.0, sy + sh / 4.0, sw / 2.0, sh / 2.0),
        Snap::BottomLeftQuarter => (sx, sy + sh / 2.0, sw / 2.0, sh / 2.0),
        Snap::BottomCenterQuarter => (sx + sw / 4.0, sy + sh / 2.0, sw / 2.0, sh / 2.0),
        Snap::BottomRightQuarter => (sx + sw / 2.0, sy + sh / 2.0, sw / 2.0, sh / 2.0),
        Snap::TopLeftSixth => (sx, sy, sw / 3.0, sh / 2.0),
        Snap::TopCenterSixth => (sx + sw / 3.0, sy, sw / 3.0, sh / 2.0),
        Snap::TopRightSixth => (sx + 2.0 * sw / 3.0, sy, sw / 3.0, sh / 2.0),
        Snap::MiddleLeftSixth | Snap::BottomLeftSixth => (sx, sy + sh / 2.0, sw / 3.0, sh / 2.0),
        Snap::MiddleCenterSixth | Snap::BottomCenterSixth => {
            (sx + sw / 3.0, sy + sh / 2.0, sw / 3.0, sh / 2.0)
        }
        Snap::MiddleRightSixth | Snap::BottomRightSixth => {
            (sx + 2.0 * sw / 3.0, sy + sh / 2.0, sw / 3.0, sh / 2.0)
        }
        Snap::Left => (sx, cy, cw, ch),
        Snap::Right => (sx + sw - cw, cy, cw, ch),
        Snap::Top => (cx, sy, cw, ch),
        Snap::Bottom => (cx, sy + sh - ch, cw, ch),
        Snap::Fullscreen | Snap::Restore => return None,
    };

    Some(frame(target.0, target.1, target.2, target.3))
}

/// Calculates the next resize frame without invoking Accessibility APIs.
pub fn resize_target(resize: &Resize, current: CGRect) -> CGRect {
    let (x, y, width, height) = (
        current.origin.x,
        current.origin.y,
        current.size.width,
        current.size.height,
    );
    let target = match resize {
        Resize::IncreaseWidth => (x - 10.0, y, width + 20.0, height),
        Resize::IncreaseHeight => (x, y - 10.0, width, height + 20.0),
        Resize::IncreaseBoth => (x - 10.0, y - 10.0, width + 20.0, height + 20.0),
        Resize::DecreaseWidth => (x + 10.0, y, width - 20.0, height),
        Resize::DecreaseHeight => (x, y + 10.0, width, height - 20.0),
        Resize::DecreaseBoth => (x + 10.0, y + 10.0, width - 20.0, height - 20.0),
    };
    frame(target.0, target.1, target.2, target.3)
}

#[cfg(test)]
mod tests {
    use super::{frame, resize_target, snap_target};
    use kiwi_core::{Resize, Snap};
    use objc2_core_foundation::CGRect;

    fn assert_frame(actual: CGRect, expected: CGRect) {
        assert_eq!(actual.origin.x, expected.origin.x);
        assert_eq!(actual.origin.y, expected.origin.y);
        assert_eq!(actual.size.width, expected.size.width);
        assert_eq!(actual.size.height, expected.size.height);
    }

    #[test]
    fn right_half_respects_display_origin() {
        let display = frame(100.0, 50.0, 1200.0, 800.0);
        let current = frame(300.0, 200.0, 500.0, 400.0);

        let target = snap_target(&Snap::RightHalf, display, current).expect("target");
        assert_frame(target, frame(700.0, 50.0, 600.0, 800.0));
    }

    #[test]
    fn edge_snap_preserves_window_size() {
        let display = frame(0.0, 0.0, 1200.0, 800.0);
        let current = frame(300.0, 200.0, 500.0, 400.0);

        let target = snap_target(&Snap::Bottom, display, current).expect("target");
        assert_frame(target, frame(300.0, 400.0, 500.0, 400.0));
    }

    #[test]
    fn partial_height_snaps_respect_visible_display_insets() {
        let visible = frame(-1920.0, -175.0, 1920.0, 1025.0);
        let current = frame(-1500.0, 100.0, 500.0, 400.0);
        assert_frame(
            snap_target(&Snap::TopHalf, visible, current).expect("top half target"),
            frame(-1920.0, -175.0, 1920.0, 512.5),
        );
        assert_frame(
            snap_target(&Snap::Bottom, visible, current).expect("bottom target"),
            frame(-1500.0, 450.0, 500.0, 400.0),
        );
    }

    #[test]
    fn fullscreen_and_restore_require_runtime_handling() {
        let bounds = frame(0.0, 0.0, 1200.0, 800.0);
        assert!(snap_target(&Snap::Fullscreen, bounds, bounds).is_none());
        assert!(snap_target(&Snap::Restore, bounds, bounds).is_none());
    }

    #[test]
    fn resize_is_symmetric_around_window_center() {
        let current = frame(100.0, 100.0, 400.0, 300.0);
        assert_frame(
            resize_target(&Resize::IncreaseBoth, current),
            frame(90.0, 90.0, 420.0, 320.0),
        );
    }
}
