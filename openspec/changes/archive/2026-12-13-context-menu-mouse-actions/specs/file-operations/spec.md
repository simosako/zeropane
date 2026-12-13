# Spec Delta: file-operations

## ADDED Requirements

### Requirement: Context menu execution of single and batch file operations
Native macOS context menus on entry rows and pane backgrounds SHALL invoke existing off-thread single-item, batch, clipboard, and folder-creation workflows cleanly while disabling mutating actions during busy operations or active conflicts.

#### Scenario: Single-entry context menu runs Open, Quick Look, Rename, Copy, Move, and Trash
- **WHEN** the user right-clicks a single real entry (file, directory, or `.app` bundle) and picks `Open`, `Quick Look` / `Close Quick Look`, `Rename`, `Copy to Opposite Pane`, `Move to Opposite Pane`, `Copy`, or `Move to Trash`
- **THEN** the corresponding workspace or off-thread file operation executes with the same validation, conflict handling, Quick Look synchronization, and status feedback as its keyboard shortcut

#### Scenario: Multi-selection context menu runs batch Copy, Move, Clipboard Copy, Trash, and Clear Selection
- **WHEN** 2 or more entries are multi-selected and the user right-clicks one of the selected rows and picks `Copy N Items to Opposite Pane`, `Move N Items to Opposite Pane`, `Copy N Items`, `Move N Items to Trash`, or `Clear Selection`
- **THEN** the chosen batch operation acts on all selected non-parent entries in display order off the UI thread (or clears the multi-selection cleanly) with consolidated status feedback

#### Scenario: Pane background context menu enables Paste and Move Items Here on demand
- **WHEN** the user right-clicks empty space in a readable pane while the macOS clipboard contains file URLs (or while the clipboard contains no file URLs)
- **THEN** the menu inspects the clipboard on demand without background polling, enabling `Paste` and `Move Items Here` with item counts when clipboard files are present (and disabling them cleanly when none are present)

#### Scenario: Busy operations or active conflict banners disable mutating context menu items
- **WHEN** a background file operation is running or an inline conflict banner is open and the user opens a row or pane context menu
- **THEN** mutating actions (`Rename`, `Copy to Opposite Pane`, `Move to Opposite Pane`, `Move to Trash`, `New Folder…`, `Paste`, `Move Items Here`) are disabled in the menu so overlapping mutations cannot start
