# Spec Delta

## MODIFIED Requirements

### Requirement: Top bar and bottom status bar reflect active pane
The top header bar and bottom status bar SHALL reflect the currently active pane's directory, item count, and selected item metadata, while displaying macOS-consistent shortcut hints.

#### Scenario: Status updates on pane switch
- **WHEN** the user switches the active pane from left to right
- **THEN** the top path indicator updates to the right pane's current directory and the bottom status bar updates to the right pane's item count and selected entry size

#### Scenario: Status bar includes Quick Look shortcut hint
- **WHEN** the workspace renders the bottom status bar
- **THEN** the shortcut hints include `[Space] Quick Look` alongside `[Tab] Switch Pane` and other active navigation shortcuts

#### Scenario: Status bar includes file operation shortcut hints
- **WHEN** the workspace renders the bottom status bar
- **THEN** the shortcut hints include `[F5] Copy`, `[F6] Move`, and `[F8 / ⌘⌫] Trash` alongside `[Tab] Switch Pane` and `[Space] Quick Look`

#### Scenario: macOS standard shortcuts remain preserved
- **WHEN** the user invokes standard macOS window or application shortcuts (`⌘Q`, `⌘W`, `⌘M`, `⌘H`)
- **THEN** the application SHALL honor native macOS behavior rather than repurposing those shortcuts for file operations
