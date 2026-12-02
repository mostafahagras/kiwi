use crate::engine_store::EngineStore;
use crate::runtime::Reload;
use kiwi_core::input::InterceptState;
use kiwi_core::{KeyBinding, LayerTargetScope};
use std::sync::Arc;
use std::time::Instant;
use tracing::{debug, error};

/// Capabilities needed by actions that change daemon state.
pub(crate) struct ActionCommands {
    pub(crate) engine: Arc<EngineStore>,
    pub(crate) reload: Arc<Reload>,
    pub(crate) shell: Arc<crate::shell_runtime::Shell>,
}

impl ActionCommands {
    pub fn reload(&self) -> Result<(), String> {
        self.reload.run()
    }

    pub fn activate_intercept(&self, kind: InterceptState, exit: KeyBinding) {
        let changed = self
            .engine
            .with(move |engine| engine.activate_intercept(kind, exit));
        if changed {
            crate::menubar::request_refresh();
        } else {
            debug!("Ignoring intercept activation while another mode is active");
        }
    }

    pub fn pop_layer(&self) {
        if self
            .engine
            .with(|engine| engine.hotkeys_mut().pop_active_layer())
        {
            crate::menubar::request_refresh();
        }
    }

    pub fn clear_layers(&self) {
        self.engine
            .with(|engine| engine.hotkeys_mut().clear_active_layers());
        crate::menubar::request_refresh();
    }

    pub fn activate_layer(&self, target: &str, scope: &LayerTargetScope) {
        let app = crate::window::get_focused_app();
        let app_scope = match scope {
            LayerTargetScope::GlobalOnly => None,
            LayerTargetScope::AppCurrent => Some(app.as_str()),
        };
        let result = self.engine.with(|engine| {
            let name = engine
                .hotkeys()
                .resolve_layer_target_name(target, app_scope)?;
            engine
                .hotkeys_mut()
                .activate_layer(Instant::now(), &name, &app)
        });
        match result {
            Ok(()) => crate::menubar::request_refresh(),
            Err(error) => error!("Failed to activate layer target '{target}': {error}"),
        }
    }
}
