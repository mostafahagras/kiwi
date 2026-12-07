use super::focused::get_focused_window_ref;
use objc2_application_services::{AXError, AXValue, AXValueType};
use objc2_core_foundation::{CFRetained, CFString, CFType, CGPoint, CGSize};
use std::ptr::NonNull;

pub(crate) fn set_position(
    window_ref: &super::focused::FocusedWindowRef,
    position: CGPoint,
) -> bool {
    let value = unsafe {
        AXValue::new(
            AXValueType::CGPoint,
            NonNull::from(&position).cast::<std::ffi::c_void>(),
        )
    };
    let Some(value) = value else {
        return false;
    };

    let attribute = CFString::from_static_str("AXPosition");
    let value: &CFType = value.as_ref();
    unsafe {
        window_ref
            .as_ax_element()
            .set_attribute_value(&attribute, value)
            == AXError::Success
    }
}

pub(crate) fn set_size(window_ref: &super::focused::FocusedWindowRef, size: CGSize) -> bool {
    let value = unsafe {
        AXValue::new(
            AXValueType::CGSize,
            NonNull::from(&size).cast::<std::ffi::c_void>(),
        )
    };
    let Some(value) = value else {
        return false;
    };

    let attribute = CFString::from_static_str("AXSize");
    let value: &CFType = value.as_ref();
    unsafe {
        window_ref
            .as_ax_element()
            .set_attribute_value(&attribute, value)
            == AXError::Success
    }
}

pub fn move_focused_window(x: f64, y: f64) -> bool {
    let Some(window_ref) = get_focused_window_ref() else {
        return false;
    };
    set_position(&window_ref, CGPoint::new(x, y))
}

pub fn resize_focused_window(width: f64, height: f64) -> bool {
    let Some(window_ref) = get_focused_window_ref() else {
        return false;
    };
    set_size(&window_ref, CGSize::new(width, height))
}

pub fn set_focused_window_bounds(x: f64, y: f64, width: f64, height: f64) -> bool {
    move_focused_window(x, y) && resize_focused_window(width.max(0.0), height.max(0.0))
}

pub fn toggle_native_fullscreen() -> bool {
    let Some(window_ref) = get_focused_window_ref() else {
        return false;
    };

    let attribute = CFString::from_static_str("AXFullScreen");
    let mut raw_value: *const CFType = std::ptr::null();
    let result = unsafe {
        window_ref
            .as_ax_element()
            .copy_attribute_value(&attribute, NonNull::from(&mut raw_value))
    };
    let current_state = if result == AXError::Success {
        NonNull::new(raw_value.cast_mut())
            .map(|value| unsafe { CFRetained::from_raw(value) })
            .and_then(|value| value.downcast::<objc2_core_foundation::CFBoolean>().ok())
            .map(|value| value.value())
            .unwrap_or(false)
    } else {
        false
    };

    let new_state = !current_state;
    let value = objc2_core_foundation::CFBoolean::new(new_state);
    let value: &CFType = value.as_ref();
    unsafe {
        window_ref
            .as_ax_element()
            .set_attribute_value(&attribute, value)
            == AXError::Success
    }
}
