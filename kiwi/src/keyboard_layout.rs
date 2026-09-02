use crate::ffi::{TISCreateInputSourceList, TISGetInputSourceProperty, kTISPropertyInputSourceID};
use kiwi_parser::{LayoutResolver, resolve_layout_from_available, suggest_layout_from_available};
use objc2_core_foundation::{CFArray, CFRetained, CFString, CFType};

pub struct SystemLayoutResolver;

impl LayoutResolver for SystemLayoutResolver {
    fn resolve(&self, input: &str) -> Option<String> {
        resolve_layout_from_available(input, &available_layouts())
    }

    fn suggest(&self, input: &str) -> Option<String> {
        suggest_layout_from_available(input, &available_layouts())
    }
}

fn input_source_id_key() -> &'static CFString {
    // This static is provided by Carbon and is borrowed for the process
    // lifetime; it must not be retained or released by the caller.
    unsafe { kTISPropertyInputSourceID }
}

fn source_list() -> Option<CFRetained<CFArray<CFType>>> {
    let list = unsafe { TISCreateInputSourceList(None, false) }?;
    // TISCreateInputSourceList follows the Create rule. The list elements are
    // opaque CF objects, so specialize the generic array only after taking
    // ownership of the +1 result.
    let list: CFRetained<CFArray> = unsafe { CFRetained::from_raw(list) };
    Some(unsafe { CFRetained::cast_unchecked(list) })
}

fn available_layouts() -> Vec<String> {
    let Some(sources) = source_list() else {
        return Vec::new();
    };

    sources
        .iter()
        .filter_map(|source| {
            let id = unsafe { TISGetInputSourceProperty(&source, input_source_id_key()) }?;
            // TISGetInputSourceProperty returns a borrowed CFTypeRef owned by
            // the source; downcast the reference without creating ownership.
            let id = unsafe { id.as_ref() }.downcast_ref::<CFString>()?;
            Some(id.to_string())
        })
        .collect()
}
