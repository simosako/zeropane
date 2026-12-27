# Spec Delta

## ADDED Requirements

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
