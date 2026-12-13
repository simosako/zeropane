# Spec Delta: directory-browsing

## ADDED Requirements

### Requirement: Per-pane directory navigation history
Each pane SHALL independently maintain bounded back and forward directory navigation stacks (capped at 64 entries per stack), allowing users to revisit recent directories via `⌘[` (Back) and `⌘]` (Forward) or pane header history controls while restoring cursor proximity.

#### Scenario: Navigating directories records independent per-pane back history
- **WHEN** the user navigates from directory A to directory B and then to directory C in the left pane while the right pane stays in directory X
- **THEN** the left pane can navigate back to B and then to A via `⌘[` without affecting the right pane's directory or history

#### Scenario: Going Back and Forward restores cursor proximity
- **WHEN** the user selects `README.md` in directory A, navigates to directory B, and then triggers Back (`⌘[` or the pane back button) and later Forward (`⌘]` or the pane forward button)
- **THEN** returning to A reselects `README.md` when still present and going forward returns to B with its prior selected entry restored when present

#### Scenario: New non-history navigation clears forward history
- **WHEN** the user navigates back from C to B (leaving C on the forward stack) and then opens a different directory D
- **THEN** the forward history stack clears cleanly while B is pushed onto the back stack

#### Scenario: Duplicate or startup navigation does not pollute history
- **WHEN** a pane performs its initial startup load or navigates to the directory it is already displaying
- **THEN** no duplicate history entry is pushed onto its back stack

#### Scenario: Back and Forward at stack bounds are safe no-ops
- **WHEN** the user presses `⌘[` with an empty back stack or `⌘]` with an empty forward stack
- **THEN** no directory load is triggered, current selection remains unchanged, and idle windows stay at zero redraws

#### Scenario: History remains responsive if a previously visited folder was removed
- **WHEN** the user navigates back to a directory that was deleted externally
- **THEN** the pane surfaces its normal non-crashing error state and still allows going Forward, Back, or to a readable parent directory

### Requirement: Inline in-memory quick filter
Users SHALL be able to filter the active pane's current directory in memory via `⌘F` (case-insensitive substring match against entry names) with zero disk I/O and zero background timers, while keeping `..` visible, supporting file actions and Quick Look on filtered matches, and clearing cleanly on `Escape` or directory change.

#### Scenario: Cmd+F opens and focuses the active pane's inline filter bar
- **WHEN** the user presses `⌘F` while no conflict banner is active
- **THEN** an inline quick-filter bar opens beneath the active pane's column headers with its single-line text input focused, suppressing normal pane navigation and type-ahead shortcuts while editing

#### Scenario: Typing narrows visible rows live in memory without disk I/O
- **WHEN** the user types a substring (such as `rs`) into the quick-filter input
- **THEN** only entries whose names contain that substring (case-insensitive) plus the synthetic `..` parent row remain visible immediately in memory, matching the pane's active sort order and hidden-files setting, and any open Quick Look preview updates to the focused selection

#### Scenario: Filtering prefers selecting a matching real entry when possible
- **WHEN** the filter query narrows a directory while the cursor is on `..` (or on an entry filtered out by the query) and at least one real entry matches
- **THEN** selection moves cleanly to the first matching real entry (while preserving selection on the current real entry whenever it still matches)

#### Scenario: Arrow keys browse matches while typing, Return opens immediately, and Shift+Return focuses the filtered list
- **WHEN** the quick-filter input is focused and the user presses `ArrowDown`/`ArrowUp` to move selection and then presses `Return` (or `⇧Return`)
- **THEN** `ArrowDown`/`ArrowUp` moves the active pane's selection through matching rows, `Return` immediately enters the selected folder or opens the selected file on the first keypress (clearing the filter when entering a folder, and safely blurring without navigating up to `..` when there are zero matches), and `⇧Return` (or clicking a row) blurs the filter input while keeping the filter active so `Space` (Quick Look), `⌘A`, `F5`/`F6`/`F8`, and `F2` operate directly on the filtered rows

#### Scenario: Escape, clear button, or directory navigation clears the filter cleanly
- **WHEN** the user presses `Escape` while the filter input is focused (or presses `Escape` in the pane after Quick Look and multi-selection are closed, clicks the filter bar's clear button, or navigates that pane to another directory including Back/Forward)
- **THEN** the filter query clears, the filter bar closes, all entries matching the current hidden-files setting are restored in memory without disk I/O, and idle windows remain at zero redraws

#### Scenario: In-place refresh, hidden-files toggle, and sorting compose with active filter
- **WHEN** a pane has an active quick filter and the user refreshes (`⌘R` / `⇧⌘R`), toggles hidden files (`⇧⌘.`), or changes sort order
- **THEN** the active filter remains applied to the updated or re-sorted entries without duplicating or losing non-matching entries
