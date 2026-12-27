use std::collections::{HashSet, VecDeque};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Instant, SystemTime};

use rune::TextEdit;

use crate::app::drag_drop::{
    ActiveDragState, DragSourceItem, DropTarget, FileDragPayload, HoveredDropTarget,
};
use crate::app::operations::{BatchProgress, LiveOpProgress, OpProgressKind, RemoteDeletePrompt};
use crate::app::tests::ssh::MockRemoteBackend;
use crate::app::tests::zip::{TestZipEntry, write_synthetic_zip};
use crate::dir_size::{DirSizeProgress, DirSizeResult, PaneDirSizeResult};
use crate::fs::{DirEntry, DirListing, EntryKind, SortColumn, SortDirection, SortSpec};
use crate::location::{
    Location, ParsedSshLocation, RemotePath, RemotePathSpec, SshTarget, ZipPath,
};
use crate::ops::{TransferControl, TransferItem, TransferKind};
use crate::pane::{PaneLoadState, PaneSide, PaneState};
use crate::preview::PreviewState;
use crate::zip_fs;

use super::*;

fn sample_entries(base: &str, file_name: &str, file_size: u64) -> Vec<DirEntry> {
    let dir_path = PathBuf::from(base);
    vec![
        DirEntry::parent_row(dir_path.parent().unwrap_or(&dir_path).to_path_buf()),
        DirEntry::from_parts(
            "docs".to_owned(),
            dir_path.join("docs"),
            EntryKind::Directory,
            None,
            "1m ago".to_owned(),
        ),
        DirEntry::from_parts(
            file_name.to_owned(),
            dir_path.join(file_name),
            EntryKind::File,
            Some(file_size),
            "2m ago".to_owned(),
        ),
    ]
}

fn dir_listing(entries: Vec<DirEntry>) -> DirListing {
    DirListing {
        entries,
        dev_id: None,
        parent_dev_id: None,
        canonical_cwd: None,
        truncated: false,
    }
}

fn dir_size_result(bytes: u64) -> DirSizeResult {
    DirSizeResult {
        bytes,
        file_count: 1,
        skipped_dirs: 0,
    }
}

fn install_pending_conflict(state: &mut AppState) {
    state.pending_conflict = Some(ConflictPrompt::single(ConflictInfo {
        kind: TransferKind::Copy,
        src: Location::local("/Users/demo/src/a.txt"),
        dst_dir: Location::local("/Users/demo/dest"),
        target_name: "a.txt".to_owned(),
        allow_overwrite: true,
    }));
}

fn install_pending_remote_delete(state: &mut AppState) {
    let target = SshTarget::new("prod");
    let remote = RemotePath::new(target, "/var/www/index.html");
    state.pending_remote_delete = Some(RemoteDeletePrompt {
        source_pane: PaneSide::Left,
        targets: vec![remote],
        display_names: vec!["index.html".to_owned()],
    });
}

#[test]
fn swap_panes_exchanges_full_pane_state_in_place_and_keeps_physical_focus() {
    let left_dir = PathBuf::from("/Users/demo/src");
    let right_dir = PathBuf::from("/Users/demo/dest");
    let left_docs = left_dir.join("docs");

    let mut left = PaneState::with_entries(
        left_dir.clone(),
        sample_entries("/Users/demo/src", "notes.md", 120),
        2,
    );
    left.sort = SortSpec::new(SortColumn::Size, SortDirection::Descending);
    left.filter_open = true;
    left.set_filter_query("note".to_owned(), true);
    left.set_scroll_y(140.0);
    left.record_history(&Location::local("/Users/demo/prev-left"));
    left.apply_pane_dir_size(PaneDirSizeResult {
        total: dir_size_result(1_024),
        child_sizes: vec![(left_docs.clone(), dir_size_result(512))],
    });

    let mut right = PaneState::with_entries(
        right_dir.clone(),
        sample_entries("/Users/demo/dest", "report.pdf", 8_192),
        1,
    );
    right.set_scroll_y(28.0);
    right.sort = SortSpec::new(SortColumn::Modified, SortDirection::Ascending);
    right.record_history(&Location::local("/Users/demo/prev-right"));
    right.dir_total_size = Some(dir_size_result(9_000));

    let mut state = AppState::with_panes(
        left,
        right,
        PaneSide::Left,
        Some(PathBuf::from("/Users/demo")),
    );
    state.left_filter_edit = TextEdit::new("note".to_owned());
    state.right_filter_edit = TextEdit::default();
    state.deferred_watch_refresh = [true, false];

    let mut rt = runtime_with_keys(state);
    rt.update(|s, tx| {
        assert!(s.swap_panes(tx));
    });

    assert_eq!(rt.state.active, PaneSide::Left);
    assert_eq!(rt.state.left.cwd, Location::local(&right_dir));
    assert_eq!(rt.state.right.cwd, Location::local(&left_dir));
    assert_eq!(rt.state.left.current_scroll_y(), 28.0);
    assert_eq!(rt.state.right.current_scroll_y(), 140.0);
    assert_eq!(
        rt.state.left.sort,
        SortSpec::new(SortColumn::Modified, SortDirection::Ascending)
    );
    assert_eq!(
        rt.state.right.sort,
        SortSpec::new(SortColumn::Size, SortDirection::Descending)
    );
    assert_eq!(rt.state.left.filter_query, "");
    assert_eq!(rt.state.right.filter_query, "note");
    assert!(rt.state.right.filter_open);
    assert_eq!(rt.state.left_filter_edit.text, "");
    assert_eq!(rt.state.right_filter_edit.text, "note");
    assert_eq!(
        rt.state.left.selected_entry().map(|e| e.name.as_str()),
        Some("docs")
    );
    assert_eq!(
        rt.state.right.selected_entry().map(|e| e.name.as_str()),
        Some("notes.md")
    );
    assert!(rt.state.left.can_go_back());
    assert!(rt.state.right.can_go_back());
    assert_eq!(rt.state.left.dir_total_size.map(|r| r.bytes), Some(9_000));
    assert_eq!(rt.state.right.dir_total_size.map(|r| r.bytes), Some(1_024));
    assert_eq!(
        rt.state
            .right
            .calculated_dir_size(&left_docs)
            .map(|r| r.bytes),
        Some(512)
    );
    assert_eq!(rt.state.deferred_watch_refresh, [false, true]);
    assert_eq!(rt.state.last_local_dirs, [right_dir, left_dir]);
    assert_eq!(rt.state.status_notice.as_deref(), Some("Swapped panes"));
}

#[test]
fn swap_panes_closes_quick_look_and_retains_right_focus_side() {
    let mut state = fixture_state();
    state.active = PaneSide::Right;
    state.preview = Some(PreviewState::empty(PaneSide::Left, 7));

    let mut rt = runtime_with_keys(state);
    rt.update(|s, tx| {
        assert!(s.swap_panes(tx));
    });

    assert!(rt.state.preview.is_none());
    assert_eq!(rt.state.active, PaneSide::Right);
    assert_eq!(rt.state.left.cwd, Location::local("/Users/demo/Documents"));
    assert_eq!(
        rt.state.right.cwd,
        Location::local("/Users/demo/Projects/zeropane")
    );
}

#[test]
fn swap_panes_supports_ssh_and_zip_without_io_disconnect_or_cache_eviction() {
    let (_ws, local_dir, _) = temp_workspace("swap-ssh-zip");
    let archive_path = local_dir.join("bundle.zip");
    write_synthetic_zip(
        &archive_path,
        &[
            TestZipEntry::file("README.md", 64),
            TestZipEntry::file("src/main.rs", 256),
        ],
    );

    let backend = Arc::new(MockRemoteBackend::new());
    let target = SshTarget::new("prod");
    let remote_dir = RemotePath::new(target.clone(), "/srv/app");
    let remote_listing = dir_listing(vec![DirEntry::from_parts(
        "config.toml".to_owned(),
        Location::Ssh(RemotePath::new(target.clone(), "/srv/app/config.toml")),
        EntryKind::File,
        Some(128),
        "1m ago".to_owned(),
    )]);
    backend.set_listing(remote_dir.clone(), Ok(remote_listing));

    let zip_root = ZipPath::root(&archive_path);
    let mut state = AppState::with_panes(
        PaneState::new(local_dir.clone()),
        PaneState::new(Location::Zip(zip_root.clone())),
        PaneSide::Left,
        None,
    );
    state.set_remote_backend(backend.clone());
    let mut rt = runtime_with_keys(state);
    rt.update(|s, _tx| {
        s.navigate_pane(PaneSide::Left, Location::Ssh(remote_dir.clone()), None);
        s.navigate_pane(PaneSide::Right, Location::Zip(zip_root.clone()), None);
    });
    let list_calls_before = backend.list_call_count();
    let local_fallback_left = rt.state.last_local_dirs[0].clone();
    let local_fallback_right = rt.state.last_local_dirs[1].clone();
    assert_eq!(backend.active_targets_snapshot(), vec![target.clone()]);
    assert_eq!(rt.state.zip_cache.lock().expect("zip cache").len(), 1);

    rt.update(|s, tx| {
        assert!(s.swap_panes(tx));
    });

    assert_eq!(rt.state.left.cwd, Location::Zip(zip_root));
    assert_eq!(rt.state.right.cwd, Location::Ssh(remote_dir));
    assert_eq!(backend.list_call_count(), list_calls_before);
    assert_eq!(backend.active_targets_snapshot(), vec![target]);
    assert_eq!(rt.state.zip_cache.lock().expect("zip cache").len(), 1);
    assert_eq!(
        rt.state.last_local_dirs,
        [local_fallback_right.clone(), local_fallback_left.clone()]
    );
    let snapshot = rt.state.persisted_snapshot();
    assert_eq!(snapshot.left_dir, Some(local_fallback_right));
    assert_eq!(snapshot.right_dir, Some(local_fallback_left));
}

#[test]
fn swap_panes_cancels_size_jobs_fences_in_flight_loads_and_flips_active_op_source() {
    let (_ws, left_dir, right_dir) = temp_workspace("swap-fencing");
    let mut left = PaneState::new(left_dir.clone());
    left.load_gen = 5;
    left.load_state = PaneLoadState::Loading;
    left.pending_select_name = Some("alpha.txt".to_owned());

    let mut right = PaneState::with_entries(
        right_dir.clone(),
        sample_entries(right_dir.to_str().expect("utf8 path"), "ready.txt", 42),
        1,
    );
    right.load_gen = 5;
    right.dir_total_size = Some(dir_size_result(42));

    let mut state = AppState::with_panes(left, right, PaneSide::Left, None);
    let old_cancel = Arc::new(AtomicBool::new(false));
    state.pane_load_cancel[0] = Some(Arc::clone(&old_cancel));

    let size_control = TransferControl::new();
    state.pane_size_jobs[0] = Some(ActiveDirSizeJob {
        job_id: 1,
        pane_load_gen: 5,
        mode: crate::app::dir_size::PaneSizeJobMode::FullPane,
        control: size_control.clone(),
        started_at: Instant::now(),
        reveal_progress: false,
        progress: DirSizeProgress::default(),
    });

    let op_control = TransferControl::new();
    let progress = BatchProgress::batch(TransferKind::Copy, 2, Some(PaneSide::Left));
    state.active_op = Some(ActiveOp::for_transfer(
        1,
        VecDeque::new(),
        progress,
        TransferItem {
            src: Location::local(left_dir.join("a")),
            dst_dir: Location::local(&right_dir),
        },
        op_control,
        LiveOpProgress {
            kind: OpProgressKind::Copy,
            entry_name: "a".to_owned(),
            current_item: 1,
            total_items: 2,
            bytes_done: 0,
            bytes_total: Some(100),
            files_done: 0,
        },
    ));

    let mut rt = runtime_with_keys(state);
    rt.update(|s, tx| {
        assert!(s.swap_panes(tx));
    });

    assert!(old_cancel.load(Ordering::Relaxed));
    assert!(size_control.is_cancelled());
    assert!(rt.state.pane_size_jobs[0].is_none());
    assert!(rt.state.pane_size_jobs[1].is_none());
    assert_eq!(rt.state.left.dir_total_size.map(|r| r.bytes), Some(42));
    let op = rt.state.active_op.as_ref().expect("active op");
    assert_eq!(op.source_pane, Some(PaneSide::Right));
    assert_eq!(
        op.progress.as_ref().and_then(|p| p.source_pane),
        Some(PaneSide::Right)
    );
    assert_eq!(rt.state.right.load_state, PaneLoadState::Loading);
    assert_eq!(
        rt.state.right.pending_select_name.as_deref(),
        Some("alpha.txt")
    );
    assert!(rt.state.left.load_gen > 5);
    assert!(rt.state.right.load_gen > 5);
    // Late pre-swap callback (Left, 5) must NOT corrupt the swapped Right listing now on Left.
    assert!(!rt.state.apply_listing_result(
        PaneSide::Left,
        5,
        Ok(dir_listing(sample_entries(
            left_dir.to_str().expect("utf8 path"),
            "stale.txt",
            1,
        ))),
    ));
    assert_eq!(rt.state.left.cwd, Location::local(&right_dir));
    assert_eq!(rt.state.left.entries[2].name, "ready.txt");
    // Fresh callback on the new side with the re-dispatched generation succeeds.
    let new_gen = rt.state.right.load_gen;
    assert!(rt.state.apply_listing_result(
        PaneSide::Right,
        new_gen,
        Ok(dir_listing(sample_entries(
            left_dir.to_str().expect("utf8 path"),
            "alpha.txt",
            7,
        ))),
    ));
    assert_eq!(rt.state.right.load_state, PaneLoadState::Ready);
    assert_eq!(
        rt.state.right.selected_entry().map(|e| e.name.as_str()),
        Some("alpha.txt")
    );
}

#[test]
fn swap_panes_redispatches_in_flight_refresh_on_swapped_side_and_mid_ssh_connect() {
    let (_ws, left_dir, right_dir) = temp_workspace("swap-refresh-ssh");
    let backend = Arc::new(MockRemoteBackend::new());
    let target = SshTarget::new("dev");
    let docs_remote = RemotePath::new(target.clone(), "/home/dev/docs");
    backend.set_home(target.clone(), "/home/dev");
    backend.set_listing(
        docs_remote.clone(),
        Ok(dir_listing(vec![DirEntry::from_parts(
            "spec.md".to_owned(),
            Location::Ssh(RemotePath::new(target.clone(), "/home/dev/docs/spec.md")),
            EntryKind::File,
            Some(99),
            "now".to_owned(),
        )])),
    );

    let mut left = PaneState::new(Location::Ssh(RemotePath::new(target.clone(), "/~/docs")));
    left.load_gen = 3;
    left.load_state = PaneLoadState::Loading;

    let mut right = PaneState::with_entries(
        right_dir.clone(),
        sample_entries(right_dir.to_str().expect("utf8 path"), "item.txt", 10),
        2,
    );
    right.load_gen = 4;

    let mut state = AppState::with_panes(left, right, PaneSide::Left, None);
    state.set_remote_backend(backend);
    let left_cancel = Arc::new(AtomicBool::new(false));
    let right_cancel = Arc::new(AtomicBool::new(false));
    state.pane_load_cancel = [
        Some(Arc::clone(&left_cancel)),
        Some(Arc::clone(&right_cancel)),
    ];
    state.pending_ssh_connect[0] = Some(ParsedSshLocation {
        target,
        path: RemotePathSpec::HomeRelative("docs".to_owned()),
    });

    let mut rt = runtime_with_keys(state);
    rt.update(|s, tx| {
        assert!(s.swap_panes(tx));
    });

    assert!(left_cancel.load(Ordering::Relaxed));
    assert!(right_cancel.load(Ordering::Relaxed));
    assert_eq!(rt.state.right.cwd, Location::Ssh(docs_remote));
    assert_eq!(rt.state.right.load_state, PaneLoadState::Ready);
    assert!(!rt.state.right.can_go_back());
    assert_eq!(rt.state.left.cwd, Location::local(&right_dir));
    assert_eq!(rt.state.left.load_state, PaneLoadState::Ready);
    assert!(rt.state.left.load_gen > 4);
    assert!(!rt.state.apply_listing_result(
        PaneSide::Right,
        4,
        Ok(dir_listing(sample_entries(
            right_dir.to_str().expect("utf8 path"),
            "stale-refresh.txt",
            1,
        ))),
    ));
    assert!(left_dir.is_dir());
}

#[test]
fn swap_panes_respects_standby_modal_guards_and_clears_transient_ui() {
    let mut state = fixture_state();
    state.window_closed = true;
    let mut rt = runtime_with_keys(state);
    rt.update(|s, tx| {
        assert!(!s.swap_panes(tx));
    });

    rt.state.window_closed = false;
    install_pending_conflict(&mut rt.state);
    rt.update(|s, tx| {
        assert!(!s.swap_panes(tx));
    });

    rt.state.pending_conflict = None;
    install_pending_remote_delete(&mut rt.state);
    rt.update(|s, tx| {
        assert!(!s.swap_panes(tx));
    });

    rt.state.pending_remote_delete = None;
    let drag_src = Location::local("/Users/demo/Projects/zeropane/src");
    let mut source_paths = HashSet::new();
    source_paths.insert(drag_src.clone());
    rt.state.active_drag = Some(ActiveDragState {
        payload: FileDragPayload {
            source_side: PaneSide::Left,
            source_dev_id: None,
            items: vec![DragSourceItem {
                path: drag_src,
                name: "src".to_owned(),
                kind: EntryKind::Directory,
            }],
        },
        source_paths,
        hovered_target: Some(HoveredDropTarget {
            target: DropTarget::Pane(PaneSide::Right),
            dst_dir: Location::local("/Users/demo/Documents"),
            dst_dev_id: None,
        }),
        hovered_read_only_zip: None,
    });
    rt.update(|s, tx| {
        assert!(s.open_bookmarks_popover(tx));
        assert!(s.swap_panes(tx));
    });
    assert!(rt.state.bookmarks_popover.is_none());
    assert!(
        rt.state
            .active_drag
            .as_ref()
            .is_some_and(|d| d.hovered_target.is_none())
    );
}

#[test]
fn match_opposite_pane_navigates_local_pane_with_history_sort_and_selection() {
    let left_dir = PathBuf::from("/Users/demo/src");
    let right_dir = PathBuf::from("/Users/demo/dest");
    let left = PaneState::with_entries(
        left_dir.clone(),
        sample_entries("/Users/demo/src", "notes.md", 120),
        2,
    );
    let mut right = PaneState::with_entries(
        right_dir.clone(),
        sample_entries("/Users/demo/dest", "report.pdf", 8_192),
        1,
    );
    right.sort = SortSpec::new(SortColumn::Size, SortDirection::Descending);
    right.filter_open = true;
    right.set_filter_query("rep".to_owned(), true);

    let mut state = AppState::with_panes(left, right, PaneSide::Left, None);
    state.preview = Some(PreviewState::empty(PaneSide::Right, 1));
    state.right_filter_edit = TextEdit::new("rep".to_owned());

    let mut rt = runtime_with_keys(state);
    rt.update(|s, tx| {
        assert!(s.match_opposite_pane(tx));
    });

    assert!(rt.state.preview.is_none());
    assert_eq!(rt.state.active, PaneSide::Left);
    assert_eq!(rt.state.right.cwd, Location::local(&left_dir));
    assert_eq!(
        rt.state.right.pending_select_name.as_deref(),
        Some("notes.md")
    );
    assert!(rt.state.right.can_go_back());
    assert_eq!(
        rt.state.right.sort,
        SortSpec::new(SortColumn::Size, SortDirection::Descending)
    );
    assert_eq!(rt.state.right.filter_query, "");
    assert!(!rt.state.right.filter_open);
    assert_eq!(rt.state.right_filter_edit.text, "");

    let right_gen = rt.state.right.load_gen;
    assert!(rt.state.apply_listing_result(
        PaneSide::Right,
        right_gen,
        Ok(dir_listing(sample_entries(
            "/Users/demo/src",
            "notes.md",
            120,
        ))),
    ));
    assert_eq!(
        rt.state.right.selected_entry().map(|e| e.name.as_str()),
        Some("notes.md")
    );

    rt.update(|s, tx| {
        assert!(s.go_back(PaneSide::Right, tx));
    });
    assert_eq!(rt.state.right.cwd, Location::local(&right_dir));
}

#[test]
fn match_opposite_pane_noops_when_matched_or_active_error_and_ignores_parent_selection() {
    let dir = PathBuf::from("/Users/demo/same");
    let left = PaneState::with_entries(
        dir.clone(),
        sample_entries("/Users/demo/same", "a.txt", 10),
        0,
    );
    let right = PaneState::with_entries(
        dir.clone(),
        sample_entries("/Users/demo/same", "a.txt", 10),
        2,
    );
    let mut state = AppState::with_panes(left, right, PaneSide::Left, None);
    state.preview = Some(PreviewState::empty(PaneSide::Right, 2));

    let mut rt = runtime_with_keys(state);
    let prev_gen = rt.state.right.load_gen;
    rt.update(|s, tx| {
        assert!(s.match_opposite_pane(tx));
    });
    assert!(rt.state.preview.is_none());
    assert_eq!(rt.state.right.load_gen, prev_gen);
    assert!(!rt.state.right.can_go_back());
    assert_eq!(
        rt.state.status_notice.as_deref(),
        Some("Opposite pane already matches")
    );

    rt.state.left.load_state = PaneLoadState::Error("Permission denied".to_owned());
    rt.state.right.cwd = Location::local("/Users/demo/other");
    rt.update(|s, tx| {
        assert!(!s.match_opposite_pane(tx));
    });
    assert_eq!(rt.state.right.cwd, Location::local("/Users/demo/other"));

    rt.state.left.load_state = PaneLoadState::Ready;
    rt.state.left.select_index(0);
    rt.update(|s, tx| {
        assert!(s.match_opposite_pane(tx));
    });
    assert_eq!(rt.state.right.cwd, Location::local(&dir));
    assert_eq!(rt.state.right.pending_select_name, None);
}

#[test]
fn match_opposite_pane_matches_ssh_and_zip_locations_reusing_session_and_cache() {
    let (_ws, local_dir, other_dir) = temp_workspace("match-ssh-zip");
    let archive_path = local_dir.join("archive.zip");
    write_synthetic_zip(
        &archive_path,
        &[
            TestZipEntry::file("README.md", 64),
            TestZipEntry::file("src/lib.rs", 200),
        ],
    );

    let backend = Arc::new(MockRemoteBackend::new());
    let target = SshTarget::new("web");
    let remote_dir = RemotePath::new(target.clone(), "/var/www");
    backend.set_listing(
        remote_dir.clone(),
        Ok(dir_listing(vec![DirEntry::from_parts(
            "app.js".to_owned(),
            Location::Ssh(RemotePath::new(target.clone(), "/var/www/app.js")),
            EntryKind::File,
            Some(200),
            "1m ago".to_owned(),
        )])),
    );
    let mut state = AppState::with_panes(
        PaneState::new(local_dir.clone()),
        PaneState::new(other_dir),
        PaneSide::Left,
        None,
    );
    state.set_remote_backend(backend.clone());
    let mut rt = runtime_with_keys(state);
    rt.update(|s, _tx| {
        s.navigate_pane(PaneSide::Left, Location::Ssh(remote_dir.clone()), None);
    });
    rt.update(|s, tx| {
        assert!(s.match_opposite_pane(tx));
    });
    assert_eq!(rt.state.right.cwd, Location::Ssh(remote_dir));
    assert_eq!(rt.state.right.load_state, PaneLoadState::Ready);
    assert_eq!(backend.active_targets_snapshot(), vec![target]);

    let zip_root = ZipPath::root(&archive_path);
    let listing =
        zip_fs::read_zip_directory_listing(&rt.state.zip_cache, &zip_root, SystemTime::now())
            .expect("read zip");
    rt.state.left.cwd = Location::Zip(zip_root.clone());
    let left_gen = rt.state.left.load_gen + 1;
    rt.state.left.load_gen = left_gen;
    assert!(
        rt.state
            .apply_listing_result(PaneSide::Left, left_gen, Ok(listing))
    );

    rt.update(|s, tx| {
        assert!(s.match_opposite_pane(tx));
    });
    assert_eq!(rt.state.right.cwd, Location::Zip(zip_root));
    assert_eq!(rt.state.right.load_state, PaneLoadState::Ready);
    assert_eq!(rt.state.zip_cache.lock().expect("zip cache").len(), 1);
}

#[test]
fn match_opposite_pane_respects_standby_and_modal_banners() {
    let mut state = fixture_state();
    state.window_closed = true;
    let mut rt = runtime_with_keys(state);
    rt.update(|s, tx| {
        assert!(!s.match_opposite_pane(tx));
    });

    rt.state.window_closed = false;
    install_pending_conflict(&mut rt.state);
    rt.update(|s, tx| {
        assert!(!s.match_opposite_pane(tx));
    });

    rt.state.pending_conflict = None;
    install_pending_remote_delete(&mut rt.state);
    rt.update(|s, tx| {
        assert!(!s.match_opposite_pane(tx));
    });
    assert_eq!(rt.state.right.cwd, Location::local("/Users/demo/Documents"));
}

#[test]
fn cmd_u_and_cmd_shift_u_route_layout_actions_and_dismiss_popovers() {
    let mut rt = runtime_with_view(fixture_state());
    let cmd = Mods {
        cmd: true,
        ..Mods::default()
    };
    let cmd_shift = Mods {
        cmd: true,
        shift: true,
        ..Mods::default()
    };

    // Normal browsing: Cmd+U swaps panes, keeping physical focus on Left.
    assert_key_captured(&mut rt, Key::Command('u'), cmd);
    assert_eq!(rt.state.active, PaneSide::Left);
    assert_eq!(rt.state.left.cwd, Location::local("/Users/demo/Documents"));
    assert_eq!(
        rt.state.right.cwd,
        Location::local("/Users/demo/Projects/zeropane")
    );

    // Uppercase Command('U') with Shift matches opposite pane (works identically on JIS and US).
    assert_key_captured(&mut rt, Key::Command('U'), cmd_shift);
    assert_eq!(rt.state.right.cwd, Location::local("/Users/demo/Documents"));
    assert_eq!(rt.state.active, PaneSide::Left);

    // Popover open: Cmd+U dismisses popover and swaps panes.
    rt.state.right.cwd = Location::local("/Users/demo/Projects/zeropane");
    rt.update(|s, tx| {
        assert!(s.open_bookmarks_popover(tx));
    });
    send_key(&mut rt, Key::Command('u'), cmd);
    assert!(rt.state.bookmarks_popover.is_none());
    assert_eq!(
        rt.state.left.cwd,
        Location::local("/Users/demo/Projects/zeropane")
    );
    assert_eq!(rt.state.right.cwd, Location::local("/Users/demo/Documents"));

    // Modal confirmation banners consume Cmd+U and Cmd+Shift+U without changing layout.
    install_pending_conflict(&mut rt.state);
    assert_key_captured(&mut rt, Key::Command('u'), cmd);
    assert_key_captured(&mut rt, Key::Command('u'), cmd_shift);
    assert_eq!(
        rt.state.left.cwd,
        Location::local("/Users/demo/Projects/zeropane")
    );
    assert_eq!(rt.state.right.cwd, Location::local("/Users/demo/Documents"));

    rt.state.pending_conflict = None;
    install_pending_remote_delete(&mut rt.state);
    assert_key_captured(&mut rt, Key::Command('u'), cmd);
    assert_key_captured(&mut rt, Key::Command('u'), cmd_shift);
    assert_eq!(
        rt.state.left.cwd,
        Location::local("/Users/demo/Projects/zeropane")
    );
    assert_eq!(rt.state.right.cwd, Location::local("/Users/demo/Documents"));
}

#[test]
fn cmd_u_and_cmd_shift_u_yield_to_focused_inline_text_inputs() {
    let mut rt = runtime_with_view(fixture_state());
    let cmd = Mods {
        cmd: true,
        ..Mods::default()
    };
    let cmd_shift = Mods {
        cmd: true,
        shift: true,
        ..Mods::default()
    };

    // Focus path jump TextEdit in the real Rune view and verify capture yields.
    rt.update(|s, tx| {
        s.open_path_jump(tx);
    });
    rt.frame(0.0);
    rt.update(|s, tx| {
        assert!(tx.text_focused(), "path jump input should be focused");
        assert!(!s.on_key_capture(
            &KeyEvent {
                key: Key::Command('u'),
                mods: cmd
            },
            tx
        ));
        assert!(!s.on_key_capture(
            &KeyEvent {
                key: Key::Command('u'),
                mods: cmd_shift,
            },
            tx,
        ));
    });
    assert_eq!(
        rt.state.left.cwd,
        Location::local("/Users/demo/Projects/zeropane")
    );
    assert_eq!(rt.state.right.cwd, Location::local("/Users/demo/Documents"));

    // Focus quick filter TextEdit and verify capture yields.
    rt.update(|s, tx| {
        s.cancel_path_jump(tx);
        s.open_quick_filter(tx);
    });
    rt.frame(0.0);
    rt.update(|s, tx| {
        assert!(tx.text_focused(), "quick filter input should be focused");
        assert!(!s.on_key_capture(
            &KeyEvent {
                key: Key::Command('u'),
                mods: cmd
            },
            tx
        ));
        assert!(!s.on_key_capture(
            &KeyEvent {
                key: Key::Command('u'),
                mods: cmd_shift,
            },
            tx,
        ));
    });
    assert_eq!(
        rt.state.left.cwd,
        Location::local("/Users/demo/Projects/zeropane")
    );
    assert_eq!(rt.state.right.cwd, Location::local("/Users/demo/Documents"));
}
