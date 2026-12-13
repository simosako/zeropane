# Spec Delta

## ADDED Requirements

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
Users SHALL be able to open an inline top-bar path editor via `⇧⌘G` or `⌘L`, type an absolute, home-relative (`~`), or pane-relative path, and navigate the active pane directly with `Return` or cancel cleanly with `Escape`.

#### Scenario: Opening direct path input prefills and focuses the active pane path
- **WHEN** the user presses `⇧⌘G` or `⌘L` while no conflict banner is active
- **THEN** the top bar displays a focused single-line path editor prefilled with the active pane's current directory path (selected for immediate replacement) and suppresses normal pane navigation and type-ahead shortcuts while editing

#### Scenario: Submitting an existing directory navigates the active pane
- **WHEN** the user enters an existing directory path (absolute such as `/tmp`, home-relative such as `~/Projects`, or relative to the active pane's current directory) and presses `Return`
- **THEN** the path editor closes, focus returns to the pane workspace, and the active pane navigates to the resolved directory without modifying the opposite pane

#### Scenario: Submitting an existing file or app bundle selects it in its parent directory
- **WHEN** the user enters the path to an existing regular file or `.app` bundle and presses `Return`
- **THEN** the path editor closes and the active pane navigates to the entry's parent directory with that entry selected

#### Scenario: Invalid or missing path shows an error without losing input
- **WHEN** the user submits a path that does not exist or cannot be resolved
- **THEN** the path editor remains open with the user's text preserved and displays a concise error message so the user can edit or cancel

#### Scenario: Escape or pane switch cancels path editing cleanly
- **WHEN** the user presses `Escape` while editing the path (or switches active panes)
- **THEN** the path editor closes without changing either pane's directory, focus returns to the pane workspace, and idle windows remain at zero redraws
