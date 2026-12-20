# Spec Delta: quick-look-preview

## ADDED Requirements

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

## MODIFIED Requirements

### Requirement: Preview header and visual chrome
The preview pane SHALL display a header aligned with `design/mock.jpg` identifying the previewed item and offering an interactive close affordance.

#### Scenario: Preview header content
- **WHEN** an entry is displayed in Quick Look preview mode
- **THEN** the preview header displays an entry icon, `Quick Look: <name>`, a subtitle showing size and file kind (plus image dimensions, archive item count, PDF page count, diff summary, or media dimensions and duration when available), and a `[Space] Close Preview` control

### Requirement: Metadata fallback preview for non-text and non-image entries
Directories, macOS `.app` bundles, parent (`..`), binary files, unreadable files, and unsupported file types SHALL display a concise metadata view rather than raw binary bytes or an error crash.

#### Scenario: Binary or unsupported file shows metadata
- **WHEN** the user previews a binary file or an unsupported format (such as a `.dmg`, unsupported archive format like `.tar` or `.7z`, unsupported media container like `.mkv`, `.avi`, `.webm`, `.ogg`, or `.opus`, or executable)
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
- **THEN** any pending background preview or PDF page request is cancelled, any active media player is paused and dropped immediately (silencing audio and releasing playback sessions), and the active preview text, Markdown parse cache entries, Mermaid source, diff state files, ANSI log buffer, archive listing, PDF document and page image handles, or image handles (including embedded Markdown images) are dropped or cleared promptly

#### Scenario: Settled preview uses zero idle redraws
- **WHEN** a preview has finished loading (including a paused, poster-only, or ended media preview) and no user input or active media playback/seeking is occurring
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
