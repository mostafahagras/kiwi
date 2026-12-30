//! Managed Space lifecycle and display-local ordering.

use kiwi_core::Destination;
use objc2::runtime::{AnyClass, AnyObject};
use objc2::{class, msg_send, sel};
use objc2_foundation::ns_string;
use std::ffi::c_void;
use std::time::{Duration, Instant};

type MainConnection = unsafe extern "C" fn() -> i32;
type ActiveSpace = unsafe extern "C" fn(i32) -> u64;
type CopyDisplays = unsafe extern "C" fn(i32) -> *mut AnyObject;

struct SkyLight {
    handle: *mut c_void,
    connection: i32,
    active: ActiveSpace,
    displays: CopyDisplays,
}

impl Drop for SkyLight {
    fn drop(&mut self) {
        // SAFETY: The handle is owned by this instance.
        unsafe { libc::dlclose(self.handle) };
    }
}

impl SkyLight {
    fn load() -> Result<Self, &'static str> {
        // SAFETY: The resolved symbols are checked before being cast to their known signatures.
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
            let displays = libc::dlsym(handle, c"SLSCopyManagedDisplaySpaces".as_ptr());
            if main.is_null() || active.is_null() || displays.is_null() {
                libc::dlclose(handle);
                return Err("managed Space APIs unavailable");
            }
            let main: MainConnection = std::mem::transmute(main);
            Ok(Self {
                handle,
                connection: main(),
                active: std::mem::transmute::<*mut c_void, ActiveSpace>(active),
                displays: std::mem::transmute::<*mut c_void, CopyDisplays>(displays),
            })
        }
    }

    fn active(&self) -> u64 {
        // SAFETY: The function and connection belong to the loaded framework.
        unsafe { (self.active)(self.connection) }
    }

    fn snapshot(&self) -> Result<Vec<Display>, &'static str> {
        // SAFETY: The returned Foundation objects follow the managed display schema
        // and the retained array is autoreleased into the caller's pool.
        unsafe {
            let array = (self.displays)(self.connection);
            if array.is_null() {
                return Err("could not enumerate managed Spaces");
            }
            let array: *mut AnyObject = msg_send![array, autorelease];
            let count: usize = msg_send![array, count];
            let mut displays = Vec::new();
            for i in 0..count {
                let display: *mut AnyObject = msg_send![array, objectAtIndex: i];
                let identifier: *mut AnyObject =
                    msg_send![display, objectForKey: ns_string!("Display Identifier")];
                let spaces: *mut AnyObject = msg_send![display, objectForKey: ns_string!("Spaces")];
                if identifier.is_null() || spaces.is_null() {
                    continue;
                }
                let n: usize = msg_send![spaces, count];
                let mut entries = Vec::new();
                for j in 0..n {
                    let item: *mut AnyObject = msg_send![spaces, objectAtIndex: j];
                    let id: *mut AnyObject = msg_send![item, objectForKey: ns_string!("id64")];
                    let kind: *mut AnyObject = msg_send![item, objectForKey: ns_string!("type")];
                    if id.is_null() || kind.is_null() {
                        return Err("invalid managed Space entry");
                    }
                    entries.push(Entry {
                        id: msg_send![id, unsignedLongLongValue],
                        kind: msg_send![kind, longLongValue],
                    });
                }
                displays.push(Display {
                    identifier,
                    entries,
                });
            }
            Ok(displays)
        }
    }
}

#[derive(Clone, Copy)]
struct Entry {
    id: u64,
    kind: i64,
}

struct Display {
    identifier: *mut AnyObject,
    entries: Vec<Entry>,
}

fn operation(
    name: &std::ffi::CStr,
    init: objc2::runtime::Sel,
) -> Result<&'static AnyClass, &'static str> {
    let class = AnyClass::get(name).ok_or("Space operation unavailable")?;
    // SAFETY: These selectors are queried on an Objective-C class object.
    unsafe {
        let initialized: bool = msg_send![class, instancesRespondToSelector: init];
        let perform: bool =
            msg_send![class, instancesRespondToSelector: sel!(performWithWMBridgeDelegate)];
        if initialized && perform {
            Ok(class)
        } else {
            Err("Space operation selectors unavailable")
        }
    }
}

fn wait_for(
    api: &SkyLight,
    mut predicate: impl FnMut(&[Display]) -> bool,
) -> Result<(), &'static str> {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if objc2::rc::autoreleasepool(|_| api.snapshot().map(|displays| predicate(&displays)))? {
            return Ok(());
        }
        if Instant::now() >= deadline {
            return Err("Space operation submitted but could not be verified");
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

pub(crate) fn create() -> Result<(), &'static str> {
    objc2::rc::autoreleasepool(|_| {
        let api = SkyLight::load()?;
        let class = operation(
            c"SLSBridgedSpaceCreateOperation",
            sel!(initWithOptions:values:),
        )?;
        // SAFETY: The bridge class and initializer were checked; result is inspected before use.
        let id = unsafe {
            let values: *mut AnyObject = msg_send![class!(NSDictionary), dictionary];
            let allocated: *mut AnyObject = msg_send![class, alloc];
            let op: *mut AnyObject = msg_send![allocated, initWithOptions: 0u32, values: values];
            if op.is_null() {
                return Err("could not create Space operation");
            }
            let result: *mut AnyObject = msg_send![op, performWithWMBridgeDelegate];
            let supported: bool = if result.is_null() {
                false
            } else {
                msg_send![result, respondsToSelector: sel!(spaceID)]
            };
            let id: u64 = if supported {
                msg_send![result, spaceID]
            } else {
                0
            };
            let _: () = msg_send![op, release];
            id
        };
        if id == 0 {
            return Err("Space creation returned no Space ID");
        }
        wait_for(&api, |displays| {
            displays
                .iter()
                .any(|d| d.entries.iter().any(|s| s.id == id && s.kind == 0))
        })
    })
}

pub(crate) fn delete() -> Result<(), &'static str> {
    objc2::rc::autoreleasepool(|_| {
        let api = SkyLight::load()?;
        let current = api.active();
        let displays = api.snapshot()?;
        let display = displays
            .iter()
            .find(|d| d.entries.iter().any(|s| s.id == current && s.kind == 0))
            .ok_or("active Space is not an ordinary managed Space")?;
        if display.entries.iter().filter(|s| s.kind == 0).count() <= 1 {
            return Err("cannot delete the last ordinary Space on a display");
        }
        let class = operation(c"SLSBridgedSpaceDestroyOperation", sel!(initWithSpaceID:))?;
        // SAFETY: The class/selector were checked and current is a managed ordinary Space.
        unsafe {
            let allocated: *mut AnyObject = msg_send![class, alloc];
            let op: *mut AnyObject = msg_send![allocated, initWithSpaceID: current];
            if op.is_null() {
                return Err("could not create Space destruction operation");
            }
            let _: () = msg_send![op, performWithWMBridgeDelegate];
            let _: () = msg_send![op, release];
        }
        wait_for(&api, |displays| {
            !displays
                .iter()
                .any(|d| d.entries.iter().any(|s| s.id == current))
        })
    })
}

pub(crate) fn reorder(destination: Destination) -> Result<(), &'static str> {
    objc2::rc::autoreleasepool(|_| {
        let api = SkyLight::load()?;
        let current = api.active();
        let displays = api.snapshot()?;
        let display = displays
            .iter()
            .find(|d| d.entries.iter().any(|s| s.id == current && s.kind == 0))
            .ok_or("active Space is not an ordinary managed Space")?;
        let ordinary: Vec<_> = display
            .entries
            .iter()
            .enumerate()
            .filter(|(_, s)| s.kind == 0)
            .collect();
        let position = ordinary
            .iter()
            .position(|(_, s)| s.id == current)
            .ok_or("active Space missing")?;
        let target = match destination {
            Destination::First => 0,
            Destination::Last => ordinary.len() - 1,
            Destination::Next => (position + 1) % ordinary.len(),
            Destination::Previous => (position + ordinary.len() - 1) % ordinary.len(),
        };
        if position == target {
            return Ok(());
        }
        let index = u32::try_from(ordinary[target].0).map_err(|_| "Space index is too large")?;
        let class = operation(
            c"SLSBridgedMoveManagedSpaceToDisplayIndexOperation",
            sel!(initWithSpaceID:displayIdentifier:index:),
        )?;
        // SAFETY: The bridge selector's argument widths match the runtime encoding.
        unsafe {
            let allocated: *mut AnyObject = msg_send![class, alloc];
            let op: *mut AnyObject = msg_send![allocated, initWithSpaceID: current, displayIdentifier: display.identifier, index: index];
            if op.is_null() {
                return Err("could not create Space reorder operation");
            }
            let _: () = msg_send![op, performWithWMBridgeDelegate];
            let _: () = msg_send![op, release];
        }
        wait_for(&api, |displays| {
            displays.iter().any(|d| {
                d.entries
                    .get(index as usize)
                    .is_some_and(|s| s.id == current)
            })
        })
    })
}
