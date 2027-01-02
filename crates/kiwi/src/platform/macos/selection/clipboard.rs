use super::{Capture, Method, Outcome, Target, accessibility};
use objc2::{rc::Retained, runtime::ProtocolObject};
use objc2_app_kit::{
    NSPasteboard, NSPasteboardItem, NSPasteboardTypeString, NSPasteboardWriting,
    NSRunningApplication,
};
use objc2_application_services::{AXError, AXUIElement};
use objc2_core_foundation::CFString;
use objc2_foundation::NSArray;
use std::time::{Duration, Instant};

type Items = Retained<NSArray<ProtocolObject<dyn NSPasteboardWriting>>>;

fn snapshot(board: &NSPasteboard) -> Result<Items, &'static str> {
    let mut items = Vec::new();
    if let Some(original) = board.pasteboardItems() {
        for item in original.iter() {
            let clone = NSPasteboardItem::new();
            for ty in item.types().iter() {
                let data = item
                    .dataForType(&ty)
                    .ok_or("cannot snapshot clipboard data")?;
                if !clone.setData_forType(&data, &ty) {
                    return Err("cannot preserve clipboard format");
                }
            }
            items.push(ProtocolObject::from_retained(clone));
        }
    } else if board.types().is_some_and(|t| t.count() > 0) {
        return Err("cannot access clipboard items");
    }
    Ok(NSArray::from_retained_slice(&items))
}

pub(super) fn copy(app: &NSRunningApplication, ax: &AXUIElement, target: Target) -> Capture {
    // Independent CLI processes and the daemon share this advisory lock.
    let path = crate::control::default_socket_path()
        .map_err(|_| "missing home directory")?
        .with_extension("selection.lock");
    std::fs::create_dir_all(path.parent().unwrap()).map_err(|_| "cannot create Kiwi directory")?;
    let lock = std::fs::File::options()
        .create(true)
        .append(true)
        .open(path)
        .map_err(|_| "cannot open selection lock")?;
    lock.try_lock()
        .map_err(|_| "another selection capture is running")?;
    // A non-activating panel receives keyboard events but does not own the menu bar.
    let menu = if target.panel.is_some() {
        None
    } else {
        crate::menubar_items::copy_item(app)
    };
    if matches!(menu, Some((_, false))) {
        return Ok(Outcome::Empty);
    }
    let board = NSPasteboard::generalPasteboard();
    let before = board.changeCount();
    let saved = snapshot(&board)?;
    let current = accessibility::read(ax)?;
    if current == Outcome::Protected || (current == Outcome::Empty && !super::is_vscode(app)) {
        return Ok(current);
    }
    target.check()?;
    if board.changeCount() != before {
        return Err("clipboard changed during snapshot");
    }
    if let Some((item, _)) = menu {
        if unsafe { item.perform_action(&CFString::from_static_str("AXPress")) } != AXError::Success
        {
            return Err("Copy menu action failed");
        }
    } else {
        let shortcut =
            kiwi_config::parse_keybinding_str("cmd+c").map_err(|_| "invalid Copy shortcut")?;
        crate::input::send_key_combination(&shortcut);
    }
    let start = Instant::now();
    let copied = loop {
        let current = board.changeCount();
        if current != before {
            break current;
        }
        if start.elapsed() >= Duration::from_millis(500) {
            return Ok(Outcome::Unsupported);
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    // A different app may have copied after taking focus. Never restore over it.
    target.check()?;
    let whole_line = super::is_vscode(app)
        && board
            .dataForType(objc2_foundation::ns_string!("org.chromium.web-custom-data"))
            .is_some_and(|data| copied_empty_line(&data.to_vec()));
    let text = board
        .stringForType(unsafe { NSPasteboardTypeString })
        .map(|s| s.to_string());
    if board.changeCount() != copied {
        return Err("clipboard changed during capture");
    }
    board.clearContents();
    if saved.count() > 0 && !board.writeObjects(&saved) {
        return Err("clipboard restoration failed");
    }
    if whole_line {
        return Ok(Outcome::Empty);
    }
    Ok(match text {
        Some(text) if text.is_empty() => Outcome::Empty,
        Some(text) => Outcome::Selected {
            text,
            method: Method::Copy,
        },
        None => Outcome::Unsupported,
    })
}

// VS Code stores editor metadata in Chromium's binary custom data as UTF-16LE JSON.
// Inspect only the flag, without decoding the surrounding binary envelope.
fn copied_empty_line(data: &[u8]) -> bool {
    let flag: Vec<_> =
        r#""isFromEmptySelection":true"#.encode_utf16().flat_map(u16::to_le_bytes).collect();
    data.windows(flag.len()).any(|w| w == flag)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ignores_line_copies_only_when_flagged() {
        for flag in [true, false] {
            let json = format!(r#"{{"isFromEmptySelection":{flag}}}"#);
            let data: Vec<_> = json.encode_utf16().flat_map(u16::to_le_bytes).collect();
            assert_eq!(copied_empty_line(&data), flag);
        }
        assert!(!copied_empty_line(&[]));
    }

    #[test]
    fn preserves_multiple_items_and_formats() {
        use objc2_foundation::{NSData, ns_string};
        objc2::rc::autoreleasepool(|_| {
            let board = NSPasteboard::pasteboardWithUniqueName();
            let mut items = vec![];
            for text in [ns_string!("  🥝\n"), ns_string!("second")] {
                let item = NSPasteboardItem::new();
                assert!(item.setString_forType(text, unsafe { NSPasteboardTypeString }));
                assert!(
                    item.setData_forType(
                        &NSData::with_bytes(&[0, 255]),
                        ns_string!("org.kiwi.test")
                    )
                );
                items.push(ProtocolObject::from_retained(item));
            }
            assert!(board.writeObjects(&NSArray::from_retained_slice(&items)));
            let saved = snapshot(&board).unwrap();
            board.clearContents();
            assert!(board.writeObjects(&saved));
            let restored = board.pasteboardItems().unwrap();
            assert_eq!(restored.count(), 2);
            assert_eq!(
                restored
                    .objectAtIndex(0)
                    .stringForType(unsafe { NSPasteboardTypeString })
                    .unwrap()
                    .to_string(),
                "  🥝\n"
            );
            assert_eq!(
                restored
                    .objectAtIndex(1)
                    .dataForType(ns_string!("org.kiwi.test"))
                    .unwrap()
                    .to_vec(),
                [0, 255]
            );
            board.clearContents();
        });
    }
}
