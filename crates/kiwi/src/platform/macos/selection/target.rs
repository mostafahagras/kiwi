use crate::{
    a11y::{ax_get_string, copy_attribute_value},
    ffi::_AXUIElementGetWindow,
    window::list::dict_to_window_info,
};
use objc2_app_kit::NSWorkspace;
use objc2_application_services::{AXError, AXUIElement};
use objc2_core_foundation::{CFArray, CFBoolean, CFDictionary, CFRetained, CFString, CFType};
use objc2_core_graphics::{CGWindowListCopyWindowInfo, CGWindowListOption};

#[derive(Clone, Copy, PartialEq)]
pub(super) struct Target {
    pub pid: i32,
    pub panel: Option<u32>,
}

impl Target {
    pub fn resolve() -> Result<Self, &'static str> {
        let pid = NSWorkspace::sharedWorkspace()
            .frontmostApplication()
            .ok_or("no frontmost app")?
            .processIdentifier();
        let options =
            CGWindowListOption::OptionOnScreenOnly | CGWindowListOption::ExcludeDesktopElements;
        if let Some(windows) = CGWindowListCopyWindowInfo(options, 0) {
            // Core Graphics returns a front-to-back array of window dictionaries.
            let windows: CFRetained<CFArray<CFDictionary<CFString, CFType>>> =
                unsafe { CFRetained::cast_unchecked(windows) };
            let ordered = windows
                .iter()
                .filter_map(|d| dict_to_window_info(&d))
                .map(|w| (w.pid, w.id, w.layer, w.app_name == "Window Server"));
            return Ok(Self::choose(pid, ordered, focused_panel));
        }
        Ok(Self { pid, panel: None })
    }

    fn choose(
        pid: i32,
        windows: impl Iterator<Item = (i32, u32, i32, bool)>,
        focused: impl Fn(i32, u32) -> bool,
    ) -> Self {
        for (owner, id, layer, system) in windows {
            if layer <= 0 {
                break;
            }
            if !system && owner > 0 && owner != pid && focused(owner, id) {
                return Self {
                    pid: owner,
                    panel: Some(id),
                };
            }
        }
        Self { pid, panel: None }
    }

    pub fn check(self) -> Result<(), &'static str> {
        if Self::resolve()? == self {
            Ok(())
        } else {
            Err("selection target changed")
        }
    }
}

// Background apps can retain a focused field. Require its exact window to be
// visible above the normal windows before overriding the active application.
fn focused_panel(pid: i32, id: u32) -> bool {
    let app = unsafe { AXUIElement::new_application(pid) };
    unsafe {
        app.set_messaging_timeout(0.05);
    }
    let Some(field) = copy_attribute_value(&app, &CFString::from_static_str("AXFocusedUIElement"))
        .and_then(|v| v.downcast::<AXUIElement>().ok())
    else {
        return false;
    };
    unsafe {
        field.set_messaging_timeout(0.05);
    }
    if !matches!(
        ax_get_string(&field, &CFString::from_static_str("AXRole")).as_deref(),
        Some("AXTextField" | "AXTextArea" | "AXComboBox" | "AXSearchField")
    ) || !copy_attribute_value(&field, &CFString::from_static_str("AXFocused"))
        .and_then(|v| v.downcast::<CFBoolean>().ok())
        .is_some_and(|b| b.value())
    {
        return false;
    }
    let Some(window) = copy_attribute_value(&field, &CFString::from_static_str("AXWindow"))
        .and_then(|v| v.downcast::<AXUIElement>().ok())
    else {
        return false;
    };
    let mut actual = 0;
    unsafe { _AXUIElementGetWindow(&window, &mut actual) == AXError::Success && actual == id }
}

#[cfg(test)]
mod tests {
    use super::Target;

    #[test]
    fn launcher_precedes_underlying_app_only_while_visible_and_focused() {
        let windows = [(2, 10, 9, false), (1, 20, 0, false), (3, 30, 0, false)];
        let launcher = Target::choose(1, windows.into_iter(), |_, id| id == 10);
        assert_eq!((launcher.pid, launcher.panel), (2, Some(10)));
        let normal = Target::choose(1, windows.into_iter(), |_, id| id == 30);
        assert_eq!((normal.pid, normal.panel), (1, None));
        assert!(launcher != normal);
    }
}
