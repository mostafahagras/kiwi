# Kiwi architecture

Kiwi is a macOS application with a platform-independent input core. The
workspace has three crates:

- `kiwi-core` owns keys, actions, selectors, compiled bindings, interception,
  and the input state machine. It does not depend on TOML or macOS.
- `kiwi-config` parses TOML and control bindings, reports diagnostics, validates
  semantic conflicts, and compiles a configuration into `CompiledBindings`.
- `kiwi` owns the CLI, daemon lifecycle, control socket, sequential action
  worker, shell execution, and macOS integration.

Dependencies point from `kiwi` to the other crates and from `kiwi-config` to
`kiwi-core`. `kiwi-config` re-exports domain types for existing callers.

## Configuration and reload

Startup, `kiwi check`, and reload use the same load-and-compile path. It parses
TOML, checks the host's keyboard layouts, and compiles bindings. A `ReadyConfig`
contains both startup settings and compiled bindings; the input state machine
is initialized from those bindings with no active layers or held keys.

By default, the runtime watches the resolved config file’s parent directory
using macOS FSEvents so atomic replacements are detected. A worker waits for
250 ms of quiet on the config path before requesting a reload. Disabling
`auto_reload` drops the watcher and closes the worker’s channel. A successful
manual reload can enable it again.

Reload requests are serialized. A candidate is loaded before replacing the
current state, so a parse or compilation error leaves bindings unchanged. Once
loaded, the shell PATH cache is refreshed, the input owner installs a fresh
state machine, and window restore history is cleared. Reload actions complete
before the action worker moves on to the next action. Changes to `cwd`,
keyboard layout, and menubar configuration still require a restart.

## Input ownership and ordering

The main macOS run loop owns each `InputEngine`. The event tap calls it directly
and synchronously obtains a keep/consume decision. Calls from the control or
action worker dispatch to the main queue and wait for the input operation to
finish. Input transitions, intercepted modes, layer changes, and replacement
of bindings therefore have a single writer. The engine accepts a monotonic
time argument and performs no platform operations.

Actions produced by an input transition are submitted to the unbounded action
queue before that transition releases the input owner. A single worker runs
queued actions and nested sequences in order. Shell and Accessibility work do
not run in the event callback. Layer and interception actions synchronously
request a state transition from the owner; the main thread never waits for the
worker. Control `exec` reports whether the action was accepted, not whether it
finished. Control status obtains layer and interception state in one snapshot.

The layer deadline timer is owned by the application run loop independently
of the menu-bar item's visibility. Menu-bar refresh reflects current state; it
does not own the timer's lifetime.

## Actions and macOS

`actions` executes the domain `Action` values using state commands, shell
context, and window history rather than holding the daemon runtime. The
window action component owns saved frames. The shell context is owned by the
daemon and shared with reload and the action worker.

`platform/macos` contains event taps, keyboard decoding and synthesis, focus
observation, Accessibility, display/window handling, menu traversal, layout
translation, and run-loop UI integration. Core code does not import those
modules. The control wire format is decoded into validated application commands before
execution. Binding batches are validated as a whole, before any input is sent.

Some platform objects remain thread-local or process-global because their
Objective-C callbacks and main-thread lifetime are managed by macOS. They are
localized in the macOS integration; their teardown and an end-to-end UI test
suite remain follow-up work.

## Verification

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --all-features -- -D warnings
cargo test --workspace
cargo doc --workspace --no-deps
```

Core and configuration tests are platform-independent. The run-loop smoke test
exercises real main-queue dispatch on macOS. Real event taps, input synthesis,
Accessibility, focus changes, snapping across physical monitors, and the
menubar still need interactive macOS integration testing and permissions.
