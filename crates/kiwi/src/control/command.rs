use super::ControlRequest;
use kiwi_config::{parse_action_str, parse_keybinding_str};
use kiwi_core::{Action, KeyBinding};

/// Validated commands accepted by the application, independent of JSON.
pub(super) enum Command {
    Ping,
    Status,
    Selection(crate::platform::macos::selection::Mode),
    Reload,
    Quit,
    ConfigPath,
    Version,
    LayerList,
    LayerActive,
    LayerActivate(String),
    Send(Vec<KeyBinding>),
    Press(Vec<KeyBinding>),
    Exec(Action),
}

pub(super) struct CommandError {
    pub code: &'static str,
    pub message: String,
}

impl TryFrom<ControlRequest> for Command {
    type Error = CommandError;

    fn try_from(request: ControlRequest) -> Result<Self, Self::Error> {
        fn bindings(raw: Vec<String>) -> Result<Vec<KeyBinding>, CommandError> {
            raw.into_iter()
                .map(|binding| {
                    parse_keybinding_str(&binding).map_err(|message| CommandError {
                        code: "invalid_binding",
                        message,
                    })
                })
                .collect()
        }
        Ok(match request {
            ControlRequest::Ping => Self::Ping,
            ControlRequest::Selection { mode } => Self::Selection(mode),
            ControlRequest::Status => Self::Status,
            ControlRequest::Reload => Self::Reload,
            ControlRequest::Quit => Self::Quit,
            ControlRequest::ConfigPath => Self::ConfigPath,
            ControlRequest::Version => Self::Version,
            ControlRequest::LayerList => Self::LayerList,
            ControlRequest::LayerActive => Self::LayerActive,
            ControlRequest::LayerActivate { layer } => Self::LayerActivate(layer),
            ControlRequest::Send { bindings: raw } => Self::Send(bindings(raw)?),
            ControlRequest::Press { bindings: raw } => Self::Press(bindings(raw)?),
            ControlRequest::Exec { action } => {
                let action = parse_action_str(&action).map_err(|message| CommandError {
                    code: "invalid_action",
                    message,
                })?;
                if contains_shell(&action) {
                    return Err(CommandError {
                        code: "forbidden_action",
                        message: "shell actions are not allowed".into(),
                    });
                }
                Self::Exec(action)
            }
        })
    }
}

pub(super) fn contains_shell(action: &Action) -> bool {
    match action {
        Action::Shell(_) => true,
        Action::Sequence(actions) => actions.iter().any(contains_shell),
        _ => false,
    }
}
