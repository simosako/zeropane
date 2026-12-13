# Proposal

## Why

Because zeropane intentionally avoids background filesystem polling to keep idle CPU usage at zero, users need a fast keyboard shortcut to refresh directory listings after external changes (such as terminal commands, Git operations, or downloads). In addition, navigating to distant directories (for example `/etc`, `/Applications`, or `~/Projects/zeropane`) currently requires repeated directory traversal instead of typing a destination path directly as in macOS Finder's Go to Folder (`⇧⌘G`) or location bar (`⌘L`).

## What Changes

- **Manual pane refresh (`⌘R` / `⇧⌘R`)**:
  - Pressing `⌘R` refreshes the active pane's current directory in place off the UI thread while preserving the selected item (or nearest cursor index), scroll offset, and open Quick Look preview synchronization.
  - Pressing `⇧⌘R` refreshes both left and right panes simultaneously in place without flashing a blank loading state.
  - Refreshing also re-reads an open Quick Look preview if the currently selected file's path still matches (or tracks the new selection if the file disappeared).
- **Keyboard direct path navigation (`⇧⌘G` / `⌘L`)**:
  - Pressing `⇧⌘G` (macOS Finder standard Go to Folder) or `⌘L` (location bar focus) replaces the top bar's active path breadcrumb with a single-line editable path input prefilled with the active pane's current directory path (all text selected for immediate overwrite).
  - Supports absolute paths (`/Users/...`, `/tmp`), tilde home expansion (`~`, `~/Projects`), relative paths resolved against the active pane's current directory, and normalized `.` / `..` segments.
  - Pressing `Return` navigates the active pane to the resolved directory (or, if the path points to an existing regular file or `.app` bundle, navigates to its parent directory and selects that entry) and closes the path input.
  - Pressing `Escape` (or clicking outside / switching panes) cancels path editing without changing the current directory and returns focus cleanly to the pane listing.
  - Invalid or non-existent paths display a concise inline/status error without closing the input or crashing, allowing immediate correction.
  - Because the `text_input` is mounted only while editing, idle windows continue to produce zero redraws (`at-rest frames 0`).

## Capabilities

### New Capabilities
- *(None — extends existing `directory-browsing` capability.)*

### Modified Capabilities
- `directory-browsing`: Add manual in-place pane refresh (`⌘R` active pane, `⇧⌘R` both panes) and keyboard-driven direct path navigation (`⇧⌘G` / `⌘L` inline top-bar path editor with tilde/relative path resolution, file-parent jump, and clean cancel/error handling).

## Impact

- **Dependencies**: None (uses Rune's built-in `text_input`, `TextEdit`, `Tx::focus` / `Tx::blur`, and `std::path`).
- **Source modules**:
  - `src/fs.rs`: Add pure, testable path resolution helper (`resolve_jump_path`) handling whitespace trimming, `~` expansion, relative paths, and directory vs. file target classification.
  - `src/app.rs`: Add `PathJumpState` (`edit: TextEdit`, `target_pane: PaneSide`, `error: Option<String>`), manual refresh methods (`refresh_active_pane`, `refresh_both_panes`), path jump open/submit/cancel methods, and `⌘R` / `⇧⌘R` / `⇧⌘G` / `⌘L` routing in `on_key_capture` (preserving conflict banner priority and `tx.text_focused()` isolation).
  - `src/ui.rs`: Render an inline dark single-line `text_input` in `top_bar` when `state.path_jump` is active (with subtle focus ring, validation notice, and `Return` / `Esc` affordances); keep normal breadcrumb display when inactive.
  - `src/main.rs`: Add a deterministic headless scene (`path-jump`) for visual/layout verification.
  - Unit and headless `Runtime` tests in `src/fs.rs`, `src/app.rs`, and `src/ui.rs`.
