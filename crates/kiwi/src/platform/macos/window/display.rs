use dispatch2::DispatchQueue;
use objc2_app_kit::NSScreen;
use objc2_core_foundation::{CGPoint, CGRect, CGSize};
use objc2_foundation::MainThreadMarker;

/// Returns the visible bounds of the display with the largest window overlap.
/// Coordinates match Accessibility's top-left-origin global coordinate space.
pub fn visible_bounds_for_window(window: CGRect) -> Option<CGRect> {
    let mut result = None;
    if let Some(mtm) = MainThreadMarker::new() {
        result = visible_bounds_on_main_thread(window, mtm);
    } else {
        DispatchQueue::main().exec_sync(|| {
            let mtm = MainThreadMarker::new().expect("main queue runs on the main thread");
            result = visible_bounds_on_main_thread(window, mtm);
        });
    }
    result
}

fn visible_bounds_on_main_thread(window: CGRect, mtm: MainThreadMarker) -> Option<CGRect> {
    let screens = NSScreen::screens(mtm);
    let mut iter = screens.iter();
    let primary = iter.next()?;
    let primary_frame = primary.frame();
    let primary_top = primary_frame.origin.y + primary_frame.size.height;
    let screens = std::iter::once(primary).chain(iter).map(|screen| {
        let frame = screen.frame();
        let visible = screen.visibleFrame();
        (
            appkit_to_accessibility(frame, primary_top),
            appkit_to_accessibility(visible, primary_top),
        )
    });
    choose_visible_bounds(window, screens)
}

fn appkit_to_accessibility(rect: CGRect, primary_top: f64) -> CGRect {
    CGRect::new(
        CGPoint::new(
            rect.origin.x,
            primary_top - rect.origin.y - rect.size.height,
        ),
        CGSize::new(rect.size.width, rect.size.height),
    )
}

fn choose_visible_bounds(
    window: CGRect,
    screens: impl IntoIterator<Item = (CGRect, CGRect)>,
) -> Option<CGRect> {
    let center_x = window.origin.x + window.size.width / 2.0;
    let center_y = window.origin.y + window.size.height / 2.0;
    screens
        .into_iter()
        .max_by(|(left, _), (right, _)| {
            let score = |screen: &CGRect| {
                let overlap_width = ((window.origin.x + window.size.width)
                    .min(screen.origin.x + screen.size.width)
                    - window.origin.x.max(screen.origin.x))
                .max(0.0);
                let overlap_height = ((window.origin.y + window.size.height)
                    .min(screen.origin.y + screen.size.height)
                    - window.origin.y.max(screen.origin.y))
                .max(0.0);
                let dx = (screen.origin.x - center_x)
                    .max(0.0)
                    .max(center_x - (screen.origin.x + screen.size.width));
                let dy = (screen.origin.y - center_y)
                    .max(0.0)
                    .max(center_y - (screen.origin.y + screen.size.height));
                (overlap_width * overlap_height, -(dx * dx + dy * dy))
            };
            let left = score(left);
            let right = score(right);
            left.0
                .total_cmp(&right.0)
                .then_with(|| left.1.total_cmp(&right.1))
        })
        .map(|(_, visible)| visible)
}

#[cfg(test)]
mod tests {
    use super::{appkit_to_accessibility, choose_visible_bounds};
    use objc2_core_foundation::{CGPoint, CGRect, CGSize};

    fn rect(x: f64, y: f64, width: f64, height: f64) -> CGRect {
        CGRect::new(CGPoint::new(x, y), CGSize::new(width, height))
    }

    #[test]
    fn converts_insets_on_a_display_above_the_primary() {
        let visible = rect(200.0, 900.0, 1400.0, 970.0);
        let result = appkit_to_accessibility(visible, 900.0);
        assert_eq!(result, rect(200.0, -970.0, 1400.0, 970.0));
    }

    #[test]
    fn selects_visible_bounds_of_display_with_largest_overlap() {
        let primary = (
            rect(0.0, 0.0, 1440.0, 900.0),
            rect(0.0, 25.0, 1440.0, 825.0),
        );
        let external = (
            rect(-1920.0, -200.0, 1920.0, 1080.0),
            rect(-1920.0, -175.0, 1920.0, 1055.0),
        );
        let window = rect(-1500.0, 100.0, 800.0, 500.0);
        assert_eq!(
            choose_visible_bounds(window, [primary, external]),
            Some(external.1)
        );
    }

    #[test]
    fn selects_nearest_display_when_window_is_offscreen() {
        let primary = (
            rect(0.0, 0.0, 1440.0, 900.0),
            rect(0.0, 25.0, 1440.0, 875.0),
        );
        let external = (
            rect(1440.0, 0.0, 1920.0, 1080.0),
            rect(1440.0, 25.0, 1920.0, 1055.0),
        );
        assert_eq!(
            choose_visible_bounds(rect(3500.0, 100.0, 300.0, 300.0), [primary, external]),
            Some(external.1)
        );
    }
}
