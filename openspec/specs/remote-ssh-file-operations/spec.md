# remote-ssh-file-operations Specification

## Purpose

Defines off-UI-thread remote SSH/SFTP file mutations (inline rename, new folder creation, and confirmed permanent recursive deletion), pipelined cross-pane transfers across Local ↔ Remote and Remote ↔ Remote locations, in-memory remote clipboard support, remote in-app drag-and-drop, and remote safety and cancellation guarantees in zeropane.

## Requirements

### Requirement: Remote inline file and folder renaming
Users SHALL be able to rename the active remote pane's selected entry (excluding `..`) inline via `F2` off the UI thread over SFTP with Finder-style base-name pre-selection, pre-flight collision checking, and synchronized pane and Quick Look updates.

#### Scenario: F2 renames a remote file, directory, or symbolic link off the UI thread
- **WHEN** a non-parent entry is selected in a remote SSH pane and the user presses `F2`, enters a valid unused name, and presses `Return`
- **THEN** the inline editor closes, the entry is renamed on the remote server off the UI thread via SFTP without blocking UI input, all panes displaying that remote parent directory refresh with the renamed entry selected, any opposite-pane path or Quick Look preview targeting the renamed path updates cleanly, no entry is pushed onto the local undo stack, and the status bar confirms completion

#### Scenario: Invalid remote name or existing remote collision keeps the editor open
- **WHEN** the user submits an empty name, `.`, `..`, a name containing `/` or NUL, or a name that already exists in the remote parent directory (detected via non-following metadata lookup)
- **THEN** no remote mutation occurs, the inline rename editor remains open with the user's input preserved, and a concise error message is surfaced

#### Scenario: Remote rename failure preserves editor or reports concise error without crashing
- **WHEN** the remote server rejects a rename due to permissions, read-only filesystem, or lost connection
- **THEN** no crash occurs, broken transport sessions are evicted cleanly, and the status bar surfaces the concise SFTP or SSH error reason

### Requirement: Remote inline new folder creation
Users SHALL be able to create a new folder inside a readable remote SSH directory via `F7` or `⇧⌘N` using the inline creation editor with unique default naming, collision validation, off-thread SFTP creation, and automatic selection of the created folder.

#### Scenario: Submitting a valid name creates a remote directory off the UI thread
- **WHEN** the active pane is showing a readable remote SSH directory and the user presses `F7` or `⇧⌘N`, enters a valid unused folder name (or accepts the unique `untitled folder` default), and presses `Return`
- **THEN** the inline creation bar closes, the directory is created on the remote server off the UI thread via SFTP, all panes displaying that remote directory refresh with the newly created folder selected and scrolled into view, no entry is pushed onto the local undo stack, and the status bar confirms completion

#### Scenario: Colliding or invalid remote folder name keeps the creation bar open
- **WHEN** the user submits an invalid name or a name that already exists in the remote directory
- **THEN** no remote directory is created, the inline creation bar remains open with the user's text preserved, and a concise validation or collision error is displayed

### Requirement: Confirmed permanent deletion on remote panes
Because remote servers do not provide macOS Trash recovery, invoking delete (`F8` or `⌘⌫`) on a remote SSH pane SHALL present an inline permanent-delete confirmation banner requiring explicit confirmation (`D` or clicking `Delete Permanently`) before recursively removing entries off the UI thread, and SHALL support cooperative cancellation.

#### Scenario: F8 or Cmd+Backspace opens an inline permanent-delete confirmation banner
- **WHEN** one or more non-parent entries are selected in a remote SSH pane and the user presses `F8` or `⌘⌫` (or chooses `Delete Permanently` from the context menu) while no other operation or modal banner is active
- **THEN** no remote files are deleted immediately and a dark inline confirmation banner appears naming the target entry (or item count for multi-selection) and warning that deletion is permanent, offering `[D] Delete Permanently` and `[Esc] Cancel`

#### Scenario: Pressing Return alone does not confirm permanent remote deletion
- **WHEN** the permanent-delete confirmation banner is visible and the user presses `Return`
- **THEN** the deletion is not executed so accidental `Return` presses cannot permanently erase remote data

#### Scenario: Pressing Escape or clicking Cancel dismisses permanent deletion safely
- **WHEN** the permanent-delete confirmation banner is visible and the user presses `Escape` or clicks `Cancel`
- **THEN** the confirmation banner closes immediately, no remote files or directories are modified, and normal pane focus is restored

#### Scenario: Pressing D or clicking Delete Permanently deletes files and non-empty directories recursively
- **WHEN** the permanent-delete confirmation banner is visible and the user presses `D` or clicks `Delete Permanently`
- **THEN** the banner closes and a background worker removes the selected remote files and recursively deletes non-empty remote directories (removing child entries before parent directories) off the UI thread, refreshing affected remote panes, closing any Quick Look preview targeting a deleted entry, clearing multi-selection, and reporting a consolidated completion or partial-error summary in the status bar

#### Scenario: Deleting a remote symbolic link removes only the link itself
- **WHEN** the user confirms permanent deletion of a remote symbolic link (including a symlink pointing to a directory or a broken symlink)
- **THEN** the application removes only the symbolic link entry itself without descending into or deleting the symlink target's contents

#### Scenario: Cooperative cancellation stops recursive remote deletion safely
- **WHEN** a long-running recursive or multi-item remote deletion is in progress and the user presses `Escape` or clicks the status bar `Cancel` control
- **THEN** the worker stops promptly at the next SFTP entry boundary, leaves remaining unvisited remote entries untouched, refreshes affected panes to reflect actual server state, and reports concise cancellation feedback

### Requirement: Cross-pane transfers across Local and Remote SSH locations
Users SHALL be able to copy (`F5`) or move (`F6`) single or multi-selected entries across Local ↔ Remote, Remote ↔ Same Remote Host, and Remote A ↔ Remote B locations off the UI thread with full destination conflict resolution, live progress reporting, and cooperative cancellation.

#### Scenario: Upload local files and directories to a remote SSH pane
- **WHEN** one or more local files, directories, or `.app` bundles are selected in the active pane and the user presses `F5` (Copy) or `F6` (Move) while the opposite pane shows a readable remote SSH directory
- **THEN** the entries are uploaded recursively over SFTP off the UI thread preserving regular-file permission bits and modification timestamps where supported, reporting determinate byte progress (using bounded local pre-scan for directories), removing local sources only after a Move's remote upload finishes completely, and refreshing affected panes

#### Scenario: Download remote files and directories to a local pane
- **WHEN** one or more remote files or directories are selected in the active pane and the user presses `F5` (Copy) or `F6` (Move) while the opposite pane shows a readable local directory
- **THEN** the entries are downloaded recursively over SFTP off the UI thread preserving regular-file permission bits and modification timestamps where available, reporting determinate percentage progress for single remote files and live transferred bytes and file counts without recursive pre-scan for remote directories, removing remote sources only after a Move's local download finishes completely, and refreshing affected panes

#### Scenario: Same-host remote move uses fast server-side rename
- **WHEN** the user moves (`F6`) an entry between two distinct directories on the same SSH target with no conflict (or with `Overwrite` resolution)
- **THEN** the move executes server-side via SFTP rename (using the server's `posix-rename@openssh.com` extension when available for atomic overwrite, or safe fallback otherwise) without transferring file payload bytes over the network

#### Scenario: Same-host remote copy uses server-side copy-data when advertised and falls back transparently
- **WHEN** the user copies (`F5`) a regular file to a destination on the same SSH target
- **THEN** the worker uses the server's advertised `copy-data` SFTP extension when supported to copy bytes server-side without network payload round trips, and falls back transparently to pipelined SFTP stream copying when the server does not advertise or rejects `copy-data`

#### Scenario: Cross-host remote transfer streams directly between two SSH hosts
- **WHEN** the left and right panes are connected to two different SSH targets and the user copies (`F5`) or moves (`F6`) entries between them
- **THEN** the worker streams file data in bounded memory buffers directly from source SFTP to destination SFTP without creating temporary local copies on disk, prevents lock deadlocks across distinct host sessions, removes source entries only after a Move completes 100%, and refreshes affected panes

#### Scenario: Symbolic links are preserved without dereferencing during cross-pane copies
- **WHEN** a local or remote symbolic link is copied across panes (Local ↔ Remote or Remote ↔ Remote)
- **THEN** the worker reads the symlink target path without following it and recreates a symbolic link with that target path at the destination (while special non-regular files such as FIFOs or sockets are safely refused without hanging)

#### Scenario: Remote destination conflicts use the shared inline conflict banner
- **WHEN** a transfer targeting a remote directory encounters an existing entry with the same name
- **THEN** the inline conflict banner opens offering `Keep Both` (auto-renaming with a unique macOS-style sibling name checked against the remote directory), `Overwrite` (disabled on same-directory self-copies), `Skip` and `Apply to All` (for multi-item batches), and `Cancel`

### Requirement: Safe overwrite staging and cancellation cleanup for remote transfers
Remote transfers SHALL protect existing destination files during `Overwrite`, remove incomplete destination artifacts on cooperative `Escape` cancellation, and preserve source entries whenever a cross-boundary Move fails or is cancelled.

#### Scenario: Overwriting an existing remote file uses temporary staging before replacement
- **WHEN** the user resolves a remote destination conflict with `Overwrite` and the upload or remote copy fails or is cancelled mid-transfer
- **THEN** the worker writes incoming data into a hidden temporary staging path in the destination directory before replacing the target, cleans up the staging artifact on error or cancellation, and leaves the pre-existing remote destination intact

#### Scenario: Cancelling a fresh remote upload, download, or copy cleans up partial artifacts
- **WHEN** the user cancels an active fresh upload, download, or remote-to-remote copy via `Escape` or the status bar `Cancel` control
- **THEN** the worker stops promptly at the next SFTP chunk or entry boundary, closes open remote file handles cleanly, removes incomplete destination files or partially created destination directories, leaves source entries intact, and refreshes affected panes

#### Scenario: Cancelling or failing a cross-boundary Move preserves all source entries
- **WHEN** a Local ↔ Remote or cross-host Remote A ↔ Remote B Move fails or is cancelled before its copy phase finishes completely
- **THEN** no source files or directories are removed and the status bar reports the error or cancellation cleanly

### Requirement: Remote clipboard and in-app drag-and-drop
Users SHALL be able to copy and paste files via `⌘C` / `⌘V` / `⌥⌘V` and perform in-app mouse drag-and-drop across any combination of local and remote panes following macOS Finder volume and modifier conventions.

#### Scenario: Paste local macOS clipboard files into a remote SSH pane
- **WHEN** the macOS system clipboard contains one or more local file URLs and the user presses `⌘V` (Paste) or `⌥⌘V` (Move Items Here) while a readable remote SSH pane is active
- **THEN** the local files are uploaded into the remote pane's current directory off the UI thread (copying for `⌘V`, moving for `⌥⌘V`) with full conflict handling, progress reporting, and cancellation support

#### Scenario: Copy remote entries with Cmd+C and paste into any local or remote pane
- **WHEN** one or more non-parent entries are selected in a remote SSH pane and the user presses `⌘C`
- **THEN** zeropane stores those remote locations in an in-memory remote clipboard slot and confirms the copy in the status bar, so pressing `⌘V` or `⌥⌘V` in any readable local or remote pane copies or moves those remote entries into that active pane (while a subsequent local `⌘C` or newer macOS clipboard file selection cleanly takes precedence)

#### Scenario: In-app drag-and-drop resolves Move vs Copy consistently across remote panes
- **WHEN** the user drags one or more non-parent entries from a local or remote pane onto a valid pane background, regular directory row, or `..` row in a local or remote pane
- **THEN** dropping without modifiers defaults to `Move` when source and destination share the exact same SSH target and defaults to `Copy` for Local ↔ Remote or different SSH hosts, holding `⌥ Option` forces `Copy`, holding `⌘ Command` forces `Move`, holding both `⌥+⌘` resolves safely to `Copy`, and self/descendant or same-directory drops are rejected cleanly

#### Scenario: Remote panes do not hand off to external macOS drag-out
- **WHEN** an in-app drag started from a remote SSH pane moves outside the zeropane window boundary
- **THEN** no native macOS `NSDraggingSession` external drag-out is initiated and the drag ends cleanly without mutating files or crashing

### Requirement: Remote operations remain excluded from local undo history
Remote SSH mutations and transfers involving any remote location SHALL NOT push entries onto the local in-memory Undo/Redo stack (`⌘Z` / `⇧⌘Z`), while local-to-local undo history remains intact and unaffected.

#### Scenario: Completing a remote rename, new folder, move, or delete leaves local undo stack unchanged
- **WHEN** the user completes a remote rename, remote new folder creation, remote permanent deletion, or a transfer where either source or destination is remote
- **THEN** no remote entry is added to `undo_stack` (and local `redo_stack` is not populated with remote operations), while existing local-only undo entries remain safe to execute when appropriate

### Requirement: Recursive remote transfers stay inside the chosen destination
Recursive downloads, remote-to-remote copies and moves, and recursive remote deletions SHALL only create, write, or remove entries inside the user-selected source or destination tree. An entry name from the server SHALL never redirect an operation to an absolute path or outside that tree.

#### Scenario: Downloading a folder with a traversal entry name writes nothing outside the destination
- **WHEN** the user downloads a remote folder and the server reports a child entry named `../../outside.txt` or `/Users/me/.zshrc`
- **THEN** the transfer fails with a concise invalid-entry-name error, no file is created or modified outside the chosen local destination, partially created destination artifacts are cleaned up as for any failed transfer, and a Move keeps all source entries

#### Scenario: Remote-to-remote copy with a traversal entry name writes nothing outside the destination
- **WHEN** the user copies a folder from one SSH location to another and the source server reports a child entry whose name contains `/` or equals `..`
- **THEN** the transfer fails with a concise invalid-entry-name error and no entry is created or modified outside the chosen destination directory on the destination host

#### Scenario: Recursive remote deletion never removes entries outside the selected folder
- **WHEN** the user permanently deletes a remote folder and the server reports a child entry whose name contains `/` or equals `..`
- **THEN** the deletion stops with a concise invalid-entry-name error and no entry outside the selected folder is removed

### Requirement: Remote transfers never write through pre-existing destination entries
Every file a remote download or remote-to-remote copy writes SHALL be newly created at its destination path. If a file or symbolic link already exists at that path, the transfer of that entry SHALL fail instead of truncating, overwriting, or following it. Overwrites chosen by the user SHALL continue to go through temporary staging.

#### Scenario: Duplicate name planted as a symlink is not written through on download
- **WHEN** a remote folder being downloaded lists the same entry name twice, first as a symbolic link pointing at an existing local file and then as a regular file
- **THEN** the transfer fails on the second entry, and the file the symbolic link points to keeps its original contents

#### Scenario: Duplicate name planted as a symlink is not written through on a remote-to-remote copy
- **WHEN** a remote folder being copied to another SSH location lists the same entry name twice, first as a symbolic link and then as a regular file
- **THEN** the transfer fails on the second entry, and no data is written through the symbolic link on the destination host

#### Scenario: User-chosen Overwrite still replaces the existing destination
- **WHEN** the user resolves a download or remote copy conflict with `Overwrite`
- **THEN** the incoming entry is written into a fresh temporary staging path and then replaces the existing destination, exactly as before this change

### Requirement: Remote inline new empty file creation
Users SHALL be able to create a new empty regular file inside a readable remote SSH directory via `⌥⌘N`, `⇧F4`, `File -> New File`, or the pane background context menu using the inline creation editor with empty initial text, collision validation, exclusive off-thread SFTP creation, and automatic selection of the created file without pushing onto local undo history.

#### Scenario: Submitting a valid name creates an empty remote file off the UI thread
- **WHEN** the active pane is showing a readable remote SSH directory and the user presses `⌥⌘N` or `⇧F4` (or chooses `File -> New File` or `New File…`), enters a valid unused file name (such as `.env` or `notes.md`), and presses `Return`
- **THEN** the inline creation bar closes, a 0-byte regular file is created exclusively on the remote server off the UI thread via SFTP without overwriting any existing entry, all panes displaying that remote directory refresh with the newly created file selected and scrolled into view, no entry is pushed onto the local undo stack, and the status bar confirms completion (or displays the hidden-file notice if hidden files are off and the name starts with `.`)

#### Scenario: Colliding or invalid remote file name keeps the creation bar open
- **WHEN** the user submits an empty or invalid name or a name that already exists in the remote directory
- **THEN** no remote file is created, the inline creation bar remains open with the user's text preserved, and a concise validation or collision error is displayed

#### Scenario: Remote file creation failure reports a concise error without crashing
- **WHEN** the remote server rejects exclusive file creation due to permissions, a race collision, read-only filesystem, or lost connection
- **THEN** no crash occurs, broken transport sessions are evicted cleanly, and the status bar surfaces the concise SFTP or SSH error reason
