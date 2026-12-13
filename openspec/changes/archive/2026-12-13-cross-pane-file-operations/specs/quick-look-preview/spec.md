# Spec Delta

## MODIFIED Requirements

### Requirement: Cursor-following asynchronous preview updates
While Quick Look is open, changing the active pane's selection SHALL update the preview asynchronously off the UI thread with latest-wins cancellation so rapid navigation never blocks input or shows stale content.

#### Scenario: Cursor movement updates preview
- **WHEN** Quick Look is open and the user moves the selection cursor in the active pane via keyboard (`ArrowDown`, `ArrowUp`, `Home`, `End`, `PageDown`, `PageUp`) or clicks another row
- **THEN** the preview pane updates to reflect the newly selected entry without blocking keyboard responsiveness

#### Scenario: Directory navigation updates preview
- **WHEN** Quick Look is open and the user navigates into a subdirectory or up to a parent directory in the active pane
- **THEN** once the new directory loads, the preview updates to match the new selection (or shows an empty-selection placeholder if the directory is empty)

#### Scenario: Moving or trashing the previewed entry updates preview
- **WHEN** Quick Look is open and the user moves (`F6` / `⌥⌘V`) or trashes (`F8` / `⌘⌫`) the currently previewed entry in the active pane
- **THEN** once the active pane refreshes, Quick Look updates to preview the newly selected entry (or shows the empty-selection placeholder if no entries remain) rather than keeping stale content for the removed path

#### Scenario: Rapid cursor traversal discards stale previews
- **WHEN** the user moves rapidly across multiple entries before earlier preview reads complete
- **THEN** intermediate stale preview results are discarded and only the latest selected entry's preview is displayed
