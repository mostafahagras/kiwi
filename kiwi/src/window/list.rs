use objc2_core_foundation::{CFDictionary, CFNumber, CFString, CFType, CGRect};
use objc2_core_graphics::{
    CGRectMakeWithDictionaryRepresentation, CGWindowID, CGWindowListCopyWindowInfo,
    CGWindowListOption,
};

#[allow(dead_code)]
#[derive(Debug, Clone)]
pub struct WindowInfo {
    pub id: CGWindowID,
    pub pid: i32,
    pub app_name: String,
    pub title: String,
    pub frame: CGRect,
    pub layer: i32,
    pub level: i32,
}

fn k_cg_window_level() -> objc2_core_foundation::CFRetained<CFString> {
    CFString::from_static_str("kCGWindowLevel")
}

pub fn dict_to_window_info(dict: &CFDictionary<CFString, CFType>) -> Option<WindowInfo> {
    let id = dict
        .get(unsafe { objc2_core_graphics::kCGWindowNumber })
        .and_then(|value| cfnumber_to_u32(&value))?;

    let pid = dict
        .get(unsafe { objc2_core_graphics::kCGWindowOwnerPID })
        .and_then(|value| cfnumber_to_i32(&value))
        .unwrap_or(0);

    let app_name = dict
        .get(unsafe { objc2_core_graphics::kCGWindowOwnerName })
        .and_then(|value| cfstring_to_string(&value))
        .unwrap_or_else(|| "Unknown".into());

    let title = dict
        .get(unsafe { objc2_core_graphics::kCGWindowName })
        .and_then(|value| cfstring_to_string(&value))
        .unwrap_or_default();

    let layer = dict
        .get(unsafe { objc2_core_graphics::kCGWindowLayer })
        .and_then(|value| cfnumber_to_i32(&value))
        .unwrap_or(0);

    let level = dict
        .get(&k_cg_window_level())
        .and_then(|value| cfnumber_to_i32(&value))
        .unwrap_or(0);

    let frame = dict
        .get(unsafe { objc2_core_graphics::kCGWindowBounds })
        .and_then(|value| cf_dictionary_to_rect(&value))
        .unwrap_or_default();

    Some(WindowInfo {
        id,
        pid,
        app_name,
        title,
        frame,
        layer,
        level,
    })
}

pub fn current_window_ids() -> Vec<CGWindowID> {
    let options =
        CGWindowListOption::OptionOnScreenOnly | CGWindowListOption::ExcludeDesktopElements;
    let Some(array) = CGWindowListCopyWindowInfo(options, 0) else {
        return Vec::new();
    };

    // The window-list result is an array of dictionaries. Core Graphics
    // returns an untyped CFArray, so this cast records that documented shape.
    let array = unsafe {
        objc2_core_foundation::CFRetained::cast_unchecked::<
            objc2_core_foundation::CFArray<CFDictionary<CFString, CFType>>,
        >(array)
    };

    array
        .iter()
        .filter_map(|dict| {
            dict.get(unsafe { objc2_core_graphics::kCGWindowNumber })
                .and_then(|value| cfnumber_to_u32(&value))
        })
        .collect()
}

pub fn cfnumber_to_i32(cf: &CFType) -> Option<i32> {
    cf.downcast_ref::<CFNumber>()?.as_i32()
}

pub fn cfnumber_to_u32(cf: &CFType) -> Option<u32> {
    cfnumber_to_i32(cf).map(|value| value as u32)
}

pub fn cfstring_to_string(cf: &CFType) -> Option<String> {
    cf.downcast_ref::<CFString>().map(CFString::to_string)
}

pub fn cf_dictionary_to_rect(cf: &CFType) -> Option<CGRect> {
    let dictionary = cf.downcast_ref::<CFDictionary>()?;
    let mut rect = CGRect::default();
    let valid = unsafe { CGRectMakeWithDictionaryRepresentation(Some(dictionary), &mut rect) };
    valid.then_some(rect)
}
