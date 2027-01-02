# Kiwi

Kiwi is a keyboard-first hotkey daemon for macOS.

It intercepts key events globally and can:
- run shell commands
- remap keys
- move/resize windows
- execute sequential actions
- click or reveal macOS menubar items
- switch into scoped key layers
- temporarily pass/swallow input until an exit binding

## Use selected text in a shell binding

```toml
[binds]
"hyper+g" = 'open "https://www.google.com/search?q=$(printf %s "$SELECTION" | jq -sRr @uri)"'
```

This example uses `jq` to URL-encode the selection before opening Google.
Kiwi captures once when the shell action runs and provides `$SELECTION` or
`${SELECTION}` through the child environment. Quote it as `"$SELECTION"` to
preserve whitespace and punctuation. If capture fails, is empty, or is protected,
Kiwi skips that command. Large selections are subject to OS environment size limits.

## Read selected text

Run `sleep 3; kiwi selection --debug` and switch to an app with text selected.
Kiwi writes the selected UTF-8 text to stdout without adding a newline. Debug
output names the successful method on stderr. Use `--daemon` to capture through
a running daemon built with selection support.

| Mode | Behavior |
| --- | --- |
| `--mode auto` (default) | Read the focused Accessibility element, then try Copy if needed. |
| `--mode accessibility` | Use only Accessibility, leaving the clipboard alone. |
| `--mode copy` | Request Copy after checking for secure input and known empty selections. |

VS Code can expose a
collapsed range even when text is selected, so auto mode checks Copy metadata
to reject whole-line copies. Other editors may copy a line without a selection.
An app can also expose only part of a selection.

Copy uses Edit → Copy or a synthetic Cmd+C. Kiwi snapshots the pasteboard and
attempts to restore it after reading the result. Clipboard managers can record
the temporary copy. Concurrent writes and late responses can prevent restoration
or make the result ambiguous. Use Accessibility mode for sensitive work.

Exit codes are 0 for text, 1 for an error, 2 for empty, 3 for unavailable,
and 4 for a recognized secure field or Secure Event Input. A missing selection
in an app without Accessibility support may appear as unavailable.

## Cursor follows focus

Set `cursor_follows_focus = true` at the top level of your configuration to move the cursor into a newly focused window when it is on another display, and into the focused window after moving it to another display. It is disabled by default. Keyboard-driven app and window switches are supported; mouse activity cancels a pending move. Changes take effect on reload.

## Workspace Layout

- `./crates/kiwi-core`: platform-independent domain and input state machine
- `./crates/kiwi-config`: configuration parser, validation, and compiler
- `./crates/kiwi`: runtime daemon, macOS integration, and CLI

See [`docs/architecture.md`](docs/architecture.md) for module boundaries,
runtime ownership, and the reload contract.

## Requirements

- macOS
- Accessibility permissions granted to Kiwi
- Rust toolchain (`cargo`)

## Build And Run

```bash
cargo build --release
cargo run -p kiwi --release
```

## CLI

`kiwi` without subcommands starts the daemon.

Common commands:

```bash
kiwi --config /path/to/config.toml
kiwi install     # alias: kiwi i
kiwi update [--path /path/to/kiwi]
kiwi daemon start|stop|restart|status [--plist /path/to/com.example.kiwi.plist]
kiwi daemon restart --debug
kiwi daemon start --quiet
kiwi check [--config /path/to/config.toml]
kiwi config path
kiwi config init [--force]
kiwi logs path
kiwi logs tail [--stream stdout|stderr|both] [--lines 100]
kiwi ctl status|reload|quit|version|config-path
kiwi ctl layer list|active|activate <name|root>
kiwi ctl send "cmd+k" "shift+l"
kiwi ctl press "cmd+k"
kiwi ctl exec "resize:DecreaseWidth"
```

Logging flags:

```bash
kiwi --quiet
kiwi --debug
kiwi --trace
```

Precedence is: `--quiet` > `--trace` > `--debug`.
You can also pass these flags to `kiwi daemon start|restart` to persist logging args in the LaunchAgent plist.

Install entrypoint:

```bash
kiwi i
# or
kiwi install
```

This runs the macOS bundle/launch-agent installer flow from
`crates/kiwi/src/cli/commands/install.rs`.

`kiwi ctl` talks to the running daemon over a local socket at `~/.kiwi/kiwi.sock`.

## Shell Completions

Generate completion scripts with:

```bash
kiwi completions zsh
kiwi completions bash
kiwi completions fish
kiwi completions elvish
kiwi completions powershell
```

Install examples:

```bash
# zsh
mkdir -p ~/.zsh/completions
kiwi completions zsh > ~/.zsh/completions/_kiwi

# bash
kiwi completions bash > ~/.local/share/bash-completion/completions/kiwi

# fish
mkdir -p ~/.config/fish/completions
kiwi completions fish > ~/.config/fish/completions/kiwi.fish
```

## Config File Resolution

Kiwi loads config from:
1. `--config /path/to/config.toml` (when running the daemon directly)
2. `~/.kiwi/config.toml`
3. `./config.toml` (fallback)

If neither exists, startup fails.

## Automatic reload

Kiwi reloads the active config by default after 250 ms without another file change.
If validation fails, Kiwi logs the error and keeps the last working configuration.
Save a corrected file to try again.

Set `auto_reload = false` above the first TOML section to disable watching.
To turn it back on, remove that setting or set it to `true`, then run
`kiwi ctl reload` once. Manual reloads and reload keybindings always work.
Changes to `cwd`, keyboard layout, and menubar settings still require a restart.

## Config Overview

Top-level sections:
- `cwd = "..."` (optional daemon working directory; defaults to `$KIWI`)
- `layout = "..."` (optional keyboard layout id/alias)
- `[menubar]` (optional menubar status item settings)
- `[mods]` (optional modifier aliases)
- `[binds]` global bindings
- `[apps]` optional app aliases and groups
- `[app."App Name"]` app-specific bindings
- `[layer.<name>]` layers (supports nesting)

Example:

```toml
cwd = "$HOME"
layout = "ABC"

[menubar]
enabled = true
max_len = 32

[mods]
hyper = ["command", "option", "shift", "control"]

[binds]
"hyper+r" = "reload"
"hyper+q" = "quit"
"hyper+enter" = "open -a Ghostty"

[apps]
chrome = "Google Chrome"

[app."Google Chrome"]
"hyper+w" = "remap:cmd+w"
```

### Working Directory

Kiwi changes the daemon's working directory before initializing its runtime. Set it with the
top-level `cwd` key. `$VAR` and `${VAR}` environment variables are expanded. `$KIWI` is a built-in
alias that always resolves to `$HOME/.kiwi`; it does not read a `KIWI` environment variable.
Relative paths are resolved from the directory containing the config file. Changes to `cwd`
require a daemon restart.

## App Groups And Selectors

You can define app groups in `[apps]` using arrays, and then use selectors in `[app.<selector>]`.

```toml
[apps]
tabs = ["Ghostty", "Safari", "Terminal", "Google Chrome"]

[app.tabs]
"hyper+t" = "cmd+t"

[app."any(tabs, Finder)"]
"hyper+w" = "cmd+w"

[app."not(tabs)"]
"hyper+r" = "reload"
```

Selector matching:
- `Exact` app name beats `any(...)` or group matches.
- `any(...)`/group beats `not(...)`.
- If specificity is equal, the last matching block wins.

## Binding Syntax

A binding key is `mod+mod+key` (order-insensitive modifiers).

Examples:
- `"cmd+shift+k"`
- `"hyper+left"`
- `"esc"`

Supported modifier names include aliases like `cmd`, `opt`/`alt`, `ctrl`, `shift`, `fn`.

## Actions

Action value can be:
- a single string, or
- an array of action strings (executed sequentially)

```toml
"hyper+x" = ["shell:say hi", "sleep:250", "reload"]
```

### Supported Action Prefixes

- `shell:<command>`
- `remap:<binding>`
- `type:<text>`
- `snap:<position>`
- `resize:<mode>`
- `window:<space|display>:<first|last|next|previous>`
- `window:space:<first|last|next|previous>:follow`
- `space:<first|last|next|previous>`
- `space:create`
- `space:delete`
- `space:move:<first|last|next|previous>`
- `sleep:<milliseconds>`
- `pass:<binding>`
- `swallow:<binding>`
- `menubar:<enable|disable|toggle>`
- `layer:<target>` (layer-local only)
- structured menubar actions:
  - `{ action = "menubar:click", item = ["Edit", "Copy"] }`
  - `{ action = "menubar:show", app = "Safari", item = ["Copy"] }`

Special non-prefixed actions:
- `reload`
- `quit`
- `pop` (layer-local only)
- any valid `<binding>` (e.g. `cmd+l`, `esc`, `brdn`) sends that key combination
- `repeat(<binding>, <count>[, <delay_ms>])`

If the value is a valid binding string, Kiwi sends that key combination.
Otherwise, if no known prefix is present, the value is treated as a shell command.

### `pass` and `swallow`

- `pass:<binding>`: Kiwi stops handling hotkeys until `<binding>` is pressed; other input is passed through.
- `swallow:<binding>`: Kiwi swallows all input until `<binding>` is pressed.
- Exit binding is consumed on key down/up.

### Layer Control Actions

- `pop`: pop one active layer frame.
- `layer:root`: clear active layers (return to root).
- `layer:<name>`: activate layer by scoped name.
- `layer:root.<name>`: force global layer lookup from app-scoped layers.

Layer target lookup rules:
- In global layer scope: only global layers are considered.
- In app layer scope: app-local layer namespace is checked first, then global fallback.
- If both app-local and global layers share the same short name, app-local wins by default.

### Menubar Actions

- `menubar:enable`: show the menubar item.
- `menubar:disable`: hide the menubar item.
- `menubar:toggle`: toggle the menubar item.
- `menubar:click`: click a specific menu item path from the active app, or from `app = "App Name"` when provided.
- `menubar:show`: open a menu path and best-effort reveal the final item.
- `item` can be a single menu title like `"Play/Pause"` or an ordered array of menu titles like `["File", "New Tab"]`.
- You can shorten the path to a unique leaf name when it is unambiguous in the target app, like `["Copy"]`.
- Matching is case-insensitive and works against the app’s menu breadcrumb suffixes.

### Moving Windows

Use `window:space:first`, `window:space:last`, `window:space:next`, or
`window:space:previous` to move the focused window between ordinary Spaces on
its current display. Kiwi leaves you on the current Space. Add `:follow` to
switch to the destination after the move, for example `window:space:next:follow`.
Use `space:first`, `space:last`, `space:next`, or `space:previous` to switch
Spaces, including fullscreen Spaces, without moving a window. `space:create`
creates an ordinary Space, `space:delete` deletes the current ordinary Space,
and `space:move:<first|last|next|previous>` reorders it on its display. Kiwi
does not delete a display's last ordinary Space. These use private macOS APIs, require no SIP
changes, and may be unavailable on some macOS versions. Space switching uses
a synthetic gesture on macOS 27 or later and operates on the active display.

Use `window:display:first`, `window:display:last`, `window:display:next`, or
`window:display:previous` to move it to the visible Space on another display.
Displays are ordered left to right, then top to bottom. Kiwi retains the
window's snap where recognized, otherwise retaining its position and size where
possible and fitting it to the visible display area. Next and previous wrap
around at the ends. Accessibility permission
is required; full-screen and app-controlled windows may not move.

```toml
"hyper+left" = "window:space:previous"
"hyper+right" = "window:space:next"
"hyper+shift+left" = "window:display:previous"
"hyper+shift+right" = "window:display:next"
```

### Snap Modes

`Snap` names are case-insensitive and ignore spaces/underscores. Snaps use the
visible area of the display containing the focused window, accounting for the
menu bar and Dock.

- Full: `Maximize`, `AlmostMaximize`, `MaximizeWidth`, `MaximizeHeight`, `Fullscreen`, `Restore`
- Halves: `LeftHalf`, `CenterHalf`, `RightHalf`, `TopHalf`, `MiddleHalf`, `BottomHalf`
- Thirds: `FirstThird`, `CenterThird`, `LastThird`, `TopThird`, `MiddleThird`, `BottomThird`
- Fourths: `FirstFourth`, `SecondFourth`, `ThirdFourth`, `LastFourth`
- Quarters: `TopLeftQuarter`, `TopCenterQuarter`, `TopRightQuarter`, `MiddleLeftQuarter`, `MiddleRightQuarter`, `BottomLeftQuarter`, `BottomCenterQuarter`, `BottomRightQuarter`
- Sixths: `TopLeftSixth`, `TopCenterSixth`, `TopRightSixth`, `MiddleLeftSixth`, `MiddleCenterSixth`, `MiddleRightSixth`, `BottomLeftSixth`, `BottomCenterSixth`, `BottomRightSixth`
- Edges (size-preserving): `Left`, `Right`, `Top`, `Bottom`

### Resize Modes

- `IncreaseWidth`
- `IncreaseHeight`
- `IncreaseBoth`
- `DecreaseWidth`
- `DecreaseHeight`
- `DecreaseBoth`

## Layers

Layers define scoped keymaps activated by a trigger.

### Layer Fields

- `activate = "<binding>"` (required)
- `mode = "oneshot" | "sticky"` (optional, default `oneshot`)
- `timeout = <ms>` (optional)
- `deactivate = "<binding>"` (optional)
- additional key/value pairs are layer-local binds
- nested tables under a layer are child layers

### Layer Modes

- `oneshot`:
  - exits after first handled bind hit
  - exits on miss
- `sticky`:
  - stays active on handled bind hit
  - exits on miss (pops one layer frame)

### Timeout Semantics

- `timeout` applies to both modes.
- `timeout = 0` disables timeout.
- timer resets only when the active layer handles a key:
  - executing a bind in that layer
  - handling that layer's `deactivate`
  - entering a child layer from that layer

### Deactivate Semantics

- if `deactivate` matches on key down, layer exits and event is consumed
- corresponding key up is consumed too

### Nested Layer Behavior

- layers are tracked as a stack
- miss in child layer pops to parent (not root)
- handled bind in a oneshot layer pops consecutive oneshot layers until a sticky parent or root
- when stack becomes empty, normal global/app handling resumes

### Layer Example

```toml
[layer.open]
activate = "hyper+o"
mode = "sticky"
deactivate = "esc"
timeout = 1200
h = "open ~"
d = "open ~/Downloads"

[layer.open.code]
activate = "c"
r = "open ~/code/rust"
p = "open ~/code/py"
```

## Notes

- For app launching, use shell commands like `open -a "App Name"`.
- `reload` clears transient window-state cache and rebuilds bindings from config.
- `cwd`, `layout`, and `[menubar]` changes require a daemon restart.
- Action execution is sequential through a single executor thread.
