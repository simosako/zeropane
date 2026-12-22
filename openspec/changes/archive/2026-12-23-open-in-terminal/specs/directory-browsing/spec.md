# Spec Delta

## MODIFIED Requirements

### Requirement: Right-click selection semantics and pane context menu
Right-clicking (or macOS Control-clicking) inside either pane SHALL activate that pane, apply Finder-familiar selection behavior on rows, and present a native macOS context menu tailored to the target (entry row, active multi-selection, synthetic `..` parent row, or empty pane background), including `Open in <Terminal>` for regular directory rows and empty pane backgrounds.

#### Scenario: Right-clicking an unselected row selects it and activates its pane
- **WHEN** the user right-clicks (or `⌃+Click`s) an entry row that is not currently part of a multi-selection in either the active or inactive pane
- **THEN** that pane becomes active, any prior multi-selection on that pane clears, selection moves to the clicked row, any unrelated inline editor cancels cleanly, and the single-entry native context menu opens

#### Scenario: Right-clicking a regular directory row offers Open in Terminal
- **WHEN** the user right-clicks a regular directory row (excluding macOS `.app` bundles, regular files, the synthetic `..` parent row, and active multi-selections)
- **THEN** the single-entry context menu includes `Open in <Terminal>` (displaying the configured terminal application's name, defaulting to `Open in Terminal`), and regular file rows, `.app` bundle rows, `..`, and multi-selection batch menus omit `Open in <Terminal>`

#### Scenario: Right-clicking a multi-selected row preserves the multi-selection
- **WHEN** a pane has 2 or more entries multi-selected and the user right-clicks one of those selected rows
- **THEN** that pane becomes active without clearing the multi-selection and opens the multi-selection batch context menu covering all selected items

#### Scenario: Right-clicking the synthetic parent row exposes only safe actions
- **WHEN** the user right-clicks the synthetic `..` parent row
- **THEN** that pane becomes active and opens a minimal context menu offering `Open Parent Folder`, `New Folder…`, and `Refresh`, without exposing rename, copy, move, Trash, or Open in Terminal actions

#### Scenario: Right-clicking empty pane background opens pane-level actions
- **WHEN** the user right-clicks empty space below the entry rows (or inside an empty directory) in either pane
- **THEN** that pane becomes active and opens a native context menu offering `New Folder…`, `Open in <Terminal>` (reflecting the configured terminal application's name with `⌃⌘T` key equivalent, enabled when the pane's directory is readable), clipboard `Paste` / `Move Items Here` actions, `Refresh`, checkable `Show Hidden Files`, and a `Sort By` submenu (`Name`, `Size`, `Date Modified`, `Ascending`, `Descending`)

#### Scenario: Empty pane background disables Open in Terminal on unreadable panes
- **WHEN** a pane is in a directory load error state and the user right-clicks its background area
- **THEN** the `Open in <Terminal>` menu item is disabled alongside `New Folder…`

#### Scenario: Selecting Sort By or Show Hidden Files from the pane context menu updates the pane immediately
- **WHEN** the user selects a sort column or direction from the `Sort By` submenu (or `Show Hidden Files`) in the pane context menu
- **THEN** the target pane updates its sort order in memory without altering the opposite pane (or toggles dotfiles visibility across both panes) and remains at zero idle redraws once settled

#### Scenario: Inline rename preserves native text-field editing menu
- **WHEN** inline filename renaming (`F2`) is active on a row and the user right-clicks inside the rename text input
- **THEN** the row context menu does not intercept the right-click so native text-editing menu actions remain available

### Requirement: Lightweight session, preference, and bookmark persistence
The application SHALL persist user bookmarks alongside lightweight session and preference state (last left and right directories, hidden-files visibility, preview line wrapping, per-pane sort column and direction, preferred terminal application, and logical window dimensions) atomically under `~/Library/Application Support/zeropane/state.conf` with zero extra runtime dependencies and graceful fallback on missing or invalid entries.

#### Scenario: Saved session, preferences, and bookmarks restore on launch
- **WHEN** the application exits cleanly after saving bookmarks, hidden-files preference, per-pane sort settings, preferred terminal application, left/right directories, and a resized window, and then relaunches normally
- **THEN** the new launch opens with the saved window dimensions, restores both panes' last directories and independent sort configurations, applies the saved hidden-files visibility and preferred terminal application, and restores the saved bookmarks list

#### Scenario: Preferred terminal app persists across launches and defaults to macOS Terminal
- **WHEN** no `terminal_app` entry is present in `state.conf` (or the entry is empty or malformed)
- **THEN** the application defaults to macOS `Terminal.app` without scanning installed applications at startup, and once the user selects a known terminal or custom `.app` bundle, that selection persists in `state.conf` and restores on subsequent launches

#### Scenario: Missing or removed saved directories fall back safely without crashing
- **WHEN** a persisted `left_dir` or `right_dir` no longer exists on disk at startup (or the state file is missing or contains malformed lines)
- **THEN** the application ignores malformed lines without failing startup, falls back any missing pane directory to the default start directory (home directory or `/`), and still restores all valid remaining fields

#### Scenario: Persistence writes atomically and does not touch disk during headless scenes or idle rest
- **WHEN** bookmarks or preferences change, or when the window closes or quits in a normal interactive launch
- **THEN** state is written atomically via a temporary sibling file and rename without partial writes, normal browsing or idle rest performs zero periodic disk writes, and headless scenes/snapshots (`--scene`, `--snap`, `--tree`, `--script`) do not read or modify the user's persisted state file

## ADDED Requirements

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
