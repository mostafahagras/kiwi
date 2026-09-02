mod search;

use kiwi_parser::MenubarAction;
use objc2::rc::Retained;
use objc2_app_kit::{NSApplicationActivationOptions, NSRunningApplication, NSWorkspace};
use objc2_application_services::{AXError, AXUIElement};
use objc2_core_foundation::{CFArray, CFBoolean, CFRetained, CFString, CFType};
use search::{MenuPathCandidate, display_path, match_menu_candidates, normalize_component};
use std::collections::HashMap;
use std::ptr::NonNull;
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

const K_AX_ERROR_SUCCESS: AXError = AXError::Success;

#[derive(Debug)]
struct AxElement(CFRetained<AXUIElement>);

impl AxElement {
    fn new(element: CFRetained<AXUIElement>) -> Self {
        Self(element)
    }

    fn as_ptr(&self) -> &AXUIElement {
        &self.0
    }
}

impl Clone for AxElement {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}

#[derive(Debug)]
struct MenuEntry {
    candidate: MenuPathCandidate,
}

static MENU_PATH_CACHE: OnceLock<Mutex<HashMap<i32, Vec<MenuPathCandidate>>>> = OnceLock::new();

fn menu_path_cache() -> &'static Mutex<HashMap<i32, Vec<MenuPathCandidate>>> {
    MENU_PATH_CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn copy_attribute_value(element: &AXUIElement, attribute: &CFString) -> Option<CFRetained<CFType>> {
    let mut value: *const CFType = std::ptr::null();
    let result = unsafe { element.copy_attribute_value(attribute, NonNull::from(&mut value)) };
    if result != K_AX_ERROR_SUCCESS {
        return None;
    }

    // AXUIElementCopyAttributeValue follows the Create rule for its out value.
    NonNull::new(value.cast_mut()).map(|value| unsafe { CFRetained::from_raw(value) })
}

fn ax_get_string(element: &AXUIElement, attribute: &CFString) -> Option<String> {
    copy_attribute_value(element, attribute)?
        .downcast::<CFString>()
        .ok()
        .map(|value| value.to_string())
}

fn ax_role(element: &AxElement) -> Option<String> {
    ax_get_string(element.as_ptr(), &CFString::from_static_str("AXRole"))
}

fn ax_title(element: &AxElement) -> Option<String> {
    ax_get_string(element.as_ptr(), &CFString::from_static_str("AXTitle"))
}

fn ax_parent(element: &AxElement) -> Option<AxElement> {
    copy_attribute_value(element.as_ptr(), &CFString::from_static_str("AXParent"))?
        .downcast::<AXUIElement>()
        .ok()
        .map(AxElement::new)
}

fn ax_children(element: &AxElement) -> Vec<AxElement> {
    let Some(value) =
        copy_attribute_value(element.as_ptr(), &CFString::from_static_str("AXChildren"))
    else {
        return Vec::new();
    };
    let Ok(array) = value.downcast::<CFArray>() else {
        return Vec::new();
    };

    // The AXChildren array contains AXUIElement values. Its untyped CFArray
    // is reinterpreted only after the concrete array type has been checked.
    let array: CFRetained<CFArray<CFType>> = unsafe { CFRetained::cast_unchecked(array) };
    array
        .iter()
        .filter_map(|child| child.downcast::<AXUIElement>().ok().map(AxElement::new))
        .collect()
}

fn ax_is_enabled(element: &AxElement) -> bool {
    copy_attribute_value(element.as_ptr(), &CFString::from_static_str("AXEnabled"))
        .and_then(|value| value.downcast::<CFBoolean>().ok())
        .map(|value| value.value())
        .unwrap_or(true)
}

fn menu_bar(app: &NSRunningApplication) -> Option<AxElement> {
    let pid = app.processIdentifier();
    let ax_app = unsafe { AXUIElement::new_application(pid) };
    copy_attribute_value(&ax_app, &CFString::from_static_str("AXMenuBar"))?
        .downcast::<AXUIElement>()
        .ok()
        .map(AxElement::new)
}

fn collect_menu_entries(
    element: &AxElement,
    breadcrumb: &[String],
    depth: usize,
) -> Vec<MenuEntry> {
    if depth >= 8 {
        return Vec::new();
    }

    let role = ax_role(element).unwrap_or_default();
    if role == "AXSeparator" {
        return Vec::new();
    }

    let title = ax_title(element).unwrap_or_default();
    let mut crumb = breadcrumb.to_vec();
    if !title.is_empty() {
        crumb.push(title.clone());
    }

    let children = ax_children(element);
    let has_submenu = children
        .iter()
        .any(|child| ax_role(child).as_deref() == Some("AXMenu"));
    let mut results = Vec::new();
    if !title.is_empty() {
        results.push(MenuEntry {
            candidate: MenuPathCandidate {
                path: crumb.clone(),
                has_submenu,
            },
        });
    }

    for child in &children {
        results.extend(collect_menu_entries(child, &crumb, depth + 1));
    }

    results
}

fn collect_menu_candidates(
    element: &AxElement,
    breadcrumb: &[String],
    depth: usize,
) -> Vec<MenuPathCandidate> {
    if depth >= 8 {
        return Vec::new();
    }

    let role = ax_role(element).unwrap_or_default();
    if role == "AXSeparator" {
        return Vec::new();
    }

    let title = ax_title(element).unwrap_or_default();
    let mut crumb = breadcrumb.to_vec();
    if !title.is_empty() {
        crumb.push(title);
    }

    let children = ax_children(element);
    let has_submenu = children
        .iter()
        .any(|child| ax_role(child).as_deref() == Some("AXMenu"));
    let mut results = Vec::new();
    if !crumb.is_empty() && crumb.len() > breadcrumb.len() {
        results.push(MenuPathCandidate {
            path: crumb.clone(),
            has_submenu,
        });
    }
    for child in &children {
        results.extend(collect_menu_candidates(child, &crumb, depth + 1));
    }
    results
}

fn find_menu_component(element: &AxElement, target_name: &str) -> Option<AxElement> {
    let title = ax_title(element).unwrap_or_default();

    if !title.is_empty() && normalize_component(&title) == normalize_component(target_name) {
        return Some(element.clone());
    }

    let children = ax_children(element);
    for child in &children {
        let child_role = ax_role(child).unwrap_or_default();
        let child_title = ax_title(child).unwrap_or_default();

        if !child_title.is_empty()
            && normalize_component(&child_title) == normalize_component(target_name)
        {
            return Some(child.clone());
        }

        if (child_role == "AXMenu" || child_title.is_empty())
            && let Some(found) = find_menu_component(child, target_name)
        {
            return Some(found);
        }
    }

    None
}

fn press(element: &AxElement) -> Result<(), String> {
    let press_action = CFString::from_static_str("AXPress");
    let result = unsafe { element.as_ptr().perform_action(&press_action) };
    if result == K_AX_ERROR_SUCCESS {
        Ok(())
    } else {
        Err(format!("AXPress failed with code {:?}", result))
    }
}

fn click_path(app_name: &str, menu_bar: &AxElement, path: &[String]) -> Result<(), String> {
    if path.is_empty() {
        return Err("menu path cannot be empty".into());
    }

    let mut current = menu_bar.clone();
    for (index, component) in path.iter().enumerate() {
        let found = find_menu_component(&current, component).ok_or_else(|| {
            format!(
                "menu component '{}' not found while clicking '{}' in '{app_name}'",
                component,
                display_path(path)
            )
        })?;
        let is_last = index + 1 == path.len();
        if is_last {
            if !ax_is_enabled(&found) {
                return Err(format!(
                    "menu item '{}' is disabled in '{app_name}'",
                    display_path(path)
                ));
            }
            return press(&found).map_err(|e| {
                format!(
                    "failed to click menu item '{}' in '{app_name}': {e}",
                    display_path(path)
                )
            });
        }

        // AX exposes submenu descendants without opening their parent. Keep walking
        // the accessibility tree and press only the final item so `menubar:click`
        // does not visibly open the menu hierarchy.
        current = found;
    }
    unreachable!()
}

fn focus_app(app: &NSRunningApplication) {
    let options = NSApplicationActivationOptions::ActivateAllWindows;
    let _ = app.activateWithOptions(options);
    std::thread::sleep(Duration::from_millis(300));
}

fn resolve_target_app(
    app_name: Option<&str>,
) -> Result<(Retained<NSRunningApplication>, String), String> {
    let workspace = NSWorkspace::sharedWorkspace();
    match app_name {
        Some(target_name) => {
            let target_name = target_name.trim();
            if target_name.is_empty() {
                return Err("app name cannot be empty".into());
            }

            let running_apps = workspace.runningApplications();
            for app in &running_apps {
                if let Some(localized_name) = app.localizedName()
                    && localized_name.to_string().eq_ignore_ascii_case(target_name)
                {
                    return Ok((app.clone(), localized_name.to_string()));
                }
            }

            Err(format!("application '{target_name}' is not running"))
        }
        None => match workspace.frontmostApplication() {
            Some(app) => {
                let name = app
                    .localizedName()
                    .map(|n| n.to_string())
                    .unwrap_or_else(|| "Unknown".to_string());
                Ok((app, name))
            }
            None => Err("could not determine the frontmost application".into()),
        },
    }
}

fn resolve_menu_entries(app: &NSRunningApplication) -> Result<(AxElement, Vec<MenuEntry>), String> {
    let app_name = app
        .localizedName()
        .map(|n| n.to_string())
        .unwrap_or_else(|| "Unknown".to_string());
    let mb = menu_bar(app).ok_or_else(|| format!("could not read menu bar for '{app_name}'"))?;
    let entries = collect_menu_entries(&mb, &[], 0);
    Ok((mb, entries))
}

fn menu_paths(entries: &[MenuEntry]) -> Vec<MenuPathCandidate> {
    entries
        .iter()
        .map(|entry| entry.candidate.clone())
        .collect()
}

fn highlight_leaf(found: &AxElement) -> Result<(), String> {
    let Some(parent) = ax_parent(found) else {
        return Ok(());
    };

    if ax_role(&parent).as_deref() != Some("AXMenu") {
        return Ok(());
    }

    let arr = CFArray::from_objects(&[found.as_ptr()]);
    let arr_cf: &CFType = arr.as_ref();
    let sel_attr = CFString::from_static_str("AXSelectedChildren");
    let err = unsafe { parent.as_ptr().set_attribute_value(&sel_attr, arr_cf) };
    if err == K_AX_ERROR_SUCCESS {
        Ok(())
    } else {
        Err(format!("AXSelectedChildren failed with code {:?}", err))
    }
}

fn show_entry(
    app_name: &str,
    menu_bar: &AxElement,
    entries: &[MenuEntry],
    item: &[String],
) -> Result<(), String> {
    let candidates = menu_paths(entries);
    let idx = match_menu_candidates(&candidates, item, false)
        .map_err(|e| format!("{e} in '{app_name}'"))?;
    let matched = &entries[idx];

    let app_display = app_name.to_string();
    let components = matched.candidate.path.clone();
    if components.is_empty() {
        return Err("menu path cannot be empty".into());
    }

    let mut current_element = menu_bar.clone();
    for (i, comp) in components.iter().enumerate() {
        let found = find_menu_component(&current_element, comp).ok_or_else(|| {
            format!(
                "menu component '{}' not found while showing '{}' in '{app_display}'",
                comp,
                display_path(&matched.candidate.path)
            )
        })?;

        let is_last = i + 1 == components.len();
        if !is_last {
            press(&found).map_err(|e| {
                format!(
                    "failed to open menu component '{}' in '{app_display}': {e}",
                    comp
                )
            })?;
            std::thread::sleep(Duration::from_millis(200));
            current_element = found;
        } else {
            let has_submenu = ax_children(&found)
                .iter()
                .any(|child| ax_role(child).as_deref() == Some("AXMenu"));
            if has_submenu {
                press(&found).map_err(|e| {
                    format!(
                        "failed to open submenu '{}' in '{app_display}': {e}",
                        display_path(&matched.candidate.path)
                    )
                })?;
            } else {
                let _ = highlight_leaf(&found);
            }
        }
    }

    Ok(())
}

pub fn click(action: &MenubarAction) -> Result<(), String> {
    let (app, app_name) = resolve_target_app(action.app.as_deref())?;
    // focus_app(&app);
    let menu_bar =
        menu_bar(&app).ok_or_else(|| format!("could not read menu bar for '{app_name}'"))?;

    // A complete path can be followed directly without enumerating the menu tree.
    // Besides being the common configured form, this also keeps enabled state fresh.
    if action.item.len() > 1 {
        match click_path(&app_name, &menu_bar, &action.item) {
            Ok(()) => return Ok(()),
            Err(error) if error.contains("not found while clicking") => {}
            Err(error) => return Err(error),
        }
    }

    let pid = app.processIdentifier();
    for refresh in [false, true] {
        let candidates = if refresh {
            let paths = collect_menu_candidates(&menu_bar, &[], 0);
            menu_path_cache().lock().unwrap().insert(pid, paths.clone());
            paths
        } else {
            menu_path_cache()
                .lock()
                .unwrap()
                .get(&pid)
                .cloned()
                .unwrap_or_default()
        };

        if candidates.is_empty() {
            continue;
        }
        if let Ok(index) = match_menu_candidates(&candidates, &action.item, true)
            && click_path(&app_name, &menu_bar, &candidates[index].path).is_ok()
        {
            return Ok(());
        }
    }

    let candidates = menu_path_cache()
        .lock()
        .unwrap()
        .get(&pid)
        .cloned()
        .unwrap_or_default();
    let index = match_menu_candidates(&candidates, &action.item, true)
        .map_err(|e| format!("{e} in '{app_name}'"))?;
    click_path(&app_name, &menu_bar, &candidates[index].path)
}

pub fn show(action: &MenubarAction) -> Result<(), String> {
    let (app, app_name) = resolve_target_app(action.app.as_deref())?;
    focus_app(&app);
    let (menu_bar, entries) = resolve_menu_entries(&app)?;
    show_entry(&app_name, &menu_bar, &entries, &action.item)
}
