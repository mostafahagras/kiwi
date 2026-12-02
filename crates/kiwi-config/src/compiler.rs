use crate::{AppSelector, Config, KeyBinding, Layer};
use kiwi_core::hotkey::{CompiledBindings, HotkeyManager, HotkeyStep, LayerBehavior};
use std::collections::HashMap;

#[derive(Clone, Copy, PartialEq, Eq)]
enum KeyUsageKind {
    Binding,
    LayerActivation,
}

#[derive(Clone, Default)]
struct LayerScope {
    selector: Option<AppSelector>,
    label: Option<String>,
    name_prefix: String,
}

struct Compiler {
    manager: HotkeyManager,
    seen: HashMap<(Option<String>, HotkeyStep), KeyUsageKind>,
}

impl Compiler {
    fn new() -> Self {
        Self {
            manager: HotkeyManager::new(),
            seen: HashMap::new(),
        }
    }

    fn register_usage(
        &mut self,
        scope: Option<&str>,
        step: &HotkeyStep,
        usage: KeyUsageKind,
    ) -> Result<(), String> {
        let key = (scope.map(str::to_string), step.clone());
        if let Some(existing) = self.seen.get(&key)
            && *existing != usage
        {
            let scope_label = scope.unwrap_or("global");
            let (left, right) = match (existing, usage) {
                (KeyUsageKind::Binding, KeyUsageKind::LayerActivation) => {
                    ("binding", "layer activation")
                }
                (KeyUsageKind::LayerActivation, KeyUsageKind::Binding) => {
                    ("layer activation", "binding")
                }
                _ => ("binding", "binding"),
            };
            return Err(format!(
                "key conflict in scope '{scope_label}' for '{step}': {left} conflicts with {right}"
            ));
        }

        self.seen.insert(key, usage);
        Ok(())
    }

    fn register_layer(
        &mut self,
        prefix: Vec<HotkeyStep>,
        scope: LayerScope,
        trigger: &KeyBinding,
        layer: &Layer,
    ) -> Result<(), String> {
        let mut layer_prefix = prefix;
        let activation_step = HotkeyStep::new(trigger.key.clone(), trigger.modifiers);
        self.register_usage(
            scope.label.as_deref(),
            &activation_step,
            KeyUsageKind::LayerActivation,
        )?;
        layer_prefix.push(activation_step);

        let layer_name = if scope.name_prefix.is_empty() {
            layer.name.clone()
        } else {
            format!("{}.{}", scope.name_prefix, layer.name)
        };
        let behavior = LayerBehavior {
            name: Some(layer_name.clone()),
            mode: layer.mode,
            timeout_ms: layer.timeout,
            deactivate: layer
                .deactivate
                .as_ref()
                .map(|key| HotkeyStep::new(key.key.clone(), key.modifiers)),
        };
        self.manager.register_layer(
            layer_prefix.clone(),
            scope.selector.clone(),
            scope.label.clone(),
            behavior,
        );

        for (binding, action) in &layer.binds {
            let mut sequence = layer_prefix.clone();
            sequence.push(HotkeyStep::new(binding.key.clone(), binding.modifiers));
            self.manager
                .bind(sequence, scope.selector.clone(), action.clone());
        }

        for (trigger, child_layer) in &layer.children {
            let child_scope = LayerScope {
                name_prefix: layer_name.clone(),
                ..scope.clone()
            };
            self.register_layer(layer_prefix.clone(), child_scope, trigger, child_layer)?;
        }

        Ok(())
    }

    fn compile(mut self, config: &Config) -> Result<HotkeyManager, String> {
        for (binding, action) in &config.global_binds {
            let step = HotkeyStep::new(binding.key.clone(), binding.modifiers);
            self.register_usage(None, &step, KeyUsageKind::Binding)?;
            self.manager.bind(vec![step], None, action.clone());
        }

        for (trigger, layer) in &config.layers {
            self.register_layer(Vec::new(), LayerScope::default(), trigger, layer)?;
        }

        for entry in &config.apps {
            for (binding, action) in &entry.app.binds {
                let step = HotkeyStep::new(binding.key.clone(), binding.modifiers);
                self.register_usage(Some(&entry.label), &step, KeyUsageKind::Binding)?;
                self.manager
                    .bind(vec![step], Some(entry.selector.clone()), action.clone());
            }

            let scope = LayerScope {
                selector: Some(entry.selector.clone()),
                label: Some(entry.label.clone()),
                name_prefix: format!("app:{}", entry.label),
            };
            for (trigger, layer) in &entry.app.children {
                self.register_layer(Vec::new(), scope.clone(), trigger, layer)?;
            }
        }

        Ok(self.manager)
    }
}

/// Compiles validated configuration into the runtime hotkey state machine.
pub fn compile_config(config: &Config) -> Result<CompiledBindings, String> {
    Compiler::new()
        .compile(config)
        .map(HotkeyManager::into_bindings)
}

#[cfg(test)]
mod tests {
    use super::compile_config;
    use std::path::PathBuf;

    #[test]
    fn rejects_global_binding_and_layer_activation_conflict() {
        let raw = r#"
[binds]
"cmd+e" = "reload"

[layer.nav]
activate = "cmd+e"
"j" = "reload"
"#;
        let config = crate::parse_config(raw, PathBuf::from("test.toml")).expect("config parses");

        let err = match compile_config(&config) {
            Ok(_) => panic!("expected global conflict"),
            Err(err) => err,
        };
        assert!(err.contains("scope 'global'"));
        assert!(err.contains("cmd+e"));
    }

    #[test]
    fn rejects_app_binding_and_layer_activation_conflict() {
        let raw = r#"
[app."Google Chrome"]
"cmd+e" = "reload"

[app."Google Chrome".nav]
activate = "cmd+e"
"j" = "reload"
"#;
        let config = crate::parse_config(raw, PathBuf::from("test.toml")).expect("config parses");

        let err = match compile_config(&config) {
            Ok(_) => panic!("expected app conflict"),
            Err(err) => err,
        };
        assert!(err.contains("scope 'Google Chrome'"));
        assert!(err.contains("cmd+e"));
    }

    #[test]
    fn allows_same_key_in_different_scopes() {
        let raw = r#"
[binds]
"cmd+e" = "reload"

[app."Google Chrome"]
"cmd+e" = "quit"
"#;
        let config = crate::parse_config(raw, PathBuf::from("test.toml")).expect("config parses");

        assert!(compile_config(&config).is_ok());
    }
}
