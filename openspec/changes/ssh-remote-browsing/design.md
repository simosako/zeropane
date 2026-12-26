# Design

## Context

See `proposal.md` for motivation and capability boundaries.

Today, zeropane assumes local POSIX paths (`std::path::PathBuf`) throughout `PaneState`, `DirEntry`, `HistoryEntry`, `AppState`, `ops`, `preview`, `watcher`, and `state_store`. The crate enforces `#![deny(unsafe_code)]`, ships zero async runtimes (`tokio` is absent), and relies on `rune::task::spawn` plus native macOS binaries (`/usr/bin/ditto`, `/usr/bin/open`) to keep memory footprint, binary size, and idle CPU/GPU usage minimal.

In addition, the project roadmap plans both SSH remote browsing/operations (Phases 1–3) and read-only virtual `.zip` directory browsing. Introducing a clean, lightweight location abstraction now avoids a second invasive rewrite later.

## Goals / Non-Goals

**Goals:**
- Introduce a pure-value `Location` abstraction (`Local(PathBuf)` and `Ssh(RemotePath)`) extensible to future virtual locations (such as `.zip` archives) without penalizing macOS local fast paths (`clonefile(2)`, `renamex_np(2)`, FSEvents, `QLThumbnailGenerator`, `dev_id`).
- Implement SFTP v3 directory browsing over macOS `/usr/bin/ssh -o BatchMode=yes -s sftp` with zero new third-party dependencies and `#![deny(unsafe_code)]`.
- Protect network bandwidth strictly: zero per-entry `STAT` calls during remote directory listing, bounded directory entry cap, generation-fenced stale-result cancellation, and zero-download metadata-only Quick Look in Phase 1.
- Enforce zero-idle session management: reuse one cached session per `SshTarget`, keep sessions alive while either pane's `PaneState.cwd` references that target (including when shadowed behind Quick Look), and kill subprocesses immediately once unreferenced, explicitly disconnected, on `⌘W` standby, or on `⌘Q` quit.
- Support deterministic unit, protocol, and headless UI verification without spawning real `/usr/bin/ssh` processes.

**Non-Goals:**
- Remote mutating file operations (`F2`, `F5`, `F6`, `F7`, `F8`, clipboard transfers, drag-and-drop) — deferred to Phase 2.
- Bounded remote Quick Look content downloads (text/code/image/Markdown), remote directory bookmarks, and SSH `Open in Terminal` — deferred to Phase 3.
- Interactive authentication (`SSH_ASKPASS`), password prompts, or interactive host-key trust dialogs — deferred to a future change.
- Cross-platform abstractions for Windows or Linux.

## Decisions

### 1. Enum-based `Location` value type (`src/location.rs`) over `Box<dyn VirtualFs>`

**Choice**: Model pane and entry locations with an algebraic enum:

```rust
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct SshTarget {
    pub host: String,          // ~/.ssh/config alias or hostname/IP
    pub user: Option<String>,  // optional user override from ssh://user@host
    pub port: Option<u16>,     // optional port override from ssh://host:port
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct RemotePath {
    pub target: SshTarget,
    pub path: String,          // normalized POSIX path, always starting with '/'
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Location {
    Local(PathBuf),
    Ssh(RemotePath),
    // Future: Zip { archive: PathBuf, inner: String }
}
```

**Rationale**:
- Local macOS fast paths (`clonefile`, `renamex_np`, `trash`, `dev_id`, FSEvents, `QLThumbnailGenerator`, `Tx::open_path`) extract `location.as_local_path() -> Option<&Path>` with zero boxing, dynamic dispatch, or downcasting.
- Rust's exhaustive `match` ensures every future variant (such as `Location::Zip`) automatically flags all read-only guards, path formatters, and navigation hooks at compile time.
- Pure value semantics make `Location` trivial to pass across `rune::task::spawn`, store in `HistoryEntry` and `HashSet<Location>`, and construct deterministically in headless tests.

**Alternatives considered**:
- `Box<dyn VirtualFs>` trait object: adds indirection and forces awkward downcasting wherever macOS-native local features (`st_dev`, APFS clone, Finder reveal, Trash) apply.

### 2. System `/usr/bin/ssh -s sftp` subprocess + thin pure-Rust SFTP v3 client (`src/ssh/sftp.rs`)

**Choice**: Spawn `/usr/bin/ssh` directly via `std::process::Command` (never through a shell) with:
- `-o BatchMode=yes` (never hangs waiting for TTY prompts)
- `-o ClearAllForwardings=yes` (avoids port-forwarding conflicts from user configs when opening SFTP channels)
- `-o ConnectTimeout=10` (bounded connect failure)
- `-T` (no pseudo-TTY allocation)
- `-e none` (disable escape characters)
- `-s` (request SSH subsystem invocation; must precede `--` so OpenSSH parses it as an option rather than a remote command)
- optional `-l <user>` and `-p <port>` when explicitly set in `SshTarget`
- `-- <host> sftp`

Speak the OpenSSH SFTP v3 binary protocol (4-byte big-endian length + 1-byte type + 4-byte request id + payload) over the child's `stdin`/`stdout` pipes using a small pure-Rust framing module covering only the Phase 1 message set:
- `SSH_FXP_INIT` (version 3) / `SSH_FXP_VERSION`
- `SSH_FXP_REALPATH` (resolve `.` for initial home and `/~` paths)
- `SSH_FXP_OPENDIR` / `SSH_FXP_READDIR` / `SSH_FXP_CLOSE` / `SSH_FXP_NAME`
- `SSH_FXP_STAT` / `SSH_FXP_LSTAT` / `SSH_FXP_ATTRS` / `SSH_FXP_STATUS`

Enforce a hard `MAX_SFTP_PACKET_BYTES` (16 MiB) allocation guard on incoming length headers so malformed streams cannot cause OOM. Drain `stderr` concurrently on a lightweight reader thread into a bounded buffer (8 KiB) so pipe saturation can never deadlock `ssh`, and surface the trimmed `stderr` reason on connection failure or unexpected EOF.

**Rationale**:
- 100% compatibility with macOS OpenSSH (`~/.ssh/config`, `Include`, `Match`, `ProxyJump`, `ProxyCommand`, 1Password/Keychain `IdentityAgent`, FIDO2 keys, `ControlMaster`, `known_hosts`).
- Zero new Cargo dependencies (`Cargo.toml` unchanged; no `tokio`, no crypto crates, no C `libssh2`/OpenSSL linking).
- Phase 2 transfers can extend the exact same `sftp.rs` module with `OPEN`/`READ`/`WRITE`/`MKDIR`/`REMOVE`/`RMDIR`/`RENAME` and pipelined chunks.

**Alternatives considered**:
- `russh` + `russh-sftp`: pulls in `tokio` and a large crypto dependency tree, increasing binary size and build time, and requires reimplementing `~/.ssh/config` features like `ProxyJump` and `Match`.
- `ssh2` (`libssh2`): requires native C library/OpenSSL linkage and has weak modern OpenSSH feature coverage.

### 3. On-demand `~/.ssh/config` discovery (`src/ssh/config.rs`)

**Choice**: Parse `~/.ssh/config` (and `Include` directives with a max depth of 4 and glob support within `~/.ssh/` or absolute paths) strictly on demand on a background worker when the user opens `⌘K` (Connect to Server), following the same zero-startup-scan pattern as `Terminal App…`.

- Collect concrete `Host` aliases (ignoring patterns containing `*`, `?`, or leading `!`), deduplicated in declaration order.
- Attach optional display hints (`HostName`, `User`, `Port`, `ProxyJump`) parsed from matching blocks strictly for UI subtitles/filtering.
- When connecting to a discovered alias, pass the alias directly as `SshTarget { host: alias, user: None, port: None }` so `/usr/bin/ssh` itself evaluates all config rules natively.
- Discard the parsed host list when the popover closes.

### 4. Per-target session caching and zero-idle lifecycle (`src/ssh/session.rs`)

**Choice**: Maintain a thread-safe `SshSessionManager` owned by `AppState` (backed by `Arc<SshSessionManager>` shared with off-thread tasks) holding at most one active `SshSession` per `SshTarget`:

- **Session reuse**: Each `SshSession` serializes SFTP requests behind its own `Mutex` so navigation within a host (or across both panes on the same host) reuses the live SSH subprocess without repeating handshakes.
- **Shadow-safe auto-disconnect**: After any pane navigation or disconnect, run `reconcile_ssh_sessions()` which collects the active `SshTarget`s referenced by `self.left.cwd` and `self.right.cwd`. Because opposite-pane Quick Look overlays `AppState.preview` without clearing the shadowed pane's `PaneState.cwd`, opening Quick Look over a remote pane automatically preserves its SSH session. Any cached `SshTarget` referenced by neither pane's `cwd` is removed from the map and terminated (`Child::kill` + `wait`) on a detached cleanup worker.
- **Explicit disconnect & standby**: `Disconnect` (from `⌘K` or remote pane context menu) terminates the target session immediately and transitions any pane currently on that target back to its last known local directory (falling back to `home_dir` / `/`). Closing the window into `⌘W` standby or quitting (`⌘Q`) calls `disconnect_all()` immediately.
- **Startup safety**: Track `last_local_dirs: [PathBuf; 2]` in `AppState` (updated whenever a pane holds a local directory) and write only those local directories to `state.conf` so app startup never initiates SSH connections. When reopening from `⌘W` standby (`⌘N` / Dock click), existing remote pane locations trigger an explicit on-demand reload/reconnect off the UI thread.

### 5. Zero-extra-RPC remote listing, symlink handling, and Phase 1 Quick Look

**Choice**:
- Extend `EntryKind` (or `DirEntry` metadata) to carry symlink awareness (`is_symlink: bool`) and optional POSIX mode bits (`mode: Option<u32>`) captured directly from SFTP `READDIR` `ATTRS`.
- Classify remote entries directly from `ATTRS` (`S_IFDIR` -> `Directory`, `S_IFLNK` -> symlink file-like row until activated, otherwise `File`). Never classify remote `.app` directories as `EntryKind::AppBundle`.
- Cap remote directory reads at `MAX_REMOTE_DIR_ENTRIES = 20_000` entries; if more entries exist, close the remote dir handle early, return the bounded prefix, and flag `truncated: true` so the status bar shows a concise notice. Check a shared cancellation/generation flag between `READDIR` batches so rapid navigation stops reading promptly.
- On `Return` / double-click of a remote symlink row, run a single off-thread SFTP `STAT` (following symlinks on the server): if `S_IFDIR`, navigate into the symlink path (preserving logical path UX, or resolved path); if regular file, open metadata Quick Look; if broken (`SSH_FX_NO_SUCH_FILE`), show a concise status notice.
- On `Space` (or `Return` / double-click on a remote regular file), construct `PreviewContent::Metadata` directly from the in-memory `DirEntry` (name, kind label, size, modified timestamp, formatted permissions if present, `ssh://...` location, and a brief Phase 1 read-only note) with zero SFTP reads, zero recursive size jobs, and zero `QLThumbnailGenerator` requests.

### 6. Path parsing, UI chrome, and test seams

- **URI & path input (`src/location.rs`)**:
  - Parse `ssh://[user@]host[:port][/path]` (and `ssh://host/~/subpath` -> remote home + `/subpath`).
  - When editing the path bar of a remote pane:
    - An `ssh://...` input switches to that SSH target/path.
    - A `~/...` or `file://...` input switches back to a local path.
    - An absolute POSIX path (`/var/log`) or relative path (`sub/dir`, `..`) navigates within the current remote host.
  - Inline path editor prefills `ssh://[user@]host[:port]/path` for remote panes; pane header renders a subtle `[SSH] <host>` badge beside the remote POSIX path.
- **Titlebar & popover (`src/ui/mod.rs`, `src/ui/overlays.rs`)**:
  - Add a compact `SSH` trigger button next to `Bookmarks` in the trailing titlebar area (showing a subtle active dot when one or more SSH sessions are live) plus `Go -> Connect to Server…` (`⌘K`, `keys_first`).
  - `ConnectServerPopoverState` mirrors `BookmarksPopoverState` / `TerminalPickerState` (single-line filter/target `TextEdit`, keyboard `↑`/`↓`/`Return`/`Escape`, discovered hosts list, active sessions list with `Disconnect` buttons).
- **Testability**:
  - Abstract the SFTP backend behind a narrow internal `RemoteFsBackend` trait (`ProductionSshBackend` vs in-memory/mock backend in tests) plus pure unit tests for SFTP v3 packet encoding/decoding over in-memory `Cursor`/pipe streams and `~/.ssh/config` parsing.
  - Add deterministic devtools scenes (`ssh-remote` and `connect-server`) in `src/scenes.rs` for headless `--snap` / `--tree` verification without spawning `/usr/bin/ssh`.

## Risks / Trade-offs

- **[Risk] `ssh` stderr pipe fills and deadlocks a long-lived SFTP session** → Mitigation: drain `stderr` on a dedicated lightweight thread into a fixed 8 KiB rolling buffer and stop cleanly on EOF.
- **[Risk] Broad `PathBuf` → `Location` refactor touches many call sites across `pane.rs`, `app/`, and `ui/`** → Mitigation: provide ergonomic `Location::as_local_path()`, `Location::local(...)`, and `PaneState::local_cwd()` helpers so local-only modules (`ops.rs`, `archive.rs`, `dir_size.rs`, `finder.rs`, `terminal.rs`, `watcher.rs`) stay untouched and compile-checked at the boundary.
- **[Risk] Remote `ssh://` path with `~` requires server-side home resolution** → Mitigation: cache each session's initial `REALPATH "."` remote home path on connect so `/~` and `/~/...` expand in zero extra round trips.
- **[Risk] Remote server drops connection mid-session leaving stale cached handle** → Mitigation: on any broken-pipe / EOF / I/O error during an SFTP RPC, evict and kill the cached session immediately so the next `⌘R` or navigation creates a fresh session cleanly.
- **[Risk] Malicious or corrupted SFTP server sends huge packet length** → Mitigation: enforce `MAX_SFTP_PACKET_BYTES` (16 MiB) before allocating any receive buffer and reject malformed frames cleanly.
