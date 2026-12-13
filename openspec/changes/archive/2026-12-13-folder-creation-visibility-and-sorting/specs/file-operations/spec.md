# Spec Delta: file-operations

## ADDED Requirements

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
