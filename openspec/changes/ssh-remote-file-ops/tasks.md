# Tasks

## 1. SFTP v3 Write Primitives, OpenSSH Extensions & Pipelining

- [x] 1.1 Parse server-advertised extension pairs during `SSH_FXP_VERSION` in `src/ssh/sftp.rs` (caching support for `posix-rename@openssh.com` and `copy-data`) and add unit tests verifying extension detection on advertised and plain v3 handshakes.
- [x] 1.2 Implement SFTP v3 namespace and metadata packets in `src/ssh/sftp.rs` (`lstat`, `mkdir`, `remove`, `rmdir`, `rename`, `posix_rename`, `setstat`, `readlink`, `symlink` using OpenSSH `(targetpath, linkpath)` argument order) and verify packet encoding/decoding and status handling against the mock SFTP server in `cargo test`.
- [x] 1.3 Implement `open`, chunked `copy_data` (with transparent fallback signal on `SSH_FX_OP_UNSUPPORTED`), and bounded in-flight pipelined `read` / `write` helpers (32 KiB chunks, 8–16 concurrent requests, short-read tail completion, and clean in-flight response draining before `SSH_FXP_CLOSE` on EOF, error, or cooperative cancel) in `src/ssh/sftp.rs`, verifying pipelined throughput, short reads, and mid-pipeline cancellation stream reuse in `cargo test`.

## 2. Session Backend & Location Helpers

- [x] 2.1 Add `Location` and `RemotePath` helper methods in `src/location.rs` for same-or-descendant POSIX path prefix matching, prefix rewriting on directory rename, and display-name extraction, with unit tests covering root, sibling prefixes (e.g., `/var/log` vs `/var/log2`), and nested paths.
- [x] 2.2 Extend `RemoteFsBackend` and `SshSessionManager` in `src/ssh/session.rs` with remote mutation, file-stream, `copy_data`, recursive listing/metadata, and deterministic dual-host lock ordering (`SshTarget::authority()` order) while preserving transport-error session eviction, and verify reuse, eviction, and dual-host operations via unit tests without spawning `/usr/bin/ssh`.

## 3. Location-Generic Operations & Remote Transfer Engine

- [x] 3.1 Generalize `TransferItem`, `ConflictInfo`, and `OpOutcome` in `src/ops.rs` over `Location` (adding `DeletedRemote` / `DeletedRemoteBatch` outcomes while keeping `UndoEntry`, `MoveRecord`, APFS `clonefile(2)`, and macOS Trash strictly local-only) and verify all existing local operation tests continue passing in `cargo test`.
- [x] 3.2 Implement `src/remote_ops.rs` covering remote rename (`lstat` collision check + `rename`), remote folder creation (`lstat` collision check + `mkdir`), recursive permanent deletion (post-order traversal, non-dereferencing symlink `remove`, throttled item progress, and cooperative `Esc` cancel), and `Location`-generic cross-pane transfers (`Local <-> Local` delegation, `Local -> Ssh` upload with local pre-scan, `Ssh -> Local` download with exact single-file `%` and live-byte/file directory streaming, `Ssh <-> Same Host` server-side rename / `copy-data` with stream fallback, and `Ssh A <-> Ssh B` bounded-memory streaming).
- [x] 3.3 Implement staged overwrite safety (`.zeropane-stage-...` with `posix-rename@openssh.com` or backup-swap fallback), unique remote sibling naming (`Keep Both`), symlink copy preservation (`readlink`/`symlink`), FIFO/special-file refusal, fresh-copy partial-artifact cleanup on cancel, and post-copy source deletion for cross-boundary Moves in `src/remote_ops.rs`, verifying every path and failure/cancel scenario with an in-memory virtual `RemoteFsBackend` test suite in `cargo test`.

## 4. Application State, Permanent-Delete Banner & Remote Clipboard

- [x] 4.1 Generalize `RenameMeta`, `NewFolderMeta`, `QueuedTransfer`, `ActiveOp`, `OpProgressKind` (adding `Delete`), and pane/Quick Look refresh helpers in `src/app/{mod,operations,navigation}.rs` to operate on `Location`, enabling remote `F2` rename, remote `F7`/`⇧⌘N` new folder, and `F5`/`F6` cross-pane transfers across all local/remote pane combinations while keeping remote operations out of `undo_stack`.
- [x] 4.2 Add `RemoteDeletePrompt` (`pending_remote_delete`) and modal keyboard routing in `src/app/{mod,operations,input}.rs` so `F8` / `⌘⌫` on remote panes opens the inline confirmation banner (`[D]` confirms, `[Esc]` cancels, `Return` and navigation/popover/undo actions are safely blocked), and add unit tests verifying single/batch confirmation, `Return` non-confirmation, cancellation, and recursive delete progress/cancellation.
- [x] 4.3 Add in-memory `RemoteClipboardState` in `src/app/{mod,operations,input}.rs` so remote `⌘C` stores remote locations (clearing stale macOS file URLs via plain-text copy), local `⌘C` clears remote clipboard, and `⌘V` / `⌥⌘V` in any local or remote pane prioritizes system clipboard file URLs when present and falls back to the in-memory remote clipboard, with tests covering Local→Remote, Remote→Local, Remote→Remote, and precedence switching.

## 5. In-App Drag-and-Drop Over Location

- [x] 5.1 Generalize `DragSourceItem`, `DropTarget`, `HoveredDropTarget`, `ActiveDragState`, and drop-destination/modifier resolution in `src/app/drag_drop.rs` over `Location` so in-app drags work across local and remote panes (same SSH target defaults to Move; Local↔Remote and cross-host default to Copy; `⌥` forces Copy; `⌘` forces Move; `⌥+⌘` resolves to Copy; self/descendant/same-parent drops are rejected; remote drags never hand off to external macOS `NSDraggingSession`; external Finder drops onto remote panes remain cleanly rejected), and add unit tests covering all location and modifier combinations.

## 6. UI Overlays, Context Menus, Status Bar & Devtools Scenes

- [x] 6.1 Render the inline remote permanent-delete confirmation banner in `src/ui/overlays.rs` (wired in `src/ui/mod.rs` above the status bar with destructive accent styling, target/host summary, `[D] Delete Permanently`, and `[Esc] Cancel`) and update `src/ui/mod.rs` status-bar shortcut hints (`[F8 / ⌘⌫] Delete` on remote panes) and `OpProgressKind::Delete` progress formatting.
- [x] 6.2 Update remote single-entry, multi-selection, and empty-pane context menus in `src/app/input.rs` to expose `Rename`, `Copy to Opposite Pane`, `Move to Opposite Pane`, `Copy`, `Paste`, `Move Items Here`, `New Folder…`, and destructive `Delete Permanently` (disabling mutating items when busy, conflicting, or confirming delete, while keeping local-only `Compress`/`Extract`, `Reveal in Finder`, `Open in Terminal`, `Calculate Size`, and `Toggle Bookmark` guarded), and add UI/menu unit tests in `src/app/tests/ssh.rs`.
- [x] 6.3 Add deterministic headless devtools scenes in `src/scenes.rs` (e.g., `remote-delete-banner` and `remote-transfer-progress`) using mock remote state without spawning `/usr/bin/ssh`, and verify scene rendering via `cargo run --features devtools -- --scene remote-delete-banner --tree` and `--snap`.

## 7. Integration Verification & Quality Gates

- [x] 7.1 Run `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo clippy --all-targets --features devtools -- -D warnings`, and `cargo test`, verifying zero warnings, zero new Cargo dependencies, `#![deny(unsafe_code)]` compliance, and all unit/integration/UI tests passing.
- [x] 7.2 Update `design/roadmap.md` to reflect Phase 2 (`ssh-remote-file-ops`) status accurately once implemented and run `openspec validate ssh-remote-file-ops` to confirm spec consistency.

## Workflow follow-up

- Live-verify remote rename, new folder, permanent delete confirmation, upload, download, and cancellation against a real SSH host before merging.
- Sync delta specs and archive `ssh-remote-file-ops` after implementation and review are complete.
