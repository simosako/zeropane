# Proposal

## Why

Phase 1 (`zip-virtual-browsing`) lets users open and navigate inside local `.zip` archives as Midnight Commander-style read-only virtual directories, but leaves two essential workflows incomplete: users still cannot read text/code/Markdown/image contents inside an archive via Quick Look without extracting the entire archive first, and cannot selectively copy individual files or virtual folders out of an archive to the opposite pane (`F5`, drag-and-drop, or `⌘C`→`⌘V`). Adding bounded, pure-Rust streaming decompression via the already-vendored `rune-deflate` crate completes the Midnight Commander virtual `.zip` workflow while keeping zeropane fast, `#![deny(unsafe_code)]`, and zero-temp-file lightweight.

## What Changes

- **Pure-Rust bounded streaming ZIP payload decompression** (reusing `rune-deflate`, already present in `Cargo.lock` from `simosako/rune`):
  - Seek directly to each entry's Local File Header using the Central Directory offsets captured in `src/zip_index.rs` / `src/zip_fs.rs`.
  - Support `Store` (method `0`) and `Deflate` (method `8`) streams with incremental IEEE 802.3 CRC-32 verification, strict decompressed byte-limit enforcement against ZIP bombs, and clear non-crashing errors for encrypted entries or unsupported compression methods (such as Deflate64, BZip2, LZMA, or Zstd).
- **Bounded in-memory Quick Look content previews inside virtual `.zip` panes**:
  - Decompress eligible regular files off the UI thread with short debounce and cooperative cancellation:
    - UTF-8 text, syntax-highlighted source code, rendered Markdown (with `Source` toggle and zero external/archive image fetches), standalone Mermaid (with `Source` toggle), Diff/Patch (`Unified`/`Split` toggle), and ANSI logs up to `256 KiB` (stopping decompression early at `256 KiB + 1` bytes with a truncation banner, `Wrap` `⌥Z`, and automatic metadata fallback on NUL bytes or invalid UTF-8).
    - Supported images (PNG, JPEG, GIF, WebP, BMP, ICO, ICNS, SVG, SVGZ) up to `4 MiB`, decoded purely in memory via `ImageCache` (first frame only for animated images, zero temporary files on disk), skipping decompression upfront when Central Directory uncompressed size exceeds `4 MiB`.
  - Keep virtual directories, `..`, symbolic links, encrypted entries, unsupported compression methods, PDF, video, audio, nested `.zip` files, and binary/unsupported files on instant zero-decompression archive metadata cards with clear explanatory notes.
- **Copy-only selective extraction out of virtual `.zip` panes**:
  - Enable `F5` (`Copy to Opposite Pane`), in-app drag-and-drop (always resolving to Copy with `+` badge, never handing off to external macOS `drag_out`), and `⌘C` → `⌘V` (via a generalized in-memory virtual clipboard that yields to newer local macOS clipboard file URLs) for single or multi-selected files and virtual folders into either a **local** or **remote SSH** destination pane.
  - Stream extracted regular files directly to local disk or over SFTP (`RemoteFsBackend::upload_reader`) with bounded buffers and zero local staging temp files, preserving relative folder hierarchies, safe POSIX mode bits (stripping setuid/setgid/sticky), best-effort modification timestamps, and safe intra-tree relative symbolic links while rejecting escaping/absolute symlink targets.
  - Reuse full inline conflict resolution (`Keep Both`, `Overwrite` via safe backup-swap staging, `Skip`, `Apply to All`, `Cancel`), delayed status-bar progress (`bytes_done / bytes_total` known immediately from Central Directory uncompressed sizes), and cooperative `Escape` / `Cancel` partial-output cleanup.
  - Keep `.zip` archives strictly read-only: refuse `F2`, `F6`, `F7`/`⇧⌘N`, `F8`/`⌘⌫`, `⌥⌘V` (Paste-Move from `.zip` clipboard), `Compress`, `Extract`, and all drops targeting a `.zip` pane.
- **UI chrome & context menu updates**:
  - Add `Copy to Opposite Pane` (`F5`) and `Copy` (`⌘C`) to single and multi-selection context menus inside `.zip` panes, update the `.zip` status bar hint to include `[F5] Copy`, and add a headless devtools scene (`zip-preview`) for visual verification.

## Capabilities

### New Capabilities
<!-- None: all new behaviors extend existing cohesive capabilities. -->

### Modified Capabilities
- `zip-virtual-browsing`: Add bounded streaming payload decompression and Copy-only selective extraction (files and virtual folders to local or remote SSH destinations via `F5`, in-app D&D, and `⌘C`→`⌘V`), and update read-only safety guards so selective extraction is permitted while archive-mutating actions remain strictly refused.
- `quick-look-preview`: Add bounded on-demand in-memory Quick Look previews (text/code/Markdown/Mermaid/Diff/ANSI up to `256 KiB` and images up to `4 MiB`) for virtual `.zip` entries, refining metadata fallback wording for non-previewable, encrypted, oversized, or unsupported `.zip` entries.
- `file-operations`: Extend context menus, in-app drag-and-drop initiation/resolution, and clipboard transfer semantics to support Copy-only extraction from virtual `.zip` panes while keeping `.zip` drop targets and move/paste-move operations refused.
- `dual-pane-workspace`: Update the bottom status bar shortcut hint for active virtual `.zip` panes to surface `[F5] Copy` alongside read-only navigation and Quick Look hints.

## Impact

- **Dependencies**: Promote `rune-deflate` (already in `Cargo.lock` from the pinned `simosako/rune` revision) to a direct dependency in `Cargo.toml` — zero new third-party crates, `#![forbid(unsafe_code)]`.
- **Core modules**:
  - New `src/zip_extract.rs` (bounded Local File Header validation, Store/Deflate streaming reader with CRC-32 + exact-length verification, prefix/image memory readers, safe local & remote SFTP selective extraction with conflict/progress/cancellation support).
  - Updated `src/zip_fs.rs` (helper to enumerate subtree entries and sum uncompressed bytes from `ZipArchiveIndex`).
  - Updated `src/ssh/session.rs` (add `RemoteFsBackend::upload_reader` sharing the existing pipelined SFTP write loop so `.zip` → SSH extraction streams with zero temp files).
  - Updated `src/remote_ops.rs` (dispatch `(Location::Zip(_), Location::Local(_) | Location::Ssh(_))` Copy transfers to `zip_extract`).
  - Updated `src/preview/mod.rs`, `src/preview/rich.rs`, and `src/app/preview.rs` (debounced cancellable off-thread `.zip` Quick Look loader reusing existing text/rich/image pipelines).
  - Updated `src/app/operations.rs`, `src/app/drag_drop.rs`, `src/app/input.rs`, `src/app/mod.rs`, `src/ui/mod.rs`, `src/ui/pane.rs`, and `src/scenes.rs`.
- **Tests**: Unit tests in `src/zip_extract.rs`, `src/preview/tests.rs`, `src/app/tests/zip.rs`, and headless Rune `--snap` / `--tree` verification.
