# Spec Delta: file-operations

## ADDED Requirements

### Requirement: Batch copy, move, Trash, and clipboard operations
When multiple entries are selected in the active pane, `F5` (Copy), `F6` (Move), `F8` / `⌘⌫` (Move to Trash), and `⌘C` (Copy to macOS clipboard) SHALL operate on all selected non-parent entries in display order off the UI thread and report a consolidated completion or error summary.

#### Scenario: F5 and F6 copy or move all selected entries to the opposite pane
- **WHEN** multiple entries are selected in the active pane and the user presses `F5` or `F6` with no naming conflicts
- **THEN** every selected entry is copied or moved into the opposite pane's current directory off the UI thread in display order, affected panes refresh, multi-selection clears on completion, and the status bar displays a consolidated summary (such as `Copied 3 items` or `Moved 3 items`)

#### Scenario: F8 or Cmd+Backspace moves all selected entries to the macOS Trash
- **WHEN** multiple entries are selected in the active pane and the user presses `F8` or `⌘⌫`
- **THEN** all selected entries are moved to the macOS Trash off the UI thread via native macOS file management, affected panes refresh once cleanly, multi-selection clears, and the status bar confirms the batch count (and reports any per-item failures if partial errors occurred)

#### Scenario: Cmd+C copies all selected file URLs to the macOS clipboard
- **WHEN** multiple entries are selected in the active pane and the user presses `⌘C`
- **THEN** all selected entry paths are written as file URLs to the macOS clipboard so they can be pasted together in zeropane (`⌘V` / `⌥⌘V`) or Finder, and the status bar confirms the copied item count

#### Scenario: Batch operations exclude synthetic parent rows safely
- **WHEN** a batch operation is triggered and the pane contains `..`
- **THEN** the synthetic `..` row is never included in the batch transfer, clipboard copy, or Trash list

### Requirement: Batch destination conflict resolution
When a multi-item copy or move encounters a destination naming conflict, the inline conflict banner SHALL support skipping the conflicting item and optionally applying a chosen resolution to all remaining conflicts in the batch.

#### Scenario: Batch conflict banner offers Skip and Apply to All controls
- **WHEN** a multi-item transfer (`F5`, `F6`, `⌘V`, or `⌥⌘V`) encounters a destination naming conflict with additional items still queued
- **THEN** the inline conflict banner displays the remaining conflict context alongside `[Return / K] Keep Both`, `[O] Overwrite` (when allowed), `[S] Skip`, an `[A] Apply to All` toggle, and `[Esc] Cancel`

#### Scenario: Skip bypasses the conflicting entry and continues remaining items
- **WHEN** a batch conflict banner is visible and the user selects Skip (via `S` or clicking the button)
- **THEN** the conflicting item is left untouched at the destination, remaining queued items proceed automatically, and the final status summary accounts for both completed and skipped items

#### Scenario: Apply to All reuses the chosen resolution for subsequent conflicts in the batch
- **WHEN** the user enables `Apply to All` (via `A` or clicking the toggle) and chooses `Keep Both`, `Overwrite`, or `Skip`
- **THEN** subsequent destination conflicts in the same batch apply that resolution automatically (while still forbidding self-overwrite on same-directory copies) without re-prompting, and the batch completes with a consolidated status summary

#### Scenario: Cancel aborts remaining queued items cleanly
- **WHEN** a batch conflict banner is visible and the user presses `Escape` or clicks `Cancel`
- **THEN** the conflict banner closes, remaining unstarted items in the batch are discarded without mutating them, any already-completed items remain reflected in refreshed panes, and the status bar reports cancellation
