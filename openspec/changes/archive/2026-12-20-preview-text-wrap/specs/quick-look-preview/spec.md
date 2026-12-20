## ADDED Requirements

### Requirement: Toggleable soft line wrapping for text previews
Quick Look text and syntax-highlighted source previews SHALL enable soft line wrapping by default so long lines wrap cleanly within the preview pane width, and SHALL allow users to toggle wrapping off for unwrapped horizontal scrolling via a compact header button, `⌥Z`, or the `View` menu, persisting the preference across launches.

#### Scenario: Text and Markdown previews wrap long lines by default
- **WHEN** the user opens Quick Look on a plain text, Markdown, or source code file with lines wider than the preview pane using default settings
- **THEN** long lines wrap cleanly at word or character boundaries (breaking mid-token when a single unbroken token exceeds pane width) inside the virtualized preview list with consistent monospace line height and zero ellipsis truncation

#### Scenario: Preview header shows Wrap toggle only for text previews
- **WHEN** Quick Look displays a text or source code preview
- **THEN** the preview header displays a compact interactive `Wrap` toggle control beside `[Space] Close Preview` reflecting the active wrap state, and hides that control when displaying image, metadata, loading, empty, or error previews

#### Scenario: Toggling wrap off switches to unwrapped horizontal scrolling
- **WHEN** the user clicks the `Wrap` header button, presses `⌥Z`, or selects `View -> Wrap Preview Lines` while previewing a text or source code file
- **THEN** wrapping toggles off immediately, lines render unwrapped on single lines without ellipsis truncation inside a vertically and horizontally scrollable preview viewport, and toggling back on restores wrapped layout and resets horizontal scroll cleanly

#### Scenario: Option+Z does not interfere with inline text editing
- **WHEN** an inline text input (Go to Folder, Rename, New Folder, or Quick Filter) currently has keyboard focus and the user presses `⌥Z`
- **THEN** the active text input retains key priority and does not hijack user text input

#### Scenario: Preview wrap preference persists across launches
- **WHEN** the user toggles preview line wrapping and restarts zeropane
- **THEN** the saved `preview_wrap` preference is restored from `~/Library/Application Support/zeropane/state.conf` (defaulting to `true` when absent or unreadable) without adding background timers or idle redraws
