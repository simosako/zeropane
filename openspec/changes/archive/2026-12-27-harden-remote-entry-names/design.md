# Design

## Context

See proposal.md (Why) for the threat. Relevant current structure:

- `SftpClient::read_dir` (`src/ssh/sftp.rs`) is the only place that turns `SSH_FXP_NAME` responses into `SftpRawEntry` values for directory reads. It already drops `.`/`..` and always sends `SSH_FXP_CLOSE` before returning. Filenames are decoded with `from_utf8_lossy`.
- `SftpError::Protocol` and `SftpError::Io` are "transport errors": `is_transport_error()` returns `true` for them, and `SshSessionManager` evicts the cached session on them.
- All recursive paths read children through `RemoteFsBackend::read_dir_raw`, and pane listings use `list_dir`/`list_parsed`. Both reach `SftpClient::read_dir`, except in tests, where mock backends implement `read_dir_raw` directly.
  - `download_entry_recursive` builds `local_dst.join(&raw.filename)`.
  - `copy_remote_entry_recursive` builds `dst.join(&raw.filename)`, and `RemotePath::join` normalizes `..`.
  - The recursive delete loop builds `dir.join(&raw.filename)`.
- `SshSessionManager::download_file` opens the local file with `create + write + truncate`. `copy_remote_file_same_host` (which uses `copy-data` or falls back to streaming) and `stream_between_sessions` open the destination with `SSH_FXF_CREAT | SSH_FXF_TRUNC`.
- Every caller of these write paths targets a path that is either verified absent beforehand (fresh transfers, and descendants inside a directory this transfer just created) or a unique staging path (`Overwrite`). `remote_ops` is the only caller of `download_file`.

## Goals / Non-Goals

**Goals:**
- Reject unsafe entry names at a single choke point that covers every SFTP directory read in production.
- Make the guarantee hold even if a future backend or call path bypasses that choke point.
- Make destination writes immune to symlinks or files planted earlier in the same transfer.

**Non-Goals:**
- Validating symlink target strings. Symlinks are preserved verbatim by spec.
- Bounding `read_dir_raw` entry counts for recursive transfers.
- Changing lossy UTF-8 decoding of remote names.
- Changing the upload path (local → remote), whose names come from the local filesystem.

## Decisions

### D1. One shared strict validator: `location::is_safe_entry_name(&str) -> bool`

The validator returns `true` only for a non-empty name that is not `.` or `..` and contains no `/` and no `\0`. It does not trim whitespace and does not reject `\`.

- It lives in `location.rs` next to the other POSIX path helpers, so both `ssh::sftp` and `remote_ops` can use it without a dependency cycle.
- Alternative: reuse `ops::validate_entry_name`. Rejected, because that function trims surrounding whitespace for user-typed names, while remote names with leading or trailing spaces are legitimate and must pass through unchanged.

### D2. Fail the whole directory read and keep the session

`SftpClient::read_dir` checks every name as it reads batches. On the first invalid name it records the error, stops reading, still closes the handle, and returns the error. This reuses the existing `read_err` → close → return flow.

- The error is a new variant, `SftpError::InvalidEntryName(String)`.
  - The `String` holds the offending name, escaped with `{:?}` and truncated to a short length so that control characters cannot corrupt the status bar.
  - `is_transport_error()` returns `false` for it, because the stream is still synchronized. Session eviction therefore does not happen, which satisfies the "session remains usable" scenario.
  - `display_message()` returns `"Server returned an invalid entry name: {name}"`.
- Alternative: skip invalid entries silently. Rejected, because in a copy this would produce an incomplete result that looks successful, and a conforming POSIX server can never produce such names anyway.
- Alternative: report it as `SftpError::Protocol`. Rejected, because that would needlessly evict and reconnect the session.

### D3. Defense in depth in `remote_ops` recursion

`download_entry_recursive`, `copy_remote_entry_recursive`, and the recursive delete loop each check `is_safe_entry_name(&raw.filename)` right after the existing `.`/`..` skip. On failure they return `RemoteFsError::Message` with the same wording, so existing cleanup handles it like any other mid-transfer failure (partial destination removed, Move sources kept).

- This is the layer that the `remote_ops` unit tests can exercise, because their mock backends bypass `SftpClient`.
- It costs one extra linear scan per entry, which is negligible.

### D4. Exclusive creation for every remote-sourced write

- **Local download:** `download_file` opens with `OpenOptions::new().write(true).create_new(true)`, which is `O_CREAT | O_EXCL`. On macOS, `O_EXCL` fails with `EEXIST` on an existing symlink instead of following it.
- **Remote destination:** `copy_remote_file_same_host` (including the `copy-data` open) and `stream_between_sessions` use `SSH_FXF_WRITE | SSH_FXF_CREAT | SSH_FXF_EXCL`. OpenSSH `sftp-server` maps this to `O_EXCL`.
- **Effect on the planted-symlink case:** the planted symlink is still created verbatim, but the subsequent same-name file fails with "already exists". A same-name directory already fails today, because `create_dir`/`mkdir` are exclusive.
- **Alternative:** detect duplicate names in `read_dir` and reject them. Rejected as the primary defense, for two reasons. Lossy UTF-8 decoding can legitimately map two distinct non-UTF-8 names to the same `String`, so rejecting duplicates would break listing those directories. And exclusive creation also closes TOCTOU races with other local processes, which duplicate detection would not.
- **Alternative:** `O_NOFOLLOW` without `O_EXCL`. Rejected, because it would still truncate an existing regular file at the destination.

### D5. Tests

- **`sftp.rs`:** scripted `SSH_FXP_NAME` responses containing each invalid name. Assert `InvalidEntryName`, `is_transport_error() == false`, and that a `CLOSE` was sent. Add accepted cases: `" a "`, `"..."`, `".config"`, `"a\\b"`, and non-UTF-8 bytes.
- **`session.rs`:**
  - `download_file` to a path holding a symlink to a temp file fails, and the target's contents are unchanged.
  - The mock session records `EXCL` flags for remote-to-remote writes.
  - A listing that fails with `InvalidEntryName` keeps the session cached (no eviction).
- **`remote_ops.rs`:** a mock `read_dir_raw` returning `../x`, `/abs`, and `a/b` makes download, remote-to-remote copy, and delete fail without touching paths outside the temp destination, and a Move keeps its sources.

## Risks / Trade-offs

- [A non-conforming server or exotic filesystem exposes names containing `/`] → That directory becomes unbrowsable in zeropane, with a clear error message. This is acceptable: such names cannot be represented on macOS anyway.
- [An SFTP server ignores `SSH_FXF_EXCL`] → Behavior is no worse than today (truncate semantics). The local download side, the high-impact path, is enforced by the macOS kernel regardless.
- [A changed error wording breaks existing tests that assert on messages] → Update the affected assertions. No user-facing strings change except the new error message.
- [A future caller of `download_file` intentionally overwrites] → Document on the trait method that the destination must not exist, and that callers wanting replacement must stage.

## Migration Plan

No data or config migration. A plain revert of the change restores the old behavior.
