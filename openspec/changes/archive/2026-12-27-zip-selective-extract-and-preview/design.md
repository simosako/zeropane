# Design

## Context

Phase 1 (`zip-virtual-browsing`) already established:
- `Location::Zip(ZipPath)` across `PaneState`, history, selection, sorting, filtering, inline path jump, and FSEvents invalidation.
- `src/zip_index.rs` capturing `compression_method`, `crc32`, `local_header_offset` (resolved with ZIP64 + `sfx_delta`), `modified`, `unix_mode`, `is_symlink`, `encrypted`, `compressed_size`, and `uncompressed_size` in a single Central Directory pass.
- `src/zip_fs.rs` building the normalized, traversal-safe `ZipArchiveIndex` cached in a 2-slot `(archive, len, mtime)`-validated `ZipIndexCache`.
- Remote SSH Quick Look (`src/app/preview.rs`, `src/preview/mod.rs`, `src/preview/rich.rs`) and location-generic transfers (`src/remote_ops.rs`) demonstrating bounded in-memory preview rendering (`256 KiB` text/rich, `4 MiB` image via `PreviewPayload::StartImageBytes`), cancellable debounced background workers, inline conflict resolution, delayed progress bars, and zero idle redraws.
- `rune-deflate` already exists in `Cargo.lock` (from the pinned `simosako/rune` commit `cf087c851089ccf917f06abc00e52ad65081e5ac`): `#![forbid(unsafe_code)]`, zero third-party dependencies, providing streaming `Decoder::with_limit(reader, Format::Raw, max_output_bytes)` (32 KiB sliding window) and incremental IEEE 802.3 `Crc32`.

See `proposal.md` for user motivation and capability scope. This design specifies how to layer pure-Rust streaming payload decompression, bounded in-memory Quick Look previews, and Copy-only selective extraction (`.zip` → Local and `.zip` → Remote SSH) onto this foundation.

## Goals / Non-Goals

**Goals:**
- Reuse `rune-deflate` directly from `Cargo.toml` with zero new third-party crates and `#![deny(unsafe_code)]`.
- Stream decompression in bounded memory (32–64 KiB buffers) with strict Local File Header validation, exact uncompressed-length and CRC-32 verification, ZIP-bomb caps, and cooperative cancellation.
- Deliver instant-feel, bounded in-memory Quick Look previews inside `.zip` panes (`256 KiB` text/code/Markdown/Mermaid/Diff/ANSI with early stop, `4 MiB` images decoded purely in memory with zero temp files).
- Support single and batch Copy-only selective extraction of files and virtual folders out of `.zip` panes via `F5`, in-app drag-and-drop, and `⌘C` → `⌘V` to both local and remote SSH destinations with full conflict resolution (`Keep Both`, `Overwrite` backup-swap staging, `Skip`, `Apply to All`, `Cancel`), determinate progress, and partial-artifact cleanup on cancellation.

**Non-Goals:**
- In-place archive mutation (renaming, deleting, creating folders, or writing/pasting/dropping into `.zip` archives).
- Password-protected decryption (Traditional PKWARE or WinZip AES) or non-standard compression methods beyond `Store` (`0`) and `Deflate` (`8`).
- In-archive Quick Look for PDF, video, audio, nested `.zip` archives, or macOS `QLThumbnailGenerator` thumbnails.
- External macOS Finder `drag_out` handoff from `.zip` panes (entries have no standalone local file URL until extracted).
- Pushing selective `.zip` extraction onto the `⌘Z` undo stack (consistent with regular Copy and full `.zip` Extract, only clearing redo history for local destinations).

## Decisions

### 1. Promote `rune-deflate` to a Direct Dependency (`Cargo.toml`)
Add:
```toml
rune-deflate = { git = "https://github.com/simosako/rune", rev = "cf087c851089ccf917f06abc00e52ad65081e5ac" }
```
- **Rationale**: `rune-deflate` is already compiled as a transitive dependency of `rune` at the exact pinned revision, enforces `#![forbid(unsafe_code)]`, and exposes both `Decoder::with_limit(..., Format::Raw, limit)` (bounded 32 KiB sliding window + 8 KiB input buffer) and slicing-by-8 `Crc32`.
- **Alternative considered**: Adding `flate2` + `crc32fast` or `zip` crate from crates.io. Rejected because it duplicates code already in `Cargo.lock`, increases binary size and compile time, and brings extra transitive dependencies.

### 2. Bounded Local File Header & Streaming Payload Reader (`src/zip_extract.rs`)
Create `src/zip_extract.rs` (`#![deny(unsafe_code)]`) owning all payload reading and selective extraction logic:
- **Local File Header validation (`open_entry_stream`)**:
  - Seek to `node.local_header_offset`, read the fixed 30-byte Local File Header, verify signature `0x0403_4b50` (`ZIP_LOCAL_HEADER_SIG`), extract `local_name_len` (+26) and `local_extra_len` (+28), and seek past `30 + local_name_len + local_extra_len` to the payload start.
  - Guard against out-of-bounds offsets (verify `payload_start + node.compressed_size <= file_len`) before reading.
  - Check `node.encrypted` first → return `ZipPayloadError::Encrypted`.
  - Dispatch on `node.compression_method`:
    - `0` (`Store`): validate `node.compressed_size == node.uncompressed_size`, wrap `file.take(node.compressed_size)`.
    - `8` (`Deflate`): wrap `file.take(node.compressed_size)` in `rune_deflate::Decoder::with_limit(limited, Format::Raw, max_output_bytes)`.
    - Any other method → return `ZipPayloadError::UnsupportedMethod(method)` with human-readable name from `zip_index::compression_method_name(method)`.
- **ZIP-bomb & integrity enforcement**:
  - **Full reads** (selective file extraction and full image preview):
    - Set `max_output_bytes = node.uncompressed_size.min(hard_cap)` (for `Deflate`, pass `node.uncompressed_size.saturating_add(1)` capped to `usize::MAX` if needed, or read up to `uncompressed_size` and verify one extra read returns `0` — wait: `Decoder::with_limit(..., limit)` fails with `InvalidData` as soon as output exceeds `limit`!).
    - Wait: note `Decoder::with_limit` takes `usize` (on 64-bit macOS `usize == u64`). Passing `node.uncompressed_size as usize` ensures a lying ZIP header with `uncompressed_size = 100` and a 10 GB Deflate bomb aborts immediately after byte 100!
    - Compute streaming `rune_deflate::Crc32` over every emitted chunk.
    - At EOF, require `total_written == node.uncompressed_size` AND `crc.checksum() == node.crc32`.
  - **Prefix reads** (Quick Look text/rich up to `TEXT_PREVIEW_MAX_BYTES = 256 KiB`):
    - Set `Decoder::with_limit(limited, Format::Raw, TEXT_PREVIEW_MAX_BYTES + 1)`.
    - Read up to `TEXT_PREVIEW_MAX_BYTES + 1` bytes in 16 KiB chunks, checking `is_cancelled()` between chunks.
    - If `buf.len() > TEXT_PREVIEW_MAX_BYTES`: truncate to `TEXT_PREVIEW_MAX_BYTES`, mark `truncated = true`, and return immediately without inflating the rest of the entry!
    - If not truncated (entire entry fit within `256 KiB`): verify `total_read == node.uncompressed_size` and `crc.checksum() == node.crc32`, surfacing a clean integrity fallback notice on mismatch.
  - **Image reads** (Quick Look image up to `ZIP_IMAGE_PREVIEW_MAX_BYTES = 4 MiB`, matching `REMOTE_IMAGE_PREVIEW_MAX_BYTES`):
    - Reject upfront when `node.uncompressed_size > 4 MiB` before opening the archive file.
    - Stream-decompress with `max_output_bytes = min(node.uncompressed_size, 4 MiB)` and cancellation checks every 16 KiB, verify exact length and CRC-32, and return `PreviewPayload::StartImageBytes { bytes, is_svg, fallback_meta }` so Rune's `ImageCache` decodes purely in memory with zero temp files.

### 3. Virtual `.zip` Quick Look Lifecycle (`src/preview/mod.rs`, `src/preview/rich.rs`, `src/app/preview.rs`)
Mirror the proven `PendingRemotePreview` / `ActiveRemotePreviewJob` architecture with a lightweight zip preview pipeline (or generalize the debounced cancellable preview job on `AppState` to handle both remote SSH and virtual `.zip` entries, since only one opposite-pane Quick Look can be active at a time!):
- **Classification helper (`is_zip_preview_decompressible(entry, node)`)**:
  - Returns `false` (instant zero-decompression `PreviewState::zip_metadata`) for:
    - `entry.kind != EntryKind::File` (virtual dirs, `..`), `entry.is_symlink`
    - missing `node`, `node.encrypted`, `!matches!(node.compression_method, 0 | 8)`
    - `PreviewKind::Pdf | Video | Audio | Archive | Metadata`
    - `PreviewKind::Image` when `node.uncompressed_size > 4 MiB` (with explicit `"Archived image exceeds the 4 MiB quick preview limit — automatic preview decompression skipped."` note)
  - Returns `true` for unencrypted `Store`/`Deflate` regular files classified as `Code`, `Markdown`, `Mermaid`, `Diff`, `AnsiLog`, `PlainText`, or `Image` (`<= 4 MiB`).
- **Debounce & cancellation**:
  - Use a short `35 ms` debounce (`PREVIEW_DEBOUNCE`, since `.zip` lives on local disk rather than over SSH) before spawning the off-thread decompression worker (`zeropane-zip-preview`).
  - Pass `Arc<Mutex<ZipIndexCache>>` (or the `Arc<ZipArchiveIndex>` snapshot + `archive_path`) so the worker revalidates `(len, mtime)` on open (preventing stale offset reads if the `.zip` changed externally!) and checks `cancel: Arc<AtomicBool>` on every chunk.
  - Reuse `build_rich_outcome_from_source` in `src/preview/rich.rs` (generalizing `build_remote_text_outcome` into a shared bounded-bytes text/rich builder parameterized by location & fallback metadata builder) so syntax highlighting, Markdown (`Source` toggle, zero local/archive image fetches), Mermaid (`Source` toggle), Diff (`Unified`/`Split`), ANSI log, `Wrap` (`⌥Z`), and binary/UTF-8 fallback stay 100% consistent across local, SSH, and `.zip` panes.
  - Teardown on `close_preview`, cursor move, pane switch, directory navigation, standby (`⌘W`), and quit (`⌘Q`) cancels any pending timer or running inflation immediately.

### 4. Subtree Enumeration & Copy-Only Selective Extraction (`src/zip_fs.rs`, `src/zip_extract.rs`, `src/remote_ops.rs`)
- **Subtree enumeration on `ZipArchiveIndex` (`src/zip_fs.rs`)**:
  - Add `ZipArchiveIndex::collect_subtree(&self, inner_path: &str) -> Option<ZipSubtreePlan>` returning:
    - Root node metadata (`ZipVirtualNode`)
    - Deterministic depth-first list of descendant entries (relative path from the extracted root, `ZipVirtualNode`)
    - Exact `total_uncompressed_bytes: u64` (summing all non-directory files in the subtree) — giving instant determinate percentage progress with zero disk pre-scan!
- **Unified transfer dispatch (`src/remote_ops.rs`)**:
  - Pass `zip_cache: &Mutex<ZipIndexCache>` into `execute_location_transfer_with_progress` (or pass `Arc<Mutex<ZipIndexCache>>` from `AppState::run_transfer_step`).
  - Handle:
    - `(Location::Zip(zip_src), Location::Local(dst_local_dir))` with `TransferKind::Copy` → `zip_extract::extract_zip_to_local(...)`
    - `(Location::Zip(zip_src), Location::Ssh(dst_remote_dir))` with `TransferKind::Copy` → `zip_extract::extract_zip_to_remote(backend, ...)`
    - Any `TransferKind::Move` with `Location::Zip(_)` source or any transfer with `Location::Zip(_)` destination → `OpOutcome::Error("ZIP archives are read-only")`.
- **Conflict resolution, staging, and cleanup**:
  - Reuse the exact same `OpOutcome::Conflict(ConflictInfo { kind: TransferKind::Copy, src: Location::Zip(...), dst_dir, target_name, allow_overwrite: true })` contract so `Keep Both`, `Overwrite`, `Skip`, `Apply to All`, and `Cancel` work seamlessly with zero UI changes to the conflict banner!
  - **Local overwrite**: extract into a sibling temporary stage path (`ops::unique_temp_path(dst_dir, ".zeropane-stage")`), then atomically swap via `ops::replace_with_backup`; remove stage on cancel or error so the pre-existing target is never lost.
  - **Remote SSH overwrite**: extract into a remote staging path (`make_remote_stage_path`) and swap via `swap_remote_stage_into_target` (existing helper in `src/remote_ops.rs`); remove remote stage on cancel or error.
  - **Fresh extraction cancellation/error**: remove the incomplete destination file or directory tree (`ops::remove_partial_entry` locally, `remove_remote_tree_best_effort` remotely) before returning `OpOutcome::Cancelled` or `OpOutcome::Error`.
- **Zero-temp-file `.zip` → Remote SSH streaming (`src/ssh/session.rs`)**:
  - Add `RemoteFsBackend::upload_reader(&self, reader: &mut dyn Read, remote_dst: &RemotePath, attrs: SftpAttrs, exclusive: bool, is_cancelled, on_progress)` and implement `upload_file` on top of it (refactoring the existing pipelined SFTP write loop in `SshSessionManager` and the mock backend in tests).
  - For each file extracted from `.zip` to SSH, wrap the `Store`/`Deflate` stream in a tiny `CrcCheckedZipReader` adapter that verifies `Crc32` and exact uncompressed length on EOF before returning `Ok(0)`. If CRC/length fails or cancel triggers, `upload_reader` returns an error and the incomplete remote file is removed cleanly!
  - **Alternative considered**: Extracting `.zip` entries to a local `/tmp` staging directory first and then uploading via `upload_file`. Rejected because it doubles disk I/O, temporarily consumes local disk space for large files, and adds temp-file cleanup failure modes. Streaming directly through `upload_reader` uses ~64 KiB RAM and zero temp files.
- **Permissions, timestamps, and symlink safety**:
  - Strip dangerous special mode bits on extraction: `safe_mode = unix_mode & 0o777` (masking out setuid `0o4000`, setgid `0o2000`, sticky `0o1000`). For directories, ensure owner `0o700` while populating children, then apply `safe_mode` (or default `0o755` when absent) bottom-up; for files, apply `safe_mode` (default `0o644` when absent).
  - Apply `modified` timestamp best-effort (`File::set_modified` locally; `SftpAttrs.mtime` via `setstat_best_effort` remotely).
  - For archived symlinks (`node.is_symlink`):
    - Decompress target bytes (capped at `4096` bytes, verified CRC-32/length, valid UTF-8, no NUL bytes).
    - Validate target safety (`is_safe_relative_symlink(rel_entry_path, target)`): reject absolute targets (starting with `/`) and any relative path whose lexical traversal (`..`) climbs above the extracted root directory (depth `< 0`).
    - When valid, create the symlink locally (`std::os::unix::fs::symlink`) or remotely (`backend.symlink`) without dereferencing.

### 5. Generalize In-Memory Virtual Clipboard (`src/app/operations.rs`, `src/app/mod.rs`, `src/app/input.rs`)
- Replace `RemoteClipboardState { items: Vec<RemotePath> }` with `InternalClipboardState { items: Vec<Location> }` (or keep `RemoteClipboardState` renamed cleanly if not public outside crate — note `RemoteClipboardState` is `pub` in `src/app/mod.rs`, check tests!). Keeping `VirtualClipboardState` / `InternalClipboardState` (or enum `InternalClipboard { Remote(Vec<RemotePath>), Zip(Vec<ZipPath>) }`):
  - **Chosen**: Enum `InternalClipboard`:
    - `Remote(Vec<RemotePath>)` — supports both `⌘V` (Copy) and `⌥⌘V` (Move).
    - `Zip(Vec<ZipPath>)` — supports `⌘V` (Copy-extract) only; `⌥⌘V` refuses cleanly with `"ZIP archives are read-only — press ⌘V to copy"`.
  - When `⌘C` runs in a `.zip` pane: store `InternalClipboard::Zip(paths)`, write newline-joined entry names via `tx.copy_rich(ClipboardContent::new(label))` (without `.with_files(...)`) to clear stale macOS file URLs, and show `Copied "<name>" to clipboard` / `Copied N items to clipboard`.
  - When `open_pane_context_menu` inspects the clipboard on demand:
    - If system pasteboard has local files → `Paste` & `Move Items Here` enabled (`count = files.len()`, `can_move = true`).
    - Else if `InternalClipboard::Remote(items)` → `Paste` & `Move Items Here` enabled (`count = items.len()`, `can_move = true`).
    - Else if `InternalClipboard::Zip(items)` → `Paste` enabled (`count = items.len()`), `Move Items Here` disabled (`can_move = false`).

### 6. Copy-Only In-App Drag-and-Drop out of `.zip` Panes (`src/app/drag_drop.rs`, `src/ui/mod.rs`)
- Update `build_row_drag_payload`: allow `pane.is_zip()` when `pane.load_state == PaneLoadState::Ready` and `entry.kind != EntryKind::Parent`.
- Add `FileDragPayload::is_zip(&self) -> bool`.
- Update `is_valid_drop_source_location`:
  - `dst_dir.is_zip()` → `false` (`.zip` panes still reject all drops).
  - `src.is_zip()` → `true` for any non-`.zip` (`Local` or `Ssh`) destination!
- Update `resolve_location_drag_transfer_kind` (and `resolved_active_drag_kind` / `handle_file_drop`):
  - Whenever `payload.is_zip()` → unconditionally return `TransferKind::Copy` (even when `⌘ Command` is held and even before hovering a target so the floating preview pill immediately shows the `+` Copy badge!).
- Keep `build_row_drag_out_item` and `end_file_drag` returning `None` / non-handed-off for `payload.is_zip()` (matching `payload.is_remote()`).
- In `src/ui/mod.rs`: when `active_drag` is from a `.zip` pane, use Copy-only drag status hint (`"[Esc] Cancel"` instead of `"[⌥] Copy   [⌘] Move   [Esc] Cancel"`), and update `ZIP_STATUS_SHORTCUT_HINTS` to:
  `"Read-only ZIP  [Tab] Switch Pane  [Space] Quick Look  [F5] Copy  [Backspace] Exit / Up"`.

## Risks / Trade-offs

- **[Risk] Archive file modified or replaced on disk between Central Directory indexing and payload seek/decompression** → **Mitigation**: Re-stat `(len, mtime)` before opening payloads in `zip_extract` and preview workers; if the fingerprint changed, reload the index from `ZipIndexCache` (or fail cleanly if the entry vanished) so we never seek to a stale offset.
- **[Risk] ZIP bombs (small compressed payload expanding to gigabytes) during Quick Look or extraction** → **Mitigation**: Always pass strict output caps to `rune_deflate::Decoder::with_limit` (`256 KiB + 1` for text preview, `min(uncompressed_size, 4 MiB)` for image preview, `uncompressed_size` for extraction), check `uncompressed_size > 4 MiB` upfront before touching image payloads, and verify CRC-32 + exact length.
- **[Risk] Symlink-based zip slip during recursive virtual folder extraction** → **Mitigation**: Never follow symlinks when creating parent directories or opening destination files, normalize all archive paths via `normalize_zip_entry_path` (no `..` / NUL), strip setuid/setgid/sticky bits, and reject absolute or subtree-escaping symlink targets during extraction.
- **[Risk] `RemoteFsBackend` trait change breaks test mock implementations** → **Mitigation**: Implement `upload_reader` cleanly in both `SshSessionManager` and `FakeRemoteBackend` (in `src/ssh/session.rs` / test helpers), delegating `upload_file` to `upload_reader` so production and test paths share the exact same logic.
- **[Risk] Rapid cursor movement inside large `.zip` archives causing CPU spikes** → **Mitigation**: Apply `35 ms` cursor debounce, generation-fenced cooperative `AtomicBool` cancellation checked every 16 KiB chunk, and early stop at `256 KiB + 1` bytes for text previews, releasing buffers immediately on preview switch/close.
