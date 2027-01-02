use crate::cli::LogArgs;
use crate::cli::error::{CliError, CliResult};
use crate::control::{ControlState, default_socket_path, spawn_control_server};
use crate::event_tap::{CGEventTap, CGEventType, CallbackResult, SYSTEM_DEFINED_EVENT_TYPE};
use crate::input::{
    IncomingKeyEvent, USER_DATA, from_cg_code, from_system_defined_event, get_character_from_event,
};
use crate::runtime::DaemonRuntime;
use crate::window::focused::init_focus_observer;
use crate::{a11y, input, load_config_from_path, menubar, resolve_config_path, translate};
use objc2_app_kit::NSApplication;
use objc2_core_foundation::{CFRunLoop, kCFRunLoopCommonModes};
use objc2_core_graphics::{
    CGEvent, CGEventField, CGEventTapLocation, CGEventTapOptions, CGEventTapPlacement,
};
use objc2_foundation::MainThreadMarker;
use std::path::{Path, PathBuf};
use std::thread;
use tracing::info;

pub fn run_daemon(config_path_override: Option<PathBuf>, log_args: LogArgs) -> CliResult<()> {
    init_tracing(log_args);

    let config_path = resolve_config_path(config_path_override)
        .map_err(|e| CliError::new(format!("configuration file not found: {e}")))?;
    let config_path = config_path.canonicalize().map_err(|e| {
        CliError::new(format!(
            "failed to resolve config path {}: {e}",
            config_path.display()
        ))
    })?;

    let ready = load_config_from_path(&config_path).map_err(|e| {
        CliError::new(format!(
            "failed to load config {}: {e:?}",
            config_path.display()
        ))
    })?;

    let config = ready.config;
    let cwd = resolve_process_cwd(&config.cwd, &config_path)?;
    std::env::set_current_dir(&cwd).map_err(|e| {
        CliError::new(format!(
            "failed to set working directory to {}: {e}",
            cwd.display()
        ))
    })?;

    let mtm = MainThreadMarker::new().expect("Must run on main thread");
    let app = NSApplication::sharedApplication(mtm);

    if !a11y::is_process_trusted() {
        return Err(CliError::new(
            "Please grant accessibility permissions before running kiwi daemon",
        ));
    }

    crate::window::focused::set_cursor_follows_focus(config.cursor_follows_focus);
    thread::spawn(init_focus_observer);

    if let Some(layout_id) = &config.layout {
        println!("Setting layout to: {layout_id}");
        translate::set_layout(layout_id);
    }

    let menubar_config = config.menubar;
    // The runtime owns compiled bindings; the parsed configuration is no longer needed.
    let auto_reload = config.auto_reload;
    drop(config);
    let runtime = DaemonRuntime::new(ready.bindings.into_hotkey_manager(), config_path.clone());
    runtime.initialize_shell();
    runtime.start().map_err(CliError::new)?;
    crate::layer_timer::init(runtime.clone());
    menubar::init(menubar_config, runtime.clone());
    runtime.set_auto_reload(auto_reload);
    let runtime_ref = runtime.clone();

    let control_state = ControlState {
        runtime,
        socket_path: default_socket_path()?,
    };
    spawn_control_server(control_state)?;

    let tap = CGEventTap::new(
        CGEventTapLocation::HIDEventTap,
        CGEventTapPlacement::HeadInsertEventTap,
        CGEventTapOptions::Default,
        vec![
            CGEventType::KeyDown,
            CGEventType::KeyUp,
            CGEventType::FlagsChanged,
            CGEventType::MouseMoved,
            CGEventType::LeftMouseDown,
            CGEventType::RightMouseDown,
            CGEventType::OtherMouseDown,
            CGEventType::LeftMouseDragged,
            CGEventType::RightMouseDragged,
            CGEventType::OtherMouseDragged,
            SYSTEM_DEFINED_EVENT_TYPE,
        ],
        move |_proxy, type_, event| {
            let user_data =
                CGEvent::integer_value_field(Some(event), CGEventField::EventSourceUserData);
            if user_data == USER_DATA {
                return CallbackResult::Keep;
            }

            if matches!(
                type_,
                CGEventType::MouseMoved
                    | CGEventType::LeftMouseDown
                    | CGEventType::RightMouseDown
                    | CGEventType::OtherMouseDown
                    | CGEventType::LeftMouseDragged
                    | CGEventType::RightMouseDragged
                    | CGEventType::OtherMouseDragged
            ) {
                crate::window::focused::record_mouse_input();
                return CallbackResult::Keep;
            }
            if type_ == CGEventType::FlagsChanged {
                crate::window::focused::record_modifier_input();
                return CallbackResult::Keep;
            }
            if type_ == CGEventType::KeyDown {
                crate::window::focused::record_keyboard_input();
            }
            let flags = CGEvent::flags(Some(event));
            let incoming = match type_ {
                CGEventType::KeyDown | CGEventType::KeyUp => {
                    let key_code = CGEvent::integer_value_field(
                        Some(event),
                        CGEventField::KeyboardEventKeycode,
                    );
                    let char = get_character_from_event(event);
                    let key = match from_cg_code(key_code as u16, char) {
                        Some(k) => k,
                        None => return CallbackResult::Keep,
                    };
                    IncomingKeyEvent::Transition {
                        key,
                        transition: if matches!(type_, CGEventType::KeyDown) {
                            kiwi_core::input::KeyTransition::Down
                        } else {
                            kiwi_core::input::KeyTransition::Up
                        },
                    }
                }
                SYSTEM_DEFINED_EVENT_TYPE => match from_system_defined_event(event) {
                    Some(event) => event,
                    None => return CallbackResult::Keep,
                },
                _ => return CallbackResult::Keep,
            };

            let key = match &incoming {
                IncomingKeyEvent::Transition { key, .. } | IncomingKeyEvent::OneShot(key) => key,
            };

            let modifiers = input::modifiers_for_key(flags, key);
            let app_name = crate::window::get_focused_app();
            if runtime_ref.process_input(incoming, modifiers, &app_name) {
                CallbackResult::Drop
            } else {
                CallbackResult::Keep
            }
        },
    )
    .map_err(|_| CliError::new("Failed to create event tap. Check permissions."))?;

    let source =
        objc2_core_foundation::CFMachPort::new_run_loop_source(None, Some(tap.mach_port()), 0)
            .ok_or_else(|| CliError::new("Failed to create runloop source"))?;

    let runloop =
        CFRunLoop::current().ok_or_else(|| CliError::new("Failed to get current runloop"))?;
    runloop.add_source(Some(&source), unsafe { kCFRunLoopCommonModes });

    info!("Kiwi is running...");
    tap.enable();
    app.run();

    Ok(())
}

fn resolve_process_cwd(raw: &str, config_path: &Path) -> CliResult<PathBuf> {
    let expanded = expand_config_path_variables(raw, |name| std::env::var(name).ok())?;
    let path = PathBuf::from(expanded);

    if path.is_absolute() {
        Ok(path)
    } else {
        Ok(config_path
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .join(path))
    }
}

fn expand_config_path_variables(
    raw: &str,
    mut lookup: impl FnMut(&str) -> Option<String>,
) -> CliResult<String> {
    expand_path_variables(raw, |name| {
        if name == "KIWI" {
            lookup("HOME").map(|home| format!("{home}/.kiwi"))
        } else {
            lookup(name)
        }
    })
}

fn expand_path_variables(
    raw: &str,
    mut lookup: impl FnMut(&str) -> Option<String>,
) -> CliResult<String> {
    let chars: Vec<char> = raw.chars().collect();
    let mut expanded = String::with_capacity(raw.len());
    let mut index = 0;

    while index < chars.len() {
        if chars[index] != '$' {
            expanded.push(chars[index]);
            index += 1;
            continue;
        }

        let start = index;
        index += 1;
        let name = if chars.get(index) == Some(&'{') {
            index += 1;
            let name_start = index;
            while index < chars.len() && chars[index] != '}' {
                index += 1;
            }
            if index == chars.len() {
                return Err(CliError::new(format!(
                    "invalid cwd '{raw}': unclosed variable starting at byte {start}"
                )));
            }
            let name: String = chars[name_start..index].iter().collect();
            index += 1;
            name
        } else {
            let name_start = index;
            while index < chars.len()
                && (chars[index].is_ascii_alphanumeric() || chars[index] == '_')
            {
                index += 1;
            }
            if name_start == index {
                expanded.push('$');
                continue;
            }
            chars[name_start..index].iter().collect()
        };

        if name.is_empty() {
            return Err(CliError::new(format!(
                "invalid cwd '{raw}': environment variable name cannot be empty"
            )));
        }
        let value = lookup(&name).ok_or_else(|| {
            CliError::new(format!(
                "cannot resolve cwd '{raw}': environment variable ${name} is not set"
            ))
        })?;
        expanded.push_str(&value);
    }

    Ok(expanded)
}

fn init_tracing(log_args: LogArgs) {
    let env = if log_args.quiet {
        tracing_subscriber::EnvFilter::new("error")
    } else if log_args.trace {
        tracing_subscriber::EnvFilter::new("trace")
    } else if log_args.debug {
        tracing_subscriber::EnvFilter::new("debug")
    } else {
        tracing_subscriber::EnvFilter::try_from_default_env()
            .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info"))
    };

    let _ = tracing_subscriber::fmt().with_env_filter(env).try_init();
}

#[cfg(test)]
mod tests {
    use super::{expand_config_path_variables, expand_path_variables, resolve_process_cwd};
    use std::path::{Path, PathBuf};

    #[test]
    fn expands_plain_and_braced_variables() {
        let result = expand_path_variables("$HOME/${PROJECT}", |name| match name {
            "HOME" => Some("/Users/test".into()),
            "PROJECT" => Some("code".into()),
            _ => None,
        })
        .expect("variables should expand");

        assert_eq!(result, "/Users/test/code");
    }

    #[test]
    fn undefined_variables_are_errors() {
        assert!(expand_path_variables("$MISSING", |_| None).is_err());
    }

    #[test]
    fn relative_cwd_is_relative_to_config_directory() {
        let path = resolve_process_cwd("projects", Path::new("/tmp/.kiwi/config.toml"))
            .expect("cwd should resolve");
        assert_eq!(path, PathBuf::from("/tmp/.kiwi/projects"));
    }

    #[test]
    fn kiwi_is_a_builtin_alias_for_home_dot_kiwi() {
        let expanded = expand_config_path_variables("$KIWI", |name| match name {
            "HOME" => Some("/Users/test".into()),
            "KIWI" => Some("/should/not/be/used".into()),
            _ => None,
        })
        .expect("$KIWI should resolve");

        assert_eq!(expanded, "/Users/test/.kiwi");
    }
}
