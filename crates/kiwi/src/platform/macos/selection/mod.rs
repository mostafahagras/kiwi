mod accessibility;
mod clipboard;

use objc2_app_kit::NSWorkspace;
use objc2_application_services::AXUIElement;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, clap::ValueEnum, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    Auto,
    Accessibility,
    Copy,
}

#[derive(Serialize, Deserialize, Debug, PartialEq)]
pub(crate) enum Method {
    Accessibility,
    Range,
    Copy,
}

#[derive(Serialize, Deserialize, PartialEq)]
pub(crate) enum Outcome {
    Selected { text: String, method: Method },
    Empty,
    Unsupported,
    Protected,
}

type Capture = Result<Outcome, &'static str>;

fn ensure_front(pid: i32) -> Result<(), &'static str> {
    if NSWorkspace::sharedWorkspace()
        .frontmostApplication()
        .is_some_and(|a| a.processIdentifier() == pid)
    {
        Ok(())
    } else {
        Err("frontmost application changed")
    }
}

fn is_vscode(app: &objc2_app_kit::NSRunningApplication) -> bool {
    app.bundleIdentifier().is_some_and(|id| {
        matches!(
            id.to_string().as_str(),
            "com.microsoft.VSCode" | "com.microsoft.VSCodeInsiders"
        )
    })
}

fn needs_copy(mode: Mode, result: &Outcome) -> bool {
    match mode {
        Mode::Accessibility => false,
        Mode::Auto => matches!(result, Outcome::Unsupported),
        Mode::Copy => !matches!(result, Outcome::Protected | Outcome::Empty),
    }
}

pub(crate) fn capture(mode: Mode) -> Capture {
    objc2::rc::autoreleasepool(|_| {
        if !crate::a11y::is_process_trusted() {
            return Err("Kiwi needs Accessibility permission");
        }
        let app = NSWorkspace::sharedWorkspace()
            .frontmostApplication()
            .ok_or("no frontmost app")?;
        let pid = app.processIdentifier();
        let ax = unsafe { AXUIElement::new_application(pid) };
        unsafe {
            ax.set_messaging_timeout(0.25);
        }
        let mut result = accessibility::read(&ax)?;
        ensure_front(pid)?;
        // Monaco's hidden textarea may report a collapsed range even for Select All.
        let ambiguous = result == Outcome::Empty && is_vscode(&app) && mode != Mode::Accessibility;
        if needs_copy(mode, &result) || ambiguous {
            result = clipboard::copy(&app, &ax)?;
        }
        ensure_front(pid)?;
        Ok(result)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn copy_policy() {
        for mode in [Mode::Auto, Mode::Copy, Mode::Accessibility] {
            assert!(!needs_copy(mode, &Outcome::Protected));
            assert!(!needs_copy(mode, &Outcome::Empty));
        }
        assert!(needs_copy(Mode::Auto, &Outcome::Unsupported));
        assert!(!needs_copy(Mode::Accessibility, &Outcome::Unsupported));
        let selected = Outcome::Selected {
            text: " ".into(),
            method: Method::Range,
        };
        assert!(!needs_copy(Mode::Auto, &selected));
        assert!(needs_copy(Mode::Copy, &selected));
    }
}
