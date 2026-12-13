# Spec Delta: directory-browsing

## ADDED Requirements

### Requirement: Multi-item selection within a pane
Each pane SHALL independently support selecting multiple real filesystem entries (always excluding the synthetic `..` parent row) via `⇧↑`/`⇧↓`, `⌘+Click`, `⇧+Click`, and `⌘A`, while returning cleanly to standard single-item selection on plain navigation or `Escape`.

#### Scenario: Shift+Arrow extends and contracts a contiguous range selection
- **WHEN** the user presses `⇧↓` or `⇧↑` in the active pane
- **THEN** the pane anchors selection at the starting cursor row (when not already anchored), moves the focus cursor one row, selects all non-parent (`..`) entries between the anchor and the new cursor row inclusively, scrolls the cursor row into view, and updates any open Quick Look preview to the focused cursor entry

#### Scenario: Cmd+Click toggles individual entries without clearing other selections
- **WHEN** the user `⌘+Click`s a non-parent entry row in either pane
- **THEN** that pane becomes active, seeds the previously focused non-parent entry if multi-selection was not yet active, toggles the clicked entry in or out of the selection set, moves focus to the clicked row, and leaves the opposite pane's selection untouched

#### Scenario: Shift+Click selects a contiguous range from the anchor row
- **WHEN** the user `⇧+Click`s an entry row in either pane
- **THEN** that pane becomes active and selects all non-parent (`..`) entries inclusively between the current anchor (or previous cursor row) and the clicked row

#### Scenario: Cmd+A selects all visible non-parent entries
- **WHEN** the user presses `⌘A` while no text input or conflict banner is active
- **THEN** all currently visible non-parent (`..`) entries in the active pane are added to its multi-selection set

#### Scenario: Plain navigation, plain click, directory change, or Escape clears multi-selection
- **WHEN** a pane has a multi-selection active and the user presses a plain arrow/page/home/end key, performs a plain single click, navigates to another directory, types a type-ahead prefix, or presses `Escape` (when Quick Look, text inputs, and conflict banners are closed)
- **THEN** the multi-selection set clears cleanly and the pane returns to standard single-item cursor selection

#### Scenario: Multi-selection survives re-sorting and prunes newly hidden or removed entries
- **WHEN** a pane has multiple entries selected and the user changes its sort order, toggles hidden files off, or refreshes after external deletions
- **THEN** still-visible selected entries remain selected across re-ordering while any hidden or removed entries are pruned from the selection set cleanly
