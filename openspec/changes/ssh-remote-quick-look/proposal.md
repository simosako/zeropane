# Proposal

## Why

Phases 1 and 2 of SSH remote support delivered non-interactive SFTP browsing and full cross-pane remote file operations, but remote Quick Look previews still show only metadata, users cannot bookmark frequently visited remote directories, and dragging local files from macOS Finder directly onto a remote SSH pane is still blocked. Completing Phase 3 closes these everyday workflow gaps while keeping strict network bandwidth caps, zero idle polling, zero disk staging for previews, and zero new crate dependencies.

## What Changes

- **Bounded on-demand Remote Quick Look previews**:
  - Fetch at most `256 KiB + 1` bytes via SFTP prefix reads for remote text, source code, Markdown, Mermaid, Diff/Patch, and ANSI log files (without downloading embedded remote Markdown images), reusing existing syntax highlighting, rich Markdown/Mermaid/Diff/Log renderers, `Wrap` (`⌥Z`), and `Source`/`Split` toggles.
  - Fetch remote images (`png`, `jpg`/`jpeg`, `gif`, `webp`, `bmp`, `ico`, `icns`, `svg`/`svgz`) up to a strict `4 MiB` cap directly into memory and decode via Rune's `ImageCache` without writing temporary files to local disk; oversized images stay on metadata with a clear size-limit notice without transferring payload bytes.
  - Apply a `150 ms` cursor-movement debounce and cooperative `Arc<AtomicBool>` SFTP read cancellation so rapid navigation never wastes network bandwidth or saturates the SFTP session lock.
  - Keep remote directories, `..`, symbolic links (until explicitly activated), video, audio, PDF, ZIP archives, and macOS `QLThumbnailGenerator` requests on zero-download metadata cards.
- **External macOS Finder drop-in uploads onto remote SSH panes**:
  - Enable dropping local files, directories, `.app` bundles, and macOS-staged promises/images from Finder or other macOS apps onto readable remote SSH panes, remote directory rows, and remote `..` rows.
  - Follow Finder cross-volume semantics (default `Copy` upload, `⌘` forces `Move` removing local sources only after upload completes, `⌥` and `⌥+⌘` force `Copy`, ephemeral promises remain `Copy`-only) with live native cursor feedback, status-bar readout, inline conflict resolution, progress reporting, and `Esc` cancellation.
  - Keep external drag-out from remote panes cleanly disabled.
- **Remote SSH directory bookmarks in the Bookmarks popover, `state.conf`, and macOS Dock menu**:
  - Generalize user bookmarks from `PathBuf` to `Location` (`Local` / `Ssh`) so `⌘D` and the Bookmarks popover footer can bookmark/unbookmark readable remote SSH directories alongside local folders (capped at `MAX_BOOKMARKS`).
  - Render remote bookmarks in the `340 px` Bookmarks popover using the existing two-line row layout: a fixed-width `[SSH]` badge plus folder name on line 1, and `host:/path` (omitting `ssh://`, truncated with ellipsis for long hosts/paths) on line 2 so long hostnames never clip folder titles.
  - Persist remote bookmarks backward-compatibly in `state.conf` (`bookmark=ssh://...` alongside local paths) while continuing to restore only local `left_dir`/`right_dir` at startup (zero automatic SSH connections on launch).
  - Include remote bookmarks in the macOS Dock right-click menu (formatted as `<folder> (SSH: <host>)` with `host:/path` disambiguation on collisions), bringing up/reopening the window and connecting the left pane on click.

## Capabilities

### New Capabilities
<!-- None — all behavioral changes extend existing durable capabilities. -->

### Modified Capabilities
- `quick-look-preview`: Replace zero-download-only remote Quick Look with bounded on-demand remote text/code/Markdown/Mermaid/Diff/ANSI-log (`256 KiB`) and in-memory image (`4 MiB`) previews with `150 ms` debounce and cooperative cancellation while keeping media, PDF, ZIP, folders, and `QLThumbnailGenerator` on metadata.
- `remote-ssh-browsing`: Lift the `Toggle Bookmark (⌘D)` and external macOS drop-in guards for remote panes (retaining guards for `Compress`/`Extract`, `Reveal in Finder`, `Open in <Terminal>`, `Calculate Folder Size`, and external drag-out), and upgrade resolved remote file symlinks to bounded Quick Look.
- `file-operations`: Extend external macOS Finder drop-in (`on_drop_files`) target acceptance, live `DropFeedback`, and off-thread upload/move execution to readable remote SSH panes, folder rows, and `..` rows.
- `directory-browsing`: Extend `⌘D` bookmark toggling, Bookmarks popover navigation, and `state.conf` persistence to support `Location` (both local directories and `ssh://` remote directories) without auto-connecting at startup.
- `dual-pane-workspace`: Define compact `[SSH]` badge + two-line `host:/path` remote bookmark presentation in the Bookmarks popover and remote bookmark display/opening in the macOS Dock right-click menu.

## Impact

- **SFTP / Session layer**: `src/ssh/sftp.rs`, `src/ssh/session.rs` — add cancellable bounded `read_file_prefix(remote, max_bytes, ...)` SFTP read helper returning `(Vec<u8>, Option<u64>, bool)` and expose it through `RemoteFsBackend` + `VirtualRemoteFs` test backend.
- **Quick Look pipeline**: `src/preview/{mod,rich,media}.rs`, `src/app/preview.rs`, `src/app/mod.rs`, `src/app/navigation.rs` — generalize `PreviewOutcome::path` to `Location`, add in-memory `PreviewPayload::StartImageBytes` decoded via `ImageCache::load_scaled_with_limits` / `ImageCache::svg`, add `150 ms` one-shot debounce + cancellable remote preview job slot.
- **External drag-and-drop**: `src/app/drag_drop.rs`, `src/ui/pane.rs` — generalize external drop destination from `PathBuf` to `Location`, allow remote panes/folder rows/`..` as cross-volume external drop targets (`dst_dev_id = None`), route drops through the existing Location-generic transfer queue.
- **Bookmarks & Dock menu**: `src/location.rs`, `src/state_store.rs`, `src/app/bookmarks.rs`, `src/menu.rs`, `src/ui/overlays.rs`, `src/scenes.rs` — generalize `bookmarks: Vec<Location>`, backward-compatible `state.conf` parsing/serialization, `[SSH]` badge row rendering, Dock menu labels and remote connection handoff, plus deterministic devtools scenes and unit/UI tests.
- **Dependencies & Safety**: Zero new Cargo dependencies; preserves `#![deny(unsafe_code)]`, zero idle CPU/GPU redraws, and zero real SSH subprocesses in headless scenes/tests.
