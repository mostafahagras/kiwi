#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LayerMode {
    Oneshot,
    Sticky,
}

impl LayerMode {
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "oneshot" => Some(Self::Oneshot),
            "sticky" => Some(Self::Sticky),
            _ => None,
        }
    }
}
