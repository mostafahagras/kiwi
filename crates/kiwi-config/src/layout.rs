/// Resolves user-facing keyboard layout names to canonical platform IDs.
pub trait LayoutResolver {
    fn resolve(&self, input: &str) -> Option<String>;
    fn suggest(&self, input: &str) -> Option<String>;
}

/// Default parser behavior when no platform resolver is available.
///
/// Product entry points should use `parse_config_with_layout_resolver` so layout
/// availability is validated against the host system.
pub struct UnvalidatedLayoutResolver;

impl LayoutResolver for UnvalidatedLayoutResolver {
    fn resolve(&self, input: &str) -> Option<String> {
        let input = input.replace('-', "–");
        if input.contains('.') {
            Some(input)
        } else {
            Some(format!("com.apple.keylayout.{input}"))
        }
    }

    fn suggest(&self, _input: &str) -> Option<String> {
        None
    }
}

fn normalize_input(input: &str) -> String {
    let processed = input.replace('-', "–");
    if processed.contains('.') {
        processed.to_lowercase()
    } else {
        format!("com.apple.keylayout.{processed}").to_lowercase()
    }
}

pub fn resolve_from_available(input: &str, available: &[String]) -> Option<String> {
    let target = normalize_input(input);
    let apple_prefix = "com.apple.keylayout.";

    available.iter().find_map(|id| {
        let normalized = id.to_lowercase();
        if normalized == target
            || normalized
                .strip_prefix(apple_prefix)
                .is_some_and(|stripped| stripped == target)
        {
            Some(id.clone())
        } else {
            None
        }
    })
}

pub fn suggest_from_available(input: &str, available: &[String]) -> Option<String> {
    if resolve_from_available(input, available).is_some() {
        return None;
    }

    let target = normalize_input(input);
    let apple_prefix = "com.apple.keylayout.";
    let best_match = available.iter().min_by_key(|id| {
        let normalized = id.to_lowercase();
        let full_distance = strsim::levenshtein(&normalized, &target);
        let stripped_distance = normalized
            .strip_prefix(apple_prefix)
            .map(|name| strsim::levenshtein(name, &target))
            .unwrap_or(full_distance);
        full_distance.min(stripped_distance)
    })?;

    if strsim::levenshtein(&best_match.to_lowercase(), &target) > 5 {
        return None;
    }

    Some(
        best_match
            .strip_prefix(apple_prefix)
            .unwrap_or(best_match)
            .to_string(),
    )
}

#[cfg(test)]
mod tests {
    use super::{
        LayoutResolver, UnvalidatedLayoutResolver, resolve_from_available, suggest_from_available,
    };

    fn layouts() -> Vec<String> {
        vec![
            "com.apple.keylayout.ABC".to_string(),
            "com.apple.keylayout.British".to_string(),
        ]
    }

    #[test]
    fn resolves_short_and_canonical_layout_names() {
        assert_eq!(
            resolve_from_available("ABC", &layouts()).as_deref(),
            Some("com.apple.keylayout.ABC")
        );
        assert_eq!(
            resolve_from_available("com.apple.keylayout.British", &layouts()).as_deref(),
            Some("com.apple.keylayout.British")
        );
    }

    #[test]
    fn suggests_close_layout_name() {
        assert_eq!(
            suggest_from_available("Britsh", &layouts()).as_deref(),
            Some("British")
        );
    }

    #[test]
    fn unvalidated_resolver_still_canonicalizes_apple_aliases() {
        assert_eq!(
            UnvalidatedLayoutResolver.resolve("ABC").as_deref(),
            Some("com.apple.keylayout.ABC")
        );
    }
}
