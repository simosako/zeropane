# Spec Delta

## ADDED Requirements

### Requirement: macOS menu bar editor actions, New File menu item, and on-demand Editor App picker
The application SHALL expose `Editor App…` in the `zeropane` application menu, `New File` (`⌥⌘N`) and `Open in <Editor>` / `Open in Editor…` (`F4`, `keys_first`) in the `File` menu without startup application scanning, and SHALL scan the curated macOS GUI editor catalog off the UI thread on demand only when opening the Editor App picker popover.

#### Scenario: Menu bar exposes Editor App, File -> New File, and File -> Open in Editor cleanly
- **WHEN** the application builds its macOS menu bar alongside standard menus and existing application actions
- **THEN** the `zeropane` application menu includes `Editor App…` below `Terminal App…`, and the `File` menu includes `New File` with key equivalent `⌥⌘N` (`keys_first`) below `New Folder` (`⇧⌘N`) and `Open in Editor…` (when unconfigured) or `Open in <Editor>` (once configured) with key equivalent `F4` (`keys_first`) grouped above `Open in <Terminal>` (`⌃⌘T`), without duplicating standard macOS menu items

#### Scenario: Startup and idle browsing perform zero editor application scanning
- **WHEN** zeropane starts up, switches directories, or remains idle
- **THEN** the application performs zero filesystem scans for installed editor applications and maintains zero idle redraws or background polling timers

#### Scenario: Opening Editor App scans on demand and presents a lightweight dark picker popover
- **WHEN** the user selects `Editor App…` from the `zeropane` application menu (bringing the window to front or reopening from Dock standby if closed) or triggers `F4` / `Open in Editor…` while no editor is configured
- **THEN** the application closes any conflicting inline editor or popover, scans standard macOS application folders (`/Applications`, `~/Applications`, `/System/Applications`) off the UI thread against the curated GUI editor catalog (`Visual Studio Code`, `Cursor`, `Zed`, `Sublime Text`, `BBEdit`, `CotEditor`, `Nova`, `Xcode`, `Windsurf`, `TextEdit`), and displays a dark popover listing detected editors (marking the active selection with a checkmark and marking any missing configured selection as unavailable) plus a `Choose Other…` action

#### Scenario: Picking an editor persists immediately, updates menu titles, and launches any pending targets
- **WHEN** the user selects a detected editor via click or keyboard (`ArrowUp`/`ArrowDown` and `Return`) inside the Editor App picker popover (or picks a valid `.app` bundle via `Choose Other…`)
- **THEN** the application saves the preference atomically to `state.conf`, immediately updates the `File` menu title (and subsequent context menus) to `Open in <Editor>`, closes the popover, discards the transient scan list from memory, and either displays `Editor set to <Editor>` (when opened from `zeropane -> Editor App…`) or immediately launches the pending `F4` / `Open in Editor…` target(s) in the newly selected editor

#### Scenario: Choose Other rejects non-app selections safely
- **WHEN** the user clicks `Choose Other…` inside the Editor App picker popover and selects a file or directory that is not a valid macOS `.app` bundle
- **THEN** the application leaves the existing editor preference intact and displays a concise status notice without crashing

#### Scenario: Dismissing the Editor App picker popover cleans up pending targets cleanly
- **WHEN** the Editor App picker popover is open and the user presses `Escape` or clicks the backdrop outside the popover
- **THEN** the popover closes cleanly without modifying the saved editor preference, discards transient scan results and any pending launch targets, and restores normal keyboard navigation to the active pane

## MODIFIED Requirements

### Requirement: Bottom status bar reflects active pane and editing context
The bottom status bar SHALL reflect the currently active pane's item count and selected item metadata alongside macOS-consistent shortcut hints (including `[F4] Edit` on local panes, switching delete hint wording to `Delete` on remote SSH panes, and showing read-only browsing plus Copy extraction hints when the active pane is inside a virtual `.zip` archive), and SHALL switch its shortcut hints and error display contextually while inline direct path editing is active.

#### Scenario: Status updates on pane switch
- **WHEN** the user switches the active pane from left to right
- **THEN** the bottom status bar updates to the right pane's item count and selected entry size, and the right pane header displays the active focus indicator

#### Scenario: Status bar includes Quick Look shortcut hint
- **WHEN** the workspace renders the bottom status bar in normal browsing mode
- **THEN** the shortcut hints include `[Space] Quick Look` alongside `[Tab] Switch Pane` and other active navigation shortcuts

#### Scenario: Status bar includes file operation shortcut hints
- **WHEN** the workspace renders the bottom status bar in normal browsing mode
- **THEN** the shortcut hints include `[F4] Edit`, `[F5] Copy`, `[F6] Move`, and `[F8 / ⌘⌫] Trash` when the active pane is local, `[F5] Copy`, `[F6] Move`, and `[F8 / ⌘⌫] Delete` (without `[F4] Edit`) when the active pane is a remote SSH pane, and read-only extraction hints (`Read-only ZIP` alongside `[Tab] Switch Pane`, `[Space] Quick Look`, `[F5] Copy`, and `[Backspace] Exit / Up`) without archive-mutating hints (`[F2]`, `[F4]`, `[F6]`, `[F7]`, `[F8]`) when the active pane is inside a virtual `.zip` archive

#### Scenario: Status bar displays path-editing hints and validation errors during direct path input
- **WHEN** inline direct path editing is active in either pane header
- **THEN** the bottom status bar displays `[Return] Go   [Esc] Cancel` in its shortcut hints region (restoring the normal workspace shortcut hints once path editing closes), and displays any path validation error in error text color in the status summary area

#### Scenario: macOS standard shortcuts remain preserved
- **WHEN** the user invokes standard macOS window or application shortcuts (`⌘Q`, `⌘W`, `⌘M`, `⌘H`)
- **THEN** the application SHALL honor native macOS behavior rather than repurposing those shortcuts for file operations
