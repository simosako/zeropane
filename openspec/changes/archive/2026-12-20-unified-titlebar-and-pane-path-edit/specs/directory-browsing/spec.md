# Spec Delta

## MODIFIED Requirements

### Requirement: Directory entry listing and metadata columns
Each pane SHALL display a header showing its current path (abbreviating the user's home directory as `~`) as an interactive clickable region for direct path input, interactive column headers (`Name`, `Size`, `Date Modified`) with a sort direction indicator on the active sort column, an optional parent entry (`..`) when not at filesystem root `/`, and entries ordered according to that pane's active sort configuration.

#### Scenario: Entries are ordered directories-first
- **WHEN** a directory containing both subdirectories and files is loaded using the default sort configuration
- **THEN** the parent row `..` appears first (unless at `/`), followed by directories sorted alphabetically ascending (case-insensitive), followed by files and `.app` bundles sorted alphabetically ascending (case-insensitive)

#### Scenario: Metadata formatting per row
- **WHEN** entries are rendered in a pane
- **THEN** regular directories display `--` for size with a folder indicator, files display human-readable byte sizes (e.g., `342 B`, `2.6 KB`, `1.4 MB`), and every entry displays a concise relative or formatted modification timestamp

#### Scenario: Unreadable directory error handling
- **WHEN** a pane attempts to open a directory that cannot be read due to permissions or missing path
- **THEN** the application SHALL remain responsive, display a concise non-crashing error state for that pane, and allow the user to navigate back to a readable parent directory

### Requirement: Keyboard direct path navigation
Users SHALL be able to open an inline path editor directly inside either pane's header by clicking that pane's path display or pressing `⇧⌘G` or `⌘L`, type an absolute, home-relative (`~`), or pane-relative path, and navigate that pane directly with `Return` or cancel cleanly with `Escape`.

#### Scenario: Opening direct path input prefills and focuses the active pane path
- **WHEN** the user presses `⇧⌘G` or `⌘L` while no conflict banner is active
- **THEN** the active pane's header replaces its path label with a focused single-line path editor prefilled with that pane's current directory path (selected for immediate replacement), keeps the pane's active indicator dot and Back/Forward buttons visible, displays `[Return] Go   [Esc] Cancel` in the bottom status bar, and suppresses normal pane navigation and type-ahead shortcuts while editing

#### Scenario: Clicking either pane's path header activates that pane and opens inline path editing
- **WHEN** the user clicks the path display area in either the active or inactive pane header while no conflict banner is active
- **THEN** that pane becomes the active pane (cancelling any open inline editor on the opposite pane), its header switches to the focused single-line path editor prefilled with that pane's current directory path, and the bottom status bar displays `[Return] Go   [Esc] Cancel`

#### Scenario: Submitting an existing directory navigates the active pane
- **WHEN** the user enters an existing directory path (absolute such as `/tmp`, home-relative such as `~/Projects`, or relative to the active pane's current directory) and presses `Return`
- **THEN** the path editor closes, the bottom status bar restores normal shortcut hints, focus returns to the pane workspace, and the active pane navigates to the resolved directory without modifying the opposite pane

#### Scenario: Submitting an existing file or app bundle selects it in its parent directory
- **WHEN** the user enters the path to an existing regular file or `.app` bundle and presses `Return`
- **THEN** the path editor closes, the bottom status bar restores normal shortcut hints, and the active pane navigates to the entry's parent directory with that entry selected

#### Scenario: Invalid or missing path shows an error without losing input
- **WHEN** the user submits a path that does not exist or cannot be resolved
- **THEN** the pane-header path editor remains open with the user's text preserved and an error-colored border, while the bottom status bar summary displays the concise validation error in error text color so the user can edit or cancel without cramping the input width

#### Scenario: Escape or pane switch cancels path editing cleanly
- **WHEN** the user presses `Escape` while editing the path (or switches active panes)
- **THEN** the path editor closes without changing either pane's directory, the bottom status bar restores normal shortcut hints and summary, focus returns to the pane workspace, and idle windows remain at zero redraws
