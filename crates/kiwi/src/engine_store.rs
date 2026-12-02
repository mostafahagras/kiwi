//! Main-run-loop ownership of the input state machine.

use dispatch2::DispatchQueue;
use kiwi_core::input::InputEngine;
use objc2_foundation::MainThreadMarker;
use std::cell::RefCell;
use std::collections::HashMap;
#[cfg(test)]
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

thread_local! {
    static ENGINES: RefCell<HashMap<usize, InputEngine>> = RefCell::new(HashMap::new());
}
static NEXT_ID: AtomicUsize = AtomicUsize::new(1);

pub struct EngineStore {
    id: usize,
    #[cfg(test)]
    test_engine: Option<Mutex<InputEngine>>,
}

impl EngineStore {
    pub fn new(engine: InputEngine) -> Self {
        assert!(
            MainThreadMarker::new().is_some(),
            "input engine must initialize on the main thread"
        );
        let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
        ENGINES.with(|engines| {
            engines.borrow_mut().insert(id, engine);
        });
        Self {
            id,
            #[cfg(test)]
            test_engine: None,
        }
    }

    /// Runs core unit tests without requiring an AppKit run loop.
    #[cfg(test)]
    pub fn new_for_test(engine: InputEngine) -> Self {
        Self {
            id: 0,
            test_engine: Some(Mutex::new(engine)),
        }
    }

    pub fn with<R: Send>(&self, operation: impl FnOnce(&mut InputEngine) -> R + Send) -> R {
        #[cfg(test)]
        if let Some(engine) = &self.test_engine {
            return operation(&mut engine.lock().expect("input engine lock poisoned"));
        }
        let id = self.id;
        let run = || {
            ENGINES.with(|engines| {
                let mut engines = engines.borrow_mut();
                let engine = engines
                    .get_mut(&id)
                    .expect("input engine exists while its handle is alive");
                operation(engine)
            })
        };
        if MainThreadMarker::new().is_some() {
            run()
        } else {
            let mut result = None;
            DispatchQueue::main().exec_sync(|| result = Some(run()));
            result.expect("main queue ran the input operation")
        }
    }
}

impl Drop for EngineStore {
    fn drop(&mut self) {
        #[cfg(test)]
        if self.test_engine.is_some() {
            return;
        }
        let id = self.id;
        if MainThreadMarker::new().is_some() {
            ENGINES.with(|engines| {
                engines.borrow_mut().remove(&id);
            });
        } else {
            DispatchQueue::main().exec_async(move || {
                ENGINES.with(|engines| {
                    engines.borrow_mut().remove(&id);
                });
            });
        }
    }
}
