# Spec Delta

## ADDED Requirements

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

## MODIFIED Requirements

### Requirement: Preview header and visual chrome
The preview pane SHALL display a header aligned with `design/mock.jpg` identifying the previewed item and offering an interactive close affordance.

#### Scenario: Preview header content
- **WHEN** an entry is displayed in Quick Look preview mode
- **THEN** the preview header displays an entry icon, `Quick Look: <name>`, a subtitle showing size and file kind (plus image dimensions or archive item count when available), and a `[Space] Close Preview` control

### Requirement: Metadata fallback preview for non-text and non-image entries
Directories, macOS `.app` bundles, parent (`..`), binary files, unreadable files, and unsupported file types SHALL display a concise metadata view rather than raw binary bytes or an error crash.

#### Scenario: Binary or unsupported file shows metadata
- **WHEN** the user previews a binary file or an unsupported format (such as a `.dmg`, unsupported archive format like `.tar` or `.7z`, executable, or PDF)
- **THEN** the preview pane displays a structured metadata view showing the entry icon, name, kind, size, modified timestamp, permissions, and abbreviated path

#### Scenario: Directory or application bundle shows metadata
- **WHEN** the user previews a directory, parent (`..`), or macOS `.app` bundle
- **THEN** the preview pane displays a structured metadata view identifying it as a directory or macOS application with its metadata and path

#### Scenario: Unreadable file shows permission notice
- **WHEN** the user previews a file that cannot be read due to filesystem permissions or missing target
- **THEN** the application remains responsive and displays a concise error explanation inside the preview pane

### Requirement: Toggleable soft line wrapping for text previews
Quick Look text and syntax-highlighted source previews SHALL enable soft line wrapping by default so long lines wrap cleanly within the preview pane width, and SHALL allow users to toggle wrapping off for unwrapped horizontal scrolling via a compact header button, `⌥Z`, or the `View` menu, persisting the preference across launches.

#### Scenario: Text and Markdown previews wrap long lines by default
- **WHEN** the user opens Quick Look on a plain text, Markdown, or source code file with lines wider than the preview pane using default settings
- **THEN** long lines wrap cleanly at word or character boundaries (breaking mid-token when a single unbroken token exceeds pane width) inside the virtualized preview list with consistent monospace line height and zero ellipsis truncation

#### Scenario: Preview header shows Wrap toggle only for text previews
- **WHEN** Quick Look displays a text or source code preview
- **THEN** the preview header displays a compact interactive `Wrap` toggle control beside `[Space] Close Preview` reflecting the active wrap state, and hides that control when displaying image, archive, metadata, loading, empty, or error previews

#### Scenario: Toggling wrap off switches to unwrapped horizontal scrolling
- **WHEN** the user clicks the `Wrap` header button, presses `⌥Z`, or selects `View -> Wrap Preview Lines` while previewing a text or source code file
- **THEN** wrapping toggles off immediately, lines render unwrapped on single lines without ellipsis truncation inside a vertically and horizontally scrollable preview viewport, and toggling back on restores wrapped layout and resets horizontal scroll cleanly

#### Scenario: Option+Z does not interfere with inline text editing
- **WHEN** an inline text input (Go to Folder, Rename, New Folder, or Quick Filter) currently has keyboard focus and the user presses `⌥Z`
- **THEN** the active text input retains key priority and does not hijack user text input

#### Scenario: Preview wrap preference persists across launches
- **WHEN** the user toggles preview line wrapping and restarts zeropane
- **THEN** the saved `preview_wrap` preference is restored from `~/Library/Application Support/zeropane/state.conf` (defaulting to `true` when absent or unreadable) without adding background timers or idle redraws
