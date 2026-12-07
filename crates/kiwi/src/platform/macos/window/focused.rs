use super::list::dict_to_window_info;
use crate::event_tap::CallbackResult;
use crate::ffi::_AXUIElementGetWindow;
use crate::{
    event_tap::{CGEventTap, CGEventType},
    input::USER_DATA,
};
use objc2::rc::{Retained, autoreleasepool};
use objc2::runtime::{AnyClass, AnyObject, ClassBuilder, NSObject, Sel};
use objc2::{ClassType, class, msg_send, sel};
use objc2_app_kit::{NSRunningApplication, NSWorkspace};
use objc2_application_services::{AXError, AXUIElement};
use objc2_core_foundation::{
    CFArray, CFDictionary, CFMachPort, CFRetained, CFRunLoop, CFString, CFType,
    kCFRunLoopCommonModes,
};
use objc2_core_graphics::{
    CGEvent, CGEventField, CGEventTapLocation, CGEventTapOptions, CGEventTapPlacement, CGWindowID,
    CGWindowListCopyWindowInfo, CGWindowListOption,
};
use objc2_foundation::ns_string;
use std::ptr::NonNull;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock, Mutex, OnceLock, RwLock};
use std::thread;
use std::time::{Duration, Instant};
use tracing::warn;

pub struct FocusedWindowRef {
    inner: CFRetained<AXUIElement>,
}

impl FocusedWindowRef {
    pub(crate) fn as_ax_element(&self) -> &AXUIElement {
        &self.inner
    }
}

#[derive(Clone, Debug)]
struct FocusedAppInfo {
    pid: i32,
    name: String,
}

impl FocusedAppInfo {
    fn unknown() -> Self {
        Self {
            pid: 0,
            name: String::from("Unknown"),
        }
    }
}

pub fn get_focused_window() -> Option<super::list::WindowInfo> {
    let window_ref = get_focused_window_ref()?;

    let mut wid: CGWindowID = 0;
    let ax_err = unsafe { _AXUIElementGetWindow(window_ref.as_ax_element(), &mut wid) };
    if ax_err != AXError::Success || wid == 0 {
        return None;
    }

    let options =
        CGWindowListOption::OptionIncludingWindow | CGWindowListOption::ExcludeDesktopElements;
    let array = CGWindowListCopyWindowInfo(options, wid)?;
    // Core Graphics returns an array of window dictionaries; specialize its
    // untyped CFArray only after taking ownership of the +1 result.
    let array: CFRetained<CFArray<CFDictionary<CFString, CFType>>> =
        unsafe { CFRetained::cast_unchecked(array) };

    for dict in array.iter() {
        if let Some(win) = dict_to_window_info(&dict)
            && win.id == wid
        {
            return Some(win);
        }
    }

    None
}

pub fn get_focused_window_ref() -> Option<FocusedWindowRef> {
    let pid = get_frontmost_app_pid()?;

    let app_ref = unsafe { AXUIElement::new_application(pid) };

    let attribute = CFString::from_static_str("AXFocusedWindow");
    let mut value: *const CFType = std::ptr::null();
    let result = unsafe { app_ref.copy_attribute_value(&attribute, NonNull::from(&mut value)) };
    if result != AXError::Success {
        return None;
    }

    let value =
        NonNull::new(value.cast_mut()).map(|value| unsafe { CFRetained::from_raw(value) })?;
    let inner = value.downcast::<AXUIElement>().ok()?;
    Some(FocusedWindowRef { inner })
}

fn get_frontmost_app_pid() -> Option<i32> {
    NSWorkspace::sharedWorkspace()
        .frontmostApplication()
        .map(|app| app.processIdentifier())
}

static FOCUSED_APP: LazyLock<Arc<RwLock<FocusedAppInfo>>> =
    LazyLock::new(|| Arc::new(RwLock::new(FocusedAppInfo::unknown())));
static FOCUS_OBSERVER: OnceLock<usize> = OnceLock::new();
static ANNOTATED_SESSION_FOCUS_TAP_STARTED: OnceLock<()> = OnceLock::new();

pub fn get_focused_app() -> String {
    FOCUSED_APP.read().unwrap().name.clone()
}

fn update_focused_app_from_pid(pid: i32) {
    if pid <= 0 {
        return;
    }

    if FOCUSED_APP
        .read()
        .map(|state| state.pid == pid)
        .unwrap_or(false)
    {
        return;
    }

    let Some(app) = NSRunningApplication::runningApplicationWithProcessIdentifier(pid) else {
        return;
    };
    let name = app
        .localizedName()
        .map(|name| name.to_string())
        .unwrap_or_else(|| "Unknown".to_string());

    let mut lock = FOCUSED_APP.write().unwrap();
    if lock.pid != pid {
        tracing::debug!("[Focus Change] {} (pid {})", name, pid);
    }

    *lock = FocusedAppInfo { pid, name };
}

fn update_focused_app(app: *mut AnyObject) {
    if app.is_null() {
        return;
    }

    unsafe {
        let pid: i32 = msg_send![app, processIdentifier];
        update_focused_app_from_pid(pid);
    }
}

fn start_annotated_session_focus_tap() {
    if ANNOTATED_SESSION_FOCUS_TAP_STARTED.set(()).is_err() {
        return;
    }

    thread::spawn(|| {
        autoreleasepool(|_| {
            let tap = match CGEventTap::new(
                CGEventTapLocation::AnnotatedSessionEventTap,
                CGEventTapPlacement::HeadInsertEventTap,
                CGEventTapOptions::ListenOnly,
                vec![
                    CGEventType::KeyDown,
                    CGEventType::FlagsChanged,
                    CGEventType::LeftMouseDown,
                    CGEventType::RightMouseDown,
                    CGEventType::OtherMouseDown,
                ],
                move |_proxy, _event_type, event| {
                    let user_data = CGEvent::integer_value_field(
                        Some(event),
                        CGEventField::EventSourceUserData,
                    );
                    if user_data == USER_DATA {
                        return CallbackResult::Keep;
                    }

                    let pid = CGEvent::integer_value_field(
                        Some(event),
                        CGEventField::EventTargetUnixProcessID,
                    ) as i32;
                    update_focused_app_from_pid(pid);
                    CallbackResult::Keep
                },
            ) {
                Ok(tap) => tap,
                Err(_) => {
                    warn!("Failed to create annotated session focus tap");
                    return;
                }
            };

            let Some(source) = CFMachPort::new_run_loop_source(None, Some(tap.mach_port()), 0)
            else {
                warn!("Failed to create annotated session tap runloop source");
                return;
            };

            let Some(runloop) = CFRunLoop::current() else {
                warn!("Failed to get current runloop for annotated session tap");
                return;
            };
            runloop.add_source(Some(&source), unsafe { kCFRunLoopCommonModes });
            tap.enable();
            CFRunLoop::run();
        });
    });
}

fn update_focused_app_from_frontmost_application() {
    if let Some(app) = NSWorkspace::sharedWorkspace().frontmostApplication() {
        update_focused_app_from_pid(app.processIdentifier());
    }
}

extern "C" fn handle_notification(_this: *mut AnyObject, _sel: Sel, notification: *mut AnyObject) {
    autoreleasepool(|_| unsafe {
        let user_info: *mut AnyObject = msg_send![notification, userInfo];
        if user_info.is_null() {
            return;
        }

        let app: *mut AnyObject =
            msg_send![user_info, objectForKey: ns_string!("NSWorkspaceApplicationKey")];
        update_focused_app(app);
    });
}

fn focus_observer_class() -> &'static AnyClass {
    static FOCUS_OBSERVER_CLASS: OnceLock<&'static AnyClass> = OnceLock::new();

    FOCUS_OBSERVER_CLASS.get_or_init(|| unsafe {
        if let Some(mut builder) = ClassBuilder::new(c"FocusObserver", NSObject::class()) {
            builder.add_method(
                sel!(handleNotification:),
                handle_notification as extern "C" fn(*mut AnyObject, Sel, *mut AnyObject),
            );
            builder.register()
        } else {
            AnyClass::get(c"FocusObserver").expect("FocusObserver class should already exist")
        }
    })
}

pub fn init_focus_observer() {
    if FOCUS_OBSERVER.get().is_some() {
        return;
    }

    autoreleasepool(|_| unsafe {
        // Fetch initial focused app.
        update_focused_app_from_frontmost_application();

        // Create/reuse FocusObserver class and instance.
        // Own the +1 result until registration succeeds, including early returns.
        let Some(observer_instance): Option<Retained<AnyObject>> =
            msg_send![focus_observer_class(), new]
        else {
            return;
        };

        // Register for workspace app activation notifications.
        let ns_workspace: *mut AnyObject = msg_send![class!(NSWorkspace), sharedWorkspace];
        if ns_workspace.is_null() {
            return;
        }

        let notification_center: *mut AnyObject = msg_send![ns_workspace, notificationCenter];
        if notification_center.is_null() {
            return;
        }

        let observer_ptr = Retained::as_ptr(&observer_instance);
        let _: () = msg_send![notification_center,
            addObserver: observer_ptr,
            selector: sel!(handleNotification:),
            name: ns_string!("NSWorkspaceDidActivateApplicationNotification"),
            object: std::ptr::null_mut::<AnyObject>()
        ];

        if FOCUS_OBSERVER.set(observer_ptr as usize).is_ok() {
            // Notification callbacks require the observer for the daemon's
            // lifetime. Keep this retain alongside the process-wide pointer.
            let _ = Retained::into_raw(observer_instance);
        } else {
            // A concurrent initialization won the race. Unregister our
            // observer before its retained object is dropped.
            let _: () = msg_send![notification_center, removeObserver: observer_ptr];
        }
    });

    start_annotated_session_focus_tap();
    start_cursor_follow_worker();
}

static CURSOR_FOLLOWS_FOCUS: AtomicBool = AtomicBool::new(false);
static LAST_KEYBOARD_INPUT: Mutex<Option<Instant>> = Mutex::new(None);

pub fn set_cursor_follows_focus(enabled: bool) {
    CURSOR_FOLLOWS_FOCUS.store(enabled, Ordering::SeqCst);
    if let Ok(mut last) = LAST_KEYBOARD_INPUT.lock() {
        *last = None;
    }
}

pub(crate) fn follow_moved_window(window_id: CGWindowID) {
    use objc2_core_graphics::CGWarpMouseCursorPosition;
    if !CURSOR_FOLLOWS_FOCUS.load(Ordering::SeqCst) {
        return;
    }
    let Some(window) = get_focused_window().filter(|window| window.id == window_id) else {
        return;
    };
    let Some(event) = CGEvent::new(None) else {
        return;
    };
    let cursor = CGEvent::location(Some(&event));
    if let Some(destination) = super::display::cursor_destination(window.frame, cursor)
        && CURSOR_FOLLOWS_FOCUS.load(Ordering::SeqCst)
    {
        CGWarpMouseCursorPosition(destination);
    }
}

pub fn record_keyboard_input() {
    if CURSOR_FOLLOWS_FOCUS.load(Ordering::Relaxed)
        && let Ok(mut last) = LAST_KEYBOARD_INPUT.lock()
    {
        *last = Some(Instant::now());
    }
}

pub fn record_modifier_input() {
    if let Ok(mut last) = LAST_KEYBOARD_INPUT.lock()
        && last.is_some()
    {
        *last = Some(Instant::now());
    }
}

pub fn record_mouse_input() {
    if let Ok(mut last) = LAST_KEYBOARD_INPUT.lock() {
        *last = None;
    }
}

fn start_cursor_follow_worker() {
    thread::spawn(|| {
        use objc2_core_graphics::{
            CGEventSource, CGEventSourceStateID, CGMouseButton, CGWarpMouseCursorPosition,
        };
        let mut previous_window = None;
        let mut previous_cursor = None;
        let mut was_enabled = false;
        loop {
            thread::sleep(Duration::from_millis(50));
            if !CURSOR_FOLLOWS_FOCUS.load(Ordering::SeqCst) {
                was_enabled = false;
                continue;
            }
            autoreleasepool(|_| {
                let Some(event) = CGEvent::new(None) else {
                    return;
                };
                let cursor = CGEvent::location(Some(&event));
                let mouse_moved = previous_cursor
                    .is_some_and(|old: objc2_core_foundation::CGPoint| old != cursor);
                let button_down = (0..32).any(|button| {
                    CGEventSource::button_state(
                        CGEventSourceStateID::CombinedSessionState,
                        CGMouseButton(button),
                    )
                });
                if (mouse_moved || button_down)
                    && let Ok(mut last) = LAST_KEYBOARD_INPUT.lock()
                {
                    *last = None;
                }
                previous_cursor = Some(cursor);
                let Some(window) = get_focused_window() else {
                    return;
                };
                let changed = previous_window.is_some_and(|id| id != window.id);
                previous_window = Some(window.id);
                if !was_enabled {
                    was_enabled = true;
                    return;
                }
                let eligible = LAST_KEYBOARD_INPUT
                    .lock()
                    .ok()
                    .and_then(|last| *last)
                    .is_some_and(|time| time.elapsed() < Duration::from_secs(2));
                if !changed || !eligible || button_down {
                    return;
                }
                let Some(destination) = super::display::cursor_destination(window.frame, cursor)
                else {
                    return;
                };
                if !CURSOR_FOLLOWS_FOCUS.load(Ordering::SeqCst)
                    || get_focused_window().is_none_or(|current| current.id != window.id)
                {
                    return;
                }
                if !LAST_KEYBOARD_INPUT
                    .lock()
                    .ok()
                    .and_then(|last| *last)
                    .is_some_and(|time| time.elapsed() < Duration::from_secs(2))
                {
                    return;
                }
                let Some(current) = CGEvent::new(None) else {
                    return;
                };
                if CGEvent::location(Some(&current)) != cursor {
                    return;
                }
                if CGWarpMouseCursorPosition(destination).0 == 0 {
                    previous_cursor = Some(destination);
                }
            });
        }
    });
}
