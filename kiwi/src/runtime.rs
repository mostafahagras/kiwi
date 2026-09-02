use crate::hotkey::HotkeyManager;
use crate::input::IncomingKeyEvent;
use kiwi_parser::{Action, Key, KeyBinding, LayerTargetScope, Modifiers};
use objc2_core_foundation::CGRect;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::time::Instant;
use tracing::{debug, error, info};

const WINDOW_STATE_MAX_ENTRIES: usize = 256;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InterceptState {
    None,
    Pass,
    Swallow,
}

#[derive(Clone, Copy)]
enum InterceptKind {
    Pass,
    Swallow,
}

#[derive(Clone)]
struct InterceptMode {
    kind: InterceptKind,
    exit: KeyBinding,
    awaiting_exit_key_up: bool,
}

enum InterceptDecision {
    ProcessNormally,
    KeepWithoutProcessing,
    DropWithoutProcessing,
}

struct ActionExecutor {
    sender: Sender<Action>,
    depth: Arc<AtomicUsize>,
}

impl ActionExecutor {
    fn start(runtime: Weak<DaemonRuntime>) -> Result<Self, String> {
        let (sender, receiver) = mpsc::channel::<Action>();
        let depth = Arc::new(AtomicUsize::new(0));
        let worker_depth = depth.clone();
        std::thread::Builder::new()
            .name("kiwi-action-executor".into())
            .spawn(move || {
                while let Ok(action) = receiver.recv() {
                    worker_depth.fetch_sub(1, Ordering::SeqCst);
                    let Some(runtime) = runtime.upgrade() else {
                        break;
                    };
                    crate::actions::execute(&runtime, &action);
                }
            })
            .map_err(|error| format!("failed to start action executor: {error}"))?;
        Ok(Self { sender, depth })
    }

    fn dispatch(&self, action: Action) {
        self.depth.fetch_add(1, Ordering::SeqCst);
        if let Err(error) = self.sender.send(action) {
            self.depth.fetch_sub(1, Ordering::SeqCst);
            error!("Failed to enqueue action: {error}");
        }
    }

    fn depth(&self) -> usize {
        self.depth.load(Ordering::SeqCst)
    }
}

pub struct InjectOutcome {
    pub handled: bool,
    pub dispatched_actions: usize,
}

/// Owns all mutable daemon state shared by the event tap, action executor,
/// menubar, and control server.
pub struct DaemonRuntime {
    manager: Mutex<HotkeyManager>,
    intercept: Mutex<Option<InterceptMode>>,
    window_state: Mutex<HashMap<u32, CGRect>>,
    action_executor: OnceLock<ActionExecutor>,
    config_path: PathBuf,
    started_at: Instant,
}

impl DaemonRuntime {
    pub fn new(manager: HotkeyManager, config_path: PathBuf) -> Arc<Self> {
        Arc::new(Self {
            manager: Mutex::new(manager),
            intercept: Mutex::new(None),
            window_state: Mutex::new(HashMap::new()),
            action_executor: OnceLock::new(),
            config_path,
            started_at: Instant::now(),
        })
    }

    pub fn start(self: &Arc<Self>) -> Result<(), String> {
        let executor = ActionExecutor::start(Arc::downgrade(self))?;
        self.action_executor
            .set(executor)
            .map_err(|_| "action executor already started".to_string())
    }

    pub fn config_path(&self) -> &Path {
        &self.config_path
    }

    pub fn uptime_secs(&self) -> u64 {
        self.started_at.elapsed().as_secs()
    }

    pub fn dispatch_action(&self, action: Action) {
        if let Some(executor) = self.action_executor.get() {
            executor.dispatch(action);
        } else {
            error!("action executor is not running");
        }
    }

    pub fn action_queue_depth(&self) -> usize {
        self.action_executor
            .get()
            .map(ActionExecutor::depth)
            .unwrap_or(0)
    }

    pub fn active_layer_names(&self) -> Vec<String> {
        self.manager
            .lock()
            .map(|manager| manager.active_layer_names())
            .unwrap_or_default()
    }

    pub fn registered_layer_names(&self) -> Result<Vec<String>, String> {
        self.manager
            .lock()
            .map(|manager| manager.registered_layer_names())
            .map_err(|_| "failed to lock hotkey manager".to_string())
    }

    pub fn next_layer_deadline(&self) -> Option<Instant> {
        self.manager
            .lock()
            .ok()
            .and_then(|manager| manager.next_layer_deadline())
    }

    pub fn expire_active_layers(&self) -> bool {
        self.manager
            .lock()
            .map(|mut manager| manager.expire_layers())
            .unwrap_or(false)
    }

    pub fn activate_named_layer(&self, layer: &str, app: &str) -> Result<String, String> {
        let mut manager = self
            .manager
            .lock()
            .map_err(|_| "failed to lock hotkey manager".to_string())?;
        if layer.eq_ignore_ascii_case("root") {
            manager.clear_active_layers();
            crate::menubar::request_refresh();
            return Ok("root".to_string());
        }
        manager.activate_layer(layer, app)?;
        crate::menubar::request_refresh();
        Ok(layer.to_string())
    }

    pub fn pop_active_layer(&self) {
        if let Ok(mut manager) = self.manager.lock()
            && manager.pop_active_layer()
        {
            crate::menubar::request_refresh();
        }
    }

    pub fn clear_active_layers(&self) {
        if let Ok(mut manager) = self.manager.lock() {
            manager.clear_active_layers();
            crate::menubar::request_refresh();
        }
    }

    pub fn activate_layer_target(&self, target: &str, scope: &LayerTargetScope) {
        let current_app = crate::window::get_focused_app();
        let app_scope = match scope {
            LayerTargetScope::GlobalOnly => None,
            LayerTargetScope::AppCurrent => Some(current_app.as_str()),
        };
        let Ok(mut manager) = self.manager.lock() else {
            error!("Failed to lock hotkey manager");
            return;
        };
        match manager.resolve_layer_target_name(target, app_scope) {
            Ok(layer_name) => {
                if let Err(error) = manager.activate_layer(&layer_name, &current_app) {
                    error!("Failed to activate layer '{layer_name}': {error}");
                } else {
                    crate::menubar::request_refresh();
                }
            }
            Err(error) => error!("Failed to resolve layer target '{target}': {error}"),
        }
    }

    pub fn reload(&self) -> Result<(), String> {
        info!("Reloading configuration...");
        crate::shell_runtime::refresh_path_cache();
        let config = crate::parse_config_from_path(&self.config_path)
            .map_err(|error| format!("failed to parse config: {error:?}"))?;
        let new_manager = crate::hotkey::compiler::compile_config(&config)?;
        let mut manager = self
            .manager
            .lock()
            .map_err(|_| "failed to lock hotkey manager".to_string())?;
        *manager = new_manager;
        drop(manager);
        self.clear_window_state();
        crate::menubar::request_refresh();
        info!("Configuration reloaded.");
        Ok(())
    }

    pub fn process_input(
        &self,
        incoming: IncomingKeyEvent,
        modifiers: Modifiers,
        app_name: &str,
    ) -> bool {
        let key = match &incoming {
            IncomingKeyEvent::Transition { key, .. } | IncomingKeyEvent::OneShot(key) => key,
        };
        let transitions: &[bool] = match &incoming {
            IncomingKeyEvent::Transition { is_down, .. } => std::slice::from_ref(is_down),
            IncomingKeyEvent::OneShot(_) => &[true, false],
        };

        let mut keep_without_processing = false;
        let mut drop_without_processing = false;
        for &is_down in transitions {
            match self.intercept_decision(key, modifiers, is_down) {
                InterceptDecision::ProcessNormally => {}
                InterceptDecision::KeepWithoutProcessing => keep_without_processing = true,
                InterceptDecision::DropWithoutProcessing => drop_without_processing = true,
            }
        }
        if drop_without_processing {
            return true;
        }
        if keep_without_processing {
            return false;
        }

        let (handled, actions, layer_changed) = {
            let Ok(mut manager) = self.manager.lock() else {
                return false;
            };
            let revision = manager.layer_revision();
            let results = match incoming {
                IncomingKeyEvent::Transition { key, is_down } => {
                    vec![manager.process(key, modifiers, is_down, app_name)]
                }
                IncomingKeyEvent::OneShot(key) => {
                    Vec::from(manager.process_one_shot(key, modifiers, app_name))
                }
            };
            let handled = results.iter().any(|result| result.handled);
            let actions = results
                .into_iter()
                .filter_map(|result| result.action)
                .collect::<Vec<_>>();
            (handled, actions, manager.layer_revision() != revision)
        };

        for action in actions {
            self.dispatch_action(action);
        }
        if layer_changed {
            crate::menubar::request_refresh();
        }
        handled
    }

    pub fn process_injected_binding(&self, binding: &KeyBinding, app: &str) -> InjectOutcome {
        let mut handled = false;
        let mut actions = Vec::new();
        let mut layer_changed = false;

        for is_down in [true, false] {
            if !matches!(
                self.intercept_decision(&binding.key, binding.modifiers, is_down),
                InterceptDecision::ProcessNormally
            ) {
                continue;
            }
            let Ok(mut manager) = self.manager.lock() else {
                continue;
            };
            let revision = manager.layer_revision();
            let result = manager.process(binding.key.clone(), binding.modifiers, is_down, app);
            handled |= result.handled;
            layer_changed |= manager.layer_revision() != revision;
            if let Some(action) = result.action {
                actions.push(action);
            }
        }

        let dispatched_actions = actions.len();
        for action in actions {
            self.dispatch_action(action);
        }
        if layer_changed {
            crate::menubar::request_refresh();
        }
        InjectOutcome {
            handled,
            dispatched_actions,
        }
    }

    pub fn intercept_state(&self) -> InterceptState {
        let Ok(mode) = self.intercept.lock() else {
            return InterceptState::None;
        };
        match mode.as_ref().map(|mode| mode.kind) {
            Some(InterceptKind::Pass) => InterceptState::Pass,
            Some(InterceptKind::Swallow) => InterceptState::Swallow,
            None => InterceptState::None,
        }
    }

    pub fn activate_pass_mode(&self, exit: KeyBinding) {
        self.activate_intercept_mode(InterceptKind::Pass, exit);
    }

    pub fn activate_swallow_mode(&self, exit: KeyBinding) {
        self.activate_intercept_mode(InterceptKind::Swallow, exit);
    }

    fn activate_intercept_mode(&self, kind: InterceptKind, exit: KeyBinding) {
        if let Ok(mut mode) = self.intercept.lock() {
            if mode.is_none() {
                *mode = Some(InterceptMode {
                    kind,
                    exit,
                    awaiting_exit_key_up: false,
                });
                crate::menubar::request_refresh();
            } else {
                debug!("Ignoring intercept activation while another mode is active");
            }
        }
    }

    fn intercept_decision(
        &self,
        key: &Key,
        modifiers: Modifiers,
        is_down: bool,
    ) -> InterceptDecision {
        let Ok(mut guard) = self.intercept.lock() else {
            return InterceptDecision::ProcessNormally;
        };
        let Some(mode) = guard.as_mut() else {
            return InterceptDecision::ProcessNormally;
        };

        if is_down && mode.exit.key == *key && mode.exit.modifiers == modifiers {
            mode.awaiting_exit_key_up = true;
            return InterceptDecision::DropWithoutProcessing;
        }
        if !is_down && mode.awaiting_exit_key_up && mode.exit.key == *key {
            *guard = None;
            crate::menubar::request_refresh();
            return InterceptDecision::DropWithoutProcessing;
        }

        match mode.kind {
            InterceptKind::Pass => InterceptDecision::KeepWithoutProcessing,
            InterceptKind::Swallow => InterceptDecision::DropWithoutProcessing,
        }
    }

    pub fn clear_window_state(&self) {
        if let Ok(mut state) = self.window_state.lock() {
            state.clear();
        }
    }

    pub fn restored_window_frame(&self, window_id: u32) -> Option<CGRect> {
        self.window_state
            .lock()
            .ok()
            .and_then(|state| state.get(&window_id).copied())
    }

    pub fn remember_window_frame(&self, window_id: u32, frame: CGRect) {
        if let Ok(mut state) = self.window_state.lock() {
            state.entry(window_id).or_insert(frame);
        }
        let live_ids = crate::window::list::current_window_ids()
            .into_iter()
            .collect::<HashSet<_>>();
        if let Ok(mut state) = self.window_state.lock() {
            trim_window_state(&mut state, &live_ids, WINDOW_STATE_MAX_ENTRIES);
        }
    }
}

fn trim_window_state(
    state: &mut HashMap<u32, CGRect>,
    live_ids: &HashSet<u32>,
    max_entries: usize,
) {
    state.retain(|window_id, _| live_ids.contains(window_id));
    while state.len() > max_entries {
        let Some(window_id) = state.keys().next().copied() else {
            break;
        };
        state.remove(&window_id);
    }
}

#[cfg(test)]
mod tests {
    use super::{DaemonRuntime, InterceptState, trim_window_state};
    use crate::input::IncomingKeyEvent;
    use kiwi_parser::{Key, KeyBinding, Modifiers};
    use objc2_core_foundation::{CGPoint, CGRect, CGSize};
    use std::collections::{HashMap, HashSet};
    use std::path::PathBuf;

    fn frame() -> CGRect {
        CGRect::new(CGPoint::new(0.0, 0.0), CGSize::new(100.0, 100.0))
    }

    fn runtime() -> std::sync::Arc<DaemonRuntime> {
        DaemonRuntime::new(
            crate::hotkey::HotkeyManager::new(),
            PathBuf::from("test.toml"),
        )
    }

    #[test]
    fn trim_window_state_drops_stale_entries_and_enforces_capacity() {
        let mut state = HashMap::from([(1, frame()), (2, frame()), (3, frame())]);
        let live_ids = HashSet::from([1, 3]);
        trim_window_state(&mut state, &live_ids, 1);
        assert_eq!(state.len(), 1);
        assert!(!state.contains_key(&2));
    }

    #[test]
    fn swallow_mode_consumes_until_exit_release() {
        let runtime = runtime();
        runtime.activate_swallow_mode(KeyBinding {
            modifiers: Modifiers::COMMAND,
            key: Key::Char('x'),
        });
        assert_eq!(runtime.intercept_state(), InterceptState::Swallow);
        assert!(runtime.process_input(
            IncomingKeyEvent::Transition {
                key: Key::Char('x'),
                is_down: true,
            },
            Modifiers::COMMAND,
            ""
        ));
        assert!(runtime.process_input(
            IncomingKeyEvent::Transition {
                key: Key::Char('x'),
                is_down: false,
            },
            Modifiers::NONE,
            ""
        ));
        assert_eq!(runtime.intercept_state(), InterceptState::None);
    }

    #[test]
    fn one_shot_exit_processes_down_and_release() {
        let runtime = runtime();
        runtime.activate_swallow_mode(KeyBinding {
            modifiers: Modifiers::NONE,
            key: Key::Power,
        });

        assert!(runtime.process_input(IncomingKeyEvent::OneShot(Key::Power), Modifiers::NONE, ""));
        assert_eq!(runtime.intercept_state(), InterceptState::None);
    }
}
