mod commands;
mod window;

pub(crate) use commands::ActionCommands;
use kiwi_core::Action;
use kiwi_core::input::InterceptState;
use tracing::{debug, error, info};
pub(crate) use window::WindowHistory;

pub(crate) fn execute(commands: &ActionCommands, windows: &WindowHistory, action: &Action) {
    // Drain temporary Objective-C objects between steps in long action sequences.
    objc2::rc::autoreleasepool(|_| execute_one(commands, windows, action));
}

fn execute_one(commands: &ActionCommands, windows: &WindowHistory, action: &Action) {
    match action {
        Action::Shell(command) => {
            info!("Executing shell command: {command}");
            commands.shell.execute_user_command(command);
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
        Action::Snap(side) => window::snap(windows, side),
        Action::Resize(resize) => window::resize(windows, resize),
        Action::WindowSpace(destination) => {
            if let Err(error) = crate::window_movement::move_to_space(*destination) {
                error!("Failed to move window to Space: {error}");
            }
        }
        Action::Space(destination) => {
            if let Err(error) = crate::window_movement::focus_space(*destination) {
                error!("Failed to focus Space: {error}");
            }
        }
        Action::SpaceCreate => {
            if let Err(error) = crate::space_management::create() {
                error!("Failed to create Space: {error}");
            }
        }
        Action::SpaceDelete => {
            if let Err(error) = crate::space_management::delete() {
                error!("Failed to delete Space: {error}");
            }
        }
        Action::SpaceMove(destination) => {
            if let Err(error) = crate::space_management::reorder(*destination) {
                error!("Failed to reorder Space: {error}");
            }
        }
        Action::WindowSpaceFollow(destination) => {
            if let Err(error) = crate::window_movement::move_to_space_and_follow(*destination) {
                error!("Failed to move window and focus Space: {error}");
            }
        }
        Action::WindowDisplay(destination) => {
            let focused = crate::window::get_focused_window();
            let snap = focused
                .as_ref()
                .and_then(|window| windows.snap_for(window.id, window.frame));
            match crate::window_movement::move_to_display_with_snap(*destination, snap.as_ref()) {
                Ok(true) => {
                    if let (Some(before), Some(snap), Some(after)) =
                        (focused, snap, crate::window::get_focused_window())
                        && before.id == after.id
                    {
                        windows.remember_snap(after.id, snap, after.frame);
                    }
                }
                Ok(false) => {}
                Err(error) => error!("Failed to move window to display: {error}"),
            }
        }
        Action::Reload => {
            if let Err(error) = commands.reload() {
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
                execute(commands, windows, action);
            }
        }
        Action::Pass(exit) => {
            info!("Entering pass mode until {exit:?}");
            commands.activate_intercept(InterceptState::Pass, exit.clone());
        }
        Action::Swallow(exit) => {
            info!("Entering swallow mode until {exit:?}");
            commands.activate_intercept(InterceptState::Swallow, exit.clone());
        }
        Action::LayerPop => commands.pop_layer(),
        Action::LayerRoot => commands.clear_layers(),
        Action::LayerActivate { target, scope } => commands.activate_layer(target, scope),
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
