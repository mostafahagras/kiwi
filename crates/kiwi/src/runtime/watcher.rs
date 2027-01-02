use super::Reload;
use notify::{Event, RecommendedWatcher, RecursiveMode, Watcher};
use std::path::Path;
use std::sync::{Weak, mpsc};
use std::time::Duration;
use tracing::error;

const DEBOUNCE: Duration = Duration::from_millis(250);

pub(super) fn start(path: &Path, reload: Weak<Reload>) -> notify::Result<RecommendedWatcher> {
    let target = path.to_owned();
    let (tx, rx) = mpsc::channel();
    let mut watcher =
        notify::recommended_watcher(move |result: notify::Result<Event>| match result {
            Ok(event) if !event.kind.is_access() && event.paths.contains(&target) => {
                let _ = tx.send(());
            }
            Err(error) => error!("Config watch error: {error}"),
            _ => {}
        })?;
    // Editors may replace the file with a rename, changing its inode.
    watcher.watch(
        path.parent().ok_or_else(notify::Error::path_not_found)?,
        RecursiveMode::NonRecursive,
    )?;

    // Dropping the watcher closes the channel, cancelling any pending reload.
    std::thread::Builder::new()
        .name("kiwi-config-watcher".into())
        .spawn(move || {
            while rx.recv().is_ok() {
                loop {
                    match rx.recv_timeout(DEBOUNCE) {
                        Ok(()) => continue,
                        Err(mpsc::RecvTimeoutError::Disconnected) => return,
                        Err(mpsc::RecvTimeoutError::Timeout) => break,
                    }
                }
                let Some(reload) = reload.upgrade() else {
                    return;
                };
                objc2::rc::autoreleasepool(|_| {
                    if let Err(error) = reload.apply(true) {
                        error!("Failed to auto-reload configuration: {error}");
                    }
                });
            }
        })?;
    Ok(watcher)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runtime::DaemonRuntime;
    use kiwi_core::hotkey::HotkeyManager;
    use std::{fs, thread, time::Instant};

    #[test]
    fn watches_saves_replacements_and_recovers_after_invalid_edits() {
        let dir = std::env::temp_dir()
            .canonicalize()
            .unwrap()
            .join(format!("kiwi-watch-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        fs::write(&path, "").unwrap();
        let runtime = DaemonRuntime::new(HotkeyManager::new(), path.clone());
        runtime.set_auto_reload(true);
        let config = |name: &str| format!("[layer.{name}]\nactivate = \"cmd+n\"\nj = \"reload\"");
        let layers = || runtime.registered_layer_names().unwrap();
        let wait_for = |name: &str| {
            let deadline = Instant::now() + Duration::from_secs(5);
            while layers() != [name] {
                assert!(
                    Instant::now() < deadline,
                    "expected {name}, got {:?}",
                    layers()
                );
                thread::sleep(Duration::from_millis(20));
            }
        };

        fs::write(&path, config("first")).unwrap();
        wait_for("first");
        fs::write(&path, "[invalid").unwrap();
        thread::sleep(DEBOUNCE * 3);
        assert_eq!(layers(), ["first"]);

        let tmp = dir.join("replacement");
        fs::write(&tmp, config("second")).unwrap();
        fs::rename(&tmp, &path).unwrap();
        wait_for("second");

        fs::write(&path, config("intermediate")).unwrap();
        fs::write(&path, format!("auto_reload = false\n{}", config("last"))).unwrap();
        thread::sleep(DEBOUNCE / 2);
        assert_eq!(layers(), ["second"]);
        wait_for("last");
        assert!(runtime.reload.watcher.lock().unwrap().is_none());
        fs::write(&path, config("manual")).unwrap();
        runtime.reload().unwrap();
        assert_eq!(layers(), ["manual"]);
        fs::write(&path, config("again")).unwrap();
        wait_for("again");
        runtime.set_auto_reload(false);
        fs::remove_dir_all(dir).unwrap();
    }
}
