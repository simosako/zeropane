# Proposal

## Why

Users can already inspect `.zip` contents read-only in Quick Look, but creating or extracting `.zip` archives still requires leaving zeropane for macOS Finder or Archive Utility. Adding native `.zip` compression and extraction via macOS `/usr/bin/ditto` completes another everyday Finder workflow with zero new crate dependencies while reusing zeropane's existing off-thread progress and cancellation pipeline.

## What Changes

- Add off-UI-thread **`.zip` compression** in the active pane via `/usr/bin/ditto -c -k --sequesterRsrc` for single files, directories, macOS `.app` bundles, and multi-selections, producing Finder-compatible archives with non-destructive macOS-style unique sibling naming (`<stem>.zip`, `<dir>.zip`, `Archive.zip`, auto-incremented on collision).
- Add off-UI-thread **`.zip` extraction** in the active pane via `/usr/bin/ditto -x -k` for a selected `.zip` archive, using hidden temporary staging, smart Archive Utility-style unwrapping (single top-level item extracted directly; multiple top-level items wrapped in `<archive-stem>/`), non-destructive unique sibling naming on collision, and graceful handling of empty or password-protected archives.
- Reuse zeropane's delayed (`200 ms`) inline status-bar progress indicator and cooperative cancellation (`Escape` / `Cancel (Esc)` button) so long-running compress/extract operations terminate the child `ditto` process promptly and delete all temporary staging artifacts without leaving partial output behind.
- Expose archive actions in native macOS right-click context menus (`Compress "<name>"`, `Compress N Items`, `Extract`) and in the macOS `File` menu (`Compress`, `Extract`) without adding conflicting global keyboard shortcuts or altering `Enter` / double-click native `open_path` behavior on `.zip` files.
- Keep compress and extract outside the file-operation Undo stack (consistent with Copy and Move to Trash) while clearing the redo stack upon completion, and automatically select and scroll to the created archive or extracted result in the active pane.

## Capabilities

### New Capabilities
<!-- None — this change extends existing file-operations and dual-pane-workspace capabilities. -->

### Modified Capabilities
- `file-operations`: Add non-blocking macOS `.zip` compression and extraction via `/usr/bin/ditto`, smart archive unwrapping, non-destructive unique naming, context menu integration, encrypted/empty archive error handling, cooperative mid-operation cancellation with staging cleanup, and redo-stack synchronization.
- `dual-pane-workspace`: Expose `Compress` and `Extract` in the macOS `File` menu without duplicating standard menu items, and display delayed indeterminate status-bar progress and `Cancel (Esc)` controls during long-running archive operations.

## Impact

- **New module**: `src/archive.rs` encapsulating `/usr/bin/ditto` compress/extract planning, Finder-compatible output naming, APFS-clone-backed multi-item staging, cancellable child-process supervision, smart extraction unwrapping, and staging cleanup.
- **Modified modules**:
  - `src/ops.rs` (`OpOutcome` archive variants, shared `unique_sibling_path` / `remove_partial_entry` / `unique_temp_path` / `copy_entry_with_prescan` helpers).
  - `src/app/operations.rs` & `src/app/mod.rs` (cancellable archive operation orchestration on `ActiveOp` / `LiveOpProgress`, delayed `200 ms` progress reveal, pane refresh & output selection, redo-stack clearing).
  - `src/app/input.rs` (context menu items `Compress "<name>"`, `Compress N Items`, `Extract`, and dispatch).
  - `src/menu.rs` (`File -> Compress` and `File -> Extract` menu items).
  - `src/ui/mod.rs` (status bar progress summary for `Compressing` / `Extracting` alongside existing `Copying` / `Moving`).
  - `src/main.rs` (module wiring and optional devtools/test coverage) & `README.md` (documenting archive capabilities).
- **Dependencies**: Zero new Rust crate dependencies (uses macOS built-in `/usr/bin/ditto` and existing `crate::macos_clone`).
- **Out of scope (deferred)**: Extract to opposite pane, batch multi-`.zip` extraction, password prompt UI for encrypted `.zip` archives, and read-only virtual `.zip` folder browsing / selective extraction (tracked as the next roadmap item).
