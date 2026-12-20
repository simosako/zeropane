# Spec Delta

## ADDED Requirements

### Requirement: Rich rendered Markdown preview with source toggle
`.md` and `.markdown` UTF-8 files (matched case-insensitively) SHALL render by default as formatted rich Markdown in Quick Look under the 256 KiB read cap, and SHALL provide a compact header toggle button allowing users to switch between `Rendered` and raw syntax-highlighted `Source` views on demand.

#### Scenario: Markdown file renders formatted rich document by default
- **WHEN** the user opens Quick Look on a valid UTF-8 `.md` or `.markdown` file
- **THEN** the preview pane renders formatted rich Markdown including headings, paragraphs, bold/italic/strikethrough emphasis, inline code, syntax-highlighted fenced code blocks, lists with read-only GFM task checkboxes, blockquotes, horizontal rules, and GFM tables (with horizontal scrolling for wide tables and code blocks)

#### Scenario: Header toggle switches between Rendered and Source modes
- **WHEN** Quick Look displays a Markdown preview in default `Rendered` mode and the user activates the compact `Source` header toggle button
- **THEN** the preview switches to the raw syntax-highlighted Markdown source view with the `Wrap` toggle visible and the header button updated to `Rendered`, and activating `Rendered` returns to the formatted view

#### Scenario: Large Markdown file is bounded with truncation notice
- **WHEN** the user previews a Markdown file larger than 256 KiB
- **THEN** the application reads at most 256 KiB cleanly on a UTF-8 boundary, renders the bounded Markdown document, and displays a clear truncation banner in both `Rendered` and `Source` modes

#### Scenario: Non-UTF-8 or binary Markdown file falls back to metadata view
- **WHEN** the user previews a `.md` or `.markdown` file containing binary NUL bytes or invalid UTF-8
- **THEN** the preview pane does not crash and falls back cleanly to the structured binary metadata view

### Requirement: Bounded local images and clickable external links in Markdown preview
Rendered Markdown previews SHALL asynchronously decode local image references at bounded resolution and count without performing network requests, and SHALL open clicked external links in the default macOS application.

#### Scenario: Local Markdown images decode asynchronously at bounded resolution
- **WHEN** a rendered Markdown document references local supported images via relative paths, absolute paths, or `file://` URLs
- **THEN** up to 16 distinct local images decode asynchronously off the UI thread at a display-bounded resolution (first frame only for animated images) and render inline within the Markdown preview once ready

#### Scenario: Remote URL images and missing local images fall back gracefully
- **WHEN** a rendered Markdown document references a remote `http://` or `https://` image URL, an image beyond the 16-image cap, or a missing/unreadable local image path
- **THEN** the application makes zero network requests and renders the image's alt text fallback cleanly without crashing or stalling

#### Scenario: Clicking an external link opens the default macOS application
- **WHEN** the user clicks an external link (`http://`, `https://`, or `mailto:`) in a rendered Markdown preview
- **THEN** the application invokes the native macOS URL opener to launch the default handler (and displays a status notice if opening fails), while ignoring unsupported or unsafe URI schemes

## MODIFIED Requirements

### Requirement: Bounded syntax-highlighted text and source code preview
UTF-8 text and source code files SHALL render in a scrollable monospace view with syntax highlighting for recognized programming languages and strict memory bounds for large files.

#### Scenario: Source code renders with syntax highlighting
- **WHEN** the user previews a recognized source code file (such as `.rs`, `.toml`, `.json`, `.ts`, `.py`, `.sh`, `.yaml`, or a `.md` file switched into `Source` mode)
- **THEN** the preview pane renders its contents in a monospace font with language-appropriate syntax highlighting and smooth vertical scrolling

#### Scenario: Plain text file renders cleanly
- **WHEN** the user previews a plain UTF-8 text file without a recognized code language
- **THEN** the preview pane renders its contents legibly in a monospace font without highlighting errors

#### Scenario: Large text files are bounded with truncation notice
- **WHEN** the user previews a text file larger than the preview read limit (256 KiB)
- **THEN** the application reads at most 256 KiB cleanly on a UTF-8 boundary and displays a clear truncation banner indicating that only the beginning of the file is shown

### Requirement: Idle and memory release discipline for Quick Look
Closing Quick Look or switching preview targets SHALL release previous preview payloads and maintain zero idle polling when settled.

#### Scenario: Closing Quick Look releases preview payload
- **WHEN** the user closes Quick Look preview mode or switches to another entry
- **THEN** any pending background preview request is cancelled and the active preview text, Markdown parse cache entries, archive listing, or image handles (including embedded Markdown images) are dropped promptly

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
- **THEN** the preview header displays a compact interactive `Wrap` toggle control beside `[Space] Close Preview` reflecting the active wrap state, and hides that control when displaying rendered Markdown, image, archive, metadata, loading, empty, or error previews

#### Scenario: Toggling wrap off switches to unwrapped horizontal scrolling
- **WHEN** the user clicks the `Wrap` header button, presses `⌥Z`, or selects `View -> Wrap Preview Lines` while previewing a text or source code file (or a Markdown file in `Source` mode)
- **THEN** wrapping toggles off immediately, lines render unwrapped on single lines without ellipsis truncation inside a vertically and horizontally scrollable preview viewport, and toggling back on restores wrapped layout and resets horizontal scroll cleanly

#### Scenario: Option+Z does not interfere with inline text editing
- **WHEN** an inline text input (Go to Folder, Rename, New Folder, or Quick Filter) currently has keyboard focus and the user presses `⌥Z`
- **THEN** the active text input retains key priority and does not hijack user text input

#### Scenario: Preview wrap preference persists across launches
- **WHEN** the user toggles preview line wrapping and restarts zeropane
- **THEN** the saved `preview_wrap` preference is restored from `~/Library/Application Support/zeropane/state.conf` (defaulting to `true` when absent or unreadable) without adding background timers or idle redraws
