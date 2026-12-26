# Spec Delta

## MODIFIED Requirements

### Requirement: Right-click selection semantics and pane context menu
Right-clicking (or macOS Control-clicking) inside either pane SHALL activate that pane, apply Finder-familiar selection behavior on rows, and present a native macOS context menu tailored to the target (entry row, active multi-selection, synthetic `..` parent row, or empty pane background), including external app actions (`Open in <Terminal>`, `Reveal in Finder` / `Open in Finder`, and `Copy Path` / `Copy N Paths` / `Copy Folder Path`).

#### Scenario: Right-clicking an unselected row selects it and activates its pane
- **WHEN** the user right-clicks (or `⌃+Click`s) an entry row that is not currently part of a multi-selection in either the active or inactive pane
- **THEN** that pane becomes active, any prior multi-selection on that pane clears, selection moves to the clicked row, any unrelated inline editor cancels cleanly, and the single-entry native context menu opens including `Reveal in Finder` (`⌥⌘R`) and `Copy Path` (`⌥⌘C`)

#### Scenario: Right-clicking a regular directory row offers Open in Terminal
- **WHEN** the user right-clicks a regular directory row (excluding macOS `.app` bundles, regular files, the synthetic `..` parent row, and active multi-selections)
- **THEN** the single-entry context menu includes `Open in <Terminal>` (displaying the configured terminal application's name, defaulting to `Open in Terminal`) alongside `Reveal in Finder` and `Copy Path`, while regular file rows, `.app` bundle rows, `..`, and multi-selection batch menus omit `Open in <Terminal>`

#### Scenario: Right-clicking a multi-selected row preserves the multi-selection
- **WHEN** a pane has 2 or more entries multi-selected and the user right-clicks one of those selected rows
- **THEN** that pane becomes active without clearing the multi-selection and opens the multi-selection batch context menu covering all selected items, including `Reveal in Finder` (`⌥⌘R`) and `Copy N Paths` (`⌥⌘C`)

#### Scenario: Right-clicking the synthetic parent row exposes only safe actions
- **WHEN** the user right-clicks the synthetic `..` parent row
- **THEN** that pane becomes active and opens a minimal context menu offering `Open Parent Folder`, `New Folder…`, and `Refresh`, without exposing rename, copy, move, Trash, Open in Terminal, Reveal in Finder, or Copy Path actions

#### Scenario: Right-clicking empty pane background opens pane-level actions
- **WHEN** the user right-clicks empty space below the entry rows (or inside an empty directory) in either pane
- **THEN** that pane becomes active and opens a native context menu offering `New Folder…`, `Open in <Terminal>` (reflecting the configured terminal application's name with `⌃⌘T` key equivalent, enabled when the pane's directory is readable), `Open in Finder` (enabled when the pane's directory is readable), `Copy Folder Path`, clipboard `Paste` / `Move Items Here` actions, `Refresh`, checkable `Show Hidden Files`, and a `Sort By` submenu (`Name`, `Size`, `Date Modified`, `Ascending`, `Descending`)

#### Scenario: Empty pane background disables Open in Terminal on unreadable panes
- **WHEN** a pane is in a directory load error state and the user right-clicks its background area
- **THEN** the `Open in <Terminal>` menu item is disabled alongside `New Folder…`

#### Scenario: Empty pane background disables Open in Finder while keeping Copy Folder Path enabled on unreadable panes
- **WHEN** a pane is in a directory load error state and the user right-clicks its background area
- **THEN** `Open in Finder` is disabled alongside `New Folder…` and `Open in <Terminal>`, while `Copy Folder Path` remains enabled so the user can copy the directory path string

#### Scenario: Selecting Sort By or Show Hidden Files from the pane context menu updates the pane immediately
- **WHEN** the user selects a sort column or direction from the `Sort By` submenu (or `Show Hidden Files`) in the pane context menu
- **THEN** the target pane updates its sort order in memory without altering the opposite pane (or toggles dotfiles visibility across both panes) and remains at zero idle redraws once settled

#### Scenario: Inline rename preserves native text-field editing menu
- **WHEN** inline filename renaming (`F2`) is active on a row and the user right-clicks inside the rename text input
- **THEN** the row context menu does not intercept the right-click so native text-editing menu actions remain available

## ADDED Requirements

### Requirement: Copy file and folder paths as plain text
Users SHALL be able to copy absolute POSIX filesystem paths as plain text to the macOS clipboard via `⌥⌘C`, `Edit -> Copy Path`, or context menus (`Copy Path`, `Copy N Paths`, `Copy Folder Path`), without attaching file URLs so pasted text remains raw path strings in external tools and does not trigger file-transfer paste inside zeropane.

#### Scenario: Option+Cmd+C copies a single selected entry's absolute POSIX path
- **WHEN** a file, folder, or `.app` bundle is selected in the active pane and the user presses `⌥⌘C` (or chooses `Edit -> Copy Path` or right-clicks and chooses `Copy Path`)
- **THEN** the entry's absolute POSIX path string is written as plain text to the macOS clipboard with no file-URL attachment, and the status bar confirms the path copy concisely

#### Scenario: Option+Cmd+C copies multi-selected entry paths separated by newlines in display order
- **WHEN** 2 or more entries are multi-selected in the active pane and the user presses `⌥⌘C` (or chooses `Edit -> Copy Path` or `Copy N Paths` from the batch context menu)
- **THEN** the selected entries' absolute POSIX paths are joined with `\n` in current visible display order and written as plain text to the macOS clipboard with no file-URL attachment, and the status bar reports the number of copied paths

#### Scenario: Option+Cmd+C falls back to the active pane directory when no real entry is selected
- **WHEN** the active pane's cursor is on the synthetic `..` parent row or the active directory has no real entries and the user presses `⌥⌘C` or chooses `Edit -> Copy Path`
- **THEN** the active pane's current directory absolute POSIX path is written as plain text to the macOS clipboard and the status bar confirms the copied folder path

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
