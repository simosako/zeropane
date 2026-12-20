# Design

## Context

See `proposal.md` for motivation and scope, and `specs/file-operations/spec.md` for required observable behaviors.

`v0.3.1` introduced in-app mouse drag-and-drop in `src/app.rs` and `src/ui.rs` (`FileDragPayload`, `DropTarget`, `HoveredDropTarget`, `ActiveDragState`, `enqueue_dropped_transfer`, virtualized row revision bumps, and `drag_preview_pill`). Rune (`rev = cfb58d28f7ac4e3633835bc3104ff0ae0c290b81`) already implements both macOS external drag-and-drop surfaces natively inside AppKit with zero `unsafe` code required in zeropane:

- **External Drop-In (`NSDraggingDestination`)**: `El::on_drop_files`, `El::accepts_drag`, `El::on_drop_hover`, and `App::on_file_drag`. Rune's macOS backend (`platform/macos/drop.rs`) handles `public.file-url` drops as well as `NSFilePromiseReceiver` file promises and pasted image data (staging promises/images to temporary files under `$TMPDIR/rune-drops/` before delivering paths to `El::on_drop_files`).
- **External Drag-Out (`NSDraggingSource`)**: `El::drag_out`, `El::on_drag_start`, and `El::on_drag_end`. When paired on the same element as `El::on_drag_payload`, Rune keeps the drag in-app while the pointer stays inside the zeropane window and automatically hands off (`PayloadDragOutcome::HandedOff`) to an AppKit `NSDraggingSession` when the pointer leaves the window.

One important Rune macOS constraint shapes this design: Rune's `platform/macos/drop.rs` currently replies to AppKit `draggingEntered:` / `draggingUpdated:` with `NSDragOperation::Copy` (or `Generic`) for file drags and sends `FileStep::Enter` / `Move` / `Drop` without live modifier keys or source-allowed masks (`DropInfo::mods()` is empty and `allowed` is `DragOperations::COPY`). Meanwhile, on macOS, inactive windows also do not receive `ModifiersChanged` while Finder owns focus during a drag.

## Goals / Non-Goals

**Goals:**
- Reuse zeropane's existing off-thread transfer queue (`start_transfer_queue`), inline conflict banner, FSEvents watcher, Quick Look synchronization, and single-target drop highlight visual language.
- Keep UI-thread hover checks strictly O(n) lexical path comparisons with zero disk I/O (`stat`/`canonicalize`) and zero idle polling or redraws.
- Keep `#![forbid(unsafe_code)]` and add zero new Cargo dependencies.
- Maintain clean headless testability using Rune's `RuntimeCore` external file-drop API (`drag_files`, `drag_files_to`, `drag_files_leave`, `drop_files`) and unit tests for drag-out handoff/outcome transitions.

**Non-Goals:**
- Patching Rune's AppKit `platform/macos/drop.rs` to implement external Move or live modifier negotiation during drop-in.
- Enabling `DragItem::within_app()` for handed-off OS drags.
- Dragging out virtual promised files, raw PNG/text payloads, or non-filesystem clipboard data.
- Adding cross-platform abstractions for Windows or Linux.

## Decisions

### 1. External Drop-In Always Executes as Copy
- **Decision**: All accepted external file drops into zeropane enqueue `TransferKind::Copy` via the existing off-thread transfer queue.
- **Rationale**: Rune's macOS AppKit drop destination always advertises `NSDragOperation::Copy` (showing Finder's green `+` Copy badge) and does not expose live external modifiers. Executing `TransferKind::Copy` keeps actual filesystem behavior 100% consistent with macOS cursor feedback and eliminates accidental deletion/moves of external files. It also handles Rune-staged temporary promise/image files safely without deleting files owned by Rune's staging directory.
- **Alternatives considered**:
  - *Same-volume Move for external drops*: Rejected because the macOS cursor still shows `+` (Copy), creating a dangerous mismatch between visual feedback and disk mutation.

### 2. Separate Lexical Validation for External Drops vs. In-App Drops
- **Decision**: Keep `is_valid_drop_destination(sources, dst_dir)` unchanged for in-app drags (which rejects same-parent drops on the source pane background for both Move and Copy), and add `is_valid_external_drop_destination(sources, dst_dir)` for external drop-in:
  - Rejects empty source slices.
  - Rejects any source where `dst_dir == src || dst_dir.starts_with(src)` (self or descendant directory drop).
  - **Allows** `src.parent() == Some(dst_dir)` because external drops are always Copy and automatically hand off to the existing `ConflictPrompt` with `allow_overwrite: false` (`Keep Both` / `Cancel`).
- **Rationale**: Preserves 100% backward compatibility with the existing in-app same-pane rejection requirement while giving Finder → zeropane same-folder drops intuitive, non-destructive macOS duplicate behavior (`file 2.ext`) through the existing conflict banner.
- **Alternatives considered**:
  - *Relaxing `is_valid_drop_destination` globally*: Rejected because it would regress the existing in-app spec requirement ("Dropping onto the same pane background is refused for both Move and Copy").
  - *Rejecting same-parent external drops*: Rejected because users occasionally drag from Finder into a pane viewing the same folder expecting a duplicate or conflict prompt rather than a silent no-op.

### 3. Unified Drop Target Highlighting & Separate External State Structs
- **Decision**: Add two small state fields on `AppState` alongside `active_drag: Option<ActiveDragState>`:
  - `external_drop: Option<ExternalDropState>` with `{ hovered_target: Option<HoveredDropTarget>, item_count: usize }`.
  - `external_drag_out: Option<ExternalDragOutState>` with `{ source_side: PaneSide, source_paths: HashSet<PathBuf>, item_names: Vec<String> }`.
- **Rationale**:
  - Keeping in-app (`active_drag`), external drop-in (`external_drop`), and handed-off drag-out (`external_drag_out`) distinct avoids invalid hybrid states while sharing one helper (`hovered_drop_target(&self) -> Option<&HoveredDropTarget>`) for mutually exclusive UI highlight rendering and one helper (`is_path_dragged(&self, side, path)`) for row dimming.
  - Virtualized row list revisions (`pane_mut(side).bump_revision()`) are bumped only on actual target or dimming transitions, keeping per-pixel mouse movement over the same target allocation-free and avoiding unnecessary row rebuilds.
  - Wire `App::on_file_drag` in `src/main.rs` to call `AppState::handle_window_file_drag(active, tx)`: when `active == false`, defensively clear `external_drop` and bump any highlighted pane's revision so stale highlights can never linger even if a virtualized row unmounted mid-hover.
- **Alternatives considered**:
  - *Merging external drop-in into `ActiveDragState`*: Rejected because external drags have no `source_side`, no floating in-app preview pill, and no `⌥`/`⌘` modifier hints.

### 4. External Drop-In Target Wiring, Guards, and Pane Activation
- **Decision**: Attach `.accepts_drag(...)`, `.on_drop_hover(...)`, and `.on_drop_files(...)` to the exact same drop-target elements that already accept in-app payloads in `src/ui.rs`:
  - Pane listing container (`DropTarget::Pane(side)`) for **both** left and right panes (when `load_state == Ready` and Quick Look is not active on that pane).
  - Real regular directory rows (`DropTarget::DirectoryRow`) and synthetic `..` rows (`DropTarget::ParentRow`) in `entry_row`.
  - Regular file rows and `.app` bundle rows do **not** register external drop handlers, so Rune's hit-chain resolution naturally falls through to the enclosing pane listing container (`DropTarget::Pane(side)`).
  - `accepts_external_drop_target(paths, target)` enforces `can_accept_external_drop()` (no `active_op`, `pending_conflict`, `bookmarks_popover`, `rename`, `new_folder`, or `path_jump`; target pane `Ready` and not showing Quick Look) and `is_valid_external_drop_destination(paths, &dst_dir)`.
  - `handle_external_file_drop(paths, target, dst_dir, tx)` clears `external_drop`, activates the destination pane (`self.set_active_pane(target.side())`), clears type-ahead/last-click/status-notice, blurs stray focus, and enqueues `TransferKind::Copy` items via `enqueue_external_dropped_transfer(sources, dst_dir, tx)` (passing `source_pane = None` to `start_transfer_queue` so external drops do not clear unrelated source selections in the opposite pane).
- **Status bar feedback**: Extend `format_status_summary` and `status_shortcut_hints` so while `external_drop` has a hovered target, the status bar shows `Copy <N> item(s) → <shortened_dst>` and `[Esc] Cancel` (`EXTERNAL_DROP_STATUS_HINTS`).
- **Alternatives considered**:
  - *Using a single window-level drop target and manual hit-testing*: Rejected because Rune's element hit-chain (`accepts_drag` + `on_drop_hover` + `on_drop_files`) already handles virtualized rows, scroll clipping, and modal blocking natively.

### 5. Dual In-App + External Drag-Out Handoff (Copy-Only for Symmetry)
- **Decision**: On every real entry row (`entry.kind != EntryKind::Parent`) in `entry_row`, attach `.drag_out(...)`, `.on_drag_start(...)`, and `.on_drag_end(...)` alongside existing `.on_drag_payload(...)`:
  - `build_row_drag_out_item(side, index)`:
    1. If `self.active_drag` is present, build `DragItem` from `active_drag.payload.items` (guaranteed exact match with the active single or multi-selection even if scrolled or modified during drag). Otherwise fall back to `build_row_drag_payload(side, index)`.
    2. Append each item's path via `.file(path)` in display order and keep Rune's default `DragOperation::Copy` only (do **not** call `.allow_move()`).
    3. Leave `.within_app()` unset (default `false`), so AppKit offers `NSDragOperation::None` within zeropane's own process once handed off.
  - `end_file_drag(outcome)`:
    - When `outcome == PayloadDragOutcome::HandedOff`, move the source metadata (`source_side`, `source_paths`, item names) from `active_drag` into `external_drag_out`, clear any in-app `hovered_target` (bumping hover pane revision if distinct), and keep source rows dimmed without flashing.
    - For `Dropped` / `Cancelled`, clear `active_drag` and bump affected pane revisions as before.
  - `begin_external_drag_out(side, index, _tx)` (`on_drag_start`): If `external_drag_out` is not already populated by `HandedOff` (e.g., direct OS drag-out path), populate it from `build_row_drag_payload(side, index)` and bump `side` revision.
  - `end_external_drag_out(outcome, tx)` (`on_drag_end`):
    - Take `external_drag_out` and bump `source_side` revision to clear dimming.
    - `DragOutcome::Copied`: Clear multi-selection on `source_side` and set status notice (`Copied <name>` or `Copied N items`).
    - `DragOutcome::Linked`: Clear multi-selection on `source_side` and set status notice (`Linked <name>` or `Linked N items`).
    - `DragOutcome::Moved`: Defensive handler—clear multi-selection on `source_side`, call `refresh_panes_after_batch_removal(&moved_paths, tx)`, close Quick Look if the previewed path was inside a moved path, and set status notice (`Moved <name>` or `Moved N items`). Never unlink or delete source files in zeropane.
    - `DragOutcome::Cancelled | DragOutcome::NotAccepted | DragOutcome::Escaped | _`: Clear dimming only; preserve selection and status cleanly.
- **Rationale**: Because `Finder → zeropane` always executes as Copy (`+` badge), advertising Copy-only on `zeropane → Finder` makes external drag-and-drop completely symmetric and non-destructive in both directions, preventing surprising moves when dragging to Finder on the same volume while keeping full Move/Copy (`⌥`/`⌘`) semantics for in-app drags inside zeropane.
- **Alternatives considered**:
  - *Enabling `.allow_move()` on drag-out*: Rejected after live macOS testing because Finder defaults same-volume drops to Move, creating an unintuitive asymmetry with Copy-only drop-in.
  - *Enabling Move only when `⌘` is held at window-exit handoff*: Rejected because `⌘+Click` toggles multi-selection and AppKit sessions cannot toggle `mask` mid-drag after leaving the window.
  - *Replacing in-app `on_drag_payload` with `drag_out(...).within_app()`*: Rejected because Rune's macOS drop-in does not support live `⌥`/`⌘` Move/Copy switching or custom live-updating preview pills inside zeropane, and `within_app()` drops over non-accepting regions end `Copied` without sliding back.

## Risks / Trade-offs

- **[Finder Move/Trash completes asynchronously after `draggingSession:endedAtPoint:operation:`]** → Mitigation: `end_external_drag_out(DragOutcome::Moved)` triggers an immediate pane refresh, and zeropane's existing FSEvents watcher (`src/watcher.rs`) automatically refreshes again once Finder finishes writing/unlinking on disk.
- **[Third-party macOS drop target reports `Move` without removing the original file]** → Mitigation: zeropane never deletes files itself on `DragOutcome::Moved`; refreshing from disk naturally keeps the UI accurate without risking data loss.
- **[Rune-staged temporary promise/image files remain in `$TMPDIR/rune-drops/` after external copy]** → Mitigation: Non-destructive copy avoids deleting paths zeropane does not own; macOS cleans `$TMPDIR` automatically.
- **[Virtualized row unmounts mid-drag before window-exit handoff]** → Mitigation: Rune's `DualDragOut` caches `drag_out`, `on_drag_start`, and `on_drag_end` closures on drag start, and `build_row_drag_out_item` reads `active_drag.payload.items` rather than indexing live rows.
- **[External drag-out native `NSDraggingSession` cannot be driven end-to-end headlessly without AppKit window server]** → Mitigation: Cover `DragItem` construction (single/multi-selection, Copy-only / `!allows_move()`, `!drops_within_app()`), `PayloadDragOutcome::HandedOff` state transition, and `end_external_drag_out` outcomes (`Copied` / `Linked` / defensive `Moved` / `Cancelled`) thoroughly with deterministic unit tests in `src/app.rs` and headless Rune tests for drop-in + in-app drag initiation in `src/ui.rs`, plus manual live macOS verification against Finder.
