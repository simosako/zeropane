# Tasks

## 1. Undo / Redo Filesystem Primitives (`src/ops.rs`)

- [x] 1.1 Define history model types (`MoveRecord`, `UndoEntry`, `UndoDirection`, `HistoryFailureKind`, `HistoryFailure`, `HistoryOutcome`) in `src/ops.rs` and add `overwritten: bool` to `OpOutcome::Transferred`, updating `perform_fresh_transfer`, `perform_overwrite_transfer`, and existing `src/ops.rs` / `src/app.rs` pattern matches; verify with `cargo test ops::tests`.
- [x] 1.2 Implement `ops::execute_history_entry` in `src/ops.rs` covering single/batch `Move` (reverse order on Undo, forward order on Redo, strict non-overwrite collision guard, missing-source/missing-parent `Unrecoverable` classification, partial batch success reporting), `Rename` (using `(dev, ino)` collision check so APFS case-only renames succeed), and `CreateFolder` (`fs::remove_dir` on Undo refusing non-empty directories as `Retryable`, `fs::create_dir` on Redo); verify with dedicated unit tests in `src/ops.rs` covering success, `Keep Both` paths, batch reverse order, APFS case-only rename, destination collision (`Retryable`), non-empty folder (`Retryable`), missing source/parent (`Unrecoverable`), and partial batch failure (`cargo test ops::tests`).

## 2. History Stacks, Recording, and App Orchestration (`src/app.rs`)

- [x] 2.1 Add bounded in-memory `undo_stack: VecDeque<UndoEntry>` (`MAX_UNDO_HISTORY = 50`) and `redo_stack: Vec<UndoEntry>` to `AppState`, extend `BatchProgress` with `recorded_moves: Vec<MoveRecord>`, record non-overwritten completed moves (on batch completion and mid-batch `cancel_conflict`), renames, and new folders, and clear `redo_stack` on any successful mutating operation (`Transferred`, `Renamed`, `CreatedFolder`, `Trashed`, non-empty `TrashedBatch`); verify with unit/runtime tests in `src/app.rs` asserting stack cap eviction, mixed overwrite/cancel batch recording, and redo clearing on copy/trash (`cargo test app::tests`).
- [x] 2.2 Implement off-thread `trigger_undo`, `trigger_redo`, and `finish_history_outcome` in `src/app.rs` guarded by `ActiveOp` mutual exclusion, applying the failure retention policy (drop on all-`Unrecoverable`, retain on any-`Retryable`, push actually-moved subset on partial batch success), refreshing affected panes with cursor tracking and Quick Look synchronization, and formatting concise status bar notices (including `"Nothing to undo"` / `"Nothing to redo"`); verify with runtime tests covering single move, `Keep Both` move, batch move, rename (including case-only), new folder, retry-after-collision, stale-entry drop, partial batch, and busy/conflict guards (`cargo test app::tests`).

## 3. Keyboard Shortcuts and Documentation (`src/app.rs`, `README.md`)

- [x] 3.1 Wire `⌘Z` (Undo) and `⇧⌘Z` (Redo) in `AppState::on_key_capture` (after `tx.text_focused()` and modal handlers) using `is_letter_key(..., 'z')` so both keyboard shortcuts and Rune's standard `Edit -> Undo` / `Edit -> Redo` menu items invoke file-operation undo/redo while focused text inputs keep native text undo/redo; verify with headless runtime tests in `src/app.rs` / `src/ui.rs` covering `⌘Z`, `⇧⌘Z`, and text-input isolation during inline rename / path jump / quick filter (`cargo test`).
- [x] 3.2 Add macOS `validateMenuItem:` / `StandardUndoState` support to the `simosako/rune` fork and synchronize zeropane's Undo/Redo enablement and Finder-style menu titles (`UndoEntry::menu_title`, `AppState::standard_undo_state`, `AppState::sync_standard_undo_menu`) across history, busy, and modal transitions; verify with unit tests in `src/ops.rs` and `src/app.rs` (`cargo test`).
- [x] 3.3 Document `⌘Z` (Undo) and `⇧⌘Z` (Redo) in `README.md` keyboard shortcuts and verify the documented shortcuts match the implemented bindings.

## 4. Final Verification

- [x] 4.1 Run full validation suite (`cargo fmt --check && cargo clippy --all-targets -- -D warnings && cargo test`) and verify a headless Rune devtools smoke check (`cargo run --features devtools -- --scene default --tree`) succeeds with zero warnings or regressions.
