use super::{Capture, Method, Outcome};
use crate::a11y::{ax_get_string, copy_attribute_value};
use objc2_application_services::{AXError, AXUIElement, AXValue, AXValueType};
use objc2_core_foundation::{CFRange, CFRetained, CFString, CFType};
use std::ptr::NonNull;

fn range_text(element: &AXUIElement, range: &AXValue) -> Option<String> {
    let mut raw: *const CFType = std::ptr::null();
    // AXStringForRange takes an AXValue containing a CFRange and returns a +1 CFString.
    let status = unsafe {
        element.copy_parameterized_attribute_value(
            &CFString::from_static_str("AXStringForRange"),
            range,
            NonNull::from(&mut raw),
        )
    };
    if status != AXError::Success {
        return None;
    }
    let ptr = NonNull::new(raw.cast_mut())?;
    unsafe { CFRetained::from_raw(ptr) }
        .downcast::<CFString>()
        .ok()
        .map(|s| s.to_string())
}

pub(super) fn read(app: &AXUIElement) -> Capture {
    // Secure Event Input may also be enabled by terminal applications.
    if unsafe { crate::ffi::IsSecureEventInputEnabled() } != 0 {
        return Ok(Outcome::Protected);
    }
    let Some(element) = copy_attribute_value(app, &CFString::from_static_str("AXFocusedUIElement"))
        .and_then(|e| e.downcast::<AXUIElement>().ok())
    else {
        return Ok(Outcome::Unsupported);
    };
    unsafe {
        element.set_messaging_timeout(0.25);
    }
    let string = |name| ax_get_string(&element, &CFString::from_static_str(name));
    if string("AXSubrole").as_deref() == Some("AXSecureTextField") {
        return Ok(Outcome::Protected);
    }
    let direct = string("AXSelectedText");
    let has_text_attribute = direct.is_some();
    if let Some(text) = direct.filter(|s| !s.is_empty()) {
        return Ok(Outcome::Selected {
            text,
            method: Method::Accessibility,
        });
    }
    if let Some(value) =
        copy_attribute_value(&element, &CFString::from_static_str("AXSelectedTextRange"))
            .and_then(|v| v.downcast::<AXValue>().ok())
    {
        let mut range = CFRange {
            location: 0,
            length: 0,
        };
        // The output buffer matches the requested AXValue type.
        if unsafe { value.value(AXValueType::CFRange, NonNull::from(&mut range).cast()) }
            && range.location >= 0
        {
            if range.length == 0 {
                return Ok(Outcome::Empty);
            }
            if let Some(text) = range_text(&element, &value).filter(|s| !s.is_empty()) {
                return Ok(Outcome::Selected {
                    text,
                    method: Method::Range,
                });
            }
            return Ok(Outcome::Unsupported);
        }
    }
    Ok(if has_text_attribute {
        Outcome::Empty
    } else {
        Outcome::Unsupported
    })
}
