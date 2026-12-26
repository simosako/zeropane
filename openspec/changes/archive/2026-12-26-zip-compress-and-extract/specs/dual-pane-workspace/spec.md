## ADDED Requirements

### Requirement: macOS File menu archive actions
The application SHALL expose `Compress` and `Extract` in the native macOS `File` menu without assigning conflicting global keyboard shortcuts or duplicating standard macOS `File` menu items.

#### Scenario: File menu exposes Compress and Extract cleanly
- **WHEN** the application builds its native macOS menu bar alongside standard menus and existing `File` menu items
- **THEN** the `File` menu includes `Compress` and `Extract` separated cleanly from external-app launch actions, with no conflicting system shortcut bindings and without duplicating standard macOS `File` menu items

## MODIFIED Requirements

### Requirement: Delayed compact status-bar progress indicator and Cancel control
During long-running copy, move, or archive compress/extract operations that exceed a brief reveal delay, the bottom status bar SHALL display a compact progress bar, live operation summary, and clickable `Cancel` control inline within the existing status bar height, reverting cleanly to normal status and shortcut hints with zero idle redraws once settled.

#### Scenario: Progress bar stays hidden during fast transfers
- **WHEN** a copy, move, compress, or extract operation has just started and the reveal delay (`200 ms`) has not yet elapsed
- **THEN** the bottom status bar keeps its normal compact busy text without showing a progress bar or `Cancel` button, avoiding visual flicker for fast APFS clones, atomic renames, and small `.zip` archives

#### Scenario: Determinate progress indicator renders after the reveal delay
- **WHEN** an active copy, move, `.zip` compress, or `.zip` extract operation with a known byte total runs past the reveal delay
- **THEN** the bottom status bar displays the operation summary with percentage and formatted bytes (for example `Copying "archive.iso" — 45% (912 MB / 2.0 GB)`, `Compressing "src" — 45% (120 MB / 266 MB)`, or `Extracting "release.zip" — 68% (180 MB / 266 MB)`), a compact rounded progress bar filled proportionally to completion, and a clickable `Cancel` (`Esc`) button in place of idle shortcut hints

#### Scenario: Indeterminate progress indicator renders when total bytes are unavailable
- **WHEN** an active copy, move, `.zip` compress, or `.zip` extract operation exceeds pre-scan bounds or has no known byte total after the reveal delay
- **THEN** the bottom status bar displays live transferred or processed bytes and item/file progress (such as `Compressing "rune" — 148.0 MB (4312 files)`) alongside a static subtle progress indicator segment (without continuous GPU animation loops) and a clickable `Cancel` (`Esc`) button

#### Scenario: Clicking Cancel or pressing Escape transitions to cancelling state and settles cleanly
- **WHEN** the progress indicator is visible and the user clicks the status bar `Cancel` button or presses `Escape` (with no higher-priority conflict banner or modal popover open)
- **THEN** the `Cancel` button disables and the summary updates to `Cancelling…` until the worker finishes cleanup, after which the progress indicator disappears, normal workspace shortcut hints return, and settled windows produce zero idle redraws
