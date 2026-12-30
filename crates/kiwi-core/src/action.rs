use crate::{KeyBinding, Resize, Snap};
use std::time::Duration;

/// A relative destination in an ordered list of Spaces or displays.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Destination {
    First,
    Last,
    Next,
    Previous,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LayerTargetScope {
    GlobalOnly,
    AppCurrent,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MenubarAction {
    pub app: Option<String>,
    pub item: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    /// Executes any shell command.
    /// Use with caution
    Shell(String),
    /// Remaps a keybinding to another
    Remap(KeyBinding),
    /// Types a unicode string as keyboard input
    Type(String),
    /// Sends a keybinding as input
    SendKey(KeyBinding),
    /// Snaps the window to a predefined position
    Snap(Snap),
    /// Moves the focused window to another Space.
    WindowSpace(Destination),
    /// Moves the focused window and switches to the destination Space.
    WindowSpaceFollow(Destination),
    /// Switches the current display to another Space.
    Space(Destination),
    /// Creates an ordinary Space.
    SpaceCreate,
    /// Deletes the active ordinary Space.
    SpaceDelete,
    /// Reorders the active Space on its display.
    SpaceMove(Destination),
    /// Moves the focused window to another display.
    WindowDisplay(Destination),
    /// Changes the window size
    Resize(Resize),
    /// Live config reloading
    Reload,
    /// Clean up state and quit Kiwi
    Quit,
    /// Passes all user input for the specified duration
    SleepFor(Duration),
    /// Swallows all user input until binding is intercepted.
    /// Useful for cleaning the keyboard
    Swallow(KeyBinding),
    /// Passes all user input until binding is intercepted.
    /// Useful for temporarily disabling Kiwi
    Pass(KeyBinding),
    /// Execute multiple actions in sequence
    Sequence(Vec<Action>),
    /// Repeat sending a keybinding N times with optional delay
    Repeat {
        binding: KeyBinding,
        count: u32,
        delay_ms: u64,
    },
    /// Pop one active layer
    LayerPop,
    /// Clear active layers
    LayerRoot,
    /// Activate a layer target with scoped lookup
    LayerActivate {
        target: String,
        scope: LayerTargetScope,
    },
    /// Enable the menubar item
    MenubarEnable,
    /// Disable the menubar item
    MenubarDisable,
    /// Toggle the menubar item
    MenubarToggle,
    /// Click a specific menubar item path
    MenubarClick(MenubarAction),
    /// Show/open a specific menubar item path
    MenubarShow(MenubarAction),
}
