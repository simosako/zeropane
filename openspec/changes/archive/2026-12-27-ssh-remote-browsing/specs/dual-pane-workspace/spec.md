# Spec Delta: dual-pane-workspace

## ADDED Requirements

### Requirement: Connect to Server titlebar trigger, popover overlay, and Go menu integration
The workspace SHALL keep its dual-pane layout free of permanent sidebars by providing a compact titlebar trigger button and `Go -> Connect to Server…` (`⌘K`) menu action that open an anchored dark Connect to Server popover overlay for SSH host selection, direct URI input, and active session disconnection.

#### Scenario: Titlebar trigger or Cmd+K opens an anchored dark Connect to Server popover
- **WHEN** the user clicks the compact titlebar `SSH` trigger button, chooses `Go -> Connect to Server…`, or presses `⌘K` while no conflict banner is active
- **THEN** a dark floating popover overlay opens anchored below the trailing titlebar controls with a focused target/filter input, discovered `~/.ssh/config` hosts (loaded off the UI thread on demand), and any active SSH sessions with `Disconnect` controls, while both panes remain intact underneath

#### Scenario: Opening Connect to Server coordinates cleanly with inline editors and other popovers
- **WHEN** the user opens the Connect to Server popover while an inline path-jump, rename, new-folder input, empty quick-filter bar, Bookmarks popover, or Terminal App picker is open
- **THEN** the conflicting editor or popover closes cleanly before the Connect to Server popover opens, and while it is open normal pane navigation and type-ahead keys are intercepted by the popover

#### Scenario: macOS Go menu exposes Connect to Server cleanly without duplicating standard menus
- **WHEN** the application builds its macOS menu bar alongside standard menus and existing `Go` menu actions
- **THEN** the `Go` menu includes `Connect to Server…` with key equivalent `⌘K` (`keys_first`) without duplicating any standard macOS menu items

## MODIFIED Requirements

### Requirement: macOS window-closed standby lifecycle
Closing the zeropane window (`⌘W` or window close button) SHALL keep the application alive in macOS standby so Dock right-click bookmark actions, Dock icon clicks, and `File -> New Window` (`⌘N`) can reopen the window immediately, while releasing GPU resources, cancelling any in-flight directory size calculations, terminating active SSH/SFTP sessions, and stopping filesystem watchers until the window is reopened and exiting cleanly on explicit Quit (`⌘Q` or Dock Quit).

#### Scenario: Closing the window enters low-resource standby
- **WHEN** the user closes the zeropane window via `⌘W` or the red close button
- **THEN** the application flushes persisted state, cancels any active pane or Quick Look directory size calculations, terminates all active SSH/SFTP sessions cleanly, stops FSEvents directory watching, releases GPU rendering resources, and stays running with zero idle redraws while continuing to serve the native macOS Dock menu

#### Scenario: Reopening via Dock icon or File -> New Window restores window and live watching
- **WHEN** the window is closed in standby and the user clicks the Dock icon or chooses `File -> New Window` (`⌘N`)
- **THEN** the window reopens and activates with the previous left and right pane locations restored, restarts FSEvents watching for local panes, and quietly refreshes both panes (reconnecting remote panes on demand off the UI thread when applicable) so any external changes made while closed are reflected

#### Scenario: Reopening via Dock bookmark restores right pane watching and opens target in left pane
- **WHEN** the window is closed in standby and the user picks a directory from the Dock right-click menu
- **THEN** the window reopens and activates, restarts FSEvents watching for local panes, quietly refreshes the right pane, and loads the selected local directory in the left pane as the active pane

#### Scenario: Explicit Quit terminates the application cleanly
- **WHEN** the user invokes `⌘Q` or chooses Quit from the application or Dock menu (whether the window is open or closed in standby)
- **THEN** the application cancels any active directory size calculations, terminates all active SSH/SFTP sessions cleanly, stops any active directory watchers, flushes persisted state, and terminates cleanly
