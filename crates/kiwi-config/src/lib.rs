mod compiler;
mod config;
mod key;
mod layout;

pub use compiler::compile_config;
pub use config::action::{Action, LayerTargetScope, MenubarAction, Resize, Snap, parse_action_str};
pub use config::layer::{Layer, LayerMode};
pub use config::{
    AppEntry, AppSelector, Config, MenubarConfig, parse_config, parse_config_with_layout_resolver,
};
pub use key::{Key, KeyBinding, Modifiers, parse_keybinding_str};
pub use layout::{
    LayoutResolver, resolve_from_available as resolve_layout_from_available,
    suggest_from_available as suggest_layout_from_available,
};
