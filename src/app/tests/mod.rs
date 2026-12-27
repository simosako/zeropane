mod dir_size;
mod drag_drop;
mod external_and_input;
mod layout;
mod operations;
mod preview;
mod ssh;
mod zip;

use std::path::PathBuf;
use std::time::{Duration, Instant, SystemTime};

use rune::{Key, KeyEvent, Mods};

use crate::fs::{self, DirEntry, EntryKind, SortColumn, SortDirection, SortSpec};
use crate::location::Location;
use crate::ops::{ConflictInfo, TransferKind};
use crate::pane::{PaneLoadState, PaneSide, PaneState};
use crate::state_store::PersistedState;
use crate::test_support::TestWorkspace;
pub(super) use crate::test_support::{real_dir_state, wait_for_image_ready};
use rune::{App, AppSpec, Env, Runtime, el};

use super::*;

pub(super) fn temp_workspace(tag: &str) -> (TestWorkspace, PathBuf, PathBuf) {
    let ws = TestWorkspace::new(&format!("app-{tag}"));
    let left = ws.left.clone();
    let right = ws.right.clone();
    (ws, left, right)
}

pub(super) fn entry_index(pane: &PaneState, name: &str) -> usize {
    pane.entries
        .iter()
        .position(|e| e.name == name)
        .unwrap_or_else(|| panic!("missing entry {name}"))
}

pub(super) fn fixture_entries(base: &str) -> Vec<DirEntry> {
    vec![
        DirEntry::parent_row(PathBuf::from("/Users/demo")),
        DirEntry::from_parts(
            "src".to_owned(),
            PathBuf::from(base).join("src"),
            EntryKind::Directory,
            None,
            "2m ago".to_owned(),
        ),
        DirEntry::from_parts(
            "Cargo.toml".to_owned(),
            PathBuf::from(base).join("Cargo.toml"),
            EntryKind::File,
            Some(342),
            "2m ago".to_owned(),
        ),
        DirEntry::from_parts(
            "Safari.app".to_owned(),
            PathBuf::from(base).join("Safari.app"),
            EntryKind::AppBundle,
            None,
            "1d ago".to_owned(),
        ),
    ]
}

pub(super) fn fixture_state() -> AppState {
    let left = PaneState::with_entries(
        PathBuf::from("/Users/demo/Projects/zeropane"),
        fixture_entries("/Users/demo/Projects/zeropane"),
        1,
    );
    let right = PaneState::with_entries(
        PathBuf::from("/Users/demo/Documents"),
        fixture_entries("/Users/demo/Documents"),
        0,
    );
    AppState::with_panes(
        left,
        right,
        PaneSide::Left,
        Some(PathBuf::from("/Users/demo")),
    )
}

pub(super) fn runtime_with_keys(state: AppState) -> Runtime<AppState> {
    let spec = AppSpec::new("test", (900.0, 600.0), fixture_state, |_, _| el());
    let mut rt = App::new(spec)
        .init(move || state)
        .on_key_capture(AppState::on_key_capture)
        .headless_runtime((900.0, 600.0), Env::new(true, 1.0));
    rt.frame(0.0);
    rt
}

pub(super) fn runtime_with_view(state: AppState) -> Runtime<AppState> {
    let spec = AppSpec::new("test", (1200.0, 760.0), fixture_state, crate::ui::view);
    let mut rt = App::new(spec)
        .init(move || state)
        .on_key_capture(AppState::on_key_capture)
        .headless_runtime((1200.0, 760.0), Env::new(true, 1.0));
    rt.frame(0.0);
    rt
}

pub(super) fn send_key(rt: &mut Runtime<AppState>, key: Key, mods: Mods) {
    rt.key(KeyEvent { key, mods });
    rt.frame(0.0);
}

pub(super) fn assert_key_captured(rt: &mut Runtime<AppState>, key: Key, mods: Mods) {
    rt.update(|s, tx| {
        assert!(
            s.on_key_capture(&KeyEvent { key, mods }, tx),
            "expected key capture"
        );
    });
}

#[test]
fn tab_switches_active_pane_and_preserves_independent_selection() {
    let mut rt = runtime_with_keys(fixture_state());
    assert_eq!(rt.state.active, PaneSide::Left);
    assert_eq!(rt.state.left.selected, 1);
    assert_eq!(rt.state.right.selected, 0);

    send_key(&mut rt, Key::Tab, Mods::default());
    assert_eq!(rt.state.active, PaneSide::Right);

    send_key(&mut rt, Key::Down, Mods::default());
    assert_eq!(rt.state.right.selected, 1);
    assert_eq!(rt.state.left.selected, 1);

    send_key(&mut rt, Key::Tab, Mods::default());
    assert_eq!(rt.state.active, PaneSide::Left);
}

#[test]
fn enter_on_directory_navigates_active_pane_only() {
    let mut rt = runtime_with_keys(fixture_state());
    let right_before = rt.state.right.cwd.clone();

    // Selected index 1 in left pane is "src" directory.
    send_key(&mut rt, Key::Enter, Mods::default());
    assert_eq!(
        rt.state.left.cwd,
        PathBuf::from("/Users/demo/Projects/zeropane/src")
    );
    assert_eq!(rt.state.left.load_state, PaneLoadState::Loading);
    assert_eq!(rt.state.right.cwd, right_before);
    assert_eq!(rt.state.right.load_state, PaneLoadState::Ready);
}

#[test]
fn backspace_and_cmd_up_navigate_to_parent_and_schedule_reselect() {
    let mut rt = runtime_with_keys(fixture_state());

    send_key(&mut rt, Key::Backspace, Mods::default());
    assert_eq!(rt.state.left.cwd, PathBuf::from("/Users/demo/Projects"));
    assert_eq!(
        rt.state.left.pending_select_name.as_deref(),
        Some("zeropane")
    );

    let cmd_mods = Mods {
        cmd: true,
        ..Mods::default()
    };
    send_key(&mut rt, Key::Up, cmd_mods);
    assert_eq!(rt.state.left.cwd, PathBuf::from("/Users/demo"));
    assert_eq!(
        rt.state.left.pending_select_name.as_deref(),
        Some("Projects")
    );
}

#[test]
fn single_and_double_click_select_and_open_directory() {
    let mut rt = runtime_with_keys(fixture_state());
    let t0 = Instant::now();

    rt.update(|state, tx| state.click_row(PaneSide::Right, 1, t0, tx));
    rt.frame(0.0);
    assert_eq!(rt.state.active, PaneSide::Right);
    assert_eq!(rt.state.right.selected, 1);
    assert_eq!(rt.state.right.cwd, PathBuf::from("/Users/demo/Documents"));

    let t1 = t0 + Duration::from_millis(120);
    rt.update(|state, tx| state.click_row(PaneSide::Right, 1, t1, tx));
    rt.frame(0.0);
    assert_eq!(
        rt.state.right.cwd,
        PathBuf::from("/Users/demo/Documents/src")
    );
}

#[test]
fn standard_macos_command_shortcuts_are_not_consumed() {
    let mut rt = runtime_with_keys(fixture_state());
    // Open Quick Look first to confirm shortcuts still pass through in preview mode.
    send_key(&mut rt, Key::Text(" ".to_owned()), Mods::default());
    assert!(rt.state.preview.is_some());

    let cmd_mods = Mods {
        cmd: true,
        ..Mods::default()
    };

    for ch in ['q', 'w', 'm', 'h'] {
        let mut consumed = false;
        rt.update(|state, tx| {
            consumed = state.on_key_capture(
                &KeyEvent {
                    key: Key::Command(ch),
                    mods: cmd_mods,
                },
                tx,
            );
        });
        assert!(!consumed, "expected Cmd+{ch} to pass through to macOS");
    }
}

#[test]
fn stale_async_directory_load_is_ignored() {
    let mut state = fixture_state();
    let first_gen = state
        .left
        .begin_navigation(PathBuf::from("/Users/demo/A"), None);
    let second_gen = state
        .left
        .begin_navigation(PathBuf::from("/Users/demo/B"), None);

    assert!(!state.apply_load_result(PaneSide::Left, first_gen, Ok(Vec::new())));
    assert_eq!(state.left.load_state, PaneLoadState::Loading);

    assert!(state.apply_load_result(
        PaneSide::Left,
        second_gen,
        Ok(fixture_entries("/Users/demo/B"))
    ));
    assert_eq!(state.left.load_state, PaneLoadState::Ready);
}

#[test]
fn cmd_r_and_shift_cmd_r_refresh_panes_and_reload_open_quick_look() {
    let (_root, left, right) = temp_workspace("manual-refresh");
    std::fs::write(left.join("beta.txt"), b"v1").expect("write beta");
    std::fs::write(right.join("right-a.txt"), b"a").expect("write right-a");

    let mut rt = runtime_with_keys(real_dir_state(&left, &right));
    assert_eq!(
        rt.state.left.selected_entry().map(|e| e.name.as_str()),
        Some("beta.txt")
    );

    // Open Quick Look on beta.txt.
    send_key(&mut rt, Key::Text(" ".to_owned()), Mods::default());
    let rev_before = rt.state.preview.as_ref().expect("preview open").revision;

    // Externally add a file before beta.txt in left and a file in right.
    std::fs::write(left.join("alpha.txt"), b"new").expect("write alpha");
    std::fs::write(right.join("right-b.txt"), b"b").expect("write right-b");

    // Cmd+R refreshes left pane only, keeps beta.txt selected despite index shift,
    // and reloads Quick Look preview.
    let cmd = Mods {
        cmd: true,
        ..Mods::default()
    };
    send_key(&mut rt, Key::Command('r'), cmd);
    assert_eq!(rt.state.status_notice.as_deref(), Some("Refreshed"));
    assert!(rt.state.left.entries.iter().any(|e| e.name == "alpha.txt"));
    assert_eq!(
        rt.state.left.selected_entry().map(|e| e.name.as_str()),
        Some("beta.txt")
    );
    assert!(
        rt.state
            .preview
            .as_ref()
            .expect("preview still open")
            .revision
            > rev_before
    );
    assert!(
        !rt.state
            .right
            .entries
            .iter()
            .any(|e| e.name == "right-b.txt")
    );

    // Shift+Cmd+R refreshes both panes.
    let cmd_shift = Mods {
        cmd: true,
        shift: true,
        ..Mods::default()
    };
    send_key(&mut rt, Key::Command('R'), cmd_shift);
    assert_eq!(
        rt.state.status_notice.as_deref(),
        Some("Refreshed both panes")
    );
    assert!(
        rt.state
            .right
            .entries
            .iter()
            .any(|e| e.name == "right-b.txt")
    );
}

#[test]
fn path_jump_opens_submits_directory_and_file_handles_errors_and_cancels() {
    let (root, left, right) = temp_workspace("path-jump");
    let sub = left.join("nested");
    std::fs::create_dir_all(&sub).expect("create nested");
    let note = sub.join("note.txt");
    std::fs::write(&note, b"hello").expect("write note");
    std::fs::write(left.join("dup.txt"), b"l").expect("write left dup");
    std::fs::write(right.join("dup.txt"), b"r").expect("write right dup");

    let mut state = real_dir_state(&left, &right);
    state.home_dir = Some(root.to_path_buf());
    let mut rt = runtime_with_keys(state);

    // Shift+Cmd+G opens path jump prefilled with abbreviated home path and selects all text.
    let cmd_shift = Mods {
        cmd: true,
        shift: true,
        ..Mods::default()
    };
    send_key(&mut rt, Key::Command('g'), cmd_shift);
    assert_eq!(
        rt.state.path_jump.as_ref().map(|j| j.target_pane),
        Some(PaneSide::Left)
    );
    assert_eq!(rt.state.path_jump_edit.text, "~/left");
    assert_eq!(rt.state.path_jump_edit.anchor, 0);
    assert_eq!(rt.state.path_jump_edit.focus, "~/left".len());

    // Submitting an invalid path keeps editor open with text intact and surfaces an error.
    let mut ok = true;
    rt.update(|s, tx| {
        s.path_jump_edit.text = "~/missing-dir".to_owned();
        ok = s.submit_path_jump(tx);
    });
    assert!(!ok);
    assert!(rt.state.path_jump.is_some());
    assert_eq!(rt.state.path_jump_edit.text, "~/missing-dir");
    assert!(
        rt.state
            .path_jump
            .as_ref()
            .and_then(|j| j.error.as_deref())
            .is_some_and(|msg| msg.contains("Path not found"))
    );

    // Submitting a valid tilde directory navigates left pane only and closes editor.
    rt.update(|s, tx| {
        s.path_jump_edit.text = "~/left/nested".to_owned();
        ok = s.submit_path_jump(tx);
    });
    assert!(ok);
    assert!(rt.state.path_jump.is_none());
    assert_eq!(rt.state.left.cwd, sub);
    assert_eq!(rt.state.right.cwd, right);

    // Cmd+L opens path jump again; submitting a file path navigates to parent and selects file.
    let cmd = Mods {
        cmd: true,
        ..Mods::default()
    };
    send_key(&mut rt, Key::Command('l'), cmd);
    assert!(rt.state.path_jump.is_some());
    rt.update(|s, tx| {
        s.path_jump_edit.text = note.display().to_string();
        ok = s.submit_path_jump(tx);
    });
    assert!(ok);
    assert_eq!(rt.state.left.cwd, sub);
    assert_eq!(
        rt.state.left.pending_select_name.as_deref(),
        Some("note.txt")
    );

    // Cancel closes without mutating cwd.
    send_key(&mut rt, Key::Command('l'), cmd);
    assert!(rt.state.path_jump.is_some());
    rt.update(|s, tx| s.cancel_path_jump(tx));
    assert!(rt.state.path_jump.is_none());
    assert_eq!(rt.state.left.cwd, sub);

    // Conflict banner takes precedence over path jump shortcuts and per-pane path clicks.
    let mut rt_conflict = runtime_with_keys(real_dir_state(&left, &right));
    // Select dup.txt (after "nested" dir).
    rt_conflict.state.left.select_by_prefix("dup");
    send_key(&mut rt_conflict, Key::Function(5), Mods::default());
    assert!(rt_conflict.state.pending_conflict.is_some());
    send_key(&mut rt_conflict, Key::Command('l'), cmd);
    assert!(rt_conflict.state.path_jump.is_none());
    rt_conflict.update(|s, tx| s.open_path_jump_for(PaneSide::Right, tx));
    assert!(rt_conflict.state.path_jump.is_none());
    assert_eq!(rt_conflict.state.active, PaneSide::Left);
}

#[test]
fn open_path_jump_for_activates_inactive_pane_and_switches_cleanly() {
    let (root, left, right) = temp_workspace("path-jump-per-pane");
    let mut state = real_dir_state(&left, &right);
    state.home_dir = Some(root.to_path_buf());
    let mut rt = runtime_with_keys(state);
    assert_eq!(rt.state.active, PaneSide::Left);

    // Opening path jump for the inactive right pane activates it and prefills right path.
    rt.update(|s, tx| s.open_path_jump_for(PaneSide::Right, tx));
    assert_eq!(rt.state.active, PaneSide::Right);
    assert_eq!(
        rt.state.path_jump.as_ref().map(|j| j.target_pane),
        Some(PaneSide::Right)
    );
    assert_eq!(rt.state.path_jump_edit.text, "~/right");
    assert_eq!(rt.state.path_jump_edit.anchor, 0);
    assert_eq!(rt.state.path_jump_edit.focus, "~/right".len());

    // Switching active pane cancels open path jump.
    rt.update(|s, _| s.set_active_pane(PaneSide::Left));
    assert_eq!(rt.state.active, PaneSide::Left);
    assert!(rt.state.path_jump.is_none());
    assert!(rt.state.path_jump_edit.text.is_empty());

    // Opening path jump directly on left pane while right was editing replaces cleanly.
    rt.update(|s, tx| s.open_path_jump_for(PaneSide::Right, tx));
    assert_eq!(
        rt.state.path_jump.as_ref().map(|j| j.target_pane),
        Some(PaneSide::Right)
    );
    rt.update(|s, tx| s.open_path_jump_for(PaneSide::Left, tx));
    assert_eq!(rt.state.active, PaneSide::Left);
    assert_eq!(
        rt.state.path_jump.as_ref().map(|j| j.target_pane),
        Some(PaneSide::Left)
    );
    assert_eq!(rt.state.path_jump_edit.text, "~/left");
}

#[test]
fn f2_inline_rename_selection_validation_collision_and_case_only_rename() {
    let (_root, left, right) = temp_workspace("inline-rename");
    std::fs::create_dir_all(left.join("v1.2.3")).expect("create version dir");
    std::fs::create_dir_all(left.join("Notes.app")).expect("create app bundle");
    std::fs::write(left.join("readme.md"), b"hello").expect("write readme");
    std::fs::write(left.join("existing.md"), b"keep").expect("write existing");

    let mut rt = runtime_with_keys(real_dir_state(&left, &right));

    // 1. Parent row (..) ignores F2.
    rt.state.left.select_index(0);
    assert_eq!(
        rt.state.left.selected_entry().map(|e| e.kind),
        Some(EntryKind::Parent)
    );
    send_key(&mut rt, Key::Function(2), Mods::default());
    assert!(rt.state.rename.is_none());

    // 2. Directory selects full name even when it contains dots (v1.2.3).
    assert!(rt.state.left.select_by_prefix("v1.2.3"));
    send_key(&mut rt, Key::Function(2), Mods::default());
    assert_eq!(rt.state.rename_edit.text, "v1.2.3");
    assert_eq!(
        (rt.state.rename_edit.anchor, rt.state.rename_edit.focus),
        (0, 6)
    );
    rt.update(|s, tx| s.cancel_rename(tx));
    assert!(rt.state.rename.is_none());

    // 3. App bundle selects base name before ".app".
    assert!(rt.state.left.select_by_prefix("notes.app"));
    send_key(&mut rt, Key::Function(2), Mods::default());
    assert_eq!(rt.state.rename_edit.text, "Notes.app");
    assert_eq!(
        (rt.state.rename_edit.anchor, rt.state.rename_edit.focus),
        (0, 5)
    );
    rt.update(|s, tx| s.cancel_rename(tx));

    // 4. Regular file selects stem before extension ("readme").
    assert!(rt.state.left.select_by_prefix("readme.md"));
    send_key(&mut rt, Key::Function(2), Mods::default());
    assert_eq!(rt.state.rename_edit.text, "readme.md");
    assert_eq!(
        (rt.state.rename_edit.anchor, rt.state.rename_edit.focus),
        (0, 6)
    );

    // 5. Invalid name keeps editor open with user text intact and surfaces error; editing clears it.
    let mut ok = true;
    rt.update(|s, tx| {
        s.rename_edit.text = "bad/name.md".to_owned();
        ok = s.submit_rename(tx);
    });
    assert!(!ok);
    assert!(rt.state.rename.is_some());
    assert_eq!(rt.state.rename_edit.text, "bad/name.md");
    assert!(
        rt.state
            .rename
            .as_ref()
            .and_then(|r| r.error.as_deref())
            .is_some_and(|msg| msg.contains("'/'"))
    );
    rt.update(|s, _| s.clear_rename_error());
    assert!(
        rt.state
            .rename
            .as_ref()
            .and_then(|r| r.error.as_ref())
            .is_none()
    );

    // 6. Distinct-entry collision keeps editor open and does not overwrite existing.md.
    rt.update(|s, tx| {
        s.rename_edit.text = "existing.md".to_owned();
        ok = s.submit_rename(tx);
    });
    assert!(!ok);
    assert!(rt.state.rename.is_some());
    assert_eq!(
        std::fs::read(left.join("existing.md")).expect("read existing"),
        b"keep"
    );

    // 7. Unchanged name closes editor cleanly as a no-op.
    rt.update(|s, tx| {
        s.rename_edit.text = "readme.md".to_owned();
        ok = s.submit_rename(tx);
    });
    assert!(ok);
    assert!(rt.state.rename.is_none());

    // 8. Case-only rename on APFS succeeds and refreshes pane with updated casing.
    send_key(&mut rt, Key::Function(2), Mods::default());
    rt.update(|s, tx| {
        s.rename_edit.text = "README.md".to_owned();
        ok = s.submit_rename(tx);
    });
    assert!(ok);
    assert!(rt.state.rename.is_none());
    assert_eq!(
        rt.state.left.selected_entry().map(|e| e.name.as_str()),
        Some("README.md")
    );
    assert_eq!(
        rt.state.status_notice.as_deref(),
        Some("Renamed to \"README.md\"")
    );
}

#[test]
fn inline_rename_synchronizes_quick_look_opposite_pane_and_cancel_triggers() {
    let (_root, left, _right) = temp_workspace("inline-rename-sync");
    let docs = left.join("docs");
    let nested = docs.join("sub");
    std::fs::create_dir_all(&nested).expect("create nested docs");
    std::fs::write(nested.join("child.txt"), b"inside").expect("write child");
    std::fs::write(left.join("guide.txt"), b"v1").expect("write guide");

    // Opposite (Right) pane is currently browsing inside left/docs/sub.
    let mut rt = runtime_with_keys(real_dir_state(&left, &nested));

    // 1. Renaming docs -> manual rewrites Right pane's cwd to .../manual/sub and refreshes.
    assert!(rt.state.left.select_by_prefix("docs"));
    send_key(&mut rt, Key::Function(2), Mods::default());
    let mut ok = false;
    rt.update(|s, tx| {
        s.rename_edit.text = "manual".to_owned();
        ok = s.submit_rename(tx);
    });
    assert!(ok);
    assert_eq!(rt.state.right.cwd, left.join("manual").join("sub"));
    assert!(rt.state.right.entries.iter().any(|e| e.name == "child.txt"));

    // 2. Renaming a file while Quick Look is open reloads Quick Look for the new path.
    assert!(rt.state.left.select_by_prefix("guide.txt"));
    send_key(&mut rt, Key::Text(" ".to_owned()), Mods::default());
    assert_eq!(
        rt.state.preview.as_ref().map(|p| p.entry_name.as_str()),
        Some("guide.txt")
    );
    send_key(&mut rt, Key::Function(2), Mods::default());
    rt.update(|s, tx| {
        s.rename_edit.text = "handbook.txt".to_owned();
        ok = s.submit_rename(tx);
    });
    assert!(ok);
    assert_eq!(
        rt.state.left.selected_entry().map(|e| e.name.as_str()),
        Some("handbook.txt")
    );
    assert_eq!(
        rt.state.preview.as_ref().map(|p| p.entry_name.as_str()),
        Some("handbook.txt")
    );
    assert_eq!(
        rt.state
            .preview
            .as_ref()
            .and_then(|p| p.source_path.as_local_path()),
        Some(left.join("handbook.txt").as_path())
    );

    // 3. Switching panes, clicking another row, or opening path jump cancels inline rename.
    send_key(&mut rt, Key::Function(2), Mods::default());
    assert!(rt.state.rename.is_some());
    rt.update(|s, tx| s.open_path_jump(tx));
    assert!(rt.state.rename.is_none());
    assert!(rt.state.path_jump.is_some());

    // Opening rename cancels path jump.
    rt.update(|s, tx| {
        assert!(s.start_rename(tx));
    });
    assert!(rt.state.path_jump.is_none());
    assert!(rt.state.rename.is_some());

    // Clicking another row cancels rename.
    rt.update(|s, tx| s.click_row(PaneSide::Left, 0, Instant::now(), tx));
    assert!(rt.state.rename.is_none());

    // Conflict banner blocks F2.
    std::fs::write(left.join("manual/sub/handbook.txt"), b"dup").expect("write dup");
    assert!(rt.state.left.select_by_prefix("handbook.txt"));
    send_key(&mut rt, Key::Function(5), Mods::default());
    assert!(rt.state.pending_conflict.is_some());
    send_key(&mut rt, Key::Function(2), Mods::default());
    assert!(rt.state.rename.is_none());
}

#[test]
fn new_folder_creates_directory_handles_validation_hidden_dotfiles_and_cancellation() {
    let (_root, left, right) = temp_workspace("new-folder");
    std::fs::write(left.join("existing.txt"), b"hello").expect("write existing");

    let mut rt = runtime_with_keys(real_dir_state(&left, &right));

    // 1. Shift+Cmd+N opens new folder editor with unique default name selected.
    let cmd_shift = Mods {
        cmd: true,
        shift: true,
        ..Mods::default()
    };
    send_key(&mut rt, Key::Command('n'), cmd_shift);
    assert!(rt.state.new_folder.is_some());
    assert_eq!(rt.state.new_folder_edit.text, "untitled folder");
    assert_eq!(rt.state.new_folder_edit.anchor, 0);
    assert_eq!(rt.state.new_folder_edit.focus, "untitled folder".len());

    // Validation errors keep the editor open with user text intact.
    let mut ok = true;
    rt.update(|s, tx| {
        s.new_folder_edit.text = "bad/name".to_owned();
        ok = s.submit_new_folder(tx);
    });
    assert!(!ok);
    assert!(rt.state.new_folder.is_some());
    assert_eq!(rt.state.new_folder_edit.text, "bad/name");
    assert!(
        rt.state
            .new_folder
            .as_ref()
            .and_then(|m| m.error.as_deref())
            .is_some_and(|e| e.contains('/'))
    );

    // Editing clears the error notice.
    rt.update(|s, _| s.clear_new_folder_error());
    assert!(
        rt.state
            .new_folder
            .as_ref()
            .is_some_and(|m| m.error.is_none())
    );

    // Collision with existing entry keeps editor open.
    rt.update(|s, tx| {
        s.new_folder_edit.text = "existing.txt".to_owned();
        ok = s.submit_new_folder(tx);
    });
    assert!(!ok);
    assert!(rt.state.new_folder.is_some());
    assert!(
        rt.state
            .new_folder
            .as_ref()
            .and_then(|m| m.error.as_deref())
            .is_some_and(|e| e.contains("already exists"))
    );

    // Submitting default name creates directory on disk and selects it in active pane.
    rt.update(|s, tx| {
        s.new_folder_edit.text = "untitled folder".to_owned();
        ok = s.submit_new_folder(tx);
    });
    assert!(ok);
    assert!(rt.state.new_folder.is_none());
    assert!(left.join("untitled folder").is_dir());
    assert_eq!(
        rt.state.left.selected_entry().map(|e| e.name.as_str()),
        Some("untitled folder")
    );
    assert_eq!(
        rt.state.status_notice.as_deref(),
        Some("Created folder \"untitled folder\"")
    );

    // 2. Pressing F7 now prefills "untitled folder 2" and Escape/cancel closes cleanly.
    send_key(&mut rt, Key::Function(7), Mods::default());
    assert_eq!(rt.state.new_folder_edit.text, "untitled folder 2");
    rt.update(|s, tx| s.cancel_new_folder(tx));
    assert!(rt.state.new_folder.is_none());

    // 3. Creating a dotfile folder while hidden files are off succeeds and warns clearly.
    send_key(&mut rt, Key::Command('.'), cmd_shift);
    assert!(!rt.state.show_hidden);
    send_key(&mut rt, Key::Function(7), Mods::default());
    rt.update(|s, tx| {
        s.new_folder_edit.text = ".config".to_owned();
        ok = s.submit_new_folder(tx);
    });
    assert!(ok);
    assert!(left.join(".config").is_dir());
    assert!(rt.state.left.entries.iter().all(|e| e.name != ".config"));
    assert!(
        rt.state
            .status_notice
            .as_deref()
            .is_some_and(|m| m.contains(".config") && m.contains("hidden"))
    );

    // 4. Mutual exclusion & error-state guard.
    send_key(&mut rt, Key::Function(7), Mods::default());
    assert!(rt.state.new_folder.is_some());
    rt.update(|s, tx| s.open_path_jump(tx));
    assert!(rt.state.new_folder.is_none());
    assert!(rt.state.path_jump.is_some());
    rt.update(|s, tx| {
        assert!(s.start_new_folder(tx));
    });
    assert!(rt.state.path_jump.is_none());
    assert!(rt.state.new_folder.is_some());
    rt.update(|s, tx| s.click_row(PaneSide::Left, 0, Instant::now(), tx));
    assert!(rt.state.new_folder.is_none());

    // Pane in error state cannot open new folder bar.
    rt.state.left.load_state = PaneLoadState::Error("Permission denied".to_owned());
    send_key(&mut rt, Key::Function(7), Mods::default());
    assert!(rt.state.new_folder.is_none());
}

#[test]
fn new_file_creates_empty_file_handles_validation_hidden_dotfiles_undo_fsevents_and_f4_flow() {
    use crate::editor::{EditorPreference, KnownEditor};

    let (_root, left, right) = temp_workspace("new-file");
    std::fs::write(left.join("existing.txt"), b"hello").expect("write existing");

    let mut rt = runtime_with_keys(real_dir_state(&left, &right));
    rt.state.editor_app = Some(EditorPreference::Known(KnownEditor::Zed));

    // 1. Option+Cmd+N opens new file editor starting empty, blocking drag initiation and
    // deferring FSEvents refreshes while open.
    let cmd_alt = Mods::CMD | Mods::ALT;
    send_key(&mut rt, Key::Text("n".into()), cmd_alt);
    assert!(rt.state.new_file.is_some());
    assert!(rt.state.new_file_edit.text.is_empty());
    assert!(!rt.state.can_start_file_drag());

    // External file creation while new-file bar is active defers refresh until closed.
    std::fs::write(left.join("external.txt"), b"ext").expect("write external");
    rt.update(|s, tx| {
        assert!(!s.handle_fs_watch_event(true, false, tx));
    });
    assert!(
        rt.state
            .left
            .entries
            .iter()
            .all(|e| e.name != "external.txt")
    );

    // Validation error retains input text and keeps bar open; clear_new_file_error clears it.
    let mut ok = true;
    rt.update(|s, tx| {
        s.new_file_edit.text = "bad/name.md".to_owned();
        ok = s.submit_new_file(tx);
    });
    assert!(!ok);
    assert!(rt.state.new_file.is_some());
    assert_eq!(rt.state.new_file_edit.text, "bad/name.md");
    assert!(
        rt.state
            .new_file
            .as_ref()
            .and_then(|m| m.error.as_deref())
            .is_some_and(|e| e.contains('/'))
    );
    rt.update(|s, _| s.clear_new_file_error());
    assert!(
        rt.state
            .new_file
            .as_ref()
            .is_some_and(|m| m.error.is_none())
    );

    // Collision error keeps bar open.
    rt.update(|s, tx| {
        s.new_file_edit.text = "existing.txt".to_owned();
        ok = s.submit_new_file(tx);
    });
    assert!(!ok);
    assert!(rt.state.new_file.is_some());
    assert!(
        rt.state
            .new_file
            .as_ref()
            .and_then(|m| m.error.as_deref())
            .is_some_and(|e| e.contains("already exists"))
    );

    // Cancel flushes deferred FSEvents refresh cleanly!
    rt.update(|s, tx| s.cancel_new_file(tx));
    assert!(rt.state.new_file.is_none());
    assert!(
        rt.state
            .left
            .entries
            .iter()
            .any(|e| e.name == "external.txt")
    );

    // 2. Shift+F4 opens new file editor; submitting creates 0-byte file, auto-selects it, records
    // UndoEntry::CreateFile, and enables immediate F4 external editor launch!
    send_key(&mut rt, Key::Function(4), Mods::SHIFT);
    assert!(rt.state.new_file.is_some());
    assert!(rt.state.new_file_edit.text.is_empty());
    rt.update(|s, tx| {
        s.new_file_edit.text = "notes.md".to_owned();
        ok = s.submit_new_file(tx);
    });
    assert!(ok);
    assert!(rt.state.new_file.is_none());
    let created_path = left.join("notes.md");
    assert!(created_path.is_file());
    assert_eq!(std::fs::metadata(&created_path).expect("meta").len(), 0);
    assert_eq!(
        rt.state.left.selected_entry().map(|e| e.name.as_str()),
        Some("notes.md")
    );
    assert_eq!(
        rt.state.status_notice.as_deref(),
        Some("Created file \"notes.md\"")
    );
    assert_eq!(
        rt.state.undo_stack.back(),
        Some(&crate::ops::UndoEntry::CreateFile {
            path: created_path.clone()
        })
    );

    // End-to-end: pressing F4 right after creation launches the newly auto-selected file in Zed.
    send_key(&mut rt, Key::Function(4), Mods::NONE);
    assert_eq!(
        rt.state.last_editor_launch,
        Some((
            EditorPreference::Known(KnownEditor::Zed),
            vec![created_path.clone()]
        ))
    );

    // Undo removes the 0-byte file, Redo recreates it, and non-empty file refuses Undo safely.
    send_key(&mut rt, Key::Command('z'), Mods::CMD);
    assert!(!created_path.exists());
    send_key(&mut rt, Key::Command('z'), Mods::CMD | Mods::SHIFT);
    assert!(created_path.is_file());
    std::fs::write(&created_path, b"user content").expect("edit file");
    send_key(&mut rt, Key::Command('z'), Mods::CMD);
    assert_eq!(
        std::fs::read(&created_path).expect("preserved"),
        b"user content"
    );
    assert!(
        rt.state
            .status_notice
            .as_deref()
            .is_some_and(|n| n.contains("not empty"))
    );

    // 3. Creating a dotfile while hidden files are off succeeds with hidden-file notice.
    send_key(&mut rt, Key::Command('.'), Mods::CMD | Mods::SHIFT);
    assert!(!rt.state.show_hidden);
    send_key(&mut rt, Key::Function(4), Mods::SHIFT);
    rt.update(|s, tx| {
        s.new_file_edit.text = ".env".to_owned();
        ok = s.submit_new_file(tx);
    });
    assert!(ok);
    assert!(left.join(".env").is_file());
    assert!(rt.state.left.entries.iter().all(|e| e.name != ".env"));
    assert_eq!(
        rt.state.status_notice.as_deref(),
        Some("Created \".env\" (hidden — press ⇧⌘. to show)")
    );

    // 4. Mutual exclusion with new_folder, pane switch, row click, and pane/parent context menus.
    send_key(&mut rt, Key::Function(4), Mods::SHIFT);
    assert!(rt.state.new_file.is_some());
    rt.update(|s, tx| {
        assert!(s.start_new_folder(tx));
    });
    assert!(rt.state.new_file.is_none());
    assert!(rt.state.new_folder.is_some());
    rt.update(|s, tx| {
        assert!(s.start_new_file(tx));
    });
    assert!(rt.state.new_folder.is_none());
    assert!(rt.state.new_file.is_some());
    rt.update(|s, tx| s.switch_active_pane(tx));
    assert!(rt.state.new_file.is_none());

    // Context menu on writable pane background and `..` exposes `New File…`.
    assert!(
        rt.state
            .build_pane_context_menu_with_clipboard(PaneSide::Left, 0, false)
            .find("new-file")
            .is_some_and(|i| i.title() == "New File…" && i.is_enabled())
    );
    assert!(
        rt.state
            .build_parent_context_menu(PaneSide::Left)
            .find("new-file")
            .is_some_and(|i| i.title() == "New File…" && i.is_enabled())
    );
    rt.update(|s, tx| s.handle_context_menu_action(PaneSide::Left, "new-file", tx));
    assert!(rt.state.new_file.is_some());
    rt.update(|s, tx| s.click_row(PaneSide::Left, 0, Instant::now(), tx));
    assert!(rt.state.new_file.is_none());
}

#[test]
fn toggle_show_hidden_and_per_pane_sorting_shortcuts_work_independently() {
    use crate::fs::SortSpec;

    let (_root, left, right) = temp_workspace("hidden-sort");
    std::fs::write(left.join(".env"), b"SECRET=1").expect("write .env");
    std::fs::write(left.join("small.txt"), b"a").expect("write small");
    std::fs::write(left.join("large.bin"), vec![0u8; 4096]).expect("write large");
    std::fs::write(right.join(".hidden"), b"h").expect("write .hidden");
    std::fs::write(right.join("alpha.txt"), b"123").expect("write alpha");
    std::fs::write(right.join("zeta.txt"), b"1234567890").expect("write zeta");

    let mut rt = runtime_with_keys(real_dir_state(&left, &right));

    // Dotfiles are visible by default.
    assert!(rt.state.show_hidden);
    assert!(rt.state.left.entries.iter().any(|e| e.name == ".env"));
    assert!(rt.state.right.entries.iter().any(|e| e.name == ".hidden"));

    // Select ".env" and open Quick Look, then toggle hidden files off via shifted ">".
    assert!(rt.state.left.select_by_prefix(".env"));
    send_key(&mut rt, Key::Text(" ".to_owned()), Mods::default());
    assert_eq!(
        rt.state.preview.as_ref().map(|p| p.entry_name.as_str()),
        Some(".env")
    );

    let cmd_shift = Mods {
        cmd: true,
        shift: true,
        ..Mods::default()
    };
    send_key(&mut rt, Key::Text(">".to_owned()), cmd_shift);
    assert!(!rt.state.show_hidden);
    assert!(rt.state.left.entries.iter().all(|e| e.name != ".env"));
    assert!(rt.state.right.entries.iter().all(|e| e.name != ".hidden"));
    // Quick Look synchronized to the newly clamped visible selection.
    assert_ne!(
        rt.state.preview.as_ref().map(|p| p.entry_name.as_str()),
        Some(".env")
    );

    // Toggle back on via Key::Command('.').
    send_key(&mut rt, Key::Command('.'), cmd_shift);
    assert!(rt.state.show_hidden);
    assert!(rt.state.left.entries.iter().any(|e| e.name == ".env"));
    assert!(rt.state.right.entries.iter().any(|e| e.name == ".hidden"));

    // Close Quick Look, then sort Left pane by Size (Ctrl+Cmd+2) -> Descending.
    send_key(&mut rt, Key::Text(" ".to_owned()), Mods::default());
    let cmd_ctrl = Mods {
        cmd: true,
        ctrl: true,
        ..Mods::default()
    };
    send_key(&mut rt, Key::Text("2".to_owned()), cmd_ctrl);
    assert_eq!(
        rt.state.left.sort,
        SortSpec::new(SortColumn::Size, SortDirection::Descending)
    );
    // Right pane sort stays independent (default Name ascending).
    assert_eq!(rt.state.right.sort, SortSpec::default());
    let left_files: Vec<&str> = rt
        .state
        .left
        .entries
        .iter()
        .filter(|e| e.kind == EntryKind::File)
        .map(|e| e.name.as_str())
        .collect();
    assert_eq!(left_files[0], "large.bin");

    // Pressing Ctrl+Cmd+2 again reverses Left pane to Size ascending.
    send_key(&mut rt, Key::Text("2".to_owned()), cmd_ctrl);
    assert_eq!(
        rt.state.left.sort,
        SortSpec::new(SortColumn::Size, SortDirection::Ascending)
    );

    // Switch to Name (Ctrl+Cmd+1) -> Ascending; Modified (Ctrl+Cmd+3) -> Descending.
    send_key(&mut rt, Key::Text("1".to_owned()), cmd_ctrl);
    assert_eq!(
        rt.state.left.sort,
        SortSpec::new(SortColumn::Name, SortDirection::Ascending)
    );
    send_key(&mut rt, Key::Text("3".to_owned()), cmd_ctrl);
    assert_eq!(
        rt.state.left.sort,
        SortSpec::new(SortColumn::Modified, SortDirection::Descending)
    );
    assert_eq!(rt.state.right.sort, SortSpec::default());
}

#[test]
fn multi_selection_keyboard_and_pointer_routing_and_text_input_cmd_a() {
    let (_root, left, right) = temp_workspace("multi-select-nav");
    std::fs::write(left.join("a.txt"), b"alpha").expect("write a");
    std::fs::write(left.join("b.txt"), b"beta").expect("write b");
    std::fs::write(left.join("c.txt"), b"gamma").expect("write c");
    std::fs::write(right.join("r1.txt"), b"r1").expect("write r1");
    std::fs::write(right.join("r2.txt"), b"r2").expect("write r2");

    let mut rt = runtime_with_keys(real_dir_state(&left, &right));
    assert!(rt.state.left.select_by_prefix("a.txt"));

    // Open Quick Look, then Shift+Down extends selection and updates Quick Look to focused row.
    send_key(&mut rt, Key::Text(" ".to_owned()), Mods::default());
    assert_eq!(
        rt.state.preview.as_ref().map(|p| p.entry_name.as_str()),
        Some("a.txt")
    );

    let shift = Mods {
        shift: true,
        ..Mods::default()
    };
    send_key(&mut rt, Key::Down, shift);
    assert_eq!(
        rt.state
            .left
            .action_targets()
            .into_iter()
            .map(|e| e.name)
            .collect::<Vec<_>>(),
        vec!["a.txt", "b.txt"]
    );
    assert_eq!(
        rt.state.preview.as_ref().map(|p| p.entry_name.as_str()),
        Some("b.txt")
    );

    // First Escape closes Quick Look while preserving multi-selection; second clears selection.
    send_key(&mut rt, Key::Escape, Mods::default());
    assert!(rt.state.preview.is_none());
    assert!(rt.state.left.has_multi_selection());
    send_key(&mut rt, Key::Escape, Mods::default());
    assert!(!rt.state.left.has_multi_selection());

    // Cmd+A selects all visible non-parent entries.
    let cmd = Mods {
        cmd: true,
        ..Mods::default()
    };
    send_key(&mut rt, Key::Command('a'), cmd);
    assert_eq!(rt.state.left.action_targets().len(), 3);
    assert!(!rt.state.left.is_row_selected(0));

    // Cmd+Click on right pane activates right pane and preserves left pane's selection.
    rt.update(|s, tx| s.cmd_click_row(PaneSide::Right, 1, tx));
    assert_eq!(rt.state.active, PaneSide::Right);
    assert_eq!(rt.state.left.action_targets().len(), 3);
    rt.update(|s, tx| s.shift_click_row(PaneSide::Right, 2, tx));
    assert_eq!(rt.state.right.action_targets().len(), 2);

    // When a text input is focused, Cmd+A must NOT alter pane selection.
    rt.update(|s, _| {
        let _ = s.pane_mut(PaneSide::Right).clear_selection();
    });
    assert!(!rt.state.right.has_multi_selection());
    let mut rt_input = runtime_with_view(real_dir_state(&left, &right));
    rt_input.update(|s, tx| s.open_path_jump(tx));
    rt_input.frame(0.0);
    // Move text caret to end first, then Cmd+A selects the input text without selecting pane rows.
    send_key(&mut rt_input, Key::Right, Mods::default());
    send_key(&mut rt_input, Key::Command('a'), cmd);
    assert!(!rt_input.state.left.has_multi_selection());
    assert_eq!(rt_input.state.path_jump_edit.anchor, 0);
    assert_eq!(
        rt_input.state.path_jump_edit.focus,
        rt_input.state.path_jump_edit.text.len()
    );
}

#[test]
fn history_shortcuts_navigate_independently_and_restore_selection_and_recover_errors() {
    let (root, dir_a, right_dir) = temp_workspace("history-nav");
    let dir_b = root.join("dir_b");
    let dir_c = root.join("dir_c");
    std::fs::create_dir(&dir_b).expect("create dir_b");
    std::fs::create_dir(&dir_c).expect("create dir_c");
    std::fs::write(dir_a.join("alpha.txt"), "a").expect("write alpha");
    std::fs::write(dir_a.join("beta.txt"), "b").expect("write beta");
    std::fs::write(dir_b.join("gamma.txt"), "g").expect("write gamma");
    std::fs::write(dir_c.join("delta.txt"), "d").expect("write delta");
    std::fs::write(right_dir.join("stay.txt"), "s").expect("write stay");

    let mut rt = runtime_with_keys(real_dir_state(&dir_a, &right_dir));
    // Select beta.txt (index 2) in dir_a.
    let _ = rt.state.left.select_index(2);
    assert_eq!(
        rt.state.left.selected_entry().map(|e| e.name.as_str()),
        Some("beta.txt")
    );

    // Navigate left: dir_a -> dir_b -> dir_c.
    rt.state.navigate_pane(PaneSide::Left, dir_b.clone(), None);
    let gen_b = rt.state.left.load_gen;
    let entries_b = fs::read_directory_entries(&dir_b, SystemTime::now()).expect("read b");
    assert!(
        rt.state
            .apply_load_result(PaneSide::Left, gen_b, Ok(entries_b))
    );
    let _ = rt.state.left.select_index(1); // gamma.txt

    rt.state.navigate_pane(PaneSide::Left, dir_c.clone(), None);
    let gen_c = rt.state.left.load_gen;
    let entries_c = fs::read_directory_entries(&dir_c, SystemTime::now()).expect("read c");
    assert!(
        rt.state
            .apply_load_result(PaneSide::Left, gen_c, Ok(entries_c))
    );

    assert!(rt.state.left.can_go_back());
    assert!(!rt.state.left.can_go_forward());
    assert!(!rt.state.right.can_go_back());

    // Cmd+[ goes back to dir_b and schedules gamma.txt selection.
    rt.update(|s, tx| {
        assert!(s.on_key_capture(
            &KeyEvent {
                key: Key::Command('['),
                mods: rune::Mods::CMD,
            },
            tx,
        ));
    });
    assert_eq!(rt.state.left.cwd, dir_b);
    assert_eq!(
        rt.state.left.pending_select_name.as_deref(),
        Some("gamma.txt")
    );
    let gen_back1 = rt.state.left.load_gen;
    let entries_b2 = fs::read_directory_entries(&dir_b, SystemTime::now()).expect("read b2");
    assert!(
        rt.state
            .apply_load_result(PaneSide::Left, gen_back1, Ok(entries_b2))
    );
    assert_eq!(
        rt.state.left.selected_entry().map(|e| e.name.as_str()),
        Some("gamma.txt")
    );
    assert!(rt.state.left.can_go_forward());

    // Cmd+[ again returns to dir_a and restores beta.txt; right pane stays untouched.
    rt.update(|s, tx| {
        assert!(s.go_back(PaneSide::Left, tx));
    });
    assert_eq!(rt.state.left.cwd, dir_a);
    assert_eq!(
        rt.state.left.pending_select_name.as_deref(),
        Some("beta.txt")
    );
    assert_eq!(rt.state.right.cwd, right_dir);
    assert!(!rt.state.left.can_go_back());

    // No-op at stack bound.
    rt.update(|s, tx| {
        assert!(!s.go_back(PaneSide::Left, tx));
    });

    // Cmd+] goes forward to dir_b.
    rt.update(|s, tx| {
        assert!(s.on_key_capture(
            &KeyEvent {
                key: Key::Command(']'),
                mods: rune::Mods::CMD,
            },
            tx,
        ));
    });
    assert_eq!(rt.state.left.cwd, dir_b);

    // Deleting dir_c externally and going forward surfaces non-crashing Error while Back works.
    std::fs::remove_dir_all(&dir_c).expect("remove dir_c");
    rt.update(|s, tx| {
        assert!(s.go_forward(PaneSide::Left, tx));
    });
    assert_eq!(rt.state.left.cwd, dir_c);
    let gen_missing = rt.state.left.load_gen;
    let err_res = fs::read_directory_entries(&dir_c, SystemTime::now());
    assert!(err_res.is_err());
    assert!(
        rt.state
            .apply_load_result(PaneSide::Left, gen_missing, err_res)
    );
    assert!(matches!(rt.state.left.load_state, PaneLoadState::Error(_)));
    rt.update(|s, tx| {
        assert!(s.go_back(PaneSide::Left, tx));
    });
    assert_eq!(rt.state.left.cwd, dir_b);
}

#[test]
fn quick_filter_keyboard_flow_esc_priority_pane_switch_and_quick_look() {
    let (_root, left, right) = temp_workspace("quick-filter-flow");
    let sub_dir = left.join("docs_sub");
    std::fs::create_dir_all(&sub_dir).expect("create sub dir");
    std::fs::write(sub_dir.join("inside.txt"), "inside\n").expect("write inside");
    std::fs::write(left.join("alpha.rs"), "fn alpha() {}\n").expect("write alpha");
    std::fs::write(left.join("beta.rs"), "fn beta() {}\n").expect("write beta");
    std::fs::write(left.join("notes.md"), "# notes\n").expect("write notes");
    std::fs::write(right.join("other.txt"), "hello\n").expect("write other");

    let mut rt = runtime_with_keys(real_dir_state(&left, &right));
    let _ = rt.state.left.select_index(0); // `..`

    // Cmd+F opens quick filter on active pane.
    rt.update(|s, tx| {
        assert!(s.on_key_capture(
            &KeyEvent {
                key: Key::Command('f'),
                mods: rune::Mods::CMD,
            },
            tx,
        ));
    });
    assert!(rt.state.left.filter_open);

    // Live typing "rs" narrows entries to `..`, alpha.rs, beta.rs and jumps cursor to alpha.rs.
    rt.update(|s, tx| {
        s.left_filter_edit = TextEdit::new("rs".to_owned());
        s.update_filter_query(PaneSide::Left, tx);
    });
    let names: Vec<&str> = rt
        .state
        .left
        .entries
        .iter()
        .map(|e| e.name.as_str())
        .collect();
    assert_eq!(names, vec!["..", "alpha.rs", "beta.rs"]);
    assert_eq!(
        rt.state.left.selected_entry().map(|e| e.name.as_str()),
        Some("alpha.rs")
    );

    // Down arrow in filter input moves selection to beta.rs.
    rt.update(|s, tx| {
        assert!(s.handle_filter_input_key(
            PaneSide::Left,
            &KeyEvent {
                key: Key::Down,
                mods: rune::Mods::NONE,
            },
            tx,
        ));
    });
    assert_eq!(
        rt.state.left.selected_entry().map(|e| e.name.as_str()),
        Some("beta.rs")
    );

    // Shift+Return blurs focus back to the filtered list without opening beta.rs.
    rt.update(|s, tx| {
        assert!(s.handle_filter_input_key(
            PaneSide::Left,
            &KeyEvent {
                key: Key::Enter,
                mods: rune::Mods::SHIFT,
            },
            tx,
        ));
    });
    assert!(rt.state.left.has_active_filter());

    // Space opens Quick Look on filtered entry, Cmd+A selects only filtered real entries.
    rt.update(|s, tx| s.toggle_preview(tx));
    assert_eq!(
        rt.state.preview.as_ref().map(|p| p.entry_name.as_str()),
        Some("beta.rs")
    );
    rt.update(|s, tx| s.select_all_active(tx));
    assert_eq!(rt.state.left.action_targets().len(), 2);

    // Esc priority: 1) closes Quick Look, 2) clears multi-selection, 3) clears quick filter.
    rt.update(|s, tx| {
        assert!(s.on_key_capture(
            &KeyEvent {
                key: Key::Escape,
                mods: rune::Mods::NONE,
            },
            tx,
        ));
    });
    assert!(rt.state.preview.is_none());
    assert!(rt.state.left.has_multi_selection());
    assert!(rt.state.left.has_active_filter());

    rt.update(|s, tx| {
        assert!(s.on_key_capture(
            &KeyEvent {
                key: Key::Escape,
                mods: rune::Mods::NONE,
            },
            tx,
        ));
    });
    assert!(!rt.state.left.has_multi_selection());
    assert!(rt.state.left.has_active_filter());

    // Switching panes preserves non-empty filter on Left; opening empty filter on Right and
    // switching back auto-closes the empty filter bar on Right.
    rt.update(|s, tx| s.switch_active_pane(tx));
    assert_eq!(rt.state.active, PaneSide::Right);
    assert!(rt.state.left.has_active_filter());
    rt.update(|s, tx| {
        assert!(s.open_quick_filter(tx));
    });
    assert!(rt.state.right.filter_open);
    rt.update(|s, tx| s.switch_active_pane(tx));
    assert_eq!(rt.state.active, PaneSide::Left);
    assert!(!rt.state.right.filter_open);
    assert!(rt.state.left.has_active_filter());

    // Third Esc on Left clears the quick filter and restores all 4 real items in memory.
    rt.update(|s, tx| {
        assert!(s.on_key_capture(
            &KeyEvent {
                key: Key::Escape,
                mods: rune::Mods::NONE,
            },
            tx,
        ));
    });
    assert!(!rt.state.left.has_active_filter());
    assert!(!rt.state.left.filter_open);
    assert_eq!(rt.state.left.item_count(), 4);

    // Return on zero-match query blurs safely without navigating up to `..`.
    rt.update(|s, tx| {
        assert!(s.open_quick_filter(tx));
        s.left_filter_edit = TextEdit::new("zzzz-no-match".to_owned());
        s.update_filter_query(PaneSide::Left, tx);
        s.submit_quick_filter(PaneSide::Left, tx);
    });
    assert_eq!(rt.state.left.cwd, left);
    assert!(rt.state.left.has_active_filter());

    // Filtering to a folder and pressing Return enters the folder immediately in one press
    // and clears the quick filter.
    rt.update(|s, tx| {
        assert!(s.open_quick_filter(tx));
        s.left_filter_edit = TextEdit::new("docs".to_owned());
        s.update_filter_query(PaneSide::Left, tx);
        assert_eq!(
            s.left.selected_entry().map(|e| e.name.as_str()),
            Some("docs_sub")
        );
        s.submit_quick_filter(PaneSide::Left, tx);
    });
    assert_eq!(rt.state.left.cwd, sub_dir);
    assert!(!rt.state.left.has_active_filter());
    assert!(!rt.state.left.filter_open);
}

#[test]
fn bookmarks_toggle_and_finder_quick_access_shortcuts() {
    let (root, left, right) = temp_workspace("bookmarks-shortcuts");
    let fake_home = root.join("home");
    let desktop = fake_home.join("Desktop");
    let documents = fake_home.join("Documents");
    let downloads = fake_home.join("Downloads");
    std::fs::create_dir_all(&desktop).expect("create desktop");
    std::fs::create_dir_all(&documents).expect("create documents");
    std::fs::create_dir_all(&downloads).expect("create downloads");

    let mut state = real_dir_state(&left, &right);
    state.home_dir = Some(fake_home.clone());
    let mut rt = runtime_with_keys(state);

    // Cmd+D adds active pane directory to bookmarks, second Cmd+D removes it (no duplicates).
    assert_key_captured(&mut rt, Key::Command('d'), Mods::CMD);
    assert_eq!(rt.state.bookmarks, vec![Location::Local(left)]);
    assert!(rt.state.is_active_dir_bookmarked());

    assert_key_captured(&mut rt, Key::Command('d'), Mods::CMD);
    assert!(rt.state.bookmarks.is_empty());

    // Finder shortcuts jump active pane directly without affecting right pane.
    assert_key_captured(&mut rt, Key::Command('d'), Mods::CMD | Mods::SHIFT);
    assert_eq!(rt.state.left.cwd, desktop);
    assert_eq!(rt.state.right.cwd, right);

    assert_key_captured(&mut rt, Key::Command('l'), Mods::CMD | Mods::ALT);
    assert_eq!(rt.state.left.cwd, downloads);

    assert_key_captured(&mut rt, Key::Command('o'), Mods::CMD | Mods::SHIFT);
    assert_eq!(rt.state.left.cwd, documents);

    assert_key_captured(&mut rt, Key::Command('h'), Mods::CMD | Mods::SHIFT);
    assert_eq!(rt.state.left.cwd, fake_home);
}

#[test]
fn is_active_dir_bookmarked_matches_symlink_alias_via_cached_canonical_paths() {
    let (root, left, right) = temp_workspace("bookmarks-symlink-cache");
    let alias = root.join("left-link");
    std::os::unix::fs::symlink(&left, &alias).expect("create symlink alias");

    let state = real_dir_state(&left, &right);
    let mut rt = runtime_with_keys(state);

    // Bookmark the real directory, then navigate to its symlink alias.
    assert_key_captured(&mut rt, Key::Command('d'), Mods::CMD);
    assert!(rt.state.is_active_dir_bookmarked());

    rt.update(|s, _tx| {
        s.navigate_pane(PaneSide::Left, alias.clone(), None);
        let gen_id = s.left.load_gen;
        let listing = fs::read_directory_listing(&alias, SystemTime::now());
        assert!(s.apply_listing_result(PaneSide::Left, gen_id, listing));
    });
    assert_eq!(rt.state.left.cwd, alias);
    assert!(rt.state.is_active_dir_bookmarked());

    // Toggling again from the symlink alias removes the matching bookmark.
    assert_key_captured(&mut rt, Key::Command('d'), Mods::CMD);
    assert!(rt.state.bookmarks.is_empty());
    assert!(!rt.state.is_active_dir_bookmarked());
}

#[test]
fn bookmarks_popover_keyboard_jump_delete_and_escape() {
    let (root, left, right) = temp_workspace("bookmarks-popover-keys");
    let fake_home = root.join("home");
    let desktop = fake_home.join("Desktop");
    let proj = root.join("proj");
    std::fs::create_dir_all(&desktop).expect("create desktop");
    std::fs::create_dir_all(&proj).expect("create proj");

    let mut state = real_dir_state(&left, &right);
    state.home_dir = Some(fake_home.clone());
    state.bookmarks.push(Location::Local(left));
    state.bookmarks.push(Location::Local(proj.clone()));
    let mut rt = runtime_with_keys(state);

    // Cmd+B opens Bookmarks popover; digit '2' jumps immediately to 2nd item (Desktop) and closes.
    assert_key_captured(&mut rt, Key::Command('b'), Mods::CMD);
    assert!(rt.state.bookmarks_popover.is_some());
    assert_key_captured(&mut rt, Key::Text("2".to_owned()), Mods::NONE);
    assert!(rt.state.bookmarks_popover.is_none());
    assert_eq!(rt.state.left.cwd, desktop);

    // Re-open with deterministic 2 quick access + 2 bookmarks; Down + Backspace removes first bookmark.
    rt.state.open_bookmarks_popover_with_items(vec![
        QuickAccessItem {
            kind: QuickAccessKind::Home,
            path: fake_home,
        },
        QuickAccessItem {
            kind: QuickAccessKind::Desktop,
            path: desktop,
        },
    ]);
    assert_key_captured(&mut rt, Key::Down, Mods::NONE);
    assert_key_captured(&mut rt, Key::Down, Mods::NONE);
    assert_key_captured(&mut rt, Key::Backspace, Mods::NONE);
    assert_eq!(rt.state.bookmarks, vec![Location::Local(proj.clone())]);
    assert_eq!(
        rt.state.bookmarks_popover.as_ref().map(|p| p.selected),
        Some(2)
    );

    // Return jumps to remaining bookmark (`proj`) and closes popover.
    assert_key_captured(&mut rt, Key::Enter, Mods::NONE);
    assert!(rt.state.bookmarks_popover.is_none());
    assert_eq!(rt.state.left.cwd, proj);

    // Escape closes without changing directories.
    rt.update(|s, tx| assert!(s.toggle_bookmarks_popover(tx)));
    assert_key_captured(&mut rt, Key::Escape, Mods::NONE);
    assert!(rt.state.bookmarks_popover.is_none());
    assert_eq!(rt.state.left.cwd, proj);
}

#[test]
fn persisted_state_restores_valid_dirs_falls_back_missing_and_flushes_cleanly() {
    let (root, left, right) = temp_workspace("state-persist");
    let missing = root.join("deleted-folder");
    let state_file = root.join("app-support").join("state.conf");

    let seeded = PersistedState {
        show_hidden: false,
        preview_wrap: false,
        terminal_app: crate::terminal::TerminalPreference::default(),
        editor_app: None,
        left_dir: Some(left.clone()),
        right_dir: Some(missing),
        left_sort: SortSpec::new(SortColumn::Size, SortDirection::Descending),
        right_sort: SortSpec::new(SortColumn::Modified, SortDirection::Ascending),
        window_size: Some((1340, 820)),
        bookmarks: vec![Location::Local(left.clone())],
    };
    state_store::save_to_path(&state_file, &seeded).expect("save seeded state");

    let loaded = state_store::load_from_path(&state_file);
    let mut rt = runtime_with_keys(AppState::from_persisted(
        right.clone(),
        Some(root.to_path_buf()),
        None,
        loaded,
        Some(state_file.clone()),
    ));

    // Valid left_dir restored; missing right_dir fell back to default_dir (`right`).
    assert_eq!(rt.state.left.cwd, left);
    assert_eq!(rt.state.right.cwd, right);
    assert!(!rt.state.show_hidden);
    assert_eq!(
        rt.state.left.sort,
        SortSpec::new(SortColumn::Size, SortDirection::Descending)
    );
    assert_eq!(
        rt.state.right.sort,
        SortSpec::new(SortColumn::Modified, SortDirection::Ascending)
    );
    assert_eq!(rt.state.window_size, Some((1340, 820)));
    assert_eq!(rt.state.bookmarks, vec![Location::Local(left.clone())]);

    // Toggling hidden files and computing logical window size flushes cleanly.
    rt.update(|s, tx| {
        s.toggle_show_hidden(tx);
    });
    assert_eq!(
        logical_window_size((2880, 1800), 2.0, true, false),
        None,
        "maximized geometry must not overwrite normal saved size"
    );
    rt.state.window_size = logical_window_size((2880, 1800), 2.0, false, false);
    rt.state.flush_persisted_state();

    let reloaded = state_store::load_from_path(&state_file);
    assert!(reloaded.show_hidden);
    assert_eq!(reloaded.left_dir, Some(left));
    assert_eq!(reloaded.right_dir, Some(right));
    assert_eq!(reloaded.window_size, Some((1440, 900)));
}

#[test]
fn fs_watch_event_quietly_refreshes_preserves_notice_syncs_quick_look_and_defers_inline_edits() {
    let (_root, left, right) = temp_workspace("fs-watch-app");
    std::fs::write(left.join("alpha.txt"), "v1\n").expect("write alpha");
    std::fs::write(right.join("beta.txt"), "b1\n").expect("write beta");

    let mut rt = runtime_with_keys(real_dir_state(&left, &right));
    let _ = rt.state.left.select_index(1); // alpha.txt
    rt.state.status_notice = Some("Keep my notice".to_owned());

    // Open Quick Look on alpha.txt.
    rt.update(|s, tx| s.toggle_preview(tx));
    let prev_rev = rt.state.preview.as_ref().map(|p| p.revision);
    assert!(prev_rev.is_some());

    // External file created in left_dir; quiet FSEvents refresh updates Left, preserves notice,
    // keeps alpha.txt selected, and reloads open Quick Look.
    std::fs::write(left.join("created.txt"), "new\n").expect("write created");
    rt.update(|s, tx| {
        let _ = s.handle_fs_watch_event(true, false, tx);
    });
    assert_eq!(
        rt.state.status_notice.as_deref(),
        Some("Keep my notice"),
        "quiet watch refresh must not overwrite user status notice"
    );
    assert_eq!(rt.state.left.item_count(), 2);
    assert_eq!(
        rt.state.left.selected_entry().map(|e| e.name.as_str()),
        Some("alpha.txt")
    );
    assert_ne!(rt.state.preview.as_ref().map(|p| p.revision), prev_rev);

    // During inline rename on Left, watch refresh for Left is deferred without disrupting rename,
    // and flushes cleanly when rename cancels.
    rt.update(|s, tx| {
        assert!(s.start_rename(tx));
    });
    std::fs::write(left.join("during_rename.txt"), "x\n").expect("write during rename");
    rt.update(|s, tx| {
        let _ = s.handle_fs_watch_event(true, false, tx);
    });
    assert!(rt.state.rename.is_some());
    assert_eq!(
        rt.state.left.item_count(),
        2,
        "deferred refresh must not mutate list while renaming"
    );
    rt.update(|s, tx| s.cancel_rename(tx));
    assert!(rt.state.rename.is_none());
    assert_eq!(
        rt.state.left.item_count(),
        3,
        "deferred refresh must flush immediately once rename cancels"
    );

    // During inline path jump, watch refresh for Right is deferred and flushes on cancel.
    rt.update(|s, tx| s.open_path_jump(tx));
    std::fs::write(right.join("during_jump.txt"), "y\n").expect("write during jump");
    rt.update(|s, tx| {
        let _ = s.handle_fs_watch_event(false, true, tx);
    });
    assert!(rt.state.path_jump.is_some());
    assert_eq!(rt.state.right.item_count(), 1);
    rt.update(|s, tx| s.cancel_path_jump(tx));
    assert_eq!(rt.state.right.item_count(), 2);

    // During active conflict prompt, watch events are safely suppressed.
    rt.state.pending_conflict = Some(ConflictPrompt::single(ConflictInfo {
        kind: TransferKind::Copy,
        src: Location::Local(left.join("alpha.txt")),
        dst_dir: Location::Local(right.clone()),
        target_name: "beta.txt".to_owned(),
        allow_overwrite: true,
    }));
    std::fs::write(right.join("during_conflict.txt"), "z\n").expect("write during conflict");
    rt.update(|s, tx| {
        assert!(!s.handle_fs_watch_event(false, true, tx));
    });
    assert_eq!(rt.state.right.item_count(), 2);
}

#[test]
fn dock_bookmark_opens_left_pane_preserves_right_dismisses_left_preview_and_guards_busy_missing() {
    let (root, left, right) = temp_workspace("dock-bookmark-open");
    let target = root.join("target-folder");
    let second_target = root.join("second-target");
    std::fs::create_dir_all(&target).expect("create target");
    std::fs::create_dir_all(&second_target).expect("create second target");
    std::fs::write(left.join("left.txt"), "left\n").expect("write left");
    std::fs::write(right.join("right.txt"), "right\n").expect("write right");
    std::fs::write(target.join("inside.txt"), "inside\n").expect("write inside");

    let mut rt = runtime_with_keys(real_dir_state(&left, &right));
    // Switch focus to Right and open Quick Look on the opposite (Left) pane.
    rt.update(|s, tx| s.switch_active_pane(tx));
    assert_eq!(rt.state.active, PaneSide::Right);
    let _ = rt.state.right.select_index(1); // right.txt
    rt.update(|s, tx| s.toggle_preview(tx));
    assert_eq!(
        rt.state.preview.as_ref().map(|p| p.target_pane),
        Some(PaneSide::Left)
    );
    rt.update(|s, tx| {
        let _ = s.open_bookmarks_popover(tx);
    });
    assert!(rt.state.bookmarks_popover.is_some());

    // Picking a Dock bookmark dismisses popover & Left Quick Look, activates Left,
    // navigates Left to `target`, and preserves Right directory and selection.
    rt.update(|s, tx| {
        assert!(s.open_dock_bookmark(target.clone(), tx));
    });
    assert_eq!(rt.state.active, PaneSide::Left);
    assert_eq!(rt.state.left.cwd, target);
    assert_eq!(rt.state.right.cwd, right);
    assert_eq!(
        rt.state.right.selected_entry().map(|e| e.name.as_str()),
        Some("right.txt")
    );
    assert!(rt.state.preview.is_none());
    assert!(rt.state.bookmarks_popover.is_none());

    // Invoking a Dock MenuItem built by `menu::build_native_menu_items_with_quick_access`
    // routes through the exact same left-pane navigation path.
    let second_target_loc = Location::Local(second_target.clone());
    let items = crate::menu::build_native_menu_items_with_quick_access(
        rt.state.home_dir.as_deref(),
        &[],
        std::slice::from_ref(&second_target_loc),
        &rt.state.terminal_app,
        rt.state.editor_app.as_ref(),
    );
    let dock_item = items
        .iter()
        .find(|i| i.item_id() == "dock-bookmark-0")
        .expect("dock bookmark item");
    rt.update(|s, tx| {
        assert!(dock_item.invoke(s, tx));
    });
    assert_eq!(rt.state.active, PaneSide::Left);
    assert_eq!(rt.state.left.cwd, second_target);
    assert_eq!(rt.state.right.cwd, right);

    // Missing folder leaves current directory intact and reports concise notice.
    let missing = root.join("does-not-exist");
    rt.update(|s, tx| {
        assert!(!s.open_dock_bookmark(missing, tx));
    });
    assert_eq!(rt.state.left.cwd, second_target);
    assert!(
        rt.state
            .status_notice
            .as_deref()
            .is_some_and(|n| n.starts_with("Folder not found:")),
        "expected missing folder notice, got {:?}",
        rt.state.status_notice
    );

    // Active background file operation defers navigation safely.
    rt.state.active_op = Some(ActiveOp::single());
    rt.update(|s, tx| {
        assert!(!s.open_dock_bookmark(target.clone(), tx));
    });
    assert_eq!(rt.state.left.cwd, second_target);
    assert_eq!(
        rt.state.status_notice.as_deref(),
        Some("File operation in progress")
    );
    rt.state.active_op = None;

    // Pending conflict prompt also defers navigation without clearing the prompt.
    rt.state.pending_conflict = Some(ConflictPrompt::single(ConflictInfo {
        kind: TransferKind::Copy,
        src: Location::Local(left.join("left.txt")),
        dst_dir: Location::Local(right),
        target_name: "right.txt".to_owned(),
        allow_overwrite: true,
    }));
    rt.update(|s, tx| {
        assert!(!s.open_dock_bookmark(target.clone(), tx));
    });
    assert_eq!(rt.state.left.cwd, second_target);
    assert!(rt.state.pending_conflict.is_some());
}

#[test]
fn standby_close_and_reopen_lifecycle_flushes_state_and_refreshes_panes() {
    let (root, left, right) = temp_workspace("standby-lifecycle");
    let dock_target = root.join("dock-target");
    std::fs::create_dir_all(&dock_target).expect("create dock target");
    std::fs::write(left.join("l1.txt"), "1\n").expect("write l1");
    std::fs::write(right.join("r1.txt"), "1\n").expect("write r1");

    let state_file = root.join("state.conf");
    let mut state = real_dir_state(&left, &right);
    state.persistence_path = Some(state_file.clone());
    state.bookmarks.push(Location::Local(dock_target.clone()));
    let mut rt = runtime_with_keys(state);

    // Closing the window enters standby and flushes persisted state.
    rt.state.handle_window_close();
    assert!(rt.state.window_closed);
    assert!(state_file.is_file());
    let saved = state_store::load_from_path(&state_file);
    assert_eq!(saved.bookmarks, vec![Location::Local(dock_target.clone())]);

    // Files created while closed are picked up when Dock icon reopen runs.
    std::fs::write(left.join("l2.txt"), "2\n").expect("write l2");
    std::fs::write(right.join("r2.txt"), "2\n").expect("write r2");
    rt.update(|s, tx| {
        assert!(!s.handle_window_reopen(false, tx));
    });
    assert!(!rt.state.window_closed);
    assert_eq!(rt.state.left.item_count(), 2);
    assert_eq!(rt.state.right.item_count(), 2);

    // Closing again and picking a Dock bookmark exits standby, refreshes Right,
    // and opens target in Left.
    rt.state.handle_window_close();
    assert!(rt.state.window_closed);
    std::fs::write(right.join("r3.txt"), "3\n").expect("write r3");
    rt.update(|s, tx| {
        assert!(s.open_dock_bookmark(dock_target.clone(), tx));
    });
    assert!(!rt.state.window_closed);
    assert_eq!(rt.state.active, PaneSide::Left);
    assert_eq!(rt.state.left.cwd, dock_target);
    assert_eq!(rt.state.right.item_count(), 3);

    // Closing again and invoking `reopen_window` (File -> New Window) restores both panes.
    rt.state.handle_window_close();
    assert!(rt.state.window_closed);
    std::fs::write(right.join("r4.txt"), "4\n").expect("write r4");
    rt.update(|s, tx| s.reopen_window(tx));
    assert!(!rt.state.window_closed);
    assert_eq!(rt.state.right.item_count(), 4);
}

#[test]
fn window_close_tears_down_preview_and_guards_hidden_menu_actions() {
    let (_ws, left, right) = temp_workspace("window-close-cleanup");
    std::fs::write(left.join("hello.txt"), "world\n").expect("write hello");
    let mut rt = runtime_with_view(real_dir_state(&left, &right));

    // Open Quick Look, bookmarks popover, and inline path jump before closing the window.
    rt.update(|s, tx| {
        s.toggle_preview(tx);
        let _ = s.open_bookmarks_popover(tx);
    });
    assert!(rt.state.preview.is_some());
    assert!(rt.state.bookmarks_popover.is_some());

    rt.state.handle_window_close();
    assert!(rt.state.window_closed);
    assert!(rt.state.preview.is_none());
    assert!(rt.state.bookmarks_popover.is_none());
    assert!(rt.state.path_jump.is_none());
    assert!(rt.state.rename.is_none());
    assert!(rt.state.new_folder.is_none());

    // Menu bar actions must not mutate disk or hidden UI state while window is closed.
    let show_hidden_before = rt.state.show_hidden;
    rt.update(|s, tx| {
        assert!(!s.start_new_folder(tx));
        assert!(!s.open_quick_filter(tx));
        assert!(!s.toggle_bookmarks_popover(tx));
        assert!(!s.toggle_bookmark_active(tx));
        s.toggle_show_hidden(tx);
        s.trigger_compress_selected(tx);
    });
    assert_eq!(rt.state.show_hidden, show_hidden_before);
    assert!(rt.state.new_folder.is_none());
    assert!(rt.state.bookmarks_popover.is_none());
    assert!(!left.join("hello.zip").exists());
}

#[test]
fn terminal_picker_blocks_drag_and_is_dismissed_by_editors_and_conflicts() {
    let mut rt = runtime_with_view(fixture_state());
    rt.state.terminal_picker = Some(TerminalPickerState {
        items: Vec::new(),
        selected: 0,
        loading: false,
        scan_generation: 0,
    });
    assert!(
        !rt.state.can_start_file_drag(),
        "open terminal picker must block starting in-app or external drags"
    );

    // Opening inline path jump dismisses terminal picker cleanly.
    rt.update(|s, tx| s.open_path_jump(tx));
    assert!(rt.state.terminal_picker.is_none());
    assert!(rt.state.path_jump.is_some());

    // Incoming conflict also dismisses terminal picker so keyboard focus matches the top UI.
    rt.state.terminal_picker = Some(TerminalPickerState {
        items: Vec::new(),
        selected: 0,
        loading: false,
        scan_generation: 0,
    });
    rt.update(|s, tx| {
        s.finish_op_outcome(
            crate::ops::OpOutcome::Conflict(ConflictInfo {
                kind: TransferKind::Copy,
                src: Location::local("/Users/demo/a.txt"),
                dst_dir: Location::local("/Users/demo/Documents"),
                target_name: "a.txt".to_owned(),
                allow_overwrite: true,
            }),
            tx,
        );
    });
    assert!(rt.state.terminal_picker.is_none());
    assert!(rt.state.pending_conflict.is_some());
}
