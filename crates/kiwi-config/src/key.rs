pub use kiwi_core::{Key, KeyBinding, Modifiers};

pub(crate) fn binding_parts(raw: &str) -> impl Iterator<Item = &str> {
    raw.trim_start_matches('@')
        .split(|c: char| c == '+' || c.is_whitespace())
        .filter(|part| !part.is_empty())
}

/// Parses a standalone key binding without config-defined modifier aliases.
///
/// Runtime interfaces use this parser. Config parsing uses the span-aware
/// parser, which additionally resolves aliases and reports source diagnostics.
pub fn parse_keybinding_str(raw: &str) -> Result<KeyBinding, String> {
    use crate::config::{ValidationContext, binding::parse_keybinding, error::ConfigError};
    use miette::{NamedSource, SourceSpan};
    use std::collections::HashMap;

    if binding_parts(raw).next().is_none() {
        return Err("binding is empty".to_string());
    }
    let src = NamedSource::new("binding", raw.to_string());
    let aliases = HashMap::new();
    let context = ValidationContext {
        src: &src,
        modifier_map: &aliases,
        modifier_names: Vec::new(),
        app_aliases: HashMap::new(),
        app_groups: HashMap::new(),
    };
    let mut errors = Vec::new();
    let parsed = parse_keybinding(
        raw,
        SourceSpan::new(0.into(), raw.len()),
        &mut errors,
        &context,
    );
    if let Some(error) = errors.into_iter().next() {
        return Err(match error {
            ConfigError::InvalidBinding { message, .. } => message,
            ConfigError::BindingTypo { typo, .. } => {
                format!("invalid key or modifier in binding: '{typo}'")
            }
            other => other.to_string(),
        });
    }
    parsed.ok_or_else(|| format!("binding '{raw}' does not contain a key"))
}

#[cfg(test)]
mod tests {
    use super::{Key, KeyBinding, Modifiers, parse_keybinding_str};

    #[test]
    fn parses_standalone_keybinding() {
        assert_eq!(
            parse_keybinding_str("cmd+shift+k"),
            Ok(KeyBinding {
                modifiers: Modifiers::COMMAND | Modifiers::SHIFT,
                key: Key::Char('k'),
            })
        );
    }

    #[test]
    fn config_and_control_reject_multiple_base_keys() {
        let binding = "cmd+j+k";
        assert!(parse_keybinding_str(binding).is_err());
        let config = format!("[binds]\n\"{binding}\" = \"reload\"\n");
        assert!(crate::parse_config(&config, "test.toml".into()).is_err());
    }
}
