# Proposal

## Why

Although `zeropane` supports fast keyboard-first file management, everyday mouse workflows—such as right-clicking a file to rename, preview, copy, move, or trash it, right-clicking a multi-selected group to run a batch action, or right-clicking empty pane space to create a folder, paste files, or change sort order—currently require memorizing keyboard shortcuts. Adding native macOS `NSMenu` context menus immediately after multi-selection (Change 10) gives mouse users full parity across single-item, multi-selection, and pane-level workflows without duplicating logic or adding new crate dependencies.

## What Changes

- **Native macOS right-click & Control-click context menus**: Wire Rune's `El::on_secondary_press` and `Tx::popup_menu` (`NSMenu` on macOS) onto virtualized entry rows and pane background areas, supporting right-click, macOS `⌃+Click`, and keyboard context menu triggers with zero background polling and zero idle redraws.
- **Finder-familiar right-click selection preservation**:
  - Right-clicking an unselected row activates its pane, replaces any prior multi-selection with that row, and opens the single-entry context menu.
  - Right-clicking a row that is already part of an active multi-selection (2+ items) activates its pane while preserving the full multi-selection set and opens a batch context menu.
  - Right-clicking the synthetic `..` parent row offers only safe navigation and pane actions (`Open Parent Folder`, `New Folder…`, `Refresh`), never rename, copy, move, or Trash.
- **Single-entry and multi-selection context menus**:
  - Single real entry: `Open`, `Quick Look` / `Close Quick Look`, `Rename`, `Copy to Opposite Pane`, `Move to Opposite Pane`, `Copy`, and destructive `Move to Trash`.
  - Multi-selection (`N` items): `Copy N Items to Opposite Pane`, `Move N Items to Opposite Pane`, `Copy N Items`, destructive `Move N Items to Trash`, and `Clear Selection`.
- **Pane empty-area context menu**: Right-clicking empty space inside either pane activates that pane, checks the macOS clipboard on demand (no background polling), and opens a pane menu offering `New Folder…`, dynamically enabled `Paste` / `Move Items Here` (with item count when clipboard files are present), `Refresh`, checkable `Show Hidden Files`, and a native `Sort By` submenu (`Name`, `Size`, `Date Modified`, plus `Ascending` / `Descending`).
- **Safe guards & inline-edit preservation**: Disable mutating actions cleanly while a background operation or conflict banner is active, cancel unrelated inline editors on right-click, and preserve Rune's native text-editing context menu while inline rename is active on a row.

## Capabilities

### New Capabilities

### Modified Capabilities
- `directory-browsing`: Add Finder-familiar right-click / `⌃+Click` selection semantics (activating the clicked pane, preserving multi-selection when right-clicking a selected item, replacing selection on unselected items, and safely handling `..`) and a native pane empty-area context menu for New Folder, Refresh, Hidden Files, and Sort By.
- `file-operations`: Expose single-entry and multi-selection file actions (`Open`, `Quick Look`, `Rename`, `Copy to Opposite Pane`, `Move to Opposite Pane`, `Copy`, `Paste`, `Move Items Here`, and destructive `Move to Trash`) through native macOS context menus with busy/conflict guards and on-demand clipboard inspection.

## Impact

- **Code**:
  - `src/app.rs`: Add `open_row_context_menu`, `open_pane_context_menu`, `build_entry_context_menu`, `build_batch_context_menu`, `build_parent_context_menu`, `build_pane_context_menu`, `handle_context_menu_action`, and `set_sort_direction` helpers, plus Rune `Runtime` tests covering right-click selection, single/batch/parent/empty-area menus, and clipboard-aware paste enablement.
  - `src/ui.rs`: Attach `.on_secondary_press(...)` to `entry_row` (omitted when `is_renaming` so text input keeps its native menu) and to `virtual_entry_list` (pane empty background), plus `Runtime` hit-testing tests verifying row vs. background dispatch.
  - `README.md`: Document right-click / `⌃+Click` context menu support alongside existing mouse and keyboard workflows.
- **Dependencies**: Zero new crate dependencies (uses Rune's built-in `El::on_secondary_press`, `PointerPress`, `PopupMenu`, `PopupItem`, `Tx::popup_menu`, and `Shortcut`).
- **Performance & Memory**: Context menus are constructed strictly on demand upon right-click and dropped immediately after dismissal; zero background clipboard polling and zero idle redraws.
