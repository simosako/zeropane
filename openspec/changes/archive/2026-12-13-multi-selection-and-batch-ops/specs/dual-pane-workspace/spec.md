# Spec Delta: dual-pane-workspace

## ADDED Requirements

### Requirement: Multi-selection row highlights and status bar summary
When multiple items are selected in a pane, the workspace SHALL render distinct selection highlights for every selected row in virtualized listings and SHALL display the selected item count and combined file size in the bottom status bar.

#### Scenario: Virtualized pane highlights all selected rows distinctly
- **WHEN** a pane has multiple entries selected via keyboard range selection, `⌘+Click`, `⇧+Click`, or `⌘A`
- **THEN** every selected row renders with a visible selection highlight (distinguishing the active pane from the inactive pane and keeping the focused cursor row clear) and reports accessibility checked state

#### Scenario: Status bar shows multi-selection count and combined file size
- **WHEN** the active pane has 2 or more entries selected and no transient status notice is shown
- **THEN** the bottom status bar displays the pane item count alongside the selected count and combined size of selected files (e.g., `10 items • 3 selected (12.4 MB)`, or `10 items • 3 selected` when no regular files are selected)
