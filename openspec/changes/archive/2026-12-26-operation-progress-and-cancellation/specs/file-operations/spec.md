## ADDED Requirements

### Requirement: Throttled byte and item progress reporting during copy and move transfers
During single-item and batch copy or move transfers (via `F5`, `F6`, `⌘V`, `⌥⌘V`, in-app drag-and-drop, or external drop-in), the application SHALL track transferred bytes and item counts off the UI thread and publish throttled progress updates without sacrificing APFS Copy-on-Write fast cloning or blocking the UI thread.

#### Scenario: Large regular file transfer reports determinate byte progress
- **WHEN** a regular file copy or cross-volume move falls back to byte copying and takes longer than the progress reveal delay
- **THEN** the worker copies the file in bounded chunks off the UI thread, reports monotonically increasing bytes transferred against the file's exact byte total, and throttles UI state updates so the UI thread is not flooded

#### Scenario: Directory transfer uses bounded pre-scan and falls back gracefully to indeterminate totals
- **WHEN** a directory or `.app` bundle copy or cross-volume move runs off the UI thread
- **THEN** the worker performs a bounded, cancellable pre-scan to determine total bytes when the tree fits within entry and time limits (enabling percentage progress), and immediately begins transferring with indeterminate byte and file counts when a massive tree exceeds pre-scan bounds

#### Scenario: Same-volume APFS fast-clone directory copies still report item and byte progress
- **WHEN** a large directory tree is copied on the same macOS APFS volume
- **THEN** regular files continue to use Copy-on-Write cloning without falling back to byte copying, while each cloned file updates transferred byte and file counts so multi-thousand-file copies report progress and remain cancellable between entries

#### Scenario: Fast transfers complete without emitting progress indicator flicker
- **WHEN** a same-volume APFS clone, atomic rename, or small transfer finishes before the progress reveal delay elapses
- **THEN** the transfer completes cleanly with its normal completion notice and without displaying the progress bar or scheduling repeating background timers

### Requirement: Cooperative mid-transfer cancellation with safe partial-artifact cleanup
Users SHALL be able to cancel an in-flight copy or move transfer at any time via `Escape` (when no conflict banner or modal popover is active) or the status bar `Cancel` control, stopping work promptly and cleaning up incomplete destination artifacts without damaging source files or pre-existing overwrite targets.

#### Scenario: Cancelling a fresh copy removes incomplete destination artifacts and preserves the source
- **WHEN** the user cancels an active fresh copy (single file or recursive directory) mid-transfer
- **THEN** the worker stops promptly at the next chunk or directory-entry boundary, deletes the incomplete destination file or partial directory tree, leaves the source untouched, refreshes affected panes, and displays a concise cancellation notice in the status bar

#### Scenario: Cancelling a cross-volume move never deletes the source
- **WHEN** the user cancels an active cross-volume move during its copy phase (or before source removal begins)
- **THEN** the worker stops promptly, deletes the incomplete destination artifact, leaves the original source file or directory completely intact, and reports cancellation without pushing a broken entry onto the undo stack

#### Scenario: Cancelling a staged overwrite preserves the pre-existing destination
- **WHEN** the user resolves a conflict with Overwrite and cancels the copy or cross-volume move while staging is still in progress
- **THEN** the worker deletes temporary staging artifacts, leaves the pre-existing destination entry intact at its original path, leaves the source untouched, and reports cancellation cleanly

#### Scenario: Cancelling a multi-item batch stops remaining items and preserves completed undo history
- **WHEN** a multi-item batch copy or move is cancelled while transferring item `k` of `N` after one or more earlier items already completed
- **THEN** item `k`'s incomplete destination artifact is removed, remaining unstarted items `k+1..=N` are discarded without starting, affected panes refresh to reflect the already-completed items, any already-completed non-overwritten moves are recorded on the undo stack as a single entry, and the status bar summarizes how many items finished before cancellation

#### Scenario: Repeated cancel inputs while stopping are handled idempotently
- **WHEN** cancellation has already been requested for the active transfer and the user presses `Escape` again or clicks `Cancel` while the worker is cleaning up
- **THEN** the request remains idempotent, the status bar indicates `Cancelling…`, and no duplicate mutations or panics occur
