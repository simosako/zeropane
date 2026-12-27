# dual-pane-workspace Specification

## Purpose

Defines the dual-pane macOS application shell, dark visual layout, active pane focus model, and persistent top/bottom chrome that anchor all file management workflows in zeropane.

## Requirements

### Requirement: Dual-pane dark workspace layout
The application SHALL present a dark-themed macOS window divided into a unified window titlebar, two equal-width side-by-side file panes (left and right) each displaying its own interactive path header, and a bottom status bar, without a separate global top path bar or `Left Pane` / `Right Pane` status badge.

#### Scenario: Initial window presentation
- **WHEN** the application launches on macOS
- **THEN** the window renders with a dark appearance, a unified titlebar displaying the window title on the leading side and global workspace controls on the trailing side, evenly split left and right panes separated by a subtle divider with each pane displaying its own directory path header, and a bottom status bar showing item counts and keyboard shortcut hints

#### Scenario: Window resize responsiveness
- **WHEN** the user resizes the application window
- **THEN** the left and right panes SHALL remain proportionally split and fill the available viewport height without clipping the titlebar or bottom status bar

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

### Requirement: Custom macOS application icon
The application SHALL provide a custom macOS squircle application icon asset set and install it at runtime so the Dock and macOS App Switcher display zeropane's icon both in standalone binary launches and packaged `.app` bundles.

#### Scenario: Custom icon loads cleanly at startup
- **WHEN** the application launches on macOS (including direct `cargo run` launches outside a `.app` bundle)
- **THEN** the embedded application icon decodes cleanly and is installed as the macOS Dock and App Switcher icon without failing startup or adding idle redraws

#### Scenario: Multi-resolution bundle icon asset is available
- **WHEN** the repository assets are inspected for macOS `.app` bundle packaging
- **THEN** a crisp 1024×1024 PNG master icon, a compact embedded runtime PNG, and a valid multi-resolution `.icns` archive are present and reproducible from the icon generator script

### Requirement: Native macOS About panel with Cargo version metadata
The application SHALL replace the macOS app menu's standard About item with a single `About zeropane` item that opens AppKit's standard About panel displaying the application name, the `Cargo.toml` package version, copyright, credits, and custom icon without duplicating standard menu items.

#### Scenario: About panel displays Cargo package version and metadata
- **WHEN** the user selects `About zeropane` from the macOS application menu
- **THEN** AppKit's standard About panel opens showing `zeropane`, the version matching `CARGO_PKG_VERSION`, copyright text, credits summarizing the project and `MIT OR Apache-2.0` license, and the custom application icon

#### Scenario: Standard macOS menu items remain clean and non-duplicated
- **WHEN** the application runs with both standard menus and the custom About item enabled
- **THEN** the macOS menu bar shows a single `About zeropane` item and a single `Quit zeropane` (`⌘Q`) item alongside standard Edit and Window menus

### Requirement: Titlebar hidden files indicator and workspace menu integration
The workspace SHALL surface a subtle, clickable titlebar indicator only when dotfiles are hidden so default chrome stays minimal, and SHALL expose new folder and hidden-files actions cleanly in macOS menus without duplicating standard menu items.

#### Scenario: Titlebar shows clickable hidden-files indicator only when dotfiles are hidden
- **WHEN** dotfiles visibility is toggled off
- **THEN** the trailing side of the window titlebar displays a compact `Hidden Off` indicator next to the `Bookmarks` button that toggles dotfiles back on when clicked, and hides that indicator when dotfiles are visible

#### Scenario: Workspace menu actions preserve clean macOS standard menus
- **WHEN** the application adds menu actions for new folder creation and hidden-files visibility alongside standard macOS menus and the custom About item
- **THEN** the menu bar continues to show a single `About zeropane` item and a single `Quit zeropane` item without duplicate standard actions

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

### Requirement: Pane header history controls and inline quick-filter chrome
Each pane header SHALL provide compact back (`‹`) and forward (`›`) history buttons reflecting that pane's navigation stack state, and each pane SHALL render an inline quick-filter bar with live match counts only when filtering is open or active so default dual-pane chrome remains minimal.

#### Scenario: Pane header displays per-pane back and forward buttons
- **WHEN** the workspace renders the left and right panes
- **THEN** each pane header displays compact Back (`‹`) and Forward (`›`) controls that appear dimmed when that pane's corresponding history stack is empty and become interactive when history is available, activating that pane and navigating its history on click

#### Scenario: Inline quick-filter bar appears only on demand with live match count and clear button
- **WHEN** quick filter is opened (`⌘F`) or has a non-empty filter query on a pane
- **THEN** a compact dark filter bar appears beneath that pane's column headers showing the filter text input, a live match counter (e.g. `4 of 10` or `0 matches`), and a clickable clear (`×`) button, while hiding completely when no filter is open or active

#### Scenario: Switching panes preserves non-empty filters while closing empty filter bars
- **WHEN** the user switches active panes (`Tab` or clicking the opposite pane) while the filter bar is open with a non-empty query (or with an empty query)
- **THEN** a non-empty filter remains applied and visibly indicated on its pane with input focus blurred so cross-pane workflows work smoothly, whereas an empty filter bar closes cleanly

#### Scenario: macOS menu bar exposes Go history and View filter actions cleanly
- **WHEN** the application builds its macOS menu bar alongside standard menus and existing File/View actions
- **THEN** the `Go` menu exposes `Back` (`⌘[`) and `Forward` (`⌘]`) and the `View` menu exposes `Filter…` (`⌘F`) with proper key equivalents and without duplicating standard macOS menu items

### Requirement: Titlebar bookmarks popover overlay and Go menu integration
The workspace SHALL keep its dual-pane layout free of permanent sidebars by providing a compact titlebar Bookmarks trigger button (`⌘B`) with icon and `Bookmarks` label that opens an anchored dark popover overlay displaying Quick Access and user Bookmarks sections (covering both local folders and remote SSH directories), and SHALL expose Bookmarks and Quick Access actions cleanly in the macOS `Go` menu.

#### Scenario: Titlebar trigger or Cmd+B opens an anchored dark popover without disturbing panes
- **WHEN** the user clicks the titlebar `Bookmarks` trigger button or presses `⌘B` while no conflict banner or permanent-delete confirmation banner is active
- **THEN** a dark floating popover overlay opens anchored below the titlebar trigger button showing **Quick Access** and **Bookmarks** sections with `1`–`9` shortcut badges, a button to add/remove the current local or remote folder as a bookmark, and per-bookmark remove (`×`) buttons, while both panes remain intact underneath and idle windows stay at zero redraws

#### Scenario: Remote SSH bookmarks render cleanly inside the fixed-width popover without overflowing
- **WHEN** the Bookmarks popover displays one or more saved remote SSH directory bookmarks (including entries with long SSH hostnames or deep POSIX paths)
- **THEN** each remote bookmark row uses the compact two-line layout showing a fixed-width `[SSH]` badge followed by the truncated folder title (or `<host> (/)` for the remote root `/`) on line 1 and the truncated `<host>:<path>` summary (omitting `ssh://`) on line 2 so long hostnames never clip or push out the folder title, digit badge, or remove button

#### Scenario: Clicking outside the popover or pressing Escape dismisses it cleanly
- **WHEN** the Bookmarks popover is open and the user clicks outside the popover surface (on the backdrop) or presses `Escape` or `⌘B`
- **THEN** the popover closes cleanly without triggering unintended clicks on underlying pane rows and returns normal keyboard control to the active pane

#### Scenario: Opening the popover coordinates cleanly with inline editors and Quick Look
- **WHEN** the user opens the Bookmarks popover while an inline path-jump, rename, new-folder input, empty quick-filter bar, Connect to Server popover, or Terminal App picker is open
- **THEN** the conflicting inline editor or popover closes cleanly before the Bookmarks popover opens, and while the popover is open normal pane navigation and type-ahead keys are intercepted by the popover

#### Scenario: macOS Go menu exposes Bookmarks and Quick Access shortcuts cleanly
- **WHEN** the application builds its macOS menu bar alongside standard menus and existing `File`, `View`, and `Go` actions
- **THEN** the `Go` menu exposes `Bookmarks…` (`⌘B`), `Toggle Bookmark` (`⌘D`), `Home` (`⇧⌘H`), `Desktop` (`⇧⌘D`), `Documents` (`⇧⌘O`), `Downloads` (`⌥⌘L`), and `Applications` (`⇧⌘A`) alongside `Back` (`⌘[`) and `Forward` (`⌘]`) with proper key equivalents and without duplicating standard macOS menu items

### Requirement: macOS Dock bookmarks menu
The application SHALL populate the native macOS Dock right-click menu with available built-in Quick Access locations (`Home`, `Desktop`, `Documents`, `Downloads`, `Applications`, `Volumes`) followed by a separator (when user bookmarks exist) and all user-registered local and remote SSH bookmarks, keeping the Dock menu synchronized as bookmarks change and opening any picked location into the left pane while bringing the window to the front.

#### Scenario: Dock menu lists Quick Access and user bookmarks with unique disambiguated titles
- **WHEN** the application builds its native macOS menus with built-in Quick Access folders and local or remote SSH user bookmarks present
- **THEN** the Dock menu includes each existing Quick Access folder in standard order (`Home`, `Desktop`, `Documents`, `Downloads`, `Applications`, `Volumes`), followed by a separator and each user bookmark in saved order—formatting local bookmarks by folder display name (falling back to home-abbreviated paths `~/...` on title collisions) and formatting remote SSH bookmarks as `<folder> (SSH: <host>)` (falling back to `<host>:<path>` on title collisions)—while preserving all standard macOS menu bar items without duplication

#### Scenario: Dock menu omits trailing separator when no user bookmarks are saved
- **WHEN** the application builds its native macOS Dock menu with zero user-registered bookmarks
- **THEN** the Dock menu displays only the available Quick Access entries with no trailing separator

#### Scenario: Selecting a Dock bookmark opens it in the left pane and activates the window
- **WHEN** the user picks a Quick Access entry, local user bookmark, or remote SSH user bookmark from the macOS Dock menu while no file transfer, conflict prompt, or permanent-delete confirmation is active
- **THEN** the application brings the zeropane window to the front (restoring it if minimized or reopening it from closed standby), closes any active popover, inline editor, empty filter bar, or left-pane Quick Look preview, activates the left pane, and navigates the left pane to the chosen local directory or initiates off-thread SSH connection and navigation to the chosen remote directory while preserving the right pane's directory and state

#### Scenario: Selecting a Dock bookmark during an active transfer or conflict prompt preserves safety
- **WHEN** the user picks a Dock bookmark entry while a file transfer, destination conflict prompt, or permanent-delete confirmation banner is active
- **THEN** the application brings the zeropane window to the front without disrupting the active transfer or modal banner and displays a concise status notice when appropriate

#### Scenario: Selecting a missing or unreadable Dock bookmark handles errors gracefully
- **WHEN** the user picks a local Dock bookmark whose target directory no longer exists on disk (or a remote Dock bookmark whose SSH host fails to connect)
- **THEN** the application brings the window to the front without crashing, leaves a missing local pane directory intact with a concise status notice (or surfaces the pane's standard non-crashing SSH error state for a failed remote connection)

#### Scenario: Adding or removing user bookmarks updates the Dock menu dynamically
- **WHEN** the user adds or removes a local or remote SSH bookmark via `⌘D` or the Bookmarks popover
- **THEN** the macOS Dock menu updates immediately to reflect the new bookmark list without losing any menu bar items or requiring an application restart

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

### Requirement: macOS menu bar terminal actions and on-demand Terminal App picker
The application SHALL expose `Open in <Terminal>` (`⌃⌘T`) in the macOS `File` menu and `Terminal App…` in the `zeropane` application menu without scanning installed applications at startup, and SHALL scan the curated macOS terminal catalog on demand off the UI thread only when the user opens the Terminal App picker popover to select an installed terminal or a custom `.app` bundle.

#### Scenario: Menu bar exposes File -> Open in Terminal and zeropane -> Terminal App cleanly
- **WHEN** the application builds its macOS menu bar alongside standard menus and the custom `About zeropane` item
- **THEN** the `File` menu includes `Open in <Terminal>` (reflecting the configured terminal name, defaulting to `Open in Terminal`) with `⌃⌘T` (`keys_first`), and the `zeropane` application menu includes `Terminal App…` below `About zeropane`, without duplicating standard macOS menu items

#### Scenario: Startup and idle browsing perform zero terminal application scanning
- **WHEN** zeropane starts up, switches directories, or remains idle
- **THEN** the application performs zero filesystem scans for installed terminal applications and maintains zero idle redraws or background polling timers

#### Scenario: Selecting zeropane -> Terminal App scans on demand and opens a lightweight dark picker popover
- **WHEN** the user selects `Terminal App…` from the `zeropane` application menu (bringing the window to front or reopening it from Dock standby if closed)
- **THEN** the application closes any conflicting inline editor or Bookmarks popover, scans standard macOS application folders (`/System/Applications/Utilities`, `/Applications`, `~/Applications`) off the UI thread against the curated terminal catalog (`Terminal`, `iTerm2`, `Ghostty`, `Warp`, `WezTerm`, `kitty`, `Alacritty`, `Rio`, `Hyper`, `Tabby`), and displays a dark popover listing detected terminals (with the active selection checked and any missing configured selection visibly marked as not found) plus a `Choose Other…` action

#### Scenario: Picking a terminal from the popover persists immediately and updates menu titles
- **WHEN** the user selects a detected terminal via click or keyboard (`ArrowUp`/`ArrowDown` and `Return`) inside the Terminal App picker popover
- **THEN** the application saves the new terminal preference atomically to `state.conf`, immediately refreshes the macOS `File` menu item title (and subsequent context menus) to `Open in <Terminal>`, shows a concise confirmation status notice, closes the popover, and discards the transient scan list from memory

#### Scenario: Choose Other opens a native macOS application picker for custom terminals
- **WHEN** the user clicks `Choose Other…` inside the Terminal App picker popover and selects a valid `.app` bundle via the native macOS open panel
- **THEN** the application persists the chosen application (normalizing to its catalog ID if it matches a curated terminal, or storing the custom `.app` path otherwise), updates menu titles to reflect its display name, closes the popover cleanly, and safely rejects non-`.app` selections with a concise status notice without corrupting the existing preference

#### Scenario: Dismissing the Terminal App picker popover cleans up cleanly
- **WHEN** the Terminal App picker popover is open and the user presses `Escape` or clicks the backdrop outside the popover
- **THEN** the popover closes cleanly without altering the saved terminal preference, discards the transient scan results, and restores normal keyboard navigation to the active pane

### Requirement: macOS menu bar external integration actions
The application SHALL expose `Reveal in Finder` (`⌥⌘R`) in the macOS `File` menu and `Copy Path` (`⌥⌘C`) in the macOS `Edit` menu with `keys_first` shortcuts so keyboard focus in inline text fields and modal overlays is respected, while keeping all standard macOS `File` and `Edit` menu items clean and non-duplicated.

#### Scenario: File menu exposes Reveal in Finder alongside Open in Terminal
- **WHEN** the application builds its native macOS menu bar
- **THEN** the `File` menu includes `Reveal in Finder` with key equivalent `⌥⌘R` (`keys_first`) grouped beside `Open in <Terminal>` (`⌃⌘T`), without duplicating any standard macOS `File` menu items

#### Scenario: Edit menu exposes Copy Path alongside standard macOS Edit items
- **WHEN** the application builds its native macOS menu bar alongside Rune's standard menus
- **THEN** the `Edit` menu includes `Copy Path` with key equivalent `⌥⌘C` (`keys_first`) merged cleanly into the existing macOS `Edit` menu without duplicating `Undo`, `Redo`, `Cut`, `Copy`, `Paste`, `Select All`, or system Edit items

### Requirement: Delayed compact status-bar progress indicator and Cancel control
During long-running copy, move, archive compress/extract, or recursive remote delete operations that exceed a brief reveal delay, the bottom status bar SHALL display a compact progress bar, live operation summary, and clickable `Cancel` control inline within the existing status bar height, reverting cleanly to normal status and shortcut hints with zero idle redraws once settled.

#### Scenario: Progress bar stays hidden during fast transfers
- **WHEN** a copy, move, compress, extract, or remote delete operation has just started and the reveal delay (`200 ms`) has not yet elapsed
- **THEN** the bottom status bar keeps its normal compact busy text without showing a progress bar or `Cancel` button, avoiding visual flicker for fast APFS clones, atomic renames, small `.zip` archives, and single-file remote deletes

#### Scenario: Determinate progress indicator renders after the reveal delay
- **WHEN** an active copy, move, upload, single-file remote download, `.zip` compress, or `.zip` extract operation with a known byte total runs past the reveal delay
- **THEN** the bottom status bar displays the operation summary with percentage and formatted bytes (for example `Copying "archive.iso" — 45% (912 MB / 2.0 GB)`, `Compressing "src" — 45% (120 MB / 266 MB)`, or `Extracting "release.zip" — 68% (180 MB / 266 MB)`), a compact rounded progress bar filled proportionally to completion, and a clickable `Cancel` (`Esc`) button in place of idle shortcut hints

#### Scenario: Indeterminate progress indicator renders when total bytes are unavailable
- **WHEN** an active copy, move, remote directory download, remote-to-remote directory copy, `.zip` compress, `.zip` extract, or recursive remote delete operation exceeds pre-scan bounds or has no known byte total after the reveal delay
- **THEN** the bottom status bar displays live transferred or processed bytes and/or item counts (such as `Copying "logs" — 14.2 MB (38 files)`, `Compressing "rune" — 148.0 MB (4312 files)`, or `Deleting "build" — 142 items`) alongside a static subtle progress indicator segment (without continuous GPU animation loops) and a clickable `Cancel` (`Esc`) button

#### Scenario: Clicking Cancel or pressing Escape transitions to cancelling state and settles cleanly
- **WHEN** the progress indicator is visible and the user clicks the status bar `Cancel` button or presses `Escape` (with no higher-priority conflict banner, permanent-delete banner, or modal popover open)
- **THEN** the `Cancel` button disables and the summary updates to `Cancelling…` until the worker finishes cleanup, after which the progress indicator disappears, normal workspace shortcut hints return, and settled windows produce zero idle redraws

### Requirement: macOS File menu archive actions
The application SHALL expose `Compress` and `Extract` in the native macOS `File` menu without assigning conflicting global keyboard shortcuts or duplicating standard macOS `File` menu items.

#### Scenario: File menu exposes Compress and Extract cleanly
- **WHEN** the application builds its native macOS menu bar alongside standard menus and existing `File` menu items
- **THEN** the `File` menu includes `Compress` and `Extract` separated cleanly from external-app launch actions, with no conflicting system shortcut bindings and without duplicating standard macOS `File` menu items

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

### Requirement: Inline permanent-delete confirmation banner for remote panes
When permanent deletion is triggered on a remote SSH pane, the workspace SHALL present a dark inline confirmation banner above the bottom status bar with destructive accent styling, explicit `[D] Delete Permanently` and `[Esc] Cancel` actions, and modal keyboard precedence that suppresses pane navigation, conflicting popovers, and accidental `Return` confirmation.

#### Scenario: Permanent-delete confirmation banner renders clearly above the status bar
- **WHEN** the user triggers `F8`, `⌘⌫`, or `Delete Permanently` on one or more selected remote entries
- **THEN** a dark inline banner renders above the bottom status bar naming the entry (or item count) and target SSH host, warning that permanent deletion cannot be undone, and providing clickable `[D] Delete Permanently` and `[Esc] Cancel` buttons

#### Scenario: Modal keyboard precedence guards the permanent-delete confirmation banner
- **WHEN** the permanent-delete confirmation banner is open
- **THEN** `D` confirms deletion, `Escape` cancels cleanly, `Return` and pane navigation/mutation/popover shortcuts are safely ignored without dismissing or confirming deletion, and native `Edit -> Undo` / `Edit -> Redo` remain disabled until the banner closes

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

### Requirement: Swap left and right panes in place
The application SHALL allow users to swap the left and right panes instantaneously in memory via `⌘U` or `View -> Swap Panes` with zero filesystem or network I/O, moving each pane's location (`Local`, `SSH`, or virtual `.zip`), entries, selection, scroll offset, sort order, quick filter state, history stacks, and completed directory sizes to the opposite side while keeping active keyboard focus on the same physical side and closing any open Quick Look preview first.

#### Scenario: Swap panes exchanges full pane state in place while keeping physical focus side
- **WHEN** the left pane is active at `/src` (with its own sort order, selection, scroll offset, quick filter, history stack, and completed directory sizes) and the right pane is at `/dest`, and the user presses `⌘U` or invokes `View -> Swap Panes`
- **THEN** the left pane displays `/dest` with `/dest`'s preserved selection, scroll offset, sort order, quick filter, history stack, and completed directory sizes, the right pane displays `/src` with `/src`'s preserved state, active keyboard focus remains on the left pane, both viewports synchronize their scroll positions immediately, and zero directory reload or network I/O is triggered for already-loaded panes

#### Scenario: Swap panes closes an active Quick Look preview before swapping
- **WHEN** Quick Look preview mode is open in the opposite pane and the user presses `⌘U` or invokes `View -> Swap Panes`
- **THEN** Quick Look preview mode closes cleanly (releasing preview resources and restoring the shadowed pane) before the left and right panes are exchanged, leaving both panes visible with active focus preserved on the same physical side

#### Scenario: Swap panes supports Local, SSH, and virtual .zip panes and keeps watchers synchronized
- **WHEN** either or both panes hold a remote SSH location or virtual `.zip` archive location and the user invokes Swap Panes
- **THEN** the locations exchange cleanly without disconnecting active SSH sessions or evicting cached `.zip` archive indexes, FSEvents watching updates to match the swapped pane sides, and persisted local directory fallback paths and per-pane sort settings stay aligned with each swapped side

#### Scenario: Swap panes handles in-flight background work and modal guards safely
- **WHEN** Swap Panes is triggered while an inline editor or popover is open, or while a background directory load or directory-size calculation is in flight, or while a modal confirmation banner is open
- **THEN** Swap Panes is ignored while a modal confirmation banner (`ConflictPrompt` or `RemoteDeletePrompt`) is open or the window is closed in standby; otherwise it dismisses transient popovers and inline editors first, cancels in-flight pane directory-size jobs without discarding already-completed sizes inside `PaneState`, re-targets any mid-load pane to its swapped side so stale completions cannot corrupt the wrong pane, and updates any active batch transfer's source-pane side reference

### Requirement: Match opposite pane to active pane location
The application SHALL allow users to navigate the opposite pane to the active pane's current location (`Local`, `SSH`, or virtual `.zip`) via `⇧⌘U` or `View -> Match Opposite Pane`, closing any open Quick Look preview first, preserving active keyboard focus, recording the opposite pane's departed location on its Back history stack, preserving the opposite pane's sort configuration, and focusing the active pane's selected entry when present.

#### Scenario: Match opposite pane navigates opposite pane to active local directory
- **WHEN** the left pane is active at `/src` with non-parent entry `notes.md` selected and the right pane is at `/dest` sorted by `Size` descending, and the user presses `⇧⌘U` or invokes `View -> Match Opposite Pane`
- **THEN** the right pane navigates off the UI thread to `/src` with `notes.md` selected once loaded, `/dest` is pushed onto the right pane's Back history stack (`⌘[`), the right pane retains its `Size` descending sort order while clearing any previous quick filter, and keyboard focus remains on the left pane

#### Scenario: Match opposite pane closes Quick Look preview first
- **WHEN** Quick Look preview mode is open in the opposite pane and the user presses `⇧⌘U` or invokes `View -> Match Opposite Pane`
- **THEN** Quick Look preview mode closes first so the opposite pane's directory listing becomes immediately visible as it matches the active pane's location

#### Scenario: Match opposite pane works across remote SSH and virtual .zip locations
- **WHEN** the active pane is browsing a remote SSH directory or an internal virtual `.zip` archive directory and the user invokes Match Opposite Pane
- **THEN** the opposite pane navigates to the exact same `Location::Ssh` or `Location::Zip` path reusing the active SSH session or cached `.zip` index without spawning a duplicate SSH connection or evicting the archive cache

#### Scenario: Match opposite pane no-ops cleanly when already matched or when active pane has an error
- **WHEN** the opposite pane is already at the exact same location as the active pane, or the active pane is currently in a directory load error state, and the user invokes Match Opposite Pane
- **THEN** no redundant directory reload or network request is triggered (closing Quick Look first if it was open over an already-matching opposite pane, and preserving the opposite pane intact when the active pane is in an error state)

#### Scenario: Match opposite pane respects modal banners, standby, and transient UI
- **WHEN** Match Opposite Pane is invoked while a modal confirmation banner is open or the window is closed in standby, or while an inline editor or popover is open
- **THEN** the action is ignored during modal confirmation banners or closed standby, and otherwise dismisses conflicting popovers and inline editors cleanly before navigating the opposite pane

### Requirement: macOS View menu dual-pane layout actions
The application SHALL expose `Swap Panes` (`⌘U`) and `Match Opposite Pane` (`⇧⌘U`) in the native macOS `View` menu with `keys_first` key equivalents so both JIS and US keyboard layouts share identical ergonomics and inline text focus or modal banners retain keyboard precedence without duplicating standard macOS menu items.

#### Scenario: View menu exposes Swap Panes and Match Opposite Pane cleanly
- **WHEN** the application builds its native macOS menu bar alongside standard menus and existing `View` actions
- **THEN** the `View` menu includes `Swap Panes` with key equivalent `⌘U` (`keys_first`) and `Match Opposite Pane` with key equivalent `⇧⌘U` (`keys_first`), separated cleanly from existing `View` items and without duplicating any standard macOS menu items

#### Scenario: Inline text focus takes precedence over layout shortcuts
- **WHEN** an inline text input (such as path jump, rename, new folder, new file, quick filter, or Connect to Server) has keyboard focus and the user presses `⌘U` or `⇧⌘U`
- **THEN** the window capture handler does not hijack text editing for pane layout actions
