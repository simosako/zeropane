# Tasks

## 1. Dependency Setup and Markdown Preview Model

- [x] 1.1 Add `rune-kit-core` from the pinned Rune Git revision (`default-features = false, features = ["markdown", "syntax"]`) to `Cargo.toml` and verify `cargo check` resolves cleanly without pulling `mermaid`, `math`, or `wasmi` into `cargo tree`
- [x] 1.2 Add `MARKDOWN_MAX_LOCAL_IMAGES = 16`, `MarkdownViewMode`, `MarkdownImageRef`, `MarkdownLoaded`, `MarkdownPreview`, `PreviewKind::Markdown`, `PreviewPayload::Markdown`, and `PreviewContent::Markdown` in `src/preview.rs`, route `.md` and `.markdown` (case-insensitive) in `classify_path` to `PreviewKind::Markdown`, and implement `load_markdown_preview` (256 KiB UTF-8 bounded read, binary/non-UTF-8 metadata fallback, local image reference extraction supporting relative/absolute/`file://` paths with deduplication and 16-image cap while skipping remote URLs); verify unit tests covering classification, 256 KiB cap, binary fallback, local image resolution, remote URL exclusion, and cap enforcement pass with `cargo test preview::tests`

## 2. App State Lifecycle, Local Image Decoding, Mode Toggle, and External Links

- [x] 2.1 Handle `PreviewPayload::Markdown` in `src/app.rs` (`apply_preview_outcome`) to kick off scaled first-frame-only `ImageCache` decodes for resolved local images, extend `poll_image_readiness` to wake redraws as embedded Markdown images resolve and settle cleanly at zero idle redraws, and release image handles plus call `rune_kit_core::markdown::trim_unused()` on preview close/switch; verify `cargo test app::tests` passes
- [x] 2.2 Implement `AppState::toggle_markdown_view_mode` (lazily generating `TextPreview` on first switch to `Source` mode and resetting scroll) and `AppState::open_markdown_link` (allowing `http://`, `https://`, and `mailto:` via `tx.open_url()` while ignoring unsupported/unsafe schemes); verify unit tests covering mode toggle, lazy source cache, scroll reset, link scheme filtering, and `Option+Z` wrap interaction in `src/app.rs` pass with `cargo test app::tests`

## 3. Rich Markdown Rendering UI and Header Mode Toggle

- [x] 3.1 Build `zeropane_markdown_style(p: Palette)` and `preview_markdown_body` in `src/ui.rs` using `rune_kit_core::Markdown` (`scroll_wide()`, `tasks_read_only()`, `MissingImage::AltText`, local image callback, clickable external link callback, truncation banner, and `Source` mode delegating to `preview_text_body`), and update `preview_header` to show the compact `Source` / `Rendered` toggle for Markdown previews and show `Wrap` only for text or Markdown-in-`Source` previews; add headless UI tests in `src/ui.rs` verifying rendered Markdown, local image rendering, truncation banner, `Source`/`Rendered` toggle, and `Wrap` visibility pass with `cargo test ui::tests`

## 4. Headless Visual Verification and Quality Gates

- [x] 4.1 Add a deterministic `preview-markdown` scene in `src/main.rs` showcasing headings, bold/italic/strikethrough, inline code, syntax-highlighted fenced code block, task list, blockquote, GFM table, external link, and embedded local image, and inspect it headlessly via Rune `--tree` and `--snap` to verify visual styling, table layout, image rendering, and zero idle redraws
- [x] 4.2 Run full quality gates (`cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`) and verify `#![forbid(unsafe_code)]` holds with zero warnings
