use std::path::{Path, PathBuf};
use std::time::Instant;

use rune::{
    DragOperation, DragOperations, DragOutcome, FileDragId, Mods, PayloadDragOutcome,
    PayloadHoverPhase,
};

use crate::ops::{ConflictResolution, TransferKind};
use crate::pane::{PaneLoadState, PaneSide};

use super::super::*;
use super::{entry_index, real_dir_state, runtime_with_keys, temp_workspace};

#[test]
fn drag_transfer_kind_and_destination_validation_follow_finder_rules() {
    let none = Mods::default();
    let alt = Mods {
        alt: true,
        ..Mods::default()
    };
    let cmd = Mods {
        cmd: true,
        ..Mods::default()
    };
    let alt_cmd = Mods {
        alt: true,
        cmd: true,
        ..Mods::default()
    };

    // Finder volume defaults: same volume -> Move, cross volume -> Copy, unknown -> Move.
    assert_eq!(
        resolve_drag_transfer_kind(Some(1), Some(1), none),
        TransferKind::Move
    );
    assert_eq!(
        resolve_drag_transfer_kind(Some(1), Some(2), none),
        TransferKind::Copy
    );
    assert_eq!(
        resolve_drag_transfer_kind(None, Some(2), none),
        TransferKind::Move
    );
    assert_eq!(
        resolve_drag_transfer_kind(Some(1), None, none),
        TransferKind::Move
    );

    // Option forces Copy everywhere, including when combined with Command for safety.
    assert_eq!(
        resolve_drag_transfer_kind(Some(1), Some(1), alt),
        TransferKind::Copy
    );
    assert_eq!(
        resolve_drag_transfer_kind(Some(1), Some(2), alt),
        TransferKind::Copy
    );
    assert_eq!(
        resolve_drag_transfer_kind(Some(1), Some(1), alt_cmd),
        TransferKind::Copy
    );
    assert_eq!(
        resolve_drag_transfer_kind(Some(1), Some(2), alt_cmd),
        TransferKind::Copy
    );

    // Command alone forces Move even across volumes.
    assert_eq!(
        resolve_drag_transfer_kind(Some(1), Some(2), cmd),
        TransferKind::Move
    );
    assert_eq!(
        resolve_drag_transfer_kind(Some(1), Some(1), cmd),
        TransferKind::Move
    );

    // Destination validation guards.
    assert!(!is_valid_drop_destination(&[], Path::new("/dst")));
    assert!(is_valid_drop_destination(
        &[PathBuf::from("/left/a.txt")],
        Path::new("/right")
    ));
    assert!(is_valid_drop_destination(
        &[PathBuf::from("/left/a.txt")],
        Path::new("/left/sub")
    ));
    assert!(is_valid_drop_destination(
        &[PathBuf::from("/left/sub/a.txt")],
        Path::new("/left")
    ));

    // Same-directory drop is always rejected.
    assert!(!is_valid_drop_destination(
        &[PathBuf::from("/left/a.txt")],
        Path::new("/left")
    ));

    // Self-drop and descendant-drop are rejected; sibling with shared name prefix is allowed.
    assert!(!is_valid_drop_destination(
        &[PathBuf::from("/left/dir")],
        Path::new("/left/dir")
    ));
    assert!(!is_valid_drop_destination(
        &[PathBuf::from("/left/dir")],
        Path::new("/left/dir/nested")
    ));
    assert!(is_valid_drop_destination(
        &[PathBuf::from("/left/dir")],
        Path::new("/left/dir2")
    ));

    // Batch containing any invalid member rejects the destination.
    assert!(!is_valid_drop_destination(
        &[PathBuf::from("/left/a.txt"), PathBuf::from("/left/dir")],
        Path::new("/left/dir/sub")
    ));
}

#[test]
fn drag_lifecycle_selection_guards_single_batch_drop_and_conflict_handoff() {
    let (_root, left, right) = temp_workspace("drag-lifecycle");
    let left_sub = left.join("sub");
    std::fs::create_dir(&left_sub).expect("create left sub");
    std::fs::write(left.join("alpha.txt"), b"alpha").expect("write alpha");
    std::fs::write(left.join("beta.txt"), b"beta").expect("write beta");
    std::fs::write(left.join("gamma.txt"), b"gamma").expect("write gamma");
    std::fs::write(right.join("other.txt"), b"other").expect("write other");

    let mut rt = runtime_with_keys(real_dir_state(&left, &right));

    // 1. Parent row `..` (index 0) cannot start a drag.
    assert!(rt.state.build_row_drag_payload(PaneSide::Left, 0).is_none());

    // 2. Dragging an unselected row from the inactive Right pane builds a single-item payload
    //    and activates Right pane on begin_file_drag.
    let right_idx = rt
        .state
        .right
        .entries
        .iter()
        .position(|e| e.name == "other.txt")
        .expect("other.txt index");
    let right_payload = rt
        .state
        .build_row_drag_payload(PaneSide::Right, right_idx)
        .expect("right payload");
    assert_eq!(right_payload.items.len(), 1);
    assert_eq!(right_payload.items[0].name, "other.txt");
    let rev_before = rt.state.right.revision;
    rt.update(|s, tx| {
        s.begin_file_drag(PaneSide::Right, right_idx, &right_payload, tx);
    });
    assert_eq!(rt.state.active, PaneSide::Right);
    assert!(
        rt.state
            .is_path_dragged(PaneSide::Right, &right.join("other.txt"))
    );
    assert!(rt.state.right.revision > rev_before);

    // Cancel clears active_drag and bumps revision.
    let rev_during = rt.state.right.revision;
    rt.state.end_file_drag(PayloadDragOutcome::Escaped);
    assert!(rt.state.active_drag.is_none());
    assert!(
        !rt.state
            .is_path_dragged(PaneSide::Right, &right.join("other.txt"))
    );
    assert!(rt.state.right.revision > rev_during);

    // 3. Multi-selection drag: select alpha.txt + beta.txt in Left pane.
    rt.state.set_active_pane(PaneSide::Left);
    let alpha_idx = rt
        .state
        .left
        .entries
        .iter()
        .position(|e| e.name == "alpha.txt")
        .expect("alpha idx");
    let beta_idx = rt
        .state
        .left
        .entries
        .iter()
        .position(|e| e.name == "beta.txt")
        .expect("beta idx");
    let gamma_idx = rt
        .state
        .left
        .entries
        .iter()
        .position(|e| e.name == "gamma.txt")
        .expect("gamma idx");

    rt.update(|s, tx| {
        s.click_row(PaneSide::Left, alpha_idx, Instant::now(), tx);
        s.cmd_click_row(PaneSide::Left, beta_idx, tx);
    });
    assert_eq!(rt.state.left.action_targets().len(), 2);

    // Dragging beta (part of multi-selection) carries BOTH alpha and beta in display order.
    let batch_payload = rt
        .state
        .build_row_drag_payload(PaneSide::Left, beta_idx)
        .expect("batch payload");
    let batch_names: Vec<&str> = batch_payload
        .items
        .iter()
        .map(|i| i.name.as_str())
        .collect();
    assert_eq!(batch_names, vec!["alpha.txt", "beta.txt"]);

    // Dragging gamma (NOT in multi-selection) carries only gamma and collapses selection on begin.
    let gamma_payload = rt
        .state
        .build_row_drag_payload(PaneSide::Left, gamma_idx)
        .expect("gamma payload");
    assert_eq!(gamma_payload.items.len(), 1);
    assert_eq!(gamma_payload.items[0].name, "gamma.txt");
    rt.update(|s, tx| {
        s.begin_file_drag(PaneSide::Left, gamma_idx, &gamma_payload, tx);
    });
    assert!(!rt.state.left.has_multi_selection());
    assert_eq!(rt.state.left.selected, gamma_idx);

    // Drop gamma into same-pane subfolder `sub/` (same volume -> Move).
    let sub_idx = rt
        .state
        .left
        .entries
        .iter()
        .position(|e| e.name == "sub")
        .expect("sub idx");
    let sub_target = DropTarget::DirectoryRow {
        side: PaneSide::Left,
        index: sub_idx,
        path: crate::location::Location::Local(left_sub.clone()),
    };
    assert!(
        rt.state
            .accepts_file_drop_target(&gamma_payload, &sub_target)
    );
    // Same pane background is rejected even for valid files.
    assert!(
        !rt.state
            .accepts_file_drop_target(&gamma_payload, &DropTarget::Pane(PaneSide::Left))
    );
    let left_dev = rt.state.left.dev_id;
    let left_sub_loc = crate::location::Location::Local(left_sub.clone());
    rt.update(|s, tx| {
        s.handle_file_drop(&gamma_payload, &sub_target, &left_sub_loc, left_dev, tx);
    });
    assert!(rt.state.active_drag.is_none());
    assert!(!left.join("gamma.txt").exists());
    assert!(left_sub.join("gamma.txt").is_file());
    assert_eq!(
        rt.state.status_notice.as_deref(),
        Some("Moved \"gamma.txt\"")
    );

    // 4. Busy/popover/inline-editor guards block drag initiation.
    rt.update(|s, tx| s.open_path_jump(tx));
    assert!(
        rt.state
            .build_row_drag_payload(PaneSide::Left, alpha_idx)
            .is_none()
    );
    rt.update(|s, tx| s.cancel_path_jump(tx));

    rt.update(|s, tx| {
        let _ = s.toggle_bookmarks_popover(tx);
    });
    assert!(
        rt.state
            .build_row_drag_payload(PaneSide::Left, alpha_idx)
            .is_none()
    );
    rt.state.close_bookmarks_popover();

    // 5. Batch drop with destination conflict triggers existing inline conflict banner.
    std::fs::write(right.join("alpha.txt"), b"existing").expect("write conflict");
    rt.update(|s, tx| {
        let ok = s.enqueue_dropped_transfer(
            vec![
                crate::location::Location::Local(left.join("alpha.txt")),
                crate::location::Location::Local(left.join("beta.txt")),
            ],
            &crate::location::Location::Local(right.clone()),
            TransferKind::Copy,
            Some(PaneSide::Left),
            tx,
        );
        assert!(ok);
    });
    assert!(rt.state.pending_conflict.is_some());
    // While conflict banner is open, starting another drag is suppressed.
    assert!(
        rt.state
            .build_row_drag_payload(PaneSide::Left, alpha_idx)
            .is_none()
    );

    // Resolve conflict with Keep Both -> copies alpha (auto-renamed) and beta cleanly.
    rt.update(|s, tx| {
        s.resolve_conflict(ConflictResolution::KeepBoth, tx);
    });
    assert!(rt.state.pending_conflict.is_none());
    assert!(right.join("alpha 2.txt").is_file());
    assert!(right.join("beta.txt").is_file());
    assert!(left.join("alpha.txt").is_file());
    assert!(left.join("beta.txt").is_file());
    assert_eq!(rt.state.status_notice.as_deref(), Some("Copied 2 items"));
}

#[test]
fn is_ephemeral_external_drop_detects_promises_images_and_staged_paths() {
    assert!(!is_ephemeral_external_drop(&[]));
    assert!(is_ephemeral_external_drop(&[PathBuf::from("File.png")]));
    assert!(is_ephemeral_external_drop(&[PathBuf::from("Image.png")]));
    assert!(is_ephemeral_external_drop(&[std::env::temp_dir()
        .join("rune-drops")
        .join("123-0")
        .join("Image.png")]));
    assert!(is_ephemeral_external_drop(&[PathBuf::from(
        "/private/var/folders/ab/cd/T/rune-drops/123-0/Shot.png"
    )]));
    assert!(is_ephemeral_external_drop(&[PathBuf::from(
        "/var/folders/ab/cd/T/TemporaryItems/NSIRD_screencaptureui_1/.Screenshot.png"
    )]));
    assert!(is_ephemeral_external_drop(&[PathBuf::from(
        "/Users/alice/Library/Containers/com.apple.mail/Data/tmp/photo.jpg"
    )]));
    assert!(is_ephemeral_external_drop(&[
        PathBuf::from("/Users/alice/Desktop/real.txt"),
        PathBuf::from("File.png"),
    ]));

    assert!(!is_ephemeral_external_drop(&[PathBuf::from(
        "/Users/alice/Desktop/photo.png"
    )]));
    assert!(!is_ephemeral_external_drop(&[PathBuf::from(
        "/Users/alice/Desktop/rune-drops"
    )]));
    assert!(!is_ephemeral_external_drop(&[PathBuf::from(
        "/Users/alice/Desktop/TemporaryItems.txt"
    )]));
    assert!(!is_ephemeral_external_drop(&[PathBuf::from(
        "/Volumes/Work/clip.mov"
    )]));
}

#[test]
fn resolve_external_drag_transfer_kind_follows_finder_rules_and_clamps_safely() {
    let copy_move = DragOperations::COPY | DragOperations::MOVE;
    let copy_only = DragOperations::COPY;
    let move_only = DragOperations::MOVE;
    let link_only = DragOperations::LINK;
    let alt = Mods {
        alt: true,
        ..Mods::NONE
    };
    let cmd = Mods {
        cmd: true,
        ..Mods::NONE
    };
    let alt_cmd = Mods {
        alt: true,
        cmd: true,
        ..Mods::NONE
    };

    // Same-volume default -> Move; cross-volume default -> Copy.
    assert_eq!(
        resolve_external_drag_transfer_kind(Some(1), Some(1), Mods::NONE, copy_move, false),
        Some(TransferKind::Move)
    );
    assert_eq!(
        resolve_external_drag_transfer_kind(Some(1), Some(2), Mods::NONE, copy_move, false),
        Some(TransferKind::Copy)
    );
    // Pending or unknown source/destination dev_id fails safe to Copy.
    assert_eq!(
        resolve_external_drag_transfer_kind(None, Some(1), Mods::NONE, copy_move, false),
        Some(TransferKind::Copy)
    );
    assert_eq!(
        resolve_external_drag_transfer_kind(Some(1), None, Mods::NONE, copy_move, false),
        Some(TransferKind::Copy)
    );
    // ⌥ Option forces Copy even on same volume; ⌥+⌘ resolves safely to Copy.
    assert_eq!(
        resolve_external_drag_transfer_kind(Some(1), Some(1), alt, copy_move, false),
        Some(TransferKind::Copy)
    );
    assert_eq!(
        resolve_external_drag_transfer_kind(Some(1), Some(2), alt_cmd, copy_move, false),
        Some(TransferKind::Copy)
    );
    // ⌘ Command forces Move even across volumes (or while dev_id is pending).
    assert_eq!(
        resolve_external_drag_transfer_kind(Some(1), Some(2), cmd, copy_move, false),
        Some(TransferKind::Move)
    );
    assert_eq!(
        resolve_external_drag_transfer_kind(None, Some(2), cmd, copy_move, false),
        Some(TransferKind::Move)
    );
    // Source-allowed clamping: Copy-only source cannot Move even on same volume or with ⌘.
    assert_eq!(
        resolve_external_drag_transfer_kind(Some(1), Some(1), Mods::NONE, copy_only, false),
        Some(TransferKind::Copy)
    );
    assert_eq!(
        resolve_external_drag_transfer_kind(Some(1), Some(2), cmd, copy_only, false),
        Some(TransferKind::Copy)
    );
    // Move-only source refuses Copy requests and cross-volume defaults, accepts Move.
    assert_eq!(
        resolve_external_drag_transfer_kind(Some(1), Some(1), Mods::NONE, move_only, false),
        Some(TransferKind::Move)
    );
    assert_eq!(
        resolve_external_drag_transfer_kind(Some(1), Some(1), alt, move_only, false),
        None
    );
    assert_eq!(
        resolve_external_drag_transfer_kind(Some(1), Some(2), Mods::NONE, move_only, false),
        None
    );
    // Link-only source refuses both Move and Copy.
    assert_eq!(
        resolve_external_drag_transfer_kind(Some(1), Some(1), Mods::NONE, link_only, false),
        None
    );
    // Ephemeral drops ALWAYS resolve to Copy (if allowed), never Move even on same volume or ⌘.
    assert_eq!(
        resolve_external_drag_transfer_kind(Some(1), Some(1), Mods::NONE, copy_move, true),
        Some(TransferKind::Copy)
    );
    assert_eq!(
        resolve_external_drag_transfer_kind(Some(1), Some(1), cmd, copy_move, true),
        Some(TransferKind::Copy)
    );
    assert_eq!(
        resolve_external_drag_transfer_kind(Some(1), Some(1), Mods::NONE, move_only, true),
        None
    );
}

#[test]
fn is_valid_external_drop_destination_guards_same_parent_move_and_self_or_descendant() {
    let dir = PathBuf::from("/tmp/ext-folder");
    let file_in_dir = dir.join("note.txt");
    let child_dir = dir.join("nested");
    let external_file = PathBuf::from("/tmp/elsewhere/photo.png");

    assert!(!is_valid_external_drop_destination(
        &[],
        &dir,
        TransferKind::Copy
    ));
    assert!(!is_valid_external_drop_destination(
        &[],
        &dir,
        TransferKind::Move
    ));
    assert!(is_valid_external_drop_destination(
        std::slice::from_ref(&external_file),
        &dir,
        TransferKind::Copy
    ));
    assert!(is_valid_external_drop_destination(
        std::slice::from_ref(&external_file),
        &dir,
        TransferKind::Move
    ));
    // Same-parent drop is refused for Move (Finder no-op) and allowed for Copy (conflict flow).
    assert!(!is_valid_external_drop_destination(
        std::slice::from_ref(&file_in_dir),
        &dir,
        TransferKind::Move
    ));
    assert!(is_valid_external_drop_destination(
        std::slice::from_ref(&file_in_dir),
        &dir,
        TransferKind::Copy
    ));
    // Self and descendant directory drops remain forbidden for both Move and Copy.
    for kind in [TransferKind::Move, TransferKind::Copy] {
        assert!(!is_valid_external_drop_destination(
            std::slice::from_ref(&dir),
            &dir,
            kind
        ));
        assert!(!is_valid_external_drop_destination(
            std::slice::from_ref(&dir),
            &child_dir,
            kind
        ));
        assert!(!is_valid_external_drop_destination(
            &[external_file.clone(), dir.clone()],
            &child_dir,
            kind
        ));
    }
}

#[test]
fn external_drop_target_guards_hover_and_async_dev_id_probe() {
    let (_root, left, right) = temp_workspace("ext-val");
    let left_sub = left.join("sub");
    std::fs::create_dir_all(&left_sub).expect("create left/sub");
    std::fs::write(left.join("a.txt"), b"a").expect("write a");
    std::fs::write(right.join("b.txt"), b"b").expect("write b");

    let mut rt = runtime_with_keys(real_dir_state(&left, &right));
    rt.state.left.dev_id = Some(42);
    rt.state.right.dev_id = Some(99);
    let ext = vec![PathBuf::from("/tmp/elsewhere/photo.png")];
    assert!(
        rt.state
            .accepts_external_drop_target(&ext, &DropTarget::Pane(PaneSide::Left))
    );
    assert!(
        rt.state
            .accepts_external_drop_target(&ext, &DropTarget::Pane(PaneSide::Right))
    );

    // Quick Look on Right pane rejects drops on Right while Left remains valid.
    let ql_entry = rt.state.left.entries[1].clone();
    rt.state.preview = Some(PreviewState::loading_for_entry(
        PaneSide::Right,
        &ql_entry,
        1,
    ));
    assert!(
        !rt.state
            .accepts_external_drop_target(&ext, &DropTarget::Pane(PaneSide::Right))
    );
    assert!(
        rt.state
            .accepts_external_drop_target(&ext, &DropTarget::Pane(PaneSide::Left))
    );
    rt.state.preview = None;

    // Unready/error pane rejects drops.
    rt.state.right.load_state = PaneLoadState::Error("denied".to_owned());
    assert!(
        !rt.state
            .accepts_external_drop_target(&ext, &DropTarget::Pane(PaneSide::Right))
    );
    rt.state.right.load_state = PaneLoadState::Ready;

    // Inline editors and popovers suppress external drops.
    rt.update(|s, tx| s.open_path_jump(tx));
    assert!(
        !rt.state
            .accepts_external_drop_target(&ext, &DropTarget::Pane(PaneSide::Left))
    );
    rt.update(|s, tx| s.cancel_path_jump(tx));

    rt.update(|s, tx| {
        let _ = s.toggle_bookmarks_popover(tx);
    });
    assert!(
        !rt.state
            .accepts_external_drop_target(&ext, &DropTarget::Pane(PaneSide::Left))
    );
    rt.state.close_bookmarks_popover();

    // Unified hovered_drop_target reflects external_drop when no in-app drag is active.
    assert!(rt.state.hovered_drop_target().is_none());
    let target = DropTarget::DirectoryRow {
        side: PaneSide::Left,
        index: 1,
        path: crate::location::Location::Local(left_sub.clone()),
    };
    rt.update(|s, tx| {
        s.update_external_drop_hover(target.clone(), left_sub.clone(), Some(42), true, tx);
    });
    assert_eq!(
        rt.state.hovered_drop_target().map(|h| &h.target),
        Some(&target)
    );
    // Before off-thread dev_id probe completes, resolved_kind stays safely Copy.
    let drag_id = FileDragId::from_non_zero(std::num::NonZeroU64::new(7).expect("nonzero"));
    let stale_id = FileDragId::from_non_zero(std::num::NonZeroU64::new(6).expect("nonzero"));
    {
        let ext_state = rt.state.external_drop.as_mut().expect("external drop");
        ext_state.drag_id = Some(drag_id);
        assert_eq!(ext_state.resolved_kind, TransferKind::Copy);
    }
    // Stale drag ID probe result is ignored.
    assert!(
        !rt.state
            .apply_external_source_dev_id(Some(stale_id), Some(42))
    );
    assert_eq!(
        rt.state.external_drop.as_ref().map(|d| d.resolved_kind),
        Some(TransferKind::Copy)
    );
    // Matching same-volume dev_id promotes resolved_kind from Copy to Move.
    assert!(
        rt.state
            .apply_external_source_dev_id(Some(drag_id), Some(42))
    );
    assert_eq!(
        rt.state.external_drop.as_ref().map(|d| d.resolved_kind),
        Some(TransferKind::Move)
    );
    // Different volume dev_id resolves to Copy.
    assert!(
        rt.state
            .apply_external_source_dev_id(Some(drag_id), Some(99))
    );
    assert_eq!(
        rt.state.external_drop.as_ref().map(|d| d.resolved_kind),
        Some(TransferKind::Copy)
    );
}

#[test]
fn external_drop_lifecycle_supports_move_copy_ephemeral_and_same_parent_rules() {
    let (root, left, right) = temp_workspace("ext-life");
    let external = root.join("external");
    let staged_dir = root.join("rune-drops").join("1-0");
    std::fs::create_dir_all(&external).expect("create external");
    std::fs::create_dir_all(&staged_dir).expect("create staged");
    std::fs::write(left.join("keep.txt"), b"keep").expect("write keep");
    std::fs::write(left.join("keep2.txt"), b"keep2").expect("write keep2");
    std::fs::write(right.join("existing.txt"), b"existing").expect("write existing");
    std::fs::write(external.join("ext1.txt"), b"one").expect("write ext1");
    std::fs::write(external.join("ext2.txt"), b"two").expect("write ext2");
    std::fs::write(external.join("move_me.txt"), b"mv").expect("write move_me");
    std::fs::write(staged_dir.join("Shot.png"), b"png").expect("write shot");

    let mut rt = runtime_with_keys(real_dir_state(&left, &right));
    rt.state.left.dev_id = Some(10);
    rt.state.right.dev_id = Some(10);

    // Multi-select items in Left pane so we verify external drop on Right preserves Left selection.
    let keep_idx = entry_index(&rt.state.left, "keep.txt");
    let keep2_idx = entry_index(&rt.state.left, "keep2.txt");
    rt.update(|s, tx| {
        s.click_row(PaneSide::Left, keep_idx, Instant::now(), tx);
        s.cmd_click_row(PaneSide::Left, keep2_idx, tx);
    });
    assert_eq!(rt.state.active, PaneSide::Left);
    assert_eq!(rt.state.left.action_targets().len(), 2);

    // Hover on Right pane bumps revision once; redundant hover does not bump again.
    let rev_before = rt.state.right.revision;
    rt.update(|s, tx| {
        s.update_external_drop_hover(
            DropTarget::Pane(PaneSide::Right),
            right.clone(),
            Some(10),
            true,
            tx,
        );
    });
    let rev_hovered = rt.state.right.revision;
    assert!(rev_hovered > rev_before);
    rt.update(|s, tx| {
        s.update_external_drop_hover(
            DropTarget::Pane(PaneSide::Right),
            right.clone(),
            Some(10),
            true,
            tx,
        );
    });
    assert_eq!(rt.state.right.revision, rev_hovered);

    // Window-level file drag leave clears external_drop and bumps revision.
    rt.update(|s, tx| {
        s.handle_window_file_drag(false, tx);
    });
    assert!(rt.state.external_drop.is_none());
    assert!(rt.state.right.revision > rev_hovered);

    // 1. Same-volume external drop with probed source_dev_id == dst_dev_id performs Move.
    rt.update(|s, tx| {
        s.update_external_drop_hover(
            DropTarget::Pane(PaneSide::Right),
            right.clone(),
            Some(10),
            true,
            tx,
        );
        s.apply_external_source_dev_id(None, Some(10));
        let ok = s.handle_external_file_drop(
            &[external.join("move_me.txt")],
            &DropTarget::Pane(PaneSide::Right),
            &Location::Local(right.clone()),
            Some(10),
            tx,
        );
        assert!(ok);
    });
    assert_eq!(rt.state.active, PaneSide::Right);
    assert!(rt.state.external_drop.is_none());
    assert!(right.join("move_me.txt").is_file());
    assert!(!external.join("move_me.txt").exists());
    assert_eq!(rt.state.left.action_targets().len(), 2);
    assert_eq!(
        rt.state.status_notice.as_deref(),
        Some("Moved \"move_me.txt\"")
    );

    // 2. Cross-volume external drop (source_dev_id=20 != dst_dev_id=10) copies both files.
    let dropped = vec![external.join("ext1.txt"), external.join("ext2.txt")];
    rt.update(|s, tx| {
        s.update_external_drop_hover(
            DropTarget::Pane(PaneSide::Right),
            right.clone(),
            Some(10),
            true,
            tx,
        );
        s.apply_external_source_dev_id(None, Some(20));
        let ok = s.handle_external_file_drop(
            &dropped,
            &DropTarget::Pane(PaneSide::Right),
            &Location::Local(right.clone()),
            Some(10),
            tx,
        );
        assert!(ok);
    });
    assert!(right.join("ext1.txt").is_file());
    assert!(right.join("ext2.txt").is_file());
    assert!(external.join("ext1.txt").is_file());
    assert!(external.join("ext2.txt").is_file());
    assert_eq!(rt.state.status_notice.as_deref(), Some("Copied 2 items"));

    // 3. Ephemeral staged drop always copies even when source_dev_id == dst_dev_id.
    let staged_file = staged_dir.join("Shot.png");
    rt.update(|s, tx| {
        s.update_external_drop_hover(
            DropTarget::Pane(PaneSide::Right),
            right.clone(),
            Some(10),
            true,
            tx,
        );
        s.apply_external_source_dev_id(None, Some(10));
        let ok = s.handle_external_file_drop(
            std::slice::from_ref(&staged_file),
            &DropTarget::Pane(PaneSide::Right),
            &Location::Local(right.clone()),
            Some(10),
            tx,
        );
        assert!(ok);
    });
    assert!(right.join("Shot.png").is_file());
    assert!(
        staged_file.is_file(),
        "ephemeral staged source must be copied, not moved"
    );

    // 4. Same-parent external Move is refused (no mutation, no conflict banner).
    let same_parent = vec![right.join("existing.txt")];
    rt.update(|s, tx| {
        s.update_external_drop_hover(
            DropTarget::Pane(PaneSide::Right),
            right.clone(),
            Some(10),
            true,
            tx,
        );
        s.apply_external_source_dev_id(None, Some(10));
        let ok = s.handle_external_file_drop(
            &same_parent,
            &DropTarget::Pane(PaneSide::Right),
            &Location::Local(right.clone()),
            Some(10),
            tx,
        );
        assert!(!ok);
    });
    assert!(rt.state.pending_conflict.is_none());
    assert!(right.join("existing.txt").is_file());

    // 5. Same-parent external Copy (⌥ held) opens non-overwrite conflict banner (`Keep Both` / `Cancel`).
    rt.state.active_mods = Mods {
        alt: true,
        ..Mods::NONE
    };
    rt.update(|s, tx| {
        let ok = s.handle_external_file_drop(
            &same_parent,
            &DropTarget::Pane(PaneSide::Right),
            &Location::Local(right.clone()),
            Some(10),
            tx,
        );
        assert!(ok);
    });
    rt.state.active_mods = Mods::NONE;
    let conflict = rt
        .state
        .pending_conflict
        .as_ref()
        .expect("same-parent conflict banner");
    assert!(!conflict.info.allow_overwrite);

    rt.update(|s, tx| {
        s.resolve_conflict(ConflictResolution::KeepBoth, tx);
    });
    assert!(rt.state.pending_conflict.is_none());
    assert!(right.join("existing.txt").is_file());
    assert!(right.join("existing 2.txt").is_file());
}

#[test]
fn drag_out_item_builds_single_and_multi_selection_with_copy_move_link_and_no_within_app() {
    let (_root, left, right) = temp_workspace("drag-out-item");
    std::fs::write(left.join("a.txt"), b"a").expect("write a");
    std::fs::write(left.join("b.txt"), b"b").expect("write b");

    let mut rt = runtime_with_keys(real_dir_state(&left, &right));

    // Synthetic parent row `..` produces no DragItem.
    assert!(
        rt.state
            .build_row_drag_out_item(PaneSide::Left, 0)
            .is_none()
    );

    let a_idx = entry_index(&rt.state.left, "a.txt");
    let b_idx = entry_index(&rt.state.left, "b.txt");

    // Single row fallback path advertises Copy, Move, and Link without within_app.
    let single = rt
        .state
        .build_row_drag_out_item(PaneSide::Left, a_idx)
        .expect("single drag out");
    assert_eq!(single.paths(), &[left.join("a.txt")]);
    assert!(single.offers(DragOperation::Copy));
    assert!(single.allows_move());
    assert!(single.offers(DragOperation::Link));
    assert!(!single.drops_within_app());

    // Multi-selection active in-app drag takes precedence over raw row index.
    rt.update(|s, tx| {
        s.click_row(PaneSide::Left, a_idx, Instant::now(), tx);
        s.cmd_click_row(PaneSide::Left, b_idx, tx);
    });
    let batch_payload = rt
        .state
        .build_row_drag_payload(PaneSide::Left, b_idx)
        .expect("batch payload");
    rt.update(|s, tx| {
        s.begin_file_drag(PaneSide::Left, b_idx, &batch_payload, tx);
    });

    let handed = rt
        .state
        .build_row_drag_out_item(PaneSide::Left, b_idx)
        .expect("handed drag out");
    assert_eq!(handed.paths(), &[left.join("a.txt"), left.join("b.txt")]);
    assert!(handed.offers(DragOperation::Copy));
    assert!(handed.allows_move());
    assert!(handed.offers(DragOperation::Link));
    assert!(!handed.drops_within_app());

    // Dimming covers external_drag_out as well as active_drag.
    rt.state.end_file_drag(PayloadDragOutcome::HandedOff);
    assert!(rt.state.active_drag.is_none());
    assert!(rt.state.external_drag_out.is_some());
    assert!(
        rt.state
            .is_path_dragged(PaneSide::Left, &left.join("a.txt"))
    );
    assert!(
        rt.state
            .is_path_dragged(PaneSide::Left, &left.join("b.txt"))
    );
}

#[test]
fn drag_out_lifecycle_handles_handoff_moved_copied_linked_and_cancelled() {
    let (_root, left, right) = temp_workspace("drag-out-life");
    std::fs::write(left.join("one.txt"), b"one").expect("write one");
    std::fs::write(left.join("two.txt"), b"two").expect("write two");
    std::fs::write(left.join("three.txt"), b"three").expect("write three");

    let mut rt = runtime_with_keys(real_dir_state(&left, &right));

    let one_idx = entry_index(&rt.state.left, "one.txt");
    let two_idx = entry_index(&rt.state.left, "two.txt");

    // 1. Cancelled drag-out restores dimming and preserves multi-selection & files.
    rt.update(|s, tx| {
        s.click_row(PaneSide::Left, one_idx, Instant::now(), tx);
        s.cmd_click_row(PaneSide::Left, two_idx, tx);
    });
    let payload = rt
        .state
        .build_row_drag_payload(PaneSide::Left, two_idx)
        .expect("payload");
    rt.update(|s, tx| {
        s.begin_file_drag(PaneSide::Left, two_idx, &payload, tx);
        s.update_drag_hover(
            DropTarget::Pane(PaneSide::Right),
            crate::location::Location::Local(right.clone()),
            s.right.dev_id,
            PayloadHoverPhase::Enter,
            tx,
        );
    });
    let right_rev_before = rt.state.right.revision;
    rt.state.end_file_drag(PayloadDragOutcome::HandedOff);
    // Hover highlight cleared on Right pane while Left source dimming persists.
    assert!(rt.state.hovered_drop_target().is_none());
    assert!(rt.state.right.revision > right_rev_before);
    assert!(
        rt.state
            .is_path_dragged(PaneSide::Left, &left.join("one.txt"))
    );

    // begin_external_drag_out after HandedOff preserves existing external_drag_out.
    rt.update(|s, tx| s.begin_external_drag_out(PaneSide::Left, two_idx, tx));
    assert_eq!(
        rt.state
            .external_drag_out
            .as_ref()
            .map(|d| d.source_paths.len()),
        Some(2)
    );

    let left_rev_before_cancel = rt.state.left.revision;
    rt.update(|s, tx| s.end_external_drag_out(DragOutcome::Cancelled, tx));
    assert!(rt.state.external_drag_out.is_none());
    assert!(rt.state.left.revision > left_rev_before_cancel);
    assert!(rt.state.left.has_multi_selection());
    assert!(left.join("one.txt").is_file());
    assert!(left.join("two.txt").is_file());

    // Escaped and NotAccepted also clear dimming cleanly while preserving selection and files.
    for outcome in [DragOutcome::Escaped, DragOutcome::NotAccepted] {
        rt.update(|s, tx| s.begin_external_drag_out(PaneSide::Left, two_idx, tx));
        assert!(rt.state.external_drag_out.is_some());
        rt.update(|s, tx| s.end_external_drag_out(outcome, tx));
        assert!(rt.state.external_drag_out.is_none());
        assert!(rt.state.left.has_multi_selection());
        assert!(left.join("one.txt").is_file());
        assert!(left.join("two.txt").is_file());
    }

    // 2. Copied clears multi-selection and reports status without touching files.
    rt.update(|s, tx| s.begin_external_drag_out(PaneSide::Left, two_idx, tx));
    rt.update(|s, tx| s.end_external_drag_out(DragOutcome::Copied, tx));
    assert!(!rt.state.left.has_multi_selection());
    assert_eq!(rt.state.status_notice.as_deref(), Some("Copied 2 items"));
    assert!(left.join("one.txt").is_file());
    assert!(left.join("two.txt").is_file());

    // 3. Linked clears selection and reports status.
    rt.update(|s, tx| s.begin_external_drag_out(PaneSide::Left, one_idx, tx));
    rt.update(|s, tx| s.end_external_drag_out(DragOutcome::Linked, tx));
    assert_eq!(
        rt.state.status_notice.as_deref(),
        Some("Linked \"one.txt\"")
    );

    // 4. Moved does NOT delete source files itself, refreshes affected panes, and closes Quick Look if previewed.
    let ql_entry = rt.state.left.entries[one_idx].clone();
    rt.state.preview = Some(PreviewState::loading_for_entry(
        PaneSide::Right,
        &ql_entry,
        1,
    ));
    rt.update(|s, tx| s.begin_external_drag_out(PaneSide::Left, one_idx, tx));
    // Simulate Finder having moved `one.txt` off disk, while `two.txt` stays untouched.
    std::fs::remove_file(left.join("one.txt")).expect("simulate finder move");
    rt.update(|s, tx| s.end_external_drag_out(DragOutcome::Moved, tx));
    assert!(rt.state.preview.is_none());
    assert_eq!(rt.state.status_notice.as_deref(), Some("Moved \"one.txt\""));
    // Also verify zeropane never unlinks a file itself if an external target misreports Moved.
    let two_now = rt
        .state
        .left
        .entries
        .iter()
        .position(|e| e.name == "two.txt")
        .expect("two idx");
    rt.update(|s, tx| s.begin_external_drag_out(PaneSide::Left, two_now, tx));
    rt.update(|s, tx| s.end_external_drag_out(DragOutcome::Moved, tx));
    assert!(left.join("two.txt").is_file());
}

#[test]
fn remote_in_app_drag_and_drop_resolves_locations_modifiers_and_blocks_external_handoff() {
    use crate::location::{Location, RemotePath, SshTarget, parse_ssh_uri};
    use crate::remote_ops::test_virtual_fs::VirtualRemoteFs;
    use std::sync::Arc;

    let host_a = SshTarget::new("alpha");
    let host_b = SshTarget::new("beta");
    let none = Mods::default();
    let alt = Mods {
        alt: true,
        ..Mods::default()
    };
    let cmd = Mods {
        cmd: true,
        ..Mods::default()
    };
    let alt_cmd = Mods {
        alt: true,
        cmd: true,
        ..Mods::default()
    };

    // 1. TransferKind resolution across all location + modifier combinations.
    // Same SSH target defaults to Move; Option forces Copy; Option+Cmd safely resolves to Copy.
    assert_eq!(
        resolve_location_drag_transfer_kind(Some(&host_a), None, Some(&host_a), None, none),
        TransferKind::Move
    );
    assert_eq!(
        resolve_location_drag_transfer_kind(Some(&host_a), None, Some(&host_a), None, alt),
        TransferKind::Copy
    );
    assert_eq!(
        resolve_location_drag_transfer_kind(Some(&host_a), None, Some(&host_a), None, alt_cmd),
        TransferKind::Copy
    );
    assert_eq!(
        resolve_location_drag_transfer_kind(Some(&host_a), None, Some(&host_a), None, cmd),
        TransferKind::Move
    );

    // Local <-> Remote and cross-host Remote A <-> Remote B default to Copy; Cmd forces Move;
    // Option+Cmd stays safely Copy.
    for (src_ssh, dst_ssh) in [
        (None, Some(&host_a)),
        (Some(&host_a), None),
        (Some(&host_a), Some(&host_b)),
    ] {
        assert_eq!(
            resolve_location_drag_transfer_kind(src_ssh, Some(1), dst_ssh, Some(1), none),
            TransferKind::Copy
        );
        assert_eq!(
            resolve_location_drag_transfer_kind(src_ssh, Some(1), dst_ssh, Some(1), alt),
            TransferKind::Copy
        );
        assert_eq!(
            resolve_location_drag_transfer_kind(src_ssh, Some(1), dst_ssh, Some(1), cmd),
            TransferKind::Move
        );
        assert_eq!(
            resolve_location_drag_transfer_kind(src_ssh, Some(1), dst_ssh, Some(1), alt_cmd),
            TransferKind::Copy
        );
    }

    // 2. Destination lexical validation for remote paths (same-parent, self, descendant, sibling).
    let log_dir = Location::ssh(host_a.clone(), "/var/log");
    let log_sub = Location::ssh(host_a.clone(), "/var/log/nginx");
    let log_sibling = Location::ssh(host_a.clone(), "/var/log2");
    let var_dir = Location::ssh(host_a.clone(), "/var");
    let other_host_log = Location::ssh(host_b.clone(), "/var/log");

    assert!(!is_valid_drop_location_destination(
        std::slice::from_ref(&log_dir),
        &var_dir
    ));
    assert!(!is_valid_drop_location_destination(
        std::slice::from_ref(&log_dir),
        &log_dir
    ));
    assert!(!is_valid_drop_location_destination(
        std::slice::from_ref(&log_dir),
        &log_sub
    ));
    assert!(is_valid_drop_location_destination(
        std::slice::from_ref(&log_dir),
        &log_sibling
    ));
    assert!(is_valid_drop_location_destination(
        &[log_dir],
        &other_host_log
    ));

    // 3. End-to-end in-app remote drag-and-drop:
    // - Remote drag builds payload, dims row, and NEVER hands off to macOS NSDraggingSession.
    // - Same-host drop into subfolder moves server-side.
    // - Remote -> Local drop copies by default, keeping remote source intact.
    // - External Finder drop onto remote pane remains rejected.
    let (_root, left, right) = temp_workspace("dnd-remote");
    std::fs::write(left.join("local.txt"), b"local").expect("write local");

    let vfs = VirtualRemoteFs::new();
    vfs.add_host(host_a.clone(), "/srv");
    let srv = RemotePath::new(host_a.clone(), "/srv");
    vfs.put_file(&srv.join("app.conf"), b"conf-data", 0o644, None);
    vfs.put_dir(&srv.join("sub"));

    let mut state = real_dir_state(&left, &right);
    state.set_remote_backend(Arc::new(vfs.clone()));
    let mut rt = runtime_with_keys(state);

    let parsed = parse_ssh_uri("ssh://alpha/srv").expect("parse");
    rt.update(|s, tx| s.connect_ssh_pane(PaneSide::Right, parsed, tx));

    let conf_idx = rt
        .state
        .right
        .entries
        .iter()
        .position(|e| e.name == "app.conf")
        .expect("app.conf idx");
    let sub_idx = rt
        .state
        .right
        .entries
        .iter()
        .position(|e| e.name == "sub")
        .expect("sub idx");

    let payload = rt
        .state
        .build_row_drag_payload(PaneSide::Right, conf_idx)
        .expect("remote drag payload");
    assert!(payload.is_remote());
    // Remote drags MUST NOT produce a native macOS DragItem for external drag-out.
    assert!(
        rt.state
            .build_row_drag_out_item(PaneSide::Right, conf_idx)
            .is_none()
    );
    // Readable remote panes accept external Finder drop-in uploads (Phase 3).
    assert!(rt.state.accepts_external_drop_target(
        &[left.join("local.txt")],
        &DropTarget::Pane(PaneSide::Right)
    ));

    // Drag remote app.conf onto local Left pane -> defaults to Copy (download), remote intact!
    rt.update(|s, tx| {
        s.begin_file_drag(PaneSide::Right, conf_idx, &payload, tx);
        assert!(s.is_location_dragged(PaneSide::Right, &Location::Ssh(srv.join("app.conf"))));
        s.handle_file_drop(
            &payload,
            &DropTarget::Pane(PaneSide::Left),
            &Location::Local(left.clone()),
            s.left.dev_id,
            tx,
        );
    });
    assert_eq!(
        std::fs::read(left.join("app.conf")).expect("downloaded via drag"),
        b"conf-data"
    );
    assert!(vfs.node_exists(&srv.join("app.conf")));

    // Drag remote app.conf onto same-host subfolder `sub/` -> defaults to Move!
    let sub_loc = Location::Ssh(srv.join("sub"));
    let sub_target = DropTarget::DirectoryRow {
        side: PaneSide::Right,
        index: sub_idx,
        path: sub_loc.clone(),
    };
    let payload2 = rt
        .state
        .build_row_drag_payload(PaneSide::Right, conf_idx)
        .expect("payload2");
    rt.update(|s, tx| {
        s.begin_file_drag(PaneSide::Right, conf_idx, &payload2, tx);
        s.handle_file_drop(&payload2, &sub_target, &sub_loc, None, tx);
    });
    assert!(!vfs.node_exists(&srv.join("app.conf")));
    assert_eq!(
        vfs.read_file(&srv.join("sub/app.conf")).as_deref(),
        Some(b"conf-data".as_slice())
    );
}

#[test]
fn external_finder_drop_in_onto_remote_ssh_pane_supports_guards_feedback_copy_and_cmd_move() {
    use crate::location::{RemotePath, SshTarget, parse_ssh_uri};
    use crate::pane::PaneLoadState;
    use crate::remote_ops::test_virtual_fs::VirtualRemoteFs;
    use rune::DragOperations;

    let (_ws, left, right) = temp_workspace("ext-drop-remote");
    let external = left.parent().expect("parent").join("finder-src");
    let staged_dir = left
        .parent()
        .expect("parent")
        .join("rune-drops")
        .join("999-0");
    std::fs::create_dir_all(&external).expect("external dir");
    std::fs::create_dir_all(&staged_dir).expect("staged dir");
    let upload_copy = external.join("notes.txt");
    let upload_move = external.join("deploy.tar");
    let staged_shot = staged_dir.join("Screen.png");
    std::fs::write(&upload_copy, b"hello remote").expect("write notes");
    std::fs::write(&upload_move, b"move-payload").expect("write deploy");
    std::fs::write(&staged_shot, b"png-bytes").expect("write staged");

    let vfs = VirtualRemoteFs::new();
    let host = SshTarget::new("drop-host");
    vfs.add_host(host.clone(), "/home/deploy");
    let srv = RemotePath::new(host.clone(), "/home/deploy/srv");
    let sub = srv.join("sub");
    vfs.put_dir(&sub);
    vfs.put_file(&srv.join("existing.txt"), b"old", 0o644, None);

    let mut state = real_dir_state(&left, &right);
    state.set_remote_backend(std::sync::Arc::new(vfs.clone()));
    let mut rt = runtime_with_keys(state);

    let parsed = parse_ssh_uri("ssh://drop-host/home/deploy/srv").expect("parse");
    rt.update(|s, tx| s.connect_ssh_pane(PaneSide::Right, parsed, tx));
    assert_eq!(rt.state.right.load_state, PaneLoadState::Ready);

    let sub_idx = rt
        .state
        .right
        .entries
        .iter()
        .position(|e| e.name == "sub")
        .expect("sub idx");
    let pane_target = DropTarget::Pane(PaneSide::Right);
    let sub_target = DropTarget::DirectoryRow {
        side: PaneSide::Right,
        index: sub_idx,
        path: Location::Ssh(sub.clone()),
    };
    let parent_target = DropTarget::ParentRow {
        side: PaneSide::Right,
        path: Location::Ssh(RemotePath::new(host.clone(), "/home/deploy")),
    };

    // 1. Accepts ready remote pane, directory row, and `..` parent row; rejects unready/Quick Look/modal.
    assert!(
        rt.state
            .accepts_external_drop_target(std::slice::from_ref(&upload_copy), &pane_target)
    );
    assert!(
        rt.state
            .accepts_external_drop_target(std::slice::from_ref(&upload_copy), &sub_target)
    );
    assert!(
        rt.state
            .accepts_external_drop_target(std::slice::from_ref(&upload_copy), &parent_target)
    );
    assert!(!rt.state.accepts_external_drop_target(&[], &pane_target));

    rt.state.right.load_state = PaneLoadState::Loading;
    assert!(
        !rt.state
            .accepts_external_drop_target(std::slice::from_ref(&upload_copy), &pane_target)
    );
    rt.state.right.load_state = PaneLoadState::Error("offline".to_owned());
    assert!(
        !rt.state
            .accepts_external_drop_target(std::slice::from_ref(&upload_copy), &pane_target)
    );
    rt.state.right.load_state = PaneLoadState::Ready;

    // Quick Look shadowing Right pane blocks drops onto Right.
    rt.state.set_active_pane(PaneSide::Left);
    rt.update(|s, tx| s.open_preview_for_active(tx));
    assert!(
        !rt.state
            .accepts_external_drop_target(std::slice::from_ref(&upload_copy), &pane_target)
    );
    rt.update(|s, tx| s.close_preview(tx));

    // Cross-volume resolver for remote targets (`dst_dev_id = None`): default Copy, ⌘ Move,
    // ⌥ / ⌥+⌘ Copy, ephemeral Copy-only.
    let copy_move = DragOperations::COPY | DragOperations::MOVE;
    assert_eq!(
        resolve_external_drag_transfer_kind(Some(99), None, Mods::NONE, copy_move, false),
        Some(TransferKind::Copy)
    );
    assert_eq!(
        resolve_external_drag_transfer_kind(
            Some(99),
            None,
            Mods {
                cmd: true,
                ..Mods::NONE
            },
            copy_move,
            false
        ),
        Some(TransferKind::Move)
    );
    assert_eq!(
        resolve_external_drag_transfer_kind(
            Some(99),
            None,
            Mods {
                cmd: true,
                alt: true,
                ..Mods::NONE
            },
            copy_move,
            false
        ),
        Some(TransferKind::Copy)
    );
    assert_eq!(
        resolve_external_drag_transfer_kind(
            Some(99),
            None,
            Mods {
                cmd: true,
                ..Mods::NONE
            },
            copy_move,
            true
        ),
        Some(TransferKind::Copy)
    );

    // 2. Hovering remote target tracks Location::Ssh and resolves to Copy even after dev_id probe.
    let srv_loc = Location::Ssh(srv.clone());
    rt.update(|s, tx| {
        s.update_external_drop_hover(pane_target.clone(), srv_loc.clone(), None, true, tx);
        s.apply_external_source_dev_id(None, Some(99));
    });
    assert_eq!(
        rt.state.external_drop.as_ref().map(|d| d.resolved_kind),
        Some(TransferKind::Copy)
    );
    assert_eq!(
        rt.state
            .external_drop
            .as_ref()
            .and_then(|d| d.hovered_target.as_ref())
            .map(|h| &h.dst_dir),
        Some(&srv_loc)
    );

    // 3. Default Finder drop onto remote subfolder uploads (Copy), keeping local source intact
    //    and activating the destination remote pane.
    rt.state.active_mods = Mods::NONE;
    rt.update(|s, tx| {
        let ok = s.handle_external_file_drop(
            std::slice::from_ref(&upload_copy),
            &sub_target,
            &Location::Ssh(sub.clone()),
            None,
            tx,
        );
        assert!(ok);
    });
    assert_eq!(rt.state.active, PaneSide::Right);
    assert!(
        upload_copy.is_file(),
        "default upload Copy must keep local original"
    );
    assert_eq!(
        vfs.read_file(&sub.join("notes.txt")).as_deref(),
        Some(b"hello remote".as_slice())
    );

    // 4. Holding ⌘ Command forces Move upload (deletes local source only after upload succeeds).
    rt.state.active_mods = Mods {
        cmd: true,
        ..Mods::NONE
    };
    rt.update(|s, tx| {
        let ok = s.handle_external_file_drop(
            std::slice::from_ref(&upload_move),
            &pane_target,
            &srv_loc,
            None,
            tx,
        );
        assert!(ok);
    });
    assert!(
        !upload_move.exists(),
        "⌘ Move onto remote must remove local source after 100% upload success"
    );
    assert_eq!(
        vfs.read_file(&srv.join("deploy.tar")).as_deref(),
        Some(b"move-payload".as_slice())
    );

    // 5. Ephemeral macOS staged promise stays Copy-only even when ⌘ Command is held.
    rt.state.active_mods = Mods {
        cmd: true,
        ..Mods::NONE
    };
    rt.update(|s, tx| {
        let ok = s.handle_external_file_drop(
            std::slice::from_ref(&staged_shot),
            &parent_target,
            &Location::Ssh(RemotePath::new(host.clone(), "/home/deploy")),
            None,
            tx,
        );
        assert!(ok);
    });
    rt.state.active_mods = Mods::NONE;
    assert!(
        staged_shot.is_file(),
        "ephemeral staged drop must remain Copy-only even with ⌘ held"
    );
    assert_eq!(
        vfs.read_file(&RemotePath::new(host, "/home/deploy/Screen.png"))
            .as_deref(),
        Some(b"png-bytes".as_slice())
    );
}

#[test]
fn drop_validation_allows_zip_sources_to_local_or_ssh_and_rejects_zip_destinations() {
    use crate::location::{Location, RemotePath, SshTarget};

    let archive = PathBuf::from("/tmp/example.zip");
    let zip_file = Location::zip(&archive, "src/main.rs");
    let zip_dir = Location::zip(&archive, "src");
    let local_dst = Location::Local(PathBuf::from("/tmp/out"));
    let ssh_dst = Location::Ssh(RemotePath::new(SshTarget::new("prod"), "/srv"));

    assert!(is_valid_drop_location_destination(
        std::slice::from_ref(&zip_file),
        &local_dst
    ));
    assert!(is_valid_drop_location_destination(
        std::slice::from_ref(&zip_file),
        &ssh_dst
    ));
    assert!(!is_valid_drop_location_destination(
        std::slice::from_ref(&zip_file),
        &zip_dir
    ));
    assert!(!is_valid_drop_location_destination(&[local_dst], &zip_dir));
}
