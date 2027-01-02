mod watcher;
use crate::engine_store::EngineStore;
use crate::input::IncomingKeyEvent;
use kiwi_core::hotkey::HotkeyManager;
pub use kiwi_core::input::InterceptState;
use kiwi_core::input::{EventDisposition, InputEngine};
use kiwi_core::{Action, KeyBinding, Modifiers};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Instant;
use tracing::{error, info};

struct ActionExecutor {
    sender: Sender<Action>,
    depth: Arc<AtomicUsize>,
}

impl ActionExecutor {
    fn start(
        commands: crate::actions::ActionCommands,
        windows: Arc<crate::actions::WindowHistory>,
    ) -> Result<Self, String> {
        Self::start_with(move |action| {
            crate::actions::execute(&commands, &windows, &action);
            true
        })
    }

    fn start_with(
        mut execute: impl FnMut(Action) -> bool + Send + 'static,
    ) -> Result<Self, String> {
        let (sender, receiver) = mpsc::channel::<Action>();
        let depth = Arc::new(AtomicUsize::new(0));
        let worker_depth = depth.clone();
        std::thread::Builder::new()
            .name("kiwi-action-executor".into())
            .spawn(move || {
                while let Ok(action) = receiver.recv() {
                    worker_depth.fetch_sub(1, Ordering::SeqCst);
                    // Worker threads do not receive AppKit's automatic run-loop pools.
                    let should_continue = objc2::rc::autoreleasepool(|_| execute(action));
                    if !should_continue {
                        break;
                    }
                }
            })
            .map_err(|error| format!("failed to start action executor: {error}"))?;
        Ok(Self { sender, depth })
    }

    fn dispatch(&self, action: Action) -> Result<(), String> {
        self.depth.fetch_add(1, Ordering::SeqCst);
        self.sender.send(action).map_err(|error| {
            self.depth.fetch_sub(1, Ordering::SeqCst);
            format!("failed to enqueue action: {error}")
        })
    }

    fn depth(&self) -> usize {
        self.depth.load(Ordering::SeqCst)
    }
}

pub struct InjectOutcome {
    pub handled: bool,
    pub dispatched_actions: usize,
}

pub(crate) struct Reload {
    watcher: Mutex<Option<notify::RecommendedWatcher>>,
    config_path: PathBuf,
    manager: Arc<EngineStore>,
    window_history: Arc<crate::actions::WindowHistory>,
    shell: Arc<crate::shell_runtime::Shell>,
}

impl Reload {
    fn configure(
        self: &Arc<Self>,
        watcher: &mut Option<notify::RecommendedWatcher>,
        enabled: bool,
    ) {
        if !enabled {
            *watcher = None;
        } else if watcher.is_none() {
            match watcher::start(&self.config_path, Arc::downgrade(self)) {
                Ok(handle) => *watcher = Some(handle),
                Err(error) => error!("Cannot watch {}: {error}", self.config_path.display()),
            }
        }
    }

    pub(crate) fn run(self: &Arc<Self>) -> Result<(), String> {
        self.apply(false)
    }

    fn apply(self: &Arc<Self>, automatic: bool) -> Result<(), String> {
        // Serialize manual and automatic reloads, including changes to the watcher.
        let mut watcher = self.watcher.lock().expect("reload lock poisoned");
        if automatic && watcher.is_none() {
            return Ok(());
        }
        info!("Reloading configuration...");
        let ready = crate::load_config_from_path(&self.config_path)
            .map_err(|error| format!("failed to load config: {error:?}"))?;
        crate::window::focused::set_cursor_follows_focus(ready.config.cursor_follows_focus);
        self.shell.refresh_path_cache();
        self.manager
            .with(move |engine| engine.replace_hotkeys(ready.bindings.into_hotkey_manager()));
        self.window_history.clear();
        crate::menubar::request_refresh();
        self.configure(&mut watcher, ready.config.auto_reload);
        info!("Configuration reloaded.");
        Ok(())
    }
}

/// Coordinates input, action execution, configuration, and control access.
pub struct DaemonRuntime {
    manager: Arc<EngineStore>,
    reload: Arc<Reload>,
    window_history: Arc<crate::actions::WindowHistory>,
    shell: Arc<crate::shell_runtime::Shell>,
    action_executor: OnceLock<ActionExecutor>,
    started_at: Instant,
}

impl DaemonRuntime {
    pub fn new(manager: HotkeyManager, config_path: PathBuf) -> Arc<Self> {
        let engine = InputEngine::new(manager);
        #[cfg(test)]
        let manager = if objc2_foundation::MainThreadMarker::new().is_some() {
            Arc::new(EngineStore::new(engine))
        } else {
            Arc::new(EngineStore::new_for_test(engine))
        };
        #[cfg(not(test))]
        let manager = Arc::new(EngineStore::new(engine));
        let window_history = Arc::new(crate::actions::WindowHistory::default());
        let shell = Arc::new(crate::shell_runtime::Shell::new());
        let reload = Arc::new(Reload {
            watcher: Mutex::new(None),
            config_path: config_path.clone(),
            manager: manager.clone(),
            window_history: window_history.clone(),
            shell: shell.clone(),
        });
        Arc::new(Self {
            manager,
            reload,
            window_history,
            shell,
            action_executor: OnceLock::new(),
            started_at: Instant::now(),
        })
    }

    pub fn start(self: &Arc<Self>) -> Result<(), String> {
        let commands = crate::actions::ActionCommands {
            engine: self.manager.clone(),
            reload: self.reload.clone(),
            shell: self.shell.clone(),
        };
        let executor = ActionExecutor::start(commands, self.window_history.clone())?;
        self.action_executor
            .set(executor)
            .map_err(|_| "action executor already started".to_string())
    }

    pub(crate) fn set_auto_reload(&self, enabled: bool) {
        let mut watcher = self.reload.watcher.lock().expect("reload lock poisoned");
        self.reload.configure(&mut watcher, enabled);
    }

    pub fn initialize_shell(&self) {
        self.shell.refresh_path_cache();
    }

    pub fn config_path(&self) -> &Path {
        &self.reload.config_path
    }

    pub fn uptime_secs(&self) -> u64 {
        self.started_at.elapsed().as_secs()
    }

    pub fn dispatch_action(&self, action: Action) -> Result<(), String> {
        self.action_executor
            .get()
            .ok_or_else(|| "action executor is not running".to_string())?
            .dispatch(action)
    }

    pub fn action_queue_depth(&self) -> usize {
        self.action_executor
            .get()
            .map(ActionExecutor::depth)
            .unwrap_or(0)
    }

    pub fn state_snapshot(&self) -> (Vec<String>, InterceptState) {
        self.manager.with(|engine| {
            (
                engine.hotkeys().active_layer_names(),
                engine.intercept_state(),
            )
        })
    }

    pub fn active_layer_names(&self) -> Vec<String> {
        self.manager
            .with(|engine| engine.hotkeys().active_layer_names())
    }

    pub fn registered_layer_names(&self) -> Result<Vec<String>, String> {
        Ok(self
            .manager
            .with(|engine| engine.hotkeys().registered_layer_names()))
    }

    pub fn next_layer_deadline(&self) -> Option<Instant> {
        self.manager
            .with(|engine| engine.hotkeys().next_layer_deadline())
    }

    pub fn expire_active_layers(&self) -> bool {
        self.manager
            .with(|engine| engine.hotkeys_mut().expire_layers(Instant::now()))
    }

    pub fn activate_named_layer(&self, layer: &str, app: &str) -> Result<String, String> {
        let result = self.manager.with(|engine| {
            let hotkeys = engine.hotkeys_mut();
            if layer.eq_ignore_ascii_case("root") {
                hotkeys.clear_active_layers();
                Ok("root".to_string())
            } else {
                hotkeys.activate_layer(Instant::now(), layer, app)?;
                Ok(layer.to_string())
            }
        });
        if result.is_ok() {
            crate::menubar::request_refresh();
        }
        result
    }

    pub fn reload(&self) -> Result<(), String> {
        self.reload.run()
    }

    pub fn process_input(
        &self,
        incoming: IncomingKeyEvent,
        modifiers: Modifiers,
        app_name: &str,
    ) -> bool {
        let (disposition, state_changed) = self.manager.with(|engine| {
            let outcome = engine.process(Instant::now(), incoming, modifiers, app_name);
            for action in outcome.actions {
                if let Err(error) = self.dispatch_action(action) {
                    error!("{error}");
                }
            }
            (outcome.disposition, outcome.state_changed)
        });
        if state_changed {
            crate::menubar::request_refresh();
        }
        disposition == EventDisposition::Consume
    }

    pub fn process_injected_binding(
        &self,
        binding: &KeyBinding,
        app: &str,
    ) -> Result<InjectOutcome, String> {
        let (handled, dispatched_actions, state_changed) = self.manager.with(|engine| {
            let mut handled = false;
            let mut dispatched_actions = 0;
            let mut state_changed = false;
            let now = Instant::now();
            for is_down in [true, false] {
                let outcome = engine.process(
                    now,
                    IncomingKeyEvent::Transition {
                        key: binding.key.clone(),
                        transition: if is_down {
                            kiwi_core::input::KeyTransition::Down
                        } else {
                            kiwi_core::input::KeyTransition::Up
                        },
                    },
                    binding.modifiers,
                    app,
                );
                handled |= outcome.disposition == EventDisposition::Consume;
                for action in outcome.actions {
                    self.dispatch_action(action)?;
                    dispatched_actions += 1;
                }
                state_changed |= outcome.state_changed;
            }
            Ok::<_, String>((handled, dispatched_actions, state_changed))
        })?;
        if state_changed {
            crate::menubar::request_refresh();
        }
        Ok(InjectOutcome {
            handled,
            dispatched_actions,
        })
    }

    pub fn intercept_state(&self) -> InterceptState {
        self.manager.with(|engine| engine.intercept_state())
    }
}

#[cfg(test)]
mod tests {
    use super::{ActionExecutor, DaemonRuntime, InterceptState};
    use crate::input::IncomingKeyEvent;
    use kiwi_core::{Action, Key, KeyBinding, Modifiers};
    use std::path::PathBuf;

    fn runtime() -> std::sync::Arc<DaemonRuntime> {
        DaemonRuntime::new(
            kiwi_core::hotkey::HotkeyManager::new(),
            PathBuf::from("test.toml"),
        )
    }

    #[test]
    fn executor_drains_autoreleased_objects_between_actions() {
        use objc2::rc::{Retained, Weak};
        use objc2::runtime::NSObject;
        use std::cell::RefCell;

        thread_local! {
            static OBJECT: RefCell<Option<Weak<NSObject>>> = const { RefCell::new(None) };
        }

        let (sender, receiver) = std::sync::mpsc::channel();
        let executor = ActionExecutor::start_with(move |action| {
            match action {
                Action::Reload => {
                    let object = NSObject::new();
                    OBJECT.with(|slot| *slot.borrow_mut() = Some(Weak::from_retained(&object)));
                    let _ = Retained::autorelease_ptr(object);
                }
                Action::Quit => {
                    let released = OBJECT.with(|slot| {
                        slot.borrow()
                            .as_ref()
                            .expect("weak object")
                            .load()
                            .is_none()
                    });
                    sender.send(released).expect("test receiver alive");
                }
                _ => unreachable!("unexpected test action"),
            }
            true
        })
        .expect("start test executor");
        executor
            .dispatch(Action::Reload)
            .expect("queue object creation");
        executor
            .dispatch(Action::Quit)
            .expect("queue release check");
        assert!(
            receiver
                .recv_timeout(std::time::Duration::from_secs(2))
                .expect("release check"),
            "autoreleased object must be released before the next action"
        );
    }

    #[test]
    fn executor_preserves_action_submission_order() {
        let (sender, receiver) = std::sync::mpsc::channel();
        let executor = ActionExecutor::start_with(move |action| {
            sender.send(action).expect("test receiver alive");
            true
        })
        .expect("start test executor");
        executor.dispatch(Action::Reload).expect("queue reload");
        executor.dispatch(Action::Quit).expect("queue quit");
        let timeout = std::time::Duration::from_secs(2);
        assert_eq!(
            receiver.recv_timeout(timeout).expect("first action"),
            Action::Reload
        );
        assert_eq!(
            receiver.recv_timeout(timeout).expect("second action"),
            Action::Quit
        );
    }

    #[test]
    fn swallow_mode_consumes_until_exit_release() {
        let runtime = runtime();
        let commands = crate::actions::ActionCommands {
            engine: runtime.manager.clone(),
            reload: runtime.reload.clone(),
            shell: runtime.shell.clone(),
        };
        commands.activate_intercept(
            InterceptState::Swallow,
            KeyBinding {
                modifiers: Modifiers::COMMAND,
                key: Key::Char('x'),
            },
        );
        assert_eq!(runtime.intercept_state(), InterceptState::Swallow);
        assert!(runtime.process_input(
            IncomingKeyEvent::Transition {
                key: Key::Char('x'),
                transition: kiwi_core::input::KeyTransition::Down,
            },
            Modifiers::COMMAND,
            ""
        ));
        assert!(runtime.process_input(
            IncomingKeyEvent::Transition {
                key: Key::Char('x'),
                transition: kiwi_core::input::KeyTransition::Up,
            },
            Modifiers::NONE,
            ""
        ));
        assert_eq!(runtime.intercept_state(), InterceptState::None);
    }

    #[test]
    fn one_shot_exit_processes_down_and_release() {
        let runtime = runtime();
        let commands = crate::actions::ActionCommands {
            engine: runtime.manager.clone(),
            reload: runtime.reload.clone(),
            shell: runtime.shell.clone(),
        };
        commands.activate_intercept(
            InterceptState::Swallow,
            KeyBinding {
                modifiers: Modifiers::NONE,
                key: Key::Power,
            },
        );

        assert!(runtime.process_input(IncomingKeyEvent::OneShot(Key::Power), Modifiers::NONE, ""));
        assert_eq!(runtime.intercept_state(), InterceptState::None);
    }
}
