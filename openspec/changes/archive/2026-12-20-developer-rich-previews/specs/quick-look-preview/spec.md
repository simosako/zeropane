# Spec Delta

## ADDED Requirements

### Requirement: Native Mermaid diagram preview
Mermaid diagrams SHALL render natively as vector figures both inside Markdown ```` ```mermaid ```` code blocks and for standalone `.mmd` / `.mermaid` UTF-8 files (matched case-insensitively under the 256 KiB read cap), with a compact `Source` header toggle for standalone diagram files.

#### Scenario: Standalone Mermaid file renders diagram by default
- **WHEN** the user opens Quick Look on a valid UTF-8 `.mmd` or `.mermaid` file containing a supported Mermaid diagram (such as a flowchart, sequence diagram, state diagram, class diagram, or ER diagram)
- **THEN** the preview pane renders the diagram natively as a vector figure clipped cleanly within the preview pane (scrollable horizontally and vertically when wider than the pane) and displays a compact inactive `Source` toggle button in the preview header

#### Scenario: Standalone Mermaid header toggle switches between Rendered and Source
- **WHEN** Quick Look displays a standalone Mermaid preview in `Rendered` mode and the user activates the `Source` header toggle button
- **THEN** the preview switches to raw monospace source with the `Source` button highlighted as active and the `Wrap` toggle visible, and activating `Source` again returns to the rendered diagram view with the `Source` button inactive

#### Scenario: Unsupported or invalid Mermaid syntax falls back cleanly
- **WHEN** a standalone `.mmd` / `.mermaid` file contains syntax that cannot be rendered as a diagram (or a ```` ```mermaid ```` fence inside Markdown is invalid)
- **THEN** the preview does not crash: standalone files display a concise diagram parse notice alongside the readable source text, and Markdown falls back to rendering the fence as a code block

#### Scenario: Large Mermaid file is bounded with truncation notice
- **WHEN** the user previews a `.mmd` or `.mermaid` file larger than 256 KiB
- **THEN** the application reads at most 256 KiB cleanly on a UTF-8 boundary and displays a truncation banner

### Requirement: Rich virtualized Diff and Patch preview
Valid unified `.diff` and `.patch` UTF-8 files (matched case-insensitively under the 256 KiB read cap) SHALL parse off the UI thread and render in a virtualized diff viewer with file headers, hunk separators, word-level change highlights, Unified/Split layout toggling, and line wrapping support.

#### Scenario: Valid diff or patch renders virtualized diff view with summary
- **WHEN** the user previews a valid unified `.diff` or `.patch` file containing one or more file diffs
- **THEN** the preview pane renders a virtualized diff viewer in Unified mode by default, shows the file count and `+added / -removed` line summary in the preview subtitle, and displays a compact `Split` mode toggle button (inactive in Unified mode, highlighted as active in Split mode) in the preview header

#### Scenario: Header toggle switches between Unified and Split diff layouts
- **WHEN** Quick Look displays a diff preview and the user activates the `Split` header toggle button
- **THEN** the diff layout toggles immediately between Unified and Split views (highlighting `Split` as active only while Split mode is enabled) while preserving the loaded patch data without re-reading the file

#### Scenario: Empty or non-diff patch file falls back to text preview
- **WHEN** the user previews a `.diff` or `.patch` UTF-8 file that parses to zero diff entries (such as an empty file or plain notes)
- **THEN** the preview falls back cleanly to the syntax-highlighted text preview without error

#### Scenario: Large diff file is bounded with truncation notice
- **WHEN** the user previews a `.diff` or `.patch` file larger than 256 KiB
- **THEN** the application reads at most 256 KiB cleanly on a UTF-8 boundary, parses the bounded prefix, and displays a truncation banner

### Requirement: ANSI-colored log preview
UTF-8 `.ansi` / `.ans` files and UTF-8 `.log` or plain-text files containing ANSI CSI SGR escape sequences (under the 256 KiB read cap) SHALL render in a virtualized ANSI-colored log view that preserves 16/256/24-bit colors and text styles while honoring soft line wrapping.

#### Scenario: Log file with ANSI escape codes renders colored virtualized log
- **WHEN** the user previews a UTF-8 `.ansi`, `.ans`, `.log`, or plain-text file containing ANSI CSI escape sequences (such as colored build or test output)
- **THEN** the preview pane parses the ANSI streams off the UI thread and renders the colored lines in a virtualized log view with raw escape codes hidden and soft line wrapping synced with the `Wrap` toggle

#### Scenario: Plain log file without ANSI escapes stays on lightweight plain text view
- **WHEN** the user previews a `.log` file containing no ANSI escape sequences
- **THEN** the preview renders through the standard plain-text preview path without extra ANSI log state overhead

#### Scenario: Large ANSI log file is bounded with truncation notice
- **WHEN** the user previews an ANSI-colored log file larger than 256 KiB
- **THEN** the application reads at most 256 KiB cleanly on a UTF-8 boundary, parses the bounded prefix, and displays a truncation banner

## MODIFIED Requirements

### Requirement: Preview header and visual chrome
The preview pane SHALL display a header aligned with `design/mock.jpg` identifying the previewed item and offering an interactive close affordance.

#### Scenario: Preview header content
- **WHEN** an entry is displayed in Quick Look preview mode
- **THEN** the preview header displays an entry icon, `Quick Look: <name>`, a subtitle showing size and file kind (plus image dimensions, archive item count, PDF page count, or diff summary when available), and a `[Space] Close Preview` control

### Requirement: Idle and memory release discipline for Quick Look
Closing Quick Look or switching preview targets SHALL release previous preview payloads and maintain zero idle polling when settled.

#### Scenario: Closing Quick Look releases preview payload
- **WHEN** the user closes Quick Look preview mode or switches to another entry
- **THEN** any pending background preview or PDF page request is cancelled and the active preview text, Markdown parse cache entries, Mermaid source, diff state files, ANSI log buffer, archive listing, PDF document and page image handles, or image handles (including embedded Markdown images) are dropped or cleared promptly

#### Scenario: Settled preview uses zero idle redraws
- **WHEN** a preview has finished loading and no user input is occurring
- **THEN** the application SHALL NOT run periodic polling timers or continuous frame redraws

### Requirement: Toggleable soft line wrapping for text previews
Quick Look text and syntax-highlighted source previews SHALL enable soft line wrapping by default so long lines wrap cleanly within the preview pane width, and SHALL allow users to toggle wrapping off for unwrapped horizontal scrolling via a compact header button, `⌥Z`, or the `View` menu, persisting the preference across launches.

#### Scenario: Text and Markdown previews wrap long lines by default
- **WHEN** the user opens Quick Look on a plain text, source code, diff, ANSI log, or Markdown/Mermaid preview switched into `Source` mode with lines wider than the preview pane using default settings
- **THEN** long lines wrap cleanly at word or character boundaries (breaking mid-token when a single unbroken token exceeds pane width) inside the virtualized preview list with consistent monospace line height and zero ellipsis truncation

#### Scenario: Preview header shows Wrap toggle only for text previews
- **WHEN** Quick Look displays a text preview, source code preview, diff preview, ANSI log preview, or a Markdown/Mermaid preview switched to `Source` mode
- **THEN** the preview header displays a compact interactive `Wrap` toggle control beside `[Space] Close Preview` reflecting the active wrap state, and hides that control when displaying rendered Markdown, rendered Mermaid, image, PDF, archive, metadata, loading, empty, or error previews

#### Scenario: Toggling wrap off switches to unwrapped horizontal scrolling
- **WHEN** the user clicks the `Wrap` header button, presses `⌥Z`, or selects `View -> Wrap Preview Lines` while previewing a text, source code, diff, ANSI log, or Markdown/Mermaid `Source` preview
- **THEN** wrapping toggles off immediately, lines render unwrapped on single lines without ellipsis truncation inside a vertically and horizontally scrollable preview viewport, and toggling back on restores wrapped layout and resets horizontal scroll cleanly

#### Scenario: Option+Z does not interfere with inline text editing
- **WHEN** an inline text input (Go to Folder, Rename, New Folder, or Quick Filter) currently has keyboard focus and the user presses `⌥Z`
- **THEN** the active text input retains key priority and does not hijack user text input

#### Scenario: Preview wrap preference persists across launches
- **WHEN** the user toggles preview line wrapping and restarts zeropane
- **THEN** the saved `preview_wrap` preference is restored from `~/Library/Application Support/zeropane/state.conf` (defaulting to `true` when absent or unreadable) without adding background timers or idle redraws

### Requirement: Rich rendered Markdown preview with source toggle
`.md` and `.markdown` UTF-8 files (matched case-insensitively) SHALL render by default as formatted rich Markdown in Quick Look under the 256 KiB read cap, and SHALL provide a compact header toggle button allowing users to switch between `Rendered` and raw syntax-highlighted `Source` views on demand.

#### Scenario: Markdown file renders formatted rich document by default
- **WHEN** the user opens Quick Look on a valid UTF-8 `.md` or `.markdown` file
- **THEN** the preview pane renders formatted rich Markdown including headings, paragraphs, bold/italic/strikethrough emphasis, inline code, syntax-highlighted fenced code blocks, native Mermaid diagrams for ```` ```mermaid ```` fences, lists with read-only GFM task checkboxes, blockquotes, horizontal rules, and GFM tables (with horizontal scrolling for wide tables and code blocks)

#### Scenario: Header toggle switches between Rendered and Source modes
- **WHEN** Quick Look displays a Markdown preview in default `Rendered` mode and the user activates the compact `Source` header toggle button
- **THEN** the preview switches to the raw syntax-highlighted Markdown source view with the `Source` button highlighted as active and the `Wrap` toggle visible, and activating `Source` again returns to the formatted view with `Source` inactive

#### Scenario: Large Markdown file is bounded with truncation notice
- **WHEN** the user previews a Markdown file larger than 256 KiB
- **THEN** the application reads at most 256 KiB cleanly on a UTF-8 boundary, renders the bounded Markdown document, and displays a clear truncation banner in both `Rendered` and `Source` modes

#### Scenario: Non-UTF-8 or binary Markdown file falls back to metadata view
- **WHEN** the user previews a `.md` or `.markdown` file containing binary NUL bytes or invalid UTF-8
- **THEN** the preview pane does not crash and falls back cleanly to the structured binary metadata view
