# Proposal

## Why

With independent dual-pane directory browsing (Change 1) and opposite-pane Quick Look preview (Change 2) in place, users can inspect files quickly but cannot yet perform core everyday Finder replacements inside zeropane. Adding fast, non-blocking cross-pane copy, move, clipboard file transfer, and safe macOS Trash deletion completes the MVP file manager workflow while maintaining lightweight resource usage and native macOS ergonomics.

## What Changes

- Add cross-pane file and directory operations from the active pane to the opposite pane:
  - `F5`: Copy the selected entry into the opposite pane's current directory.
  - `F6`: Move the selected entry into the opposite pane's current directory.
  - `F8` and `⌘⌫`: Immediately move the selected entry to the macOS Trash via `NSFileManager` (`trash` crate with `DeleteMethod::NsFileManager`), avoiding destructive permanent unlinking and AppleScript TCC prompts.
- Add standard macOS clipboard file operations integrated with Rune's native macOS `NSPasteboard` file-URL support:
  - `⌘C`: Copy the selected entry's file URL to the macOS clipboard (interoperable with Finder and zeropane).
  - `⌘V`: Paste-copy clipboard files into the active pane's current directory.
  - `⌥⌘V`: Paste-move ("Move Item Here") clipboard files into the active pane's current directory.
- Add an inline destination name-conflict confirmation banner offering **Keep Both** (macOS-style auto-rename), **Overwrite** (when destination differs from source), and **Cancel**, controllable by both keyboard (`Enter`/`K`, `O`, `Esc`) and pointer clicks.
- Execute all filesystem mutations off the UI thread (`rune::task::spawn`) with busy-state feedback in the status bar, recursive symlink- and permission-preserving directory/bundle copying, cross-volume move fallback, safe self/descendant guards, and automatic refresh of affected panes (preserving cursor proximity and refreshing Quick Look if a previewed entry was moved or trashed).
- Update the bottom status bar shortcut hints to surface the new file operation shortcuts while continuing to preserve standard macOS window/app shortcuts (`⌘Q`, `⌘W`, `⌘M`, `⌘H`).

## Capabilities

### New Capabilities
- `file-operations`: Cross-pane file and directory copy (`F5`), move (`F6`), safe macOS Trash deletion (`F8` / `⌘⌫`), macOS clipboard file copy/paste/move (`⌘C` / `⌘V` / `⌥⌘V`), inline destination conflict resolution (Keep Both / Overwrite / Cancel), and non-blocking off-thread execution with automatic pane refresh.

### Modified Capabilities
- `dual-pane-workspace`: Extend the bottom status bar shortcut hints to display file operation shortcuts (`[F5] Copy`, `[F6] Move`, `[F8 / ⌘⌫] Trash`) alongside `[Tab] Switch Pane` and `[Space] Quick Look` while preserving native macOS window/application shortcuts.
- `quick-look-preview`: Ensure Quick Look automatically updates or clears when a file operation moves or trashes the currently previewed entry so the preview pane never displays stale deleted content.

## Impact

- **Dependencies**: Adds `trash = "5"` to `Cargo.toml` (macOS `DeleteMethod::NsFileManager` backend; zero extra `unsafe` code in `zeropane`).
- **Source modules**:
  - New `src/ops.rs`: Off-thread file copy/move/Trash engine, unique sibling naming, self/descendant safety validation, and conflict/result types.
  - `src/app.rs`: Keyboard capture for `F5`, `F6`, `F8`, `⌘⌫`, `⌘C`, `⌘V`, `⌥⌘V`, conflict prompt keyboard routing, Rune clipboard integration (`Tx::copy_rich`, `Tx::read_clipboard`), off-thread task orchestration, affected-pane reload, and Quick Look sync.
  - `src/pane.rs`: Support in-place directory reload preserving cursor proximity (selected index clamp or target name) without resetting scroll unnecessarily.
  - `src/theme.rs` & `src/ui.rs`: Inline conflict confirmation banner chrome and updated status bar shortcut hints.
  - `src/main.rs`: Deterministic headless scenes covering the conflict banner and operation status states for visual and tree regression verification.
