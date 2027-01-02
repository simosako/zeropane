//! Non-interactive `/usr/bin/ssh -s sftp` session lifecycle manager and pluggable backend trait.
//!
//! Keeps at most one cached SFTP session per [`SshTarget`], reuses it across directory navigation,
//! drains `stderr` on a bounded 8 KiB reader thread to prevent pipe deadlocks, evicts broken
//! sessions on transport errors, and terminates subprocesses immediately when unreferenced or
//! disconnected.

use std::collections::HashMap;
use std::fs::{File, OpenOptions};
use std::io::{BufReader, BufWriter, Read, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::fs::DirListing;
use crate::location::{ParsedSshLocation, RemotePath, SshTarget, normalize_posix_path};
use crate::ssh::sftp::{
    MAX_REMOTE_DIR_ENTRIES, RemotePrefixRead, SSH_FX_NO_SUCH_FILE, SSH_FXF_CREAT, SSH_FXF_EXCL,
    SSH_FXF_READ, SSH_FXF_WRITE, SftpAttrs, SftpClient, SftpCopyTarget, SftpError, SftpRawEntry,
    SftpWriteState, build_remote_dir_listing,
};

/// Monotonic counter for unique hidden backup names during non-POSIX overwrite renames.
static BACKUP_COUNTER: AtomicU64 = AtomicU64::new(1);

/// Error returned by cancellable remote filesystem operations.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RemoteFsError {
    Cancelled,
    Message(String),
}

impl RemoteFsError {
    /// Extracts a concise error message.
    #[must_use]
    pub fn into_message(self) -> String {
        match self {
            Self::Cancelled => "Cancelled".to_owned(),
            Self::Message(msg) => msg,
        }
    }
}

impl From<String> for RemoteFsError {
    fn from(msg: String) -> Self {
        Self::Message(msg)
    }
}

/// Absolute path to macOS system OpenSSH binary (invoked directly without a shell).
const SYSTEM_SSH_BIN: &str = "/usr/bin/ssh";

/// Maximum bytes retained in memory from a session's `stderr` stream (8 KiB).
const MAX_STDERR_BYTES: usize = 8 * 1024;

/// Maximum time to wait for the `stderr` drain thread to reach EOF after `ssh` exits on startup.
///
/// Bounded so background helpers (such as `ControlPersist` or `ProxyCommand` children) that keep
/// the `stderr` pipe open cannot stall startup error reporting indefinitely.
const STDERR_DRAIN_TIMEOUT: Duration = Duration::from_millis(200);

/// Classification returned by on-demand remote symlink `STAT` resolution.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RemoteStatKind {
    Directory,
    File {
        size_bytes: Option<u64>,
        mode: Option<u32>,
        modified: Option<SystemTime>,
    },
    Other,
}

impl RemoteStatKind {
    /// Classifies decoded SFTP `ATTRS` from `SSH_FXP_STAT`.
    #[must_use]
    pub fn from_attrs(attrs: SftpAttrs) -> Self {
        if attrs.is_dir() {
            Self::Directory
        } else if attrs.is_regular_file() || attrs.permissions.is_none() {
            Self::File {
                size_bytes: attrs.size,
                mode: attrs.permissions,
                modified: attrs.modified_system_time(),
            }
        } else {
            Self::Other
        }
    }
}

/// Narrow abstraction over SSH/SFTP operations so production uses `/usr/bin/ssh -s sftp` while
/// tests and headless scenes run deterministically with zero subprocess spawning.
pub trait RemoteFsBackend: Send + Sync {
    /// Resolves `parsed` (expanding `Home` / `HomeRelative` using the session's cached remote home)
    /// and lists that remote directory.
    fn list_parsed(
        &self,
        parsed: &ParsedSshLocation,
        now: SystemTime,
        is_cancelled: &(dyn Fn() -> bool + Send + Sync),
    ) -> Result<(RemotePath, DirListing), String>;

    /// Lists an already-resolved remote directory.
    fn list_dir(
        &self,
        remote: &RemotePath,
        now: SystemTime,
        is_cancelled: &(dyn Fn() -> bool + Send + Sync),
    ) -> Result<DirListing, String>;

    /// Resolves a remote symbolic link on demand via SFTP `STAT` (following symlinks).
    fn stat_follow(&self, remote: &RemotePath) -> Result<RemoteStatKind, String>;

    /// Queries metadata for `remote` without following symbolic links (`SSH_FXP_LSTAT`).
    /// Returns `Ok(None)` when the path does not exist (`SSH_FX_NO_SUCH_FILE`).
    fn lstat(&self, remote: &RemotePath) -> Result<Option<SftpAttrs>, String>;

    /// Reads raw entries of `remote` without entry truncation (used for recursive copies/deletes).
    fn read_dir_raw(
        &self,
        remote: &RemotePath,
        is_cancelled: &(dyn Fn() -> bool + Send + Sync),
    ) -> Result<Vec<SftpRawEntry>, RemoteFsError>;

    /// Creates a remote directory (`SSH_FXP_MKDIR`) with optional POSIX mode bits.
    fn mkdir(&self, remote: &RemotePath, permissions: Option<u32>) -> Result<(), String>;

    /// Removes a remote file or symbolic link without dereferencing (`SSH_FXP_REMOVE`).
    fn remove_file(&self, remote: &RemotePath) -> Result<(), String>;

    /// Removes an empty remote directory (`SSH_FXP_RMDIR`).
    fn rmdir(&self, remote: &RemotePath) -> Result<(), String>;

    /// Renames `old` to `new` on the same SSH host. When `overwrite` is `true`, uses
    /// `posix-rename@openssh.com` if advertised or falls back to a safe backup-swap sequence.
    fn rename(&self, old: &RemotePath, new: &RemotePath, overwrite: bool) -> Result<(), String>;

    /// Best-effort metadata application (`SSH_FXP_SETSTAT`) ignoring non-fatal server rejections
    /// while still propagating transport errors.
    fn setstat_best_effort(&self, remote: &RemotePath, attrs: SftpAttrs) -> Result<(), String>;

    /// Reads a remote symbolic link target path without dereferencing (`SSH_FXP_READLINK`).
    fn readlink(&self, remote: &RemotePath) -> Result<String, String>;

    /// Creates a remote symbolic link at `link` pointing to `target_path` (`SSH_FXP_SYMLINK`).
    fn symlink(&self, target_path: &str, link: &RemotePath) -> Result<(), String>;

    /// Streams an arbitrary [`Read`] payload to `remote_dst` exclusively (`O_CREAT | O_EXCL`)
    /// using bounded in-flight pipelined writes with zero local temporary files.
    fn upload_reader(
        &self,
        reader: &mut dyn Read,
        remote_dst: &RemotePath,
        attrs: SftpAttrs,
        is_cancelled: &(dyn Fn() -> bool + Send + Sync),
        on_progress: &mut dyn FnMut(u64),
    ) -> Result<u64, RemoteFsError>;

    /// Streams a local file to `remote_dst` exclusively (`O_CREAT | O_EXCL`) using bounded
    /// in-flight pipelined writes.
    fn upload_file(
        &self,
        local_src: &Path,
        remote_dst: &RemotePath,
        attrs: SftpAttrs,
        is_cancelled: &(dyn Fn() -> bool + Send + Sync),
        on_progress: &mut dyn FnMut(u64),
    ) -> Result<u64, RemoteFsError> {
        if is_cancelled() {
            return Err(RemoteFsError::Cancelled);
        }
        let mut local_file = File::open(local_src).map_err(|err| {
            RemoteFsError::Message(format!("Failed to open '{}': {err}", local_src.display()))
        })?;
        self.upload_reader(
            &mut local_file,
            remote_dst,
            attrs,
            is_cancelled,
            on_progress,
        )
    }

    /// Streams `remote_src` to a local file using bounded in-flight pipelined reads.
    ///
    /// `local_dst` must not already exist; implementations create it exclusively
    /// (`O_CREAT | O_EXCL`) and fail instead of truncating or following an existing file or
    /// symlink. When `local_mtime` is provided, it is applied directly on the open file descriptor
    /// before closing.
    fn download_file(
        &self,
        remote_src: &RemotePath,
        local_dst: &Path,
        known_size: Option<u64>,
        local_mtime: Option<u32>,
        is_cancelled: &(dyn Fn() -> bool + Send + Sync),
        on_progress: &mut dyn FnMut(u64),
    ) -> Result<u64, RemoteFsError>;

    /// Reads at most `max_bytes` from `remote_src` directly into memory with cooperative
    /// cancellation and zero local disk staging (used by bounded remote Quick Look previews).
    ///
    /// When `strict_max_size` is `true` and the file exceeds `max_bytes`, returns an empty
    /// `truncated: true` result without transferring payload chunks beyond the cap.
    fn read_file_prefix(
        &self,
        remote_src: &RemotePath,
        max_bytes: usize,
        strict_max_size: bool,
        is_cancelled: &(dyn Fn() -> bool + Send + Sync),
    ) -> Result<RemotePrefixRead, RemoteFsError>;

    /// Copies a regular file between two paths on the same SSH host, using OpenSSH `copy-data`
    /// when supported and falling back transparently to pipelined streaming.
    fn copy_remote_file_same_host(
        &self,
        src: &RemotePath,
        dst: &RemotePath,
        known_size: Option<u64>,
        dst_attrs: SftpAttrs,
        is_cancelled: &(dyn Fn() -> bool + Send + Sync),
        on_progress: &mut dyn FnMut(u64),
    ) -> Result<u64, RemoteFsError>;

    /// Streams a regular file directly between two distinct SSH hosts in bounded memory with
    /// deterministic lock ordering and zero local disk staging.
    fn copy_remote_file_cross_host(
        &self,
        src: &RemotePath,
        dst: &RemotePath,
        known_size: Option<u64>,
        dst_attrs: SftpAttrs,
        is_cancelled: &(dyn Fn() -> bool + Send + Sync),
        on_progress: &mut dyn FnMut(u64),
    ) -> Result<u64, RemoteFsError>;

    /// Returns currently cached/connected SSH targets in deterministic sorted order.
    fn active_targets(&self) -> Vec<SshTarget>;

    /// Disconnects and terminates a specific cached SSH target session if present.
    fn disconnect(&self, target: &SshTarget) -> bool;

    /// Disconnects and terminates all active SSH sessions immediately.
    fn disconnect_all(&self);
}

/// Builds the non-interactive `/usr/bin/ssh` argument vector for `target` without shell quoting.
#[must_use]
pub fn build_ssh_args(target: &SshTarget) -> Vec<String> {
    let mut args = vec![
        "-o".to_owned(),
        "BatchMode=yes".to_owned(),
        "-o".to_owned(),
        "ClearAllForwardings=yes".to_owned(),
        "-o".to_owned(),
        "ConnectTimeout=10".to_owned(),
        "-T".to_owned(),
        "-e".to_owned(),
        "none".to_owned(),
        "-s".to_owned(),
    ];
    if let Some(user) = &target.user {
        args.push("-l".to_owned());
        args.push(user.clone());
    }
    if let Some(port) = target.port {
        args.push("-p".to_owned());
        args.push(port.to_string());
    }
    args.push("--".to_owned());
    args.push(target.host.clone());
    args.push("sftp".to_owned());
    args
}

struct StderrState {
    bytes: Vec<u8>,
    finished: bool,
}

struct StderrDrainFinishGuard {
    inner: Arc<(Mutex<StderrState>, Condvar)>,
}

impl Drop for StderrDrainFinishGuard {
    fn drop(&mut self) {
        let (lock, cvar) = &*self.inner;
        let mut state = lock.lock().unwrap_or_else(PoisonError::into_inner);
        state.finished = true;
        cvar.notify_all();
    }
}

/// Rolling bounded 8 KiB buffer drained continuously from `ssh`'s `stderr` pipe.
#[derive(Clone)]
struct StderrBuffer {
    inner: Arc<(Mutex<StderrState>, Condvar)>,
}

impl StderrBuffer {
    fn empty() -> Self {
        Self {
            inner: Arc::new((
                Mutex::new(StderrState {
                    bytes: Vec::new(),
                    finished: true,
                }),
                Condvar::new(),
            )),
        }
    }

    fn spawn_drain(mut stderr: impl Read + Send + 'static) -> Self {
        let inner = Arc::new((
            Mutex::new(StderrState {
                bytes: Vec::new(),
                finished: false,
            }),
            Condvar::new(),
        ));
        let target = Arc::clone(&inner);
        let spawn_result = thread::Builder::new()
            .name("zeropane-ssh-stderr".to_owned())
            .spawn(move || {
                let _finish = StderrDrainFinishGuard {
                    inner: Arc::clone(&target),
                };
                let (lock, _) = &*target;
                let mut chunk = [0u8; 1024];
                loop {
                    match stderr.read(&mut chunk) {
                        Ok(0) => break,
                        Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
                        Err(_) => break,
                        Ok(n) => {
                            let mut state = lock.lock().unwrap_or_else(PoisonError::into_inner);
                            let slice = &chunk[..n];
                            if state.bytes.len() + slice.len() > MAX_STDERR_BYTES {
                                let overflow = (state.bytes.len() + slice.len())
                                    .saturating_sub(MAX_STDERR_BYTES);
                                let drain_len = overflow.min(state.bytes.len());
                                state.bytes.drain(..drain_len);
                            }
                            let keep = slice.len().min(MAX_STDERR_BYTES);
                            state.bytes.extend_from_slice(&slice[slice.len() - keep..]);
                        }
                    }
                }
            });
        if spawn_result.is_err() {
            let (lock, cvar) = &*inner;
            let mut state = lock.lock().unwrap_or_else(PoisonError::into_inner);
            state.finished = true;
            cvar.notify_all();
        }
        Self { inner }
    }

    /// Waits up to `timeout` for the `stderr` drain thread to reach EOF.
    ///
    /// Returns `true` if draining finished before `timeout`, or `false` if the pipe stayed open.
    fn wait_for_drain(&self, timeout: Duration) -> bool {
        let (lock, cvar) = &*self.inner;
        let guard = lock.lock().unwrap_or_else(PoisonError::into_inner);
        if guard.finished {
            return true;
        }
        let (guard, _) = cvar
            .wait_timeout_while(guard, timeout, |state| !state.finished)
            .unwrap_or_else(PoisonError::into_inner);
        guard.finished
    }

    fn concise_message(&self) -> Option<String> {
        let (lock, _) = &*self.inner;
        let guard = lock.lock().unwrap_or_else(PoisonError::into_inner);
        let text = String::from_utf8_lossy(&guard.bytes);
        extract_concise_ssh_error(&text)
    }
}

/// Extracts the most informative concise single-line SSH error reason from raw `stderr`.
#[must_use]
pub fn extract_concise_ssh_error(raw: &str) -> Option<String> {
    let lines: Vec<&str> = raw
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect();
    if lines.is_empty() {
        return None;
    }
    // Prefer lines mentioning explicit auth/host/connection errors over banner noise.
    let preferred = lines.iter().rev().find(|line| {
        let lower = line.to_ascii_lowercase();
        lower.contains("permission denied")
            || lower.contains("host key verification failed")
            || lower.contains("could not resolve")
            || lower.contains("connection refused")
            || lower.contains("connection timed out")
            || lower.contains("operation timed out")
            || lower.contains("no route to host")
            || lower.contains("connection closed")
            || lower.contains("subsystem request failed")
    });
    let chosen = preferred.copied().unwrap_or_else(|| lines[lines.len() - 1]);
    Some(chosen.to_owned())
}

/// Abstract single-target SFTP session trait used internally so `SshSessionManager` caching,
/// reuse, eviction, dual-host locking, and cleanup can be unit-tested without spawning `/usr/bin/ssh`.
trait ManagedSession: Send {
    fn remote_home(&self) -> &str;
    fn supports_posix_rename(&self) -> bool;
    fn read_dir(
        &mut self,
        path: &str,
        max_entries: usize,
        is_cancelled: &dyn Fn() -> bool,
    ) -> Result<(Vec<SftpRawEntry>, bool), SftpError>;
    fn stat(&mut self, path: &str) -> Result<SftpAttrs, SftpError>;
    fn lstat(&mut self, path: &str) -> Result<SftpAttrs, SftpError>;
    fn mkdir(&mut self, path: &str, permissions: Option<u32>) -> Result<(), SftpError>;
    fn remove(&mut self, path: &str) -> Result<(), SftpError>;
    fn rmdir(&mut self, path: &str) -> Result<(), SftpError>;
    fn rename(&mut self, oldpath: &str, newpath: &str) -> Result<(), SftpError>;
    fn posix_rename(&mut self, oldpath: &str, newpath: &str) -> Result<(), SftpError>;
    fn setstat(&mut self, path: &str, attrs: SftpAttrs) -> Result<(), SftpError>;
    fn readlink(&mut self, path: &str) -> Result<String, SftpError>;
    fn symlink(&mut self, targetpath: &str, linkpath: &str) -> Result<(), SftpError>;
    fn open(&mut self, path: &str, pflags: u32, attrs: SftpAttrs) -> Result<Vec<u8>, SftpError>;
    fn close(&mut self, handle: &[u8]) -> Result<(), SftpError>;
    fn read_file_pipelined(
        &mut self,
        handle: &[u8],
        known_size: Option<u64>,
        is_cancelled: &dyn Fn() -> bool,
        on_chunk: &mut dyn FnMut(&[u8]) -> Result<(), SftpError>,
    ) -> Result<u64, SftpError>;
    fn read_file_prefix(
        &mut self,
        path: &str,
        max_bytes: usize,
        strict_max_size: bool,
        is_cancelled: &dyn Fn() -> bool,
    ) -> Result<RemotePrefixRead, SftpError>;
    fn write_file_from_reader(
        &mut self,
        handle: &[u8],
        source: &mut dyn Read,
        is_cancelled: &dyn Fn() -> bool,
        on_progress: &mut dyn FnMut(u64),
    ) -> Result<u64, SftpError>;
    fn write_state_chunk(
        &mut self,
        state: &mut SftpWriteState,
        data: &[u8],
        is_cancelled: &dyn Fn() -> bool,
        on_progress: &mut dyn FnMut(u64),
    ) -> Result<(), SftpError>;
    fn write_state_finish(
        &mut self,
        state: &mut SftpWriteState,
        on_progress: &mut dyn FnMut(u64),
    ) -> Result<u64, SftpError>;
    fn write_state_abort(&mut self, state: &mut SftpWriteState) -> Result<(), SftpError>;
    fn copy_file_same_session(
        &mut self,
        target: &SftpCopyTarget<'_>,
        is_cancelled: &dyn Fn() -> bool,
        on_progress: &mut dyn FnMut(u64),
    ) -> Result<u64, SftpError>;
    fn stderr_hint(&self) -> Option<String>;
    fn kill_handle(&self) -> Option<Arc<ProcessKiller>> {
        None
    }
    fn terminate(&mut self);
}

/// Lock-independent kill handle for a live `/usr/bin/ssh` child process.
///
/// Stored outside the SFTP I/O `Mutex` so `disconnect()`, `disconnect_all()`, and `Drop` can
/// immediately `SIGKILL` a hung SSH subprocess without blocking on an in-flight `read_exact`.
struct ProcessKiller {
    child: Mutex<Option<Child>>,
}

impl ProcessKiller {
    fn new(child: Child) -> Arc<Self> {
        Arc::new(Self {
            child: Mutex::new(Some(child)),
        })
    }

    fn kill_nonblocking(&self) {
        let mut guard = self.child.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(child) = guard.as_mut() {
            let _ = child.kill();
        }
    }

    fn kill_and_reap(&self) {
        let mut guard = self.child.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(mut child) = guard.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

struct LiveSshSession {
    client: SftpClient<BufReader<ChildStdout>, BufWriter<ChildStdin>>,
    killer: Arc<ProcessKiller>,
    remote_home: String,
    stderr: StderrBuffer,
}

impl LiveSshSession {
    fn spawn(target: &SshTarget) -> Result<Self, String> {
        let args = build_ssh_args(target);
        let mut child = Command::new(SYSTEM_SSH_BIN)
            .args(&args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|err| format!("Failed to start {SYSTEM_SSH_BIN}: {err}"))?;

        let Some(stdin) = child.stdin.take() else {
            let _ = child.kill();
            let _ = child.wait();
            return Err("Failed to attach stdin to ssh".to_owned());
        };
        let Some(stdout) = child.stdout.take() else {
            let _ = child.kill();
            let _ = child.wait();
            return Err("Failed to attach stdout to ssh".to_owned());
        };
        let stderr = child
            .stderr
            .take()
            .map_or_else(StderrBuffer::empty, StderrBuffer::spawn_drain);

        let reader = BufReader::new(stdout);
        let writer = BufWriter::new(stdin);

        let mut client = match SftpClient::connect(reader, writer) {
            Ok(client) => client,
            Err(err) => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = stderr.wait_for_drain(STDERR_DRAIN_TIMEOUT);
                let reason = stderr
                    .concise_message()
                    .unwrap_or_else(|| err.display_message());
                return Err(format!("SSH {}: {reason}", target.display_label()));
            }
        };

        let remote_home = match client.realpath(".") {
            Ok(home) => normalize_posix_path(&home),
            Err(err) => {
                drop(client);
                let _ = child.kill();
                let _ = child.wait();
                let _ = stderr.wait_for_drain(STDERR_DRAIN_TIMEOUT);
                let reason = stderr
                    .concise_message()
                    .unwrap_or_else(|| err.display_message());
                return Err(format!("SSH {}: {reason}", target.display_label()));
            }
        };

        Ok(Self {
            client,
            killer: ProcessKiller::new(child),
            remote_home,
            stderr,
        })
    }
}

impl ManagedSession for LiveSshSession {
    fn remote_home(&self) -> &str {
        &self.remote_home
    }

    fn supports_posix_rename(&self) -> bool {
        self.client.supports_posix_rename()
    }

    fn read_dir(
        &mut self,
        path: &str,
        max_entries: usize,
        is_cancelled: &dyn Fn() -> bool,
    ) -> Result<(Vec<SftpRawEntry>, bool), SftpError> {
        self.client.read_dir(path, max_entries, is_cancelled)
    }

    fn stat(&mut self, path: &str) -> Result<SftpAttrs, SftpError> {
        self.client.stat(path)
    }

    fn lstat(&mut self, path: &str) -> Result<SftpAttrs, SftpError> {
        self.client.lstat(path)
    }

    fn mkdir(&mut self, path: &str, permissions: Option<u32>) -> Result<(), SftpError> {
        self.client.mkdir(path, permissions)
    }

    fn remove(&mut self, path: &str) -> Result<(), SftpError> {
        self.client.remove(path)
    }

    fn rmdir(&mut self, path: &str) -> Result<(), SftpError> {
        self.client.rmdir(path)
    }

    fn rename(&mut self, oldpath: &str, newpath: &str) -> Result<(), SftpError> {
        self.client.rename(oldpath, newpath)
    }

    fn posix_rename(&mut self, oldpath: &str, newpath: &str) -> Result<(), SftpError> {
        self.client.posix_rename(oldpath, newpath)
    }

    fn setstat(&mut self, path: &str, attrs: SftpAttrs) -> Result<(), SftpError> {
        self.client.setstat(path, attrs)
    }

    fn readlink(&mut self, path: &str) -> Result<String, SftpError> {
        self.client.readlink(path)
    }

    fn symlink(&mut self, targetpath: &str, linkpath: &str) -> Result<(), SftpError> {
        self.client.symlink(targetpath, linkpath)
    }

    fn open(&mut self, path: &str, pflags: u32, attrs: SftpAttrs) -> Result<Vec<u8>, SftpError> {
        self.client.open(path, pflags, attrs)
    }

    fn close(&mut self, handle: &[u8]) -> Result<(), SftpError> {
        self.client.close(handle)
    }

    fn read_file_pipelined(
        &mut self,
        handle: &[u8],
        known_size: Option<u64>,
        is_cancelled: &dyn Fn() -> bool,
        on_chunk: &mut dyn FnMut(&[u8]) -> Result<(), SftpError>,
    ) -> Result<u64, SftpError> {
        self.client
            .read_file_pipelined(handle, known_size, is_cancelled, on_chunk)
    }

    fn read_file_prefix(
        &mut self,
        path: &str,
        max_bytes: usize,
        strict_max_size: bool,
        is_cancelled: &dyn Fn() -> bool,
    ) -> Result<RemotePrefixRead, SftpError> {
        self.client
            .read_file_prefix(path, max_bytes, strict_max_size, is_cancelled)
    }

    fn write_file_from_reader(
        &mut self,
        handle: &[u8],
        source: &mut dyn Read,
        is_cancelled: &dyn Fn() -> bool,
        on_progress: &mut dyn FnMut(u64),
    ) -> Result<u64, SftpError> {
        let mut reader = source;
        self.client
            .write_stream_pipelined(handle, &mut reader, is_cancelled, on_progress)
    }

    fn write_state_chunk(
        &mut self,
        state: &mut SftpWriteState,
        data: &[u8],
        is_cancelled: &dyn Fn() -> bool,
        on_progress: &mut dyn FnMut(u64),
    ) -> Result<(), SftpError> {
        self.client
            .write_state_chunk(state, data, is_cancelled, on_progress)
    }

    fn write_state_finish(
        &mut self,
        state: &mut SftpWriteState,
        on_progress: &mut dyn FnMut(u64),
    ) -> Result<u64, SftpError> {
        self.client.write_state_finish(state, on_progress)
    }

    fn write_state_abort(&mut self, state: &mut SftpWriteState) -> Result<(), SftpError> {
        self.client.write_state_abort(state)
    }

    fn copy_file_same_session(
        &mut self,
        target: &SftpCopyTarget<'_>,
        is_cancelled: &dyn Fn() -> bool,
        on_progress: &mut dyn FnMut(u64),
    ) -> Result<u64, SftpError> {
        self.client
            .copy_file_same_session(target, is_cancelled, on_progress)
    }

    fn stderr_hint(&self) -> Option<String> {
        self.stderr.concise_message()
    }

    fn kill_handle(&self) -> Option<Arc<ProcessKiller>> {
        Some(Arc::clone(&self.killer))
    }

    fn terminate(&mut self) {
        self.killer.kill_and_reap();
    }
}

impl Drop for LiveSshSession {
    fn drop(&mut self) {
        self.terminate();
    }
}

struct SessionEntry {
    session: Mutex<Box<dyn ManagedSession>>,
    killer: Option<Arc<ProcessKiller>>,
}

type SessionHandle = Arc<SessionEntry>;
type SessionConnector =
    Arc<dyn Fn(&SshTarget) -> Result<Box<dyn ManagedSession>, String> + Send + Sync>;

/// Production SSH/SFTP session cache managing at most one live subprocess per [`SshTarget`].
pub struct SshSessionManager {
    sessions: Mutex<HashMap<SshTarget, SessionHandle>>,
    connector: SessionConnector,
}

impl Default for SshSessionManager {
    fn default() -> Self {
        Self::new()
    }
}

impl SshSessionManager {
    /// Creates a production session manager backed by macOS `/usr/bin/ssh -s sftp`.
    #[must_use]
    pub fn new() -> Self {
        Self::with_connector(Arc::new(|target| {
            LiveSshSession::spawn(target)
                .map(|session| Box::new(session) as Box<dyn ManagedSession>)
        }))
    }

    fn with_connector(connector: SessionConnector) -> Self {
        Self {
            sessions: Mutex::new(HashMap::new()),
            connector,
        }
    }

    fn get_or_connect(&self, target: &SshTarget) -> Result<SessionHandle, String> {
        {
            let guard = self.sessions.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some(existing) = guard.get(target) {
                return Ok(Arc::clone(existing));
            }
        }

        // Connect outside the map lock so concurrent connections to different hosts do not block.
        let mut created = (self.connector)(target)?;
        let raced_existing = {
            let mut guard = self.sessions.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some(existing) = guard.get(target) {
                Some(Arc::clone(existing))
            } else {
                let killer = created.kill_handle();
                let handle = Arc::new(SessionEntry {
                    session: Mutex::new(created),
                    killer,
                });
                guard.insert(target.clone(), Arc::clone(&handle));
                return Ok(handle);
            }
        };
        // Terminate duplicate connection outside the session table lock.
        created.terminate();
        Ok(raced_existing.unwrap_or_else(|| unreachable!()))
    }

    fn evict_if_same(&self, target: &SshTarget, handle: &SessionHandle) {
        let removed = {
            let mut guard = self.sessions.lock().unwrap_or_else(PoisonError::into_inner);
            if guard
                .get(target)
                .is_some_and(|cur| Arc::ptr_eq(cur, handle))
            {
                guard.remove(target)
            } else {
                None
            }
        };
        if let Some(stale) = removed {
            terminate_handle_async(stale);
        }
    }
}

fn terminate_handle_async(handle: SessionHandle) {
    // Kill the child immediately without waiting on the SFTP I/O mutex so any hung `read_exact`
    // unblocks right away with EOF.
    if let Some(killer) = &handle.killer {
        killer.kill_nonblocking();
    }
    let _ = thread::Builder::new()
        .name("zeropane-ssh-close".to_owned())
        .spawn(move || {
            handle
                .session
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .terminate();
        });
}

fn format_session_error(
    target: &SshTarget,
    err: &SftpError,
    stderr_hint: Option<String>,
) -> String {
    if err.is_transport_error() {
        let detail = stderr_hint.unwrap_or_else(|| err.display_message());
        format!("SSH {}: {detail}", target.display_label())
    } else {
        err.display_message()
    }
}

fn map_sftp_to_remote_err(
    target: &SshTarget,
    err: SftpError,
    stderr_hint: Option<String>,
) -> (bool, RemoteFsError) {
    match err {
        SftpError::Cancelled => (false, RemoteFsError::Cancelled),
        other => (
            other.is_transport_error(),
            RemoteFsError::Message(format_session_error(target, &other, stderr_hint)),
        ),
    }
}

fn make_backup_sibling(target: &RemotePath) -> RemotePath {
    let parent = target
        .parent()
        .unwrap_or_else(|| RemotePath::new(target.target.clone(), "/"));
    let seq = BACKUP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let pid = std::process::id();
    let base: String = target
        .display_name()
        .chars()
        .map(|c| if c == '/' || c == '\0' { '_' } else { c })
        .take(48)
        .collect();
    parent.join(&format!(".zeropane-backup-{pid}-{seq}-{base}"))
}

impl SshSessionManager {
    fn with_session<T>(
        &self,
        target: &SshTarget,
        f: impl FnOnce(&mut dyn ManagedSession) -> Result<T, SftpError>,
    ) -> Result<T, RemoteFsError> {
        let handle = self
            .get_or_connect(target)
            .map_err(RemoteFsError::Message)?;
        let result = {
            let mut session = handle
                .session
                .lock()
                .map_err(|_| RemoteFsError::Message("SSH session lock poisoned".to_owned()))?;
            match f(session.as_mut()) {
                Ok(val) => Ok(val),
                Err(err) => Err(map_sftp_to_remote_err(target, err, session.stderr_hint())),
            }
        };
        match result {
            Ok(val) => Ok(val),
            Err((evict, err)) => {
                if evict {
                    self.evict_if_same(target, &handle);
                }
                Err(err)
            }
        }
    }
}

impl RemoteFsBackend for SshSessionManager {
    fn list_parsed(
        &self,
        parsed: &ParsedSshLocation,
        now: SystemTime,
        is_cancelled: &(dyn Fn() -> bool + Send + Sync),
    ) -> Result<(RemotePath, DirListing), String> {
        self.with_session(&parsed.target, |session| {
            let resolved_path = parsed.path.resolve(session.remote_home());
            let remote_dir = RemotePath::new(parsed.target.clone(), resolved_path);
            let (raw, truncated) =
                session.read_dir(&remote_dir.path, MAX_REMOTE_DIR_ENTRIES, is_cancelled)?;
            let listing = build_remote_dir_listing(&remote_dir, raw, truncated, now);
            Ok((remote_dir, listing))
        })
        .map_err(RemoteFsError::into_message)
    }

    fn list_dir(
        &self,
        remote: &RemotePath,
        now: SystemTime,
        is_cancelled: &(dyn Fn() -> bool + Send + Sync),
    ) -> Result<DirListing, String> {
        self.with_session(&remote.target, |session| {
            let (raw, truncated) =
                session.read_dir(&remote.path, MAX_REMOTE_DIR_ENTRIES, is_cancelled)?;
            Ok(build_remote_dir_listing(remote, raw, truncated, now))
        })
        .map_err(RemoteFsError::into_message)
    }

    fn stat_follow(&self, remote: &RemotePath) -> Result<RemoteStatKind, String> {
        self.with_session(&remote.target, |session| {
            session.stat(&remote.path).map(RemoteStatKind::from_attrs)
        })
        .map_err(RemoteFsError::into_message)
    }

    fn lstat(&self, remote: &RemotePath) -> Result<Option<SftpAttrs>, String> {
        self.with_session(&remote.target, |session| {
            match session.lstat(&remote.path) {
                Ok(attrs) => Ok(Some(attrs)),
                Err(SftpError::Status {
                    code: SSH_FX_NO_SUCH_FILE,
                    ..
                }) => Ok(None),
                Err(err) => Err(err),
            }
        })
        .map_err(RemoteFsError::into_message)
    }

    fn read_dir_raw(
        &self,
        remote: &RemotePath,
        is_cancelled: &(dyn Fn() -> bool + Send + Sync),
    ) -> Result<Vec<SftpRawEntry>, RemoteFsError> {
        self.with_session(&remote.target, |session| {
            session
                .read_dir(&remote.path, usize::MAX, is_cancelled)
                .map(|(entries, _)| entries)
        })
    }

    fn mkdir(&self, remote: &RemotePath, permissions: Option<u32>) -> Result<(), String> {
        self.with_session(&remote.target, |session| {
            session.mkdir(&remote.path, permissions)
        })
        .map_err(RemoteFsError::into_message)
    }

    fn remove_file(&self, remote: &RemotePath) -> Result<(), String> {
        self.with_session(&remote.target, |session| session.remove(&remote.path))
            .map_err(RemoteFsError::into_message)
    }

    fn rmdir(&self, remote: &RemotePath) -> Result<(), String> {
        self.with_session(&remote.target, |session| session.rmdir(&remote.path))
            .map_err(RemoteFsError::into_message)
    }

    fn rename(&self, old: &RemotePath, new: &RemotePath, overwrite: bool) -> Result<(), String> {
        if old.target != new.target {
            return Err("Cannot rename across different SSH hosts".to_owned());
        }
        self.with_session(&old.target, |session| {
            if !overwrite {
                return session.rename(&old.path, &new.path);
            }
            if session.supports_posix_rename() {
                return session.posix_rename(&old.path, &new.path);
            }
            // Fallback for plain SFTP v3 servers without `posix-rename@openssh.com`:
            // move existing destination to a temporary backup sibling, rename, then delete backup.
            match session.lstat(&new.path) {
                Ok(existing_attrs) => {
                    let backup = make_backup_sibling(new);
                    session.rename(&new.path, &backup.path)?;
                    if let Err(err) = session.rename(&old.path, &new.path) {
                        if !err.is_transport_error() {
                            let _ = session.rename(&backup.path, &new.path);
                        }
                        return Err(err);
                    }
                    let cleanup = if existing_attrs.is_dir() && !existing_attrs.is_symlink() {
                        session.rmdir(&backup.path)
                    } else {
                        session.remove(&backup.path)
                    };
                    if let Err(err) = cleanup
                        && err.is_transport_error()
                    {
                        return Err(err);
                    }
                    Ok(())
                }
                Err(SftpError::Status {
                    code: SSH_FX_NO_SUCH_FILE,
                    ..
                }) => session.rename(&old.path, &new.path),
                Err(err) => Err(err),
            }
        })
        .map_err(RemoteFsError::into_message)
    }

    fn setstat_best_effort(&self, remote: &RemotePath, attrs: SftpAttrs) -> Result<(), String> {
        if attrs.permissions.is_none() && attrs.mtime.is_none() {
            return Ok(());
        }
        self.with_session(&remote.target, |session| {
            match session.setstat(&remote.path, attrs) {
                Ok(()) => Ok(()),
                Err(err) if err.is_transport_error() => Err(err),
                Err(_) => Ok(()),
            }
        })
        .map_err(RemoteFsError::into_message)
    }

    fn readlink(&self, remote: &RemotePath) -> Result<String, String> {
        self.with_session(&remote.target, |session| session.readlink(&remote.path))
            .map_err(RemoteFsError::into_message)
    }

    fn symlink(&self, target_path: &str, link: &RemotePath) -> Result<(), String> {
        self.with_session(&link.target, |session| {
            session.symlink(target_path, &link.path)
        })
        .map_err(RemoteFsError::into_message)
    }

    fn upload_reader(
        &self,
        reader: &mut dyn Read,
        remote_dst: &RemotePath,
        attrs: SftpAttrs,
        is_cancelled: &(dyn Fn() -> bool + Send + Sync),
        on_progress: &mut dyn FnMut(u64),
    ) -> Result<u64, RemoteFsError> {
        if is_cancelled() {
            return Err(RemoteFsError::Cancelled);
        }
        let pflags = SSH_FXF_WRITE | SSH_FXF_CREAT | SSH_FXF_EXCL;
        let open_attrs = SftpAttrs {
            size: None,
            permissions: attrs.permissions.map(|m| m & 0o7777),
            mtime: None,
        };
        let bytes = self.with_session(&remote_dst.target, |session| {
            let handle = session.open(&remote_dst.path, pflags, open_attrs)?;
            let write_res =
                session.write_file_from_reader(&handle, reader, is_cancelled, on_progress);
            let transport_broken = write_res
                .as_ref()
                .err()
                .is_some_and(SftpError::is_transport_error);
            if !transport_broken
                && let Err(close_err) = session.close(&handle)
                && (write_res.is_ok() || close_err.is_transport_error())
            {
                return Err(close_err);
            }
            let written = write_res?;
            // Best-effort permission + mtime preservation after close.
            let meta_attrs = SftpAttrs {
                size: None,
                permissions: attrs.permissions.map(|m| m & 0o7777),
                mtime: attrs.mtime,
            };
            if (meta_attrs.permissions.is_some() || meta_attrs.mtime.is_some())
                && let Err(err) = session.setstat(&remote_dst.path, meta_attrs)
                && err.is_transport_error()
            {
                return Err(err);
            }
            Ok(written)
        })?;
        Ok(bytes)
    }

    fn download_file(
        &self,
        remote_src: &RemotePath,
        local_dst: &Path,
        known_size: Option<u64>,
        local_mtime: Option<u32>,
        is_cancelled: &(dyn Fn() -> bool + Send + Sync),
        on_progress: &mut dyn FnMut(u64),
    ) -> Result<u64, RemoteFsError> {
        if is_cancelled() {
            return Err(RemoteFsError::Cancelled);
        }
        let mut local_file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(local_dst)
            .map_err(|err| {
                RemoteFsError::Message(format!("Failed to create '{}': {err}", local_dst.display()))
            })?;

        let bytes = self.with_session(&remote_src.target, |session| {
            let handle = session.open(&remote_src.path, SSH_FXF_READ, SftpAttrs::default())?;
            let read_res =
                session.read_file_pipelined(&handle, known_size, is_cancelled, &mut |chunk| {
                    local_file
                        .write_all(chunk)
                        .map_err(|err| SftpError::Status {
                            code: crate::ssh::sftp::SSH_FX_FAILURE,
                            message: format!("Failed to write '{}': {err}", local_dst.display()),
                        })?;
                    on_progress(chunk.len() as u64);
                    Ok(())
                });
            let transport_broken = read_res
                .as_ref()
                .err()
                .is_some_and(SftpError::is_transport_error);
            if !transport_broken
                && let Err(close_err) = session.close(&handle)
                && (read_res.is_ok() || close_err.is_transport_error())
            {
                return Err(close_err);
            }
            read_res
        })?;

        local_file.flush().map_err(|err| {
            RemoteFsError::Message(format!("Failed to flush '{}': {err}", local_dst.display()))
        })?;
        if let Some(mtime_secs) = local_mtime {
            let _ =
                local_file.set_modified(UNIX_EPOCH + Duration::from_secs(u64::from(mtime_secs)));
        }
        Ok(bytes)
    }

    fn read_file_prefix(
        &self,
        remote_src: &RemotePath,
        max_bytes: usize,
        strict_max_size: bool,
        is_cancelled: &(dyn Fn() -> bool + Send + Sync),
    ) -> Result<RemotePrefixRead, RemoteFsError> {
        if is_cancelled() {
            return Err(RemoteFsError::Cancelled);
        }
        self.with_session(&remote_src.target, |session| {
            session.read_file_prefix(&remote_src.path, max_bytes, strict_max_size, is_cancelled)
        })
    }

    fn copy_remote_file_same_host(
        &self,
        src: &RemotePath,
        dst: &RemotePath,
        known_size: Option<u64>,
        dst_attrs: SftpAttrs,
        is_cancelled: &(dyn Fn() -> bool + Send + Sync),
        on_progress: &mut dyn FnMut(u64),
    ) -> Result<u64, RemoteFsError> {
        if src.target != dst.target {
            return self.copy_remote_file_cross_host(
                src,
                dst,
                known_size,
                dst_attrs,
                is_cancelled,
                on_progress,
            );
        }
        let open_attrs = SftpAttrs {
            size: None,
            permissions: dst_attrs.permissions.map(|m| m & 0o7777),
            mtime: None,
        };
        let pflags = SSH_FXF_WRITE | SSH_FXF_CREAT | SSH_FXF_EXCL;
        self.with_session(&src.target, |session| {
            let copy_target = SftpCopyTarget {
                src_path: &src.path,
                dst_path: &dst.path,
                known_size,
                dst_pflags: pflags,
                dst_attrs: open_attrs,
            };
            let copied = session.copy_file_same_session(&copy_target, is_cancelled, on_progress)?;
            let meta_attrs = SftpAttrs {
                size: None,
                permissions: dst_attrs.permissions.map(|m| m & 0o7777),
                mtime: dst_attrs.mtime,
            };
            if (meta_attrs.permissions.is_some() || meta_attrs.mtime.is_some())
                && let Err(err) = session.setstat(&dst.path, meta_attrs)
                && err.is_transport_error()
            {
                return Err(err);
            }
            Ok(copied)
        })
    }

    fn copy_remote_file_cross_host(
        &self,
        src: &RemotePath,
        dst: &RemotePath,
        known_size: Option<u64>,
        dst_attrs: SftpAttrs,
        is_cancelled: &(dyn Fn() -> bool + Send + Sync),
        on_progress: &mut dyn FnMut(u64),
    ) -> Result<u64, RemoteFsError> {
        if src.target == dst.target {
            return self.copy_remote_file_same_host(
                src,
                dst,
                known_size,
                dst_attrs,
                is_cancelled,
                on_progress,
            );
        }
        if is_cancelled() {
            return Err(RemoteFsError::Cancelled);
        }

        let src_handle = self
            .get_or_connect(&src.target)
            .map_err(RemoteFsError::Message)?;
        let dst_handle = self
            .get_or_connect(&dst.target)
            .map_err(RemoteFsError::Message)?;

        // Acquire both host session locks in strict lexicographical authority order to prevent
        // lock-ordering deadlocks when concurrent transfers run in opposite directions.
        let src_first = src.target.authority() <= dst.target.authority();
        let (outcome, evict_src, evict_dst) = {
            let (mut first_guard, mut second_guard) = if src_first {
                let g1 = src_handle.session.lock().map_err(|_| {
                    RemoteFsError::Message("SSH source session lock poisoned".to_owned())
                })?;
                let g2 = dst_handle.session.lock().map_err(|_| {
                    RemoteFsError::Message("SSH destination session lock poisoned".to_owned())
                })?;
                (g1, g2)
            } else {
                let g1 = dst_handle.session.lock().map_err(|_| {
                    RemoteFsError::Message("SSH destination session lock poisoned".to_owned())
                })?;
                let g2 = src_handle.session.lock().map_err(|_| {
                    RemoteFsError::Message("SSH source session lock poisoned".to_owned())
                })?;
                (g1, g2)
            };

            let (src_sess, dst_sess): (&mut dyn ManagedSession, &mut dyn ManagedSession) =
                if src_first {
                    (first_guard.as_mut(), second_guard.as_mut())
                } else {
                    (second_guard.as_mut(), first_guard.as_mut())
                };

            stream_between_sessions(
                &src.target,
                src_sess,
                &src.path,
                &dst.target,
                dst_sess,
                &dst.path,
                known_size,
                dst_attrs,
                is_cancelled,
                on_progress,
            )
        };

        if evict_src {
            self.evict_if_same(&src.target, &src_handle);
        }
        if evict_dst {
            self.evict_if_same(&dst.target, &dst_handle);
        }
        outcome
    }

    fn active_targets(&self) -> Vec<SshTarget> {
        let guard = self.sessions.lock().unwrap_or_else(PoisonError::into_inner);
        let mut targets: Vec<SshTarget> = guard.keys().cloned().collect();
        targets.sort_by_key(SshTarget::authority);
        targets
    }

    fn disconnect(&self, target: &SshTarget) -> bool {
        let removed = self
            .sessions
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(target);
        if let Some(handle) = removed {
            terminate_handle_async(handle);
            true
        } else {
            false
        }
    }

    fn disconnect_all(&self) {
        let removed: Vec<SessionHandle> = self
            .sessions
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .drain()
            .map(|(_, handle)| handle)
            .collect();
        for handle in removed {
            terminate_handle_async(handle);
        }
    }
}

impl Drop for SshSessionManager {
    fn drop(&mut self) {
        let removed: Vec<SessionHandle> = self
            .sessions
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .drain()
            .map(|(_, handle)| handle)
            .collect();
        // Signal all live subprocesses before locking any session so hung I/O unblocks immediately.
        for handle in &removed {
            if let Some(killer) = &handle.killer {
                killer.kill_nonblocking();
            }
        }
        for handle in removed {
            if let Some(killer) = &handle.killer {
                killer.kill_and_reap();
            } else {
                handle
                    .session
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .terminate();
            }
        }
    }
}

#[expect(
    clippy::too_many_arguments,
    reason = "bridges two distinct locked SSH sessions for cross-host streaming"
)]
fn stream_between_sessions(
    src_target: &SshTarget,
    src_sess: &mut dyn ManagedSession,
    src_path: &str,
    dst_target: &SshTarget,
    dst_sess: &mut dyn ManagedSession,
    dst_path: &str,
    known_size: Option<u64>,
    dst_attrs: SftpAttrs,
    is_cancelled: &dyn Fn() -> bool,
    on_progress: &mut dyn FnMut(u64),
) -> (Result<u64, RemoteFsError>, bool, bool) {
    let read_handle = match src_sess.open(src_path, SSH_FXF_READ, SftpAttrs::default()) {
        Ok(h) => h,
        Err(err) => {
            let (evict, mapped) = map_sftp_to_remote_err(src_target, err, src_sess.stderr_hint());
            return (Err(mapped), evict, false);
        }
    };

    let open_attrs = SftpAttrs {
        size: None,
        permissions: dst_attrs.permissions.map(|m| m & 0o7777),
        mtime: None,
    };
    let write_handle = match dst_sess.open(
        dst_path,
        SSH_FXF_WRITE | SSH_FXF_CREAT | SSH_FXF_EXCL,
        open_attrs,
    ) {
        Ok(h) => h,
        Err(err) => {
            let evict_src = src_sess
                .close(&read_handle)
                .err()
                .is_some_and(|e| e.is_transport_error());
            let (evict_dst, mapped) =
                map_sftp_to_remote_err(dst_target, err, dst_sess.stderr_hint());
            return (Err(mapped), evict_src, evict_dst);
        }
    };

    let mut write_state = SftpWriteState::new(write_handle);
    let mut dst_err: Option<SftpError> = None;

    let read_res =
        src_sess.read_file_pipelined(&read_handle, known_size, is_cancelled, &mut |chunk| {
            if let Err(err) =
                dst_sess.write_state_chunk(&mut write_state, chunk, is_cancelled, on_progress)
            {
                let cancelled = matches!(err, SftpError::Cancelled);
                dst_err = Some(err);
                return Err(if cancelled {
                    SftpError::Cancelled
                } else {
                    SftpError::Status {
                        code: crate::ssh::sftp::SSH_FX_FAILURE,
                        message: "destination write failed".to_owned(),
                    }
                });
            }
            Ok(())
        });

    let mut evict_src = read_res
        .as_ref()
        .err()
        .is_some_and(SftpError::is_transport_error)
        && dst_err.is_none();
    let mut evict_dst = write_state.is_transport_broken();

    // Finish or drain destination pipeline, then close destination handle when healthy.
    let written_bytes = if read_res.is_ok() && dst_err.is_none() {
        match dst_sess.write_state_finish(&mut write_state, on_progress) {
            Ok(n) => n,
            Err(err) => {
                if err.is_transport_error() {
                    evict_dst = true;
                }
                if dst_err.is_none() {
                    dst_err = Some(err);
                }
                0
            }
        }
    } else {
        if let Err(abort_err) = dst_sess.write_state_abort(&mut write_state)
            && abort_err.is_transport_error()
        {
            evict_dst = true;
            if dst_err.is_none() {
                dst_err = Some(abort_err);
            }
        }
        0
    };

    if !evict_dst && let Err(close_err) = dst_sess.close(&write_state.handle) {
        if close_err.is_transport_error() {
            evict_dst = true;
        }
        if dst_err.is_none() && read_res.is_ok() {
            dst_err = Some(close_err);
        }
    }
    if !evict_src
        && let Err(close_err) = src_sess.close(&read_handle)
        && close_err.is_transport_error()
    {
        evict_src = true;
    }

    if let Some(err) = dst_err {
        let (evict, mapped) = map_sftp_to_remote_err(dst_target, err, dst_sess.stderr_hint());
        return (Err(mapped), evict_src, evict_dst || evict);
    }
    if let Err(err) = read_res {
        let (evict, mapped) = map_sftp_to_remote_err(src_target, err, src_sess.stderr_hint());
        return (Err(mapped), evict_src || evict, evict_dst);
    }

    // Best-effort metadata preservation on destination after close.
    let meta_attrs = SftpAttrs {
        size: None,
        permissions: dst_attrs.permissions.map(|m| m & 0o7777),
        mtime: dst_attrs.mtime,
    };
    if !evict_dst
        && (meta_attrs.permissions.is_some() || meta_attrs.mtime.is_some())
        && let Err(err) = dst_sess.setstat(dst_path, meta_attrs)
        && err.is_transport_error()
    {
        let (_, mapped) = map_sftp_to_remote_err(dst_target, err, dst_sess.stderr_hint());
        return (Err(mapped), evict_src, true);
    }

    (Ok(written_bytes), evict_src, evict_dst)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::location::RemotePathSpec;
    use crate::ssh::sftp::{SSH_FXF_TRUNC, SftpRawEntry};
    use std::io;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    struct FakeManagedSession {
        home: String,
        fail_transport: Arc<AtomicBool>,
        fail_invalid_entry_name: Arc<AtomicBool>,
        terminated: Arc<AtomicUsize>,
        files: Arc<Mutex<HashMap<String, Vec<u8>>>>,
        supports_posix: bool,
        posix_rename_calls: Arc<AtomicUsize>,
        plain_rename_calls: Arc<AtomicUsize>,
        open_flags: Arc<Mutex<Vec<(String, u32)>>>,
        same_host_copy_flags: Arc<Mutex<Vec<(String, u32)>>>,
        open_handles: HashMap<Vec<u8>, String>,
        next_handle: u32,
    }

    impl FakeManagedSession {
        fn new(home: &str, fail_transport: Arc<AtomicBool>, terminated: Arc<AtomicUsize>) -> Self {
            Self {
                home: home.to_owned(),
                fail_transport,
                fail_invalid_entry_name: Arc::new(AtomicBool::new(false)),
                terminated,
                files: Arc::new(Mutex::new(HashMap::new())),
                supports_posix: true,
                posix_rename_calls: Arc::new(AtomicUsize::new(0)),
                plain_rename_calls: Arc::new(AtomicUsize::new(0)),
                open_flags: Arc::new(Mutex::new(Vec::new())),
                same_host_copy_flags: Arc::new(Mutex::new(Vec::new())),
                open_handles: HashMap::new(),
                next_handle: 1,
            }
        }
    }

    impl ManagedSession for FakeManagedSession {
        fn remote_home(&self) -> &str {
            &self.home
        }

        fn supports_posix_rename(&self) -> bool {
            self.supports_posix
        }

        fn read_dir(
            &mut self,
            _path: &str,
            _max_entries: usize,
            _is_cancelled: &dyn Fn() -> bool,
        ) -> Result<(Vec<SftpRawEntry>, bool), SftpError> {
            if self.fail_transport.load(Ordering::SeqCst) {
                return Err(SftpError::Io(io::Error::new(
                    io::ErrorKind::BrokenPipe,
                    "broken pipe",
                )));
            }
            if self.fail_invalid_entry_name.load(Ordering::SeqCst) {
                return Err(SftpError::invalid_entry_name("../outside.txt"));
            }
            Ok((
                vec![SftpRawEntry {
                    filename: "hello.txt".to_owned(),
                    longname: String::new(),
                    attrs: SftpAttrs {
                        size: Some(42),
                        permissions: Some(0o100_644),
                        mtime: Some(1_700_000_000),
                    },
                }],
                false,
            ))
        }

        fn stat(&mut self, _path: &str) -> Result<SftpAttrs, SftpError> {
            Ok(SftpAttrs {
                size: Some(4096),
                permissions: Some(0o040_755),
                mtime: None,
            })
        }

        fn lstat(&mut self, path: &str) -> Result<SftpAttrs, SftpError> {
            let files = self.files.lock().expect("files");
            if let Some(data) = files.get(path) {
                Ok(SftpAttrs {
                    size: Some(data.len() as u64),
                    permissions: Some(0o100_644),
                    mtime: None,
                })
            } else {
                Err(SftpError::Status {
                    code: SSH_FX_NO_SUCH_FILE,
                    message: "No such file".to_owned(),
                })
            }
        }

        fn mkdir(&mut self, _path: &str, _permissions: Option<u32>) -> Result<(), SftpError> {
            Ok(())
        }

        fn remove(&mut self, path: &str) -> Result<(), SftpError> {
            self.files.lock().expect("files").remove(path);
            Ok(())
        }

        fn rmdir(&mut self, _path: &str) -> Result<(), SftpError> {
            Ok(())
        }

        fn rename(&mut self, oldpath: &str, newpath: &str) -> Result<(), SftpError> {
            self.plain_rename_calls.fetch_add(1, Ordering::SeqCst);
            let mut files = self.files.lock().expect("files");
            let data = files.remove(oldpath).ok_or_else(|| SftpError::Status {
                code: SSH_FX_NO_SUCH_FILE,
                message: "No such file".to_owned(),
            })?;
            files.insert(newpath.to_owned(), data);
            Ok(())
        }

        fn posix_rename(&mut self, oldpath: &str, newpath: &str) -> Result<(), SftpError> {
            self.posix_rename_calls.fetch_add(1, Ordering::SeqCst);
            let mut files = self.files.lock().expect("files");
            let data = files.remove(oldpath).ok_or_else(|| SftpError::Status {
                code: SSH_FX_NO_SUCH_FILE,
                message: "No such file".to_owned(),
            })?;
            files.insert(newpath.to_owned(), data);
            Ok(())
        }

        fn setstat(&mut self, _path: &str, _attrs: SftpAttrs) -> Result<(), SftpError> {
            Ok(())
        }

        fn readlink(&mut self, _path: &str) -> Result<String, SftpError> {
            Ok("/target".to_owned())
        }

        fn symlink(&mut self, _targetpath: &str, _linkpath: &str) -> Result<(), SftpError> {
            Ok(())
        }

        fn open(
            &mut self,
            path: &str,
            pflags: u32,
            _attrs: SftpAttrs,
        ) -> Result<Vec<u8>, SftpError> {
            if self.fail_transport.load(Ordering::SeqCst) {
                return Err(SftpError::Io(io::Error::new(
                    io::ErrorKind::BrokenPipe,
                    "broken pipe",
                )));
            }
            self.open_flags
                .lock()
                .expect("open flags")
                .push((path.to_owned(), pflags));
            if pflags & SSH_FXF_CREAT != 0 {
                let mut files = self.files.lock().expect("files");
                if pflags & SSH_FXF_EXCL != 0 && files.contains_key(path) {
                    return Err(SftpError::Status {
                        code: crate::ssh::sftp::SSH_FX_FAILURE,
                        message: "File exists".to_owned(),
                    });
                }
                if pflags & SSH_FXF_TRUNC != 0 || !files.contains_key(path) {
                    files.insert(path.to_owned(), Vec::new());
                }
            } else if !self.files.lock().expect("files").contains_key(path) {
                return Err(SftpError::Status {
                    code: SSH_FX_NO_SUCH_FILE,
                    message: "No such file".to_owned(),
                });
            }
            let h = format!("fh{}", self.next_handle).into_bytes();
            self.next_handle += 1;
            self.open_handles.insert(h.clone(), path.to_owned());
            Ok(h)
        }

        fn close(&mut self, handle: &[u8]) -> Result<(), SftpError> {
            self.open_handles.remove(handle);
            Ok(())
        }

        fn read_file_pipelined(
            &mut self,
            handle: &[u8],
            _known_size: Option<u64>,
            is_cancelled: &dyn Fn() -> bool,
            on_chunk: &mut dyn FnMut(&[u8]) -> Result<(), SftpError>,
        ) -> Result<u64, SftpError> {
            if is_cancelled() {
                return Err(SftpError::Cancelled);
            }
            let path = self
                .open_handles
                .get(handle)
                .cloned()
                .ok_or_else(|| SftpError::Protocol("bad handle".to_owned()))?;
            let data = self
                .files
                .lock()
                .expect("files")
                .get(&path)
                .cloned()
                .unwrap_or_default();
            for chunk in data.chunks(4096) {
                if is_cancelled() {
                    return Err(SftpError::Cancelled);
                }
                on_chunk(chunk)?;
            }
            Ok(data.len() as u64)
        }

        fn read_file_prefix(
            &mut self,
            path: &str,
            max_bytes: usize,
            strict_max_size: bool,
            is_cancelled: &dyn Fn() -> bool,
        ) -> Result<RemotePrefixRead, SftpError> {
            if is_cancelled() {
                return Err(SftpError::Cancelled);
            }
            if self.fail_transport.load(Ordering::SeqCst) {
                return Err(SftpError::Io(io::Error::new(
                    io::ErrorKind::BrokenPipe,
                    "broken pipe",
                )));
            }
            let files = self.files.lock().expect("files");
            let Some(data) = files.get(path) else {
                return Err(SftpError::Status {
                    code: SSH_FX_NO_SUCH_FILE,
                    message: "No such file".to_owned(),
                });
            };
            let total_size = Some(data.len() as u64);
            let truncated = data.len() > max_bytes;
            let bytes = if truncated {
                if strict_max_size {
                    Vec::new()
                } else {
                    data[..max_bytes].to_vec()
                }
            } else {
                data.clone()
            };
            Ok(RemotePrefixRead {
                bytes,
                total_size,
                truncated,
            })
        }

        fn write_file_from_reader(
            &mut self,
            handle: &[u8],
            source: &mut dyn Read,
            is_cancelled: &dyn Fn() -> bool,
            on_progress: &mut dyn FnMut(u64),
        ) -> Result<u64, SftpError> {
            let path = self
                .open_handles
                .get(handle)
                .cloned()
                .ok_or_else(|| SftpError::Protocol("bad handle".to_owned()))?;
            let mut out = Vec::new();
            let mut buf = [0u8; 4096];
            loop {
                if is_cancelled() {
                    return Err(SftpError::Cancelled);
                }
                let n = source.read(&mut buf)?;
                if n == 0 {
                    break;
                }
                out.extend_from_slice(&buf[..n]);
                on_progress(n as u64);
            }
            let total = out.len() as u64;
            self.files.lock().expect("files").insert(path, out);
            Ok(total)
        }

        fn write_state_chunk(
            &mut self,
            state: &mut SftpWriteState,
            data: &[u8],
            is_cancelled: &dyn Fn() -> bool,
            on_progress: &mut dyn FnMut(u64),
        ) -> Result<(), SftpError> {
            if is_cancelled() {
                return Err(SftpError::Cancelled);
            }
            if self.fail_transport.load(Ordering::SeqCst) {
                return Err(SftpError::Io(io::Error::new(
                    io::ErrorKind::BrokenPipe,
                    "dst broken pipe",
                )));
            }
            let path = self
                .open_handles
                .get(&state.handle)
                .cloned()
                .ok_or_else(|| SftpError::Protocol("bad handle".to_owned()))?;
            self.files
                .lock()
                .expect("files")
                .entry(path)
                .or_default()
                .extend_from_slice(data);
            on_progress(data.len() as u64);
            Ok(())
        }

        fn write_state_finish(
            &mut self,
            state: &mut SftpWriteState,
            _on_progress: &mut dyn FnMut(u64),
        ) -> Result<u64, SftpError> {
            let path = self
                .open_handles
                .get(&state.handle)
                .cloned()
                .ok_or_else(|| SftpError::Protocol("bad handle".to_owned()))?;
            let len = self
                .files
                .lock()
                .expect("files")
                .get(&path)
                .map_or(0, |v| v.len() as u64);
            Ok(len)
        }

        fn write_state_abort(&mut self, _state: &mut SftpWriteState) -> Result<(), SftpError> {
            Ok(())
        }

        fn copy_file_same_session(
            &mut self,
            target: &SftpCopyTarget<'_>,
            _is_cancelled: &dyn Fn() -> bool,
            on_progress: &mut dyn FnMut(u64),
        ) -> Result<u64, SftpError> {
            self.same_host_copy_flags
                .lock()
                .expect("copy flags")
                .push((target.dst_path.to_owned(), target.dst_pflags));
            let mut files = self.files.lock().expect("files");
            if target.dst_pflags & SSH_FXF_EXCL != 0 && files.contains_key(target.dst_path) {
                return Err(SftpError::Status {
                    code: crate::ssh::sftp::SSH_FX_FAILURE,
                    message: "File exists".to_owned(),
                });
            }
            let data = files
                .get(target.src_path)
                .cloned()
                .ok_or_else(|| SftpError::Status {
                    code: SSH_FX_NO_SUCH_FILE,
                    message: "No such file".to_owned(),
                })?;
            let len = data.len() as u64;
            files.insert(target.dst_path.to_owned(), data);
            on_progress(len);
            Ok(len)
        }

        fn stderr_hint(&self) -> Option<String> {
            Some("Connection closed by remote host".to_owned())
        }

        fn terminate(&mut self) {
            self.terminated.fetch_add(1, Ordering::SeqCst);
        }
    }

    #[test]
    fn build_ssh_args_enforces_noninteractive_flags_and_optional_overrides() {
        let simple = build_ssh_args(&SshTarget::new("prod-web"));
        assert_eq!(
            simple,
            vec![
                "-o",
                "BatchMode=yes",
                "-o",
                "ClearAllForwardings=yes",
                "-o",
                "ConnectTimeout=10",
                "-T",
                "-e",
                "none",
                "-s",
                "--",
                "prod-web",
                "sftp",
            ]
        );

        let full = build_ssh_args(
            &SshTarget::new("10.0.1.5")
                .with_user(Some("deploy".to_owned()))
                .with_port(Some(2222)),
        );
        let dash_dash_idx = full
            .iter()
            .position(|arg| arg == "--")
            .expect("-- separator");
        let subsystem_flag_idx = full
            .iter()
            .position(|arg| arg == "-s")
            .expect("-s subsystem flag");
        assert!(
            subsystem_flag_idx < dash_dash_idx,
            "-s must precede `--` so OpenSSH treats it as an option, not a remote command"
        );
        assert!(full.windows(2).any(|w| w == ["-l", "deploy"]));
        assert!(full.windows(2).any(|w| w == ["-p", "2222"]));
        assert_eq!(full[dash_dash_idx + 1], "10.0.1.5");
        assert_eq!(full.last().map(String::as_str), Some("sftp"));
    }

    #[test]
    fn session_manager_reuses_evicts_on_transport_error_and_cleans_up() {
        let spawns = Arc::new(AtomicUsize::new(0));
        let terminated = Arc::new(AtomicUsize::new(0));
        let fail_transport = Arc::new(AtomicBool::new(false));

        let spawns_c = Arc::clone(&spawns);
        let term_c = Arc::clone(&terminated);
        let fail_c = Arc::clone(&fail_transport);
        let manager = SshSessionManager::with_connector(Arc::new(move |_target| {
            spawns_c.fetch_add(1, Ordering::SeqCst);
            Ok(Box::new(FakeManagedSession::new(
                "/home/deploy",
                Arc::clone(&fail_c),
                Arc::clone(&term_c),
            )))
        }));

        let target = SshTarget::new("prod-web");
        let parsed = ParsedSshLocation {
            target: target.clone(),
            path: RemotePathSpec::HomeRelative("app".to_owned()),
        };

        // First call connects and resolves `/~/app` -> `/home/deploy/app`.
        let (resolved, listing) = manager
            .list_parsed(&parsed, SystemTime::now(), &|| false)
            .expect("first list");
        assert_eq!(resolved.path, "/home/deploy/app");
        assert_eq!(listing.entries.len(), 2); // `..` + `hello.txt`
        assert_eq!(spawns.load(Ordering::SeqCst), 1);
        assert_eq!(manager.active_targets(), vec![target.clone()]);

        // Second call reuses the cached session without spawning again.
        let _ = manager
            .list_dir(&resolved, SystemTime::now(), &|| false)
            .expect("second list reuses session");
        assert_eq!(spawns.load(Ordering::SeqCst), 1);

        // Transport failure evicts the broken session and surfaces stderr reason.
        fail_transport.store(true, Ordering::SeqCst);
        let err = manager
            .list_dir(&resolved, SystemTime::now(), &|| false)
            .expect_err("transport error");
        assert!(err.contains("Connection closed by remote host"));
        assert!(manager.active_targets().is_empty());

        // Subsequent call reconnects cleanly with a fresh session.
        fail_transport.store(false, Ordering::SeqCst);
        let _ = manager
            .list_dir(&resolved, SystemTime::now(), &|| false)
            .expect("reconnect succeeds");
        assert_eq!(spawns.load(Ordering::SeqCst), 2);
        assert_eq!(manager.active_targets(), vec![target.clone()]);

        // Explicit disconnect removes the session.
        assert!(manager.disconnect(&target));
        assert!(!manager.disconnect(&target));
        assert!(manager.active_targets().is_empty());
    }

    #[test]
    fn extract_concise_ssh_error_prefers_diagnostic_line() {
        let stderr =
            "Welcome to prod\nssh: connect to host 10.0.1.5 port 22: Operation timed out\n";
        assert_eq!(
            extract_concise_ssh_error(stderr).as_deref(),
            Some("ssh: connect to host 10.0.1.5 port 22: Operation timed out")
        );
    }

    #[test]
    fn session_manager_dual_host_streaming_lock_order_and_overwrite_rename_fallback() {
        let host_a = SshTarget::new("alpha");
        let host_b = SshTarget::new("beta");
        let files_a = Arc::new(Mutex::new(HashMap::from([(
            "/from_a.bin".to_owned(),
            b"payload-from-alpha".to_vec(),
        )])));
        let files_b = Arc::new(Mutex::new(HashMap::from([(
            "/from_b.bin".to_owned(),
            b"payload-from-beta".to_vec(),
        )])));
        let posix_calls = Arc::new(AtomicUsize::new(0));
        let plain_calls = Arc::new(AtomicUsize::new(0));

        let fa = Arc::clone(&files_a);
        let fb = Arc::clone(&files_b);
        let pc = Arc::clone(&posix_calls);
        let rc = Arc::clone(&plain_calls);
        let manager = Arc::new(SshSessionManager::with_connector(Arc::new(move |target| {
            let mut sess = FakeManagedSession::new(
                "/home/deploy",
                Arc::new(AtomicBool::new(false)),
                Arc::new(AtomicUsize::new(0)),
            );
            if target.host == "alpha" {
                sess.files = Arc::clone(&fa);
                sess.supports_posix = true;
            } else {
                sess.files = Arc::clone(&fb);
                sess.supports_posix = false;
            }
            sess.posix_rename_calls = Arc::clone(&pc);
            sess.plain_rename_calls = Arc::clone(&rc);
            Ok(Box::new(sess))
        })));

        // Concurrent opposing cross-host transfers (`alpha -> beta` and `beta -> alpha`) must
        // both succeed without deadlocking thanks to deterministic authority lock ordering.
        let m1 = Arc::clone(&manager);
        let ha1 = host_a.clone();
        let hb1 = host_b.clone();
        let t1 = thread::spawn(move || {
            let mut progress = 0u64;
            m1.copy_remote_file_cross_host(
                &RemotePath::new(ha1, "/from_a.bin"),
                &RemotePath::new(hb1, "/arrived_from_a.bin"),
                None,
                SftpAttrs::default(),
                &|| false,
                &mut |d| progress += d,
            )
            .expect("alpha -> beta")
        });

        let m2 = Arc::clone(&manager);
        let ha2 = host_a.clone();
        let hb2 = host_b.clone();
        let t2 = thread::spawn(move || {
            let mut progress = 0u64;
            m2.copy_remote_file_cross_host(
                &RemotePath::new(hb2, "/from_b.bin"),
                &RemotePath::new(ha2, "/arrived_from_b.bin"),
                None,
                SftpAttrs::default(),
                &|| false,
                &mut |d| progress += d,
            )
            .expect("beta -> alpha")
        });

        assert_eq!(t1.join().expect("join t1"), 18);
        assert_eq!(t2.join().expect("join t2"), 17);
        assert_eq!(
            files_b.lock().expect("fb").get("/arrived_from_a.bin"),
            Some(&b"payload-from-alpha".to_vec())
        );
        assert_eq!(
            files_a.lock().expect("fa").get("/arrived_from_b.bin"),
            Some(&b"payload-from-beta".to_vec())
        );

        // Overwrite rename on POSIX-capable host uses `posix_rename`.
        manager
            .rename(
                &RemotePath::new(host_a.clone(), "/arrived_from_b.bin"),
                &RemotePath::new(host_a.clone(), "/from_a.bin"),
                true,
            )
            .expect("posix overwrite rename");
        assert_eq!(posix_calls.load(Ordering::SeqCst), 1);

        // Overwrite rename on non-POSIX host uses backup-swap fallback via plain `rename`.
        manager
            .rename(
                &RemotePath::new(host_b.clone(), "/arrived_from_a.bin"),
                &RemotePath::new(host_b.clone(), "/from_b.bin"),
                true,
            )
            .expect("fallback overwrite rename");
        assert!(plain_calls.load(Ordering::SeqCst) >= 2);
        assert_eq!(
            files_b.lock().expect("fb").get("/from_b.bin"),
            Some(&b"payload-from-alpha".to_vec())
        );
    }

    #[test]
    fn session_manager_read_file_prefix_bounds_bytes_and_evicts_on_transport_error() {
        let target = SshTarget::new("preview-host");
        let files = Arc::new(Mutex::new(HashMap::from([(
            "/var/log/app.log".to_owned(),
            b"0123456789abcdef".to_vec(),
        )])));
        let fail_transport = Arc::new(AtomicBool::new(false));
        let terminated = Arc::new(AtomicUsize::new(0));

        let files_c = Arc::clone(&files);
        let fail_c = Arc::clone(&fail_transport);
        let term_c = Arc::clone(&terminated);
        let manager = SshSessionManager::with_connector(Arc::new(move |_| {
            let mut sess =
                FakeManagedSession::new("/home/deploy", Arc::clone(&fail_c), Arc::clone(&term_c));
            sess.files = Arc::clone(&files_c);
            Ok(Box::new(sess))
        }));

        let path = RemotePath::new(target.clone(), "/var/log/app.log");
        let full = manager
            .read_file_prefix(&path, 64, false, &|| false)
            .expect("full prefix");
        assert_eq!(full.bytes, b"0123456789abcdef");
        assert_eq!(full.total_size, Some(16));
        assert!(!full.truncated);

        let trunc = manager
            .read_file_prefix(&path, 6, false, &|| false)
            .expect("truncated prefix");
        assert_eq!(trunc.bytes, b"012345");
        assert_eq!(trunc.total_size, Some(16));
        assert!(trunc.truncated);

        let strict = manager
            .read_file_prefix(&path, 6, true, &|| false)
            .expect("strict prefix");
        assert!(strict.bytes.is_empty());
        assert_eq!(strict.total_size, Some(16));
        assert!(strict.truncated);

        // Transport failure evicts the cached session cleanly.
        assert_eq!(manager.active_targets(), vec![target.clone()]);
        fail_transport.store(true, Ordering::SeqCst);
        let err = manager
            .read_file_prefix(&path, 64, false, &|| false)
            .expect_err("transport error");
        assert!(matches!(err, RemoteFsError::Message(ref m) if m.contains("Connection closed")));
        assert!(manager.active_targets().is_empty());
    }

    #[test]
    fn session_manager_keeps_session_cached_after_invalid_entry_name() {
        let spawns = Arc::new(AtomicUsize::new(0));
        let fail_invalid = Arc::new(AtomicBool::new(false));
        let spawns_c = Arc::clone(&spawns);
        let fail_c = Arc::clone(&fail_invalid);

        let manager = SshSessionManager::with_connector(Arc::new(move |_| {
            spawns_c.fetch_add(1, Ordering::SeqCst);
            let mut sess = FakeManagedSession::new(
                "/home/deploy",
                Arc::new(AtomicBool::new(false)),
                Arc::new(AtomicUsize::new(0)),
            );
            sess.fail_invalid_entry_name = Arc::clone(&fail_c);
            Ok(Box::new(sess))
        }));

        let target = SshTarget::new("untrusted-host");
        let bad_dir = RemotePath::new(target.clone(), "/bad");
        let good_dir = RemotePath::new(target.clone(), "/good");

        fail_invalid.store(true, Ordering::SeqCst);
        let err = manager
            .list_dir(&bad_dir, SystemTime::now(), &|| false)
            .expect_err("invalid entry name must fail");
        assert_eq!(
            err,
            "Server returned an invalid entry name: \"../outside.txt\""
        );
        assert_eq!(manager.active_targets(), vec![target]);

        fail_invalid.store(false, Ordering::SeqCst);
        let listing = manager
            .list_dir(&good_dir, SystemTime::now(), &|| false)
            .expect("subsequent listing must reuse cached session");
        assert_eq!(listing.entries.len(), 2);
        assert_eq!(spawns.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn download_file_refuses_to_write_through_existing_symlink() {
        let dir = crate::test_support::TestDir::new("session_dl_excl");
        let victim = dir.join("victim.txt");
        let link = dir.join("dst_link");
        std::fs::write(&victim, b"original").expect("write victim");
        std::os::unix::fs::symlink(&victim, &link).expect("create symlink");

        let target = SshTarget::new("host");
        let files = Arc::new(Mutex::new(HashMap::from([(
            "/remote.txt".to_owned(),
            b"attacker".to_vec(),
        )])));
        let files_c = Arc::clone(&files);
        let manager = SshSessionManager::with_connector(Arc::new(move |_| {
            let mut sess = FakeManagedSession::new(
                "/home/deploy",
                Arc::new(AtomicBool::new(false)),
                Arc::new(AtomicUsize::new(0)),
            );
            sess.files = Arc::clone(&files_c);
            Ok(Box::new(sess))
        }));

        let err = manager
            .download_file(
                &RemotePath::new(target, "/remote.txt"),
                &link,
                Some(8),
                None,
                &|| false,
                &mut |_| {},
            )
            .expect_err("download must fail on pre-existing symlink");
        assert!(matches!(err, RemoteFsError::Message(ref m) if m.contains("Failed to create")));
        assert_eq!(std::fs::read(&victim).expect("read victim"), b"original");
    }

    #[test]
    fn remote_copies_open_destinations_with_excl_flag() {
        let host_a = SshTarget::new("alpha");
        let host_b = SshTarget::new("beta");
        let files_a = Arc::new(Mutex::new(HashMap::from([(
            "/src.bin".to_owned(),
            b"data".to_vec(),
        )])));
        let files_b = Arc::new(Mutex::new(HashMap::new()));
        let open_flags_b = Arc::new(Mutex::new(Vec::new()));
        let copy_flags_a = Arc::new(Mutex::new(Vec::new()));

        let fa = Arc::clone(&files_a);
        let fb = Arc::clone(&files_b);
        let ofb = Arc::clone(&open_flags_b);
        let cfa = Arc::clone(&copy_flags_a);
        let manager = SshSessionManager::with_connector(Arc::new(move |target| {
            let mut sess = FakeManagedSession::new(
                "/home/deploy",
                Arc::new(AtomicBool::new(false)),
                Arc::new(AtomicUsize::new(0)),
            );
            if target.host == "alpha" {
                sess.files = Arc::clone(&fa);
                sess.same_host_copy_flags = Arc::clone(&cfa);
            } else {
                sess.files = Arc::clone(&fb);
                sess.open_flags = Arc::clone(&ofb);
            }
            Ok(Box::new(sess))
        }));

        manager
            .copy_remote_file_same_host(
                &RemotePath::new(host_a.clone(), "/src.bin"),
                &RemotePath::new(host_a.clone(), "/same_dst.bin"),
                Some(4),
                SftpAttrs::default(),
                &|| false,
                &mut |_| {},
            )
            .expect("same-host copy");
        let same_flags = copy_flags_a.lock().expect("same flags");
        assert_eq!(
            same_flags.as_slice(),
            &[(
                "/same_dst.bin".to_owned(),
                SSH_FXF_WRITE | SSH_FXF_CREAT | SSH_FXF_EXCL,
            )]
        );

        manager
            .copy_remote_file_cross_host(
                &RemotePath::new(host_a, "/src.bin"),
                &RemotePath::new(host_b, "/cross_dst.bin"),
                Some(4),
                SftpAttrs::default(),
                &|| false,
                &mut |_| {},
            )
            .expect("cross-host copy");
        let cross_flags = open_flags_b.lock().expect("cross flags");
        assert_eq!(
            cross_flags.as_slice(),
            &[(
                "/cross_dst.bin".to_owned(),
                SSH_FXF_WRITE | SSH_FXF_CREAT | SSH_FXF_EXCL,
            )]
        );
    }

    #[test]
    fn stderr_buffer_empty_wait_returns_immediately() {
        let buf = StderrBuffer::empty();
        assert!(buf.wait_for_drain(Duration::from_secs(5)));
        assert_eq!(buf.concise_message(), None);
    }

    #[test]
    fn stderr_buffer_wait_for_drain_captures_delayed_output_before_eof() {
        struct GatedReader {
            gate: std::sync::mpsc::Receiver<()>,
            payload: &'static [u8],
            sent: bool,
        }

        impl Read for GatedReader {
            fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
                if self.sent {
                    return Ok(0);
                }
                let _ = self.gate.recv();
                let len = self.payload.len().min(buf.len());
                buf[..len].copy_from_slice(&self.payload[..len]);
                self.sent = true;
                Ok(len)
            }
        }

        let (tx, rx) = std::sync::mpsc::channel();
        let buf = StderrBuffer::spawn_drain(GatedReader {
            gate: rx,
            payload: b"Banner line\nPermission denied (publickey).\n",
            sent: false,
        });

        let releaser = thread::spawn(move || {
            thread::sleep(Duration::from_millis(25));
            let _ = tx.send(());
        });

        assert!(buf.wait_for_drain(Duration::from_millis(500)));
        assert_eq!(
            buf.concise_message().as_deref(),
            Some("Permission denied (publickey).")
        );
        releaser.join().expect("releaser joined");
    }

    #[test]
    fn stderr_buffer_wait_for_drain_times_out_when_pipe_stays_open() {
        struct HangingAfterChunkReader {
            first_chunk: Option<&'static [u8]>,
            release: std::sync::mpsc::Receiver<()>,
            first_chunk_delivered: Option<std::sync::mpsc::Sender<()>>,
        }

        impl Read for HangingAfterChunkReader {
            fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
                if let Some(chunk) = self.first_chunk.take() {
                    let len = chunk.len().min(buf.len());
                    buf[..len].copy_from_slice(&chunk[..len]);
                    return Ok(len);
                }
                if let Some(notify) = self.first_chunk_delivered.take() {
                    let _ = notify.send(());
                }
                let _ = self.release.recv();
                Ok(0)
            }
        }

        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let (delivered_tx, delivered_rx) = std::sync::mpsc::channel();
        let buf = StderrBuffer::spawn_drain(HangingAfterChunkReader {
            first_chunk: Some(b"Connection closed by remote host\n"),
            release: release_rx,
            first_chunk_delivered: Some(delivered_tx),
        });

        delivered_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("first stderr chunk should be read");

        assert!(!buf.wait_for_drain(Duration::from_millis(25)));
        assert_eq!(
            buf.concise_message().as_deref(),
            Some("Connection closed by remote host")
        );

        let _ = release_tx.send(());
        assert!(buf.wait_for_drain(Duration::from_secs(2)));
    }

    #[test]
    fn stderr_buffer_retains_rolling_tail_within_max_bytes() {
        let mut data = vec![b'x'; MAX_STDERR_BYTES + 128];
        let tail = b"\nPermission denied (publickey).\n";
        data.extend_from_slice(tail);

        let buf = StderrBuffer::spawn_drain(std::io::Cursor::new(data));
        assert!(buf.wait_for_drain(Duration::from_secs(2)));
        assert_eq!(
            buf.concise_message().as_deref(),
            Some("Permission denied (publickey).")
        );
        let (lock, _) = &*buf.inner;
        let state = lock.lock().expect("stderr state");
        assert!(state.bytes.len() <= MAX_STDERR_BYTES);
    }
}
