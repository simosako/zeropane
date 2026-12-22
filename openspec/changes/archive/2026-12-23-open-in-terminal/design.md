# Design

## Context

See `proposal.md` for motivation and scope.

zeropane is a macOS-only Rust + Rune dual-pane file manager enforcing `#![deny(unsafe_code)]`, zero background polling timers, and minimal startup/idle overhead:
- Native context menus are built on demand in `src/app.rs` (`build_pane_context_menu`, `build_entry_context_menu`, `open_pane_context_menu`, `open_row_context_menu`) using Rune's `Tx::popup_menu` (`NSMenu`).
- Native macOS menu bar items are built as snapshots in `src/menu.rs` (`build_native_menu_items`) and updated dynamically via `AppHandle::set_menu` (`AppState::sync_native_menus`). Rune's `MenuItem` API does not expose an AppKit `menuNeedsUpdate:` hook, so menu bar items are static snapshots rather than hover-lazily populated submenus.
- Lightweight preferences and bookmarks live in `~/Library/Application Support/zeropane/state.conf` (`src/state_store.rs`) using a zero-dependency line-oriented `version=1` format written atomically.
- On-demand overlays already follow the anchored dark popover pattern established by `BookmarksPopoverState` (`src/app.rs`, `src/ui.rs`), and Rune provides native `NSOpenPanel` selection via `Tx::open_file(FileDialogOptions, ...)` with headless test support (`Runtime::resolve_file_dialog`).

## Goals / Non-Goals

**Goals:**
- Provide fast one-click and keyboard (`⌃⌘T`) **Open in Terminal** workflows for pane backgrounds, regular subdirectory rows, and the `File` menu.
- Guarantee **zero terminal application scanning at startup, during standby, or while browsing**; default to macOS `Terminal.app` immediately.
- Support switching between installed macOS terminals (from a curated catalog) or selecting any custom `.app` bundle via an on-demand popover triggered from `zeropane -> Terminal App…`, with zero extra crate dependencies and zero `unsafe` code.
- Launch directories off the UI thread via `/usr/bin/open` without AppleScript/Automation permission dialogs, applying terminal-specific flags where needed and surfacing clear status bar errors when a configured terminal is missing or fails to launch.
- Keep all UI, persistence, menu, and launch argument logic cleanly unit-testable and headless-testable without spawning real external apps during `cargo test`.

**Non-Goals:**
- No embedded terminal emulator inside zeropane.
- No AppleScript / `osascript` automation (avoids macOS Automation privacy prompts and fragile scripting dictionaries).
- No LaunchServices/Spotlight FFI scanning (`LSCopyApplicationURLsForBundleIdentifier` / `mdfind`) in v1; users with non-standard install locations are served cleanly via `Choose Other…`.
- No arbitrary shell-command template runner in `state.conf` (avoids shell injection / quoting pitfalls).
- No per-pane terminal preference; a single workspace preference is stored in `state.conf`.

## Decisions

### 1. Terminal Preference Model & Curated Catalog (`src/terminal.rs`)

Introduce a focused, pure-Rust module `src/terminal.rs` owning the terminal domain model:

```rust
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum KnownTerminal {
    #[default]
    Terminal,  // /System/Applications/Utilities/Terminal.app
    ITerm2,    // iTerm.app
    Ghostty,   // Ghostty.app
    Warp,      // Warp.app
    WezTerm,   // WezTerm.app
    Kitty,     // kitty.app
    Alacritty, // Alacritty.app
    Rio,       // Rio.app
    Hyper,     // Hyper.app
    Tabby,     // Tabby.app
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TerminalPreference {
    Known(KnownTerminal),
    Custom(PathBuf),
}
```

- **Display names**: `KnownTerminal::display_name()` returns human-friendly labels (`"Terminal"`, `"iTerm2"`, `"Ghostty"`, `"Warp"`, `"WezTerm"`, `"kitty"`, `"Alacritty"`, `"Rio"`, `"Hyper"`, `"Tabby"`). `TerminalPreference::Custom(path)` derives its display name from `path.file_stem()` (stripping `.app`, falling back to `"Terminal"`).
- **Menu title helper**: `TerminalPreference::open_menu_title()` returns `format!("Open in {}", self.display_name())` (so default is `"Open in Terminal"`, Ghostty is `"Open in Ghostty"`, etc.).
- **Persistence in `state.conf`**:
  - Key: `terminal_app=<value>` (backward-compatible `version=1` key; older versions ignore unknown keys cleanly).
  - Known terminals serialize as stable lowercase IDs: `terminal`, `iterm2`, `ghostty`, `warp`, `wezterm`, `kitty`, `alacritty`, `rio`, `hyper`, `tabby`.
  - Custom `.app` bundles serialize as escaped absolute paths (using existing `escape_value` / `parse_non_empty_path`, validated to end in `.app` case-insensitively).
  - Missing, empty, or malformed values fall back safely to `TerminalPreference::default()` (`Known(KnownTerminal::Terminal)`).
- **Rationale**: Storing stable IDs for curated terminals remains resilient if a known app moves between `/Applications` and `~/Applications`, while supporting custom `.app` paths cleanly without a separate key.
- **Alternative considered**: Storing only a raw `PathBuf` for all terminals. Rejected because catalog apps like `iTerm.app` (display name `iTerm2`) or `Alacritty.app` benefit from typed identity and multi-root resolution.

### 2. Zero-Startup-Scan On-Demand Discovery & Picker Popover

- **Zero startup I/O**: At startup, `AppState` loads `terminal_app` from `state.conf` (defaulting to `Terminal`) without checking the filesystem for installed terminal apps.
- **On-demand scan trigger**: Only when the user invokes `zeropane -> Terminal App…` does zeropane scan standard macOS app directories off the UI thread:
  - For `KnownTerminal::Terminal`: `/System/Applications/Utilities/Terminal.app` (plus `/Applications/Utilities/Terminal.app` as fallback).
  - For third-party curated terminals: `/Applications/<BundleName>.app` and `~/Applications/<BundleName>.app` (first existing `.app` directory wins; ~20 `stat` calls total, completing in < 1 ms).
  - If the currently configured `TerminalPreference` is `Custom(path)` (or a `Known` terminal not found during the scan), include it in the popover list with an availability flag (`available: false` rendered with a subtle `(not found)` subtitle) so the user can see their current setting and switch away easily.
- **UI & lifecycle**:
  - Add `TerminalPickerState` (`loading: bool`, `items: Vec<TerminalPickerItem>`, `selected: usize`) on `AppState`, rendered as a centered/top-anchored dark popover overlay (`src/ui.rs`) matching `bookmarks_popover_card` styling (backdrop dismiss, `↑`/`↓`, `Return`, `Esc`, and a `Choose Other…` footer button).
  - Opening the picker closes any active Bookmarks popover or inline editor (`path_jump`, `rename`, `new_folder`, empty quick filter). If the window is closed in Dock standby, `zeropane -> Terminal App…` calls `reopen_window` / brings the window to front first.
  - Choosing `Choose Other…` invokes Rune's `tx.open_file` (`FileDialogOptions` starting in `/Applications`, filtering `app`). On selection:
    - Validate that the chosen path is an existing `.app` bundle directory (`extension` matches `app` case-insensitively and `is_dir()`).
    - If its canonical filename matches a curated terminal at a standard location, normalize to `TerminalPreference::Known(kind)`; otherwise store `TerminalPreference::Custom(path)`.
    - Non-`.app` selections leave the current preference untouched and show a concise error status notice.
  - Selecting any item persists `state.conf` atomically, calls `sync_native_menus()` so `File -> Open in <Terminal>` updates immediately, sets a concise status notice (e.g., `"Terminal set to Ghostty"`), and drops `TerminalPickerState` (`None`) so zero scan data stays resident in memory.
- **Rationale**: Because Rune's native menu bar does not provide `menuNeedsUpdate:`, a menu-bar submenu would either require scanning at startup or a clunky two-step "Scan" click. The `zeropane -> Terminal App…` popover matches the existing `Go -> Bookmarks…` UX, guarantees zero startup cost, and stays fresh even if the user installs a new terminal while zeropane is running.

### 3. Off-UI-Thread Launch Mechanics (`/usr/bin/open`) & App-Specific Arguments

- **Resolution + launch on a worker thread**:
  - When `Open in <Terminal>` is triggered for a target `dir: PathBuf`, capture `(preference.clone(), home_dir.clone(), dir)` on the UI thread and dispatch a lightweight worker task (via `rune::task::spawn` when `app_handle` is present).
  - On the worker thread:
    1. Verify `dir.is_dir()` (fail cleanly if the directory disappeared).
    2. Resolve the configured `TerminalPreference` to an existing `.app` bundle `PathBuf` (at most 2–3 `stat` calls for `Known`, 1 `stat` for `Custom`). If missing, return `Err(TerminalLaunchError::AppNotFound { display_name })` — **no silent fallback to another terminal**.
    3. Build `/usr/bin/open` arguments directly via `std::process::Command` (no shell, no AppleScript):
       - **`Alacritty`** (either `Known(Alacritty)` or `Custom(path)` whose bundle filename is `Alacritty.app` case-insensitively):
         `open -a <app_path> --args --working-directory <dir>`
       - **All other curated terminals and custom `.app` bundles**:
         `open -a <app_path> <dir>`
    4. Run `.output()` on the worker thread and check exit status; send the result back via `app_handle.update(...)` to set `status_notice`:
       - Success: `"Opened <DisplayName> in <abbreviated_dir>"`
       - Missing app: `"Could not open <DisplayName> (app not found) — change in zeropane > Terminal App…"`
       - Other failure: `"Could not open <DisplayName>: <concise reason>"`
- **Why `/usr/bin/open` instead of `osascript` / `NSWorkspace` FFI**:
  - `osascript` triggers macOS Automation privacy dialogs per terminal app and breaks on terminals without AppleScript dictionaries (Ghostty, Alacritty, Rio).
  - `/usr/bin/open` is macOS's standard LaunchServices CLI wrapper, requires zero `unsafe` code, activates/brings the terminal window forward reliably, supports passing `--args` cleanly for Alacritty, and handles arbitrary Unicode/space paths safely via `OsStr` argv.
- **Headless / test safety**:
  - Split command construction (`build_open_command_args(app_path, dir, strategy)`) and app resolution (`resolve_app_in_roots(pref, &search_roots)`) into pure functions tested with temp directories.
  - When `app_handle` is `None` (headless `Runtime` tests and `--scene` snapshots), `open_directory_in_terminal` records the last requested `(TerminalPreference, PathBuf)` in a test-inspectable field (or validates without spawning `/usr/bin/open`) so tests never spawn real macOS terminal windows.

### 4. Trigger Semantics, Menu Placement & Shortcut Precedence

- **Triggers & target directory**:
  1. **Empty pane background right-click** (`build_pane_context_menu`):
     - Place `Open in <Terminal>` (`ctrl+cmd+t`) right below `New Folder…` (before the paste separator), enabled when `!matches!(pane.load_state, PaneLoadState::Error(_))`.
     - Clicking opens `pane.cwd` for the right-clicked pane (`side`).
  2. **Single regular directory row right-click** (`build_entry_context_menu`):
     - Include `Open in <Terminal>` (without `⌃⌘T` accelerator since `⌃⌘T` targets the pane directory, not the row) immediately after `Open` / `Quick Look` (or right after `Open`) ONLY when `entry.kind == EntryKind::Directory`.
     - Omit from `EntryKind::File`, `EntryKind::AppBundle`, `EntryKind::Parent` (`..`), and `build_batch_context_menu`.
     - Clicking opens `entry.path` of that right-clicked directory row.
  3. **Keyboard shortcut `⌃⌘T` and `File -> Open in <Terminal>`**:
     - Always opens `self.active_pane().cwd` (ignoring whether a subdirectory row is highlighted, preventing accidental opens into the first folder row).
     - Guarded by `!tx.text_focused()`, `pending_conflict.is_none()`, and modal popover precedence (when `terminal_picker` or `bookmarks_popover` is open, `⌃⌘T` is ignored or handled cleanly without confusing launches).
     - Safe no-op with concise error notice if the active pane is in `PaneLoadState::Error(_)`.
- **Menu bar layout (`src/menu.rs`)**:
  - `zeropane` app menu: `About zeropane` (existing) + `Terminal App…` (`id: "app-terminal-picker"`, default `MenuLocation::App`).
  - `File` menu: `New Window` (`⌘N`), `New Folder` (`⇧⌘N`), separator, `Open in <Terminal>` (`⌃⌘T`, `id: "file-open-in-terminal"`, `keys_first()`).
  - `build_native_menu_items` accepts `terminal_app: &TerminalPreference` (or `&str` title) alongside `home_dir` and `bookmarks`.

## Risks / Trade-offs

- **[Third-party terminal installed in a non-standard directory such as `~/Applications/Dev/Ghostty.app`]** → The standard-path catalog scan only inspects `/System/Applications/Utilities`, `/Applications`, and `~/Applications` to remain fast and `unsafe`-free. Mitigation: `Choose Other…` (`NSOpenPanel`) lets users select any `.app` anywhere on disk in two clicks and persists its path.
- **[Terminal-specific CLI quirks for newly emerging or custom terminals]** → Some terminals (notably `Alacritty`) ignore a positional directory argument under `open -a` and need `--args --working-directory <dir>`. Mitigation: Curated catalog entries specify a typed `LaunchStrategy` (`OpenDirectoryArg` vs `AlacrittyWorkingDirectory`), and custom `.app` paths named `Alacritty.app` also inherit the Alacritty strategy while others use standard `open -a <app> <dir>`.
- **[Terminal removed after being persisted in `state.conf`]** → Launching fails because the `.app` no longer exists. Mitigation: Explicitly surface a clear status bar error referencing `zeropane > Terminal App…` instead of silently launching another terminal, and display the missing entry as `(not found)` in the picker so users can switch immediately.
- **[Menu bar title drift after changing terminal]** → `File -> Open in <Terminal>` is a native macOS menu snapshot. Mitigation: Call `sync_native_menus()` immediately whenever `terminal_app` changes (same mechanism already proven by Dock bookmarks updates).
