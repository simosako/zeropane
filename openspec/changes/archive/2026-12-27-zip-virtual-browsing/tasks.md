# Tasks

## 1. `Location::Zip` Model & Central Directory Metadata

- [x] 1.1 Add `ZipPath` and `Location::Zip(ZipPath)` to `src/location.rs` (including normalization, parent-location resolution returning to `Location::Local` at archive root, display/editor/POSIX path formatting, and ancestor/descendant helpers) and verify unit tests cover root, nested subdirectories, `..` ascent, and path formatting (`cargo test location::`).
- [x] 1.2 Extend `src/zip_index.rs` to parse `compression_method`, `crc32`, `local_header_offset` (including ZIP64 and SFX offset delta), Extended Timestamp (`0x5455`) / MS-DOS modification time, `unix_mode`, and `is_symlink` without breaking existing `inspect_zip_precheck` or Quick Look archive preview callers, and verify unit tests cover standard ZIP, ZIP64, SFX, symlinks, and timestamps (`cargo test zip_index::`).

## 2. Virtual ZIP Filesystem & Bounded Index Cache

- [x] 2.1 Create `src/zip_fs.rs` (`#![deny(unsafe_code)]`) implementing safe archive path normalization (converting `\` to `/`, stripping leading `./`/`/`, rejecting `..` segments and NUL bytes), missing intermediate directory synthesis, virtual `DirListing` generation under the `16 MiB` CD / `100,000` entry bounds, and `ZipIndexCache` (at most 2 active archives keyed by `(archive_path, len, mtime)` with explicit eviction). Verify unit tests cover synthesized folders, traversal rejection, duplicate entries, symlinks, `__MACOSX`, empty/encrypted archives, truncation caps, and cache fingerprint invalidation (`cargo test zip_fs::`).

## 3. Navigation, FSEvents Watching & Cache Lifecycle

- [x] 3.1 Wire `Location::Zip` through `PaneState`, `AppState` navigation (`enter_zip_archive`, `navigate_pane`, `navigate_parent`, `go_back`/`go_forward`, `refresh_pane`, and `reconcile_zip_caches`), and local `.zip` activation (`Return` / double-click entering valid archives off the UI thread while keeping corrupt/invalid archives on the current directory with a concise error notice, and opening Quick Look for in-archive files and nested/remote `.zip` files). Verify automated app tests cover enter, subfolder descent, `..` exit with `.zip` re-selection, history, sorting, quick filter, type-ahead, and corrupt archive handling (`cargo test zip`).
- [x] 3.2 Extend inline direct path navigation (`⇧⌘G` / `⌘L`) and `Copy Path` (`⌥⌘C`) in `src/app/navigation.rs` and `src/app/external.rs` for `Location::Zip` (prefilling `<archive>/<inner_path>`, navigating archive-relative/absolute subdirs or escaping to local/`ssh://` targets, and copying plain-text `<archive>/<inner_path>` paths), and verify unit/app tests pass.
- [x] 3.3 Extend `src/watcher.rs` and `AppState::sync_directory_watcher` / standby (`⌘W`) / quit (`⌘Q`) lifecycle to watch the enclosing parent local directory of open `.zip` panes, no-op on unrelated sibling changes when `(len, mtime)` is unchanged, reload on archive modification, surface recoverable errors on archive deletion, and evict unused `ZipIndexCache` entries on exit/standby/quit. Verify watcher and lifecycle tests pass.

## 4. Read-Only Safety Guards, Context Menus & Quick Look Metadata

- [x] 4.1 Enforce Phase 1 read-only safety guards for `Location::Zip` panes across `src/app/operations.rs`, `src/app/drag_drop.rs`, `src/app/bookmarks.rs`, `src/app/external.rs`, `src/app/dir_size.rs`, and `src/state_store.rs` (refusing `F2`, `F5`, `F6`, `F7`/`⇧⌘N`, `F8`/`⌘⌫`, `⌘C`/`⌘V`/`⌥⌘V`, `Compress`/`Extract`, `⌘D`, `⌃⌘T`, `⌥⌘R`, `⌃⌘S`, in-app/external drops onto `.zip` panes, drag initiation from `.zip` panes, and `.zip` startup persistence), and verify automated guard tests confirm zero disk mutation and clear feedback.
- [x] 4.2 Update native context menus in `src/app/input.rs` to add `Open with Default App` alongside `Open`, `Quick Look`, and `Extract` on local `.zip` rows, and expose only supported Phase 1 read-only actions (`Open` for virtual folders, `Quick Look`, `Copy Path` / `Copy N Paths` / `Copy Folder Path`, `Open Parent Folder` / `Exit Archive`, `Refresh`, `Show Hidden Files`, `Sort By`) inside `.zip` panes. Verify headless popup menu tests pass.
- [x] 4.3 Implement immediate zero-decompression Quick Look metadata previews for `Location::Zip` entries in `src/preview/mod.rs` and `src/app/preview.rs` (displaying kind, uncompressed size, packed size, compression method, encryption status, modified time, permissions when present, and archive-relative location without spawning recursive size jobs or `QLThumbnailGenerator`), and verify Quick Look preview tests pass.

## 5. UI Chrome, Devtools Scene & Full Verification

- [x] 5.1 Render the `[ZIP] <archive.zip>` pane header badge + internal path in `src/ui/pane.rs`, show read-only shortcut hints in the bottom status bar in `src/ui/mod.rs`, add a deterministic `zip-browsing` devtools scene in `src/scenes.rs`, and verify headless `--tree` / `--snap` inspection (`cargo run --features devtools -- --scene zip-browsing --tree`).
- [x] 5.2 Run full quality gates (`cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`), update any existing tests affected by the intentional `.zip` `Return`/double-click behavior change, and verify headless snapshot inspection produces clean layout with zero idle redraws.
