//! Non-interactive `/usr/bin/ssh -s sftp` session lifecycle manager and pluggable backend trait.
//!
//! Keeps at most one cached SFTP session per [`SshTarget`], reuses it across directory navigation,
//! drains `stderr` on a bounded 8 KiB reader thread to prevent pipe deadlocks, evicts broken
//! sessions on transport errors, and terminates subprocesses immediately when unreferenced or
//! disconnected.

use std::collections::HashMap;
use std::io::{BufReader, BufWriter, Read};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::SystemTime;

use crate::fs::DirListing;
use crate::location::{ParsedSshLocation, RemotePath, SshTarget, normalize_posix_path};
use crate::ssh::sftp::{
    MAX_REMOTE_DIR_ENTRIES, SftpAttrs, SftpClient, SftpError, build_remote_dir_listing,
};

/// Absolute path to macOS system OpenSSH binary (invoked directly without a shell).
const SYSTEM_SSH_BIN: &str = "/usr/bin/ssh";

/// Maximum bytes retained in memory from a session's `stderr` stream (8 KiB).
const MAX_STDERR_BYTES: usize = 8 * 1024;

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

/// Rolling bounded 8 KiB buffer drained continuously from `ssh`'s `stderr` pipe.
#[derive(Clone, Default)]
struct StderrBuffer {
    bytes: Arc<Mutex<Vec<u8>>>,
}

impl StderrBuffer {
    fn spawn_drain(mut stderr: impl Read + Send + 'static) -> Self {
        let buf = Self::default();
        let target = Arc::clone(&buf.bytes);
        let _ = thread::Builder::new()
            .name("zeropane-ssh-stderr".to_owned())
            .spawn(move || {
                let mut chunk = [0u8; 1024];
                loop {
                    match stderr.read(&mut chunk) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => {
                            if let Ok(mut guard) = target.lock() {
                                let slice = &chunk[..n];
                                if guard.len() + slice.len() > MAX_STDERR_BYTES {
                                    let overflow = (guard.len() + slice.len())
                                        .saturating_sub(MAX_STDERR_BYTES);
                                    let drain_len = overflow.min(guard.len());
                                    guard.drain(..drain_len);
                                }
                                let keep = slice.len().min(MAX_STDERR_BYTES);
                                guard.extend_from_slice(&slice[slice.len() - keep..]);
                            }
                        }
                    }
                }
            });
        buf
    }

    fn concise_message(&self) -> Option<String> {
        let guard = self.bytes.lock().ok()?;
        let text = String::from_utf8_lossy(&guard);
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
/// reuse, eviction, and cleanup can be unit-tested without spawning `/usr/bin/ssh`.
trait ManagedSession: Send {
    fn remote_home(&self) -> &str;
    fn read_dir(
        &mut self,
        path: &str,
        max_entries: usize,
        is_cancelled: &dyn Fn() -> bool,
    ) -> Result<(Vec<crate::ssh::sftp::SftpRawEntry>, bool), SftpError>;
    fn stat(&mut self, path: &str) -> Result<SftpAttrs, SftpError>;
    fn stderr_hint(&self) -> Option<String>;
    fn terminate(&mut self);
}

struct LiveSshSession {
    client: SftpClient<BufReader<ChildStdout>, BufWriter<ChildStdin>>,
    child: Child,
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
            .map(StderrBuffer::spawn_drain)
            .unwrap_or_default();

        let reader = BufReader::new(stdout);
        let writer = BufWriter::new(stdin);

        let mut client = match SftpClient::connect(reader, writer) {
            Ok(client) => client,
            Err(err) => {
                let _ = child.kill();
                let _ = child.wait();
                // Allow stderr drain thread a brief moment to collect final diagnostics if ssh exited.
                thread::sleep(std::time::Duration::from_millis(15));
                let reason = stderr
                    .concise_message()
                    .unwrap_or_else(|| err.display_message());
                return Err(format!("SSH {}: {reason}", target.display_label()));
            }
        };

        let remote_home = match client.realpath(".") {
            Ok(home) => normalize_posix_path(&home),
            Err(err) => {
                let _ = child.kill();
                let _ = child.wait();
                let reason = stderr
                    .concise_message()
                    .unwrap_or_else(|| err.display_message());
                return Err(format!("SSH {}: {reason}", target.display_label()));
            }
        };

        Ok(Self {
            client,
            child,
            remote_home,
            stderr,
        })
    }
}

impl ManagedSession for LiveSshSession {
    fn remote_home(&self) -> &str {
        &self.remote_home
    }

    fn read_dir(
        &mut self,
        path: &str,
        max_entries: usize,
        is_cancelled: &dyn Fn() -> bool,
    ) -> Result<(Vec<crate::ssh::sftp::SftpRawEntry>, bool), SftpError> {
        self.client.read_dir(path, max_entries, is_cancelled)
    }

    fn stat(&mut self, path: &str) -> Result<SftpAttrs, SftpError> {
        self.client.stat(path)
    }

    fn stderr_hint(&self) -> Option<String> {
        self.stderr.concise_message()
    }

    fn terminate(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Drop for LiveSshSession {
    fn drop(&mut self) {
        self.terminate();
    }
}

type SessionHandle = Arc<Mutex<Box<dyn ManagedSession>>>;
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
        if let Ok(guard) = self.sessions.lock()
            && let Some(existing) = guard.get(target)
        {
            return Ok(Arc::clone(existing));
        }

        // Connect outside the map lock so concurrent connections to different hosts do not block.
        let mut created = (self.connector)(target)?;
        let mut guard = self
            .sessions
            .lock()
            .map_err(|_| "SSH session table lock poisoned".to_owned())?;
        if let Some(existing) = guard.get(target) {
            created.terminate();
            return Ok(Arc::clone(existing));
        }
        let handle = Arc::new(Mutex::new(created));
        guard.insert(target.clone(), Arc::clone(&handle));
        Ok(handle)
    }

    fn evict_if_same(&self, target: &SshTarget, handle: &SessionHandle) {
        let removed = if let Ok(mut guard) = self.sessions.lock() {
            if guard
                .get(target)
                .is_some_and(|cur| Arc::ptr_eq(cur, handle))
            {
                guard.remove(target)
            } else {
                None
            }
        } else {
            None
        };
        if let Some(stale) = removed {
            terminate_handle_async(stale);
        }
    }
}

fn terminate_handle_async(handle: SessionHandle) {
    let _ = thread::Builder::new()
        .name("zeropane-ssh-close".to_owned())
        .spawn(move || {
            if let Ok(mut session) = handle.lock() {
                session.terminate();
            }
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

impl RemoteFsBackend for SshSessionManager {
    fn list_parsed(
        &self,
        parsed: &ParsedSshLocation,
        now: SystemTime,
        is_cancelled: &(dyn Fn() -> bool + Send + Sync),
    ) -> Result<(RemotePath, DirListing), String> {
        let handle = self.get_or_connect(&parsed.target)?;
        let result = {
            let mut session = handle
                .lock()
                .map_err(|_| "SSH session lock poisoned".to_owned())?;
            let resolved_path = parsed.path.resolve(session.remote_home());
            let remote_dir = RemotePath::new(parsed.target.clone(), resolved_path);
            match session.read_dir(&remote_dir.path, MAX_REMOTE_DIR_ENTRIES, is_cancelled) {
                Ok((raw, truncated)) => Ok((
                    remote_dir.clone(),
                    build_remote_dir_listing(&remote_dir, raw, truncated, now),
                )),
                Err(err) => Err((
                    err.is_transport_error(),
                    format_session_error(&parsed.target, &err, session.stderr_hint()),
                )),
            }
        };
        match result {
            Ok(ok) => Ok(ok),
            Err((evict, msg)) => {
                if evict {
                    self.evict_if_same(&parsed.target, &handle);
                }
                Err(msg)
            }
        }
    }

    fn list_dir(
        &self,
        remote: &RemotePath,
        now: SystemTime,
        is_cancelled: &(dyn Fn() -> bool + Send + Sync),
    ) -> Result<DirListing, String> {
        let handle = self.get_or_connect(&remote.target)?;
        let result = {
            let mut session = handle
                .lock()
                .map_err(|_| "SSH session lock poisoned".to_owned())?;
            match session.read_dir(&remote.path, MAX_REMOTE_DIR_ENTRIES, is_cancelled) {
                Ok((raw, truncated)) => Ok(build_remote_dir_listing(remote, raw, truncated, now)),
                Err(err) => Err((
                    err.is_transport_error(),
                    format_session_error(&remote.target, &err, session.stderr_hint()),
                )),
            }
        };
        match result {
            Ok(listing) => Ok(listing),
            Err((evict, msg)) => {
                if evict {
                    self.evict_if_same(&remote.target, &handle);
                }
                Err(msg)
            }
        }
    }

    fn stat_follow(&self, remote: &RemotePath) -> Result<RemoteStatKind, String> {
        let handle = self.get_or_connect(&remote.target)?;
        let result = {
            let mut session = handle
                .lock()
                .map_err(|_| "SSH session lock poisoned".to_owned())?;
            match session.stat(&remote.path) {
                Ok(attrs) => Ok(RemoteStatKind::from_attrs(attrs)),
                Err(err) => Err((
                    err.is_transport_error(),
                    format_session_error(&remote.target, &err, session.stderr_hint()),
                )),
            }
        };
        match result {
            Ok(kind) => Ok(kind),
            Err((evict, msg)) => {
                if evict {
                    self.evict_if_same(&remote.target, &handle);
                }
                Err(msg)
            }
        }
    }

    fn active_targets(&self) -> Vec<SshTarget> {
        let Ok(guard) = self.sessions.lock() else {
            return Vec::new();
        };
        let mut targets: Vec<SshTarget> = guard.keys().cloned().collect();
        targets.sort_by_key(SshTarget::authority);
        targets
    }

    fn disconnect(&self, target: &SshTarget) -> bool {
        let removed = if let Ok(mut guard) = self.sessions.lock() {
            guard.remove(target)
        } else {
            None
        };
        if let Some(handle) = removed {
            terminate_handle_async(handle);
            true
        } else {
            false
        }
    }

    fn disconnect_all(&self) {
        let removed: Vec<SessionHandle> = if let Ok(mut guard) = self.sessions.lock() {
            guard.drain().map(|(_, handle)| handle).collect()
        } else {
            Vec::new()
        };
        for handle in removed {
            terminate_handle_async(handle);
        }
    }
}

impl Drop for SshSessionManager {
    fn drop(&mut self) {
        if let Ok(mut guard) = self.sessions.lock() {
            for (_, handle) in guard.drain() {
                if let Ok(mut session) = handle.lock() {
                    session.terminate();
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::location::RemotePathSpec;
    use crate::ssh::sftp::SftpRawEntry;
    use std::io;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    struct FakeManagedSession {
        home: String,
        fail_transport: Arc<AtomicBool>,
        terminated: Arc<AtomicUsize>,
    }

    impl ManagedSession for FakeManagedSession {
        fn remote_home(&self) -> &str {
            &self.home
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
            Ok(Box::new(FakeManagedSession {
                home: "/home/deploy".to_owned(),
                fail_transport: Arc::clone(&fail_c),
                terminated: Arc::clone(&term_c),
            }))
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
}
