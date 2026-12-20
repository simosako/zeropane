# Design

## Context

See `proposal.md` for motivation and scope.

zeropane's Quick Look pipeline (`src/preview.rs`, `src/app.rs`, `src/ui.rs`) classifies files by extension, loads preview payloads off the UI thread via `rune::Latest<PreviewOutcome>` (with debounce and latest-wins cancellation), and hands raster images to `rune::ImageCache` with readiness polling in `AppState::poll`.

Rune (`cfb58d28`) already compiles and links two native capabilities under its default features:
1. `rune::PdfPreview` (`rune-image/pdf-preview`): macOS CoreGraphics (`CGPDFDocument` / `CGBitmapContext`) off-UI-thread PDF page rasterizer returning straight-alpha sRGB RGBA8 `PageImage` buffers composited on opaque white, enforcing a 64 MiB input cap (`PdfPreview::MAX_INPUT_BYTES`) and 4096 px edge ceiling (`PdfPreview::MAX_EDGE_PX`), with `Send + Sync`.
2. `rune::ImageCache` (`rune-image/png`): decodes modern `.icns` containers containing PNG representations (preserving Display P3 / ICC profiles) and returns `ImageError` for malformed or legacy non-PNG ICNS files.

Constraints:
- macOS only; `#![forbid(unsafe_code)]`; zero new crate dependencies.
- Never block the UI thread with file I/O or PDF rasterization.
- Keep memory bounded to a single active rendered page image and maintain zero idle redraws when settled.

## Goals / Non-Goals

**Goals:**
- Preview `.icns` files through the existing scaled `ImageCache` image pipeline with graceful fallback on unsupported legacy ICNS codecs.
- Preview `.pdf` files off the UI thread with on-demand single-page rasterization, total page count in the header subtitle, compact `Prev` / `Next` pagination controls, and `←` / `→` keyboard page stepping.
- Prevent memory spikes on > 64 MiB PDFs via a pre-read `fs::metadata` check and drop all PDF document/page handles immediately on close or target switch.

**Non-Goals:**
- PDF text selection, full-text search, link clicking, annotations, or password entry prompts.
- Continuous multi-page scroll or pre-rendering / caching multiple PDF pages in memory.
- Legacy pre-PNG `.icns` bitmap codec decoding (`is32`/`il32`/`it32`, JPEG 2000 `ic08`/`ic09`) beyond what Rune's `ImageCache` supports.

## Decisions

### 1. Reuse `ImageCache` directly for `.icns`
- **Decision**: Move `"icns"` from `classify_unsupported_binary_extension` to `classify_image_extension` with kind label `"macOS Icon"`.
- **Rationale**: `ImageCache::file_scaled_with_limits` already sniffs the `icns` magic header, extracts the largest PNG representation under `ImageLimits`, handles ICC color profiles, and surfaces legacy/corrupt ICNS failures as `ImageStatus::Error`, which `preview_image_body` already routes to `preview_metadata_body` with a concise error note.
- **Alternative considered**: Adding a custom ICNS parser crate to support legacy RLE/JPEG2000 icons. Rejected because almost all modern macOS `.icns` files use PNG representations and extra dependencies are unjustified.

### 2. Bounded initial PDF open + page 0 rasterization via existing `preview_loader`
- **Decision**: Add `PreviewKind::Pdf { kind_label: &'static str }` and `PreviewPayload::Pdf(Box<PdfLoaded>)` (boxed to avoid `clippy::large_enum_variant`). In `load_pdf_preview` (running on `preview_loader`'s worker):
  1. Stat the file first; if `meta.len() > PdfPreview::MAX_INPUT_BYTES as u64` (64 MiB), return a `MetadataPreview` fallback immediately without reading the file.
  2. Read the file bytes, construct `Arc<PdfPreview>` via `PdfPreview::open(Arc::from(bytes))`, and rasterize page `0` at `PDF_PREVIEW_MAX_EDGE_PX = 1920` (matching `IMAGE_PREVIEW_MAX_PT * IMAGE_DECODE_SCALE = 960 * 2.0`).
  3. On `PdfPreviewError` (e.g., `InvalidPdf`, `TooLarge`, `InvalidDimensions`, `RenderFailed`, `Unsupported`), map to a clear user-facing note on `MetadataPreview`.
- **Rationale**: Reuses the existing debounced `Latest<PreviewOutcome>` cancellation path so rapid cursor movement across PDF files in a directory never triggers wasted CoreGraphics opens. Keeping initial page-0 rasterization inside the same off-thread task avoids an extra round-trip before the first page appears.
- **Alternative considered**: Opening `PdfPreview` on the UI thread or reading full bytes before checking size. Rejected to keep UI latency zero and avoid transient 64+ MiB allocations.

### 3. Dedicated `Latest<PdfPageOutcome>` for on-demand page turns
- **Decision**: Add `pdf_page_loader: Latest<PdfPageOutcome>` (no debounce, sharing Rune's `Waker` via `attach_waker`) on `AppState`. Store `PdfDocumentPreview` inside `PreviewContent::Pdf`:
  - `doc: Option<Arc<PdfPreview>>` (`None` allowed for deterministic headless scenes/tests without an underlying PDF file).
  - `page_count: usize`, `page_index: usize` (0-based), `page_image: Option<Image>`, `page_status: PdfPageStatus` (`Ready([u32; 2])`, `Loading`, `Error(String)`), `fallback_meta: MetadataPreview`.
  - When turning to `target_page`: update `page_index = target_page`, mark `page_status = PdfPageStatus::Loading` (retaining the previous `page_image` softly or showing loading state while the new page renders — specifically keep `page_status = Loading` so the indicator updates immediately while keeping the layout stable), and spawn on `pdf_page_loader` with `Arc::clone(&doc)` and the current `source_path` + `revision` token so stale completions are ignored.
  - When `PdfPageOutcome` arrives: upload straight-alpha RGBA8 bytes via `ImageCache::rgba(page.width, page.height, page.rgba)` and replace `page_image` (dropping the previous page's `Image` handle immediately). Observe readiness in `poll_image_readiness` just like `PreviewContent::Image` so mipmap build wakes one final redraw and then settles to zero idle redraws.
- **Rationale**: `Latest` gives automatic latest-wins cancellation when stepping rapidly through a 200-page PDF, keeps `doc` alive only while that PDF is previewed, and ensures at most one rasterized page texture exists at a time.
- **Alternative considered**: Caching recently visited pages in an LRU map. Rejected to keep memory minimal; CoreGraphics single-page rasterization at 1920 px takes a few milliseconds on Apple Silicon.

### 4. Non-conflicting page navigation UI and keybindings
- **Decision**:
  - Show a compact footer bar inside `preview_pdf_body` with `◀ Prev` button, `Page N / M` status label (plus pixel dimensions when single-page or alongside page indicator), and `Next ▶` button when `page_count > 1` (for single-page PDFs, show a compact `Page 1 / 1` caption without disabled navigation buttons).
  - Bind unmodified `Key::Left` / `Key::Right` in `AppState::handle_key` strictly when `self.preview` holds `PreviewContent::Pdf` with `page_count > 1` (after inline editor, popover, and dialog guards).
  - Keep `ArrowUp`/`ArrowDown`/`PageUp`/`PageDown`/`Home`/`End` bound to active-pane file navigation so users can still browse files while Quick Look is open.
- **Rationale**: `Key::Left` and `Key::Right` are currently unbound in pane navigation, require no modifier gymnastics, and never conflict with type-ahead text search or directory cursor movement.

### 5. Deterministic headless testing
- **Decision**:
  - Unit tests in `src/preview.rs` construct a minimal valid multi-page in-memory PDF (using a small pure-Rust helper emitting a valid 2-page PDF 1.4 byte stream) to test real `PdfPreview` opening, page count, page 0 and page 1 rasterization, oversized-file pre-check, corrupt/non-PDF fallback, and `.icns` classification.
  - Headless scene `preview-pdf` in `src/main.rs` constructs a deterministic multi-page `PdfDocumentPreview` rendered with `ImageCache::rgba` (or rasterized from the minimal PDF fixture) so `--tree` and `--snap` verify layout, pagination bar, subtitle (`PDF document • 2 pages`), and `at-rest frames 0`.

## Risks / Trade-offs

- **[Risk] Legacy `.icns` files using non-PNG codecs (RLE `is32`/`il32` or JPEG 2000 `ic08`) fail decode in `ImageCache`** → **Mitigation**: `ImageStatus::Error` cleanly falls back to `MetadataPreview` with the decode error note; no crash or hang.
- **[Risk] Very complex vector PDF pages take longer to rasterize in CoreGraphics** → **Mitigation**: Rasterization runs strictly off the UI thread via `Latest`, with `PDF_PREVIEW_MAX_EDGE_PX = 1920` capping pixel work; switching files or stepping pages cancels/discards superseded results without blocking input.
- **[Risk] Holding `Arc<PdfPreview>` retains the raw PDF bytes (up to 64 MiB) while that specific PDF is being previewed** → **Mitigation**: `Arc<PdfPreview>` is owned solely by `PreviewContent::Pdf` and dropped immediately on `close_preview`, target switch, or pane navigation; `pdf_page_loader.cancel()` drops any in-flight worker reference as well.
