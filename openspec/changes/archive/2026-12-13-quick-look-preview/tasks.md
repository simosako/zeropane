# Tasks

## 1. Dependencies & Theme Tokens

- [x] 1.1 Add `rune-highlights` pinned to the exact workspace Rune Git revision (`cfb58d28f7ac4e3633835bc3104ff0ae0c290b81`) in `Cargo.toml` and verify `cargo check` and `rune check` succeed with zero patch warnings.
- [x] 1.2 Extend `src/theme.rs` with Quick Look surface colors (`preview_bg`, `preview_header_bg`, `preview_badge_bg`), monospace code font (`FONT_CODE` via `TextStyle::mono()`), and dark syntax-highlighting token colors matching `design/mock.jpg`, and verify `cargo check` passes cleanly.

## 2. Preview Classification, Bounded Text Highlighting, and Metadata Extraction

- [x] 2.1 Create `src/preview.rs` with `PreviewState`, `PreviewContent` (`Loading`, `Text`, `Image`, `Metadata`, `Empty`, `Error`), file kind/language classification (`classify_path` for source code, plain text, supported images, directories, `.app` bundles, and unsupported formats), and unit tests verifying language detection and kind labels (`cargo test preview::`).
- [x] 2.2 Implement bounded UTF-8 text loading (256 KiB read cap, clean trailing multi-byte boundary trimming, NUL-byte binary detection, tab expansion, 1,024-byte per-line render cap) and `rune-highlights` tokenization into `Vec<HighlightedLine>` (using `rune::Span` colors), plus unit tests covering Rust/TOML highlighting, plain text, binary fallback, UTF-8 boundary truncation, and long-line capping (`cargo test preview::`).
- [x] 2.3 Implement off-thread metadata extraction (`std::fs::symlink_metadata` / `PermissionsExt` POSIX mode formatting, bounded directory item counting up to `1,000+`, size/date/path fields, and permission error handling) with unit tests verifying regular files, directories, `.app` bundles, and unreadable paths (`cargo test preview::`).

## 3. AppState Quick Look Lifecycle & Asynchronous Pipeline

- [x] 3.1 Integrate `preview: Option<PreviewState>`, `preview_loader: Latest<PreviewOutcome>` (35 ms debounce), and `image_cache: Option<ImageCache>` into `src/app.rs`, implementing `toggle_preview`, `close_preview` (cancelling in-flight requests, dropping payloads, and restoring the shadowed pane's scroll offset), `refresh_preview_for_active`, and `poll_preview` (handling both `Latest::take` and image decode readiness transitions with zero idle wake loops).
- [x] 3.2 Update keyboard and pointer handling in `src/app.rs` (`Space` toggles opposite-pane preview, `Escape` closes preview, `Tab` closes preview before switching active pane, cursor movement/row click/directory load refreshes open preview, macOS shortcuts `⌘Q`/`⌘W`/`⌘M`/`⌘H` stay unclaimed) and add unit tests covering all transitions (`cargo test app::`).
- [x] 3.3 Wire `AppSpec::setup` (attaching `Waker` to `Latest` and `ImageCache`) and `AppSpec::poll` in `src/main.rs`, and add deterministic headless scenes (`preview-code`, `preview-image`, `preview-metadata`) for visual and tree inspection.

## 4. Quick Look UI Rendering

- [x] 4.1 Update `src/ui.rs` so `pane_shell` renders the Quick Look header (`Quick Look: <name>`, size + kind + optional image dimensions subtitle, `[Space] Close Preview` button) and preview body whenever `state.preview` targets that pane, leaving the opposite pane's `PaneState` intact, and add `[Space] Quick Look` to the bottom status bar hints.
- [x] 4.2 Implement the three Quick Look body renderers in `src/ui.rs`: virtualized monospace syntax-highlighted lines (`El::virtual_rows_key_with` + `rune::rich`, plus truncation banner when truncated), aspect-fitted scaled image preview (`El::pixels_fit(..., SurfaceFit::Fit)` with loading and decode-error fallback), and structured metadata card, and add headless `Runtime` tests verifying toggle, opposite-pane restoration, `Tab` close-and-switch, and close button clicks (`cargo test ui::`).

## 5. End-to-End Verification & Index Sync

- [x] 5.1 Run full quality checks (`cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`), render and visually inspect headless snapshots for `preview-code`, `preview-image`, and `preview-metadata` (`--snap`, `--tree`, verifying `at-rest frames 0`), and refresh the local CodeGraph index (`codegraph sync`).
