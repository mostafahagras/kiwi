#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct MenuPathCandidate {
    pub(super) path: Vec<String>,
    pub(super) has_submenu: bool,
}

pub(super) fn display_path(path: &[String]) -> String {
    path.join(" > ")
}

pub(super) fn normalize_component(component: &str) -> String {
    component.trim().to_lowercase()
}

fn path_matches_suffix(candidate: &[String], target: &[String]) -> bool {
    if target.is_empty() || candidate.len() < target.len() {
        return false;
    }

    candidate[candidate.len() - target.len()..]
        .iter()
        .zip(target)
        .all(|(left, right)| normalize_component(left) == normalize_component(right))
}

pub(super) fn match_menu_candidates(
    candidates: &[MenuPathCandidate],
    target: &[String],
    leaf_only: bool,
) -> Result<usize, String> {
    let normalized_target = target
        .iter()
        .map(|component| normalize_component(component))
        .collect::<Vec<_>>();
    if normalized_target.is_empty() {
        return Err("menu path cannot be empty".into());
    }

    let hits = candidates
        .iter()
        .enumerate()
        .filter(|(_, candidate)| !leaf_only || !candidate.has_submenu)
        .filter(|(_, candidate)| path_matches_suffix(&candidate.path, &normalized_target))
        .map(|(index, _)| index)
        .collect::<Vec<_>>();

    match hits.as_slice() {
        [] => Err(format!("no menu item matches '{}'", display_path(target))),
        [index] => Ok(*index),
        _ => {
            let mut paths = hits
                .iter()
                .map(|index| display_path(&candidates[*index].path))
                .collect::<Vec<_>>();
            paths.sort();
            paths.dedup();
            Err(format!(
                "menu path '{}' is ambiguous; matches: {}",
                display_path(target),
                paths.join(", ")
            ))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{MenuPathCandidate, match_menu_candidates};

    fn candidate(path: &[&str], has_submenu: bool) -> MenuPathCandidate {
        MenuPathCandidate {
            path: path.iter().map(|part| part.to_string()).collect(),
            has_submenu,
        }
    }

    #[test]
    fn exact_path_match_wins() {
        let candidates = vec![
            candidate(&["File"], true),
            candidate(&["File", "New Tab"], false),
            candidate(&["Edit", "Copy"], false),
        ];
        let index = match_menu_candidates(&candidates, &["File".into(), "New Tab".into()], true)
            .expect("should match");
        assert_eq!(index, 1);
    }

    #[test]
    fn unique_leaf_suffix_matches() {
        let candidates = vec![
            candidate(&["File", "New Tab"], false),
            candidate(&["Edit", "Copy"], false),
        ];
        let index =
            match_menu_candidates(&candidates, &["Copy".into()], true).expect("should match");
        assert_eq!(index, 1);
    }

    #[test]
    fn ambiguous_suffix_is_rejected() {
        let candidates = vec![
            candidate(&["File", "Copy"], false),
            candidate(&["Edit", "Copy"], false),
        ];
        let error = match_menu_candidates(&candidates, &["Copy".into()], true)
            .expect_err("should be ambiguous");
        assert!(error.contains("ambiguous"));
        assert!(error.contains("File > Copy"));
        assert!(error.contains("Edit > Copy"));
    }
}
