use std::fs;
use std::path::PathBuf;
use std::time::Instant;

use rune::{Key, KeyEvent, Mods};

use crate::app::input::{CTX_CALC_FOLDER_SIZE, CTX_CALC_SIZE, CTX_CALC_SIZES};
use crate::dir_size::{DirSizeProgress, PaneDirSizeResult};
use crate::fs::{DirEntry, EntryKind, SortColumn, SortDirection, SortSpec};
use crate::pane::{PaneSide, PaneState};

use super::*;

#[test]
fn calculate_active_pane_size_populates_total_and_child_cells_and_clears_on_reload() {
    let (_root, left_dir, right_dir) = temp_workspace("dir-size-pane");
    let alpha = left_dir.join("alpha");
    let app = left_dir.join("Demo.app");
    fs::create_dir_all(&alpha).expect("create alpha");
    fs::create_dir_all(app.join("Contents")).expect("create app");
    fs::write(left_dir.join("top.txt"), vec![1u8; 250]).expect("write top");
    fs::write(alpha.join("a.bin"), vec![2u8; 1_500]).expect("write a");
    fs::write(app.join("Contents/Info.plist"), vec![3u8; 500]).expect("write plist");

    let mut rt = runtime_with_keys(real_dir_state(&left_dir, &right_dir));

    rt.update(|s, tx| {
        assert!(s.calculate_active_pane_size(tx));
    });

    assert!(rt.state.pane_size_job(PaneSide::Left).is_none());
    assert_eq!(rt.state.left.dir_total_size.map(|r| r.bytes), Some(2_250));
    assert!(rt.state.right.dir_total_size.is_none());

    let alpha_idx = entry_index(&rt.state.left, "alpha");
    let app_idx = entry_index(&rt.state.left, "Demo.app");
    assert_eq!(rt.state.left.entries[alpha_idx].size_bytes, Some(1_500));
    assert_eq!(rt.state.left.entries[alpha_idx].size_label, "1.5 KB");
    assert_eq!(rt.state.left.entries[app_idx].size_bytes, Some(500));
    assert_eq!(rt.state.left.entries[app_idx].size_label, "500 B");

    // Manual refresh clears dir_total_size and resets directory Size labels to `--`.
    rt.update(|s, tx| {
        s.refresh_active_pane(tx);
    });
    assert!(rt.state.left.dir_total_size.is_none());
    let alpha_idx = entry_index(&rt.state.left, "alpha");
    assert_eq!(rt.state.left.entries[alpha_idx].size_bytes, None);
    assert_eq!(rt.state.left.entries[alpha_idx].size_label, "--");
}

#[test]
fn calculate_selected_dir_sizes_updates_targeted_entries_only() {
    let (_root, left_dir, right_dir) = temp_workspace("dir-size-selected");
    let alpha = left_dir.join("alpha");
    let beta = left_dir.join("beta");
    fs::create_dir_all(&alpha).expect("create alpha");
    fs::create_dir_all(&beta).expect("create beta");
    fs::write(alpha.join("a.bin"), vec![1u8; 4_000]).expect("write a");
    fs::write(beta.join("b.bin"), vec![2u8; 9_000]).expect("write b");

    let mut rt = runtime_with_keys(real_dir_state(&left_dir, &right_dir));
    let alpha_idx = entry_index(&rt.state.left, "alpha");
    rt.state.left.select_index(alpha_idx);

    rt.update(|s, tx| {
        assert!(s.calculate_selected_dir_sizes(PaneSide::Left, tx));
    });

    assert!(rt.state.left.dir_total_size.is_none());
    let alpha_idx = entry_index(&rt.state.left, "alpha");
    let beta_idx = entry_index(&rt.state.left, "beta");
    assert_eq!(rt.state.left.entries[alpha_idx].size_bytes, Some(4_000));
    assert_eq!(rt.state.left.entries[beta_idx].size_bytes, None);
}

#[test]
fn pane_size_job_fences_stale_results_coexists_with_mutations_and_cancels_cleanly() {
    let mut rt = runtime_with_keys(fixture_state());

    // Start an in-flight job on the synthetic `/Users/demo/...` path (stays pending in headless tests).
    rt.update(|s, tx| {
        assert!(s.calculate_active_pane_size(tx));
    });
    let (job_id, load_gen, control) = {
        let job = rt
            .state
            .active_pane_size_job()
            .expect("pending pane size job");
        assert!(!job.shows_progress());
        assert!(
            rt.state.can_mutate(),
            "size calculation must not block mutations"
        );
        (job.job_id, job.pane_load_gen, job.control.clone())
    };

    // Delayed progress reveal triggers once elapsed >= PROGRESS_SHOW_DELAY.
    rt.state.pane_size_jobs[0].as_mut().expect("job").started_at =
        Instant::now() - PROGRESS_SHOW_DELAY;
    assert!(rt.state.poll_dir_size_progress());
    assert!(
        rt.state
            .active_pane_size_job()
            .expect("job")
            .shows_progress()
    );

    // Throttled progress updates format cleanly.
    assert!(rt.state.update_pane_size_progress(
        PaneSide::Left,
        load_gen,
        job_id,
        DirSizeProgress {
            bytes_so_far: 2_500_000,
            files_so_far: 1_234,
        },
    ));
    assert_eq!(
        rt.state
            .active_pane_size_job()
            .expect("job")
            .format_summary(),
        "Calculating folder size… (2.5 MB, 1,234 files)"
    );

    // Wrong generation or wrong job ID is rejected cleanly.
    rt.update(|s, tx| {
        assert!(!s.finish_pane_dir_size(
            PaneSide::Left,
            load_gen + 1,
            job_id,
            PaneDirSizeResult::default(),
            tx,
        ));
        assert!(!s.finish_pane_dir_size(
            PaneSide::Left,
            load_gen,
            job_id + 1,
            PaneDirSizeResult::default(),
            tx,
        ));
    });
    assert!(rt.state.active_pane_size_job().is_some());

    // Pressing Escape cancels the running pane size job cleanly.
    send_key(&mut rt, Key::Escape, Mods::default());
    assert!(control.is_cancelled());
    assert!(rt.state.active_pane_size_job().is_none());

    // Navigation, FSEvents refresh, and window close all cancel active size jobs.
    rt.update(|s, tx| {
        assert!(s.calculate_active_pane_size(tx));
    });
    let nav_ctrl = rt
        .state
        .active_pane_size_job()
        .expect("job")
        .control
        .clone();
    rt.state
        .navigate_pane(PaneSide::Left, PathBuf::from("/Users/demo/Other"), None);
    assert!(nav_ctrl.is_cancelled());
    assert!(rt.state.active_pane_size_job().is_none());

    // Put pane back to Ready, start job, verify FSEvents cancels it.
    let load_gen_id = rt.state.left.load_gen;
    rt.state.apply_load_result(
        PaneSide::Left,
        load_gen_id,
        Ok(fixture_entries("/Users/demo/Other")),
    );
    rt.update(|s, tx| {
        assert!(s.calculate_active_pane_size(tx));
    });
    let fs_ctrl = rt
        .state
        .active_pane_size_job()
        .expect("job")
        .control
        .clone();
    rt.update(|s, tx| {
        let _ = s.handle_fs_watch_event(true, false, tx);
    });
    assert!(fs_ctrl.is_cancelled());
    assert!(rt.state.active_pane_size_job().is_none());

    // Window close cancels jobs across both panes.
    rt.update(|s, tx| {
        assert!(s.calculate_pane_size(PaneSide::Left, tx));
        assert!(s.calculate_pane_size(PaneSide::Right, tx));
    });
    let left_ctrl = rt
        .state
        .pane_size_job(PaneSide::Left)
        .expect("left job")
        .control
        .clone();
    let right_ctrl = rt
        .state
        .pane_size_job(PaneSide::Right)
        .expect("right job")
        .control
        .clone();
    rt.state.handle_window_close();
    assert!(left_ctrl.is_cancelled());
    assert!(right_ctrl.is_cancelled());
    assert!(rt.state.pane_size_job(PaneSide::Left).is_none());
    assert!(rt.state.pane_size_job(PaneSide::Right).is_none());
}

#[test]
fn context_menus_and_ctrl_cmd_s_shortcut_expose_size_actions_properly() {
    let mut state = fixture_state();
    // Mark right pane as errored to test disabled state.
    let err_gen = state
        .right
        .begin_navigation(PathBuf::from("/Users/demo/Protected"), None);
    state.apply_load_result(
        PaneSide::Right,
        err_gen,
        Err("Permission denied".to_owned()),
    );

    let dir_entry = state.left.entries[1].clone(); // `src`
    let file_entry = state.left.entries[2].clone(); // `Cargo.toml`
    let app_entry = state.left.entries[3].clone(); // `Safari.app`

    let dir_menu = state.build_entry_context_menu(&dir_entry);
    assert_eq!(
        dir_menu.find(CTX_CALC_SIZE).map(|i| i.title()),
        Some("Calculate Size")
    );

    let app_menu = state.build_entry_context_menu(&app_entry);
    assert_eq!(
        app_menu.find(CTX_CALC_SIZE).map(|i| i.title()),
        Some("Calculate Size")
    );

    let file_menu = state.build_entry_context_menu(&file_entry);
    assert!(file_menu.find(CTX_CALC_SIZE).is_none());

    let parent_menu = state.build_parent_context_menu(PaneSide::Left);
    assert!(parent_menu.find(CTX_CALC_SIZE).is_none());
    assert!(parent_menu.find(CTX_CALC_FOLDER_SIZE).is_none());

    // Multi-selection containing `src` + `Cargo.toml` exposes `Calculate Sizes`.
    assert_eq!(state.left.selected, 1);
    assert!(state.left.extend_selection_down());
    let mixed_batch = state.build_batch_context_menu(2);
    assert_eq!(
        mixed_batch.find(CTX_CALC_SIZES).map(|i| i.title()),
        Some("Calculate Sizes")
    );

    // Multi-selection containing ONLY regular files omits `Calculate Sizes`.
    let files_only_pane = PaneState::with_entries(
        PathBuf::from("/Users/demo/Files"),
        vec![
            DirEntry::from_parts(
                "a.txt".to_owned(),
                PathBuf::from("/Users/demo/Files/a.txt"),
                EntryKind::File,
                Some(10),
                "1m ago".to_owned(),
            ),
            DirEntry::from_parts(
                "b.txt".to_owned(),
                PathBuf::from("/Users/demo/Files/b.txt"),
                EntryKind::File,
                Some(20),
                "1m ago".to_owned(),
            ),
        ],
        0,
    );
    let mut files_only_state = AppState::with_panes(
        files_only_pane,
        state.right.clone(),
        PaneSide::Left,
        state.home_dir.clone(),
    );
    assert!(files_only_state.left.select_all());
    let file_only_batch = files_only_state.build_batch_context_menu(2);
    assert!(file_only_batch.find(CTX_CALC_SIZES).is_none());

    // Pane background context menu enables `Calculate Folder Size` on readable pane and disables on error pane.
    let ok_pane_menu = state.build_pane_context_menu(PaneSide::Left, 0);
    let calc_ok = ok_pane_menu
        .find(CTX_CALC_FOLDER_SIZE)
        .expect("calculate-folder-size item");
    assert_eq!(calc_ok.title(), "Calculate Folder Size");
    assert!(calc_ok.is_enabled());
    assert!(calc_ok.key_equivalent_shortcut().is_some());

    let err_pane_menu = state.build_pane_context_menu(PaneSide::Right, 0);
    let calc_err = err_pane_menu
        .find(CTX_CALC_FOLDER_SIZE)
        .expect("calculate-folder-size item on error pane");
    assert!(!calc_err.is_enabled());

    // Ctrl+Cmd+S shortcut starts active pane calculation and yields to modal popovers.
    let mut rt = runtime_with_keys(state);
    let ctrl_cmd_s = KeyEvent {
        key: Key::Text("s".to_owned()),
        mods: Mods {
            cmd: true,
            ctrl: true,
            ..Mods::default()
        },
    };

    // Blocked while bookmarks popover is open.
    rt.update(|s, tx| {
        assert!(s.toggle_bookmarks_popover(tx));
        assert!(s.on_key_capture(&ctrl_cmd_s, tx));
    });
    assert!(rt.state.active_pane_size_job().is_none());

    // Works once popover closes.
    rt.update(|s, tx| {
        s.close_bookmarks_popover();
        assert!(s.on_key_capture(&ctrl_cmd_s, tx));
    });
    assert!(rt.state.active_pane_size_job().is_some());
}

#[test]
fn completing_dir_size_while_sorted_by_size_resorts_and_preserves_selection() {
    let (_root, left_dir, right_dir) = temp_workspace("dir-size-resort");
    let alpha = left_dir.join("alpha");
    let beta = left_dir.join("beta");
    fs::create_dir_all(&alpha).expect("create alpha");
    fs::create_dir_all(&beta).expect("create beta");
    fs::write(alpha.join("small.bin"), vec![1u8; 100]).expect("write small");
    fs::write(beta.join("big.bin"), vec![2u8; 5_000]).expect("write big");

    let mut state = real_dir_state(&left_dir, &right_dir);
    state.left.sort = SortSpec::new(SortColumn::Size, SortDirection::Descending);
    let alpha_idx = entry_index(&state.left, "alpha");
    state.left.select_index(alpha_idx);

    let mut rt = runtime_with_keys(state);
    rt.update(|s, tx| {
        assert!(s.calculate_active_pane_size(tx));
    });

    // `beta` (5 KB) moves ahead of `alpha` (100 B), while selection stays on `alpha`.
    let dir_names: Vec<&str> = rt
        .state
        .left
        .entries
        .iter()
        .filter(|e| e.kind == EntryKind::Directory)
        .map(|e| e.name.as_str())
        .collect();
    assert_eq!(dir_names, vec!["beta", "alpha"]);
    assert_eq!(
        rt.state.left.selected_entry().map(|e| e.name.as_str()),
        Some("alpha")
    );
}

#[test]
fn quick_look_auto_calculates_dir_and_app_size_propagates_reuses_cache_skips_parent_and_cancels() {
    use std::time::SystemTime;

    use crate::preview::{
        self, DirSizeDisplay, MetadataPreview, PreviewContent, PreviewOutcome, PreviewPayload,
    };

    let (_root, left_dir, right_dir) = temp_workspace("ql-dir-size");
    let folder = left_dir.join("docs");
    let app = left_dir.join("Tool.app");
    fs::create_dir_all(&folder).expect("create docs");
    fs::create_dir_all(app.join("Contents")).expect("create Tool.app");
    fs::write(folder.join("guide.txt"), vec![b'a'; 2_400]).expect("write guide");
    fs::write(app.join("Contents/Info.plist"), vec![b'b'; 800]).expect("write plist");

    let mut rt = runtime_with_keys(real_dir_state(&left_dir, &right_dir));
    let docs_idx = entry_index(&rt.state.left, "docs");
    rt.state.left.select_index(docs_idx);

    // 1. Opening Quick Look on a real directory auto-calculates size and updates the active pane `Size` column.
    let docs_outcome =
        preview::load_preview(&folder, EntryKind::Directory, None, SystemTime::now());
    rt.update(|s, tx| {
        s.open_preview_for_active(tx);
        assert!(s.apply_preview_outcome(docs_outcome, tx));
    });

    assert!(rt.state.preview_size_job.is_none());
    let docs_idx = entry_index(&rt.state.left, "docs");
    assert_eq!(rt.state.left.entries[docs_idx].size_bytes, Some(2_400));
    assert_eq!(rt.state.left.entries[docs_idx].size_label, "2.4 KB");
    match &rt.state.preview.as_ref().expect("preview").content {
        PreviewContent::Metadata(meta) => match meta.dir_size {
            DirSizeDisplay::Ready(res) => {
                assert_eq!(res.bytes, 2_400);
                assert_eq!(res.file_count, 1);
            }
            other => panic!("expected Ready dir size, got {other:?}"),
        },
        other => panic!("expected Metadata preview, got {other:?}"),
    }

    // 2. Re-applying preview outcome for an already-cached folder reuses cached size immediately without spawning a job.
    let cached_outcome =
        preview::load_preview(&folder, EntryKind::Directory, None, SystemTime::now());
    rt.update(|s, tx| {
        assert!(s.apply_preview_outcome(cached_outcome, tx));
    });
    assert!(rt.state.preview_size_job.is_none());

    // 3. Opening Quick Look on an `.app` bundle also auto-calculates and updates the active pane.
    let app_idx = entry_index(&rt.state.left, "Tool.app");
    rt.state.left.select_index(app_idx);
    let app_outcome = preview::load_preview(&app, EntryKind::AppBundle, None, SystemTime::now());
    rt.update(|s, tx| {
        s.refresh_preview_for_active(tx);
        assert!(s.apply_preview_outcome(app_outcome, tx));
    });
    let app_idx = entry_index(&rt.state.left, "Tool.app");
    assert_eq!(rt.state.left.entries[app_idx].size_bytes, Some(800));
    assert_eq!(rt.state.left.entries[app_idx].size_label, "800 B");

    // 4. Selecting `..` (EntryKind::Parent) NEVER starts recursive parent calculation.
    rt.state.left.select_index(0);
    let parent_path = rt.state.left.entries[0]
        .as_local_path()
        .expect("local parent")
        .to_path_buf();
    let parent_outcome =
        preview::load_preview(&parent_path, EntryKind::Parent, None, SystemTime::now());
    rt.update(|s, tx| {
        s.refresh_preview_for_active(tx);
        assert!(s.apply_preview_outcome(parent_outcome, tx));
    });
    assert!(rt.state.preview_size_job.is_none());
    match &rt.state.preview.as_ref().expect("preview").content {
        PreviewContent::Metadata(meta) => {
            assert_eq!(meta.dir_size, DirSizeDisplay::None);
        }
        other => panic!("expected Metadata for parent row, got {other:?}"),
    }

    // 5. Synthetic (in-flight) Quick Look directory calculation cancels on cursor move and close without updating pane.
    let mut rt_fake = runtime_with_keys(fixture_state());
    let src_path = rt_fake.state.left.entries[1]
        .as_local_path()
        .expect("local entry")
        .to_path_buf();
    let fake_outcome = PreviewOutcome {
        path: crate::location::Location::Local(src_path.clone()),
        kind_label: "Folder".to_owned(),
        file_size: None,
        payload: PreviewPayload::Metadata(MetadataPreview {
            kind_label: "Folder".to_owned(),
            size_label: "--".to_owned(),
            packed_label: None,
            dir_size: DirSizeDisplay::None,
            modified_label: "2m ago".to_owned(),
            permissions_label: "rwxr-xr-x (0755)".to_owned(),
            item_count_label: Some("3 items".to_owned()),
            display_path: "~/Projects/zeropane/src".to_owned(),
            note: None,
            thumbnail_eligible: false,
            thumbnail: None,
        }),
    };
    rt_fake.update(|s, tx| {
        s.open_preview_for_active(tx);
        assert!(s.apply_preview_outcome(fake_outcome, tx));
    });
    let (job_id, ctrl) = {
        let job = rt_fake
            .state
            .preview_size_job
            .as_ref()
            .expect("pending preview size job");
        (job.job_id, job.control.clone())
    };
    assert!(rt_fake.state.update_preview_dir_size_progress(
        job_id,
        &src_path,
        DirSizeProgress {
            bytes_so_far: 9_000,
            files_so_far: 12,
        },
    ));
    rt_fake.update(|s, tx| {
        s.close_preview(tx);
    });
    assert!(ctrl.is_cancelled());
    assert!(rt_fake.state.preview_size_job.is_none());
    assert_eq!(rt_fake.state.left.entries[1].size_bytes, None);
}
