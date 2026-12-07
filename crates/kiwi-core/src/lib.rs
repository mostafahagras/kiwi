//! Domain types used by Kiwi's input engine and configuration parser.

mod action;
mod app_selector;
pub mod hotkey;
pub mod input;
mod key;
mod layer_mode;
mod resize;
mod snap;

pub use action::{Action, Destination, LayerTargetScope, MenubarAction};
pub use app_selector::AppSelector;
pub use key::{Key, KeyBinding, Modifiers};
pub use layer_mode::LayerMode;
pub use resize::Resize;
pub use snap::Snap;
