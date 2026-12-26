## ADDED Requirements

### Requirement: Bounded in-memory undo and redo for reversible file operations
Users SHALL be able to undo (`⌘Z` or `Edit -> Undo`) and redo (`⇧⌘Z` or `Edit -> Redo`) recent reversible file operations—single and batch moves (excluding overwritten items), inline renames, and empty newly created folders—off the UI thread using bounded in-memory history stacks without interfering with native text editing undo/redo in focused text inputs.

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

#### Scenario: New mutating file operation clears redo history and enforces history cap
- **WHEN** the user undoes an operation and then completes a new mutating file operation (move, rename, new folder, copy, or move to Trash)
- **THEN** the redo stack is cleared while the undo stack remains bounded to at most 50 in-memory entries (evicting the oldest entry when exceeded) and is discarded when the application exits

#### Scenario: Focused text inputs retain native text undo and redo
- **WHEN** an inline text input (inline rename, new folder, path editor, or quick filter) has keyboard focus and the user presses `⌘Z` or `⇧⌘Z`
- **THEN** the shortcut applies to the focused text input rather than triggering file-operation undo or redo

#### Scenario: Empty undo or redo stack reports a concise notice without mutating files
- **WHEN** the user presses `⌘Z` with an empty undo stack or `⇧⌘Z` with an empty redo stack (and no text input or modal is active)
- **THEN** no filesystem mutation occurs and the status bar displays a concise notice (`Nothing to undo` or `Nothing to redo`)

#### Scenario: Native Edit menu dynamically disables unavailable Undo/Redo and shows Finder-style titles
- **WHEN** the user opens the macOS `Edit` menu with no inline text field focused
- **THEN** `Edit -> Undo` and `Edit -> Redo` are disabled (greyed out with default `"Undo"` / `"Redo"` titles) whenever their respective stack is empty, a background file operation is running, or a modal overlay (conflict banner, bookmarks popover, or terminal picker) is open, and when available they are enabled with Finder-style action titles (such as `Undo Move "notes.md"`, `Undo Move 3 items`, `Undo Rename "report.md"`, or `Undo New Folder "Archive"`)

#### Scenario: Native Edit menu switches to text-field undo/redo validation while editing text
- **WHEN** an inline text field (inline rename, new folder, path editor, or quick filter) has keyboard focus and the user opens the macOS `Edit` menu
- **THEN** `Edit -> Undo` and `Edit -> Redo` reset to default `"Undo"` / `"Redo"` titles and reflect the focused text field's own edit history rather than the file-operation history stacks

### Requirement: Non-destructive safety guards and failure retention for undo and redo
Undo and redo execution SHALL never silently overwrite existing entries, auto-rename colliding targets, create missing parent directories, or remove non-empty folders, and SHALL classify failures so unrecoverable entries do not block older history while retryable entries remain available to retry.

#### Scenario: Destination collision refuses safely and retains the entry for retry
- **WHEN** the user invokes `⌘Z` or `⇧⌘Z` for a move, rename, or folder creation whose target path is already occupied by a distinct existing entry
- **THEN** no files are overwritten or auto-renamed, the status bar reports the collision concisely, and the history entry remains at the top of the stack so the user can resolve the collision and retry

#### Scenario: Non-empty folder refuses removal and retains the undo entry
- **WHEN** the user creates a new folder, places one or more items inside it, and then presses `⌘Z`
- **THEN** the folder and its contents remain untouched, the status bar reports that the folder is not empty, and the undo entry remains on the stack

#### Scenario: Unrecoverable external deletion drops the stale entry from history
- **WHEN** the user invokes `⌘Z` or `⇧⌘Z` after the source entry or required target parent directory was externally deleted or moved away
- **THEN** no filesystem mutation occurs, the status bar reports the error concisely, and the unrecoverable entry is removed from the stack so earlier valid history entries remain reachable

#### Scenario: Partially succeeding batch move updates opposite stack accurately
- **WHEN** undoing or redoing a multi-item batch move succeeds for some entries and fails for others (due to external changes or destination collisions)
- **THEN** the actually moved subset is pushed onto the opposite stack (redo or undo), affected panes refresh, and the status bar displays a consolidated summary reporting both completed and failed counts

#### Scenario: Undo and redo are guarded against concurrent operations and modal overlays
- **WHEN** another background file operation is in progress or a conflict banner or popover is open and the user presses `⌘Z` or `⇧⌘Z`
- **THEN** no overlapping undo or redo operation starts and active modals or transfers remain undisturbed
