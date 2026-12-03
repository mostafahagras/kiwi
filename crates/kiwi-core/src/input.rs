//! Input interception and hotkey state transitions.

use crate::hotkey::HotkeyManager;
use crate::{Action, Key, KeyBinding, Modifiers};
use std::time::Instant;

/// Whether a physical key was pressed or released.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyTransition {
    Down,
    Up,
}

/// A key transition or an event representing a complete press.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IncomingKeyEvent {
    Transition { key: Key, transition: KeyTransition },
    OneShot(Key),
}

/// The currently active input interception mode.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InterceptState {
    None,
    Pass,
    Swallow,
}

#[derive(Clone, Debug)]
struct InterceptMode {
    kind: InterceptState,
    exit: KeyBinding,
    awaiting_exit_key_up: bool,
}

/// Whether the original event should reach other applications.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EventDisposition {
    Keep,
    Consume,
}

/// The result of evaluating an input event.
#[derive(Debug)]
pub struct InputOutcome {
    pub disposition: EventDisposition,
    pub actions: Vec<Action>,
    pub state_changed: bool,
}

/// Owns hotkey and interception state for one daemon instance.
#[derive(Debug)]
pub struct InputEngine {
    hotkeys: HotkeyManager,
    intercept: Option<InterceptMode>,
}

impl InputEngine {
    pub fn new(hotkeys: HotkeyManager) -> Self {
        Self {
            hotkeys,
            intercept: None,
        }
    }

    pub fn hotkeys(&self) -> &HotkeyManager {
        &self.hotkeys
    }
    pub fn hotkeys_mut(&mut self) -> &mut HotkeyManager {
        &mut self.hotkeys
    }
    pub fn replace_hotkeys(&mut self, hotkeys: HotkeyManager) {
        self.hotkeys = hotkeys;
    }
    pub fn intercept_state(&self) -> InterceptState {
        self.intercept
            .as_ref()
            .map_or(InterceptState::None, |mode| mode.kind)
    }
    pub fn activate_intercept(&mut self, kind: InterceptState, exit: KeyBinding) -> bool {
        if kind == InterceptState::None || self.intercept.is_some() {
            return false;
        }
        self.intercept = Some(InterceptMode {
            kind,
            exit,
            awaiting_exit_key_up: false,
        });
        true
    }

    /// Evaluates an event without performing platform operations.
    pub fn process(
        &mut self,
        now: Instant,
        incoming: IncomingKeyEvent,
        modifiers: Modifiers,
        app: &str,
    ) -> InputOutcome {
        let key = match &incoming {
            IncomingKeyEvent::Transition { key, .. } | IncomingKeyEvent::OneShot(key) => key,
        };
        let transitions: &[KeyTransition] = match &incoming {
            IncomingKeyEvent::Transition { transition, .. } => std::slice::from_ref(transition),
            IncomingKeyEvent::OneShot(_) => &[KeyTransition::Down, KeyTransition::Up],
        };
        let previous = self.intercept_state();
        let mut kept = false;
        let mut dropped = false;
        for &transition in transitions {
            let is_down = transition == KeyTransition::Down;
            if let Some(mode) = &mut self.intercept {
                if !is_down {
                    self.hotkeys.forget_released_key(key);
                }
                if is_down && mode.exit.key == *key && mode.exit.modifiers == modifiers {
                    mode.awaiting_exit_key_up = true;
                    dropped = true;
                } else if !is_down && mode.awaiting_exit_key_up && mode.exit.key == *key {
                    self.intercept = None;
                    dropped = true;
                } else if mode.kind == InterceptState::Swallow {
                    dropped = true;
                } else {
                    kept = true;
                }
            }
        }
        if dropped || kept {
            return InputOutcome {
                disposition: if dropped {
                    EventDisposition::Consume
                } else {
                    EventDisposition::Keep
                },
                actions: Vec::new(),
                state_changed: previous != self.intercept_state(),
            };
        }
        let revision = self.hotkeys.layer_revision();
        let (handled, actions) = match incoming {
            IncomingKeyEvent::Transition { key, transition } => {
                let result = self.hotkeys.process(
                    now,
                    key,
                    modifiers,
                    transition == KeyTransition::Down,
                    app,
                );
                (result.handled, result.action.into_iter().collect())
            }
            IncomingKeyEvent::OneShot(key) => {
                let [down, up] = self.hotkeys.process_one_shot(now, key, modifiers, app);
                (
                    down.handled || up.handled,
                    down.action.into_iter().chain(up.action).collect(),
                )
            }
        };
        InputOutcome {
            disposition: if handled {
                EventDisposition::Consume
            } else {
                EventDisposition::Keep
            },
            actions,
            state_changed: self.hotkeys.layer_revision() != revision,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{EventDisposition, IncomingKeyEvent, InputEngine, InterceptState, KeyTransition};
    use crate::hotkey::{HotkeyManager, HotkeyStep};
    use crate::{Action, Key, KeyBinding, Modifiers};
    use std::time::Instant;

    fn transition(key: char, is_down: bool) -> IncomingKeyEvent {
        IncomingKeyEvent::Transition {
            key: Key::Char(key),
            transition: if is_down {
                KeyTransition::Down
            } else {
                KeyTransition::Up
            },
        }
    }

    fn engine() -> InputEngine {
        let mut hotkeys = HotkeyManager::new();
        hotkeys.bind(
            vec![HotkeyStep::new(Key::Char('a'), Modifiers::NONE)],
            None,
            Action::Reload,
        );
        InputEngine::new(hotkeys)
    }

    #[test]
    fn one_shot_dispatches_the_binding_and_releases_the_key() {
        let mut hotkeys = HotkeyManager::new();
        hotkeys.bind(
            vec![HotkeyStep::new(Key::Power, Modifiers::NONE)],
            None,
            Action::Reload,
        );
        let mut engine = InputEngine::new(hotkeys);
        for _ in 0..2 {
            let outcome = engine.process(
                Instant::now(),
                IncomingKeyEvent::OneShot(Key::Power),
                Modifiers::NONE,
                "",
            );
            assert_eq!(outcome.disposition, EventDisposition::Consume);
            assert_eq!(outcome.actions, vec![Action::Reload]);
        }
    }

    #[test]
    fn pass_mode_preserves_input_and_consumes_exit_press_and_release() {
        let mut engine = engine();
        let now = Instant::now();
        let exit = KeyBinding {
            key: Key::Char('x'),
            modifiers: Modifiers::COMMAND,
        };
        assert!(engine.activate_intercept(InterceptState::Pass, exit));
        let ordinary = engine.process(now, transition('a', true), Modifiers::NONE, "");
        assert_eq!(ordinary.disposition, EventDisposition::Keep);
        assert!(ordinary.actions.is_empty());
        let down = engine.process(now, transition('x', true), Modifiers::COMMAND, "");
        assert_eq!(down.disposition, EventDisposition::Consume);
        assert_eq!(engine.intercept_state(), InterceptState::Pass);
        let up = engine.process(now, transition('x', false), Modifiers::NONE, "");
        assert_eq!(up.disposition, EventDisposition::Consume);
        assert!(up.state_changed);
        assert_eq!(engine.intercept_state(), InterceptState::None);
        let normal = engine.process(now, transition('a', true), Modifiers::NONE, "");
        assert_eq!(normal.disposition, EventDisposition::Consume);
        assert_eq!(normal.actions, vec![Action::Reload]);
    }

    #[test]
    fn swallow_mode_consumes_input_and_one_shot_exit() {
        let mut engine = engine();
        let now = Instant::now();
        let exit = KeyBinding {
            key: Key::Power,
            modifiers: Modifiers::NONE,
        };
        assert!(engine.activate_intercept(InterceptState::Swallow, exit));
        let ordinary = engine.process(now, transition('a', true), Modifiers::NONE, "");
        assert_eq!(ordinary.disposition, EventDisposition::Consume);
        assert!(ordinary.actions.is_empty());
        let exit = engine.process(
            now,
            IncomingKeyEvent::OneShot(Key::Power),
            Modifiers::NONE,
            "",
        );
        assert_eq!(exit.disposition, EventDisposition::Consume);
        assert!(exit.state_changed);
        assert_eq!(engine.intercept_state(), InterceptState::None);
    }
}
