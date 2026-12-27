# Proposal

## Why

Remote SFTP directory reads currently trust every filename the server returns except `.` and `..`. A malicious or compromised SSH host can return names containing `/` (for example `/Users/me/.zshrc` or `a/../../x`), which recursive downloads join onto the local destination with `Path::join`. An absolute name replaces the destination path entirely, and a name containing `..` escapes the destination directory, so the server can write arbitrary files on the user's Mac. Recursive remote-to-remote copies normalize `..` the same way, so host A can write outside the chosen destination on host B. The server can also return one name twice, first as a symlink pointing at a sensitive local file and then as a regular file. Destination files are opened with create + truncate, which follows the planted symlink and overwrites its target.

zeropane is about to be published as OSS and connects to arbitrary user-chosen hosts. It must treat the remote side as untrusted input, the same way ZIP extraction already does.

## What Changes

- Every SFTP directory read validates each returned entry name. A name is accepted only if it is a single non-empty POSIX path component: not `.`, not `..`, and with no `/` or NUL byte. If a read returns any invalid name, the whole read fails with a concise non-transport error. The SSH session stays cached, because the SFTP stream is still synchronized. This covers pane listings, recursive downloads, recursive remote-to-remote copies, and recursive remote deletion.
- Recursive transfer workers re-check each child name before joining it onto a destination path (defense in depth, independent of the SFTP layer).
- Local download destinations are created exclusively (`O_CREAT | O_EXCL`), never by truncating an existing file. A pre-existing file or symlink at the destination path makes that entry fail instead of being written through.
- Remote-to-remote destination files (stream copy and `copy-data`) are opened with `SSH_FXF_CREAT | SSH_FXF_EXCL` instead of `SSH_FXF_TRUNC`. Server-side writes therefore never follow a symlink planted earlier in the same transfer.
- Regression tests cover the attack names listed above, duplicate symlink-then-file names, and session retention after a rejected listing.
- **Behavior change (not breaking for legitimate servers)**: if a directory contains names that no conforming POSIX server can produce, the directory now fails to list or transfer with an error instead of being processed.

## Capabilities

### New Capabilities

None.

### Modified Capabilities

- `remote-ssh-browsing`: adds a requirement that remote directory entry names are validated as safe single path components, and that a directory whose listing contains invalid names fails closed.
- `remote-ssh-file-operations`: adds a requirement that recursive remote transfers never write outside the chosen destination and never write through pre-existing destination files or symlinks.

## Impact

- Code: `src/ssh/sftp.rs` (`SftpClient::read_dir`, `SftpError`), `src/ssh/session.rs` (`download_file`, `copy_remote_file_same_host`, `stream_between_sessions`), `src/remote_ops.rs` (`download_entry_recursive`, `copy_remote_entry_recursive`, the recursive remote delete loop), and `src/location.rs` (shared entry-name validator).
- Tests: `src/ssh/sftp.rs`, `src/ssh/session.rs` and `src/remote_ops.rs` unit tests, plus the mock backends that implement the affected write paths.
- No new dependencies. Runtime cost is one linear scan per returned filename, which is negligible next to network I/O.
- Out of scope: validating symlink *target* strings, because symlinks are deliberately preserved verbatim, like `cp -R`. Also out of scope: bounding `read_dir_raw` entry counts for recursive transfers, which are currently unbounded and are tracked separately.
