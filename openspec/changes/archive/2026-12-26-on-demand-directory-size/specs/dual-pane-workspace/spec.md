## ADDED Requirements

### Requirement: Status bar directory total and on-demand size calculation progress
The bottom status bar SHALL display the active pane's calculated current-directory total size once computed (independently per pane) and SHALL display a delayed, throttled live calculation readout with a clickable `Cancel (Esc)` control during long-running pane size calculations without blocking mutating file operations or producing idle redraws once settled.

#### Scenario: Completed current-directory total appears in the status bar while staying in that directory
- **WHEN** `Calculate Folder Size` completes for the active pane's current directory and no higher-priority drag, error, active operation, or transient notice is displayed
- **THEN** the bottom status bar includes the formatted directory total alongside the item count and selection summary (for example `12 items (Total: 4.8 GB) • 1 selected (src)`, or `12 items (Total: ~4.8 GB) • …` when unreadable subdirectories were skipped), preserving each pane's calculated total independently across `Tab` switches until that pane navigates, refreshes, or updates via FSEvents

#### Scenario: Fast size calculations settle without progress bar flicker
- **WHEN** a pane directory size calculation completes within the reveal delay (`200 ms`)
- **THEN** the bottom status bar transitions cleanly to the completed size summary without flashing a progress indicator or cancel button

#### Scenario: Long-running pane size calculation shows live progress and Cancel control after delay
- **WHEN** a pane directory size calculation continues past the reveal delay (`200 ms`) and no active mutating file operation (`active_op`) is showing transfer progress
- **THEN** the bottom status bar displays throttled live progress (`Calculating folder size… (<bytes>, <files> files)` for full-pane calculations or `Calculating size… (<bytes>, <files> files)` for selected-folder calculations) and a clickable `Cancel (Esc)` control in the trailing region without running continuous GPU animation loops

#### Scenario: Active mutating transfer progress retains status bar priority
- **WHEN** both a directory size calculation and a mutating file transfer (`active_op`) are running simultaneously
- **THEN** the status bar continues to prioritize the mutating transfer's progress bar and `Cancel` control while the directory size calculation completes or cancels cleanly in the background

#### Scenario: Cancelling a size calculation restores normal status bar cleanly
- **WHEN** the user clicks the status bar `Cancel (Esc)` control or presses `Escape` to cancel a running pane size calculation
- **THEN** the worker stops cooperatively, the progress indicator and cancel control disappear, normal status summary and shortcut hints return, and settled windows produce zero idle redraws

### Requirement: macOS View menu folder size action
The application SHALL expose `Calculate Folder Size` (`⌃⌘S`) in the native macOS `View` menu with `keys_first` priority so inline text fields and modal overlays are respected, without duplicating standard macOS menu items.

#### Scenario: View menu exposes Calculate Folder Size cleanly
- **WHEN** the application builds its native macOS menu bar alongside standard menus and existing `View` actions
- **THEN** the `View` menu includes `Calculate Folder Size` with key equivalent `⌃⌘S` (`keys_first`) without duplicating any standard macOS menu items

#### Scenario: Ctrl+Cmd+S yields to focused inline text inputs and modal overlays
- **WHEN** an inline text input (Go to Folder, Rename, New Folder, or Quick Filter), conflict banner, or modal popover has keyboard focus and the user presses `⌃⌘S`
- **THEN** the active text input or overlay retains control and folder size calculation is not triggered unexpectedly

## MODIFIED Requirements

### Requirement: Multi-selection row highlights and status bar summary
When multiple items are selected in a pane, the workspace SHALL render distinct selection highlights for every selected row in virtualized listings and SHALL display the selected item count and combined size of selected entries with known sizes in the bottom status bar.

#### Scenario: Virtualized pane highlights all selected rows distinctly
- **WHEN** a pane has multiple entries selected via keyboard range selection, `⌘+Click`, `⇧+Click`, or `⌘A`
- **THEN** every selected row renders with a visible selection highlight (distinguishing the active pane from the inactive pane and keeping the focused cursor row clear) and reports accessibility checked state

#### Scenario: Status bar shows multi-selection count and combined file size
- **WHEN** the active pane has 2 or more entries selected and no transient status notice is shown
- **THEN** the bottom status bar displays the pane item count alongside the selected count and combined size of selected regular files and any selected directories or `.app` bundles whose sizes have been calculated (e.g., `10 items • 3 selected (12.4 MB)`, prefixing with `~` if any included calculated folder was partial, or `10 items • 3 selected` when no selected entry has a known size)

#### Scenario: Single selected calculated directory shows its size in the status bar
- **WHEN** a single directory or `.app` bundle whose size has been calculated is selected in the active pane
- **THEN** the bottom status bar displays its calculated size alongside its name or selection summary (for example `12 items • 1 selected (4.8 GB)` or `~4.8 GB` when partial)

### Requirement: macOS window-closed standby lifecycle
Closing the zeropane window (`⌘W` or window close button) SHALL keep the application alive in macOS standby so Dock right-click bookmark actions, Dock icon clicks, and `File -> New Window` (`⌘N`) can reopen the window immediately, while releasing GPU resources, cancelling any in-flight directory size calculations, and stopping filesystem watchers until the window is reopened and exiting cleanly on explicit Quit (`⌘Q` or Dock Quit).

#### Scenario: Closing the window enters low-resource standby
- **WHEN** the user closes the zeropane window via `⌘W` or the red close button
- **THEN** the application flushes persisted state, cancels any active pane or Quick Look directory size calculations, stops FSEvents directory watching, releases GPU rendering resources, and stays running with zero idle redraws while continuing to serve the native macOS Dock menu

#### Scenario: Reopening via Dock icon or File -> New Window restores window and live watching
- **WHEN** the window is closed in standby and the user clicks the Dock icon or chooses `File -> New Window` (`⌘N`)
- **THEN** the window reopens and activates with the previous left and right directories restored, restarts FSEvents watching, and quietly refreshes both panes so any external filesystem changes made while closed are reflected

#### Scenario: Reopening via Dock bookmark restores right pane watching and opens target in left pane
- **WHEN** the window is closed in standby and the user picks a directory from the Dock right-click menu
- **THEN** the window reopens and activates, restarts FSEvents watching, quietly refreshes the right pane, and loads the selected directory in the left pane as the active pane

#### Scenario: Explicit Quit terminates the application cleanly
- **WHEN** the user invokes `⌘Q` or chooses Quit from the application or Dock menu (whether the window is open or closed in standby)
- **THEN** the application cancels any active directory size calculations, stops any active directory watchers, flushes persisted state, and terminates cleanly
