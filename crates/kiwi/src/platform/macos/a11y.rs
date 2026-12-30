use objc2_application_services::AXIsProcessTrusted;
use objc2_application_services::{AXError, AXUIElement};
use objc2_core_foundation::{CFRetained, CFString, CFType};
use std::ptr::NonNull;

pub fn is_process_trusted() -> bool {
    // The generated binding mirrors Apple's AXIsProcessTrusted API.
    unsafe { AXIsProcessTrusted() }
}

pub(super) fn copy_attribute_value(
    element: &AXUIElement,
    attribute: &CFString,
) -> Option<CFRetained<CFType>> {
    let mut value: *const CFType = std::ptr::null();
    let result = unsafe { element.copy_attribute_value(attribute, NonNull::from(&mut value)) };
    if result != AXError::Success {
        return None;
    }

    // AXUIElementCopyAttributeValue follows the Create rule for its out value.
    NonNull::new(value.cast_mut()).map(|value| unsafe { CFRetained::from_raw(value) })
}

pub(super) fn ax_get_string(element: &AXUIElement, attribute: &CFString) -> Option<String> {
    copy_attribute_value(element, attribute)?
        .downcast::<CFString>()
        .ok()
        .map(|value| value.to_string())
}
