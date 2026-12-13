# Spec Delta: dual-pane-workspace

## ADDED Requirements

### Requirement: Pane header history controls and inline quick-filter chrome
Each pane header SHALL provide compact back (`‹`) and forward (`›`) history buttons reflecting that pane's navigation stack state, and each pane SHALL render an inline quick-filter bar with live match counts only when filtering is open or active so default dual-pane chrome remains minimal.

#### Scenario: Pane header displays per-pane back and forward buttons
- **WHEN** the workspace renders the left and right panes
- **THEN** each pane header displays compact Back (`‹`) and Forward (`›`) controls that appear dimmed when that pane's corresponding history stack is empty and become interactive when history is available, activating that pane and navigating its history on click

#### Scenario: Inline quick-filter bar appears only on demand with live match count and clear button
- **WHEN** quick filter is opened (`⌘F`) or has a non-empty filter query on a pane
- **THEN** a compact dark filter bar appears beneath that pane's column headers showing the filter text input, a live match counter (e.g. `4 of 10` or `0 matches`), and a clickable clear (`×`) button, while hiding completely when no filter is open or active

#### Scenario: Switching panes preserves non-empty filters while closing empty filter bars
- **WHEN** the user switches active panes (`Tab` or clicking the opposite pane) while the filter bar is open with a non-empty query (or with an empty query)
- **THEN** a non-empty filter remains applied and visibly indicated on its pane with input focus blurred so cross-pane workflows work smoothly, whereas an empty filter bar closes cleanly

#### Scenario: macOS menu bar exposes Go history and View filter actions cleanly
- **WHEN** the application builds its macOS menu bar alongside standard menus and existing File/View actions
- **THEN** the `Go` menu exposes `Back` (`⌘[`) and `Forward` (`⌘]`) and the `View` menu exposes `Filter…` (`⌘F`) with proper key equivalents and without duplicating standard macOS menu items
