# Tasks

## 1. Generic Location Abstraction

- [x] 1.1 Create `src/location.rs` defining `SshTarget`, `RemotePath`, and `Location` (`Local(PathBuf)` / `Ssh(RemotePath)`), pure POSIX path normalization, parent/child helpers, display/URI formatting, and `ssh://[user@]host[:port][/path]` parsing (including `/~` home expansion), and verify all parsing, normalization, and formatting edge cases with unit tests (`cargo test location::`).
- [x] 1.2 Extend `DirEntry` (`src/fs.rs`) and `PaneState` / `HistoryEntry` (`src/pane.rs`) from `PathBuf` to `Location` (preserving ergonomic `as_local_path()` / `local_cwd()` helpers and adding `is_symlink` / optional remote POSIX mode metadata while classifying remote `.app` folders as regular directories), and verify all existing pane and filesystem unit tests pass (`cargo test pane::` and `cargo test fs::`).

## 2. SSH Config Discovery & Pure-Rust SFTP v3 Client

- [x] 2.1 Implement `src/ssh/config.rs` to parse `~/.ssh/config` and bounded `Include` directives (max depth 4, deduplicated concrete `Host` aliases excluding `*`/`?`/`!`, optional `HostName`/`User`/`Port`/`ProxyJump` hints, graceful handling of missing/unreadable files), and verify with fixture-based unit tests (`cargo test ssh::config::`).
- [x] 2.2 Implement `src/ssh/sftp.rs` with pure-Rust SFTP v3 binary packet encoding/decoding (`INIT`/`VERSION`, `REALPATH`, `OPENDIR`, `READDIR`, `CLOSE`, `STAT`, `LSTAT`, `STATUS`, `NAME`, `ATTRS`), a 16 MiB packet-length allocation guard, a bounded `MAX_REMOTE_DIR_ENTRIES` cap with truncation flagging, and cooperative cancellation checks, and verify round-trip protocol framing and error/truncation bounds against an in-memory mock SFTP stream (`cargo test ssh::sftp::`).
- [x] 2.3 Implement `src/ssh/session.rs` defining `RemoteFsBackend` and `SshSessionManager` spawning `/usr/bin/ssh -o BatchMode=yes -o ClearAllForwardings=yes -o ConnectTimeout=10 -T -e none [-- <host> -s sftp]` directly (no shell interpolation), draining `stderr` on a bounded 8 KiB reader thread, caching one session per `SshTarget`, caching initial remote home via `REALPATH "."`, evicting broken sessions on I/O failure, and terminating sessions cleanly on disconnect; verify command-argument construction, reuse, eviction, and cleanup with unit tests (`cargo test ssh::session::`).

## 3. App State Integration, Navigation & Session Lifecycle

- [x] 3.1 Migrate `AppState` navigation, directory loading, path-jump submission, history (`⌘[` / `⌘]`), and manual refresh (`⌘R` / `⇧⌘R`) in `src/app/` to support `Location::Ssh` off the UI thread with generation fencing, zero per-entry `STAT` calls during listing, on-demand `STAT` resolution when activating remote symlinks, and remote file `Enter`/double-click opening Quick Look; verify with mock-backend `AppState` tests (`cargo test app::tests`).
- [x] 3.2 Implement `reconcile_ssh_sessions()`, explicit `Disconnect`, `⌘W` standby and `⌘Q` teardown (`disconnect_all`), local-only FSEvents watcher filtering (`src/watcher.rs`), and local-only `state.conf` persistence (`last_local_dirs` so startup never auto-connects to SSH), and verify with tests specifically covering Quick Look shadow preservation (opening Quick Look over a remote pane does NOT disconnect its SSH session), auto-disconnect when both panes leave a host, standby/quit cleanup, and startup persistence fallback (`cargo test app::tests`).
- [x] 3.3 Implement Phase 1 read-only and local-only guards across `src/app/{operations,drag_drop,external,bookmarks,dir_size}.rs` (refusing remote rename, new folder, copy/move, Trash, clipboard file copy/paste, archive compress/extract, drag-and-drop, Reveal in Finder, Open in Terminal, folder size, and remote bookmarking with clear notices/disabled context menus while keeping plain-text remote POSIX `Copy Path`), and verify local-to-local regressions and remote guard behavior with unit tests (`cargo test app::tests`).

## 4. Zero-Download Remote Quick Look

- [x] 4.1 Update `src/preview/` and `src/app/preview.rs` so previewing any remote SSH entry (`Space`, or `Return` / double-click on a remote regular file) renders an immediate structured metadata card from in-memory `DirEntry` metadata (`Kind`, `Size`, `Modified`, `Permissions`, `ssh://` `Location`, and Phase 1 read-only notice) with zero SFTP content reads, zero recursive directory size jobs, and zero `QLThumbnailGenerator` requests, and verify cursor-following updates and restoration with unit tests (`cargo test preview::` and `cargo test app::tests`).

## 5. Connect to Server UI, Remote Pane Chrome & Menus

- [x] 5.1 Add `Go -> Connect to Server…` (`⌘K`, `keys_first`) in `src/menu.rs` (without duplicating standard macOS menu items), add the trailing titlebar `SSH` trigger button and `[SSH] <host>` remote pane header badge in `src/ui/{mod,pane}.rs`, and implement the dark `ConnectServerPopoverState` overlay in `src/ui/overlays.rs` with on-demand off-thread `~/.ssh/config` loading, live host filtering, custom target/URI submission, active session `Disconnect` controls, and clean coordination with inline editors and other popovers; verify with headless UI and menu tests (`cargo test ui::` and `cargo test menu::`).
- [x] 5.2 Add deterministic `ssh-remote` (remote pane + badge + zero-download remote metadata Quick Look) and `connect-server` (`⌘K` popover with discovered hosts and active connections) scenes to `src/scenes.rs` ensuring zero `/usr/bin/ssh` spawning in headless runs, and verify layout trees via `cargo run --features devtools -- --scene ssh-remote --tree` and `--scene connect-server --tree`.

## 6. Integration & Quality Verification

- [x] 6.1 Run the full Rust quality and test suite (`cargo fmt --check && cargo clippy --all-targets -- -D warnings && cargo test`) and confirm zero warnings, zero `#![deny(unsafe_code)]` violations, and zero new third-party dependencies in `Cargo.toml`.
- [x] 6.2 Capture and inspect headless devtools snapshots (`cargo run --features devtools -- --scene default --snap ...`, `--scene ssh-remote --snap ...`, `--scene connect-server --snap ...`) to verify dark visual alignment, badge spacing, popover layout, and absence of regressions on local panes.
