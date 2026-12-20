# Spec Delta

## ADDED Requirements

### Requirement: In-app mouse drag-and-drop initiation and multi-selection semantics
Users SHALL be able to initiate an in-app drag from any real filesystem entry (file, directory, or macOS `.app` bundle) in either pane, dragging either that single entry or the pane's active multi-selection in display order following macOS Finder selection rules, while keeping clicks, double-clicks, modifier clicks, and busy-state guards intact.

#### Scenario: Dragging an unselected entry drags that single item
- **WHEN** the user presses and drags past the drag threshold on a real file, directory, or `.app` bundle row that is not part of a multi-selection
- **THEN** an in-app drag session starts carrying only that entry, activates that pane, selects that row, and does not trigger a click or double-click activation

#### Scenario: Dragging a row inside a multi-selection drags all selected items in display order
- **WHEN** 2 or more real entries are multi-selected in a pane (via `⌘+Click`, `⇧+Click`, `⇧↑`/`⇧↓`, or `⌘A`) and the user presses and drags past the drag threshold on one of those selected rows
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
- **WHEN** a file transfer is running, an inline conflict banner is open, the Bookmarks popover is open, or inline rename / new-folder / path editing is active and the user drags a row
- **THEN** no drag session starts and the active workflow is not disrupted

#### Scenario: Releasing before the drag threshold preserves normal click interactions
- **WHEN** the user presses and releases a row within the drag threshold (plain click, double-click, `⌘+Click`, or `⇧+Click`)
- **THEN** no drag session starts and the normal row selection, double-click open, or modifier multi-selection behavior executes unchanged

### Requirement: Finder-compliant drag-and-drop move and copy resolution
In-app mouse drag-and-drop SHALL determine whether a transfer is a Move or Copy according to macOS Finder volume and modifier rules, updating the resolved operation live as modifier keys change during the drag without performing blocking filesystem I/O on the UI thread.

#### Scenario: Same-volume drop without modifiers performs Move
- **WHEN** the user drags one or more entries to a valid destination directory on the same filesystem volume without holding `⌥ Option` or `⌘ Command`
- **THEN** the drag resolves to Move and transfers the entries by moving them to the destination directory

#### Scenario: Cross-volume drop without modifiers performs Copy
- **WHEN** the user drags one or more entries to a valid destination directory on a different filesystem volume without holding `⌥ Option` or `⌘ Command`
- **THEN** the drag resolves to Copy and transfers the entries by copying them while keeping the originals intact

#### Scenario: Holding Option forces Copy on any volume
- **WHEN** the user holds `⌥ Option` while hovering or dropping onto a valid destination directory (including on the same volume)
- **THEN** the drag resolves to Copy, live drag feedback switches to Copy immediately, and dropping copies the entries without removing the sources

#### Scenario: Holding Command forces Move across volumes
- **WHEN** the user holds `⌘ Command` (without `⌥ Option`) while hovering or dropping onto a valid destination directory on a different volume
- **THEN** the drag resolves to Move, live drag feedback switches to Move immediately, and dropping moves the entries to the destination directory

#### Scenario: Holding both Option and Command resolves safely to Copy
- **WHEN** the user holds both `⌥ Option` and `⌘ Command` during an in-app drag
- **THEN** the drag resolves safely to Copy rather than Move

### Requirement: In-app drag-and-drop target acceptance and safety guards
In-app drag-and-drop SHALL accept drops onto the opposite pane's listing area, any valid regular directory row in either pane, and the synthetic `..` parent row in either pane, while safely rejecting invalid or self-referential targets.

#### Scenario: Dropping onto the opposite pane background or non-folder row targets the opposite directory
- **WHEN** the user drops dragged entries onto empty space, a regular file row, or a `.app` bundle row in the opposite pane (when that pane is ready and displaying a directory)
- **THEN** the destination directory is the opposite pane's current directory

#### Scenario: Dropping onto a regular directory row in either pane targets that subdirectory
- **WHEN** the user drops dragged entries onto a regular directory row (`EntryKind::Directory`) in either the source pane or the opposite pane
- **THEN** the destination directory is that hovered subdirectory

#### Scenario: Dropping onto the synthetic parent row targets the parent directory
- **WHEN** the user drops dragged entries onto the synthetic `..` parent row in either pane
- **THEN** the destination directory is that pane's parent directory

#### Scenario: macOS application bundles are not treated as drop-target folders
- **WHEN** the user drags entries over a `.app` bundle row in the opposite pane (or in the source pane)
- **THEN** the `.app` row itself does not highlight as a folder drop target; in the opposite pane the drop falls through to the opposite pane's current directory, and in the source pane no drop is accepted

#### Scenario: Dropping a directory onto itself or its descendant is refused
- **WHEN** the dragged set contains a directory and the pointer hovers over or releases on that same directory row or a destination directory inside it
- **THEN** the target is rejected (no drop highlight is shown) and releasing performs no filesystem mutation

#### Scenario: Dropping onto the same pane background is refused for both Move and Copy
- **WHEN** the user drags entries over the source pane's empty background or non-folder rows (whose destination directory equals the source directory), with or without `⌥ Option`
- **THEN** the drop target is rejected (no pane highlight is shown) and releasing performs no filesystem mutation

#### Scenario: Quick Look preview pane does not accept drops
- **WHEN** Quick Look preview is open in the opposite pane and the user drags entries from the browsing pane over the preview pane
- **THEN** the preview pane rejects the drop and shows no drop highlight, while valid directory rows and `..` in the browsing pane remain valid drop targets

### Requirement: Live drag visual feedback, cancellation, and conflict-aware execution
During an in-app drag, the application SHALL display clear source, pointer-preview, single-target drop highlight, and status bar feedback, support clean cancellation, and execute completed single and multi-item drops off the UI thread with full conflict resolution and pane synchronization.

#### Scenario: Active drag shows dimmed sources, floating preview pill, and live operation badge
- **WHEN** an in-app drag is active for a single item or multiple items
- **THEN** the dragged source row(s) render dimmed in the source pane, a non-hit-tested floating preview pill follows the pointer showing the single entry name (or item count badge and primary entry name for multi-item drags), and the preview updates immediately to display a Copy (`+`) badge whenever the resolved operation is Copy

#### Scenario: Only one drop target highlights at a time and status bar reflects target and action
- **WHEN** an active drag hovers over a valid directory row or `..` row inside a pane (versus hovering over the opposite pane's background or a file row)
- **THEN** only that hovered row highlights as the drop target (without simultaneously highlighting the enclosing pane border), whereas hovering over the opposite pane's background or a file row highlights the pane drop target, and the status bar displays the resolved action (`Move` or `Copy`), item count, destination path, and cancel/modifier hint

#### Scenario: Pressing Escape or releasing over a non-accepting area cancels cleanly
- **WHEN** an in-app drag is active and the user presses `Escape` or releases the mouse button outside any valid drop target
- **THEN** the drag ends cleanly, all dimming, preview, highlight, and drag status feedback clear immediately, and no files are modified

#### Scenario: Completed single or multi-item drop executes off-thread with conflict resolution and refresh
- **WHEN** the user drops one or more entries onto a valid destination directory
- **THEN** the transfer runs off the UI thread using the existing single/batch transfer queue, surfaces the inline conflict banner (Keep Both, Overwrite, Skip, Apply to All, Cancel) on destination name collisions, refreshes affected panes and any open Quick Look preview upon completion, clears source multi-selection when the transfer finishes, and reports a consolidated status summary
