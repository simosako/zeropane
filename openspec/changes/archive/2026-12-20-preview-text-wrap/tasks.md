# Tasks

## 1. State, Persistence & Shortcut Plumbing

- [x] 1.1 Add `preview_wrap: bool` (default `true`) to `PersistedState` in `src/state_store.rs` with backward-compatible parsing/serialization (`preview_wrap=true` / `preview_wrap=false`); verify round-trip and missing-key default behavior with unit tests (`cargo test`).
- [x] 1.2 Add `preview_wrap: bool` and `AppState::toggle_preview_wrap(&mut self, tx: &mut Tx)` in `src/app.rs` (bumping active `preview.revision`, resetting horizontal scroll cleanly, and flushing persisted state), wire `⌥Z` handling in `AppState::on_key_capture` (only when no text input is focused and no conflict prompt is active), and add `View -> Wrap Preview Lines` (`alt+z`, `keys_first`) in `src/menu.rs`; verify state toggling, persistence, inline-edit guard, and menu shortcut metadata with unit tests (`cargo test`).

## 2. Quick Look Wrapped/Unwrapped Rendering & Header Toggle

- [x] 2.1 Update `theme::FONT_CODE` in `src/theme.rs` with explicit `line_height: CODE_LINE_HEIGHT`, update `preview_text_body` in `src/ui.rs` to render wrapped lines via `.w_full().min_w(0.0).wrap_anywhere()` + `.min_h(theme::CODE_LINE_HEIGHT)` when `preview_wrap` is `true` and unwrapped `.nowrap()` + `.h(theme::CODE_LINE_HEIGHT)` inside `.scroll_xy()` when `preview_wrap` is `false`, and add the compact `Wrap` toggle button (`quick-look-wrap`) in `preview_header` only for text/code previews; verify wrapped row height expansion, unwrapped single-line height, header button visibility, and click toggle in `ui::tests` (`cargo test`).

## 3. Documentation & End-to-End Verification

- [x] 3.1 Update `README.md` to document Quick Look line wrapping and the `⌥Z` shortcut concisely; verify markdown formatting and shortcut consistency.
- [x] 3.2 Run full quality gates (`cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`), verify headless Rune scenes (`--scene preview-code` wrapped and toggled via script) render cleanly with zero idle redraws (`at-rest frames 0`), and refresh the local CodeGraph index (`codegraph sync`).
