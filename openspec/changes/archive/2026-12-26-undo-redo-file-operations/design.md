# Design

## Context

See `proposal.md` for motivation and scope.

Currently, all mutating file operations in zeropane execute off the UI thread via `src/ops.rs` and report completion back to `AppState::finish_op_outcome` in `src/app.rs`. Transfers (cross-pane `F5`/`F6`, clipboard `⌘V`/`⌥⌘V`, in-app drag-and-drop, and external drop-in) run sequentially through `start_transfer_queue` / `run_transfer_step` / `advance_or_finish_batch`, guarded by `AppState::active_op: Option<ActiveOp>` and `AppState::pending_conflict: Option<ConflictPrompt>`.

On macOS, `src/main.rs` enables Rune's `App::standard_menus()`, which installs native `Edit -> Undo (⌘Z)` and `Edit -> Redo (⇧⌘Z)` menu items targeting the first responder. When a Rune window is key, triggering either menu item or keyboard shortcut dispatches `Key::Command('z')` (with `Mods::CMD` or `Mods::CMD | Mods::SHIFT`) through Rune's key pipeline. `AppState::on_key_capture` returns `false` whenever `tx.text_focused()` is `true`, allowing focused inline text editors (rename, new folder, path editor, quick filter) to handle text undo/redo natively while routing non-text-focused `⌘Z` / `⇧⌘Z` events to application shortcuts.

## Goals / Non-Goals

**Goals:**
- Provide fast, safe, non-blocking in-memory Undo (`⌘Z`) and Redo (`⇧⌘Z`) for single and batch Moves (excluding overwritten entries), Renames (including APFS case-only renames), and empty New Folders.
- Reuse existing `ActiveOp` concurrency guarding, off-thread `rune::task::spawn` execution, and pane/Quick Look synchronization helpers with zero new dependencies and zero `unsafe` code.
- Guarantee strict non-destructive safety on Undo/Redo (never overwrite, auto-rename, create missing parents, or recursively delete directories) and smart stack retention (drop unrecoverable stale entries, retain retryable entries).

**Non-Goals:**
- Undoing `Copy` operations, `Overwrite` conflict replacements, or `Move to Trash` (`F8`/`⌘⌫`) operations.
- Persisting undo/redo history to disk across application restarts.
- Adding custom duplicate `Undo` / `Redo` items to the native macOS `Edit` menu bar (which would duplicate Rune's standard items and risk intercepting focused text input undo).

## Decisions

### 1. History Data Model and Stack Bounds
- **Decision**: Define lightweight in-memory structs in `src/ops.rs` (or a small helper section in `src/ops.rs` re-exported to `src/app.rs`):
  - `MoveRecord { pub src: PathBuf, pub dst: PathBuf }`
  - `UndoEntry`:
    - `Move(Vec<MoveRecord>)` — one or more completed non-overwritten moves in forward execution order.
    - `Rename { old_path: PathBuf, new_path: PathBuf }`
    - `CreateFolder { path: PathBuf }`
  - `UndoDirection { Undo, Redo }`
  - Store `undo_stack: VecDeque<UndoEntry>` and `redo_stack: Vec<UndoEntry>` on `AppState`, capped at `MAX_UNDO_HISTORY = 50` (popping from front of `undo_stack` when exceeding the cap).
- **Rationale**: Storing only `PathBuf` records keeps memory usage negligible even at the 50-entry cap, requires no filesystem snapshots or inode tracking (which would break across cross-volume moves), and naturally models both single and batch moves uniformly.
- **Alternatives considered**:
  - Persisting undo history in `state.conf`: rejected because external filesystem mutations between launches make persisted undo unreliable and error-prone.
  - Recording `(dev, ino)` identity for every moved file: rejected because cross-volume moves (`EXDEV` copy+remove) allocate new inodes, which would falsely block valid undos.

### 2. Capturing Non-Overwritten Batch and Single Moves
- **Decision**:
  - Extend `OpOutcome::Transferred` with `overwritten: bool` (set to `true` only inside `perform_overwrite_transfer`, `false` in `perform_fresh_transfer`).
  - Extend `BatchProgress` with `recorded_moves: Vec<MoveRecord>`.
  - Whenever `finish_op_outcome` receives `OpOutcome::Transferred { kind: TransferKind::Move, src, dst, overwritten: false }`, append `MoveRecord { src, dst }` to `progress.recorded_moves`.
  - Commit `UndoEntry::Move(progress.recorded_moves)` to `undo_stack` in both `advance_or_finish_batch` (when the batch drains) and `cancel_conflict` (when the user cancels a mid-batch conflict after >= 1 safe move already completed), provided `recorded_moves` is non-empty.
  - Clear `redo_stack` on **any** successful mutating operation (`Transferred`, `Renamed`, `CreatedFolder`, `Trashed`, or `TrashedBatch` with `!trashed.is_empty()`), including Copy, Trash, and Overwrite moves.
- **Rationale**: All four move entry points (`F6`, `⌥⌘V`, in-app D&D Move, and external drop-in Move) converge into `start_transfer_queue` -> `finish_op_outcome`, so capturing at this single boundary covers every move workflow without duplicating recording logic. Recording only non-overwritten moves lets users undo safe items in a mixed or partially-cancelled batch without pretending destroyed overwrite targets can be recovered.
- **Alternatives considered**:
  - Skipping the entire batch if any single item used `Overwrite`: rejected because users would lose the ability to undo unrelated safe moves in the same batch.

### 3. Off-Thread Undo / Redo Execution and Failure Classification
- **Decision**: Implement `ops::execute_history_entry(direction: UndoDirection, entry: &UndoEntry) -> HistoryOutcome` in `src/ops.rs`, executed via `rune::task::spawn` under `self.active_op = Some(ActiveOp::single())` (and synchronously when `app_handle` is `None` in unit/headless tests, matching `execute_rename` and `execute_create_folder`).
  - **Execution semantics**:
    - `Undo(Move(records))`: iterate `records.iter().rev()`, moving each `dst -> src`.
    - `Redo(Move(records))`: iterate `records.iter()`, moving each `src -> dst`.
    - Each move step verifies:
      1. Current source path exists (`fs::symlink_metadata` -> `NotFound` is `Unrecoverable`).
      2. Target parent directory exists and is a directory (`NotFound` / non-dir is `Unrecoverable`).
      3. Target path does not already exist (`fs::symlink_metadata(&target).is_ok()` -> `Retryable` collision error; never overwrites or auto-renames).
      4. Calls existing `move_entry(&from, &to)` (same-volume atomic `fs::rename`, cross-volume fallback copy + remove).
    - `Undo(Rename { old_path, new_path })` / `Redo(Rename { old_path, new_path })`:
      - Reuses the same safe collision rule as `execute_rename`: checks source existence (`NotFound` -> `Unrecoverable`), parent existence (`Unrecoverable`), and `is_distinct_existing_entry(&src_meta, &target)` (so APFS case-only renames with identical `(dev, ino)` succeed while distinct colliding entries fail as `Retryable`), then calls `fs::rename`.
    - `Undo(CreateFolder { path })`:
      - Checks `fs::symlink_metadata(&path)`: `NotFound` -> `Unrecoverable`; non-directory -> `Unrecoverable`.
      - Calls `fs::remove_dir(&path)` (never `remove_dir_all`): `DirectoryNotEmpty` / `AlreadyExists` / `PermissionDenied` -> `Retryable` (folder stays intact and entry stays on stack).
    - `Redo(CreateFolder { path })`:
      - Checks parent directory exists (`NotFound` -> `Unrecoverable`).
      - Calls `fs::create_dir(&path)`: `AlreadyExists` -> `Retryable`.
  - **Retention & opposite-stack update rule**:
    - **Full success**: push the entry onto the opposite stack (`redo_stack` on Undo, `undo_stack` on Redo).
    - **Partial batch move success** (`succeeded.len() > 0 && failed.len() > 0`): push `UndoEntry::Move(succeeded_in_forward_order)` onto the opposite stack (original entry is consumed so already-moved items are not re-attempted) and display a consolidated status bar summary.
    - **Complete failure** (`succeeded.is_empty()`):
      - If **all** failures are `Unrecoverable` (e.g., source deleted externally or parent folder removed), drop the entry from the source stack so older history remains reachable.
      - If **any** failure is `Retryable` (e.g., destination collision or non-empty folder), restore the entry to the top of the source stack so the user can resolve the blocker and retry.
- **Rationale**: Differentiating `Unrecoverable` vs `Retryable` prevents both failure modes—permanently wedging the stack on externally deleted files and prematurely losing an undo step because of an easily cleared filename collision or temporary file inside a new folder.

### 4. Keyboard Dispatch and Native `Edit` Menu Validation
- **Decision**:
  - Continue using Rune's built-in `App::standard_menus()` `Edit -> Undo (⌘Z)` and `Edit -> Redo (⇧⌘Z)` without adding duplicate custom `Edit` menu items in `src/menu.rs`.
  - Extend the pinned `simosako/rune` fork with `RuneView::validateMenuItem:` and `AppHandle::set_standard_undo_state(Option<StandardUndoState>)`:
    - While an editable text field has keyboard focus, Rune syncs `focused_text_undo: Option<(bool, bool)>` onto `RuneView` via `sync_ime_impl`, validates `Edit -> Undo` / `Edit -> Redo` from that field's `TextEdit::history_len()`, and resets menu titles to the standard `"Undo"` / `"Redo"` labels.
    - When no text field is focused, Rune validates `Edit -> Undo` / `Edit -> Redo` from zeropane's pushed `StandardUndoState` (disabling items with clean `"Undo"` / `"Redo"` labels when stacks are empty, `active_op` is busy, or any modal overlay is open, and displaying Finder-style `UndoEntry::menu_title` labels with 40-char UTF-8 truncation when enabled).
  - In `AppState::on_key_capture`, after the existing `tx.text_focused()` early return and modal handlers (`pending_conflict`, `terminal_picker`, `bookmarks_popover`), handle:
    - `cmd_shift_only && is_letter_key(&ev.key, tx.key_base(), 'z')` -> `self.trigger_redo(tx)`
    - `cmd_only && is_letter_key(&ev.key, tx.key_base(), 'z')` -> `self.trigger_undo(tx)`
  - Guard `trigger_undo` / `trigger_redo` with `self.ensure_not_busy()` so concurrent transfers or active conflicts are never interrupted, and clear any active type-ahead buffer on trigger.
- **Rationale**: Using AppKit's native `validateMenuItem:` runs on demand only when the user opens the `Edit` menu or presses `⌘Z`/`⇧⌘Z` (zero idle cost, zero menu duplication), prevents confusing clickable no-op menu items, provides Finder-style clarity for what will be undone/redone, and preserves native text-field undo/redo seamlessly.

### 5. Pane Synchronization and Status Feedback
- **Decision**:
  - On `Move` undo/redo completion: refresh any pane whose `cwd` matches a moved item's source parent, destination parent, or is a descendant of a moved directory, tracking cursor focus on the single/last moved item's destination name when visible, and close/sync Quick Look if its target path moved.
  - On `Rename` undo/redo completion: delegate to existing `refresh_panes_after_rename(&from, &to, &to_name, tx)`.
  - On `CreateFolder` undo completion: delegate to existing `refresh_panes_after_removal(&path, tx)`.
  - On `CreateFolder` redo completion: delegate to existing `refresh_panes_after_create(&path, &name, tx)`.
  - Clear active multi-selection when entries are removed or moved out of a pane, matching existing transfer/removal behavior.
  - Report concise status bar notices:
    - Empty stack: `"Nothing to undo"` / `"Nothing to redo"`
    - Success: e.g. `"Undid move of \"report.pdf\""`, `"Undid move of 3 items"`, `"Undid rename to \"old.txt\""`, `"Undid new folder \"draft\""` (and `"Redid ..."` equivalents)
    - Partial batch: e.g. `"Undid move of 2 items (1 failed: \"a.txt\" already exists)"`
    - Failure: concise error message explaining why the undo/redo could not proceed.

## Risks / Trade-offs

- **[Rune fork patch maintenance]** → Standard `Edit -> Undo` / `Edit -> Redo` menu validation relies on a small, self-contained patch in `simosako/rune` (`feat/macos-standard-menu-validation`) until upstreamed to `anomalyco/rune`. Kept strictly isolated behind `StandardUndoState` and `RuneView::validateMenuItem:` with unit tests in `rune-shell` and `rune-window` so rebasing or upstreaming stays straightforward.
- **[Cross-volume move undo latency]** → Undoing a cross-volume move requires recursive copy + remove (`move_entry`). Mitigated by running all undo/redo execution off the UI thread with busy status feedback (`"Undoing …"` / `"Redoing …"`) and `ActiveOp` mutual exclusion.
- **[Race between pre-flight existence check and `fs::rename`]** → On Unix, `fs::rename` can atomically replace an existing file if another process creates the destination between the pre-flight `symlink_metadata` check and `fs::rename`. Mitigated for typical single-user desktop usage via the pre-flight check (matching `execute_rename` and `plan_transfer`); macOS `renamex_np(RENAME_EXCL)` could be added later if strict kernel-level exclusivity is ever needed without adding `unsafe` now.
- **[In-memory only history]** → History clears on app quit, which is intentional to avoid stale cross-session filesystem reversals.
