# Spec Delta

## MODIFIED Requirements

### Requirement: Bottom status bar reflects active pane and editing context
The bottom status bar SHALL reflect the currently active pane's item count and selected item metadata alongside macOS-consistent shortcut hints (switching delete hint wording to `Delete` on remote SSH panes, and showing read-only browsing plus Copy extraction hints when the active pane is inside a virtual `.zip` archive), and SHALL switch its shortcut hints and error display contextually while inline direct path editing is active.

#### Scenario: Status updates on pane switch
- **WHEN** the user switches the active pane from left to right
- **THEN** the bottom status bar updates to the right pane's item count and selected entry size, and the right pane header displays the active focus indicator

#### Scenario: Status bar includes Quick Look shortcut hint
- **WHEN** the workspace renders the bottom status bar in normal browsing mode
- **THEN** the shortcut hints include `[Space] Quick Look` alongside `[Tab] Switch Pane` and other active navigation shortcuts

#### Scenario: Status bar includes file operation shortcut hints
- **WHEN** the workspace renders the bottom status bar in normal browsing mode
- **THEN** the shortcut hints include `[F5] Copy`, `[F6] Move`, and `[F8 / ⌘⌫] Trash` when the active pane is local, `[F8 / ⌘⌫] Delete` when the active pane is a remote SSH pane, and read-only extraction hints (`Read-only ZIP` alongside `[Tab] Switch Pane`, `[Space] Quick Look`, `[F5] Copy`, and `[Backspace] Exit / Up`) without archive-mutating hints (`[F2]`, `[F6]`, `[F7]`, `[F8]`) when the active pane is inside a virtual `.zip` archive

#### Scenario: Status bar displays path-editing hints and validation errors during direct path input
- **WHEN** inline direct path editing is active in either pane header
- **THEN** the bottom status bar displays `[Return] Go   [Esc] Cancel` in its shortcut hints region (restoring the normal workspace shortcut hints once path editing closes), and displays any path validation error in error text color in the status summary area

#### Scenario: macOS standard shortcuts remain preserved
- **WHEN** the user invokes standard macOS window or application shortcuts (`⌘Q`, `⌘W`, `⌘M`, `⌘H`)
- **THEN** the application SHALL honor native macOS behavior rather than repurposing those shortcuts for file operations
