# Spec Delta: directory-browsing

## ADDED Requirements

### Requirement: Automatic macOS FSEvents live directory refresh
The application SHALL watch only the two currently displayed pane directories using macOS native FSEvents (non-recursive, event-driven, with no periodic polling timers) and SHALL quietly refresh affected panes and any open Quick Look preview after brief burst coalescing while deferring disruptive refreshes during active inline editing or internal transfers.

#### Scenario: External file creation, rename, modification, or deletion refreshes affected pane automatically
- **WHEN** an external process creates, modifies, renames, or removes a direct child entry in a directory currently open in the left or right pane (or in both panes when viewing the same directory)
- **THEN** the affected pane(s) quietly refresh in place off the UI thread after brief event coalescing, preserving cursor proximity, scroll offset, active quick filter, and multi-selection without flashing a loading screen or clobbering transient status notices

#### Scenario: Deep nested subdirectory activity and pure read access do not trigger spurious refreshes
- **WHEN** external processes modify files nested deeper than direct children of a watched pane directory (such as inside a subdirectory `target/debug/...`) or only read files without changing them
- **THEN** the watched pane ignores those events and performs zero directory re-reads and zero UI redraws

#### Scenario: Open Quick Look preview updates when external edits affect the active pane
- **WHEN** Quick Look preview mode is open in the opposite pane and an external process modifies or removes the currently previewed file in the active pane's directory
- **THEN** the active pane refreshes automatically and reloads the open Quick Look preview to reflect the updated content or newly selected entry

#### Scenario: Automatic refreshes defer cleanly during inline editing and internal operations
- **WHEN** an external filesystem event arrives for a pane while inline rename (`F2`), inline new folder (`⇧⌘N` / `F7`), inline path jump (`⇧⌘G` / `⌘L`), an active file operation, or a conflict banner is active
- **THEN** the automatic refresh does not disrupt or cancel the user's active input or operation, and any deferred refresh for that pane runs cleanly once the inline editor finishes or cancels

#### Scenario: Navigating panes updates watched directories cleanly and idle usage remains near zero
- **WHEN** either pane navigates to a different directory (or when the application starts in headless snapshot/scene mode, closes, or quits)
- **THEN** the watcher unregisters the departed directory (unless still shown by the opposite pane) and watches the new directory gracefully without failing on unreadable paths, headless scenes start zero watchers, and idle windows remain at zero polling timers and zero redraws

#### Scenario: Manual refresh remains available at all times
- **WHEN** the user presses `⌘R` or `⇧⌘R` regardless of whether live watching is active
- **THEN** manual in-place refresh continues to reload the active pane (or both panes) on demand with explicit status confirmation
