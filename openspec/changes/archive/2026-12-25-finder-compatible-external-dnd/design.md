# Design

## Context

See `proposal.md` for motivation and scope, and `specs/file-operations/spec.md` for observable requirements.

`zeropane` currently runs on Rune `fe9b5cfd5409a32d66958d3ecad4645197ae2c75` (`v0.3.6`), where:
- **Drag-out (`zeropane → Finder`)** is implemented in `crates/rune-transfer/src/drag_out/macos/session.rs`. Its `mask()` already maps `DragOperation::{Copy, Move, Link}` to `NSDragOperation::{Copy, Move, Link}`, and `ignoreModifierKeysForDraggingSession:` returns `false` whenever more than one operation is offered. In `src/app.rs` (`build_row_drag_out_item`), zeropane previously left `DragItem` Copy-only solely to preserve symmetry with Copy-only drop-in.
- **Drop-in (`Finder → zeropane`)** is implemented in `crates/rune-host/src/platform/macos/drop.rs`. Rune's cross-platform runtime (`crates/rune-runtime/src/runtime/input/drop/hover.rs`) and `El`/`Tx` APIs (`El::drop_feedback`, `El::on_drop_move`, `Tx::drag_mods`, `Tx::drag_operations`, `Tx::drop_operation`) already support live modifier- and feedback-driven Move/Copy/Link negotiation, and `crates/rune-host/src/window/chrome/platform_sync.rs:37` already invokes `macos::drop::set_feedback(&l.window, rt.drop_feedback())` on every synchronized frame. Furthermore, `RuneView` in `crates/rune-window/src/macos/view.rs` implements `draggingUpdated:` without disabling AppKit's default periodic updates during an active drag.
- However, `crates/rune-host/src/platform/macos/drop.rs` currently ignores `DropFeedback` for file drags, always returns `NSDragOperation::Copy` (or `Generic`), and emits `FileStep::Enter` / `Move` / `Drop` without live `Mods` or source `DragOperations`.

## Goals / Non-Goals

**Goals:**
- Achieve bidirectional Finder-equivalent external drag-and-drop semantics (same-volume Move, cross-volume Copy, live `⌥` Copy / `⌘` Move / `⌥⌘` Link, matching native macOS cursor badges).
- Keep Rune modifications strictly minimal, self-contained in `crates/rune-host/src/platform/macos/drop.rs` (plus unit tests), and ready to open as an upstream PR to `anomalyco/rune`.
- Keep CI and release builds (`macos-15` GitHub Actions runners) reproducible with zero extra secrets via a public GitHub fork pinned to an immutable 40-char commit SHA.
- Maintain `#![forbid(unsafe_code)]`, zero new Cargo crates, zero UI-thread disk I/O during drag hover, and zero idle CPU/GPU redraws.

**Non-Goals:**
- Adding `NSDragOperation::Delete` / Dock Trash drag-out support in Rune's `drag_out/macos/session.rs` (separate concern; not needed for Finder Move/Copy/Link parity).
- Enabling `DragItem::within_app()` for handed-off drags.
- Executing Move on macOS-staged file promises or bare image drops (`NSFilePromiseReceiver` / pasteboard image data).
- Adding Windows or Linux drag-and-drop logic.

## Decisions

### 1. Public Fork of `anomalyco/rune` Pinned by Immutable Commit SHA
- **Decision**: Fork `anomalyco/rune` at `fe9b5cfd5409a32d66958d3ecad4645197ae2c75` into a public GitHub repository (`https://github.com/simosako/rune`), commit a clean single-purpose patch on a dedicated branch (`feat/macos-drop-feedback`), and point `rune`, `rune-highlights`, and `rune-kit-core` in `Cargo.toml` to that exact 40-char `rev`.
- **Rationale**: GitHub Actions (`ci.yml`, `release.yml`) build cleanly from scratch with `--locked`; local `[patch]` paths cannot run in CI. Keeping the fork branched directly from `fe9b5cfd` (our verified `v0.3.6` baseline) avoids pulling unrelated upstream churn and makes reverting to `anomalyco/rune` trivial once upstreamed.
- **Alternatives considered**:
  - *Waiting for upstream PR before touching zeropane*: Blocks Finder Move parity indefinitely.
  - *Enabling drag-out Move first while keeping drop-in Copy-only*: Leaves jarring directional asymmetry (`zeropane → Finder` moves, `Finder → zeropane` copies).

### 2. macOS `DropFeedback`, Live `Mods`, and `DragOperations` Wiring in Rune (`crates/rune-host/src/platform/macos/drop.rs`)
- **Decision**: Extend `crates/rune-host/src/platform/macos/drop.rs` with four cohesive changes:
  1. **Source mask & live modifiers**:
     - Map AppKit `draggingSourceOperationMask` bits (`COPY = 1`, `LINK = 2`, `GENERIC = 4`, `MOVE = 16`) to `DragOperations`: `COPY → Copy`, `MOVE | GENERIC → Move`, `LINK → Link`. Including `GENERIC` in `Move` matches AppKit/Finder behavior where holding `⌘` strips `COPY`/`LINK` and presents `GENERIC` (and/or `MOVE`).
     - Read live modifier keys inside `update()` and `perform_drop()` via `[NSEvent modifierFlags]` (`Shift`, `Control`, `Option` → `alt`, `Command` → `cmd`).
     - Detect ephemeral drags (`items` containing `Item::Promise(_)` or `Item::Image(..)`) and clamp their `allowed` operations to `DragOperations::COPY` (when `mask` allows `COPY` or `GENERIC`).
  2. **Rich `FileStep` emission & coalescing**:
     - Emit `FileStep::EnterWith { paths, at, mods, allowed, operation: None }` on drag enter and `FileStep::MoveWith { at, mods, allowed, operation: None }` on drag updates.
     - Coalesce consecutive `MoveWith` entries in `push_into` (matching `win32/drop_target.rs`) so only the latest pointer position, modifiers, and allowed mask are queued between frames.
  3. **Feedback storage and AppKit `NSDragOperation` mapping**:
     - Store `feedback: Option<DropFeedback>`, `has_ephemeral: bool`, and `last_resolved_op: Option<DragOperation>` in `Dest` (cleared on enter/leave/drop).
     - Update `set_feedback(window, feedback)` to record `dest.feedback = feedback.cloned()` for file drags as well as `dest.text_accepted` for plain-text drags.
     - In `draggingEntered:` / `draggingUpdated:`, resolve the returned `NSDragOperation` from `(mask, dest.feedback, dest.has_ephemeral)`:
       - Before the first `set_feedback` arrives on initial enter: return `operation(mask)` (`COPY` / `GENERIC`) so AppKit keeps the drag active while the first frame runs `evaluate_target_feedback`.
       - Once `feedback` is present: map `Some(DragOperation::Move)` → `MOVE` (if in `mask`) else `GENERIC` (if in `mask`) else `0`; `Some(DragOperation::Copy)` → `COPY` (if in `mask`) else `0`; `Some(DragOperation::Link)` → `LINK` (if in `mask`) else `0`; `None` → `0` (`NSDragOperationNone`, refuses drop).
       - For ephemeral drags (`has_ephemeral == true`): never return `MOVE`; return `COPY`/`GENERIC` if accepted, `0` if refused.
     - In `prepareForDragOperation:`, return `false` when `dest.over` is false or the latest resolved operation is `0` (`NSDragOperationNone`), ensuring refused targets animate slide-back cleanly in AppKit.
  4. **Resolved operation delivery in `perform_drop()`**:
     - For real file drops, push `FileStep::DropWith { paths, at, mods, allowed, operation }` where `operation` is the `DragOperation` corresponding to the resolved `NSDragOperation` (consistent with the cursor badge displayed to the user).
     - For async promised files and background-staged image drops (`deliver_on_main` / `spawn_image_drop`), deliver `FileStep::DropWith` with `allowed: DragOperations::COPY` and `operation: Some(DragOperation::Copy)`.
- **Rationale**: Reuses Rune's existing `FileStep::*With` and `platform_sync::set_feedback` plumbing with zero changes to `rune-runtime` or `rune-window`. Because `RuneView` keeps AppKit periodic `draggingUpdated:` enabled during active drags, `set_feedback()` updates from the frame loop take effect on the macOS cursor within one frame even when the pointer is stationary and only `⌥`/`⌘` changes.
- **Alternatives considered**:
  - *Synchronous re-entrant runtime evaluation inside AppKit `draggingUpdated:`*: Rejected as fragile and risky against re-entrant `RefCell` borrows on winit/Rune's main event loop; the frame-synced `set_feedback` pattern already matches Win32 and Wayland in Rune.

### 3. Off-Thread External Source Volume Probing & Safe Copy Default
- **Decision**: Extend `ExternalDropState` with `drag_id: Option<FileDragId>`, `source_probe_path: Option<PathBuf>`, `source_dev_id: Option<u64>`, `source_ephemeral: bool`, `mods: Mods`, `allowed: DragOperations`, and `resolved_kind: TransferKind`.
  - **Lexical ephemeral detection (zero disk I/O)**: `is_ephemeral_external_drop(paths)` returns `true` if any path is relative (`!path.is_absolute()`, e.g., Rune's `File.png`/`Image.png` hover stand-ins) or resides inside Rune's temporary drop staging directory (`<temp_dir>/rune-drops`).
  - **One-shot async `dev_id` probe**: When an external drag enters or first hovers with non-ephemeral real file paths and `source_probe_path` has not been probed yet for the current `drag_id`, spawn a lightweight background thread (via `std::thread::spawn` + `self.app_handle.update(...)`) that calls `fs::device_id` on the source path (or its parent directory) and writes `source_dev_id` back if the same `drag_id` is still active, recomputing `resolved_kind` and triggering a redraw so `El::drop_feedback` immediately updates the macOS cursor.
  - **Pure resolution function**: Add `resolve_external_drag_transfer_kind(source_dev_id, dst_dev_id, mods, allowed, is_ephemeral) -> Option<TransferKind>`:
    - `is_ephemeral` → `allowed.contains(Copy)` ? `Some(Copy)` : `None`.
    - `mods.alt` → `allowed.contains(Copy)` ? `Some(Copy)` : `None` (takes precedence over `⌘` for safety, matching `resolve_drag_transfer_kind`).
    - `mods.cmd` → `allowed.contains(Move)` ? `Some(Move)` : `allowed.contains(Copy)` ? `Some(Copy)` : `None`.
    - No modifiers:
      - `Some(src) == Some(dst)` and `allowed.contains(Move)` → `Some(Move)`.
      - Otherwise (different volumes, `source_dev_id` still pending/unavailable, or source disallows Move) → `allowed.contains(Copy)` ? `Some(Copy)` : `None`.
- **Rationale**: Guarantees zero blocking `stat()` calls on the UI thread even when dragging from an unresponsive SMB/NFS share, while resolving local APFS same-volume drags to Move within <1ms (before the user releases the mouse).
- **Alternatives considered**:
  - *Synchronous `stat()` on UI thread during `drop_feedback`*: Rejected because it violates `AGENTS.md` ("Never block the UI thread with filesystem I/O") and can stall the UI on network mounts.
  - *Lexical `/Volumes/` prefix heuristic*: Rejected because macOS firmlinks, symlinks, disk images, and APFS data/external volumes make lexical volume comparison unreliable.

### 4. Destination Validation, WYSIWYG Drop Execution, and UI Wiring
- **Decision**:
  - Update external destination validation to `is_valid_external_drop_destination(sources, dst_dir, kind)`:
    - Always reject empty slices, self-drops (`dst_dir == src`), and descendant drops (`dst_dir.starts_with(src)`).
    - When `kind == TransferKind::Move`: also reject `src.parent() == Some(dst_dir)` (matching Finder's same-folder Move refusal).
    - When `kind == TransferKind::Copy`: allow `src.parent() == Some(dst_dir)` (routing through the existing non-overwrite conflict banner with `Keep Both` / `Cancel`).
  - Wire `.drop_feedback(...)`, `.on_drop_move(...)`, `.on_drop_hover(...)`, and `.on_drop_files(...)` on pane containers (`DropTarget::Pane(side)`) and folder/`..` rows (`DropTarget::DirectoryRow`, `DropTarget::ParentRow`) in `src/ui.rs`:
    - `El::drop_feedback` evaluates guards (`can_accept_external_drop()`, target pane `Ready` and not Quick Look), computes `kind` via `resolve_external_drag_transfer_kind`, validates `is_valid_external_drop_destination(info.paths, dst_dir, kind)`, and returns `DropFeedback::from(DragOperation::Move)` or `DropFeedback::from(DragOperation::Copy)` or `DropFeedback::none()`.
    - `El::on_drop_hover` and `El::on_drop_move` update `ExternalDropState` (`hovered_target`, `resolved_kind`, `mods`, `allowed`, `item_count`), initiate the one-shot async `source_dev_id` probe if needed, and only bump virtual list revisions when the hovered target changes (status bar reflects `resolved_kind` via normal frame re-render when `mods` or `source_dev_id` changes).
    - `El::on_drop_files` honors `tx.drop_operation()` (when present and consistent with non-ephemeral safety) so the executed `TransferKind` (`Move` or `Copy`) always matches the cursor badge displayed at release time, falling back to `resolve_external_drag_transfer_kind` if `tx.drop_operation()` is `None` (e.g., headless tests using legacy `drop_files`).
  - Status bar: Show `Move <N> item(s) → <dst>` or `Copy <N> item(s) → <dst>`, with hints `"[⌥] Copy  [⌘] Move  [Esc] Cancel"` for real-file external drags and `"[Esc] Cancel"` for ephemeral Copy-only drops.
- **Rationale**: Keeps visual cursor feedback, target highlight, status bar text, and actual disk mutation 100% consistent at every instant.

### 5. External Drag-Out (`zeropane → Finder`) Enables Move and Link
- **Decision**: In `AppState::build_row_drag_out_item` (`src/app.rs`), call `.allow_move().allow(DragOperation::Link)` on `DragItem` while keeping `.within_app()` disabled (`false`).
- **Rationale**: Rune's `drag_out/macos/session.rs` already maps `Copy | Move | Link` to `NSDragOperation::{Copy, Move, Link}` and sets `ignoreModifierKeysForDraggingSession:` to `false`. Finder then natively defaults same-volume drags to Move, cross-volume to Copy, `⌥` to Copy, `⌘` to Move, and `⌥⌘` to Alias/Link. `AppState::end_external_drag_out` already handles `DragOutcome::Moved` by refreshing panes and closing Quick Look without unlinking source files itself.

## Risks / Trade-offs

- **[Finder behavior when zeropane cancels an external Move conflict banner]** → On macOS `public.file-url` drops, Finder delegates the actual move to the receiving app and refreshes from disk rather than unlinking the file itself; nevertheless, we MUST verify live on macOS with Finder (same-volume Move, conflict Cancel, cross-volume Copy, `⌥`/`⌘` overrides) before merging.
- **[1-frame cursor transition on initial drag enter or async `dev_id` probe]** → Initial `draggingEntered:` falls back to `Copy` for ~1 frame (<16ms) until `set_feedback()` and the background `stat` complete, then switches cleanly to `Move` (no `+` badge). This is imperceptible on local disks and prevents false-Move flashes on cross-volume or network mounts.
- **[Maintaining a public fork of `anomalyco/rune`]** → Mitigation: Keep the patch strictly minimal on a single branch atop `fe9b5cfd`, open an upstream PR to `anomalyco/rune`, and document the fork commit and upstream PR link in `Cargo.toml` / `AGENTS.md` so switching back is trivial once merged.
- **[Refused same-folder Move vs `accepts_drag` interaction in Rune]** → Note: In Rune's `hover_files`, `accepts_drag` only receives `&[PathBuf]` (without `Mods`), so same-parent filtering for Move vs Copy MUST happen inside `El::drop_feedback` (returning `DropFeedback::none()`) AND hover highlight logic (`hovered_target` cleared when `resolve_external_drag_transfer_kind` + `is_valid_external_drop_destination` refuses the target), while `accepts_drag` checks only operation-independent lexical guards (`!empty`, `!self`, `!descendant`) and modal/pane readiness. This guarantees holding `⌥` over a same-folder pane immediately activates both highlight and `+` cursor!

## Migration Plan

1. Create/update the public `simosako/rune` fork branched from `fe9b5cfd5409a32d66958d3ecad4645197ae2c75`, implement and test the `crates/rune-host/src/platform/macos/drop.rs` patch, and push the immutable commit SHA.
2. Update `Cargo.toml` / `Cargo.lock` to pin `rune`, `rune-highlights`, and `rune-kit-core` to the fork commit SHA.
3. Implement zeropane changes in `src/app.rs`, `src/ui.rs`, and `src/main.rs`, add unit & headless tests, and run live macOS Finder ↔ zeropane verification.
4. Submit an upstream PR with the Rune patch to `anomalyco/rune`. Once merged upstream, switch `Cargo.toml` back to `https://github.com/anomalyco/rune` with zero zeropane code changes required.
