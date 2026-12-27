# Proposal

## Why

Phase 1 (`ssh-remote-browsing`) enabled fast, lightweight read-only browsing of remote SSH servers inside zeropane's dual-pane workspace, but users still have to drop into a terminal (`scp`, `sftp`, `rsync`, or interactive `ssh`) whenever they want to rename, organize, delete, upload, download, or transfer files across remote directories. Phase 2 unlocks full keyboard- and mouse-driven remote file management and cross-pane transfers over the existing zero-dependency SFTP v3 transport while preserving zeropane's macOS-native feel, safety guards, and near-zero idle resource usage.

## What Changes

- **SFTP v3 Write & Pipelined Transfer Primitives**: Extend the pure-Rust SFTP v3 client (`src/ssh/sftp.rs`) and `RemoteFsBackend` (`src/ssh/session.rs`) with `LSTAT`, `MKDIR`, `REMOVE`, `RMDIR`, `RENAME`, `SETSTAT`, `READLINK`, `SYMLINK`, `OPEN`, `READ`, `WRITE`, and server-advertised OpenSSH extensions (`posix-rename@openssh.com` and `copy-data`), backed by bounded in-flight read/write pipelining (32 KiB chunks, 8–16 concurrent requests) and zero new third-party dependencies.
- **Single-Pane Remote File Mutations**:
  - Enable inline rename (`F2`) on remote entries via `SSH_FXP_RENAME` with pre-flight collision checking and pane/Quick Look synchronization.
  - Enable inline new folder creation (`F7` / `⇧⌘N`) in remote directories via `SSH_FXP_MKDIR` with unique default naming and collision validation.
  - Enable permanent deletion (`F8` / `⌘⌫`) on remote entries via a dedicated inline dark confirmation banner requiring `[D]` or clicking `Delete Permanently` (with `[Esc]` to cancel, preventing accidental `Return` confirmation), performing recursive `SSH_FXP_REMOVE` / `SSH_FXP_RMDIR` (removing symbolic links themselves without dereferencing targets) with cooperative `Escape` cancellation.
- **Location-Generic Cross-Pane Transfers**:
  - Generalize transfer orchestration (`src/ops.rs`, `src/app/operations.rs`) from `PathBuf` to `Location` so `F5` (Copy), `F6` (Move), batch queues, inline destination conflict resolution (`Keep Both`, `Overwrite`, `Skip`, `Apply to All`, `Cancel`), 200 ms delayed progress bar, and cooperative `Escape` cancellation work uniformly across Local ↔ Local, Local ↔ Remote, Remote ↔ Same Remote Host, and Remote A ↔ Remote B.
  - Use server-side `SSH_FXP_RENAME` (or `posix-rename@openssh.com` on overwrite) for same-host remote moves, OpenSSH `copy-data` (with automatic stream fallback) for same-host remote file copies, staged `.zeropane-stage-...` temporary files for safe overwrites, partial-artifact cleanup on cancel, and source preservation until cross-host/cross-boundary copies finish 100%.
  - Skip recursive pre-scans for remote directory transfers (showing real-time transferred bytes and file counts) while keeping exact percentage progress for single remote files and local-to-remote uploads.
- **Clipboard & In-App Drag-and-Drop Integration**:
  - Support local-to-remote paste (`⌘V` / `⌥⌘V`) from the macOS system clipboard, and add a lightweight in-memory remote clipboard populated by `⌘C` on remote panes so remote items can be pasted (`⌘V` / `⌥⌘V`) into any local or remote pane (automatically yielding to the system clipboard whenever local files are copied).
  - Enable in-app drag-and-drop involving remote panes using Finder-aligned rules: same SSH target defaults to Move; Local ↔ Remote and cross-host Remote A ↔ Remote B default to Copy (`⌥` forces Copy, `⌘` forces Move).
- **Updated Remote UI & Safety Boundaries**:
  - Update remote context menus and status-bar hints to expose remote mutations and `Delete Permanently` wording, add an inline permanent-delete confirmation banner, and keep remote operations out of the in-memory Undo/Redo stack (`⌘Z` / `⇧⌘Z` remains local-only).
  - Preserve local-only guards for macOS `.zip` Compress/Extract (`ditto`), Reveal in Finder (`⌥⌘R`), Open in Terminal (`⌃⌘T`), Calculate Folder Size (`⌃⌘S`), Toggle Bookmark (`⌘D`), external Finder drop-in uploads (deferred to Phase 3), and remote external drag-out.

## Capabilities

### New Capabilities
- `remote-ssh-file-operations`: Off-UI-thread remote SFTP file mutations (rename, new folder, confirmed permanent recursive delete), pipelined cross-pane transfers (Local ↔ Remote and Remote ↔ Remote with OpenSSH `copy-data` / `posix-rename` support), in-memory remote clipboard, remote in-app drag-and-drop, and remote safety/cancellation guarantees.

### Modified Capabilities
- `remote-ssh-browsing`: Update the Phase 1 read-only guard requirement so remote panes enable Phase 2 mutating operations, clipboard, and in-app drag-and-drop while continuing to guard local-only macOS actions cleanly.
- `file-operations`: Extend cross-pane transfer, conflict resolution, progress/cancellation, inline rename/new folder, context menu, clipboard, and in-app drag-and-drop requirements to cover remote SSH locations while explicitly keeping macOS Trash, Undo/Redo, APFS cloning, `.zip` archive operations, and external macOS drag-and-drop local-only.
- `dual-pane-workspace`: Update status-bar shortcut hints and modal banner precedence for remote `Delete Permanently` confirmation and remote transfer/delete progress.

## Impact

- **Core SFTP & Session Layer**: `src/ssh/sftp.rs` (packet encoders/decoders for write ops, pipelined read/write, OpenSSH version extension parsing for `posix-rename@openssh.com` and `copy-data`), `src/ssh/session.rs` (`RemoteFsBackend` mutation/transfer/delete methods, deterministic lock ordering for dual-host transfers, extended mock test backends).
- **Transfer & Operations Layer**: `src/location.rs` (helper methods for remote path comparison/prefix matching and sibling naming), `src/ops.rs` & new `src/remote_ops.rs` (location-generic transfer planning, upload/download/remote-to-remote/recursive-delete execution with `TransferControl` and staged overwrite safety).
- **Application State & UI**: `src/app/{mod,operations,input,drag_drop,navigation,ssh}.rs`, `src/ui/{mod,overlays,pane}.rs`, `src/scenes.rs` (inline permanent-delete confirmation banner, `Location`-based `RenameMeta`/`NewFolderMeta`/`ConflictInfo`/`DragSourceItem`/`DropTarget`, remote in-memory clipboard, updated context menus and status-bar hints, and deterministic devtools scenes).
- **Dependencies**: Zero new Cargo dependencies; `#![deny(unsafe_code)]` remains enforced across all SSH and remote-ops modules.
