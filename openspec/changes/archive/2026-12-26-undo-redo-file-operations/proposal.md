# Proposal

## Why

Accidental moves, typos during inline rename, or mistyped folder creations currently require users to manually navigate back and reverse each filesystem change by hand. Adding lightweight, in-memory Undo (`⌘Z`) and Redo (`⇧⌘Z`) for recent reversible file operations closes one of the most noticeable ergonomic gaps compared to macOS Finder while preserving zeropane's safety and low-resource discipline.

## What Changes

- Record recent reversible file operations in bounded in-memory Undo and Redo stacks (capped at 50 entries, cleared on app quit):
  - **Move** (single and batch moves across `F6`, `⌥⌘V`, in-app drag-and-drop, and external drop-in), recording only items that completed without destructive `Overwrite` (including `Keep Both`-renamed destinations and items moved before a mid-batch `Cancel`).
  - **Rename** (`F2`), including macOS APFS case-only renames.
  - **New Folder** (`⇧⌘N` / `F7`), reversible only while the folder remains empty.
- Handle `⌘Z` (Undo) and `⇧⌘Z` (Redo) in `AppState::on_key_capture` and dynamically validate macOS `Edit -> Undo` / `Edit -> Redo` standard menu items via Rune's `validateMenuItem:` support (`StandardUndoState` / `AppHandle::set_standard_undo_state`):
  - Grey out (disable) `Edit -> Undo` and `Edit -> Redo` with clean default `"Undo"` / `"Redo"` labels whenever the corresponding stack is empty, a file operation is in progress, or a modal overlay is open.
  - Display Finder-style action titles when enabled (e.g., `Undo Move "notes.md"`, `Undo Move 3 items`, `Undo Rename "report.md"`, `Undo New Folder "Archive"` and `Redo …` equivalents).
  - Automatically switch to the focused `TextEdit`'s own undo/redo history and default `"Undo"` / `"Redo"` labels while an inline text field has keyboard focus.
- Execute Undo and Redo operations asynchronously off the UI thread with strict non-destructive safety guards:
  - Refuse to overwrite or auto-rename when a target path is already occupied by a distinct entry, refuse when a required parent directory no longer exists, and refuse to remove non-empty directories (`fs::remove_dir` only).
  - Differentiate failure retention on whole-entry failure: drop unrecoverable entries (missing source or missing parent directory) from the stack so history cannot wedge, while retaining retryable entries (destination collision or non-empty folder) so the user can clear the blocker and press `⌘Z` / `⇧⌘Z` again.
  - For partially succeeding batch moves, push only the actually moved subset onto the opposite stack and report failures concisely in the status bar.
- Clear the Redo stack whenever a new mutating file operation succeeds (Move, Rename, New Folder, Copy, or Trash).
- Refresh affected panes, preserve cursor tracking on restored/re-created entries, synchronize open Quick Look previews, and display concise status bar feedback.

## Capabilities

### New Capabilities

<!-- None: Undo and Redo extend the existing `file-operations` capability. -->

### Modified Capabilities

- `file-operations`: Add non-blocking Undo (`⌘Z`) and Redo (`⇧⌘Z`) for recent non-destructive Move (single and batch), Rename, and empty New Folder operations with strict collision/external-mutation safety guards and pane synchronization.

## Impact

- **Code**: `src/ops.rs` (undo/redo execution primitives, Finder-style menu title formatting, failure classification, and unit tests), `src/app.rs` (bounded undo/redo stacks, batch move tracking without overwrites, `⌘Z`/`⇧⌘Z` key handling, off-thread dispatch, `StandardUndoState` menu synchronization, pane/Quick Look refresh, and runtime tests).
- **Dependencies**: Minimal `validateMenuItem:` / `StandardUndoState` extension in the pinned `simosako/rune` fork (`feat/macos-standard-menu-validation`); zero new crates, zero `unsafe` code in zeropane.
- **Resources**: Negligible memory (bounded `VecDeque` of `PathBuf` records up to 50 entries, discarded on exit) and zero idle CPU/GPU cost.
