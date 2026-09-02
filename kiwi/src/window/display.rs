use objc2_core_foundation::CGRect;
use objc2_core_graphics::{CGDisplayBounds, CGMainDisplayID};

pub fn get_main_display_bounds() -> CGRect {
    CGDisplayBounds(CGMainDisplayID())
}
