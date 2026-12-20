# Proposal

## Why

Previewing Markdown files (`.md`, `.markdown`) in zeropane currently displays raw syntax-highlighted source text, making documentation, READMEs, and notes harder to scan than a formatted view with headings, emphasis, lists, code blocks, and rendered tables. Because the pinned Rune repository already includes a lightweight `rune-kit-core` Markdown renderer with syntax highlighting and GFM table support, zeropane can provide a crisp, native rich Markdown preview by default—with instant fallback to raw source—while keeping added code and dependencies minimal.

## What Changes

- Enable `rune-kit-core` from the already-pinned Rune Git revision with `default-features = false` and `features = ["markdown", "syntax"]` (excluding `studio`, `mermaid`, and `math`/`wasmi`).
- Render `.md` and `.markdown` files in Quick Look as formatted rich Markdown by default: headings, paragraphs, bold/italic/strikethrough emphasis, inline code, syntax-highlighted fenced code blocks, lists and read-only GFM task checkboxes, blockquotes, horizontal rules, clickable external links, and GFM tables (with horizontal scrolling for wide tables and code blocks).
- Add a compact preview header toggle (`Source` / `Rendered`) for Markdown previews so users can switch to the existing raw syntax-highlighted source view (complete with `Wrap` toggle / `⌥Z`) and back on demand, generating the raw highlighted view lazily only when `Source` mode is requested.
- Load local images referenced inside Markdown (`![alt](...)` via relative paths, absolute paths, or `file://` URLs) asynchronously through Rune's `ImageCache` with scaled decoding, first-frame-only limits, and a per-document cap (16 images), while falling back cleanly to alt text for remote `http(s)://` URLs or missing/unreadable local images without adding any HTTP client or network requests.
- Make external Markdown links (`http://`, `https://`, `mailto:`) clickable to open in the default macOS application via Rune's native URL opener.
- Preserve existing Quick Look memory and idle discipline: 256 KiB UTF-8 read cap with truncation banner, zero-copy shared source rendering, prompt release of image handles and unused Markdown parse cache entries on preview close/switch, and zero idle redraws.

## Capabilities

### New Capabilities

<!-- None: rich Markdown rendering extends the existing Quick Look preview capability. -->

### Modified Capabilities

- `quick-look-preview`: Add rich rendered Markdown preview by default for `.md` / `.markdown` files with a compact `Source` / `Rendered` header toggle, bounded local image loading, clickable external links, and cache/image release; update the text preview and wrap toggle requirements to reflect that Markdown defaults to rendered mode and shows the `Wrap` control only in raw source mode.

## Impact

- **Dependencies**: Adds `rune-kit-core` (same pinned Rune repo/rev, `default-features = false, features = ["markdown", "syntax"]`), introducing `rune-headless` (from the same Rune checkout) and `pulldown-cmark` (`default-features = false`) while reusing existing transitive dependencies (`rune`, `rune-highlights`, `rune-motion`, `unicode-segmentation`, `icu_normalizer`). Preserves `#![forbid(unsafe_code)]`.
- **Code**: `Cargo.toml` / `Cargo.lock`, `src/preview.rs` (`MarkdownPreview` model, Markdown classification/loader, local image path extraction and resolution), `src/app.rs` (`PreviewPayload::Markdown` handling, local image decode kick-off & readiness polling, `Source`/`Rendered` mode toggle, external link opening, and cache cleanup on close/switch), `src/ui.rs` (custom dark `MarkdownStyle` aligned with `theme::Palette`, `preview_markdown_body`, compact header `Source`/`Rendered` toggle), `src/main.rs` (`preview-markdown` headless verification scene).
- **Performance & Memory**: Bounded 256 KiB source read, zero-copy `Arc<str>` rendering, scaled first-frame-only decode capped at 16 local images per document, lazy raw-source highlighting, `markdown::trim_unused()` on close/switch, and zero idle redraws.
