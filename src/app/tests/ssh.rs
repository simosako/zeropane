use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rune::{Key, Mods};

use crate::fs::{self, DirEntry, DirListing, EntryKind};
use crate::location::{Location, ParsedSshLocation, RemotePath, SshTarget, parse_ssh_uri};
use crate::pane::{PaneLoadState, PaneSide};
use crate::preview::{DirSizeDisplay, PreviewContent, PreviewState};
use crate::ssh::config::SshHostEntry;
use crate::ssh::session::{RemoteFsBackend, RemoteFsError, RemoteStatKind};
use crate::ssh::sftp::{RemotePrefixRead, SftpAttrs, SftpRawEntry};

use super::*;

#[derive(Default)]
struct MockRemoteState {
    homes: HashMap<SshTarget, String>,
    listings: HashMap<RemotePath, Result<DirListing, String>>,
    stats: HashMap<RemotePath, Result<RemoteStatKind, String>>,
    files: HashMap<RemotePath, Result<Vec<u8>, String>>,
    active: HashSet<SshTarget>,
    list_calls: Vec<RemotePath>,
    stat_calls: Vec<RemotePath>,
    prefix_read_calls: Vec<RemotePath>,
    prefix_read_block_until_cancelled: bool,
    disconnect_calls: Vec<SshTarget>,
    disconnect_all_count: usize,
}

#[derive(Clone, Default)]
pub(super) struct MockRemoteBackend {
    inner: Arc<Mutex<MockRemoteState>>,
}

impl MockRemoteBackend {
    pub(super) fn new() -> Self {
        Self::default()
    }

    pub(super) fn set_home(&self, target: SshTarget, home: &str) {
        self.inner
            .lock()
            .expect("lock mock")
            .homes
            .insert(target, home.to_owned());
    }

    pub(super) fn set_listing(&self, remote: RemotePath, result: Result<DirListing, String>) {
        self.inner
            .lock()
            .expect("lock mock")
            .listings
            .insert(remote, result);
    }

    fn set_stat(&self, remote: RemotePath, result: Result<RemoteStatKind, String>) {
        self.inner
            .lock()
            .expect("lock mock")
            .stats
            .insert(remote, result);
    }

    fn set_file(&self, remote: RemotePath, result: Result<Vec<u8>, String>) {
        self.inner
            .lock()
            .expect("lock mock")
            .files
            .insert(remote, result);
    }

    fn set_prefix_read_block_until_cancelled(&self, block: bool) {
        self.inner
            .lock()
            .expect("lock mock")
            .prefix_read_block_until_cancelled = block;
    }

    fn prefix_read_calls(&self) -> Vec<RemotePath> {
        self.inner
            .lock()
            .expect("lock mock")
            .prefix_read_calls
            .clone()
    }

    pub(super) fn active_targets_snapshot(&self) -> Vec<SshTarget> {
        let mut out: Vec<SshTarget> = self
            .inner
            .lock()
            .expect("lock mock")
            .active
            .iter()
            .cloned()
            .collect();
        out.sort_by_key(SshTarget::authority);
        out
    }

    fn stat_call_count(&self) -> usize {
        self.inner.lock().expect("lock mock").stat_calls.len()
    }

    pub(super) fn list_call_count(&self) -> usize {
        self.inner.lock().expect("lock mock").list_calls.len()
    }

    fn disconnect_all_count(&self) -> usize {
        self.inner.lock().expect("lock mock").disconnect_all_count
    }
}

impl RemoteFsBackend for MockRemoteBackend {
    fn list_parsed(
        &self,
        parsed: &ParsedSshLocation,
        now: SystemTime,
        is_cancelled: &(dyn Fn() -> bool + Send + Sync),
    ) -> Result<(RemotePath, DirListing), String> {
        let home = {
            let guard = self.inner.lock().expect("lock mock");
            guard
                .homes
                .get(&parsed.target)
                .cloned()
                .unwrap_or_else(|| "/home/deploy".to_owned())
        };
        let remote = parsed.clone().into_remote_path(&home);
        let listing = self.list_dir(&remote, now, is_cancelled)?;
        Ok((remote, listing))
    }

    fn list_dir(
        &self,
        remote: &RemotePath,
        _now: SystemTime,
        _is_cancelled: &(dyn Fn() -> bool + Send + Sync),
    ) -> Result<DirListing, String> {
        let mut guard = self.inner.lock().expect("lock mock");
        guard.list_calls.push(remote.clone());
        match guard.listings.get(remote).cloned() {
            Some(Ok(listing)) => {
                guard.active.insert(remote.target.clone());
                Ok(listing)
            }
            Some(Err(err)) => Err(err),
            None => Err(format!("No such directory: {}", remote.path)),
        }
    }

    fn stat_follow(&self, remote: &RemotePath) -> Result<RemoteStatKind, String> {
        let mut guard = self.inner.lock().expect("lock mock");
        guard.stat_calls.push(remote.clone());
        guard
            .stats
            .get(remote)
            .cloned()
            .unwrap_or_else(|| Err("No such file or directory".to_owned()))
    }

    fn lstat(&self, _remote: &RemotePath) -> Result<Option<SftpAttrs>, String> {
        Ok(None)
    }

    fn read_dir_raw(
        &self,
        _remote: &RemotePath,
        _is_cancelled: &(dyn Fn() -> bool + Send + Sync),
    ) -> Result<Vec<SftpRawEntry>, RemoteFsError> {
        Ok(Vec::new())
    }

    fn mkdir(&self, _remote: &RemotePath, _permissions: Option<u32>) -> Result<(), String> {
        Ok(())
    }

    fn remove_file(&self, _remote: &RemotePath) -> Result<(), String> {
        Ok(())
    }

    fn rmdir(&self, _remote: &RemotePath) -> Result<(), String> {
        Ok(())
    }

    fn rename(&self, _old: &RemotePath, _new: &RemotePath, _overwrite: bool) -> Result<(), String> {
        Ok(())
    }

    fn setstat_best_effort(&self, _remote: &RemotePath, _attrs: SftpAttrs) -> Result<(), String> {
        Ok(())
    }

    fn readlink(&self, _remote: &RemotePath) -> Result<String, String> {
        Err("No such symlink".to_owned())
    }

    fn symlink(&self, _target_path: &str, _link: &RemotePath) -> Result<(), String> {
        Ok(())
    }

    fn upload_reader(
        &self,
        _reader: &mut dyn std::io::Read,
        _remote_dst: &RemotePath,
        _attrs: SftpAttrs,
        _is_cancelled: &(dyn Fn() -> bool + Send + Sync),
        _on_progress: &mut dyn FnMut(u64),
    ) -> Result<u64, RemoteFsError> {
        Ok(0)
    }

    fn download_file(
        &self,
        _remote_src: &RemotePath,
        _local_dst: &std::path::Path,
        _known_size: Option<u64>,
        _local_mtime: Option<u32>,
        _is_cancelled: &(dyn Fn() -> bool + Send + Sync),
        _on_progress: &mut dyn FnMut(u64),
    ) -> Result<u64, RemoteFsError> {
        Ok(0)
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
        let (entry, block_until_cancelled) = {
            let mut guard = self.inner.lock().expect("lock mock");
            guard.prefix_read_calls.push(remote_src.clone());
            (
                guard.files.get(remote_src).cloned(),
                guard.prefix_read_block_until_cancelled,
            )
        };
        if block_until_cancelled {
            let start = std::time::Instant::now();
            while start.elapsed() < Duration::from_secs(5) {
                if is_cancelled() {
                    return Err(RemoteFsError::Cancelled);
                }
                std::thread::sleep(Duration::from_millis(2));
            }
        }
        if is_cancelled() {
            return Err(RemoteFsError::Cancelled);
        }
        match entry {
            Some(Ok(data)) => {
                let total_size = Some(data.len() as u64);
                let truncated = data.len() > max_bytes;
                let bytes = if truncated {
                    if strict_max_size {
                        Vec::new()
                    } else {
                        data[..max_bytes].to_vec()
                    }
                } else {
                    data
                };
                Ok(RemotePrefixRead {
                    bytes,
                    total_size,
                    truncated,
                })
            }
            Some(Err(err)) => Err(RemoteFsError::Message(err)),
            None => Err(RemoteFsError::Message("No such file".to_owned())),
        }
    }

    fn copy_remote_file_same_host(
        &self,
        _src: &RemotePath,
        _dst: &RemotePath,
        _known_size: Option<u64>,
        _dst_attrs: SftpAttrs,
        _is_cancelled: &(dyn Fn() -> bool + Send + Sync),
        _on_progress: &mut dyn FnMut(u64),
    ) -> Result<u64, RemoteFsError> {
        Ok(0)
    }

    fn copy_remote_file_cross_host(
        &self,
        _src: &RemotePath,
        _dst: &RemotePath,
        _known_size: Option<u64>,
        _dst_attrs: SftpAttrs,
        _is_cancelled: &(dyn Fn() -> bool + Send + Sync),
        _on_progress: &mut dyn FnMut(u64),
    ) -> Result<u64, RemoteFsError> {
        Ok(0)
    }

    fn active_targets(&self) -> Vec<SshTarget> {
        self.active_targets_snapshot()
    }

    fn disconnect(&self, target: &SshTarget) -> bool {
        let mut guard = self.inner.lock().expect("lock mock");
        guard.disconnect_calls.push(target.clone());
        guard.active.remove(target)
    }

    fn disconnect_all(&self) {
        let mut guard = self.inner.lock().expect("lock mock");
        guard.disconnect_all_count += 1;
        guard.active.clear();
    }
}

fn remote_listing(dir: &RemotePath, entries: Vec<DirEntry>, truncated: bool) -> DirListing {
    let mut all = Vec::with_capacity(entries.len() + 1);
    if let Some(parent) = dir.parent() {
        all.push(DirEntry::parent_row(parent));
    }
    all.extend(entries);
    fs::sort_entries(&mut all, fs::SortSpec::default());
    DirListing {
        entries: all,
        dev_id: None,
        parent_dev_id: None,
        canonical_cwd: None,
        truncated,
    }
}

fn setup_remote_fixture() -> (
    TestWorkspace,
    PathBuf,
    PathBuf,
    MockRemoteBackend,
    SshTarget,
) {
    let (ws, left, right) = temp_workspace("ssh");
    std::fs::write(left.join("local.txt"), b"local data").expect("write local.txt");
    std::fs::write(right.join("right.txt"), b"right data").expect("write right.txt");

    let backend = MockRemoteBackend::new();
    let host = SshTarget::new("prod-web");
    backend.set_home(host.clone(), "/home/deploy");

    let home_dir = RemotePath::new(host.clone(), "/home/deploy");
    let logs_dir = RemotePath::new(host.clone(), "/var/log");
    let nginx_dir = RemotePath::new(host.clone(), "/var/log/nginx");
    let current_link = RemotePath::new(host.clone(), "/var/log/current");
    let app_dir = RemotePath::new(host.clone(), "/var/log/Service.app");
    let broken_link = RemotePath::new(host.clone(), "/var/log/broken.link");
    let file_link = RemotePath::new(host.clone(), "/var/log/latest.log");
    let syslog = RemotePath::new(host.clone(), "/var/log/syslog");

    backend.set_listing(
        home_dir.clone(),
        Ok(remote_listing(
            &home_dir,
            vec![
                DirEntry::from_parts(
                    "deploy.sh".to_owned(),
                    home_dir.join("deploy.sh"),
                    EntryKind::File,
                    Some(512),
                    "5m ago".to_owned(),
                )
                .with_mode(Some(0o100_755)),
            ],
            false,
        )),
    );

    backend.set_listing(
        logs_dir.clone(),
        Ok(remote_listing(
            &logs_dir,
            vec![
                DirEntry::from_parts(
                    "nginx".to_owned(),
                    nginx_dir.clone(),
                    EntryKind::Directory,
                    None,
                    "2m ago".to_owned(),
                )
                .with_mode(Some(0o040_755)),
                DirEntry::from_parts(
                    "Service.app".to_owned(),
                    app_dir.clone(),
                    EntryKind::Directory,
                    None,
                    "10m ago".to_owned(),
                )
                .with_mode(Some(0o040_755)),
                DirEntry::from_parts(
                    "syslog".to_owned(),
                    syslog.clone(),
                    EntryKind::File,
                    Some(8_192),
                    "1m ago".to_owned(),
                )
                .with_mode(Some(0o100_644)),
                DirEntry::from_parts(
                    "current".to_owned(),
                    current_link.clone(),
                    EntryKind::File,
                    Some(12),
                    "1m ago".to_owned(),
                )
                .with_symlink(true)
                .with_mode(Some(0o120_777)),
                DirEntry::from_parts(
                    "latest.log".to_owned(),
                    file_link.clone(),
                    EntryKind::File,
                    Some(18),
                    "1m ago".to_owned(),
                )
                .with_symlink(true)
                .with_mode(Some(0o120_777)),
                DirEntry::from_parts(
                    "broken.link".to_owned(),
                    broken_link.clone(),
                    EntryKind::File,
                    Some(9),
                    "1m ago".to_owned(),
                )
                .with_symlink(true)
                .with_mode(Some(0o120_777)),
            ],
            false,
        )),
    );

    backend.set_listing(
        nginx_dir.clone(),
        Ok(remote_listing(
            &nginx_dir,
            vec![DirEntry::from_parts(
                "access.log".to_owned(),
                nginx_dir.join("access.log"),
                EntryKind::File,
                Some(1_024),
                "just now".to_owned(),
            )],
            true, // truncated flag test
        )),
    );
    backend.set_listing(
        current_link.clone(),
        Ok(remote_listing(
            &current_link,
            vec![DirEntry::from_parts(
                "release.txt".to_owned(),
                current_link.join("release.txt"),
                EntryKind::File,
                Some(64),
                "just now".to_owned(),
            )],
            false,
        )),
    );

    backend.set_file(
        syslog,
        Ok(b"2026-12-27 INFO server started\n2026-12-27 INFO ready\n".to_vec()),
    );
    backend.set_file(
        file_link.clone(),
        Ok(b"latest symlinked log payload\n".to_vec()),
    );

    backend.set_stat(current_link, Ok(RemoteStatKind::Directory));
    backend.set_stat(
        file_link,
        Ok(RemoteStatKind::File {
            size_bytes: Some(4_096),
            mode: Some(0o100_640),
            modified: Some(UNIX_EPOCH + Duration::from_secs(1_700_000_000)),
        }),
    );
    backend.set_stat(broken_link, Err("No such file or directory".to_owned()));

    (ws, left, right, backend, host)
}

#[test]
fn ssh_navigation_path_jump_symlinks_history_and_enter_quick_look() {
    let (_ws, left, right, backend, host) = setup_remote_fixture();
    let mut state = real_dir_state(&left, &right);
    state.set_remote_backend(Arc::new(backend.clone()));
    let mut rt = runtime_with_keys(state);

    // 1. Path bar accepts ssh://prod-web/var/log from a local pane and loads with zero STAT calls.
    rt.update(|s, tx| {
        s.open_path_jump_for(PaneSide::Left, tx);
        s.path_jump_edit = rune::TextEdit::new("ssh://prod-web/var/log".to_owned());
        assert!(s.submit_path_jump(tx));
    });
    assert!(rt.state.path_jump.is_none());
    assert_eq!(rt.state.left.cwd, Location::ssh(host.clone(), "/var/log"));
    assert_eq!(rt.state.left.load_state, PaneLoadState::Ready);
    assert_eq!(rt.state.status_notice, None);
    assert_eq!(backend.stat_call_count(), 0);
    assert_eq!(backend.active_targets_snapshot(), vec![host.clone()]);

    // Remote .app folder is classified as a regular directory, never AppBundle.
    let app_idx = entry_index(&rt.state.left, "Service.app");
    assert_eq!(rt.state.left.entries[app_idx].kind, EntryKind::Directory);

    // 2. Pressing Enter on a remote regular file opens debounced bounded Quick Look.
    let syslog_idx = entry_index(&rt.state.left, "syslog");
    rt.state.left.select_index(syslog_idx);
    send_key(&mut rt, Key::Enter, Mods::default());
    let preview = rt.state.preview.as_ref().expect("remote Quick Look opened");
    assert_eq!(preview.target_pane, PaneSide::Right);
    assert_eq!(preview.entry_name, "syslog");
    assert!(matches!(preview.content, PreviewContent::Loading));
    assert!(rt.state.pending_remote_preview.is_some());
    assert!(rt.state.preview_size_job.is_none());
    assert!(rt.state.preview_thumbnail_job.is_none());
    assert!(
        backend.prefix_read_calls().is_empty(),
        "debounce window must delay SFTP prefix read until settled"
    );

    // Expire the debounce timer and poll -> bounded text preview loads cleanly.
    rt.state
        .pending_remote_preview
        .as_mut()
        .expect("pending remote preview")
        .due_at = std::time::Instant::now() - Duration::from_millis(1);
    rt.update(|s, tx| {
        assert!(s.poll(0.2, tx));
    });
    assert!(matches!(
        rt.state.preview.as_ref().map(|p| &p.content),
        Some(PreviewContent::Text(txt)) if txt.lines.len() == 2 && !txt.truncated
    ));
    assert_eq!(backend.prefix_read_calls().len(), 1);
    send_key(&mut rt, Key::Escape, Mods::default());
    assert!(rt.state.preview.is_none());

    // 3. Activating a remote symlink to a regular file resolves via on-demand STAT and opens
    // bounded Quick Look immediately (no cursor debounce).
    let file_link_idx = entry_index(&rt.state.left, "latest.log");
    rt.state.left.select_index(file_link_idx);
    send_key(&mut rt, Key::Enter, Mods::default());
    assert_eq!(backend.stat_call_count(), 1);
    let preview = rt.state.preview.as_ref().expect("symlink file Quick Look");
    assert_eq!(preview.entry_name, "latest.log");
    assert!(matches!(preview.content, PreviewContent::Text(_)));
    assert_eq!(backend.prefix_read_calls().len(), 2);
    send_key(&mut rt, Key::Escape, Mods::default());

    // 4. Activating a broken remote symlink reports a concise error without crashing.
    let broken_idx = entry_index(&rt.state.left, "broken.link");
    rt.state.left.select_index(broken_idx);
    send_key(&mut rt, Key::Enter, Mods::default());
    assert_eq!(backend.stat_call_count(), 2);
    assert!(
        rt.state
            .status_notice
            .as_deref()
            .is_some_and(|n| n.contains("broken.link"))
    );

    // 5. Activating a remote symlink to a directory navigates into it cleanly.
    let dir_link_idx = entry_index(&rt.state.left, "current");
    rt.state.left.select_index(dir_link_idx);
    send_key(&mut rt, Key::Enter, Mods::default());
    assert_eq!(backend.stat_call_count(), 3);
    assert_eq!(
        rt.state.left.cwd,
        Location::ssh(host.clone(), "/var/log/current")
    );

    // 6. Back/Forward history (`⌘[` / `⌘]`) works across remote directories, and entering a
    // truncated remote directory sets the truncation notice.
    let cmd = Mods {
        cmd: true,
        ..Mods::default()
    };
    send_key(&mut rt, Key::Command('['), cmd);
    assert_eq!(rt.state.left.cwd, Location::ssh(host.clone(), "/var/log"));
    let nginx_idx = entry_index(&rt.state.left, "nginx");
    rt.state.left.select_index(nginx_idx);
    send_key(&mut rt, Key::Enter, Mods::default());
    assert_eq!(
        rt.state.left.cwd,
        Location::ssh(host.clone(), "/var/log/nginx")
    );
    assert!(rt.state.left.truncated);
    assert!(
        rt.state
            .status_notice
            .as_deref()
            .is_some_and(|n| n.contains("truncated"))
    );

    // 7. Remote pane path editor prefills ssh:// URI, accepts remote POSIX paths, and returns local via file://.
    rt.update(|s, tx| {
        s.open_path_jump_for(PaneSide::Left, tx);
    });
    assert_eq!(rt.state.path_jump_edit.text, "ssh://prod-web/var/log/nginx");
    rt.update(|s, tx| {
        s.path_jump_edit = rune::TextEdit::new("/home/deploy".to_owned());
        assert!(s.submit_path_jump(tx));
    });
    assert_eq!(
        rt.state.left.cwd,
        Location::ssh(host.clone(), "/home/deploy")
    );

    let file_uri = format!("file://{}", left.display());
    rt.update(|s, tx| {
        s.open_path_jump_for(PaneSide::Left, tx);
        s.path_jump_edit = rune::TextEdit::new(file_uri);
        assert!(s.submit_path_jump(tx));
    });
    assert_eq!(rt.state.left.cwd, left);
    // Leaving the remote host in both panes disconnects its SSH session automatically.
    assert!(backend.active_targets_snapshot().is_empty());
}

#[test]
fn ssh_session_lifecycle_preserves_quick_look_shadow_and_persists_local_only() {
    let (_ws, left, right, backend, host) = setup_remote_fixture();
    let mut state = real_dir_state(&left, &right);
    state.set_remote_backend(Arc::new(backend.clone()));
    let mut rt = runtime_with_keys(state);

    // Connect left pane to prod-web while right pane remains local.
    let parsed = parse_ssh_uri("ssh://prod-web/var/log").expect("parse uri");
    rt.update(|s, tx| s.connect_ssh_pane(PaneSide::Left, parsed, tx));
    assert_eq!(backend.active_targets_snapshot(), vec![host.clone()]);

    // Persisted snapshot MUST retain last local directory for left pane (never SSH location).
    let snap = rt.state.persisted_snapshot();
    assert_eq!(snap.left_dir, Some(left.clone()));
    assert_eq!(snap.right_dir, Some(right.clone()));

    // CRITICAL USER REQUIREMENT: Switch to Right (local) pane and open Quick Look (covering Left SSH pane).
    // Left pane's SSH session MUST stay connected and left.cwd MUST remain intact!
    send_key(&mut rt, Key::Tab, Mods::default());
    assert_eq!(rt.state.active, PaneSide::Right);
    send_key(&mut rt, Key::Text(" ".to_owned()), Mods::default());
    assert_eq!(
        rt.state.preview.as_ref().map(|p| p.target_pane),
        Some(PaneSide::Left)
    );
    assert_eq!(rt.state.left.cwd, Location::ssh(host.clone(), "/var/log"));
    assert_eq!(
        backend.active_targets_snapshot(),
        vec![host.clone()],
        "SSH session of remote pane shadowed by Quick Look must stay connected"
    );

    // Closing Quick Look restores Left pane immediately with zero reconnect list calls.
    let list_calls_before = backend.list_call_count();
    send_key(&mut rt, Key::Text(" ".to_owned()), Mods::default());
    assert!(rt.state.preview.is_none());
    assert_eq!(backend.list_call_count(), list_calls_before);
    assert_eq!(backend.active_targets_snapshot(), vec![host.clone()]);

    // Closing window into ⌘W standby disconnects all SSH sessions cleanly.
    rt.update(|s, _| s.handle_window_close());
    assert!(rt.state.window_closed);
    assert_eq!(backend.disconnect_all_count(), 1);
    assert!(backend.active_targets_snapshot().is_empty());

    // Reopening from standby reconnects the remote pane on demand.
    rt.update(|s, tx| {
        let _ = s.handle_window_reopen(false, tx);
    });
    assert!(!rt.state.window_closed);
    assert_eq!(backend.active_targets_snapshot(), vec![host.clone()]);

    // Explicit Disconnect returns remote pane to local fallback directory and terminates session.
    rt.update(|s, tx| {
        assert!(s.disconnect_ssh_target(&host, tx));
    });
    assert_eq!(rt.state.left.cwd, left);
    assert!(backend.active_targets_snapshot().is_empty());
    assert!(
        rt.state
            .status_notice
            .as_deref()
            .is_some_and(|n| n.contains("Disconnected from prod-web"))
    );
}

#[test]
fn remote_local_only_guards_keep_macos_actions_disabled_while_keeping_copy_path() {
    let (_ws, left, right, backend, host) = setup_remote_fixture();
    let mut state = real_dir_state(&left, &right);
    state.set_remote_backend(Arc::new(backend.clone()));
    let mut rt = runtime_with_keys(state);

    let parsed = parse_ssh_uri("ssh://prod-web/var/log").expect("parse uri");
    rt.update(|s, tx| s.connect_ssh_pane(PaneSide::Left, parsed, tx));
    let syslog_idx = entry_index(&rt.state.left, "syslog");
    rt.state.left.select_index(syslog_idx);

    let cmd = Mods {
        cmd: true,
        ..Mods::default()
    };
    let cmd_alt = Mods {
        cmd: true,
        alt: true,
        ..Mods::default()
    };
    let cmd_ctrl = Mods {
        cmd: true,
        ctrl: true,
        ..Mods::default()
    };

    // Local-only macOS actions remain cleanly refused on remote panes.
    rt.update(|s, tx| s.trigger_compress_selected(tx));
    assert!(rt.state.active_op.is_none());
    assert!(
        rt.state
            .status_notice
            .as_deref()
            .is_some_and(|n| n.contains("local folders"))
    );

    // External Finder drop-in onto a readable remote pane is enabled in Phase 3, while external
    // macOS drag-out from a remote pane remains cleanly disabled.
    assert!(rt.state.accepts_external_drop_target(
        &[right.join("right.txt")],
        &DropTarget::Pane(PaneSide::Left)
    ));
    let syslog_idx = entry_index(&rt.state.left, "syslog");
    assert!(
        rt.state
            .build_row_drag_out_item(PaneSide::Left, syslog_idx)
            .is_none()
    );

    send_key(&mut rt, Key::Command('r'), cmd_alt);
    assert!(rt.state.last_finder_launch.is_none());
    assert!(
        rt.state
            .status_notice
            .as_deref()
            .is_some_and(|n| n.contains("local folders"))
    );

    send_key(&mut rt, Key::Command('t'), cmd_ctrl);
    assert!(rt.state.last_terminal_launch.is_none());
    assert!(
        rt.state
            .status_notice
            .as_deref()
            .is_some_and(|n| n.contains("local folders"))
    );

    send_key(&mut rt, Key::Command('s'), cmd_ctrl);
    assert!(rt.state.pane_size_job(PaneSide::Left).is_none());
    assert!(
        rt.state
            .status_notice
            .as_deref()
            .is_some_and(|n| n.contains("local folders"))
    );

    // Phase 3 enables Cmd+D bookmarking on readable remote SSH directories (toggle add + remove).
    let expected_remote_loc = Location::ssh(host.clone(), "/var/log");
    send_key(&mut rt, Key::Command('d'), cmd);
    assert_eq!(rt.state.bookmarks, vec![expected_remote_loc]);
    assert!(rt.state.is_active_dir_bookmarked());
    send_key(&mut rt, Key::Command('d'), cmd);
    assert!(rt.state.bookmarks.is_empty());
    assert!(!rt.state.is_active_dir_bookmarked());

    // Plain-text Copy Path (`⌥⌘C`) continues working on remote panes.
    let mem = rune::clipboard::memory();
    rt.use_clipboard(&mem);
    send_key(&mut rt, Key::Command('c'), cmd_alt);
    assert_eq!(
        mem.content().map(|c| c.text().to_owned()),
        Some("/var/log/syslog".to_owned())
    );
    assert!(mem.content().expect("clipboard").files().is_empty());

    assert_eq!(rt.state.left.ssh_target(), Some(&host));
}

#[test]
fn remote_rename_new_folder_and_cross_pane_transfers_skip_local_undo_stack() {
    use crate::remote_ops::test_virtual_fs::VirtualRemoteFs;

    let (_ws, left, right) = temp_workspace("ssh-phase2-ops");
    std::fs::write(left.join("upload.txt"), b"from-local").expect("write upload.txt");

    let vfs = VirtualRemoteFs::new();
    let host = SshTarget::new("prod-web");
    vfs.add_host(host.clone(), "/home/deploy");
    let remote_dir = RemotePath::new(host.clone(), "/home/deploy");
    vfs.put_file(&remote_dir.join("server.txt"), b"from-remote", 0o644, None);
    vfs.put_dir(&remote_dir.join("sub"));
    vfs.put_file(&remote_dir.join("sub/nested.txt"), b"nested", 0o644, None);

    let mut state = real_dir_state(&left, &right);
    state.set_remote_backend(Arc::new(vfs.clone()));
    let mut rt = runtime_with_keys(state);

    // Connect Right pane to prod-web:/home/deploy (Left stays local).
    let parsed = parse_ssh_uri("ssh://prod-web/home/deploy").expect("parse");
    rt.update(|s, tx| s.connect_ssh_pane(PaneSide::Right, parsed, tx));

    // 1. F5 uploads upload.txt from Left (local) to Right (remote) without touching undo_stack.
    let upload_idx = entry_index(&rt.state.left, "upload.txt");
    rt.state.left.select_index(upload_idx);
    send_key(&mut rt, Key::Function(5), Mods::default());
    assert_eq!(
        vfs.read_file(&remote_dir.join("upload.txt")).as_deref(),
        Some(b"from-local".as_slice())
    );
    assert!(rt.state.undo_stack.is_empty());

    // 2. Switch to Right (remote): F2 renames server.txt -> app.txt (updates listing, no undo).
    send_key(&mut rt, Key::Tab, Mods::default());
    assert_eq!(rt.state.active, PaneSide::Right);
    let server_idx = entry_index(&rt.state.right, "server.txt");
    rt.state.right.select_index(server_idx);
    send_key(&mut rt, Key::Function(2), Mods::default());
    assert!(rt.state.rename.is_some());

    // Colliding rename keeps editor open with error.
    rt.update(|s, tx| {
        s.rename_edit = rune::TextEdit::new("upload.txt".to_owned());
        assert!(!s.submit_rename(tx));
    });
    assert!(rt.state.rename.is_some());

    rt.update(|s, tx| {
        s.rename_edit = rune::TextEdit::new("app.txt".to_owned());
        assert!(s.submit_rename(tx));
    });
    assert!(rt.state.rename.is_none());
    assert!(!vfs.node_exists(&remote_dir.join("server.txt")));
    assert!(vfs.node_exists(&remote_dir.join("app.txt")));
    assert_eq!(
        rt.state.right.selected_entry().map(|e| e.name.as_str()),
        Some("app.txt")
    );
    assert!(rt.state.undo_stack.is_empty());

    // 3. F7 creates a new remote folder with unique default name and selects it (no undo).
    send_key(&mut rt, Key::Function(7), Mods::default());
    assert!(rt.state.new_folder.is_some());
    assert_eq!(rt.state.new_folder_edit.text, "untitled folder");
    rt.update(|s, tx| {
        s.new_folder_edit = rune::TextEdit::new("releases".to_owned());
        assert!(s.submit_new_folder(tx));
    });
    assert!(rt.state.new_folder.is_none());
    assert!(vfs.node_exists(&remote_dir.join("releases")));
    assert_eq!(
        rt.state.right.selected_entry().map(|e| e.name.as_str()),
        Some("releases")
    );
    assert!(rt.state.undo_stack.is_empty());

    // 3b. Shift+F4 creates a new 0-byte remote file and selects it without pushing local undo.
    send_key(&mut rt, Key::Function(4), Mods::SHIFT);
    assert!(rt.state.new_file.is_some());
    assert!(rt.state.new_file_edit.text.is_empty());
    rt.update(|s, tx| {
        s.new_file_edit = rune::TextEdit::new(".env".to_owned());
        assert!(s.submit_new_file(tx));
    });
    assert!(rt.state.new_file.is_none());
    assert_eq!(
        vfs.read_file(&remote_dir.join(".env")).as_deref(),
        Some(b"".as_slice())
    );
    assert_eq!(
        rt.state.right.selected_entry().map(|e| e.name.as_str()),
        Some(".env")
    );
    assert!(rt.state.undo_stack.is_empty());
    assert!(
        rt.state
            .build_pane_context_menu_with_clipboard(PaneSide::Right, 0, false)
            .find("new-file")
            .is_some_and(|i| i.title() == "New File…" && i.is_enabled())
    );
    assert!(
        rt.state
            .build_parent_context_menu(PaneSide::Right)
            .find("new-file")
            .is_some_and(|i| i.title() == "New File…" && i.is_enabled())
    );

    // 4. F6 downloads app.txt from Right (remote) to Left (local) and removes remote source.
    let app_idx = entry_index(&rt.state.right, "app.txt");
    rt.state.right.select_index(app_idx);
    send_key(&mut rt, Key::Function(6), Mods::default());
    assert_eq!(
        std::fs::read(left.join("app.txt")).expect("read downloaded"),
        b"from-remote"
    );
    assert!(!vfs.node_exists(&remote_dir.join("app.txt")));
    assert!(rt.state.undo_stack.is_empty());
}

#[test]
fn remote_permanent_delete_banner_requires_d_ignores_return_and_cancels_on_escape() {
    use crate::remote_ops::test_virtual_fs::VirtualRemoteFs;

    let (_ws, left, right) = temp_workspace("ssh-delete-banner");
    let vfs = VirtualRemoteFs::new();
    let host = SshTarget::new("prod-web");
    vfs.add_host(host.clone(), "/home/deploy");
    let remote_dir = RemotePath::new(host.clone(), "/home/deploy");
    vfs.put_file(&remote_dir.join("alpha.txt"), b"a", 0o644, None);
    vfs.put_file(&remote_dir.join("beta.txt"), b"b", 0o644, None);
    vfs.put_file(&remote_dir.join("keep_dir/file.txt"), b"safe", 0o644, None);
    vfs.put_symlink(&remote_dir.join("dir_sym"), "/home/deploy/keep_dir");

    let mut state = real_dir_state(&left, &right);
    state.set_remote_backend(Arc::new(vfs.clone()));
    let mut rt = runtime_with_keys(state);

    let parsed = parse_ssh_uri("ssh://prod-web/home/deploy").expect("parse");
    rt.update(|s, tx| s.connect_ssh_pane(PaneSide::Left, parsed, tx));

    // Open Quick Look on alpha.txt so we also verify deletion closes Quick Look.
    let alpha_idx = entry_index(&rt.state.left, "alpha.txt");
    rt.state.left.select_index(alpha_idx);
    send_key(&mut rt, Key::Text(" ".to_owned()), Mods::default());
    assert!(rt.state.preview.is_some());

    // Pressing F8 opens inline permanent-delete banner without deleting immediately.
    send_key(&mut rt, Key::Function(8), Mods::default());
    assert!(rt.state.pending_remote_delete.is_some());
    assert!(vfs.node_exists(&remote_dir.join("alpha.txt")));
    assert!(!rt.state.can_mutate());
    assert_eq!(
        rt.state.standard_undo_state().undo(),
        &rune::StandardUndoItem::disabled()
    );

    // Pressing Return MUST NOT confirm deletion; navigation and popovers are blocked too!
    send_key(&mut rt, Key::Enter, Mods::default());
    send_key(&mut rt, Key::Down, Mods::default());
    send_key(&mut rt, Key::Command('b'), Mods::CMD);
    assert!(rt.state.pending_remote_delete.is_some());
    assert!(rt.state.bookmarks_popover.is_none());
    assert!(vfs.node_exists(&remote_dir.join("alpha.txt")));

    // Pressing Escape dismisses cleanly without deleting.
    send_key(&mut rt, Key::Escape, Mods::default());
    assert!(rt.state.pending_remote_delete.is_none());
    assert!(vfs.node_exists(&remote_dir.join("alpha.txt")));

    // Cmd+Backspace opens banner again; pressing D confirms permanent deletion and closes Quick Look.
    send_key(&mut rt, Key::Backspace, Mods::CMD);
    assert!(rt.state.pending_remote_delete.is_some());
    send_key(&mut rt, Key::Text("d".to_owned()), Mods::default());
    assert!(rt.state.pending_remote_delete.is_none());
    assert!(!vfs.node_exists(&remote_dir.join("alpha.txt")));
    assert!(rt.state.preview.is_none());
    assert!(rt.state.undo_stack.is_empty());

    // Multi-select beta.txt + dir_sym -> F8 -> D deletes both without touching symlink target!
    let beta_idx = entry_index(&rt.state.left, "beta.txt");
    let sym_idx = entry_index(&rt.state.left, "dir_sym");
    rt.state.left.select_index(beta_idx);
    rt.state.left.toggle_selection_at(sym_idx);
    send_key(&mut rt, Key::Function(8), Mods::default());
    assert_eq!(
        rt.state
            .pending_remote_delete
            .as_ref()
            .map(|p| p.targets.len()),
        Some(2)
    );
    send_key(&mut rt, Key::Text("D".to_owned()), Mods::default());
    assert!(!vfs.node_exists(&remote_dir.join("beta.txt")));
    assert!(!vfs.node_exists(&remote_dir.join("dir_sym")));
    assert!(vfs.node_exists(&remote_dir.join("keep_dir/file.txt")));
}

#[test]
fn remote_clipboard_handles_local_to_remote_remote_to_local_remote_to_remote_and_precedence() {
    use crate::remote_ops::test_virtual_fs::VirtualRemoteFs;

    let (_ws, left, right) = temp_workspace("ssh-clipboard");
    std::fs::write(left.join("local_note.txt"), b"local-body").expect("write local_note");

    let vfs = VirtualRemoteFs::new();
    let host_a = SshTarget::new("alpha");
    let host_b = SshTarget::new("beta");
    vfs.add_host(host_a.clone(), "/src");
    vfs.add_host(host_b.clone(), "/dst");
    let dir_a = RemotePath::new(host_a.clone(), "/src");
    let dir_b = RemotePath::new(host_b.clone(), "/dst");
    vfs.put_file(&dir_a.join("remote_a.txt"), b"remote-body", 0o644, None);

    let mut state = real_dir_state(&left, &right);
    state.set_remote_backend(Arc::new(vfs.clone()));
    let mem = rune::clipboard::memory();
    let mut rt = runtime_with_keys(state);
    rt.use_clipboard(&mem);

    let parsed_a = parse_ssh_uri("ssh://alpha/src").expect("parse a");
    rt.update(|s, tx| s.connect_ssh_pane(PaneSide::Right, parsed_a, tx));

    // 1. Local Cmd+C -> switch to Remote Right -> Cmd+V uploads local_note.txt.
    let local_idx = entry_index(&rt.state.left, "local_note.txt");
    rt.state.left.select_index(local_idx);
    send_key(&mut rt, Key::Command('c'), Mods::CMD);
    assert!(rt.state.internal_clipboard.is_none());
    assert_eq!(mem.content().expect("clip").files().len(), 1);

    send_key(&mut rt, Key::Tab, Mods::default());
    send_key(&mut rt, Key::Command('v'), Mods::CMD);
    rt.frame(0.0);
    assert_eq!(
        vfs.read_file(&dir_a.join("local_note.txt")).as_deref(),
        Some(b"local-body".as_slice())
    );

    // 2. Remote Cmd+C stores remote path AND clears system clipboard file URLs so precedence
    // switches cleanly to remote_a.txt -> Cmd+V in Local Left downloads remote_a.txt!
    let rem_idx = entry_index(&rt.state.right, "remote_a.txt");
    rt.state.right.select_index(rem_idx);
    send_key(&mut rt, Key::Command('c'), Mods::CMD);
    assert_eq!(
        rt.state.internal_clipboard,
        Some(crate::app::InternalClipboard::Remote(vec![
            dir_a.join("remote_a.txt")
        ]))
    );
    assert!(mem.content().expect("clip").files().is_empty());

    send_key(&mut rt, Key::Tab, Mods::default());
    send_key(&mut rt, Key::Command('v'), Mods::CMD);
    rt.frame(0.0);
    assert_eq!(
        std::fs::read(left.join("remote_a.txt")).expect("read downloaded clip"),
        b"remote-body"
    );

    // 3. Remote-to-Remote paste (Alt+Cmd+V Move Items Here) into beta:/dst moves remote_a.txt!
    let parsed_b = parse_ssh_uri("ssh://beta/dst").expect("parse b");
    rt.update(|s, tx| s.connect_ssh_pane(PaneSide::Left, parsed_b, tx));
    send_key(&mut rt, Key::Command('v'), Mods::CMD | Mods::ALT);
    rt.frame(0.0);
    assert_eq!(
        vfs.read_file(&dir_b.join("remote_a.txt")).as_deref(),
        Some(b"remote-body".as_slice())
    );
    assert!(!vfs.node_exists(&dir_a.join("remote_a.txt")));

    // 4. Subsequent external/local system clipboard file URLs take precedence over remote clipboard.
    mem.set_content(
        rune::ClipboardContent::new("local_note.txt").with_files([left.join("local_note.txt")]),
    );
    send_key(&mut rt, Key::Command('v'), Mods::CMD);
    rt.frame(0.0);
    assert_eq!(
        vfs.read_file(&dir_b.join("local_note.txt")).as_deref(),
        Some(b"local-body".as_slice())
    );
    assert!(rt.state.internal_clipboard.is_none());
}

#[test]
fn remote_context_menus_expose_phase2_mutations_delete_permanently_and_disable_when_busy() {
    let (_ws, left, right, backend, _host) = setup_remote_fixture();
    let mut state = real_dir_state(&left, &right);
    state.set_remote_backend(Arc::new(backend));
    let mut rt = runtime_with_keys(state);

    let parsed = parse_ssh_uri("ssh://prod-web/var/log").expect("parse uri");
    rt.update(|s, tx| s.connect_ssh_pane(PaneSide::Left, parsed, tx));
    let syslog_idx = entry_index(&rt.state.left, "syslog");
    rt.state.left.select_index(syslog_idx);

    // 1. Single remote entry menu exposes Rename, Copy/Move to Opposite, Copy, Copy Path,
    // destructive Delete Permanently, Quick Look, Refresh, Disconnect — omitting local-only items.
    let entry_menu = rt
        .state
        .build_entry_context_menu(&rt.state.left.entries[syslog_idx]);
    assert!(entry_menu.find("rename").is_some_and(|i| i.is_enabled()));
    assert!(
        entry_menu
            .find("copy-opposite")
            .is_some_and(|i| i.is_enabled())
    );
    assert!(
        entry_menu
            .find("move-opposite")
            .is_some_and(|i| i.is_enabled())
    );
    assert!(entry_menu.find("copy-clipboard").is_some());
    assert!(entry_menu.find("copy-path").is_some());
    assert_eq!(
        entry_menu
            .find("trash")
            .map(|i| (i.title(), i.is_enabled(), i.is_destructive())),
        Some(("Delete Permanently", true, true))
    );
    assert!(entry_menu.find("quick-look").is_some());
    assert!(entry_menu.find("refresh").is_some());
    assert!(entry_menu.find("disconnect-ssh").is_some());
    // Local-only actions remain omitted on remote panes.
    assert!(entry_menu.find("compress").is_none());
    assert!(entry_menu.find("extract").is_none());
    assert!(entry_menu.find("reveal-in-finder").is_none());
    assert!(entry_menu.find("open-terminal-entry").is_none());
    assert!(entry_menu.find("calculate-size").is_none());

    // 2. Multi-selection remote menu exposes batch mutations + Delete N Items Permanently.
    let batch_menu = rt.state.build_batch_context_menu(3);
    assert!(
        batch_menu
            .find("copy-opposite")
            .is_some_and(|i| i.is_enabled())
    );
    assert!(
        batch_menu
            .find("move-opposite")
            .is_some_and(|i| i.is_enabled())
    );
    assert!(batch_menu.find("copy-clipboard").is_some());
    assert!(batch_menu.find("copy-path").is_some());
    assert_eq!(
        batch_menu
            .find("trash")
            .map(|i| (i.title(), i.is_enabled(), i.is_destructive())),
        Some(("Delete 3 Items Permanently", true, true))
    );
    assert!(batch_menu.find("clear-selection").is_some());
    assert!(batch_menu.find("compress").is_none());
    assert!(batch_menu.find("reveal-in-finder").is_none());

    // 3. Empty remote pane menu exposes New Folder…, Paste / Move Items Here, Refresh, Disconnect.
    let pane_menu_empty = rt.state.build_pane_context_menu(PaneSide::Left, 0);
    assert!(
        pane_menu_empty
            .find("new-folder")
            .is_some_and(|i| i.is_enabled())
    );
    assert!(
        pane_menu_empty
            .find("paste-copy")
            .is_some_and(|i| !i.is_enabled())
    );
    assert!(pane_menu_empty.find("open-finder-pane").is_none());
    assert!(pane_menu_empty.find("open-terminal-pane").is_none());
    assert!(pane_menu_empty.find("calculate-folder-size").is_none());

    let pane_menu_paste = rt.state.build_pane_context_menu(PaneSide::Left, 2);
    assert!(
        pane_menu_paste
            .find("paste-copy")
            .is_some_and(|i| i.is_enabled() && i.title() == "Paste 2 Items")
    );
    assert!(
        pane_menu_paste
            .find("paste-move")
            .is_some_and(|i| i.is_enabled() && i.title() == "Move 2 Items Here")
    );

    // 4. While permanent-delete confirmation banner is open, mutating items are disabled.
    send_key(&mut rt, Key::Function(8), Mods::default());
    assert!(rt.state.pending_remote_delete.is_some());
    let guarded = rt
        .state
        .build_entry_context_menu(&rt.state.left.entries[syslog_idx]);
    assert!(guarded.find("rename").is_some_and(|i| !i.is_enabled()));
    assert!(
        guarded
            .find("copy-opposite")
            .is_some_and(|i| !i.is_enabled())
    );
    assert!(guarded.find("trash").is_some_and(|i| !i.is_enabled()));
    let guarded_pane = rt.state.build_pane_context_menu(PaneSide::Left, 1);
    assert!(
        guarded_pane
            .find("new-folder")
            .is_some_and(|i| !i.is_enabled())
    );
    assert!(
        guarded_pane
            .find("paste-copy")
            .is_some_and(|i| !i.is_enabled())
    );
    rt.state.cancel_remote_delete();

    // 5. Local opposite pane enables Copy/Move to Opposite Pane when targeting a remote pane.
    rt.state.active = PaneSide::Right;
    let right_idx = entry_index(&rt.state.right, "right.txt");
    let local_menu = rt
        .state
        .build_entry_context_menu(&rt.state.right.entries[right_idx]);
    assert!(
        local_menu
            .find("copy-opposite")
            .is_some_and(|i| i.is_enabled())
    );
    assert!(
        local_menu
            .find("move-opposite")
            .is_some_and(|i| i.is_enabled())
    );
}

#[test]
fn remote_quick_look_debounces_cancels_in_flight_reads_and_keeps_metadata_zero_download() {
    let (_ws, left, right, backend, host) = setup_remote_fixture();
    let mut state = real_dir_state(&left, &right);
    state.set_remote_backend(Arc::new(backend.clone()));
    let mut rt = runtime_with_keys(state);

    let parsed = parse_ssh_uri("ssh://prod-web/var/log").expect("parse uri");
    rt.update(|s, tx| s.connect_ssh_pane(PaneSide::Left, parsed, tx));
    let lists_after_connect = backend.list_call_count();
    let stats_after_connect = backend.stat_call_count();

    // 1. Rapidly traversing `..`, directories, regular files, and unactivated symlinks inside
    // the 150 ms debounce window performs ZERO SFTP prefix reads.
    rt.state.left.select_index(0);
    send_key(&mut rt, Key::Text(" ".to_owned()), Mods::default());
    for idx in 0..rt.state.left.entries.len() {
        rt.state.left.select_index(idx);
        let entry_is_fetchable =
            crate::preview::is_remote_preview_fetchable(&rt.state.left.entries[idx]);
        rt.update(|s, tx| s.refresh_preview_for_active(tx));
        let preview = rt.state.preview.as_ref().expect("preview stays open");
        if entry_is_fetchable {
            assert!(matches!(preview.content, PreviewContent::Loading));
            assert!(rt.state.pending_remote_preview.is_some());
        } else {
            assert!(matches!(preview.content, PreviewContent::Metadata(_)));
            assert!(rt.state.pending_remote_preview.is_none());
            if let PreviewContent::Metadata(meta) = &preview.content {
                assert_eq!(meta.dir_size, DirSizeDisplay::None);
                assert!(!meta.thumbnail_eligible);
                assert!(meta.display_path.starts_with("ssh://prod-web/"));
            }
        }
        assert!(rt.state.preview_size_job.is_none());
        assert!(rt.state.preview_thumbnail_job.is_none());
    }

    assert_eq!(backend.list_call_count(), lists_after_connect);
    assert_eq!(backend.stat_call_count(), stats_after_connect);
    assert!(
        backend.prefix_read_calls().is_empty(),
        "rapid cursor traversal inside 150 ms debounce must fire zero SFTP prefix reads"
    );

    // 2. With a live waker and a slow remote read, moving away or closing cancels the active
    // worker cooperatively via Arc<AtomicBool> and discards any stale outcome.
    backend.set_prefix_read_block_until_cancelled(true);
    rt.state.setup(Arc::new(|| {}));
    let syslog_idx = entry_index(&rt.state.left, "syslog");
    rt.state.left.select_index(syslog_idx);
    rt.update(|s, tx| s.refresh_preview_for_active(tx));
    rt.state
        .pending_remote_preview
        .as_mut()
        .expect("pending remote preview")
        .due_at = std::time::Instant::now() - Duration::from_millis(1);
    rt.update(|s, tx| {
        let _ = s.poll(0.2, tx);
    });
    let cancel_flag = Arc::clone(
        &rt.state
            .active_remote_preview
            .as_ref()
            .expect("active off-thread remote preview job")
            .cancel,
    );
    assert!(!cancel_flag.load(std::sync::atomic::Ordering::Relaxed));

    // Closing Quick Look flips cancel immediately and clears active job.
    send_key(&mut rt, Key::Escape, Mods::default());
    assert!(cancel_flag.load(std::sync::atomic::Ordering::Relaxed));
    assert!(rt.state.active_remote_preview.is_none());
    assert!(rt.state.pending_remote_preview.is_none());

    // Standby window close also cancels any running remote preview cleanly.
    backend.set_prefix_read_block_until_cancelled(true);
    send_key(&mut rt, Key::Text(" ".to_owned()), Mods::default());
    rt.state
        .pending_remote_preview
        .as_mut()
        .expect("pending")
        .due_at = std::time::Instant::now() - Duration::from_millis(1);
    rt.update(|s, tx| {
        let _ = s.poll(0.3, tx);
    });
    let standby_cancel = Arc::clone(
        &rt.state
            .active_remote_preview
            .as_ref()
            .expect("active job before standby")
            .cancel,
    );
    rt.state.handle_window_close();
    assert!(standby_cancel.load(std::sync::atomic::Ordering::Relaxed));
    assert!(rt.state.preview.is_none());

    // 3. Settled off-thread remote preview delivers content cleanly and produces zero idle redraws.
    rt.state.window_closed = false;
    backend.set_prefix_read_block_until_cancelled(false);
    send_key(&mut rt, Key::Text(" ".to_owned()), Mods::default());
    rt.state
        .pending_remote_preview
        .as_mut()
        .expect("pending")
        .due_at = std::time::Instant::now() - Duration::from_millis(1);
    rt.update(|s, tx| {
        let _ = s.poll(0.4, tx);
    });
    crate::test_support::wait_until(
        Duration::from_secs(2),
        "remote Quick Look preview did not settle",
        || {
            rt.update(|s, tx| {
                let _ = s.poll(0.5, tx);
            });
            rt.state.active_remote_preview.is_none()
        },
    );
    assert!(matches!(
        rt.state.preview.as_ref().map(|p| &p.content),
        Some(PreviewContent::Text(_))
    ));
    let mut idle_changed = true;
    rt.update(|s, tx| {
        idle_changed = s.poll(0.6, tx);
    });
    assert!(
        !idle_changed,
        "settled remote Quick Look preview must produce zero idle redraws"
    );

    // Connect popover filtering and host activation work cleanly with mock backend.
    rt.update(|s, _| {
        s.open_connect_server_popover_with_items(
            vec![
                SshHostEntry {
                    alias: "prod-web".to_owned(),
                    hostname: Some("10.0.1.10".to_owned()),
                    user: Some("deploy".to_owned()),
                    port: None,
                    proxy_jump: None,
                },
                SshHostEntry {
                    alias: "staging-db".to_owned(),
                    hostname: Some("10.0.2.20".to_owned()),
                    user: Some("ops".to_owned()),
                    port: Some(2222),
                    proxy_jump: None,
                },
            ],
            vec![host.clone()],
        );
    });
    rt.state.connect_server_edit = rune::TextEdit::new("staging".to_owned());
    rt.state.on_connect_server_input_changed();
    let filtered = rt.state.connect_server_filtered_hosts();
    assert_eq!(filtered.len(), 1);
    assert_eq!(filtered[0].alias, "staging-db");

    // Verify remote metadata constructor directly too.
    let remote_entry = DirEntry::from_parts(
        "config.toml".to_owned(),
        Location::ssh(host, "/etc/app/config.toml"),
        EntryKind::File,
        Some(128),
        "2m ago".to_owned(),
    )
    .with_mode(Some(0o100_600));
    let meta_state = PreviewState::remote_metadata(PaneSide::Right, &remote_entry, 7);
    assert_eq!(meta_state.entry_name, "config.toml");
    assert_eq!(meta_state.file_size, Some(128));
}

#[test]
fn ssh_connect_error_clears_connecting_notice_and_offers_back_to_local() {
    let (_ws, left, right, backend, _host) = setup_remote_fixture();
    let mut state = real_dir_state(&left, &right);
    state.set_remote_backend(Arc::new(backend));
    let spec = rune::AppSpec::new("test", (960.0, 620.0), fixture_state, crate::ui::view);
    let mut rt = rune::App::new(spec)
        .init(move || state)
        .on_key_capture(AppState::on_key_capture)
        .headless_runtime((960.0, 620.0), rune::Env::new(true, 1.0));
    rt.frame(0.0);

    // Connecting to an unconfigured host fails in the mock backend.
    rt.update(|s, tx| {
        s.activate_connect_server_host("unreachable-host", tx);
    });
    rt.frame(0.0);
    assert!(matches!(rt.state.left.load_state, PaneLoadState::Error(_)));
    assert_eq!(
        rt.state.status_notice, None,
        "Connecting notice must clear once the connect attempt finishes with an error"
    );

    // Initial root error has no parent directory, so Back to Local is shown instead of Go to Parent.
    assert!(rt.find("pane-left-error-parent").is_none());
    assert!(rt.find("pane-left-error-local").is_some());

    rt.click("pane-left-error-local");
    assert_eq!(rt.state.left.cwd, Location::Local(left));
}

#[test]
fn remote_ssh_bookmarks_support_toggle_dedup_guards_popover_and_dock_standby_reopen() {
    let (ws, left, right, backend, host) = setup_remote_fixture();
    let state_file = ws.join("state.conf");
    let mut state = real_dir_state(&left, &right);
    state.persistence_path = Some(state_file.clone());
    state.set_remote_backend(Arc::new(backend.clone()));
    let mut rt = runtime_with_keys(state);

    let logs_loc = Location::ssh(host.clone(), "/var/log");
    let home_loc = Location::ssh(host.clone(), "/home/deploy");

    // 1. Connect Left pane to `/var/log`, bookmark via Cmd+D, verify persistence keeps
    //    `left_dir`/`right_dir` local-only while saving `bookmark=ssh://prod-web/var/log`.
    let parsed = parse_ssh_uri("ssh://prod-web/var/log").expect("parse");
    rt.update(|s, tx| s.connect_ssh_pane(PaneSide::Left, parsed, tx));
    let cmd = Mods {
        cmd: true,
        ..Mods::default()
    };
    send_key(&mut rt, Key::Command('d'), cmd);
    assert_eq!(rt.state.bookmarks, vec![logs_loc.clone()]);
    assert!(rt.state.is_active_dir_bookmarked());

    let persisted = crate::state_store::load_from_path(&state_file);
    assert_eq!(persisted.bookmarks, vec![logs_loc.clone()]);
    assert_eq!(persisted.left_dir, Some(left.clone()));
    assert_eq!(persisted.right_dir, Some(right.clone()));

    // 2. Unreadable remote pane (Error/Loading) rejects adding a new bookmark.
    rt.state.left.cwd = home_loc.clone();
    rt.state.left.load_state = PaneLoadState::Error("Connection refused".to_owned());
    send_key(&mut rt, Key::Command('d'), cmd);
    assert_eq!(rt.state.bookmarks, vec![logs_loc.clone()]);
    assert!(
        rt.state
            .status_notice
            .as_deref()
            .is_some_and(|n| n.contains("unreadable"))
    );
    rt.state.left.load_state = PaneLoadState::Ready;

    // 3. Activating a remote bookmark from the Bookmarks popover navigates active pane cleanly
    //    (disconnecting back to local first, then reconnecting via popover).
    rt.update(|s, _tx| s.navigate_pane(PaneSide::Left, left.clone(), None));
    assert_eq!(rt.state.left.cwd, Location::Local(left.clone()));
    rt.state.open_bookmarks_popover_with_items(Vec::new());
    let list_calls_before = backend.list_call_count();
    rt.update(|s, tx| {
        assert!(s.activate_popover_index(0, tx));
    });
    assert!(rt.state.bookmarks_popover.is_none());
    assert_eq!(rt.state.left.cwd, logs_loc);
    assert_eq!(backend.list_call_count(), list_calls_before + 1);

    // 4. Dock menu item built for a remote bookmark reopens from standby (`handle_window_close`),
    //    activates Left pane, navigates Left to the remote bookmark, and preserves Right pane.
    rt.update(|s, _tx| s.navigate_pane(PaneSide::Left, left.clone(), None));
    rt.state.set_active_pane(PaneSide::Right);
    rt.state.handle_window_close();
    assert!(rt.state.window_closed);

    let menu_items = crate::menu::build_native_menu_items_with_quick_access(
        rt.state.home_dir.as_deref(),
        &[],
        &rt.state.bookmarks,
        &rt.state.terminal_app,
        rt.state.editor_app.as_ref(),
    );
    let dock_item = menu_items
        .iter()
        .find(|i| i.item_id() == "dock-bookmark-0")
        .expect("remote dock bookmark");
    assert_eq!(dock_item.title(), "log (SSH: prod-web)");

    rt.update(|s, tx| {
        assert!(dock_item.invoke(s, tx));
    });
    assert!(!rt.state.window_closed);
    assert_eq!(rt.state.active, PaneSide::Left);
    assert_eq!(rt.state.left.cwd, logs_loc);
    assert_eq!(rt.state.right.cwd, Location::Local(right));
}
