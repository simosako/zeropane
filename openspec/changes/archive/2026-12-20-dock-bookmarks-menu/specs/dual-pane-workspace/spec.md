## ADDED Requirements

### Requirement: macOS Dock bookmarks menu
The application SHALL populate the native macOS Dock right-click menu with available built-in Quick Access locations (`Home`, `Desktop`, `Documents`, `Downloads`, `Applications`, `Volumes`) followed by a separator (when user bookmarks exist) and all user-registered bookmarks, keeping the Dock menu synchronized as bookmarks change and opening any picked location into the left pane while bringing the window to the front.

#### Scenario: Dock menu lists Quick Access and user bookmarks with unique disambiguated titles
- **WHEN** the application builds its native macOS menus with built-in Quick Access folders and user bookmarks present
- **THEN** the Dock menu includes each existing Quick Access folder in standard order (`Home`, `Desktop`, `Documents`, `Downloads`, `Applications`, `Volumes`), followed by a separator and each user bookmark in saved order, using folder display names and falling back to home-abbreviated paths (`~/...`) whenever two Dock entries would otherwise share the same title, while preserving all standard macOS menu bar items without duplication

#### Scenario: Dock menu omits trailing separator when no user bookmarks are saved
- **WHEN** the application builds its native macOS Dock menu with zero user-registered bookmarks
- **THEN** the Dock menu displays only the available Quick Access entries with no trailing separator

#### Scenario: Selecting a Dock bookmark opens it in the left pane and activates the window
- **WHEN** the user picks a Quick Access or user bookmark entry from the macOS Dock menu while no file transfer or conflict prompt is active
- **THEN** the application brings the zeropane window to the front (restoring it if minimized or reopening it if closed), closes any active popover, inline editor, empty filter bar, or left-pane Quick Look preview, activates the left pane, and navigates the left pane to the chosen directory while preserving the right pane's directory and state

#### Scenario: Selecting a Dock bookmark during an active transfer or conflict prompt preserves safety
- **WHEN** the user picks a Dock bookmark entry while a file transfer or destination conflict prompt is active
- **THEN** the application brings the zeropane window to the front without disrupting the active transfer or conflict prompt and displays a concise status notice when appropriate

#### Scenario: Selecting a missing or unreadable Dock bookmark handles errors gracefully
- **WHEN** the user picks a Dock bookmark whose target directory no longer exists on disk
- **THEN** the application brings the window to the front without crashing, leaves the current pane directory intact, and reports a concise missing-folder status notice

#### Scenario: Adding or removing user bookmarks updates the Dock menu dynamically
- **WHEN** the user adds or removes a bookmark via `⌘D` or the Bookmarks popover
- **THEN** the macOS Dock menu updates immediately to reflect the new bookmark list without losing any menu bar items or requiring an application restart

### Requirement: macOS window-closed standby lifecycle
Closing the zeropane window (`⌘W` or window close button) SHALL keep the application alive in macOS standby so Dock right-click bookmark actions, Dock icon clicks, and `File -> New Window` (`⌘N`) can reopen the window immediately, while releasing GPU resources and stopping filesystem watchers until the window is reopened and exiting cleanly on explicit Quit (`⌘Q` or Dock Quit).

#### Scenario: Closing the window enters low-resource standby
- **WHEN** the user closes the zeropane window via `⌘W` or the red close button
- **THEN** the application flushes persisted state, stops FSEvents directory watching, releases GPU rendering resources, and stays running with zero idle redraws while continuing to serve the native macOS Dock menu

#### Scenario: Reopening via Dock icon or File -> New Window restores window and live watching
- **WHEN** the window is closed in standby and the user clicks the Dock icon or chooses `File -> New Window` (`⌘N`)
- **THEN** the window reopens and activates with the previous left and right directories restored, restarts FSEvents watching, and quietly refreshes both panes so any external filesystem changes made while closed are reflected

#### Scenario: Reopening via Dock bookmark restores right pane watching and opens target in left pane
- **WHEN** the window is closed in standby and the user picks a directory from the Dock right-click menu
- **THEN** the window reopens and activates, restarts FSEvents watching, quietly refreshes the right pane, and loads the selected directory in the left pane as the active pane

#### Scenario: Explicit Quit terminates the application cleanly
- **WHEN** the user invokes `⌘Q` or chooses Quit from the application or Dock menu (whether the window is open or closed in standby)
- **THEN** the application stops any active directory watchers, flushes persisted state, and terminates cleanly
