# Design

## Context

Phase 1 (`ssh-remote-browsing`) introduced a generic `Location` (`Local(PathBuf)` / `Ssh(RemotePath)`) enum in `src/location.rs`, a zero-dependency pure-Rust SFTP v3 client in `src/ssh/sftp.rs`, and a per-target session cache (`SshSessionManager` implementing `RemoteFsBackend`) in `src/ssh/session.rs`. Meanwhile, zeropane's existing file-operation pipeline (`src/ops.rs`, `src/app/operations.rs`, `src/app/drag_drop.rs`, `src/ui/overlays.rs`) already provides a battle-tested off-thread worker model with `TransferControl` cancellation, 200 ms delayed status-bar progress, batch queuing, inline destination conflict resolution (`Keep Both`, `Overwrite`, `Skip`, `Apply to All`, `Cancel`), inline rename/new-folder editors, and in-app drag-and-drop — all currently typed over `PathBuf`.

See `proposal.md` for motivation and scope. This design explains how to extend the SFTP transport and generalize the operations, clipboard, and in-app drag-and-drop layers cleanly while upholding zeropane's macOS-only, `#![deny(unsafe_code)]`, zero-new-dependency, and zero-idle-overhead principles.

## Goals / Non-Goals

**Goals:**
- Extend `SftpClient` (`src/ssh/sftp.rs`) with SFTP v3 write primitives, bounded in-flight read/write pipelining, and automatic OpenSSH extension detection (`posix-rename@openssh.com`, `copy-data`) with zero new crates.
- Generalize transfer queuing, conflict prompts, inline rename/new-folder, and in-app drag-and-drop over `Location` without regressing local-to-local APFS `clonefile(2)`, atomic `renamex_np`, or local Undo/Redo semantics.
- Provide safe, confirmed permanent remote deletion (`F8` / `⌘⌫`) with an inline dark confirmation banner (`[D]` / `Delete Permanently`, `[Esc]` Cancel; `Return` intentionally ignored) and cancellable recursive removal.
- Support Local ↔ Remote, Remote ↔ Same Remote Host, and Remote A ↔ Remote B transfers with staged overwrites, partial-artifact cleanup on cancellation, and bounded-memory streaming (no local disk buffering for remote-to-remote copies).
- Keep all remote mutations deterministic and fully testable in `cargo test` and headless Rune snapshots via `RemoteFsBackend` mock implementations (zero real `/usr/bin/ssh` spawns in tests).

**Non-Goals:**
- Interactive SSH authentication prompts (`SSH_ASKPASS`, host-key approval dialogs) — continues assuming pre-configured non-interactive SSH.
- Remote Undo/Redo (`⌘Z` / `⇧⌘Z` remains strictly local-only).
- External macOS Finder drop-in uploads onto remote panes or remote external drag-out (deferred to Phase 3).
- Remote Quick Look file content downloads, remote bookmarks, remote `Open in Terminal`, remote `Calculate Folder Size`, or remote `.zip` compress/extract.
- Spawning secondary parallel SSH connections per transfer (reuses the cached per-target session to avoid handshake latency and `MaxSessions` exhaustion).

## Decisions

### 1. SFTP v3 Write Primitives, Version Extensions & Bounded Pipelining (`src/ssh/sftp.rs`)

**Decision:** Extend `SftpClient<R, W>` directly in pure Rust with:
- **Version extension parsing** during `SSH_FXP_VERSION`: parse trailing `(name, data)` extension pairs and cache booleans for `posix-rename@openssh.com` (`"1"`) and `copy-data` (`"1"`).
- **Metadata & namespace ops**:
  - `lstat(&mut self, path)` (`SSH_FXP_LSTAT = 7`) — always used for existence/collision checks, recursive delete traversal, and symlink detection without following symlinks.
  - `mkdir(&mut self, path, permissions)` (`SSH_FXP_MKDIR = 14`).
  - `remove(&mut self, path)` (`SSH_FXP_REMOVE = 13`) — removes regular files and symbolic links without dereferencing targets.
  - `rmdir(&mut self, path)` (`SSH_FXP_RMDIR = 15`).
  - `rename(&mut self, oldpath, newpath)` (`SSH_FXP_RENAME = 18`).
  - `posix_rename(&mut self, oldpath, newpath)` (`SSH_FXP_EXTENDED = 200`, request `"posix-rename@openssh.com"`) — used on overwrite when advertised by server; falls back cleanly to backup-swap or remove+rename when unsupported.
  - `setstat(&mut self, path, attrs)` (`SSH_FXP_SETSTAT = 9`) — best-effort preservation of permission bits (`mode & 0o7777`) and `mtime` after upload/copy (ignoring non-fatal `OP_UNSUPPORTED` / `PERMISSION_DENIED` on restrictive servers so file transfers do not fail solely on `chmod`/`utimes`).
  - `readlink(&mut self, path)` (`SSH_FXP_READLINK = 19`) and `symlink(&mut self, targetpath, linkpath)` (`SSH_FXP_SYMLINK = 20`, using OpenSSH's de-facto standard argument order `(targetpath, linkpath)`).
- **File I/O & server-side copy**:
  - `open(&mut self, path, pflags, attrs)` (`SSH_FXP_OPEN = 3`, flags `SSH_FXF_READ`, `SSH_FXF_WRITE`, `SSH_FXF_CREAT`, `SSH_FXF_TRUNC`, `SSH_FXF_EXCL`).
  - `copy_data(&mut self, read_handle, read_offset, length, write_handle, write_offset)` (`SSH_FXP_EXTENDED = 200`, request `"copy-data"`), chunked in bounded slices (e.g., 16 MiB per request) so cancellation and progress updates remain responsive even on multi-gigabyte same-host copies. If the server does not advertise `copy-data` or returns `SSH_FX_OP_UNSUPPORTED`, fall back transparently to pipelined read/write streaming.
- **Bounded in-flight pipelining for `READ` / `WRITE`**:
  - Chunk size: `32 KiB` (`32_768` bytes — guaranteed safe under OpenSSH's classic 32 KiB / 64 KiB read packet limits without fragmentation surprises).
  - Window depth: up to `12` concurrent in-flight requests (384 KiB max in-flight memory per transfer), tracking `(request_id, offset, len)` in a `VecDeque`.
  - Write path: enqueue up to window depth `SSH_FXP_WRITE` packets, flush batch, drain oldest `SSH_FXP_STATUS` responses as window fills, checking `is_cancelled()` at every step. On cancel or error, drain remaining in-flight responses while transport is healthy before sending `SSH_FXP_CLOSE` so the SFTP stream stays strictly synchronized and reusable!
  - Read path: issue up to window depth `SSH_FXP_READ` requests ahead of the current offset, receive `SSH_FXP_DATA` / `SSH_FX_EOF` in request order, handle short reads by re-requesting the tail of an incomplete chunk before EOF, and drain remaining in-flight responses before `SSH_FXP_CLOSE` on EOF, error, or cancel.

**Rationale & Alternatives Considered:**
- *Stop-and-wait (1 request per RTT)* was rejected because transferring a 20 MB file over a 40 ms RTT link with 32 KiB chunks takes ~25 seconds sequentially vs ~2 seconds pipelined.
- *Adding `russh-sftp` / `ssh2` / `tokio`* was rejected to keep zero new dependencies, `#![deny(unsafe_code)]`, small binary size, and seamless compatibility with the user's macOS `/usr/bin/ssh` config and agent.
- *Draining in-flight responses on cancel* ensures we do not have to kill and respawn the SSH subprocess on every cancelled transfer; if a transport I/O error occurs, the session is evicted as before.

### 2. Session Concurrency & Deterministic Dual-Host Locking (`src/ssh/session.rs`)

**Decision:** Keep the existing 1-session-per-`SshTarget` cache (`SshSessionManager`).
- Single-host operations (`rename`, `mkdir`, `delete`, upload, download, same-host move/copy) lock that target's `SessionHandle` for the duration of the operation.
- Dual-host operations (`Remote A -> Remote B`) acquire both `SessionHandle`s in strict lexicographical order of `SshTarget::authority()` (`if a <= b { lock(a); lock(b) } else { lock(b); lock(a) }`) so two concurrent or sequential cross-host operations can never deadlock.
- All SFTP work runs on background `rune::task::spawn` workers, keeping the UI thread, local pane navigation, and `Esc` cancellation (`TransferControl` atomic flag) completely unblocked.

**Alternatives Considered:**
- *Spawning a fresh temporary `/usr/bin/ssh` per transfer*: rejected because without `ControlMaster`, every small file transfer incurs 200 ms–1 s of TCP+SSH handshake overhead and risks hitting server `MaxSessions` limits.

### 3. Generalizing Operations Over `Location` & Isolating Remote Engine (`src/remote_ops.rs`)

**Decision:**
- Generalize UI-facing operation types in `src/ops.rs` and `src/app/operations.rs` from `PathBuf` to `Location`:
  - `TransferItem { src: Location, dst_dir: Location }`
  - `ConflictInfo { kind, src: Location, dst_dir: Location, target_name: String, allow_overwrite: bool }`
  - `OpOutcome::Transferred { kind, src: Location, dst: Location, overwritten: bool }`
  - `OpOutcome::Renamed { old_path: Location, new_path: Location }`
  - `OpOutcome::CreatedFolder { path: Location }`
  - Add `OpOutcome::DeletedRemote { path: RemotePath }` and `OpOutcome::DeletedRemoteBatch { deleted: Vec<RemotePath>, errors: Vec<String> }`, plus `OpProgressKind::Delete` for delayed progress/cancellation during large recursive remote deletions.
  - Keep `UndoEntry` and `MoveRecord` strictly `PathBuf`-based: in `finish_op_outcome`, push onto `undo_stack` only when both `src` and `dst` are `Location::Local` (and clear `redo_stack` only on local mutations or leave local undo stack undisturbed by remote ops).
- Keep all existing local-to-local fast paths (`src/ops.rs`: APFS `clonefile(2)`, atomic `renamex_np`, local pre-scan, macOS Trash) untouched when both endpoints are `Location::Local`.
- Create a focused `src/remote_ops.rs` module implementing location-generic dispatch and remote transfer/mutation workflows against `&dyn RemoteFsBackend`:
  - `rename_remote(backend, old, new_name)`
  - `create_remote_folder(backend, parent, name)`
  - `delete_remote_entries_with_progress(backend, targets, control, on_progress)`
  - `execute_location_transfer_with_progress(backend, kind, src, dst_dir, resolution, control, on_progress)`
    - `(Local, Local)` → delegates directly to existing `ops::execute_transfer_with_progress`
    - `(Local, Ssh)` → Upload (with bounded local pre-scan for determinate `%` progress)
    - `(Ssh, Local)` → Download (exact `%` for single regular file; immediate streaming with live bytes + file count for remote directories without recursive pre-scan)
    - `(Ssh(a), Ssh(b))` where `a.target == b.target`:
      - `Move`: server-side `rename` / `posix_rename` (safe same-dir no-op check, self/descendant check)
      - `Copy`: server-side `copy-data` (for regular files when advertised) with pipelined stream fallback, recursive for directories
    - `(Ssh(a), Ssh(b))` where `a.target != b.target`:
      - Pipelined streaming from `a` into bounded `Vec<u8>` chunks directly into `b` (zero local disk temp files), removing source tree only after full copy succeeds on `Move`.

### 4. Conflict Resolution, Staged Overwrite & Cancellation Safety

**Decision:**
- **Pre-flight validation**:
  - Reject self/descendant transfers (`dst_dir == src` or `dst_dir` is a POSIX path prefix descendant of `src` on the same `SshTarget`).
  - Same-parent `Move` on the same `SshTarget` returns `OpOutcome::NoOp("Already in this folder")` without mutating.
  - Same-parent `Copy` on the same `SshTarget` triggers `ConflictInfo { allow_overwrite: false, .. }` so self-overwrite is impossible and `Keep Both` generates a unique sibling name (`file 2.txt`, `dir 2`, etc.) probed via `lstat`.
- **Staged Overwrite**:
  - For remote file overwrite (Upload, Same-Host Copy, Cross-Host Copy): write into `.zeropane-stage-<pid>-<counter>-<name>` in `dst_dir`. Once writing and `close` succeed completely, swap into `dst`:
    - If server supports `posix-rename@openssh.com` and target is a non-directory: atomic `posix_rename(stage, dst)`.
    - Otherwise (or when replacing a directory with a file / file with a directory / non-POSIX-rename server): move existing `dst` to `.zeropane-backup-...`, rename `stage` to `dst`, then remove backup (restoring backup if rename fails).
  - If an error or `Esc` cancel occurs during staging, delete `.zeropane-stage-...` and leave the existing `dst` completely untouched.
- **Fresh Copy Cancel Cleanup**:
  - When a fresh (non-overwrite) upload, download, or remote copy is cancelled mid-transfer, remove the incomplete destination file or partially created destination tree best-effort (ignoring secondary cleanup errors) before returning `OpOutcome::Cancelled`.
- **Recursive Remote Delete**:
  - Iterative post-order stack traversal (`OPENDIR`/`READDIR` without following symlinks):
    - Symlinks (`attrs.is_symlink()`) → `SSH_FXP_REMOVE` directly (never `OPENDIR`).
    - Regular files / other non-directories → `SSH_FXP_REMOVE`.
    - Directories → push children first, then `SSH_FXP_RMDIR` once empty.
  - Check `control.is_cancelled()` before every `OPENDIR`, `REMOVE`, and `RMDIR`, emitting throttled `TransferProgress { files_done, .. }` so massive remote deletes show live status after 200 ms and cancel cleanly on `Esc`.

### 5. Inline Permanent-Delete Confirmation Banner & Modal Precedence

**Decision:**
- Add `pub pending_remote_delete: Option<RemoteDeletePrompt>` to `AppState`, holding `source_pane: PaneSide`, `targets: Vec<RemotePath>`, and `display_names: Vec<String>`.
- Render an inline dark banner in `src/ui/overlays.rs` at the same bottom-inline slot as `ConflictPrompt`, styled with subtle destructive/error border accent:
  - Single target: `Permanently delete "<name>" on <host>? This cannot be undone.`
  - Multi-target: `Permanently delete N items on <host>? This cannot be undone.`
  - Actions: `[D] Delete Permanently` (destructive button style) and `[Esc] Cancel`.
- **Keyboard precedence**:
  - When `pending_remote_delete.is_some()`:
    - `Key::Char('d' | 'D')` (without Cmd/Ctrl/Alt) → confirms and launches off-thread recursive delete.
    - `Key::Escape` → cancels and clears `pending_remote_delete`.
    - `Key::Return` and all other pane navigation / mutation keys → consumed as no-op (prevents accidental `Return` confirmation!).
  - `can_mutate()` returns `false` while `pending_remote_delete.is_some()`.
  - Opening any modal popover (`⌘B`, `⌘K`, Terminal Picker) is suppressed while `pending_remote_delete` is open (matching `pending_conflict`), and `standard_undo_state()` disables Undo/Redo while open.
- **Status bar & context menus**:
  - Bottom status bar shortcut hint switches `[F8 / ⌘⌫] Trash` → `[F8 / ⌘⌫] Delete` when the active pane is remote.
  - Remote single-entry context menu adds `Rename (F2)`, `Copy to Opposite Pane (F5)`, `Move to Opposite Pane (F6)`, `Copy (⌘C)`, and destructive `Delete Permanently (⌘⌫)` while keeping `Copy Path (⌥⌘C)`, `Quick Look`, `Refresh`, and `Disconnect` (and omitting local-only `Compress`/`Extract`, `Reveal in Finder`, `Open in Terminal`, `Calculate Size`).
  - Remote multi-selection context menu offers `Copy N Items to Opposite Pane`, `Move N Items to Opposite Pane`, `Copy N Items`, `Copy N Paths`, `Delete N Items Permanently` (destructive), and `Clear Selection`.
  - Remote empty-area context menu enables `New Folder… (⇧⌘N)`, `Paste` / `Move Items Here` (checking both in-memory remote clipboard and system clipboard), `Refresh`, `Toggle Hidden Files`, `Sort By`, and `Disconnect`.

### 6. In-Memory Remote Clipboard Precedence

**Decision:**
- Add `remote_clipboard: Option<RemoteClipboardState>` to `AppState`:
  ```rust
  pub struct RemoteClipboardState {
      pub items: Vec<RemotePath>,
      /// Snapshot of system clipboard file paths (if any) when remote `⌘C` ran, or cleared
      /// whenever zeropane itself writes local files to the system clipboard.
      pub system_files_snapshot: Vec<PathBuf>,
  }
  ```
- When `⌘C` runs on a **local** pane: write file URLs to the macOS clipboard as before AND set `self.remote_clipboard = None`.
- When `⌘C` runs on a **remote** pane: store the selected `RemotePath`s in `self.remote_clipboard`, also clear or snapshot the system clipboard (`tx.copy_rich(ClipboardContent::new(plain_names))` without file URLs so `content.files()` becomes empty on macOS!).
  - **Key insight**: Writing plain text (without `.with_files(...)`) to the macOS clipboard via `tx.copy_rich(ClipboardContent::new(label))` automatically clears any stale local file URLs from the macOS pasteboard! Then on any subsequent `⌘V` / `⌥⌘V`, `tx.read_clipboard` reads `content.files()`:
    - If `content.files()` is **non-empty** → user copied local files in Finder or zeropane since the remote `⌘C` → clear `remote_clipboard` and paste those local files (works for both local and remote destination panes!).
    - If `content.files()` is **empty** and `self.remote_clipboard` is `Some` → paste those `RemotePath`s into the active pane (works for both local and remote destination panes!).
    - If both are empty → show `"No files in clipboard"`.
  - This gives 100% deterministic precedence between Finder/local `⌘C` and remote `⌘C` with zero background clipboard polling!
- For remote/local pane background context menus: inspect both `content.files()` (on demand as today) and `self.remote_clipboard` to enable `Paste` and `Move Items Here` accurately.

### 7. In-App Drag-and-Drop Over `Location` (`src/app/drag_drop.rs`)

**Decision:**
- Generalize `DragSourceItem.path`, `DropTarget::{DirectoryRow, ParentRow}.path`, `HoveredDropTarget.dst_dir`, and `ActiveDragState.source_paths` from `PathBuf` to `Location`.
- Extend `FileDragPayload` with `source_ssh_target: Option<SshTarget>` (or derive from `items[0].path.ssh_target()`).
- Extend `resolve_drag_transfer_kind` to accept source/destination locations:
  - `⌥ Option` held (including `⌥+⌘`) → `Copy`.
  - `⌘ Command` held alone → `Move`.
  - `(Local, Local)` → existing `dev_id` comparison (same volume → `Move`, cross-volume → `Copy`).
  - `(Ssh(a), Ssh(b))` where `a == b` → `Move` (same remote host).
  - `(Local, Ssh)` | `(Ssh, Local)` | `(Ssh(a), Ssh(b))` where `a != b` → `Copy`.
- Update `is_valid_drop_source_location(src: &Location, dst_dir: &Location)`:
  - Reject same-parent drops (`src.parent() == Some(dst_dir)`), self-drops (`dst_dir == src`), and descendant drops (for `Local`, `dst.starts_with(src)`; for `Ssh`, same `target` and POSIX segment-boundary prefix check so `/var/log` does not match `/var/log2`).
- In `on_drag_leave_window` / drag-out handoff: skip external `NSDraggingSession` handoff whenever `payload.is_remote()` so remote drags never pass non-existent paths to AppKit.
- Keep external drop-in (`ExternalDropState`) rejecting remote pane targets cleanly in Phase 2 (Phase 3 scope).

### 8. Pane Refresh & Quick Look Synchronization Over `Location`

**Decision:**
- Generalize `refresh_panes_after_transfer`, `refresh_panes_after_rename`, `refresh_panes_after_create`, and `refresh_panes_after_removal` to match `PaneState.cwd: Location` (exact `RemotePath` equality for remote panes, existing `same_directory` canonical check for local panes).
- When a remote directory currently open in the opposite pane is renamed, rewrite that pane's `RemotePath` prefix and refresh it.
- When a remote entry currently displayed in Quick Look is renamed, overwritten, moved away, or permanently deleted, update or close the Quick Look preview accordingly.

## Risks / Trade-offs

- **[Risk] OpenSSH `SSH_FXP_SYMLINK` argument order mismatch on exotic non-OpenSSH SFTP servers** → OpenSSH `sftp-server` (and virtually all modern Unix/Linux servers: OpenSSH, Dropbear, ProFTPD `mod_sftp`) uses `(targetpath, linkpath)` despite RFC draft-02 specifying the reverse. Standardizing on OpenSSH order matches >99% of real SSH targets; document the convention explicitly in `src/ssh/sftp.rs` and unit-test packet bytes directly.
- **[Risk] Pipelined SFTP cancellation leaving unread responses on the wire** → Mitigation: track every sent request ID in a bounded `VecDeque` and always drain all outstanding in-flight responses before issuing `SSH_FXP_CLOSE` unless a transport I/O error already broke the pipe (in which case the session is evicted and terminated).
- **[Risk] Remote `lstat` case sensitivity or stale UI listing causing a race on `Rename`/`Mkdir`/`Transfer`** → Mitigation: treat SFTP server status (`SSH_FX_FAILURE` / `SSH_FX_PERMISSION_DENIED` / `SSH_FXF_EXCL` failure) as authoritative and surface concise errors without leaving partial artifacts.
- **[Risk] Server `SETSTAT` rejection on restricted SFTP chroots or non-owner directories** → Mitigation: apply `SETSTAT` (permissions/mtime) as best-effort after file write completion, ignoring non-transport `SftpError::Status` errors while still propagating transport disconnects.
- **[Risk] Long single-host transfer blocking navigation on the same SSH host** → Mitigation: acceptable trade-off to keep 1 session per host (fast small-file transfers, respects `MaxSessions`), while UI, local panes, other SSH hosts, and `Esc` cancellation remain completely non-blocking.
- **[Risk] Accidental permanent remote deletion** → Mitigation: mandatory inline confirmation banner requiring explicit `[D]` or button click (`Return` intentionally ignored), clear destructive wording (`Delete Permanently`) in banners, context menus, and status hints, and non-dereferencing symlink deletion.

## Migration Plan

No persisted state format changes (`state.conf` continues persisting only `last_local_dirs`). All changes are additive and backward-compatible with local workflows and Phase 1 SSH browsing. Verification covers:
- Pure-Rust SFTP v3 protocol unit tests (mock stream for `MKDIR`, `REMOVE`, `RMDIR`, `RENAME`, `posix-rename@openssh.com`, `copy-data`, `READLINK`, `SYMLINK`, `SETSTAT`, pipelined `OPEN`/`READ`/`WRITE`, short-read recovery, and mid-pipeline cancel stream synchronization).
- `remote_ops` integration tests using an in-memory virtual remote filesystem implementing `RemoteFsBackend` (covering upload, download, same-host move/copy, cross-host copy/move, conflict resolution, staged overwrite failure/cancel recovery, recursive delete, symlink preservation, and cancellation cleanup).
- App-level & Rune UI tests covering inline remote rename/new-folder, permanent-delete banner (`Return` no-op, `D` confirm, `Esc` cancel), remote clipboard precedence, remote in-app D&D Move/Copy resolution, context menus, status-bar hints, and devtools scenes (`remote-delete-banner` / `remote-transfer-progress`) with zero real `/usr/bin/ssh` spawns.
