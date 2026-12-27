# Spec Delta

## MODIFIED Requirements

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

### Requirement: Right-click selection semantics and pane context menu
Right-clicking (or macOS Control-clicking) inside either pane SHALL activate that pane, apply Finder-familiar row selection, and present a target-tailored native macOS context menu—including `Open with Default App` on local `.zip` rows and local-only actions on local panes while omitting unsupported mutating or local-only actions on remote SSH and read-only `.zip` panes.

#### Scenario: Right-clicking an unselected row selects it and activates its pane
- **WHEN** the user right-clicks (or `⌃+Click`s) an entry row that is not currently part of a multi-selection in either the active or inactive pane
- **THEN** that pane becomes active, any prior multi-selection on that pane clears, selection moves to the clicked row, any unrelated inline editor cancels cleanly, and the single-entry native context menu opens including `Reveal in Finder` (`⌥⌘R`) and `Copy Path` (`⌥⌘C`) on local panes

#### Scenario: Right-clicking a local .zip file offers virtual Open, Open with Default App, Quick Look, and Extract
- **WHEN** the user right-clicks a local `.zip` regular file row
- **THEN** the single-entry context menu offers `Open` (`Return`, entering the archive as a virtual folder), `Open with Default App` (launching via macOS native `open_path`), `Quick Look` (`Space`), and `Extract` alongside standard local file actions

#### Scenario: Right-clicking a regular directory row offers Open in Terminal
- **WHEN** the user right-clicks a regular directory row in a local pane (excluding macOS `.app` bundles, regular files, the synthetic `..` parent row, and active multi-selections)
- **THEN** the single-entry context menu includes `Open in <Terminal>` (displaying the configured terminal application's name, defaulting to `Open in Terminal`) and `Calculate Size` alongside `Reveal in Finder` and `Copy Path`, while regular file rows, `..`, and multi-selection batch menus omit `Open in <Terminal>`

#### Scenario: Right-clicking a macOS application bundle offers Calculate Size
- **WHEN** the user right-clicks a macOS `.app` bundle row in a local pane
- **THEN** the single-entry context menu includes `Calculate Size` while continuing to omit `Open in <Terminal>`, and regular file rows omit `Calculate Size`

#### Scenario: Right-clicking a multi-selected row preserves the multi-selection
- **WHEN** a local pane has 2 or more entries multi-selected and the user right-clicks one of those selected rows
- **THEN** that pane becomes active without clearing the multi-selection and opens the multi-selection batch context menu covering all selected items, including `Reveal in Finder` (`⌥⌘R`), `Copy N Paths` (`⌥⌘C`), and `Calculate Sizes` whenever at least one selected entry is a directory or `.app` bundle (omitting `Calculate Sizes` when only regular files are selected)

#### Scenario: Right-clicking rows or background in a virtual .zip pane exposes only supported Phase 1 read-only actions
- **WHEN** the user right-clicks a row, multi-selection, `..`, or empty pane background inside a virtual `.zip` pane
- **THEN** the context menu exposes supported read-only actions (`Open` for virtual directories, `Quick Look`, `Copy Path` / `Copy N Paths` / `Copy Folder Path`, `Open Parent Folder` / `Exit Archive`, `Refresh`, `Show Hidden Files`, and `Sort By`) and omits mutating and local-only actions (`Rename`, `New Folder…`, `Copy`/`Move to Opposite Pane`, `Copy`/`Paste`, `Move to Trash`, `Compress`/`Extract`, `Open in <Terminal>`, `Reveal in Finder`/`Open in Finder`, and `Calculate Size`/`Calculate Folder Size`)

#### Scenario: Right-clicking rows or background in a remote SSH pane exposes only supported Phase 1 actions
- **WHEN** the user right-clicks a row, multi-selection, `..`, or empty pane background inside a remote SSH pane
- **THEN** the context menu exposes supported remote actions (`Open` for directories and symlinks, `Quick Look`, `Rename`, `Copy`/`Move to Opposite Pane`, `Copy`/`Paste`, `Copy Path` / `Copy N Paths` / `Copy Folder Path`, `Delete Permanently`, `New Folder…`, `Refresh`, `Show Hidden Files`, `Sort By`, and `Disconnect`) and omits local-only macOS actions (`Compress`/`Extract`, `Open in <Terminal>`, `Reveal in Finder`/`Open in Finder`, and `Calculate Size`/`Calculate Folder Size`)

#### Scenario: Right-clicking the synthetic parent row exposes only safe actions
- **WHEN** the user right-clicks the synthetic `..` parent row
- **THEN** that pane becomes active and opens a minimal context menu offering `Open Parent Folder` (or `Exit Archive` at a `.zip` root), `New Folder…` (writable panes only), and `Refresh`, without exposing rename, copy, move, Trash, Open in Terminal, Reveal in Finder, Copy Path, or Calculate Size actions

#### Scenario: Right-clicking empty pane background opens pane-level actions
- **WHEN** the user right-clicks empty space below the entry rows (or inside an empty directory) in either local pane
- **THEN** that pane becomes active and opens a native context menu offering `New Folder…`, `Open in <Terminal>` (reflecting the configured terminal application's name with `⌃⌘T` key equivalent, enabled when the pane's directory is readable), `Open in Finder` (enabled when the pane's directory is readable), `Copy Folder Path`, `Calculate Folder Size` (`⌃⌘S`, enabled when the pane's directory is readable), clipboard `Paste` / `Move Items Here` actions, `Refresh`, checkable `Show Hidden Files`, and a `Sort By` submenu (`Name`, `Size`, `Date Modified`, `Ascending`, `Descending`)

#### Scenario: Empty pane background disables Open in Terminal on unreadable panes
- **WHEN** a local pane is in a directory load error state and the user right-clicks its background area
- **THEN** `Open in <Terminal>` and `Calculate Folder Size` are disabled alongside `New Folder…`

#### Scenario: Empty pane background disables Open in Finder while keeping Copy Folder Path enabled on unreadable panes
- **WHEN** a local pane is in a directory load error state and the user right-clicks its background area
- **THEN** `Open in Finder` is disabled alongside `New Folder…`, `Open in <Terminal>`, and `Calculate Folder Size`, while `Copy Folder Path` remains enabled so the user can copy the directory path string

#### Scenario: Selecting Sort By or Show Hidden Files from the pane context menu updates the pane immediately
- **WHEN** the user selects a sort column or direction from the `Sort By` submenu (or `Show Hidden Files`) in the pane context menu
- **THEN** the target pane updates its sort order in memory without altering the opposite pane (or toggles dotfiles visibility across both panes) and remains at zero idle redraws once settled

#### Scenario: Inline rename preserves native text-field editing menu
- **WHEN** inline filename renaming (`F2`) is active on a row and the user right-clicks inside the rename text input
- **THEN** the row context menu does not intercept the right-click so native text-editing menu actions remain available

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
- **WHEN** an external filesystem event arrives for a pane while inline rename (`F2`), inline new folder (`⇧⌘N` / `F7`), inline path jump (`⇧⌘G` / `⌘L`), an active file operation, or a conflict banner is active
- **THEN** the automatic refresh does not disrupt or cancel the user's active input or operation, and any deferred refresh for that pane runs cleanly once the inline editor finishes or cancels

#### Scenario: Navigating panes updates watched directories cleanly and idle usage remains near zero
- **WHEN** either pane navigates to a different local directory, into or out of a virtual `.zip` archive, or to a remote SSH directory (or when the application starts in headless snapshot/scene mode, closes, or quits)
- **THEN** the watcher unregisters any departed local directory (unless still needed by the opposite pane), skips FSEvents registration for remote SSH panes without starting any polling timer, headless scenes start zero watchers, and idle windows remain at zero polling timers and zero redraws

#### Scenario: Manual refresh remains available at all times
- **WHEN** the user presses `⌘R` or `⇧⌘R` regardless of whether live watching is active or whether a pane is local, virtual `.zip`, or remote
- **THEN** manual in-place refresh continues to reload the active pane (or both panes) on demand with explicit status confirmation
