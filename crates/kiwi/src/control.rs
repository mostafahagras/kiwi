mod command;
mod protocol;

pub use protocol::{ControlRequest, ControlResponse};

use crate::cli::error::CliError;
use crate::runtime::{DaemonRuntime, InterceptState};
use command::Command;
use kiwi_core::Action;
use serde_json::json;
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::sync::Arc;
use tracing::{debug, error};

pub struct ControlState {
    pub runtime: Arc<DaemonRuntime>,
    pub socket_path: PathBuf,
}

pub fn default_socket_path() -> Result<PathBuf, CliError> {
    let home = std::env::var("HOME")
        .map_err(|_| CliError::new("HOME not set; cannot resolve control socket path"))?;
    Ok(PathBuf::from(home).join(".kiwi").join("kiwi.sock"))
}

pub fn spawn_control_server(state: ControlState) -> Result<(), CliError> {
    if let Some(parent) = state.socket_path.parent() {
        fs::create_dir_all(parent).map_err(|e| {
            CliError::new(format!(
                "failed to create control directory {}: {e}",
                parent.display()
            ))
        })?;
        fs::set_permissions(parent, fs::Permissions::from_mode(0o700)).map_err(|e| {
            CliError::new(format!(
                "failed to set control directory permissions {}: {e}",
                parent.display()
            ))
        })?;
    }

    if state.socket_path.exists() {
        fs::remove_file(&state.socket_path).map_err(|e| {
            CliError::new(format!(
                "failed to remove stale control socket {}: {e}",
                state.socket_path.display()
            ))
        })?;
    }

    let listener = UnixListener::bind(&state.socket_path).map_err(|e| {
        CliError::new(format!(
            "failed to bind control socket {}: {e}",
            state.socket_path.display()
        ))
    })?;

    fs::set_permissions(&state.socket_path, fs::Permissions::from_mode(0o600)).map_err(|e| {
        CliError::new(format!(
            "failed to set control socket permissions {}: {e}",
            state.socket_path.display()
        ))
    })?;

    std::thread::Builder::new()
        .name("kiwi-control-server".to_string())
        .spawn(move || {
            for stream in listener.incoming() {
                match stream {
                    Ok(stream) => {
                        // This server thread has no AppKit run loop to drain temporary objects.
                        let result = objc2::rc::autoreleasepool(|_| handle_client(stream, &state));
                        if let Err(err) = result {
                            error!("control client error: {err}");
                        }
                    }
                    Err(err) => error!("control server accept error: {err}"),
                }
            }
        })
        .map_err(|e| CliError::new(format!("failed to start control server thread: {e}")))?;

    Ok(())
}

fn handle_client(mut stream: UnixStream, state: &ControlState) -> Result<(), String> {
    let mut line = String::new();
    {
        let mut reader = BufReader::new(&mut stream);
        reader
            .read_line(&mut line)
            .map_err(|e| format!("failed reading request: {e}"))?;
    }

    let request: ControlRequest =
        serde_json::from_str(&line).map_err(|e| format!("invalid request json: {e}"))?;

    let response = handle_request(request, state);
    let payload = serde_json::to_string(&response).map_err(|e| format!("encode response: {e}"))?;

    stream
        .write_all(payload.as_bytes())
        .map_err(|e| format!("failed writing response: {e}"))?;
    stream
        .write_all(b"\n")
        .map_err(|e| format!("failed writing response newline: {e}"))?;

    Ok(())
}

fn handle_request(request: ControlRequest, state: &ControlState) -> ControlResponse {
    let command = match Command::try_from(request) {
        Ok(command) => command,
        Err(error) => return ControlResponse::err(error.code, error.message),
    };
    match command {
        Command::Ping => ControlResponse::ok(json!({"pong": true})),
        Command::Selection(mode) => match crate::platform::macos::selection::capture(mode) {
            Ok(result) => ControlResponse::ok(json!(result)),
            Err(message) => ControlResponse::err("selection", message),
        },
        Command::Status => {
            let (layers, intercept) = state.runtime.state_snapshot();
            let intercept = intercept_state_label(intercept);

            ControlResponse::ok(json!({
                "alive": true,
                "pid": std::process::id(),
                "version": env!("CARGO_PKG_VERSION"),
                "config_path": state.runtime.config_path(),
                "uptime_secs": state.runtime.uptime_secs(),
                "active_layers": layers,
                "intercept_mode": intercept,
                "queue_depth": state.runtime.action_queue_depth(),
            }))
        }
        Command::Reload => match state.runtime.reload() {
            Ok(()) => ControlResponse::ok(json!({"reloaded": true})),
            Err(error) => ControlResponse::err("reload_failed", error),
        },
        Command::Quit => match state.runtime.dispatch_action(Action::Quit) {
            Ok(()) => ControlResponse::ok(json!({"quitting": true})),
            Err(error) => ControlResponse::err("internal", error),
        },
        Command::ConfigPath => ControlResponse::ok(json!({
            "config_path": state.runtime.config_path().to_string_lossy()
        })),
        Command::Version => ControlResponse::ok(json!({"version": env!("CARGO_PKG_VERSION")})),
        Command::LayerList => match state.runtime.registered_layer_names() {
            Ok(layers) => ControlResponse::ok(json!({"layers": layers})),
            Err(error) => ControlResponse::err("internal", error),
        },
        Command::LayerActive => ControlResponse::ok(json!({
            "active_layers": state.runtime.active_layer_names()
        })),
        Command::LayerActivate(layer) => {
            let app = crate::window::get_focused_app();
            match state.runtime.activate_named_layer(&layer, &app) {
                Ok(activated) => ControlResponse::ok(json!({"activated": activated})),
                Err(error) => ControlResponse::err("unknown_layer", error),
            }
        }
        Command::Send(bindings) => {
            let mut processed = 0usize;
            for binding in bindings {
                let app = crate::window::get_focused_app();
                let outcome = match state.runtime.process_injected_binding(&binding, &app) {
                    Ok(outcome) => outcome,
                    Err(error) => return ControlResponse::err("internal", error),
                };
                processed += 1;
                debug!(
                    "ctl send injected binding {:?} handled={} dispatched={}",
                    binding, outcome.handled, outcome.dispatched_actions
                );
            }

            ControlResponse::ok(json!({"processed": processed, "failed": 0}))
        }
        Command::Press(bindings) => {
            let mut processed = 0usize;
            for binding in bindings {
                crate::input::send_key_combination(&binding);
                processed += 1;
            }
            ControlResponse::ok(json!({"processed": processed, "failed": 0}))
        }
        Command::Exec(action) => {
            let kind = action_kind(&action);
            match state.runtime.dispatch_action(action) {
                Ok(()) => ControlResponse::ok(json!({"action_kind": kind, "accepted": true})),
                Err(error) => ControlResponse::err("internal", error),
            }
        }
    }
}

pub fn send_control_request(
    socket: Option<PathBuf>,
    request: &ControlRequest,
) -> Result<ControlResponse, CliError> {
    let socket = socket.unwrap_or(default_socket_path()?);
    let mut stream = UnixStream::connect(&socket).map_err(|e| {
        CliError::new(format!(
            "daemon not running or socket unavailable at {}: {e}",
            socket.display()
        ))
    })?;

    let payload = serde_json::to_string(request)
        .map_err(|e| CliError::new(format!("failed to encode request: {e}")))?;
    stream
        .write_all(payload.as_bytes())
        .map_err(|e| CliError::new(format!("failed to send request: {e}")))?;
    stream
        .write_all(b"\n")
        .map_err(|e| CliError::new(format!("failed to finalize request: {e}")))?;

    let mut line = String::new();
    let mut reader = BufReader::new(stream);
    reader
        .read_line(&mut line)
        .map_err(|e| CliError::new(format!("failed to read response: {e}")))?;

    serde_json::from_str(&line)
        .map_err(|e| CliError::new(format!("failed to decode response: {e}")))
}

fn action_kind(action: &Action) -> &'static str {
    match action {
        Action::Shell(_) => "shell",
        Action::Remap(_) => "remap",
        Action::Type(_) => "type",
        Action::SendKey(_) => "send_key",
        Action::Snap(_) => "snap",
        Action::WindowSpace(_) => "window_space",
        Action::WindowSpaceFollow(_) => "window_space_follow",
        Action::Space(_) => "space",
        Action::SpaceCreate => "space_create",
        Action::SpaceDelete => "space_delete",
        Action::SpaceMove(_) => "space_move",
        Action::WindowDisplay(_) => "window_display",
        Action::Resize(_) => "resize",
        Action::Reload => "reload",
        Action::Quit => "quit",
        Action::SleepFor(_) => "sleep_for",
        Action::Swallow(_) => "swallow",
        Action::Pass(_) => "pass",
        Action::Sequence(_) => "sequence",
        Action::Repeat { .. } => "repeat",
        Action::LayerPop => "layer_pop",
        Action::LayerRoot => "layer_root",
        Action::LayerActivate { .. } => "layer_activate",
        Action::MenubarEnable => "menubar_enable",
        Action::MenubarDisable => "menubar_disable",
        Action::MenubarToggle => "menubar_toggle",
        Action::MenubarClick(_) => "menubar_click",
        Action::MenubarShow(_) => "menubar_show",
    }
}

fn intercept_state_label(state: InterceptState) -> &'static str {
    match state {
        InterceptState::None => "none",
        InterceptState::Pass => "pass",
        InterceptState::Swallow => "swallow",
    }
}

#[cfg(test)]
mod tests {
    use super::command::contains_shell;
    use super::{ControlRequest, ControlState, handle_request};
    use crate::runtime::DaemonRuntime;
    use kiwi_config::compile_config;
    use kiwi_config::{Action, parse_action_str};
    use std::path::PathBuf;

    fn control_state(raw_config: &str) -> (ControlState, PathBuf) {
        let path = std::env::temp_dir().join(format!(
            "kiwi-control-test-{}-{}.toml",
            std::process::id(),
            std::thread::current().name().unwrap_or("unnamed")
        ));
        std::fs::write(&path, raw_config).expect("write test config");
        let config = kiwi_config::parse_config(raw_config, path.clone()).expect("parse config");
        let manager = compile_config(&config)
            .expect("compile config")
            .into_hotkey_manager();
        let runtime = DaemonRuntime::new(manager, path.clone());
        runtime.start().expect("start runtime");
        (
            ControlState {
                runtime,
                socket_path: path.with_extension("sock"),
            },
            path,
        )
    }

    #[test]
    fn exec_policy_rejects_shell_in_sequence() {
        let action = Action::Sequence(vec![
            parse_action_str("snap:LeftHalf").expect("snap parse should succeed"),
            parse_action_str("shell:echo hi").expect("shell parse should succeed"),
        ]);
        assert!(contains_shell(&action));
    }

    #[test]
    fn reload_replaces_runtime_hotkey_configuration() {
        let (state, path) = control_state("");
        std::fs::write(
            &path,
            r#"
[layer.nav]
activate = "cmd+n"
j = "reload"
"#,
        )
        .expect("update test config");

        let reload = handle_request(ControlRequest::Reload, &state);
        assert!(reload.ok, "reload failed: {:?}", reload.message);
        let layers = handle_request(ControlRequest::LayerList, &state);
        let names = layers
            .data
            .and_then(|data| data.get("layers").cloned())
            .expect("layer list data");
        assert!(
            names
                .as_array()
                .is_some_and(|items| { items.iter().any(|item| item.as_str() == Some("nav")) })
        );

        std::fs::remove_file(path).expect("remove test config");
    }
    #[test]
    fn rejected_reload_keeps_active_configuration() {
        let (state, path) = control_state(
            r#"
[layer.nav]
activate = "cmd+n"
j = "reload"
"#,
        );
        std::fs::write(
            &path,
            "[layer.broken
",
        )
        .expect("write invalid config");
        let reload = handle_request(ControlRequest::Reload, &state);
        assert!(!reload.ok, "invalid configuration must be rejected");
        let layers = handle_request(ControlRequest::LayerList, &state);
        let names = layers
            .data
            .and_then(|data| data.get("layers").cloned())
            .expect("layer list data");
        assert!(
            names
                .as_array()
                .is_some_and(|items| items.iter().any(|item| item.as_str() == Some("nav"))),
            "previous configuration must remain active"
        );
        std::fs::remove_file(path).expect("remove test config");
    }
    #[test]
    fn exec_reports_when_worker_is_not_running() {
        let runtime = DaemonRuntime::new(
            kiwi_core::hotkey::HotkeyManager::new(),
            PathBuf::from("test.toml"),
        );
        let state = ControlState {
            runtime,
            socket_path: PathBuf::from("unused.sock"),
        };
        let response = handle_request(
            ControlRequest::Exec {
                action: "reload".into(),
            },
            &state,
        );
        assert!(!response.ok, "an unstarted worker must not accept actions");
        assert_eq!(response.code.as_deref(), Some("internal"));
    }
    #[test]
    fn send_rejects_invalid_batch_before_processing_any_binding() {
        let (state, path) = control_state(
            r#"
[layer.nav]
activate = "a"
j = "reload"
"#,
        );
        let response = handle_request(
            ControlRequest::Send {
                bindings: vec!["a".into(), "a+b".into()],
            },
            &state,
        );
        assert!(!response.ok, "invalid binding must reject the batch");
        assert_eq!(response.code.as_deref(), Some("invalid_binding"));
        assert!(
            state.runtime.active_layer_names().is_empty(),
            "no earlier binding should execute"
        );
        std::fs::remove_file(path).expect("remove test config");
    }
}
