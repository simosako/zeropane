# Design

## Context

zeropane is a macOS-only dual-pane file manager built on Rust and Rune (`unsafe_code = "forbid"` in `Cargo.toml`). It already provides:
- Off-thread single and batch file transfers via `AppState::start_transfer_queue` (`src/app.rs`) and `ops::execute_transfer` (`src/ops.rs`), including APFS fast-clone/metadata preservation, cross-volume move fallback, inline destination conflict resolution, pane refresh, and Quick Look synchronization.
- Per-pane multi-selection (`PaneState::selected_paths`, `action_targets`, `is_multi_selected`) and virtualized row rendering (`virtual_rows_version` + `virtual_rows_key_with` in `src/ui.rs`).
- Rune's built-in safe in-app drag-and-drop API (`El::on_drag_payload`, `El::drag_preview`, `El::on_payload_drag_start`, `El::on_payload_drag_end`, `El::accepts_payload`, `El::on_payload_hover`, `El::on_payload_drop_as`) and live modifier hook (`App::on_modifiers`).

See `proposal.md` for motivation and `specs/file-operations/spec.md` for behavioral requirements.

## Goals / Non-Goals

**Goals:**
- Deliver responsive in-app mouse drag-and-drop for single entries and multi-selections with zero UI-thread filesystem I/O and zero idle polling or timers.
- Keep `unsafe_code = "forbid"` and zero new crate dependencies.
- Design the drag validation, Move/Copy resolution, and transfer dispatch as a shared core so a subsequent change can attach Rune's external OS drop-in (`El::on_drop_files`) and drag-out (`El::drag_out` handoff) without refactoring.
- Ensure every interaction (single/batch drag, modifier toggling, folder/`..`/pane drops, safety rejections, Escape cancel, conflict prompts) is deterministically verifiable in Rune's headless runtime.

**Non-Goals:**
- External OS drag-in from Finder/Desktop or drag-out to external macOS apps (deferred to Change 2).
- Rubber-band/marquee rectangle selection from empty pane background.
- Spring-loaded auto-expanding folders on hover delay (would require timers and risks unintentional navigation).

## Decisions

### 1. Use Rune's Typed `app_drag` Pipeline Paired with `App::on_modifiers`
- **Choice**: Use `El::on_drag_payload` + `El::drag_preview` + `El::on_payload_drag_start` / `El::on_payload_drag_end` on real entry rows, `El::accepts_payload` + `El::on_payload_hover` + `El::on_payload_drop_as` on drop targets, and `App::on_modifiers` in `src/main.rs` to track live modifier keys (`active_mods: Mods`) in `AppState`.
- **Rationale**:
  - `on_drag_payload` only activates past `DRAG_THRESHOLD`, leaving `on_press` / `on_press_with(CMD/SHIFT)` / double-click intact for presses below threshold, and preventing mouse-down from collapsing an active multi-selection before a drag starts.
  - Rune's `sync_app_drag_preview` re-renders `El::drag_preview` automatically when state commits (including `on_modifiers` and `on_payload_hover`), while plain pointer-move frames pay zero view rebuild cost.
  - Rune explicitly supports pairing `El::on_drag_payload` with `El::drag_out` on the same element later, automatically handing off to an OS drag session (`PayloadDragOutcome::HandedOff`) when leaving window bounds.
- **Alternatives considered**:
  - Manual `on_drag` pointer tracking + custom hit-testing: duplicates Rune's hit-test/overlay/Escape-cancel infrastructure and cannot seamlessly hand off to `El::drag_out` in Change 2.
  - OS-only `DragItem::within_app()` for in-app drags: couples in-app testing to AppKit `NSDraggingSession`, breaks headless verification, and sacrifices custom live-updating Rune previews.

### 2. Typed Drag Payload & Shared Drop Planner Architecture
- **Choice**: Introduce a lightweight `Send + Sync + 'static` payload and live UI drag state in `src/app.rs`:
  - `FileDragPayload`: `{ source_side: PaneSide, source_dir: PathBuf, source_dev_id: Option<u64>, items: Vec<DragSourceItem> }` where `DragSourceItem` holds `{ path: PathBuf, name: String, kind: EntryKind }`.
  - `DropTarget`: enum `{ Pane(PaneSide), DirectoryRow { side: PaneSide, index: usize, path: PathBuf }, ParentRow { side: PaneSide, path: PathBuf } }`.
  - `ActiveDragState`: stored on `AppState` (`active_drag: Option<ActiveDragState>`) tracking the active `FileDragPayload`, `source_paths: HashSet<PathBuf>` (for O(1) row dimming lookup), and currently hovered `hovered_target: Option<HoveredDropTarget>` (`target: DropTarget`, `dst_dir: PathBuf`, `dst_dev_id: Option<u64>`).
  - Pure helper functions for **shared drop planning** (reusable by Change 2's external `on_drop_files`):
    - `is_valid_drop_destination(sources: &[PathBuf], dst_dir: &Path) -> bool`: rejects empty sources, any source whose parent equals `dst_dir` (same-directory no-op for both Move and Copy), or any directory source where `dst_dir == src` or `dst_dir.starts_with(src)`.
    - `resolve_drag_transfer_kind(source_dev_id: Option<u64>, dst_dev_id: Option<u64>, mods: Mods) -> TransferKind`:
      - If `mods.alt` (`⌥ Option`) is held → `TransferKind::Copy` (takes precedence over `⌘` for safety).
      - Else if `mods.cmd` (`⌘ Command`) is held → `TransferKind::Move`.
      - Else if `source_dev_id.is_some() && dst_dev_id.is_some() && source_dev_id != dst_dev_id` → `TransferKind::Copy`.
      - Else → `TransferKind::Move` (same volume, or fallback when device IDs are synthetic/unavailable in unit scenes).
    - `enqueue_dropped_transfer(&mut self, sources: Vec<PathBuf>, dst_dir: PathBuf, kind: TransferKind, source_pane: Option<PaneSide>, tx: &mut Tx)`: guards against busy/conflict state, validates destination, builds `VecDeque<QueuedTransfer>`, and invokes `start_transfer_queue`.
- **Rationale**: Keeps drag semantics pure, deterministic, unit-testable, and immediately reusable when external OS file drops arrive with `source_pane: None`.

### 3. Zero-I/O Volume Detection via Cached Per-Pane Device IDs
- **Choice**: Extend `fs::read_directory_entries` (or add a companion `DirListing { entries: Vec<DirEntry>, dev_id: Option<u64>, parent_dev_id: Option<u64> }`) to read `std::fs::metadata(dir).ok().map(|m| m.dev())` and `dir.parent().and_then(|p| std::fs::metadata(p).ok().map(|m| m.dev()))` **on the existing background directory-read worker**, and store `dev_id: Option<u64>` and `parent_dev_id: Option<u64>` on `PaneState` (and `dev_id: Option<u64>` on `EntryKind::Directory` rows via `DirEntry` or inheriting the pane's `dev_id` unless a mount point differs — wait: on macOS `/Volumes/<ExternalDrive>` is a subdirectory of `/Volumes` whose own `dev()` differs from `/Volumes`!).
- **Important macOS Mount-Point Detail**:
  - When a pane is open at `/Volumes`, the pane itself is on the root volume (`dev_id = root_dev`), while a directory row `/Volumes/USBDrive` has `dev_id = usb_dev`!
  - Because `read_directory_entries` already calls `entry.metadata()` (via `fs::symlink_metadata` / `fs::metadata`) for every entry off the UI thread, capturing `dev_id: Option<u64>` directly on `DirEntry` (or `metadata.dev()`) costs **zero extra syscalls** and handles `/Volumes/<Drive>` accurately!
- **Rationale**: Guarantees accurate macOS cross-volume detection even when dropping onto mounted volume rows inside `/Volumes`, with zero UI-thread filesystem I/O during hover or modifier changes.
- **Alternatives considered**:
  - Calling `std::fs::metadata` inside `on_payload_hover` / `drop_feedback`: violates the non-blocking UI thread discipline (especially slow on network/SMB mounts under `/Volumes`).
  - Only storing pane-level `dev_id`: fails to detect cross-volume drops onto mount point directory rows under `/Volumes`.

### 4. Drop Target Nesting & Virtualized Row Revision Synchronization
- **Choice**:
  - Attach pane-level drop handlers (`accepts_payload`, `on_payload_hover`, `on_payload_drop_as`) to each pane's listing container (`pane_content` / `virtual_entry_list` when `load_state == PaneLoadState::Ready` and not showing Quick Look).
  - Attach row-level drop handlers ONLY to `EntryKind::Directory` rows and `EntryKind::Parent` (`..`) rows (NOT to `EntryKind::File` or `EntryKind::AppBundle` rows).
  - Rune's drop hit-testing automatically routes to the innermost accepting target:
    - Hovering a valid `Directory` or `Parent` row sends `Leave` to the pane target and `Enter` to the row target, ensuring only the row highlights.
    - Hovering a `File` or `.app` row in the opposite pane has no row-level drop handler, so Rune routes directly to the enclosing opposite pane target (`cwd`).
    - Hovering an invalid `Directory` row (e.g., dragging `sub/` onto `sub/` itself in the source pane, or onto a descendant) fails `accepts_payload`; in the source pane the enclosing pane target also rejects same-dir drops, so no target highlights.
  - Because `virtual_entry_list` caches row subtrees keyed by `pane.revision` (`.virtual_rows_version(version)`), bump the affected pane's `revision` whenever:
    - `on_payload_drag_start` / `on_payload_drag_end` changes the dimmed source row set, or
    - `on_payload_hover` enters/leaves a `DirectoryRow` or `ParentRow` target.
- **Rationale**: Prevents stale row visuals in virtualized lists while keeping idle frame cost zero.

### 5. Guarding Against Concurrent Workflows & Stale State
- **Choice**:
  - `on_drag_payload` returns `None` if `active_op.is_some()`, `pending_conflict.is_some()`, `rename.is_some()`, `new_folder.is_some()`, `path_jump.is_some()`, or `bookmarks_popover.is_some()`, or if the row is `EntryKind::Parent`.
  - If a pane reloads via FSEvents while a drag is active and a hovered `DirectoryRow` unmounts, Rune fires `PayloadHoverPhase::Leave`, clearing `hovered_target` cleanly.
  - `on_payload_drag_end` unconditionally clears `active_drag` and bumps affected pane revisions so no stale dimming or drop highlight can ever persist across `Dropped`, `Cancelled`, `Escaped`, or `ReleasedOutside`.
  - On `on_payload_drag_start`, if the dragged row is NOT in the pane's active multi-selection, activate the source pane and call `select_index(index)` (also cancelling type-ahead and refreshing Quick Look if open). If it IS in the pane's multi-selection (`>= 2` items), activate the source pane while preserving the multi-selection.

### 6. Visual Design & Status Bar Feedback
- **Choice**:
  - Add minimal theme tokens in `src/theme.rs` (e.g., `drag_copy_badge_bg` green `#1E8E4E` and subtle drop-target tint derived from `active_accent`) matching zeropane's dark palette.
  - Source row dimming: render dragged source rows at `opacity(0.45)`.
  - Floating drag preview (`El::drag_preview`): compact dark card with subtle border, entry icon, primary entry name (truncated cleanly), circular count pill when `items.len() > 1`, and a green `+` / `Copy` pill whenever the resolved operation is `TransferKind::Copy`.
  - Drop highlight:
    - Hovered `DirectoryRow` / `ParentRow`: `1.5px` `active_accent` border + soft `active_accent.alpha(0.18)` fill.
    - Hovered `Pane`: `1.5px` `active_accent` inset border on the pane listing area (only when `hovered_target == Some(DropTarget::Pane(side))`).
  - Status bar during active drag:
    - Left summary: when hovering a valid target, e.g. `Move 3 items → ~/Projects/sub` or `Copy "notes.md" → ~/Desktop`; when not hovering a valid target, e.g. `Dragging 3 items…`.
    - Right hints: `[⌥] Copy   [⌘] Move   [Esc] Cancel`.

## Risks / Trade-offs

- **Risk: Virtualized row cache misses drag dimming or drop highlight updates** → **Mitigation**: Centralize drag state transitions in `AppState` methods (`begin_file_drag`, `update_drag_hover`, `end_file_drag`) that always call `pane_mut(side).bump_revision()` for affected pane(s), and cover both dimming and highlight rendering in headless UI tests.
- **Risk: Stale `active_mods` if window loses focus mid-drag** → **Mitigation**: Rune cancels active drags on focus loss (`PayloadDragOutcome::Cancelled`) and emits cleared `Modifiers` via `App::on_modifiers`; also treat `on_payload_drag_end` as clearing all drag state and verify `tx.mods()` on drop as the authoritative final modifier state.
- **Risk: Dropping onto a directory row inside the opposite pane when that row happens to be a symlink to a dragged ancestor** → **Mitigation**: Keep `is_valid_drop_destination` fast and purely lexical on the UI thread (for zero UI I/O), while `ops::execute_transfer` already enforces canonicalized self/descendant containment checks off the UI thread before mutating any files.
- **Risk: Duplicate `dev_id` assumptions for synthetic test scenes** → **Mitigation**: Allow `DirEntry` / `PaneState` to set optional `dev_id: Option<u64>` directly in unit tests so both same-volume and cross-volume Finder resolution can be tested deterministically without mounting real external volumes.
