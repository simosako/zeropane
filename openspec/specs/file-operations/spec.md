# file-operations Specification

## Purpose

Defines cross-pane copy and move operations, macOS clipboard file transfer, safe macOS Trash deletion, inline destination conflict resolution, and non-blocking execution with pane refresh in zeropane.

## Requirements

### Requirement: Cross-pane copy and move operations
Users SHALL be able to copy (`F5`) or move (`F6`) the active pane's selected file, directory, or macOS `.app` bundle directly into the opposite pane's current directory without modifying the synthetic parent (`..`) row.

#### Scenario: Copy file to opposite pane with F5
- **WHEN** a file is selected in the active pane and the user presses `F5` with no naming conflict in the opposite pane's directory
- **THEN** the file is copied into the opposite pane's current directory off the UI thread, the source file remains intact, both panes refresh as needed, and the status bar confirms completion

#### Scenario: Copy directory or macOS application bundle recursively
- **WHEN** a directory or `.app` bundle is selected in the active pane and the user presses `F5`
- **THEN** the entire directory tree is copied into the opposite pane's current directory preserving file permissions and internal symlinks

#### Scenario: Move entry to opposite pane with F6
- **WHEN** a file, directory, or `.app` bundle is selected in the active pane and the user presses `F6` with a different destination directory and no naming conflict
- **THEN** the entry is moved into the opposite pane's current directory (using atomic rename on the same volume and falling back to recursive copy-then-remove across volumes), both panes refresh, and the status bar confirms completion

#### Scenario: Moving into the same directory is a safe no-op
- **WHEN** both panes display the same directory and the user presses `F6`
- **THEN** no filesystem mutation occurs and the status bar displays a concise notice indicating the item is already in that folder

#### Scenario: Invalid self-target or parent-row operations are refused safely
- **WHEN** the user presses `F5` or `F6` while `..` is selected, when no entry is selected, or when the destination directory is inside the selected directory itself
- **THEN** no files are altered or corrupted and the status bar displays a concise non-crashing notice when an invalid transfer was attempted

### Requirement: Safe macOS Trash deletion
Users SHALL be able to move the active pane's selected entry immediately to the macOS Trash via `F8` or `⌘⌫` without permanent unlinking or blocking the UI thread.

#### Scenario: Trash selected entry with F8 or Cmd+Backspace
- **WHEN** a file, directory, or `.app` bundle is selected in the active pane and the user presses `F8` or `⌘⌫`
- **THEN** the entry is moved immediately to the macOS Trash off the UI thread via native macOS file management, affected panes refresh with the cursor preserved near the deleted row's position, and the status bar confirms the item was moved to Trash

#### Scenario: Parent row cannot be trashed
- **WHEN** the synthetic `..` parent row is selected and the user presses `F8` or `⌘⌫`
- **THEN** no filesystem deletion occurs and the parent directory remains untouched

### Requirement: macOS clipboard file copy, paste, and move
Users SHALL be able to copy selected files to the macOS clipboard (`⌘C`)—or to zeropane's in-memory clipboard for remote SSH and virtual `.zip` entries—and paste-copy (`⌘V`) or paste-move (`⌥⌘V`) clipboard entries into a writable local or remote active pane's current directory, while refusing paste-move (`⌥⌘V`) for read-only `.zip` clipboard items.

#### Scenario: Copy selected entry to macOS clipboard with Cmd+C
- **WHEN** a file, directory, or `.app` bundle is selected in a local active pane and the user presses `⌘C`
- **THEN** the entry's file URL is written to the macOS clipboard so it can be pasted in zeropane or macOS Finder, any prior in-memory remote or `.zip` clipboard slot is cleared, and the status bar confirms the clipboard copy

#### Scenario: Copy selected virtual .zip entries with Cmd+C and paste-extract with Cmd+V
- **WHEN** one or more real entries are selected in a virtual `.zip` pane and the user presses `⌘C`, and then activates a readable local or remote SSH pane and presses `⌘V`
- **THEN** `⌘C` stores the selected archive entries in zeropane's in-memory clipboard (clearing stale local file URLs from the macOS clipboard by writing entry names as plain text), and `⌘V` selectively extracts those entries into the active destination pane off the UI thread with conflict resolution and refresh

#### Scenario: Option+Cmd+V refuses paste-move for virtual .zip clipboard entries
- **WHEN** zeropane's in-memory clipboard holds entries copied from a virtual `.zip` pane (and no newer local file URLs are on the macOS clipboard) and the user presses `⌥⌘V` in a local or remote pane
- **THEN** no extraction or archive mutation occurs and the status bar displays a concise notice explaining that `.zip` archives are read-only and suggesting `⌘V` to copy

#### Scenario: Paste-copy clipboard files with Cmd+V
- **WHEN** the macOS clipboard contains one or more file paths (or zeropane's in-memory clipboard holds remote SSH or `.zip` entries) and the user presses `⌘V` in a readable local or remote pane
- **THEN** those entries are copied (or extracted) into the active pane's current directory off the UI thread and affected panes refresh upon completion

#### Scenario: Paste-move clipboard files with Option+Cmd+V
- **WHEN** the macOS clipboard contains one or more local file paths (or zeropane's in-memory clipboard holds remote SSH entries) and the user presses `⌥⌘V` in a readable local or remote pane
- **THEN** those entries are moved into the active pane's current directory off the UI thread and affected panes refresh upon completion

#### Scenario: Pasting with no files on the clipboard
- **WHEN** the user presses `⌘V` or `⌥⌘V` while neither the macOS clipboard nor zeropane's in-memory clipboard holds file entries
- **THEN** no filesystem mutation occurs and the status bar reports that there are no files in the clipboard

### Requirement: Inline destination conflict resolution
When a copy or move target path already exists in the destination directory, the application SHALL display an inline confirmation banner offering Keep Both (auto-rename), Overwrite (when destination differs from source), and Cancel before mutating the destination.

#### Scenario: Conflict banner appears on existing destination name
- **WHEN** the user initiates a copy or move to a destination directory that already contains an entry with the same name
- **THEN** an inline confirmation banner appears identifying the conflicting name and destination without overwriting the existing entry

#### Scenario: Keep Both auto-renames non-destructively
- **WHEN** the conflict banner is visible and the user selects Keep Both (via `Return`, `K`, or clicking the button)
- **THEN** the operation proceeds using a unique macOS-style sibling name (such as `README 2.md` or `MyApp 2.app`), leaving the existing destination entry untouched

#### Scenario: Overwrite replaces a distinct existing target
- **WHEN** the conflict banner is visible for a destination path distinct from the source path and the user selects Overwrite (via `O` or clicking the button)
- **THEN** the existing destination entry is replaced by the copied or moved source entry cleanly without losing data on validation failure

#### Scenario: Same-path copy disables destructive self-overwrite
- **WHEN** the user copies an entry into its own parent directory (for example `F5` with identical left and right directories or `⌘C` followed by `⌘V` in the same folder)
- **THEN** the conflict banner offers Keep Both and Cancel and SHALL NOT allow overwriting the source file onto itself

#### Scenario: Cancel dismisses conflict without changing disk state
- **WHEN** the conflict banner is visible and the user presses `Escape` or clicks Cancel
- **THEN** the conflict banner closes, the pending transfer is aborted, and neither pane's files are modified

### Requirement: Off-thread execution, error surfacing, and idle discipline
All file operations SHALL execute off the UI thread with clear busy and error feedback in the status bar, preventing concurrent conflicting operations while maintaining zero idle polling once settled.

#### Scenario: Status bar reports progress and errors clearly
- **WHEN** a file copy, move, or Trash operation is running or fails due to permissions or missing paths
- **THEN** the UI remains responsive, displays a concise in-progress or error notice in the status bar, and leaves unaffected files intact

#### Scenario: Overlapping mutation requests while busy are safely guarded
- **WHEN** a file operation is already executing in the background and the user triggers another file mutation shortcut
- **THEN** the overlapping request is not started concurrently and the status bar indicates an operation is already in progress

#### Scenario: Settled state produces zero idle redraws
- **WHEN** a file operation completes and affected panes finish refreshing with no further user input
- **THEN** the application SHALL NOT run background polling timers or continuous idle redraws

### Requirement: Inline file and folder renaming
Users SHALL be able to rename the active pane's selected file, directory, or macOS `.app` bundle inline via `F2` with Finder-style stem pre-selection, safe validation, APFS case-only rename support, and off-thread execution that keeps affected panes and Quick Look synchronized.

#### Scenario: F2 starts inline rename with Finder-style base-name selection
- **WHEN** a file, directory, or `.app` bundle is selected in the active pane and the user presses `F2` while no conflict banner or busy file operation is active
- **THEN** the selected row's name cell turns into a focused single-line text editor prefilled with the entry's name, selecting the base name before the extension for regular files and `.app` bundles (or the full name for directories and extensionless dotfiles)

#### Scenario: Parent directory row cannot be renamed
- **WHEN** the synthetic `..` parent row is selected in the active pane and the user presses `F2`
- **THEN** no inline editor opens and the filesystem remains unchanged

#### Scenario: Submitting a valid new name renames the entry off the UI thread
- **WHEN** the user enters a valid unused name in the inline rename editor and presses `Return`
- **THEN** the inline editor closes, the entry is renamed on disk off the UI thread, all panes showing the parent directory refresh with the renamed entry selected, and the status bar confirms completion

#### Scenario: Case-only rename succeeds on macOS APFS
- **WHEN** the user changes only the letter casing of an entry's name (such as `readme.md` to `README.md`) and presses `Return`
- **THEN** the rename succeeds without reporting a false name collision and the refreshed pane displays the updated casing

#### Scenario: Invalid name or collision with another entry keeps the editor open
- **WHEN** the user submits an empty name, `.`, `..`, a name containing `/` or NUL, or a name already used by a different entry in the same directory
- **THEN** no filesystem mutation occurs, the inline editor remains open with the user's text preserved, and a concise error message is surfaced

#### Scenario: Escape, unchanged name, or focus change cancels cleanly
- **WHEN** the user presses `Escape`, submits the exact unchanged name, switches panes, or clicks another row during inline renaming
- **THEN** the inline editor closes without modifying the filesystem, focus returns to the pane workspace, and idle windows produce zero redraws

#### Scenario: Renaming synchronizes Quick Look and opposite-pane directory paths
- **WHEN** a file currently shown in Quick Look is renamed (or a directory currently open in the opposite pane is renamed)
- **THEN** the Quick Look preview reloads for the renamed file path (and an opposite pane inside the renamed directory updates its path and refreshes cleanly)

### Requirement: Inline new folder creation
Users SHALL be able to create a new folder inside the active pane's current directory via `⇧⌘N` or `F7` using an inline creation editor with a unique macOS-style default name, safe name validation, off-thread creation, and automatic pane refresh selecting the created folder.

#### Scenario: Opening new folder creation prefills a unique default name
- **WHEN** the active pane is showing a readable directory and the user presses `⇧⌘N` or `F7` while no conflict banner or busy file operation is active
- **THEN** an inline new-folder input bar appears in the active pane, focused and prefilled with a unique macOS-style name (`untitled folder`, or `untitled folder 2`, etc. if taken) selected for immediate replacement, while suppressing normal pane navigation and type-ahead shortcuts

#### Scenario: Submitting a valid folder name creates the directory off the UI thread
- **WHEN** the user enters a valid unused folder name and presses `Return`
- **THEN** the inline creation bar closes, the directory is created on disk off the UI thread, all panes showing the parent directory refresh, the active pane selects and scrolls to the newly created folder, and the status bar confirms completion

#### Scenario: Creating a dotfile folder while hidden files are off succeeds clearly
- **WHEN** hidden files are toggled off and the user creates a folder whose name starts with `.` (such as `.config`)
- **THEN** the directory is created on disk cleanly and the status bar confirms creation while noting that the folder is currently hidden

#### Scenario: Invalid name or existing collision keeps the editor open
- **WHEN** the user submits an empty name, `.`, `..`, a name containing `/` or NUL, or a name that already exists in the active pane's directory
- **THEN** no directory is created on disk, the inline creation bar remains open with the user's text preserved, and a concise error message is surfaced

#### Scenario: Escape, pane switch, or row click cancels creation cleanly
- **WHEN** the user presses `Escape`, switches active panes, or clicks an entry row while the new-folder editor is open
- **THEN** the inline creation bar closes without mutating the filesystem, focus returns to the pane workspace, and idle windows produce zero redraws

#### Scenario: Unreadable directory or busy operation prevents opening creation bar
- **WHEN** the active pane is in an error state, a conflict banner is visible, or another background file operation is running and the user presses `⇧⌘N` or `F7`
- **THEN** no inline creation bar opens and the filesystem remains unchanged

### Requirement: Batch copy, move, Trash, and clipboard operations
When multiple entries are selected in the active pane, `F5` (Copy), `F6` (Move), `F8` / `⌘⌫` (Move to Trash), and `⌘C` (Copy to macOS clipboard) SHALL operate on all selected non-parent entries in display order off the UI thread and report a consolidated completion or error summary.

#### Scenario: F5 and F6 copy or move all selected entries to the opposite pane
- **WHEN** multiple entries are selected in the active pane and the user presses `F5` or `F6` with no naming conflicts
- **THEN** every selected entry is copied or moved into the opposite pane's current directory off the UI thread in display order, affected panes refresh, multi-selection clears on completion, and the status bar displays a consolidated summary (such as `Copied 3 items` or `Moved 3 items`)

#### Scenario: F8 or Cmd+Backspace moves all selected entries to the macOS Trash
- **WHEN** multiple entries are selected in the active pane and the user presses `F8` or `⌘⌫`
- **THEN** all selected entries are moved to the macOS Trash off the UI thread via native macOS file management, affected panes refresh once cleanly, multi-selection clears, and the status bar confirms the batch count (and reports any per-item failures if partial errors occurred)

#### Scenario: Cmd+C copies all selected file URLs to the macOS clipboard
- **WHEN** multiple entries are selected in the active pane and the user presses `⌘C`
- **THEN** all selected entry paths are written as file URLs to the macOS clipboard so they can be pasted together in zeropane (`⌘V` / `⌥⌘V`) or Finder, and the status bar confirms the copied item count

#### Scenario: Batch operations exclude synthetic parent rows safely
- **WHEN** a batch operation is triggered and the pane contains `..`
- **THEN** the synthetic `..` row is never included in the batch transfer, clipboard copy, or Trash list

### Requirement: Batch destination conflict resolution
When a multi-item copy or move encounters a destination naming conflict, the inline conflict banner SHALL support skipping the conflicting item and optionally applying a chosen resolution to all remaining conflicts in the batch.

#### Scenario: Batch conflict banner offers Skip and Apply to All controls
- **WHEN** a multi-item transfer (`F5`, `F6`, `⌘V`, or `⌥⌘V`) encounters a destination naming conflict with additional items still queued
- **THEN** the inline conflict banner displays the remaining conflict context alongside `[Return / K] Keep Both`, `[O] Overwrite` (when allowed), `[S] Skip`, an `[A] Apply to All` toggle, and `[Esc] Cancel`

#### Scenario: Skip bypasses the conflicting entry and continues remaining items
- **WHEN** a batch conflict banner is visible and the user selects Skip (via `S` or clicking the button)
- **THEN** the conflicting item is left untouched at the destination, remaining queued items proceed automatically, and the final status summary accounts for both completed and skipped items

#### Scenario: Apply to All reuses the chosen resolution for subsequent conflicts in the batch
- **WHEN** the user enables `Apply to All` (via `A` or clicking the toggle) and chooses `Keep Both`, `Overwrite`, or `Skip`
- **THEN** subsequent destination conflicts in the same batch apply that resolution automatically (while still forbidding self-overwrite on same-directory copies) without re-prompting, and the batch completes with a consolidated status summary

#### Scenario: Cancel aborts remaining queued items cleanly
- **WHEN** a batch conflict banner is visible and the user presses `Escape` or clicks `Cancel`
- **THEN** the conflict banner closes, remaining unstarted items in the batch are discarded without mutating them, any already-completed items remain reflected in refreshed panes, and the status bar reports cancellation

### Requirement: Context menu execution of single and batch file operations
Native macOS context menus on entry rows and pane backgrounds SHALL invoke existing off-thread single-item, batch, archive, clipboard, selective `.zip` extraction, external-editor launch, and folder- or file-creation workflows cleanly across local, remote SSH, and virtual `.zip` panes while disabling mutating actions during busy operations, active conflicts, or active permanent-delete confirmations.

#### Scenario: Single-entry context menu runs Open, Quick Look, Rename, Copy, Move, and Trash
- **WHEN** the user right-clicks a single real local entry (file, directory, or `.app` bundle) and picks `Open`, `Open in <Editor>` / `Open in Editor…` (for regular files and regular directories), `Quick Look` / `Close Quick Look`, `Rename`, `Copy to Opposite Pane`, `Move to Opposite Pane`, `Copy`, or `Move to Trash`
- **THEN** the corresponding workspace or off-thread file operation executes with the same validation, conflict handling, Quick Look synchronization, and status feedback as its keyboard shortcut

#### Scenario: Single-entry context menu offers Compress for non-zip entries and Extract for .zip files
- **WHEN** the user right-clicks a single real local entry (file, directory, or `.app` bundle)
- **THEN** the context menu offers `Extract` when the entry is a `.zip` file (or `Compress "<name>"` for non-`.zip` entries) and runs the corresponding off-thread archive operation when selected

#### Scenario: Multi-selection context menu runs batch Copy, Move, Clipboard Copy, Trash, and Clear Selection
- **WHEN** 2 or more local entries are multi-selected and the user right-clicks one of the selected rows and picks `Open N Items in <Editor>` / `Open N Items in Editor…` (when at least one selected entry is a regular file or regular directory), `Copy N Items to Opposite Pane`, `Move N Items to Opposite Pane`, `Copy N Items`, `Move N Items to Trash`, or `Clear Selection`
- **THEN** the chosen batch operation acts on the eligible selected non-parent entries in display order off the UI thread (or clears the multi-selection cleanly) with consolidated status feedback

#### Scenario: Multi-selection context menu offers Compress N Items
- **WHEN** 2 or more local entries are multi-selected and the user right-clicks one of the selected rows and picks `Compress N Items`
- **THEN** all selected non-parent entries are compressed together into a single `Archive.zip` (or next unique sibling name) in the active pane off the UI thread

#### Scenario: Virtual .zip row and multi-selection context menus expose Copy-only extraction actions
- **WHEN** the user right-clicks a single real entry or a multi-selection of 2 or more entries in a virtual `.zip` pane
- **THEN** the menu offers `Copy to Opposite Pane` (`F5`) / `Copy N Items to Opposite Pane` (`F5`) (enabled when not busy and the opposite pane is a readable local or remote directory) and `Copy` (`⌘C`) / `Copy N Items` (`⌘C`) alongside `Open` (for single virtual directories), `Quick Look` (single row), `Copy Path` / `Copy N Paths`, `Clear Selection` (multi-selection), `Refresh`, and `Exit Archive`, while omitting all archive-mutating and local-only actions (`Rename`, `Move to Opposite Pane`, `Compress`, `Extract`, `Move to Trash`, `Delete Permanently`, `Open in <Editor>`)

#### Scenario: Remote row and multi-selection context menus expose remote mutations and Delete Permanently
- **WHEN** the user right-clicks a single real entry or a multi-selection of 2 or more entries in a remote SSH pane
- **THEN** the menu offers remote `Rename` (single row), `Copy to Opposite Pane`, `Move to Opposite Pane`, `Copy`, `Copy Path`, destructive `Delete Permanently` / `Delete N Items Permanently` (opening the inline permanent-delete confirmation banner), `Quick Look` / `Open` (as applicable), `Refresh`, `Disconnect`, and `Clear Selection` (for multi-selection), while omitting local-only `Compress`/`Extract`, `Open in <Editor>`, `Reveal in Finder`, `Open in Terminal`, and `Calculate Size`

#### Scenario: Pane background context menu enables Paste and Move Items Here on demand
- **WHEN** the user right-clicks empty space in a readable local or remote pane while either the macOS clipboard contains file URLs or zeropane's in-memory clipboard holds copied remote SSH or virtual `.zip` entries (or while neither has files)
- **THEN** the menu inspects clipboard availability on demand without background polling, enabling `Paste` with item counts when transferable files are present, enabling `Move Items Here` only when the clipboard holds movable local or remote SSH entries (disabling `Move Items Here` for read-only `.zip` clipboard entries), and offering both `New Folder…` and `New File…` on both local and remote panes

#### Scenario: Busy operations or active conflict banners disable mutating context menu items
- **WHEN** a background file operation is running, an inline conflict banner is open, or a remote permanent-delete confirmation banner is open and the user opens a row or pane context menu
- **THEN** mutating actions (`Rename`, `Copy to Opposite Pane`, `Move to Opposite Pane`, `Compress "<name>"`, `Compress N Items`, `Extract`, `Move to Trash`, `Delete Permanently`, `New Folder…`, `New File…`, `Paste`, `Move Items Here`) are disabled in the menu so overlapping mutations cannot start

### Requirement: In-app mouse drag-and-drop initiation and multi-selection semantics
Users SHALL be able to initiate an in-app drag from any real filesystem entry (local file, directory, `.app` bundle, remote SSH entry, or virtual `.zip` entry) in either pane, dragging either that single entry or the pane's active multi-selection in display order following macOS Finder selection rules, while keeping clicks, double-clicks, modifier clicks, and busy-state guards intact.

#### Scenario: Dragging an unselected entry drags that single item
- **WHEN** the user presses and drags past the drag threshold on a real local, remote, or virtual `.zip` entry row that is not part of a multi-selection
- **THEN** an in-app drag session starts carrying only that entry, activates that pane, selects that row, and does not trigger a click or double-click activation

#### Scenario: Dragging a row inside a multi-selection drags all selected items in display order
- **WHEN** 2 or more real entries are multi-selected in a local, remote, or virtual `.zip` pane (via `⌘+Click`, `⇧+Click`, `⇧↑`/`⇧↓`, or `⌘A`) and the user presses and drags past the drag threshold on one of those selected rows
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
In-app mouse drag-and-drop SHALL determine whether a transfer is a Move or Copy according to macOS Finder volume and modifier rules across local volumes and remote SSH targets—while always resolving drags originating from read-only virtual `.zip` panes to Copy without handing off to external macOS `drag_out`—updating the resolved operation live as modifier keys change during the drag without performing blocking filesystem or network I/O on the UI thread.

#### Scenario: Same-volume drop without modifiers performs Move
- **WHEN** the user drags one or more entries to a valid destination directory on the same local filesystem volume or on the exact same SSH host target without holding `⌥ Option` or `⌘ Command`
- **THEN** the drag resolves to Move and transfers the entries by moving them to the destination directory

#### Scenario: Cross-volume drop without modifiers performs Copy
- **WHEN** the user drags one or more entries to a valid destination directory on a different local filesystem volume, between a local pane and a remote SSH pane, or between two different SSH targets without holding `⌥ Option` or `⌘ Command`
- **THEN** the drag resolves to Copy and transfers the entries by copying them while keeping the originals intact

#### Scenario: Drags from a virtual .zip pane always resolve to Copy and never hand off externally
- **WHEN** the user drags one or more entries out of a virtual `.zip` pane over a valid local or remote SSH drop target (with or without `⌘ Command` or `⌥ Option` held) or moves the pointer outside the window
- **THEN** the drag always resolves to Copy (`+` badge in floating preview pill and Copy action in the status bar), never hands off to a native macOS external `drag_out` session, and dropping extracts the dragged entries into the target directory without mutating the source `.zip` archive

#### Scenario: Holding Option forces Copy on any volume
- **WHEN** the user holds `⌥ Option` while hovering or dropping onto a valid local or remote destination directory (including on the same volume or same SSH host)
- **THEN** the drag resolves to Copy, live drag feedback switches to Copy immediately, and dropping copies the entries without removing the sources

#### Scenario: Holding Command forces Move across volumes
- **WHEN** the user holds `⌘ Command` (without `⌥ Option`) while hovering or dropping local or remote SSH entries onto a valid destination directory on a different volume or across SSH boundaries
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

### Requirement: External file drop-in from macOS applications
Users SHALL be able to drop files, directories, `.app` bundles, or macOS-staged promises and images from Finder or other macOS apps onto either local or readable remote SSH pane, a regular directory row, or `..`, resolving Move or Copy by macOS Finder volume and modifier rules (treating remote SSH targets as cross-volume and keeping staged promises/images Copy-only) off the UI thread while activating the destination pane.

#### Scenario: Dropping external files onto either pane listing area copies them and activates that pane
- **WHEN** the user drags one or more files, directories, or `.app` bundles from Finder or another macOS application across volumes (or while holding `⌥ Option`) and drops them onto the left or right pane's empty background, regular file row, or `.app` bundle row while that pane is displaying a readable directory
- **THEN** that pane becomes the active pane, the dropped items are copied into that pane's current directory off the UI thread without removing the originals, affected panes refresh upon completion, and the status bar confirms completion

#### Scenario: Dropping external files onto a regular directory row or parent row copies them into that folder
- **WHEN** the user drops external files across volumes (or while holding `⌥ Option`) onto a regular directory row (`EntryKind::Directory`) or the synthetic `..` parent row in either pane
- **THEN** that pane becomes the active pane, the dropped items are copied into that hovered subdirectory or parent directory off the UI thread, affected panes refresh, and the status bar confirms completion

#### Scenario: Dropping external real files onto a same-volume target without modifiers performs Move
- **WHEN** the user drags one or more real files, directories, or `.app` bundles from Finder or another macOS application onto either local pane's listing area, a regular directory row, or the synthetic `..` parent row on the same filesystem volume without holding `⌥ Option` or `⌘ Command` (and the drag source permits Move)
- **THEN** that pane becomes the active pane, the dropped items are moved into the target directory off the UI thread, affected panes refresh upon completion, and the status bar confirms the move

#### Scenario: Holding Command forces Move across volumes and Option+Command resolves safely to Copy
- **WHEN** the user holds `⌘ Command` alone while dropping external real files onto a valid target on another volume or onto a readable remote SSH target (when permitted by the drag source), OR holds both `⌥ Option` and `⌘ Command`
- **THEN** `⌘ Command` alone executes a Move off the UI thread (removing local sources only after a remote upload finishes completely) and holding both `⌥ Option` and `⌘ Command` resolves safely to Copy

#### Scenario: Dropping macOS-staged file promises or image drops copies the materialized files
- **WHEN** the user drags a file promise or image payload from a macOS application (such as Screenshot thumbnails, Photos, or a browser) and drops it onto a valid local or remote SSH pane or folder target in zeropane regardless of volume or modifier keys
- **THEN** the operation always resolves to Copy and the materialized file path(s) delivered by macOS are copied (or uploaded over SFTP) into the destination directory off the UI thread with the same refresh and status feedback as standard file drops

#### Scenario: Dropping external files onto a remote SSH pane uploads them with conflict resolution
- **WHEN** the user drops one or more local files, directories, or `.app` bundles from Finder onto a readable remote SSH pane's background, a remote regular directory row, or a remote `..` parent row without holding `⌘ Command`
- **THEN** that remote pane becomes the active pane, the drop resolves to Copy (cross-volume semantics), the dropped items upload recursively over SFTP off the UI thread with inline conflict resolution (`Keep Both`, `Overwrite`, `Skip`, `Apply to All`, `Cancel`), live progress reporting, `Escape` cancellation cleanup, and automatic remote pane refresh while keeping local originals intact

#### Scenario: Dropping external files into their own parent directory opens safe conflict resolution
- **WHEN** the user drops an external file from Finder onto a local zeropane pane or folder whose destination directory is the file's own parent directory while resolving to Copy (for example while holding `⌥ Option`)
- **THEN** the inline conflict banner opens offering Keep Both and Cancel (with Overwrite disabled to prevent self-overwrite), and choosing Keep Both creates a unique macOS-style sibling copy off the UI thread without modifying the original

#### Scenario: Dropping external files into their own parent directory as Move is refused
- **WHEN** the user drags an external real file from Finder onto a local zeropane pane or folder whose destination directory is the file's own parent directory without holding `⌥ Option` (resolving to Move)
- **THEN** the target is rejected with no drop highlight, native drag feedback indicates refusal, and releasing performs no filesystem mutation

#### Scenario: Multi-item external drop uses batch conflict resolution and consolidated status summary
- **WHEN** the user drops 2 or more external entries onto a valid local or remote destination directory and one or more names collide
- **THEN** the transfer runs through the batch transfer queue as the resolved Move or Copy operation, prompts with batch conflict controls (`Keep Both`, `Overwrite` when allowed, `Skip`, `Apply to All`, `Cancel`), refreshes affected panes and open Quick Look previews, and reports a consolidated status summary

### Requirement: External drop-in target guards, hover feedback, and status reporting
During an external macOS file drag hovering over zeropane, the application SHALL highlight at most one valid drop target at a time (across local and readable remote SSH panes), synchronize native macOS cursor feedback and status bar Move/Copy summaries live without blocking UI-thread filesystem or network I/O, reject unsafe or blocked targets, and clear all drag feedback cleanly when the drag leaves or finishes.

#### Scenario: Hovering over valid external targets highlights exclusively and updates the status bar
- **WHEN** an external macOS file drag hovers over a valid regular directory row or `..` row inside a local or readable remote SSH pane (versus hovering over a pane's empty background or a non-folder row), or when the user presses or releases `⌥ Option` or `⌘ Command` mid-hover
- **THEN** only that hovered row highlights as the drop target without simultaneously highlighting the enclosing pane border (or only the pane highlights when hovering empty space / non-folder rows), native macOS drag feedback reflects Move (no `+` badge) or Copy (`+` badge) matching the resolved operation (defaulting to Copy on remote panes unless `⌘ Command` alone is held for non-ephemeral drops), and the status bar displays the live action (`Move` or `Copy`), item count, destination path, and modifier/cancel hints

#### Scenario: Source volume probing never blocks the UI thread and fails safe to Copy
- **WHEN** an external macOS file drag enters zeropane from a local or slow network volume
- **THEN** volume identification runs off the UI thread at most once per drag session without stalling hover updates, and until volume equality is confirmed (or if volume metadata is unavailable or the destination is a remote SSH pane) the drag resolves safely to Copy rather than Move

#### Scenario: Application bundles are not treated as drop-target folders for external drops
- **WHEN** an external macOS file drag hovers over or drops onto a local `.app` bundle row in a readable pane
- **THEN** the `.app` row does not highlight as a folder drop target and the drop falls through to the enclosing pane's current directory

#### Scenario: Dropping an external directory onto itself or its descendant is refused
- **WHEN** an external drag contains a local directory path and hovers over or drops onto that same local directory row or a local destination directory inside that directory
- **THEN** the target is rejected with no drop highlight, native drag feedback indicates refusal, and releasing performs no filesystem mutation

#### Scenario: Quick Look preview panes, error panes, and active modal or mutating workflows reject external drops
- **WHEN** a local or remote pane is showing a Quick Look preview, loading state, or an unreadable error state, or when a background transfer, inline conflict banner, permanent-delete confirmation banner, Bookmarks or Connect to Server popover, or inline rename / new-folder / path-jump editor is active
- **THEN** external drops over affected or guarded targets are rejected with no drop highlight, native drag feedback indicates refusal, and no filesystem or remote mutation occurs

#### Scenario: External drag leaving the window or completing clears feedback with zero idle redraws
- **WHEN** an external drag exits the zeropane window, is cancelled, or completes its drop
- **THEN** all drop highlights and external drag status feedback clear immediately and settled windows produce zero background polling or idle redraws

### Requirement: Finder-compatible external drag-out handoff to macOS applications
Users SHALL be able to drag a single entry or active multi-selection from either pane out of the zeropane window to Finder, Desktop, or other macOS applications via seamless handoff to a native macOS drag session advertising Copy, Move, and Link without allowing re-drop back into zeropane after handoff.

#### Scenario: Leaving the window hands off single or multi-selected entries to a native macOS drag session
- **WHEN** the user initiates a drag from a single real entry (or from a row belonging to an active multi-selection) in either pane and moves the pointer outside the zeropane window
- **THEN** the in-app drag hands off cleanly to a native macOS drag session carrying all dragged file, directory, or `.app` bundle paths in display order, clears in-app drop highlights and the floating in-app preview pill, and keeps the dragged source rows dimmed in zeropane until the OS drag session finishes

#### Scenario: Dragging out advertises Copy, Move, and Link so Finder applies native volume and modifier semantics
- **WHEN** the user drags entries out of zeropane onto macOS Finder, Desktop, or another macOS application
- **THEN** the drag session advertises Copy, Move, and Link operations so Finder defaults to Move (no `+` badge) on the same volume, Copy (`+` badge) across volumes, Copy while holding `⌥ Option`, Move while holding `⌘ Command`, and Alias/Link while holding `⌥⌘`

#### Scenario: Handed-off external drag does not re-drop back into zeropane
- **WHEN** a drag started in zeropane has handed off to a native macOS drag session after leaving the window and the user moves back over the zeropane window and releases
- **THEN** zeropane does not accept its own handed-off OS drag as an external drop, no duplicate transfer runs, and the drag cancels cleanly

#### Scenario: External Copy or Link completion clears dimming and multi-selection without mutating sources
- **WHEN** a native macOS drag-out session finishes with a Copy or Link outcome
- **THEN** zeropane clears source dimming and source multi-selection, leaves the source files untouched, and displays a concise completion notice in the status bar

#### Scenario: External Move completion refreshes affected panes and Quick Look without unlinking in zeropane
- **WHEN** a native macOS drag-out session finishes with a Move outcome (such as a same-volume drop into Finder or Desktop)
- **THEN** zeropane clears source dimming and source multi-selection, refreshes affected panes and closes any open Quick Look preview targeting a moved path, and displays a concise Move completion notice in the status bar without unlinking source files itself

#### Scenario: Cancelled external drag-out restores UI state cleanly
- **WHEN** a native macOS drag-out session is cancelled with `Escape` or released over a non-accepting area
- **THEN** source row dimming clears immediately, files remain unchanged, existing row selection is preserved, and settled windows produce zero idle redraws

### Requirement: macOS APFS Copy-on-Write fast-clone file copying
When copying a regular file to a destination on the same macOS APFS volume (via cross-pane copy, clipboard paste-copy, in-app or external drag-and-drop copy, Keep Both, staged Overwrite, or recursive directory and `.app` bundle copies), the application SHALL use macOS APFS Copy-on-Write cloning (`clonefile`) so regular files copy without full data duplication while falling back transparently to standard copying when cloning is inapplicable or unsupported.

#### Scenario: Regular file copy on the same APFS volume uses Copy-on-Write cloning
- **WHEN** the user copies a regular file to a destination directory on the same APFS volume with no existing entry at the target path
- **THEN** the destination file is created via APFS Copy-on-Write cloning off the UI thread with identical contents and permissions, remains independent from the source on subsequent edits (modifying one does not alter the other), and leaves the source file intact

#### Scenario: Directory and macOS application bundle copies clone contained regular files while preserving symlinks
- **WHEN** the user copies a directory or `.app` bundle to a destination on the same APFS volume containing regular files, nested subdirectories (including read-only directories), and internal symbolic links
- **THEN** each regular file is cloned via APFS Copy-on-Write individually during recursive traversal, internal symbolic links are recreated as symbolic links without dereferencing their targets, directory permissions are preserved, and the destination tree matches the source tree

#### Scenario: Staged overwrite and Keep Both conflict resolution benefit from APFS cloning
- **WHEN** a same-volume APFS copy encounters a naming conflict and the user selects Keep Both or Overwrite
- **THEN** Keep Both creates the unique sibling copy via APFS cloning and Overwrite stages the APFS clone into a temporary path in the destination directory before atomically swapping it into place, preserving the existing target if staging fails

#### Scenario: Cross-volume or non-APFS copy falls back transparently to standard copying
- **WHEN** the user copies a regular file or directory across different volumes or onto a filesystem that does not support APFS cloning (such as exFAT, HFS+, or a network share)
- **THEN** the application falls back transparently to standard file copying with permission preservation without reporting a clone-unsupported error, and avoids repeating unsupported clone attempts for remaining entries in the same recursive copy

#### Scenario: Hard filesystem errors and unexpected destination collisions are not silently masked
- **WHEN** an APFS clone attempt fails due to a hard error such as an unexpected pre-existing destination path, missing source, insufficient permissions, read-only destination, or out-of-space condition
- **THEN** the operation surfaces a concise error without silently overwriting an existing file and cleans up any partial staging artifacts

### Requirement: Bounded in-memory undo and redo for reversible file operations
Users SHALL be able to undo (`⌘Z` or `Edit -> Undo`) and redo (`⇧⌘Z` or `Edit -> Redo`) recent reversible file operations—single and batch moves (excluding overwritten items), inline renames, empty newly created folders, and empty newly created files—off the UI thread using bounded in-memory history stacks without interfering with native text editing undo/redo in focused text inputs.

#### Scenario: Undo and redo a single file or folder move
- **WHEN** the user moves an entry to another directory (via `F6`, `⌥⌘V`, in-app drag-and-drop, or external drop-in move) without overwriting an existing entry, and then presses `⌘Z`
- **THEN** the entry is moved back to its original path off the UI thread, affected panes refresh with selection tracking on the restored entry, the status bar confirms the undo, and pressing `⇧⌘Z` moves the entry back to the destination path

#### Scenario: Undo and redo a Keep Both move uses the actual renamed destination
- **WHEN** a move resolves a destination conflict with Keep Both (producing a unique sibling name in the destination directory) and the user presses `⌘Z`
- **THEN** the uniquely named destination entry is moved back to its original source path and name, and pressing `⇧⌘Z` moves it back to that destination path

#### Scenario: Undo and redo a multi-item batch move in reverse order
- **WHEN** the user moves multiple selected entries in a batch without overwrites and then presses `⌘Z`
- **THEN** all moved entries in that batch are restored to their original paths as a single undo step in reverse order off the UI thread, affected panes refresh, the status bar summarizes the undone move count, and pressing `⇧⌘Z` reapplies the batch move in forward order

#### Scenario: Mixed batch moves record only non-overwritten completed items
- **WHEN** a batch move includes an Overwrite resolution for some items or is cancelled mid-batch after some items already moved
- **THEN** only the items that completed without Overwrite are recorded as a single undo entry (and no undo entry is recorded if zero non-overwritten moves completed)

#### Scenario: Undo and redo an inline rename including APFS case-only renames
- **WHEN** the user renames a file, directory, or `.app` bundle via `F2` (including a case-only rename on case-insensitive APFS) and presses `⌘Z`
- **THEN** the entry is renamed back to its previous name off the UI thread without a false collision error, affected panes and Quick Look stay synchronized, and pressing `⇧⌘Z` reapplies the new name

#### Scenario: Undo and redo an empty new folder creation
- **WHEN** the user creates a new folder via `⇧⌘N` or `F7` and presses `⌘Z` while the folder is still empty
- **THEN** the empty folder is removed off the UI thread, affected panes refresh, the status bar confirms the undo, and pressing `⇧⌘Z` recreates the folder at the same path and selects it

#### Scenario: Undo and redo an empty new file creation
- **WHEN** the user creates a new local file via `⌥⌘N` or `⇧F4` and presses `⌘Z` while the file is still a 0-byte regular file
- **THEN** the empty file is removed off the UI thread, affected panes refresh, the status bar confirms the undo, and pressing `⇧⌘Z` recreates the 0-byte file at the same path and selects it

#### Scenario: New mutating file operation clears redo history and enforces history cap
- **WHEN** the user undoes an operation and then completes a new mutating file operation (move, rename, new folder, new file, copy, or move to Trash)
- **THEN** the redo stack is cleared while the undo stack remains bounded to at most 50 in-memory entries (evicting the oldest entry when exceeded) and is discarded when the application exits

#### Scenario: Focused text inputs retain native text undo and redo
- **WHEN** an inline text input (inline rename, new folder, new file, path editor, or quick filter) has keyboard focus and the user presses `⌘Z` or `⇧⌘Z`
- **THEN** the shortcut applies to the focused text input rather than triggering file-operation undo or redo

#### Scenario: Empty undo or redo stack reports a concise notice without mutating files
- **WHEN** the user presses `⌘Z` with an empty undo stack or `⇧⌘Z` with an empty redo stack (and no text input or modal is active)
- **THEN** no filesystem mutation occurs and the status bar displays a concise notice (`Nothing to undo` or `Nothing to redo`)

#### Scenario: Native Edit menu dynamically disables unavailable Undo/Redo and shows Finder-style titles
- **WHEN** the user opens the macOS `Edit` menu with no inline text field focused
- **THEN** `Edit -> Undo` and `Edit -> Redo` are disabled (greyed out with default `"Undo"` / `"Redo"` titles) whenever their respective stack is empty, a background file operation is running, or a modal overlay (conflict banner, permanent-delete banner, bookmarks popover, Connect to Server popover, terminal picker, or editor picker) is open, and when available they are enabled with Finder-style action titles (such as `Undo Move "notes.md"`, `Undo Move 3 items`, `Undo Rename "report.md"`, `Undo New Folder "Archive"`, or `Undo New File "notes.md"`)

#### Scenario: Native Edit menu switches to text-field undo/redo validation while editing text
- **WHEN** an inline text field (inline rename, new folder, new file, path editor, or quick filter) has keyboard focus and the user opens the macOS `Edit` menu
- **THEN** `Edit -> Undo` and `Edit -> Redo` reset to default `"Undo"` / `"Redo"` titles and reflect the focused text field's own edit history rather than the file-operation history stacks

### Requirement: Non-destructive safety guards and failure retention for undo and redo
Undo and redo execution SHALL never silently overwrite existing entries, auto-rename colliding targets, create missing parent directories, remove non-empty folders, or remove non-empty or modified files, and SHALL classify failures so unrecoverable entries do not block older history while retryable entries remain available to retry.

#### Scenario: Destination collision refuses safely and retains the entry for retry
- **WHEN** the user invokes `⌘Z` or `⇧⌘Z` for a move, rename, folder creation, or file creation whose target path is already occupied by a distinct existing entry
- **THEN** no files are overwritten or auto-renamed, the status bar reports the collision concisely, and the history entry remains at the top of the stack so the user can resolve the collision and retry

#### Scenario: Non-empty folder refuses removal and retains the undo entry
- **WHEN** the user creates a new folder, places one or more items inside it, and then presses `⌘Z`
- **THEN** the folder and its contents remain untouched, the status bar reports that the folder is not empty, and the undo entry remains on the stack

#### Scenario: Non-empty or replaced file refuses removal and retains the undo entry
- **WHEN** the user creates a new empty local file, writes content into it (or replaces it with a non-regular entry such as a directory or symlink), and then presses `⌘Z`
- **THEN** the file and its contents remain untouched, the status bar reports that the file is not empty or has changed, and the undo entry remains on the stack

#### Scenario: Unrecoverable external deletion drops the stale entry from history
- **WHEN** the user invokes `⌘Z` or `⇧⌘Z` after the source entry or required target parent directory was externally deleted or moved away
- **THEN** no filesystem mutation occurs, the status bar reports the error concisely, and the unrecoverable entry is removed from the stack so earlier valid history entries remain reachable

#### Scenario: Partially succeeding batch move updates opposite stack accurately
- **WHEN** undoing or redoing a multi-item batch move succeeds for some entries and fails for others (due to external changes or destination collisions)
- **THEN** the actually moved subset is pushed onto the opposite stack (redo or undo), affected panes refresh, and the status bar displays a consolidated summary reporting both completed and failed counts

#### Scenario: Undo and redo are guarded against concurrent operations and modal overlays
- **WHEN** another background file operation is in progress or a conflict banner or popover is open and the user presses `⌘Z` or `⇧⌘Z`
- **THEN** no overlapping undo or redo operation starts and active modals or transfers remain undisturbed

### Requirement: Throttled byte and item progress reporting during copy and move transfers
During single-item and batch copy or move transfers (via `F5`, `F6`, `⌘V`, `⌥⌘V`, in-app drag-and-drop, or external drop-in), the application SHALL track transferred bytes and item counts off the UI thread and publish throttled progress updates without sacrificing APFS Copy-on-Write fast cloning or blocking the UI thread.

#### Scenario: Large regular file transfer reports determinate byte progress
- **WHEN** a regular file copy or cross-volume move falls back to byte copying and takes longer than the progress reveal delay
- **THEN** the worker copies the file in bounded chunks off the UI thread, reports monotonically increasing bytes transferred against the file's exact byte total, and throttles UI state updates so the UI thread is not flooded

#### Scenario: Directory transfer uses bounded pre-scan and falls back gracefully to indeterminate totals
- **WHEN** a directory or `.app` bundle copy or cross-volume move runs off the UI thread
- **THEN** the worker performs a bounded, cancellable pre-scan to determine total bytes when the tree fits within entry and time limits (enabling percentage progress), and immediately begins transferring with indeterminate byte and file counts when a massive tree exceeds pre-scan bounds

#### Scenario: Same-volume APFS fast-clone directory copies still report item and byte progress
- **WHEN** a large directory tree is copied on the same macOS APFS volume
- **THEN** regular files continue to use Copy-on-Write cloning without falling back to byte copying, while each cloned file updates transferred byte and file counts so multi-thousand-file copies report progress and remain cancellable between entries

#### Scenario: Fast transfers complete without emitting progress indicator flicker
- **WHEN** a same-volume APFS clone, atomic rename, or small transfer finishes before the progress reveal delay elapses
- **THEN** the transfer completes cleanly with its normal completion notice and without displaying the progress bar or scheduling repeating background timers

### Requirement: Cooperative mid-transfer cancellation with safe partial-artifact cleanup
Users SHALL be able to cancel an in-flight copy or move transfer at any time via `Escape` (when no conflict banner or modal popover is active) or the status bar `Cancel` control, stopping work promptly and cleaning up incomplete destination artifacts without damaging source files or pre-existing overwrite targets.

#### Scenario: Cancelling a fresh copy removes incomplete destination artifacts and preserves the source
- **WHEN** the user cancels an active fresh copy (single file or recursive directory) mid-transfer
- **THEN** the worker stops promptly at the next chunk or directory-entry boundary, deletes the incomplete destination file or partial directory tree, leaves the source untouched, refreshes affected panes, and displays a concise cancellation notice in the status bar

#### Scenario: Cancelling a cross-volume move never deletes the source
- **WHEN** the user cancels an active cross-volume move during its copy phase (or before source removal begins)
- **THEN** the worker stops promptly, deletes the incomplete destination artifact, leaves the original source file or directory completely intact, and reports cancellation without pushing a broken entry onto the undo stack

#### Scenario: Cancelling a staged overwrite preserves the pre-existing destination
- **WHEN** the user resolves a conflict with Overwrite and cancels the copy or cross-volume move while staging is still in progress
- **THEN** the worker deletes temporary staging artifacts, leaves the pre-existing destination entry intact at its original path, leaves the source untouched, and reports cancellation cleanly

#### Scenario: Cancelling a multi-item batch stops remaining items and preserves completed undo history
- **WHEN** a multi-item batch copy or move is cancelled while transferring item `k` of `N` after one or more earlier items already completed
- **THEN** item `k`'s incomplete destination artifact is removed, remaining unstarted items `k+1..=N` are discarded without starting, affected panes refresh to reflect the already-completed items, any already-completed non-overwritten moves are recorded on the undo stack as a single entry, and the status bar summarizes how many items finished before cancellation

#### Scenario: Repeated cancel inputs while stopping are handled idempotently
- **WHEN** cancellation has already been requested for the active transfer and the user presses `Escape` again or clicks `Cancel` while the worker is cleaning up
- **THEN** the request remains idempotent, the status bar indicates `Cancelling…`, and no duplicate mutations or panics occur

### Requirement: Finder-compatible .zip archive compression in the active pane
Users SHALL be able to compress a single selected file, directory, or macOS `.app` bundle, or multiple selected entries in the active pane, into a Finder-compatible `.zip` archive in the active pane's current directory off the UI thread using non-destructive unique naming and automatic selection of the resulting archive.

#### Scenario: Compress a single file, directory, or macOS app bundle
- **WHEN** a single non-parent entry (regular file, directory, or `.app` bundle) is selected in a readable active pane and the user invokes Compress (via context menu or `File -> Compress`)
- **THEN** the entry is archived off the UI thread into a Finder-compatible `.zip` file in the active pane's current directory (preserving permissions, internal symlinks, and macOS resource metadata), named `<stem>.zip` for regular files and `.app` bundles (keeping full name for extensionless dotfiles such as `.env.zip`) or `<name>.zip` for directories, affected panes refresh with the new `.zip` file selected and scrolled into view, the redo stack clears without pushing onto the undo stack, and the status bar confirms completion

#### Scenario: Compress multiple selected entries into Archive.zip
- **WHEN** 2 or more non-parent entries are multi-selected in a readable active pane and the user invokes Compress (via context menu `Compress N Items` or `File -> Compress`)
- **THEN** all selected entries are archived together at the root of a single `Archive.zip` in the active pane's current directory off the UI thread without duplicating source blocks on APFS, multi-selection clears upon completion, affected panes refresh with the created archive selected, and the status bar confirms completion

#### Scenario: Compression never overwrites an existing archive with the same name
- **WHEN** the default target archive name (such as `notes.zip` or `Archive.zip`) already exists in the active pane's directory
- **THEN** compression automatically selects the next unused macOS-style sibling name (`notes 2.zip`, `Archive 2.zip`, etc.) without prompting or overwriting the existing entry

#### Scenario: Parent row, empty selection, unreadable pane, or busy state refuses compression safely
- **WHEN** only the synthetic `..` parent row is selected, no entry is selected, the active pane is in an error state, or another background file operation or conflict banner is active and the user invokes Compress
- **THEN** no archive is created on disk and a concise non-crashing status notice is displayed when appropriate

### Requirement: Finder-compatible .zip archive extraction with smart unwrapping
Users SHALL be able to extract a selected local `.zip` archive in the active pane off the UI thread using temporary staging, Archive Utility-style smart unwrapping, non-destructive unique naming on collision, and clear handling of empty, corrupt, or password-protected archives, while `Return` / double-click on a local `.zip` file enters read-only virtual `.zip` browsing and `Open with Default App` preserves native macOS `open_path` launching.

#### Scenario: Extract a .zip archive containing a single top-level directory or file
- **WHEN** a single local `.zip` file whose archive root contains exactly one non-`__MACOSX` entry (a single directory or a single file) is selected and the user invokes Extract (via context menu `Extract` or `File -> Extract`)
- **THEN** the entry is extracted directly into the active pane's current directory (preventing redundant `folder/folder` nesting) off the UI thread, affected panes refresh with the extracted entry selected and scrolled into view, the redo stack clears without pushing onto the undo stack, and the status bar confirms completion

#### Scenario: Extract a .zip archive containing multiple top-level entries into a wrapper folder
- **WHEN** a single local `.zip` file whose archive root contains 2 or more non-`__MACOSX` entries is selected and the user invokes Extract
- **THEN** all extracted entries are placed inside a single folder named after the archive stem (stripping `.zip` case-insensitively) in the active pane's current directory so loose files are not scattered into the pane, affected panes refresh with that wrapper folder selected, and the status bar confirms completion

#### Scenario: Extraction auto-renames colliding targets non-destructively
- **WHEN** extracting a `.zip` archive whose unwrapped single entry or wrapper folder name already exists in the active pane's current directory
- **THEN** extraction moves the staged result into the next unused macOS-style sibling name (such as `project 2` or `report 2.pdf`), leaving the pre-existing entry completely untouched

#### Scenario: Empty or password-protected or corrupt .zip archives fail cleanly without partial output
- **WHEN** the user invokes Extract on an empty `.zip` archive, a password-protected encrypted `.zip` archive, or a corrupt/invalid `.zip` file
- **THEN** the worker never blocks waiting for interactive terminal input, removes all temporary staging artifacts, leaves existing files untouched, and displays a concise notice or error in the status bar (noting empty archives or unsupported password-protected archives)

#### Scenario: Extract requires a single selected .zip file and keeps Enter native
- **WHEN** the user invokes `File -> Extract` while a non-`.zip` item, `..`, directory, multi-selection, or virtual `.zip` interior entry is selected, OR selects `Open with Default App` from a local `.zip` file's context menu
- **THEN** `File -> Extract` refuses safely with a concise notice without mutating disk state, and `Open with Default App` opens the `.zip` file via macOS native `open_path`

#### Scenario: Enter or double-click on a local .zip file enters virtual browsing instead of extracting
- **WHEN** a single local `.zip` file is selected and the user presses `Return` or double-clicks it
- **THEN** the active pane enters the `.zip` archive as a read-only virtual directory without automatically running full archive extraction or macOS native `open_path`

### Requirement: Cooperative cancellation and cleanup for archive operations
Users SHALL be able to cancel an in-flight `.zip` compression or extraction operation at any time via `Escape` (when no conflict banner or modal popover is active) or the status bar `Cancel` control, promptly terminating the background archive process and removing all temporary staging artifacts.

#### Scenario: Cancelling compression removes staging files and preserves sources
- **WHEN** the user cancels an active `.zip` compression via `Escape` or the status bar `Cancel` button
- **THEN** the background `/usr/bin/ditto` child process is terminated promptly, any incomplete staging `.zip` and multi-item staging directory are deleted cleanly, no partial `.zip` file remains in the active pane's directory, all source entries remain untouched, and the status bar displays a concise cancellation notice

#### Scenario: Cancelling extraction removes temporary staging directory without leaving partial files
- **WHEN** the user cancels an active `.zip` extraction via `Escape` or the status bar `Cancel` button
- **THEN** the background `/usr/bin/ditto` child process is terminated promptly, the temporary extraction staging directory (including any read-only nested directories) is deleted completely, no partial extracted files or folders appear in the destination directory, the source `.zip` remains untouched, and the status bar displays a concise cancellation notice

#### Scenario: Repeated cancel inputs during archive cleanup are idempotent
- **WHEN** cancellation has already been requested for an active compress or extract operation and the user presses `Escape` again or clicks `Cancel` while cleanup finishes
- **THEN** the request remains idempotent, the status bar shows `Cancelling…`, and settled state produces zero idle redraws or background polling

### Requirement: Inline new empty file creation
Users SHALL be able to create a new empty regular file inside the active pane's current directory via `⌥⌘N`, `⇧F4`, `File -> New File`, or the pane background context menu using an inline creation editor starting empty with a placeholder, safe name validation, atomic off-thread creation, and automatic pane refresh selecting the created file.

#### Scenario: Opening new file creation displays an empty focused inline bar with placeholder
- **WHEN** the active pane is showing a readable local directory and the user presses `⌥⌘N` or `⇧F4` (or chooses `File -> New File` or pane background `New File…`) while no conflict banner, permanent-delete banner, or busy file operation is active
- **THEN** any conflicting inline editor or popover closes cleanly, an inline new-file input bar appears beneath the active pane's header with an empty focused text input displaying a filename placeholder (`New file name (e.g. notes.md)`) and `[Return] Create  [Esc] Cancel` hints, suppressing normal pane navigation and type-ahead shortcuts while editing

#### Scenario: Submitting a valid file name creates an empty file atomically off the UI thread
- **WHEN** the user enters a valid unused file name (such as `notes.md` or `.env`) and presses `Return`
- **THEN** the inline creation bar closes, a 0-byte regular file is created atomically off the UI thread without overwriting any existing path, all panes showing the parent directory refresh, the active pane selects and scrolls to the newly created file (enabling an immediate `F4` to open it in the configured editor), and the status bar confirms completion

#### Scenario: Creating a dotfile while hidden files are off succeeds with a clear notice
- **WHEN** hidden files are toggled off and the user creates a file whose name starts with `.` (such as `.env`)
- **THEN** the 0-byte file is created on disk cleanly and the status bar confirms creation while noting that the file is currently hidden (`Created ".env" (hidden — press ⇧⌘. to show)`)

#### Scenario: Invalid name or existing collision keeps the creation bar open
- **WHEN** the user submits an empty or whitespace-only name, `.`, `..`, a name containing `/` or NUL, or a name that already exists (including an existing file, directory, or symbolic link) in the active pane's directory
- **THEN** no file is created on disk, the inline creation bar remains open with the user's text preserved, and a concise error message is surfaced

#### Scenario: Escape, pane switch, or row click cancels creation cleanly
- **WHEN** the user presses `Escape`, switches active panes, or clicks an entry row while the new-file editor is open
- **THEN** the inline creation bar closes without mutating the filesystem, focus returns to the pane workspace, and idle windows produce zero redraws

#### Scenario: Unreadable directory, busy operation, or modal banner prevents opening creation bar
- **WHEN** the active pane is in an error state, a conflict or permanent-delete banner is visible, or another background file operation is running and the user invokes `⌥⌘N`, `⇧F4`, or `File -> New File`
- **THEN** no inline creation bar opens and the filesystem remains unchanged
