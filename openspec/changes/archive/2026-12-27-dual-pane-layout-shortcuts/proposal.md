# Proposal

## Why

Dual-pane file management workflows frequently require aligning both panes to the same location (for branching into adjacent subfolders or reorganizing files within one tree) or swapping the left and right panes (for layout organization and mouse ergonomics, such as positioning a source pane closer to an adjacent macOS window for external drag-and-drop). Today users must manually copy paths or re-navigate in the opposite pane to achieve either layout.

## What Changes

- Add **Swap Panes** (`⌘U`, `View -> Swap Panes`) to exchange the left and right panes instantaneously in memory with zero disk or network I/O—moving each pane's location (`Local`, `SSH`, or `.zip`), entries, selection, scroll offset, sort order, quick filter state, history stacks, and completed directory sizes across sides, closing any open Quick Look preview first, and keeping active keyboard focus on the same physical side (left stays active if left was active, matching classic dual-pane commanders).
- Add **Match Opposite Pane** (`⇧⌘U`, `View -> Match Opposite Pane`) to navigate the opposite pane to the active pane's current location (`Local`, `SSH`, or `.zip`), closing any open Quick Look preview first, recording the opposite pane's departed location on its Back history stack, preserving its sort order, and matching the active pane's selected non-parent entry name when present.
- Expose both actions in the native macOS `View` menu with `keys_first` shortcuts (`⌘U` and `⇧⌘U`) that share identical physical key ergonomics across both JIS and US macOS keyboard layouts without conflicting with standard macOS shortcuts.
- Ensure safe coordination with active modal banners, popovers, inline editors, in-flight directory loads and directory-size jobs, active file-operation source tracking, FSEvents directory watching, and lightweight session persistence.

## Capabilities

### New Capabilities

### Modified Capabilities
- `dual-pane-workspace`: Add Swap Panes (`⌘U`), Match Opposite Pane (`⇧⌘U`), and native macOS `View` menu integration with Quick Look, non-local `Location` (`SSH` / `.zip`), and modal-precedence coordination.

## Impact

- **Code**: `src/app/navigation.rs` (pane swap and match-opposite orchestration), `src/app/input.rs` (`⌘U` / `⇧⌘U` capture routing and popover key guards), `src/app/mod.rs` (watcher/persistence/cancel helpers), `src/menu.rs` (`View` menu items and shortcut tests), and unit/headless tests in `src/app/tests/`.
- **Dependencies**: None (zero new crates, zero background polling, zero idle GPU redraws).
- **Documentation**: Update `README.md` shortcut list and `design/roadmap.md` upon completion/archiving.
