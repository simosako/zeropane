# Proposal

## Why

While zeropane supports fast keyboard-driven (`F5`/`F6`, `⌘C`/`⌘V`/`⌥⌘V`) and context-menu file transfers, everyday macOS Finder users also expect direct mouse drag-and-drop to move or copy one or more files between panes or into subfolders. Adding native in-app drag-and-drop completes mouse-driven file organization without blocking the UI thread or adding external dependencies.

## What Changes

- Add in-app mouse drag-and-drop for copying and moving single files, directories, `.app` bundles, and multi-selected batches within zeropane using Rune's typed `app_drag` system (`El::on_drag_payload`, `El::drag_preview`, `El::accepts_payload`, `El::on_payload_hover`, `El::on_payload_drop_as`).
- Apply Finder-familiar drag initiation semantics: dragging a row that is part of a pane's active multi-selection drags all selected non-parent entries in display order; dragging an unselected real entry drags only that entry and activates/selects it; dragging is disabled for the synthetic `..` parent row and while transfers, conflict prompts, popovers, or inline editors are active.
- Implement macOS Finder-compliant Move/Copy resolution: same-volume drops default to Move, cross-volume drops default to Copy, holding `⌥ Option` forces Copy (with `⌥` taking precedence over `⌘` for safety), and holding `⌘ Command` forces Move, updating live mid-drag via `App::on_modifiers` with zero UI-thread filesystem I/O.
- Support dropping onto the opposite pane's body (into its current directory), onto any real directory row (`EntryKind::Directory`) in either pane (excluding `.app` bundles, dragged sources themselves, and descendants), and onto the synthetic `..` parent row in either pane, while rejecting same-pane background drops (same directory) and Quick Look preview panes.
- Provide live drag visual feedback: dimmed source rows, a pointer-following floating preview pill showing single-item name or multi-item count plus a live Copy (`+`) / Move badge, single-target drop highlighting (folder/`..` row highlight or pane border highlight, never both at once), and contextual status bar drag feedback.
- Route completed drops through the existing off-thread `start_transfer_queue` pipeline so single/batch execution, inline destination conflict resolution (Keep Both, Overwrite, Skip, Apply to All, Cancel), pane refreshes, and Quick Look synchronization work identically to keyboard transfers.
- Structure the drag planner, target validation, and transfer dispatch as a shared layer so a follow-up change can add external macOS drag-in (`El::on_drop_files`) and drag-out (`El::drag_out` handoff) additively with zero rework.

## Capabilities

### New Capabilities

### Modified Capabilities
- `file-operations`: Add in-app mouse drag-and-drop single and multi-item copy and move operations with macOS Finder-compliant volume/modifier semantics, drop target acceptance rules, visual drag feedback, and off-thread conflict-aware execution.

## Impact

- **UI & Event Wiring**: `src/ui.rs` (row drag sources, custom drag preview overlay, folder/`..`/pane drop targets, drop highlights, status bar drag summary), `src/main.rs` (`App::on_modifiers` wiring and deterministic headless drag preview scene).
- **State & Planning**: `src/app.rs` (in-app drag state, live modifier tracking, shared drag target validation and transfer dispatch, drag-start selection rules), `src/pane.rs` & `src/fs.rs` (cached per-pane directory device ID `dev_id: Option<u64>` populated off-thread during directory reads for zero-I/O volume comparison).
- **Theme**: `src/theme.rs` (copy-badge green accent / drop-target highlight tokens if needed).
- **Dependencies & Safety**: Zero new crates; uses Rune's existing safe `app_drag` and `on_modifiers` APIs, preserving `unsafe_code = "forbid"` and zero idle polling.
- **Explicit Non-Goals (Out of Scope for This Change)**: External OS drag-in from Finder/Desktop, external OS drag-out to Finder/other apps (planned as a follow-up additive change), and rubber-band/marquee rectangle selection from empty pane space.
