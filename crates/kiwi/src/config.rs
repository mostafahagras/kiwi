use kiwi_config::Config;
use miette::{Report, miette};
use std::path::{Path, PathBuf};

pub(crate) fn resolve_config_path(
    override_path: Option<PathBuf>,
) -> Result<PathBuf, std::io::Error> {
    let home = std::env::var("HOME").ok().map(PathBuf::from);
    let cwd = std::env::current_dir()?;
    resolve_config_path_inner(override_path, home, cwd)
}

fn resolve_config_path_inner(
    override_path: Option<PathBuf>,
    home: Option<PathBuf>,
    cwd: PathBuf,
) -> Result<PathBuf, std::io::Error> {
    if let Some(path) = override_path {
        if path.exists() {
            return Ok(path);
        }

        return Err(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            format!("--config path not found: {}", path.display()),
        ));
    }

    if let Some(home) = home {
        let home_path = home.join(".kiwi").join("config.toml");
        if home_path.exists() {
            return Ok(home_path);
        }
    }

    let cwd_path = cwd.join("config.toml");
    if cwd_path.exists() {
        return Ok(cwd_path);
    }

    Err(std::io::Error::new(
        std::io::ErrorKind::NotFound,
        "checked ~/.kiwi/config.toml and ./config.toml",
    ))
}

pub(crate) struct ReadyConfig {
    pub config: Config,
    pub bindings: kiwi_core::hotkey::CompiledBindings,
}

pub(crate) fn load_config_from_path(path: &Path) -> Result<ReadyConfig, Report> {
    let toml_str = std::fs::read_to_string(path)
        .map_err(|e| miette!("Failed to read config file {}: {e}", path.display()))?;

    let config = kiwi_config::parse_config_with_layout_resolver(
        &toml_str,
        path.to_path_buf(),
        &crate::keyboard_layout::SystemLayoutResolver,
    )?;
    let bindings = kiwi_config::compile_config(&config)
        .map_err(|error| miette!("failed to compile config: {error}"))?;
    Ok(ReadyConfig { config, bindings })
}
