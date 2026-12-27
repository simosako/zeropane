# Design

## Context

See [proposal.md](proposal.md) for motivation and capability scope.
Phases 1 and 2 (`ssh-remote-browsing`, `ssh-remote-file-ops`) established:
- `Location` (`Local(PathBuf)` / `Ssh(RemotePath)`) across panes, history, path bar, transfers, clipboard, and in-app drag-and-drop.
- Pure-Rust SFTP v3 client (`src/ssh/sftp.rs`) with bounded pipelined reads (`read_file_pipelined`) and `SshSessionManager` (`src/ssh/session.rs`) behind the `RemoteFsBackend` trait (`VirtualRemoteFs` in tests).
- Local Quick Look pipeline (`src/preview/{mod,classify,rich,media,zip}.rs`, `src/app/preview.rs`) using `rune::Latest<PreviewOutcome>` and Rune's `ImageCache` (`load_scaled_with_limits`, `svg`, `rgba`).
- External macOS drop-in (`src/app/drag_drop.rs`, `src/ui/pane.rs`) with off-thread `dev_id` probing, live `DropFeedback`, and `enqueue_dropped_transfer` already accepting `dst_dir: &Location`.
- Bookmarks (`src/app/bookmarks.rs`, `src/state_store.rs`, `src/menu.rs`, `src/ui/overlays.rs`) currently typed as `Vec<PathBuf>` and rendered in a `340 px` two-line popover.

Constraints:
- macOS only, `#![deny(unsafe_code)]`, zero new Cargo dependencies.
- Zero idle CPU/GPU redraws or polling loops.
- Zero temporary disk files for remote Quick Look previews.
- Zero automatic SSH connections at startup, and zero real `/usr/bin/ssh` spawns in headless scenes or unit tests.

## Goals / Non-Goals

**Goals:**
- Deliver bounded, debounced, cancellable remote Quick Look previews for text/code/Markdown/Mermaid/Diff/ANSI logs (`<= 256 KiB`) and images (`<= 4 MiB`, decoded in memory) with instant metadata fallback for unsupported/oversized entries.
- Reuse Phase 2's `Location`-generic transfer queue so Finder drop-in onto remote SSH panes requires minimal new code and shares conflict handling, progress, and cancellation cleanly.
- Generalize bookmarks to `Location` with a clean fixed-width `[SSH]` badge layout in the `340 px` popover, backward-compatible `state.conf` persistence, and Dock right-click menu support.

**Non-Goals:**
- Streaming remote video/audio playback, remote PDF rasterization, remote ZIP Central Directory preview, remote recursive directory-size calculation, or `QLThumbnailGenerator` on remote files (all stay on metadata cards).
- Fetching embedded relative images inside remote Markdown files (avoid multi-RTT fan-out).
- External drag-out from remote panes to Finder (would require `NSFilePromiseProvider` streaming over SFTP).
- SSH `Open in Terminal` (`⌃⌘T`) integration (deferred due to per-terminal command-injection differences across 10 macOS terminal apps).
- Interactive SSH auth (`SSH_ASKPASS`) or auto-reconnecting saved remote panes at startup.

## Decisions

### 1. Bounded, Cancellable SFTP Prefix Read API
Add a focused read primitive rather than reusing `download_file` (which writes to local disk):
- In `src/ssh/sftp.rs`: `SftpClient::read_file_prefix(&mut self, remote_path: &str, max_bytes: usize, is_cancelled: &dyn Fn() -> bool) -> Result<RemotePrefixRead, SftpError>` where `RemotePrefixRead { bytes: Vec<u8>, total_size: Option<u64>, truncated: bool }`.
  - Performs `SSH_FXP_OPEN(READ)` → `SSH_FXP_FSTAT` (best-effort to learn `total_size` when not already known from `DirEntry`) → bounded pipelined `SSH_FXP_READ` loop stopping as soon as `bytes.len() > max_bytes` (or EOF, or `is_cancelled()`), draining in-flight responses and sending `SSH_FXP_CLOSE`.
  - Sets `truncated = bytes.len() > max_bytes` and truncates `bytes` to `max_bytes`.
- For remote images (`REMOTE_IMAGE_PREVIEW_MAX_BYTES = 4 * 1024 * 1024`):
  - Before calling `read_file_prefix`, check known `entry.size_bytes` (and inside the worker check `FSTAT` size when `entry.size_bytes` was absent): if `size > 4 MiB`, close immediately without reading any payload chunks and return an oversized-image metadata fallback.
  - Also pass `max_bytes = 4 * 1024 * 1024` so even if a file grows mid-read or `FSTAT` omits size, network transfer is strictly capped at `4 MiB + 1` bytes and oversized reads return the oversized metadata fallback instead of decoding partial image bytes.
- Expose `read_file_prefix` on `RemoteFsBackend` in `src/ssh/session.rs` (with session eviction on transport errors, matching existing methods) and implement it in `VirtualRemoteFs` for deterministic tests.

*Alternative considered*: Streaming into a temporary file under `/tmp` and reusing local `load_preview`. Rejected to avoid disk I/O, temp-file cleanup races, and leaking sensitive remote file contents onto local disk.

### 2. Remote Quick Look Debounce, Cancellation, and In-Memory Rendering
- **Generalize `PreviewOutcome::path`** from `PathBuf` to `Location` (and `PreviewPayload` adds `StartImageBytes { bytes: Arc<[u8]>, is_svg: bool, fallback_meta: MetadataPreview }`) so both local and remote preview workers deliver through the same `apply_preview_outcome` pipeline.
- **Pure-buffer rich preview parsers**: Extract buffer-taking helpers in `src/preview/rich.rs` (`preview_from_bounded_bytes(location, kind, bytes, total_bytes, truncated, fallback_meta)`) shared by local `File::open` reads and remote `read_file_prefix` reads. For remote Markdown, `local_images` is always empty (`Vec::new()`), eliminating extra SFTP round trips.
- **In-memory image decoding**: On `PreviewPayload::StartImageBytes`, `apply_preview_outcome` calls:
  - `cache.svg(bytes, IMAGE_PREVIEW_MAX_PT, IMAGE_DECODE_SCALE)` when `is_svg` (for `.svg` / `.svgz` — note `.svgz` passes through `load_scaled_with_limits` or `svg` depending on Rune's decoder; verify `.svgz` and `.icns` behavior in tests and fall back cleanly to metadata if Rune's in-memory decoder rejects a format).
  - `cache.load_scaled_with_limits(bytes, IMAGE_PREVIEW_MAX_PT, IMAGE_DECODE_SCALE, ImageLimits::new().with_first_frame_only(true))` for raster formats.
  - Existing `poll_image_readiness` handles `Pending -> Ready / Error` identically to local images.
- **150 ms Debounce + Cooperative Cancellation (Zero Idle Polling)**:
  - Introduce a lightweight `PendingRemotePreview` state on `AppState` storing `(generation: u64, due_at: Instant, entry: DirEntry)` alongside `active_remote_preview_cancel: Option<Arc<AtomicBool>>` and `remote_preview_rx: Option<mpsc::Receiver<(u64, PreviewOutcome)>>`.
  - When `refresh_preview_for_active` targets a remote regular file eligible for content preview (Text/Code/Markdown/Mermaid/Diff/ANSI or Image `<= 4 MiB`):
    - Cancel any previous remote preview timer/cancel flag, immediately show `PreviewState::loading_for_entry` (with `kind_label` like `Remote Rust source file` or `Remote PNG image`), record `PendingRemotePreview` with `due_at = Instant::now() + 150ms`, and schedule a single one-shot `tx.wake_after(150ms)`.
    - When `Instant::now() >= due_at`, clear `PendingRemotePreview` and spawn a single background task `zeropane-remote-preview` holding `Arc<dyn RemoteFsBackend>` and `cancel: Arc<AtomicBool>`.
    - Moving the cursor, closing Quick Look, navigating, switching panes, or closing the window (`⌘W`) calls `teardown_preview_resources()`, which clears `PendingRemotePreview`, increments `remote_preview_gen`, and flips `cancel.store(true, Ordering::Relaxed)`.
  - For remote directories, `..`, unactivated symlinks, video, audio, PDF, ZIP, unsupported metadata files, and images already known to exceed `4 MiB`: render `PreviewState::remote_metadata(...)` **immediately** with zero debounce and zero SFTP calls.
  - When a remote symlink is explicitly activated (`Return`/double-click) and `stat_follow` resolves to a regular file: build a synthetic `DirEntry` from the `STAT` metadata and trigger the bounded remote preview immediately (no debounce needed since activation is explicit, not cursor scrolling).

*Alternative considered*: Using `rune::Latest` directly for remote previews without a debounce timer. Rejected because `rune::Latest` spawns the first worker immediately on keydown, so scrolling past 20 remote files would still launch at least one unneeded SFTP `OPEN`/`READ` and block the session mutex.

### 3. External Finder Drop-In onto Remote SSH Panes
- Generalize `sync_external_drop_target`, `evaluate_external_drop_feedback`, `handle_external_file_drop`, and `ui/pane.rs` external drop handlers to accept `dst_dir: Location` instead of `PathBuf`.
- In `accepts_external_drop_target`:
  - Remove the `pane.is_remote()` rejection; keep `pane.load_state == PaneLoadState::Ready`, `preview_for(target_side).is_none()`, and `can_accept_external_drop()` (which already blocks during `active_op`, conflict banner, permanent-delete banner, popovers, and inline editors).
  - For local targets: keep `is_valid_external_drop_destination(paths, local_dst, kind)` unchanged (rejecting self/descendant drops and same-parent Move).
  - For remote targets: local Finder sources can never equal or contain a remote `Location`, so any non-empty `paths` slice is structurally valid.
- Volume / modifier resolution:
  - Pass `dst_dev_id = None` for remote targets into `resolve_external_drag_transfer_kind(source_dev_id, None, mods, allowed, ephemeral)`:
    - Ephemeral promises/images → `Copy` only.
    - No modifiers → `Copy` (safe cross-volume upload).
    - `⌥` or `⌥+⌘` → `Copy`.
    - `⌘` alone (when `allowed` permits Move) → `Move` (Phase 2's upload-then-remove pipeline deletes local sources only after 100% upload success).
- On drop: wrap local source `PathBuf`s into `Vec<Location::Local(...)>` and call the existing `enqueue_dropped_transfer(sources, &dst_dir, kind, None, tx)`.

### 4. Remote Directory Bookmarks (`Location`), `state.conf`, Popover UI, and Dock Menu
- **Model**: Change `AppState::bookmarks` and `PersistedState::bookmarks` from `Vec<PathBuf>` to `Vec<Location>`. Keep `canonical_bookmarks: Vec<Option<PathBuf>>` storing `Some(canonical_local_path)` for `Location::Local` and `None` for `Location::Ssh`.
  - Duplicate detection:
    - Local: exact `Location::Local` match, `canonical_bookmarks` match, or `same_directory`.
    - Remote: exact `Location::Ssh(RemotePath)` equality (already normalized POSIX path + `SshTarget`).
  - `toggle_bookmark_active`: allow both `Location::Local` and readable `Location::Ssh` (`pane.load_state == PaneLoadState::Ready`; reject error/loading panes cleanly with a concise status notice).
  - `activate_popover_index`: call `navigate_pane_location(side, loc, None)` for `Location::Ssh` (reusing active SSH sessions or connecting off-thread via `SshSessionManager`).
- **Persistence (`src/state_store.rs`)**:
  - Keep `version=1` format.
  - Serialize `Location::Local(p)` exactly as before (`bookmark=/Users/...`), and `Location::Ssh(r)` via `r.to_uri()` (`bookmark=ssh://host/path`).
  - Parse `bookmark=` lines: if unescaped value starts with `ssh://`, parse via `parse_ssh_uri` and normalize explicit paths (accepting absolute POSIX paths; ignoring malformed URIs safely); otherwise parse as absolute `PathBuf` as before.
  - `left_dir` and `right_dir` remain `Option<PathBuf>` (local-only), guaranteeing zero automatic SSH connections on startup.
- **Bookmarks Popover UI (`src/ui/overlays.rs`)**:
  - Keep `w(340.0)` and `34.0 px` two-line bookmark rows.
  - Add helper methods on `Location` / `RemotePath`:
    - `bookmark_title(&self) -> String`: for local, `fs::dir_title(p)`; for remote, folder name or `format!("{} (/)", remote.target.display_label())` when path is `/`.
    - `bookmark_subtitle(&self, home_dir: Option<&Path>) -> String`: for local, `fs::abbreviate_home(p, home_dir)`; for remote, `format!("{}:{}", remote.target.display_label(), remote.path)`.
  - For remote rows, line 1 renders a compact fixed-width `SSH` pill (`px(5.0)`, `radius(3.0)`, blue-tinted fill/border matching the pane header SSH badge, shrinking=false) followed by `.truncate()` folder title, and line 2 renders `.truncate()` `<host>:<path>` so arbitrarily long hostnames never push out the folder title, digit badge, or `×` remove button.
- **macOS Dock Menu (`src/menu.rs` & `src/app/bookmarks.rs`)**:
  - Generalize `build_native_menu_items` / `dock_bookmark_item` / `open_dock_bookmark` to accept `Location`.
  - Default Dock label for remote bookmarks: `format!("{} (SSH: {})", folder_name, target.display_label())` (or `format!("{} (/)", target.display_label())` for root `/`). If two Dock entries share the same label, disambiguate local entries with `abbreviate_home` and remote entries with `format!("SSH: {}:{}", target.display_label(), remote.path)`.
  - In `open_dock_bookmark(target: Location, tx)`: bring window to front / reopen from standby as today; if `target` is `Location::Local`, check `path.is_dir()` and navigate; if `Location::Ssh`, activate left pane and call `navigate_pane_location(PaneSide::Left, target, None)` (skipping `path.is_dir()`).

## Risks / Trade-offs

- **[Risk] SFTP session mutex contention between Quick Look read and directory navigation or file transfer** → **Mitigation**: `150 ms` debounce prevents speculative reads during scrolling, strict byte caps (`256 KiB` / `4 MiB`) keep individual reads brief, cooperative `Arc<AtomicBool>` checks abort superseded reads between pipelined chunks, and `read_file_prefix` uses the existing per-host session lock so protocol framing stays serialized and corruption-free.
- **[Risk] In-memory decode differences for `.icns` or `.svgz` via `ImageCache::load_scaled_with_limits` vs `file_scaled_with_limits`** → **Mitigation**: Verify `.png`, `.jpg`, `.gif`, `.webp`, `.svg`, `.svgz`, and `.icns` in-memory decoding in unit tests; route `.svg` via `cache.svg` / `load_scaled_with_limits` as supported by Rune, and preserve automatic metadata fallback on any `Image::error()`.
- **[Risk] Reopening from `⌘W` standby via a remote Dock bookmark while the right pane was also remote** → **Mitigation**: `open_dock_bookmark` already refreshes the right pane quietly and replaces the left pane with the clicked target; verify in a unit test that both panes load cleanly and no stale standby state remains.
- **[Risk] `state.conf` downgrade compatibility** → **Mitigation**: Older versions of `zeropane` check `path.is_absolute()` in `parse_non_empty_path` and silently skip `ssh://...` bookmark lines without crashing or losing local bookmarks.
