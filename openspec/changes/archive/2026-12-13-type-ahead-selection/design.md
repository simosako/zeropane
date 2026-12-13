# Design

## Context

`AppState::on_key_capture` in `src/app.rs` currently handles explicit navigation keys (`ArrowUp`, `ArrowDown`, `Home`, `End`, `PageUp`, `PageDown`, `Tab`, `Enter`, `Backspace`, `⌘↑`), Quick Look (`Space`, `Escape`), file operations (`F5`, `F6`, `F8`, `⌘⌫`, `⌘C`, `⌘V`, `⌥⌘V`), and inline conflict banner keys (`Return`/`K`, `O`, `Escape`). Unmatched `Key::Text` events are currently ignored.

See `proposal.md` for motivation and `specs/directory-browsing/spec.md` for behavioral requirements.

## Goals / Non-Goals

**Goals:**
- Provide instant, case-insensitive keyboard type-ahead filename selection in `PaneState` and `AppState` with zero new dependencies and zero background timers (`at-rest frames 0`).
- Support single-character jump, multi-character prefix refinement (700 ms lazy expiry), repeated-letter cycling when no doubled-prefix match exists, scroll-into-view, and open Quick Look synchronization.
- Keep `Space` (Quick Look), conflict banner shortcuts, and all macOS `⌘` shortcuts unaffected.

**Non-Goals:**
- Interactive filter bar UI (`⌘F` substring/fuzzy filtering) — deferred to a later change.
- Substring/fuzzy matching — type-ahead matches filename prefixes only (matching macOS Finder).
- Background expiry timers or visual toast overlays — selection highlight moves immediately without polling or scheduled redraws.

## Decisions

### 1. Timer-Free Lazy Expiration via `Instant`
- **Choice**: Store `type_ahead: Option<TypeAheadState>` on `AppState`, where `TypeAheadState { query: String, last_key_at: Instant }`. On each typed character at `now`, if `now.saturating_duration_since(state.last_key_at) > TYPE_AHEAD_TIMEOUT` (`700 ms`), discard the old query and start fresh.
- **Rationale**: Requires zero threads, zero timers, and zero idle wakeups, strictly preserving `at-rest frames 0` (0.000 ms idle CPU).
- **Alternatives considered**: Scheduling a 700 ms timer to clear a visible query badge (introduces unnecessary timer wakeups and redraws for minimal benefit over Finder's direct selection jump).

### 2. Prefix Matching with Repeated-Letter Cycling in `PaneState`
- **Choice**: Add pure helpers on `PaneState` (`select_by_prefix(&mut self, prefix_lower: &str) -> bool` and `cycle_by_char(&mut self, ch_lower: &str) -> bool`):
  - Both skip `EntryKind::Parent` (`..`).
  - `select_by_prefix` finds the first entry in `self.entries` whose `name.to_lowercase()` starts with `prefix_lower`.
  - When a user types a character `c` while the active query is a single repeated character identical to `c`:
    1. First try matching the appended multi-character prefix (`cc`, e.g., `ff` matches `ffmpeg`).
    2. If no entry starts with `cc`, keep the single-character query (`c`) and call `cycle_by_char(&c)`, which searches `(self.selected + 1 .. len)` then `(0 ..= self.selected)` for the next non-parent entry starting with `c`.
- **Rationale**: Preserves exact multi-character Finder typing (`ff` -> `ffmpeg`) while still making rapid single-letter jumping (`f`, `f`, `f`) effortless across files sharing an initial letter.

### 3. Input Routing and Reset Rules in `AppState::on_key_capture`
- **Choice**: Accept `Key::Text(s)` when `!ev.mods.cmd && !ev.mods.ctrl && !ev.mods.alt` (allowing `shift` for uppercase letters or symbols like `_`/`.`), `s != " "`, `!s.is_empty()`, and `!s.chars().any(char::is_control)`.
  - Conflict banner handling remains ahead of type-ahead in `on_key_capture`, so `K`/`O`/`Return`/`Escape` keep exclusive focus while a conflict prompt is visible.
  - Bare `Space` stays ahead of type-ahead and explicitly clears `self.type_ahead` before calling `toggle_preview(tx)`, so `f` → `Space` jumps to `foo.rs` and opens Quick Look immediately.
  - Clear `self.type_ahead` on any pane switch, directory navigation, row click, non-typing navigation key, or file operation.
  - Expose `pub fn handle_type_ahead_at(&mut self, text: &str, now: Instant, tx: &mut Tx) -> bool` so unit tests can verify exact 700 ms timeout boundaries deterministically without sleeping.

## Risks / Trade-offs

- **[Directories appear before files in listing order]** → Because `PaneState.entries` is sorted directories-first, typing `s` jumps to directory `src/` before file `setup.rs`, matching the visible top-to-bottom order in the pane; pressing `s` again cycles cleanly to `setup.rs`.
- **[ASCII vs Unicode case folding]** → Using `str::to_lowercase()` handles both ASCII and Unicode filenames cleanly; directories with thousands of entries still scan in microseconds since type-ahead runs only on discrete user keystrokes.
