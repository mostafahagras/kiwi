mod decode;
mod keycodes;

#[cfg(test)]
pub(crate) use decode::decode_system_defined_event;
pub use decode::{
    IncomingKeyEvent, from_cg_code, from_system_defined_event, get_character_from_event,
};
pub use keycodes::key_to_cg_keycode;

use kiwi_parser::{Key, KeyBinding, Modifiers};
use objc2_app_kit::{NSEvent, NSEventModifierFlags, NSEventType};
use objc2_core_foundation::{CFRetained, CGPoint};
use objc2_core_graphics::{
    CGEvent, CGEventField, CGEventFlags, CGEventSource, CGEventSourceStateID, CGEventTapLocation,
    CGEventType, CGMouseButton,
};
use objc2_foundation::NSPoint;
use std::cell::RefCell;
use std::ffi::c_int;
use std::time::Duration;
use tracing::info;

pub const USER_DATA: i64 = 0x6B697769; // "kiwi" in hexadecimal

thread_local! {
    static EVENT_SOURCE: RefCell<Option<CFRetained<CGEventSource>>> = const { RefCell::new(None) };
}

// Empirically observed on physical Mission Control/Spotlight function-row
// events on macOS 26.6.2: SecondaryFn plus the 0x100 hardware event bit.
const VIRTUAL_FUNCTION_ROW_FLAGS: u64 = 0x800100;

pub fn modifiers_from_cg_flags(flags: CGEventFlags) -> Modifiers {
    let mut result = Modifiers::NONE;
    if flags.contains(CGEventFlags::MaskShift) {
        result |= Modifiers::SHIFT;
    }
    if flags.contains(CGEventFlags::MaskControl) {
        result |= Modifiers::CONTROL;
    }
    if flags.contains(CGEventFlags::MaskAlternate) {
        result |= Modifiers::OPTION;
    }
    if flags.contains(CGEventFlags::MaskCommand) {
        result |= Modifiers::COMMAND;
    }
    if flags.contains(CGEventFlags::MaskSecondaryFn) {
        result |= Modifiers::FUNCTION;
    }
    result
}

pub fn modifiers_for_key(flags: CGEventFlags, key: &Key) -> Modifiers {
    let mut modifiers = modifiers_from_cg_flags(flags);
    if matches!(
        key,
        Key::MissionControl
            | Key::Spotlight
            | Key::Dictation
            | Key::DoNotDisturb
            | Key::ArrowUp
            | Key::ArrowDown
            | Key::ArrowLeft
            | Key::ArrowRight
    ) {
        // These physical controls carry SecondaryFn as a hardware artifact. Their
        // logical binding is the key alone, not fn+key.
        modifiers.remove(Modifiers::FUNCTION);
    }
    modifiers
}

fn get_event_source() -> CFRetained<CGEventSource> {
    EVENT_SOURCE.with(|slot| {
        let mut guard = slot.borrow_mut();
        guard
            .get_or_insert_with(|| {
                CGEventSource::new(CGEventSourceStateID::CombinedSessionState)
                    .expect("Failed to create CGEventSource")
            })
            .clone()
    })
}

fn modifiers_to_cg_flags(modifiers: Modifiers) -> CGEventFlags {
    let mut flags = CGEventFlags::empty();
    if modifiers.contains(Modifiers::SHIFT) {
        flags |= CGEventFlags::MaskShift;
    }
    if modifiers.contains(Modifiers::CONTROL) {
        flags |= CGEventFlags::MaskControl;
    }
    if modifiers.contains(Modifiers::OPTION) {
        flags |= CGEventFlags::MaskAlternate;
    }
    if modifiers.contains(Modifiers::COMMAND) {
        flags |= CGEventFlags::MaskCommand;
    }
    if modifiers.contains(Modifiers::FUNCTION) {
        flags |= CGEventFlags::MaskSecondaryFn;
    }
    flags
}

fn modifiers_to_ns_flags(modifiers: Modifiers) -> u64 {
    let mut flags = 0_u64;
    if modifiers.contains(Modifiers::SHIFT) {
        flags |= 1 << 17;
    }
    if modifiers.contains(Modifiers::CONTROL) {
        flags |= 1 << 18;
    }
    if modifiers.contains(Modifiers::OPTION) {
        flags |= 1 << 19;
    }
    if modifiers.contains(Modifiers::COMMAND) {
        flags |= 1 << 20;
    }
    if modifiers.contains(Modifiers::FUNCTION) {
        flags |= 1 << 23;
    }
    flags
}

fn media_keycode(key: &Key) -> Option<c_int> {
    match key {
        Key::VolumeUp => Some(0),
        Key::VolumeDown => Some(1),
        Key::BrightnessUp => Some(2),
        Key::BrightnessDown => Some(3),
        Key::KeyboardBrightnessUp => Some(21),
        Key::KeyboardBrightnessDown => Some(22),
        Key::Mute => Some(7),
        Key::PlayPause => Some(16),
        Key::NextTrack => Some(17),
        Key::PrevTrack => Some(18),
        _ => None,
    }
}

fn press_media_key(media_keycode: c_int, modifiers: Modifiers) {
    for is_down in [true, false] {
        let key_state_bits = if is_down { 0xA00 } else { 0xB00 };
        let data1 = (media_keycode << 16) | key_state_bits;
        let flags = NSEventModifierFlags::from_bits_retain(modifiers_to_ns_flags(modifiers) as _);

        let Some(ns_event) = NSEvent::otherEventWithType_location_modifierFlags_timestamp_windowNumber_context_subtype_data1_data2(
            NSEventType::SystemDefined,
            NSPoint::new(0.0, 0.0),
            flags,
            0.0,
            0,
            None,
            8,
            data1 as isize,
            -1,
        ) else {
            continue;
        };

        if let Some(cg_event) = ns_event.CGEvent() {
            CGEvent::set_integer_value_field(
                Some(&cg_event),
                CGEventField::EventSourceUserData,
                USER_DATA,
            );
            CGEvent::post(CGEventTapLocation::HIDEventTap, Some(&cg_event));
        }
    }
}

fn virtual_function_row_flags(modifiers: Modifiers) -> u64 {
    VIRTUAL_FUNCTION_ROW_FLAGS | modifiers_to_cg_flags(modifiers).bits()
}

fn press_virtual_key(code: u16, modifiers: Modifiers) {
    let flags = CGEventFlags::from_bits_retain(virtual_function_row_flags(modifiers));
    for is_down in [true, false] {
        let Some(event) = CGEvent::new_keyboard_event(None, code, is_down) else {
            continue;
        };
        CGEvent::set_flags(Some(&event), flags);
        CGEvent::set_integer_value_field(
            Some(&event),
            CGEventField::EventSourceUserData,
            USER_DATA,
        );
        CGEvent::post(CGEventTapLocation::HIDEventTap, Some(&event));
    }
}

fn press_one_shot_system_event(subtype: i16, modifiers: Modifiers) {
    // Empirically derived from physical events captured on macOS 26.6.2
    // with SIP enabled. Power and Accessibility are single type-14 events,
    // not down/up pairs. Runtime behavior requires manual validation.
    let flags = NSEventModifierFlags::from_bits_retain(modifiers_to_ns_flags(modifiers) as _);
    let Some(ns_event) = NSEvent::otherEventWithType_location_modifierFlags_timestamp_windowNumber_context_subtype_data1_data2(
        NSEventType::SystemDefined,
        NSPoint::new(0.0, 0.0),
        flags,
        0.0,
        0,
        None,
        subtype,
        0,
        0,
    ) else {
        return;
    };

    if let Some(cg_event) = ns_event.CGEvent() {
        CGEvent::set_integer_value_field(
            Some(&cg_event),
            CGEventField::EventSourceUserData,
            USER_DATA,
        );
        CGEvent::post(CGEventTapLocation::HIDEventTap, Some(&cg_event));
    }
}

fn one_shot_system_event_subtype(key: &Key) -> Option<i16> {
    match key {
        Key::Power => Some(16),
        Key::Accessibility => Some(17),
        _ => None,
    }
}

fn is_virtual_system_key(key: &Key) -> bool {
    matches!(
        key,
        Key::MissionControl | Key::Spotlight | Key::Dictation | Key::DoNotDisturb
    )
}

pub fn send_key_combination(combo: &KeyBinding) {
    if let Some(code) = media_keycode(&combo.key) {
        press_media_key(code, combo.modifiers);
        return;
    }

    if is_virtual_system_key(&combo.key) {
        press_virtual_key(key_to_cg_keycode(&combo.key) as u16, combo.modifiers);
        return;
    }

    if let Some(subtype) = one_shot_system_event_subtype(&combo.key) {
        press_one_shot_system_event(subtype, combo.modifiers);
        return;
    }

    let keycode = key_to_cg_keycode(&combo.key);
    let flags = modifiers_to_cg_flags(combo.modifiers);
    let source = get_event_source();

    // Key Down
    if let Some(event) = CGEvent::new_keyboard_event(Some(&source), keycode, true) {
        CGEvent::set_flags(Some(&event), flags);
        CGEvent::set_integer_value_field(
            Some(&event),
            CGEventField::EventSourceUserData,
            USER_DATA,
        );
        CGEvent::post(CGEventTapLocation::HIDEventTap, Some(&event));
    }

    // Sufficient duration for the app to register the key down
    std::thread::sleep(Duration::from_millis(10));

    // Key Up
    if let Some(event) = CGEvent::new_keyboard_event(Some(&source), keycode, false) {
        CGEvent::set_flags(Some(&event), flags);
        CGEvent::set_integer_value_field(
            Some(&event),
            CGEventField::EventSourceUserData,
            USER_DATA,
        );
        CGEvent::post(CGEventTapLocation::HIDEventTap, Some(&event));
    }
}

pub fn type_unicode_string(text: &str) {
    info!("Typing unicode string: {text}");
    let utf16: Vec<u16> = text.encode_utf16().collect();
    for event in [
        CGEvent::new_keyboard_event(None, 0, true),
        CGEvent::new_keyboard_event(None, 0, false),
    ]
    .into_iter()
    .flatten()
    {
        CGEvent::set_integer_value_field(
            Some(&event),
            CGEventField::EventSourceUserData,
            USER_DATA,
        );
        // SAFETY: `utf16` stays alive for the duration of this synchronous C call.
        unsafe {
            CGEvent::keyboard_set_unicode_string(Some(&event), utf16.len() as _, utf16.as_ptr());
        }
        CGEvent::set_flags(Some(&event), CGEventFlags::empty());
        CGEvent::post(CGEventTapLocation::HIDEventTap, Some(&event));
    }
}

pub fn click(point: CGPoint) {
    let source = get_event_source();

    // Mouse Down
    if let Some(event) = CGEvent::new_mouse_event(
        Some(&source),
        CGEventType::LeftMouseDown,
        point,
        CGMouseButton::Left,
    ) {
        CGEvent::set_integer_value_field(
            Some(&event),
            CGEventField::EventSourceUserData,
            USER_DATA,
        );
        CGEvent::post(CGEventTapLocation::HIDEventTap, Some(&event));
    }

    std::thread::sleep(Duration::from_millis(30));

    // Mouse Up
    if let Some(event) = CGEvent::new_mouse_event(
        Some(&source),
        CGEventType::LeftMouseUp,
        point,
        CGMouseButton::Left,
    ) {
        CGEvent::set_integer_value_field(
            Some(&event),
            CGEventField::EventSourceUserData,
            USER_DATA,
        );
        CGEvent::post(CGEventTapLocation::HIDEventTap, Some(&event));
    }
}

#[cfg(test)]
mod tests {
    use super::{
        IncomingKeyEvent, VIRTUAL_FUNCTION_ROW_FLAGS, decode_system_defined_event, from_cg_code,
        modifiers_for_key, modifiers_from_cg_flags, modifiers_to_cg_flags, modifiers_to_ns_flags,
        one_shot_system_event_subtype, virtual_function_row_flags,
    };
    use kiwi_parser::{Key, Modifiers};
    use objc2_core_graphics::CGEventFlags;

    #[test]
    fn function_modifier_round_trips_with_cg_flags() {
        let flags = modifiers_to_cg_flags(Modifiers::FUNCTION);
        assert!(flags.contains(CGEventFlags::MaskSecondaryFn));

        let parsed = modifiers_from_cg_flags(CGEventFlags::MaskSecondaryFn);
        assert!(parsed.contains(Modifiers::FUNCTION));
    }

    #[test]
    fn function_modifier_sets_ns_flag() {
        assert_ne!(modifiers_to_ns_flags(Modifiers::FUNCTION) & (1 << 23), 0);
    }

    #[test]
    fn decodes_virtual_function_row_keycodes() {
        assert_eq!(from_cg_code(160, None), Some(Key::MissionControl));
        assert_eq!(from_cg_code(177, None), Some(Key::Spotlight));
        assert_eq!(from_cg_code(176, None), Some(Key::Dictation));
        assert_eq!(from_cg_code(178, None), Some(Key::DoNotDisturb));
    }

    #[test]
    fn strips_hardware_fn_artifact_from_virtual_function_row_keys() {
        let flags = CGEventFlags::MaskSecondaryFn | CGEventFlags::MaskCommand;
        let special = modifiers_for_key(flags, &Key::Spotlight);
        assert_eq!(special, Modifiers::COMMAND);

        let ordinary = modifiers_for_key(flags, &Key::Char('a'));
        assert!(ordinary.contains(Modifiers::FUNCTION));
        assert!(ordinary.contains(Modifiers::COMMAND));
    }

    #[test]
    fn strips_hardware_fn_artifact_from_arrow_keys() {
        let flags = CGEventFlags::MaskSecondaryFn | CGEventFlags::MaskShift;

        for key in [
            Key::ArrowUp,
            Key::ArrowDown,
            Key::ArrowLeft,
            Key::ArrowRight,
        ] {
            assert_eq!(modifiers_for_key(flags, &key), Modifiers::SHIFT);
        }
    }

    #[test]
    fn decodes_exact_power_and_accessibility_payloads_as_one_shots() {
        assert_eq!(
            decode_system_defined_event(16, 0, 0),
            Some(IncomingKeyEvent::OneShot(Key::Power))
        );
        assert_eq!(
            decode_system_defined_event(17, 0, 0),
            Some(IncomingKeyEvent::OneShot(Key::Accessibility))
        );

        assert_eq!(decode_system_defined_event(16, 1, 0), None);
        assert_eq!(decode_system_defined_event(16, 0, 1), None);
        assert_eq!(decode_system_defined_event(17, 1, 0), None);
        assert_eq!(decode_system_defined_event(17, 0, 1), None);
    }

    #[test]
    fn maps_one_shot_system_event_synthesis_subtypes() {
        assert_eq!(one_shot_system_event_subtype(&Key::Power), Some(16));
        assert_eq!(one_shot_system_event_subtype(&Key::Accessibility), Some(17));
        assert_eq!(one_shot_system_event_subtype(&Key::Spotlight), None);
    }

    #[test]
    fn virtual_function_row_synthesis_combines_physical_and_requested_flags() {
        let flags = virtual_function_row_flags(Modifiers::COMMAND | Modifiers::OPTION);
        assert_eq!(
            flags & VIRTUAL_FUNCTION_ROW_FLAGS,
            VIRTUAL_FUNCTION_ROW_FLAGS
        );
        assert_ne!(flags & CGEventFlags::MaskCommand.bits(), 0);
        assert_ne!(flags & CGEventFlags::MaskAlternate.bits(), 0);
    }
}
