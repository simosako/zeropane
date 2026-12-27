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
- **THEN** the preview header displays an entry icon, `Quick Look: <name>`, a subtitle showing size and file kind (plus image dimensions, archive item count, PDF page count, diff summary, or media dimensions and duration when available), and a `[Space] Close Preview` control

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
Directories, macOS `.app` bundles, parent (`..`), binary files, unreadable files, unsupported file types, and non-previewable virtual `.zip` entries (directories, `..`, symbolic links, encrypted entries, unsupported compression methods, oversized images, PDF, media, nested `.zip`, and binaries) SHALL display a concise metadata view rather than raw binary bytes or an error crash.

#### Scenario: Binary or unsupported file shows metadata
- **WHEN** the user previews a binary file or an unsupported format (such as a `.dmg`, unsupported archive format like `.tar` or `.7z`, unsupported media container like `.mkv`, `.avi`, `.webm`, `.ogg`, or `.opus`, or executable)
- **THEN** the preview pane displays a structured metadata view showing the entry icon, name, kind, size, modified timestamp, permissions, and abbreviated path

#### Scenario: Directory or application bundle shows metadata
- **WHEN** the user previews a directory, parent (`..`), or macOS `.app` bundle
- **THEN** the preview pane displays a structured metadata view identifying it as a directory or macOS application with its metadata (`Kind`, `Contents` for directories, `Size` for directories and `.app` bundles, `Modified`, `Permissions`, and abbreviated `Location`)

#### Scenario: Virtual .zip archive entry shows zero-decompression archive metadata
- **WHEN** Quick Look previews a non-previewable entry inside a virtual `.zip` pane (such as a virtual directory, synthetic `..` row, archived symbolic link, encrypted entry, unsupported compression method, PDF, video, audio, nested `.zip` file, or unsupported binary)
- **THEN** the preview pane renders a structured metadata view immediately with zero payload decompression, zero recursive directory size calculations, and zero macOS `QLThumbnailGenerator` requests—displaying the entry's kind, uncompressed size (plus packed size, compression method, and encryption status when applicable), modified timestamp, permissions when present, archive-relative location, and a concise reason notice

#### Scenario: Unreadable file shows permission notice
- **WHEN** the user previews a file that cannot be read due to filesystem permissions or missing target
- **THEN** the application remains responsive and displays a concise error explanation inside the preview pane

### Requirement: Idle and memory release discipline for Quick Look
Closing Quick Look or switching preview targets SHALL release previous preview payloads, cancel any in-flight Quick Look size calculations or thumbnail requests, and maintain zero idle polling when settled.

#### Scenario: Closing Quick Look releases preview payload
- **WHEN** the user closes Quick Look preview mode or switches to another entry
- **THEN** any pending background preview, PDF page request, Quick Look directory size calculation, or Quick Look thumbnail request is cancelled, any active media player is paused and dropped immediately (silencing audio and releasing playback sessions), and the active preview text, Markdown parse cache entries, Mermaid source, diff state files, ANSI log buffer, archive listing, PDF document and page image handles, thumbnail image handles, or image handles (including embedded Markdown images) are dropped or cleared promptly

#### Scenario: Settled preview uses zero idle redraws
- **WHEN** a preview has finished loading (including a completed directory size calculation, a completed or settled thumbnail upgrade, or a paused, poster-only, or ended media preview) and no user input or active media playback/seeking is occurring
- **THEN** the application SHALL NOT run periodic polling timers or continuous frame redraws

### Requirement: Toggleable soft line wrapping for text previews
Quick Look text and syntax-highlighted source previews SHALL enable soft line wrapping by default so long lines wrap cleanly within the preview pane width, and SHALL allow users to toggle wrapping off for unwrapped horizontal scrolling via a compact header button, `⌥Z`, or the `View` menu, persisting the preference across launches.

#### Scenario: Text and Markdown previews wrap long lines by default
- **WHEN** the user opens Quick Look on a plain text, source code, diff, ANSI log, or Markdown/Mermaid preview switched into `Source` mode with lines wider than the preview pane using default settings
- **THEN** long lines wrap cleanly at word or character boundaries (breaking mid-token when a single unbroken token exceeds pane width) inside the virtualized preview list with consistent monospace line height and zero ellipsis truncation

#### Scenario: Preview header shows Wrap toggle only for text previews
- **WHEN** Quick Look displays a text preview, source code preview, diff preview, ANSI log preview, or a Markdown/Mermaid preview switched to `Source` mode
- **THEN** the preview header displays a compact interactive `Wrap` toggle control beside `[Space] Close Preview` reflecting the active wrap state, and hides that control when displaying rendered Markdown, rendered Mermaid, image, PDF, video, audio, archive, metadata, loading, empty, or error previews

#### Scenario: Toggling wrap off switches to unwrapped horizontal scrolling
- **WHEN** the user clicks the `Wrap` header button, presses `⌥Z`, or selects `View -> Wrap Preview Lines` while previewing a text, source code, diff, ANSI log, or Markdown/Mermaid `Source` preview
- **THEN** wrapping toggles off immediately, lines render unwrapped on single lines without ellipsis truncation inside a vertically and horizontally scrollable preview viewport, and toggling back on restores wrapped layout and resets horizontal scroll cleanly

#### Scenario: Option+Z does not interfere with inline text editing
- **WHEN** an inline text input (Go to Folder, Rename, New Folder, or Quick Filter) currently has keyboard focus and the user presses `⌥Z`
- **THEN** the active text input retains key priority and does not hijack user text input

#### Scenario: Preview wrap preference persists across launches
- **WHEN** the user toggles preview line wrapping and restarts zeropane
- **THEN** the saved `preview_wrap` preference is restored from `~/Library/Application Support/zeropane/state.conf` (defaulting to `true` when absent or unreadable) without adding background timers or idle redraws

### Requirement: Bounded read-only ZIP archive contents preview
`.zip` files (matched case-insensitively) SHALL be inspected off the UI thread by reading only the archive's Central Directory without decompressing entry payloads, and SHALL render a read-only virtualized listing of archive entries, sizes, summary totals, and encryption indicators under strict memory bounds.

#### Scenario: Valid ZIP archive renders summary and virtualized entry list
- **WHEN** the user previews a valid `.zip` file containing files and directories
- **THEN** the preview pane renders a summary bar showing total item count, total uncompressed size, and space savings percentage, followed by a scrollable virtualized table with `Name`, `Size` (uncompressed), and `Packed` (compressed) columns showing sorted flat relative paths with folder/file icons

#### Scenario: Encrypted ZIP entries are indicated without prompting for passwords
- **WHEN** the user previews a `.zip` file where one or more entries have the ZIP encryption flag set
- **THEN** the preview lists those entries from the Central Directory, marks encrypted entries with an encryption indicator, and displays an encryption notice in the archive summary without attempting decryption or prompting for a password

#### Scenario: Empty ZIP archive renders empty state cleanly
- **WHEN** the user previews a valid `.zip` file that contains zero entries
- **THEN** the preview pane renders a clear empty-archive state (`0 items`) without error

#### Scenario: ZIP64 archive inspects large counts or sizes
- **WHEN** the user previews a valid ZIP64 archive (such as an archive exceeding 4 GiB, containing entries larger than 4 GiB, or containing more than 65,535 entries)
- **THEN** the preview reads the ZIP64 End of Central Directory and ZIP64 extra fields to display accurate counts and sizes without decompressing archive data

#### Scenario: Large ZIP archive is bounded with truncation notice
- **WHEN** the user previews a `.zip` archive exceeding the entry display limit (2,000 entries) or the Central Directory read cap (4 MiB)
- **THEN** the preview stops within those bounds, displays the bounded prefix of entries, and shows a truncation banner indicating that only the beginning of the archive listing is shown

#### Scenario: Corrupt, non-ZIP, or multi-disk ZIP falls back to metadata view
- **WHEN** the user previews a `.zip` file that is truncated, malformed, not a valid ZIP archive, or an unsupported multi-disk split archive
- **THEN** the preview pane does not crash and falls back to the structured metadata view with a concise error notice explaining why the archive contents could not be read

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

### Requirement: Native macOS video Quick Look preview
Supported native macOS video files (`.mp4`, `.mov`, `.m4v`, matched case-insensitively) SHALL be probed off the UI thread for container metadata and rendered aspect-fitted in Quick Look starting paused on the poster frame, with compact on-demand playback, scrubbing, mute, and non-conflicting keyboard transport controls.

#### Scenario: Valid video opens paused on poster frame with metadata
- **WHEN** the user opens Quick Look on a valid `.mp4`, `.mov`, or `.m4v` file containing a video track
- **THEN** container metadata (duration, upright display dimensions, and audio presence) is probed off the UI thread, the video renders centered and aspect-fitted starting paused on its poster frame without starting audio or continuous frame loops, and the preview subtitle displays the video dimensions and duration

#### Scenario: User plays, pauses, scrubs, and mutes a video
- **WHEN** Quick Look displays a valid video preview and the user activates the Play/Pause button (or clicks the video frame, or presses `⇧Space`), drags or steps the scrub slider, activates `-5s` / `+5s`, or toggles Mute
- **THEN** playback starts or pauses immediately, scrubbing seeks smoothly (fast keyframe seek during drag and exact seek on release) with live `MM:SS / MM:SS` time updates while playing, and Mute toggles audio output (or displays a disabled `No audio` indicator when the video has no sound track)

#### Scenario: Non-conflicting keyboard transport for video preview
- **WHEN** Quick Look displays a video preview and no inline text input, bookmarks popover, or conflict prompt is active
- **THEN** pressing `⇧Space` toggles Play/Pause, pressing unmodified `ArrowLeft` / `ArrowRight` seeks backward or forward by 5 seconds (clamped to clip bounds), and pressing unmodified `Space` or `Escape` continues to close Quick Look

#### Scenario: Keyboard transport does not hijack inline text input or overlays
- **WHEN** an inline text input (Go to Folder, Rename, New Folder, or Quick Filter), bookmarks popover, or conflict prompt is active while a video preview is open and the user presses `⇧Space`, `ArrowLeft`, or `ArrowRight`
- **THEN** the active input or overlay retains keyboard focus and media transport is not triggered

#### Scenario: Audio-only container with video extension renders audio player card
- **WHEN** the user previews a `.mp4`, `.mov`, or `.m4v` file that probes with a playable audio track and no video track
- **THEN** Quick Look renders the audio preview card and transport controls rather than an empty video canvas

#### Scenario: Corrupt, unreadable, or unsupported-codec video falls back to metadata
- **WHEN** the user previews a `.mp4`, `.mov`, or `.m4v` file that is empty, truncated, malformed, lacks playable tracks, or transitions into a playback failure state
- **THEN** the preview pane does not crash and falls back cleanly to the structured metadata view with a concise error explanation

### Requirement: Native macOS audio Quick Look preview
Supported native macOS audio files (`.mp3`, `.m4a`, `.wav`, `.aac`, `.aif`, `.aiff`, `.flac`, `.caf`, matched case-insensitively) SHALL be probed off the UI thread and rendered as a compact paused-by-default audio player card with playback, scrubbing, mute, and non-conflicting keyboard transport controls.

#### Scenario: Valid audio file opens paused with duration metadata
- **WHEN** the user opens Quick Look on a valid `.mp3`, `.m4a`, `.wav`, `.aac`, `.aif`, `.aiff`, `.flac`, or `.caf` file
- **THEN** container metadata is probed off the UI thread, Quick Look displays a clean audio preview card starting paused (producing zero unexpected audio), shows the duration in the preview subtitle, and presents compact Play/Pause, `-5s` / `+5s`, scrub slider, `MM:SS / MM:SS` time readout, and Mute controls

#### Scenario: User plays, pauses, scrubs, and mutes an audio clip
- **WHEN** Quick Look displays a valid audio preview and the user activates Play/Pause (or presses `⇧Space`), drags or steps the scrub slider, activates `-5s` / `+5s` (or presses unmodified `ArrowLeft` / `ArrowRight` when no input or overlay is focused), or toggles Mute
- **THEN** audio playback starts or pauses immediately, seeking updates playback position cleanly within clip bounds, the time readout and scrubber track playback progress while playing, and Mute toggles sound output without stopping playback

#### Scenario: Corrupt or unreadable audio file falls back to metadata
- **WHEN** the user previews a supported audio extension whose contents are empty, truncated, malformed, unreadable, or fail playback
- **THEN** the preview pane does not crash and falls back cleanly to the structured metadata view with a concise error explanation

### Requirement: Automatic on-demand recursive size calculation in directory and bundle previews
When Quick Look previews a regular directory or macOS `.app` bundle (excluding the synthetic `..` parent row), the application SHALL render the fast metadata card immediately and automatically compute the target's recursive logical size off the UI thread after Quick Look's cursor debounce, updating both the preview card and the active pane's `Size` column upon non-cancelled completion.

#### Scenario: Previewing a directory or app bundle starts recursive size calculation automatically
- **WHEN** Quick Look is open on a regular directory or macOS `.app` bundle whose size has not yet been calculated in the active pane
- **THEN** the metadata card renders immediately with `Kind`, `Contents` (for directories), `Modified`, `Permissions`, `Location`, and a `Size` row showing `Calculating…` (with throttled live running totals for slow folders), and transitions to the formatted logical size, exact byte count, and recursive file count once calculation finishes

#### Scenario: Completed Quick Look directory size populates the active pane Size column
- **WHEN** an automatic Quick Look directory or `.app` bundle size calculation finishes without being cancelled and the entry is still present in the active pane
- **THEN** the entry's `Size` column in the active pane updates immediately to the calculated size (or `~<size>` when unreadable subdirectories were skipped), and if the active pane already had a calculated size cached for that entry before opening Quick Look, Quick Look displays that cached size immediately without redundant traversal

#### Scenario: Partial directory size calculation reports skipped unreadable folders cleanly
- **WHEN** a Quick Look directory or `.app` bundle size calculation skips one or more unreadable subdirectories due to filesystem permissions
- **THEN** the metadata card displays the calculated total marked as partial (e.g., `~1.2 GB (1,234,567,890 bytes • 4,321 files)`) alongside a concise note indicating how many unreadable folders were skipped

#### Scenario: Previewing the synthetic parent row never triggers recursive parent calculation
- **WHEN** Quick Look is open on the synthetic `..` parent directory row
- **THEN** Quick Look renders the fast immediate metadata card without starting a recursive parent-directory size traversal

#### Scenario: Moving cursor or closing Quick Look cancels in-flight size calculation immediately
- **WHEN** a Quick Look directory size calculation is running and the user moves selection to another entry, switches panes, navigates directories, refreshes, or closes Quick Look (`Space` or `Escape`)
- **THEN** the in-flight Quick Look size calculation cancels cooperatively off the UI thread, any partial or stale results are discarded without modifying the pane's `Size` column, and settled windows produce zero idle redraws

### Requirement: Progressive macOS Quick Look thumbnail preview for unsupported regular files
For eligible regular files that fall back to metadata because they are unsupported by built-in native previewers, Quick Look SHALL immediately render the structured metadata card and asynchronously request a bounded content-only macOS Quick Look thumbnail off the UI thread, upgrading the preview to a hybrid thumbnail-plus-metadata layout when a content thumbnail is returned.

#### Scenario: Eligible unsupported file displays metadata immediately and upgrades to hybrid thumbnail view
- **WHEN** the user opens Quick Look on an eligible unsupported regular file (such as a `.docx`, `.pptx`, `.xlsx`, `.pages`, `.numbers`, `.key`, `.heic`, `.psd`, `.tiff`, `.rtf`, `.epub`, or a file backed by an installed third-party Quick Look extension)
- **THEN** the preview pane immediately renders the structured metadata card without blocking input or showing a loading spinner, and once macOS returns a content thumbnail off the UI thread, the preview upgrades to a hybrid view displaying the aspect-fitted thumbnail above compact file metadata (`Kind`, `Size`, `Modified`, `Location`, and an open-with-default-app hint)

#### Scenario: Generic file icons are not promoted to thumbnail previews
- **WHEN** macOS cannot produce a real content thumbnail for an eligible regular file and can only provide a generic file-type icon
- **THEN** the preview rejects generic icon representations and retains the clean structured metadata card without visual flicker or error banners

#### Scenario: Thumbnail generation error or timeout retains metadata cleanly
- **WHEN** thumbnail generation fails, returns no image, or exceeds the bounded generation timeout
- **THEN** the application cancels any pending thumbnail request cleanly, does not crash or stall, and leaves the structured metadata card displayed without an alarming error state

#### Scenario: Common unsupported document and image formats show descriptive kind labels
- **WHEN** the user previews common macOS-thumbnailable formats such as `.docx`, `.xlsx`, `.pptx`, `.pages`, `.numbers`, `.key`, `.heic`, `.heif`, `.avif`, `.tiff`, `.psd`, `.rtf`, `.epub`, or camera RAW files
- **THEN** the preview header subtitle and metadata view display a descriptive human-readable kind label for that format

### Requirement: Thumbnail eligibility exclusions and non-blocking cancellation
macOS Quick Look thumbnail generation SHALL apply only to eligible unsupported regular files, SHALL NOT override directories, `.app` bundles, or explicit native-preview error fallbacks, and SHALL cancel in-flight requests cooperatively without retaining an in-app thumbnail cache.

#### Scenario: Directories, parent row, and application bundles are excluded
- **WHEN** the user previews a regular directory, the synthetic `..` parent row, or a macOS `.app` bundle (including directory-backed package formats)
- **THEN** Quick Look renders the existing metadata view (and automatic recursive size calculation for directories and `.app` bundles) without requesting a `QLThumbnailGenerator` thumbnail

#### Scenario: Known non-thumbnailable binary and system files skip thumbnail requests
- **WHEN** the user previews a known non-thumbnailable file type (such as `.DS_Store`, `.o`, `.a`, `.dylib`, `.so`, `.wasm`, `.dmg`, `.pkg`, `.sqlite`, or unsupported archive formats like `.tar`, `.gz`, `.7z`, `.rar`)
- **THEN** Quick Look displays the structured metadata card directly without issuing an unnecessary thumbnail generation request

#### Scenario: Native preview error fallbacks preserve their failure notice
- **WHEN** a file handled by a built-in native previewer falls back to metadata due to an error or size limit (such as a corrupt image, corrupt ZIP, oversized or password-protected PDF, or unplayable media file)
- **THEN** Quick Look retains the metadata card with its specific failure explanation and does not invoke Quick Look thumbnail generation

#### Scenario: Rapid navigation discards stale thumbnails and cancels in-flight requests
- **WHEN** a thumbnail request is in flight and the user moves the selection cursor to another entry, navigates directories, refreshes, closes Quick Look, or closes the window into standby
- **THEN** the in-flight thumbnail request is cancelled immediately, any late result for a superseded path is discarded, and only the currently selected entry can update the preview pane

### Requirement: Bounded on-demand Quick Look preview for remote SSH entries
When Quick Look previews an entry in a remote SSH pane, the application SHALL fetch strictly size-capped content off the UI thread after a short cursor debounce with cooperative cancellation—rendering text, code, Markdown, Mermaid, Diff, and ANSI logs up to `256 KiB` and decoding images up to `4 MiB` in memory—while keeping oversized, binary, media, PDF, ZIP, directory, and unactivated symlink entries on zero-download metadata cards.

#### Scenario: Remote text, code, Markdown, Mermaid, Diff, and ANSI log previews fetch at most 256 KiB
- **WHEN** the user previews a remote regular file classified as source code, plain text, Markdown, Mermaid, Diff/Patch, or ANSI log
- **THEN** after the debounce window the worker reads at most `256 KiB + 1` bytes over SFTP (stopping early without downloading the remainder of larger files), renders the content with the same syntax highlighting, rich Markdown/Mermaid/Diff/Log views, `Wrap` (`⌥Z`), and `Source`/`Split` controls as local previews (displaying a truncation banner when truncated, making zero extra SFTP requests for relative Markdown images, and falling back cleanly to binary metadata on NUL bytes or invalid UTF-8)

#### Scenario: Remote images within 4 MiB decode in memory without local disk staging
- **WHEN** the user previews a remote supported image file (PNG, JPEG, GIF, WebP, BMP, ICO, ICNS, SVG, or SVGZ) whose size is at most `4 MiB`
- **THEN** after the debounce window the worker reads the image bytes over SFTP into memory without creating temporary files on local disk, decodes them at display-bounded resolution (first frame only for animated images), renders the image centered and aspect-fitted with its dimensions, and falls back gracefully to metadata with a concise notice if decoding fails

#### Scenario: Oversized remote images stay on metadata without downloading payload bytes
- **WHEN** the user previews a remote image file larger than `4 MiB`
- **THEN** the application detects the size cap before transferring image payload bytes and renders the structured metadata card with a concise notice explaining that automatic preview download was skipped due to the `4 MiB` remote image limit

#### Scenario: Rapid cursor traversal debounces and cancels superseded remote preview reads
- **WHEN** Quick Look is open in a remote SSH pane and the user moves rapidly across multiple entries (or closes Quick Look, switches panes, navigates directories, or closes the window into standby)
- **THEN** a `150 ms` debounce prevents SFTP read RPCs for intermediate skipped rows, any already-running superseded SFTP preview read cancels cooperatively, stale outcomes are discarded, and settled previews produce zero idle redraws

#### Scenario: Remote directories, media, PDF, ZIP, and unsupported files remain zero-download metadata
- **WHEN** Quick Look previews a remote directory, synthetic `..` row, unactivated remote symbolic link, video, audio, PDF, `.zip` archive, or unsupported binary file
- **THEN** the preview renders the structured metadata card immediately with zero SFTP file-content downloads, zero recursive remote directory size calculations, and zero macOS `QLThumbnailGenerator` requests

#### Scenario: Remote preview read failure surfaces concise feedback without crashing
- **WHEN** reading a remote file for Quick Look fails due to permissions, a missing file, or a dropped SSH session
- **THEN** no crash occurs, broken transport sessions are evicted cleanly, and the preview pane surfaces a concise non-blocking error or metadata fallback notice

### Requirement: Bounded on-demand Quick Look preview for virtual .zip entries
When Quick Look previews an eligible regular file inside a virtual `.zip` pane, the application SHALL decompress strictly size-capped content in memory off the UI thread after a short cursor debounce with cooperative cancellation—rendering text and rich text formats up to `256 KiB` and images up to `4 MiB` without temporary disk files—while falling back gracefully to archive metadata for ineligible, encrypted, oversized, binary, or corrupt entries.

#### Scenario: Virtual .zip text, code, Markdown, Mermaid, Diff, and ANSI log previews decompress at most 256 KiB
- **WHEN** the user previews an unencrypted `Store` or `Deflate` regular file inside a `.zip` pane classified as source code, plain text, Markdown, Mermaid, Diff/Patch, or ANSI log
- **THEN** after the debounce window the worker decompresses at most `256 KiB + 1` bytes into memory off the UI thread (stopping early without inflating the remainder of larger entries), renders the content with syntax highlighting, rich Markdown/Mermaid/Diff/ANSI views, `Wrap` (`⌥Z`), and `Source`/`Split` controls (displaying a truncation banner when truncated, making zero local disk or nested archive lookups for relative Markdown images, and falling back cleanly to archive metadata on NUL bytes or invalid UTF-8)

#### Scenario: Virtual .zip images within 4 MiB decode in memory without temporary files
- **WHEN** the user previews an unencrypted `Store` or `Deflate` supported image file (PNG, JPEG, GIF, WebP, BMP, ICO, ICNS, SVG, or SVGZ) inside a `.zip` pane whose uncompressed size is at most `4 MiB`
- **THEN** after the debounce window the worker decompresses the image bytes into memory with CRC-32 and size validation without creating temporary files on disk, decodes them at display-bounded resolution (first frame only for animated images), renders the image centered and aspect-fitted with its dimensions, and falls back gracefully to archive metadata with a concise notice if decoding or integrity verification fails

#### Scenario: Oversized virtual .zip images skip decompression and show archive metadata
- **WHEN** the user previews a supported image entry inside a `.zip` pane whose Central Directory uncompressed size exceeds `4 MiB`
- **THEN** the application detects the size cap before decompressing payload bytes and renders the structured archive metadata card immediately with a concise notice explaining that automatic preview decompression was skipped due to the `4 MiB` limit

#### Scenario: Rapid cursor traversal debounces and cancels superseded .zip preview reads
- **WHEN** Quick Look is open in a virtual `.zip` pane and the user moves rapidly across multiple entries (or closes Quick Look, switches panes, navigates directories, or closes the window into standby)
- **THEN** debouncing avoids decompressing intermediate skipped rows, any in-flight superseded decompression cancels cooperatively, stale results are discarded, and settled previews produce zero idle redraws

#### Scenario: Corrupt, modified-on-disk, encrypted, or unsupported-method .zip entries fail gracefully
- **WHEN** decompressing a `.zip` entry for Quick Look fails due to CRC-32 mismatch, truncated data, external archive modification, encryption, or an unsupported compression method
- **THEN** no crash occurs and the preview pane displays a structured archive metadata fallback (or concise error notice) explaining why content preview was unavailable
