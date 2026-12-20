# Design

## Context

See `proposal.md` for motivation and scope.

Currently, Quick Look text and syntax-highlighted previews in `src/ui.rs` (`preview_text_body`) render each logical line inside `col().virtual_rows_key_with(line_count, theme::CODE_LINE_HEIGHT, ...)` with a fixed-height `row().w_full().h(theme::CODE_LINE_HEIGHT).center_y()` and `.truncate()` on `text(...)` / `rich(...)`.

Rune's `virtual_rows_key_with` already treats `theme::CODE_LINE_HEIGHT` as an `estimated_row_height` and measures actual variable row heights dynamically when rows wrap, while `El::wrap_anywhere()` handles both normal word/CJK wrapping and long unbroken tokens (such as URLs or minified strings) without horizontal overflow. For unwrapped viewing, `El::scroll_xy()` provides native 2D scrolling alongside `El::nowrap()`.

## Goals / Non-Goals

**Goals:**
- Wrap Quick Look text and syntax-highlighted code lines cleanly by default (`preview_wrap = true`) while preserving virtualized rendering and zero idle redraws (`at-rest frames 0`).
- Provide a clean toggle to unwrapped horizontal-scrolling view via the preview header `Wrap` button, `⌥Z`, and `View -> Wrap Preview Lines`.
- Persist `preview_wrap` atomically in `state.conf` with backward compatibility for existing state files (missing key defaults to `true`).
- Maintain `#![forbid(unsafe_code)]`, zero new Cargo dependencies, and consistent monospace line spacing.

**Non-Goals:**
- Full Markdown rich rendering (headings, tables, images); Markdown remains syntax-highlighted source text with clean wrapping.
- Soft-wrapped line number gutters or in-preview text search/selection.

## Decisions

### 1. Wrapped vs. unwrapped rendering in `preview_text_body` (`src/ui.rs`, `src/theme.rs`)
- **Decision**:
  - Give `theme::FONT_CODE` an explicit `line_height: CODE_LINE_HEIGHT` (20.0 pt) so wrapped continuation lines match single-line row spacing identically.
  - When `preview_wrap == true` (default):
    - Scroll container uses `.scroll(ScrollSpec::default())` (vertical only).
    - Virtual list wrapper uses `.w_full()`.
    - Each non-empty row uses `row().w_full().min_h(theme::CODE_LINE_HEIGHT)` (top-aligned, no fixed `.h(...)`) containing `text(...)` or `rich(...)` with `.w_full().min_w(0.0).wrap_anywhere()` (replacing `.truncate()`). Empty lines stay `el().w_full().h(theme::CODE_LINE_HEIGHT)`.
  - When `preview_wrap == false`:
    - Scroll container uses `.scroll_xy()` (vertical + horizontal scrolling).
    - Virtual list wrapper uses `.min_w_full()` (or lets intrinsic widest mounted line determine scrollable width without clipping at pane width) and each row renders `text(...)` / `rich(...)` with `.nowrap()` (no `.truncate()`) inside `row().min_w_full().h(theme::CODE_LINE_HEIGHT).center_y()`.
- **Rationale**: Preserves exact monospace readability in both modes—prose and Markdown wrap comfortably at pane width by default, while wide tables/logs/code can be inspected horizontally without truncation when Wrap is toggled off.
- **Alternative considered**: Keeping `.truncate()` when Wrap is off. Rejected because turning Wrap off without horizontal scrolling leaves long lines unreadable.

### 2. Virtual row cache invalidation and scroll reset on wrap toggle
- **Decision**: Add `pub preview_wrap: bool` (default `true`) on `AppState` and `AppState::toggle_preview_wrap(&mut self, tx: &mut Tx)`:
  - Flips `self.preview_wrap`, sets a brief status notice (or leaves notice clean when toggled via header button—actually keeping it quiet or concise like `"Preview wrap: On"` / `"Preview wrap: Off"` matches `Toggle Hidden Files` feedback).
  - If `self.preview` is currently open, increments `preview.revision` so `virtual_rows_version(revision)` invalidates stale measured row heights immediately, and resets horizontal scroll to `x = 0.0` (while keeping approximate vertical scroll or resetting cleanly via `tx.scroll_to_instant` when needed—note `tx.scroll_to_instant(scroll_key, 0.0, 0.0)` or preserving `y` only if `y` is known; resetting `x = 0.0` on wrap-on avoids stranded horizontal offset).
  - Flushes persisted state (`self.flush_persisted_state()`).
- **Rationale**: Incrementing `preview.revision` guarantees Rune's `VirtualList` discards cached variable/fixed heights immediately when switching modes, preventing stale scroll extents.

### 3. Header toggle control, keyboard shortcut (`⌥Z`), and `View` menu integration
- **Decision**:
  - In `preview_header` (`src/ui.rs`), render a compact `Wrap` toggle button (`key("quick-look-wrap")`, `role("button")`, `checked(wrap_enabled)`, label `"Wrap: On"` / `"Wrap: Off"` or compact `"Wrap"` pill with active border/fill styling matching the top bar indicators) immediately to the left of `[Space] Close Preview`, **only** when `matches!(preview.content, PreviewContent::Text(_))`.
  - Add `View -> Wrap Preview Lines` (`id("view-toggle-preview-wrap")`, accelerator `"alt+z"`, `.keys_first()`) in `src/menu.rs`.
  - Handle `⌥Z` (`alt` only, no `cmd`/`ctrl`, key `'z'`/`'Z'`) in `AppState::on_key_capture` (only when no text field is focused, no conflict banner is active, and Quick Look is open—or anytime no text field is focused so the menu accelerator and direct shortcut behave consistently; handling in `on_key_capture` when `!tx.text_focused() && self.pending_conflict.is_none()` ensures `⌥Z` works seamlessly in both live and headless tests while never interfering with inline typing!).
- **Rationale**: `⌥Z` is the de-facto standard word-wrap shortcut on macOS editors (VS Code, Zed, etc.), does not conflict with any system or existing zeropane shortcut, and `.keys_first()` + `!tx.text_focused()` guarantees zero interference with inline text inputs.

### 4. Backward-compatible persistence in `src/state_store.rs`
- **Decision**: Add `pub preview_wrap: bool` to `PersistedState` (default `true`), serialized as `preview_wrap=true` / `preview_wrap=false` in `state.conf` under existing `version=1`. Missing or invalid values default to `true`.
- **Rationale**: Zero migration needed for existing `v0.2.x` `state.conf` files; unknown/new keys are already tolerated by the parser.

## Risks / Trade-offs

- **Risk**: Very long single-line minified files (e.g., 256 KiB on 1 line) wrapped with `wrap_anywhere()` create one very tall row. → **Mitigation**: Quick Look already caps reads at 256 KiB (`MAX_PREVIEW_BYTES`), and users can toggle `Wrap` off (`⌥Z`) instantaneously if inspecting minified single-line files.
- **Risk**: Horizontal scrolling inside `virtual_rows_key_with` when `preview_wrap == false` must not clip row content at the viewport width. → **Mitigation**: Avoid `.w_full()` / `.truncate()` on unwrapped rows (use `.nowrap()` and `.min_w_full()`), and verify both wrapped and unwrapped scenes headlessly with Rune (`--tree` / `--snap`) and UI unit tests.
