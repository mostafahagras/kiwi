//! Operations for moving the focused window, independent of action syntax.

mod gesture;

use crate::window::{display, focused, ops};
use kiwi_core::Snap;
use objc2_core_foundation::{CGPoint, CGRect, CGSize};

pub use kiwi_core::Destination;

fn select(current: usize, len: usize, destination: Destination) -> Option<usize> {
    if current >= len {
        return None;
    }
    let target = match destination {
        Destination::First => 0,
        Destination::Last => len - 1,
        Destination::Next => (current + 1) % len,
        Destination::Previous => {
            if current == 0 {
                len - 1
            } else {
                current - 1
            }
        }
    };
    (target != current).then_some(target)
}

fn overlap(a: CGRect, b: CGRect) -> f64 {
    let w = ((a.origin.x + a.size.width).min(b.origin.x + b.size.width)
        - a.origin.x.max(b.origin.x))
    .max(0.0);
    let h = ((a.origin.y + a.size.height).min(b.origin.y + b.size.height)
        - a.origin.y.max(b.origin.y))
    .max(0.0);
    w * h
}

fn target_frame(window: CGRect, source: CGRect, target: CGRect) -> CGRect {
    let translated = floating_target_frame(window, source, target);
    // Compare against each layout using the source display. This also preserves
    // snaps created outside Kiwi without retaining stale per-window state.
    let modes = [
        Snap::Maximize,
        Snap::AlmostMaximize,
        Snap::LeftHalf,
        Snap::CenterHalf,
        Snap::RightHalf,
        Snap::FirstThird,
        Snap::CenterThird,
        Snap::LastThird,
        Snap::FirstFourth,
        Snap::SecondFourth,
        Snap::ThirdFourth,
        Snap::LastFourth,
        Snap::TopHalf,
        Snap::MiddleHalf,
        Snap::BottomHalf,
        Snap::TopThird,
        Snap::MiddleThird,
        Snap::BottomThird,
        Snap::TopLeftQuarter,
        Snap::TopCenterQuarter,
        Snap::TopRightQuarter,
        Snap::MiddleLeftQuarter,
        Snap::MiddleRightQuarter,
        Snap::BottomLeftQuarter,
        Snap::BottomCenterQuarter,
        Snap::BottomRightQuarter,
        Snap::TopLeftSixth,
        Snap::TopCenterSixth,
        Snap::TopRightSixth,
        Snap::BottomLeftSixth,
        Snap::BottomCenterSixth,
        Snap::BottomRightSixth,
        Snap::MaximizeWidth,
        Snap::MaximizeHeight,
        Snap::Left,
        Snap::Right,
        Snap::Top,
        Snap::Bottom,
    ];
    for mode in modes {
        if let Some(expected) = crate::window::layout::snap_target(&mode, source, window)
            && frames_match(window, expected)
            && let Some(frame) = crate::window::layout::snap_target(&mode, target, translated)
        {
            return frame;
        }
    }
    translated
}

pub(crate) fn frames_match(a: CGRect, b: CGRect) -> bool {
    const TOLERANCE: f64 = 2.0;
    (a.origin.x - b.origin.x).abs() <= TOLERANCE
        && (a.origin.y - b.origin.y).abs() <= TOLERANCE
        && (a.size.width - b.size.width).abs() <= TOLERANCE
        && (a.size.height - b.size.height).abs() <= TOLERANCE
}

fn floating_target_frame(window: CGRect, source: CGRect, target: CGRect) -> CGRect {
    let width = window.size.width.min(target.size.width);
    let height = window.size.height.min(target.size.height);
    let x = (target.origin.x + window.origin.x - source.origin.x)
        .clamp(target.origin.x, target.origin.x + target.size.width - width);
    let y = (target.origin.y + window.origin.y - source.origin.y).clamp(
        target.origin.y,
        target.origin.y + target.size.height - height,
    );
    CGRect::new(CGPoint::new(x, y), CGSize::new(width, height))
}

/// Move the focused window to an ordered display's visible Space.
///
/// Displays are sorted left to right, then top to bottom. Returns `Ok(false)`
/// when the requested destination is the current display. Next and previous wrap.
///
/// # Errors
/// Returns an error if the window or displays cannot be read, or AX rejects the move.
pub fn move_to_display(destination: Destination) -> Result<bool, &'static str> {
    move_to_display_with_snap(destination, None)
}

pub(crate) fn move_to_display_with_snap(
    destination: Destination,
    snap: Option<&Snap>,
) -> Result<bool, &'static str> {
    let window = focused::get_focused_window().ok_or("no focused window")?;
    let window_ref = focused::get_focused_window_ref().ok_or("focused window is unavailable")?;
    let mut screens = display::screens();
    screens.sort_by(|a, b| {
        a.0.origin
            .x
            .total_cmp(&b.0.origin.x)
            .then_with(|| a.0.origin.y.total_cmp(&b.0.origin.y))
    });
    let current = screens
        .iter()
        .enumerate()
        .max_by(|(_, a), (_, b)| overlap(window.frame, a.0).total_cmp(&overlap(window.frame, b.0)))
        .filter(|(_, screen)| overlap(window.frame, screen.0) > 0.0)
        .map(|(index, _)| index)
        .ok_or("window is not on a display")?;
    let Some(target) = select(current, screens.len(), destination) else {
        return Ok(false);
    };
    let frame = snap
        .and_then(|mode| {
            let translated =
                floating_target_frame(window.frame, screens[current].1, screens[target].1);
            crate::window::layout::snap_target(mode, screens[target].1, translated)
        })
        .unwrap_or_else(|| target_frame(window.frame, screens[current].1, screens[target].1));
    // Move first, then reapply the target after the app has processed the display change.
    if !ops::set_size(&window_ref, frame.size) || !ops::set_position(&window_ref, frame.origin) {
        return Err("Accessibility rejected the window move");
    }
    for _ in 0..6 {
        std::thread::sleep(std::time::Duration::from_millis(50));
        let actual = focused::get_focused_window()
            .filter(|current| current.id == window.id)
            .ok_or("window focus changed during display move")?;
        if frames_match(actual.frame, frame) {
            focused::follow_moved_window(window.id);
            return Ok(true);
        }
        if !ops::set_position(&window_ref, frame.origin) || !ops::set_size(&window_ref, frame.size)
        {
            return Err("Accessibility rejected the window placement");
        }
    }
    Err("window did not reach the requested frame; it may have size constraints")
}

/// Move the focused window to an ordinary Space on its current display.
///
/// The user remains on the current Space. The private macOS operation is
/// asynchronous; this function verifies membership before returning.
///
/// # Errors
/// Returns an error when the private interface is unavailable, the window has
/// ambiguous membership, or the move cannot be verified.
pub fn move_to_space(destination: Destination) -> Result<bool, &'static str> {
    let window = focused::get_focused_window().ok_or("no focused window")?;
    objc2::rc::autoreleasepool(|_| space::operate(Some(window.id), destination, false))
}

/// Switch the active display to a different ordinary Space.
///
/// # Errors
/// Returns an error if the private interfaces or display state are unavailable.
pub fn focus_space(destination: Destination) -> Result<bool, &'static str> {
    objc2::rc::autoreleasepool(|_| space::operate(None, destination, true))
}

/// Move the focused window and switch to its destination Space.
///
/// # Errors
/// Returns an error if the move or the Space switch cannot be performed.
pub fn move_to_space_and_follow(destination: Destination) -> Result<bool, &'static str> {
    let window = focused::get_focused_window().ok_or("no focused window")?;
    objc2::rc::autoreleasepool(|_| space::operate(Some(window.id), destination, true))
}

mod space {
    use super::{Destination, select};
    use objc2::runtime::{AnyClass, AnyObject};
    use objc2::{class, msg_send, sel};
    use objc2_foundation::ns_string;
    use std::ffi::c_void;
    use std::time::{Duration, Instant};

    type MainConnection = unsafe extern "C" fn() -> i32;
    #[repr(C)]
    #[derive(Clone, Copy, Debug, Default)]
    struct ProcessSerialNumber {
        high: u32,
        low: u32,
    }
    type WindowOwner = unsafe extern "C" fn(i32, u32, *mut i32) -> i32;
    type ConnectionPsn = unsafe extern "C" fn(i32, *mut ProcessSerialNumber) -> i32;
    type SetSpaceFrontPsn = unsafe extern "C" fn(i32, u64, ProcessSerialNumber) -> i32;
    type UpdateFn = unsafe extern "C" fn(i32) -> i32;
    type ActiveSpace = unsafe extern "C" fn(i32) -> u64;
    type CurrentSpace = unsafe extern "C" fn(i32, *mut AnyObject) -> u64;
    type CopyDisplays = unsafe extern "C" fn(i32) -> *mut AnyObject;
    type CopySpaces = unsafe extern "C" fn(i32, i32, *mut AnyObject) -> *mut AnyObject;
    unsafe extern "C" {
        fn CFRelease(value: *const c_void);
    }

    struct SkyLight {
        handle: *mut c_void,
        connection: i32,
        active: Option<ActiveSpace>,
        current: Option<CurrentSpace>,
        displays: CopyDisplays,
        spaces: CopySpaces,
        disable_update: Option<UpdateFn>,
        reenable_update: Option<UpdateFn>,
    }
    impl Drop for SkyLight {
        fn drop(&mut self) {
            // SAFETY: This handle was returned by dlopen and is owned by this value.
            unsafe {
                libc::dlclose(self.handle);
            }
        }
    }
    impl SkyLight {
        fn load() -> Result<Self, &'static str> {
            // SAFETY: The system framework remains loaded for the life of the process;
            // each resolved symbol is checked and cast to its known C signature.
            unsafe {
                let handle = libc::dlopen(
                    c"/System/Library/PrivateFrameworks/SkyLight.framework/SkyLight".as_ptr(),
                    libc::RTLD_LAZY | libc::RTLD_LOCAL,
                );
                if handle.is_null() {
                    return Err("SkyLight unavailable");
                }
                let main = libc::dlsym(handle, c"SLSMainConnectionID".as_ptr());
                let active = libc::dlsym(handle, c"SLSGetActiveSpace".as_ptr());
                let current = libc::dlsym(handle, c"SLSManagedDisplayGetCurrentSpace".as_ptr());
                let displays = libc::dlsym(handle, c"SLSCopyManagedDisplaySpaces".as_ptr());
                let spaces = libc::dlsym(handle, c"SLSCopySpacesForWindows".as_ptr());
                if main.is_null() || displays.is_null() || spaces.is_null() {
                    libc::dlclose(handle);
                    return Err("SkyLight Space APIs unavailable");
                }
                let disable_update = libc::dlsym(handle, c"SLSDisableUpdate".as_ptr());
                let reenable_update = libc::dlsym(handle, c"SLSReenableUpdate".as_ptr());
                let main: MainConnection = std::mem::transmute(main);
                Ok(Self {
                    handle,
                    connection: main(),
                    active: (!active.is_null())
                        .then(|| std::mem::transmute::<*mut c_void, ActiveSpace>(active)),
                    current: (!current.is_null())
                        .then(|| std::mem::transmute::<*mut c_void, CurrentSpace>(current)),
                    displays: std::mem::transmute::<*mut c_void, CopyDisplays>(displays),
                    spaces: std::mem::transmute::<*mut c_void, CopySpaces>(spaces),
                    disable_update: (!disable_update.is_null())
                        .then(|| std::mem::transmute::<*mut c_void, UpdateFn>(disable_update)),
                    reenable_update: (!reenable_update.is_null())
                        .then(|| std::mem::transmute::<*mut c_void, UpdateFn>(reenable_update)),
                })
            }
        }
        fn window_front(
            &self,
            window: u32,
        ) -> Result<(SetSpaceFrontPsn, ProcessSerialNumber), &'static str> {
            // SAFETY: Symbols are resolved from the live SkyLight handle and use
            // the signatures used by yabai and the local WindowServer probes.
            unsafe {
                let owner = libc::dlsym(self.handle, c"SLSGetWindowOwner".as_ptr());
                let psn = libc::dlsym(self.handle, c"SLSGetConnectionPSN".as_ptr());
                let set = libc::dlsym(self.handle, c"SLSSpaceSetFrontPSN".as_ptr());
                if owner.is_null() || psn.is_null() || set.is_null() {
                    return Err("Space frontmost application API unavailable");
                }
                let owner: WindowOwner = std::mem::transmute(owner);
                let psn: ConnectionPsn = std::mem::transmute(psn);
                let set: SetSpaceFrontPsn = std::mem::transmute(set);
                let mut connection = 0;
                if owner(self.connection, window, &mut connection) != 0 || connection == 0 {
                    return Err("could not determine window owner");
                }
                let mut serial = ProcessSerialNumber::default();
                if psn(connection, &mut serial) != 0 || (serial.high == 0 && serial.low == 0) {
                    return Err("could not determine window owner process serial number");
                }
                Ok((set, serial))
            }
        }
        fn membership(&self, windows: *mut AnyObject) -> Result<Vec<u64>, &'static str> {
            // SAFETY: The array is an NSArray of NSNumber window IDs and the copy
            // function returns a retained array of NSNumber Space IDs.
            unsafe {
                let array = (self.spaces)(self.connection, 7, windows);
                if array.is_null() {
                    return Err("could not read window Space membership");
                }
                let count: usize = msg_send![array, count];
                let result = (0..count)
                    .map(|i| {
                        let number: *mut AnyObject = msg_send![array, objectAtIndex: i];
                        let id: u64 = msg_send![number, unsignedLongLongValue];
                        id
                    })
                    .collect();
                CFRelease(array.cast());
                Ok(result)
            }
        }
    }
    // Holds a balanced WindowServer update suppression scope. The scope is
    // deliberately bounded: a stalled asynchronous move must not freeze updates.
    struct UpdateGuard<'a> {
        api: &'a SkyLight,
        started: Instant,
        active: bool,
    }

    impl<'a> UpdateGuard<'a> {
        fn begin(api: &'a SkyLight) -> Self {
            let active = match (api.disable_update, api.reenable_update) {
                (Some(disable), Some(_)) => {
                    // SAFETY: Function and connection were resolved from this live SkyLight instance.
                    let status = unsafe { disable(api.connection) };
                    if status != 0 {
                        tracing::warn!(status, "could not suppress window updates");
                    }
                    status == 0
                }
                _ => {
                    tracing::debug!("window update suppression unavailable");
                    false
                }
            };
            Self {
                api,
                started: Instant::now(),
                active,
            }
        }

        fn release_if_expired(&mut self) {
            if self.started.elapsed() >= Duration::from_millis(700) {
                self.release();
            }
        }

        fn release(&mut self) {
            if self.active {
                self.active = false;
                if let Some(reenable) = self.api.reenable_update {
                    // SAFETY: A successful disable on this connection is paired exactly once.
                    let status = unsafe { reenable(self.api.connection) };
                    if status != 0 {
                        tracing::warn!(status, "could not reenable window updates");
                    }
                }
            }
        }
    }

    impl Drop for UpdateGuard<'_> {
        fn drop(&mut self) {
            self.release();
        }
    }

    pub(super) fn operate(
        window: Option<u32>,
        destination: Destination,
        follow: bool,
    ) -> Result<bool, &'static str> {
        let api = SkyLight::load()?;
        // SAFETY: SkyLight returns retained Foundation containers with the known
        // managed-display schema. Objects live within the caller's autorelease pool.
        unsafe {
            let windows: *mut AnyObject = if let Some(window) = window {
                let number: *mut AnyObject =
                    msg_send![class!(NSNumber), numberWithUnsignedInt: window];
                msg_send![class!(NSArray), arrayWithObject: number]
            } else {
                std::ptr::null_mut()
            };
            let current = if window.is_some() {
                let memberships = api.membership(windows)?;
                if memberships.len() != 1 {
                    return Err("window has ambiguous Space membership");
                }
                memberships[0]
            } else {
                let active = api.active.ok_or("active Space API unavailable")?;
                active(api.connection)
            };
            let displays = (api.displays)(api.connection);
            if displays.is_null() {
                return Err("could not read display Spaces");
            }
            // Autorelease the owned result so all early returns release it.
            let displays: *mut AnyObject = msg_send![displays, autorelease];
            let count: usize = msg_send![displays, count];
            let mut found = None;
            for index in 0..count {
                let display: *mut AnyObject = msg_send![displays, objectAtIndex: index];
                let spaces: *mut AnyObject = msg_send![display, objectForKey: ns_string!("Spaces")];
                let identifier: *mut AnyObject =
                    msg_send![display, objectForKey: ns_string!("Display Identifier")];
                let active: *mut AnyObject =
                    msg_send![display, objectForKey: ns_string!("Current Space")];
                if spaces.is_null() || identifier.is_null() || active.is_null() {
                    continue;
                }
                let active_id: *mut AnyObject = msg_send![active, objectForKey: ns_string!("id64")];
                if active_id.is_null() {
                    continue;
                }
                let origin: u64 = msg_send![active_id, unsignedLongLongValue];
                let n: usize = msg_send![spaces, count];
                let mut ids = Vec::new();
                let mut all_ids = Vec::new();
                let mut contains = false;
                for i in 0..n {
                    let item: *mut AnyObject = msg_send![spaces, objectAtIndex: i];
                    let id: *mut AnyObject = msg_send![item, objectForKey: ns_string!("id64")];
                    let kind: *mut AnyObject = msg_send![item, objectForKey: ns_string!("type")];
                    if id.is_null() || kind.is_null() {
                        continue;
                    }
                    let id: u64 = msg_send![id, unsignedLongLongValue];
                    let kind: i64 = msg_send![kind, longLongValue];
                    if id == current {
                        contains = true;
                    }
                    all_ids.push(id);
                    if kind == 0 {
                        ids.push(id);
                    }
                }
                if contains {
                    found = Some((ids, all_ids, identifier, origin));
                    break;
                }
            }
            let (ids, all_ids, identifier, origin) = found.ok_or("Space has no managed display")?;
            let index = ids
                .iter()
                .position(|&id| id == current)
                .ok_or("current Space is not an ordinary Space")?;
            let Some(index) = select(index, ids.len(), destination) else {
                return Ok(false);
            };
            let target = ids[index];
            if follow {
                if api.current.is_none() {
                    return Err("current Space verification unavailable");
                }
                if origin != current {
                    return Err("window is not on the visible Space");
                }
                if api.active.map(|active| active(api.connection)) != Some(origin) {
                    return Err("destination display is not active for Space navigation");
                }
                if !super::gesture::supported() {
                    return Err("Space gesture requires macOS 27 or later");
                }
            }
            // Resolve the owner before moving, while the original window is still visible.
            let front = if follow {
                window.map(|id| api.window_front(id)).transpose()?
            } else {
                None
            };
            if let (Some(_), Some((set_front, serial))) = (window, front) {
                // Check both operations before submitting a mutation so cleanup is possible.
                check_class(
                    c"SLSBridgedSpaceAddWindowsAndRemoveFromSpacesOperation",
                    sel!(initWithSpaceID:windows:options:),
                )?;
                check_class(
                    c"SLSBridgedRemoveWindowsFromSpacesOperation",
                    sel!(initWithWindows:spaces:),
                )?;
                let mut guard = UpdateGuard::begin(&api);
                let result = dual_membership_follow(
                    &api,
                    windows,
                    identifier,
                    &all_ids,
                    (origin, target),
                    (set_front, serial),
                    &mut guard,
                );
                return result.map(|()| true);
            }
            if window.is_some() {
                let class = check_class(
                    c"SLSBridgedMoveWindowsToManagedSpaceOperation",
                    sel!(initWithWindows:spaceID:),
                )?;
                let allocated: *mut AnyObject = msg_send![class, alloc];
                let operation: *mut AnyObject =
                    msg_send![allocated, initWithWindows: windows, spaceID: target];
                if operation.is_null() {
                    return Err("could not create Space move operation");
                }
                let _: () = msg_send![operation, performWithWMBridgeDelegate];
                let _: () = msg_send![operation, release];
                wait_for_membership(&api, windows, |ids| ids.contains(&target), None)?;
            }
            if follow {
                navigate(&api, identifier, &all_ids, origin, target, None)?;
            }
            Ok(true)
        }
    }

    // SAFETY: windows and identifier are live Foundation objects from the
    // caller's autorelease pool. Both Space IDs belong to that display.
    unsafe fn dual_membership_follow(
        api: &SkyLight,
        windows: *mut AnyObject,
        identifier: *mut AnyObject,
        ids: &[u64],
        spaces: (u64, u64),
        front: (SetSpaceFrontPsn, ProcessSerialNumber),
        guard: &mut UpdateGuard<'_>,
    ) -> Result<(), &'static str> {
        let (origin, target) = spaces;
        // SAFETY: Private selectors and argument types are checked at runtime.
        unsafe {
            let class = check_class(
                c"SLSBridgedSpaceAddWindowsAndRemoveFromSpacesOperation",
                sel!(initWithSpaceID:windows:options:),
            )?;
            let allocated: *mut AnyObject = msg_send![class, alloc];
            let operation: *mut AnyObject =
                msg_send![allocated, initWithSpaceID: target, windows: windows, options: 11u32];
            if operation.is_null() {
                return Err("could not create temporary Space membership operation");
            }
            let _: () = msg_send![operation, performWithWMBridgeDelegate];
            let _: () = msg_send![operation, release];

            let result = (|| {
                wait_for_membership(
                    api,
                    windows,
                    |ids| ids.contains(&origin) && ids.contains(&target),
                    Some(guard),
                )?;
                // Do not switch after another window takes focus while the
                // temporary membership is being established.
                let number: *mut AnyObject = msg_send![windows, objectAtIndex: 0usize];
                let window_id: u32 = msg_send![number, unsignedIntValue];
                let window_ref = crate::window::focused::get_focused_window_ref()
                    .ok_or("focused window is unavailable before Space switch")?;
                let mut focused_id = 0;
                if crate::ffi::_AXUIElementGetWindow(window_ref.as_ax_element(), &mut focused_id)
                    != objc2_application_services::AXError::Success
                    || focused_id != window_id
                {
                    return Err("window focus changed before Space switch");
                }
                let status = (front.0)(api.connection, target, front.1);
                if status != 0 {
                    return Err("could not set destination frontmost application");
                }
                navigate(api, identifier, ids, origin, target, Some(guard))
            })();

            // Navigation can time out after macOS has switched. Determine which
            // Space is visible before choosing the membership to remove.
            let current_fn = api
                .current
                .ok_or("current Space verification unavailable")?;
            let visible = current_fn(api.connection, identifier);
            let (keep, remove) = cleanup_spaces(result.is_ok(), visible, origin, target);
            let membership = api.membership(windows)?;
            if !membership.contains(&keep) {
                tracing::error!(
                    ?membership,
                    keep,
                    remove,
                    "cannot safely clean up temporary Space membership"
                );
                return Err("temporary Space membership cleanup could not be verified");
            }
            if membership.contains(&remove) || result.is_err() {
                // Even if the add timed out, queue cleanup after it so a late
                // asynchronous add does not leave an unintentional sticky window.
                remove_membership(windows, remove)?;
                if wait_for_membership(
                    api,
                    windows,
                    |ids| ids.contains(&keep) && !ids.contains(&remove),
                    Some(guard),
                )
                .is_err()
                {
                    return Err("temporary Space membership cleanup could not be verified");
                }
            }
            result
        }
    }

    fn cleanup_spaces(switched: bool, visible: u64, origin: u64, target: u64) -> (u64, u64) {
        if switched || visible == target {
            (target, origin)
        } else {
            (origin, target)
        }
    }

    // SAFETY: windows is an NSArray of window IDs valid for the operation.
    unsafe fn remove_membership(windows: *mut AnyObject, space: u64) -> Result<(), &'static str> {
        // SAFETY: Both arrays and selectors have the documented-by-probe shapes.
        unsafe {
            let class = check_class(
                c"SLSBridgedRemoveWindowsFromSpacesOperation",
                sel!(initWithWindows:spaces:),
            )?;
            let number: *mut AnyObject =
                msg_send![class!(NSNumber), numberWithUnsignedLongLong: space];
            let spaces: *mut AnyObject = msg_send![class!(NSArray), arrayWithObject: number];
            let allocated: *mut AnyObject = msg_send![class, alloc];
            let operation: *mut AnyObject =
                msg_send![allocated, initWithWindows: windows, spaces: spaces];
            if operation.is_null() {
                return Err("could not create Space membership cleanup operation");
            }
            let _: () = msg_send![operation, performWithWMBridgeDelegate];
            let _: () = msg_send![operation, release];
            Ok(())
        }
    }

    fn wait_for_membership(
        api: &SkyLight,
        windows: *mut AnyObject,
        matches: impl Fn(&[u64]) -> bool,
        mut guard: Option<&mut UpdateGuard<'_>>,
    ) -> Result<(), &'static str> {
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            if let Some(guard) = &mut guard {
                guard.release_if_expired();
            }
            if matches(&api.membership(windows)?) {
                return Ok(());
            }
            if Instant::now() >= deadline {
                return Err("Space membership could not be verified");
            }
            std::thread::sleep(Duration::from_millis(25));
        }
    }

    // SAFETY: Callers must only use the returned class with the checked initializer
    // and the known performWithWMBridgeDelegate method signature.
    unsafe fn check_class(
        name: &std::ffi::CStr,
        init: objc2::runtime::Sel,
    ) -> Result<&'static AnyClass, &'static str> {
        let class = AnyClass::get(name).ok_or("Space operation unavailable")?;
        // SAFETY: Objective-C class objects implement instancesRespondToSelector:.
        let init_supported: bool = unsafe { msg_send![class, instancesRespondToSelector: init] };
        // SAFETY: The same method checks the operation selector before use.
        let perform_supported: bool = unsafe {
            msg_send![class, instancesRespondToSelector: sel!(performWithWMBridgeDelegate)]
        };
        if !init_supported || !perform_supported {
            return Err("Space operation selectors unavailable");
        }
        Ok(class)
    }

    // SAFETY: identifier is a live NSString from the display inventory.
    unsafe fn navigate(
        api: &SkyLight,
        identifier: *mut AnyObject,
        ids: &[u64],
        origin: u64,
        target: u64,
        mut update_guard: Option<&mut UpdateGuard<'_>>,
    ) -> Result<(), &'static str> {
        let current = api
            .current
            .ok_or("current Space verification unavailable")?;
        let from = ids
            .iter()
            .position(|&id| id == origin)
            .ok_or("origin Space missing")?;
        let to = ids
            .iter()
            .position(|&id| id == target)
            .ok_or("destination Space missing")?;
        let right = to > from;
        for step in 1..=from.abs_diff(to) {
            let expected = ids[if right { from + step } else { from - step }];
            super::gesture::swipe(right)?;
            let deadline = Instant::now() + Duration::from_secs(3);
            loop {
                if let Some(guard) = &mut update_guard {
                    guard.release_if_expired();
                }
                // SAFETY: The display identifier remains retained by the surrounding autorelease pool.
                let actual = unsafe { current(api.connection, identifier) };
                if actual == expected {
                    break;
                }
                if actual
                    != ids[if right {
                        from + step - 1
                    } else {
                        from - step + 1
                    }]
                {
                    return Err("Space navigation landed on an unexpected Space");
                }
                if Instant::now() >= deadline {
                    return Err("Space navigation could not be verified");
                }
                std::thread::sleep(Duration::from_millis(40));
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        Ok(())
    }
    #[cfg(test)]
    mod tests {
        use super::{SkyLight, UpdateGuard};
        use std::sync::atomic::{AtomicUsize, Ordering};

        static DISABLES: AtomicUsize = AtomicUsize::new(0);
        static ENABLES: AtomicUsize = AtomicUsize::new(0);
        unsafe extern "C" fn disable(_: i32) -> i32 {
            DISABLES.fetch_add(1, Ordering::SeqCst);
            0
        }
        unsafe extern "C" fn enable(_: i32) -> i32 {
            ENABLES.fetch_add(1, Ordering::SeqCst);
            0
        }

        #[test]
        fn update_guard_releases_on_error_and_does_not_release_twice() {
            let mut api = SkyLight::load().expect("SkyLight available on macOS");
            api.disable_update = Some(disable);
            api.reenable_update = Some(enable);
            DISABLES.store(0, Ordering::SeqCst);
            ENABLES.store(0, Ordering::SeqCst);
            fn fail_with_guard(api: &SkyLight) -> Result<(), ()> {
                let _guard = UpdateGuard::begin(api);
                Err(())
            }
            let result = fail_with_guard(&api);
            assert_eq!(result, Err(()));
            assert_eq!(DISABLES.load(Ordering::SeqCst), 1);
            assert_eq!(ENABLES.load(Ordering::SeqCst), 1);
            {
                let mut guard = UpdateGuard::begin(&api);
                guard.release();
            }
            assert_eq!(DISABLES.load(Ordering::SeqCst), 2);
            assert_eq!(ENABLES.load(Ordering::SeqCst), 2);
        }

        #[test]
        fn cleanup_keeps_the_visible_or_original_space() {
            assert_eq!(super::cleanup_spaces(true, 1, 1, 2), (2, 1));
            assert_eq!(super::cleanup_spaces(false, 2, 1, 2), (2, 1));
            assert_eq!(super::cleanup_spaces(false, 1, 1, 2), (1, 2));
            assert_eq!(super::cleanup_spaces(false, 3, 1, 2), (1, 2));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn rect(x: f64, y: f64, w: f64, h: f64) -> CGRect {
        CGRect::new(CGPoint::new(x, y), CGSize::new(w, h))
    }
    #[test]
    fn destinations_wrap_at_ends() {
        assert_eq!(select(0, 3, Destination::Previous), Some(2));
        assert_eq!(select(2, 3, Destination::Next), Some(0));
        assert_eq!(select(0, 1, Destination::Next), None);
        assert_eq!(select(0, 0, Destination::Previous), None);
        assert_eq!(select(1, 3, Destination::First), Some(0));
        assert_eq!(select(1, 3, Destination::Last), Some(2));
    }
    #[test]
    fn snapped_frames_survive_a_round_trip_between_different_displays() {
        let large = rect(0., 25., 1600., 875.);
        let small = rect(-1000., 50., 1000., 650.);
        for mode in [
            Snap::Maximize,
            Snap::AlmostMaximize,
            Snap::LeftHalf,
            Snap::BottomRightQuarter,
            Snap::FirstThird,
        ] {
            let original = crate::window::layout::snap_target(&mode, large, large).unwrap();
            let moved = target_frame(original, large, small);
            let expected = crate::window::layout::snap_target(&mode, small, small).unwrap();
            assert_eq!(moved, expected, "{mode:?} on smaller display");
            assert_eq!(
                target_frame(moved, small, large),
                original,
                "{mode:?} on return"
            );
        }
    }
    #[test]
    fn floating_window_preserves_size_and_position() {
        assert_eq!(
            target_frame(
                rect(100., 100., 400., 300.),
                rect(0., 0., 1600., 900.),
                rect(-1000., 20., 1000., 650.)
            ),
            rect(-900., 120., 400., 300.)
        );
    }
    #[test]
    fn move_clamps_to_smaller_display() {
        assert_eq!(
            target_frame(
                rect(700., 300., 800., 600.),
                rect(0., 0., 1600., 900.),
                rect(-600., 20., 600., 400.)
            ),
            rect(-600., 20., 600., 400.)
        );
    }
}
