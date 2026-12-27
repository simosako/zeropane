use std::path::PathBuf;
use std::time::{Duration, Instant, SystemTime};

use rune::{ClipboardContent, Key, KeyEvent, Mods, PointerPress};

use crate::finder::{FinderLaunchError, MAX_REVEAL_BATCH};
use crate::fs::{self, DirEntry, EntryKind, SortColumn, SortDirection, SortSpec};
use crate::location::Location;
use crate::ops::{ConflictInfo, TransferControl, TransferItem, TransferKind};
use crate::pane::{PaneLoadState, PaneSide, PaneState};
use crate::state_store::PersistedState;
use crate::terminal::{TerminalLaunchError, TerminalOption, TerminalPreference};

use super::super::external::FinderDispatch;
use super::super::input::{
    CTX_CLEAR_SELECTION, CTX_COMPRESS, CTX_COPY_CLIPBOARD, CTX_COPY_OPPOSITE, CTX_COPY_PANE_PATH,
    CTX_COPY_PATH, CTX_EXTRACT, CTX_NEW_FOLDER, CTX_OPEN, CTX_OPEN_EDITOR_ENTRY,
    CTX_OPEN_EDITOR_PANE, CTX_OPEN_FINDER_PANE, CTX_OPEN_PARENT, CTX_OPEN_TERMINAL_ENTRY,
    CTX_OPEN_TERMINAL_PANE, CTX_PASTE_COPY, CTX_PASTE_MOVE, CTX_QUICK_LOOK, CTX_REFRESH,
    CTX_RENAME, CTX_REVEAL_IN_FINDER, CTX_SORT_ASC, CTX_SORT_DESC, CTX_SORT_NAME, CTX_SORT_SIZE,
    CTX_TOGGLE_HIDDEN, CTX_TRASH,
};
use super::super::*;
use super::{
    entry_index, fixture_state, real_dir_state, runtime_with_keys, runtime_with_view, send_key,
    temp_workspace,
};

fn type_ahead_entries(base: &str, names: &[(&str, EntryKind)]) -> Vec<DirEntry> {
    let mut entries = vec![DirEntry::parent_row(PathBuf::from("/Users/demo"))];
    for &(name, kind) in names {
        entries.push(DirEntry::from_parts(
            name.to_owned(),
            PathBuf::from(base).join(name),
            kind,
            (kind == EntryKind::File).then_some(256),
            "1m ago".to_owned(),
        ));
    }
    entries
}

#[test]
fn type_ahead_refines_prefix_resets_after_700ms_and_syncs_scroll() {
    let names = [
        ("alpha.txt", EntryKind::File),
        ("Cargo.lock", EntryKind::File),
        ("Cargo.toml", EntryKind::File),
        ("notes.md", EntryKind::File),
        ("README.md", EntryKind::File),
        ("src", EntryKind::Directory),
        ("zebra.rs", EntryKind::File),
    ];
    let mut left = PaneState::with_entries(
        PathBuf::from("/Users/demo/work"),
        type_ahead_entries("/Users/demo/work", &names),
        0,
    );
    // Make viewport small (3 rows) so jumping to zebra.rs (index 7) must scroll.
    left.viewport_height = crate::pane::ROW_HEIGHT * 3.0;
    let right = PaneState::with_entries(
        PathBuf::from("/Users/demo/other"),
        type_ahead_entries("/Users/demo/other", &names),
        0,
    );
    let mut rt = runtime_with_keys(AppState::with_panes(
        left,
        right,
        PaneSide::Left,
        Some(PathBuf::from("/Users/demo")),
    ));

    let t0 = Instant::now();
    // Rapid prefix typing within 700ms: "cargo.t" narrows from Cargo.lock to Cargo.toml.
    rt.update(|s, tx| {
        assert!(s.handle_type_ahead_at("c", t0, tx));
    });
    assert_eq!(
        rt.state.left.selected_entry().map(|e| e.name.as_str()),
        Some("Cargo.lock")
    );

    let mut t = t0;
    for ch in ["a", "r", "g", "o", ".", "t"] {
        t += Duration::from_millis(100);
        rt.update(|s, tx| {
            assert!(s.handle_type_ahead_at(ch, t, tx));
        });
    }
    assert_eq!(
        rt.state.left.selected_entry().map(|e| e.name.as_str()),
        Some("Cargo.toml")
    );

    // Exactly at 700ms boundary still refines ("cargo.tx" -> no match, keeps Cargo.toml).
    let t_boundary = t + TYPE_AHEAD_TIMEOUT;
    rt.update(|s, tx| {
        assert!(s.handle_type_ahead_at("x", t_boundary, tx));
    });
    assert_eq!(
        rt.state.left.selected_entry().map(|e| e.name.as_str()),
        Some("Cargo.toml")
    );

    // After > 700ms, buffer resets lazily and 'z' jumps to zebra.rs + scrolls viewport.
    let t_expired = t_boundary + TYPE_AHEAD_TIMEOUT + Duration::from_millis(1);
    rt.update(|s, tx| {
        assert!(s.handle_type_ahead_at("z", t_expired, tx));
    });
    assert_eq!(
        rt.state.left.selected_entry().map(|e| e.name.as_str()),
        Some("zebra.rs")
    );
    assert!(rt.state.left.current_scroll_y() > 0.0);
}

#[test]
fn type_ahead_repeated_letter_cycles_unless_doubled_prefix_matches() {
    // Case 1: No entry starts with "ff" -> repeated 'f' cycles and wraps around.
    let cycle_names = [
        ("alpha.txt", EntryKind::File),
        ("foo.rs", EntryKind::File),
        ("format.rs", EntryKind::File),
        ("notes.md", EntryKind::File),
    ];
    let mut rt = runtime_with_keys(AppState::with_panes(
        PaneState::with_entries(
            PathBuf::from("/Users/demo/work"),
            type_ahead_entries("/Users/demo/work", &cycle_names),
            0,
        ),
        PaneState::with_entries(PathBuf::from("/Users/demo/other"), Vec::new(), 0),
        PaneSide::Left,
        None,
    ));

    let t0 = Instant::now();
    rt.update(|s, tx| assert!(s.handle_type_ahead_at("f", t0, tx)));
    assert_eq!(
        rt.state.left.selected_entry().map(|e| e.name.as_str()),
        Some("foo.rs")
    );
    rt.update(|s, tx| {
        assert!(s.handle_type_ahead_at("f", t0 + Duration::from_millis(150), tx));
    });
    assert_eq!(
        rt.state.left.selected_entry().map(|e| e.name.as_str()),
        Some("format.rs")
    );
    rt.update(|s, tx| {
        assert!(s.handle_type_ahead_at("f", t0 + Duration::from_millis(300), tx));
    });
    assert_eq!(
        rt.state.left.selected_entry().map(|e| e.name.as_str()),
        Some("foo.rs")
    );

    // Case 2: An entry starts with "ff" -> pressing 'f' twice matches "ffmpeg" instead of cycling.
    let doubled_names = [
        ("ffmpeg", EntryKind::Directory),
        ("foo.rs", EntryKind::File),
        ("format.rs", EntryKind::File),
    ];
    let mut rt_doubled = runtime_with_keys(AppState::with_panes(
        PaneState::with_entries(
            PathBuf::from("/Users/demo/work"),
            type_ahead_entries("/Users/demo/work", &doubled_names),
            0,
        ),
        PaneState::with_entries(PathBuf::from("/Users/demo/other"), Vec::new(), 0),
        PaneSide::Left,
        None,
    ));

    rt_doubled.update(|s, tx| assert!(s.handle_type_ahead_at("f", t0, tx)));
    assert_eq!(
        rt_doubled
            .state
            .left
            .selected_entry()
            .map(|e| e.name.as_str()),
        Some("ffmpeg")
    );
    rt_doubled.update(|s, tx| {
        assert!(s.handle_type_ahead_at("f", t0 + Duration::from_millis(150), tx));
    });
    assert_eq!(
        rt_doubled
            .state
            .left
            .selected_entry()
            .map(|e| e.name.as_str()),
        Some("ffmpeg")
    );
}

#[test]
fn type_ahead_supports_f_then_space_quick_look_and_updates_open_preview() {
    let names = [
        ("Cargo.toml", EntryKind::File),
        ("foo.rs", EntryKind::File),
        ("README.md", EntryKind::File),
    ];
    let mut rt = runtime_with_keys(AppState::with_panes(
        PaneState::with_entries(
            PathBuf::from("/Users/demo/work"),
            type_ahead_entries("/Users/demo/work", &names),
            0,
        ),
        PaneState::with_entries(
            PathBuf::from("/Users/demo/other"),
            type_ahead_entries("/Users/demo/other", &names),
            0,
        ),
        PaneSide::Left,
        None,
    ));

    // Typing 'f' jumps to foo.rs, then Space immediately opens Quick Look on foo.rs and clears buffer.
    send_key(&mut rt, Key::Text("f".to_owned()), Mods::default());
    assert_eq!(
        rt.state.left.selected_entry().map(|e| e.name.as_str()),
        Some("foo.rs")
    );
    assert!(rt.state.type_ahead.is_some());

    send_key(&mut rt, Key::Text(" ".to_owned()), Mods::default());
    assert!(rt.state.type_ahead.is_none());
    assert_eq!(
        rt.state.preview.as_ref().map(|p| p.entry_name.as_str()),
        Some("foo.rs")
    );

    // Typing 'R' (with Shift) while Quick Look is open jumps to README.md and updates Quick Look.
    send_key(
        &mut rt,
        Key::Text("R".to_owned()),
        Mods {
            shift: true,
            ..Mods::default()
        },
    );
    assert_eq!(
        rt.state.left.selected_entry().map(|e| e.name.as_str()),
        Some("README.md")
    );
    assert_eq!(
        rt.state.preview.as_ref().map(|p| p.entry_name.as_str()),
        Some("README.md")
    );

    // Navigation key clears the buffer so subsequent 'c' starts a fresh query immediately.
    send_key(&mut rt, Key::Up, Mods::default());
    assert!(rt.state.type_ahead.is_none());
    send_key(&mut rt, Key::Text("c".to_owned()), Mods::default());
    assert_eq!(
        rt.state.left.selected_entry().map(|e| e.name.as_str()),
        Some("Cargo.toml")
    );
}

#[test]
fn conflict_banner_and_modifiers_take_precedence_over_type_ahead() {
    let (_root, left, right) = temp_workspace("type-ahead-conflict");
    std::fs::write(left.join("doc.txt"), b"left").expect("write left doc");
    std::fs::write(left.join("keep.txt"), b"keep").expect("write left keep");
    std::fs::write(right.join("doc.txt"), b"right").expect("write right doc");

    let mut rt = runtime_with_keys(real_dir_state(&left, &right));
    assert_eq!(
        rt.state.left.selected_entry().map(|e| e.name.as_str()),
        Some("doc.txt")
    );

    // Modifier-held text keys (Ctrl/Alt) are not consumed by type-ahead.
    for mods in [
        Mods {
            ctrl: true,
            ..Mods::default()
        },
        Mods {
            alt: true,
            ..Mods::default()
        },
    ] {
        let mut consumed = true;
        rt.update(|s, tx| {
            consumed = s.on_key_capture(
                &KeyEvent {
                    key: Key::Text("k".to_owned()),
                    mods,
                },
                tx,
            );
        });
        assert!(!consumed);
        assert_eq!(
            rt.state.left.selected_entry().map(|e| e.name.as_str()),
            Some("doc.txt")
        );
    }

    // Open conflict banner via F5; pressing 'k' resolves Keep Both instead of jumping to keep.txt.
    send_key(&mut rt, Key::Function(5), Mods::default());
    assert!(rt.state.pending_conflict.is_some());
    send_key(&mut rt, Key::Text("k".to_owned()), Mods::default());
    assert!(rt.state.pending_conflict.is_none());
    assert!(right.join("doc 2.txt").exists());
    assert_eq!(
        rt.state.left.selected_entry().map(|e| e.name.as_str()),
        Some("doc.txt")
    );
}

#[test]
fn context_menu_builders_set_labels_shortcuts_destructive_checkmarks_and_guards() {
    let mut state = fixture_state();
    let entry = state.left.entries[2].clone(); // Cargo.toml

    // 1. Single entry menu in normal state.
    let single = state.build_entry_context_menu(&entry);
    assert_eq!(single.find(CTX_OPEN).map(|i| i.title()), Some("Open"));
    assert_eq!(
        single.find(CTX_QUICK_LOOK).map(|i| i.title()),
        Some("Quick Look")
    );
    assert!(single.find(CTX_RENAME).is_some_and(|i| i.is_enabled()));
    assert_eq!(
        single
            .find(CTX_COMPRESS)
            .map(|i| (i.title(), i.is_enabled())),
        Some(("Compress \"Cargo.toml\"", true))
    );
    assert!(single.find(CTX_EXTRACT).is_none());

    // Single .zip entry offers Extract instead of Compress.
    let zip_entry = DirEntry::from_parts(
        "release.zip".to_owned(),
        PathBuf::from("/Users/demo/work/release.zip"),
        EntryKind::File,
        Some(1024),
        "1m ago".to_owned(),
    );
    let zip_menu = state.build_entry_context_menu(&zip_entry);
    assert_eq!(
        zip_menu
            .find(CTX_EXTRACT)
            .map(|i| (i.title(), i.is_enabled())),
        Some(("Extract", true))
    );
    assert!(zip_menu.find(CTX_COMPRESS).is_none());
    assert!(
        single
            .find(CTX_COPY_CLIPBOARD)
            .and_then(|i| i.key_equivalent_shortcut())
            .is_some()
    );
    assert!(
        single
            .find(CTX_TRASH)
            .is_some_and(|i| i.is_enabled() && i.is_destructive())
    );

    // When Quick Look is open on the same path, title flips to "Close Quick Look".
    state.preview = Some(PreviewState::loading_for_entry(PaneSide::Right, &entry, 1));
    let single_ql = state.build_entry_context_menu(&entry);
    assert_eq!(
        single_ql.find(CTX_QUICK_LOOK).map(|i| i.title()),
        Some("Close Quick Look")
    );

    // Busy active_op disables mutating items in both single and batch menus.
    state.active_op = Some(ActiveOp::single());
    let busy_single = state.build_entry_context_menu(&entry);
    assert!(
        busy_single
            .find(CTX_RENAME)
            .is_some_and(|i| !i.is_enabled())
    );
    assert!(
        busy_single
            .find(CTX_COPY_OPPOSITE)
            .is_some_and(|i| !i.is_enabled())
    );
    assert!(
        busy_single
            .find(CTX_COMPRESS)
            .is_some_and(|i| !i.is_enabled())
    );
    let busy_zip = state.build_entry_context_menu(&zip_entry);
    assert!(busy_zip.find(CTX_EXTRACT).is_some_and(|i| !i.is_enabled()));
    assert!(busy_single.find(CTX_TRASH).is_some_and(|i| !i.is_enabled()));
    assert!(busy_single.find(CTX_OPEN).is_some_and(|i| i.is_enabled()));

    let busy_batch = state.build_batch_context_menu(3);
    assert_eq!(
        busy_batch.find(CTX_COPY_OPPOSITE).map(|i| i.title()),
        Some("Copy 3 Items to Opposite Pane")
    );
    assert_eq!(
        busy_batch
            .find(CTX_COMPRESS)
            .map(|i| (i.title(), i.is_enabled())),
        Some(("Compress 3 Items", false))
    );
    assert_eq!(
        busy_batch.find(CTX_TRASH).map(|i| i.title()),
        Some("Move 3 Items to Trash")
    );
    assert!(
        busy_batch
            .find(CTX_TRASH)
            .is_some_and(|i| !i.is_enabled() && i.is_destructive())
    );
    assert!(
        busy_batch
            .find(CTX_CLEAR_SELECTION)
            .is_some_and(|i| i.is_enabled())
    );
    state.active_op = None;

    // 2. Parent `..` menu exposes only safe navigation/pane actions.
    let parent_menu = state.build_parent_context_menu(PaneSide::Left);
    assert!(parent_menu.find(CTX_OPEN_PARENT).is_some());
    assert!(parent_menu.find(CTX_NEW_FOLDER).is_some());
    assert!(parent_menu.find(CTX_REFRESH).is_some());
    assert!(parent_menu.find(CTX_RENAME).is_none());
    assert!(parent_menu.find(CTX_TRASH).is_none());
    assert!(parent_menu.find(CTX_COPY_OPPOSITE).is_none());
    assert!(parent_menu.find(CTX_COMPRESS).is_none());
    assert!(parent_menu.find(CTX_EXTRACT).is_none());

    // 3. Pane background menu reflects clipboard count, hidden toggle, sort submenu, and errors.
    let pane_empty = state.build_pane_context_menu(PaneSide::Left, 0);
    assert!(
        pane_empty
            .find(CTX_NEW_FOLDER)
            .is_some_and(|i| i.is_enabled())
    );
    assert!(
        pane_empty
            .find(CTX_PASTE_COPY)
            .is_some_and(|i| !i.is_enabled())
    );
    assert!(
        pane_empty
            .find(CTX_PASTE_MOVE)
            .is_some_and(|i| !i.is_enabled())
    );
    assert!(
        pane_empty
            .find(CTX_TOGGLE_HIDDEN)
            .is_some_and(|i| i.is_checked())
    );
    assert!(
        pane_empty
            .find(CTX_SORT_NAME)
            .is_some_and(|i| i.is_checked())
    );
    assert!(
        pane_empty
            .find(CTX_SORT_ASC)
            .is_some_and(|i| i.is_checked())
    );
    assert!(
        pane_empty
            .find(CTX_SORT_DESC)
            .is_some_and(|i| !i.is_checked())
    );

    let pane_clip = state.build_pane_context_menu(PaneSide::Left, 2);
    assert_eq!(
        pane_clip
            .find(CTX_PASTE_COPY)
            .map(|i| (i.title(), i.is_enabled())),
        Some(("Paste 2 Items", true))
    );
    assert_eq!(
        pane_clip
            .find(CTX_PASTE_MOVE)
            .map(|i| (i.title(), i.is_enabled())),
        Some(("Move 2 Items Here", true))
    );

    state.left.load_state = PaneLoadState::Error("Permission denied".to_owned());
    let pane_err = state.build_pane_context_menu(PaneSide::Left, 2);
    assert!(
        pane_err
            .find(CTX_NEW_FOLDER)
            .is_some_and(|i| !i.is_enabled())
    );
    assert!(
        pane_err
            .find(CTX_PASTE_COPY)
            .is_some_and(|i| !i.is_enabled())
    );
}

#[test]
fn context_menu_row_selection_preservation_and_action_dispatch() {
    let (root, left, right) = temp_workspace("ctx-menu");
    std::fs::write(left.join("alpha.txt"), b"alpha").expect("write alpha");
    std::fs::write(left.join("beta.txt"), b"beta").expect("write beta");
    std::fs::write(left.join("gamma.txt"), b"gamma").expect("write gamma");
    std::fs::write(right.join("other.txt"), b"other").expect("write other");

    let mem_clip = rune::clipboard::memory();
    let mut rt = runtime_with_keys(real_dir_state(&left, &right));
    rt.use_clipboard(&mem_clip);
    let press = PointerPress { x: 120.0, y: 120.0 };

    // 1. Multi-select alpha & beta; right-clicking beta preserves multi-selection and opens batch menu.
    let _ = rt.state.left.select_index(1);
    assert!(rt.state.left.select_range_to(2));
    rt.update(|s, tx| s.open_row_context_menu(PaneSide::Left, 2, press, tx));
    rt.frame(0.0);
    assert_eq!(rt.state.left.action_targets().len(), 2);
    let menu = rt.popup_menu().expect("batch popup menu");
    assert_eq!(
        menu.find(CTX_COPY_OPPOSITE).map(|i| i.title()),
        Some("Copy 2 Items to Opposite Pane")
    );
    rt.resolve_popup(Some(CTX_COPY_OPPOSITE))
        .expect("resolve batch copy");
    rt.frame(0.0);
    assert!(right.join("alpha.txt").is_file());
    assert!(right.join("beta.txt").is_file());
    assert!(!rt.state.left.has_multi_selection());

    // 2. Right-clicking an unselected row (gamma) replaces prior multi-selection and opens single menu.
    assert!(rt.state.left.select_all());
    assert!(rt.state.left.select_range_to(2));
    rt.update(|s, tx| s.open_row_context_menu(PaneSide::Left, 3, press, tx));
    rt.frame(0.0);
    assert!(!rt.state.left.has_multi_selection());
    assert_eq!(
        rt.state.left.selected_entry().map(|e| e.name.as_str()),
        Some("gamma.txt")
    );
    assert_eq!(
        rt.popup_menu()
            .and_then(|m| m.find(CTX_RENAME))
            .map(|i| i.title()),
        Some("Rename")
    );
    rt.resolve_popup(Some(CTX_QUICK_LOOK))
        .expect("resolve quick look");
    rt.frame(0.0);
    assert_eq!(
        rt.state.preview.as_ref().map(|p| p.entry_name.as_str()),
        Some("gamma.txt")
    );
    rt.update(|s, tx| s.close_preview(tx));
    rt.frame(0.0);

    // 3. Right-clicking `..` opens safe parent menu without Trash/Rename.
    rt.update(|s, tx| s.open_row_context_menu(PaneSide::Left, 0, press, tx));
    rt.frame(0.0);
    let parent_menu = rt.popup_menu().expect("parent popup menu");
    assert!(parent_menu.find(CTX_OPEN_PARENT).is_some());
    assert!(parent_menu.find(CTX_TRASH).is_none());
    rt.resolve_popup(None).expect("dismiss parent menu");
    rt.frame(0.0);

    // 4. Pane background menu checks clipboard on demand and runs Paste + Sort By cleanly.
    let paste_dst = root.join("paste-dst");
    std::fs::create_dir(&paste_dst).expect("create paste dst");
    rt.state.right = PaneState::with_entries(
        paste_dst.clone(),
        fs::read_directory_entries(&paste_dst, SystemTime::now()).expect("read paste dst"),
        0,
    );
    // Empty clipboard -> Paste disabled.
    rt.update(|s, tx| s.open_pane_context_menu(PaneSide::Right, press, tx));
    rt.frame(0.0);
    rt.frame(0.0);
    assert!(
        rt.popup_menu()
            .and_then(|m| m.find(CTX_PASTE_COPY))
            .is_some_and(|i| !i.is_enabled())
    );
    rt.resolve_popup(Some(CTX_SORT_SIZE))
        .expect("resolve sort size");
    rt.frame(0.0);
    assert_eq!(
        rt.state.right.sort,
        SortSpec::new(SortColumn::Size, SortDirection::Descending)
    );
    assert_eq!(rt.state.left.sort, SortSpec::default());

    // Populate clipboard with 2 files -> Paste 2 Items enabled and copies into right pane.
    let clip_content = ClipboardContent::new("alpha.txt\ngamma.txt")
        .with_files([left.join("alpha.txt"), left.join("gamma.txt")]);
    rt.update(move |_, tx| tx.copy_rich(clip_content));
    rt.frame(0.0);
    rt.update(|s, tx| s.open_pane_context_menu(PaneSide::Right, press, tx));
    rt.frame(0.0);
    rt.frame(0.0);
    assert_eq!(
        rt.popup_menu()
            .and_then(|m| m.find(CTX_PASTE_COPY))
            .map(|i| (i.title(), i.is_enabled())),
        Some(("Paste 2 Items", true))
    );
    rt.resolve_popup(Some(CTX_PASTE_COPY))
        .expect("resolve paste copy");
    rt.frame(0.0);
    rt.frame(0.0);
    assert!(paste_dst.join("alpha.txt").is_file());
    assert!(paste_dst.join("gamma.txt").is_file());
}

#[test]
fn terminal_context_menus_expose_open_in_terminal_for_pane_and_directories_only() {
    use crate::terminal::KnownTerminal;

    let (_root, left, right) = temp_workspace("term-ctx");
    let sub_dir = left.join("subdir");
    let app_bundle = left.join("Sample.app");
    std::fs::create_dir_all(&sub_dir).expect("create subdir");
    std::fs::create_dir_all(&app_bundle).expect("create fake app bundle");
    std::fs::write(left.join("readme.md"), "hi").expect("write file");

    let mut rt = runtime_with_keys(real_dir_state(&left, &right));

    // 1. Empty pane context menu has `Open in Terminal` (`ctrl+super+t`) enabled when readable.
    let pane_menu = rt.state.build_pane_context_menu(PaneSide::Left, 0);
    let pane_open = pane_menu
        .find(CTX_OPEN_TERMINAL_PANE)
        .expect("pane context menu must include Open in Terminal");
    assert_eq!(pane_open.title(), "Open in Terminal");
    assert!(pane_open.is_enabled());
    assert_eq!(
        pane_open
            .key_equivalent_shortcut()
            .map(ToString::to_string)
            .as_deref(),
        Some("ctrl+super+t")
    );

    // 2. Unreadable pane disables `Open in Terminal`.
    rt.state.right.load_state = PaneLoadState::Error("Permission denied".to_owned());
    let err_pane_menu = rt.state.build_pane_context_menu(PaneSide::Right, 0);
    let err_open = err_pane_menu
        .find(CTX_OPEN_TERMINAL_PANE)
        .expect("error pane menu item");
    assert!(!err_open.is_enabled());
    rt.state.right.load_state = PaneLoadState::Ready;

    // 3. Regular directory row includes `Open in Terminal` (no shortcut), whereas file, `.app`,
    //    parent `..`, and multi-selection batch menus omit it.
    let dir_entry = rt
        .state
        .left
        .entries
        .iter()
        .find(|e| e.name == "subdir")
        .cloned()
        .expect("subdir entry");
    let app_entry = rt
        .state
        .left
        .entries
        .iter()
        .find(|e| e.name == "Sample.app")
        .cloned()
        .expect("app bundle entry");
    let file_entry = rt
        .state
        .left
        .entries
        .iter()
        .find(|e| e.name == "readme.md")
        .cloned()
        .expect("file entry");

    let dir_menu = rt.state.build_entry_context_menu(&dir_entry);
    let dir_open = dir_menu
        .find(CTX_OPEN_TERMINAL_ENTRY)
        .expect("directory entry menu must include Open in Terminal");
    assert_eq!(dir_open.title(), "Open in Terminal");
    assert!(dir_open.key_equivalent_shortcut().is_none());

    assert!(
        rt.state
            .build_entry_context_menu(&file_entry)
            .find(CTX_OPEN_TERMINAL_ENTRY)
            .is_none()
    );
    assert!(
        rt.state
            .build_entry_context_menu(&app_entry)
            .find(CTX_OPEN_TERMINAL_ENTRY)
            .is_none()
    );
    assert!(
        rt.state
            .build_parent_context_menu(PaneSide::Left)
            .find(CTX_OPEN_TERMINAL_ENTRY)
            .is_none()
    );
    assert!(
        rt.state
            .build_parent_context_menu(PaneSide::Left)
            .find(CTX_OPEN_TERMINAL_PANE)
            .is_none()
    );
    assert!(
        rt.state
            .build_batch_context_menu(2)
            .find(CTX_OPEN_TERMINAL_ENTRY)
            .is_none()
    );
    assert!(
        rt.state
            .build_batch_context_menu(2)
            .find(CTX_OPEN_TERMINAL_PANE)
            .is_none()
    );

    // 4. Changing preferred terminal updates context menu labels dynamically.
    rt.state
        .set_terminal_preference(TerminalPreference::Known(KnownTerminal::Ghostty));
    let ghostty_pane_menu = rt.state.build_pane_context_menu(PaneSide::Left, 0);
    assert_eq!(
        ghostty_pane_menu
            .find(CTX_OPEN_TERMINAL_PANE)
            .map(|i| i.title()),
        Some("Open in Ghostty")
    );
    let ghostty_dir_menu = rt.state.build_entry_context_menu(&dir_entry);
    assert_eq!(
        ghostty_dir_menu
            .find(CTX_OPEN_TERMINAL_ENTRY)
            .map(|i| i.title()),
        Some("Open in Ghostty")
    );

    // 5. Dispatching directory-row action opens that specific subdirectory; pane action opens pane cwd.
    let dir_idx = entry_index(&rt.state.left, "subdir");
    rt.state.left.select_index(dir_idx);
    rt.update(|s, tx| {
        s.handle_context_menu_action(PaneSide::Left, CTX_OPEN_TERMINAL_ENTRY, tx);
    });
    assert_eq!(
        rt.state.last_terminal_launch,
        Some((TerminalPreference::Known(KnownTerminal::Ghostty), sub_dir))
    );

    rt.update(|s, tx| {
        s.handle_context_menu_action(PaneSide::Right, CTX_OPEN_TERMINAL_PANE, tx);
    });
    assert_eq!(rt.state.active, PaneSide::Right);
    assert_eq!(
        rt.state.last_terminal_launch,
        Some((TerminalPreference::Known(KnownTerminal::Ghostty), right))
    );
}

#[test]
fn ctrl_cmd_t_always_opens_active_pane_cwd_and_respects_modals_and_errors() {
    use crate::terminal::KnownTerminal;

    let (_root, left, right) = temp_workspace("term-shortcut");
    let sub_dir = left.join("alpha");
    std::fs::create_dir_all(&sub_dir).expect("create alpha dir");

    let mut rt = runtime_with_keys(real_dir_state(&left, &right));
    let alpha_idx = entry_index(&rt.state.left, "alpha");
    rt.state.left.select_index(alpha_idx);

    // Even with cursor resting on subdirectory `alpha`, `⌃⌘T` opens the active pane's cwd (`left`).
    let ctrl_cmd = Mods::CMD | Mods::CTRL;
    send_key(&mut rt, Key::Text("t".into()), ctrl_cmd);
    assert_eq!(
        rt.state.last_terminal_launch,
        Some((TerminalPreference::default(), left.clone()))
    );

    // When Bookmarks popover is open, `⌃⌘T` is consumed cleanly without launching.
    rt.state.last_terminal_launch = None;
    rt.update(|s, tx| {
        let _ = s.open_bookmarks_popover(tx);
    });
    send_key(&mut rt, Key::Text("t".into()), ctrl_cmd);
    assert!(rt.state.last_terminal_launch.is_none());
    rt.state.close_bookmarks_popover();

    // When the active pane is in an error state, `⌃⌘T` reports error and does not launch.
    rt.state.left.load_state = PaneLoadState::Error("No access".to_owned());
    send_key(&mut rt, Key::Text("t".into()), ctrl_cmd);
    assert!(rt.state.last_terminal_launch.is_none());
    assert!(
        rt.state
            .status_notice
            .as_deref()
            .is_some_and(|n| n.contains("directory unavailable"))
    );

    // Explicit missing-app launch error mentions the app and `Terminal App…` without fallback.
    rt.state.finish_terminal_launch(
        &TerminalPreference::Known(KnownTerminal::Ghostty),
        &left,
        Err(TerminalLaunchError::AppNotFound {
            display_name: "Ghostty".to_owned(),
        }),
    );
    let notice = rt
        .state
        .status_notice
        .as_deref()
        .expect("missing app notice");
    assert!(notice.contains("Ghostty"));
    assert!(notice.contains("Terminal App"));
}

#[test]
fn terminal_picker_keyboard_persistence_choose_other_and_standby_reopen() {
    use crate::terminal::KnownTerminal;

    let (root, left, _right) = temp_workspace("term-picker");
    let state_file = root.join("app-support").join("state.conf");
    let custom_app = root.join("CustomTerm.app");
    let invalid_file = root.join("not_an_app.txt");
    std::fs::create_dir_all(&custom_app).expect("fake custom .app");
    std::fs::write(&invalid_file, "nope").expect("plain file");

    let mut rt = runtime_with_keys(AppState::from_persisted(
        left,
        Some(root.to_path_buf()),
        None,
        PersistedState::default(),
        Some(state_file.clone()),
    ));

    // Startup defaults to macOS Terminal and keeps picker closed (zero startup scan).
    assert_eq!(rt.state.terminal_app, TerminalPreference::default());
    assert!(rt.state.terminal_picker.is_none());

    // Opening Terminal App picker while closed in standby reopens the window cleanly.
    rt.state.window_closed = true;
    rt.update(|s, tx| {
        assert!(s.open_terminal_picker(tx));
    });
    assert!(!rt.state.window_closed);
    assert!(rt.state.terminal_picker.is_some());

    // Stale scan results are ignored; matching generation populates options.
    let active_gen = rt
        .state
        .terminal_picker
        .as_ref()
        .expect("picker open")
        .scan_generation;
    rt.state
        .apply_terminal_scan_results(active_gen + 99, vec![]);
    assert!(
        !rt.state
            .terminal_picker
            .as_ref()
            .expect("picker")
            .items
            .is_empty()
    );

    let scanned = vec![
        TerminalOption {
            preference: TerminalPreference::Known(KnownTerminal::Terminal),
            display_name: "Terminal".to_owned(),
            app_path: Some(PathBuf::from("/System/Applications/Utilities/Terminal.app")),
            available: true,
            is_default: true,
        },
        TerminalOption {
            preference: TerminalPreference::Known(KnownTerminal::Ghostty),
            display_name: "Ghostty".to_owned(),
            app_path: Some(PathBuf::from("/Applications/Ghostty.app")),
            available: true,
            is_default: false,
        },
        TerminalOption {
            preference: TerminalPreference::Known(KnownTerminal::Alacritty),
            display_name: "Alacritty".to_owned(),
            app_path: Some(PathBuf::from("/Applications/Alacritty.app")),
            available: true,
            is_default: false,
        },
    ];
    rt.state
        .apply_terminal_scan_results(active_gen, scanned.clone());
    assert_eq!(
        rt.state.terminal_picker.as_ref().expect("picker").selected,
        0
    );

    // Down + Enter selects Ghostty, persists to `state.conf`, and closes picker cleanly.
    rt.key(KeyEvent {
        key: Key::Down,
        mods: Mods::default(),
    });
    rt.key(KeyEvent {
        key: Key::Enter,
        mods: Mods::default(),
    });
    rt.frame(0.0);
    assert_eq!(
        rt.state.terminal_app,
        TerminalPreference::Known(KnownTerminal::Ghostty)
    );
    assert!(rt.state.terminal_picker.is_none());
    assert_eq!(
        state_store::load_from_path(&state_file).terminal_app,
        TerminalPreference::Known(KnownTerminal::Ghostty)
    );

    // Re-open picker -> highlights Ghostty (index 1); Escape closes without changing preference.
    rt.state.open_terminal_picker_with_items(scanned);
    assert_eq!(
        rt.state.terminal_picker.as_ref().expect("picker").selected,
        1
    );
    rt.key(KeyEvent {
        key: Key::Down,
        mods: Mods::default(),
    });
    rt.key(KeyEvent {
        key: Key::Escape,
        mods: Mods::default(),
    });
    rt.frame(0.0);
    assert!(rt.state.terminal_picker.is_none());
    assert_eq!(
        rt.state.terminal_app,
        TerminalPreference::Known(KnownTerminal::Ghostty)
    );

    // Choose Other… via native file dialog: invalid file is rejected, valid `.app` persists.
    rt.update(|s, tx| s.choose_custom_terminal_app(tx));
    rt.frame(0.0);
    assert!(rt.file_dialog().is_some());
    rt.resolve_file_dialog(Some(invalid_file))
        .expect("resolve invalid file");
    rt.frame(0.0);
    assert_eq!(
        rt.state.terminal_app,
        TerminalPreference::Known(KnownTerminal::Ghostty)
    );
    assert!(
        rt.state
            .status_notice
            .as_deref()
            .is_some_and(|n| n.contains(".app"))
    );

    rt.update(|s, tx| s.choose_custom_terminal_app(tx));
    rt.frame(0.0);
    rt.resolve_file_dialog(Some(custom_app.clone()))
        .expect("resolve custom app");
    rt.frame(0.0);
    assert_eq!(
        rt.state.terminal_app,
        TerminalPreference::Custom(custom_app.clone())
    );
    assert_eq!(
        state_store::load_from_path(&state_file).terminal_app,
        TerminalPreference::Custom(custom_app)
    );
}

#[test]
fn copy_path_option_cmd_c_copies_plain_text_for_single_multi_parent_and_pane_background() {
    let (_root, left, right) = temp_workspace("copy-path");
    std::fs::write(left.join("alpha.txt"), b"alpha").expect("write alpha");
    std::fs::write(left.join("beta.txt"), b"beta").expect("write beta");

    let mem = rune::clipboard::memory();
    let mut rt = runtime_with_keys(real_dir_state(&left, &right));
    rt.use_clipboard(&mem);

    let cmd_alt = Mods::CMD | Mods::ALT;
    let alpha_path = left.join("alpha.txt");
    let beta_path = left.join("beta.txt");

    // 1. Single selection: `⌥⌘C` writes plain POSIX path with zero file-URL attachments.
    let alpha_idx = entry_index(&rt.state.left, "alpha.txt");
    let _ = rt.state.left.select_index(alpha_idx);
    send_key(&mut rt, Key::Text("c".into()), cmd_alt);
    rt.frame(0.0);
    let clip = mem.content().expect("single path clipboard content");
    assert_eq!(clip.text(), alpha_path.to_string_lossy().as_ref());
    assert!(clip.files().is_empty());
    assert_eq!(
        rt.state.status_notice.as_deref(),
        Some("Copied path for \"alpha.txt\"")
    );

    // A subsequent `⌘V` must see zero clipboard files and not copy any file.
    send_key(&mut rt, Key::Tab, Mods::default());
    send_key(&mut rt, Key::Command('v'), Mods::CMD);
    rt.frame(0.0);
    assert_eq!(
        rt.state.status_notice.as_deref(),
        Some("No files in clipboard")
    );
    assert!(!right.join("alpha.txt").exists());

    // 2. Multi-selection: `⌥⌘C` joins absolute POSIX paths with `\n` in display order.
    send_key(&mut rt, Key::Tab, Mods::default());
    let alpha_idx = entry_index(&rt.state.left, "alpha.txt");
    let beta_idx = entry_index(&rt.state.left, "beta.txt");
    let _ = rt.state.left.select_index(alpha_idx);
    assert!(rt.state.left.select_range_to(beta_idx));
    send_key(&mut rt, Key::Text("c".into()), cmd_alt);
    rt.frame(0.0);
    let clip = mem.content().expect("multi path clipboard content");
    assert_eq!(
        clip.text(),
        format!("{}\n{}", alpha_path.display(), beta_path.display())
    );
    assert!(clip.files().is_empty());
    assert_eq!(rt.state.status_notice.as_deref(), Some("Copied 2 paths"));

    // 3. Cursor on synthetic `..` parent row falls back to the active pane's current directory.
    let _ = rt.state.left.select_index(0);
    send_key(&mut rt, Key::Text("c".into()), cmd_alt);
    rt.frame(0.0);
    let clip = mem.content().expect("fallback cwd clipboard content");
    assert_eq!(clip.text(), left.to_string_lossy().as_ref());
    assert!(clip.files().is_empty());
    assert!(
        rt.state
            .status_notice
            .as_deref()
            .is_some_and(|n| n.starts_with("Copied path \""))
    );

    // 4. Empty pane background `Copy Folder Path` copies that pane's cwd and activates it.
    rt.update(|s, tx| s.handle_context_menu_action(PaneSide::Right, CTX_COPY_PANE_PATH, tx));
    rt.frame(0.0);
    assert_eq!(rt.state.active, PaneSide::Right);
    let clip = mem.content().expect("pane cwd clipboard content");
    assert_eq!(clip.text(), right.to_string_lossy().as_ref());
    assert!(clip.files().is_empty());

    // 5. Window-closed standby rejects menu-triggered path copy cleanly.
    rt.state.window_closed = true;
    let mut copied = true;
    rt.update(|s, tx| {
        copied = s.copy_selected_paths_to_clipboard(tx);
    });
    assert!(!copied);
}

#[test]
fn reveal_in_finder_option_cmd_r_handles_single_batch_fallback_overflow_errors_and_standby() {
    let (_root, left, right) = temp_workspace("reveal-finder");
    std::fs::write(left.join("alpha.txt"), b"alpha").expect("write alpha");
    std::fs::write(left.join("beta.txt"), b"beta").expect("write beta");

    let mut rt = runtime_with_keys(real_dir_state(&left, &right));
    let cmd_alt = Mods::CMD | Mods::ALT;
    let alpha_path = left.join("alpha.txt");
    let beta_path = left.join("beta.txt");

    // 1. Single entry selection reveals that entry via `-R`.
    let alpha_idx = entry_index(&rt.state.left, "alpha.txt");
    let _ = rt.state.left.select_index(alpha_idx);
    send_key(&mut rt, Key::Text("r".into()), cmd_alt);
    assert_eq!(
        rt.state.last_finder_launch,
        Some(FinderLaunchRequest::Reveal(vec![alpha_path.clone()]))
    );
    assert_eq!(
        rt.state.status_notice.as_deref(),
        Some("Revealed \"alpha.txt\" in Finder")
    );

    // 2. Multi-selection reveals all selected items in one batch.
    let beta_idx = entry_index(&rt.state.left, "beta.txt");
    assert!(rt.state.left.select_range_to(beta_idx));
    send_key(&mut rt, Key::Text("r".into()), cmd_alt);
    assert_eq!(
        rt.state.last_finder_launch,
        Some(FinderLaunchRequest::Reveal(vec![alpha_path, beta_path]))
    );
    assert_eq!(
        rt.state.status_notice.as_deref(),
        Some("Revealed 2 items in Finder")
    );

    // 3. Cursor on `..` (no real entry selected) falls back to opening the active pane's cwd.
    let _ = rt.state.left.select_index(0);
    send_key(&mut rt, Key::Text("r".into()), cmd_alt);
    assert_eq!(
        rt.state.last_finder_launch,
        Some(FinderLaunchRequest::OpenDir(left.clone()))
    );
    assert!(
        rt.state
            .status_notice
            .as_deref()
            .is_some_and(|n| n.ends_with(" in Finder"))
    );

    // 4. Selection exceeding MAX_REVEAL_BATCH falls back to opening cwd with a clear notice.
    let mut many_entries = vec![DirEntry::from_parts(
        "..".to_owned(),
        left.parent().unwrap_or(&left).to_path_buf(),
        EntryKind::Parent,
        None,
        "—".to_owned(),
    )];
    for idx in 0..=MAX_REVEAL_BATCH {
        let name = format!("item-{idx:03}.txt");
        many_entries.push(DirEntry::from_parts(
            name.clone(),
            left.join(&name),
            EntryKind::File,
            Some(1),
            "—".to_owned(),
        ));
    }
    rt.state.left = PaneState::with_entries(left.clone(), many_entries, 1);
    assert!(rt.state.left.select_all());
    assert_eq!(rt.state.left.action_target_count(), MAX_REVEAL_BATCH + 1);
    send_key(&mut rt, Key::Text("r".into()), cmd_alt);
    assert_eq!(
        rt.state.last_finder_launch,
        Some(FinderLaunchRequest::OpenDir(left.clone()))
    );
    assert!(
        rt.state
            .status_notice
            .as_deref()
            .is_some_and(|n| n.contains("exceeds reveal limit"))
    );

    // 5. Unreadable pane refuses Open in Finder with explicit status notice.
    rt.state.last_finder_launch = None;
    rt.state.right.load_state = PaneLoadState::Error("Permission denied".to_owned());
    rt.update(|s, tx| {
        assert!(!s.open_pane_in_finder(PaneSide::Right, tx));
    });
    assert!(rt.state.last_finder_launch.is_none());
    assert_eq!(
        rt.state.status_notice.as_deref(),
        Some("Cannot open in Finder: directory unavailable")
    );

    // 6. Launch errors surface cleanly in the status bar.
    rt.state.finish_finder_launch(
        &FinderDispatch::Reveal {
            paths: vec![left.join("gone.txt")],
            single_name: Some("gone.txt".to_owned()),
        },
        Err(FinderLaunchError::PathNotFound {
            path: left.join("gone.txt"),
        }),
    );
    assert!(
        rt.state
            .status_notice
            .as_deref()
            .is_some_and(|n| n.contains("\"gone.txt\" no longer exists"))
    );

    // 7. Window-closed standby ignores Reveal/Open in Finder cleanly.
    rt.state.last_finder_launch = None;
    rt.state.window_closed = true;
    rt.update(|s, tx| {
        assert!(!s.reveal_active_in_finder(tx));
        assert!(!s.open_pane_in_finder(PaneSide::Left, tx));
    });
    assert!(rt.state.last_finder_launch.is_none());
}

#[test]
fn external_shortcuts_yield_to_inline_text_inputs_and_modal_overlays() {
    let (_root, left, right) = temp_workspace("external-modal-guard");
    std::fs::write(left.join("doc.txt"), b"doc").expect("write doc");

    let mem = rune::clipboard::memory();
    let mut rt = runtime_with_keys(real_dir_state(&left, &right));
    rt.use_clipboard(&mem);
    let cmd_alt = Mods::CMD | Mods::ALT;

    // 1. Bookmarks popover blocks `⌥⌘C` and `⌥⌘R`.
    rt.update(|s, tx| {
        let _ = s.open_bookmarks_popover(tx);
    });
    send_key(&mut rt, Key::Text("c".into()), cmd_alt);
    send_key(&mut rt, Key::Text("r".into()), cmd_alt);
    rt.frame(0.0);
    assert!(mem.content().is_none());
    assert!(rt.state.last_finder_launch.is_none());
    rt.state.close_bookmarks_popover();

    // 2. Terminal picker popover blocks `⌥⌘C` and `⌥⌘R`.
    rt.state.open_terminal_picker_with_items(Vec::new());
    send_key(&mut rt, Key::Text("c".into()), cmd_alt);
    send_key(&mut rt, Key::Text("r".into()), cmd_alt);
    rt.frame(0.0);
    assert!(mem.content().is_none());
    assert!(rt.state.last_finder_launch.is_none());
    rt.state.close_terminal_picker();

    // 3. Conflict banner blocks `⌥⌘C` and `⌥⌘R`.
    rt.state.pending_conflict = Some(ConflictPrompt::single(ConflictInfo {
        kind: TransferKind::Copy,
        src: Location::Local(left.join("doc.txt")),
        dst_dir: Location::Local(right.clone()),
        target_name: "doc.txt".to_owned(),
        allow_overwrite: true,
    }));
    send_key(&mut rt, Key::Text("c".into()), cmd_alt);
    send_key(&mut rt, Key::Text("r".into()), cmd_alt);
    rt.frame(0.0);
    assert!(mem.content().is_none());
    assert!(rt.state.last_finder_launch.is_none());
    rt.state.pending_conflict = None;

    // 4. Focused inline text input yields cleanly (`on_key_capture` returns `false`).
    let mut rt_text = runtime_with_view(real_dir_state(&left, &right));
    rt_text.use_clipboard(&mem);
    rt_text.update(|s, tx| {
        assert!(s.start_rename(tx));
    });
    rt_text.frame(0.0);
    let mut copy_consumed = true;
    let mut reveal_consumed = true;
    rt_text.update(|s, tx| {
        copy_consumed = s.on_key_capture(
            &KeyEvent {
                key: Key::Text("c".into()),
                mods: cmd_alt,
            },
            tx,
        );
        reveal_consumed = s.on_key_capture(
            &KeyEvent {
                key: Key::Text("r".into()),
                mods: cmd_alt,
            },
            tx,
        );
    });
    assert!(!copy_consumed);
    assert!(!reveal_consumed);
    assert!(mem.content().is_none());
    assert!(rt_text.state.last_finder_launch.is_none());
}

#[test]
fn external_context_menus_expose_copy_path_and_finder_actions_and_dispatch() {
    let (_root, left, right) = temp_workspace("external-ctx");
    let sub_dir = left.join("subdir");
    std::fs::create_dir(&sub_dir).expect("create subdir");
    let file_path = left.join("notes.md");
    std::fs::write(&file_path, b"notes").expect("write notes");

    let mem = rune::clipboard::memory();
    let mut rt = runtime_with_keys(real_dir_state(&left, &right));
    rt.use_clipboard(&mem);

    // 1. Single file entry includes Reveal in Finder & Copy Path (and omits Open in Terminal).
    let file_entry = rt
        .state
        .left
        .entries
        .iter()
        .find(|e| e.name == "notes.md")
        .cloned()
        .expect("notes.md entry");
    let file_menu = rt.state.build_entry_context_menu(&file_entry);
    assert!(file_menu.find(CTX_OPEN_TERMINAL_ENTRY).is_none());
    assert_eq!(
        file_menu.find(CTX_REVEAL_IN_FINDER).map(|i| i.title()),
        Some("Reveal in Finder")
    );
    assert_eq!(
        file_menu.find(CTX_COPY_PATH).map(|i| i.title()),
        Some("Copy Path")
    );

    // 2. Regular directory entry includes Open in Terminal, Reveal in Finder, and Copy Path.
    let dir_entry = rt
        .state
        .left
        .entries
        .iter()
        .find(|e| e.name == "subdir")
        .cloned()
        .expect("subdir entry");
    let dir_menu = rt.state.build_entry_context_menu(&dir_entry);
    assert!(dir_menu.find(CTX_OPEN_TERMINAL_ENTRY).is_some());
    assert!(dir_menu.find(CTX_REVEAL_IN_FINDER).is_some());
    assert!(dir_menu.find(CTX_COPY_PATH).is_some());

    // 3. Batch multi-selection menu includes Reveal in Finder & Copy N Paths.
    let batch_menu = rt.state.build_batch_context_menu(2);
    assert_eq!(
        batch_menu.find(CTX_REVEAL_IN_FINDER).map(|i| i.title()),
        Some("Reveal in Finder")
    );
    assert_eq!(
        batch_menu.find(CTX_COPY_PATH).map(|i| i.title()),
        Some("Copy 2 Paths")
    );

    // 4. Synthetic `..` parent menu stays minimal and omits Finder/Copy Path items.
    let parent_menu = rt.state.build_parent_context_menu(PaneSide::Left);
    assert!(parent_menu.find(CTX_REVEAL_IN_FINDER).is_none());
    assert!(parent_menu.find(CTX_COPY_PATH).is_none());
    assert!(parent_menu.find(CTX_OPEN_FINDER_PANE).is_none());
    assert!(parent_menu.find(CTX_COPY_PANE_PATH).is_none());

    // 5. Empty pane background menu exposes Open in Finder & Copy Folder Path, and disables
    // only Open in Finder (while keeping Copy Folder Path enabled) on unreadable panes.
    let pane_ok = rt.state.build_pane_context_menu(PaneSide::Left, 0);
    assert_eq!(
        pane_ok
            .find(CTX_OPEN_FINDER_PANE)
            .map(|i| (i.title(), i.is_enabled())),
        Some(("Open in Finder", true))
    );
    assert_eq!(
        pane_ok
            .find(CTX_COPY_PANE_PATH)
            .map(|i| (i.title(), i.is_enabled())),
        Some(("Copy Folder Path", true))
    );

    rt.state.right.load_state = PaneLoadState::Error("Unavailable".to_owned());
    let pane_err = rt.state.build_pane_context_menu(PaneSide::Right, 0);
    assert!(
        pane_err
            .find(CTX_OPEN_FINDER_PANE)
            .is_some_and(|i| !i.is_enabled())
    );
    assert!(
        pane_err
            .find(CTX_COPY_PANE_PATH)
            .is_some_and(|i| i.is_enabled())
    );

    // 6. Dispatching row/pane actions executes Reveal in Finder, Open in Finder, and Copy Path.
    let file_idx = entry_index(&rt.state.left, "notes.md");
    let _ = rt.state.left.select_index(file_idx);
    rt.update(|s, tx| {
        s.handle_context_menu_action(PaneSide::Left, CTX_REVEAL_IN_FINDER, tx);
    });
    assert_eq!(
        rt.state.last_finder_launch,
        Some(FinderLaunchRequest::Reveal(vec![file_path.clone()]))
    );

    rt.update(|s, tx| {
        s.handle_context_menu_action(PaneSide::Left, CTX_COPY_PATH, tx);
    });
    rt.frame(0.0);
    assert_eq!(
        mem.content().map(|c| c.text().to_owned()),
        Some(file_path.to_string_lossy().into_owned())
    );

    rt.update(|s, tx| {
        s.handle_context_menu_action(PaneSide::Left, CTX_OPEN_FINDER_PANE, tx);
    });
    assert_eq!(
        rt.state.last_finder_launch,
        Some(FinderLaunchRequest::OpenDir(left))
    );
}

#[test]
fn escape_precedence_cancels_active_transfer_after_modals_and_before_preview_and_selection() {
    let (_root, left, right) = temp_workspace("esc-cancel-precedence");
    std::fs::write(left.join("alpha.txt"), b"alpha").expect("write alpha");
    std::fs::write(left.join("beta.txt"), b"beta").expect("write beta");

    let mut rt = runtime_with_keys(real_dir_state(&left, &right));
    let control = TransferControl::new();
    rt.state.active_op = Some(ActiveOp::for_transfer(
        1,
        VecDeque::new(),
        BatchProgress::single(TransferKind::Copy),
        TransferItem {
            src: Location::Local(left.join("alpha.txt")),
            dst_dir: Location::Local(right.clone()),
        },
        control.clone(),
        LiveOpProgress {
            kind: OpProgressKind::Copy,
            entry_name: "alpha.txt".to_owned(),
            current_item: 1,
            total_items: 1,
            bytes_done: 0,
            bytes_total: Some(1_000),
            files_done: 0,
        },
    ));

    // 1. Conflict banner takes precedence over active transfer on Escape.
    rt.state.pending_conflict = Some(ConflictPrompt::single(ConflictInfo {
        kind: TransferKind::Copy,
        src: Location::Local(left.join("alpha.txt")),
        dst_dir: Location::Local(right.clone()),
        target_name: "alpha.txt".to_owned(),
        allow_overwrite: true,
    }));
    send_key(&mut rt, Key::Escape, Mods::default());
    assert!(rt.state.pending_conflict.is_none());
    assert!(!control.is_cancelled());

    // 2. Bookmarks popover takes precedence over active transfer on Escape.
    rt.state.open_bookmarks_popover_with_items(Vec::new());
    send_key(&mut rt, Key::Escape, Mods::default());
    assert!(rt.state.bookmarks_popover.is_none());
    assert!(!control.is_cancelled());

    // 3. Terminal picker takes precedence over active transfer on Escape.
    rt.state.open_terminal_picker_with_items(Vec::new());
    send_key(&mut rt, Key::Escape, Mods::default());
    assert!(rt.state.terminal_picker.is_none());
    assert!(!control.is_cancelled());

    // 4. With Quick Look and multi-selection open, Escape cancels active transfer FIRST
    // without closing Quick Look or clearing selection.
    rt.state.left.select_all();
    send_key(&mut rt, Key::Text(" ".to_owned()), Mods::default());
    assert!(rt.state.preview.is_some());
    assert!(rt.state.left.has_multi_selection());

    send_key(&mut rt, Key::Escape, Mods::default());
    assert!(control.is_cancelled());
    assert!(rt.state.active_op.as_ref().is_some_and(|op| op.cancelling));
    assert_eq!(rt.state.status_notice.as_deref(), Some("Cancelling…"));
    assert!(rt.state.preview.is_some());
    assert!(rt.state.left.has_multi_selection());

    // Repeated Escape while cancelling stays idempotent and keeps preview intact.
    send_key(&mut rt, Key::Escape, Mods::default());
    assert!(rt.state.preview.is_some());

    // Once the transfer clears, Escape closes Quick Look as normal.
    rt.state.active_op = None;
    send_key(&mut rt, Key::Escape, Mods::default());
    assert!(rt.state.preview.is_none());
}

#[test]
fn context_menu_dispatch_runs_compress_and_extract_end_to_end() {
    let (_root, left, right) = temp_workspace("ctx-archive-dispatch");
    std::fs::write(left.join("report.txt"), b"quarterly numbers").expect("write report");

    let mut rt = runtime_with_keys(real_dir_state(&left, &right));
    let report_idx = entry_index(&rt.state.left, "report.txt");
    rt.state.left.select_index(report_idx);

    rt.update(|s, tx| s.handle_context_menu_action(PaneSide::Left, CTX_COMPRESS, tx));
    assert!(left.join("report.zip").is_file());
    assert_eq!(
        rt.state.left.selected_entry().map(|e| e.name.as_str()),
        Some("report.zip")
    );

    rt.update(|s, tx| s.handle_context_menu_action(PaneSide::Left, CTX_EXTRACT, tx));
    assert!(left.join("report 2.txt").is_file());
    assert_eq!(
        std::fs::read(left.join("report 2.txt")).expect("read extracted"),
        b"quarterly numbers"
    );
    assert_eq!(
        rt.state.left.selected_entry().map(|e| e.name.as_str()),
        Some("report 2.txt")
    );
}

#[test]
fn editor_picker_saves_preference_launches_pending_targets_and_handles_choose_other_and_errors() {
    use crate::editor::{EditorLaunchError, EditorOption, EditorPreference, KnownEditor};

    let (root, left, _right) = temp_workspace("editor-picker");
    let state_file = root.join("app-support").join("state.conf");
    let target_file = left.join("notes.md");
    std::fs::write(&target_file, "# Notes\n").expect("write notes.md");
    let custom_app = root.join("CustomEditor.app");
    let invalid_file = root.join("not_an_app.txt");
    std::fs::create_dir_all(&custom_app).expect("fake custom .app");
    std::fs::write(&invalid_file, "nope").expect("plain file");

    let mut rt = runtime_with_keys(AppState::from_persisted(
        left.clone(),
        Some(root.to_path_buf()),
        None,
        PersistedState::default(),
        Some(state_file.clone()),
    ));

    // Startup defaults to unconfigured (`None`) and keeps picker closed (zero startup scan).
    assert_eq!(rt.state.editor_app, None);
    assert!(rt.state.editor_picker.is_none());

    // 1. Direct `zeropane > Editor App…` saves preference without launching any file, and reopens
    // from closed standby cleanly.
    rt.state
        .undo_stack
        .push_back(crate::ops::UndoEntry::CreateFolder {
            path: left.join("demo-dir"),
        });
    rt.state.window_closed = true;
    rt.update(|s, tx| {
        assert!(s.open_editor_picker(tx));
    });
    assert!(!rt.state.window_closed);
    assert!(rt.state.editor_picker.is_some());
    assert_eq!(
        rt.state.standard_undo_state(),
        rune::StandardUndoState {
            undo: rune::StandardUndoItem::disabled(),
            redo: rune::StandardUndoItem::disabled(),
        },
        "modal editor picker must disable file Undo/Redo"
    );

    // Stale scan generation is ignored; matching generation replaces items.
    let active_gen = rt
        .state
        .editor_picker
        .as_ref()
        .expect("picker open")
        .scan_generation;
    rt.state.apply_editor_scan_results(active_gen + 42, vec![]);
    assert!(
        !rt.state
            .editor_picker
            .as_ref()
            .expect("picker")
            .items
            .is_empty()
    );

    let scanned = vec![
        EditorOption {
            preference: EditorPreference::Known(KnownEditor::VsCode),
            display_name: "Visual Studio Code".to_owned(),
            app_path: Some(PathBuf::from("/Applications/Visual Studio Code.app")),
            available: true,
        },
        EditorOption {
            preference: EditorPreference::Known(KnownEditor::Zed),
            display_name: "Zed".to_owned(),
            app_path: Some(PathBuf::from("/Applications/Zed.app")),
            available: true,
        },
    ];
    rt.state
        .apply_editor_scan_results(active_gen, scanned.clone());

    assert!(rt.state.editor_picker_move_down());
    rt.update(|s, tx| {
        assert!(s.activate_editor_picker_selected(tx));
    });
    assert_eq!(
        rt.state.editor_app,
        Some(EditorPreference::Known(KnownEditor::Zed))
    );
    assert!(rt.state.editor_picker.is_none());
    assert!(rt.state.last_editor_launch.is_none());
    assert_eq!(rt.state.status_notice.as_deref(), Some("Editor set to Zed"));
    assert_eq!(
        state_store::load_from_path(&state_file).editor_app,
        Some(EditorPreference::Known(KnownEditor::Zed))
    );

    // 2. First-use pending launch: when unconfigured, picking an editor immediately persists and
    // launches the pending target(s).
    rt.state.editor_app = None;
    rt.update(|s, tx| {
        assert!(s.launch_paths_in_editor(vec![target_file.clone()], tx));
    });
    assert!(rt.state.last_editor_launch.is_none());
    assert_eq!(
        rt.state
            .editor_picker
            .as_ref()
            .and_then(|p| p.pending_launch.as_ref()),
        Some(&vec![target_file.clone()])
    );
    let pending_gen = rt
        .state
        .editor_picker
        .as_ref()
        .expect("pending picker")
        .scan_generation;
    rt.state.apply_editor_scan_results(pending_gen, scanned);
    rt.update(|s, tx| {
        assert!(s.select_editor_picker_index(1, tx));
    });
    assert_eq!(
        rt.state.editor_app,
        Some(EditorPreference::Known(KnownEditor::Zed))
    );
    assert!(rt.state.editor_picker.is_none());
    assert_eq!(
        rt.state.last_editor_launch,
        Some((
            EditorPreference::Known(KnownEditor::Zed),
            vec![target_file.clone()]
        ))
    );
    assert_eq!(
        rt.state.status_notice.as_deref(),
        Some("Opened \"notes.md\" in Zed")
    );

    // 3. Closing the picker discards pending targets cleanly without mutating preference or launching.
    rt.state.editor_app = None;
    rt.state.last_editor_launch = None;
    rt.update(|s, tx| {
        assert!(s.launch_paths_in_editor(vec![target_file.clone()], tx));
    });
    assert!(rt.state.close_editor_picker());
    assert!(rt.state.editor_picker.is_none());
    assert!(rt.state.editor_app.is_none());
    assert!(rt.state.last_editor_launch.is_none());

    // 4. Choose Other… with pending launch: invalid file keeps picker open without launching;
    // valid `.app` persists and immediately launches pending target(s).
    rt.update(|s, tx| {
        assert!(s.launch_paths_in_editor(vec![target_file.clone()], tx));
    });
    rt.update(|s, tx| s.choose_custom_editor_app(tx));
    rt.frame(0.0);
    assert!(rt.file_dialog().is_some());
    rt.resolve_file_dialog(Some(invalid_file))
        .expect("resolve invalid file");
    rt.frame(0.0);
    assert!(rt.state.editor_app.is_none());
    assert!(rt.state.editor_picker.is_some());
    assert!(rt.state.last_editor_launch.is_none());
    assert!(
        rt.state
            .status_notice
            .as_deref()
            .is_some_and(|n| n.contains(".app"))
    );

    rt.update(|s, tx| s.choose_custom_editor_app(tx));
    rt.frame(0.0);
    rt.resolve_file_dialog(Some(custom_app.clone()))
        .expect("resolve custom app");
    rt.frame(0.0);
    assert_eq!(
        rt.state.editor_app,
        Some(EditorPreference::Custom(custom_app.clone()))
    );
    assert!(rt.state.editor_picker.is_none());
    assert_eq!(
        rt.state.last_editor_launch,
        Some((
            EditorPreference::Custom(custom_app.clone()),
            vec![target_file.clone()]
        ))
    );
    assert_eq!(
        state_store::load_from_path(&state_file).editor_app,
        Some(EditorPreference::Custom(custom_app))
    );

    // 5. Missing configured app launch error surfaces explicit guidance without fallback.
    rt.state.finish_editor_launch(
        &EditorPreference::Known(KnownEditor::Zed),
        std::slice::from_ref(&target_file),
        Err(EditorLaunchError::AppNotFound {
            display_name: "Zed".to_owned(),
        }),
    );
    let notice = rt.state.status_notice.as_deref().expect("missing notice");
    assert!(notice.contains("Zed"));
    assert!(notice.contains("Editor App"));
}

#[test]
fn open_in_editor_enforces_local_eligibility_app_bundle_filtering_batch_cap_and_remote_zip_guards()
{
    use crate::editor::{EditorPreference, KnownEditor, MAX_EDITOR_OPEN_BATCH};
    use crate::location::{SshTarget, ZipPath};

    let (_root, left, right) = temp_workspace("editor-targeting");
    let file_path = left.join("main.rs");
    let dir_path = left.join("subdir");
    let app_path = left.join("Demo.app");
    std::fs::write(&file_path, "fn main() {}\n").expect("write main.rs");
    std::fs::create_dir_all(&dir_path).expect("create subdir");
    std::fs::create_dir_all(&app_path).expect("create Demo.app");

    let mut rt = runtime_with_keys(real_dir_state(&left, &right));
    rt.state.editor_app = Some(EditorPreference::Known(KnownEditor::VsCode));

    // 1. Single regular file launches cleanly.
    let file_idx = entry_index(&rt.state.left, "main.rs");
    rt.state.left.select_index(file_idx);
    rt.update(|s, tx| {
        assert!(s.open_active_selection_in_editor(tx));
    });
    assert_eq!(
        rt.state.last_editor_launch,
        Some((
            EditorPreference::Known(KnownEditor::VsCode),
            vec![file_path.clone()]
        ))
    );
    assert_eq!(
        rt.state.status_notice.as_deref(),
        Some("Opened \"main.rs\" in Visual Studio Code")
    );

    // 2. Single regular directory launches cleanly.
    let dir_idx = entry_index(&rt.state.left, "subdir");
    rt.state.left.select_index(dir_idx);
    rt.update(|s, tx| {
        assert!(s.open_active_selection_in_editor(tx));
    });
    assert_eq!(
        rt.state.last_editor_launch,
        Some((
            EditorPreference::Known(KnownEditor::VsCode),
            vec![dir_path.clone()]
        ))
    );

    // 3. Mixed multi-selection filters out `.app` bundles while passing regular files & dirs.
    rt.state.last_editor_launch = None;
    assert!(rt.state.left.select_all());
    rt.update(|s, tx| {
        assert!(s.open_active_selection_in_editor(tx));
    });
    let launched_paths = rt
        .state
        .last_editor_launch
        .as_ref()
        .map(|(_, paths)| paths.clone())
        .expect("mixed launch recorded");
    assert_eq!(launched_paths.len(), 2);
    assert!(launched_paths.contains(&dir_path));
    assert!(launched_paths.contains(&file_path));
    assert!(!launched_paths.contains(&app_path));
    assert_eq!(
        rt.state.status_notice.as_deref(),
        Some("Opened 2 items in Visual Studio Code")
    );

    // 4. Selecting only a `.app` bundle is refused with explicit feedback.
    rt.state.last_editor_launch = None;
    let app_idx = entry_index(&rt.state.left, "Demo.app");
    rt.state.left.select_index(app_idx);
    rt.update(|s, tx| {
        assert!(!s.open_active_selection_in_editor(tx));
    });
    assert!(rt.state.last_editor_launch.is_none());
    assert_eq!(
        rt.state.status_notice.as_deref(),
        Some("Cannot open .app bundles in editor")
    );

    // 5. Cursor on `..` is refused without opening parent or cwd.
    rt.state.left.select_index(0);
    rt.update(|s, tx| {
        assert!(!s.open_active_selection_in_editor(tx));
    });
    assert!(rt.state.last_editor_launch.is_none());
    assert_eq!(
        rt.state.status_notice.as_deref(),
        Some("Select a file or folder to open in editor")
    );

    // 6. Empty pane background action opens the pane's current local directory.
    rt.update(|s, tx| {
        assert!(s.open_pane_in_editor(PaneSide::Left, tx));
    });
    assert_eq!(
        rt.state.last_editor_launch,
        Some((
            EditorPreference::Known(KnownEditor::VsCode),
            vec![left.clone()]
        ))
    );

    // 7. Batch selection exceeding MAX_EDITOR_OPEN_BATCH is refused safely.
    rt.state.last_editor_launch = None;
    let mut many_entries = vec![DirEntry::parent_row(
        left.parent().unwrap_or(&left).to_path_buf(),
    )];
    for idx in 0..=MAX_EDITOR_OPEN_BATCH {
        let name = format!("f-{idx:03}.txt");
        many_entries.push(DirEntry::from_parts(
            name.clone(),
            left.join(&name),
            EntryKind::File,
            Some(4),
            "—".to_owned(),
        ));
    }
    rt.state.left = PaneState::with_entries(left.clone(), many_entries, 1);
    assert!(rt.state.left.select_all());
    rt.update(|s, tx| {
        assert!(!s.open_active_selection_in_editor(tx));
    });
    assert!(rt.state.last_editor_launch.is_none());
    assert_eq!(
        rt.state.status_notice.as_deref(),
        Some("Too many items selected to open in editor (max 100)")
    );

    // 8. Error pane is refused.
    rt.state.left.load_state = PaneLoadState::Error("Permission denied".to_owned());
    rt.update(|s, tx| {
        assert!(!s.open_active_selection_in_editor(tx));
    });
    assert_eq!(
        rt.state.status_notice.as_deref(),
        Some("Cannot open in editor: directory unavailable")
    );
    rt.update(|s, tx| {
        assert!(!s.open_pane_in_editor(PaneSide::Left, tx));
    });
    assert_eq!(
        rt.state.status_notice.as_deref(),
        Some("Cannot open in editor: directory unavailable")
    );

    // 9. Remote SSH pane is refused with explicit notice.
    let remote_loc = Location::ssh(SshTarget::new("prod-web"), "/srv/app");
    rt.state.left = PaneState::with_entries(
        remote_loc,
        vec![DirEntry::from_parts(
            "app.conf".to_owned(),
            Location::ssh(SshTarget::new("prod-web"), "/srv/app/app.conf"),
            EntryKind::File,
            Some(32),
            "1m ago".to_owned(),
        )],
        0,
    );
    rt.update(|s, tx| {
        assert!(!s.open_active_selection_in_editor(tx));
    });
    assert!(rt.state.last_editor_launch.is_none());
    assert_eq!(
        rt.state.status_notice.as_deref(),
        Some("Open in Editor is only available for local files and folders")
    );
    rt.update(|s, tx| {
        assert!(!s.open_pane_in_editor(PaneSide::Left, tx));
    });
    assert_eq!(
        rt.state.status_notice.as_deref(),
        Some("Open in Editor is only available for local files and folders")
    );

    // 10. Virtual `.zip` pane is refused with explicit notice.
    let zip_root = Location::Zip(ZipPath::root(left.join("bundle.zip")));
    rt.state.left = PaneState::with_entries(
        zip_root,
        vec![DirEntry::from_parts(
            "readme.txt".to_owned(),
            Location::Zip(ZipPath::new(left.join("bundle.zip"), "readme.txt")),
            EntryKind::File,
            Some(12),
            "1m ago".to_owned(),
        )],
        0,
    );
    rt.update(|s, tx| {
        assert!(!s.open_active_selection_in_editor(tx));
    });
    assert!(rt.state.last_editor_launch.is_none());
    assert_eq!(
        rt.state.status_notice.as_deref(),
        Some("Open in Editor is only available for local files and folders")
    );
}

#[test]
fn f4_shortcut_routes_first_use_picker_multi_selection_context_menu_and_modal_guards() {
    use crate::editor::{EditorPreference, KnownEditor};

    let (_root, left, right) = temp_workspace("f4-shortcut");
    let notes = left.join("notes.md");
    let app = left.join("Tool.app");
    std::fs::write(&notes, "hello\n").expect("write notes.md");
    std::fs::create_dir_all(&app).expect("create Tool.app");

    let mut rt = runtime_with_keys(real_dir_state(&left, &right));
    let notes_idx = entry_index(&rt.state.left, "notes.md");
    rt.state.left.select_index(notes_idx);

    // First-use F4 when unconfigured opens picker with pending target, then Enter launches immediately.
    send_key(&mut rt, Key::Function(4), Mods::default());
    assert!(rt.state.editor_picker.is_some());
    assert!(rt.state.last_editor_launch.is_none());
    send_key(&mut rt, Key::Enter, Mods::default());
    assert!(rt.state.editor_picker.is_none());
    assert_eq!(
        rt.state.last_editor_launch,
        Some((
            EditorPreference::Known(KnownEditor::VsCode),
            vec![notes.clone()]
        ))
    );

    // Batch context menu includes `Open 2 Items in Visual Studio Code` when mixed with `.app`,
    // and omits it when only `.app` bundles are multi-selected.
    assert!(rt.state.left.select_all());
    let batch_menu = rt.state.build_batch_context_menu(2);
    assert_eq!(
        batch_menu.find(CTX_OPEN_EDITOR_ENTRY).map(|i| i.title()),
        Some("Open 2 Items in Visual Studio Code")
    );

    let app2 = left.join("Other.app");
    std::fs::create_dir_all(&app2).expect("create Other.app");
    let mut only_apps_entries = vec![DirEntry::parent_row(
        left.parent().unwrap_or(&left).to_path_buf(),
    )];
    only_apps_entries.push(DirEntry::from_parts(
        "Tool.app".to_owned(),
        app,
        EntryKind::AppBundle,
        None,
        "—".to_owned(),
    ));
    only_apps_entries.push(DirEntry::from_parts(
        "Other.app".to_owned(),
        app2,
        EntryKind::AppBundle,
        None,
        "—".to_owned(),
    ));
    rt.state.left = PaneState::with_entries(left.clone(), only_apps_entries, 1);
    assert!(rt.state.left.select_all());
    assert!(
        rt.state
            .build_batch_context_menu(2)
            .find(CTX_OPEN_EDITOR_ENTRY)
            .is_none()
    );

    // F4 is blocked while Bookmarks popover is open.
    rt.state.last_editor_launch = None;
    rt.update(|s, tx| {
        let _ = s.open_bookmarks_popover(tx);
    });
    send_key(&mut rt, Key::Function(4), Mods::default());
    assert!(rt.state.last_editor_launch.is_none());
    rt.state.close_bookmarks_popover();

    // Context menu action on empty pane background activates pane and opens its cwd.
    rt.update(|s, tx| s.handle_context_menu_action(PaneSide::Right, CTX_OPEN_EDITOR_PANE, tx));
    assert_eq!(rt.state.active, PaneSide::Right);
    assert_eq!(
        rt.state.last_editor_launch,
        Some((EditorPreference::Known(KnownEditor::VsCode), vec![right]))
    );
}
