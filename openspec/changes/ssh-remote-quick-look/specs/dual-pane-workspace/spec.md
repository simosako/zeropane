# Spec Delta

## MODIFIED Requirements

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
