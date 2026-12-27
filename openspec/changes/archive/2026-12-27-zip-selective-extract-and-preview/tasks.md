# Tasks

## 1. Dependency & Pure-Rust Streaming ZIP Payload Reader

- [x] 1.1 Add `rune-deflate` (pinned to the existing `simosako/rune` revision already in `Cargo.lock`) as a direct dependency in `Cargo.toml` and verify `cargo check --all-targets` succeeds with zero new crates added.
- [x] 1.2 Add `ZipArchiveIndex::collect_subtree` in `src/zip_fs.rs` returning ordered relative subtree entries and exact total uncompressed bytes for a file or virtual folder, plus unit tests covering files, nested folders, empty folders, and missing paths (`cargo test zip_fs`).
- [x] 1.3 Create `src/zip_extract.rs` (`#![deny(unsafe_code)]`) implementing Local File Header signature/offset validation, bounded `Store` (`0`) and `Deflate` (`8`) streaming readers using `rune_deflate::Decoder::with_limit` and incremental `Crc32`, prefix reads (`256 KiB + 1` early stop), bounded full-image reads (`4 MiB` cap), and symlink target safety validation (`is_safe_relative_symlink`), verified by unit tests covering Store, Deflate, CRC mismatch, ZIP-bomb output cap enforcement, encrypted entries, unsupported compression methods, and escaping symlinks (`cargo test zip_extract`).

## 2. Bounded In-Memory Quick Look Previews for Virtual `.zip` Entries

- [x] 2.1 Generalize bounded-bytes text/rich preview building in `src/preview/rich.rs` and add `is_zip_preview_decompressible`, `is_zip_oversized_image`, and `load_zip_entry_preview` in `src/preview/mod.rs` (handling UTF-8 text, syntax-highlighted code, rendered Markdown with `Source` toggle and zero relative image lookups, Mermaid, Diff, ANSI log up to `256 KiB`, images up to `4 MiB` via `PreviewPayload::StartImageBytes`, and archive metadata fallback for encrypted/unsupported/oversized/binary/corrupt/directory/symlink/PDF/media/nested-`.zip` entries), verified by unit tests in `src/preview/tests.rs` (`cargo test preview::`).
- [x] 2.2 Wire debounced (`35 ms`), generation-fenced, cooperatively cancellable off-thread `.zip` Quick Look loading and teardown in `src/app/preview.rs` and `src/app/mod.rs` (revalidating `(len, mtime)` via `zip_cache`, cancelling on cursor move/close/navigation/standby/quit, and ensuring zero idle redraws once settled), verified by headless app preview tests in `src/app/tests/zip.rs` (`cargo test app::tests::zip`).

## 3. Selective Copy-Only Extraction (`.zip` → Local & Remote SSH)

- [x] 3.1 Add `RemoteFsBackend::upload_reader` to `src/ssh/session.rs` (refactoring `SshSessionManager::upload_file` and test mock backends to delegate to `upload_reader`) so streaming SFTP uploads require zero local temporary files, verified by existing SSH transfer tests (`cargo test ssh`).
- [x] 3.2 Implement `extract_zip_to_local` and `extract_zip_to_remote` in `src/zip_extract.rs` and dispatch `(Location::Zip(_), Location::Local(_) | Location::Ssh(_))` Copy transfers in `src/remote_ops.rs` (passing `zip_cache` from `src/app/operations.rs`), supporting single files, recursive virtual folders, safe permission masking (`& 0o777`), best-effort mtime preservation, safe intra-tree symlinks, inline conflict resolution (`Keep Both`, staged backup-swap `Overwrite`), determinate byte progress, and cooperative cancellation with partial-output cleanup, verified by unit tests in `src/zip_extract.rs` and `src/remote_ops.rs` (`cargo test zip_extract` and `cargo test remote_ops`).

## 4. App Workflows, Clipboard, Drag-and-Drop, and UI Chrome

- [x] 4.1 Enable `F5` (`Copy to Opposite Pane`) from `.zip` panes to readable local or remote SSH opposite panes in `src/app/operations.rs` (while keeping `F6`, `F2`, `F7`, `F8`/`⌘⌫`, `Compress`, `Extract`, and drops/copies targeting `.zip` panes refused) and generalize `RemoteClipboardState` into `InternalClipboard` supporting `⌘C` in `.zip` panes + `⌘V` copy-extraction into local/SSH panes while refusing `⌥⌘V` paste-move, verified by tests in `src/app/tests/zip.rs`.
- [x] 4.2 Enable Copy-only in-app drag-and-drop initiation out of `.zip` panes (single and multi-selection, excluding `..`) in `src/app/drag_drop.rs` and `src/ui/mod.rs`, unconditionally resolving `.zip` drags to `TransferKind::Copy` (`+` badge, ignoring `⌘` override, Copy-only status hint, never handing off to external macOS `drag_out`, and rejecting `.zip` drop targets), verified by drag-and-drop tests in `src/app/tests/zip.rs` and `src/app/tests/drag_drop.rs`.
- [x] 4.3 Update `.zip` single/multi-selection context menus (`Copy to Opposite Pane` and `Copy`) and pane background context menu (`Paste` enabled / `Move Items Here` disabled for `.zip` clipboard) in `src/app/input.rs`, update `ZIP_STATUS_SHORTCUT_HINTS` in `src/ui/mod.rs` to include `[F5] Copy`, and add a deterministic `zip-preview` devtools scene in `src/scenes.rs`, verified by menu/UI tests (`cargo test app::tests::zip` and `cargo test ui::tests`).

## 5. Cross-Cutting Verification

- [x] 5.1 Run `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, and `cargo test`, confirming zero warnings and all tests pass.
- [x] 5.2 Verify `zip-browsing` and `zip-preview` scenes headlessly with `cargo run --features devtools -- --scene zip-browsing --tree` and `--scene zip-preview --snap ...` (inspecting rendered PNG output) and run `codegraph sync`.
