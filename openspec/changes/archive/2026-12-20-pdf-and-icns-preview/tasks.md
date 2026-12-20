# Tasks

## 1. Classification and Off-Thread PDF & ICNS Loading (`src/preview.rs`)

- [x] 1.1 Route `.icns` (case-insensitive) in `classify_image_extension` to `PreviewKind::Image { kind_label: "macOS Icon" }` and remove `"icns"` and `"pdf"` from `classify_unsupported_binary_extension`; add `PreviewKind::Pdf { kind_label: &'static str }` routing `.pdf` (case-insensitive) to `"PDF document"`, and verify with unit tests in `src/preview.rs` covering `.icns`, `.ICNS`, `.pdf`, and `.PDF`.
- [x] 1.2 Add bounded PDF preview models (`PDF_PREVIEW_MAX_EDGE_PX = 1920`, `PdfPageStatus`, `PdfLoaded`, `PdfPageOutcome`, `PdfDocumentPreview`, `PreviewPayload::Pdf(Box<PdfLoaded>)`, `PreviewContent::Pdf(PdfDocumentPreview)`), update `PreviewState::subtitle` to append `1 page` / `<N> pages`, and implement `load_pdf_preview` + `rasterize_pdf_page` with pre-read 64 MiB metadata check and clean `MetadataPreview` fallback notes on oversized, corrupt, password-locked, or non-PDF inputs; verify with unit tests using a minimal multi-page PDF fixture in `src/preview.rs`.

## 2. Application State, On-Demand Pagination, and Cleanup (`src/app.rs`)

- [x] 2.1 Add `pdf_page_loader: Latest<PdfPageOutcome>` to `AppState`, connect its waker in `attach_waker`, drain completed page renders in `poll` (`apply_pdf_page_outcome`), handle `PreviewPayload::Pdf` in `apply_preview_outcome` (uploading the rasterized page via `ImageCache::rgba`), and observe PDF page image readiness in `poll_image_readiness` so mipmap completion settles to zero idle redraws; verify with unit tests in `src/app.rs`.
- [x] 2.2 Implement `pdf_prev_page` / `pdf_next_page` (clamped to `0..page_count`, spawning off-thread rasterization with `Arc::clone(&doc)` and latest-wins cancellation), wire unmodified `Key::Left` / `Key::Right` in `AppState::handle_key` strictly when a multi-page PDF preview is active and no inline editor/popover/dialog has focus, and cancel `pdf_page_loader` on `close_preview` and preview target switches; verify with unit tests covering page clamping, stale outcome discard, keyboard guard priority, and payload release.

## 3. Quick Look PDF UI and Headless Scene (`src/ui.rs`, `src/main.rs`)

- [x] 3.1 Implement `preview_pdf_body` in `src/ui.rs` displaying the aspect-fitted PDF page image (with paper border/rounding), loading/error states, and a compact pagination bar (`◀ Prev`, `Page N / M`, `Next ▶` when `page_count > 1`; compact `Page 1 / 1` caption for single-page PDFs), keeping the `Wrap` header button hidden for PDF previews; verify with headless UI tests in `src/ui.rs`.
- [x] 3.2 Add a deterministic `preview-pdf` headless scene in `src/main.rs` showcasing a multi-page PDF preview with pagination controls and subtitle, and verify layout, accessibility tree, and `at-rest frames 0` via Rune `--tree` and `--snap`.

## 4. End-to-End Verification

- [x] 4.1 Run `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`, and `codegraph sync`, confirming all checks pass cleanly with zero new dependencies in `Cargo.toml` and zero warnings.
