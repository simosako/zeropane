# Proposal

## Why

Text and Markdown files previewed in Quick Look currently truncate every line with an ellipsis (`…`) at the pane boundary, making long prose paragraphs, Markdown documents, and wide log/code lines unreadable in the opposite pane. Enabling soft line wrapping by default—with a quick toggle to unwrapped horizontal-scrolling view—makes Quick Look immediately readable for prose while still supporting exact line alignment for code and logs.

## What Changes

- Enable soft line wrapping by default (`preview_wrap = true`) for all Quick Look text and syntax-highlighted source previews, letting wrapped lines expand vertically inside Rune's variable-height virtualized row list with consistent monospace line height.
- Support toggling Quick Look line wrapping on/off via:
  - A compact `Wrap` toggle button in the Quick Look header (shown only when previewing text/code content, hidden for image/metadata previews).
  - Keyboard shortcut `⌥Z` (Option+Z) and a `View -> Wrap Preview Lines` (`⌥Z`) menu item.
- When line wrapping is turned off, render unwrapped lines without ellipsis truncation inside a 2D scrollable viewport (`scroll_xy`) so long code/log lines remain readable via horizontal scrolling.
- Persist the `preview_wrap` preference in `~/Library/Application Support/zeropane/state.conf` (defaulting to `true` when absent) with zero new dependencies and zero idle CPU/GPU cost.

## Capabilities

### New Capabilities

### Modified Capabilities
- `quick-look-preview`: Add default-on soft line wrapping with an interactive header toggle (`Wrap`), `⌥Z` shortcut / `View` menu integration, unwrapped horizontal-scrolling mode, and persisted wrap preference.

## Impact

- Affected code: `src/ui.rs` (wrapped/unwrapped text preview rendering, header `Wrap` toggle button), `src/theme.rs` (`FONT_CODE` explicit `line_height`), `src/app.rs` (`preview_wrap` state, toggle handler, `⌥Z` key handling), `src/menu.rs` (`View -> Wrap Preview Lines` item), `src/state_store.rs` (`preview_wrap` persistence with backward-compatible default `true`), `src/main.rs` (scene verification if helpful), and `README.md`.
- External dependencies: None (`Cargo.toml` unchanged; `#![forbid(unsafe_code)]` preserved).
- Performance: Keeps virtualized row rendering and zero idle redraws (`at-rest frames 0`).
