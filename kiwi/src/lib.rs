pub mod a11y;
mod actions;
pub mod cli;
mod control;
pub mod daemon;
mod event_tap;
pub mod ffi;
pub mod hotkey;
pub mod input;
mod keyboard_layout;
mod menubar;
mod menubar_items;
pub mod runtime;
mod shell_runtime;
mod translate;
pub mod window;

pub(crate) use daemon::{parse_config_from_path, resolve_config_path};
