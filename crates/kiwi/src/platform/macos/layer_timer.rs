//! Schedules input-layer expiration on the application run loop.

use crate::runtime::DaemonRuntime;
use objc2::rc::{Allocated, Retained};
use objc2::runtime::NSObject;
use objc2::{MainThreadOnly, define_class, msg_send};
use objc2_foundation::{MainThreadMarker, NSTimeInterval, NSTimer};
use std::cell::RefCell;
use std::sync::Arc;
use std::time::Instant;

thread_local! {
    static TIMER_STATE: RefCell<Option<TimerState>> = const { RefCell::new(None) };
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[derive(Debug, PartialEq, Eq, Hash)]
    struct TimerObserver;

    impl TimerObserver {
        #[unsafe(method(layerTimeout:))]
        fn timeout(&self, _timer: &NSTimer) {
            let runtime = TIMER_STATE.with(|state| state.borrow().as_ref().map(|state| state.runtime.clone()));
            if let Some(runtime) = runtime {
                runtime.expire_active_layers();
                crate::menubar::request_refresh();
            }
        }
    }
);

struct TimerState {
    runtime: Arc<DaemonRuntime>,
    observer: Retained<TimerObserver>,
    timer: Option<Retained<NSTimer>>,
}

pub fn init(runtime: Arc<DaemonRuntime>) {
    let mtm = MainThreadMarker::new().expect("layer timer must initialize on main thread");
    let observer: Allocated<TimerObserver> = TimerObserver::alloc(mtm);
    // SAFETY: NSObject's `init` initializes the freshly allocated observer.
    let observer = unsafe { msg_send![observer, init] };
    TIMER_STATE.with(|state| {
        *state.borrow_mut() = Some(TimerState {
            runtime,
            observer,
            timer: None,
        });
    });
    reschedule();
}

pub fn request_reschedule() {
    if MainThreadMarker::new().is_some() {
        reschedule();
    } else {
        dispatch2::DispatchQueue::main().exec_async(reschedule);
    }
}

fn reschedule() {
    TIMER_STATE.with(|cell| {
        let mut state = cell.borrow_mut();
        let Some(state) = state.as_mut() else {
            return;
        };
        if let Some(timer) = state.timer.take() {
            timer.invalidate();
        }
        let Some(deadline) = state.runtime.next_layer_deadline() else {
            return;
        };
        let seconds = deadline
            .saturating_duration_since(Instant::now())
            .as_secs_f64()
            .max(0.001);
        // SAFETY: the retained observer implements the selector and remains on the main thread.
        state.timer = Some(unsafe {
            NSTimer::scheduledTimerWithTimeInterval_target_selector_userInfo_repeats(
                seconds as NSTimeInterval,
                &state.observer,
                objc2::sel!(layerTimeout:),
                None,
                false,
            )
        });
    });
}
