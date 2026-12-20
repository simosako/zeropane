# Proposal

## Why

PDF documents (`.pdf`) and macOS application icon bundles (`.icns`) are among the most common everyday files on macOS, yet Quick Look in zeropane currently falls back to metadata-only cards for both. Rune already ships and links macOS CoreGraphics PDF rasterization (`rune::PdfPreview`) and modern PNG-backed `.icns` decoding (`rune::ImageCache`) in its default feature set, so zeropane can deliver fast, native Quick Look previews for both formats with zero new crate dependencies and `#![forbid(unsafe_code)]`.

## What Changes

- Route `.icns` files (case-insensitive) to the existing bounded, off-UI-thread `ImageCache` image preview pipeline with kind label `macOS Icon`, falling back cleanly to metadata on malformed or legacy non-PNG `.icns` files.
- Add bounded, off-UI-thread PDF document preview for `.pdf` files (case-insensitive) powered by Rune's `PdfPreview` (macOS CoreGraphics `CGPDFDocument` / `CGBitmapContext`):
  - Pre-check file size against Rune's 64 MiB PDF limit before reading into memory so oversized PDFs fall back immediately without memory spikes.
  - Open the PDF off the UI thread and rasterize only the currently viewed page on demand at a display-bounded resolution (`max_edge_px = 1920`), showing total page count in the Quick Look subtitle (e.g., `420 KB • PDF document • 12 pages`).
  - Provide compact pagination controls (`Prev` / `Next` buttons and `Page N / M` indicator) for multi-page PDFs along with non-conflicting keyboard page turning (`←` / `→`) while Quick Look is active and no inline editor or modal dialog holds focus.
  - Use latest-wins cancellation for both initial document loads and on-demand page turns so rapid cursor traversal or rapid page stepping never stalls input or applies stale pages.
  - Retain only the currently rendered page image in memory and release both the `PdfPreview` handle and page texture promptly on close or target switch, preserving zero idle CPU/GPU redraws once settled.
  - Fall back gracefully to the structured metadata view with a concise explanation for oversized (> 64 MiB), password-locked, corrupt, zero-page, or non-PDF files.
- Add a deterministic headless `preview-pdf` scene for visual and at-rest zero-redraw verification via Rune's `--tree` and `--snap`.

## Capabilities

### New Capabilities
<!-- None; this extends the existing Quick Look preview capability. -->

### Modified Capabilities
- `quick-look-preview`: Expand supported image formats to include `.icns`, add bounded on-demand PDF document preview with page navigation, update preview header subtitle/Wrap-toggle/metadata-fallback/release requirements accordingly.

## Impact

- **Code**: `src/preview.rs` (classification, bounded PDF loader, `PdfPreviewState` / `PdfLoaded` / `PdfPageOutcome`), `src/app.rs` (on-demand PDF page loader `Latest<PdfPageOutcome>`, page navigation actions, `Left`/`Right` keyboard routing, readiness polling, and cleanup), `src/ui.rs` (`preview_pdf_body`, pagination controls, subtitle formatting), `src/main.rs` (`preview-pdf` headless scene).
- **Dependencies**: None. Zero new crates or feature flags in `Cargo.toml`; `#![forbid(unsafe_code)]` remains enforced.
- **Performance & Memory**: Bounded to <= 64 MiB input PDFs and one rasterized page texture (<= 1920 px long edge) at a time; zero background timers or idle redraws when settled.
