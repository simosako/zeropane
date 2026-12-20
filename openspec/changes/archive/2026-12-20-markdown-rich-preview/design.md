# Design

## Context

See `proposal.md` for motivation and scope.

Quick Look currently routes `.md` and `.markdown` files through `PreviewKind::Code { lang: markdown }` -> `load_text_or_binary_preview` -> `PreviewContent::Text(TextPreview)`. Image decoding already runs asynchronously via `AppState::image_cache: Option<ImageCache>` with `ImageLimits::new().with_first_frame_only(true)` and readiness updates in `AppState::poll_image_readiness`. Native macOS opening is already provided safely (with `#![forbid(unsafe_code)]`) by Rune's `Tx::open_path` and `Tx::open_url`.

The pinned Rune Git checkout (`rev = cfb58d28f7ac4e3633835bc3104ff0ae0c290b81`) contains `rune-kit-core` with an opt-in `markdown` + `syntax` feature set (`default-features = false, features = ["markdown", "syntax"]`) that reuses `rune`, `rune-highlights`, `rune-motion`, `unicode-segmentation`, and `icu_normalizer` already present in `Cargo.lock`, adding only `rune-headless` (from the same Rune repo) and `pulldown-cmark` (`default-features = false`).

## Goals / Non-Goals

**Goals:**
- Render `.md` / `.markdown` previews as rich formatted Markdown by default using `rune-kit-core::Markdown` themed cleanly to zeropane's dark `Palette`.
- Provide an instant compact header toggle (`Source` / `Rendered`) that lazily builds the existing `TextPreview` on first switch to `Source` mode so default rendered previews avoid double memory allocation.
- Load local embedded images (`![alt](...)`) asynchronously via `ImageCache` under strict per-document count and scaled-resolution bounds, with zero idle polling once settled.
- Make external links (`http://`, `https://`, `mailto:`) clickable via `tx.open_url()` while rejecting unsafe or unsupported schemes.
- Release all image handles and trim unused `rune-kit-core` Markdown parse caches promptly when closing or switching Quick Look.

**Non-Goals:**
- Fetching remote `http://` / `https://` images over the network (no HTTP client dependency).
- Rendering Mermaid diagrams (`mermaid` feature) or LaTeX/WASM math (`math` / `wasmi` feature).
- Interactive editing or mutating `.md` task checkboxes on disk (`tasks_read_only()`).
- Persisting the `Rendered` / `Source` mode across launches (every newly opened Markdown preview starts cleanly in `Rendered` mode).

## Decisions

### 1. Use `rune-kit-core` (`default-features = false, features = ["markdown", "syntax"]`)
**Decision:** Add `rune-kit-core` from the exact pinned Rune Git URL and `rev` in `Cargo.toml` with `default-features = false, features = ["markdown", "syntax"]`.

**Rationale:**
- Provides CommonMark + GFM headings, emphasis, lists, read-only task checkboxes, blockquotes, horizontal rules, syntax-highlighted fenced code blocks, GFM tables with horizontal scroll (`scroll_wide()`), zero-copy shared source (`MarkdownSource` / `Arc<str>`), internal parse caching (`trim_unused()`), and `MissingImage::AltText` out of the box.
- Avoids writing and maintaining 1,000+ lines of custom Markdown layout and table sizing code.
- Excludes `studio`, `mermaid`, and `math` (`wasmi`, `tiny-skia`) to keep compile times and binary footprint compact.

**Alternatives considered:**
- Custom Markdown parser + Rune block renderer: zero external crates, but substantial layout complexity (nested lists, inline spans across wraps, GFM table column measurement and scrolling).

### 2. Data Model: `PreviewKind::Markdown`, `PreviewPayload::Markdown`, `PreviewContent::Markdown`
**Decision:** Introduce a dedicated Markdown preview model in `src/preview.rs`:
- `pub const MARKDOWN_MAX_LOCAL_IMAGES: usize = 16;`
- `#[derive(Clone, Copy, Debug, PartialEq, Eq)] pub enum MarkdownViewMode { Rendered, Source }`
- `pub struct MarkdownImageRef { pub raw_src: String, pub resolved_path: PathBuf }` (produced off-thread during preview load, capped at `MARKDOWN_MAX_LOCAL_IMAGES` distinct valid local file paths).
- `pub struct MarkdownLoaded { pub source: Arc<str>, pub total_bytes: u64, pub shown_bytes: usize, pub truncated: bool, pub local_images: Vec<MarkdownImageRef> }` (sent via `PreviewPayload::Markdown`).
- `pub struct MarkdownPreview { pub source: Arc<str>, pub total_bytes: u64, pub shown_bytes: usize, pub truncated: bool, pub mode: MarkdownViewMode, pub source_cache: Option<TextPreview>, pub images: Vec<(String, Image)>, pub pending_images: usize }` (owned by `PreviewContent::Markdown`).

**Why lazy `source_cache`:** Keeping `source: Arc<str>` allows `Markdown::new` / `MarkdownSource::from(Arc::clone(&md.source))` with zero per-frame string cloning, and only runs `highlight_text_source(&md.source, Lang::from_name("markdown")..., ...)` if the user clicks `Source`.

### 3. Off-Thread Local Image Discovery & Bounded Async Decoding
**Decision:** During `load_markdown_preview` off the UI thread:
1. Read up to `TEXT_PREVIEW_MAX_BYTES` (256 KiB) with binary NUL sniffing and UTF-8 boundary trimming (reusing the exact same safety checks as `load_text_or_binary_preview`; binary or non-UTF-8 files fall back to `MetadataPreview`).
2. Extract block/inline image `src` strings by walking `rune_kit_core::markdown::parse(source)` (or a lightweight block traversal over `Block::Image`), resolving each non-remote target against `md_path.parent()`:
   - Ignore `http://`, `https://`, `data:`, and empty sources (they render via `MissingImage::AltText`).
   - Support `file://` URLs (stripping `file://` and percent-decoding UTF-8 bytes) as well as relative and absolute filesystem paths.
   - Only enqueue paths whose extension matches supported image extensions (`classify_image_extension`) and that exist as regular files (`is_file()`), deduplicating by `raw_src` and capping at `MARKDOWN_MAX_LOCAL_IMAGES` (16).
3. On the UI thread in `apply_preview_outcome`:
   - Kick off `cache.file_scaled_with_limits(&resolved_path, IMAGE_PREVIEW_MAX_PT, IMAGE_DECODE_SCALE, ImageLimits::new().with_first_frame_only(true))` for each resolved `MarkdownImageRef`.
   - Extend `poll_image_readiness` in `src/app.rs` to check pending `MarkdownPreview.images`: when any newly transitions from pending to ready or error, bump `preview.revision` and request a redraw; once `pending_images == 0`, stop checking so idle redraws stay strictly zero.
4. When `close_preview` or `refresh_preview_for_active_selection` replaces or clears a `PreviewContent::Markdown`, dropping `PreviewState` drops every `Image` handle immediately, and calling `rune_kit_core::markdown::trim_unused()` releases cached Markdown ASTs.

### 4. Dark Theme Styling (`MarkdownStyle`) & UI Wiring in `src/ui.rs`
**Decision:** Build a `zeropane_markdown_style(p: Palette) -> MarkdownStyle` starting from `MarkdownStyle::neutral(true)` and overriding key tokens from `theme::dark_palette()` (`text_primary`, `text_secondary`, `active_accent`, `preview_card_bg`, `border`, `border_subtle`, `code_text`, `FONT_BODY`, `FONT_CODE`) so rendered Markdown harmonizes seamlessly with the rest of zeropane's dark UI.

In `preview_markdown_body`:
- When `md.mode == MarkdownViewMode::Source`, reuse the existing `preview_text_body` helper with the lazily populated `TextPreview` (so truncation banner, soft wrap, `⌥Z`, and horizontal scrolling behave identically to code previews).
- When `md.mode == MarkdownViewMode::Rendered`:
  - Show the same `quick-look-truncated` banner when `md.truncated` is true.
  - Wrap `Markdown::from_source(Arc::clone(&md.source))` inside a vertically scrollable viewport keyed by `preview.scroll_key()`:
    - `.key("quick-look-markdown-doc")`
    - `.scroll_wide()` (horizontal scrolling for wide GFM tables and code blocks)
    - `.tasks_read_only()`
    - `.missing_image(MissingImage::AltText)`
    - `.images(move |src| lookup_image(&images, src))`
    - `.on_link_tx(|s: &mut AppState, url: &str, tx: &mut rune::Tx| s.open_markdown_link(url, tx))`
    - `.render(&style)`
- In `preview_header`:
  - Show compact `quick-look-md-mode` toggle button (`"Source"` when rendered, `"Rendered"` when in source mode) exclusively for `PreviewContent::Markdown`.
  - Show `quick-look-wrap` for `PreviewContent::Text(_)` OR `PreviewContent::Markdown(md)` when `md.mode == MarkdownViewMode::Source`.

### 5. Safe External Link Opening
**Decision:** Add `AppState::open_markdown_link(&mut self, url: &str, tx: &mut Tx)`:
- Trim `url`; allow only `http://`, `https://`, or `mailto:` (ASCII case-insensitive scheme check).
- Call `tx.open_url(url)`; update `self.status_notice` on error (or brief confirmation) and ignore unsupported/unsafe schemes silently.

## Risks / Trade-offs

- **[Risk] Binary size / compile-time growth from `rune-kit-core`** -> Mitigation: Enable strictly `default-features = false, features = ["markdown", "syntax"]` so `studio`, `mermaid`, and `math`/`wasmi` are completely excluded, and verify release/dev build cleanliness during verification.
- **[Risk] Markdown documents with many large local images could briefly increase memory usage** -> Mitigation: Cap embedded local images at `MARKDOWN_MAX_LOCAL_IMAGES = 16`, decode scaled (`IMAGE_PREVIEW_MAX_PT`) with `first_frame_only(true)`, and drop all handles on close/switch. Because `MissingImage::AltText` is already wired, switching to placeholder-only mode later would be a one-line change if ever needed.
- **[Risk] `Markdown::images` callback closure captures cloned `Image` handles per view build** -> Mitigation: `rune::Image` is a lightweight `Arc`-backed handle and capped at 16 entries (`Vec<(String, Image)>`), making lookup and cloning negligible (`O(n)` with `n <= 16`).
- **[Risk] Image readiness wakeup when multiple local images finish decoding asynchronously** -> Mitigation: Reuse the same `ImageCache` waker wired in `AppState::setup` (`tx.instant()` / `handle.wake()`) and track `pending_images` in `poll_image_readiness` so the preview updates promptly as each image resolves and settles to zero redraws afterward.
