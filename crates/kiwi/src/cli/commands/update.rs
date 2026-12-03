use crate::cli::UpdateArgs;
use crate::cli::commands::install;
use crate::cli::error::{CliError, CliResult};
use std::path::Path;
use std::path::PathBuf;
use std::process::Command;

pub fn run(args: UpdateArgs) -> CliResult<()> {
    let repo_dir = match args.path {
        Some(path) => path,
        None => std::env::current_dir()
            .map_err(|e| CliError::new(format!("failed to detect current directory: {e}")))?,
    };

    ensure_repo_root(&repo_dir)?;

    let install_root = cargo_install_root()?;
    let status = Command::new("cargo")
        .args(["install", "--path", "crates/kiwi", "--force", "--locked"])
        .arg("--root")
        .arg(&install_root)
        .current_dir(&repo_dir)
        .status()
        .map_err(|e| CliError::new(format!("failed to execute cargo install: {e}")))?;

    if !status.success() {
        return Err(CliError::with_code(
            1,
            format!("cargo install failed with {status}; see Cargo's output above"),
        ));
    }

    // Reinstall app bundle / LaunchAgent so the managed daemon uses the updated binary.
    install::run_with_source(&install_root.join("bin/kiwi"))
        .map_err(|e| CliError::new(format!("install failed after update: {e}")))
}

fn cargo_install_root() -> CliResult<PathBuf> {
    std::env::var_os("CARGO_INSTALL_ROOT")
        .or_else(|| std::env::var_os("CARGO_HOME"))
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".cargo")))
        .ok_or_else(|| CliError::new("cannot resolve cargo install root: HOME is not set"))
}

fn ensure_repo_root(repo_dir: &Path) -> CliResult<()> {
    let cargo_toml = repo_dir.join("Cargo.toml");
    if !cargo_toml.exists() || !repo_dir.join("crates/kiwi/Cargo.toml").is_file() {
        return Err(CliError::new(format!(
            "{} is not the Kiwi workspace root (missing Cargo.toml or crates/kiwi/Cargo.toml)",
            repo_dir.display()
        )));
    }

    Ok(())
}
