# Spec Delta

## MODIFIED Requirements

### Requirement: Bottom status bar reflects active pane and editing context
The bottom status bar SHALL reflect the currently active pane's item count and selected item metadata alongside macOS-consistent shortcut hints (switching delete hint wording to `Delete` on remote SSH panes, and showing read-only browsing hints when the active pane is inside a virtual `.zip` archive), and SHALL switch its shortcut hints and error display contextually while inline direct path editing is active.

#### Scenario: Status updates on pane switch
- **WHEN** the user switches the active pane from left to right
- **THEN** the bottom status bar updates to the right pane's item count and selected entry size, and the right pane header displays the active focus indicator

#### Scenario: Status bar includes Quick Look shortcut hint
- **WHEN** the workspace renders the bottom status bar in normal browsing mode
- **THEN** the shortcut hints include `[Space] Quick Look` alongside `[Tab] Switch Pane` and other active navigation shortcuts

#### Scenario: Status bar includes file operation shortcut hints
- **WHEN** the workspace renders the bottom status bar in normal browsing mode
- **THEN** the shortcut hints include `[F5] Copy`, `[F6] Move`, and `[F8 / ⌘⌫] Trash` when the active pane is local, `[F8 / ⌘⌫] Delete` when the active pane is a remote SSH pane, and read-only browsing hints (such as `Read-only ZIP` alongside `[Tab] Switch Pane`, `[Space] Quick Look`, and `[Backspace] Exit/Up`) without unsupported mutating hints when the active pane is inside a virtual `.zip` archive

#### Scenario: Status bar displays path-editing hints and validation errors during direct path input
- **WHEN** inline direct path editing is active in either pane header
- **THEN** the bottom status bar displays `[Return] Go   [Esc] Cancel` in its shortcut hints region (restoring the normal workspace shortcut hints once path editing closes), and displays any path validation error in error text color in the status summary area

#### Scenario: macOS standard shortcuts remain preserved
- **WHEN** the user invokes standard macOS window or application shortcuts (`⌘Q`, `⌘W`, `⌘M`, `⌘H`)
- **THEN** the application SHALL honor native macOS behavior rather than repurposing those shortcuts for file operations

### Requirement: macOS window-closed standby lifecycle
Closing the zeropane window (`⌘W` or close button) SHALL keep the app alive in low-resource macOS standby for Dock and `File -> New Window` (`⌘N`) reopening—releasing GPU resources, cancelling size calculations, terminating SSH sessions, clearing cached `.zip` archive indexes, and stopping watchers until reopened—and exit cleanly on explicit Quit (`⌘Q`).

#### Scenario: Closing the window enters low-resource standby
- **WHEN** the user closes the zeropane window via `⌘W` or the red close button
- **THEN** the application flushes persisted state, cancels any active pane or Quick Look directory size calculations, terminates all active SSH/SFTP sessions cleanly, drops cached `.zip` virtual archive indexes, stops FSEvents directory watching, releases GPU rendering resources, and stays running with zero idle redraws while continuing to serve the native macOS Dock menu

#### Scenario: Reopening via Dock icon or File -> New Window restores window and live watching
- **WHEN** the window is closed in standby and the user clicks the Dock icon or chooses `File -> New Window` (`⌘N`)
- **THEN** the window reopens and activates with the previous left and right pane locations restored, restarts FSEvents watching for local and virtual `.zip` panes, and quietly refreshes both panes (reconnecting remote panes or re-indexing `.zip` archives on demand off the UI thread when applicable) so any external changes made while closed are reflected

#### Scenario: Reopening via Dock bookmark restores right pane watching and opens target in left pane
- **WHEN** the window is closed in standby and the user picks a directory from the Dock right-click menu
- **THEN** the window reopens and activates, restarts FSEvents watching for local and virtual `.zip` panes, quietly refreshes the right pane, and loads the selected local directory in the left pane as the active pane

#### Scenario: Explicit Quit terminates the application cleanly
- **WHEN** the user invokes `⌘Q` or chooses Quit from the application or Dock menu (whether the window is open or closed in standby)
- **THEN** the application cancels any active directory size calculations, terminates all active SSH/SFTP sessions cleanly, drops cached `.zip` virtual archive indexes, stops any active directory watchers, flushes persisted state, and terminates cleanly
