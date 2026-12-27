# Proposal

## Why

Inspecting or navigating a nested `.zip` archive in `zeropane` currently requires either reading a flat Quick Look list (without subfolder navigation) or extracting the entire archive to disk via `Extract` or macOS Archive Utility. Adding Midnight Commander-style read-only virtual `.zip` browsing lets users enter local `.zip` archives directly inside either pane, explore subdirectories using existing navigation, sorting, filtering, and history workflows, and establish the `Location::Zip` foundation for follow-up selective extraction and in-archive Quick Look previews.

## What Changes

- **BREAKING**: Pressing `Return` or double-clicking a local `.zip` file now opens it inside the active pane as a read-only virtual directory instead of launching macOS native `open_path` (Archive Utility). Full archive extraction remains available via `Extract` (context menu / `File -> Extract`), and native macOS launching remains available via `Open with Default App` in the local `.zip` context menu.
- Extend `Location` with a `Zip` variant (`ZipPath { archive: PathBuf, inner_path: String }`) supporting local single-layer `.zip` archives (nested `.zip`-inside-`.zip` and remote SSH `.zip` archives remain out of scope).
- Extend the shared pure-Rust ZIP/ZIP64 Central Directory parser (`src/zip_index.rs`) to capture entry metadata needed for virtual browsing and future selective extraction (`compression_method`, `crc32`, `local_header_offset`, modification timestamps, and POSIX/DOS mode bits).
- Introduce a bounded virtual archive filesystem module (`src/zip_fs.rs`) that normalizes archive paths safely (rejecting `..` traversal and NUL bytes, synthesizing missing intermediate directories, handling symlinks safely without dereferencing), serves virtual directory listings off the UI thread, and caches up to two open archive indexes keyed by `(archive_path, file_len, mtime)` for instant subfolder navigation.
- Render a compact `[ZIP] <archive.zip>` pane header badge alongside the internal path (`/` or `/sub/dir`), support ascending from the archive root (`..` / `Backspace` / `⌘↑`) back to the enclosing local folder with the `.zip` file re-selected, and integrate with per-pane history (`⌘[` / `⌘]`), sorting, quick filter (`⌘F`), type-ahead, multi-selection, inline path jump, `Copy Path` (`⌥⌘C`), and FSEvents change detection on the archive's parent directory.
- Open opposite-pane Quick Look (zero-decompression metadata view in this change; bounded content preview follows in Change 2) when pressing `Return`, double-clicking, or pressing `Space` on entries inside a `.zip` pane.
- Enforce strict read-only safety guards inside `.zip` panes across keyboard shortcuts, macOS menus, context menus, clipboard paste, bookmarks (`⌘D`), startup persistence, and drag-and-drop targets (selective copy-out via `F5` / D&D / `⌘C`→`⌘V` follows in Change 2).

## Capabilities

### New Capabilities
- `zip-virtual-browsing`: Read-only local `.zip` virtual directory browsing, safe Central Directory indexing and bounded caching, virtual navigation lifecycle, archive-change invalidation, and Phase 1 read-only safety guards.

### Modified Capabilities
- `directory-browsing`: Update pane header presentation, `Return`/double-click activation for local `.zip` files and in-archive entries, inline path jump behavior, context menus for local `.zip` rows and `.zip` panes, `Copy Path` formatting, and FSEvents watching for open `.zip` archives.
- `file-operations`: Supersede the `Enter`/double-click native `open_path` requirement on local `.zip` files so `Return`/double-click enters virtual `.zip` browsing while keeping `Extract` and `Open with Default App` intact.
- `dual-pane-workspace`: Update bottom status bar read-only shortcut hints for `.zip` panes and release cached `.zip` archive indexes on window-closed standby (`⌘W`) and quit (`⌘Q`).
- `quick-look-preview`: Render immediate zero-decompression archive-entry metadata (including uncompressed/packed size, compression method, and encryption status) when previewing entries inside a `.zip` pane without invoking recursive directory size calculations or macOS `QLThumbnailGenerator`.

## Impact

- **Core modules**: `src/location.rs`, `src/zip_index.rs`, new `src/zip_fs.rs`, `src/fs.rs`, `src/pane.rs`, `src/watcher.rs`.
- **App & UI orchestration**: `src/app/{mod,navigation,input,operations,preview,drag_drop,bookmarks,external,dir_size}.rs`, `src/ui/{mod,pane,preview}.rs`, `src/preview/mod.rs`, `src/scenes.rs`.
- **Dependencies**: Zero new crates; pure Rust under `#![deny(unsafe_code)]`.
- **Follow-up change**: Change 2 (`zip-selective-extract-and-preview`) will build directly on `Location::Zip`, `src/zip_index.rs`, and `src/zip_fs.rs` to add `rune-deflate` streaming extraction (`F5`, in-app D&D, `⌘C`→`⌘V` to local panes) and bounded in-memory Quick Look previews for text and images inside `.zip` archives.
