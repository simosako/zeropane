# Spec Delta: dual-pane-workspace

## ADDED Requirements

### Requirement: On-demand bookmarks popover overlay and Go menu integration
The workspace SHALL keep its dual-pane layout free of permanent sidebars by providing a compact top-bar Bookmarks trigger button (`⌘B`) that opens an anchored dark popover overlay displaying Quick Access and user Bookmarks sections, and SHALL expose Bookmarks and Quick Access actions cleanly in the macOS `Go` menu.

#### Scenario: Top-bar trigger or Cmd+B opens an anchored dark popover without disturbing panes
- **WHEN** the user clicks the top-bar Bookmarks trigger button or presses `⌘B` while no conflict banner is active
- **THEN** a dark floating popover overlay opens anchored below the trigger button showing **Quick Access** and **Bookmarks** sections with `1`–`9` shortcut badges, a button to add/remove the current folder as a bookmark, and per-bookmark remove (`×`) buttons, while both panes remain intact underneath and idle windows stay at zero redraws

#### Scenario: Clicking outside the popover or pressing Escape dismisses it cleanly
- **WHEN** the Bookmarks popover is open and the user clicks outside the popover surface (on the backdrop) or presses `Escape` or `⌘B`
- **THEN** the popover closes cleanly without triggering unintended clicks on underlying pane rows and returns normal keyboard control to the active pane

#### Scenario: Opening the popover coordinates cleanly with inline editors and Quick Look
- **WHEN** the user opens the Bookmarks popover while an inline path-jump, rename, new-folder input, or empty quick-filter bar is open
- **THEN** the conflicting inline editor closes cleanly before the popover opens, and while the popover is open normal pane navigation and type-ahead keys are intercepted by the popover

#### Scenario: macOS Go menu exposes Bookmarks and Quick Access shortcuts cleanly
- **WHEN** the application builds its macOS menu bar alongside standard menus and existing `File`, `View`, and `Go` actions
- **THEN** the `Go` menu exposes `Bookmarks…` (`⌘B`), `Toggle Bookmark` (`⌘D`), `Home` (`⇧⌘H`), `Desktop` (`⇧⌘D`), `Documents` (`⇧⌘O`), `Downloads` (`⌥⌘L`), and `Applications` (`⇧⌘A`) alongside `Back` (`⌘[`) and `Forward` (`⌘]`) with proper key equivalents and without duplicating standard macOS menu items
