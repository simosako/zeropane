use std::time::Duration;

use rune::{Key, KeyEvent, Mods, StandardUndoItem, StandardUndoState};

use crate::fs::EntryKind;
use crate::location::Location;
use crate::ops::{
    self, ConflictInfo, ConflictResolution, MoveRecord, OpOutcome, TransferControl, TransferItem,
    TransferKind, TransferProgress, UndoEntry,
};
use crate::pane::PaneSide;

use super::super::operations::BatchConflictAction;
use super::super::*;
use super::{
    entry_index, real_dir_state, runtime_with_keys, runtime_with_view, send_key, temp_workspace,
};

#[test]
fn f5_copies_and_f6_moves_across_panes_and_syncs_quick_look() {
    let (_root, left, right) = temp_workspace("f5-f6");
    std::fs::write(left.join("alpha.txt"), b"alpha").expect("write alpha");
    std::fs::write(left.join("beta.txt"), b"beta").expect("write beta");

    let mut rt = runtime_with_keys(real_dir_state(&left, &right));
    assert_eq!(
        rt.state.left.selected_entry().map(|e| e.name.as_str()),
        Some("alpha.txt")
    );

    // F5 copies alpha.txt into right pane and refreshes right pane.
    send_key(&mut rt, Key::Function(5), Mods::default());
    assert!(left.join("alpha.txt").exists());
    assert_eq!(
        std::fs::read(right.join("alpha.txt")).expect("read copied alpha"),
        b"alpha"
    );
    assert_eq!(
        rt.state.right.selected_entry().map(|e| e.name.as_str()),
        Some("alpha.txt")
    );

    // Select beta.txt, open Quick Look, then F6 move beta.txt to right pane.
    send_key(&mut rt, Key::Down, Mods::default());
    assert_eq!(
        rt.state.left.selected_entry().map(|e| e.name.as_str()),
        Some("beta.txt")
    );
    send_key(&mut rt, Key::Text(" ".to_owned()), Mods::default());
    assert_eq!(
        rt.state.preview.as_ref().map(|p| p.entry_name.as_str()),
        Some("beta.txt")
    );

    send_key(&mut rt, Key::Function(6), Mods::default());
    assert!(!left.join("beta.txt").exists());
    assert_eq!(
        std::fs::read(right.join("beta.txt")).expect("read moved beta"),
        b"beta"
    );
    // Active pane refreshed and Quick Look automatically moved off removed beta.txt.
    assert_eq!(
        rt.state.left.selected_entry().map(|e| e.name.as_str()),
        Some("alpha.txt")
    );
    assert_eq!(
        rt.state.preview.as_ref().map(|p| p.entry_name.as_str()),
        Some("alpha.txt")
    );
}

#[test]
fn conflict_banner_routes_cancel_keep_both_overwrite_and_preserves_cmd_shortcuts() {
    let (_root, left, right) = temp_workspace("conflict-keys");
    std::fs::write(left.join("doc.txt"), b"from-left").expect("write left doc");
    std::fs::write(right.join("doc.txt"), b"from-right").expect("write right doc");

    let mut rt = runtime_with_keys(real_dir_state(&left, &right));

    // F5 detects existing doc.txt in right pane and opens conflict banner.
    send_key(&mut rt, Key::Function(5), Mods::default());
    assert!(rt.state.pending_conflict.is_some());
    assert!(
        rt.state
            .pending_conflict
            .as_ref()
            .is_some_and(|c| c.info.allow_overwrite)
    );

    // Standard macOS Cmd+Q still passes through while conflict banner is open.
    let cmd_mods = Mods {
        cmd: true,
        ..Mods::default()
    };
    let mut consumed = true;
    rt.update(|state, tx| {
        consumed = state.on_key_capture(
            &KeyEvent {
                key: Key::Command('q'),
                mods: cmd_mods,
            },
            tx,
        );
    });
    assert!(!consumed);

    // Escape cancels without changing disk state.
    send_key(&mut rt, Key::Escape, Mods::default());
    assert!(rt.state.pending_conflict.is_none());
    assert_eq!(
        std::fs::read(right.join("doc.txt")).expect("read unchanged"),
        b"from-right"
    );

    // Trigger again and press Enter (Keep Both) -> creates "doc 2.txt".
    send_key(&mut rt, Key::Function(5), Mods::default());
    assert!(rt.state.pending_conflict.is_some());
    send_key(&mut rt, Key::Enter, Mods::default());
    assert!(rt.state.pending_conflict.is_none());
    assert_eq!(
        std::fs::read(right.join("doc 2.txt")).expect("read kept"),
        b"from-left"
    );
    assert_eq!(
        std::fs::read(right.join("doc.txt")).expect("read original"),
        b"from-right"
    );

    // Trigger again and press 'o' (Overwrite) -> replaces doc.txt.
    send_key(&mut rt, Key::Function(5), Mods::default());
    assert!(rt.state.pending_conflict.is_some());
    send_key(&mut rt, Key::Text("o".to_owned()), Mods::default());
    assert!(rt.state.pending_conflict.is_none());
    assert_eq!(
        std::fs::read(right.join("doc.txt")).expect("read overwritten"),
        b"from-left"
    );

    // Same-dir copy disallows overwrite ('o' stays on prompt) and allows 'k' (Keep Both).
    let mut rt_same = runtime_with_keys(real_dir_state(&left, &left));
    send_key(&mut rt_same, Key::Function(5), Mods::default());
    assert!(
        rt_same
            .state
            .pending_conflict
            .as_ref()
            .is_some_and(|c| !c.info.allow_overwrite)
    );
    send_key(&mut rt_same, Key::Text("o".to_owned()), Mods::default());
    assert!(rt_same.state.pending_conflict.is_some());
    send_key(&mut rt_same, Key::Text("k".to_owned()), Mods::default());
    assert!(rt_same.state.pending_conflict.is_none());
    assert!(left.join("doc 2.txt").exists());
}

#[test]
fn clipboard_cmd_c_cmd_v_and_option_cmd_v_copy_and_move_files() {
    let (_root, left, right) = temp_workspace("clipboard");
    std::fs::write(left.join("clip.txt"), b"clip-body").expect("write clip");

    let mut rt = runtime_with_keys(real_dir_state(&left, &right));
    let mem = rune::clipboard::memory();
    rt.use_clipboard(&mem);

    let cmd = Mods {
        cmd: true,
        ..Mods::default()
    };
    let cmd_alt = Mods {
        cmd: true,
        alt: true,
        ..Mods::default()
    };

    // Empty clipboard paste reports concise notice.
    send_key(&mut rt, Key::Command('v'), cmd);
    rt.frame(0.0);
    assert_eq!(
        rt.state.status_notice.as_deref(),
        Some("No files in clipboard")
    );

    // Cmd+C copies clip.txt file URL into the clipboard.
    send_key(&mut rt, Key::Command('c'), cmd);
    rt.frame(0.0);
    assert_eq!(
        mem.content().map(|c| c.files().to_vec()),
        Some(vec![left.join("clip.txt")])
    );

    // Switch to right pane and Cmd+V paste-copies clip.txt.
    send_key(&mut rt, Key::Tab, Mods::default());
    send_key(&mut rt, Key::Command('v'), cmd);
    rt.frame(0.0);
    assert!(left.join("clip.txt").exists());
    assert_eq!(
        std::fs::read(right.join("clip.txt")).expect("read pasted copy"),
        b"clip-body"
    );

    // Remove copied file in right pane, then Option+Cmd+V moves clip.txt into right pane.
    std::fs::remove_file(right.join("clip.txt")).expect("remove copy");
    send_key(&mut rt, Key::Command('v'), cmd_alt);
    rt.frame(0.0);
    assert!(!left.join("clip.txt").exists());
    assert_eq!(
        std::fs::read(right.join("clip.txt")).expect("read pasted move"),
        b"clip-body"
    );
}

#[test]
fn trash_shortcuts_ignore_parent_guard_busy_ops_and_refresh_on_completion() {
    let (_root, left, right) = temp_workspace("trash-guard");
    std::fs::write(left.join("a.txt"), b"a").expect("write a");
    std::fs::write(left.join("b.txt"), b"b").expect("write b");

    let mut rt = runtime_with_keys(real_dir_state(&left, &right));
    // Move up to ".." parent row: F8 and Cmd+Backspace must do nothing.
    send_key(&mut rt, Key::Up, Mods::default());
    assert_eq!(
        rt.state.left.selected_entry().map(|e| e.kind),
        Some(EntryKind::Parent)
    );
    send_key(&mut rt, Key::Function(8), Mods::default());
    assert!(rt.state.active_op.is_none());
    send_key(
        &mut rt,
        Key::Backspace,
        Mods {
            cmd: true,
            ..Mods::default()
        },
    );
    assert!(rt.state.active_op.is_none());

    // Select a.txt and trigger F8 -> sets active_op, overlapping F5 is guarded.
    send_key(&mut rt, Key::Down, Mods::default());
    send_key(&mut rt, Key::Function(8), Mods::default());
    assert!(rt.state.active_op.is_some());

    send_key(&mut rt, Key::Function(5), Mods::default());
    assert_eq!(
        rt.state.status_notice.as_deref(),
        Some("Another file operation is in progress")
    );

    // Simulate worker completing Trash removal of a.txt -> pane refreshes and keeps cursor near index 1 (b.txt).
    std::fs::remove_file(left.join("a.txt")).expect("simulate trashed file");
    let trashed_path = left.join("a.txt");
    rt.update(|state, tx| {
        state.finish_op_outcome(OpOutcome::Trashed { path: trashed_path }, tx);
    });
    assert!(rt.state.active_op.is_none());
    assert_eq!(
        rt.state.left.selected_entry().map(|e| e.name.as_str()),
        Some("b.txt")
    );
    assert_eq!(
        rt.state.status_notice.as_deref(),
        Some("Moved \"a.txt\" to Trash")
    );
}

#[test]
fn batch_copy_move_trash_and_clipboard_act_on_all_selected_entries() {
    let (ws, left, right) = temp_workspace("batch-ops");
    let root = ws.root();
    std::fs::write(left.join("one.txt"), b"1").expect("write one");
    std::fs::write(left.join("two.txt"), b"22").expect("write two");
    std::fs::write(left.join("three.txt"), b"333").expect("write three");

    let mut rt = runtime_with_keys(real_dir_state(&left, &right));
    let mem = rune::clipboard::memory();
    rt.use_clipboard(&mem);
    let cmd = Mods {
        cmd: true,
        ..Mods::default()
    };

    // 1. Select all 3 files and press F5 -> copies all 3 in display order & clears selection.
    send_key(&mut rt, Key::Command('a'), cmd);
    assert_eq!(rt.state.left.action_targets().len(), 3);
    send_key(&mut rt, Key::Function(5), Mods::default());
    assert!(right.join("one.txt").is_file());
    assert!(right.join("two.txt").is_file());
    assert!(right.join("three.txt").is_file());
    assert!(!rt.state.left.has_multi_selection());
    assert_eq!(rt.state.status_notice.as_deref(), Some("Copied 3 items"));

    // 2. Cmd+C with 2 selected items writes both paths to clipboard and reports count.
    assert!(rt.state.left.select_by_prefix("one.txt"));
    send_key(
        &mut rt,
        Key::Down,
        Mods {
            shift: true,
            ..Mods::default()
        },
    );
    send_key(&mut rt, Key::Command('c'), cmd);
    assert_eq!(
        rt.state.status_notice.as_deref(),
        Some("Copied 2 items to clipboard")
    );
    assert_eq!(
        mem.content().map(|c| c.files().to_vec()),
        Some(vec![left.join("one.txt"), left.join("three.txt")])
    );

    // 3. Move 2 selected files to a fresh right directory via F6.
    let move_dst = root.join("move-dst");
    std::fs::create_dir(&move_dst).expect("create move dst");
    rt.state.right.cwd = crate::location::Location::Local(move_dst.clone());
    send_key(&mut rt, Key::Function(6), Mods::default());
    assert!(!left.join("one.txt").exists());
    assert!(!left.join("three.txt").exists());
    assert!(move_dst.join("one.txt").is_file());
    assert!(move_dst.join("three.txt").is_file());
    assert!(!rt.state.left.has_multi_selection());
    assert_eq!(rt.state.status_notice.as_deref(), Some("Moved 2 items"));

    // 4. TrashedBatch outcome clears selection, refreshes once, and reports partial errors.
    rt.state.active = PaneSide::Right;
    assert!(rt.state.right.select_all());
    assert!(rt.state.right.has_multi_selection());
    std::fs::remove_file(move_dst.join("one.txt")).expect("sim trash one");
    std::fs::remove_file(move_dst.join("three.txt")).expect("sim trash three");
    rt.update(|s, tx| {
        s.finish_op_outcome(
            OpOutcome::TrashedBatch {
                trashed: vec![move_dst.join("one.txt"), move_dst.join("three.txt")],
                errors: Vec::new(),
            },
            tx,
        );
    });
    assert!(
        !rt.state.right.has_multi_selection(),
        "TrashedBatch must clear multi-selection on the originating pane"
    );
    assert_eq!(
        rt.state.right.item_count(),
        0,
        "TrashedBatch must refresh the pane listing"
    );
    assert_eq!(
        rt.state.status_notice.as_deref(),
        Some("Moved 2 items to Trash")
    );

    rt.update(|s, tx| {
        s.finish_op_outcome(
            OpOutcome::TrashedBatch {
                trashed: vec![move_dst.join("one.txt")],
                errors: vec!["Cannot trash missing.txt: not found".to_owned()],
            },
            tx,
        );
    });
    assert_eq!(
        rt.state.status_notice.as_deref(),
        Some("Moved 1 item to Trash (1 failed: Cannot trash missing.txt: not found)")
    );
}

#[test]
fn batch_conflict_resolution_supports_skip_apply_to_all_cancel_and_same_dir_guard() {
    let (root, left, right) = temp_workspace("batch-conflict");
    std::fs::write(left.join("a.txt"), b"src-a").expect("write src a");
    std::fs::write(left.join("b.txt"), b"src-b").expect("write src b");
    std::fs::write(left.join("c.txt"), b"src-c").expect("write src c");
    std::fs::write(right.join("a.txt"), b"dst-a").expect("write dst a");
    std::fs::write(right.join("b.txt"), b"dst-b").expect("write dst b");

    let mut rt = runtime_with_keys(real_dir_state(&left, &right));
    let cmd = Mods {
        cmd: true,
        ..Mods::default()
    };

    // 1. Copy all 3: a.txt conflicts -> press S (Skip) -> b.txt conflicts -> press A + K -> c.txt copies.
    send_key(&mut rt, Key::Command('a'), cmd);
    send_key(&mut rt, Key::Function(5), Mods::default());
    assert_eq!(
        rt.state.pending_conflict.as_ref().map(|p| (
            p.info.target_name.as_str(),
            p.is_batch(),
            p.remaining.len()
        )),
        Some(("a.txt", true, 2))
    );

    send_key(&mut rt, Key::Text("s".to_owned()), Mods::default());
    assert_eq!(
        std::fs::read(right.join("a.txt")).expect("read dst a"),
        b"dst-a"
    );
    assert_eq!(
        rt.state
            .pending_conflict
            .as_ref()
            .map(|p| (p.info.target_name.as_str(), p.remaining.len())),
        Some(("b.txt", 1))
    );

    // Toggle Apply to All (A) then Keep Both (K).
    send_key(&mut rt, Key::Text("a".to_owned()), Mods::default());
    assert!(
        rt.state
            .pending_conflict
            .as_ref()
            .is_some_and(|p| p.apply_to_all_checked)
    );
    send_key(&mut rt, Key::Text("k".to_owned()), Mods::default());
    assert!(rt.state.pending_conflict.is_none());
    assert_eq!(
        std::fs::read(right.join("b 2.txt")).expect("read kept b"),
        b"src-b"
    );
    assert_eq!(
        std::fs::read(right.join("c.txt")).expect("read copied c"),
        b"src-c"
    );
    assert_eq!(
        rt.state.status_notice.as_deref(),
        Some("Copied 2 items (1 skipped)")
    );

    // 2. Apply to All + Overwrite resolves both a.txt and b.txt without re-prompting.
    assert!(rt.state.left.select_by_prefix("a.txt"));
    send_key(
        &mut rt,
        Key::Down,
        Mods {
            shift: true,
            ..Mods::default()
        },
    );
    send_key(&mut rt, Key::Function(5), Mods::default());
    assert_eq!(
        rt.state
            .pending_conflict
            .as_ref()
            .map(|p| p.info.target_name.as_str()),
        Some("a.txt")
    );
    send_key(&mut rt, Key::Text("a".to_owned()), Mods::default());
    send_key(&mut rt, Key::Text("o".to_owned()), Mods::default());
    assert!(rt.state.pending_conflict.is_none());
    assert_eq!(
        std::fs::read(right.join("a.txt")).expect("read overwritten a"),
        b"src-a"
    );
    assert_eq!(
        std::fs::read(right.join("b.txt")).expect("read overwritten b"),
        b"src-b"
    );
    assert_eq!(rt.state.status_notice.as_deref(), Some("Copied 2 items"));

    // 3. Cancel mid-batch discards remaining unstarted items cleanly while keeping completed ones.
    let cancel_dst = root.join("cancel-dst");
    std::fs::create_dir(&cancel_dst).expect("create cancel dst");
    std::fs::write(cancel_dst.join("b.txt"), b"keep-existing-b").expect("write existing b");
    rt.state.right.cwd = crate::location::Location::Local(cancel_dst.clone());
    send_key(&mut rt, Key::Command('a'), cmd);
    send_key(&mut rt, Key::Function(5), Mods::default());
    // a.txt copied, b.txt hit conflict, c.txt still queued.
    assert!(cancel_dst.join("a.txt").is_file());
    assert!(!cancel_dst.join("c.txt").exists());
    assert_eq!(
        rt.state
            .pending_conflict
            .as_ref()
            .map(|p| p.info.target_name.as_str()),
        Some("b.txt")
    );
    send_key(&mut rt, Key::Escape, Mods::default());
    assert!(rt.state.pending_conflict.is_none());
    assert_eq!(
        std::fs::read(cancel_dst.join("b.txt")).expect("read untouched b"),
        b"keep-existing-b"
    );
    assert!(!cancel_dst.join("c.txt").exists());
    assert_eq!(
        rt.state.status_notice.as_deref(),
        Some("Operation cancelled (1 item copied before cancelling)")
    );

    // 4. Safety guard: Apply to All Overwrite never self-overwrites a same-directory copy.
    rt.update(|s, tx| {
        let mut progress = BatchProgress::batch(TransferKind::Copy, 2, None);
        progress.apply_all = Some(BatchConflictAction::Overwrite);
        s.active_op = Some(ActiveOp::for_transfer(
            1,
            VecDeque::new(),
            progress,
            TransferItem {
                src: Location::Local(left.join("a.txt")),
                dst_dir: Location::Local(left.clone()),
            },
            TransferControl::new(),
            LiveOpProgress {
                kind: OpProgressKind::Copy,
                entry_name: "a.txt".to_owned(),
                current_item: 1,
                total_items: 2,
                bytes_done: 0,
                bytes_total: None,
                files_done: 0,
            },
        ));
        s.finish_op_outcome(
            OpOutcome::Conflict(ConflictInfo {
                kind: TransferKind::Copy,
                src: Location::Local(left.join("a.txt")),
                dst_dir: Location::Local(left.clone()),
                target_name: "a.txt".to_owned(),
                allow_overwrite: false,
            }),
            tx,
        );
    });
    assert!(
        rt.state
            .pending_conflict
            .as_ref()
            .is_some_and(|p| !p.info.allow_overwrite && p.progress.apply_all.is_none())
    );
}

#[test]
fn undo_history_enforces_cap_records_safe_mixed_batch_moves_and_clears_redo_on_mutations() {
    let (_root, left, right) = temp_workspace("undo-recording");
    let a = left.join("a.txt");
    let b = left.join("b.txt");
    let c = left.join("c.txt");
    std::fs::write(&a, b"a").expect("write a");
    std::fs::write(&b, b"b").expect("write b");
    std::fs::write(&c, b"c").expect("write c");
    // Pre-populate b.txt in right so batch move triggers a conflict on b.
    std::fs::write(right.join("b.txt"), b"old b").expect("write old b");

    let mut rt = runtime_with_keys(real_dir_state(&left, &right));
    rt.state.left.select_all();
    rt.update(|s, tx| s.trigger_cross_pane_transfer(TransferKind::Move, tx));
    assert!(rt.state.pending_conflict.is_some());
    // Overwrite b.txt -> c.txt moves cleanly -> recorded batch should contain only a and c.
    rt.update(|s, tx| s.resolve_conflict(ConflictResolution::Overwrite, tx));
    assert!(rt.state.pending_conflict.is_none());
    assert_eq!(rt.state.undo_stack.len(), 1);
    assert_eq!(
        rt.state.undo_stack.back(),
        Some(&UndoEntry::Move(vec![
            MoveRecord {
                src: a.clone(),
                dst: right.join("a.txt"),
            },
            MoveRecord {
                src: c.clone(),
                dst: right.join("c.txt"),
            },
        ]))
    );

    // Mid-batch cancel after a safe move still records the completed move.
    let d = left.join("d.txt");
    let e = left.join("e.txt");
    std::fs::write(&d, b"d").expect("write d");
    std::fs::write(&e, b"e").expect("write e");
    std::fs::write(right.join("e.txt"), b"old e").expect("write old e");
    rt.update(|s, tx| s.refresh_pane(PaneSide::Left, None, tx));
    rt.state.left.select_all();
    rt.update(|s, tx| s.trigger_cross_pane_transfer(TransferKind::Move, tx));
    assert!(rt.state.pending_conflict.is_some());
    rt.state.cancel_conflict();
    assert_eq!(rt.state.undo_stack.len(), 2);
    assert_eq!(
        rt.state.undo_stack.back(),
        Some(&UndoEntry::Move(vec![MoveRecord {
            src: d.clone(),
            dst: right.join("d.txt"),
        }]))
    );

    // Copy and Trash clear redo_stack without adding to undo_stack.
    rt.state.redo_stack.push(UndoEntry::CreateFolder {
        path: left.join("ghost"),
    });
    rt.update(|s, tx| {
        s.finish_op_outcome(
            OpOutcome::Transferred {
                kind: TransferKind::Copy,
                src: Location::Local(e.clone()),
                dst: Location::Local(right.join("e 2.txt")),
                overwritten: false,
            },
            tx,
        )
    });
    assert!(rt.state.redo_stack.is_empty());
    assert_eq!(rt.state.undo_stack.len(), 2);

    rt.state.redo_stack.push(UndoEntry::CreateFolder {
        path: left.join("ghost2"),
    });
    // Empty TrashedBatch does not clear redo_stack; non-empty TrashedBatch does.
    rt.update(|s, tx| {
        s.finish_op_outcome(
            OpOutcome::TrashedBatch {
                trashed: Vec::new(),
                errors: vec!["not found".to_owned()],
            },
            tx,
        )
    });
    assert_eq!(rt.state.redo_stack.len(), 1);
    rt.update(|s, tx| {
        s.finish_op_outcome(
            OpOutcome::TrashedBatch {
                trashed: vec![e.clone()],
                errors: Vec::new(),
            },
            tx,
        )
    });
    assert!(rt.state.redo_stack.is_empty());

    // Stack cap evicts oldest entry beyond MAX_UNDO_HISTORY.
    rt.state.undo_stack.clear();
    for i in 0..(MAX_UNDO_HISTORY + 5) {
        rt.state.push_undo_entry(UndoEntry::CreateFolder {
            path: left.join(format!("dir-{i}")),
        });
    }
    assert_eq!(rt.state.undo_stack.len(), MAX_UNDO_HISTORY);
    assert_eq!(
        rt.state.undo_stack.front(),
        Some(&UndoEntry::CreateFolder {
            path: left.join("dir-5"),
        })
    );
    assert_eq!(
        rt.state.undo_stack.back(),
        Some(&UndoEntry::CreateFolder {
            path: left.join(format!("dir-{}", MAX_UNDO_HISTORY + 4)),
        })
    );
}

#[test]
fn trigger_undo_and_redo_handle_move_keep_both_batch_rename_and_new_folder() {
    let (_root, left, right) = temp_workspace("undo-redo-roundtrip");
    let report = left.join("report.txt");
    let existing = right.join("report.txt");
    std::fs::write(&report, b"new report").expect("write report");
    std::fs::write(&existing, b"existing report").expect("write existing");

    let mut rt = runtime_with_keys(real_dir_state(&left, &right));

    // Empty stacks report concise notices without mutating anything.
    rt.update(|s, tx| s.trigger_undo(tx));
    assert_eq!(rt.state.status_notice.as_deref(), Some("Nothing to undo"));
    rt.update(|s, tx| s.trigger_redo(tx));
    assert_eq!(rt.state.status_notice.as_deref(), Some("Nothing to redo"));

    // 1. Keep Both move -> Undo restores original name, Redo restores Keep Both destination.
    rt.state.left.selected = entry_index(&rt.state.left, "report.txt");
    rt.update(|s, tx| s.trigger_cross_pane_transfer(TransferKind::Move, tx));
    assert!(rt.state.pending_conflict.is_some());
    rt.update(|s, tx| s.resolve_conflict(ConflictResolution::KeepBoth, tx));
    let kept_dst = right.join("report 2.txt");
    assert!(kept_dst.exists() && !report.exists());

    rt.update(|s, tx| s.trigger_undo(tx));
    assert!(report.exists() && !kept_dst.exists());
    assert_eq!(
        rt.state.left.selected_entry().map(|e| e.name.as_str()),
        Some("report.txt")
    );
    assert_eq!(
        rt.state.status_notice.as_deref(),
        Some("Undid move of \"report.txt\"")
    );

    rt.update(|s, tx| s.trigger_redo(tx));
    assert!(!report.exists() && kept_dst.exists());
    assert_eq!(
        rt.state.right.selected_entry().map(|e| e.name.as_str()),
        Some("report 2.txt")
    );
    assert_eq!(
        rt.state.status_notice.as_deref(),
        Some("Redid move of \"report 2.txt\"")
    );

    // 2. Batch move -> Undo & Redo as a single step.
    let one = left.join("one.txt");
    let two = left.join("two.txt");
    std::fs::write(&one, b"1").expect("write one");
    std::fs::write(&two, b"2").expect("write two");
    rt.update(|s, tx| s.refresh_pane(PaneSide::Left, None, tx));
    rt.state.left.select_all();
    rt.update(|s, tx| s.trigger_cross_pane_transfer(TransferKind::Move, tx));
    assert!(right.join("one.txt").exists() && right.join("two.txt").exists());

    rt.update(|s, tx| s.trigger_undo(tx));
    assert!(one.exists() && two.exists());
    assert!(!right.join("one.txt").exists() && !right.join("two.txt").exists());
    assert_eq!(
        rt.state.status_notice.as_deref(),
        Some("Undid move of 2 items")
    );

    rt.update(|s, tx| s.trigger_redo(tx));
    assert!(right.join("one.txt").exists() && right.join("two.txt").exists());
    assert_eq!(
        rt.state.status_notice.as_deref(),
        Some("Redid move of 2 items")
    );

    // 3. Inline rename (including APFS case-only rename) -> Undo & Redo.
    let note = left.join("notes.md");
    std::fs::write(&note, b"hello").expect("write notes");
    rt.update(|s, tx| s.refresh_pane(PaneSide::Left, Some("notes.md".to_owned()), tx));
    rt.update(|s, tx| {
        let outcome = ops::execute_rename(&note, "NOTES.md");
        s.finish_op_outcome(outcome, tx);
    });
    rt.update(|s, tx| s.trigger_undo(tx));
    assert_eq!(
        rt.state.status_notice.as_deref(),
        Some("Undid rename to \"notes.md\"")
    );
    rt.update(|s, tx| s.trigger_redo(tx));
    assert_eq!(
        rt.state.status_notice.as_deref(),
        Some("Redid rename to \"NOTES.md\"")
    );

    // 4. New folder -> Undo removes empty dir, Redo recreates and selects it.
    rt.update(|s, tx| {
        let outcome = ops::execute_create_folder(&left, "scratch");
        s.finish_op_outcome(outcome, tx);
    });
    let scratch = left.join("scratch");
    assert!(scratch.is_dir());

    rt.update(|s, tx| s.trigger_undo(tx));
    assert!(!scratch.exists());
    assert_eq!(
        rt.state.status_notice.as_deref(),
        Some("Undid new folder \"scratch\"")
    );

    rt.update(|s, tx| s.trigger_redo(tx));
    assert!(scratch.is_dir());
    assert_eq!(
        rt.state.left.selected_entry().map(|e| e.name.as_str()),
        Some("scratch")
    );
    assert_eq!(
        rt.state.status_notice.as_deref(),
        Some("Redid new folder \"scratch\"")
    );
}

#[test]
fn trigger_undo_retention_policy_handles_collision_retry_stale_drop_partial_batch_and_guards() {
    let (_root, left, right) = temp_workspace("undo-retention");
    let mut rt = runtime_with_keys(real_dir_state(&left, &right));

    // Push an earlier valid entry (folder1), then a newer entry (folder2) that gets externally deleted.
    let folder1 = left.join("folder1");
    let folder2 = left.join("folder2");
    rt.update(|s, tx| {
        let o1 = ops::execute_create_folder(&left, "folder1");
        s.finish_op_outcome(o1, tx);
        let o2 = ops::execute_create_folder(&left, "folder2");
        s.finish_op_outcome(o2, tx);
    });
    assert_eq!(rt.state.undo_stack.len(), 2);

    // Externally remove folder2 -> Undo drops stale folder2 (Unrecoverable), leaving folder1 reachable.
    std::fs::remove_dir(&folder2).expect("externally remove folder2");
    rt.update(|s, tx| s.trigger_undo(tx));
    assert_eq!(rt.state.undo_stack.len(), 1);
    assert!(rt.state.redo_stack.is_empty());

    // Put a file inside folder1 -> Undo refuses as Retryable and retains folder1 on undo_stack.
    let child = folder1.join("inside.txt");
    std::fs::write(&child, b"keep").expect("write child");
    rt.update(|s, tx| s.trigger_undo(tx));
    assert!(folder1.is_dir() && child.exists());
    assert_eq!(rt.state.undo_stack.len(), 1);
    assert!(
        rt.state
            .status_notice
            .as_deref()
            .is_some_and(|n| n.contains("not empty"))
    );

    // Remove child and retry Undo -> succeeds cleanly now!
    std::fs::remove_file(&child).expect("remove child");
    rt.update(|s, tx| s.trigger_undo(tx));
    assert!(!folder1.exists());
    assert!(rt.state.undo_stack.is_empty());
    assert_eq!(rt.state.redo_stack.len(), 1);

    // Collision on Redo retains entry; clearing collision lets retry succeed.
    std::fs::write(&folder1, b"blocker").expect("create blocker");
    rt.update(|s, tx| s.trigger_redo(tx));
    assert_eq!(rt.state.redo_stack.len(), 1);
    assert!(
        rt.state
            .status_notice
            .as_deref()
            .is_some_and(|n| n.contains("already exists"))
    );
    std::fs::remove_file(&folder1).expect("clear blocker");
    rt.update(|s, tx| s.trigger_redo(tx));
    assert!(folder1.is_dir());
    assert!(rt.state.redo_stack.is_empty());

    // Partial batch move Undo pushes only the actually moved subset onto redo_stack.
    let p1_src = left.join("p1.txt");
    let p2_src = left.join("p2.txt");
    let p1_dst = right.join("p1.txt");
    let p2_dst = right.join("p2.txt");
    std::fs::write(&p1_dst, b"1").expect("write p1_dst");
    std::fs::write(&p2_dst, b"2").expect("write p2_dst");
    std::fs::write(&p1_src, b"collision").expect("write p1 collision");
    rt.state.undo_stack.push_back(UndoEntry::Move(vec![
        MoveRecord {
            src: p1_src.clone(),
            dst: p1_dst.clone(),
        },
        MoveRecord {
            src: p2_src.clone(),
            dst: p2_dst.clone(),
        },
    ]));
    rt.update(|s, tx| s.trigger_undo(tx));
    assert!(p2_src.exists() && !p2_dst.exists());
    assert!(p1_dst.exists());
    assert_eq!(
        rt.state.redo_stack.last(),
        Some(&UndoEntry::Move(vec![MoveRecord {
            src: p2_src,
            dst: p2_dst,
        }]))
    );
    assert!(
        rt.state
            .status_notice
            .as_deref()
            .is_some_and(|n| n.contains("1 item") && n.contains("1 failed"))
    );

    // Busy guard and active conflict guard prevent overlapping Undo/Redo.
    rt.state.active_op = Some(ActiveOp::single());
    let before_undo = rt.state.undo_stack.len();
    rt.update(|s, tx| s.trigger_undo(tx));
    assert_eq!(rt.state.undo_stack.len(), before_undo);
    assert_eq!(
        rt.state.status_notice.as_deref(),
        Some("Another file operation is in progress")
    );
    rt.state.active_op = None;

    rt.state.pending_conflict = Some(ConflictPrompt::single(ConflictInfo {
        kind: TransferKind::Copy,
        src: Location::Local(left.join("x")),
        dst_dir: Location::Local(right.clone()),
        target_name: "x".to_owned(),
        allow_overwrite: true,
    }));
    let before_redo = rt.state.redo_stack.len();
    rt.update(|s, tx| s.trigger_redo(tx));
    assert_eq!(rt.state.redo_stack.len(), before_redo);
}

#[test]
fn cmd_z_and_shift_cmd_z_invoke_undo_redo_and_yield_to_focused_text_inputs() {
    let (_root, left, right) = temp_workspace("undo-shortcuts");
    let file = left.join("alpha.txt");
    std::fs::write(&file, b"hello").expect("write alpha");

    let mut rt = runtime_with_view(real_dir_state(&left, &right));
    rt.state.left.selected = entry_index(&rt.state.left, "alpha.txt");

    // Move via F6 -> Undo via Cmd+Z -> Redo via Shift+Cmd+Z.
    send_key(&mut rt, Key::Function(6), Mods::default());
    assert!(!file.exists() && right.join("alpha.txt").exists());
    assert_eq!(rt.state.undo_stack.len(), 1);

    send_key(&mut rt, Key::Command('z'), Mods::CMD);
    assert!(file.exists() && !right.join("alpha.txt").exists());
    assert_eq!(rt.state.undo_stack.len(), 0);
    assert_eq!(rt.state.redo_stack.len(), 1);

    send_key(&mut rt, Key::Command('z'), Mods::CMD | Mods::SHIFT);
    assert!(!file.exists() && right.join("alpha.txt").exists());
    assert_eq!(rt.state.undo_stack.len(), 1);
    assert_eq!(rt.state.redo_stack.len(), 0);

    // Open inline rename on the moved file (in right pane) -> focused text input must receive
    // Cmd+Z / Shift+Cmd+Z instead of triggering file-operation Undo/Redo.
    send_key(&mut rt, Key::Tab, Mods::default());
    rt.state.right.selected = entry_index(&rt.state.right, "alpha.txt");
    send_key(&mut rt, Key::Function(2), Mods::default());
    assert!(rt.state.rename.is_some());
    send_key(&mut rt, Key::Command('z'), Mods::CMD);
    send_key(&mut rt, Key::Command('z'), Mods::CMD | Mods::SHIFT);
    assert!(!file.exists() && right.join("alpha.txt").exists());
    assert_eq!(rt.state.undo_stack.len(), 1);
    send_key(&mut rt, Key::Escape, Mods::default());
    assert!(rt.state.rename.is_none());

    // Open path jump (Cmd+L) -> focused text input isolates Cmd+Z.
    send_key(&mut rt, Key::Command('l'), Mods::CMD);
    assert!(rt.state.path_jump.is_some());
    send_key(&mut rt, Key::Command('z'), Mods::CMD);
    assert!(!file.exists() && right.join("alpha.txt").exists());
    assert_eq!(rt.state.undo_stack.len(), 1);
    send_key(&mut rt, Key::Escape, Mods::default());
    assert!(rt.state.path_jump.is_none());

    // Open quick filter (Cmd+F) -> focused text input isolates Cmd+Z.
    send_key(&mut rt, Key::Command('f'), Mods::CMD);
    assert!(rt.state.right.filter_open);
    send_key(&mut rt, Key::Command('z'), Mods::CMD);
    assert!(!file.exists() && right.join("alpha.txt").exists());
    assert_eq!(rt.state.undo_stack.len(), 1);
    send_key(&mut rt, Key::Escape, Mods::default());

    // Closing filter restores normal capture so Cmd+Z undoes the move again.
    send_key(&mut rt, Key::Command('z'), Mods::CMD);
    assert!(file.exists() && !right.join("alpha.txt").exists());
    assert_eq!(rt.state.redo_stack.len(), 1);
}

#[test]
fn standard_undo_state_tracks_history_titles_and_disables_when_empty_busy_or_modal() {
    let (_guard, left, right) = temp_workspace("undo_menu_state");
    let file = left.join("notes.md");
    std::fs::write(&file, b"hello").expect("write notes.md");

    let mut rt = runtime_with_keys(real_dir_state(&left, &right));

    // Initially both Undo and Redo are disabled with default titles.
    assert_eq!(
        rt.state.standard_undo_state(),
        StandardUndoState::disabled()
    );

    // After moving notes.md, Undo shows Finder-style title and Redo stays disabled.
    send_key(&mut rt, Key::Function(6), Mods::default());
    assert_eq!(
        rt.state.standard_undo_state(),
        StandardUndoState::new(
            StandardUndoItem::enabled_with_title("Undo Move \"notes.md\""),
            StandardUndoItem::disabled(),
        )
    );

    // While busy or displaying modals, both Undo and Redo are disabled.
    rt.state.active_op = Some(ActiveOp::single());
    assert_eq!(
        rt.state.standard_undo_state(),
        StandardUndoState::disabled()
    );
    rt.state.active_op = None;

    rt.state.open_bookmarks_popover_with_items(Vec::new());
    assert_eq!(
        rt.state.standard_undo_state(),
        StandardUndoState::disabled()
    );
    rt.state.close_bookmarks_popover();

    rt.state.open_terminal_picker_with_items(Vec::new());
    assert_eq!(
        rt.state.standard_undo_state(),
        StandardUndoState::disabled()
    );
    rt.state.close_terminal_picker();

    rt.state.pending_conflict = Some(ConflictPrompt::single(ConflictInfo {
        kind: TransferKind::Move,
        src: Location::Local(right.join("notes.md")),
        dst_dir: Location::Local(left.clone()),
        target_name: "notes.md".to_owned(),
        allow_overwrite: true,
    }));
    assert_eq!(
        rt.state.standard_undo_state(),
        StandardUndoState::disabled()
    );
    rt.state.pending_conflict = None;

    // After Undo, Undo is disabled and Redo shows Finder-style title.
    send_key(&mut rt, Key::Command('z'), Mods::CMD);
    assert_eq!(
        rt.state.standard_undo_state(),
        StandardUndoState::new(
            StandardUndoItem::disabled(),
            StandardUndoItem::enabled_with_title("Redo Move \"notes.md\""),
        )
    );

    // After Redo, Undo is enabled again and Redo is disabled.
    send_key(&mut rt, Key::Command('z'), Mods::CMD | Mods::SHIFT);
    assert_eq!(
        rt.state.standard_undo_state(),
        StandardUndoState::new(
            StandardUndoItem::enabled_with_title("Undo Move \"notes.md\""),
            StandardUndoItem::disabled(),
        )
    );
}

#[test]
fn active_op_delayed_reveal_stale_op_id_and_live_progress_updates() {
    let (_root, left, right) = temp_workspace("op-progress-state");
    let mut state = real_dir_state(&left, &right);

    let control = TransferControl::new();
    let batch = BatchProgress::single(TransferKind::Copy);
    let live = LiveOpProgress {
        kind: OpProgressKind::Copy,
        entry_name: "archive.iso".to_owned(),
        current_item: 1,
        total_items: 1,
        bytes_done: 0,
        bytes_total: None,
        files_done: 0,
    };
    state.active_op = Some(ActiveOp::for_transfer(
        7,
        VecDeque::new(),
        batch,
        TransferItem {
            src: Location::Local(left.join("archive.iso")),
            dst_dir: Location::Local(right.clone()),
        },
        control,
        live,
    ));

    // Before 200ms delay: poll_op_progress returns false and progress bar stays hidden.
    let started_at = state.active_op.as_ref().expect("active op").started_at;
    assert!(
        !state.poll_op_progress_at(started_at + PROGRESS_SHOW_DELAY - Duration::from_millis(1))
    );
    assert!(
        state
            .active_op
            .as_ref()
            .is_some_and(|op| !op.shows_progress_bar())
    );

    // Once delay elapses: poll_op_progress reveals once and returns false on repeat polls.
    let after_delay = started_at + PROGRESS_SHOW_DELAY + Duration::from_millis(10);
    assert!(state.poll_op_progress_at(after_delay));
    assert!(
        state
            .active_op
            .as_ref()
            .is_some_and(ActiveOp::shows_progress_bar)
    );
    assert!(!state.poll_op_progress_at(after_delay));

    // Stale op_id updates are ignored with zero redraw.
    assert!(!state.apply_op_progress(
        99,
        &TransferProgress {
            bytes_done: 123,
            bytes_total: Some(1_000),
            files_done: 0,
            current_entry_name: None,
        },
    ));

    // Matching op_id updates live progress deterministically.
    assert!(state.apply_op_progress(
        7,
        &TransferProgress {
            bytes_done: 912_000_000,
            bytes_total: Some(2_000_000_000),
            files_done: 0,
            current_entry_name: Some("archive.iso".to_owned()),
        },
    ));
    let live = state
        .active_op
        .as_ref()
        .and_then(|op| op.live_progress.as_ref())
        .expect("live progress");
    assert_eq!(live.item_percent(), Some(46));
    assert_eq!(
        live.format_summary(),
        "Copying \"archive.iso\" — 46% (912.0 MB / 2.0 GB)"
    );

    // Once cancelling, further progress snapshots are ignored so "Cancelling…" stays intact.
    assert!(state.cancel_active_op());
    assert!(!state.apply_op_progress(
        7,
        &TransferProgress {
            bytes_done: 1_500_000_000,
            bytes_total: Some(2_000_000_000),
            files_done: 0,
            current_entry_name: None,
        },
    ));
    assert_eq!(state.status_notice.as_deref(), Some("Cancelling…"));

    // After op settles, stale progress updates return false.
    state.active_op = None;
    assert!(!state.apply_op_progress(7, &TransferProgress::default()));
}

#[test]
fn cancel_active_op_and_cancelled_outcome_discard_remaining_refresh_panes_and_preserve_undo() {
    let (_root, left, right) = temp_workspace("op-cancel-batch");
    std::fs::write(left.join("b.txt"), b"b").expect("write b");
    std::fs::write(left.join("c.txt"), b"c").expect("write c");
    // Simulate a.txt already moved to right pane during item 1 of a 3-item batch.
    std::fs::write(right.join("a.txt"), b"a").expect("write moved a");

    let mut rt = runtime_with_keys(real_dir_state(&left, &right));

    // Non-cancellable ActiveOp::single() returns false from cancel_active_op.
    rt.state.active_op = Some(ActiveOp::single());
    assert!(!rt.state.cancel_active_op());
    rt.state.active_op = None;

    let control = TransferControl::new();
    let mut batch = BatchProgress::batch(TransferKind::Move, 3, Some(PaneSide::Left));
    batch.completed = 1;
    batch.recorded_moves.push(MoveRecord {
        src: left.join("a.txt"),
        dst: right.join("a.txt"),
    });
    let mut remaining = VecDeque::new();
    remaining.push_back(QueuedTransfer {
        kind: TransferKind::Move,
        item: TransferItem {
            src: Location::Local(left.join("c.txt")),
            dst_dir: Location::Local(right.clone()),
        },
    });
    rt.state.active_op = Some(ActiveOp::for_transfer(
        11,
        remaining,
        batch,
        TransferItem {
            src: Location::Local(left.join("b.txt")),
            dst_dir: Location::Local(right.clone()),
        },
        control.clone(),
        LiveOpProgress {
            kind: OpProgressKind::Move,
            entry_name: "b.txt".to_owned(),
            current_item: 2,
            total_items: 3,
            bytes_done: 0,
            bytes_total: Some(1),
            files_done: 0,
        },
    ));

    // Cancel twice -> idempotent, sets atomic token and "Cancelling…".
    assert!(rt.state.cancel_active_op());
    assert!(control.is_cancelled());
    assert!(rt.state.cancel_active_op());
    assert_eq!(rt.state.status_notice.as_deref(), Some("Cancelling…"));

    // Worker finishes cleanup with OpOutcome::Cancelled -> remaining c.txt discarded, undo preserved.
    rt.update(|s, tx| s.finish_op_outcome(OpOutcome::Cancelled, tx));
    assert!(rt.state.active_op.is_none());
    assert!(left.join("c.txt").exists() && !right.join("c.txt").exists());
    assert_eq!(
        rt.state.undo_stack.back(),
        Some(&UndoEntry::Move(vec![MoveRecord {
            src: left.join("a.txt"),
            dst: right.join("a.txt"),
        }]))
    );
    assert_eq!(
        rt.state.status_notice.as_deref(),
        Some("Operation cancelled (1 item moved before cancelling)")
    );

    // Race case: user clicks Cancel right as item 1 completes with OpOutcome::Transferred.
    // Remaining queued item 2 must NOT start.
    rt.state.undo_stack.clear();
    let race_control = TransferControl::new();
    let race_batch = BatchProgress::batch(TransferKind::Move, 2, Some(PaneSide::Left));
    let mut race_remaining = VecDeque::new();
    race_remaining.push_back(QueuedTransfer {
        kind: TransferKind::Move,
        item: TransferItem {
            src: Location::Local(left.join("c.txt")),
            dst_dir: Location::Local(right.clone()),
        },
    });
    rt.state.active_op = Some(ActiveOp::for_transfer(
        12,
        race_remaining,
        race_batch,
        TransferItem {
            src: Location::Local(left.join("b.txt")),
            dst_dir: Location::Local(right.clone()),
        },
        race_control,
        LiveOpProgress {
            kind: OpProgressKind::Move,
            entry_name: "b.txt".to_owned(),
            current_item: 1,
            total_items: 2,
            bytes_done: 1,
            bytes_total: Some(1),
            files_done: 1,
        },
    ));
    assert!(rt.state.cancel_active_op());
    std::fs::rename(left.join("b.txt"), right.join("b.txt")).expect("simulate finished move");
    rt.update(|s, tx| {
        s.finish_op_outcome(
            OpOutcome::Transferred {
                kind: TransferKind::Move,
                src: Location::Local(left.join("b.txt")),
                dst: Location::Local(right.join("b.txt")),
                overwritten: false,
            },
            tx,
        );
    });
    assert!(rt.state.active_op.is_none());
    assert!(left.join("c.txt").exists() && !right.join("c.txt").exists());
    assert_eq!(
        rt.state.undo_stack.back(),
        Some(&UndoEntry::Move(vec![MoveRecord {
            src: left.join("b.txt"),
            dst: right.join("b.txt"),
        }]))
    );
    assert_eq!(
        rt.state.status_notice.as_deref(),
        Some("Operation cancelled (1 item moved before cancelling)")
    );
}

#[test]
fn archive_live_progress_and_app_state_compress_extract_flows() {
    let (_root, left, right) = temp_workspace("app-archive-ops");
    std::fs::write(left.join("notes.md"), b"hello archive").expect("write notes");
    std::fs::write(left.join("data.txt"), b"data body").expect("write data");
    std::fs::create_dir(left.join("folder")).expect("create folder");
    std::fs::write(left.join("folder/inner.txt"), b"inner").expect("write inner");

    // 1. LiveOpProgress summary & fraction formatting for Compress / Extract.
    let single_compress = LiveOpProgress {
        kind: OpProgressKind::Compress,
        entry_name: "notes.md".to_owned(),
        current_item: 1,
        total_items: 1,
        bytes_done: 0,
        bytes_total: None,
        files_done: 0,
    };
    assert_eq!(single_compress.fraction(), None);
    assert_eq!(
        single_compress.format_summary(),
        "Compressing \"notes.md\"…"
    );

    let multi_compress = LiveOpProgress {
        kind: OpProgressKind::Compress,
        entry_name: "notes.md".to_owned(),
        current_item: 1,
        total_items: 3,
        bytes_done: 0,
        bytes_total: None,
        files_done: 0,
    };
    assert_eq!(multi_compress.fraction(), None);
    assert_eq!(multi_compress.format_summary(), "Compressing 3 items…");

    let extract_live = LiveOpProgress {
        kind: OpProgressKind::Extract,
        entry_name: "notes.zip".to_owned(),
        current_item: 1,
        total_items: 1,
        bytes_done: 0,
        bytes_total: None,
        files_done: 0,
    };
    assert_eq!(extract_live.fraction(), None);
    assert_eq!(extract_live.format_summary(), "Extracting \"notes.zip\"…");

    // 2. ActiveOp::for_archive delayed reveal & cancellation behavior.
    let mut rt = runtime_with_keys(real_dir_state(&left, &right));
    let archive_ctrl = TransferControl::new();
    rt.state.active_op = Some(ActiveOp::for_archive(
        42,
        archive_ctrl.clone(),
        extract_live,
        false,
    ));
    let archive_started = rt.state.active_op.as_ref().expect("active op").started_at;
    assert!(
        !rt.state
            .poll_op_progress_at(archive_started + PROGRESS_SHOW_DELAY - Duration::from_millis(1))
    );
    assert!(
        rt.state
            .active_op
            .as_ref()
            .is_some_and(|op| !op.shows_progress_bar())
    );
    assert!(
        rt.state
            .poll_op_progress_at(archive_started + PROGRESS_SHOW_DELAY + Duration::from_millis(10))
    );
    assert!(
        rt.state
            .active_op
            .as_ref()
            .is_some_and(ActiveOp::shows_progress_bar)
    );
    assert!(rt.state.cancel_active_op());
    assert!(archive_ctrl.is_cancelled());
    rt.update(|s, tx| s.finish_op_outcome(OpOutcome::Cancelled, tx));
    assert!(rt.state.active_op.is_none());
    assert_eq!(
        rt.state.status_notice.as_deref(),
        Some("Operation cancelled")
    );

    // 3. Parent row refuses Compress and Extract safely.
    assert!(rt.state.left.select_index(0));
    assert_eq!(
        rt.state.left.selected_entry().map(|e| e.kind),
        Some(EntryKind::Parent)
    );
    rt.update(|s, tx| s.trigger_compress_selected(tx));
    assert_eq!(
        rt.state.status_notice.as_deref(),
        Some("Cannot compress parent directory (..)")
    );
    rt.update(|s, tx| s.trigger_extract_selected(tx));
    assert_eq!(
        rt.state.status_notice.as_deref(),
        Some("Cannot extract parent directory (..)")
    );

    // 4. Single-file compress creates notes.zip, selects it, clears redo_stack, leaves undo empty.
    let notes_idx = rt
        .state
        .left
        .entries
        .iter()
        .position(|e| e.name == "notes.md")
        .expect("notes.md index");
    rt.state.left.select_index(notes_idx);
    rt.state.redo_stack.push(UndoEntry::CreateFolder {
        path: left.join("stale"),
    });
    rt.update(|s, tx| s.trigger_compress_selected(tx));
    assert!(left.join("notes.zip").is_file());
    assert!(rt.state.redo_stack.is_empty());
    assert!(rt.state.undo_stack.is_empty());
    assert_eq!(
        rt.state.left.selected_entry().map(|e| e.name.as_str()),
        Some("notes.zip")
    );
    assert_eq!(
        rt.state.status_notice.as_deref(),
        Some("Compressed \"notes.md\" to \"notes.zip\"")
    );

    // 5. Extracting notes.zip extracts non-destructively (notes 2.md) and selects output.
    rt.state.redo_stack.push(UndoEntry::CreateFolder {
        path: left.join("stale2"),
    });
    rt.update(|s, tx| s.trigger_extract_selected(tx));
    assert!(left.join("notes 2.md").is_file());
    assert!(rt.state.redo_stack.is_empty());
    assert!(rt.state.undo_stack.is_empty());
    assert_eq!(
        rt.state.left.selected_entry().map(|e| e.name.as_str()),
        Some("notes 2.md")
    );
    assert_eq!(
        rt.state.status_notice.as_deref(),
        Some("Extracted \"notes.zip\" to \"notes 2.md\"")
    );

    // 6. Extracting a non-.zip entry reports concise notice without mutating disk.
    rt.update(|s, tx| s.trigger_extract_selected(tx));
    assert_eq!(
        rt.state.status_notice.as_deref(),
        Some("\"notes 2.md\" is not a .zip archive")
    );

    // 7. Multi-selection compress creates Archive.zip and clears multi-selection.
    let data_idx = rt
        .state
        .left
        .entries
        .iter()
        .position(|e| e.name == "data.txt")
        .expect("data.txt index");
    let folder_idx = rt
        .state
        .left
        .entries
        .iter()
        .position(|e| e.name == "folder")
        .expect("folder index");
    rt.state.left.select_index(folder_idx);
    rt.state.left.toggle_selection_at(data_idx);
    assert_eq!(rt.state.left.action_target_count(), 2);

    // Multi-selection refuses Extract with concise notice.
    rt.update(|s, tx| s.trigger_extract_selected(tx));
    assert_eq!(
        rt.state.status_notice.as_deref(),
        Some("Select a single .zip archive to extract")
    );

    rt.update(|s, tx| s.trigger_compress_selected(tx));
    assert!(left.join("Archive.zip").is_file());
    assert_eq!(rt.state.left.action_target_count(), 1);
    assert_eq!(
        rt.state.left.selected_entry().map(|e| e.name.as_str()),
        Some("Archive.zip")
    );
    assert_eq!(
        rt.state.status_notice.as_deref(),
        Some("Compressed 2 items to \"Archive.zip\"")
    );
}

#[test]
fn window_close_clears_conflict_watch_defers_during_op_and_swap_flips_drag_source() {
    let dir = crate::test_support::TestDir::new("ops-lifecycle-and-swap");
    let left = dir.join("left");
    let right = dir.join("right");
    std::fs::create_dir_all(&left).expect("mkdir left");
    std::fs::create_dir_all(&right).expect("mkdir right");
    std::fs::write(left.join("dup.txt"), b"left-copy").expect("write left dup.txt");
    std::fs::write(right.join("dup.txt"), b"right-copy").expect("write right dup.txt");

    let mut rt = runtime_with_keys(real_dir_state(&left, &right));

    // 1. Trigger a cross-pane copy conflict, then verify handle_window_close clears it
    // along with any deferred watch refresh flags.
    let dup_idx = entry_index(&rt.state.left, "dup.txt");
    rt.state.left.select_index(dup_idx);
    rt.update(|s, tx| s.trigger_cross_pane_transfer(TransferKind::Copy, tx));
    assert!(
        rt.state.pending_conflict.is_some(),
        "copying over an existing sibling must open conflict dialog"
    );
    rt.state.deferred_watch_refresh = [true, true];
    rt.state.handle_window_close();
    assert!(rt.state.pending_conflict.is_none());
    assert_eq!(rt.state.deferred_watch_refresh, [false, false]);

    // 2. While an active operation is in flight, filesystem watch events defer refresh
    // instead of refreshing immediately.
    rt.state.window_closed = false;
    rt.state.active_op = Some(ActiveOp::single());
    rt.update(|s, tx| {
        let _ = s.handle_fs_watch_event(true, false, tx);
    });
    assert_eq!(rt.state.deferred_watch_refresh, [true, false]);
    rt.state.active_op = None;

    // 3. Swapping panes flips active_drag.payload.source_side so drop targets stay consistent.
    let payload = rt
        .state
        .build_row_drag_payload(PaneSide::Left, dup_idx)
        .expect("drag payload");
    rt.update(|s, tx| {
        s.begin_file_drag(PaneSide::Left, dup_idx, &payload, tx);
        s.swap_panes(tx);
    });
    assert_eq!(
        rt.state.active_drag.as_ref().map(|d| d.payload.source_side),
        Some(PaneSide::Right)
    );
}
