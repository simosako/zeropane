# Spec Delta

## MODIFIED Requirements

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
The application SHALL atomically persist user bookmarks (both local paths and `ssh://` remote locations) and lightweight session preferences (last local left/right directories, hidden-files visibility, preview line wrapping, per-pane sort settings, preferred terminal app, and window dimensions) under `~/Library/Application Support/zeropane/state.conf` with graceful fallback and zero automatic SSH reconnections at startup.

#### Scenario: Saved session, preferences, and bookmarks restore on launch
- **WHEN** the application exits cleanly after saving local and remote `ssh://` bookmarks, hidden-files preference, per-pane sort settings, preferred terminal application, left/right local directories, and a resized window, and then relaunches normally
- **THEN** the new launch opens with the saved window dimensions, restores both panes' last local directories and independent sort configurations, applies the saved hidden-files visibility and preferred terminal application, and restores both local and remote `ssh://` bookmarks in saved order without connecting to any remote bookmark at startup

#### Scenario: Remote SSH pane locations do not trigger automatic connections at startup
- **WHEN** a pane is displaying a remote SSH directory when the application saves state or quits and then relaunches
- **THEN** persisted pane directories retain the last local directory (or fall back to the default local directory) so launching zeropane never initiates blocking or unexpected SSH network connections

#### Scenario: Preferred terminal app persists across launches and defaults to macOS Terminal
- **WHEN** no `terminal_app` entry is present in `state.conf` (or the entry is empty or malformed)
- **THEN** the application defaults to macOS `Terminal.app` without scanning installed applications at startup, and once the user selects a known terminal or custom `.app` bundle, that selection persists in `state.conf` and restores on subsequent launches

#### Scenario: Missing or removed saved directories fall back safely without crashing
- **WHEN** a persisted `left_dir` or `right_dir` no longer exists on disk at startup (or the state file is missing or contains malformed local or `ssh://` bookmark lines)
- **THEN** the application ignores malformed lines without failing startup, falls back any missing pane directory to the default start directory (home directory or `/`), and still restores all valid remaining fields and bookmarks

#### Scenario: Persistence writes atomically and does not touch disk during headless scenes or idle rest
- **WHEN** bookmarks or preferences change, or when the window closes or quits in a normal interactive launch
- **THEN** state is written atomically via a temporary sibling file and rename without partial writes, normal browsing or idle rest performs zero periodic disk writes, and headless scenes/snapshots (`--scene`, `--snap`, `--tree`, `--script`) do not read or modify the user's persisted state file
