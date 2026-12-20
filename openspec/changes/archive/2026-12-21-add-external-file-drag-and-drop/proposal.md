# Proposal

## Why

While zeropane supports in-app mouse drag-and-drop between its own panes and folders, everyday macOS workflows constantly transfer files between zeropane and external apps such as Finder, Desktop, editors, mail/chat clients, and screenshot/image sources. Adding native external drag-in and drag-out completes zeropane's mouse transfer story using Rune's built-in AppKit drag/drop APIs with zero new dependencies and zero `unsafe` code.

## What Changes

- **External file drop-in (Finder and macOS apps → zeropane)**:
  - Accept single and multi-item file drops onto either pane's listing area (`cwd`), any real regular directory row (`EntryKind::Directory`), or the synthetic `..` parent row.
  - Accept standard file URL drops as well as Rune-staged macOS file promises and image drops (e.g., Screenshot thumbnails, Photos, browser images) through the same file path pipeline.
  - Always execute external drops as **Copy** transfers off the UI thread through the shared transfer queue so behavior matches the macOS `+` Copy cursor badge reported by Rune's AppKit drop destination and prevents unintended external moves.
  - Activate the destination pane when an external drop lands, route destination collisions through the existing inline conflict banner (`Keep Both`, `Overwrite`, `Skip`, `Apply to All`, `Cancel`, with self-overwrite disabled when copying into the source's own parent directory), and refresh affected panes and Quick Look previews on completion.
  - Reuse safety guards and single-target visual feedback: `.app` bundles fall through to the enclosing pane rather than acting as drop folders, self/descendant directory drops are rejected, Quick Look preview panes and error/unready panes reject drops, drops are suppressed while a transfer, conflict banner, popover, or inline editor is active, and the status bar shows live external drop summary and cancel hint during hover.
- **External drag-out handoff (zeropane → Finder and macOS apps)**:
  - Pair Rune's `El::drag_out`, `El::on_drag_start`, and `El::on_drag_end` with the existing `El::on_drag_payload` on real entry rows so dragging stays in-app inside the zeropane window and automatically hands off to a native macOS `NSDraggingSession` (`PayloadDragOutcome::HandedOff`) when the pointer leaves the window.
  - Build `DragItem` with all dragged paths (single item or active multi-selection in display order) offering **Copy** only (without `.allow_move()`), keeping external drag-and-drop symmetric and non-destructive in both directions (`Finder ↔ zeropane` always copies with the macOS `+` badge, matching external drop-in).
  - Keep `DragItem::within_app` disabled so once a drag hands off to macOS it will not re-drop back into zeropane (releasing over zeropane cancels/slides back cleanly).
  - Preserve source row dimming across the OS drag-out session, clear dimming on `on_drag_end`, clear source multi-selection and display concise status feedback on completed transfers, and defensively refresh affected panes and open Quick Look previews if an external target ever reports `DragOutcome::Moved` without deleting source files from zeropane.
- **Verification & documentation**:
  - Add unit tests, headless Rune external drop-in and drag-out handoff tests, a headless `--scene` fixture for visual inspection of external drop hover feedback, and update `README.md` with external drag-and-drop behavior.

## Capabilities

### New Capabilities

### Modified Capabilities
- `file-operations`: Add requirements for native macOS external file drop-in (copying external files, directories, `.app` bundles, and staged promise/image files into either pane, directory rows, or `..` with guards, hover feedback, pane activation, and conflict resolution) and seamless external drag-out handoff to Finder and other macOS apps (offering Copy-only for symmetric external transfers, no in-app re-drop after handoff, and post-drop cleanup/synchronization).

## Impact

- **Affected modules**:
  - `src/app.rs`: External drop-in state (`ExternalDropState`), external drag-out handoff state (`ExternalDragOutState`), lexical validation allowing same-parent external copies while rejecting self/descendant drops, Copy-only `DragItem` builder, drop-in hover/drop handlers, and drag-out start/end handlers with defensive pane and Quick Look refresh.
  - `src/ui.rs`: External drop target bindings (`on_drop_files`, `accepts_drag`, `on_drop_hover`) on pane listing areas, directory rows, and `..` rows; `drag_out` / `on_drag_start` / `on_drag_end` bindings on real entry rows; unified single-target drop highlight, dimming across handoff, and status bar summary/hints; headless Rune tests.
  - `src/main.rs`: Wire `App::on_file_drag` window-level cleanup hook and add a headless `--scene` fixture for external drop-in visual verification.
  - `README.md`: Document external Finder/app drag-in (Copy) and drag-out (Copy) behavior.
- **Dependencies & constraints**: Zero new Cargo dependencies, `#![forbid(unsafe_code)]` preserved, no UI-thread filesystem I/O during hover, and zero idle polling timers or redraws once settled.
