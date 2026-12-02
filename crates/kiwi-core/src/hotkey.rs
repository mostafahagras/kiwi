use crate::{Action, AppSelector, Key, LayerMode, Modifiers};
use std::collections::{HashMap, HashSet};
use std::hash::Hash;
use std::time::{Duration, Instant};
use tracing::{debug, trace};

#[derive(Clone, PartialEq, Eq, Hash)]
pub struct HotkeyStep {
    pub key: Key,
    pub modifiers: Modifiers,
}

impl std::fmt::Display for HotkeyStep {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{}{}{}",
            self.modifiers,
            if self.modifiers != Modifiers::empty() {
                "+"
            } else {
                ""
            },
            self.key
        )
    }
}

impl std::fmt::Debug for HotkeyStep {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self)
    }
}

impl HotkeyStep {
    pub fn new(key: Key, modifiers: Modifiers) -> Self {
        Self { key, modifiers }
    }
}

#[derive(Clone, Debug)]
pub struct LayerBehavior {
    pub name: Option<String>,
    pub mode: LayerMode,
    pub timeout_ms: Option<u32>,
    pub deactivate: Option<HotkeyStep>,
}

#[derive(Clone, Debug)]
pub struct HotkeyNode {
    pub global_action: Option<Action>,
    pub app_actions: Vec<(AppSelector, Action)>,
    pub global_layer_behavior: Option<LayerBehavior>,
    pub app_layer_behaviors: Vec<(AppSelector, LayerBehavior)>,
    pub children: HashMap<HotkeyStep, HotkeyNode>,
}

impl HotkeyNode {
    pub fn new() -> Self {
        Self {
            global_action: None,
            app_actions: Vec::new(),
            global_layer_behavior: None,
            app_layer_behaviors: Vec::new(),
            children: HashMap::new(),
        }
    }
}

impl Default for HotkeyNode {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Clone, Debug)]
struct ActiveLayer {
    name: Option<String>,
    context: Option<String>,
    path: Vec<HotkeyStep>,
    behavior: LayerBehavior,
    deadline: Option<Instant>,
}

#[derive(Clone, Debug)]
struct LayerRegistration {
    selector: Option<AppSelector>,
    label: Option<String>,
    path: Vec<HotkeyStep>,
    behavior: LayerBehavior,
    order: usize,
}

struct LookupHit {
    full_path: Vec<HotkeyStep>,
    action: Option<Action>,
    layer_behavior: Option<LayerBehavior>,
    context: Option<String>,
}

/// Compiled bindings without mutable input state.
#[derive(Clone, Debug)]
pub struct CompiledBindings {
    root: HotkeyNode,
    layer_registry: HashMap<String, LayerRegistration>,
    next_layer_order: usize,
}

impl CompiledBindings {
    /// Creates a fresh state machine for these bindings.
    pub fn into_hotkey_manager(self) -> HotkeyManager {
        HotkeyManager {
            root: self.root,
            layer_registry: self.layer_registry,
            next_layer_order: self.next_layer_order,
            active_layers: Vec::new(),
            active_activations: HashSet::new(),
            observed_downs: HashSet::new(),
            pending_deactivate_release: None,
            last_app: None,
            layer_revision: 0,
        }
    }
}

#[derive(Clone, Debug)]
pub struct HotkeyManager {
    root: HotkeyNode,
    active_layers: Vec<ActiveLayer>,
    active_activations: HashSet<HotkeyStep>,
    observed_downs: HashSet<HotkeyStep>,
    pending_deactivate_release: Option<HotkeyStep>,
    layer_registry: HashMap<String, LayerRegistration>,
    next_layer_order: usize,
    last_app: Option<String>,
    layer_revision: u64,
}

#[derive(Debug)]
pub struct ProcessResult {
    pub handled: bool,
    pub action: Option<Action>,
}

impl ProcessResult {
    fn keep() -> Self {
        Self {
            handled: false,
            action: None,
        }
    }

    fn consume(action: Option<Action>) -> Self {
        Self {
            handled: true,
            action,
        }
    }
}

impl HotkeyManager {
    pub fn new() -> Self {
        Self {
            root: HotkeyNode::new(),
            active_layers: Vec::new(),
            active_activations: HashSet::new(),
            observed_downs: HashSet::new(),
            pending_deactivate_release: None,
            layer_registry: HashMap::new(),
            next_layer_order: 0,
            last_app: None,
            layer_revision: 0,
        }
    }

    /// Discards transient state and keeps only compiled bindings.
    pub fn into_bindings(self) -> CompiledBindings {
        CompiledBindings {
            root: self.root,
            layer_registry: self.layer_registry,
            next_layer_order: self.next_layer_order,
        }
    }

    pub fn bind(
        &mut self,
        sequence: Vec<HotkeyStep>,
        context: Option<AppSelector>,
        action: Action,
    ) {
        let mut node = &mut self.root;
        for step in sequence {
            node = node.children.entry(step).or_default();
        }
        match context {
            Some(selector) => {
                node.app_actions.push((selector, action));
            }
            None => {
                node.global_action = Some(action);
            }
        }
    }

    pub fn register_layer(
        &mut self,
        sequence: Vec<HotkeyStep>,
        selector: Option<AppSelector>,
        label: Option<String>,
        behavior: LayerBehavior,
    ) {
        let mut node = &mut self.root;
        for step in &sequence {
            node = node.children.entry(step.clone()).or_default();
        }
        match selector.clone() {
            Some(app_selector) => {
                node.app_layer_behaviors
                    .push((app_selector, behavior.clone()));
            }
            None => {
                node.global_layer_behavior = Some(behavior.clone());
            }
        }

        if let Some(name) = &behavior.name {
            let order = self.next_layer_order;
            self.next_layer_order += 1;
            self.layer_registry.insert(
                name.clone(),
                LayerRegistration {
                    selector,
                    label,
                    path: sequence,
                    behavior,
                    order,
                },
            );
        }
    }

    fn node_for_path(&self, path: &[HotkeyStep]) -> Option<&HotkeyNode> {
        let mut node = &self.root;
        for step in path {
            node = node.children.get(step)?;
        }
        Some(node)
    }

    fn lookup_in_scope(
        &self,
        path: &[HotkeyStep],
        step: &HotkeyStep,
        current_app: &str,
    ) -> Option<LookupHit> {
        let scope = self.node_for_path(path)?;
        let node = scope.children.get(step)?;

        let mut full_path = path.to_vec();
        full_path.push(step.clone());

        if let Some(layer_behavior) = select_app_scoped(&node.app_layer_behaviors, current_app) {
            return Some(LookupHit {
                full_path,
                action: None,
                layer_behavior: Some(layer_behavior),
                context: Some(current_app.to_string()),
            });
        }

        if let Some(action) = select_app_scoped(&node.app_actions, current_app) {
            return Some(LookupHit {
                full_path,
                action: Some(action),
                layer_behavior: None,
                context: None,
            });
        }

        if let Some(layer_behavior) = node.global_layer_behavior.clone() {
            return Some(LookupHit {
                full_path,
                action: None,
                layer_behavior: Some(layer_behavior),
                context: None,
            });
        }

        if let Some(action) = node.global_action.clone() {
            return Some(LookupHit {
                full_path,
                action: Some(action),
                layer_behavior: None,
                context: None,
            });
        }

        None
    }

    fn sync_app_context(&mut self, current_app: &str) {
        if self.last_app.as_deref() == Some(current_app) {
            return;
        }

        if let Some(idx) = self
            .active_layers
            .iter()
            .position(|frame| matches!(&frame.context, Some(ctx) if ctx != current_app))
        {
            self.active_layers.truncate(idx);
            self.pending_deactivate_release = None;
            self.notify_layers_changed();
        }

        self.last_app = Some(current_app.to_string());
    }

    fn deadline_from_timeout(now: Instant, timeout_ms: Option<u32>) -> Option<Instant> {
        match timeout_ms {
            Some(ms) if ms > 0 => Some(now + Duration::from_millis(ms as u64)),
            _ => None,
        }
    }

    fn pop_expired_layers(&mut self, now: Instant) -> bool {
        let mut changed = false;
        while let Some(top) = self.active_layers.last() {
            let Some(deadline) = top.deadline else {
                break;
            };
            if now < deadline {
                break;
            }
            self.active_layers.pop();
            changed = true;
        }
        changed
    }

    fn reset_top_deadline(&mut self, now: Instant) {
        if let Some(top) = self.active_layers.last_mut() {
            top.deadline = Self::deadline_from_timeout(now, top.behavior.timeout_ms);
        }
    }

    pub fn process(
        &mut self,
        now: Instant,
        key: Key,
        modifiers: Modifiers,
        is_down: bool,
        current_app: &str,
    ) -> ProcessResult {
        let step = HotkeyStep { key, modifiers };
        trace!("[{current_app}] {} {step}", if is_down { "↓" } else { "↑" });
        self.sync_app_context(current_app);
        let had_observed_down = if is_down {
            self.observed_downs.insert(step.clone());
            false
        } else {
            self.observed_downs.remove(&step)
        };

        if !is_down {
            let was_active = self.active_activations.remove(&step);
            self.forget_released_key(&step.key);
            if self.pending_deactivate_release.as_ref() == Some(&step) {
                self.pending_deactivate_release = None;
                return ProcessResult::consume(None);
            }

            if was_active {
                return ProcessResult::consume(None);
            }
        }

        if self.pop_expired_layers(now) {
            self.notify_layers_changed();
        }

        if let Some(top) = self.active_layers.last()
            && top.behavior.deactivate.as_ref() == Some(&step)
        {
            self.active_layers.pop();
            self.notify_layers_changed();
            if is_down {
                self.pending_deactivate_release = Some(step);
            }
            return ProcessResult::consume(None);
        }

        let (depth, hit) = loop {
            let depth = self.active_layers.len();
            let scope_path = self
                .active_layers
                .last()
                .map(|layer| layer.path.clone())
                .unwrap_or_default();

            if let Some(hit) = self.lookup_in_scope(&scope_path, &step, current_app) {
                break (depth, hit);
            }

            if is_down && depth > 0 {
                // Same-event fallback: pop one frame and retry from parent/root.
                self.active_layers.pop();
                self.notify_layers_changed();
                continue;
            }

            return ProcessResult::keep();
        };

        if is_down {
            self.active_activations.insert(step.clone());
        }

        if let Some(layer_behavior) = hit.layer_behavior {
            // We allow key-up activation only when there was no observed key-down
            // for this chord (some event taps report key-up-only for certain combos).
            if !is_down && had_observed_down {
                return ProcessResult::keep();
            }

            debug!("Entering layer: {:?}", hit.full_path);

            // Entering a child layer counts as handled activity in the parent layer.
            if depth > 0 {
                self.reset_top_deadline(now);
            }

            let child = ActiveLayer {
                name: layer_behavior.name.clone(),
                context: hit.context,
                path: hit.full_path,
                deadline: Self::deadline_from_timeout(now, layer_behavior.timeout_ms),
                behavior: layer_behavior,
            };
            self.active_layers.push(child);
            self.notify_layers_changed();
            return ProcessResult::consume(None);
        }

        if let Some(action) = hit.action {
            debug!("Executing hotkey sequence: {:?}", hit.full_path);

            if depth > 0 {
                match self.active_layers[depth - 1].behavior.mode {
                    LayerMode::Oneshot => {
                        while let Some(top) = self.active_layers.last() {
                            if top.behavior.mode != LayerMode::Oneshot {
                                break;
                            }
                            self.active_layers.pop();
                        }
                        self.notify_layers_changed();
                    }
                    LayerMode::Sticky => self.reset_top_deadline(now),
                }
            }

            return ProcessResult::consume(Some(action));
        }

        ProcessResult::consume(None)
    }

    pub(crate) fn forget_released_key(&mut self, key: &Key) {
        // Modifiers can be released before the base key, or a pass/swallow
        // mode can intercept its release before the hotkey state machine sees it.
        self.observed_downs.retain(|down| &down.key != key);
        self.active_activations.retain(|active| &active.key != key);
    }

    /// Process a system event that represents a complete press rather than a
    /// normal key-down/key-up pair.
    pub fn process_one_shot(
        &mut self,
        now: Instant,
        key: Key,
        modifiers: Modifiers,
        current_app: &str,
    ) -> [ProcessResult; 2] {
        let down = self.process(now, key.clone(), modifiers, true, current_app);
        let up = self.process(now, key, modifiers, false, current_app);
        [down, up]
    }

    pub fn registered_layer_names(&self) -> Vec<String> {
        let mut names: Vec<_> = self.layer_registry.keys().cloned().collect();
        names.sort();
        names
    }

    pub fn active_layer_names(&self) -> Vec<String> {
        self.active_layers
            .iter()
            .filter_map(|frame| frame.name.clone())
            .collect()
    }

    pub fn activate_layer(
        &mut self,
        now: Instant,
        name: &str,
        current_app: &str,
    ) -> Result<(), String> {
        let registration = self
            .layer_registry
            .get(name)
            .ok_or_else(|| format!("unknown layer: {name}"))?
            .clone();

        if let Some(selector) = &registration.selector
            && !selector.matches(current_app)
        {
            return Err(format!(
                "layer '{name}' does not match current app '{current_app}'"
            ));
        }

        if !self.active_layers.is_empty() {
            self.reset_top_deadline(now);
        }

        self.active_layers.push(ActiveLayer {
            name: registration.behavior.name.clone(),
            context: registration
                .selector
                .as_ref()
                .map(|_| current_app.to_string()),
            path: registration.path,
            deadline: Self::deadline_from_timeout(now, registration.behavior.timeout_ms),
            behavior: registration.behavior,
        });
        self.notify_layers_changed();
        Ok(())
    }

    pub fn expire_layers(&mut self, now: Instant) -> bool {
        let changed = self.pop_expired_layers(now);
        if changed {
            self.notify_layers_changed();
        }
        changed
    }

    pub fn next_layer_deadline(&self) -> Option<Instant> {
        self.active_layers.last().and_then(|layer| layer.deadline)
    }

    pub fn clear_active_layers(&mut self) {
        if !self.active_layers.is_empty() {
            self.active_layers.clear();
            self.notify_layers_changed();
        }
    }

    pub fn pop_active_layer(&mut self) -> bool {
        let popped = self.active_layers.pop().is_some();
        if popped {
            self.notify_layers_changed();
        }
        popped
    }

    fn notify_layers_changed(&mut self) {
        self.layer_revision = self.layer_revision.wrapping_add(1);
    }

    pub fn layer_revision(&self) -> u64 {
        self.layer_revision
    }

    pub fn resolve_layer_target_name(
        &self,
        target: &str,
        app_scope: Option<&str>,
    ) -> Result<String, String> {
        if let Some(global_target) = target.strip_prefix("root.") {
            if global_target.is_empty() {
                return Err("layer target after 'root.' cannot be empty".to_string());
            }
            return self
                .match_layer_target(global_target, None)?
                .ok_or_else(|| format!("unknown global layer target: {global_target}"));
        }

        if let Some(app) = app_scope {
            if let Some(app_hit) = self.match_layer_target(target, Some(app))? {
                return Ok(app_hit);
            }
            return self
                .match_layer_target(target, None)?
                .ok_or_else(|| format!("unknown layer target '{target}' in app '{app}'"));
        }

        self.match_layer_target(target, None)?
            .ok_or_else(|| format!("unknown global layer target: {target}"))
    }

    fn match_layer_target(
        &self,
        target: &str,
        app_scope: Option<&str>,
    ) -> Result<Option<String>, String> {
        let mut hits: Vec<(String, u8, usize)> = Vec::new();

        for (name, reg) in &self.layer_registry {
            let candidate = match app_scope {
                Some(current_app) => {
                    let Some(selector) = &reg.selector else {
                        continue;
                    };
                    if !selector.matches(current_app) {
                        continue;
                    }
                    let Some(label) = &reg.label else {
                        continue;
                    };
                    let prefix = format!("app:{label}.");
                    let Some(local) = name.strip_prefix(&prefix) else {
                        continue;
                    };
                    local
                }
                None => {
                    if reg.selector.is_some() {
                        continue;
                    }
                    name.as_str()
                }
            };

            let matched = if target.contains('.') {
                candidate == target
            } else {
                candidate.rsplit('.').next() == Some(target)
            };

            if matched {
                let spec = reg.selector.as_ref().map(|s| s.specificity()).unwrap_or(0);
                hits.push((name.clone(), spec, reg.order));
            }
        }

        if hits.is_empty() {
            return Ok(None);
        }

        if app_scope.is_none() {
            if hits.len() > 1 {
                hits.sort_by(|a, b| a.0.cmp(&b.0));
                return Err(format!(
                    "ambiguous layer target '{target}', matches: {}",
                    hits.into_iter()
                        .map(|hit| hit.0)
                        .collect::<Vec<_>>()
                        .join(", ")
                ));
            }
            return Ok(hits.into_iter().next().map(|hit| hit.0));
        }

        let mut best = hits[0].clone();
        for hit in hits.into_iter().skip(1) {
            if hit.1 > best.1 || (hit.1 == best.1 && hit.2 > best.2) {
                best = hit;
            }
        }

        Ok(Some(best.0))
    }
}

fn select_app_scoped<T: Clone>(entries: &[(AppSelector, T)], current_app: &str) -> Option<T> {
    let mut best_spec = None;
    let mut best_idx = 0usize;
    let mut best_val: Option<T> = None;

    for (idx, (selector, value)) in entries.iter().enumerate() {
        if !selector.matches(current_app) {
            continue;
        }

        let spec = selector.specificity();
        match best_spec {
            None => {
                best_spec = Some(spec);
                best_idx = idx;
                best_val = Some(value.clone());
            }
            Some(best) => {
                if spec > best || (spec == best && idx > best_idx) {
                    best_spec = Some(spec);
                    best_idx = idx;
                    best_val = Some(value.clone());
                }
            }
        }
    }

    best_val
}

impl Default for HotkeyManager {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::{HotkeyManager, HotkeyStep, LayerBehavior};
    use crate::{Action, AppSelector, Key, LayerMode, Modifiers};
    use std::time::{Duration, Instant};

    fn step(ch: char) -> HotkeyStep {
        HotkeyStep::new(Key::Char(ch), Modifiers::NONE)
    }

    fn sticky(timeout: Option<u32>) -> LayerBehavior {
        LayerBehavior {
            name: None,
            mode: LayerMode::Sticky,
            timeout_ms: timeout,
            deactivate: None,
        }
    }

    fn oneshot(timeout: Option<u32>) -> LayerBehavior {
        LayerBehavior {
            name: None,
            mode: LayerMode::Oneshot,
            timeout_ms: timeout,
            deactivate: None,
        }
    }

    #[test]
    fn intercepted_key_release_clears_previously_tracked_press() {
        use crate::KeyBinding;
        use crate::input::{IncomingKeyEvent, InputEngine, InterceptState, KeyTransition};

        let mut manager = HotkeyManager::new();
        manager.bind(vec![step('a')], None, Action::Reload);
        let mut engine = InputEngine::new(manager);
        let now = Instant::now();
        engine.process(
            now,
            IncomingKeyEvent::Transition {
                key: Key::Char('a'),
                transition: KeyTransition::Down,
            },
            Modifiers::NONE,
            "",
        );
        assert!(engine.activate_intercept(
            InterceptState::Pass,
            KeyBinding {
                key: Key::Esc,
                modifiers: Modifiers::NONE
            }
        ));
        engine.process(
            now,
            IncomingKeyEvent::Transition {
                key: Key::Char('a'),
                transition: KeyTransition::Up,
            },
            Modifiers::NONE,
            "",
        );
        assert!(
            engine.hotkeys().observed_downs.is_empty(),
            "release during interception must clear pressed state"
        );
        assert!(
            engine.hotkeys().active_activations.is_empty(),
            "release during interception must clear active bindings"
        );
    }

    #[test]
    fn released_keys_do_not_retain_stale_modifier_combinations() {
        let mut manager = HotkeyManager::new();
        let now = Instant::now();
        let binding = HotkeyStep::new(Key::Char('a'), Modifiers::COMMAND);
        manager.bind(vec![binding], None, Action::Reload);

        let down = manager.process(now, Key::Char('a'), Modifiers::COMMAND, true, "");
        assert!(down.handled, "configured binding should be intercepted");
        manager.process(now, Key::Char('a'), Modifiers::NONE, false, "");

        for code in 0x400..0x500 {
            let key = Key::Char(char::from_u32(code).expect("valid test character"));
            manager.process(now, key.clone(), Modifiers::SHIFT, true, "");
            manager.process(now, key, Modifiers::NONE, false, "");
        }

        assert!(
            manager.observed_downs.is_empty(),
            "released keys must not remain in the observed-key set"
        );
        assert!(
            manager.active_activations.is_empty(),
            "released bindings must not remain active"
        );
    }

    #[test]
    fn compiled_bindings_start_with_fresh_input_state() {
        let now = Instant::now();
        let mut manager = HotkeyManager::new();
        manager.register_layer(vec![step('a')], None, None, sticky(None));
        manager.bind(vec![step('a'), step('x')], None, Action::Reload);
        assert!(
            manager
                .process(now, Key::Char('a'), Modifiers::NONE, true, "")
                .handled
        );
        let mut fresh = manager.into_bindings().into_hotkey_manager();
        assert!(fresh.active_layer_names().is_empty());
        assert!(
            !fresh
                .process(now, Key::Char('x'), Modifiers::NONE, true, "")
                .handled
        );
        assert!(
            fresh
                .process(now, Key::Char('a'), Modifiers::NONE, true, "")
                .handled
        );
        assert_eq!(
            fresh
                .process(now, Key::Char('x'), Modifiers::NONE, true, "")
                .action,
            Some(Action::Reload)
        );
    }

    #[test]
    fn oneshot_exits_after_hit() {
        let mut mgr = HotkeyManager::new();
        mgr.register_layer(vec![step('a')], None, None, oneshot(None));
        mgr.bind(vec![step('a'), step('b')], None, Action::Reload);

        assert!(
            mgr.process(Instant::now(), Key::Char('a'), Modifiers::NONE, true, "")
                .handled
        );
        let hit = mgr.process(Instant::now(), Key::Char('b'), Modifiers::NONE, true, "");
        assert!(hit.action.is_some());

        let second = mgr.process(Instant::now(), Key::Char('b'), Modifiers::NONE, true, "");
        assert!(!second.handled);
    }

    #[test]
    fn system_one_shot_completes_press_state() {
        let mut mgr = HotkeyManager::new();
        let power = HotkeyStep::new(Key::Power, Modifiers::NONE);
        mgr.bind(vec![power], None, Action::Reload);

        let [down, up] = mgr.process_one_shot(Instant::now(), Key::Power, Modifiers::NONE, "");
        assert!(matches!(down.action, Some(Action::Reload)));
        assert!(up.handled);

        let [next_down, next_up] =
            mgr.process_one_shot(Instant::now(), Key::Power, Modifiers::NONE, "");
        assert!(matches!(next_down.action, Some(Action::Reload)));
        assert!(next_up.handled);
    }

    #[test]
    fn oneshot_exits_after_miss() {
        let mut mgr = HotkeyManager::new();
        mgr.register_layer(vec![step('a')], None, None, oneshot(None));
        mgr.bind(vec![step('a'), step('b')], None, Action::Reload);

        assert!(
            mgr.process(Instant::now(), Key::Char('a'), Modifiers::NONE, true, "")
                .handled
        );
        let miss = mgr.process(Instant::now(), Key::Char('z'), Modifiers::NONE, true, "");
        assert!(!miss.handled);

        let after = mgr.process(Instant::now(), Key::Char('b'), Modifiers::NONE, true, "");
        assert!(!after.handled);
    }

    #[test]
    fn sticky_stays_after_hit() {
        let mut mgr = HotkeyManager::new();
        mgr.register_layer(vec![step('a')], None, None, sticky(None));
        mgr.bind(vec![step('a'), step('b')], None, Action::Reload);

        assert!(
            mgr.process(Instant::now(), Key::Char('a'), Modifiers::NONE, true, "")
                .handled
        );
        assert!(
            mgr.process(Instant::now(), Key::Char('b'), Modifiers::NONE, true, "")
                .action
                .is_some()
        );
        assert!(
            mgr.process(Instant::now(), Key::Char('b'), Modifiers::NONE, true, "")
                .action
                .is_some()
        );
    }

    #[test]
    fn nested_miss_exits_layers_when_no_ancestor_matches() {
        let mut mgr = HotkeyManager::new();
        mgr.register_layer(vec![step('a')], None, None, sticky(None));
        mgr.register_layer(vec![step('a'), step('c')], None, None, sticky(None));
        mgr.bind(vec![step('a'), step('x')], None, Action::Reload);
        mgr.bind(vec![step('a'), step('c'), step('y')], None, Action::Quit);

        assert!(
            mgr.process(Instant::now(), Key::Char('a'), Modifiers::NONE, true, "")
                .handled
        );
        assert!(
            mgr.process(Instant::now(), Key::Char('c'), Modifiers::NONE, true, "")
                .handled
        );

        let miss = mgr.process(Instant::now(), Key::Char('z'), Modifiers::NONE, true, "");
        assert!(!miss.handled);

        let parent_hit = mgr.process(Instant::now(), Key::Char('x'), Modifiers::NONE, true, "");
        assert!(!parent_hit.handled);
    }

    #[test]
    fn nested_oneshot_exits_all_oneshot_layers() {
        let mut mgr = HotkeyManager::new();
        mgr.register_layer(
            vec![step('a')],
            None,
            None,
            LayerBehavior {
                name: Some("parent".to_string()),
                mode: LayerMode::Oneshot,
                timeout_ms: None,
                deactivate: None,
            },
        );
        mgr.register_layer(
            vec![step('a'), step('c')],
            None,
            None,
            LayerBehavior {
                name: Some("child".to_string()),
                mode: LayerMode::Oneshot,
                timeout_ms: None,
                deactivate: None,
            },
        );
        mgr.bind(vec![step('a'), step('c'), step('x')], None, Action::Reload);

        assert!(
            mgr.process(Instant::now(), Key::Char('a'), Modifiers::NONE, true, "")
                .handled
        );
        assert!(
            mgr.process(Instant::now(), Key::Char('c'), Modifiers::NONE, true, "")
                .handled
        );

        let hit = mgr.process(Instant::now(), Key::Char('x'), Modifiers::NONE, true, "");
        assert!(hit.action.is_some());
        assert!(mgr.active_layer_names().is_empty());
    }

    #[test]
    fn sticky_parent_oneshot_child_preserves_sticky_parent() {
        let mut mgr = HotkeyManager::new();
        mgr.register_layer(
            vec![step('a')],
            None,
            None,
            LayerBehavior {
                name: Some("parent".to_string()),
                mode: LayerMode::Sticky,
                timeout_ms: None,
                deactivate: None,
            },
        );
        mgr.register_layer(
            vec![step('a'), step('c')],
            None,
            None,
            LayerBehavior {
                name: Some("child".to_string()),
                mode: LayerMode::Oneshot,
                timeout_ms: None,
                deactivate: None,
            },
        );
        mgr.bind(vec![step('a'), step('c'), step('x')], None, Action::Reload);

        assert!(
            mgr.process(Instant::now(), Key::Char('a'), Modifiers::NONE, true, "")
                .handled
        );
        assert!(
            mgr.process(Instant::now(), Key::Char('c'), Modifiers::NONE, true, "")
                .handled
        );

        let hit = mgr.process(Instant::now(), Key::Char('x'), Modifiers::NONE, true, "");
        assert!(hit.action.is_some());
        assert_eq!(mgr.active_layer_names(), vec!["parent".to_string()]);
    }

    #[test]
    fn deactivate_is_consumed() {
        let mut mgr = HotkeyManager::new();
        mgr.register_layer(
            vec![step('a')],
            None,
            None,
            LayerBehavior {
                name: None,
                mode: LayerMode::Sticky,
                timeout_ms: None,
                deactivate: Some(step('d')),
            },
        );
        mgr.bind(vec![step('a'), step('x')], None, Action::Reload);

        assert!(
            mgr.process(Instant::now(), Key::Char('a'), Modifiers::NONE, true, "")
                .handled
        );
        assert!(
            mgr.process(Instant::now(), Key::Char('d'), Modifiers::NONE, true, "")
                .handled
        );
        assert!(
            mgr.process(Instant::now(), Key::Char('d'), Modifiers::NONE, false, "")
                .handled
        );

        let after = mgr.process(Instant::now(), Key::Char('x'), Modifiers::NONE, true, "");
        assert!(!after.handled);
    }

    #[test]
    fn timeout_expires_layer() {
        let mut mgr = HotkeyManager::new();
        let now = Instant::now();
        mgr.register_layer(vec![step('a')], None, None, sticky(Some(5)));
        mgr.bind(vec![step('a'), step('x')], None, Action::Reload);
        assert!(
            mgr.process(now, Key::Char('a'), Modifiers::NONE, true, "")
                .handled
        );
        let result = mgr.process(
            now + Duration::from_millis(5),
            Key::Char('x'),
            Modifiers::NONE,
            true,
            "",
        );
        assert!(!result.handled, "layer should expire at its deadline");
    }

    #[test]
    fn timeout_resets_on_handled_key() {
        let mut mgr = HotkeyManager::new();
        let now = Instant::now();
        mgr.register_layer(vec![step('a')], None, None, sticky(Some(100)));
        mgr.bind(vec![step('a'), step('x')], None, Action::Reload);
        assert!(
            mgr.process(now, Key::Char('a'), Modifiers::NONE, true, "")
                .handled
        );
        assert!(
            mgr.process(
                now + Duration::from_millis(60),
                Key::Char('x'),
                Modifiers::NONE,
                true,
                ""
            )
            .action
            .is_some()
        );
        assert!(
            mgr.process(
                now + Duration::from_millis(110),
                Key::Char('x'),
                Modifiers::NONE,
                true,
                ""
            )
            .action
            .is_some(),
            "handled input must extend the original deadline"
        );
    }

    #[test]
    fn timeout_does_not_reset_on_unhandled_event() {
        let mut mgr = HotkeyManager::new();
        let now = Instant::now();
        mgr.register_layer(vec![step('a')], None, None, sticky(Some(20)));
        mgr.bind(vec![step('a'), step('x')], None, Action::Reload);
        assert!(
            mgr.process(now, Key::Char('a'), Modifiers::NONE, true, "")
                .handled
        );
        let _ = mgr.process(
            now + Duration::from_millis(15),
            Key::Char('q'),
            Modifiers::NONE,
            false,
            "",
        );
        let result = mgr.process(
            now + Duration::from_millis(20),
            Key::Char('x'),
            Modifiers::NONE,
            true,
            "",
        );
        assert!(
            !result.handled,
            "unhandled input must not extend the deadline"
        );
    }
    #[test]
    fn up_only_event_executes_action() {
        let mut mgr = HotkeyManager::new();
        mgr.bind(vec![step('a')], None, Action::Reload);

        // Simulate a key-up without a preceding key-down for 'a'.
        let hit = mgr.process(Instant::now(), Key::Char('a'), Modifiers::NONE, false, "");
        assert!(matches!(hit.action, Some(Action::Reload)));
    }

    #[test]
    fn app_layer_activation_shadows_global_only_in_that_app() {
        let mut mgr = HotkeyManager::new();
        mgr.register_layer(
            vec![step('a')],
            None,
            None,
            LayerBehavior {
                name: Some("global".to_string()),
                mode: LayerMode::Sticky,
                timeout_ms: None,
                deactivate: None,
            },
        );
        mgr.bind(vec![step('a'), step('x')], None, Action::Reload);

        mgr.register_layer(
            vec![step('a')],
            Some(AppSelector::Exact("Chrome".to_string())),
            Some("Chrome".to_string()),
            LayerBehavior {
                name: Some("app".to_string()),
                mode: LayerMode::Sticky,
                timeout_ms: None,
                deactivate: None,
            },
        );
        mgr.bind(
            vec![step('a'), step('x')],
            Some(AppSelector::Exact("Chrome".to_string())),
            Action::Quit,
        );

        assert!(
            mgr.process(
                Instant::now(),
                Key::Char('a'),
                Modifiers::NONE,
                true,
                "Chrome"
            )
            .handled
        );
        let app_hit = mgr.process(
            Instant::now(),
            Key::Char('x'),
            Modifiers::NONE,
            true,
            "Chrome",
        );
        assert!(matches!(app_hit.action, Some(Action::Quit)));

        mgr.clear_active_layers();
        assert!(
            mgr.process(
                Instant::now(),
                Key::Char('a'),
                Modifiers::NONE,
                true,
                "Terminal"
            )
            .handled
        );
        let global_hit = mgr.process(
            Instant::now(),
            Key::Char('x'),
            Modifiers::NONE,
            true,
            "Terminal",
        );
        assert!(matches!(global_hit.action, Some(Action::Reload)));
    }

    #[test]
    fn app_binding_shadows_global_layer_only_in_that_app() {
        let mut mgr = HotkeyManager::new();
        mgr.register_layer(
            vec![step('a')],
            None,
            None,
            LayerBehavior {
                name: Some("global".to_string()),
                mode: LayerMode::Sticky,
                timeout_ms: None,
                deactivate: None,
            },
        );
        mgr.bind(vec![step('a'), step('x')], None, Action::Reload);
        mgr.bind(
            vec![step('a')],
            Some(AppSelector::Exact("Chrome".to_string())),
            Action::Quit,
        );

        let app_hit = mgr.process(
            Instant::now(),
            Key::Char('a'),
            Modifiers::NONE,
            true,
            "Chrome",
        );
        assert!(matches!(app_hit.action, Some(Action::Quit)));

        mgr.clear_active_layers();
        assert!(
            mgr.process(
                Instant::now(),
                Key::Char('a'),
                Modifiers::NONE,
                true,
                "Terminal"
            )
            .handled
        );
        let global_hit = mgr.process(
            Instant::now(),
            Key::Char('x'),
            Modifiers::NONE,
            true,
            "Terminal",
        );
        assert!(matches!(global_hit.action, Some(Action::Reload)));
    }

    #[test]
    fn app_selector_specificity_prefers_exact_over_any() {
        let mut mgr = HotkeyManager::new();
        mgr.bind(
            vec![step('a')],
            Some(AppSelector::Any(vec![
                "Terminal".to_string(),
                "Ghostty".to_string(),
            ])),
            Action::Reload,
        );
        mgr.bind(
            vec![step('a')],
            Some(AppSelector::Exact("Terminal".to_string())),
            Action::Quit,
        );

        let hit = mgr.process(
            Instant::now(),
            Key::Char('a'),
            Modifiers::NONE,
            true,
            "Terminal",
        );
        assert!(matches!(hit.action, Some(Action::Quit)));
    }

    #[test]
    fn app_selector_last_match_wins_for_same_specificity() {
        let mut mgr = HotkeyManager::new();
        mgr.bind(
            vec![step('a')],
            Some(AppSelector::Any(vec!["Terminal".to_string()])),
            Action::Reload,
        );
        mgr.bind(
            vec![step('a')],
            Some(AppSelector::Any(vec!["Terminal".to_string()])),
            Action::Quit,
        );

        let hit = mgr.process(
            Instant::now(),
            Key::Char('a'),
            Modifiers::NONE,
            true,
            "Terminal",
        );
        assert!(matches!(hit.action, Some(Action::Quit)));
    }

    #[test]
    fn keyup_only_can_still_activate_layer() {
        let mut mgr = HotkeyManager::new();
        mgr.register_layer(vec![step('l')], None, None, oneshot(None));
        mgr.bind(vec![step('l'), step('x')], None, Action::Reload);

        let up_only = mgr.process(Instant::now(), Key::Char('l'), Modifiers::NONE, false, "");
        assert!(up_only.handled);
        let hit = mgr.process(Instant::now(), Key::Char('x'), Modifiers::NONE, true, "");
        assert!(matches!(hit.action, Some(Action::Reload)));
    }

    #[test]
    fn app_switch_purges_app_scoped_active_layer() {
        let mut mgr = HotkeyManager::new();
        mgr.register_layer(
            vec![step('t')],
            Some(AppSelector::Exact("Google Chrome".to_string())),
            Some("Google Chrome".to_string()),
            LayerBehavior {
                name: Some("tabs".to_string()),
                mode: LayerMode::Sticky,
                timeout_ms: None,
                deactivate: None,
            },
        );

        assert!(
            mgr.process(
                Instant::now(),
                Key::Char('t'),
                Modifiers::NONE,
                true,
                "Google Chrome"
            )
            .handled
        );
        assert_eq!(mgr.active_layer_names(), vec!["tabs".to_string()]);

        let switched = mgr.process(
            Instant::now(),
            Key::Char('z'),
            Modifiers::NONE,
            true,
            "Ghostty",
        );
        assert!(!switched.handled);
        assert!(mgr.active_layer_names().is_empty());
    }

    #[test]
    fn keydown_miss_falls_back_to_root_in_same_event() {
        let mut mgr = HotkeyManager::new();
        mgr.register_layer(
            vec![step('t')],
            Some(AppSelector::Exact("Google Chrome".to_string())),
            Some("Google Chrome".to_string()),
            LayerBehavior {
                name: Some("tabs".to_string()),
                mode: LayerMode::Sticky,
                timeout_ms: None,
                deactivate: None,
            },
        );
        mgr.register_layer(
            vec![step('l')],
            None,
            None,
            LayerBehavior {
                name: Some("launch".to_string()),
                mode: LayerMode::Sticky,
                timeout_ms: None,
                deactivate: None,
            },
        );

        assert!(
            mgr.process(
                Instant::now(),
                Key::Char('t'),
                Modifiers::NONE,
                true,
                "Google Chrome"
            )
            .handled
        );
        let activate_launch = mgr.process(
            Instant::now(),
            Key::Char('l'),
            Modifiers::NONE,
            true,
            "Google Chrome",
        );
        assert!(activate_launch.handled);
        assert_eq!(mgr.active_layer_names(), vec!["launch".to_string()]);
    }

    #[test]
    fn keyup_miss_does_not_fallback_pop_or_activate() {
        let mut mgr = HotkeyManager::new();
        mgr.register_layer(vec![step('a')], None, None, sticky(None));
        mgr.bind(vec![step('a'), step('x')], None, Action::Reload);

        assert!(
            mgr.process(Instant::now(), Key::Char('a'), Modifiers::NONE, true, "")
                .handled
        );
        let miss_up = mgr.process(Instant::now(), Key::Char('z'), Modifiers::NONE, false, "");
        assert!(!miss_up.handled);

        let still_active = mgr.process(Instant::now(), Key::Char('x'), Modifiers::NONE, true, "");
        assert!(matches!(still_active.action, Some(Action::Reload)));
    }

    #[test]
    fn keydown_miss_pops_multiple_layers_until_root_hit() {
        let mut mgr = HotkeyManager::new();
        mgr.register_layer(vec![step('a')], None, None, sticky(None));
        mgr.register_layer(vec![step('a'), step('b')], None, None, sticky(None));
        mgr.bind(vec![step('l')], None, Action::Reload);

        assert!(
            mgr.process(Instant::now(), Key::Char('a'), Modifiers::NONE, true, "")
                .handled
        );
        assert!(
            mgr.process(Instant::now(), Key::Char('b'), Modifiers::NONE, true, "")
                .handled
        );

        let root_hit = mgr.process(Instant::now(), Key::Char('l'), Modifiers::NONE, true, "");
        assert!(matches!(root_hit.action, Some(Action::Reload)));
        assert!(mgr.active_layer_names().is_empty());
    }

    #[test]
    fn resolve_layer_target_prefers_app_local_then_global() {
        let mut mgr = HotkeyManager::new();
        mgr.register_layer(
            vec![step('l')],
            None,
            None,
            LayerBehavior {
                name: Some("launch".to_string()),
                mode: LayerMode::Sticky,
                timeout_ms: None,
                deactivate: None,
            },
        );
        mgr.register_layer(
            vec![step('t')],
            Some(AppSelector::Exact("Google Chrome".to_string())),
            Some("Google Chrome".to_string()),
            LayerBehavior {
                name: Some("app:Google Chrome.launch".to_string()),
                mode: LayerMode::Sticky,
                timeout_ms: None,
                deactivate: None,
            },
        );

        let local = mgr
            .resolve_layer_target_name("launch", Some("Google Chrome"))
            .expect("app-local should resolve");
        assert_eq!(local, "app:Google Chrome.launch");

        let forced_global = mgr
            .resolve_layer_target_name("root.launch", Some("Google Chrome"))
            .expect("global should resolve");
        assert_eq!(forced_global, "launch");
    }

    #[test]
    fn resolve_layer_target_global_scope_cannot_see_app_layers() {
        let mut mgr = HotkeyManager::new();
        mgr.register_layer(
            vec![step('t')],
            Some(AppSelector::Exact("Google Chrome".to_string())),
            Some("Google Chrome".to_string()),
            LayerBehavior {
                name: Some("app:Google Chrome.tabs".to_string()),
                mode: LayerMode::Sticky,
                timeout_ms: None,
                deactivate: None,
            },
        );

        let err = mgr
            .resolve_layer_target_name("tabs", None)
            .expect_err("must fail");
        assert!(err.contains("unknown global layer target"));
    }
}
