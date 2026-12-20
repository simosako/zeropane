# quick-look-preview Specification

## Purpose

Defines opposite-pane Quick Look preview toggling, cursor-following asynchronous preview loading, syntax-highlighted text and image rendering, and metadata fallback presentation in zeropane.

## Requirements

### Requirement: Opposite-pane Quick Look toggle and restoration
Users SHALL be able to toggle a Quick Look preview of the active pane's selected entry in the opposite pane using `Space`, and dismiss it without losing the opposite pane's prior directory state.

#### Scenario: Open Quick Look from left pane into right pane
- **WHEN** the left pane is active with an entry selected and the user presses `Space`
- **THEN** the right pane switches into Quick Look preview mode displaying the left pane's selected entry while the left pane remains active for navigation

#### Scenario: Open Quick Look from right pane into left pane
- **WHEN** the right pane is active with an entry selected and the user presses `Space`
- **THEN** the left pane switches into Quick Look preview mode displaying the right pane's selected entry while the right pane remains active for navigation

#### Scenario: Close Quick Look and restore opposite pane state
- **WHEN** Quick Look preview mode is active and the user presses `Space`, presses `Escape`, or activates the `[Space] Close Preview` button
- **THEN** Quick Look closes and the opposite pane immediately restores its original directory path, entry listing, selection cursor, and scroll position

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

### Requirement: Preview header and visual chrome
The preview pane SHALL display a header aligned with `design/mock.jpg` identifying the previewed item and offering an interactive close affordance.

#### Scenario: Preview header content
- **WHEN** an entry is displayed in Quick Look preview mode
- **THEN** the preview header displays an entry icon, `Quick Look: <name>`, a subtitle showing size and file kind (plus image dimensions when available), and a `[Space] Close Preview` control

### Requirement: Bounded syntax-highlighted text and source code preview
UTF-8 text and source code files SHALL render in a scrollable monospace view with syntax highlighting for recognized programming languages and strict memory bounds for large files.

#### Scenario: Source code renders with syntax highlighting
- **WHEN** the user previews a recognized source code file (such as `.rs`, `.toml`, `.md`, `.json`, `.ts`, `.py`, `.sh`, `.yaml`)
- **THEN** the preview pane renders its contents in a monospace font with language-appropriate syntax highlighting and smooth vertical scrolling

#### Scenario: Plain text file renders cleanly
- **WHEN** the user previews a plain UTF-8 text file without a recognized code language
- **THEN** the preview pane renders its contents legibly in a monospace font without highlighting errors

#### Scenario: Large text files are bounded with truncation notice
- **WHEN** the user previews a text file larger than the preview read limit (256 KiB)
- **THEN** the application reads at most 256 KiB cleanly on a UTF-8 boundary and displays a clear truncation banner indicating that only the beginning of the file is shown

### Requirement: Scaled image preview
Supported image files (PNG, JPEG, GIF, WebP, BMP, ICO, SVG, SVGZ) SHALL decode asynchronously at a display-bounded resolution and render aspect-fitted inside the preview pane.

#### Scenario: Raster or SVG image renders aspect-fitted
- **WHEN** the user previews a valid supported image file
- **THEN** the image decodes off the UI thread at a bounded resolution, renders centered and aspect-fitted within the preview pane without distortion, and displays its dimensions in the preview header or caption

#### Scenario: Animated image stays lightweight at idle
- **WHEN** the user previews an animated image (such as an animated GIF or WebP)
- **THEN** Quick Look renders a static first-frame preview so the application does not run continuous frame animation loops while idle

#### Scenario: Corrupt or unreadable image falls back gracefully
- **WHEN** an image file cannot be decoded or read
- **THEN** the preview pane displays a non-crashing fallback metadata view with a concise decode error notice

### Requirement: Metadata fallback preview for non-text and non-image entries
Directories, macOS `.app` bundles, parent (`..`), binary files, unreadable files, and unsupported file types SHALL display a concise metadata view rather than raw binary bytes or an error crash.

#### Scenario: Binary or unsupported file shows metadata
- **WHEN** the user previews a binary file or an unsupported format (such as a `.dmg`, archive, executable, or PDF)
- **THEN** the preview pane displays a structured metadata view showing the entry icon, name, kind, size, modified timestamp, permissions, and abbreviated path

#### Scenario: Directory or application bundle shows metadata
- **WHEN** the user previews a directory, parent (`..`), or macOS `.app` bundle
- **THEN** the preview pane displays a structured metadata view identifying it as a directory or macOS application with its metadata and path

#### Scenario: Unreadable file shows permission notice
- **WHEN** the user previews a file that cannot be read due to filesystem permissions or missing target
- **THEN** the application remains responsive and displays a concise error explanation inside the preview pane

### Requirement: Idle and memory release discipline for Quick Look
Closing Quick Look or switching preview targets SHALL release previous preview payloads and maintain zero idle polling when settled.

#### Scenario: Closing Quick Look releases preview payload
- **WHEN** the user closes Quick Look preview mode
- **THEN** any pending background preview request is cancelled and the active preview text or image handle is dropped promptly

#### Scenario: Settled preview uses zero idle redraws
- **WHEN** a preview has finished loading and no user input is occurring
- **THEN** the application SHALL NOT run periodic polling timers or continuous frame redraws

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
