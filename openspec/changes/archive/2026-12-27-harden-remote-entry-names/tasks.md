# Tasks

## 1. Shared entry-name validator

- [x] 1.1 Add `location::is_safe_entry_name(&str) -> bool` (D1): rejects empty, `.`, `..`, any `/` or `\0`; no trimming. Add unit tests in `location.rs` covering every rejected form and the accepted forms `" a "`, `"..."`, `".config"`, `"a\\b"`, `"\u{FFFD}.txt"`; verify with `cargo test location`.

## 2. SFTP directory read validation

- [x] 2.1 Add `SftpError::InvalidEntryName(String)` with `is_transport_error() == false` and `display_message()` returning `Server returned an invalid entry name: <escaped, truncated name>` (D2); handle the new variant in every exhaustive `match` and verify `cargo clippy --all-targets -- -D warnings` passes.
- [x] 2.2 In `SftpClient::read_dir`, validate each batch entry after the `.`/`..` skip; on the first invalid name record `InvalidEntryName`, stop reading, still send `SSH_FXP_CLOSE`, and return the error. Add `sftp.rs` tests with scripted `SSH_FXP_NAME` responses for `/abs`, `a/../../x`, `sub/file`, NUL, and empty names asserting the error, non-transport classification, and that `CLOSE` was written; plus a test that accepted unusual names still list. Verify with `cargo test ssh::sftp`.
- [x] 2.3 Add a `session.rs` test where the mock session's `read_dir` returns `InvalidEntryName` through `list_dir`, asserting a concise error string and that the session stays cached (`active_targets` still contains the target); verify with `cargo test ssh::session`.

## 3. Defense in depth in recursive remote operations

- [x] 3.1 In `remote_ops.rs`, check `is_safe_entry_name(&raw.filename)` right after the `.`/`..` skip in `download_entry_recursive`, `copy_remote_entry_recursive`, and the recursive delete loop, returning `RemoteFsError::Message` with the same wording (D3).
- [x] 3.2 Add `remote_ops.rs` tests using the mock backend whose `read_dir_raw` returns `../outside.txt`, `/abs/path`, and `a/b`: a download into a temp dir fails and creates nothing outside it (assert sibling/parent directories unchanged), a Move keeps its sources, a remote-to-remote copy creates no destination entry outside the chosen directory, and recursive delete removes nothing outside the selected folder. Verify with `cargo test remote_ops`.

## 4. Exclusive destination creation

- [x] 4.1 Change `SshSessionManager::download_file` to open with `OpenOptions::new().write(true).create_new(true)` and document on the `RemoteFsBackend::download_file` trait method that `local_dst` must not exist (callers stage for overwrite) (D4). Add a `session.rs` test where `local_dst` is a symlink to an existing temp file: the call fails and the target's contents are unchanged. Verify with `cargo test ssh::session`.
- [x] 4.2 Change destination open flags in `copy_remote_file_same_host` (including the `copy-data` path) and `stream_between_sessions` from `SSH_FXF_CREAT | SSH_FXF_TRUNC` to `SSH_FXF_CREAT | SSH_FXF_EXCL`; extend the session mock to record open flags and add tests asserting `EXCL` is used for same-host and cross-host copies. Verify with `cargo test ssh::session`.
- [x] 4.3 Add a `remote_ops.rs` (or `app/tests/ssh.rs`) regression test for the duplicate-name attack: a mock listing returns `x` as a symlink and then `x` as a regular file; assert the transfer fails and the symlink target is untouched. Update the mock backends' `download_file` / remote write implementations to honor exclusive creation so the test reflects production semantics. Verify with `cargo test`.
- [x] 4.4 Confirm existing Overwrite/staging tests for downloads and remote copies still pass unchanged (`cargo test remote_ops app::tests::ssh`), demonstrating the "User-chosen Overwrite still replaces the existing destination" scenario.

## 5. Integration checks

- [x] 5.1 Run `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, and `cargo test`; all pass.
- [x] 5.2 Manually verify against a real OpenSSH server (e.g. `localhost`): browse, download a folder, same-host copy, cross-host copy (or two aliases of the same host), and delete still work, and an Overwrite download still replaces the target.

## Workflow follow-up

- Archive the change after review with `openspec-archive-change`, syncing the two ADDED requirements into `openspec/specs/remote-ssh-browsing/spec.md` and `openspec/specs/remote-ssh-file-operations/spec.md`.
