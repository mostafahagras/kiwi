use kiwi_core::Key;
use objc2_app_kit::NSEvent;
use objc2_core_graphics::{CGEvent, CGKeyCode};

pub use kiwi_core::input::IncomingKeyEvent;

pub fn from_cg_code(code: u16, char: Option<char>) -> Option<Key> {
    match code {
        0x35 => Some(Key::Esc),
        0x24 => Some(Key::Enter),
        0x31 => Some(Key::Space),
        0x33 => Some(Key::Backspace),
        0x30 => Some(Key::Tab),
        0x7E => Some(Key::ArrowUp),
        0x7D => Some(Key::ArrowDown),
        0x7B => Some(Key::ArrowLeft),
        0x7C => Some(Key::ArrowRight),
        0x7A => Some(Key::F(1)),
        0x78 => Some(Key::F(2)),
        0x63 => Some(Key::F(3)),
        0x76 => Some(Key::F(4)),
        0x60 => Some(Key::F(5)),
        0x61 => Some(Key::F(6)),
        0x62 => Some(Key::F(7)),
        0x64 => Some(Key::F(8)),
        0x65 => Some(Key::F(9)),
        0x6D => Some(Key::F(10)),
        0x67 => Some(Key::F(11)),
        0x6F => Some(Key::F(12)),
        0x69 => Some(Key::F(13)),
        0x6B => Some(Key::F(14)),
        0x71 => Some(Key::F(15)),
        0x6A => Some(Key::F(16)),
        0x40 => Some(Key::F(17)),
        0x4F => Some(Key::F(18)),
        0x50 => Some(Key::F(19)),
        0x5A => Some(Key::F(20)),
        0x73 => Some(Key::Home),
        0x77 => Some(Key::End),
        0x74 => Some(Key::PageUp),
        0x79 => Some(Key::PageDown),
        0x75 => Some(Key::Delete),

        0x48 => Some(Key::VolumeUp),
        0x49 => Some(Key::VolumeDown),
        0x4A => Some(Key::Mute),

        160 => Some(Key::MissionControl),
        177 => Some(Key::Spotlight),
        176 => Some(Key::Dictation),
        178 => Some(Key::DoNotDisturb),

        _ => {
            if let Some(c) = crate::translate::keycode_to_base_char(code as CGKeyCode) {
                Some(Key::Char(c))
            } else {
                match char {
                    Some(mut c) => {
                        if (1..=26).contains(&(c as u32))
                            && let Some(base_char) = char::from_u32((c as u32 - 1) + 'a' as u32)
                        {
                            c = base_char;
                        }
                        Some(Key::Char(c.to_ascii_lowercase()))
                    }
                    None => None,
                }
            }
        }
    }
}

pub fn get_character_from_event(event: &CGEvent) -> Option<char> {
    let mut actual_length: u64 = 0;
    let mut buf = [0u16; 4];

    // SAFETY: `actual_length` and `buf` are valid writable buffers for the
    // synchronous CoreGraphics call.
    unsafe {
        CGEvent::keyboard_get_unicode_string(
            Some(event),
            buf.len() as u64,
            &mut actual_length,
            buf.as_mut_ptr(),
        );
    }

    if actual_length > 0 {
        String::from_utf16(&buf[..actual_length as usize])
            .ok()
            .and_then(|s| s.chars().next())
    } else {
        None
    }
}

pub fn from_system_defined_event(event: &CGEvent) -> Option<IncomingKeyEvent> {
    let ns_event = NSEvent::eventWithCGEvent(event)?;

    let subtype = ns_event.subtype().0;
    let data1 = ns_event.data1() as i64;
    let data2 = ns_event.data2() as i64;
    decode_system_defined_event(subtype, data1, data2)
}

pub(crate) fn decode_system_defined_event(
    subtype: i16,
    data1: i64,
    data2: i64,
) -> Option<IncomingKeyEvent> {
    // Empirically observed on macOS 26.6.2 with SIP enabled. Match the full
    // payload so unrelated subtype 16/17 system events remain untouched.
    match (subtype, data1, data2) {
        (16, 0, 0) => return Some(IncomingKeyEvent::OneShot(Key::Power)),
        (17, 0, 0) => return Some(IncomingKeyEvent::OneShot(Key::Accessibility)),
        _ => {}
    }

    // Subtype 8 is for aux control buttons / media keys.
    if subtype != 8 {
        return None;
    }

    let key_type = ((data1 >> 16) & 0xFFFF) as i32;
    let key_state = (data1 & 0xFF00) as i32;
    let is_down = match key_state {
        0xA00 => true,
        0xB00 => false,
        _ => return None,
    };

    let key = match key_type {
        0 => Key::VolumeUp,
        1 => Key::VolumeDown,
        2 => Key::BrightnessUp,
        3 => Key::BrightnessDown,
        7 => Key::Mute,
        16 => Key::PlayPause,
        17 => Key::NextTrack,
        18 => Key::PrevTrack,
        21 => Key::KeyboardBrightnessUp,
        22 => Key::KeyboardBrightnessDown,
        _ => return None,
    };

    Some(IncomingKeyEvent::Transition {
        key,
        transition: if is_down {
            kiwi_core::input::KeyTransition::Down
        } else {
            kiwi_core::input::KeyTransition::Up
        },
    })
}
