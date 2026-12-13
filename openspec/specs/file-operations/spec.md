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
Users SHALL be able to copy selected files to the macOS clipboard (`⌘C`) and paste-copy (`⌘V`) or paste-move (`⌥⌘V`) clipboard file paths into the active pane's current directory.

#### Scenario: Copy selected entry to macOS clipboard with Cmd+C
- **WHEN** a file, directory, or `.app` bundle is selected in the active pane and the user presses `⌘C`
- **THEN** the entry's file URL is written to the macOS clipboard so it can be pasted in zeropane or macOS Finder, and the status bar confirms the clipboard copy

#### Scenario: Paste-copy clipboard files with Cmd+V
- **WHEN** the macOS clipboard contains one or more file paths and the user presses `⌘V`
- **THEN** those entries are copied into the active pane's current directory off the UI thread and affected panes refresh upon completion

#### Scenario: Paste-move clipboard files with Option+Cmd+V
- **WHEN** the macOS clipboard contains one or more file paths and the user presses `⌥⌘V`
- **THEN** those entries are moved into the active pane's current directory off the UI thread and affected panes refresh upon completion

#### Scenario: Pasting with no files on the clipboard
- **WHEN** the user presses `⌘V` or `⌥⌘V` while the clipboard holds no file paths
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
