# Spec Delta: directory-browsing

## ADDED Requirements

### Requirement: Quick Access locations and user folder bookmarks
Users SHALL be able to jump the active pane to standard macOS Quick Access locations (`Home`, `Desktop`, `Documents`, `Downloads`, `Applications`, `/Volumes`) via Finder-standard shortcuts (`⇧⌘H`, `⇧⌘D`, `⇧⌘O`, `⌥⌘L`, `⇧⌘A`) or the Bookmarks popover (`⌘B`), and toggle user bookmarks for the active pane's current directory via `⌘D`.

#### Scenario: Finder-standard shortcuts jump the active pane directly
- **WHEN** the user presses `⇧⌘H` (Home), `⇧⌘D` (Desktop), `⇧⌘O` (Documents), `⌥⌘L` (Downloads), or `⇧⌘A` (Applications) while no text input or conflict banner is active
- **THEN** the active pane navigates directly to that macOS location (recording normal directory history on the active pane and leaving the opposite pane unchanged), or surfaces a concise status notice if that folder is unavailable

#### Scenario: Cmd+D toggles a bookmark for the active pane's current directory
- **WHEN** the user presses `⌘D` while the active pane is displaying a directory not yet bookmarked (and presses `⌘D` again while in that same directory)
- **THEN** the first press adds that directory to the user bookmarks list (preventing duplicates) and shows a concise confirmation notice, and the second press removes that bookmark and shows a concise confirmation notice

#### Scenario: Keyboard navigation inside the Bookmarks popover jumps or removes cleanly
- **WHEN** the Bookmarks popover is open (`⌘B`)
- **THEN** `ArrowDown`/`ArrowUp` moves the highlighted item across Quick Access and user Bookmarks, `Return` navigates the active pane to the highlighted location and closes the popover, pressing `1`–`9` jumps immediately to the corresponding 1st–9th listed entry and closes the popover, pressing `Backspace`/`Delete` on a highlighted user bookmark removes that bookmark without modifying Quick Access entries, and `Escape` closes the popover without navigating

### Requirement: Lightweight session, preference, and bookmark persistence
The application SHALL persist user bookmarks alongside lightweight session and preference state (last left and right directories, hidden-files visibility, per-pane sort column and direction, and logical window dimensions) atomically under `~/Library/Application Support/zeropane/state.conf` with zero extra runtime dependencies and graceful fallback on missing or invalid entries.

#### Scenario: Saved session, preferences, and bookmarks restore on launch
- **WHEN** the application exits cleanly after saving bookmarks, hidden-files preference, per-pane sort settings, left/right directories, and a resized window, and then relaunches normally
- **THEN** the new launch opens with the saved window dimensions, restores both panes' last directories and independent sort configurations, applies the saved hidden-files visibility, and restores the saved bookmarks list

#### Scenario: Missing or removed saved directories fall back safely without crashing
- **WHEN** a persisted `left_dir` or `right_dir` no longer exists on disk at startup (or the state file is missing or contains malformed lines)
- **THEN** the application ignores malformed lines without failing startup, falls back any missing pane directory to the default start directory (home directory or `/`), and still restores all valid remaining fields

#### Scenario: Persistence writes atomically and does not touch disk during headless scenes or idle rest
- **WHEN** bookmarks or preferences change, or when the window closes or quits in a normal interactive launch
- **THEN** state is written atomically via a temporary sibling file and rename without partial writes, normal browsing or idle rest performs zero periodic disk writes, and headless scenes/snapshots (`--scene`, `--snap`, `--tree`, `--script`) do not read or modify the user's persisted state file
