use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Deserialize, Serialize)]
#[serde(tag = "cmd", rename_all = "snake_case")]
pub enum ControlRequest {
    Ping,
    Status,
    Selection {
        mode: crate::platform::macos::selection::Mode,
    },
    Reload,
    Quit,
    ConfigPath,
    Version,
    LayerList,
    LayerActive,
    LayerActivate {
        layer: String,
    },
    Send {
        bindings: Vec<String>,
    },
    Press {
        bindings: Vec<String>,
    },
    Exec {
        action: String,
    },
}

#[derive(Debug, Deserialize, Serialize)]
pub struct ControlResponse {
    pub ok: bool,
    pub code: Option<String>,
    pub message: Option<String>,
    pub data: Option<Value>,
}

impl ControlResponse {
    pub(super) fn ok(data: Value) -> Self {
        Self {
            ok: true,
            code: None,
            message: None,
            data: Some(data),
        }
    }

    pub(super) fn err(code: &str, message: impl Into<String>) -> Self {
        Self {
            ok: false,
            code: Some(code.to_string()),
            message: Some(message.into()),
            data: None,
        }
    }
}
