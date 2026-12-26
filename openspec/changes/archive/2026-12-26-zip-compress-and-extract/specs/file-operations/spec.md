## ADDED Requirements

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
Users SHALL be able to extract a selected `.zip` archive in the active pane off the UI thread using temporary staging, Archive Utility-style smart unwrapping, non-destructive unique naming on collision, and clear handling of empty, corrupt, or password-protected archives without altering `Enter` or double-click native `open_path` behavior.

#### Scenario: Extract a .zip archive containing a single top-level directory or file
- **WHEN** a single `.zip` file whose archive root contains exactly one non-`__MACOSX` entry (a single directory or a single file) is selected and the user invokes Extract (via context menu `Extract` or `File -> Extract`)
- **THEN** the entry is extracted directly into the active pane's current directory (preventing redundant `folder/folder` nesting) off the UI thread, affected panes refresh with the extracted entry selected and scrolled into view, the redo stack clears without pushing onto the undo stack, and the status bar confirms completion

#### Scenario: Extract a .zip archive containing multiple top-level entries into a wrapper folder
- **WHEN** a single `.zip` file whose archive root contains 2 or more non-`__MACOSX` entries is selected and the user invokes Extract
- **THEN** all extracted entries are placed inside a single folder named after the archive stem (stripping `.zip` case-insensitively) in the active pane's current directory so loose files are not scattered into the pane, affected panes refresh with that wrapper folder selected, and the status bar confirms completion

#### Scenario: Extraction auto-renames colliding targets non-destructively
- **WHEN** extracting a `.zip` archive whose unwrapped single entry or wrapper folder name already exists in the active pane's current directory
- **THEN** extraction moves the staged result into the next unused macOS-style sibling name (such as `project 2` or `report 2.pdf`), leaving the pre-existing entry completely untouched

#### Scenario: Empty or password-protected or corrupt .zip archives fail cleanly without partial output
- **WHEN** the user invokes Extract on an empty `.zip` archive, a password-protected encrypted `.zip` archive, or a corrupt/invalid `.zip` file
- **THEN** the worker never blocks waiting for interactive terminal input, removes all temporary staging artifacts, leaves existing files untouched, and displays a concise notice or error in the status bar (noting empty archives or unsupported password-protected archives)

#### Scenario: Extract requires a single selected .zip file and keeps Enter native
- **WHEN** the user invokes `File -> Extract` while a non-`.zip` item, `..`, directory, or multi-selection is selected, OR presses `Enter` / double-clicks a `.zip` file
- **THEN** `File -> Extract` refuses safely with a concise notice without mutating disk state, and `Enter` / double-click continues opening the `.zip` file via macOS native `open_path`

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

## MODIFIED Requirements

### Requirement: Context menu execution of single and batch file operations
Native macOS context menus on entry rows and pane backgrounds SHALL invoke existing off-thread single-item, batch, archive, clipboard, and folder-creation workflows cleanly while disabling mutating actions during busy operations or active conflicts.

#### Scenario: Single-entry context menu runs Open, Quick Look, Rename, Copy, Move, and Trash
- **WHEN** the user right-clicks a single real entry (file, directory, or `.app` bundle) and picks `Open`, `Quick Look` / `Close Quick Look`, `Rename`, `Copy to Opposite Pane`, `Move to Opposite Pane`, `Copy`, or `Move to Trash`
- **THEN** the corresponding workspace or off-thread file operation executes with the same validation, conflict handling, Quick Look synchronization, and status feedback as its keyboard shortcut

#### Scenario: Single-entry context menu offers Compress for non-zip entries and Extract for .zip files
- **WHEN** the user right-clicks a single real entry (file, directory, or `.app` bundle)
- **THEN** the context menu offers `Extract` when the entry is a `.zip` file (or `Compress "<name>"` for non-`.zip` entries) and runs the corresponding off-thread archive operation when selected

#### Scenario: Multi-selection context menu runs batch Copy, Move, Clipboard Copy, Trash, and Clear Selection
- **WHEN** 2 or more entries are multi-selected and the user right-clicks one of the selected rows and picks `Copy N Items to Opposite Pane`, `Move N Items to Opposite Pane`, `Copy N Items`, `Move N Items to Trash`, or `Clear Selection`
- **THEN** the chosen batch operation acts on all selected non-parent entries in display order off the UI thread (or clears the multi-selection cleanly) with consolidated status feedback

#### Scenario: Multi-selection context menu offers Compress N Items
- **WHEN** 2 or more entries are multi-selected and the user right-clicks one of the selected rows and picks `Compress N Items`
- **THEN** all selected non-parent entries are compressed together into a single `Archive.zip` (or next unique sibling name) in the active pane off the UI thread

#### Scenario: Pane background context menu enables Paste and Move Items Here on demand
- **WHEN** the user right-clicks empty space in a readable pane while the macOS clipboard contains file URLs (or while the clipboard contains no file URLs)
- **THEN** the menu inspects the clipboard on demand without background polling, enabling `Paste` and `Move Items Here` with item counts when clipboard files are present (and disabling them cleanly when none are present)

#### Scenario: Busy operations or active conflict banners disable mutating context menu items
- **WHEN** a background file operation is running or an inline conflict banner is open and the user opens a row or pane context menu
- **THEN** mutating actions (`Rename`, `Copy to Opposite Pane`, `Move to Opposite Pane`, `Compress "<name>"`, `Compress N Items`, `Extract`, `Move to Trash`, `New Folder…`, `Paste`, `Move Items Here`) are disabled in the menu so overlapping mutations cannot start
