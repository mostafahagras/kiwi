# Kiwi Architecture

Kiwi is split into a platform-independent configuration crate and a macOS
runtime crate.

## Configuration pipeline

`kiwi-parser` parses TOML into validated domain types. It does not call macOS
APIs. Host-specific keyboard-layout validation is supplied through the
`LayoutResolver` interface. The runtime's `SystemLayoutResolver` provides the
installed macOS layouts.

`hotkey::compiler` converts validated configuration into `HotkeyManager`, the
state machine used for binding lookup and layers. The state machine has no
menubar or control-socket dependencies. It reports layer changes through a
revision counter.

## Runtime ownership

`DaemonRuntime` is the single owner of mutable daemon state:

- the hotkey state machine
- pass/swallow interception state
- saved window frames
- the active config path
- the action executor and queue depth

The event tap, menubar, and control server share a `DaemonRuntime` handle. They
do not maintain parallel copies of that state. Both control-socket and hotkey
reloads use `DaemonRuntime::reload`.

## Event and action flow

1. The macOS event tap decodes an event through `input::decode`.
2. `DaemonRuntime` applies interception rules and asks `HotkeyManager` for an
   action.
3. Actions are queued to the owned executor so the event-tap callback remains
   responsive.
4. `actions` performs shell, input, window, layer, and menubar effects in
   sequence.

Pure window geometry lives in `window::layout`; Accessibility calls remain in
the macOS window modules. Input decoding/keycode mapping is separated from
event synthesis, and pure menubar-path matching is separated from AX traversal.

## Reload contract

Reload rebuilds bindings, app selectors, and layers, refreshes the shell PATH
cache, and clears saved window frames. Process working directory, selected
keyboard layout, and menubar configuration are startup settings and require a
daemon restart.

## Verification

The required local checks mirror CI:

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo build --workspace --release
```
