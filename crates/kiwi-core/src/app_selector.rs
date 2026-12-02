#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AppSelector {
    Exact(String),
    Any(Vec<String>),
    Not(Box<AppSelector>),
}

impl AppSelector {
    pub fn matches(&self, app: &str) -> bool {
        match self {
            AppSelector::Exact(name) => name == app,
            AppSelector::Any(names) => names.iter().any(|name| name == app),
            AppSelector::Not(inner) => !inner.matches(app),
        }
    }

    pub fn specificity(&self) -> u8 {
        match self {
            AppSelector::Exact(_) => 2,
            AppSelector::Any(_) => 1,
            AppSelector::Not(_) => 0,
        }
    }
}
