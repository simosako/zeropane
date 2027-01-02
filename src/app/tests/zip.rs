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

        assert!(!s.start_new_file(tx));
        assert!(s.new_file.is_none());
        assert_eq!(
            s.status_notice.as_deref(),
            Some("ZIP archives are read-only")
        );
        assert!(
            s.build_pane_context_menu_with_clipboard(PaneSide::Left, 0, false)
                .find("new-file")
                .is_none()
        );
        assert!(
            s.build_parent_context_menu(PaneSide::Left)
                .find("new-file")
                .is_none()
        );

        s.trigger_trash_selected(tx);
        assert!(s.active_op.is_none());
        assert!(s.pending_remote_delete.is_none());
    });

    // 2. Cross-pane Move (F6) FROM `.zip` pane is refused (Copy F5 is tested separately).
    rt.update(|s, tx| {
        s.trigger_cross_pane_transfer(TransferKind::Move, tx);
        assert!(s.active_op.is_none());
    });

    // 3. Paste (Cmd+V / Option+Cmd+V) into `.zip` pane, Compress, and Extract are refused.
    rt.update(|s, tx| {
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

    // 5. Synthetic `..` row cannot be dragged; in-app and external drops onto `.zip` pane (including `..`) are refused.
    assert!(rt.state.build_row_drag_payload(PaneSide::Left, 0).is_none());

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

    // 6. Cross-pane Copy/Move FROM local right pane TO `.zip` left pane is refused with status notice.
    rt.update(|s, tx| {
        s.set_active_pane(PaneSide::Right);
        s.right.select_index(right_idx);
        s.trigger_cross_pane_transfer(TransferKind::Copy, tx);
        assert!(s.active_op.is_none());
        assert_eq!(
            s.status_notice.as_deref(),
            Some("Cannot copy into ZIP archive — ZIP archives are read-only")
        );
        s.trigger_cross_pane_transfer(TransferKind::Move, tx);
        assert!(s.active_op.is_none());
        assert_eq!(
            s.status_notice.as_deref(),
            Some("Cannot move into ZIP archive — ZIP archives are read-only")
        );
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

    let forbidden_entry = [
        "rename",
        "new-folder",
        "move-opposite",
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
    let forbidden_bg = [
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

    // 2. Virtual folder inside `.zip` includes Open, Quick Look, Copy to Opposite Pane, Copy, Copy Path, Refresh, Exit Archive.
    let src_idx = entry_index(&rt.state.left, "src");
    let src_menu = rt
        .state
        .build_entry_context_menu(&rt.state.left.entries[src_idx]);
    assert!(src_menu.find("open").is_some());
    assert!(src_menu.find("quick-look").is_some());
    assert_eq!(
        src_menu
            .find("copy-opposite")
            .map(|i| (i.title(), i.is_enabled())),
        Some(("Copy to Opposite Pane", true))
    );
    assert_eq!(
        src_menu.find("copy-clipboard").map(|i| i.title()),
        Some("Copy")
    );
    assert!(src_menu.find("copy-path").is_some());
    assert!(src_menu.find("refresh").is_some());
    assert!(src_menu.find("exit-archive").is_some());
    for id in forbidden_entry {
        assert!(
            src_menu.find(id).is_none(),
            "unexpected item {id} in zip folder menu"
        );
    }

    // 3. Regular file inside `.zip` omits Open, keeps Quick Look, Copy to Opposite Pane, Copy, Copy Path, Refresh, Exit Archive.
    let readme_idx = entry_index(&rt.state.left, "README.md");
    let file_menu = rt
        .state
        .build_entry_context_menu(&rt.state.left.entries[readme_idx]);
    assert!(file_menu.find("open").is_none());
    assert!(file_menu.find("quick-look").is_some());
    assert_eq!(
        file_menu
            .find("copy-opposite")
            .map(|i| (i.title(), i.is_enabled())),
        Some(("Copy to Opposite Pane", true))
    );
    assert_eq!(
        file_menu.find("copy-clipboard").map(|i| i.title()),
        Some("Copy")
    );
    assert!(file_menu.find("copy-path").is_some());
    assert!(file_menu.find("refresh").is_some());
    assert!(file_menu.find("exit-archive").is_some());
    for id in forbidden_entry {
        assert!(
            file_menu.find(id).is_none(),
            "unexpected item {id} in zip file menu"
        );
    }

    // 4. Multi-selection batch menu inside `.zip` exposes Copy N Items to Opposite Pane, Copy N Items, Copy N Paths, Clear Selection, Refresh, Exit Archive.
    let batch_menu = rt.state.build_batch_context_menu(2);
    assert_eq!(
        batch_menu
            .find("copy-opposite")
            .map(|i| (i.title(), i.is_enabled())),
        Some(("Copy 2 Items to Opposite Pane", true))
    );
    assert_eq!(
        batch_menu.find("copy-clipboard").map(|i| i.title()),
        Some("Copy 2 Items")
    );
    assert_eq!(
        batch_menu.find("copy-path").map(|i| i.title()),
        Some("Copy 2 Paths")
    );
    assert!(batch_menu.find("clear-selection").is_some());
    assert!(batch_menu.find("refresh").is_some());
    assert!(batch_menu.find("exit-archive").is_some());
    for id in forbidden_entry {
        assert!(
            batch_menu.find(id).is_none(),
            "unexpected item {id} in zip batch menu"
        );
    }

    // 4b. Background pane context menu on local right pane enables Paste and disables Move Items Here when `.zip` clipboard is populated.
    rt.state.internal_clipboard = Some(crate::app::InternalClipboard::Zip(vec![ZipPath::new(
        &archive,
        "README.md",
    )]));
    let local_bg_zip_clip = rt.state.build_pane_context_menu(PaneSide::Right, 1);
    assert_eq!(
        local_bg_zip_clip
            .find("paste-copy")
            .map(|i| (i.title(), i.is_enabled())),
        Some(("Paste Item", true))
    );
    assert_eq!(
        local_bg_zip_clip
            .find("paste-move")
            .map(|i| (i.title(), i.is_enabled())),
        Some(("Move Item Here", false))
    );
    rt.state.internal_clipboard = None;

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
    for id in forbidden_bg {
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

#[test]
fn zip_quick_look_debounces_loads_code_markdown_image_cancels_and_settles_with_zero_idle_redraws() {
    use crate::preview::{MarkdownViewMode, PreviewContent};
    use crate::zip_extract::test_helpers::{ZipBuilderEntry, write_real_zip};

    let (_ws, left, right) = temp_workspace("zip-ql-live");
    let archive = left.join("project.zip");
    write_real_zip(
        &archive,
        &[
            ZipBuilderEntry::deflated("README.md", b"# Hello ZIP\n\nRendered cleanly.\n"),
            ZipBuilderEntry::deflated("main.rs", b"fn main() {\n    println!(\"zip\");\n}\n"),
            ZipBuilderEntry::deflated("icon.png", crate::branding::APP_ICON_PNG),
        ],
    );

    let mut rt = runtime_with_keys(real_dir_state(&left, &right));
    let zip_idx = entry_index(&rt.state.left, "project.zip");
    rt.state.left.select_index(zip_idx);
    send_key(&mut rt, Key::Enter, Mods::default());
    assert_eq!(rt.state.left.cwd, Location::zip_root(&archive));

    // 1. Opening Quick Look on `main.rs` schedules a debounced `.zip` preview job.
    let rs_idx = entry_index(&rt.state.left, "main.rs");
    rt.state.left.select_index(rs_idx);
    send_key(&mut rt, Key::Text(" ".to_owned()), Mods::default());
    assert!(rt.state.pending_zip_preview.is_some());
    assert!(matches!(
        rt.state.preview.as_ref().map(|p| &p.content),
        Some(PreviewContent::Loading)
    ));

    // 2. Rapidly moving cursor to `README.md` before debounce expires supersedes `main.rs`.
    let md_idx = entry_index(&rt.state.left, "README.md");
    rt.update(|s, tx| {
        s.left.select_index(md_idx);
        s.refresh_preview_for_active(tx);
    });
    assert_eq!(
        rt.state
            .pending_zip_preview
            .as_ref()
            .map(|p| p.entry.name.as_str()),
        Some("README.md")
    );

    // Force debounce due and poll until the background worker delivers the Markdown preview.
    if let Some(pending) = rt.state.pending_zip_preview.as_mut() {
        pending.due_at = Instant::now() - std::time::Duration::from_millis(1);
    }
    crate::test_support::wait_until(
        std::time::Duration::from_secs(2),
        "zip Markdown preview delivery",
        || {
            rt.update(|s, tx| {
                let _ = s.poll(0.0, tx);
            });
            matches!(
                rt.state.preview.as_ref().map(|p| &p.content),
                Some(PreviewContent::Markdown(_))
            )
        },
    );

    match rt.state.preview.as_ref().map(|p| &p.content) {
        Some(PreviewContent::Markdown(md)) => {
            assert_eq!(md.mode, MarkdownViewMode::Rendered);
            assert!(md.images.is_empty());
        }
        other => panic!("expected Markdown preview, got {other:?}"),
    }

    // Toggle Source mode on in-archive Markdown works cleanly.
    rt.update(|s, tx| s.toggle_markdown_view_mode(tx));
    assert!(matches!(
        rt.state.preview.as_ref().map(|p| &p.content),
        Some(PreviewContent::Markdown(md)) if md.mode == MarkdownViewMode::Source
    ));

    // Settled preview produces zero idle redraws on subsequent polls.
    assert!(rt.state.pending_zip_preview.is_none());
    assert!(rt.state.active_zip_preview.is_none());
    let mut idle_changed = true;
    rt.update(|s, tx| {
        idle_changed = s.poll(0.0, tx);
    });
    assert!(
        !idle_changed,
        "settled zip preview must not trigger idle redraws"
    );

    // 3. In-archive PNG image decodes in memory via `StartImageBytes`.
    let png_idx = entry_index(&rt.state.left, "icon.png");
    rt.update(|s, tx| {
        s.left.select_index(png_idx);
        s.refresh_preview_for_active(tx);
    });
    if let Some(pending) = rt.state.pending_zip_preview.as_mut() {
        pending.due_at = Instant::now() - std::time::Duration::from_millis(1);
    }
    crate::test_support::wait_until(
        std::time::Duration::from_secs(2),
        "zip PNG image preview delivery",
        || {
            rt.update(|s, tx| {
                let _ = s.poll(0.0, tx);
            });
            matches!(
                rt.state.preview.as_ref().map(|p| &p.content),
                Some(PreviewContent::Image(_))
            )
        },
    );
    assert!(matches!(
        rt.state.preview.as_ref().map(|p| &p.content),
        Some(PreviewContent::Image(_))
    ));

    // 4. Standby (`handle_window_close`) cancels any pending/active `.zip` preview job immediately.
    rt.update(|s, tx| {
        s.left.select_index(rs_idx);
        s.refresh_preview_for_active(tx);
    });
    assert!(rt.state.pending_zip_preview.is_some());
    rt.update(|s, _| s.handle_window_close());
    assert!(rt.state.pending_zip_preview.is_none());
    assert!(rt.state.active_zip_preview.is_none());
}

#[test]
fn zip_f5_and_clipboard_extract_to_local_and_ssh_while_refusing_move_parent_and_zip_target() {
    use crate::app::InternalClipboard;
    use crate::location::{RemotePath, SshTarget, parse_ssh_uri};
    use crate::remote_ops::test_virtual_fs::VirtualRemoteFs;
    use crate::zip_extract::test_helpers::{ZipBuilderEntry, write_real_zip};

    let (_ws, left, right) = temp_workspace("zip-f5-clip");
    let archive = left.join("bundle.zip");
    let other_archive = right.join("other.zip");
    write_real_zip(
        &archive,
        &[
            ZipBuilderEntry::dir("docs/"),
            ZipBuilderEntry::deflated("docs/guide.md", b"# Guide\n"),
            ZipBuilderEntry::deflated("hello.txt", b"hello zip"),
        ],
    );
    write_real_zip(&other_archive, &[ZipBuilderEntry::deflated("x.txt", b"x")]);
    let archive_before = fs::read(&archive).expect("read archive before");

    let vfs = VirtualRemoteFs::new();
    let host = SshTarget::new("prod-web");
    vfs.add_host(host.clone(), "/srv/out");
    let remote_dir = RemotePath::new(host.clone(), "/srv/out");

    let mut state = real_dir_state(&left, &right);
    state.set_remote_backend(Arc::new(vfs.clone()));
    let mem = rune::clipboard::memory();
    let mut rt = runtime_with_keys(state);
    rt.use_clipboard(&mem);

    let zip_idx = entry_index(&rt.state.left, "bundle.zip");
    rt.state.left.select_index(zip_idx);
    send_key(&mut rt, Key::Enter, Mods::default());
    assert_eq!(rt.state.left.cwd, Location::zip_root(&archive));

    // 1. F5 on `..` row inside `.zip` refuses cleanly.
    rt.state.left.select_index(0);
    rt.update(|s, tx| s.trigger_cross_pane_transfer(TransferKind::Copy, tx));
    assert!(
        rt.state
            .status_notice
            .as_deref()
            .is_some_and(|m| m.contains("parent"))
    );

    // 2. F5 from `.zip` into another `.zip` pane is refused cleanly.
    let other_idx = entry_index(&rt.state.right, "other.zip");
    rt.update(|s, tx| {
        s.right.select_index(other_idx);
        s.activate_selected(PaneSide::Right, tx);
    });
    assert!(rt.state.right.is_zip());
    let hello_idx = entry_index(&rt.state.left, "hello.txt");
    rt.state.left.select_index(hello_idx);
    rt.update(|s, tx| s.trigger_cross_pane_transfer(TransferKind::Copy, tx));
    assert_eq!(
        rt.state.status_notice.as_deref(),
        Some("Cannot copy into ZIP archive — ZIP archives are read-only")
    );
    assert!(rt.state.active_op.is_none());

    // Exit right `.zip` pane back to local `right`.
    rt.update(|s, tx| {
        s.set_active_pane(PaneSide::Right);
        let _ = s.navigate_parent(PaneSide::Right);
        s.set_active_pane(PaneSide::Left);
        let _ = tx;
    });
    assert_eq!(rt.state.right.cwd, Location::Local(right.clone()));

    // 3. F5 copies multi-selected file + virtual folder from `.zip` to local opposite pane.
    let docs_idx = entry_index(&rt.state.left, "docs");
    let hello_idx = entry_index(&rt.state.left, "hello.txt");
    rt.state.left.select_index(docs_idx);
    rt.state.left.toggle_selection_at(docs_idx);
    rt.state.left.toggle_selection_at(hello_idx);
    rt.update(|s, tx| s.trigger_cross_pane_transfer(TransferKind::Copy, tx));
    assert_eq!(
        fs::read(right.join("docs/guide.md")).expect("extracted guide"),
        b"# Guide\n"
    );
    assert_eq!(
        fs::read(right.join("hello.txt")).expect("extracted hello"),
        b"hello zip"
    );

    // 4. Cmd+C inside `.zip` populates InternalClipboard::Zip and clears local macOS file URLs.
    mem.set_content(rune::ClipboardContent::new("hello.txt").with_files([right.join("hello.txt")]));
    rt.state.left.clear_selection();
    rt.state.left.select_index(hello_idx);
    send_key(&mut rt, Key::Command('c'), Mods::CMD);
    assert_eq!(
        rt.state.internal_clipboard,
        Some(InternalClipboard::Zip(vec![ZipPath::new(
            &archive,
            "hello.txt"
        )]))
    );
    assert!(mem.content().expect("clip").files().is_empty());

    // 5. Option+Cmd+V (Paste-Move) in local or remote pane refuses `.zip` clipboard cleanly.
    send_key(&mut rt, Key::Tab, Mods::default());
    fs::remove_file(right.join("hello.txt")).expect("remove prior hello.txt");
    send_key(&mut rt, Key::Command('v'), Mods::CMD | Mods::ALT);
    rt.frame(0.0);
    assert!(!right.join("hello.txt").exists());
    assert!(
        rt.state
            .status_notice
            .as_deref()
            .is_some_and(|m| m.contains("read-only") && m.contains("⌘V")),
        "unexpected paste-move notice: {:?}",
        rt.state.status_notice
    );

    // 6. Cmd+V (Paste-Copy) extracts into local pane cleanly.
    send_key(&mut rt, Key::Command('v'), Mods::CMD);
    rt.frame(0.0);
    assert_eq!(
        fs::read(right.join("hello.txt")).expect("pasted hello"),
        b"hello zip"
    );

    // 7. Connect right pane to remote SSH; F5 and Cmd+V stream directly from `.zip` to SSH.
    let parsed = parse_ssh_uri("ssh://prod-web/srv/out").expect("parse ssh");
    rt.update(|s, tx| s.connect_ssh_pane(PaneSide::Right, parsed, tx));
    assert!(rt.state.right.is_remote());

    // Cmd+V in SSH pane pastes `hello.txt` from `.zip` clipboard directly over SFTP!
    send_key(&mut rt, Key::Command('v'), Mods::CMD);
    rt.frame(0.0);
    assert_eq!(
        vfs.read_file(&remote_dir.join("hello.txt")).as_deref(),
        Some(b"hello zip".as_slice())
    );

    // Switch back to `.zip` left pane and F5 copy `docs` folder to remote SSH opposite pane.
    send_key(&mut rt, Key::Tab, Mods::default());
    rt.state.left.select_index(docs_idx);
    rt.update(|s, tx| s.trigger_cross_pane_transfer(TransferKind::Copy, tx));
    assert_eq!(
        vfs.read_file(&remote_dir.join("docs/guide.md")).as_deref(),
        Some(b"# Guide\n".as_slice())
    );

    // 8. Newer local macOS clipboard file URLs take precedence over `.zip` clipboard.
    fs::write(left.join("fresh.txt"), b"fresh local").expect("fresh");
    mem.set_content(rune::ClipboardContent::new("fresh.txt").with_files([left.join("fresh.txt")]));
    send_key(&mut rt, Key::Tab, Mods::default());
    send_key(&mut rt, Key::Command('v'), Mods::CMD);
    rt.frame(0.0);
    assert_eq!(
        vfs.read_file(&remote_dir.join("fresh.txt")).as_deref(),
        Some(b"fresh local".as_slice())
    );
    assert!(rt.state.internal_clipboard.is_none());

    // Source `.zip` archive remains completely untouched on disk.
    assert_eq!(fs::read(&archive).expect("archive after"), archive_before);
}

#[test]
fn zip_in_app_drag_is_copy_only_supports_multiselection_ignores_cmd_never_hands_off_and_rejects_zip_targets()
 {
    use rune::PayloadDragOutcome;

    use crate::location::{RemotePath, SshTarget, parse_ssh_uri};
    use crate::remote_ops::test_virtual_fs::VirtualRemoteFs;
    use crate::zip_extract::test_helpers::{ZipBuilderEntry, write_real_zip};

    let (_ws, left, right) = temp_workspace("zip-dnd");
    let archive = left.join("bundle.zip");
    write_real_zip(
        &archive,
        &[
            ZipBuilderEntry::dir("sub/"),
            ZipBuilderEntry::deflated("sub/a.txt", b"alpha"),
            ZipBuilderEntry::deflated("b.txt", b"beta"),
        ],
    );
    let archive_before = fs::read(&archive).expect("archive before");

    let vfs = VirtualRemoteFs::new();
    let host = SshTarget::new("prod");
    vfs.add_host(host.clone(), "/srv");
    let srv = RemotePath::new(host.clone(), "/srv");

    let mut state = real_dir_state(&left, &right);
    state.set_remote_backend(Arc::new(vfs.clone()));
    let mut rt = runtime_with_keys(state);

    let zip_idx = entry_index(&rt.state.left, "bundle.zip");
    rt.state.left.select_index(zip_idx);
    send_key(&mut rt, Key::Enter, Mods::default());
    assert_eq!(rt.state.left.cwd, Location::zip_root(&archive));

    let sub_idx = entry_index(&rt.state.left, "sub");
    let b_idx = entry_index(&rt.state.left, "b.txt");

    // 1. Multi-selection drag builds payload carrying both entries in display order, never hands off externally.
    rt.state.left.select_index(sub_idx);
    rt.state.left.toggle_selection_at(sub_idx);
    rt.state.left.toggle_selection_at(b_idx);
    let payload = rt
        .state
        .build_row_drag_payload(PaneSide::Left, b_idx)
        .expect("zip multi drag payload");
    assert!(payload.is_zip());
    assert_eq!(
        payload
            .items
            .iter()
            .map(|i| i.name.as_str())
            .collect::<Vec<_>>(),
        vec!["sub", "b.txt"]
    );
    assert!(
        rt.state
            .build_row_drag_out_item(PaneSide::Left, b_idx)
            .is_none()
    );

    // 2. Active `.zip` drag unconditionally resolves to Copy even when ⌘ Command is held.
    rt.update(|s, tx| {
        s.begin_file_drag(PaneSide::Left, b_idx, &payload, tx);
        s.active_mods = Mods::CMD;
    });
    assert_eq!(
        rt.state.resolved_active_drag_kind(),
        Some(TransferKind::Copy)
    );
    assert!(
        rt.state
            .build_row_drag_out_item(PaneSide::Left, b_idx)
            .is_none()
    );

    // `.zip` pane itself rejects drop targets (including virtual folder row).
    assert!(
        !rt.state
            .accepts_file_drop_target(&payload, &DropTarget::Pane(PaneSide::Left))
    );
    assert!(!rt.state.accepts_file_drop_target(
        &payload,
        &DropTarget::DirectoryRow {
            side: PaneSide::Left,
            index: sub_idx,
            path: Location::zip(&archive, "sub"),
        }
    ));

    // HandedOff outcome on `.zip` drag must NOT populate `external_drag_out`.
    rt.state.end_file_drag(PayloadDragOutcome::HandedOff);
    assert!(rt.state.external_drag_out.is_none());

    // 3. Dropping onto local opposite pane (even with ⌘ held) extracts both items cleanly.
    rt.update(|s, tx| {
        s.begin_file_drag(PaneSide::Left, b_idx, &payload, tx);
        s.active_mods = Mods::CMD;
        s.handle_file_drop(
            &payload,
            &DropTarget::Pane(PaneSide::Right),
            &Location::Local(right.clone()),
            s.right.dev_id,
            tx,
        );
    });
    assert_eq!(fs::read(right.join("sub/a.txt")).expect("a.txt"), b"alpha");
    assert_eq!(fs::read(right.join("b.txt")).expect("b.txt"), b"beta");

    // 4. Dropping onto remote SSH opposite pane extracts over SFTP cleanly.
    let parsed = parse_ssh_uri("ssh://prod/srv").expect("parse");
    rt.update(|s, tx| s.connect_ssh_pane(PaneSide::Right, parsed, tx));
    let single_payload = rt
        .state
        .build_row_drag_payload(PaneSide::Left, b_idx)
        .expect("single zip drag");
    rt.update(|s, tx| {
        s.begin_file_drag(PaneSide::Left, b_idx, &single_payload, tx);
        s.handle_file_drop(
            &single_payload,
            &DropTarget::Pane(PaneSide::Right),
            &Location::Ssh(srv.clone()),
            None,
            tx,
        );
    });
    assert_eq!(
        vfs.read_file(&srv.join("b.txt")).as_deref(),
        Some(b"beta".as_slice())
    );

    // 5. Dragging from a normal local pane onto a `.zip` pane surfaces live hover refusal and
    // sets a clear status-bar notice on drop without mutating the archive.
    let local_file = right.join("local.txt");
    fs::write(&local_file, b"local").expect("write local.txt");
    let mut rt_refuse = runtime_with_keys(real_dir_state(&left, &right));
    let zip_idx2 = entry_index(&rt_refuse.state.left, "bundle.zip");
    rt_refuse.state.left.select_index(zip_idx2);
    send_key(&mut rt_refuse, Key::Enter, Mods::default());
    assert!(rt_refuse.state.left.is_zip());
    let local_idx = entry_index(&rt_refuse.state.right, "local.txt");
    let local_payload = rt_refuse
        .state
        .build_row_drag_payload(PaneSide::Right, local_idx)
        .expect("local drag payload");
    assert!(
        !rt_refuse
            .state
            .accepts_file_drop_target(&local_payload, &DropTarget::Pane(PaneSide::Left))
    );
    assert!(
        rt_refuse
            .state
            .is_read_only_zip_drop_target(&local_payload, PaneSide::Left)
    );
    rt_refuse.update(|s, tx| {
        s.begin_file_drag(PaneSide::Right, local_idx, &local_payload, tx);
        s.update_drag_hover(
            DropTarget::Pane(PaneSide::Left),
            s.left.cwd.clone(),
            None,
            rune::PayloadHoverPhase::Enter,
            tx,
        );
    });
    assert_eq!(
        rt_refuse
            .state
            .active_drag
            .as_ref()
            .and_then(|d| d.hovered_read_only_zip),
        Some(PaneSide::Left)
    );
    assert!(rt_refuse.state.hovered_drop_target().is_none());
    rt_refuse.update(|s, tx| {
        let zip_cwd = s.left.cwd.clone();
        s.handle_file_drop(
            &local_payload,
            &DropTarget::Pane(PaneSide::Left),
            &zip_cwd,
            None,
            tx,
        );
    });
    assert!(rt_refuse.state.active_drag.is_none());
    assert!(rt_refuse.state.active_op.is_none());
    assert_eq!(
        rt_refuse.state.status_notice.as_deref(),
        Some("Cannot copy into ZIP archive — ZIP archives are read-only")
    );
    assert_eq!(
        fs::read(&archive).expect("archive untouched"),
        archive_before
    );
}

#[test]
fn renaming_ancestor_directory_updates_zip_pane_archive_location() {
    use crate::zip_extract::test_helpers::{ZipBuilderEntry, write_real_zip};

    let dir = crate::test_support::TestDir::new("zip-ancestor-rename");
    let left_root = dir.join("left");
    let parent_dir = left_root.join("releases");
    let right_dir = dir.join("right");
    fs::create_dir_all(&parent_dir).expect("mkdir releases");
    fs::create_dir_all(&right_dir).expect("mkdir right");

    let archive = parent_dir.join("bundle.zip");
    write_real_zip(
        &archive,
        &[ZipBuilderEntry::stored("docs/readme.txt", b"hello")],
    );

    let mut rt = runtime_with_keys(real_dir_state(&left_root, &parent_dir));
    // Browse into bundle.zip/docs in the right pane.
    rt.state.active = PaneSide::Right;
    let zip_idx = entry_index(&rt.state.right, "bundle.zip");
    rt.state.right.select_index(zip_idx);
    send_key(&mut rt, Key::Enter, Mods::default());
    let docs_idx = entry_index(&rt.state.right, "docs");
    rt.state.right.select_index(docs_idx);
    send_key(&mut rt, Key::Enter, Mods::default());
    assert_eq!(rt.state.right.cwd, Location::zip(&archive, "docs"));

    // Rename the ancestor directory "releases" -> "archived" in the left pane.
    rt.state.active = PaneSide::Left;
    let rel_idx = entry_index(&rt.state.left, "releases");
    rt.state.left.select_index(rel_idx);
    rt.update(|s, tx| {
        assert!(s.start_rename(tx));
    });
    rt.state.rename_edit = rune::TextEdit::new("archived".to_owned());
    rt.update(|s, tx| {
        assert!(s.submit_rename(tx));
    });

    let moved_archive = left_root.join("archived").join("bundle.zip");
    assert!(moved_archive.is_file());
    assert_eq!(
        rt.state.right.cwd,
        Location::zip(&moved_archive, "docs"),
        "ZIP pane browsing inside a renamed ancestor directory must rewrite its archive path"
    );
}
