## ADDED Requirements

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

## MODIFIED Requirements

### Requirement: Metadata fallback preview for non-text and non-image entries
Directories, macOS `.app` bundles, parent (`..`), binary files, unreadable files, and unsupported file types SHALL display a concise metadata view rather than raw binary bytes or an error crash.

#### Scenario: Binary or unsupported file shows metadata
- **WHEN** the user previews a binary file or an unsupported format (such as a `.dmg`, unsupported archive format like `.tar` or `.7z`, unsupported media container like `.mkv`, `.avi`, `.webm`, `.ogg`, or `.opus`, or executable)
- **THEN** the preview pane displays a structured metadata view showing the entry icon, name, kind, size, modified timestamp, permissions, and abbreviated path

#### Scenario: Directory or application bundle shows metadata
- **WHEN** the user previews a directory, parent (`..`), or macOS `.app` bundle
- **THEN** the preview pane displays a structured metadata view identifying it as a directory or macOS application with its metadata (`Kind`, `Contents` for directories, `Size` for directories and `.app` bundles, `Modified`, `Permissions`, and abbreviated `Location`)

#### Scenario: Unreadable file shows permission notice
- **WHEN** the user previews a file that cannot be read due to filesystem permissions or missing target
- **THEN** the application remains responsive and displays a concise error explanation inside the preview pane

### Requirement: Idle and memory release discipline for Quick Look
Closing Quick Look or switching preview targets SHALL release previous preview payloads, cancel any in-flight Quick Look size calculations, and maintain zero idle polling when settled.

#### Scenario: Closing Quick Look releases preview payload
- **WHEN** the user closes Quick Look preview mode or switches to another entry
- **THEN** any pending background preview, PDF page request, or Quick Look directory size calculation is cancelled, any active media player is paused and dropped immediately (silencing audio and releasing playback sessions), and the active preview text, Markdown parse cache entries, Mermaid source, diff state files, ANSI log buffer, archive listing, PDF document and page image handles, or image handles (including embedded Markdown images) are dropped or cleared promptly

#### Scenario: Settled preview uses zero idle redraws
- **WHEN** a preview has finished loading (including a completed directory size calculation or a paused, poster-only, or ended media preview) and no user input or active media playback/seeking is occurring
- **THEN** the application SHALL NOT run periodic polling timers or continuous frame redraws
