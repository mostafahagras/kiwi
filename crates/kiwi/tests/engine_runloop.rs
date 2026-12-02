//! Smoke test for main-run-loop input-state dispatch.
#[path = "../src/engine_store.rs"]
mod engine_store;

use engine_store::EngineStore;
use kiwi_core::hotkey::HotkeyManager;
use kiwi_core::input::InputEngine;
use objc2_core_foundation::CFRunLoop;
use objc2_foundation::MainThreadMarker;
use std::sync::Arc;
use std::time::Duration;

fn main() {
    assert!(
        MainThreadMarker::new().is_some(),
        "example must start on main thread"
    );
    // This test imports the store module directly; its unit-test constructor is
    // only needed by the library's isolated tests.
    #[cfg(test)]
    let _ = EngineStore::new_for_test;
    let engine = Arc::new(EngineStore::new(InputEngine::new(HotkeyManager::new())));
    std::thread::spawn(|| {
        std::thread::sleep(Duration::from_secs(5));
        eprintln!("main run loop did not service the input operation");
        std::process::exit(1);
    });
    std::thread::spawn(move || {
        let is_main = engine.with(|_| MainThreadMarker::new().is_some());
        if !is_main {
            eprintln!("input operation did not run on the main thread");
            std::process::exit(1);
        }
        println!("input operation ran on the main thread");
        std::process::exit(0);
    });
    dispatch2::DispatchQueue::main().exec_async(|| {});
    CFRunLoop::run();
    eprintln!("main run loop stopped before completing the input operation");
    std::process::exit(1);
}
