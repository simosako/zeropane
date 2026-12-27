# Spec Delta

## MODIFIED Requirements

### Requirement: Context menu execution of single and batch file operations
Native macOS context menus on entry rows and pane backgrounds SHALL invoke existing off-thread single-item, batch, archive, clipboard, and folder-creation workflows cleanly across local and remote SSH panes (using `Delete Permanently` and omitting local-only actions on remote panes) while disabling mutating actions during busy operations, active conflicts, or active permanent-delete confirmations.

#### Scenario: Single-entry context menu runs Open, Quick Look, Rename, Copy, Move, and Trash
- **WHEN** the user right-clicks a single real local entry (file, directory, or `.app` bundle) and picks `Open`, `Quick Look` / `Close Quick Look`, `Rename`, `Copy to Opposite Pane`, `Move to Opposite Pane`, `Copy`, or `Move to Trash`
- **THEN** the corresponding workspace or off-thread file operation executes with the same validation, conflict handling, Quick Look synchronization, and status feedback as its keyboard shortcut

#### Scenario: Single-entry context menu offers Compress for non-zip entries and Extract for .zip files
- **WHEN** the user right-clicks a single real local entry (file, directory, or `.app` bundle)
- **THEN** the context menu offers `Extract` when the entry is a `.zip` file (or `Compress "<name>"` for non-`.zip` entries) and runs the corresponding off-thread archive operation when selected

#### Scenario: Multi-selection context menu runs batch Copy, Move, Clipboard Copy, Trash, and Clear Selection
- **WHEN** 2 or more local entries are multi-selected and the user right-clicks one of the selected rows and picks `Copy N Items to Opposite Pane`, `Move N Items to Opposite Pane`, `Copy N Items`, `Move N Items to Trash`, or `Clear Selection`
- **THEN** the chosen batch operation acts on all selected non-parent entries in display order off the UI thread (or clears the multi-selection cleanly) with consolidated status feedback

#### Scenario: Multi-selection context menu offers Compress N Items
- **WHEN** 2 or more local entries are multi-selected and the user right-clicks one of the selected rows and picks `Compress N Items`
- **THEN** all selected non-parent entries are compressed together into a single `Archive.zip` (or next unique sibling name) in the active pane off the UI thread

#### Scenario: Remote row and multi-selection context menus expose remote mutations and Delete Permanently
- **WHEN** the user right-clicks a single real entry or a multi-selection of 2 or more entries in a remote SSH pane
- **THEN** the menu offers remote `Rename` (single row), `Copy to Opposite Pane`, `Move to Opposite Pane`, `Copy`, `Copy Path`, destructive `Delete Permanently` / `Delete N Items Permanently` (opening the inline permanent-delete confirmation banner), `Quick Look` / `Open` (as applicable), `Refresh`, `Disconnect`, and `Clear Selection` (for multi-selection), while omitting local-only `Compress`/`Extract`, `Reveal in Finder`, `Open in Terminal`, and `Calculate Size`

#### Scenario: Pane background context menu enables Paste and Move Items Here on demand
- **WHEN** the user right-clicks empty space in a readable local or remote pane while either the macOS clipboard contains file URLs or zeropane's in-memory remote clipboard holds copied remote entries (or while neither has files)
- **THEN** the menu inspects clipboard availability on demand without background polling, enabling `Paste` and `Move Items Here` with item counts when transferable files are present (and disabling them cleanly when none are present), and offering `New Folder…` on both local and remote panes

#### Scenario: Busy operations or active conflict banners disable mutating context menu items
- **WHEN** a background file operation is running, an inline conflict banner is open, or a remote permanent-delete confirmation banner is open and the user opens a row or pane context menu
- **THEN** mutating actions (`Rename`, `Copy to Opposite Pane`, `Move to Opposite Pane`, `Compress "<name>"`, `Compress N Items`, `Extract`, `Move to Trash`, `Delete Permanently`, `New Folder…`, `Paste`, `Move Items Here`) are disabled in the menu so overlapping mutations cannot start

### Requirement: In-app mouse drag-and-drop initiation and multi-selection semantics
Users SHALL be able to initiate an in-app drag from any real filesystem entry (local file, directory, `.app` bundle, or remote SSH entry) in either pane, dragging either that single entry or the pane's active multi-selection in display order following macOS Finder selection rules, while keeping clicks, double-clicks, modifier clicks, and busy-state guards intact.

#### Scenario: Dragging an unselected entry drags that single item
- **WHEN** the user presses and drags past the drag threshold on a real local or remote entry row that is not part of a multi-selection
- **THEN** an in-app drag session starts carrying only that entry, activates that pane, selects that row, and does not trigger a click or double-click activation

#### Scenario: Dragging a row inside a multi-selection drags all selected items in display order
- **WHEN** 2 or more real entries are multi-selected in a local or remote pane (via `⌘+Click`, `⇧+Click`, `⇧↑`/`⇧↓`, or `⌘A`) and the user presses and drags past the drag threshold on one of those selected rows
- **THEN** an in-app drag session starts carrying all selected non-parent entries from that pane in display order without collapsing the multi-selection on mouse-down

#### Scenario: Dragging an unselected row while other rows are multi-selected drags only the pressed row
- **WHEN** 2 or more entries are multi-selected in a pane and the user presses and drags past the drag threshold on a different, unselected real entry in that pane
- **THEN** the pane switches selection to the pressed row and starts an in-app drag session carrying only that single entry

#### Scenario: Dragging from the inactive pane starts directly without a prior focus click
- **WHEN** the user presses and drags past the drag threshold on a real entry in the inactive pane
- **THEN** that pane becomes active and an in-app drag session starts for that entry (or for that pane's existing multi-selection if the pressed row belongs to it)

#### Scenario: Synthetic parent row cannot be dragged
- **WHEN** the user presses and drags across the synthetic `..` parent row
- **THEN** no drag session starts and no transfer is initiated

#### Scenario: Dragging is suppressed during busy operations, conflicts, popovers, or inline editing
- **WHEN** a file transfer is running, an inline conflict banner or permanent-delete confirmation banner is open, the Bookmarks or Connect to Server popover is open, or inline rename / new-folder / path editing is active and the user drags a row
- **THEN** no drag session starts and the active workflow is not disrupted

#### Scenario: Releasing before the drag threshold preserves normal click interactions
- **WHEN** the user presses and releases a row within the drag threshold (plain click, double-click, `⌘+Click`, or `⇧+Click`)
- **THEN** no drag session starts and the normal row selection, double-click open, or modifier multi-selection behavior executes unchanged

### Requirement: Finder-compliant drag-and-drop move and copy resolution
In-app mouse drag-and-drop SHALL determine whether a transfer is a Move or Copy according to macOS Finder volume and modifier rules across both local volumes and remote SSH targets, updating the resolved operation live as modifier keys change during the drag without performing blocking filesystem or network I/O on the UI thread.

#### Scenario: Same-volume drop without modifiers performs Move
- **WHEN** the user drags one or more entries to a valid destination directory on the same local filesystem volume or on the exact same SSH host target without holding `⌥ Option` or `⌘ Command`
- **THEN** the drag resolves to Move and transfers the entries by moving them to the destination directory

#### Scenario: Cross-volume drop without modifiers performs Copy
- **WHEN** the user drags one or more entries to a valid destination directory on a different local filesystem volume, between a local pane and a remote SSH pane, or between two different SSH targets without holding `⌥ Option` or `⌘ Command`
- **THEN** the drag resolves to Copy and transfers the entries by copying them while keeping the originals intact

#### Scenario: Holding Option forces Copy on any volume
- **WHEN** the user holds `⌥ Option` while hovering or dropping onto a valid local or remote destination directory (including on the same volume or same SSH host)
- **THEN** the drag resolves to Copy, live drag feedback switches to Copy immediately, and dropping copies the entries without removing the sources

#### Scenario: Holding Command forces Move across volumes
- **WHEN** the user holds `⌘ Command` (without `⌥ Option`) while hovering or dropping onto a valid destination directory on a different volume or across SSH boundaries
- **THEN** the drag resolves to Move, live drag feedback switches to Move immediately, and dropping moves the entries to the destination directory

#### Scenario: Holding both Option and Command resolves safely to Copy
- **WHEN** the user holds both `⌥ Option` and `⌘ Command` during an in-app drag
- **THEN** the drag resolves safely to Copy rather than Move
