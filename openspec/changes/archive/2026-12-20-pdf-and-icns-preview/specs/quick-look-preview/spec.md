# Spec Delta

## ADDED Requirements

### Requirement: Bounded on-demand PDF document preview
`.pdf` files (matched case-insensitively) SHALL be opened off the UI thread under a 64 MiB file-size cap and rasterized one page at a time on demand at a display-bounded resolution, displaying the active page aspect-fitted with compact pagination controls and non-conflicting keyboard page navigation.

#### Scenario: Valid PDF document renders first page with page count
- **WHEN** the user opens Quick Look on a valid `.pdf` file within the 64 MiB preview size limit
- **THEN** the first page rasterizes off the UI thread at a display-bounded resolution, renders centered and aspect-fitted inside the preview pane, and displays the total page count in the preview subtitle

#### Scenario: Multi-page PDF navigates pages via buttons and arrow keys
- **WHEN** Quick Look displays a multi-page PDF and the user activates the `Next` / `Prev` pagination controls or presses `ArrowRight` / `ArrowLeft` (with no modifier keys and no inline editor or modal dialog focused)
- **THEN** Quick Look requests the adjacent page off the UI thread, updates the `Page N / M` indicator, replaces the displayed page image once ready (retaining only the active page image in memory), and clamps cleanly at the first and last pages

#### Scenario: Rapid page turns discard stale renders
- **WHEN** the user steps rapidly across multiple PDF pages before intermediate page rasterizations finish
- **THEN** superseded intermediate page rasterizations are discarded and only the latest requested page is displayed without blocking keyboard responsiveness

#### Scenario: Arrow keys do not hijack inline text input or dialogs
- **WHEN** an inline text input (Go to Folder, Rename, New Folder, or Quick Filter), bookmarks popover, or conflict prompt is active while a PDF preview is open and the user presses `ArrowLeft` or `ArrowRight`
- **THEN** the active input or overlay retains keyboard focus and PDF pagination is not triggered

#### Scenario: Oversized PDF falls back to metadata without reading full file
- **WHEN** the user previews a `.pdf` file larger than 64 MiB
- **THEN** the application detects the size limit from filesystem metadata without reading the full file into memory and displays the structured metadata view with a concise size-limit notice

#### Scenario: Password-protected, corrupt, or non-PDF file falls back to metadata
- **WHEN** the user previews a `.pdf` file that is password-locked, empty, truncated, malformed, has zero pages, or is not a valid PDF document
- **THEN** the preview pane does not crash and falls back cleanly to the structured metadata view with a concise explanation

## MODIFIED Requirements

### Requirement: Preview header and visual chrome
The preview pane SHALL display a header aligned with `design/mock.jpg` identifying the previewed item and offering an interactive close affordance.

#### Scenario: Preview header content
- **WHEN** an entry is displayed in Quick Look preview mode
- **THEN** the preview header displays an entry icon, `Quick Look: <name>`, a subtitle showing size and file kind (plus image dimensions, archive item count, or PDF page count when available), and a `[Space] Close Preview` control

### Requirement: Scaled image preview
Supported image files (PNG, JPEG, GIF, WebP, BMP, ICO, ICNS, SVG, SVGZ) SHALL decode asynchronously at a display-bounded resolution and render aspect-fitted inside the preview pane.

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
- **WHEN** the user previews a binary file or an unsupported format (such as a `.dmg`, unsupported archive format like `.tar` or `.7z`, or executable)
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
- **WHEN** the user closes Quick Look preview mode or switches to another entry
- **THEN** any pending background preview or PDF page request is cancelled and the active preview text, Markdown parse cache entries, archive listing, PDF document and page image handles, or image handles (including embedded Markdown images) are dropped promptly

#### Scenario: Settled preview uses zero idle redraws
- **WHEN** a preview has finished loading and no user input is occurring
- **THEN** the application SHALL NOT run periodic polling timers or continuous frame redraws

### Requirement: Toggleable soft line wrapping for text previews
Quick Look text and syntax-highlighted source previews SHALL enable soft line wrapping by default so long lines wrap cleanly within the preview pane width, and SHALL allow users to toggle wrapping off for unwrapped horizontal scrolling via a compact header button, `⌥Z`, or the `View` menu, persisting the preference across launches.

#### Scenario: Text and Markdown previews wrap long lines by default
- **WHEN** the user opens Quick Look on a plain text or source code file (or switches a Markdown preview into `Source` mode) with lines wider than the preview pane using default settings
- **THEN** long lines wrap cleanly at word or character boundaries (breaking mid-token when a single unbroken token exceeds pane width) inside the virtualized preview list with consistent monospace line height and zero ellipsis truncation

#### Scenario: Preview header shows Wrap toggle only for text previews
- **WHEN** Quick Look displays a text preview, source code preview, or a Markdown preview switched to `Source` mode
- **THEN** the preview header displays a compact interactive `Wrap` toggle control beside `[Space] Close Preview` reflecting the active wrap state, and hides that control when displaying rendered Markdown, image, PDF, archive, metadata, loading, empty, or error previews

#### Scenario: Toggling wrap off switches to unwrapped horizontal scrolling
- **WHEN** the user clicks the `Wrap` header button, presses `⌥Z`, or selects `View -> Wrap Preview Lines` while previewing a text or source code file (or a Markdown file in `Source` mode)
- **THEN** wrapping toggles off immediately, lines render unwrapped on single lines without ellipsis truncation inside a vertically and horizontally scrollable preview viewport, and toggling back on restores wrapped layout and resets horizontal scroll cleanly

#### Scenario: Option+Z does not interfere with inline text editing
- **WHEN** an inline text input (Go to Folder, Rename, New Folder, or Quick Filter) currently has keyboard focus and the user presses `⌥Z`
- **THEN** the active text input retains key priority and does not hijack user text input

#### Scenario: Preview wrap preference persists across launches
- **WHEN** the user toggles preview line wrapping and restarts zeropane
- **THEN** the saved `preview_wrap` preference is restored from `~/Library/Application Support/zeropane/state.conf` (defaulting to `true` when absent or unreadable) without adding background timers or idle redraws
