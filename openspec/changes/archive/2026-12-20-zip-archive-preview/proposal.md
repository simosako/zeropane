# Proposal

## Why

Previewing `.zip` archives in zeropane's Quick Look pane currently falls back to a generic metadata card, forcing users to open or extract an archive externally just to check what files it contains. Because ZIP archives store an uncompressed Central Directory at the end of the file, zeropane can provide fast, read-only archive inspection—showing entries, uncompressed/packed sizes, item counts, and encryption status—with zero new crate dependencies and minimal runtime overhead.

## What Changes

- Classify `.zip` files (case-insensitive) as previewable ZIP archives in Quick Look instead of unsupported binary metadata.
- Add a pure-Rust, read-only ZIP Central Directory reader (with ZIP64 support) that inspects archive contents off the UI thread without decompressing payloads or spawning external processes.
- Introduce a reusable `Archive` preview payload and virtualized list UI displaying a summary bar (entry count, total uncompressed size, savings ratio, encryption indicator), column headers (`Name`, `Size`, `Packed`), folder/file icons, and truncation notice for very large archives.
- Enforce strict memory and read bounds (capped entry count and Central Directory byte limit) and fall back gracefully to the existing metadata card with an error notice for corrupt, non-ZIP, or unsupported multi-disk archives.
- Keep scope strictly read-only for `.zip` archives (no extraction, no in-archive file preview, no non-`.zip` archive formats).

## Capabilities

### New Capabilities

<!-- None: ZIP archive inspection extends the existing Quick Look preview capability. -->

### Modified Capabilities

- `quick-look-preview`: Add bounded read-only ZIP archive contents preview (file listing, uncompressed and compressed sizes, summary counts, encryption indicators, empty and truncated states, and corrupt-archive fallback) and narrow the metadata fallback requirement so `.zip` files are previewed while other unsupported archive formats remain on metadata fallback.

## Impact

- **Code**: `src/preview.rs` (ZIP Central Directory/ZIP64 parser, `ArchivePreview` data model, classification and bounded off-thread loader), `src/app.rs` (`PreviewPayload::Archive` wiring), `src/ui.rs` (virtualized `preview_archive_body` renderer and header subtitle item count), `src/main.rs` (optional headless scene for visual/tree verification).
- **Dependencies**: None added (`Cargo.toml` and `Cargo.lock` unchanged; preserves `#![forbid(unsafe_code)]`).
- **Performance & Memory**: O(1) end-of-file seek plus bounded sequential Central Directory read off the UI thread; drops archive payload immediately on preview close/switch; zero idle polling or timers.
