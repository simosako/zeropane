# Proposal

## Why

Navigating directories with dozens or hundreds of entries using only arrow keys or PageUp/PageDown is slow compared to macOS Finder's instant keyboard type-ahead selection. Adding prefix-based type-ahead jumping lets users type the leading character(s) of a filename (for example `f` or `re`) to move selection directly to the first matching entry with zero extra memory or idle CPU overhead.

## What Changes

- Add macOS Finder-style type-ahead filename selection in the active pane:
  - Typing a printable character (without `⌘`, `⌃`, or `⌥` modifiers, excluding `Space`) jumps selection to the first matching entry in the active pane (case-insensitive, skipping the synthetic `..` parent row), scrolls the row into view, and refreshes Quick Look if Quick Look is open.
  - Typing additional characters within a 700 ms idle window refines the prefix query (e.g., `c` → `ca` → `Cargo.lock`); after 700 ms without typing, the next character starts a fresh query lazily without running any background timer.
  - Repeatedly pressing the same single character when no entry matches the doubled prefix (e.g., pressing `f` twice when no entry begins with `ff`) cycles forward through entries starting with that character and wraps around cleanly.
- Preserve existing shortcuts cleanly:
  - Bare `Space` resets any active type-ahead buffer and continues to toggle Quick Look immediately (supporting the fast `f` → `Space` jump-and-preview workflow).
  - Non-typing navigation (`↑`/`↓`/`Home`/`End`/`PageUp`/`PageDown`/`Tab`/`Return`/`Backspace`/`Escape`), pointer clicks, pane switches, directory changes, and file operation shortcuts reset the type-ahead buffer.
  - When the inline destination conflict confirmation banner is open, conflict resolution keys (`Return`/`K`/`O`/`Escape`) retain exclusive priority and type-ahead does not activate.

## Capabilities

### New Capabilities
- *(None — extends existing `directory-browsing` capability.)*

### Modified Capabilities
- `directory-browsing`: Add type-ahead keyboard filename selection (single-character prefix jump, multi-character prefix refinement within a lazy timeout window, repeated-letter cycling, scroll-into-view, Quick Look synchronization, and clean reset/shortcut preservation).

## Impact

- **Dependencies**: None (uses `std::time::Instant` and `std::time::Duration` only; zero new crates).
- **Source modules**:
  - `src/pane.rs`: Add pure, testable case-insensitive prefix matching and repeated-letter cycling helpers on `PaneState`.
  - `src/app.rs`: Add timer-free `TypeAheadState { query: String, last_key_at: Instant }` to `AppState`, route printable `Key::Text` inputs in `on_key_capture`, synchronize scroll and open Quick Look preview, and reset buffer on non-typing actions.
  - Unit and headless `Runtime` tests in `src/pane.rs` and `src/app.rs` covering prefix jump, multi-character refinement, timeout expiry, repeated-letter cycling, `..` skipping, `Space` Quick Look preservation, conflict banner priority, and zero-idle-redraw discipline.
