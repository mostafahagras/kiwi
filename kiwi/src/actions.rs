use crate::runtime::DaemonRuntime;
use kiwi_parser::{Action, Resize, Snap};
use tracing::{debug, error, info};

pub fn execute(runtime: &DaemonRuntime, action: &Action) {
    match action {
        Action::Shell(command) => {
            info!("Executing shell command: {command}");
            crate::shell_runtime::execute_user_command(command);
        }
        Action::Remap(binding) | Action::SendKey(binding) => {
            crate::input::send_key_combination(binding);
        }
        Action::Type(text) => crate::input::type_unicode_string(text),
        Action::Repeat {
            binding,
            count,
            delay_ms,
        } => {
            for index in 0..*count {
                crate::input::send_key_combination(binding);
                if *delay_ms > 0 && index + 1 < *count {
                    std::thread::sleep(std::time::Duration::from_millis(*delay_ms));
                }
            }
        }
        Action::Snap(side) => snap_window(runtime, side.clone()),
        Action::Resize(resize) => resize_window(resize),
        Action::Reload => {
            if let Err(error) = runtime.reload() {
                error!("Failed to reload configuration: {error}");
            }
        }
        Action::Quit => {
            info!("Quitting Kiwi...");
            crate::menubar::request_quit();
        }
        Action::SleepFor(duration) => {
            debug!("Sleeping for {duration:?}");
            std::thread::sleep(*duration);
        }
        Action::Sequence(actions) => {
            for action in actions {
                execute(runtime, action);
            }
        }
        Action::Pass(exit) => {
            info!("Entering pass mode until {exit:?}");
            runtime.activate_pass_mode(exit.clone());
        }
        Action::Swallow(exit) => {
            info!("Entering swallow mode until {exit:?}");
            runtime.activate_swallow_mode(exit.clone());
        }
        Action::LayerPop => runtime.pop_active_layer(),
        Action::LayerRoot => runtime.clear_active_layers(),
        Action::LayerActivate { target, scope } => runtime.activate_layer_target(target, scope),
        Action::MenubarEnable => crate::menubar::request_enable(),
        Action::MenubarDisable => crate::menubar::request_disable(),
        Action::MenubarToggle => crate::menubar::request_toggle(),
        Action::MenubarClick(action) => {
            if let Err(error) = crate::menubar_items::click(action) {
                error!("{error}");
            }
        }
        Action::MenubarShow(action) => {
            if let Err(error) = crate::menubar_items::show(action) {
                error!("{error}");
            }
        }
    }
}

fn snap_window(runtime: &DaemonRuntime, side: Snap) {
    let focused = match crate::window::get_focused_window() {
        Some(window) => window,
        None => return,
    };

    if side == Snap::Restore {
        if let Some(previous) = runtime.restored_window_frame(focused.id) {
            crate::window::set_focused_window_bounds(
                previous.origin.x,
                previous.origin.y,
                previous.size.width,
                previous.size.height,
            );
        }
        return;
    }

    if side == Snap::Fullscreen && crate::window::ops::toggle_native_fullscreen() {
        return;
    }

    runtime.remember_window_frame(focused.id, focused.frame);
    let display = crate::window::get_main_display_bounds();
    let Some(target) = crate::window::layout::snap_target(&side, display, focused.frame) else {
        return;
    };

    if crate::window::set_focused_window_bounds(
        target.origin.x,
        target.origin.y,
        target.size.width,
        target.size.height,
    ) {
        info!("Snapped window to {side:?}");
    }
}

fn resize_window(resize: &Resize) {
    let focused = match crate::window::get_focused_window() {
        Some(window) => window,
        None => return,
    };
    let target = crate::window::layout::resize_target(resize, focused.frame);

    if crate::window::set_focused_window_bounds(
        target.origin.x,
        target.origin.y,
        target.size.width,
        target.size.height,
    ) {
        info!("Resized window to {resize:?}");
    }
}
