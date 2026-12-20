# Spec Delta

## RENAMED Requirements

- FROM: `### Requirement: Top bar and bottom status bar reflect active pane`
- TO: `### Requirement: Bottom status bar reflects active pane and editing context`

## ADDED Requirements

### Requirement: Titlebar hidden files indicator and workspace menu integration
The workspace SHALL surface a subtle, clickable titlebar indicator only when dotfiles are hidden so default chrome stays minimal, and SHALL expose new folder and hidden-files actions cleanly in macOS menus without duplicating standard menu items.

#### Scenario: Titlebar shows clickable hidden-files indicator only when dotfiles are hidden
- **WHEN** dotfiles visibility is toggled off
- **THEN** the trailing side of the window titlebar displays a compact `Hidden Off` indicator next to the `Bookmarks` button that toggles dotfiles back on when clicked, and hides that indicator when dotfiles are visible

#### Scenario: Workspace menu actions preserve clean macOS standard menus
- **WHEN** the application adds menu actions for new folder creation and hidden-files visibility alongside standard macOS menus and the custom About item
- **THEN** the menu bar continues to show a single `About zeropane` item and a single `Quit zeropane` item without duplicate standard actions

### Requirement: Titlebar bookmarks popover overlay and Go menu integration
The workspace SHALL keep its dual-pane layout free of permanent sidebars by providing a compact titlebar Bookmarks trigger button (`⌘B`) with icon and `Bookmarks` label that opens an anchored dark popover overlay displaying Quick Access and user Bookmarks sections, and SHALL expose Bookmarks and Quick Access actions cleanly in the macOS `Go` menu.

#### Scenario: Titlebar trigger or Cmd+B opens an anchored dark popover without disturbing panes
- **WHEN** the user clicks the titlebar `Bookmarks` trigger button or presses `⌘B` while no conflict banner is active
- **THEN** a dark floating popover overlay opens anchored below the titlebar trigger button showing **Quick Access** and **Bookmarks** sections with `1`–`9` shortcut badges, a button to add/remove the current folder as a bookmark, and per-bookmark remove (`×`) buttons, while both panes remain intact underneath and idle windows stay at zero redraws

#### Scenario: Clicking outside the popover or pressing Escape dismisses it cleanly
- **WHEN** the Bookmarks popover is open and the user clicks outside the popover surface (on the backdrop) or presses `Escape` or `⌘B`
- **THEN** the popover closes cleanly without triggering unintended clicks on underlying pane rows and returns normal keyboard control to the active pane

#### Scenario: Opening the popover coordinates cleanly with inline editors and Quick Look
- **WHEN** the user opens the Bookmarks popover while an inline path-jump, rename, new-folder input, or empty quick-filter bar is open
- **THEN** the conflicting inline editor closes cleanly before the popover opens, and while the popover is open normal pane navigation and type-ahead keys are intercepted by the popover

#### Scenario: macOS Go menu exposes Bookmarks and Quick Access shortcuts cleanly
- **WHEN** the application builds its macOS menu bar alongside standard menus and existing `File`, `View`, and `Go` actions
- **THEN** the `Go` menu exposes `Bookmarks…` (`⌘B`), `Toggle Bookmark` (`⌘D`), `Home` (`⇧⌘H`), `Desktop` (`⇧⌘D`), `Documents` (`⇧⌘O`), `Downloads` (`⌥⌘L`), and `Applications` (`⇧⌘A`) alongside `Back` (`⌘[`) and `Forward` (`⌘]`) with proper key equivalents and without duplicating standard macOS menu items

## MODIFIED Requirements

### Requirement: Dual-pane dark workspace layout
The application SHALL present a dark-themed macOS window divided into a unified window titlebar, two equal-width side-by-side file panes (left and right) each displaying its own interactive path header, and a bottom status bar, without a separate global top path bar or `Left Pane` / `Right Pane` status badge.

#### Scenario: Initial window presentation
- **WHEN** the application launches on macOS
- **THEN** the window renders with a dark appearance, a unified titlebar displaying the window title on the leading side and global workspace controls on the trailing side, evenly split left and right panes separated by a subtle divider with each pane displaying its own directory path header, and a bottom status bar showing item counts and keyboard shortcut hints

#### Scenario: Window resize responsiveness
- **WHEN** the user resizes the application window
- **THEN** the left and right panes SHALL remain proportionally split and fill the available viewport height without clipping the titlebar or bottom status bar

### Requirement: Bottom status bar reflects active pane and editing context
The bottom status bar SHALL reflect the currently active pane's item count and selected item metadata alongside macOS-consistent shortcut hints, and SHALL switch its shortcut hints and error display contextually while inline direct path editing is active.

#### Scenario: Status updates on pane switch
- **WHEN** the user switches the active pane from left to right
- **THEN** the bottom status bar updates to the right pane's item count and selected entry size, and the right pane header displays the active focus indicator

#### Scenario: Status bar includes Quick Look shortcut hint
- **WHEN** the workspace renders the bottom status bar in normal browsing mode
- **THEN** the shortcut hints include `[Space] Quick Look` alongside `[Tab] Switch Pane` and other active navigation shortcuts

#### Scenario: Status bar includes file operation shortcut hints
- **WHEN** the workspace renders the bottom status bar in normal browsing mode
- **THEN** the shortcut hints include `[F5] Copy`, `[F6] Move`, and `[F8 / ⌘⌫] Trash` alongside `[Tab] Switch Pane` and `[Space] Quick Look`

#### Scenario: Status bar displays path-editing hints and validation errors during direct path input
- **WHEN** inline direct path editing is active in either pane header
- **THEN** the bottom status bar displays `[Return] Go   [Esc] Cancel` in its shortcut hints region (restoring the normal workspace shortcut hints once path editing closes), and displays any path validation error in error text color in the status summary area

#### Scenario: macOS standard shortcuts remain preserved
- **WHEN** the user invokes standard macOS window or application shortcuts (`⌘Q`, `⌘W`, `⌘M`, `⌘H`)
- **THEN** the application SHALL honor native macOS behavior rather than repurposing those shortcuts for file operations

## REMOVED Requirements

### Requirement: Hidden files indicator and workspace menu integration
**Reason**: The dedicated top navigation bar has been removed; the clickable `Hidden Off` indicator now lives in the unified window titlebar.
**Migration**: Replaced by `Titlebar hidden files indicator and workspace menu integration`.

### Requirement: On-demand bookmarks popover overlay and Go menu integration
**Reason**: The dedicated top navigation bar has been removed; the `Bookmarks` popover trigger button now lives in the unified window titlebar.
**Migration**: Replaced by `Titlebar bookmarks popover overlay and Go menu integration`.
