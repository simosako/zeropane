use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rune::{Key, Mods};

use crate::fs::{self, DirEntry, DirListing, EntryKind};
use crate::location::{Location, ParsedSshLocation, RemotePath, SshTarget, parse_ssh_uri};
use crate::pane::{PaneLoadState, PaneSide};
use crate::preview::{DirSizeDisplay, PreviewContent, PreviewState};
use crate::ssh::config::SshHostEntry;
use crate::ssh::session::{RemoteFsBackend, RemoteStatKind};

use super::*;

#[derive(Default)]
struct MockRemoteState {
    homes: HashMap<SshTarget, String>,
    listings: HashMap<RemotePath, Result<DirListing, String>>,
    stats: HashMap<RemotePath, Result<RemoteStatKind, String>>,
    active: HashSet<SshTarget>,
    list_calls: Vec<RemotePath>,
    stat_calls: Vec<RemotePath>,
    disconnect_calls: Vec<SshTarget>,
    disconnect_all_count: usize,
}

#[derive(Clone, Default)]
struct MockRemoteBackend {
    inner: Arc<Mutex<MockRemoteState>>,
}

impl MockRemoteBackend {
    fn new() -> Self {
        Self::default()
    }

    fn set_home(&self, target: SshTarget, home: &str) {
        self.inner
            .lock()
            .expect("lock mock")
            .homes
            .insert(target, home.to_owned());
    }

    fn set_listing(&self, remote: RemotePath, result: Result<DirListing, String>) {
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

    fn active_targets_snapshot(&self) -> Vec<SshTarget> {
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

    fn list_call_count(&self) -> usize {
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
                    syslog,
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

    // 2. Pressing Enter on a remote regular file opens zero-download metadata Quick Look.
    let syslog_idx = entry_index(&rt.state.left, "syslog");
    rt.state.left.select_index(syslog_idx);
    send_key(&mut rt, Key::Enter, Mods::default());
    let preview = rt.state.preview.as_ref().expect("remote Quick Look opened");
    assert_eq!(preview.target_pane, PaneSide::Right);
    assert_eq!(preview.entry_name, "syslog");
    assert!(rt.state.preview_size_job.is_none());
    assert!(rt.state.preview_thumbnail_job.is_none());
    match &preview.content {
        PreviewContent::Metadata(meta) => {
            assert_eq!(meta.display_path, "ssh://prod-web/var/log/syslog");
            assert_eq!(meta.permissions_label, "rw-r--r-- (0644)");
            assert!(!meta.thumbnail_eligible);
            assert!(
                meta.note
                    .as_deref()
                    .is_some_and(|n| n.contains("metadata-only"))
            );
        }
        other => panic!("expected Metadata Quick Look, got {other:?}"),
    }
    send_key(&mut rt, Key::Escape, Mods::default());
    assert!(rt.state.preview.is_none());

    // 3. Activating a remote symlink to a regular file resolves via on-demand STAT -> Quick Look.
    let file_link_idx = entry_index(&rt.state.left, "latest.log");
    rt.state.left.select_index(file_link_idx);
    send_key(&mut rt, Key::Enter, Mods::default());
    assert_eq!(backend.stat_call_count(), 1);
    let preview = rt.state.preview.as_ref().expect("symlink file Quick Look");
    assert_eq!(preview.entry_name, "latest.log");
    assert_eq!(preview.file_size, Some(4_096));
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
fn remote_phase1_guards_refuse_mutations_and_local_only_actions_while_keeping_copy_path() {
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

    // Mutating operations refused on remote pane with clear notice.
    send_key(&mut rt, Key::Function(2), Mods::default());
    assert!(rt.state.rename.is_none());
    assert!(
        rt.state
            .status_notice
            .as_deref()
            .is_some_and(|n| n.contains("read-only SSH"))
    );

    send_key(&mut rt, Key::Function(7), Mods::default());
    assert!(rt.state.new_folder.is_none());

    send_key(&mut rt, Key::Function(5), Mods::default());
    assert!(rt.state.active_op.is_none());
    assert!(
        rt.state
            .status_notice
            .as_deref()
            .is_some_and(|n| n.contains("read-only SSH"))
    );

    send_key(&mut rt, Key::Function(6), Mods::default());
    assert!(rt.state.active_op.is_none());

    send_key(&mut rt, Key::Function(8), Mods::default());
    assert!(rt.state.active_op.is_none());

    send_key(&mut rt, Key::Command('c'), cmd);
    assert!(
        rt.state
            .status_notice
            .as_deref()
            .is_some_and(|n| n.contains("read-only SSH"))
    );

    rt.update(|s, tx| s.paste_from_clipboard(TransferKind::Copy, tx));
    assert!(
        rt.state
            .status_notice
            .as_deref()
            .is_some_and(|n| n.contains("read-only SSH"))
    );

    rt.update(|s, tx| s.trigger_compress_selected(tx));
    assert!(rt.state.active_op.is_none());

    // Drag-and-drop refused from and onto remote pane.
    assert!(
        rt.state
            .build_row_drag_payload(PaneSide::Left, syslog_idx)
            .is_none()
    );
    assert!(!rt.state.accepts_external_drop_target(
        &[right.join("right.txt")],
        &DropTarget::Pane(PaneSide::Left)
    ));

    // Local-only actions refused on remote pane.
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

    send_key(&mut rt, Key::Command('d'), cmd);
    assert!(rt.state.bookmarks.is_empty());
    assert!(
        rt.state
            .status_notice
            .as_deref()
            .is_some_and(|n| n.contains("local folders"))
    );

    // Local -> Remote transfer (from Right local pane to Left SSH pane) is also refused!
    rt.state.active = PaneSide::Right;
    let right_file_idx = entry_index(&rt.state.right, "right.txt");
    rt.state.right.select_index(right_file_idx);
    send_key(&mut rt, Key::Function(5), Mods::default());
    assert!(rt.state.active_op.is_none());
    assert!(
        rt.state
            .status_notice
            .as_deref()
            .is_some_and(|n| n.contains("read-only SSH"))
    );

    // Plain-text Copy Path (`⌥⌘C`) WORKS on remote pane and copies remote POSIX path!
    rt.state.active = PaneSide::Left;
    let mem = rune::clipboard::memory();
    rt.use_clipboard(&mem);
    send_key(&mut rt, Key::Command('c'), cmd_alt);
    assert_eq!(
        mem.content().map(|c| c.text().to_owned()),
        Some("/var/log/syslog".to_owned())
    );
    assert!(mem.content().expect("clipboard").files().is_empty());

    // Remote context menus expose only supported Phase 1 actions + Disconnect.
    let entry_menu = rt
        .state
        .build_entry_context_menu(&rt.state.left.entries[syslog_idx]);
    assert!(entry_menu.find("quick-look").is_some());
    assert!(entry_menu.find("copy-path").is_some());
    assert!(entry_menu.find("disconnect-ssh").is_some());
    assert!(entry_menu.find("rename").is_none());
    assert!(entry_menu.find("trash").is_none());
    assert!(entry_menu.find("reveal-in-finder").is_none());
    assert!(entry_menu.find("open-terminal-entry").is_none());
    assert!(entry_menu.find("calculate-size").is_none());

    let pane_menu = rt.state.build_pane_context_menu(PaneSide::Left, 1);
    assert!(pane_menu.find("copy-pane-path").is_some());
    assert!(pane_menu.find("refresh").is_some());
    assert!(pane_menu.find("disconnect-ssh").is_some());
    assert!(pane_menu.find("new-folder").is_none());
    assert!(pane_menu.find("paste-copy").is_none());
    assert!(pane_menu.find("open-finder-pane").is_none());
    assert!(pane_menu.find("open-terminal-pane").is_none());
    assert!(pane_menu.find("calculate-folder-size").is_none());

    // Cleanly keep compiler happy on host binding.
    assert_eq!(rt.state.left.ssh_target(), Some(&host));
}

#[test]
fn remote_quick_look_updates_immediately_on_cursor_move_with_zero_network_fetches() {
    let (_ws, left, right, backend, host) = setup_remote_fixture();
    let mut state = real_dir_state(&left, &right);
    state.set_remote_backend(Arc::new(backend.clone()));
    let mut rt = runtime_with_keys(state);

    let parsed = parse_ssh_uri("ssh://prod-web/var/log").expect("parse uri");
    rt.update(|s, tx| s.connect_ssh_pane(PaneSide::Left, parsed, tx));
    let lists_after_connect = backend.list_call_count();
    let stats_after_connect = backend.stat_call_count();

    // Open Quick Look on `..`, then move across directory, regular file, and symlink.
    rt.state.left.select_index(0);
    send_key(&mut rt, Key::Text(" ".to_owned()), Mods::default());
    for idx in 0..rt.state.left.entries.len() {
        rt.state.left.select_index(idx);
        rt.update(|s, tx| s.refresh_preview_for_active(tx));
        let preview = rt.state.preview.as_ref().expect("preview stays open");
        assert!(matches!(preview.content, PreviewContent::Metadata(_)));
        if let PreviewContent::Metadata(meta) = &preview.content {
            assert_eq!(meta.dir_size, DirSizeDisplay::None);
            assert!(!meta.thumbnail_eligible);
            assert!(meta.display_path.starts_with("ssh://prod-web/"));
        }
        assert!(rt.state.preview_size_job.is_none());
        assert!(rt.state.preview_thumbnail_job.is_none());
    }

    // Zero additional SFTP RPCs fired while previewing or moving cursor across remote rows!
    assert_eq!(backend.list_call_count(), lists_after_connect);
    assert_eq!(backend.stat_call_count(), stats_after_connect);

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
