# directory-browsing Specification

## Purpose

Defines independent per-pane directory browsing, metadata presentation, non-blocking loading, keyboard and pointer navigation, and native macOS file and application launching.

## Requirements

### Requirement: Independent per-pane directory state
Each pane (left and right) SHALL maintain its own current directory path, sorted entry list, selected cursor index, and scroll position independently of the other pane.

#### Scenario: Navigating one pane does not alter the other pane
- **WHEN** the user navigates into a subdirectory in the left pane
- **THEN** the left pane displays the contents of that subdirectory while the right pane retains its previous directory, selection, and scroll position

#### Scenario: Initial startup directories
- **WHEN** the application starts without an explicit directory override
- **THEN** both panes open to a valid default directory (the user's home directory, falling back to `/` if unavailable) and load their contents asynchronously without blocking initial window presentation

### Requirement: Directory entry listing and metadata columns
Each pane SHALL display an interactive header showing its current path (`~`-abbreviated for local panes, a compact remote host badge alongside the remote path for SSH panes, or a compact `[ZIP]` archive badge alongside the archive-internal path for virtual `.zip` panes), interactive sortable column headers (`Name`, `Size`, `Date Modified`) with an active direction indicator, an optional parent row (`..`) when not at `/`, and entries ordered by that pane's active sort configuration.

#### Scenario: Entries are ordered directories-first
- **WHEN** a directory containing both subdirectories and files is loaded using the default sort configuration
- **THEN** the parent row `..` appears first (unless at `/`), followed by directories sorted alphabetically ascending (case-insensitive), followed by files and `.app` bundles sorted alphabetically ascending (case-insensitive)

#### Scenario: Metadata formatting per row
- **WHEN** entries are rendered in a pane
- **THEN** regular directories and `.app` bundles display `--` for size by default (and display their formatted logical size, or `~<size>` when unreadable subdirectories were skipped, once computed on demand in memory for the current directory), regular files display human-readable byte sizes (e.g., `342 B`, `2.6 KB`, `1.4 MB`), and every entry displays a concise relative or formatted modification timestamp

#### Scenario: Remote SSH pane header distinguishes remote locations visually
- **WHEN** a pane is displaying a remote SSH directory (such as `prod-web` at `/var/log`)
- **THEN** the pane header displays a subtle remote host badge (e.g., `SSH prod-web`) alongside `/var/log` so remote panes are visually distinct from local panes while keeping the header clickable for direct path editing

#### Scenario: Virtual .zip pane header distinguishes archive locations visually
- **WHEN** a pane is displaying the root or a subdirectory inside a local `.zip` archive (such as `release.zip` at `/src/ui`)
- **THEN** the pane header displays a compact archive badge (`ZIP release.zip`) alongside the internal POSIX path (`/` at archive root or `/src/ui` in a subdirectory) so read-only archive panes are visually distinct from local and SSH panes while keeping the header clickable for direct path editing

#### Scenario: Unreadable directory error handling
- **WHEN** a pane attempts to open a directory that cannot be read due to permissions or missing path
- **THEN** the application SHALL remain responsive, display a concise non-crashing error state for that pane, and allow the user to navigate back to a readable parent directory

### Requirement: Keyboard and pointer navigation within a pane
Users SHALL be able to move selection, open directories and local `.zip` archives as read-only virtual directories, return to parent directories, and launch local non-`.zip` files or macOS `.app` bundles (or open Quick Look for remote regular files and files inside `.zip` archives) using keyboard or pointer interactions.

#### Scenario: Cursor movement with keyboard
- **WHEN** the user presses `ArrowDown`, `ArrowUp`, `Home`, `End`, `PageDown`, or `PageUp`
- **THEN** the active pane's selection cursor moves accordingly, stays clamped within valid bounds, and keeps the selected row visible in the viewport

#### Scenario: Enter opens a directory
- **WHEN** a directory row (other than a local `.app` bundle) is selected in the active pane and the user presses `Return` or double-clicks it
- **THEN** the active pane navigates into that directory and resets its cursor to the first entry

#### Scenario: Enter or double-click on a local .zip file enters virtual archive browsing
- **WHEN** a local `.zip` regular file is selected in the active pane and the user presses `Return` or double-clicks it
- **THEN** the active pane enters that `.zip` archive as a read-only virtual directory at its archive root (or keeps the current directory and surfaces a concise error notice if the `.zip` archive is invalid or unreadable)

#### Scenario: Ascend to parent directory
- **WHEN** the user activates `..` or presses `Backspace` or `⌘ArrowUp` while not at `/` (including ascending from the root of a virtual `.zip` archive back to its enclosing local folder)
- **THEN** the active pane navigates to its parent directory and selects the directory or `.zip` archive that was just exited when present

#### Scenario: Launch files and macOS application bundles natively
- **WHEN** a non-`.zip` regular file or a macOS `.app` bundle is selected in a local pane and the user presses `Return` or double-clicks it
- **THEN** the application opens the file with its default macOS handler or launches the `.app` bundle via native macOS launch services rather than descending into `.app/Contents`

#### Scenario: Enter or double-click on a remote regular file opens Quick Look
- **WHEN** a regular file is selected in a remote SSH pane and the user presses `Return` or double-clicks it
- **THEN** the application opens opposite-pane Quick Look for that remote entry without downloading the file payload or invoking native macOS file launching

#### Scenario: Enter or double-click on an in-archive regular file opens Quick Look
- **WHEN** a regular file is selected inside a virtual `.zip` pane and the user presses `Return` or double-clicks it
- **THEN** the application opens opposite-pane Quick Look for that archive entry without extracting archive payloads to disk or invoking native macOS file launching

#### Scenario: Single click selects a row
- **WHEN** the user single-clicks an entry row in either pane
- **THEN** that pane becomes active and its selection cursor moves to the clicked row

### Requirement: Lightweight virtualized rendering and non-blocking I/O
Directory enumeration SHALL execute off the UI thread and panes SHALL virtualize row rendering so large directories remain fast with minimal memory and idle CPU usage.

#### Scenario: Rapid directory switching cancels stale results
- **WHEN** the user navigates to a new directory before a previous directory read completes
- **THEN** the stale directory result is discarded and only the latest directory's entries are displayed

#### Scenario: Idle resource discipline
- **WHEN** no user input or background directory read is in progress
- **THEN** the application SHALL NOT run periodic directory polling loops or continuous frame redraws

### Requirement: Type-ahead keyboard filename selection
Users SHALL be able to jump selection in the active pane by typing the leading character(s) of a filename, matching macOS Finder's prefix type-ahead behavior while preserving existing navigation, Quick Look, and conflict-prompt shortcuts.

#### Scenario: Single character jumps to the first matching entry
- **WHEN** the active pane contains entries and the user types a printable character (such as `f`) with no Command, Control, or Option modifier held
- **THEN** the active pane moves selection to the first non-parent (`..`) entry whose name starts with that character (case-insensitive) and scrolls the selected row into view

#### Scenario: Rapid multi-character typing refines the prefix match
- **WHEN** the user types multiple characters in succession within the type-ahead idle window (700 ms), such as `c` followed by `a`
- **THEN** the active pane matches against the combined prefix (`ca`, case-insensitive) and selects the first matching entry

#### Scenario: Idle pause resets the type-ahead buffer lazily
- **WHEN** more than 700 ms elapses after the previous typed character and the user types a new character (such as `m`)
- **THEN** the previous query is discarded and selection jumps to the first entry starting with `m` without running any background timer

#### Scenario: Repeated same-letter presses cycle through matching entries
- **WHEN** the user types the same single character repeatedly within the idle window and no entry starts with the doubled prefix (for example pressing `f` again when no entry starts with `ff`)
- **THEN** selection cycles forward to the next entry starting with that character, wrapping around to the first matching entry after the last match

#### Scenario: No matching entry preserves current selection
- **WHEN** the user types a character or prefix that matches no entry in the active pane
- **THEN** the current selection remains unchanged and the application stays responsive

#### Scenario: Type-ahead updates open Quick Look preview
- **WHEN** Quick Look preview mode is open in the opposite pane and type-ahead typing changes the active pane's selection
- **THEN** the Quick Look preview updates asynchronously to display the newly selected entry

#### Scenario: Space, navigation keys, and conflict banner take precedence cleanly
- **WHEN** the user presses `Space` (to toggle Quick Look), presses a navigation or file-operation key, switches panes, navigates directories, clicks a row, or has the conflict confirmation banner open
- **THEN** any active type-ahead buffer is cleared and the existing shortcut or conflict-banner action executes without interference

### Requirement: Manual in-place pane refresh
Users SHALL be able to refresh the active pane (`⌘R`) or both panes simultaneously (`⇧⌘R`) on demand without background filesystem polling, preserving cursor proximity, scroll offset, and open Quick Look synchronization.

#### Scenario: Command+R refreshes the active pane in place
- **WHEN** the user presses `⌘R` while no text input or conflict banner is active
- **THEN** the active pane reloads its current directory off the UI thread without flashing a blank loading state, keeps the previously selected entry selected (or clamps to the nearest surviving row if removed), and displays a concise status confirmation

#### Scenario: Shift+Command+R refreshes both panes simultaneously
- **WHEN** the user presses `⇧⌘R` while no text input or conflict banner is active
- **THEN** both the left and right panes reload their current directories off the UI thread while preserving each pane's independent cursor proximity and scroll offset

#### Scenario: Refresh synchronizes an open Quick Look preview
- **WHEN** Quick Look preview mode is open in the opposite pane and the user refreshes the active pane via `⌘R` or `⇧⌘R`
- **THEN** the Quick Look preview reloads to reflect external modifications to the currently selected entry (or switches to the newly selected entry if the previous entry no longer exists)

### Requirement: Keyboard direct path navigation
Users SHALL be able to open an inline path editor directly inside either pane's header by clicking that pane's path display or pressing `⇧⌘G` or `⌘L`, type a local path (absolute, home-relative `~`, or pane-relative), an SSH URI (`ssh://[user@]host[:port][/path]`, or a remote absolute/relative path when editing a remote pane), or an internal archive path when editing a `.zip` pane, and navigate that pane directly with `Return` or cancel cleanly with `Escape`.

#### Scenario: Opening direct path input prefills and focuses the active pane path
- **WHEN** the user presses `⇧⌘G` or `⌘L` while no conflict banner is active
- **THEN** the active pane's header replaces its path label with a focused single-line path editor prefilled with that pane's current location (local path for local panes, `ssh://...` URI for remote panes, `<archive_path>` or `<archive_path>/<inner_path>` for virtual `.zip` panes, selected for immediate replacement), keeps the pane's active indicator dot and Back/Forward buttons visible, displays `[Return] Go   [Esc] Cancel` in the bottom status bar, and suppresses normal pane navigation and type-ahead shortcuts while editing

#### Scenario: Clicking either pane's path header activates that pane and opens inline path editing
- **WHEN** the user clicks the path display area in either the active or inactive pane header while no conflict banner is active
- **THEN** that pane becomes the active pane (cancelling any open inline editor on the opposite pane), its header switches to the focused single-line path editor prefilled with that pane's current location, and the bottom status bar displays `[Return] Go   [Esc] Cancel`

#### Scenario: Submitting an existing directory navigates the active pane
- **WHEN** the user enters an existing directory path (absolute such as `/tmp`, home-relative such as `~/Projects`, or relative to the active pane's current directory) and presses `Return`
- **THEN** the path editor closes, the bottom status bar restores normal shortcut hints, focus returns to the pane workspace, and the active pane navigates to the resolved directory without modifying the opposite pane

#### Scenario: Submitting an SSH URI or remote path navigates to the remote location
- **WHEN** the user submits a valid SSH URI (such as `ssh://prod-web/var/log`, `ssh://prod-web`, or `ssh://deploy@host:2222/~/app`) from any pane, or submits a remote POSIX path (such as `/etc` or `subdir`) while editing a remote pane, and presses `Return`
- **THEN** the path editor closes, focus returns to the pane workspace, and the active pane connects or navigates to that remote directory off the UI thread without blocking the UI

#### Scenario: Submitting a local path or archive-internal path from a virtual .zip pane navigates cleanly
- **WHEN** the user edits the path of a virtual `.zip` pane and submits a valid local path (such as `~/Projects`, `/tmp`, or an explicit existing local directory), an `ssh://` URI, or an existing virtual subdirectory path inside the active `.zip` archive (such as `src/ui` or `/docs`)
- **THEN** the path editor closes cleanly and the active pane navigates to that local directory, remote SSH location, or in-archive virtual directory, releasing the previous `.zip` index cache when leaving the archive

#### Scenario: Submitting a local path from a remote pane returns to the local filesystem
- **WHEN** the user edits the path of a remote SSH pane, enters a local path (such as `~/Projects` or an explicit existing local path via `file://` or Home/Quick Access shortcut), or navigates via `⌘B` / `⇧⌘H`
- **THEN** the active pane transitions back to the local directory cleanly and releases the previous remote SSH session if no other pane still references that host

#### Scenario: Submitting an existing file or app bundle selects it in its parent directory
- **WHEN** the user enters the path to an existing local regular file or `.app` bundle and presses `Return`
- **THEN** the path editor closes, the bottom status bar restores normal shortcut hints, and the active pane navigates to the entry's parent directory with that entry selected

#### Scenario: Invalid or missing path shows an error without losing input
- **WHEN** the user submits a path or malformed `ssh://` URI that does not exist or cannot be parsed
- **THEN** the pane-header path editor remains open with the user's text preserved and an error-colored border, while the bottom status bar summary displays the concise validation error in error text color so the user can edit or cancel without cramping the input width

#### Scenario: Escape or pane switch cancels path editing cleanly
- **WHEN** the user presses `Escape` while editing the path (or switches active panes)
- **THEN** the path editor closes without changing either pane's directory, the bottom status bar restores normal shortcut hints and summary, focus returns to the pane workspace, and idle windows remain at zero redraws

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

#### Scenario: Size sorting orders calculated directories and bundles ahead of uncalculated entries
- **WHEN** a pane is sorted by `Size` (ascending or descending) and some directories or `.app` bundles have calculated sizes while others remain uncalculated (`--`)
- **THEN** within each sort group, entries with known byte sizes sort by byte size in the requested direction while uncalculated (`--`) entries always appear after calculated entries (ordered by case-insensitive `Name` ascending)

#### Scenario: Completing a size calculation while sorted by Size re-sorts in place
- **WHEN** a pane is currently sorted by `Size` and an on-demand size calculation completes for one or more directories or `.app` bundles in that pane
- **THEN** the pane re-sorts in memory immediately, preserves selection on the currently focused entry, keeps multi-selection intact, and scrolls the selected row into view if needed

#### Scenario: Re-sorting preserves selection, scroll visibility, and Quick Look synchronization
- **WHEN** a pane's sort order changes while an entry is selected
- **THEN** the pane re-sorts in memory without disk I/O, keeps the same entry selected, scrolls it into view if needed, and keeps any open Quick Look preview consistent with the active selection

### Requirement: Multi-item selection within a pane
Each pane SHALL independently support selecting multiple real filesystem entries (always excluding the synthetic `..` parent row) via `⇧↑`/`⇧↓`, `⌘+Click`, `⇧+Click`, and `⌘A`, while returning cleanly to standard single-item selection on plain navigation or `Escape`.

#### Scenario: Shift+Arrow extends and contracts a contiguous range selection
- **WHEN** the user presses `⇧↓` or `⇧↑` in the active pane
- **THEN** the pane anchors selection at the starting cursor row (when not already anchored), moves the focus cursor one row, selects all non-parent (`..`) entries between the anchor and the new cursor row inclusively, scrolls the cursor row into view, and updates any open Quick Look preview to the focused cursor entry

#### Scenario: Cmd+Click toggles individual entries without clearing other selections
- **WHEN** the user `⌘+Click`s a non-parent entry row in either pane
- **THEN** that pane becomes active, seeds the previously focused non-parent entry if multi-selection was not yet active, toggles the clicked entry in or out of the selection set, moves focus to the clicked row, and leaves the opposite pane's selection untouched

#### Scenario: Shift+Click selects a contiguous range from the anchor row
- **WHEN** the user `⇧+Click`s an entry row in either pane
- **THEN** that pane becomes active and selects all non-parent (`..`) entries inclusively between the current anchor (or previous cursor row) and the clicked row

#### Scenario: Cmd+A selects all visible non-parent entries
- **WHEN** the user presses `⌘A` while no text input or conflict banner is active
- **THEN** all currently visible non-parent (`..`) entries in the active pane are added to its multi-selection set

#### Scenario: Plain navigation, plain click, directory change, or Escape clears multi-selection
- **WHEN** a pane has a multi-selection active and the user presses a plain arrow/page/home/end key, performs a plain single click, navigates to another directory, types a type-ahead prefix, or presses `Escape` (when Quick Look, text inputs, and conflict banners are closed)
- **THEN** the multi-selection set clears cleanly and the pane returns to standard single-item cursor selection

#### Scenario: Multi-selection survives re-sorting and prunes newly hidden or removed entries
- **WHEN** a pane has multiple entries selected and the user changes its sort order, toggles hidden files off, or refreshes after external deletions
- **THEN** still-visible selected entries remain selected across re-ordering while any hidden or removed entries are pruned from the selection set cleanly

### Requirement: Right-click selection semantics and pane context menu
Right-clicking (or macOS Control-clicking) inside either pane SHALL activate that pane, apply Finder-familiar row selection, and present a target-tailored native macOS context menu—including `Open with Default App` on local `.zip` rows, `Open in <Editor>` / `Open in Editor…` on eligible local targets, and `New File` on writable panes while omitting unsupported mutating or local-only actions on remote SSH and read-only `.zip` panes.

#### Scenario: Right-clicking an unselected row selects it and activates its pane
- **WHEN** the user right-clicks (or `⌃+Click`s) an entry row that is not currently part of a multi-selection in either the active or inactive pane
- **THEN** that pane becomes active, any prior multi-selection on that pane clears, selection moves to the clicked row, any unrelated inline editor cancels cleanly, and the single-entry native context menu opens including `Open in <Editor>` (`F4`, or `Open in Editor…` when unconfigured) for regular files and regular directories, `Reveal in Finder` (`⌥⌘R`), and `Copy Path` (`⌥⌘C`) on local panes

#### Scenario: Right-clicking a local .zip file offers virtual Open, Open with Default App, Quick Look, and Extract
- **WHEN** the user right-clicks a local `.zip` regular file row
- **THEN** the single-entry context menu offers `Open` (`Return`, entering the archive as a virtual folder), `Open with Default App` (launching via macOS native `open_path`), `Quick Look` (`Space`), and `Extract` alongside standard local file actions

#### Scenario: Right-clicking a regular directory row offers Open in Terminal
- **WHEN** the user right-clicks a regular directory row in a local pane (excluding macOS `.app` bundles, regular files, the synthetic `..` parent row, and active multi-selections)
- **THEN** the single-entry context menu includes `Open in <Editor>` / `Open in Editor…` (`F4`), `Open in <Terminal>` (displaying the configured terminal application's name, defaulting to `Open in Terminal`), and `Calculate Size` alongside `Reveal in Finder` and `Copy Path`, while regular file rows, `..`, and multi-selection batch menus omit `Open in <Terminal>`

#### Scenario: Right-clicking a macOS application bundle offers Calculate Size
- **WHEN** the user right-clicks a macOS `.app` bundle row in a local pane
- **THEN** the single-entry context menu includes `Calculate Size` while omitting `Open in <Editor>` / `Open in Editor…` and `Open in <Terminal>`, and regular file rows omit `Calculate Size`

#### Scenario: Right-clicking a multi-selected row preserves the multi-selection
- **WHEN** a local pane has 2 or more entries multi-selected and the user right-clicks one of those selected rows
- **THEN** that pane becomes active without clearing the multi-selection and opens the multi-selection batch context menu covering all selected items, including `Open N Items in <Editor>` / `Open N Items in Editor…` (`F4`) whenever at least one selected entry is a regular file or regular directory (omitting it when only `.app` bundles are selected), `Reveal in Finder` (`⌥⌘R`), `Copy N Paths` (`⌥⌘C`), and `Calculate Sizes` whenever at least one selected entry is a directory or `.app` bundle (omitting `Calculate Sizes` when only regular files are selected)

#### Scenario: Right-clicking rows or background in a virtual .zip pane exposes only supported Phase 1 read-only actions
- **WHEN** the user right-clicks a row, multi-selection, `..`, or empty pane background inside a virtual `.zip` pane
- **THEN** the context menu exposes supported read-only and selective-extraction actions (`Open` for virtual directories, `Quick Look`, `Copy to Opposite Pane`, `Copy`, `Copy Path` / `Copy N Paths` / `Copy Folder Path`, `Open Parent Folder` / `Exit Archive`, `Refresh`, `Show Hidden Files`, and `Sort By`) and omits mutating and local-only actions (`Rename`, `New Folder…`, `New File…`, `Move to Opposite Pane`, `Paste`, `Move to Trash`, `Compress`/`Extract`, `Open in <Editor>` / `Open in Editor…`, `Open in <Terminal>`, `Reveal in Finder`/`Open in Finder`, and `Calculate Size`/`Calculate Folder Size`)

#### Scenario: Right-clicking rows or background in a remote SSH pane exposes only supported Phase 1 actions
- **WHEN** the user right-clicks a row, multi-selection, `..`, or empty pane background inside a remote SSH pane
- **THEN** the context menu exposes supported remote actions (`Open` for directories and symlinks, `Quick Look`, `Rename`, `Copy`/`Move to Opposite Pane`, `Copy`/`Paste`, `Copy Path` / `Copy N Paths` / `Copy Folder Path`, `Delete Permanently`, `New Folder…`, `New File…`, `Refresh`, `Show Hidden Files`, `Sort By`, and `Disconnect`) and omits local-only macOS actions (`Compress`/`Extract`, `Open in <Editor>` / `Open in Editor…`, `Open in <Terminal>`, `Reveal in Finder`/`Open in Finder`, and `Calculate Size`/`Calculate Folder Size`)

#### Scenario: Right-clicking the synthetic parent row exposes only safe actions
- **WHEN** the user right-clicks the synthetic `..` parent row
- **THEN** that pane becomes active and opens a minimal context menu offering `Open Parent Folder` (or `Exit Archive` at a `.zip` root), `New Folder…` and `New File…` (writable panes only), and `Refresh`, without exposing rename, copy, move, Trash, Open in Editor, Open in Terminal, Reveal in Finder, Copy Path, or Calculate Size actions

#### Scenario: Right-clicking empty pane background opens pane-level actions
- **WHEN** the user right-clicks empty space below the entry rows (or inside an empty directory) in either local pane
- **THEN** that pane becomes active and opens a native context menu offering `New Folder…`, `New File…` (`⌥⌘N`), `Open in <Editor>` / `Open in Editor…` (enabled when the pane's directory is readable), `Open in <Terminal>` (reflecting the configured terminal application's name with `⌃⌘T` key equivalent, enabled when the pane's directory is readable), `Open in Finder` (enabled when the pane's directory is readable), `Copy Folder Path`, `Calculate Folder Size` (`⌃⌘S`, enabled when the pane's directory is readable), clipboard `Paste` / `Move Items Here` actions, `Refresh`, checkable `Show Hidden Files`, and a `Sort By` submenu (`Name`, `Size`, `Date Modified`, `Ascending`, `Descending`)

#### Scenario: Empty pane background disables Open in Terminal on unreadable panes
- **WHEN** a local pane is in a directory load error state and the user right-clicks its background area
- **THEN** `Open in <Editor>` / `Open in Editor…`, `Open in <Terminal>`, and `Calculate Folder Size` are disabled alongside `New Folder…` and `New File…`

#### Scenario: Empty pane background disables Open in Finder while keeping Copy Folder Path enabled on unreadable panes
- **WHEN** a local pane is in a directory load error state and the user right-clicks its background area
- **THEN** `Open in Finder` is disabled alongside `New Folder…`, `New File…`, `Open in <Editor>` / `Open in Editor…`, `Open in <Terminal>`, and `Calculate Folder Size`, while `Copy Folder Path` remains enabled so the user can copy the directory path string

#### Scenario: Selecting Sort By or Show Hidden Files from the pane context menu updates the pane immediately
- **WHEN** the user selects a sort column or direction from the `Sort By` submenu (or `Show Hidden Files`) in the pane context menu
- **THEN** the target pane updates its sort order in memory without altering the opposite pane (or toggles dotfiles visibility across both panes) and remains at zero idle redraws once settled

#### Scenario: Inline rename preserves native text-field editing menu
- **WHEN** inline filename renaming (`F2`) is active on a row and the user right-clicks inside the rename text input
- **THEN** the row context menu does not intercept the right-click so native text-editing menu actions remain available

### Requirement: Per-pane directory navigation history
Each pane SHALL independently maintain bounded back and forward directory navigation stacks (capped at 64 entries per stack), allowing users to revisit recent directories via `⌘[` (Back) and `⌘]` (Forward) or pane header history controls while restoring cursor proximity.

#### Scenario: Navigating directories records independent per-pane back history
- **WHEN** the user navigates from directory A to directory B and then to directory C in the left pane while the right pane stays in directory X
- **THEN** the left pane can navigate back to B and then to A via `⌘[` without affecting the right pane's directory or history

#### Scenario: Going Back and Forward restores cursor proximity
- **WHEN** the user selects `README.md` in directory A, navigates to directory B, and then triggers Back (`⌘[` or the pane back button) and later Forward (`⌘]` or the pane forward button)
- **THEN** returning to A reselects `README.md` when still present and going forward returns to B with its prior selected entry restored when present

#### Scenario: New non-history navigation clears forward history
- **WHEN** the user navigates back from C to B (leaving C on the forward stack) and then opens a different directory D
- **THEN** the forward history stack clears cleanly while B is pushed onto the back stack

#### Scenario: Duplicate or startup navigation does not pollute history
- **WHEN** a pane performs its initial startup load or navigates to the directory it is already displaying
- **THEN** no duplicate history entry is pushed onto its back stack

#### Scenario: Back and Forward at stack bounds are safe no-ops
- **WHEN** the user presses `⌘[` with an empty back stack or `⌘]` with an empty forward stack
- **THEN** no directory load is triggered, current selection remains unchanged, and idle windows stay at zero redraws

#### Scenario: History remains responsive if a previously visited folder was removed
- **WHEN** the user navigates back to a directory that was deleted externally
- **THEN** the pane surfaces its normal non-crashing error state and still allows going Forward, Back, or to a readable parent directory

### Requirement: Inline in-memory quick filter
Users SHALL be able to filter the active pane's current directory in memory via `⌘F` (case-insensitive substring match against entry names) with zero disk I/O and zero background timers, while keeping `..` visible, supporting file actions and Quick Look on filtered matches, and clearing cleanly on `Escape` or directory change.

#### Scenario: Cmd+F opens and focuses the active pane's inline filter bar
- **WHEN** the user presses `⌘F` while no conflict banner is active
- **THEN** an inline quick-filter bar opens beneath the active pane's column headers with its single-line text input focused, suppressing normal pane navigation and type-ahead shortcuts while editing

#### Scenario: Typing narrows visible rows live in memory without disk I/O
- **WHEN** the user types a substring (such as `rs`) into the quick-filter input
- **THEN** only entries whose names contain that substring (case-insensitive) plus the synthetic `..` parent row remain visible immediately in memory, matching the pane's active sort order and hidden-files setting, and any open Quick Look preview updates to the focused selection

#### Scenario: Filtering prefers selecting a matching real entry when possible
- **WHEN** the filter query narrows a directory while the cursor is on `..` (or on an entry filtered out by the query) and at least one real entry matches
- **THEN** selection moves cleanly to the first matching real entry (while preserving selection on the current real entry whenever it still matches)

#### Scenario: Arrow keys browse matches while typing, Return opens immediately, and Shift+Return focuses the filtered list
- **WHEN** the quick-filter input is focused and the user presses `ArrowDown`/`ArrowUp` to move selection and then presses `Return` (or `⇧Return`)
- **THEN** `ArrowDown`/`ArrowUp` moves the active pane's selection through matching rows, `Return` immediately enters the selected folder or opens the selected file on the first keypress (clearing the filter when entering a folder, and safely blurring without navigating up to `..` when there are zero matches), and `⇧Return` (or clicking a row) blurs the filter input while keeping the filter active so `Space` (Quick Look), `⌘A`, `F5`/`F6`/`F8`, and `F2` operate directly on the filtered rows

#### Scenario: Escape, clear button, or directory navigation clears the filter cleanly
- **WHEN** the user presses `Escape` while the filter input is focused (or presses `Escape` in the pane after Quick Look and multi-selection are closed, clicks the filter bar's clear button, or navigates that pane to another directory including Back/Forward)
- **THEN** the filter query clears, the filter bar closes, all entries matching the current hidden-files setting are restored in memory without disk I/O, and idle windows remain at zero redraws

#### Scenario: In-place refresh, hidden-files toggle, and sorting compose with active filter
- **WHEN** a pane has an active quick filter and the user refreshes (`⌘R` / `⇧⌘R`), toggles hidden files (`⇧⌘.`), or changes sort order
- **THEN** the active filter remains applied to the updated or re-sorted entries without duplicating or losing non-matching entries

### Requirement: Quick Access locations and user folder bookmarks
Users SHALL be able to jump the active pane to standard macOS Quick Access locations (`Home`, `Desktop`, `Documents`, `Downloads`, `Applications`, `/Volumes`) via Finder-standard shortcuts (`⇧⌘H`, `⇧⌘D`, `⇧⌘O`, `⌥⌘L`, `⇧⌘A`) or the Bookmarks popover (`⌘B`), and toggle user bookmarks for the active pane's current local or remote SSH directory via `⌘D`.

#### Scenario: Finder-standard shortcuts jump the active pane directly
- **WHEN** the user presses `⇧⌘H` (Home), `⇧⌘D` (Desktop), `⇧⌘O` (Documents), `⌥⌘L` (Downloads), or `⇧⌘A` (Applications) while no text input or conflict banner is active
- **THEN** the active pane navigates directly to that macOS location (recording normal directory history on the active pane and leaving the opposite pane unchanged), or surfaces a concise status notice if that folder is unavailable

#### Scenario: Cmd+D toggles a bookmark for the active pane's current directory
- **WHEN** the user presses `⌘D` while the active pane is displaying a readable local or remote SSH directory not yet bookmarked (and presses `⌘D` again while in that same directory)
- **THEN** the first press adds that location to the user bookmarks list (preventing duplicates across canonical local paths and normalized `ssh://` locations) and shows a concise confirmation notice, and the second press removes that bookmark and shows a concise confirmation notice

#### Scenario: Activating a remote bookmark connects or reuses the SSH session on demand
- **WHEN** the user selects a saved remote SSH bookmark from the Bookmarks popover (`⌘B`) via keyboard (`Return` or `1`–`9`) or click
- **THEN** the popover closes cleanly and the active pane navigates to that remote SSH directory off the UI thread (reusing an active session for that host when already connected, or connecting on demand via system SSH otherwise) without altering the opposite pane

#### Scenario: Keyboard navigation inside the Bookmarks popover jumps or removes cleanly
- **WHEN** the Bookmarks popover is open (`⌘B`)
- **THEN** `ArrowDown`/`ArrowUp` moves the highlighted item across Quick Access and user Bookmarks, `Return` navigates the active pane to the highlighted local or remote location and closes the popover, pressing `1`–`9` jumps immediately to the corresponding 1st–9th listed entry and closes the popover, pressing `Backspace`/`Delete` on a highlighted user bookmark removes that bookmark without modifying Quick Access entries, and `Escape` closes the popover without navigating

### Requirement: Lightweight session, preference, and bookmark persistence
The application SHALL atomically persist user bookmarks (both local paths and `ssh://` remote locations) and lightweight session preferences (last local left/right directories, hidden-files visibility, preview line wrapping, per-pane sort settings, preferred terminal app, preferred editor app, and window dimensions) under `~/Library/Application Support/zeropane/state.conf` with graceful fallback and zero automatic SSH reconnections at startup.

#### Scenario: Saved session, preferences, and bookmarks restore on launch
- **WHEN** the application exits cleanly after saving local and remote `ssh://` bookmarks, hidden-files preference, per-pane sort settings, preferred terminal application, preferred editor application, left/right local directories, and a resized window, and then relaunches normally
- **THEN** the new launch opens with the saved window dimensions, restores both panes' last local directories and independent sort configurations, applies the saved hidden-files visibility, preferred terminal application, and preferred editor application, and restores both local and remote `ssh://` bookmarks in saved order without connecting to any remote bookmark at startup

#### Scenario: Remote SSH pane locations do not trigger automatic connections at startup
- **WHEN** a pane is displaying a remote SSH directory when the application saves state or quits and then relaunches
- **THEN** persisted pane directories retain the last local directory (or fall back to the default local directory) so launching zeropane never initiates blocking or unexpected SSH network connections

#### Scenario: Preferred terminal app persists across launches and defaults to macOS Terminal
- **WHEN** no `terminal_app` entry is present in `state.conf` (or the entry is empty or malformed)
- **THEN** the application defaults to macOS `Terminal.app` without scanning installed applications at startup, and once the user selects a known terminal or custom `.app` bundle, that selection persists in `state.conf` and restores on subsequent launches

#### Scenario: Preferred editor app persists across launches and defaults to unconfigured
- **WHEN** no `editor_app` entry is present in `state.conf` (or the entry is empty or malformed)
- **THEN** the application leaves the editor preference unconfigured without scanning installed applications at startup, and once the user selects a curated editor or custom `.app` bundle, that selection persists under `editor_app=` in `state.conf` (in a format that does not conflict with future CLI editor identifiers) and restores on subsequent launches

#### Scenario: Missing or removed saved directories fall back safely without crashing
- **WHEN** a persisted `left_dir` or `right_dir` no longer exists on disk at startup (or the state file is missing or contains malformed local or `ssh://` bookmark lines)
- **THEN** the application ignores malformed lines without failing startup, falls back any missing pane directory to the default start directory (home directory or `/`), and still restores all valid remaining fields and bookmarks

#### Scenario: Persistence writes atomically and does not touch disk during headless scenes or idle rest
- **WHEN** bookmarks or preferences change, or when the window closes or quits in a normal interactive launch
- **THEN** state is written atomically via a temporary sibling file and rename without partial writes, normal browsing or idle rest performs zero periodic disk writes, and headless scenes/snapshots (`--scene`, `--snap`, `--tree`, `--script`) do not read or modify the user's persisted state file

### Requirement: Automatic macOS FSEvents live directory refresh
The application SHALL watch only the currently displayed local pane directories (and the enclosing local parent directory of any open virtual `.zip` pane) using macOS native FSEvents (non-recursive, event-driven, with no periodic polling timers) and SHALL quietly refresh affected local or virtual `.zip` panes and any open Quick Look preview after brief burst coalescing while deferring disruptive refreshes during active inline editing or internal transfers.

#### Scenario: External file creation, rename, modification, or deletion refreshes affected pane automatically
- **WHEN** an external process creates, modifies, renames, or removes a direct child entry in a local directory currently open in the left or right pane (or in both panes when viewing the same directory)
- **THEN** the affected pane(s) quietly refresh in place off the UI thread after brief event coalescing, preserving cursor proximity, scroll offset, active quick filter, and multi-selection without flashing a loading screen or clobbering transient status notices

#### Scenario: External modification or deletion of an open .zip archive refreshes the virtual .zip pane
- **WHEN** a pane is browsing inside a local `.zip` archive and an external process (or the opposite pane) modifies, replaces, renames, or deletes that `.zip` file on disk
- **THEN** FSEvents on the archive's enclosing local directory triggers a quiet revalidation of the `.zip` pane off the UI thread (reloading updated entries or surfacing a recoverable pane error if the archive was removed) without polling

#### Scenario: Deep nested subdirectory activity and pure read access do not trigger spurious refreshes
- **WHEN** external processes modify files nested deeper than direct children of a watched pane directory (such as inside a subdirectory `target/debug/...`) or only read files without changing them
- **THEN** the watched pane ignores those events and performs zero directory re-reads and zero UI redraws

#### Scenario: Open Quick Look preview updates when external edits affect the active pane
- **WHEN** Quick Look preview mode is open in the opposite pane and an external process modifies or removes the currently previewed file in the active local pane's directory
- **THEN** the active pane refreshes automatically and reloads the open Quick Look preview to reflect the updated content or newly selected entry

#### Scenario: Automatic refreshes defer cleanly during inline editing and internal operations
- **WHEN** an external filesystem event arrives for a pane while inline rename (`F2`), inline new folder (`⇧⌘N` / `F7`), inline new file (`⌥⌘N` / `⇧F4`), inline path jump (`⇧⌘G` / `⌘L`), an active file operation, or a conflict banner is active
- **THEN** the automatic refresh does not disrupt or cancel the user's active input or operation, and any deferred refresh for that pane runs cleanly once the inline editor finishes or cancels

#### Scenario: Navigating panes updates watched directories cleanly and idle usage remains near zero
- **WHEN** either pane navigates to a different local directory, into or out of a virtual `.zip` archive, or to a remote SSH directory (or when the application starts in headless snapshot/scene mode, closes, or quits)
- **THEN** the watcher unregisters any departed local directory (unless still needed by the opposite pane), skips FSEvents registration for remote SSH panes without starting any polling timer, headless scenes start zero watchers, and idle windows remain at zero polling timers and zero redraws

#### Scenario: Manual refresh remains available at all times
- **WHEN** the user presses `⌘R` or `⇧⌘R` regardless of whether live watching is active or whether a pane is local, virtual `.zip`, or remote
- **THEN** manual in-place refresh continues to reload the active pane (or both panes) on demand with explicit status confirmation

### Requirement: Open directory in preferred macOS terminal
Users SHALL be able to open a pane's current directory (via empty-area right-click, `File -> Open in <Terminal>`, or `⌃⌘T`) or a right-clicked regular subdirectory row in their configured macOS terminal application off the UI thread without AppleScript permission prompts, defaulting to macOS `Terminal.app` and reporting explicit errors when the configured terminal cannot be launched.

#### Scenario: Empty pane context menu opens that pane's current directory in the configured terminal
- **WHEN** the user right-clicks empty space in either the left or right pane and selects `Open in <Terminal>`
- **THEN** the application activates that pane and launches the configured macOS terminal application targeting that pane's current directory off the UI thread, displaying a concise confirmation notice in the status bar

#### Scenario: Regular directory row context menu opens that specific subdirectory
- **WHEN** the user right-clicks a regular directory row (such as `src`) and selects `Open in <Terminal>`
- **THEN** the application launches the configured macOS terminal application targeting that specific directory's path rather than its parent pane directory

#### Scenario: Ctrl+Cmd+T and File menu always open the active pane's current directory
- **WHEN** the user presses `⌃⌘T` or chooses `File -> Open in <Terminal>` while no text input, conflict banner, or modal popover is consuming keyboard input (even when the active pane's cursor is resting on a subdirectory row)
- **THEN** the application launches the configured macOS terminal application targeting the active pane's current directory (or does nothing safely if that pane is in a load error state)

#### Scenario: Terminal-specific launch arguments are applied cleanly off the UI thread
- **WHEN** the configured terminal requires explicit working-directory flags (such as `Alacritty` requiring `--working-directory <dir>`) or uses standard macOS bundle opening (`Terminal`, `iTerm2`, `Ghostty`, `Warp`, `WezTerm`, `kitty`, `Rio`, `Hyper`, `Tabby`, or a custom `.app` bundle)
- **THEN** the application invokes `/usr/bin/open` directly on a background worker without shell interpolation or AppleScript, preserving spaces and special characters in directory paths

#### Scenario: Missing or uninstalled configured terminal surfaces an explicit error without silent fallback
- **WHEN** the user invokes `Open in <Terminal>` while their previously configured terminal application is no longer present on disk or fails to launch
- **THEN** the application does not silently launch a different terminal application, remains responsive, and displays a clear error message in the bottom status bar indicating the app could not be opened and directing the user to `zeropane > Terminal App…`

#### Scenario: Headless runs and automated tests never spawn external terminal processes
- **WHEN** `Open in <Terminal>` is triggered inside headless snapshot scenes or automated tests
- **THEN** the application validates the target directory and configured terminal cleanly without spawning external macOS terminal processes

### Requirement: Copy file and folder paths as plain text
Users SHALL be able to copy absolute POSIX filesystem paths (for local, remote SSH, and virtual `.zip` panes) as plain text to the macOS clipboard via `⌥⌘C`, `Edit -> Copy Path`, or context menus (`Copy Path`, `Copy N Paths`, `Copy Folder Path`), without attaching file URLs so pasted text remains raw path strings in external tools and does not trigger file-transfer paste inside zeropane.

#### Scenario: Option+Cmd+C copies a single selected entry's absolute POSIX path
- **WHEN** a file, folder, or `.app` bundle is selected in the active local, remote, or virtual `.zip` pane and the user presses `⌥⌘C` (or chooses `Edit -> Copy Path` or right-clicks and chooses `Copy Path`)
- **THEN** the entry's absolute POSIX path string (local path for local panes, remote POSIX path such as `/var/log/syslog` for remote SSH panes, or `<archive_path>/<inner_path>` such as `/Users/demo/release.zip/src/main.rs` for virtual `.zip` panes) is written as plain text to the macOS clipboard with no file-URL attachment, and the status bar confirms the path copy concisely

#### Scenario: Option+Cmd+C copies multi-selected entry paths separated by newlines in display order
- **WHEN** 2 or more entries are multi-selected in the active pane and the user presses `⌥⌘C` (or chooses `Edit -> Copy Path` or `Copy N Paths` from the batch context menu)
- **THEN** the selected entries' absolute POSIX paths are joined with `\n` in current visible display order and written as plain text to the macOS clipboard with no file-URL attachment, and the status bar reports the number of copied paths

#### Scenario: Option+Cmd+C falls back to the active pane directory when no real entry is selected
- **WHEN** the active pane's cursor is on the synthetic `..` parent row or the active directory has no real entries and the user presses `⌥⌘C` or chooses `Edit -> Copy Path`
- **THEN** the active pane's current directory absolute POSIX path (or `<archive_path>` / `<archive_path>/<inner_path>` for virtual `.zip` panes) is written as plain text to the macOS clipboard and the status bar confirms the copied folder path

#### Scenario: Empty pane background Copy Folder Path copies that pane's current directory
- **WHEN** the user right-clicks empty space in either pane and selects `Copy Folder Path`
- **THEN** that pane becomes active and its current directory's absolute POSIX path is written as plain text to the macOS clipboard even if another entry was previously selected in that pane

#### Scenario: Copy Path yields to focused inline text inputs and modal overlays
- **WHEN** an inline text input (rename, new folder, path jump, or quick filter), conflict banner, or modal popover has keyboard focus and the user presses `⌥⌘C`
- **THEN** the active text input or overlay keeps control and the pane path-copy action does not fire unexpectedly

### Requirement: Reveal items and open directories in macOS Finder
Users SHALL be able to reveal selected file(s), folder(s), or `.app` bundle(s) in macOS Finder (`⌥⌘R`, `File -> Reveal in Finder`, or row/batch context menus) and open a pane's current directory in Finder (empty pane background `Open in Finder`, or `⌥⌘R` / `File -> Reveal in Finder` when no real entry is selected) off the UI thread without AppleScript permission prompts, surfacing explicit errors on failure and never spawning external Finder processes during headless runs or automated tests.

#### Scenario: Reveal in Finder highlights a single selected entry off the UI thread
- **WHEN** a file, folder, or `.app` bundle is selected in the active pane and the user presses `⌥⌘R`, chooses `File -> Reveal in Finder`, or selects `Reveal in Finder` from the single-entry context menu
- **THEN** the application invokes `/usr/bin/open -R <path>` on a background worker thread without shell interpolation or AppleScript and displays a concise status bar confirmation

#### Scenario: Reveal in Finder highlights multiple selected entries in batch
- **WHEN** 2 or more entries are multi-selected in the active pane and the user presses `⌥⌘R`, chooses `File -> Reveal in Finder`, or selects `Reveal in Finder` from the batch context menu
- **THEN** the application invokes `/usr/bin/open -R` with all selected paths on a background worker thread and displays a concise status bar confirmation reporting the item count

#### Scenario: Empty pane Open in Finder or fallback Reveal in Finder opens the pane directory
- **WHEN** the user selects `Open in Finder` from an empty pane background context menu, or invokes `⌥⌘R` / `File -> Reveal in Finder` while the active pane cursor is on `..` or the directory is empty
- **THEN** the application invokes `/usr/bin/open <cwd>` on a background worker thread to open that pane's current directory in Finder and displays a concise confirmation notice (or reports an error safely without launching if that pane is in a load error state)

#### Scenario: Missing target path or failed Finder launch surfaces an explicit status error
- **WHEN** a target entry or directory no longer exists on disk or `/usr/bin/open` exits with a non-zero status
- **THEN** the application remains responsive without crashing and displays a clear error message in the bottom status bar

#### Scenario: Headless runs, window-closed standby, and automated tests stay safe
- **WHEN** `Reveal in Finder` or `Open in Finder` is triggered while the window is closed in Dock standby, or inside headless snapshot scenes or automated tests
- **THEN** window-closed standby ignores the menu trigger cleanly, and headless/test runs validate targets and report status without spawning external macOS Finder processes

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

### Requirement: Open items in preferred macOS editor
Users SHALL be able to open one or more selected local regular files or regular directories (or a local pane's current directory from its empty-area context menu) in their configured macOS GUI editor via `F4`, `File -> Open in <Editor>` / `Open in Editor…`, or context menus off the UI thread without AppleScript prompts, opening the on-demand `Editor App…` picker on first use when unconfigured and reporting explicit errors when launch fails.

#### Scenario: F4 opens a single selected local file or regular directory in the configured editor
- **WHEN** a macOS editor is configured, a single local regular file or regular directory is selected in the active pane (excluding `..` and macOS `.app` bundles), and the user presses `F4` or selects `Open in <Editor>` from the `File` menu or row context menu
- **THEN** the application launches the configured `.app` bundle off the UI thread via `/usr/bin/open -a <Editor.app> <path>` without shell interpolation or AppleScript and displays a concise confirmation notice in the status bar

#### Scenario: F4 opens multiple selected local files and directories in a single launch while excluding app bundles
- **WHEN** a macOS editor is configured, multiple local entries are selected in the active pane within the batch launch limit, and the user presses `F4` or selects `Open N Items in <Editor>` from the context menu
- **THEN** the application filters out any selected `.app` bundles, passes all remaining regular file and regular directory paths in display order to a single off-thread `/usr/bin/open -a <Editor.app> <paths...>` invocation, and displays a concise confirmation notice (or refuses safely with a concise status notice if zero eligible entries remain or the batch limit is exceeded)

#### Scenario: First-time F4 when unconfigured opens Editor App picker and launches upon selection
- **WHEN** no editor application is configured yet (`editor_app` is unset) and the user invokes `F4`, `File -> Open in Editor…`, or a context-menu `Open in Editor…` action on one or more eligible local targets
- **THEN** the application opens the on-demand `Editor App…` picker popover retaining those pending target path(s), and as soon as the user picks an editor (from the detected catalog or via `Choose Other…`), the application persists the preference, updates menu titles, closes the popover, and immediately launches the pending target(s) in that editor (while pressing `Escape` or clicking outside cancels cleanly without launching)

#### Scenario: Empty pane background context menu opens the pane's current local directory in the editor
- **WHEN** the user right-clicks empty space in a readable local pane and selects `Open in <Editor>` (or `Open in Editor…` when unconfigured)
- **THEN** that pane becomes active and opens its current directory in the configured editor (or opens the `Editor App…` picker with that directory pending if unconfigured), while `F4` pressed on `..` or in an empty folder does not unexpectedly open the parent or current directory

#### Scenario: App bundles, remote SSH panes, virtual .zip panes, and missing editors report clear feedback without silent fallback
- **WHEN** the user invokes `F4` on a `.app` bundle, `..`, a remote SSH pane, or a virtual `.zip` pane, OR when the configured editor `.app` bundle is missing on disk or `/usr/bin/open` fails
- **THEN** the application does not silently fall back to another application or spawn external editor processes during headless runs or automated tests, and displays an explicit non-crashing status notice (directing the user to `zeropane > Editor App…` when the configured app cannot be found)
