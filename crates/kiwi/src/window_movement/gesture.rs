//! Synthetic Dock gestures for native Space transitions.

use std::ffi::c_void;
use std::ptr;
type Event = *const c_void;
type CfRef = *const c_void;
const SESSION_EVENT_TAP: u32 = 1;
const EVENT_TYPE: u32 = 55;
const HID_TYPE: u32 = 110;
const SWIPE_MOTION: u32 = 123;
const SWIPE_PROGRESS: u32 = 124;
const VELOCITY_X: u32 = 129;
const VELOCITY_Y: u32 = 130;
const PHASE: u32 = 132;
const PHASE_ALIAS: u32 = 134;
const ZOOM_DELTA_Y: u32 = 138;
const POSITION_X: u32 = 125;
const SOURCE_ALIAS: u32 = 169;
const RAW_IOHID_PAYLOAD: u32 = 4205;
const GESTURE_EVENT: i64 = 29;
const DOCK_CONTROL_EVENT: i64 = 30;
const DOCK_SWIPE_TYPE: i64 = 23;
const HORIZONTAL: i64 = 1;
const BEGAN: i64 = 1;
const CHANGED: i64 = 2;
const ENDED: i64 = 4;
// Smallest nonzero 16.16 progress, minimizing visible swipe travel.
const SWIPE_PROGRESS_MAGNITUDE: f64 = 0.000_016;
#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFRelease(value: CfRef);
    fn CFDataGetBytePtr(data: CfRef) -> *const u8;
    fn CFDataGetLength(data: CfRef) -> isize;
    fn CFDataCreate(allocator: CfRef, bytes: *const u8, length: isize) -> CfRef;
}
#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGEventCreate(source: CfRef) -> Event;
    fn CGEventSetIntegerValueField(event: Event, field: u32, value: i64);
    fn CGEventSetDoubleValueField(event: Event, field: u32, value: f64);
    fn CGEventGetTimestamp(event: Event) -> u64;
    fn CGEventCreateData(allocator: CfRef, event: Event) -> CfRef;
    fn CGEventCreateFromData(allocator: CfRef, data: CfRef) -> Event;
    fn CGEventPost(tap: u32, event: Event);
}
unsafe extern "C" {
    fn mach_absolute_time() -> u64;
}

fn fixed1616(value: f64) -> i32 {
    let fixed = (value * 65536.0) as i32;
    if fixed == 0 && value != 0.0 {
        if value > 0.0 { 1 } else { -1 }
    } else {
        fixed
    }
}

unsafe fn make_event(phase: i64, right: bool) -> Event {
    // SAFETY: Events and CF objects are checked before use and released after posting.
    unsafe {
        let event = CGEventCreate(ptr::null());
        if event.is_null() {
            return ptr::null();
        }
        CGEventSetIntegerValueField(event, EVENT_TYPE, DOCK_CONTROL_EVENT);
        CGEventSetIntegerValueField(event, HID_TYPE, DOCK_SWIPE_TYPE);
        CGEventSetIntegerValueField(event, PHASE, phase);
        CGEventSetDoubleValueField(
            event,
            SWIPE_PROGRESS,
            if right {
                -SWIPE_PROGRESS_MAGNITUDE
            } else {
                SWIPE_PROGRESS_MAGNITUDE
            },
        );
        CGEventSetIntegerValueField(event, SWIPE_MOTION, HORIZONTAL);
        CGEventSetIntegerValueField(event, PHASE_ALIAS, phase);
        CGEventSetDoubleValueField(event, ZOOM_DELTA_Y, 3.0);
        CGEventSetDoubleValueField(event, SOURCE_ALIAS, mach_absolute_time() as f64);
        CGEventSetDoubleValueField(event, POSITION_X, 0.1);
        if phase == ENDED {
            CGEventSetDoubleValueField(event, VELOCITY_X, if right { -9999.0 } else { 9999.0 });
            CGEventSetDoubleValueField(event, VELOCITY_Y, 0.0);
        }
        event
    }
}

fn payload(phase: i64, right: bool, timestamp: u64) -> Vec<u8> {
    let progress = if right {
        -SWIPE_PROGRESS_MAGNITUDE
    } else {
        SWIPE_PROGRESS_MAGNITUDE
    };
    let velocity = if right { -9999.0 } else { 9999.0 };
    let include_velocity = phase == ENDED;
    let mut bytes = Vec::with_capacity(if include_velocity { 96 } else { 68 });
    bytes.extend_from_slice(&timestamp.to_le_bytes());
    bytes.extend_from_slice(&0u64.to_le_bytes());
    bytes.extend_from_slice(&0u32.to_le_bytes());
    bytes.extend_from_slice(&0u32.to_le_bytes());
    bytes.extend_from_slice(&(if include_velocity { 2u32 } else { 1u32 }).to_le_bytes());
    bytes.extend_from_slice(&40u32.to_le_bytes());
    bytes.extend_from_slice(&23u32.to_le_bytes());
    bytes.extend_from_slice(&((phase as u32) << 24).to_le_bytes());
    bytes.extend_from_slice(&[0, 0, 0, 0]);
    bytes.extend_from_slice(&fixed1616(0.1).to_le_bytes());
    bytes.extend_from_slice(&fixed1616(0.0).to_le_bytes());
    bytes.extend_from_slice(&0i32.to_le_bytes());
    bytes.extend_from_slice(&0u32.to_le_bytes());
    bytes.extend_from_slice(&(HORIZONTAL as u16).to_le_bytes());
    bytes.extend_from_slice(&3u16.to_le_bytes());
    bytes.extend_from_slice(&fixed1616(progress).to_le_bytes());
    if include_velocity {
        bytes.extend_from_slice(&28u32.to_le_bytes());
        bytes.extend_from_slice(&9u32.to_le_bytes());
        bytes.extend_from_slice(&0u32.to_le_bytes());
        bytes.extend_from_slice(&[1, 0, 0, 0]);
        bytes.extend_from_slice(&fixed1616(velocity).to_le_bytes());
        bytes.extend_from_slice(&0i32.to_le_bytes());
        bytes.extend_from_slice(&0i32.to_le_bytes());
    }
    bytes
}

unsafe fn augment(event: Event, phase: i64, right: bool) -> Event {
    // SAFETY: Events and CF objects are checked before use and released after posting.
    unsafe {
        let original = CGEventCreateData(ptr::null(), event);
        if original.is_null() {
            return ptr::null();
        }
        let original_length = CFDataGetLength(original) as usize;
        let original_bytes =
            std::slice::from_raw_parts(CFDataGetBytePtr(original), original_length);
        if original_length < 4 || original_bytes[..4] != [0, 0, 0, 2] {
            CFRelease(original);
            return ptr::null();
        }
        let timestamp = {
            let timestamp = CGEventGetTimestamp(event);
            if timestamp == 0 {
                mach_absolute_time()
            } else {
                timestamp
            }
        };
        let bytes = payload(phase, right, timestamp);
        let mut serialized = Vec::with_capacity(original_length + 4 + bytes.len());
        serialized.extend_from_slice(original_bytes);
        serialized.extend_from_slice(&(bytes.len() as u16).to_be_bytes());
        serialized.extend_from_slice(&(RAW_IOHID_PAYLOAD as u16).to_be_bytes());
        serialized.extend_from_slice(&bytes);
        let data = CFDataCreate(ptr::null(), serialized.as_ptr(), serialized.len() as isize);
        let result = if data.is_null() {
            ptr::null()
        } else {
            CGEventCreateFromData(ptr::null(), data)
        };
        if !data.is_null() {
            CFRelease(data);
        }
        CFRelease(original);
        result
    }
}

unsafe fn post_pair(dock: Event) -> bool {
    // SAFETY: Events and CF objects are checked before use and released after posting.
    unsafe {
        let companion = CGEventCreate(ptr::null());
        if companion.is_null() {
            CFRelease(dock);
            return false;
        }
        CGEventSetIntegerValueField(companion, EVENT_TYPE, GESTURE_EVENT);
        CGEventPost(SESSION_EVENT_TAP, dock);
        CGEventPost(SESSION_EVENT_TAP, companion);
        CFRelease(dock);
        CFRelease(companion);
        true
    }
}

unsafe fn post_swipe(right: bool, count: usize) -> bool {
    // SAFETY: Events and CF objects are checked before use and released after posting.
    unsafe {
        for _ in 0..count {
            for phase in [BEGAN, CHANGED, ENDED] {
                let plain = make_event(phase, right);
                let augmented = if plain.is_null() {
                    ptr::null()
                } else {
                    augment(plain, phase, right)
                };
                if !plain.is_null() {
                    CFRelease(plain);
                }
                if augmented.is_null() || !post_pair(augmented) {
                    return false;
                }
            }
        }
        true
    }
}

/// Post one complete Dock swipe.
pub(super) fn swipe(right: bool) -> Result<(), &'static str> {
    // SAFETY: The implementation owns and releases its generated CF objects.
    if unsafe { post_swipe(right, 1) } {
        Ok(())
    } else {
        Err("could not create Space gesture")
    }
}

pub(super) fn supported() -> bool {
    let mut buf = [0u8; 32];
    let mut len = buf.len();
    // SAFETY: Buffer and length are valid writable storage for sysctlbyname.
    let status = unsafe {
        libc::sysctlbyname(
            c"kern.osproductversion".as_ptr(),
            buf.as_mut_ptr().cast(),
            &mut len,
            ptr::null_mut(),
            0,
        )
    };
    status == 0
        && std::str::from_utf8(&buf[..len.min(buf.len())])
            .ok()
            .and_then(|s| s.split('.').next())
            .and_then(|s| s.parse::<u32>().ok())
            .is_some_and(|major| major >= 27)
}

#[cfg(test)]
mod tests {
    #[test]
    fn payload_contains_expected_queue_records() {
        let began = super::payload(super::BEGAN, true, 10);
        let ended = super::payload(super::ENDED, true, 10);
        assert_eq!(began.len(), 68);
        assert_eq!(ended.len(), 96);
        assert_eq!(&began[24..28], &1u32.to_le_bytes());
        assert_eq!(&ended[24..28], &2u32.to_le_bytes());
        assert_eq!(&began[64..68], &(-1i32).to_le_bytes());
        assert_eq!(
            &super::payload(super::BEGAN, false, 10)[64..68],
            &1i32.to_le_bytes()
        );
    }
}
