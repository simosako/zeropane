# Spec Delta

## ADDED Requirements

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

## MODIFIED Requirements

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
