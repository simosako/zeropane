# Tasks

## 1. Bounded SFTP Prefix Read Primitive

- [x] 1.1 Add `RemotePrefixRead` and cancellable `SftpClient::read_file_prefix` in `src/ssh/sftp.rs` (opening with `SSH_FXF_READ`, best-effort `SSH_FXP_FSTAT` size query with optional strict max-size pre-check, bounded pipelined `SSH_FXP_READ` stopping at `max_bytes + 1` or cancellation, and clean in-flight drain + `SSH_FXP_CLOSE`), and verify with mock-stream protocol unit tests covering exact-fit, truncated prefix, oversized pre-check, cancellation, and transport errors.
- [x] 1.2 Expose `read_file_prefix` on `RemoteFsBackend`, `ManagedSession`, `LiveSshSession`, and `SshSessionManager` in `src/ssh/session.rs` (including transport-error eviction) and implement it in `VirtualRemoteFs` (`src/remote_ops.rs`) and SSH test backends, verifying with unit tests in `src/ssh/session.rs` and `src/remote_ops.rs`.

## 2. Bounded On-Demand Remote Quick Look Pipeline

- [x] 2.1 Refactor `src/preview/rich.rs` and `src/preview/mod.rs` to generalize `PreviewOutcome::path` to `Location`, add `PreviewPayload::StartImageBytes { bytes, is_svg, fallback_meta }`, add `REMOTE_IMAGE_PREVIEW_MAX_BYTES` (`4 MiB`), and extract shared pure-buffer preview builders (`load_remote_preview`) for Code, PlainText, Markdown (with zero remote image fetches), Mermaid, Diff, ANSI log, and bounded images plus metadata fallbacks; verify with unit tests in `src/preview/tests.rs` covering `256 KiB` truncation, NUL/invalid-UTF-8 fallback, `<= 4 MiB` image payload, `> 4 MiB` zero-download metadata fallback, and media/PDF/ZIP/directory metadata retention.
- [x] 2.2 Wire `150 ms` one-shot debounce (`PendingRemotePreview`), cooperative `Arc<AtomicBool>` SFTP cancellation, in-memory `ImageCache::load_scaled_with_limits` / `ImageCache::svg` decoding, and symlink-resolved remote file preview into `src/app/preview.rs`, `src/app/mod.rs`, `src/app/navigation.rs`, and `src/main.rs` (ensuring `teardown_preview_resources()` cancels timers and in-flight reads on cursor move, navigation, close, and `⌘W` standby); verify with unit tests in `src/app/tests/preview.rs` and `src/app/tests/ssh.rs` covering debounced loading, rapid cursor cancellation, stale-result discard, in-memory image decode/fallback, and symlink-to-file bounded preview.

## 3. External Finder Drop-In Uploads onto Remote SSH Panes

- [x] 3.1 Generalize external drop-in target validation, live `DropFeedback` evaluation, hover status reporting, and drop execution in `src/app/drag_drop.rs` and `src/ui/pane.rs` from `PathBuf` to `Location` so readable remote SSH panes, remote directory rows, and remote `..` rows accept Finder drops with cross-volume rules (default `Copy`, `⌘` `Move`, `⌥`/`⌥+⌘` `Copy`, ephemeral `Copy`-only) while keeping remote external drag-out blocked and local drop guards unchanged.
- [x] 3.2 Add unit and UI tests in `src/app/tests/drag_drop.rs` and `src/app/tests/ssh.rs` verifying remote external drop acceptance/rejection (ready vs loading/error/Quick Look/modal banners), live `DropFeedback` for Copy/`⌘` Move/ephemeral promises, and off-thread upload/move execution via `VirtualRemoteFs` without spawning real SSH processes.

## 4. Remote SSH Directory Bookmarks, Persistence, Popover UI, and Dock Menu

- [x] 4.1 Add `Location` / `RemotePath` bookmark title, subtitle (`<host>:<path>`), and Dock label/disambiguation helpers in `src/location.rs`, and generalize `PersistedState::bookmarks` in `src/state_store.rs` to `Vec<Location>` with backward-compatible `bookmark=ssh://...` parsing/serialization (ignoring malformed URIs and keeping `left_dir`/`right_dir` local-only); verify with round-trip and malformed-input unit tests in `src/state_store.rs` and `src/location.rs`.
- [x] 4.2 Generalize `AppState::bookmarks`, `is_active_dir_bookmarked`, `toggle_bookmark_active`, `activate_popover_index`, `remove_bookmark_at`, and `open_dock_bookmark` in `src/app/bookmarks.rs` and `src/app/mod.rs` plus native Dock menu generation in `src/menu.rs` to support both local and remote SSH directories (removing the Phase 1/2 remote `⌘D` guard while guarding unreadable panes and modal banners); verify with unit tests in `src/app/tests/ssh.rs`, `src/app/tests/mod.rs`, and `src/menu.rs` covering `⌘D` toggling, deduplication, popover activation, Dock menu disambiguation, and Dock standby reopen into a remote bookmark.
- [x] 4.3 Update the Bookmarks popover in `src/ui/overlays.rs` to render remote bookmarks with a fixed-width `[SSH]` pill + truncated folder title on line 1 and truncated `<host>:<path>` on line 2 inside the `340 px` card, and add headless UI tests in `src/ui/tests.rs` verifying both normal and long-hostname remote bookmark rows.

## 5. Devtools Scenes, Documentation, and Full Verification

- [x] 5.1 Add deterministic devtools scenes in `src/scenes.rs` (`remote-quick-look` showing bounded remote syntax-highlighted/Markdown preview and `bookmarks-remote` showing local + short/long-hostname remote bookmarks in the popover), render them headlessly with `cargo run --features devtools -- --scene ... --tree ... --snap ...` confirming `at-rest frames 0`, and visually inspect the generated PNGs.
- [x] 5.2 Update `design/roadmap.md` Phase 3 status and run full quality gates: `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo clippy --all-targets --features devtools -- -D warnings`, `cargo test`, `openspec validate ssh-remote-quick-look`, and verify zero new entries in `Cargo.toml`/`Cargo.lock`.

## Workflow follow-up

- Test live against a real SSH host (`gc-ts`) for remote Quick Look (text/code/Markdown/image/oversized image), Finder drop-in upload, remote bookmarks (`⌘D` / `⌘B` / `state.conf` persistence / Dock menu).
- Commit changes on `feat/ssh-remote-quick-look`, sync and archive `ssh-remote-quick-look` via `/openspec-archive-change`, and merge/push when approved.
