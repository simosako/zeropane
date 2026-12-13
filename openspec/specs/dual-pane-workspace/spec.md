# dual-pane-workspace Specification

## Purpose

Defines the dual-pane macOS application shell, dark visual layout, active pane focus model, and persistent top/bottom chrome that anchor all file management workflows in zeropane.

## Requirements

### Requirement: Dual-pane dark workspace layout
The application SHALL present a dark-themed macOS window divided into a top navigation header, two equal-width side-by-side file panes (left and right), and a bottom status bar aligned with `design/mock.jpg`.

#### Scenario: Initial window presentation
- **WHEN** the application launches on macOS
- **THEN** the window renders with a dark appearance, a top header displaying the active pane's directory title and path, evenly split left and right panes separated by a subtle divider, and a bottom status bar showing item counts and keyboard shortcut hints

#### Scenario: Window resize responsiveness
- **WHEN** the user resizes the application window
- **THEN** the left and right panes SHALL remain proportionally split and fill the available viewport height without clipping the top header or bottom status bar

### Requirement: Active pane focus switching
The application SHALL maintain exactly one active pane (left or right) at any time and SHALL clearly distinguish the active pane's selection highlight from the inactive pane.

#### Scenario: Switch active pane with Tab
- **WHEN** the left pane is active and the user presses `Tab`
- **THEN** the right pane becomes the active pane and subsequent keyboard navigation applies to the right pane

#### Scenario: Switch back to left pane with Tab
- **WHEN** the right pane is active and the user presses `Tab`
- **THEN** the left pane becomes the active pane and subsequent keyboard navigation applies to the left pane

#### Scenario: Switch active pane with Tab while Quick Look is open
- **WHEN** Quick Look preview mode is displaying in the opposite pane and the user presses `Tab`
- **THEN** Quick Look preview mode closes first, restoring the opposite pane's directory listing, and focus switches to that pane

#### Scenario: Activate pane by clicking
- **WHEN** the user clicks inside the inactive pane
- **THEN** that pane becomes the active pane immediately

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
