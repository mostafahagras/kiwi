mod search;

use kiwi_core::MenubarAction;
use objc2::rc::Retained;
use objc2_app_kit::{NSApplicationActivationOptions, NSRunningApplication, NSWorkspace};
use objc2_application_services::{AXError, AXUIElement};
use objc2_core_foundation::{CFArray, CFBoolean, CFRetained, CFString, CFType};
use search::{MenuPathCandidate, display_path, match_menu_candidates, normalize_component};
use std::collections::VecDeque;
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

// Limit retained menu data across apps; large or frequently restarted apps
// must not cause the long-running daemon's cache to grow without bound.
const MAX_CACHED_APPS: usize = 32;
const MAX_CACHED_BYTES: usize = 2 * 1024 * 1024;

#[derive(Default)]
struct MenuPathCache {
    entries: VecDeque<(i32, Vec<MenuPathCandidate>, usize)>,
    retained_bytes: usize,
}

impl MenuPathCache {
    fn get(&self, pid: i32) -> Option<&[MenuPathCandidate]> {
        self.entries
            .iter()
            .find(|(cached_pid, _, _)| *cached_pid == pid)
            .map(|(_, paths, _)| paths.as_slice())
    }

    fn insert(&mut self, pid: i32, paths: Vec<MenuPathCandidate>) {
        if let Some(index) = self
            .entries
            .iter()
            .position(|(cached_pid, _, _)| *cached_pid == pid)
        {
            let (_, _, size) = self
                .entries
                .remove(index)
                .expect("matching cache entry exists");
            self.retained_bytes -= size;
        }
        let mut size = paths
            .capacity()
            .saturating_mul(std::mem::size_of::<MenuPathCandidate>());
        for candidate in &paths {
            size = size.saturating_add(
                candidate
                    .path
                    .capacity()
                    .saturating_mul(std::mem::size_of::<String>()),
            );
            for title in &candidate.path {
                size = size.saturating_add(title.capacity());
            }
        }
        if size > MAX_CACHED_BYTES {
            return;
        }
        while self.entries.len() >= MAX_CACHED_APPS
            || self.retained_bytes.saturating_add(size) > MAX_CACHED_BYTES
        {
            let Some((_, _, old_size)) = self.entries.pop_front() else {
                break;
            };
            self.retained_bytes -= old_size;
        }
        self.retained_bytes += size;
        self.entries.push_back((pid, paths, size));
    }
}

static MENU_PATH_CACHE: OnceLock<Mutex<MenuPathCache>> = OnceLock::new();

fn menu_path_cache() -> &'static Mutex<MenuPathCache> {
    MENU_PATH_CACHE.get_or_init(|| Mutex::new(MenuPathCache::default()))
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

    click_candidates(
        menu_path_cache(),
        app.processIdentifier(),
        &app_name,
        &action.item,
        || collect_menu_candidates(&menu_bar, &[], 0),
        |path| click_path(&app_name, &menu_bar, path),
    )
}

fn click_candidates(
    cache: &Mutex<MenuPathCache>,
    pid: i32,
    app_name: &str,
    item: &[String],
    mut refresh: impl FnMut() -> Vec<MenuPathCandidate>,
    mut click: impl FnMut(&[String]) -> Result<(), String>,
) -> Result<(), String> {
    let mut refreshed_candidates = Vec::new();
    for refresh_cache in [false, true] {
        let candidates = if refresh_cache {
            let paths = refresh();
            cache
                .lock()
                .expect("menu path cache lock poisoned")
                .insert(pid, paths.clone());
            paths
        } else {
            cache
                .lock()
                .expect("menu path cache lock poisoned")
                .get(pid)
                .map(<[_]>::to_vec)
                .unwrap_or_default()
        };

        if !candidates.is_empty()
            && let Ok(index) = match_menu_candidates(&candidates, item, true)
            && click(&candidates[index].path).is_ok()
        {
            return Ok(());
        }
        if refresh_cache {
            refreshed_candidates = candidates;
        }
    }

    // An oversized menu may not be cached. Match against the fresh traversal
    // so skipping the cache never loses the original ambiguity or error.
    let index = match_menu_candidates(&refreshed_candidates, item, true)
        .map_err(|error| format!("{error} in '{app_name}'"))?;
    click(&refreshed_candidates[index].path)
}

pub fn show(action: &MenubarAction) -> Result<(), String> {
    let (app, app_name) = resolve_target_app(action.app.as_deref())?;
    focus_app(&app);
    let (menu_bar, entries) = resolve_menu_entries(&app)?;
    show_entry(&app_name, &menu_bar, &entries, &action.item)
}

#[cfg(test)]
mod cache_tests {
    use super::{
        MAX_CACHED_APPS, MAX_CACHED_BYTES, MenuPathCache, MenuPathCandidate, click_candidates,
    };
    use std::cell::Cell;
    use std::sync::Mutex;

    fn paths(title: String) -> Vec<MenuPathCandidate> {
        vec![MenuPathCandidate {
            path: vec![title],
            has_submenu: false,
        }]
    }

    #[test]
    fn cache_evicts_old_entries_and_keeps_recent_app_paths() {
        let mut cache = MenuPathCache::default();
        for pid in 0..=MAX_CACHED_APPS {
            cache.insert(pid as i32, paths(format!("item {pid}")));
        }
        assert!(cache.get(0).is_none(), "oldest app should be evicted");
        assert_eq!(
            cache.get(MAX_CACHED_APPS as i32).expect("newest app")[0].path,
            vec![format!("item {MAX_CACHED_APPS}")]
        );
    }

    #[test]
    fn oversized_menu_is_not_retained() {
        let mut cache = MenuPathCache::default();
        cache.insert(1, paths("small".into()));
        cache.insert(1, paths("x".repeat(MAX_CACHED_BYTES + 1)));
        assert!(
            cache.get(1).is_none(),
            "oversized replacement must not retain stale data"
        );
    }
    #[test]
    fn oversized_menu_still_uses_fresh_candidates() {
        let cache = Mutex::new(MenuPathCache::default());
        let clicks = Cell::new(0);
        let result = click_candidates(
            &cache,
            1,
            "Example",
            &["Copy".into()],
            || {
                vec![MenuPathCandidate {
                    path: vec!["x".repeat(MAX_CACHED_BYTES + 1), "Copy".into()],
                    has_submenu: false,
                }]
            },
            |path| {
                assert_eq!(path.last().map(String::as_str), Some("Copy"));
                clicks.set(clicks.get() + 1);
                Ok(())
            },
        );
        assert!(result.is_ok());
        assert_eq!(clicks.get(), 1);
        assert!(cache.lock().expect("cache lock").get(1).is_none());
    }

    #[test]
    fn oversized_menu_preserves_ambiguity_diagnostic() {
        let cache = Mutex::new(MenuPathCache::default());
        let result = click_candidates(
            &cache,
            1,
            "Example",
            &["Copy".into()],
            || {
                vec![
                    MenuPathCandidate {
                        path: vec!["x".repeat(MAX_CACHED_BYTES + 1), "Copy".into()],
                        has_submenu: false,
                    },
                    MenuPathCandidate {
                        path: vec!["Edit".into(), "Copy".into()],
                        has_submenu: false,
                    },
                ]
            },
            |_| panic!("ambiguous paths must not be clicked"),
        );
        let error = result.expect_err("ambiguous path must fail");
        assert!(error.contains("ambiguous"));
        assert!(error.contains("Edit > Copy"));
        assert!(cache.lock().expect("cache lock").get(1).is_none());
    }
    #[test]
    fn cached_match_is_used_without_refreshing() {
        let mut cached = MenuPathCache::default();
        cached.insert(4, paths("Copy".into()));
        let cache = Mutex::new(cached);
        let clicks = Cell::new(0);
        let result = click_candidates(
            &cache,
            4,
            "Example",
            &["Copy".into()],
            || panic!("a matching cache entry should avoid traversal"),
            |path| {
                assert_eq!(path, &["Copy"]);
                clicks.set(clicks.get() + 1);
                Ok(())
            },
        );
        assert!(result.is_ok());
        assert_eq!(clicks.get(), 1);
    }

    #[test]
    fn stale_cache_refreshes_and_clicks_the_new_path() {
        let mut cached = MenuPathCache::default();
        cached.insert(4, paths("Old".into()));
        let cache = Mutex::new(cached);
        let refreshes = Cell::new(0);
        let result = click_candidates(
            &cache,
            4,
            "Example",
            &["Copy".into()],
            || {
                refreshes.set(refreshes.get() + 1);
                paths("Copy".into())
            },
            |path| {
                assert_eq!(path, &["Copy"]);
                Ok(())
            },
        );
        assert!(result.is_ok());
        assert_eq!(refreshes.get(), 1);
        assert_eq!(
            cache.lock().expect("cache lock").get(4).expect("cached")[0].path,
            vec!["Copy"]
        );
    }
}
