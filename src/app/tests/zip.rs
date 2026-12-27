use std::fs::{self, File};
use std::io::Write;
use std::path::Path;
use std::time::Instant;

use rune::{Key, Mods};

use crate::fs::{EntryKind, SortColumn};
use crate::location::{Location, ZipPath};
use crate::pane::{PaneLoadState, PaneSide};
use crate::zip_index::{ZIP_CD_HEADER_SIG, ZIP_EOCD_SIG};

use super::*;

pub(super) struct TestZipEntry<'a> {
    pub name: &'a str,
    pub uncompressed_size: u32,
    pub compressed_size: u32,
    pub compression_method: u16,
    pub flags: u16,
    pub host_os: u8,
    pub external_attrs: u32,
}

impl<'a> TestZipEntry<'a> {
    pub(super) fn file(name: &'a str, size: u32) -> Self {
        Self {
            name,
            uncompressed_size: size,
            compressed_size: size / 2,
            compression_method: 8,
            flags: 0,
            host_os: 3,
            external_attrs: (0o100_644u32) << 16,
        }
    }

    pub(super) fn dir(name: &'a str) -> Self {
        Self {
            name,
            uncompressed_size: 0,
            compressed_size: 0,
            compression_method: 0,
            flags: 0,
            host_os: 3,
            external_attrs: (0o040_755u32) << 16,
        }
    }
}

pub(super) fn write_synthetic_zip(path: &Path, entries: &[TestZipEntry<'_>]) {
    let mut buf = Vec::new();
    for entry in entries {
        let name_bytes = entry.name.as_bytes();
        buf.extend_from_slice(&ZIP_CD_HEADER_SIG.to_le_bytes());
        buf.extend_from_slice(&((u16::from(entry.host_os) << 8) | 20).to_le_bytes());
        buf.extend_from_slice(&20u16.to_le_bytes());
        buf.extend_from_slice(&entry.flags.to_le_bytes());
        buf.extend_from_slice(&entry.compression_method.to_le_bytes());
        buf.extend_from_slice(&((12u16 << 11) | (15 << 5)).to_le_bytes());
        buf.extend_from_slice(&(((2026u16 - 1980) << 9) | (4 << 5) | 10).to_le_bytes());
        buf.extend_from_slice(&0x1122_3344u32.to_le_bytes());
        buf.extend_from_slice(&entry.compressed_size.to_le_bytes());
        buf.extend_from_slice(&entry.uncompressed_size.to_le_bytes());
        buf.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
        buf.extend_from_slice(&0u16.to_le_bytes());
        buf.extend_from_slice(&0u16.to_le_bytes());
        buf.extend_from_slice(&0u16.to_le_bytes());
        buf.extend_from_slice(&0u16.to_le_bytes());
        buf.extend_from_slice(&entry.external_attrs.to_le_bytes());
        buf.extend_from_slice(&0u32.to_le_bytes());
        buf.extend_from_slice(name_bytes);
    }
    let cd_size = buf.len() as u32;
    buf.extend_from_slice(&ZIP_EOCD_SIG.to_le_bytes());
    buf.extend_from_slice(&0u16.to_le_bytes());
    buf.extend_from_slice(&0u16.to_le_bytes());
    buf.extend_from_slice(&(entries.len() as u16).to_le_bytes());
    buf.extend_from_slice(&(entries.len() as u16).to_le_bytes());
    buf.extend_from_slice(&cd_size.to_le_bytes());
    buf.extend_from_slice(&0u32.to_le_bytes());
    buf.extend_from_slice(&0u16.to_le_bytes());

    File::create(path)
        .expect("create synthetic zip")
        .write_all(&buf)
        .expect("write synthetic zip");
}

#[test]
fn enter_descend_exit_history_sort_filter_and_type_ahead_inside_zip_archive() {
    let (_ws, left, right) = temp_workspace("zip-nav");
    let archive = left.join("release.zip");
    write_synthetic_zip(
        &archive,
        &[
            TestZipEntry::file("README.md", 120),
            TestZipEntry::file("Cargo.toml", 512),
            TestZipEntry::file("nested.zip", 800),
            TestZipEntry::file("src/ui/pane.rs", 2_048),
            TestZipEntry::file("src/main.rs", 640),
            TestZipEntry::dir("docs/"),
            TestZipEntry::file("docs/guide.md", 300),
        ],
    );
    fs::write(left.join("sibling.txt"), b"hello").expect("sibling");

    let mut rt = runtime_with_keys(real_dir_state(&left, &right));
    let zip_idx = entry_index(&rt.state.left, "release.zip");
    rt.state.left.select_index(zip_idx);

    // 1. Return on local `.zip` enters virtual archive root without touching opposite pane.
    send_key(&mut rt, Key::Enter, Mods::default());
    assert_eq!(rt.state.left.cwd, Location::zip_root(&archive));
    assert_eq!(rt.state.left.load_state, PaneLoadState::Ready);
    assert_eq!(rt.state.right.cwd, Location::Local(right.clone()));
    assert!(rt.state.left.can_go_back());
    assert_eq!(rt.state.zip_cache.lock().expect("lock").len(), 1);
    let root_names: Vec<&str> = rt
        .state
        .left
        .entries
        .iter()
        .map(|e| e.name.as_str())
        .collect();
    assert_eq!(
        root_names,
        vec!["..", "docs", "src", "Cargo.toml", "nested.zip", "README.md"]
    );

    // 2. Sorting inside `.zip` works in memory (directories stay before files).
    rt.update(|s, tx| s.toggle_sort_column(PaneSide::Left, SortColumn::Size, tx));
    let sorted_files: Vec<&str> = rt
        .state
        .left
        .entries
        .iter()
        .filter(|e| e.kind == EntryKind::File)
        .map(|e| e.name.as_str())
        .collect();
    assert_eq!(sorted_files, vec!["nested.zip", "Cargo.toml", "README.md"]);

    let cmd_mods = Mods {
        cmd: true,
        ..Mods::default()
    };

    // 3. Quick filter (`⌘F`) and clear (`Escape`) work inside `.zip`.
    send_key(&mut rt, Key::Command('f'), cmd_mods);
    assert!(rt.state.left.filter_open);
    rt.update(|s, tx| {
        s.left_filter_edit = rune::TextEdit::new("read");
        s.update_filter_query(PaneSide::Left, tx);
    });
    assert_eq!(
        rt.state
            .left
            .entries
            .iter()
            .map(|e| e.name.as_str())
            .collect::<Vec<_>>(),
        vec!["..", "README.md"]
    );
    send_key(&mut rt, Key::Escape, Mods::default());
    assert!(!rt.state.left.has_active_filter());

    // 4. Type-ahead jumps to `src` and Enter descends into `src`.
    send_key(&mut rt, Key::Text("s".to_owned()), Mods::default());
    assert_eq!(
        rt.state.left.selected_entry().map(|e| e.name.as_str()),
        Some("src")
    );
    send_key(&mut rt, Key::Enter, Mods::default());
    assert_eq!(rt.state.left.cwd, Location::zip(&archive, "src"));
    assert_eq!(
        rt.state
            .left
            .entries
            .iter()
            .map(|e| e.name.as_str())
            .collect::<Vec<_>>(),
        vec!["..", "ui", "main.rs"]
    );

    // 5. Return on an in-archive regular file opens opposite-pane Quick Look instead of launching.
    let main_idx = entry_index(&rt.state.left, "main.rs");
    rt.state.left.select_index(main_idx);
    send_key(&mut rt, Key::Enter, Mods::default());
    assert!(rt.state.preview.is_some());
    assert_eq!(
        rt.state.preview.as_ref().map(|p| &p.source_path),
        Some(&Location::zip(&archive, "src/main.rs"))
    );
    // Close Quick Look.
    send_key(&mut rt, Key::Text(" ".to_owned()), Mods::default());
    assert!(rt.state.preview.is_none());

    // 6. Backspace ascends from `src` to archive root with `src` re-selected.
    send_key(&mut rt, Key::Backspace, Mods::default());
    assert_eq!(rt.state.left.cwd, Location::zip_root(&archive));
    assert_eq!(
        rt.state.left.selected_entry().map(|e| e.name.as_str()),
        Some("src")
    );

    // 7. Nested `.zip` inside `.zip` opens Quick Look rather than entering nested archive.
    let nested_idx = entry_index(&rt.state.left, "nested.zip");
    rt.state.left.select_index(nested_idx);
    send_key(&mut rt, Key::Enter, Mods::default());
    assert_eq!(rt.state.left.cwd, Location::zip_root(&archive));
    assert_eq!(
        rt.state.preview.as_ref().map(|p| &p.source_path),
        Some(&Location::zip(&archive, "nested.zip"))
    );
    send_key(&mut rt, Key::Text(" ".to_owned()), Mods::default());

    // 8. Back (`⌘[`) and Forward (`⌘]`) navigate across archive history.
    send_key(&mut rt, Key::Command('['), cmd_mods);
    assert_eq!(rt.state.left.cwd, Location::zip(&archive, "src"));
    send_key(&mut rt, Key::Command(']'), cmd_mods);
    assert_eq!(rt.state.left.cwd, Location::zip_root(&archive));

    // 9. Exiting archive root via `Backspace` returns to enclosing local folder with `release.zip` scheduled for selection, and evicts cache.
    send_key(&mut rt, Key::Backspace, Mods::default());
    assert_eq!(rt.state.left.cwd, Location::Local(left.clone()));
    assert_eq!(
        rt.state.left.pending_select_name.as_deref(),
        Some("release.zip")
    );
    assert_eq!(rt.state.zip_cache.lock().expect("lock").len(), 0);
}

#[test]
fn double_click_enters_valid_zip_and_corrupt_zip_stays_on_current_directory() {
    let (_ws, left, right) = temp_workspace("zip-corrupt");
    let good = left.join("good.zip");
    let bad = left.join("broken.zip");
    write_synthetic_zip(&good, &[TestZipEntry::file("hello.txt", 5)]);
    fs::write(&bad, b"not a valid zip payload").expect("write corrupt zip");

    let mut rt = runtime_with_keys(real_dir_state(&left, &right));

    // Corrupt `.zip` refuses cleanly, stays on `left`, and shows error notice.
    let bad_idx = entry_index(&rt.state.left, "broken.zip");
    rt.state.left.select_index(bad_idx);
    send_key(&mut rt, Key::Enter, Mods::default());
    assert_eq!(rt.state.left.cwd, Location::Local(left.clone()));
    assert_eq!(rt.state.left.load_state, PaneLoadState::Ready);
    assert!(
        rt.state
            .status_notice
            .as_deref()
            .is_some_and(|msg| msg.contains("broken.zip")),
        "expected error notice mentioning broken.zip, got {:?}",
        rt.state.status_notice
    );
    assert_eq!(rt.state.zip_cache.lock().expect("lock").len(), 0);

    // Double-clicking valid `.zip` enters virtual archive root.
    let good_idx = entry_index(&rt.state.left, "good.zip");
    let t0 = Instant::now();
    rt.update(|s, tx| {
        s.click_row(PaneSide::Left, good_idx, t0, tx);
        s.click_row(
            PaneSide::Left,
            good_idx,
            t0 + std::time::Duration::from_millis(120),
            tx,
        );
    });
    assert_eq!(rt.state.left.cwd, Location::Zip(ZipPath::root(&good)));
    assert_eq!(rt.state.left.entries.len(), 2);
}

#[test]
fn inline_path_jump_and_copy_path_work_inside_zip_panes() {
    let (_ws, left, right) = temp_workspace("zip-jump-copy");
    let archive = left.join("pkg.zip");
    write_synthetic_zip(
        &archive,
        &[
            TestZipEntry::file("README.md", 100),
            TestZipEntry::file("src/ui/pane.rs", 500),
            TestZipEntry::file("docs/guide.md", 200),
        ],
    );

    let mut rt = runtime_with_keys(real_dir_state(&left, &right));
    let zip_idx = entry_index(&rt.state.left, "pkg.zip");
    rt.state.left.select_index(zip_idx);
    send_key(&mut rt, Key::Enter, Mods::default());
    assert_eq!(rt.state.left.cwd, Location::zip_root(&archive));

    // 1. Path jump prefills `<archive>` at root.
    rt.update(|s, tx| s.open_path_jump(tx));
    assert_eq!(rt.state.path_jump_edit.text, archive.display().to_string());

    // 2. Archive-relative jump into `src/ui`.
    rt.update(|s, tx| {
        s.path_jump_edit = rune::TextEdit::new("src/ui");
        assert!(s.submit_path_jump(tx));
    });
    assert!(rt.state.path_jump.is_none());
    assert_eq!(rt.state.left.cwd, Location::zip(&archive, "src/ui"));

    // 3. Path jump inside subdir prefills `<archive>/src/ui`.
    rt.update(|s, tx| s.open_path_jump(tx));
    assert_eq!(
        rt.state.path_jump_edit.text,
        format!("{}/src/ui", archive.display())
    );

    // 4. Archive-absolute jump `/docs` navigates inside archive.
    rt.update(|s, tx| {
        s.path_jump_edit = rune::TextEdit::new("/docs");
        assert!(s.submit_path_jump(tx));
    });
    assert_eq!(rt.state.left.cwd, Location::zip(&archive, "docs"));

    // 5. Missing archive path keeps editor open with validation error.
    rt.update(|s, tx| {
        s.open_path_jump(tx);
        s.path_jump_edit = rune::TextEdit::new("/does-not-exist");
        assert!(!s.submit_path_jump(tx));
    });
    assert!(
        rt.state
            .path_jump
            .as_ref()
            .and_then(|j| j.error.as_deref())
            .is_some()
    );
    rt.update(|s, tx| s.cancel_path_jump(tx));

    // 6. Copy Path (`⌥⌘C`) copies `<archive>/docs/guide.md` and folder fallback `<archive>/docs`.
    let guide_idx = entry_index(&rt.state.left, "guide.md");
    rt.state.left.select_index(guide_idx);
    assert_eq!(
        rt.state
            .left
            .selected_entry()
            .map(|e| e.posix_path_string()),
        Some(format!("{}/docs/guide.md", archive.display()))
    );
    rt.update(|s, tx| assert!(s.copy_selected_paths_to_clipboard(tx)));
    assert_eq!(
        rt.state.status_notice.as_deref(),
        Some("Copied path for \"guide.md\"")
    );

    rt.state.left.select_index(0); // `..` row -> falls back to folder path
    rt.update(|s, tx| assert!(s.copy_selected_paths_to_clipboard(tx)));
    assert_eq!(
        rt.state.status_notice.as_deref(),
        Some("Copied path \"pkg.zip/docs\"")
    );

    // 7. Submitting an existing local path escapes the archive and evicts the zip cache.
    rt.update(|s, tx| {
        s.open_path_jump(tx);
        s.path_jump_edit = rune::TextEdit::new(right.display().to_string());
        assert!(s.submit_path_jump(tx));
    });
    assert_eq!(rt.state.left.cwd, Location::Local(right.clone()));
    assert_eq!(rt.state.zip_cache.lock().expect("lock").len(), 0);
}

#[test]
fn zip_fsevents_noop_reload_deletion_and_standby_reopen_lifecycle() {
    let (_ws, left, right) = temp_workspace("zip-watch-lifecycle");
    let archive = left.join("live.zip");
    write_synthetic_zip(&archive, &[TestZipEntry::file("v1.txt", 10)]);

    let mut rt = runtime_with_keys(real_dir_state(&left, &right));
    let zip_idx = entry_index(&rt.state.left, "live.zip");
    rt.state.left.select_index(zip_idx);
    send_key(&mut rt, Key::Enter, Mods::default());
    assert_eq!(rt.state.left.cwd, Location::zip_root(&archive));
    assert_eq!(rt.state.zip_cache.lock().expect("lock").len(), 1);

    // 1. Unrelated sibling change when archive `(len, mtime)` is unchanged is a strict no-op.
    let rev_before = rt.state.left.revision;
    let mut refreshed = true;
    rt.update(|s, tx| {
        refreshed = s.handle_fs_watch_event(true, false, tx);
    });
    assert!(!refreshed, "unchanged archive must not trigger redraw");
    assert_eq!(rt.state.left.revision, rev_before);

    // 2. Modifying the `.zip` on disk reloads entries via FSEvents quiet refresh.
    write_synthetic_zip(
        &archive,
        &[
            TestZipEntry::file("v1.txt", 10),
            TestZipEntry::file("v2.txt", 20),
        ],
    );
    rt.update(|s, tx| {
        refreshed = s.handle_fs_watch_event(true, false, tx);
    });
    assert!(refreshed, "modified archive must reload");
    assert_eq!(
        rt.state
            .left
            .entries
            .iter()
            .map(|e| e.name.as_str())
            .collect::<Vec<_>>(),
        vec!["..", "v1.txt", "v2.txt"]
    );

    // 3. Opposite-pane Quick Look shadowing a `.zip` pane preserves its cached index.
    let mut rt_shadow = runtime_with_keys(real_dir_state(&left, &right));
    let r_zip = right.join("shadowed.zip");
    write_synthetic_zip(&r_zip, &[TestZipEntry::file("inside.txt", 42)]);
    rt_shadow.update(|s, tx| s.refresh_pane(PaneSide::Right, None, tx));
    let r_idx = entry_index(&rt_shadow.state.right, "shadowed.zip");
    rt_shadow.state.right.select_index(r_idx);
    rt_shadow.update(|s, tx| {
        s.activate_selected(PaneSide::Right, tx);
        s.set_active_pane(PaneSide::Left);
        s.open_preview_for_active(tx);
        s.reconcile_zip_caches();
    });
    assert!(rt_shadow.state.preview.is_some());
    assert_eq!(rt_shadow.state.zip_cache.lock().expect("lock").len(), 1);

    // 4. Standby (`handle_window_close`) evicts cached `.zip` indexes; reopen re-indexes cleanly.
    rt.update(|s, _| s.handle_window_close());
    assert!(rt.state.window_closed);
    assert_eq!(rt.state.zip_cache.lock().expect("lock").len(), 0);

    rt.update(|s, tx| {
        let _ = s.handle_window_reopen(false, tx);
    });
    assert!(!rt.state.window_closed);
    assert_eq!(rt.state.zip_cache.lock().expect("lock").len(), 1);
    assert_eq!(rt.state.left.load_state, PaneLoadState::Ready);

    // 5. Deleting the `.zip` archive surfaces a recoverable error and `Backspace` exits cleanly.
    fs::remove_file(&archive).expect("remove live.zip");
    rt.update(|s, tx| {
        refreshed = s.handle_fs_watch_event(true, false, tx);
    });
    assert!(refreshed);
    assert!(matches!(rt.state.left.load_state, PaneLoadState::Error(_)));
    assert_eq!(rt.state.zip_cache.lock().expect("lock").len(), 0);

    send_key(&mut rt, Key::Backspace, Mods::default());
    assert_eq!(rt.state.left.cwd, Location::Local(left.clone()));
    assert_eq!(
        rt.state.left.pending_select_name.as_deref(),
        Some("live.zip")
    );
}

#[test]
fn phase1_read_only_guards_refuse_all_mutations_local_actions_drops_and_persistence() {
    let (_ws, left, right) = temp_workspace("zip-guards");
    let archive = left.join("guard.zip");
    write_synthetic_zip(
        &archive,
        &[
            TestZipEntry::dir("sub/"),
            TestZipEntry::file("sub/item.txt", 100),
            TestZipEntry::file("inner.zip", 50),
        ],
    );
    let archive_bytes_before = fs::read(&archive).expect("read archive before");
    let right_file = right.join("local.txt");
    fs::write(&right_file, b"untouched").expect("write right local file");

    let mut rt = runtime_with_keys(real_dir_state(&left, &right));
    let zip_idx = entry_index(&rt.state.left, "guard.zip");
    rt.state.left.select_index(zip_idx);
    send_key(&mut rt, Key::Enter, Mods::default());
    assert_eq!(rt.state.left.cwd, Location::zip_root(&archive));

    let sub_idx = entry_index(&rt.state.left, "sub");
    rt.state.left.select_index(sub_idx);

    // 1. Rename (F2), New Folder (F7 / Cmd+Shift+N), Trash (F8 / Cmd+Backspace).
    rt.update(|s, tx| {
        assert!(!s.start_rename(tx));
        assert!(s.rename.is_none());
        assert!(s.status_notice.is_some());

        assert!(!s.start_new_folder(tx));
        assert!(s.new_folder.is_none());

        s.trigger_trash_selected(tx);
        assert!(s.active_op.is_none());
        assert!(s.pending_remote_delete.is_none());
    });

    // 2. Cross-pane Copy (F5) and Move (F6) FROM `.zip` pane.
    rt.update(|s, tx| {
        s.trigger_cross_pane_transfer(TransferKind::Copy, tx);
        assert!(s.active_op.is_none());
        s.trigger_cross_pane_transfer(TransferKind::Move, tx);
        assert!(s.active_op.is_none());
    });

    // 3. Clipboard Copy (Cmd+C), Paste (Cmd+V / Option+Cmd+V), Compress, Extract.
    rt.update(|s, tx| {
        s.copy_selected_to_clipboard(tx);
        assert!(s.status_notice.is_some());

        s.paste_from_clipboard(TransferKind::Copy, tx);
        assert!(s.active_op.is_none());

        s.paste_from_clipboard(TransferKind::Move, tx);
        assert!(s.active_op.is_none());

        s.trigger_compress_selected(tx);
        assert!(s.active_op.is_none());

        s.trigger_extract_selected(tx);
        assert!(s.active_op.is_none());
    });

    // 4. Local-only actions: Bookmark (Cmd+D), Terminal (Ctrl+Cmd+T), Finder (Opt+Cmd+R), Size (Ctrl+Cmd+S).
    rt.update(|s, tx| {
        assert!(!s.toggle_bookmark_active(tx));
        assert!(s.bookmarks.is_empty());

        assert!(!s.open_active_pane_in_terminal(tx));
        assert!(s.last_terminal_launch.is_none());

        assert!(!s.reveal_active_in_finder(tx));
        assert!(s.last_finder_launch.is_none());

        assert!(!s.calculate_active_pane_size(tx));
        assert!(!s.calculate_selected_dir_sizes(PaneSide::Left, tx));
        assert!(s.pane_size_job(PaneSide::Left).is_none());
    });

    // 5. Drag initiation from `.zip` pane is refused; in-app and external drops onto `.zip` pane (including `..`) are refused.
    assert!(
        rt.state
            .build_row_drag_payload(PaneSide::Left, sub_idx)
            .is_none()
    );

    let right_idx = entry_index(&rt.state.right, "local.txt");
    let right_payload = rt
        .state
        .build_row_drag_payload(PaneSide::Right, right_idx)
        .expect("local payload");
    assert!(
        !rt.state
            .accepts_file_drop_target(&right_payload, &DropTarget::Pane(PaneSide::Left))
    );
    assert!(!rt.state.accepts_file_drop_target(
        &right_payload,
        &DropTarget::DirectoryRow {
            side: PaneSide::Left,
            index: sub_idx,
            path: Location::zip(&archive, "sub"),
        }
    ));
    assert!(!rt.state.accepts_file_drop_target(
        &right_payload,
        &DropTarget::ParentRow {
            side: PaneSide::Left,
            path: Location::Local(left.clone()),
        }
    ));
    assert!(!rt.state.accepts_external_drop_target(
        std::slice::from_ref(&right_file),
        &DropTarget::Pane(PaneSide::Left)
    ));
    assert!(!rt.state.accepts_external_drop_target(
        std::slice::from_ref(&right_file),
        &DropTarget::ParentRow {
            side: PaneSide::Left,
            path: Location::Local(left.clone()),
        }
    ));

    // 6. Cross-pane Copy/Move FROM local right pane TO `.zip` left pane is refused.
    rt.update(|s, tx| {
        s.set_active_pane(PaneSide::Right);
        s.right.select_index(right_idx);
        s.trigger_cross_pane_transfer(TransferKind::Copy, tx);
        assert!(s.active_op.is_none());
        s.trigger_cross_pane_transfer(TransferKind::Move, tx);
        assert!(s.active_op.is_none());
    });

    // 7. Startup persistence saves `last_local_dirs` (`left`), never `.zip` interior.
    let snapshot = rt.state.persisted_snapshot();
    assert_eq!(snapshot.left_dir, Some(left.clone()));
    assert_eq!(snapshot.right_dir, Some(right.clone()));

    // 8. Zero disk mutation on archive or local files.
    assert_eq!(
        fs::read(&archive).expect("read archive after"),
        archive_bytes_before
    );
    assert!(right_file.exists());
}

#[test]
fn context_menus_expose_default_app_on_local_zip_and_read_only_actions_inside_zip_panes() {
    let (_ws, left, right) = temp_workspace("zip-menus");
    let archive = left.join("bundle.zip");
    write_synthetic_zip(
        &archive,
        &[
            TestZipEntry::dir("src/"),
            TestZipEntry::file("src/lib.rs", 256),
            TestZipEntry::file("README.md", 128),
        ],
    );

    let mut rt = runtime_with_keys(real_dir_state(&left, &right));
    let zip_idx = entry_index(&rt.state.left, "bundle.zip");
    let zip_entry = rt.state.left.entries[zip_idx].clone();

    // 1. Local `.zip` row offers Open, Open with Default App, Quick Look, and Extract.
    let local_zip_menu = rt.state.build_entry_context_menu(&zip_entry);
    assert_eq!(local_zip_menu.find("open").map(|i| i.title()), Some("Open"));
    assert_eq!(
        local_zip_menu.find("open-default-app").map(|i| i.title()),
        Some("Open with Default App")
    );
    assert_eq!(
        local_zip_menu.find("quick-look").map(|i| i.title()),
        Some("Quick Look")
    );
    assert_eq!(
        local_zip_menu.find("extract").map(|i| i.title()),
        Some("Extract")
    );
    assert!(local_zip_menu.find("compress").is_none());

    // Enter `.zip` archive.
    rt.state.left.select_index(zip_idx);
    send_key(&mut rt, Key::Enter, Mods::default());
    assert_eq!(rt.state.left.cwd, Location::zip_root(&archive));

    let forbidden = [
        "rename",
        "new-folder",
        "copy-opposite",
        "move-opposite",
        "copy-clipboard",
        "paste-copy",
        "paste-move",
        "trash",
        "compress",
        "extract",
        "open-terminal-entry",
        "open-terminal-pane",
        "reveal-in-finder",
        "open-finder-pane",
        "calculate-size",
        "calculate-sizes",
        "calculate-folder-size",
    ];

    // 2. Virtual folder inside `.zip` includes Open, Quick Look, Copy Path, Refresh, Exit Archive.
    let src_idx = entry_index(&rt.state.left, "src");
    let src_menu = rt
        .state
        .build_entry_context_menu(&rt.state.left.entries[src_idx]);
    assert!(src_menu.find("open").is_some());
    assert!(src_menu.find("quick-look").is_some());
    assert!(src_menu.find("copy-path").is_some());
    assert!(src_menu.find("refresh").is_some());
    assert!(src_menu.find("exit-archive").is_some());
    for id in forbidden {
        assert!(
            src_menu.find(id).is_none(),
            "unexpected item {id} in zip folder menu"
        );
    }

    // 3. Regular file inside `.zip` omits Open, keeps Quick Look, Copy Path, Refresh, Exit Archive.
    let readme_idx = entry_index(&rt.state.left, "README.md");
    let file_menu = rt
        .state
        .build_entry_context_menu(&rt.state.left.entries[readme_idx]);
    assert!(file_menu.find("open").is_none());
    assert!(file_menu.find("quick-look").is_some());
    assert!(file_menu.find("copy-path").is_some());
    assert!(file_menu.find("refresh").is_some());
    assert!(file_menu.find("exit-archive").is_some());
    for id in forbidden {
        assert!(
            file_menu.find(id).is_none(),
            "unexpected item {id} in zip file menu"
        );
    }

    // 4. Multi-selection batch menu inside `.zip` exposes Copy N Paths, Clear Selection, Refresh, Exit Archive.
    let batch_menu = rt.state.build_batch_context_menu(2);
    assert_eq!(
        batch_menu.find("copy-path").map(|i| i.title()),
        Some("Copy 2 Paths")
    );
    assert!(batch_menu.find("clear-selection").is_some());
    assert!(batch_menu.find("refresh").is_some());
    assert!(batch_menu.find("exit-archive").is_some());
    for id in forbidden {
        assert!(
            batch_menu.find(id).is_none(),
            "unexpected item {id} in zip batch menu"
        );
    }

    // 5. `..` row at archive root offers Exit Archive + Refresh (no New Folder).
    let root_parent_menu = rt.state.build_parent_context_menu(PaneSide::Left);
    assert_eq!(
        root_parent_menu.find("exit-archive").map(|i| i.title()),
        Some("Exit Archive")
    );
    assert!(root_parent_menu.find("open-parent").is_none());
    assert!(root_parent_menu.find("refresh").is_some());
    assert!(root_parent_menu.find("new-folder").is_none());

    // 6. Empty pane background inside `.zip` offers Copy Folder Path, Refresh, Show Hidden Files, Sort By, Exit Archive.
    let bg_menu = rt.state.build_pane_context_menu(PaneSide::Left, 3);
    assert!(bg_menu.find("copy-pane-path").is_some());
    assert!(bg_menu.find("refresh").is_some());
    assert!(bg_menu.find("toggle-hidden").is_some());
    assert!(bg_menu.find("sort-name").is_some());
    assert!(bg_menu.find("exit-archive").is_some());
    for id in forbidden {
        assert!(
            bg_menu.find(id).is_none(),
            "unexpected item {id} in zip background menu"
        );
    }

    // 7. Descend into `src/` and verify `..` offers Open Parent Folder + Exit Archive, and Exit Archive jumps directly out.
    rt.state.left.select_index(src_idx);
    send_key(&mut rt, Key::Enter, Mods::default());
    assert_eq!(rt.state.left.cwd, Location::zip(&archive, "src"));
    let sub_parent_menu = rt.state.build_parent_context_menu(PaneSide::Left);
    assert!(sub_parent_menu.find("open-parent").is_some());
    assert!(sub_parent_menu.find("exit-archive").is_some());
    assert!(sub_parent_menu.find("refresh").is_some());
    assert!(sub_parent_menu.find("new-folder").is_none());

    rt.update(|s, tx| s.handle_context_menu_action(PaneSide::Left, "exit-archive", tx));
    assert_eq!(rt.state.left.cwd, Location::Local(left.clone()));
    assert_eq!(
        rt.state.left.pending_select_name.as_deref(),
        Some("bundle.zip")
    );
}

#[test]
fn quick_look_inside_zip_renders_zero_decompression_metadata_without_size_or_thumbnail_jobs() {
    let (_ws, left, right) = temp_workspace("zip-ql");
    let archive = left.join("release.zip");
    let mut encrypted = TestZipEntry::file("secret.txt", 4_096);
    encrypted.compressed_size = 1_024;
    encrypted.flags = 0x0001;
    let mut symlink = TestZipEntry::file("current", 16);
    symlink.host_os = 19;
    symlink.external_attrs = (0o120_777u32) << 16;
    symlink.compression_method = 0;
    symlink.compressed_size = 16;

    write_synthetic_zip(
        &archive,
        &[
            TestZipEntry::dir("src/"),
            TestZipEntry::file("src/main.rs", 2_048),
            TestZipEntry::file("src/lib.rs", 512),
            encrypted,
            symlink,
        ],
    );

    let mut rt = runtime_with_keys(real_dir_state(&left, &right));
    let zip_idx = entry_index(&rt.state.left, "release.zip");
    rt.state.left.select_index(zip_idx);
    send_key(&mut rt, Key::Enter, Mods::default());

    // 1. Encrypted regular file inside `.zip`.
    let secret_idx = entry_index(&rt.state.left, "secret.txt");
    rt.state.left.select_index(secret_idx);
    send_key(&mut rt, Key::Text(" ".to_owned()), Mods::default());
    let Some(preview) = rt.state.preview.as_ref() else {
        panic!("expected Quick Look preview to open");
    };
    let crate::preview::PreviewContent::Metadata(meta) = &preview.content else {
        panic!("expected Metadata preview for zip entry");
    };
    assert!(meta.kind_label.contains("Encrypted"));
    assert!(meta.size_label.contains("4.1 KB"));
    assert_eq!(
        meta.packed_label.as_deref(),
        Some("1.0 KB (Deflate • Encrypted)")
    );
    assert_eq!(meta.display_path, "release.zip/secret.txt");
    assert_eq!(meta.permissions_label, "rw-r--r-- (0644)");
    assert!(!meta.thumbnail_eligible);
    assert!(rt.state.preview_size_job.is_none());
    assert!(rt.state.preview_thumbnail_job.is_none());

    // 2. Virtual folder inside `.zip` shows child count and starts zero recursive size jobs.
    let src_idx = entry_index(&rt.state.left, "src");
    rt.update(|s, tx| {
        s.left.select_index(src_idx);
        s.refresh_preview_for_active(tx);
    });
    let crate::preview::PreviewContent::Metadata(dir_meta) =
        &rt.state.preview.as_ref().expect("dir preview").content
    else {
        panic!("expected Metadata preview for virtual folder");
    };
    assert_eq!(dir_meta.kind_label, "Archived Folder");
    assert_eq!(dir_meta.item_count_label.as_deref(), Some("2 items"));
    assert_eq!(dir_meta.display_path, "release.zip/src");
    assert!(dir_meta.packed_label.is_none());
    assert!(rt.state.preview_size_job.is_none());

    // 3. Symlink inside `.zip`.
    let link_idx = entry_index(&rt.state.left, "current");
    rt.update(|s, tx| {
        s.left.select_index(link_idx);
        s.refresh_preview_for_active(tx);
    });
    let crate::preview::PreviewContent::Metadata(link_meta) =
        &rt.state.preview.as_ref().expect("link preview").content
    else {
        panic!("expected Metadata preview for symlink");
    };
    assert_eq!(link_meta.kind_label, "Archived Symbolic Link");
    assert_eq!(link_meta.packed_label.as_deref(), Some("16 B (Store)"));

    // 4. `..` row at archive root renders Enclosing Folder without spawning local dir-size jobs.
    rt.update(|s, tx| {
        s.left.select_index(0);
        s.refresh_preview_for_active(tx);
    });
    let crate::preview::PreviewContent::Metadata(parent_meta) =
        &rt.state.preview.as_ref().expect("parent preview").content
    else {
        panic!("expected Metadata preview for ..");
    };
    assert_eq!(parent_meta.kind_label, "Enclosing Folder");
    assert!(!parent_meta.thumbnail_eligible);
    assert!(rt.state.preview_size_job.is_none());
}
