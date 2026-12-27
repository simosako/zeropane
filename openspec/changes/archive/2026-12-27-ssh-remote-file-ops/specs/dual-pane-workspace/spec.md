# Spec Delta

## MODIFIED Requirements

### Requirement: Bottom status bar reflects active pane and editing context
The bottom status bar SHALL reflect the currently active pane's item count and selected item metadata alongside macOS-consistent shortcut hints (switching delete hint wording to `Delete` on remote SSH panes), and SHALL switch its shortcut hints and error display contextually while inline direct path editing is active.

#### Scenario: Status updates on pane switch
- **WHEN** the user switches the active pane from left to right
- **THEN** the bottom status bar updates to the right pane's item count and selected entry size, and the right pane header displays the active focus indicator

#### Scenario: Status bar includes Quick Look shortcut hint
- **WHEN** the workspace renders the bottom status bar in normal browsing mode
- **THEN** the shortcut hints include `[Space] Quick Look` alongside `[Tab] Switch Pane` and other active navigation shortcuts

#### Scenario: Status bar includes file operation shortcut hints
- **WHEN** the workspace renders the bottom status bar in normal browsing mode
- **THEN** the shortcut hints include `[F5] Copy`, `[F6] Move`, and `[F8 / ⌘⌫] Trash` when the active pane is local (and `[F8 / ⌘⌫] Delete` when the active pane is a remote SSH pane) alongside `[Tab] Switch Pane` and `[Space] Quick Look`

#### Scenario: Status bar displays path-editing hints and validation errors during direct path input
- **WHEN** inline direct path editing is active in either pane header
- **THEN** the bottom status bar displays `[Return] Go   [Esc] Cancel` in its shortcut hints region (restoring the normal workspace shortcut hints once path editing closes), and displays any path validation error in error text color in the status summary area

#### Scenario: macOS standard shortcuts remain preserved
- **WHEN** the user invokes standard macOS window or application shortcuts (`⌘Q`, `⌘W`, `⌘M`, `⌘H`)
- **THEN** the application SHALL honor native macOS behavior rather than repurposing those shortcuts for file operations

### Requirement: Delayed compact status-bar progress indicator and Cancel control
During long-running copy, move, archive compress/extract, or recursive remote delete operations that exceed a brief reveal delay, the bottom status bar SHALL display a compact progress bar, live operation summary, and clickable `Cancel` control inline within the existing status bar height, reverting cleanly to normal status and shortcut hints with zero idle redraws once settled.

#### Scenario: Progress bar stays hidden during fast transfers
- **WHEN** a copy, move, compress, extract, or remote delete operation has just started and the reveal delay (`200 ms`) has not yet elapsed
- **THEN** the bottom status bar keeps its normal compact busy text without showing a progress bar or `Cancel` button, avoiding visual flicker for fast APFS clones, atomic renames, small `.zip` archives, and single-file remote deletes

#### Scenario: Determinate progress indicator renders after the reveal delay
- **WHEN** an active copy, move, upload, single-file remote download, `.zip` compress, or `.zip` extract operation with a known byte total runs past the reveal delay
- **THEN** the bottom status bar displays the operation summary with percentage and formatted bytes (for example `Copying "archive.iso" — 45% (912 MB / 2.0 GB)`), a compact rounded progress bar filled proportionally to completion, and a clickable `Cancel` (`Esc`) button in place of idle shortcut hints

#### Scenario: Indeterminate progress indicator renders when total bytes are unavailable
- **WHEN** an active copy, move, remote directory download, remote-to-remote directory copy, `.zip` compress, `.zip` extract, or recursive remote delete operation has no known byte total after the reveal delay
- **THEN** the bottom status bar displays live transferred bytes and/or processed item counts (such as `Copying "logs" — 14.2 MB (38 files)` or `Deleting "build" — 142 items`) alongside a static subtle progress indicator segment (without continuous GPU animation loops) and a clickable `Cancel` (`Esc`) button

#### Scenario: Clicking Cancel or pressing Escape transitions to cancelling state and settles cleanly
- **WHEN** the progress indicator is visible and the user clicks the status bar `Cancel` button or presses `Escape` (with no higher-priority conflict banner, permanent-delete banner, or modal popover open)
- **THEN** the `Cancel` button disables and the summary updates to `Cancelling…` until the worker finishes cleanup, after which the progress indicator disappears, normal workspace shortcut hints return, and settled windows produce zero idle redraws

## ADDED Requirements

### Requirement: Inline permanent-delete confirmation banner for remote panes
When permanent deletion is triggered on a remote SSH pane, the workspace SHALL present a dark inline confirmation banner above the bottom status bar with destructive accent styling, explicit `[D] Delete Permanently` and `[Esc] Cancel` actions, and modal keyboard precedence that suppresses pane navigation, conflicting popovers, and accidental `Return` confirmation.

#### Scenario: Permanent-delete confirmation banner renders clearly above the status bar
- **WHEN** the user triggers `F8`, `⌘⌫`, or `Delete Permanently` on one or more selected remote entries
- **THEN** a dark inline banner renders above the bottom status bar naming the entry (or item count) and target SSH host, warning that permanent deletion cannot be undone, and providing clickable `[D] Delete Permanently` and `[Esc] Cancel` buttons

#### Scenario: Modal keyboard precedence guards the permanent-delete confirmation banner
- **WHEN** the permanent-delete confirmation banner is open
- **THEN** `D` confirms deletion, `Escape` cancels cleanly, `Return` and pane navigation/mutation/popover shortcuts are safely ignored without dismissing or confirming deletion, and native `Edit -> Undo` / `Edit -> Redo` remain disabled until the banner closes
