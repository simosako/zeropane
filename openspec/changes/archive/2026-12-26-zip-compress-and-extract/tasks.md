# Tasks

## 1. Archive Engine & Subprocess Supervision (`src/archive.rs`, `src/ops.rs`)

- [x] 1.1 Expose shared staging/naming/cleanup helpers in `src/ops.rs` (`unique_sibling_path`, `split_name_for_duplicate`, `unique_temp_path`, `remove_partial_entry`, `copy_entry_for_staging`) and add `OpOutcome::Archived` / `OpOutcome::Extracted` variants; verify `cargo check` passes without warnings.
- [x] 1.2 Create `src/archive.rs` (wired in `src/main.rs`) with `.zip` filename detection (`is_zip_name`), Finder-compatible archive/extraction naming helpers (`default_compress_name`, `default_extract_folder_name`), and a fast bounded encrypted-`.zip` pre-check reusing Central Directory parsing; verify unit tests cover files, directories, `.app` bundles, extensionless dotfiles, case-insensitive `.ZIP`, and encrypted archive detection.
- [x] 1.3 Implement `compress_entries_with_control` in `src/archive.rs` using `/usr/bin/ditto -c -k --sequesterRsrc`, single-item `--keepParent` staging, APFS-clone-backed multi-item (and top-level symlink) staging, bounded stderr draining, non-destructive unique sibling publish, and cooperative `TransferControl` cancellation (`child.kill()` + staging cleanup); verify unit tests pass for single file, directory, `.app` bundle, multi-selection `Archive.zip`, collision auto-renaming (` 2.zip`), and pre-/mid-operation cancellation leaving zero partial artifacts.
- [x] 1.4 Implement `extract_archive_with_control` in `src/archive.rs` using `/usr/bin/ditto -x -k` with `Stdio::null()` stdin, hidden same-directory staging, Archive Utility-style smart unwrapping (single top-level entry directly vs. 2+ entries wrapped in `<stem>/`, ignoring `__MACOSX`), non-destructive unique sibling naming, empty/corrupt/encrypted error handling, and cooperative `TransferControl` cancellation cleaning up read-only nested staging trees; verify unit tests cover single-file zip, single-folder zip, multi-root zip, collision auto-renaming, empty zip, corrupt zip, encrypted zip, and cancellation cleanup.

## 2. AppState Orchestration & Delayed Progress UI (`src/app/operations.rs`, `src/ui/mod.rs`)

- [x] 2.1 Generalize `LiveOpProgress` with `OpProgressKind` (`Copy`, `Move`, `Compress`, `Extract`) and add `ActiveOp::for_archive` so `Compressing "<name>"…`, `Compressing N items…`, and `Extracting "<name>"…` reuse the `200 ms` delayed status-bar reveal, static indeterminate progress indicator, and `Cancel (Esc)` button; verify unit tests for `LiveOpProgress::format_summary` and `ActiveOp::shows_progress_bar` pass.
- [x] 2.2 Add `trigger_compress_selected` and `trigger_extract_selected` in `src/app/operations.rs` with parent-row / empty-selection / error-pane / busy guards, off-thread execution via `rune::task::spawn`, `tx.wake_after(PROGRESS_SHOW_DELAY)`, redo-stack clearing on completion without pushing to `undo_stack`, source multi-selection clearing on compress, active-pane refresh selecting and scrolling to the created archive or extracted output, and cooperative `Esc` / `Cancel` handling; verify `AppState` unit tests cover compress/extract completion, selection focus, redo clearing, invalid-target notices, and cancellation state transitions.

- [x] 2.3 Upgrade `.zip` compress and extract to stream live byte and file progress from `/usr/bin/ditto -V` (using bounded pre-scan totals for Compress and ZIP Central Directory `total_uncompressed` for Extract) with 100 ms throttled UI updates, determinate 0%→100% progress bars, and live byte/file counters on indeterminate fallback while keeping `-V` progress lines out of error messages; verify unit and headless UI tests cover verbose line parsing, determinate/indeterminate archive progress, and error filtering.

## 3. Context Menus, macOS File Menu & Documentation (`src/app/input.rs`, `src/menu.rs`, `README.md`)

- [x] 3.1 Add `Compress "<name>"` (single non-`.zip`), `Extract` (single `.zip`), and `Compress N Items` (multi-selection) to row context menus in `src/app/input.rs`, disabled whenever `!can_mutate()`, and wire context menu dispatch; verify context menu unit tests confirm labels, enablement during busy/conflict states, and non-`.zip` vs `.zip` branching.
- [x] 3.2 Add `File -> Compress` (`file-compress`) and `File -> Extract` (`file-extract`) to `src/menu.rs` without conflicting global shortcuts or duplicate standard menu items; verify `menu` unit tests assert item presence, ordering, and absence of duplicate standard macOS items.
- [x] 3.3 Document `.zip` Compress & Extract in `README.md` (features and menu/context-menu usage) and verify the documented behavior matches the implemented menus and non-destructive naming rules.

## 4. Verification & Headless UI Checks

- [x] 4.1 Add or extend headless UI tests in `src/ui/tests.rs` verifying delayed indeterminate progress rendering (`Compressing` / `Extracting`), `Cancel (Esc)` button interaction, and zero idle redraws after settlement; verify `cargo test` passes completely.
- [x] 4.2 Run full quality gates: `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo clippy --features devtools --all-targets -- -D warnings`, `cargo test`, `openspec validate zip-compress-and-extract`, and `codegraph sync`.
