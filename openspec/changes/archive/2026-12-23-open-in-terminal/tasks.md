# Tasks

## 1. Terminal Catalog, Discovery, and Launch Core (`src/terminal.rs`)

- [x] 1.1 Create `src/terminal.rs` defining `KnownTerminal` (`Terminal`, `iTerm2`, `Ghostty`, `Warp`, `WezTerm`, `kitty`, `Alacritty`, `Rio`, `Hyper`, `Tabby`), `TerminalPreference` (`Known` / `Custom(PathBuf)`), display-name / menu-title helpers, and `state.conf` token parsing/formatting; verify with unit tests covering all 10 known IDs, custom `.app` paths, invalid tokens, and default fallback (`cargo test terminal::tests`).
- [x] 1.2 Implement on-demand catalog scanning (`scan_installed_terminals_in_roots`) across `/System/Applications/Utilities`, `/Applications`, and `~/Applications`, plus `.app` bundle validation and normalization for `Choose Other…`; verify with temp-directory unit tests covering multiple detected terminals, missing configured terminals marked unavailable, and custom `.app` normalization (`cargo test terminal::tests`).
- [x] 1.3 Implement `/usr/bin/open` launch argument construction (`build_open_args` applying `--args --working-directory <dir>` for `Alacritty` and standard `-a <app> <dir>` for all others) and `launch_in_terminal` returning explicit `AppNotFound` / `DirNotFound` / `LaunchFailed` errors without silent fallback; verify with unit tests asserting exact argv for standard terminals, `Alacritty`, custom `.app` bundles, spaces/special characters, and missing-app error handling (`cargo test terminal::tests`).

## 2. State Persistence (`src/state_store.rs`)

- [x] 2.1 Add `terminal_app: TerminalPreference` (defaulting to `Known(Terminal)`) to `PersistedState` and serialize/parse `terminal_app=...` in `src/state_store.rs` while keeping `version=1` backward compatibility and atomic writes; verify with unit tests covering round-trips for known IDs, custom `.app` paths with spaces/Unicode, missing keys, and malformed values (`cargo test state_store::tests`).

## 3. Native macOS Menu Bar Integration (`src/menu.rs`)

- [x] 3.1 Extend `build_native_menu_items` / `build_native_menu_items_with_quick_access` in `src/menu.rs` to add `Terminal App…` (`id: "app-terminal-picker"`) in the `zeropane` application menu and dynamic `Open in <Terminal>` (`id: "file-open-in-terminal"`, `ctrl+cmd+t`, `keys_first()`) in the `File` menu without duplicating standard macOS items; verify with menu unit tests asserting menu locations, unique IDs, shortcut bindings, and dynamic title updates (`cargo test menu::tests`).

## 4. App State, Context Menus, Shortcuts, and Off-Thread Orchestration (`src/app.rs`)

- [x] 4.1 Wire `terminal_app` into `AppState` (restoring from `state.conf` with zero startup terminal scanning, syncing `sync_native_menus` and persisting on change) and implement off-UI-thread `open_directory_in_terminal` with headless-safe recording and explicit error status notices; verify with unit/headless tests confirming zero startup scans, explicit missing-app error notices, and zero real process spawns in tests (`cargo test app::tests`).
- [x] 4.2 Add `Open in <Terminal>` to `build_pane_context_menu` (with `ctrl+cmd+t`, disabled on `PaneLoadState::Error(_)`, targeting `pane.cwd`) and to `build_entry_context_menu` exclusively for `EntryKind::Directory` rows (targeting `entry.path`, omitted on files, `.app` bundles, `..`, and batch menus), plus `handle_context_menu_action` dispatch; verify with headless popup-menu tests for all target kinds (`cargo test app::tests`).
- [x] 4.3 Add `⌃⌘T` handling to `AppState::on_key_capture` (always targeting `active_pane().cwd`, respecting text focus, conflict prompts, and open popovers) and implement `TerminalPickerState` lifecycle (`open_terminal_picker` with off-thread on-demand scan, keyboard navigation `↑`/`↓`/`Return`/`Esc`, `Choose Other…` via `Tx::open_file`, preference update, menu sync, and cleanup on close); verify with headless keyboard, file-dialog, and window-standby tests (`cargo test app::tests`).

## 5. Terminal App Picker Popover UI & Headless Scene (`src/ui.rs`, `src/main.rs`)

- [x] 5.1 Render the lightweight dark Terminal App picker popover overlay in `src/ui.rs` matching the Bookmarks popover visual language (detected terminal rows with active checkmark, `(not found)` indicator for missing configured apps, `Choose Other…` footer button, backdrop dismiss, and loading state); verify with headless `Runtime` UI interaction tests (`cargo test ui::tests`).
- [x] 5.2 Add a deterministic `--scene terminal-picker` scene in `src/main.rs` and update `README.md` (shortcuts table & features) and `design/roadmap.md`; verify the scene renders cleanly via `cargo run -- --scene terminal-picker --tree` and `--snap`.

## 6. End-to-End Verification

- [x] 6.1 Run the full validation suite (`cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`) and verify zero regressions, zero `unsafe` usage, and clean headless snapshot output.
