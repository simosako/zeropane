## ADDED Requirements

### Requirement: On-demand directory and application bundle size calculation
The application SHALL compute recursive sizes for directories and macOS `.app` bundles strictly on user demand off the UI thread (with zero eager calculation on startup, directory navigation, refresh, or idle rest), using macOS Finder-consistent logical byte totals and safe cooperative cancellation.

#### Scenario: Startup and directory browsing perform zero eager size calculations
- **WHEN** zeropane launches, navigates to a directory, refreshes a pane, or remains idle
- **THEN** no recursive directory size traversal runs in the background, directories and `.app` bundles display `--` in the `Size` column, and idle CPU and redraw usage remain zero

#### Scenario: Calculate Folder Size computes active pane total and populates immediate children in one pass
- **WHEN** the user triggers `Calculate Folder Size` via `⌃⌘S`, `View -> Calculate Folder Size`, or the empty pane background context menu on a readable pane
- **THEN** a single-pass off-UI-thread traversal computes the active pane directory's total recursive logical size and simultaneously populates the `Size` column for every immediate child directory and `.app` bundle in that pane with zero extra filesystem passes, leaving `..` blank

#### Scenario: Selected folder or multi-selection size calculation populates targeted rows
- **WHEN** the user invokes `Calculate Size` from a single directory or `.app` bundle row's context menu, or invokes `Calculate Sizes` from a multi-selection context menu containing one or more directories or `.app` bundles
- **THEN** the application computes recursive logical sizes for the targeted directory/bundle entries off the UI thread and updates each completed entry's `Size` column in place without blocking navigation or file operations

#### Scenario: Logical size semantics include dotfiles and stay safe across symlinks, hard links, volume boundaries, and permissions
- **WHEN** an on-demand directory size calculation traverses a directory tree
- **THEN** it sums logical file sizes (`st_size`) formatted in decimal SI units (`B`, `KB`, `MB`, `GB`, `TB`), includes hidden dotfiles even when hidden files are toggled off in the UI, does not follow directory symbolic links during recursion (resolving a symlinked top-level target once when explicitly targeted), counts hard-linked files (`nlink > 1`) only once per calculation job by `(st_dev, st_ino)`, does not cross filesystem volume boundaries (`st_dev` differing from the calculation root), and skips unreadable subdirectories without failing while marking the resulting size as partial (prefixed with `~`)

#### Scenario: Navigation, refresh, FSEvents updates, or manual cancellation immediately cancel and invalidate sizes
- **WHEN** a pane navigates to another directory, manually refreshes (`⌘R` or `⇧⌘R`), receives an automatic FSEvents directory refresh, or the user cancels an active pane size calculation via `Escape` (when no higher-priority overlay, active transfer, or Quick Look takes precedence) or the status bar `Cancel` control
- **THEN** any in-flight size calculation for that pane cancels cooperatively off the UI thread, partial or stale worker results are discarded, and on navigation, refresh, or FSEvents updates all in-memory calculated directory sizes and the pane folder total reset cleanly to `--`

#### Scenario: Size calculation remains non-blocking alongside browsing and file operations
- **WHEN** a directory size calculation is running in a pane
- **THEN** the user can continue moving selection, switching panes, using Quick Look, or starting copy/move/trash/archive operations without being blocked by the size calculation

## MODIFIED Requirements

### Requirement: Directory entry listing and metadata columns
Each pane SHALL display a header showing its current path (abbreviating the user's home directory as `~`) as an interactive clickable region for direct path input, interactive column headers (`Name`, `Size`, `Date Modified`) with a sort direction indicator on the active sort column, an optional parent entry (`..`) when not at filesystem root `/`, and entries ordered according to that pane's active sort configuration.

#### Scenario: Entries are ordered directories-first
- **WHEN** a directory containing both subdirectories and files is loaded using the default sort configuration
- **THEN** the parent row `..` appears first (unless at `/`), followed by directories sorted alphabetically ascending (case-insensitive), followed by files and `.app` bundles sorted alphabetically ascending (case-insensitive)

#### Scenario: Metadata formatting per row
- **WHEN** entries are rendered in a pane
- **THEN** regular directories and `.app` bundles display `--` for size by default (and display their formatted logical size, or `~<size>` when unreadable subdirectories were skipped, once computed on demand in memory for the current directory), regular files display human-readable byte sizes (e.g., `342 B`, `2.6 KB`, `1.4 MB`), and every entry displays a concise relative or formatted modification timestamp

#### Scenario: Unreadable directory error handling
- **WHEN** a pane attempts to open a directory that cannot be read due to permissions or missing path
- **THEN** the application SHALL remain responsive, display a concise non-crashing error state for that pane, and allow the user to navigate back to a readable parent directory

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

#### Scenario: Size sorting orders calculated directories and bundles ahead of uncalculated entries
- **WHEN** a pane is sorted by `Size` (ascending or descending) and some directories or `.app` bundles have calculated sizes while others remain uncalculated (`--`)
- **THEN** within each sort group, entries with known byte sizes sort by byte size in the requested direction while uncalculated (`--`) entries always appear after calculated entries (ordered by case-insensitive `Name` ascending)

#### Scenario: Completing a size calculation while sorted by Size re-sorts in place
- **WHEN** a pane is currently sorted by `Size` and an on-demand size calculation completes for one or more directories or `.app` bundles in that pane
- **THEN** the pane re-sorts in memory immediately, preserves selection on the currently focused entry, keeps multi-selection intact, and scrolls the selected row into view if needed

#### Scenario: Re-sorting preserves selection, scroll visibility, and Quick Look synchronization
- **WHEN** a pane's sort order changes while an entry is selected
- **THEN** the pane re-sorts in memory without disk I/O, keeps the same entry selected, scrolls it into view if needed, and keeps any open Quick Look preview consistent with the active selection

### Requirement: Right-click selection semantics and pane context menu
Right-clicking (or macOS Control-clicking) inside either pane SHALL activate that pane, apply Finder-familiar selection behavior on rows, and present a native macOS context menu tailored to the target (entry row, active multi-selection, synthetic `..` parent row, or empty pane background), including external app actions and on-demand directory size actions.

#### Scenario: Right-clicking an unselected row selects it and activates its pane
- **WHEN** the user right-clicks (or `⌃+Click`s) an entry row that is not currently part of a multi-selection in either the active or inactive pane
- **THEN** that pane becomes active, any prior multi-selection on that pane clears, selection moves to the clicked row, any unrelated inline editor cancels cleanly, and the single-entry native context menu opens including `Reveal in Finder` (`⌥⌘R`) and `Copy Path` (`⌥⌘C`)

#### Scenario: Right-clicking a regular directory row offers Open in Terminal
- **WHEN** the user right-clicks a regular directory row (excluding macOS `.app` bundles, regular files, the synthetic `..` parent row, and active multi-selections)
- **THEN** the single-entry context menu includes `Open in <Terminal>` (displaying the configured terminal application's name, defaulting to `Open in Terminal`) and `Calculate Size` alongside `Reveal in Finder` and `Copy Path`, while regular file rows, `..`, and multi-selection batch menus omit `Open in <Terminal>`

#### Scenario: Right-clicking a macOS application bundle offers Calculate Size
- **WHEN** the user right-clicks a macOS `.app` bundle row
- **THEN** the single-entry context menu includes `Calculate Size` while continuing to omit `Open in <Terminal>`, and regular file rows omit `Calculate Size`

#### Scenario: Right-clicking a multi-selected row preserves the multi-selection
- **WHEN** a pane has 2 or more entries multi-selected and the user right-clicks one of those selected rows
- **THEN** that pane becomes active without clearing the multi-selection and opens the multi-selection batch context menu covering all selected items, including `Reveal in Finder` (`⌥⌘R`), `Copy N Paths` (`⌥⌘C`), and `Calculate Sizes` whenever at least one selected entry is a directory or `.app` bundle (omitting `Calculate Sizes` when only regular files are selected)

#### Scenario: Right-clicking the synthetic parent row exposes only safe actions
- **WHEN** the user right-clicks the synthetic `..` parent row
- **THEN** that pane becomes active and opens a minimal context menu offering `Open Parent Folder`, `New Folder…`, and `Refresh`, without exposing rename, copy, move, Trash, Open in Terminal, Reveal in Finder, Copy Path, or Calculate Size actions

#### Scenario: Right-clicking empty pane background opens pane-level actions
- **WHEN** the user right-clicks empty space below the entry rows (or inside an empty directory) in either pane
- **THEN** that pane becomes active and opens a native context menu offering `New Folder…`, `Open in <Terminal>` (reflecting the configured terminal application's name with `⌃⌘T` key equivalent, enabled when the pane's directory is readable), `Open in Finder` (enabled when the pane's directory is readable), `Copy Folder Path`, `Calculate Folder Size` (`⌃⌘S`, enabled when the pane's directory is readable), clipboard `Paste` / `Move Items Here` actions, `Refresh`, checkable `Show Hidden Files`, and a `Sort By` submenu (`Name`, `Size`, `Date Modified`, `Ascending`, `Descending`)

#### Scenario: Empty pane background disables Open in Terminal on unreadable panes
- **WHEN** a pane is in a directory load error state and the user right-clicks its background area
- **THEN** `Open in <Terminal>` and `Calculate Folder Size` are disabled alongside `New Folder…`

#### Scenario: Empty pane background disables Open in Finder while keeping Copy Folder Path enabled on unreadable panes
- **WHEN** a pane is in a directory load error state and the user right-clicks its background area
- **THEN** `Open in Finder` is disabled alongside `New Folder…`, `Open in <Terminal>`, and `Calculate Folder Size`, while `Copy Folder Path` remains enabled so the user can copy the directory path string

#### Scenario: Selecting Sort By or Show Hidden Files from the pane context menu updates the pane immediately
- **WHEN** the user selects a sort column or direction from the `Sort By` submenu (or `Show Hidden Files`) in the pane context menu
- **THEN** the target pane updates its sort order in memory without altering the opposite pane (or toggles dotfiles visibility across both panes) and remains at zero idle redraws once settled

#### Scenario: Inline rename preserves native text-field editing menu
- **WHEN** inline filename renaming (`F2`) is active on a row and the user right-clicks inside the rename text input
- **THEN** the row context menu does not intercept the right-click so native text-editing menu actions remain available
