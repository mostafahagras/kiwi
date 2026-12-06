use core::ffi::c_void;
use objc2::rc::autoreleasepool;
use objc2_core_foundation::{CFMachPort, CFRetained};
use objc2_core_graphics::{CGEvent, CGEventTapLocation, CGEventTapOptions, CGEventTapPlacement};
use std::ptr::{self, NonNull};

pub use objc2_core_graphics::{CGEventTapProxy, CGEventType};

/// CoreGraphics omits this legacy event value from the generated enum even
/// though the event tap API still accepts it on macOS.
pub(crate) const SYSTEM_DEFINED_EVENT_TYPE: CGEventType = CGEventType(14);

/// The event tap callback can keep, drop, or replace the current event.
#[allow(dead_code)]
pub enum CallbackResult {
    Keep,
    Drop,
    Replace(CFRetained<CGEvent>),
}

type CGEventTapCallbackFn<'tap_life> =
    Box<dyn Fn(CGEventTapProxy, CGEventType, &CGEvent) -> CallbackResult + 'tap_life>;

unsafe extern "C-unwind" fn cg_event_tap_callback_internal(
    proxy: CGEventTapProxy,
    event_type: CGEventType,
    event: NonNull<CGEvent>,
    user_info: *mut c_void,
) -> *mut CGEvent {
    // CoreGraphics borrows the event for the callback; no retain or release
    // is performed for this reference.
    let event_ref = unsafe { event.as_ref() };
    let callback = unsafe { &*user_info.cast::<CGEventTapCallbackFn>() };

    let Some(event_type) = event_type_from_raw(event_type.0) else {
        return event.as_ptr();
    };

    // Event taps may run on a long-lived thread whose outer pool is never
    // drained. Bound temporary AppKit objects to this callback invocation.
    autoreleasepool(|_| match callback(proxy, event_type, event_ref) {
        CallbackResult::Keep => event.as_ptr(),
        CallbackResult::Drop => ptr::null_mut(),
        // The callback contract transfers the replacement event pointer to
        // CoreGraphics, so intentionally consume its +1 retain here.
        CallbackResult::Replace(new_event) => CFRetained::into_raw(new_event).as_ptr(),
    })
}

fn event_type_from_raw(raw: u32) -> Option<CGEventType> {
    match raw {
        0 => Some(CGEventType::Null),
        1 => Some(CGEventType::LeftMouseDown),
        2 => Some(CGEventType::LeftMouseUp),
        3 => Some(CGEventType::RightMouseDown),
        4 => Some(CGEventType::RightMouseUp),
        5 => Some(CGEventType::MouseMoved),
        6 => Some(CGEventType::LeftMouseDragged),
        7 => Some(CGEventType::RightMouseDragged),
        10 => Some(CGEventType::KeyDown),
        11 => Some(CGEventType::KeyUp),
        12 => Some(CGEventType::FlagsChanged),
        14 => Some(SYSTEM_DEFINED_EVENT_TYPE),
        25 => Some(CGEventType::OtherMouseDown),
        26 => Some(CGEventType::OtherMouseUp),
        27 => Some(CGEventType::OtherMouseDragged),
        _ => None,
    }
}

#[must_use = "CGEventTap is disabled when dropped"]
pub struct CGEventTap<'tap_life> {
    mach_port: CFRetained<CFMachPort>,
    _callback: Box<CGEventTapCallbackFn<'tap_life>>,
}

impl CGEventTap<'static> {
    pub fn new<F: Fn(CGEventTapProxy, CGEventType, &CGEvent) -> CallbackResult + Send + 'static>(
        tap: CGEventTapLocation,
        place: CGEventTapPlacement,
        options: CGEventTapOptions,
        events_of_interest: Vec<CGEventType>,
        callback: F,
    ) -> Result<Self, ()> {
        // SAFETY: callback is 'static so even if this object is forgotten it
        // will remain valid to call. F is safe to send across threads.
        unsafe { Self::new_unchecked(tap, place, options, events_of_interest, callback) }
    }
}

impl<'tap_life> CGEventTap<'tap_life> {
    /// Caller is responsible for ensuring that this object is dropped before
    /// `'tap_life` expires. Either state captured by `callback` must be safe to
    /// send across threads, or the tap must only be installed on the current
    /// thread's run loop.
    pub unsafe fn new_unchecked(
        tap: CGEventTapLocation,
        place: CGEventTapPlacement,
        options: CGEventTapOptions,
        events_of_interest: Vec<CGEventType>,
        callback: impl Fn(CGEventTapProxy, CGEventType, &CGEvent) -> CallbackResult + 'tap_life,
    ) -> Result<Self, ()> {
        let event_mask = events_of_interest.iter().fold(0, |mask, event_type| {
            let raw = event_type.0;
            if raw < 64 {
                mask | (1_u64 << raw)
            } else {
                mask
            }
        });

        let callback: CGEventTapCallbackFn<'tap_life> = Box::new(callback);
        let callback_ptr: *mut CGEventTapCallbackFn<'tap_life> = Box::into_raw(Box::new(callback));

        // The generated binding owns the +1 CFMachPort result as a
        // CFRetained, and accepts the generated callback ABI directly.
        let event_tap = unsafe {
            CGEvent::tap_create(
                tap,
                place,
                options,
                event_mask,
                Some(cg_event_tap_callback_internal),
                callback_ptr.cast(),
            )
        };

        match event_tap {
            Some(mach_port) => Ok(Self {
                mach_port,
                // SAFETY: callback_ptr was created by Box::into_raw above and
                // remains owned by this tap until it is dropped.
                _callback: unsafe { Box::from_raw(callback_ptr) },
            }),
            None => {
                // SAFETY: callback_ptr was not handed to a live event tap.
                drop(unsafe { Box::from_raw(callback_ptr) });
                Err(())
            }
        }
    }

    pub fn mach_port(&self) -> &CFMachPort {
        &self.mach_port
    }

    pub fn enable(&self) {
        CGEvent::tap_enable(&self.mach_port, true);
    }
}

impl Drop for CGEventTap<'_> {
    fn drop(&mut self) {
        self.mach_port.invalidate();
    }
}

#[cfg(test)]
mod tests {
    use super::{
        CGEventTapCallbackFn, CGEventType, CallbackResult, cg_event_tap_callback_internal,
    };
    use objc2::rc::{Retained, Weak, autoreleasepool};
    use objc2::runtime::NSObject;
    use objc2_core_graphics::CGEvent;
    use std::cell::RefCell;
    use std::ptr::{self, NonNull};

    #[test]
    fn callback_releases_autoreleased_objects_before_returning() {
        autoreleasepool(|_| {
            let released = RefCell::new(None);
            let mut callback: CGEventTapCallbackFn<'_> = Box::new(|_, _, _| {
                let object = NSObject::new();
                *released.borrow_mut() = Some(Weak::from_retained(&object));
                let _ = Retained::autorelease_ptr(object);
                CallbackResult::Keep
            });
            let event = CGEvent::new(None).expect("create a test event");
            let event_ptr = NonNull::from(event.as_ref());
            // SAFETY: the event and callback remain alive throughout the synchronous call.
            let result = unsafe {
                cg_event_tap_callback_internal(
                    ptr::null_mut(),
                    CGEventType::KeyDown,
                    event_ptr,
                    (&mut callback as *mut CGEventTapCallbackFn<'_>).cast(),
                )
            };
            assert_eq!(result, event_ptr.as_ptr());
            assert!(
                released
                    .borrow()
                    .as_ref()
                    .expect("callback ran")
                    .load()
                    .is_none(),
                "each callback must drain its own autorelease pool"
            );
        });
    }
}
