# Proposal

## Why

Developers and power users browsing directories in zeropane frequently need to drop into a shell at the current pane's folder (or a specific subfolder) without copying paths manually or switching to Finder. Adding a native, configurable **Open in Terminal** workflow completes a key external-app integration item on the roadmap while preserving zeropane's zero-startup-scan and zero-idle-overhead discipline.

## What Changes

- **Context menu integration**:
  - Add `Open in <Terminal>` (displaying the configured terminal's name, e.g., `Open in Terminal` by default or `Open in Ghostty` when configured) to the empty pane background right-click menu to open that pane's current directory (disabled when the pane is in an error state).
  - Add `Open in <Terminal>` to the single-entry right-click menu for regular directory rows only (excluding regular files, macOS `.app` bundles, the synthetic `..` parent row, and multi-selections) to open that specific directory.
- **Keyboard shortcut & `File` menu integration**:
  - Add `File -> Open in Terminal` (dynamically reflecting the configured terminal name, e.g., `Open in Ghostty`) bound to `⌃⌘T`.
  - Invoking `⌃⌘T` or the `File` menu item always opens the active pane's current directory (even if a subdirectory row is highlighted) for predictable keyboard-first operation.
- **Zero-startup-scan Terminal App selector (`zeropane` application menu)**:
  - Default to macOS's built-in `Terminal.app` with **zero application scanning at startup**.
  - Add `Terminal App…` under the `zeropane` application menu. Selecting it triggers an on-demand off-UI-thread scan against a curated catalog of common macOS terminals (`Terminal`, `iTerm2`, `Ghostty`, `Warp`, `WezTerm`, `kitty`, `Alacritty`, `Rio`, `Hyper`, `Tabby`) in standard macOS application folders (`/System/Applications/Utilities`, `/Applications`, `~/Applications`) and opens a lightweight dark picker popover showing detected apps plus a `Choose Other…` button (native `NSOpenPanel` `.app` picker).
  - Persist the user's selected terminal in `~/Library/Application Support/zeropane/state.conf` (`terminal_app=...`), update menu titles immediately upon selection, and discard transient scan results when the popover closes.
- **Off-UI-thread macOS terminal launching & explicit error handling**:
  - Launch the target directory via `/usr/bin/open` on a background worker thread (avoiding AppleScript/Automation permission prompts and UI-thread stalls), applying terminal-specific launch arguments where required (e.g., `Alacritty`'s `--working-directory`).
  - If the configured terminal app is missing or fails to launch, report a clear error in the bottom status bar pointing the user to `zeropane > Terminal App…` without silently falling back to another application.

## Capabilities

### New Capabilities
<!-- No new top-level capability needed; this extends existing directory-browsing and dual-pane-workspace capabilities. -->

### Modified Capabilities
- `directory-browsing`: Extend pane and directory-row context menus with `Open in <Terminal>`, add off-UI-thread terminal launching (`⌃⌘T`, context menu, and `File` menu) with explicit missing-app error handling, and persist the configured `terminal_app` preference in `state.conf`.
- `dual-pane-workspace`: Add `File -> Open in <Terminal>` (`⌃⌘T`), add `zeropane -> Terminal App…` to the macOS application menu, and provide the on-demand dark Terminal App picker popover with lazy catalog scanning and `Choose Other…` `.app` selection.

## Impact

- **New module**: `src/terminal.rs` — curated macOS terminal catalog, on-demand standard-path app discovery, launch command builder, and off-UI-thread `/usr/bin/open` launcher with headless-safe test seams.
- **Modified modules**:
  - `src/state_store.rs` — persist and parse optional `terminal_app` preference in `state.conf`.
  - `src/menu.rs` — add `Terminal App…` to the `zeropane` application menu and dynamic `Open in <Terminal>` (`⌃⌘T`) to the `File` menu, synced when the preferred terminal changes.
  - `src/app.rs` — context menu items/dispatch, `⌃⌘T` key capture, terminal picker popover state, off-thread scan & launch orchestration, status notices, and window-standby coordination.
  - `src/ui.rs` — lightweight dark Terminal App picker popover matching the existing Bookmarks popover visual language.
  - `src/main.rs` — register a deterministic headless scene for visual/layout verification of the Terminal App picker popover.
  - `README.md` & `design/roadmap.md` — document the shortcut and feature.
- **Dependencies & Safety**: Zero new crates, zero `unsafe` code (`#![deny(unsafe_code)]` preserved), zero background polling timers, and zero startup filesystem scans for applications.
