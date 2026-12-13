# Spec Delta: directory-browsing

## MODIFIED Requirements

### Requirement: Directory entry listing and metadata columns
Each pane SHALL display a header showing its current path (abbreviating the user's home directory as `~`), interactive column headers (`Name`, `Size`, `Date Modified`) with a sort direction indicator on the active sort column, an optional parent entry (`..`) when not at filesystem root `/`, and entries ordered according to that pane's active sort configuration.

#### Scenario: Entries are ordered directories-first
- **WHEN** a directory containing both subdirectories and files is loaded using the default sort configuration
- **THEN** the parent row `..` appears first (unless at `/`), followed by directories sorted alphabetically ascending (case-insensitive), followed by files and `.app` bundles sorted alphabetically ascending (case-insensitive)

#### Scenario: Metadata formatting per row
- **WHEN** entries are rendered in a pane
- **THEN** regular directories display `--` for size with a folder indicator, files display human-readable byte sizes (e.g., `342 B`, `2.6 KB`, `1.4 MB`), and every entry displays a concise relative or formatted modification timestamp

#### Scenario: Unreadable directory error handling
- **WHEN** a pane attempts to open a directory that cannot be read due to permissions or missing path
- **THEN** the application SHALL remain responsive, display a concise non-crashing error state for that pane, and allow the user to navigate back to a readable parent directory

## ADDED Requirements

### Requirement: Hidden files visibility toggle
The application SHALL show dotfiles (entries whose names begin with `.`, excluding the synthetic `..` parent row) by default and SHALL allow users to toggle hidden-entry visibility on demand via `⇧⌘.` without blocking I/O or background polling.

#### Scenario: Dotfiles are visible by default at startup
- **WHEN** the application starts and loads a directory containing dotfiles (such as `.gitignore` or `.env`)
- **THEN** those dotfiles are displayed in both panes alongside regular entries

#### Scenario: Shift+Cmd+. hides and reveals dotfiles in memory
- **WHEN** the user presses `⇧⌘.` while no text input or conflict banner is active
- **THEN** dotfiles are immediately hidden across both panes (or immediately revealed if currently hidden) without re-reading the filesystem, keeping the synthetic `..` parent row visible when not at `/`

#### Scenario: Toggling hidden files preserves selection and synchronizes Quick Look
- **WHEN** the user toggles hidden files off while a regular entry is selected (or while a dotfile is selected)
- **THEN** a still-visible selected entry remains selected, a newly hidden selection clamps cleanly to the nearest surviving row, scroll bounds remain valid, and any open Quick Look preview updates to match the active selection

#### Scenario: Hidden-files setting persists across directory navigation and refresh
- **WHEN** dotfiles are hidden and a pane navigates to another directory or refreshes
- **THEN** newly loaded listings respect the hidden-files setting until the user toggles it back on

### Requirement: Independent per-pane column sorting
Each pane SHALL maintain its own sort column (`Name`, `Size`, or `Date Modified`) and sort direction (`Ascending` or `Descending`), defaulting to `Name` ascending, allowing users to change sort order via column header clicks or keyboard shortcuts without altering the opposite pane.

#### Scenario: Clicking another column header switches sort column with intuitive default direction
- **WHEN** a pane is sorted by `Name` ascending and the user clicks its `Size` or `Date Modified` column header
- **THEN** that pane becomes active, switches to `Size` descending (largest first) or `Date Modified` descending (newest first), updates its column sort indicator, and leaves the opposite pane's sort configuration unchanged

#### Scenario: Clicking the active sort column header toggles direction
- **WHEN** the user clicks the column header that is already active for a pane
- **THEN** that pane toggles between ascending and descending order for that column and updates its sort indicator (`^` for ascending, `v` for descending)

#### Scenario: Keyboard shortcuts sort the active pane without touching the opposite pane
- **WHEN** the user presses `⌃⌘1` (`Name`), `⌃⌘2` (`Size`), or `⌃⌘3` (`Date Modified`) while no text input or conflict banner is active
- **THEN** the active pane switches to that sort column (using its intuitive default direction when changing columns, or reversing direction when already active) without changing the opposite pane

#### Scenario: Directories remain grouped before files and parent row stays first
- **WHEN** a pane is sorted by `Name`, `Size`, or `Date Modified` in either ascending or descending order
- **THEN** the synthetic `..` parent row always stays at index 0 (when present), regular directories always precede files and `.app` bundles, and ties within a group break deterministically by case-insensitive `Name` ascending

#### Scenario: Re-sorting preserves selection, scroll visibility, and Quick Look synchronization
- **WHEN** a pane's sort order changes while an entry is selected
- **THEN** the pane re-sorts in memory without disk I/O, keeps the same entry selected, scrolls it into view if needed, and keeps any open Quick Look preview consistent with the active selection
