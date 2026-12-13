# Proposal: history-and-quick-filter

## Why

Everyday file management frequently alternates between a few directories and requires narrowing large folders to a handful of matching files before previewing, selecting, or copying them. Today zeropane only supports parent navigation (`Backspace` / `⌘↑`), direct path entry (`⇧⌘G` / `⌘L`), and transient prefix type-ahead, forcing users to re-navigate or visually scan long listings. Adding per-pane back/forward history (`⌘[` / `⌘]`) and an inline in-memory quick filter (`⌘F`) delivers Finder-familiar speed with zero persistent chrome overhead and zero background CPU cost.

## What Changes

- **Per-pane directory history (`⌘[` / `⌘]`)**:
  - Maintain independent, bounded back and forward navigation stacks (capped at 64 entries per stack) on each `PaneState`, recording both the visited directory path and the previously selected entry name so returning restores cursor proximity.
  - Add `⌘[` (Back) and `⌘]` (Forward) keyboard shortcuts for the active pane, clickable compact back (`‹`) and forward (`›`) controls inside each pane header, and macOS menu bar actions (`Go` → `Back` / `Forward`).
  - Clear a pane's forward stack on new non-history navigation, skip duplicate consecutive entries when re-navigating to the same directory, and rewrite matching path prefixes in history stacks when an ancestor folder is renamed inline.
- **Inline in-memory quick filter (`⌘F`)**:
  - Add `⌘F` (and `View` → `Filter…`) to open and focus a compact inline quick-filter bar beneath the active pane's column headers with zero disk I/O and zero background timers.
  - Filter the pane's loaded directory entries live in memory by case-insensitive substring match against entry names while always keeping the synthetic `..` parent row visible, preserving hidden-file and per-pane sort settings, and avoiding entry cloning by partitioning visible and stashed entries in place.
  - Support `↑`/`↓` cursor navigation while the filter input is focused, `Return` to return keyboard focus to the filtered listing (so Quick Look, `⌘A`, `F5`/`F6`/`F8`, rename, and `Return`-to-open work directly on filtered matches), and `Esc` (or the clear `×` button, or navigating to another directory) to clear the filter and restore all entries cleanly.
  - Display live match counts (`N of M`) in the filter bar and a clear empty-match state when no entries match.

## Capabilities

### New Capabilities

(None — extends existing browsing and workspace shell capabilities.)

### Modified Capabilities

- `directory-browsing`: Add independent per-pane back/forward directory history (`⌘[` / `⌘]`) and live in-memory quick filtering (`⌘F`) with selection preservation, hidden/sort/refresh compatibility, and clean reset behavior.
- `dual-pane-workspace`: Add compact per-pane header history controls, an on-demand inline quick-filter bar with live match counter and clear button, and macOS menu bar integration (`Go` → `Back`/`Forward`, `View` → `Filter…`) while preserving minimal default chrome and zero idle redraws.

## Impact

- **Code**: `src/pane.rs` (bounded history stacks, unified `stashed_entries` + `filter_query` in-memory partitioning), `src/app.rs` (history navigation, quick-filter lifecycle, `on_key_capture` shortcuts & `Esc` priority, rename prefix rewrite in history), `src/ui.rs` (`pane_header` back/forward buttons, `quick_filter_bar`, filtered empty state, status/accessibility support), `src/main.rs` (`Go` and `View` menu items, deterministic headless scenes for history & quick filter), `README.md` (shortcuts documentation).
- **Dependencies**: None (uses existing Rust `std` and pinned Rune primitives only; `#![forbid(unsafe_code)]` preserved).
- **Resources**: Bounded O(1) memory overhead per pane (at most 64 history entries per stack), zero entry cloning for filtering, zero background polling timers, and `at-rest frames 0` when settled.
