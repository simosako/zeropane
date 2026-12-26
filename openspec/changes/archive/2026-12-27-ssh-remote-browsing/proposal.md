# Proposal

## Why

Users frequently need to inspect and navigate directories on remote servers alongside local folders in a dual-pane workflow, without leaving zeropane or pulling in heavy networking runtimes. Introducing a generic location abstraction together with read-only SSH/SFTP browsing delivers immediate remote-browsing value while laying clean, reusable groundwork for both upcoming remote file operations (Phase 2/3) and future virtual `.zip` browsing.

## What Changes

- Introduce a lightweight, generic `Location` abstraction (`Local(PathBuf)` and `Ssh(RemotePath)`, extensible to future virtual locations such as `.zip` archives) across pane state, directory entries, selection, and per-pane navigation history while preserving all fast local macOS code paths.
- Add an off-UI-thread, zero-extra-dependency SFTP v3 client layered over macOS `/usr/bin/ssh -o BatchMode=yes -s sftp`, leveraging the user's existing `~/.ssh/config`, keys, `ssh-agent`, `ProxyJump`, and `known_hosts` with zero `tokio` or crypto crate additions.
- Add a Finder-familiar `Connect to Server…` (`⌘K`) popover and `Go` menu entry (plus a compact titlebar trigger) that parses `~/.ssh/config` on demand off the UI thread, lists concrete `Host` aliases, accepts direct `ssh://` or host input, and shows active connections with explicit disconnect controls.
- Support direct remote navigation from either pane's inline path editor (`ssh://[user@]host[:port][/path]`, `ssh://host/~/...`, and remote relative/absolute paths) and effortless return to local paths.
- Display a subtle remote host badge in remote pane headers, resolve remote symlinks on demand when entered (avoiding per-entry `STAT` round trips during directory listing), and open zero-download metadata-only Quick Look previews on `Space`, `Enter`, or double-click for remote files so network bandwidth is never spent unexpectedly.
- Enforce strict zero-idle session lifecycle: keep an SSH session alive while either pane's `PaneState.cwd` references that target (including when a remote pane is shadowed behind opposite-pane Quick Look), and close it promptly once neither pane references it, when explicitly disconnected via `⌘K`, on `⌘W` window-closed standby, or on `⌘Q` quit.
- Guard all Phase 1 unsupported mutating and local-only operations on remote panes (rename, new folder, copy/move/paste/drag-and-drop into or out of remote, Trash/delete, compress/extract, Reveal in Finder, Open in Terminal, recursive folder size, FSEvents watching, and remote bookmarking) with clear disabled states or concise status notices.

## Capabilities

### New Capabilities
- `remote-ssh-browsing`: Generic non-local pane location model, non-interactive `/usr/bin/ssh -s sftp` session management, on-demand `~/.ssh/config` discovery, `⌘K` Connect to Server workflow, read-only remote directory browsing, and safe Phase 1 read-only/local-only guards.

### Modified Capabilities
- `directory-browsing`: Extend pane headers, direct path navigation, remote `Enter` / symlink navigation, context menus, plain-text path copying, FSEvents watching, and session persistence to support remote SSH locations alongside local directories without blocking startup.
- `dual-pane-workspace`: Add the `Connect to Server…` (`⌘K`) titlebar trigger, popover overlay, and `Go` menu action, and extend window-closed standby (`⌘W`) and Quit (`⌘Q`) lifecycle teardown to close active SSH sessions cleanly.
- `quick-look-preview`: Provide immediate zero-download metadata-only Quick Look previews for remote SSH entries without reading remote file contents, calculating recursive remote sizes, or invoking macOS `QLThumbnailGenerator`.

## Impact

- **Affected modules**: `src/pane.rs`, `src/fs.rs`, `src/app/{mod,navigation,input,operations,preview,drag_drop,external,bookmarks,dir_size}.rs`, `src/ui/{mod,pane,overlays,preview}.rs`, `src/menu.rs`, `src/watcher.rs`, `src/state_store.rs`, `src/scenes.rs`.
- **New modules**: `src/location.rs` (generic `Location` / `SshTarget` / `RemotePath` value types and URI parsing), `src/ssh/` (`config.rs`, `sftp.rs`, `session.rs` for `~/.ssh/config` parsing, pure-Rust SFTP v3 framing, and `/usr/bin/ssh` session lifecycle).
- **Dependencies**: Zero new third-party crates (`Cargo.toml` unchanged; `#![deny(unsafe_code)]` preserved).
- **Scope boundary**: Remote mutating file operations and cross-pane transfers are deferred to Phase 2; bounded remote Quick Look content previews, remote bookmarks, and SSH terminal integration are deferred to Phase 3; interactive `SSH_ASKPASS` / host-key confirmation prompts are deferred to a future change.
