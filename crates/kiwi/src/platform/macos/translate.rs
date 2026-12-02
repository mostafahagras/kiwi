use crate::ffi::{
    LMGetKbdType, TISCopyCurrentKeyboardLayoutInputSource, TISCreateInputSourceList,
    TISGetInputSourceProperty, UCKeyTranslate, UCKeyboardLayout, kTISPropertyInputSourceID,
};
use objc2_core_foundation::{CFArray, CFData, CFRetained, CFString, CFType};
use objc2_core_graphics::CGKeyCode;
use std::cell::RefCell;
use std::ffi::c_uint;

const K_UC_KEY_ACTION_DOWN: c_uint = 0;
const K_UC_KEY_TRANSLATE_NO_DEAD_KEYS_BIT: u32 = 1 << 0;

thread_local! {
    // Thread-local cache keeps layout ownership local to the runloop thread.
    static CONFIGURED_LAYOUT: RefCell<Option<LayoutHandle>> = const { RefCell::new(None) };
}

/// Owns a TIS input source (+1 retain) so the layout data pointer stays valid.
struct LayoutHandle {
    input_source: CFRetained<CFType>,
}

impl LayoutHandle {
    fn from_current_layout() -> Option<Self> {
        let input_source = unsafe { TISCopyCurrentKeyboardLayoutInputSource() }?;
        Some(Self {
            // TISCopyCurrentKeyboardLayoutInputSource follows the Copy rule.
            input_source: unsafe { CFRetained::from_raw(input_source) },
        })
    }

    fn from_layout_id(layout_id: &str) -> Option<Self> {
        let list = unsafe { TISCreateInputSourceList(None, false) }?;
        // TISCreateInputSourceList follows the Create rule. Its elements are
        // opaque CF objects, so specialize the generic array after ownership
        // of the +1 result has been established.
        let list: CFRetained<CFArray> = unsafe { CFRetained::from_raw(list) };
        let list: CFRetained<CFArray<CFType>> = unsafe { CFRetained::cast_unchecked(list) };
        let requested_layout_id = CFString::from_str(layout_id);

        let selected = list.iter().find(|source| {
            let Some(id_ptr) =
                (unsafe { TISGetInputSourceProperty(source, input_source_id_key()) })
            else {
                return false;
            };
            // The property is borrowed from `source`; no retain is needed for
            // this comparison while the source list remains alive.
            let id = unsafe { id_ptr.as_ref() };
            let Some(id) = id.downcast_ref::<CFString>() else {
                return false;
            };
            id == requested_layout_id.as_ref()
        });

        selected.map(|input_source| Self { input_source })
    }

    fn translate_keycode(&self, keycode: CGKeyCode) -> Option<char> {
        let layout_data_property = CFString::from_static_str("TISPropertyUnicodeKeyLayoutData");
        let layout_data_ref = unsafe {
            // The property pointer is borrowed from input_source and remains
            // valid while the owning LayoutHandle is alive.
            TISGetInputSourceProperty(&self.input_source, &layout_data_property)
        }?;
        let layout_data = unsafe { layout_data_ref.as_ref() }.downcast_ref::<CFData>()?;
        let layout_ptr = layout_data.byte_ptr() as *const UCKeyboardLayout;
        if layout_ptr.is_null() {
            return None;
        }

        // SAFETY: `layout_ptr` points into the retained TIS source's immutable
        // Unicode layout data, and all output buffers are valid for the call.
        unsafe { translate_keycode_with_layout(keycode, layout_ptr) }
    }
}

fn input_source_id_key() -> &'static CFString {
    // Carbon owns this process-lifetime static; callers only borrow it.
    unsafe { kTISPropertyInputSourceID }
}

pub fn set_layout(layout_id: &str) {
    CONFIGURED_LAYOUT.with(|slot| {
        *slot.borrow_mut() = LayoutHandle::from_layout_id(layout_id);
    });
}

pub fn keycode_to_base_char(keycode: CGKeyCode) -> Option<char> {
    CONFIGURED_LAYOUT.with(|slot| {
        let mut guard = slot.borrow_mut();
        if guard.is_none() {
            *guard = LayoutHandle::from_current_layout();
        }

        guard.as_ref().and_then(|h| h.translate_keycode(keycode))
    })
}

unsafe fn translate_keycode_with_layout(
    keycode: CGKeyCode,
    layout_ptr: *const UCKeyboardLayout,
) -> Option<char> {
    let mut dead_key_state: u32 = 0;
    let mut length: c_uint = 0;
    let mut buffer: [u16; 4] = [0; 4];

    let status = unsafe {
        UCKeyTranslate(
            layout_ptr,
            keycode,
            K_UC_KEY_ACTION_DOWN,
            0,
            LMGetKbdType(),
            K_UC_KEY_TRANSLATE_NO_DEAD_KEYS_BIT,
            &mut dead_key_state,
            buffer.len() as c_uint,
            &mut length,
            buffer.as_mut_ptr(),
        )
    };

    if status != 0 || length == 0 {
        return None;
    }

    String::from_utf16(&buffer[..length as usize])
        .ok()
        .and_then(|s| s.chars().next())
}
