use std::sync::Arc;

use rune::DropFeedback;
use rune_kit_core::diff::DiffMode;

use crate::app::{
    AppState, ConflictPrompt, DropTarget, NEW_FILE_INPUT_KEY, NEW_FOLDER_INPUT_KEY,
    PATH_JUMP_INPUT_KEY, PathJumpMeta, RENAME_INPUT_KEY, TerminalPickerState,
};
use crate::fs::{DirEntry, EntryKind, SortColumn, SortSpec};
use crate::location::Location;
use crate::ops::{ConflictResolution, TransferKind};
use crate::pane::PaneSide;
use crate::preview::{
    self, AnsiLogPreviewMeta, DiffPreviewMeta, MediaKind, MediaPreview, MermaidPreview,
    MetadataPreview, PdfDocumentPreview, PdfPageStatus, PreviewContent, PreviewState,
};
use crate::terminal::TerminalPreference;

use super::*;
use crate::pane::PaneState;
use crate::test_support::{TestDir, TestWorkspace};
use rune::{App, AppSpec, Env, Key, KeyEvent, Mods, PhysicalInput, Runtime};
use std::path::PathBuf;

fn sample_left_pane() -> PaneState {
    let base = PathBuf::from("/Users/demo/Projects/zeropane");
    PaneState::with_entries(
        base.clone(),
        vec![
            DirEntry::parent_row(PathBuf::from("/Users/demo/Projects")),
            DirEntry::from_parts(
                "src".to_owned(),
                base.join("src"),
                EntryKind::Directory,
                None,
                "2m ago".to_owned(),
            ),
            DirEntry::from_parts(
                "Cargo.toml".to_owned(),
                base.join("Cargo.toml"),
                EntryKind::File,
                Some(342),
                "2m ago".to_owned(),
            ),
            DirEntry::from_parts(
                "main.rs".to_owned(),
                base.join("main.rs"),
                EntryKind::File,
                Some(2_600),
                "2m ago".to_owned(),
            ),
        ],
        3,
    )
}

fn sample_right_pane() -> PaneState {
    let base = PathBuf::from("/Users/demo/Documents");
    PaneState::with_entries(
        base.clone(),
        vec![
            DirEntry::parent_row(PathBuf::from("/Users/demo")),
            DirEntry::from_parts(
                "Notes.md".to_owned(),
                base.join("Notes.md"),
                EntryKind::File,
                Some(1_400),
                "1h ago".to_owned(),
            ),
        ],
        1,
    )
}

fn sample_state() -> AppState {
    AppState::with_panes(
        sample_left_pane(),
        sample_right_pane(),
        PaneSide::Left,
        Some(PathBuf::from("/Users/demo")),
    )
}

fn runtime(state: AppState) -> Runtime<AppState> {
    let spec = AppSpec::new("zeropane", (1180.0, 740.0), sample_state, view);
    let mut rt = App::new(spec)
        .init(move || state)
        .on_key_capture(AppState::on_key_capture)
        .on_modifiers(AppState::update_modifiers)
        .on_file_drag(AppState::handle_window_file_drag)
        .headless_runtime((1180.0, 740.0), Env::new(true, 1.0));
    rt.frame(0.0);
    rt
}

fn press_key(rt: &mut Runtime<AppState>, key: Key, mods: Mods) {
    rt.key(KeyEvent { key, mods });
    rt.frame(0.0);
}

fn type_text(rt: &mut Runtime<AppState>, text: &str) {
    press_key(rt, Key::Text(text.to_owned()), Mods::default());
}

fn click_with_mods(rt: &mut Runtime<AppState>, key: &str, mods: Mods) {
    let (x, y) = rt
        .find(key)
        .unwrap_or_else(|| panic!("missing element {key}"));
    rt.physical_input(PhysicalInput::Modifiers(mods));
    rt.pointer_move(x, y);
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.physical_input(PhysicalInput::Modifiers(Mods::NONE));
    rt.frame(0.0);
}

fn rect_of(rt: &Runtime<AppState>, key: &str) -> [f32; 4] {
    rt.elements()
        .into_iter()
        .find(|el| el.key.as_deref() == Some(key))
        .unwrap_or_else(|| panic!("missing element {key}"))
        .rect
}

fn sample_metadata(kind_label: &str, note: Option<&str>) -> MetadataPreview {
    MetadataPreview {
        kind_label: kind_label.to_owned(),
        size_label: "1.2 KB (1200 bytes)".to_owned(),
        packed_label: None,
        dir_size: crate::preview::DirSizeDisplay::None,
        modified_label: "just now".to_owned(),
        permissions_label: "rw-r--r-- (0644)".to_owned(),
        item_count_label: None,
        display_path: "~/Projects/zeropane/sample".to_owned(),
        note: note.map(ToOwned::to_owned),
        thumbnail_eligible: false,
        thumbnail: None,
    }
}

fn sample_image(width: u32, height: u32) -> rune::Image {
    let cache = rune::ImageCache::new(Arc::new(|| {}));
    let image = cache.rgba(width, height, vec![140u8; (width * height * 4) as usize]);
    let _ = image.wait();
    image
}

struct DndFixture {
    ws: TestWorkspace,
    left_sub: PathBuf,
    right_sub: PathBuf,
    external: PathBuf,
}

impl DndFixture {
    fn new(tag: &str) -> Self {
        let ws = TestWorkspace::new(tag);
        let left_sub = ws.left.join("folder");
        let right_sub = ws.right.join("inbox");
        let right_app = ws.right.join("Tool.app");
        let external = ws.root().join("external");
        std::fs::create_dir_all(&left_sub).expect("create left sub");
        std::fs::create_dir_all(&right_sub).expect("create right sub");
        std::fs::create_dir_all(&right_app).expect("create right app bundle");
        std::fs::create_dir_all(&external).expect("create external");
        std::fs::write(ws.left.join("one.txt"), b"1").expect("write one");
        std::fs::write(ws.left.join("two.txt"), b"22").expect("write two");
        std::fs::write(ws.left.join("three.txt"), b"333").expect("write three");
        std::fs::write(ws.right.join("target.txt"), b"t").expect("write target");
        std::fs::write(external.join("ext_a.txt"), b"ea").expect("write ext_a");
        std::fs::write(external.join("ext_b.txt"), b"eb").expect("write ext_b");
        std::fs::write(external.join("shot.png"), b"png-bytes").expect("write staged shot");
        Self {
            ws,
            left_sub,
            right_sub,
            external,
        }
    }

    fn make_state(&self, left_dev: Option<u64>, right_dev: Option<u64>) -> AppState {
        let mut l_list = fs::read_directory_listing(&self.ws.left, std::time::SystemTime::now())
            .expect("read left");
        let mut r_list = fs::read_directory_listing(&self.ws.right, std::time::SystemTime::now())
            .expect("read right");
        if let Some(dev) = left_dev {
            for entry in &mut l_list.entries {
                entry.dev_id = Some(dev);
            }
        }
        if let Some(dev) = right_dev {
            for entry in &mut r_list.entries {
                entry.dev_id = Some(dev);
            }
        }
        let mut lp = PaneState::with_entries(self.ws.left.clone(), l_list.entries, 1);
        lp.dev_id = left_dev.or(l_list.dev_id);
        lp.parent_dev_id = left_dev.or(l_list.parent_dev_id);
        let mut rp = PaneState::with_entries(self.ws.right.clone(), r_list.entries, 1);
        rp.dev_id = right_dev.or(r_list.dev_id);
        rp.parent_dev_id = right_dev.or(r_list.parent_dev_id);
        AppState::with_panes(lp, rp, PaneSide::Left, Some(self.ws.root().to_path_buf()))
    }
}

fn row_key(rt: &Runtime<AppState>, side: PaneSide, name: &str) -> String {
    let idx = rt
        .state
        .pane(side)
        .entries
        .iter()
        .position(|e| e.name == name)
        .unwrap_or_else(|| panic!("missing row {name} in {side:?}"));
    match side {
        PaneSide::Left => format!("l-{idx}"),
        PaneSide::Right => format!("r-{idx}"),
    }
}

#[test]
fn renders_dual_pane_chrome_and_updates_status_on_tab_switch() {
    let mut rt = runtime(sample_state());

    assert!(rt.find("titlebar").is_some());
    assert!(rt.find("titlebar-drag").is_some());
    assert!(rt.find("titlebar-trailing").is_some());
    assert!(rt.find("bookmarks-trigger").is_some());
    assert!(rt.find("pane-left").is_some());
    assert!(rt.find("pane-right").is_some());
    assert!(rt.find("status-bar").is_some());
    assert_eq!(
        format_status_summary(&rt.state),
        "3 items • 1 selected (2.6 KB)"
    );

    press_key(&mut rt, Key::Tab, Mods::default());
    assert_eq!(rt.state.active, PaneSide::Right);
    assert_eq!(
        format_status_summary(&rt.state),
        "1 item • 1 selected (1.4 KB)"
    );
}

#[test]
fn clicking_inactive_pane_row_activates_pane_and_selects_row() {
    let mut rt = runtime(sample_state());
    assert_eq!(rt.state.active, PaneSide::Left);

    rt.click("r-0");
    rt.frame(0.0);
    assert_eq!(rt.state.active, PaneSide::Right);
    assert_eq!(rt.state.right.selected, 0);

    rt.click("r-1");
    rt.frame(0.0);
    assert_eq!(rt.state.right.selected, 1);

    // Clicking empty space near the bottom of the inactive left pane activates left pane
    // without changing its selected row.
    let left_sel_before = rt.state.left.selected;
    let left_scroll = rect_of(&rt, "pane-left-scroll");
    let left_empty_x = left_scroll[0] + left_scroll[2] * 0.5;
    let left_empty_y = left_scroll[1] + left_scroll[3] - 24.0;
    rt.pointer_down(left_empty_x, left_empty_y);
    rt.pointer_up(left_empty_x, left_empty_y);
    rt.frame(0.0);
    assert_eq!(rt.state.active, PaneSide::Left);
    assert_eq!(rt.state.left.selected, left_sel_before);

    // Clicking empty space in the inactive right pane activates right pane immediately.
    let right_scroll = rect_of(&rt, "pane-right-scroll");
    let right_empty_x = right_scroll[0] + right_scroll[2] * 0.5;
    let right_empty_y = right_scroll[1] + right_scroll[3] - 24.0;
    rt.pointer_down(right_empty_x, right_empty_y);
    rt.pointer_up(right_empty_x, right_empty_y);
    rt.frame(0.0);
    assert_eq!(rt.state.active, PaneSide::Right);

    // Clicking an inactive left-pane row activates left pane AND moves selection to that row.
    rt.click("l-1");
    rt.frame(0.0);
    assert_eq!(rt.state.active, PaneSide::Left);
    assert_eq!(rt.state.left.selected, 1);
}

#[test]
fn error_pane_renders_alert_and_parent_recovery_button() {
    let mut state = sample_state();
    let generation = state
        .right
        .begin_navigation(PathBuf::from("/Users/demo/Secret"), None);
    state.apply_load_result(
        PaneSide::Right,
        generation,
        Err("Permission denied: /Users/demo/Secret".to_owned()),
    );

    let mut rt = runtime(state);
    assert!(rt.find("pane-right-error").is_some());
    let (x, y) = rt
        .find("pane-right-error-parent")
        .expect("error parent button");
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(0.0);

    assert_eq!(rt.state.active, PaneSide::Right);
    assert_eq!(rt.state.right.cwd, PathBuf::from("/Users/demo"));
}

#[test]
fn space_renders_quick_look_in_opposite_pane_and_close_button_restores_listing() {
    let mut rt = runtime(sample_state());
    assert!(rt.find("pane-right-columns").is_some());
    assert!(rt.find("quick-look-header").is_none());

    // Press Space -> Right pane switches into Quick Look header while Left stays intact.
    rt.key(KeyEvent {
        key: Key::Text(" ".to_owned()),
        mods: Mods::default(),
    });
    rt.frame(0.0);

    assert!(rt.find("quick-look-header").is_some());
    assert!(rt.find("quick-look-close").is_some());
    assert!(rt.find("pane-left-columns").is_some());
    assert!(rt.find("pane-right-columns").is_none());

    // Click [Space] Close Preview button -> Right directory listing returns immediately.
    let (x, y) = rt.find("quick-look-close").expect("close preview button");
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(0.0);

    assert!(rt.state.preview.is_none());
    assert!(rt.find("quick-look-header").is_none());
    assert!(rt.find("pane-right-columns").is_some());
}

#[test]
fn quick_look_renders_code_image_and_metadata_variants_cleanly() {
    use crate::preview::{self, ImagePreview, ImageStatus, PreviewState};
    use rune_highlights::Lang;

    // 1. Code preview with truncation banner
    let mut state = sample_state();
    let entry = state
        .left
        .selected_entry()
        .cloned()
        .expect("selected entry");
    let text_preview = preview::highlight_text_source(
        "fn main() {\n    println!(\"hi\");\n}\n",
        Lang::from_name("rust").unwrap_or(Lang::PLAIN),
        512_000,
        true,
    );
    state.preview = Some(PreviewState::ready(
        PaneSide::Right,
        &entry,
        "Rust source file",
        PreviewContent::Text(text_preview),
    ));
    let rt = runtime(state);
    assert!(rt.find("quick-look-text-body").is_some());
    assert!(rt.find("quick-look-truncated").is_some());
    assert!(rt.find("ql-0").is_some());

    // 2. Image preview with dimensions
    let mut img_state = sample_state();
    img_state.preview = Some(PreviewState::ready(
        PaneSide::Right,
        &entry,
        "PNG image",
        PreviewContent::Image(ImagePreview {
            image: sample_image(16, 16),
            status: ImageStatus::Ready([16, 16]),
            fallback_meta: sample_metadata("PNG image", None),
        }),
    ));
    let rt_img = runtime(img_state);
    assert!(rt_img.find("quick-look-image-body").is_some());
    assert!(rt_img.find("quick-look-image-canvas").is_some());
    assert!(rt_img.find("quick-look-image-dims").is_some());

    // 3. Metadata preview in Left pane + Tab closes and activates Left pane
    let mut meta_state = sample_state();
    meta_state.active = PaneSide::Right;
    let right_entry = meta_state
        .right
        .selected_entry()
        .cloned()
        .expect("right entry");
    meta_state.preview = Some(PreviewState::ready(
        PaneSide::Left,
        &right_entry,
        "Binary file",
        PreviewContent::Metadata(sample_metadata("Binary file", Some("Not supported"))),
    ));
    let mut rt_meta = runtime(meta_state);
    assert!(rt_meta.find("quick-look-metadata-card").is_some());

    press_key(&mut rt_meta, Key::Tab, Mods::default());
    assert!(rt_meta.state.preview.is_none());
    assert_eq!(rt_meta.state.active, PaneSide::Left);
    assert!(rt_meta.find("pane-left-columns").is_some());
}

#[test]
fn quick_look_renders_archive_normal_encrypted_empty_and_truncated_states() {
    use crate::preview::{ArchiveEntry, ArchivePreview, PreviewState};

    let zip_entry = DirEntry::from_parts(
        "release.zip".to_owned(),
        PathBuf::from("/Users/demo/Projects/zeropane/release.zip"),
        EntryKind::File,
        Some(4_100_000),
        "1m ago".to_owned(),
    );

    // 1. Normal + encrypted archive
    let mut state = sample_state();
    state.preview = Some(PreviewState::ready(
        PaneSide::Right,
        &zip_entry,
        "ZIP archive",
        PreviewContent::Archive(ArchivePreview {
            entries: vec![
                ArchiveEntry {
                    path: "docs/".to_owned(),
                    is_dir: true,
                    uncompressed_size: 0,
                    compressed_size: 0,
                    encrypted: false,
                },
                ArchiveEntry {
                    path: "docs/README.md".to_owned(),
                    is_dir: false,
                    uncompressed_size: 4_200,
                    compressed_size: 1_800,
                    encrypted: false,
                },
                ArchiveEntry {
                    path: "secret.key".to_owned(),
                    is_dir: false,
                    uncompressed_size: 1_024,
                    compressed_size: 512,
                    encrypted: true,
                },
            ],
            total_entries: 3,
            total_uncompressed: 5_224,
            total_compressed: 2_312,
            has_encrypted: true,
            truncated: false,
        }),
    ));
    let rt = runtime(state);
    assert!(rt.find("quick-look-archive-body").is_some());
    assert!(rt.find("quick-look-archive-summary").is_some());
    assert!(rt.find("quick-look-archive-encrypted-badge").is_some());
    assert!(rt.find("quick-look-archive-columns").is_some());
    assert!(rt.find("quick-look-archive-truncated").is_none());
    assert!(rt.find("quick-look-wrap").is_none());
    assert!(rt.find("qa-0").is_some());
    assert!(rt.find("qa-2").is_some());

    // 2. Empty archive
    let mut empty_state = sample_state();
    empty_state.preview = Some(PreviewState::ready(
        PaneSide::Right,
        &zip_entry,
        "ZIP archive",
        PreviewContent::Archive(ArchivePreview {
            entries: Vec::new(),
            total_entries: 0,
            total_uncompressed: 0,
            total_compressed: 0,
            has_encrypted: false,
            truncated: false,
        }),
    ));
    let rt_empty = runtime(empty_state);
    assert!(rt_empty.find("quick-look-archive-body").is_some());
    assert!(rt_empty.find("quick-look-archive-empty").is_some());
    assert!(rt_empty.find("quick-look-archive-columns").is_none());
    assert!(rt_empty.find("quick-look-wrap").is_none());

    // 3. Truncated archive
    let mut trunc_state = sample_state();
    trunc_state.preview = Some(PreviewState::ready(
        PaneSide::Right,
        &zip_entry,
        "ZIP archive",
        PreviewContent::Archive(ArchivePreview {
            entries: vec![ArchiveEntry {
                path: "item-0001.txt".to_owned(),
                is_dir: false,
                uncompressed_size: 512,
                compressed_size: 256,
                encrypted: false,
            }],
            total_entries: 15_432,
            total_uncompressed: 12_400_000,
            total_compressed: 4_100_000,
            has_encrypted: false,
            truncated: true,
        }),
    ));
    let rt_trunc = runtime(trunc_state);
    assert!(rt_trunc.find("quick-look-archive-truncated").is_some());
    assert!(
        rt_trunc
            .find("quick-look-archive-encrypted-badge")
            .is_none()
    );
    assert!(rt_trunc.find("qa-0").is_some());
}

#[test]
fn quick_look_renders_markdown_rich_images_truncation_and_source_toggle() {
    use crate::preview::{MarkdownPreview, PreviewState};

    let md_entry = DirEntry::from_parts(
        "README.md".to_owned(),
        PathBuf::from("/Users/demo/Projects/zeropane/README.md"),
        EntryKind::File,
        Some(512_000),
        "1m ago".to_owned(),
    );
    let image = sample_image(24, 24);

    let source = concat!(
        "# Heading\n\n",
        "A **bold** and *italic* note with [link](https://example.com).\n\n",
        "| Key | Value |\n| --- | --- |\n| Speed | Fast |\n\n",
        "![Local](local.png)\n\n",
        "![Remote](https://example.com/missing.png)\n",
    );

    let mut state = sample_state();
    state.preview = Some(PreviewState::ready(
        PaneSide::Right,
        &md_entry,
        "Markdown document",
        PreviewContent::Markdown(MarkdownPreview::rendered(
            source,
            512_000,
            true,
            vec![("local.png".to_owned(), image)],
        )),
    ));

    let mut rt = runtime(state);
    assert!(rt.find("quick-look-markdown-body").is_some());
    assert!(rt.find("quick-look-markdown-doc").is_some());
    assert!(rt.find("quick-look-truncated").is_some());
    assert!(rt.find("quick-look-md-mode").is_some());
    assert!(rt.find("quick-look-wrap").is_none());

    // Switch to Source mode via header toggle button
    rt.click("quick-look-md-mode");
    rt.frame(0.0);
    assert!(rt.find("quick-look-text-body").is_some());
    assert!(rt.find("quick-look-truncated").is_some());
    assert!(rt.find("quick-look-wrap").is_some());
    assert!(rt.find("quick-look-md-mode").is_some());
    assert!(rt.find("ql-0").is_some());

    // Switch back to Rendered mode
    rt.click("quick-look-md-mode");
    rt.frame(0.0);
    assert!(rt.find("quick-look-markdown-body").is_some());
    assert!(rt.find("quick-look-wrap").is_none());
}

#[test]
fn conflict_banner_renders_actions_hides_self_overwrite_and_handles_cancel_click() {
    use crate::ops::{ConflictInfo, TransferKind};

    // 1. Distinct destination conflict renders Keep Both, Overwrite, and Cancel.
    let mut state = sample_state();
    state.pending_conflict = Some(ConflictPrompt::single(ConflictInfo {
        kind: TransferKind::Copy,
        src: Location::local("/Users/demo/Projects/zeropane/main.rs"),
        dst_dir: Location::local("/Users/demo/Documents"),
        target_name: "main.rs".to_owned(),
        allow_overwrite: true,
    }));
    let mut rt = runtime(state);
    assert!(rt.find("conflict-banner").is_some());
    assert!(rt.find("conflict-keep-both").is_some());
    assert!(rt.find("conflict-overwrite").is_some());
    let (cx, cy) = rt.find("conflict-cancel").expect("cancel button");

    rt.pointer_down(cx, cy);
    rt.pointer_up(cx, cy);
    rt.frame(0.0);
    assert!(rt.state.pending_conflict.is_none());
    assert!(rt.find("conflict-banner").is_none());
    assert_eq!(
        rt.state.status_notice.as_deref(),
        Some("Operation cancelled")
    );

    // 2. Same-dir copy hides Overwrite button to prevent destructive self-overwrite.
    let mut same_state = sample_state();
    same_state.pending_conflict = Some(ConflictPrompt::single(ConflictInfo {
        kind: TransferKind::Copy,
        src: Location::local("/Users/demo/Projects/zeropane/main.rs"),
        dst_dir: Location::local("/Users/demo/Projects/zeropane"),
        target_name: "main.rs".to_owned(),
        allow_overwrite: false,
    }));
    let rt_same = runtime(same_state);
    assert!(rt_same.find("conflict-banner").is_some());
    assert!(rt_same.find("conflict-keep-both").is_some());
    assert!(rt_same.find("conflict-overwrite").is_none());
    assert!(rt_same.find("conflict-cancel").is_some());
}

#[test]
fn renders_japanese_filenames_and_preview_text() {
    use crate::preview::{self, PreviewState};
    use rune_highlights::Lang;

    let base = PathBuf::from("/Users/demo/ドキュメント");
    let left = PaneState::with_entries(
        base.clone(),
        vec![
            DirEntry::parent_row(PathBuf::from("/Users/demo")),
            DirEntry::from_parts(
                "日本語フォルダ".to_owned(),
                base.join("日本語フォルダ"),
                EntryKind::Directory,
                None,
                "1m ago".to_owned(),
            ),
            DirEntry::from_parts(
                "議事録メモ.md".to_owned(),
                base.join("議事録メモ.md"),
                EntryKind::File,
                Some(512),
                "just now".to_owned(),
            ),
        ],
        2,
    );
    let mut state = AppState::with_panes(
        left,
        sample_right_pane(),
        PaneSide::Left,
        Some(PathBuf::from("/Users/demo")),
    );
    if let Some(entry) = state.left.selected_entry().cloned() {
        let tp = preview::highlight_text_source(
            "# 日本語のテスト\nこれはクイックルックの動作確認です。\n",
            Lang::from_name("markdown").unwrap_or(Lang::PLAIN),
            64,
            false,
        );
        state.preview = Some(PreviewState::ready(
            PaneSide::Right,
            &entry,
            "Markdown document",
            PreviewContent::Text(tp),
        ));
    }
    let rt = runtime(state);
    assert!(rt.find("quick-look-text-body").is_some());
    assert!(rect_of(&rt, "l-1")[3] > 0.0);
    assert!(rect_of(&rt, "l-2")[3] > 0.0);
    assert!(rect_of(&rt, "ql-0")[3] > 0.0);
    let elements = rt.elements();
    assert!(
        elements
            .iter()
            .filter_map(|el| el.label.as_deref())
            .any(|l| l.contains("日本語フォルダ"))
    );
    assert!(
        elements
            .iter()
            .filter_map(|el| el.label.as_deref())
            .any(|l| l.contains("議事録メモ.md"))
    );
}

#[test]
fn path_jump_ui_opens_submits_shows_errors_and_cancels_with_escape() {
    let root = TestDir::new("ui-jump");
    let target = root.join("dest");
    std::fs::create_dir_all(&target).expect("create target dir");

    let left = PaneState::with_entries(root.to_path_buf(), Vec::new(), 0);
    let right = PaneState::with_entries(root.to_path_buf(), Vec::new(), 0);
    let mut rt = runtime(AppState::with_panes(
        left,
        right,
        PaneSide::Left,
        Some(root.to_path_buf()),
    ));

    // Closed by default: both pane paths are clickable and text_input is unmounted.
    assert!(rt.find("pane-left-path").is_some());
    assert!(rt.find("pane-right-path").is_some());
    assert!(rt.find(PATH_JUMP_INPUT_KEY).is_none());
    assert_eq!(status_shortcut_hints(&rt.state), STATUS_SHORTCUT_HINTS);

    // Shift+Cmd+G opens the inline pane-header path editor on the active left pane.
    press_key(&mut rt, Key::Command('g'), Mods::CMD | Mods::SHIFT);
    assert!(rt.find("path-jump-bar").is_some());
    assert!(rt.find(PATH_JUMP_INPUT_KEY).is_some());
    assert!(rt.find("pane-left-path").is_none());
    assert!(rt.find("pane-right-path").is_some());
    assert!(rt.find("pane-left-back").is_some());
    assert!(rt.find("pane-left-forward").is_some());
    assert_eq!(status_shortcut_hints(&rt.state), PATH_JUMP_STATUS_HINTS);

    // Typing a non-existent path and pressing Enter surfaces error in status bar and keeps input open.
    type_text(&mut rt, "~/no-such-folder");
    press_key(&mut rt, Key::Enter, Mods::default());
    assert!(format_status_summary(&rt.state).contains("Path not found"));
    assert!(rt.find(PATH_JUMP_INPUT_KEY).is_some());

    // Escape cancels path editing cleanly and restores the pane path and normal hints.
    press_key(&mut rt, Key::Escape, Mods::default());
    assert!(rt.state.path_jump.is_none());
    assert!(rt.find(PATH_JUMP_INPUT_KEY).is_none());
    assert!(rt.find("pane-left-path").is_some());
    assert_eq!(status_shortcut_hints(&rt.state), STATUS_SHORTCUT_HINTS);

    // Clicking the inactive right pane's path activates right pane and opens inline editing there.
    rt.click("pane-right-path");
    rt.frame(0.0);
    assert_eq!(rt.state.active, PaneSide::Right);
    assert_eq!(
        rt.state.path_jump.as_ref().map(|j| j.target_pane),
        Some(PaneSide::Right)
    );
    assert!(rt.find("pane-right-path").is_none());
    assert!(rt.find("pane-left-path").is_some());
    assert!(rt.find(PATH_JUMP_INPUT_KEY).is_some());

    // Typing "~/dest" and pressing Enter navigates right pane only and closes editor.
    type_text(&mut rt, "~/dest");
    press_key(&mut rt, Key::Enter, Mods::default());
    assert!(rt.state.path_jump.is_none());
    assert_eq!(rt.state.right.cwd, target);
    assert_eq!(rt.state.left.cwd, root.path());
    assert_eq!(status_shortcut_hints(&rt.state), STATUS_SHORTCUT_HINTS);

    // Clicking left pane's path activates left pane, edits left path, and navigates left pane.
    rt.click("pane-left-path");
    rt.frame(0.0);
    assert_eq!(rt.state.active, PaneSide::Left);
    type_text(&mut rt, "~/dest");
    press_key(&mut rt, Key::Enter, Mods::default());
    assert!(rt.state.path_jump.is_none());
    assert_eq!(rt.state.left.cwd, target);
}

#[test]
fn format_status_summary_prioritizes_path_jump_errors_over_notice() {
    let mut state = sample_state();
    state.status_notice = Some("Refreshed".to_owned());
    state.path_jump = Some(PathJumpMeta {
        target_pane: PaneSide::Left,
        error: None,
    });
    assert_eq!(format_status_summary(&state), "Refreshed");

    state.path_jump = Some(PathJumpMeta {
        target_pane: PaneSide::Left,
        error: Some("Path not found: ~/missing".to_owned()),
    });
    assert_eq!(format_status_summary(&state), "Path not found: ~/missing");
}

#[test]
fn inline_rename_ui_preselects_stem_renames_preserves_errors_and_cancels_with_escape() {
    let root = TestDir::new("ui-rename");
    let main_file = root.join("main.rs");
    let other_file = root.join("other.rs");
    std::fs::write(&main_file, b"fn main() {}").expect("write main.rs");
    std::fs::write(&other_file, b"fn other() {}").expect("write other.rs");

    let left_entries =
        fs::read_directory_entries(&root, std::time::SystemTime::now()).expect("read root dir");
    let main_idx = left_entries
        .iter()
        .position(|e| e.name == "main.rs")
        .expect("main.rs index");
    let left = PaneState::with_entries(root.to_path_buf(), left_entries, main_idx);
    let right = PaneState::with_entries(root.to_path_buf(), Vec::new(), 0);
    let mut rt = runtime(AppState::with_panes(
        left,
        right,
        PaneSide::Left,
        Some(root.to_path_buf()),
    ));

    // Closed by default: inline rename editor is unmounted.
    assert!(rt.find(RENAME_INPUT_KEY).is_none());

    // 1. F2 opens inline rename inside the selected row with stem "main" (0..4) selected.
    press_key(&mut rt, Key::Function(2), Mods::default());
    assert!(rt.find("inline-rename-box").is_some());
    assert!(rt.find(RENAME_INPUT_KEY).is_some());
    assert_eq!(rt.state.rename_edit.text, "main.rs");
    assert_eq!(
        (rt.state.rename_edit.anchor, rt.state.rename_edit.focus),
        (0, 4)
    );

    // 2. Typing "entry" replaces only the pre-selected stem -> "entry.rs"; Enter renames on disk.
    type_text(&mut rt, "entry");
    assert_eq!(rt.state.rename_edit.text, "entry.rs");

    press_key(&mut rt, Key::Enter, Mods::default());
    assert!(rt.state.rename.is_none());
    assert!(rt.find(RENAME_INPUT_KEY).is_none());
    assert!(root.join("entry.rs").exists());
    assert!(!main_file.exists());
    assert_eq!(
        rt.state.left.selected_entry().map(|e| e.name.as_str()),
        Some("entry.rs")
    );

    // 3. F2 again -> typing "other" collides with other.rs; Enter keeps editor open with error.
    press_key(&mut rt, Key::Function(2), Mods::default());
    type_text(&mut rt, "other");
    assert_eq!(rt.state.rename_edit.text, "other.rs");

    press_key(&mut rt, Key::Enter, Mods::default());
    assert!(rt.state.rename.is_some());
    assert!(rt.find(RENAME_INPUT_KEY).is_some());
    assert!(
        rt.state
            .status_notice
            .as_deref()
            .is_some_and(|msg| msg.contains("already exists"))
    );

    // 4. Escape cancels cleanly, unmounts text_input, and leaves entry.rs untouched.
    press_key(&mut rt, Key::Escape, Mods::default());
    assert!(rt.state.rename.is_none());
    assert!(rt.find(RENAME_INPUT_KEY).is_none());
    assert!(root.join("entry.rs").exists());
}

#[test]
fn inline_rename_cancels_when_clicking_empty_space_in_same_pane() {
    let root = TestDir::new("ui-inline-rename-empty-click");
    let main_file = root.join("main.rs");
    std::fs::write(&main_file, b"fn main() {}").expect("write main.rs");
    std::fs::write(root.join("other.rs"), b"// other").expect("write other.rs");

    let left_entries =
        fs::read_directory_entries(&root, std::time::SystemTime::now()).expect("read left dir");
    let main_idx = left_entries
        .iter()
        .position(|e| e.name == "main.rs")
        .expect("main.rs index");
    let left = PaneState::with_entries(root.to_path_buf(), left_entries, main_idx);
    let right = PaneState::with_entries(root.to_path_buf(), Vec::new(), 0);
    let mut rt = runtime(AppState::with_panes(
        left,
        right,
        PaneSide::Left,
        Some(root.to_path_buf()),
    ));

    // 1. Start inline rename on main.rs in the Left pane.
    press_key(&mut rt, Key::Function(2), Mods::default());
    assert!(rt.state.rename.is_some());
    assert!(rt.find(RENAME_INPUT_KEY).is_some());

    // 2. Clicking inside the rename text_input keeps inline rename active.
    let (ix, iy) = rt.find(RENAME_INPUT_KEY).expect("rename input");
    rt.pointer_down(ix, iy);
    rt.pointer_up(ix, iy);
    rt.frame(0.0);
    assert!(rt.state.rename.is_some());

    // 3. Clicking the rename box's inner left padding keeps inline rename active and focused.
    let rename_box = rect_of(&rt, "inline-rename-box");
    let pad_x = rename_box[0] + 2.0;
    let pad_y = rename_box[1] + rename_box[3] * 0.5;
    rt.pointer_down(pad_x, pad_y);
    rt.pointer_up(pad_x, pad_y);
    rt.frame(0.0);
    assert!(rt.state.rename.is_some());
    let text_before_pad_type = rt.state.rename_edit.text.clone();
    type_text(&mut rt, "1");
    assert_ne!(
        rt.state.rename_edit.text, text_before_pad_type,
        "typing after clicking rename box padding should still edit the rename input"
    );

    // 4. Dragging text selection from inside the input out into empty pane space keeps rename active.
    let left_scroll = rect_of(&rt, "pane-left-scroll");
    let empty_x = left_scroll[0] + left_scroll[2] * 0.5;
    let empty_y = left_scroll[1] + left_scroll[3] - 24.0;
    rt.pointer_down(ix, iy);
    rt.pointer_move(empty_x, empty_y);
    rt.pointer_up(empty_x, empty_y);
    rt.frame(0.0);
    assert!(rt.state.rename.is_some());

    // 5. Clicking empty space below the rows in the same (Left) pane cancels inline rename,
    // preserves selection and active pane, leaves disk untouched, and returns keyboard focus.
    rt.pointer_down(empty_x, empty_y);
    rt.pointer_up(empty_x, empty_y);
    rt.frame(0.0);
    assert!(rt.state.rename.is_none());
    assert!(rt.find(RENAME_INPUT_KEY).is_none());
    assert_eq!(rt.state.active, PaneSide::Left);
    assert_eq!(rt.state.left.selected, main_idx);
    assert!(main_file.exists());

    // Workspace keyboard navigation works immediately after background-click cancel.
    press_key(&mut rt, Key::Down, Mods::default());
    assert_eq!(
        rt.state.left.selected_entry().map(|e| e.name.as_str()),
        Some("other.rs")
    );

    // 6. Trigger a rename collision error, then cancel via empty space click -> clears error too.
    press_key(&mut rt, Key::Up, Mods::default());
    assert_eq!(rt.state.left.selected, main_idx);
    press_key(&mut rt, Key::Function(2), Mods::default());
    type_text(&mut rt, "other");
    press_key(&mut rt, Key::Enter, Mods::default());
    assert!(rt.state.rename.is_some());
    assert!(rt.state.status_notice.is_some());

    rt.pointer_down(empty_x, empty_y);
    rt.pointer_up(empty_x, empty_y);
    rt.frame(0.0);
    assert!(rt.state.rename.is_none());
    assert!(rt.state.status_notice.is_none());
    assert!(main_file.exists());

    // 7. Clicking the non-input trailing area (size/date columns) of the renaming row cancels too.
    press_key(&mut rt, Key::Function(2), Mods::default());
    assert!(rt.state.rename.is_some());
    let rename_box = rect_of(&rt, "inline-rename-box");
    let trailing_x =
        (rename_box[0] + rename_box[2] + 40.0).min(left_scroll[0] + left_scroll[2] - 20.0);
    let trailing_y = rename_box[1] + rename_box[3] * 0.5;
    rt.pointer_down(trailing_x, trailing_y);
    rt.pointer_up(trailing_x, trailing_y);
    rt.frame(0.0);
    assert!(rt.state.rename.is_none());
    assert_eq!(rt.state.active, PaneSide::Left);
    assert_eq!(rt.state.left.selected, main_idx);

    // 8. Clicking empty space in the opposite (Right) pane cancels rename and activates Right pane.
    press_key(&mut rt, Key::Function(2), Mods::default());
    assert!(rt.state.rename.is_some());
    let right_empty = rect_of(&rt, "pane-right-empty");
    let rx = right_empty[0] + right_empty[2] * 0.5;
    let ry = right_empty[1] + right_empty[3] * 0.5;
    rt.pointer_down(rx, ry);
    rt.pointer_up(rx, ry);
    rt.frame(0.0);
    assert!(rt.state.rename.is_none());
    assert_eq!(rt.state.active, PaneSide::Right);
}

#[test]
fn column_header_clicks_and_hidden_indicator_work_in_ui() {
    use crate::fs::SortDirection;

    let root = TestDir::new("ui-sort-hidden");
    std::fs::write(root.join(".env"), b"SECRET=1").expect("write .env");
    std::fs::write(root.join("small.txt"), b"a").expect("write small.txt");
    std::fs::write(root.join("large.bin"), vec![0u8; 2048]).expect("write large.bin");

    let left_entries =
        fs::read_directory_entries(&root, std::time::SystemTime::now()).expect("read left dir");
    let right_entries =
        fs::read_directory_entries(&root, std::time::SystemTime::now()).expect("read right dir");
    let left = PaneState::with_entries(root.to_path_buf(), left_entries, 1);
    let right = PaneState::with_entries(root.to_path_buf(), right_entries, 1);
    let mut rt = runtime(AppState::with_panes(
        left,
        right,
        PaneSide::Left,
        Some(root.to_path_buf()),
    ));

    assert!(rt.find("hidden-files-indicator").is_none());

    // Clicking Right pane's Size column header activates Right pane and sorts Right by Size descending.
    assert!(rt.find("pane-right-col-size").is_some());
    rt.click("pane-right-col-size");
    rt.frame(0.0);
    assert_eq!(rt.state.active, PaneSide::Right);
    assert_eq!(
        rt.state.right.sort,
        SortSpec::new(SortColumn::Size, SortDirection::Descending)
    );
    assert_eq!(rt.state.left.sort, SortSpec::default());

    // Clicking again toggles Right pane to Size ascending.
    rt.click("pane-right-col-size");
    rt.frame(0.0);
    assert_eq!(
        rt.state.right.sort,
        SortSpec::new(SortColumn::Size, SortDirection::Ascending)
    );

    // Toggle hidden files off -> "Hidden Off" indicator appears and clicking it toggles back on.
    press_key(&mut rt, Key::Command('.'), Mods::CMD | Mods::SHIFT);
    assert!(!rt.state.show_hidden);
    assert!(rt.find("hidden-files-indicator").is_some());
    rt.click("hidden-files-indicator");
    rt.frame(0.0);
    assert!(rt.state.show_hidden);
    assert!(rt.find("hidden-files-indicator").is_none());
}

#[test]
fn new_folder_bar_creates_directory_and_cancels_with_escape() {
    let root = TestDir::new("ui-new-folder");
    std::fs::write(root.join("small.txt"), b"a").expect("write small.txt");
    let entries =
        fs::read_directory_entries(&root, std::time::SystemTime::now()).expect("read dir");
    let left = PaneState::with_entries(root.to_path_buf(), entries.clone(), 1);
    let right = PaneState::with_entries(root.to_path_buf(), entries, 1);
    let mut rt = runtime(AppState::with_panes(
        left,
        right,
        PaneSide::Right,
        Some(root.to_path_buf()),
    ));

    assert!(rt.find("new-folder-bar").is_none());

    // F7 opens inline new-folder bar; typing "docs" + Enter creates folder and closes bar.
    press_key(&mut rt, Key::Function(7), Mods::default());
    assert!(rt.find("new-folder-bar").is_some());
    assert!(rt.find(NEW_FOLDER_INPUT_KEY).is_some());

    type_text(&mut rt, "docs");
    assert_eq!(rt.state.new_folder_edit.text, "docs");

    press_key(&mut rt, Key::Enter, Mods::default());
    assert!(rt.find("new-folder-bar").is_none());
    assert!(root.join("docs").is_dir());
    assert_eq!(
        rt.state.right.selected_entry().map(|e| e.name.as_str()),
        Some("docs")
    );

    // F7 then Escape cancels cleanly.
    press_key(&mut rt, Key::Function(7), Mods::default());
    assert!(rt.find("new-folder-bar").is_some());
    press_key(&mut rt, Key::Escape, Mods::default());
    assert!(rt.find("new-folder-bar").is_none());
}

#[test]
fn new_file_bar_renders_empty_placeholder_submits_cancels_with_escape_and_settles_idle() {
    let root = TestDir::new("ui-new-file");
    std::fs::write(root.join("small.txt"), b"a").expect("write small.txt");
    let entries =
        fs::read_directory_entries(&root, std::time::SystemTime::now()).expect("read dir");
    let left = PaneState::with_entries(root.to_path_buf(), entries.clone(), 1);
    let right = PaneState::with_entries(root.to_path_buf(), entries, 1);
    let mut rt = runtime(AppState::with_panes(
        left,
        right,
        PaneSide::Right,
        Some(root.to_path_buf()),
    ));

    assert!(rt.find("new-file-bar").is_none());

    // Shift+F4 opens inline new-file bar with empty text input and hints.
    press_key(&mut rt, Key::Function(4), Mods::SHIFT);
    assert!(rt.find("new-file-bar").is_some());
    assert!(rt.find(NEW_FILE_INPUT_KEY).is_some());
    assert!(rt.find("new-file-hints").is_some());
    assert!(rt.state.new_file_edit.text.is_empty());

    // Typing "notes.md" + Enter creates 0-byte file, closes bar, and auto-selects it.
    type_text(&mut rt, "notes.md");
    assert_eq!(rt.state.new_file_edit.text, "notes.md");

    press_key(&mut rt, Key::Enter, Mods::default());
    assert!(rt.find("new-file-bar").is_none());
    assert!(root.join("notes.md").is_file());
    assert_eq!(
        std::fs::metadata(root.join("notes.md"))
            .expect("meta")
            .len(),
        0
    );
    assert_eq!(
        rt.state.right.selected_entry().map(|e| e.name.as_str()),
        Some("notes.md")
    );

    // Shift+F4 then Escape cancels cleanly and settles at zero idle redraws.
    press_key(&mut rt, Key::Function(4), Mods::SHIFT);
    assert!(rt.find("new-file-bar").is_some());
    press_key(&mut rt, Key::Escape, Mods::default());
    assert!(rt.find("new-file-bar").is_none());

    let mut polled_changed = true;
    rt.update(|s, tx| {
        polled_changed = s.poll(1.0, tx);
    });
    assert!(
        !polled_changed,
        "settled workspace must produce zero idle redraws"
    );
}

#[test]
fn multi_selection_modifier_clicks_status_summary_and_batch_conflict_banner() {
    use crate::app::{BatchProgress, QueuedTransfer};
    use crate::ops::{ConflictInfo, TransferItem, TransferKind};
    use std::collections::VecDeque;

    let left_entries = vec![
        DirEntry::parent_row(PathBuf::from("/Users/demo/Projects")),
        DirEntry::from_parts(
            "docs".to_owned(),
            PathBuf::from("/Users/demo/Projects/zeropane/docs"),
            EntryKind::Directory,
            None,
            "5m ago".to_owned(),
        ),
        DirEntry::from_parts(
            "src".to_owned(),
            PathBuf::from("/Users/demo/Projects/zeropane/src"),
            EntryKind::Directory,
            None,
            "5m ago".to_owned(),
        ),
        DirEntry::from_parts(
            "Cargo.toml".to_owned(),
            PathBuf::from("/Users/demo/Projects/zeropane/Cargo.toml"),
            EntryKind::File,
            Some(1_024),
            "2m ago".to_owned(),
        ),
        DirEntry::from_parts(
            "README.md".to_owned(),
            PathBuf::from("/Users/demo/Projects/zeropane/README.md"),
            EntryKind::File,
            Some(2_048),
            "1m ago".to_owned(),
        ),
    ];
    let right_entries = vec![
        DirEntry::parent_row(PathBuf::from("/Users/demo")),
        DirEntry::from_parts(
            "notes.md".to_owned(),
            PathBuf::from("/Users/demo/Documents/notes.md"),
            EntryKind::File,
            Some(512),
            "1d ago".to_owned(),
        ),
    ];
    let state = AppState::with_panes(
        PaneState::with_entries(
            PathBuf::from("/Users/demo/Projects/zeropane"),
            left_entries,
            1,
        ),
        PaneState::with_entries(PathBuf::from("/Users/demo/Documents"), right_entries, 1),
        PaneSide::Left,
        Some(PathBuf::from("/Users/demo")),
    );
    let mut rt = runtime(state);

    // 1. Folders-only multi-selection via Shift+Click on row 2 ("src") omits file size suffix.
    click_with_mods(&mut rt, "l-2", Mods::SHIFT);
    assert_eq!(rt.state.left.action_targets().len(), 2);
    assert_eq!(format_status_summary(&rt.state), "4 items • 2 selected");

    // 2. Cmd+Click on row 3 ("Cargo.toml") and row 4 ("README.md") sums regular file sizes.
    click_with_mods(&mut rt, "l-3", Mods::CMD);
    click_with_mods(&mut rt, "l-4", Mods::CMD);
    assert_eq!(rt.state.left.action_targets().len(), 4);
    assert_eq!(
        format_status_summary(&rt.state),
        "4 items • 4 selected (3.1 KB)"
    );

    // 3. Batch conflict banner renders Skip and Apply to All controls and handles clicks.
    rt.update(|s, _| {
        s.pending_conflict = Some(ConflictPrompt {
            info: ConflictInfo {
                kind: TransferKind::Copy,
                src: Location::local("/Users/demo/Projects/zeropane/Cargo.toml"),
                dst_dir: Location::local("/Users/demo/Documents"),
                target_name: "Cargo.toml".to_owned(),
                allow_overwrite: true,
            },
            remaining: VecDeque::from([QueuedTransfer {
                kind: TransferKind::Copy,
                item: TransferItem {
                    src: Location::local("/Users/demo/Projects/zeropane/README.md"),
                    dst_dir: Location::local("/Users/demo/Documents"),
                },
            }]),
            progress: BatchProgress::batch(TransferKind::Copy, 2, Some(PaneSide::Left)),
            apply_to_all_checked: false,
        });
    });
    rt.frame(0.0);
    assert!(rt.find("conflict-banner").is_some());
    assert!(rt.find("conflict-apply-all").is_some());
    assert!(rt.find("conflict-keep-both").is_some());
    assert!(rt.find("conflict-overwrite").is_some());
    assert!(rt.find("conflict-skip").is_some());
    assert!(rt.find("conflict-cancel").is_some());

    // Clicking Apply to All toggles the checked flag on ConflictPrompt.
    rt.click("conflict-apply-all");
    rt.frame(0.0);
    assert!(
        rt.state
            .pending_conflict
            .as_ref()
            .is_some_and(|p| p.apply_to_all_checked)
    );

    // Clicking Skip skips the first item and advances to the remaining queued item.
    rt.click("conflict-skip");
    rt.frame(0.0);
    assert!(rt.state.pending_conflict.is_none());
}

#[test]
fn secondary_press_hits_rows_multi_selection_parent_and_empty_pane_background() {
    let mut state = sample_state();
    let mem_clip = rune::clipboard::memory();
    state.left.selected = 1;
    let mut rt = runtime(state);
    rt.use_clipboard(&mem_clip);

    let right_click = |rt: &mut Runtime<AppState>, x: f32, y: f32| {
        rt.pointer_move(x, y);
        rt.secondary_down(x, y);
        rt.secondary_up(x, y);
        rt.frame(0.0);
        rt.frame(0.0);
    };

    // 1. Right-click on unselected row in Right pane activates Right pane and opens single menu.
    let (rx1, ry1) = rt.find("r-1").expect("right row 1");
    right_click(&mut rt, rx1, ry1);
    assert_eq!(rt.state.active, PaneSide::Right);
    assert_eq!(rt.state.right.selected, 1);
    assert_eq!(
        rt.popup_menu()
            .and_then(|m| m.find("rename"))
            .map(|i| i.title()),
        Some("Rename")
    );
    assert_eq!(
        rt.popup_menu()
            .and_then(|m| m.find("reveal-in-finder"))
            .map(|i| i.title()),
        Some("Reveal in Finder")
    );
    assert_eq!(
        rt.popup_menu()
            .and_then(|m| m.find("copy-path"))
            .map(|i| i.title()),
        Some("Copy Path")
    );
    rt.resolve_popup(None).expect("dismiss right row menu");
    rt.frame(0.0);

    // 2. Right-click on multi-selected row in Left pane preserves multi-selection and opens batch menu.
    rt.update(|s, _| {
        s.set_active_pane(PaneSide::Left);
        let _ = s.left.select_index(1);
        let _ = s.left.select_range_to(2);
    });
    rt.frame(0.0);
    let (lx2, ly2) = rt.find("l-2").expect("left row 2");
    right_click(&mut rt, lx2, ly2);
    assert_eq!(rt.state.left.action_targets().len(), 2);
    assert_eq!(
        rt.popup_menu()
            .and_then(|m| m.find("copy-opposite"))
            .map(|i| i.title()),
        Some("Copy 2 Items to Opposite Pane")
    );
    rt.resolve_popup(Some("clear-selection"))
        .expect("clear selection from context menu");
    rt.frame(0.0);
    assert!(!rt.state.left.has_multi_selection());

    // 3. Right-click on `..` row opens safe parent menu without Trash.
    let (lx0, ly0) = rt.find("l-0").expect("left parent row");
    right_click(&mut rt, lx0, ly0);
    let parent_menu = rt.popup_menu().expect("parent menu");
    assert!(parent_menu.find("open-parent").is_some());
    assert!(parent_menu.find("trash").is_none());
    rt.resolve_popup(None).expect("dismiss parent menu");
    rt.frame(0.0);

    // 4. Right-click empty background below rows in Right pane opens pane menu (not row menu).
    let (sx, sy) = rt.find("pane-right-scroll").expect("right scroll area");
    // Scroll area center is well below the 2 short rows in sample_state.
    right_click(&mut rt, sx, sy + 120.0);
    assert_eq!(rt.state.active, PaneSide::Right);
    let pane_menu = rt.popup_menu().expect("pane background menu");
    assert!(pane_menu.find("new-folder").is_some());
    assert!(pane_menu.find("open-finder-pane").is_some());
    assert!(pane_menu.find("copy-pane-path").is_some());
    assert!(pane_menu.find("sort-size").is_some());
    assert!(pane_menu.find("rename").is_none());
    rt.resolve_popup(Some("new-folder"))
        .expect("open new folder from pane context menu");
    rt.frame(0.0);
    assert!(rt.state.new_folder.is_some());
    assert!(rt.find("new-folder-bar").is_some());

    // 5. While inline rename is active on a row, row context menu is not attached to that row.
    rt.update(|s, tx| {
        s.cancel_new_folder(tx);
        s.set_active_pane(PaneSide::Left);
        let _ = s.left.select_index(1);
        assert!(s.start_rename(tx));
    });
    rt.frame(0.0);
    let (ix, iy) = rt.find(RENAME_INPUT_KEY).expect("rename text input");
    right_click(&mut rt, ix, iy);
    // Any popup opened on the rename input must be Rune's field menu, NOT our row menu.
    assert!(
        rt.popup_menu()
            .and_then(|m| m.find("copy-opposite"))
            .is_none()
    );
}

#[test]
fn pane_header_history_buttons_and_quick_filter_bar_interactions() {
    let mut state = sample_state();
    state.left.record_history(&crate::location::Location::local(
        "/Users/demo/Projects/other",
    ));
    let mut rt = runtime(state);

    // Default view hides filter bars and renders Back/Forward buttons in both pane headers.
    assert!(rt.find("pane-left-back").is_some());
    assert!(rt.find("pane-left-forward").is_some());
    assert!(rt.find("pane-right-back").is_some());
    assert!(rt.find("pane-right-forward").is_some());
    assert!(rt.find("pane-left-filter-bar").is_none());
    assert!(rt.find("pane-right-filter-bar").is_none());

    // Clicking Left Back navigates Left pane back and enables Left Forward.
    rt.click("pane-left-back");
    rt.frame(0.0);
    assert!(rt.state.left.can_go_forward());
    assert!(!rt.state.left.can_go_back());

    // Clicking Left Forward returns forward and re-enables Left Back.
    rt.click("pane-left-forward");
    rt.frame(0.0);
    assert!(rt.state.left.can_go_back());
    assert!(!rt.state.left.can_go_forward());

    // Opening quick filter shows the inline filter bar and focuses its text input.
    rt.update(|s, tx| {
        // Re-populate entries for filtering after history navigation.
        s.left = sample_state().left;
        assert!(s.open_quick_filter(tx));
    });
    rt.frame(0.0);
    assert!(rt.find("pane-left-filter-bar").is_some());
    assert!(rt.find("pane-left-filter-input").is_some());
    assert!(rt.find("pane-left-filter-clear").is_some());

    // Typing into the focused filter input filters visible rows live in memory.
    rt.key(KeyEvent {
        key: Key::Text("main".to_owned()),
        mods: Mods::default(),
    });
    rt.frame(0.0);
    assert_eq!(rt.state.left.filter_query, "main");
    assert_eq!(rt.state.left.item_count(), 1);
    assert_eq!(rt.state.left.unfiltered_item_count(true), 3);
    assert!(rt.find("pane-left-filter-count").is_some());
    assert_eq!(
        rt.state.left.selected_entry().map(|e| e.name.as_str()),
        Some("main.rs")
    );

    // Clicking clear (×) restores all 3 real entries and closes the filter bar cleanly.
    rt.click("pane-left-filter-clear");
    rt.frame(0.0);
    assert!(!rt.state.left.has_active_filter());
    assert!(rt.find("pane-left-filter-bar").is_none());
    assert_eq!(rt.state.left.item_count(), 3);

    // Pressing Return from the focused filter input with a folder selected enters it in one press.
    rt.update(|s, tx| {
        assert!(s.open_quick_filter(tx));
    });
    rt.frame(0.0);
    rt.key(KeyEvent {
        key: Key::Text("src".to_owned()),
        mods: Mods::default(),
    });
    rt.frame(0.0);
    assert_eq!(
        rt.state.left.selected_entry().map(|e| e.name.as_str()),
        Some("src")
    );
    rt.key(KeyEvent {
        key: Key::Enter,
        mods: Mods::default(),
    });
    rt.frame(0.0);
    assert_eq!(
        rt.state.left.cwd,
        PathBuf::from("/Users/demo/Projects/zeropane/src")
    );
    assert!(!rt.state.left.has_active_filter());
    assert!(rt.find("pane-left-filter-bar").is_none());
}

#[test]
fn bookmarks_popover_trigger_backdrop_jump_and_remove_interactions() {
    use crate::app::{QuickAccessItem, QuickAccessKind};

    let mut state = sample_state();
    state.bookmarks = vec![
        Location::local("/Users/demo/Projects/zeropane"),
        Location::local("/Users/demo/Documents"),
    ];
    let mut rt = runtime(state);

    // Popover starts closed; titlebar trigger is visible.
    assert!(rt.find("bookmarks-trigger").is_some());
    assert!(rt.find("bookmarks-popover").is_none());

    // Clicking titlebar trigger opens the anchored popover and backdrop.
    rt.click("bookmarks-trigger");
    rt.frame(0.0);
    assert!(rt.state.bookmarks_popover.is_some());
    assert!(rt.find("bookmarks-popover").is_some());
    assert!(rt.find("bookmarks-backdrop").is_some());
    assert!(rt.find("bookmarks-toggle-current").is_some());

    // Clicking outside the popover card on the backdrop dismisses it cleanly.
    let card = rect_of(&rt, "bookmarks-popover");
    let outside_x = (card[0] - 40.0).max(12.0);
    let outside_y = card[1] + card[3] * 0.5;
    rt.pointer_down(outside_x, outside_y);
    rt.pointer_up(outside_x, outside_y);
    rt.frame(0.0);
    assert!(rt.state.bookmarks_popover.is_none());
    assert!(rt.find("bookmarks-popover").is_none());

    // Seed deterministic Quick Access + 2 bookmarks and open popover.
    rt.update(|s, _| {
        s.open_bookmarks_popover_with_items(vec![
            QuickAccessItem {
                kind: QuickAccessKind::Home,
                path: PathBuf::from("/Users/demo"),
            },
            QuickAccessItem {
                kind: QuickAccessKind::Applications,
                path: PathBuf::from("/Applications"),
            },
        ]);
    });
    rt.frame(0.0);
    assert!(rt.find("bookmarks-qa-0").is_some());
    assert!(rt.find("bookmarks-jump-0").is_some());
    assert!(rt.find("bookmarks-remove-0").is_some());

    // Clicking remove (×) on bookmark 0 removes it WITHOUT navigating Left pane away.
    let before_cwd = rt.state.left.cwd.clone();
    rt.click("bookmarks-remove-0");
    rt.frame(0.0);
    assert_eq!(rt.state.left.cwd, before_cwd);
    assert_eq!(
        rt.state.bookmarks,
        vec![Location::local("/Users/demo/Documents")]
    );
    assert!(rt.state.bookmarks_popover.is_some());

    // Clicking remaining bookmark jumps Left pane and closes popover.
    rt.click("bookmarks-jump-0");
    rt.frame(0.0);
    assert!(rt.state.bookmarks_popover.is_none());
    assert_eq!(rt.state.left.cwd, PathBuf::from("/Users/demo/Documents"));

    // Re-open and click footer toggle button to bookmark current folder (`/Users/demo/Documents` is already
    // bookmarked -> removes it -> shows empty hint).
    rt.click("bookmarks-trigger");
    rt.frame(0.0);
    rt.click("bookmarks-toggle-current");
    rt.frame(0.0);
    assert!(rt.state.bookmarks.is_empty());
    assert!(rt.find("bookmarks-empty").is_some());
}

#[test]
fn bookmarks_popover_renders_remote_ssh_badge_and_truncates_long_hostnames_inside_340px() {
    use crate::app::{QuickAccessItem, QuickAccessKind};
    use crate::location::{Location, SshTarget};

    let mut state = sample_state();
    state.bookmarks = vec![
        Location::local("/Users/demo/Projects/zeropane"),
        Location::ssh(SshTarget::new("gc-ts"), "/home/sim/work"),
        Location::ssh(
            SshTarget::new("deploy-eu-central-1-prod-cluster-04.internal.example.com")
                .with_user(Some("operations".to_owned()))
                .with_port(Some(2222)),
            "/srv/deployments/microservices/billing/releases/current",
        ),
        Location::ssh(SshTarget::new("prod-web"), "/"),
    ];
    state.open_bookmarks_popover_with_items(vec![QuickAccessItem {
        kind: QuickAccessKind::Home,
        path: PathBuf::from("/Users/demo"),
    }]);

    let rt = runtime(state);
    let card = rect_of(&rt, "bookmarks-popover");
    assert!(
        (card[2] - 340.0).abs() <= 1.0,
        "bookmarks popover width must stay 340px, got {}",
        card[2]
    );

    // Local bookmark 0 has no SSH badge; remote bookmarks 1..=3 render compact fixed-width SSH badges.
    assert!(rt.find("bookmarks-ssh-badge-0").is_none());
    for bm_idx in 1..=3 {
        let badge = rect_of(&rt, &format!("bookmarks-ssh-badge-{bm_idx}"));
        let jump = rect_of(&rt, &format!("bookmarks-jump-{bm_idx}"));
        let remove = rect_of(&rt, &format!("bookmarks-remove-{bm_idx}"));
        assert!(badge[2] > 16.0 && badge[2] < 48.0, "compact SSH pill width");
        assert!(
            remove[0] + remove[2] <= card[0] + card[2] + 0.5,
            "remove button for bookmark {bm_idx} must stay within 340px popover card"
        );
        assert!(
            jump[0] + jump[2] <= remove[0] + 1.0,
            "long hostname in bookmark {bm_idx} must truncate and never overlap remove button"
        );
    }
}

#[test]
fn quick_look_text_wrap_expands_rows_toggles_header_button_and_hides_for_metadata() {
    let mut rt = runtime(sample_state());
    let entry = DirEntry::from_parts(
        "README.md".to_owned(),
        PathBuf::from("/Users/demo/Projects/zeropane/README.md"),
        EntryKind::File,
        Some(512),
        "just now".to_owned(),
    );
    let long_line = "This is a deliberately very long Markdown paragraph intended to exceed the opposite Quick Look preview pane width multiple times so soft wrapping expands row height cleanly in Rune.".repeat(2);
    let text_preview = crate::preview::highlight_text_source(
        &format!("{long_line}\nshort line"),
        rune_highlights::Lang::PLAIN,
        512,
        false,
    );
    rt.state.preview = Some(PreviewState::ready(
        PaneSide::Right,
        &entry,
        "Markdown document",
        PreviewContent::Text(text_preview),
    ));
    rt.frame(0.0);

    // Wrap defaults to On; header toggle is visible, long row wraps taller than one line,
    // and horizontal scroll max stays 0.
    assert!(rt.state.preview_wrap);
    assert!(rt.find("quick-look-wrap").is_some());
    let wrapped_rect = rect_of(&rt, "ql-0");
    let short_rect = rect_of(&rt, "ql-1");
    assert!(
        wrapped_rect[3] > theme::CODE_LINE_HEIGHT * 1.5,
        "expected wrapped row 0 to span multiple lines, got height {}",
        wrapped_rect[3]
    );
    assert!(
        (short_rect[3] - theme::CODE_LINE_HEIGHT).abs() < 1.0,
        "expected short row 1 height ~{}, got {}",
        theme::CODE_LINE_HEIGHT,
        short_rect[3]
    );
    let (wrapped_max_x, _) = rt
        .scroll_max_f64("preview-right-scroll")
        .expect("wrapped scroll max");
    assert!(
        wrapped_max_x <= 1.0,
        "expected no horizontal overflow when wrap is on, got max_x={wrapped_max_x}"
    );

    // Clicking Wrap toggles to Off; row 0 collapses back to single-line height and enables horizontal scroll.
    rt.click("quick-look-wrap");
    rt.frame(0.0);
    assert!(!rt.state.preview_wrap);
    let unwrapped_rect = rect_of(&rt, "ql-0");
    assert!(
        (unwrapped_rect[3] - theme::CODE_LINE_HEIGHT).abs() < 1.0,
        "expected unwrapped row 0 height ~{}, got {}",
        theme::CODE_LINE_HEIGHT,
        unwrapped_rect[3]
    );
    let (unwrapped_max_x, _) = rt
        .scroll_max_f64("preview-right-scroll")
        .expect("unwrapped scroll max");
    assert!(
        unwrapped_max_x > 100.0,
        "expected unwrapped long line to enable horizontal scrolling, got max_x={unwrapped_max_x}"
    );

    // Switching to a metadata preview hides the Wrap header toggle cleanly.
    rt.update(|s, _| {
        s.preview = Some(PreviewState::ready(
            PaneSide::Right,
            &entry,
            "Binary file",
            PreviewContent::Metadata(sample_metadata("Binary file", None)),
        ));
    });
    rt.frame(0.0);
    assert!(rt.find("quick-look-wrap").is_none());
}

#[test]
fn quick_look_text_wrap_toggle_preserves_vertical_scroll_and_resets_horizontal_scroll() {
    let mut rt = runtime(sample_state());
    let entry = DirEntry::from_parts(
        "long_source.rs".to_owned(),
        PathBuf::from("/Users/demo/Projects/zeropane/src/long_source.rs"),
        EntryKind::File,
        Some(32_768),
        "just now".to_owned(),
    );
    let mut source = String::new();
    for i in 0..200 {
        let _ = std::fmt::Write::write_fmt(
            &mut source,
            format_args!(
                "fn line_{i:03}() -> &'static str {{ \"a deliberately long line of Rust source code that wraps multiple times inside the Quick Look preview pane width for line {i:03}\" }}\n"
            ),
        );
    }
    let text_preview = crate::preview::highlight_text_source(
        &source,
        rune_highlights::Lang::from_name("rust").unwrap_or(rune_highlights::Lang::PLAIN),
        source.len() as u64,
        false,
    );
    rt.state.preview_wrap = false;
    rt.state.preview = Some(PreviewState::ready(
        PaneSide::Right,
        &entry,
        "Rust source file",
        PreviewContent::Text(text_preview),
    ));
    rt.frame(0.0);

    let scroll_key = "preview-right-scroll";
    let viewport_rect = rect_of(&rt, scroll_key);

    // Scroll deep into the file and horizontally right while Wrap is Off.
    let target_y = 120.0 * f64::from(theme::CODE_LINE_HEIGHT);
    rt.update(|_, tx| {
        tx.scroll_to_instant_f64(scroll_key, 220.0, target_y);
    });
    rt.frame(0.0);
    let (x_before, y_before) = rt
        .scroll_offset_f64(scroll_key)
        .expect("scroll offset before wrap on");
    assert!(
        x_before > 100.0,
        "expected horizontal scroll > 100, got {x_before}"
    );
    assert!(
        y_before > 1000.0,
        "expected vertical scroll > 1000, got {y_before}"
    );
    let row_before = rect_of(&rt, "ql-120");
    assert!(
        row_before[1] >= viewport_rect[1] - 40.0
            && row_before[1] <= viewport_rect[1] + viewport_rect[3],
        "expected ql-120 visible before toggling wrap, viewport={viewport_rect:?}, row={row_before:?}"
    );

    // Toggle Wrap Off -> On: must keep the scrolled reading position instead of jumping to top,
    // and must render wrapped lines cleanly from the left edge without horizontal clipping.
    rt.click("quick-look-wrap");
    rt.frame(0.0);
    assert!(rt.state.preview_wrap);
    let (_, y_after_on) = rt
        .scroll_offset_f64(scroll_key)
        .expect("scroll offset after wrap on");
    assert!(
        y_after_on > 1000.0,
        "expected vertical scroll to stay near reading position after Wrap Off -> On, got y={y_after_on}"
    );
    let row_after_on = rect_of(&rt, "ql-120");
    assert!(
        row_after_on[1] >= viewport_rect[1] - 40.0
            && row_after_on[1] <= viewport_rect[1] + viewport_rect[3],
        "expected ql-120 to remain visible after Wrap Off -> On, viewport={viewport_rect:?}, row={row_after_on:?}"
    );
    assert!(
        row_after_on[3] > theme::CODE_LINE_HEIGHT * 1.5,
        "expected ql-120 to wrap onto multiple lines, got height {}",
        row_after_on[3]
    );
    assert!(
        (row_after_on[0] - (viewport_rect[0] + 16.0)).abs() <= 1.0,
        "expected wrapped ql-120 aligned to left padding, viewport_x={}, row_x={}",
        viewport_rect[0],
        row_after_on[0]
    );

    // Toggle Wrap On -> Off: horizontal scroll must start cleanly at 0 (no stale x restored),
    // and vertical reading position must remain preserved.
    rt.click("quick-look-wrap");
    rt.frame(0.0);
    assert!(!rt.state.preview_wrap);
    let (x_after_off, y_after_off) = rt
        .scroll_offset_f64(scroll_key)
        .expect("scroll offset after wrap off");
    assert!(
        x_after_off <= 1.0,
        "expected horizontal scroll to be reset to 0 after Wrap Off -> On -> Off, got x={x_after_off}"
    );
    assert!(
        y_after_off > 1000.0,
        "expected vertical scroll to remain preserved after Wrap On -> Off, got y={y_after_off}"
    );
    let row_after_off = rect_of(&rt, "ql-120");
    assert!(
        row_after_off[1] >= viewport_rect[1] - 40.0
            && row_after_off[1] <= viewport_rect[1] + viewport_rect[3],
        "expected ql-120 to remain visible after Wrap On -> Off, viewport={viewport_rect:?}, row={row_after_off:?}"
    );

    // Scroll to the very bottom while Wrap is Off, then toggle Wrap Off -> On:
    // reading position must stay near the bottom instead of jumping to top.
    let (_, max_y_bottom) = rt
        .scroll_max_f64(scroll_key)
        .expect("max scroll before bottom test");
    rt.update(|_, tx| {
        tx.scroll_to_instant_f64(scroll_key, 180.0, max_y_bottom);
    });
    rt.frame(0.0);
    rt.click("quick-look-wrap");
    rt.frame(0.0);
    assert!(rt.state.preview_wrap);
    let (_, y_bottom_after_on) = rt
        .scroll_offset_f64(scroll_key)
        .expect("scroll offset after bottom wrap on");
    assert!(
        y_bottom_after_on > max_y_bottom * 0.5,
        "expected bottom scroll position preserved after Wrap Off -> On, got y={y_bottom_after_on} (max_y_before={max_y_bottom})"
    );
}

#[test]
fn quick_look_diff_and_ansi_wrap_toggle_preserve_vertical_scroll_and_reset_horizontal_scroll() {
    // 1. Diff preview: Wrap Off -> On preserves vertical scroll; On -> Off resets horizontal scroll.
    let mut rt = runtime(sample_state());
    let diff_entry = DirEntry::from_parts(
        "large.diff".to_owned(),
        PathBuf::from("/Users/demo/Projects/zeropane/large.diff"),
        EntryKind::File,
        Some(16_384),
        "just now".to_owned(),
    );
    let mut patch = String::from(
        "diff --git a/src/lib.rs b/src/lib.rs\n--- a/src/lib.rs\n+++ b/src/lib.rs\n@@ -1,120 +1,120 @@\n",
    );
    for i in 0..120 {
        let _ = std::fmt::Write::write_fmt(
            &mut patch,
            format_args!(
                "+let diff_line_{i:03} = \"a deliberately long added line in a unified diff preview that exceeds the preview pane width so horizontal scrolling is active\";\n"
            ),
        );
    }
    let parsed = rune_kit_core::diff::parse(&patch);
    rt.update(|s, _| {
        s.preview_wrap = false;
        s.diff_preview_state.set_files(parsed);
        s.diff_preview_state.set_mode(DiffMode::Unified);
        s.diff_preview_state.set_wrap(false);
        s.preview = Some(PreviewState::ready(
            PaneSide::Right,
            &diff_entry,
            "Diff patch",
            PreviewContent::Diff(DiffPreviewMeta {
                file_count: 1,
                additions: 120,
                deletions: 0,
                total_bytes: patch.len() as u64,
                shown_bytes: patch.len(),
                truncated: false,
                mode: DiffMode::Unified,
            }),
        ));
    });
    rt.frame(0.0);

    let diff_scroll_key = "preview-right-scroll/scroll";
    rt.update(|_, tx| {
        tx.scroll_to_instant_f64(diff_scroll_key, 200.0, 1400.0);
    });
    rt.frame(0.0);
    let (dx_before, dy_before) = rt
        .scroll_offset_f64(diff_scroll_key)
        .expect("diff scroll offset before wrap on");
    assert!(dx_before > 100.0, "expected diff x > 100, got {dx_before}");
    assert!(dy_before > 800.0, "expected diff y > 800, got {dy_before}");

    rt.click("quick-look-wrap");
    rt.frame(0.0);
    assert!(rt.state.preview_wrap);
    let (_, dy_after_on) = rt
        .scroll_offset_f64(diff_scroll_key)
        .expect("diff scroll offset after wrap on");
    assert!(
        dy_after_on > 800.0,
        "expected diff vertical scroll preserved after Wrap Off -> On, got y={dy_after_on}"
    );

    rt.click("quick-look-wrap");
    rt.frame(0.0);
    assert!(!rt.state.preview_wrap);
    let (dx_after_off, dy_after_off) = rt
        .scroll_offset_f64(diff_scroll_key)
        .expect("diff scroll offset after wrap off");
    assert!(
        dx_after_off <= 1.0,
        "expected diff horizontal scroll reset after Wrap On -> Off, got x={dx_after_off}"
    );
    assert!(
        dy_after_off > 800.0,
        "expected diff vertical scroll preserved after Wrap On -> Off, got y={dy_after_off}"
    );

    // 2. ANSI log preview: Wrap Off -> On preserves vertical scroll; On -> Off resets horizontal scroll.
    let mut rt_ansi = runtime(sample_state());
    let log_entry = DirEntry::from_parts(
        "build.ansi".to_owned(),
        PathBuf::from("/Users/demo/Projects/zeropane/build.ansi"),
        EntryKind::File,
        Some(16_384),
        "just now".to_owned(),
    );
    let mut log_text = String::new();
    for i in 0..120 {
        let _ = std::fmt::Write::write_fmt(
            &mut log_text,
            format_args!(
                "\x1b[1;32mINFO\x1b[0m [{i:03}] a deliberately long ANSI-colored build log line that exceeds the preview pane width so horizontal scrolling is active\n"
            ),
        );
    }
    rt_ansi.update(|s, _| {
        s.preview_wrap = false;
        s.ansi_log_state = rune_kit_core::ansi_log::AnsiLog::parse(&log_text);
        s.preview = Some(PreviewState::ready(
            PaneSide::Right,
            &log_entry,
            "ANSI log",
            PreviewContent::AnsiLog(AnsiLogPreviewMeta {
                total_bytes: log_text.len() as u64,
                shown_bytes: log_text.len(),
                truncated: false,
            }),
        ));
    });
    rt_ansi.frame(0.0);

    let ansi_scroll_key = "preview-right-scroll/scroll";
    rt_ansi.update(|_, tx| {
        tx.scroll_to_instant_f64(ansi_scroll_key, 200.0, 1400.0);
    });
    rt_ansi.frame(0.0);
    let (ax_before, ay_before) = rt_ansi
        .scroll_offset_f64(ansi_scroll_key)
        .expect("ansi scroll offset before wrap on");
    assert!(ax_before > 100.0, "expected ansi x > 100, got {ax_before}");
    assert!(ay_before > 800.0, "expected ansi y > 800, got {ay_before}");

    rt_ansi.click("quick-look-wrap");
    rt_ansi.frame(0.0);
    assert!(rt_ansi.state.preview_wrap);
    let (_, ay_after_on) = rt_ansi
        .scroll_offset_f64(ansi_scroll_key)
        .expect("ansi scroll offset after wrap on");
    assert!(
        ay_after_on > 800.0,
        "expected ansi vertical scroll preserved after Wrap Off -> On, got y={ay_after_on}"
    );

    rt_ansi.click("quick-look-wrap");
    rt_ansi.frame(0.0);
    assert!(!rt_ansi.state.preview_wrap);
    let (ax_after_off, ay_after_off) = rt_ansi
        .scroll_offset_f64(ansi_scroll_key)
        .expect("ansi scroll offset after wrap off");
    assert!(
        ax_after_off <= 1.0,
        "expected ansi horizontal scroll reset after Wrap On -> Off, got x={ax_after_off}"
    );
    assert!(
        ay_after_off > 800.0,
        "expected ansi vertical scroll preserved after Wrap On -> Off, got y={ay_after_off}"
    );
}

#[test]
fn quick_look_pdf_body_renders_pagination_buttons_hides_wrap_and_handles_single_page() {
    let mut rt = runtime(sample_state());
    let entry = DirEntry::from_parts(
        "architecture.pdf".to_owned(),
        PathBuf::from("/Users/demo/Projects/zeropane/docs/architecture.pdf"),
        EntryKind::File,
        Some(245_760),
        "just now".to_owned(),
    );
    let image = sample_image(64, 96);
    let fallback_meta = sample_metadata("PDF document", None);

    // Multi-page PDF renders canvas + pagination bar and hides Wrap toggle.
    rt.state.preview = Some(PreviewState::ready(
        PaneSide::Right,
        &entry,
        "PDF document",
        PreviewContent::Pdf(PdfDocumentPreview::ready(
            None,
            3,
            0,
            image.clone(),
            [64, 96],
            fallback_meta.clone(),
        )),
    ));
    rt.frame(0.0);

    assert!(rt.find("quick-look-pdf-body").is_some());
    assert!(rt.find("quick-look-pdf-canvas").is_some());
    assert!(rt.find("quick-look-pdf-pagination").is_some());
    assert!(rt.find("quick-look-pdf-prev").is_some());
    assert!(rt.find("quick-look-pdf-next").is_some());
    assert!(rt.find("quick-look-wrap").is_none());
    assert!(rt.find("quick-look-md-mode").is_none());

    // Clicking Next advances from page 0 to page 1.
    rt.click("quick-look-pdf-next");
    rt.frame(0.0);
    assert!(matches!(
        &rt.state.preview.as_ref().expect("preview").content,
        PreviewContent::Pdf(pdf) if pdf.page_index == 1
    ));

    // Clicking Prev returns to page 0.
    rt.click("quick-look-pdf-prev");
    rt.frame(0.0);
    assert!(matches!(
        &rt.state.preview.as_ref().expect("preview").content,
        PreviewContent::Pdf(pdf) if pdf.page_index == 0
    ));

    // Single-page PDF omits Prev/Next buttons while showing the Page 1 / 1 caption.
    rt.update(|s, _| {
        s.preview = Some(PreviewState::ready(
            PaneSide::Right,
            &entry,
            "PDF document",
            PreviewContent::Pdf(PdfDocumentPreview::ready(
                None,
                1,
                0,
                image.clone(),
                [64, 96],
                fallback_meta.clone(),
            )),
        ));
    });
    rt.frame(0.0);
    assert!(rt.find("quick-look-pdf-pagination").is_none());
    assert!(rt.find("quick-look-pdf-page-indicator").is_some());

    // PDF page error falls back gracefully to metadata body.
    rt.update(|s, _| {
        s.preview = Some(PreviewState::ready(
            PaneSide::Right,
            &entry,
            "PDF document",
            PreviewContent::Pdf(PdfDocumentPreview {
                doc: None,
                page_count: 3,
                page_index: 1,
                image: None,
                status: PdfPageStatus::Error("corrupt page stream".to_owned()),
                fallback_meta: fallback_meta.clone(),
            }),
        ));
    });
    rt.frame(0.0);
    assert!(rt.find("quick-look-metadata-body").is_some());
}

#[test]
fn quick_look_renders_mermaid_diagram_toggles_source_and_handles_errors() {
    let mut rt = runtime(sample_state());
    let mmd_entry = DirEntry::from_parts(
        "flow.mmd".to_owned(),
        PathBuf::from("/Users/demo/Projects/zeropane/docs/flow.mmd"),
        EntryKind::File,
        Some(96),
        "just now".to_owned(),
    );
    rt.state.preview = Some(PreviewState::ready(
        PaneSide::Right,
        &mmd_entry,
        "Mermaid diagram",
        PreviewContent::Mermaid(MermaidPreview::rendered(
            "flowchart LR\n  A[Start] --> B[End]\n",
            96,
            false,
        )),
    ));
    rt.frame(0.0);
    assert!(rt.find("quick-look-mermaid-body").is_some());
    assert!(rt.find("quick-look-mermaid-card").is_some());
    assert!(rt.find("quick-look-mermaid-mode").is_some());
    assert!(rt.find("quick-look-wrap").is_none());
    assert!(rt.find("quick-look-mermaid-error").is_none());

    // Wide flowchart must stay inside the preview pane origin and enable horizontal scrolling.
    let wide_mmd = concat!(
        "flowchart TD\n",
        "  A[Active Pane Selection] --> B1[Markdown + Mermaid + Local Images]\n",
        "  A --> B2[Native Mermaid Vector Diagram]\n",
        "  A --> B3[Virtualized Unified and Split Diff]\n",
        "  A --> B4[ANSI SGR Colored Build Log]\n",
        "  A --> B5[CoreGraphics On-Demand PDF Page]\n",
        "  A --> B6[Zero-Decompress ZIP Central Directory]\n",
        "  A --> B7[Scaled ImageCache Raster Decode]\n",
        "  B1 & B2 & B3 & B4 & B5 & B6 & B7 --> Z[Opposite Pane GPU Render]\n",
    );
    rt.update(|s, _| {
        s.preview = Some(PreviewState::ready(
            PaneSide::Left,
            &mmd_entry,
            "Mermaid diagram",
            PreviewContent::Mermaid(MermaidPreview::rendered(
                wide_mmd,
                wide_mmd.len() as u64,
                false,
            )),
        ));
    });
    rt.frame(0.0);
    let card_rect = rect_of(&rt, "quick-look-mermaid-card");
    assert!(
        card_rect[0] >= 0.0,
        "wide Mermaid card must not overflow left past pane origin, got x={}",
        card_rect[0]
    );
    let (max_x, _) = rt
        .scroll_max_f64("preview-left-scroll")
        .expect("mermaid scroll max");
    assert!(
        max_x > 10.0,
        "wide Mermaid diagram should enable horizontal scrolling, got max_x={max_x}"
    );

    rt.click("quick-look-mermaid-mode");
    rt.frame(0.0);
    assert!(rt.find("quick-look-text-body").is_some());
    assert!(rt.find("quick-look-wrap").is_some());

    // Invalid Mermaid renders error notice + source fallback without crashing.
    rt.update(|s, _| {
        s.preview = Some(PreviewState::ready(
            PaneSide::Right,
            &mmd_entry,
            "Mermaid diagram",
            PreviewContent::Mermaid(MermaidPreview::rendered(
                "notAValidDiagramType\n  foo bar\n",
                32,
                true,
            )),
        ));
    });
    rt.frame(0.0);
    assert!(rt.find("quick-look-mermaid-error").is_some());
    assert!(rt.find("quick-look-truncated").is_some());
}

#[test]
fn quick_look_renders_diff_and_toggles_split_mode() {
    let mut rt = runtime(sample_state());
    let diff_entry = DirEntry::from_parts(
        "fix.diff".to_owned(),
        PathBuf::from("/Users/demo/Projects/zeropane/fix.diff"),
        EntryKind::File,
        Some(320),
        "just now".to_owned(),
    );
    let parsed = rune_kit_core::diff::parse(concat!(
        "diff --git a/src/lib.rs b/src/lib.rs\n",
        "--- a/src/lib.rs\n",
        "+++ b/src/lib.rs\n",
        "@@ -1,2 +1,2 @@\n",
        "-let old = 1;\n",
        "+let new = 2;\n",
    ));
    rt.update(|s, _| {
        s.diff_preview_state.set_files(parsed);
        s.diff_preview_state.set_mode(DiffMode::Unified);
        s.diff_preview_state.set_wrap(true);
        s.preview = Some(PreviewState::ready(
            PaneSide::Right,
            &diff_entry,
            "Diff patch",
            PreviewContent::Diff(DiffPreviewMeta {
                file_count: 1,
                additions: 1,
                deletions: 1,
                total_bytes: 320,
                shown_bytes: 320,
                truncated: false,
                mode: DiffMode::Unified,
            }),
        ));
    });
    rt.frame(0.0);
    assert!(rt.find("quick-look-diff-body").is_some());
    assert!(rt.find("quick-look-diff-mode").is_some());
    assert!(rt.find("quick-look-wrap").is_some());

    rt.click("quick-look-diff-mode");
    rt.frame(0.0);
    assert_eq!(rt.state.diff_preview_state.mode(), DiffMode::Split);
}

#[test]
fn quick_look_renders_ansi_log_with_wrap_and_truncation() {
    let mut rt = runtime(sample_state());
    let log_entry = DirEntry::from_parts(
        "build.log".to_owned(),
        PathBuf::from("/Users/demo/Projects/zeropane/build.log"),
        EntryKind::File,
        Some(1_024),
        "just now".to_owned(),
    );
    rt.update(|s, _| {
        s.ansi_log_state = rune_kit_core::ansi_log::AnsiLog::parse(
            "\x1b[1;32mPASS\x1b[0m all tests\n\x1b[33mWARN\x1b[0m minor hint\n",
        );
        s.preview = Some(PreviewState::ready(
            PaneSide::Right,
            &log_entry,
            "ANSI log",
            PreviewContent::AnsiLog(AnsiLogPreviewMeta {
                total_bytes: 300_000,
                shown_bytes: 262_144,
                truncated: true,
            }),
        ));
    });
    rt.frame(0.0);
    assert!(rt.find("quick-look-ansi-log-body").is_some());
    assert!(rt.find("quick-look-wrap").is_some());
    assert!(rt.find("quick-look-truncated").is_some());
}

#[test]
fn quick_look_media_preview_renders_video_audio_controls_and_error_fallback() {
    let mut rt = runtime(sample_state());
    let meta = sample_metadata("MP4 video", None);

    // 1. Video preview renders stage + transport controls, hides Wrap, and responds to clicks.
    let video_entry = DirEntry::from_parts(
        "demo.mp4".to_owned(),
        PathBuf::from("/Users/demo/Movies/demo.mp4"),
        EntryKind::File,
        Some(4_280_000),
        "just now".to_owned(),
    );
    rt.update(|s, _| {
        s.preview = Some(PreviewState::ready(
            PaneSide::Right,
            &video_entry,
            "MP4 video",
            PreviewContent::Media(Box::new(MediaPreview::ready_scene(
                MediaKind::Video,
                None,
                None,
                Some(94.0),
                Some((1920, 1080)),
                true,
                meta.clone(),
            ))),
        ));
    });
    rt.frame(0.0);
    assert!(rt.find("quick-look-media-body").is_some());
    assert!(rt.find("quick-look-video-canvas").is_some());
    assert!(rt.find("quick-look-media-controls").is_some());
    assert!(rt.find("quick-look-media-scrubber").is_some());
    assert!(rt.find("quick-look-media-play").is_some());
    assert!(rt.find("quick-look-media-back").is_some());
    assert!(rt.find("quick-look-media-forward").is_some());
    assert!(rt.find("quick-look-media-mute").is_some());
    assert!(
        rt.find("quick-look-wrap").is_none(),
        "Wrap toggle must stay hidden for video previews"
    );

    // Clicking video canvas toggles play; clicking +5s advances time; clicking Mute toggles mute.
    rt.click("quick-look-video-canvas");
    rt.frame(0.0);
    assert!(matches!(
        &rt.state.preview.as_ref().expect("preview").content,
        PreviewContent::Media(m) if m.is_playing()
    ));
    rt.click("quick-look-media-forward");
    rt.frame(0.0);
    assert!(matches!(
        &rt.state.preview.as_ref().expect("preview").content,
        PreviewContent::Media(m) if (m.displayed_time() - 5.0).abs() < 0.01
    ));
    rt.click("quick-look-media-mute");
    rt.frame(0.0);
    assert!(matches!(
        &rt.state.preview.as_ref().expect("preview").content,
        PreviewContent::Media(m) if m.is_muted()
    ));

    // 2. Audio preview backed by real in-memory WAV Player renders audio card + controls.
    let audio_entry = DirEntry::from_parts(
        "jingle.wav".to_owned(),
        PathBuf::from("/Users/demo/Music/jingle.wav"),
        EntryKind::File,
        Some(32_044),
        "just now".to_owned(),
    );
    let wav = Arc::<[u8]>::from(preview::synth_pcm_wav_bytes(8_000, 16_000));
    let audio_player =
        rune::Player::audio_stream(rune::MediaStream::from_bytes(wav, "audio/wav", "wav"));
    rt.update(|s, _| {
        s.preview = Some(PreviewState::ready(
            PaneSide::Right,
            &audio_entry,
            "WAV audio",
            PreviewContent::Media(Box::new(MediaPreview::ready_scene(
                MediaKind::Audio,
                Some(audio_player),
                None,
                Some(2.0),
                None,
                true,
                meta.clone(),
            ))),
        ));
    });
    rt.frame(0.0);
    assert!(rt.find("quick-look-audio-card").is_some());
    assert!(rt.find("quick-look-media-controls").is_some());
    assert!(rt.find("quick-look-wrap").is_none());

    // 3. Failed Player falls back gracefully to metadata view instead of rendering broken controls.
    let broken_player = rune::Player::file("/nonexistent/corrupt.ogg");
    rt.update(|s, _| {
        s.preview = Some(PreviewState::ready(
            PaneSide::Right,
            &video_entry,
            "MP4 video",
            PreviewContent::Media(Box::new(MediaPreview::ready_scene(
                MediaKind::Video,
                Some(broken_player),
                None,
                None,
                None,
                false,
                meta,
            ))),
        ));
    });
    rt.frame(0.0);
    assert!(rt.find("quick-look-metadata-body").is_some());
    assert!(rt.find("quick-look-media-controls").is_none());
}

#[test]
fn row_drag_source_preserves_clicks_and_activates_dimmed_preview_past_threshold() {
    let mut rt = runtime(sample_state());

    // 1. Short click below drag threshold selects row normally without starting a drag.
    let (cx, cy) = rt.find("l-2").expect("l-2 row");
    rt.pointer_down(cx, cy);
    rt.pointer_move(cx + 1.0, cy);
    rt.pointer_up(cx + 1.0, cy);
    rt.frame(0.0);
    assert!(!rt.is_app_dragging());
    assert!(rt.state.active_drag.is_none());
    assert_eq!(rt.state.left.selected, 2);

    // 2. Cmd+Click multi-selects l-2 and l-3 cleanly without triggering a drag.
    click_with_mods(&mut rt, "l-3", Mods::CMD);
    assert_eq!(rt.state.left.action_targets().len(), 2);
    assert!(!rt.is_app_dragging());

    // 3. Dragging past threshold from multi-selected row l-3 starts multi-item drag,
    //    dims both selected source rows, and keeps multi-selection intact.
    let (c3x, c3y) = rt.find("l-3").expect("l-3 row");
    rt.pointer_down(c3x, c3y);
    rt.pointer_move(c3x + 30.0, c3y);
    rt.frame(0.0);
    assert!(rt.is_app_dragging());
    let drag = rt.state.active_drag.as_ref().expect("active drag");
    assert_eq!(drag.payload.items.len(), 2);
    assert!(
        rt.state.is_path_dragged(
            PaneSide::Left,
            rt.state.left.entries[2]
                .as_local_path()
                .expect("local row 2")
        )
    );
    assert!(
        rt.state.is_path_dragged(
            PaneSide::Left,
            rt.state.left.entries[3]
                .as_local_path()
                .expect("local row 3")
        )
    );

    // Releasing without a drop target ends drag cleanly and clears dimming.
    rt.pointer_up(c3x + 30.0, c3y);
    rt.frame(0.0);
    assert!(!rt.is_app_dragging());
    assert!(rt.state.active_drag.is_none());

    // 4. Parent row `..` (l-0) never starts a drag even past threshold.
    let (c0x, c0y) = rt.find("l-0").expect("l-0 parent row");
    rt.pointer_down(c0x, c0y);
    rt.pointer_move(c0x + 30.0, c0y);
    rt.frame(0.0);
    assert!(!rt.is_app_dragging());
    assert!(rt.state.active_drag.is_none());
    rt.pointer_up(c0x + 30.0, c0y);
    rt.frame(0.0);
}

#[test]
fn headless_drag_and_drop_transfers_across_panes_folders_parent_and_modifiers() {
    let fx = DndFixture::new("ui-dnd-transfer");

    // 1. Opposite pane drop onto `.app` bundle falls through to opposite pane `cwd` (Move on same volume),
    //    and live Option modifier switches status bar & action to Copy without releasing.
    let mut rt = runtime(fx.make_state(Some(10), Some(10)));
    let (sx, sy) = rt
        .find(&row_key(&rt, PaneSide::Left, "one.txt"))
        .expect("one.txt");
    let (app_x, app_y) = rt
        .find(&row_key(&rt, PaneSide::Right, "Tool.app"))
        .expect("Tool.app");
    let (rsub_x, rsub_y) = rt
        .find(&row_key(&rt, PaneSide::Right, "inbox"))
        .expect("inbox");

    rt.pointer_down(sx, sy);
    rt.pointer_move(app_x, app_y);
    rt.frame(0.0);
    assert_eq!(
        rt.state
            .active_drag
            .as_ref()
            .and_then(|d| d.hovered_target.as_ref())
            .map(|h| &h.target),
        Some(&DropTarget::Pane(PaneSide::Right))
    );
    assert_eq!(
        rt.state.resolved_active_drag_kind(),
        Some(TransferKind::Move)
    );
    assert!(format_status_summary(&rt.state).starts_with("Move \"one.txt\" →"));
    assert_eq!(status_shortcut_hints(&rt.state), DRAG_STATUS_HINTS);

    // Toggle Option mid-drag -> live Copy switch!
    rt.physical_input(PhysicalInput::Modifiers(Mods::ALT));
    rt.frame(0.0);
    assert_eq!(
        rt.state.resolved_active_drag_kind(),
        Some(TransferKind::Copy)
    );
    assert!(format_status_summary(&rt.state).starts_with("Copy \"one.txt\" →"));

    // Move into Right pane subfolder `inbox/` -> mutually exclusive row target supersedes pane target.
    rt.pointer_move(rsub_x, rsub_y);
    rt.frame(0.0);
    assert!(matches!(
        rt.state
            .active_drag
            .as_ref()
            .and_then(|d| d.hovered_target.as_ref())
            .map(|h| &h.target),
        Some(DropTarget::DirectoryRow {
            side: PaneSide::Right,
            ..
        })
    ));

    // Release with Option held -> copies one.txt into right/inbox, keeping source intact!
    rt.pointer_up(rsub_x, rsub_y);
    rt.physical_input(PhysicalInput::Modifiers(Mods::default()));
    rt.frame(0.0);
    assert!(rt.state.active_drag.is_none());
    assert!(fx.ws.left.join("one.txt").is_file());
    assert!(fx.right_sub.join("one.txt").is_file());
    assert_eq!(
        rt.state.status_notice.as_deref(),
        Some("Copied \"one.txt\"")
    );

    // 2. Multi-file drop onto same-pane subfolder `folder/` moves both selected items.
    let one_key = row_key(&rt, PaneSide::Left, "one.txt");
    let two_key = row_key(&rt, PaneSide::Left, "two.txt");
    rt.click(&one_key);
    rt.frame(0.0);
    click_with_mods(&mut rt, &two_key, Mods::CMD);
    assert_eq!(rt.state.left.action_targets().len(), 2);

    let (x2, y2) = rt.find(&two_key).expect("two.txt");
    let (lsub_x, lsub_y) = rt
        .find(&row_key(&rt, PaneSide::Left, "folder"))
        .expect("folder");
    rt.pointer_down(x2, y2);
    rt.pointer_move(lsub_x, lsub_y);
    rt.frame(0.0);
    assert!(format_status_summary(&rt.state).starts_with("Move 2 items →"));
    rt.pointer_up(lsub_x, lsub_y);
    rt.frame(0.0);
    assert!(!fx.ws.left.join("one.txt").exists());
    assert!(!fx.ws.left.join("two.txt").exists());
    assert!(fx.left_sub.join("one.txt").is_file());
    assert!(fx.left_sub.join("two.txt").is_file());
    assert!(!rt.state.left.has_multi_selection());
    assert_eq!(rt.state.status_notice.as_deref(), Some("Moved 2 items"));

    // 3. Drop three.txt onto Left pane's `..` parent row -> moves three.txt into workspace root.
    let (x3, y3) = rt
        .find(&row_key(&rt, PaneSide::Left, "three.txt"))
        .expect("three.txt");
    let (p_x, p_y) = rt.find("l-0").expect("l-0 parent row");
    rt.pointer_down(x3, y3);
    rt.pointer_move(p_x, p_y);
    rt.frame(0.0);
    assert!(matches!(
        rt.state
            .active_drag
            .as_ref()
            .and_then(|d| d.hovered_target.as_ref())
            .map(|h| &h.target),
        Some(DropTarget::ParentRow {
            side: PaneSide::Left,
            ..
        })
    ));
    rt.pointer_up(p_x, p_y);
    rt.frame(0.0);
    assert!(!fx.ws.left.join("three.txt").exists());
    assert!(fx.ws.root().join("three.txt").is_file());

    // 4. Cross-volume default Copy vs Command-forced Move.
    std::fs::write(fx.ws.left.join("cross.txt"), b"xvol").expect("write cross");
    let mut rt_xvol = runtime(fx.make_state(Some(100), Some(200)));
    let (cx, cy) = rt_xvol
        .find(&row_key(&rt_xvol, PaneSide::Left, "cross.txt"))
        .expect("cross.txt");
    let (rx, ry) = rt_xvol
        .find(&row_key(&rt_xvol, PaneSide::Right, "target.txt"))
        .expect("target.txt");
    rt_xvol.pointer_down(cx, cy);
    rt_xvol.pointer_move(rx, ry);
    rt_xvol.frame(0.0);
    assert_eq!(
        rt_xvol.state.resolved_active_drag_kind(),
        Some(TransferKind::Copy)
    );
    rt_xvol.physical_input(PhysicalInput::Modifiers(Mods::CMD));
    rt_xvol.frame(0.0);
    assert_eq!(
        rt_xvol.state.resolved_active_drag_kind(),
        Some(TransferKind::Move)
    );
    rt_xvol.pointer_up(rx, ry);
    rt_xvol.physical_input(PhysicalInput::Modifiers(Mods::default()));
    rt_xvol.frame(0.0);
    assert!(!fx.ws.left.join("cross.txt").exists());
    assert!(fx.ws.right.join("cross.txt").is_file());
}

#[test]
fn headless_drag_and_drop_enforces_same_pane_escape_and_quick_look_guards() {
    let fx = DndFixture::new("ui-dnd-guards");
    let mut rt = runtime(fx.make_state(Some(10), Some(10)));

    // 1. Same-pane background drop is rejected even with Option held.
    let (sx, sy) = rt
        .find(&row_key(&rt, PaneSide::Left, "one.txt"))
        .expect("one.txt");
    let (l_file_x, l_file_y) = rt
        .find(&row_key(&rt, PaneSide::Left, "two.txt"))
        .expect("two.txt");
    rt.physical_input(PhysicalInput::Modifiers(Mods::ALT));
    rt.pointer_down(sx, sy);
    rt.pointer_move(l_file_x, l_file_y);
    rt.frame(0.0);
    assert!(rt.is_app_dragging());
    assert!(
        rt.state
            .active_drag
            .as_ref()
            .and_then(|d| d.hovered_target.as_ref())
            .is_none(),
        "same-pane background / file row must be rejected even with Option held"
    );
    rt.pointer_up(l_file_x, l_file_y);
    rt.physical_input(PhysicalInput::Modifiers(Mods::default()));
    rt.frame(0.0);
    assert!(!fx.ws.left.join("one 2.txt").exists());

    // 2. Escape cancels an active drag over a valid target without mutating files.
    let (rx, ry) = rt
        .find(&row_key(&rt, PaneSide::Right, "target.txt"))
        .expect("target.txt");
    rt.pointer_down(sx, sy);
    rt.pointer_move(rx, ry);
    rt.frame(0.0);
    assert!(rt.state.active_drag.is_some());
    rt.key(Key::Escape.into());
    rt.frame(0.0);
    assert!(!rt.is_app_dragging());
    assert!(rt.state.active_drag.is_none());
    assert!(fx.ws.left.join("one.txt").is_file());
    assert!(!fx.ws.right.join("one.txt").exists());
    rt.pointer_up(rx, ry);
    rt.frame(0.0);

    // 3. Quick Look open on Right pane rejects drops over Right pane.
    let ql_entry = rt
        .state
        .left
        .entries
        .iter()
        .find(|e| e.name == "one.txt")
        .expect("one.txt entry")
        .clone();
    rt.state.preview = Some(PreviewState::loading_for_entry(
        PaneSide::Right,
        &ql_entry,
        1,
    ));
    rt.frame(0.0);
    let (px, py) = rt.find("pane-right").expect("preview pane");
    rt.pointer_down(sx, sy);
    rt.pointer_move(px, py);
    rt.frame(0.0);
    assert!(rt.is_app_dragging());
    assert!(
        rt.state
            .active_drag
            .as_ref()
            .and_then(|d| d.hovered_target.as_ref())
            .is_none(),
        "Quick Look preview pane must reject drops"
    );
    rt.pointer_up(px, py);
    rt.frame(0.0);
    assert!(fx.ws.left.join("one.txt").is_file());
    assert!(!fx.ws.right.join("one.txt").exists());
}

#[test]
fn headless_external_drop_in_copies_to_panes_folders_and_parent_row() {
    let fx = DndFixture::new("ui-ext-drop-copy");
    let mut rt = runtime(fx.make_state(None, None));
    let batch = vec![fx.external.join("ext_a.txt"), fx.external.join("ext_b.txt")];

    // 1. Hovering external files over Right pane `.app` bundle falls through to Pane(Right).
    let (app_x, app_y) = rt
        .find(&row_key(&rt, PaneSide::Right, "Tool.app"))
        .expect("Tool.app row");
    rt.drag_files(batch.clone(), Some((app_x, app_y)));
    rt.frame(0.0);
    assert_eq!(
        rt.state.hovered_drop_target().map(|h| &h.target),
        Some(&DropTarget::Pane(PaneSide::Right))
    );
    assert!(format_status_summary(&rt.state).starts_with("Copy 2 items →"));
    assert_eq!(status_shortcut_hints(&rt.state), DRAG_STATUS_HINTS);

    // Moving onto Right pane regular folder `inbox/` switches highlight exclusively to DirectoryRow.
    let (rsub_x, rsub_y) = rt
        .find(&row_key(&rt, PaneSide::Right, "inbox"))
        .expect("inbox row");
    rt.drag_files_to(Some((rsub_x, rsub_y)));
    rt.frame(0.0);
    assert!(matches!(
        rt.state.hovered_drop_target().map(|h| &h.target),
        Some(DropTarget::DirectoryRow {
            side: PaneSide::Right,
            ..
        })
    ));

    // Dropping onto `inbox/` activates Right pane, copies both files, keeps originals, clears hover.
    rt.drop_files(batch, Some((rsub_x, rsub_y)));
    rt.frame(0.0);
    assert_eq!(rt.state.active, PaneSide::Right);
    assert!(rt.state.external_drop.is_none());
    assert!(fx.right_sub.join("ext_a.txt").is_file());
    assert!(fx.right_sub.join("ext_b.txt").is_file());
    assert!(fx.external.join("ext_a.txt").is_file());
    assert!(fx.external.join("ext_b.txt").is_file());
    assert_eq!(rt.state.status_notice.as_deref(), Some("Copied 2 items"));

    // 2. Dropping staged promise/image file onto Left pane `..` row activates Left and copies to root.
    let (lp_x, lp_y) = rt.find("l-0").expect("l-0 parent row");
    let staged = vec![fx.external.join("shot.png")];
    rt.drag_files(staged.clone(), Some((lp_x, lp_y)));
    rt.frame(0.0);
    assert!(matches!(
        rt.state.hovered_drop_target().map(|h| &h.target),
        Some(DropTarget::ParentRow {
            side: PaneSide::Left,
            ..
        })
    ));
    assert!(format_status_summary(&rt.state).starts_with("Copy 1 item →"));
    rt.drop_files(staged, Some((lp_x, lp_y)));
    rt.frame(0.0);
    assert_eq!(rt.state.active, PaneSide::Left);
    assert!(rt.state.external_drop.is_none());
    assert!(fx.ws.root().join("shot.png").is_file());
    assert!(fx.external.join("shot.png").is_file());
}

#[test]
fn headless_external_drop_in_enforces_self_ancestor_conflict_and_quick_look_guards() {
    let fx = DndFixture::new("ui-ext-drop-guards");
    let mut rt = runtime(fx.make_state(None, None));

    // 1. Self/ancestor directory drop is rejected and drag_files_leave clears hover cleanly.
    let (lsub_x, lsub_y) = rt
        .find(&row_key(&rt, PaneSide::Left, "folder"))
        .expect("left folder row");
    let ancestor_dir = vec![fx.ws.left.clone()];
    rt.drag_files(ancestor_dir.clone(), Some((lsub_x, lsub_y)));
    rt.frame(0.0);
    assert!(
        rt.state.hovered_drop_target().is_none(),
        "dropping directory onto itself or descendant must be refused"
    );
    rt.drop_files(ancestor_dir, Some((lsub_x, lsub_y)));
    rt.frame(0.0);
    assert!(!fx.left_sub.join("left").exists());

    // Drag leaving the window clears hover highlight immediately.
    let (rx, ry) = rt
        .find(&row_key(&rt, PaneSide::Right, "target.txt"))
        .expect("target.txt");
    rt.drag_files(vec![fx.external.join("ext_a.txt")], Some((rx, ry)));
    rt.frame(0.0);
    assert_eq!(
        rt.state.hovered_drop_target().map(|h| &h.target),
        Some(&DropTarget::Pane(PaneSide::Right))
    );
    rt.drag_files_leave();
    rt.frame(0.0);
    assert!(rt.state.external_drop.is_none());

    // 2. Same-parent external drop opens safe conflict banner (no Overwrite) and blocks new drops.
    rt.drop_files(vec![fx.ws.right.join("target.txt")], Some((rx, ry)));
    rt.frame(0.0);
    let conflict = rt
        .state
        .pending_conflict
        .as_ref()
        .expect("same-parent conflict");
    assert!(!conflict.info.allow_overwrite);

    rt.drag_files(vec![fx.external.join("ext_a.txt")], Some((rx, ry)));
    rt.frame(0.0);
    assert!(rt.state.hovered_drop_target().is_none());
    rt.drag_files_leave();
    rt.frame(0.0);

    rt.update(|s, tx| s.resolve_conflict(ConflictResolution::KeepBoth, tx));
    rt.frame(0.0);
    assert!(fx.ws.right.join("target 2.txt").is_file());

    // 3. Quick Look open on Right pane rejects external drops on Right pane.
    let ql_entry = rt.state.left.entries[1].clone();
    rt.state.preview = Some(PreviewState::loading_for_entry(
        PaneSide::Right,
        &ql_entry,
        1,
    ));
    rt.frame(0.0);
    let (px, py) = rt.find("pane-right").expect("preview pane");
    rt.drag_files(vec![fx.external.join("ext_a.txt")], Some((px, py)));
    rt.frame(0.0);
    assert!(rt.state.hovered_drop_target().is_none());
    rt.drop_files(vec![fx.external.join("ext_a.txt")], Some((px, py)));
    rt.frame(0.0);
    assert!(!fx.ws.right.join("ext_a.txt").exists());
}

#[test]
fn headless_external_drop_in_feedback_live_modifiers_same_folder_and_move_copy() {
    use rune::{DragOperation, DragOperations};

    let fx = DndFixture::new("ui-ext-drop-finder");
    // Left pane on volume 1, Right pane on volume 2.
    let mut rt = runtime(fx.make_state(Some(1), Some(2)));
    let copy_move = DragOperations::COPY | DragOperations::MOVE;
    let alt = Mods {
        alt: true,
        ..Mods::NONE
    };
    let cmd = Mods {
        cmd: true,
        ..Mods::NONE
    };

    let (lx, ly) = rt
        .find(&row_key(&rt, PaneSide::Left, "one.txt"))
        .expect("left one.txt");
    let (rx, ry) = rt
        .find(&row_key(&rt, PaneSide::Right, "target.txt"))
        .expect("right target.txt");
    let ext_a = vec![fx.external.join("ext_a.txt")];

    // 1. Before source_dev_id probe completes, hover fails safe to Copy.
    rt.drag_files_with(ext_a.clone(), Some((lx, ly)), Mods::NONE, copy_move);
    rt.frame(0.0);
    assert_eq!(rt.drop_feedback(), Some(&DropFeedback::copy()));
    assert!(format_status_summary(&rt.state).starts_with("Copy 1 item →"));
    assert_eq!(status_shortcut_hints(&rt.state), DRAG_STATUS_HINTS);

    // Once source_dev_id=1 arrives (matching Left pane dev_id=1), a frame commits and the
    // next drag update promotes native feedback to Move.
    let drag_id = rt.state.external_drop.as_ref().and_then(|d| d.drag_id);
    rt.update(|s, _| {
        assert!(s.apply_external_source_dev_id(drag_id, Some(1)));
    });
    rt.frame(0.0);
    rt.drag_files_to_with(Some((lx, ly)), Mods::NONE, copy_move);
    rt.frame(0.0);
    assert_eq!(rt.drop_feedback(), Some(&DropFeedback::move_files()));
    assert!(format_status_summary(&rt.state).starts_with("Move 1 item →"));

    // Holding ⌥ Option mid-hover switches live to Copy (+ badge & status bar).
    rt.drag_files_to_with(Some((lx, ly)), alt, DragOperations::COPY);
    rt.frame(0.0);
    assert_eq!(rt.drop_feedback(), Some(&DropFeedback::copy()));
    assert!(format_status_summary(&rt.state).starts_with("Copy 1 item →"));

    // Moving to cross-volume Right pane (dev_id=2) defaults to Copy without modifiers.
    rt.drag_files_to_with(Some((rx, ry)), Mods::NONE, copy_move);
    rt.frame(0.0);
    assert_eq!(rt.drop_feedback(), Some(&DropFeedback::copy()));
    assert!(format_status_summary(&rt.state).starts_with("Copy 1 item →"));

    // Holding ⌘ Command over cross-volume Right pane switches live to Move.
    rt.drag_files_to_with(Some((rx, ry)), cmd, copy_move);
    rt.frame(0.0);
    assert_eq!(rt.drop_feedback(), Some(&DropFeedback::move_files()));
    assert!(format_status_summary(&rt.state).starts_with("Move 1 item →"));

    // Dropping with ⌘ Move moves ext_a.txt into Right pane and removes original.
    rt.drop_files_with(
        ext_a,
        Some((rx, ry)),
        cmd,
        copy_move,
        Some(DragOperation::Move),
    );
    rt.frame(0.0);
    assert_eq!(rt.state.active, PaneSide::Right);
    assert!(fx.ws.right.join("ext_a.txt").is_file());
    assert!(!fx.external.join("ext_a.txt").exists());
    assert_eq!(
        rt.state.status_notice.as_deref(),
        Some("Moved \"ext_a.txt\"")
    );

    // 2. Same-folder external Move is refused; holding ⌥ Option enables highlight & Copy conflict.
    let same_folder_file = vec![fx.ws.left.join("one.txt")];
    rt.drag_files_with(
        same_folder_file.clone(),
        Some((lx, ly)),
        Mods::NONE,
        copy_move,
    );
    rt.frame(0.0);
    let drag_id = rt.state.external_drop.as_ref().and_then(|d| d.drag_id);
    rt.update(|s, _| {
        assert!(s.apply_external_source_dev_id(drag_id, Some(1)));
    });
    rt.frame(0.0);
    rt.drag_files_to_with(Some((lx, ly)), Mods::NONE, copy_move);
    rt.frame(0.0);
    assert_eq!(rt.drop_feedback(), Some(&DropFeedback::none()));
    assert!(
        rt.state.hovered_drop_target().is_none(),
        "same-folder external Move must not highlight target"
    );

    // Pressing ⌥ Option over same-folder pane activates highlight and Copy feedback.
    rt.drag_files_to_with(Some((lx, ly)), alt, DragOperations::COPY);
    rt.frame(0.0);
    assert_eq!(rt.drop_feedback(), Some(&DropFeedback::copy()));
    assert_eq!(
        rt.state.hovered_drop_target().map(|h| &h.target),
        Some(&DropTarget::Pane(PaneSide::Left))
    );
    rt.drop_files_with(
        same_folder_file,
        Some((lx, ly)),
        alt,
        DragOperations::COPY,
        Some(DragOperation::Copy),
    );
    rt.frame(0.0);
    assert!(
        rt.state
            .pending_conflict
            .as_ref()
            .is_some_and(|c| !c.info.allow_overwrite),
        "same-folder ⌥ Copy must open non-overwrite conflict banner"
    );
    rt.update(|s, _| s.cancel_conflict());
    rt.frame(0.0);

    // 3. Ephemeral promise/image hover stand-in stays Copy-only even with ⌘ and shows Cancel-only hints.
    rt.drag_files_with(
        vec![PathBuf::from("File.png")],
        Some((lx, ly)),
        cmd,
        copy_move,
    );
    rt.frame(0.0);
    assert_eq!(rt.drop_feedback(), Some(&DropFeedback::copy()));
    assert_eq!(status_shortcut_hints(&rt.state), EXTERNAL_DROP_STATUS_HINTS);
    rt.drag_files_leave();
    rt.frame(0.0);
    assert!(rt.state.external_drop.is_none());
}

#[test]
fn terminal_picker_popover_renders_loading_items_missing_badge_backdrop_and_choose_other() {
    use crate::terminal::{KnownTerminal, TerminalOption};

    let mut rt = runtime(sample_state());

    // Hidden by default at startup.
    assert!(rt.find("terminal-picker-popover").is_none());

    // Loading state renders cleanly while async scan is in flight.
    rt.update(|s, _| {
        s.terminal_picker = Some(TerminalPickerState {
            loading: true,
            items: Vec::new(),
            selected: 0,
            scan_generation: 1,
        });
    });
    rt.frame(0.0);
    assert!(rt.find("terminal-picker-popover").is_some());
    assert!(rt.find("terminal-picker-loading").is_some());
    assert!(rt.find("terminal-picker-choose-other").is_some());

    // Seed detected terminals + missing configured terminal.
    rt.update(|s, _| {
        s.terminal_app = TerminalPreference::Known(KnownTerminal::Warp);
        s.open_terminal_picker_with_items(vec![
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
                preference: TerminalPreference::Known(KnownTerminal::Warp),
                display_name: "Warp".to_owned(),
                app_path: None,
                available: false,
                is_default: false,
            },
        ]);
    });
    rt.frame(0.0);
    assert!(rt.find("terminal-picker-item-0").is_some());
    assert!(rt.find("terminal-picker-item-1").is_some());
    assert!(rt.find("terminal-picker-item-2").is_some());

    // Clicking Ghostty selects it, closes popover, and updates status notice.
    rt.click("terminal-picker-item-1");
    rt.frame(0.0);
    assert_eq!(
        rt.state.terminal_app,
        TerminalPreference::Known(KnownTerminal::Ghostty)
    );
    assert!(rt.state.terminal_picker.is_none());
    assert!(rt.find("terminal-picker-popover").is_none());

    // Reopen and click backdrop outside card to dismiss without changing selection.
    rt.update(|s, tx| {
        let _ = s.open_terminal_picker(tx);
    });
    rt.frame(0.0);
    assert!(rt.find("terminal-picker-backdrop").is_some());
    let card = rect_of(&rt, "terminal-picker-popover");
    let outside_x = (card[0] - 40.0).max(12.0);
    let outside_y = card[1] + card[3] * 0.5;
    rt.pointer_down(outside_x, outside_y);
    rt.pointer_up(outside_x, outside_y);
    rt.frame(0.0);
    assert!(rt.state.terminal_picker.is_none());
    assert_eq!(
        rt.state.terminal_app,
        TerminalPreference::Known(KnownTerminal::Ghostty)
    );

    // Reopen and click `Choose Other…` triggers Rune's native open file dialog.
    rt.update(|s, tx| {
        let _ = s.open_terminal_picker(tx);
    });
    rt.frame(0.0);
    rt.click("terminal-picker-choose-other");
    rt.frame(0.0);
    assert!(rt.file_dialog().is_some());
    rt.resolve_file_dialog(None).expect("cancel file dialog");
    rt.frame(0.0);
    assert_eq!(
        rt.state.terminal_app,
        TerminalPreference::Known(KnownTerminal::Ghostty)
    );
}

#[test]
fn release_hidden_recommit_after_file_ops_does_not_panic() {
    let dir_a = TestDir::new("release-hidden-a");
    let dir_b = TestDir::new("release-hidden-b");
    for i in 0..40 {
        std::fs::write(
            dir_a.path().join(format!("item-{i:03}.txt")),
            format!("content {i}"),
        )
        .unwrap();
    }
    std::fs::write(dir_b.path().join("existing.txt"), "hello").unwrap();

    let entries_a =
        crate::fs::read_directory_entries(dir_a.path(), std::time::SystemTime::now()).unwrap();
    let entries_b =
        crate::fs::read_directory_entries(dir_b.path(), std::time::SystemTime::now()).unwrap();

    let state = AppState::with_panes(
        crate::pane::PaneState::with_entries(dir_a.path().to_path_buf(), entries_a.clone(), 1),
        crate::pane::PaneState::with_entries(dir_b.path().to_path_buf(), entries_b.clone(), 0),
        PaneSide::Left,
        Some(dir_a.path().to_path_buf()),
    );
    let mut rt = runtime(state);

    // Mutate tree nodes via file copy + conflict banner dismissal so live `TreeState` slots have
    // sparse holes before window close.
    rt.key(KeyEvent {
        key: Key::Function(5),
        mods: Mods::default(),
    });
    rt.frame(0.016);
    rt.key(KeyEvent {
        key: Key::Function(5),
        mods: Mods::default(),
    });
    rt.frame(0.016);
    assert!(rt.state.pending_conflict.is_some());
    rt.key(KeyEvent {
        key: Key::Escape,
        mods: Mods::default(),
    });
    rt.frame(0.016);
    assert!(rt.state.pending_conflict.is_none());

    // Simulate Cmd+W close with `App::release_gpu_when_closed`: `handle_window_close`, `rest`,
    // `release_hidden` (drops LayoutEngine), followed by a hidden-wake commit and later reopen.
    rt.update(|s, _| {
        s.handle_window_close();
    });
    rt.rest();
    rt.core_mut().release_hidden();
    rt.frame(0.0);

    rt.update(|s, tx| {
        s.handle_window_reopen(false, tx);
        s.left.cwd = crate::location::Location::Local(dir_b.path().to_path_buf());
        let g = s.left.load_gen;
        s.apply_load_result(PaneSide::Left, g, Ok(entries_b.clone()));
    });
    rt.frame(0.016);
    assert_eq!(rt.state.left.cwd, dir_b.path());
}

#[test]
fn status_bar_progress_indicator_handles_delay_determinate_indeterminate_cancel_and_settle() {
    let mut rt = runtime(sample_state());

    let control = crate::ops::TransferControl::new();
    let batch = crate::app::BatchProgress::single(TransferKind::Copy);
    rt.state.status_notice = Some("Copying \"archive.iso\"…".to_owned());
    rt.state.active_op = Some(crate::app::ActiveOp::for_transfer(
        1,
        std::collections::VecDeque::new(),
        batch,
        crate::ops::TransferItem {
            src: Location::local("/Users/demo/Projects/zeropane/archive.iso"),
            dst_dir: Location::local("/Users/demo/Applications"),
        },
        control.clone(),
        crate::app::LiveOpProgress {
            kind: crate::app::OpProgressKind::Copy,
            entry_name: "archive.iso".to_owned(),
            current_item: 1,
            total_items: 1,
            bytes_done: 0,
            bytes_total: Some(2_000_000_000),
            files_done: 0,
        },
    ));
    rt.frame(0.0);

    // 1. Before 200ms reveal delay: progress track & Cancel button remain hidden, normal hints stay.
    assert!(rt.find("op-progress-track").is_none());
    assert!(rt.find("op-cancel-btn").is_none());
    assert!(rt.find("status-shortcuts").is_some());
    assert_eq!(format_status_summary(&rt.state), "Copying \"archive.iso\"…");

    // 2. Determinate progress after reveal delay renders proportional fill & Cancel button inline.
    rt.update(|s, _| {
        let changed = s.apply_op_progress(
            1,
            &crate::ops::TransferProgress {
                bytes_done: 900_000_000,
                bytes_total: Some(2_000_000_000),
                files_done: 0,
                current_entry_name: Some("archive.iso".to_owned()),
            },
        );
        assert!(changed);
    });
    rt.frame(0.0);

    assert!(rt.find("op-progress-track").is_some());
    assert!(rt.find("op-progress-fill").is_some());
    assert!(rt.find("op-cancel-btn").is_some());
    assert!(rt.find("status-shortcuts").is_none());
    assert_eq!(
        format_status_summary(&rt.state),
        "Copying \"archive.iso\" — 45% (900.0 MB / 2.0 GB)"
    );

    let bar_rect = rect_of(&rt, "status-bar");
    let track_rect = rect_of(&rt, "op-progress-track");
    let fill_rect = rect_of(&rt, "op-progress-fill");
    let btn_rect = rect_of(&rt, "op-cancel-btn");
    assert!((bar_rect[3] - theme::STATUSBAR_HEIGHT).abs() < 0.5);
    assert!((track_rect[2] - OP_PROGRESS_TRACK_WIDTH).abs() < 0.5);
    assert!((fill_rect[2] - (OP_PROGRESS_TRACK_WIDTH * 0.45)).abs() < 1.0);
    assert!(btn_rect[1] >= bar_rect[1] && btn_rect[1] + btn_rect[3] <= bar_rect[1] + bar_rect[3]);

    // 3. Indeterminate progress renders static accent segment and bytes + file count.
    rt.update(|s, _| {
        let changed = s.apply_op_progress(
            1,
            &crate::ops::TransferProgress {
                bytes_done: 128_000_000,
                bytes_total: None,
                files_done: 42,
                current_entry_name: Some("MyApp.app".to_owned()),
            },
        );
        assert!(changed);
    });
    rt.frame(0.0);

    let indet_fill = rect_of(&rt, "op-progress-fill");
    assert!((indet_fill[2] - OP_PROGRESS_INDETERMINATE_WIDTH).abs() < 0.5);
    assert_eq!(
        format_status_summary(&rt.state),
        "Copying \"archive.iso\" — 128.0 MB (42 files)"
    );

    // 4. Clicking Cancel transitions to cancelling state idempotently.
    rt.click("op-cancel-btn");
    rt.frame(0.0);
    assert!(control.is_cancelled());
    assert!(rt.state.active_op.as_ref().is_some_and(|op| op.cancelling));
    assert_eq!(format_status_summary(&rt.state), "Cancelling…");

    // Second click while disabled/cancelling is a safe no-op.
    rt.click("op-cancel-btn");
    rt.frame(0.0);
    assert_eq!(format_status_summary(&rt.state), "Cancelling…");

    // 5. Escape also cancels a fresh visible transfer.
    let esc_control = crate::ops::TransferControl::new();
    let mut esc_batch = crate::app::BatchProgress::single(TransferKind::Move);
    esc_batch.progress_visible = true;
    rt.state.active_op = Some(crate::app::ActiveOp::for_transfer(
        2,
        std::collections::VecDeque::new(),
        esc_batch,
        crate::ops::TransferItem {
            src: Location::local("/Users/demo/Projects/zeropane/movie.mov"),
            dst_dir: Location::local("/Users/demo/Applications"),
        },
        esc_control.clone(),
        crate::app::LiveOpProgress {
            kind: crate::app::OpProgressKind::Move,
            entry_name: "movie.mov".to_owned(),
            current_item: 1,
            total_items: 1,
            bytes_done: 100_000_000,
            bytes_total: Some(500_000_000),
            files_done: 0,
        },
    ));
    rt.frame(0.0);
    press_key(&mut rt, Key::Escape, Mods::default());
    assert!(esc_control.is_cancelled());
    assert_eq!(format_status_summary(&rt.state), "Cancelling…");

    // 6. Settling with OpOutcome::Cancelled restores normal shortcuts and produces zero idle redraws.
    rt.update(|s, tx| s.finish_op_outcome(crate::ops::OpOutcome::Cancelled, tx));
    rt.frame(0.0);
    assert!(rt.state.active_op.is_none());
    assert!(rt.find("op-progress-track").is_none());
    assert!(rt.find("op-cancel-btn").is_none());
    assert!(rt.find("status-shortcuts").is_some());
    assert_eq!(format_status_summary(&rt.state), "Operation cancelled");

    let mut polled_changed = true;
    rt.update(|s, tx| {
        polled_changed = s.poll(1.0, tx);
    });
    assert!(
        !polled_changed,
        "settled window after operation completion must produce zero idle poll redraws"
    );
}

#[test]
fn status_bar_archive_progress_renders_indeterminate_cancels_and_settles_with_zero_idle_redraws() {
    let mut rt = runtime(sample_state());

    // 1. Multi-item Compress starts hidden before the 200ms reveal delay.
    let compress_ctrl = crate::ops::TransferControl::new();
    rt.state.status_notice = Some("Compressing 3 items…".to_owned());
    rt.state.active_op = Some(crate::app::ActiveOp::for_archive(
        10,
        compress_ctrl.clone(),
        crate::app::LiveOpProgress {
            kind: crate::app::OpProgressKind::Compress,
            entry_name: "src".to_owned(),
            current_item: 1,
            total_items: 3,
            bytes_done: 0,
            bytes_total: None,
            files_done: 0,
        },
        false,
    ));
    rt.frame(0.0);
    assert!(rt.find("op-progress-track").is_none());
    assert!(rt.find("op-cancel-btn").is_none());
    assert_eq!(format_status_summary(&rt.state), "Compressing 3 items…");

    // 2. After the 200ms reveal delay, static indeterminate track and Cancel (Esc) render inline.
    rt.state.active_op.as_mut().expect("active op").started_at = std::time::Instant::now()
        - crate::app::PROGRESS_SHOW_DELAY
        - std::time::Duration::from_millis(10);
    let mut revealed = false;
    rt.update(|s, tx| {
        revealed = s.poll(0.0, tx);
    });
    assert!(revealed);
    rt.frame(0.0);

    assert!(rt.find("op-progress-track").is_some());
    assert!(rt.find("op-cancel-btn").is_some());
    assert!(rt.find("status-shortcuts").is_none());
    let fill_rect = rect_of(&rt, "op-progress-fill");
    assert!((fill_rect[2] - OP_PROGRESS_INDETERMINATE_WIDTH).abs() < 0.5);
    assert_eq!(format_status_summary(&rt.state), "Compressing 3 items…");

    // Live indeterminate byte/file updates render clearly without changing track width.
    rt.update(|s, _| {
        assert!(s.apply_op_progress(
            10,
            &crate::ops::TransferProgress {
                bytes_done: 148_000_000,
                bytes_total: None,
                files_done: 4_312,
                current_entry_name: None,
            },
        ));
    });
    rt.frame(0.0);
    assert_eq!(
        format_status_summary(&rt.state),
        "Compressing 3 items — 148.0 MB (4312 files)"
    );

    // Live determinate updates scale the fill bar proportionally for Compress.
    rt.update(|s, _| {
        assert!(s.apply_op_progress(
            10,
            &crate::ops::TransferProgress {
                bytes_done: 150_000_000,
                bytes_total: Some(300_000_000),
                files_done: 4_500,
                current_entry_name: None,
            },
        ));
    });
    rt.frame(0.0);
    let det_fill = rect_of(&rt, "op-progress-fill");
    assert!((det_fill[2] - (OP_PROGRESS_TRACK_WIDTH * 0.5)).abs() < 1.0);
    assert_eq!(
        format_status_summary(&rt.state),
        "Compressing 3 items — 50% (150.0 MB / 300.0 MB)"
    );

    // Clicking Cancel transitions to Cancelling… and sets TransferControl.
    rt.click("op-cancel-btn");
    rt.frame(0.0);
    assert!(compress_ctrl.is_cancelled());
    assert_eq!(format_status_summary(&rt.state), "Cancelling…");

    // 3. Visible Extract operation renders determinate progress and cancels via Escape.
    let extract_ctrl = crate::ops::TransferControl::new();
    let extract_ctrl_for_op = extract_ctrl.clone();
    rt.update(|s, _| {
        s.active_op = Some(crate::app::ActiveOp::for_archive(
            11,
            extract_ctrl_for_op,
            crate::app::LiveOpProgress {
                kind: crate::app::OpProgressKind::Extract,
                entry_name: "release.zip".to_owned(),
                current_item: 1,
                total_items: 1,
                bytes_done: 180_000_000,
                bytes_total: Some(250_000_000),
                files_done: 120,
            },
            true,
        ));
    });
    rt.frame(0.0);
    let ext_fill = rect_of(&rt, "op-progress-fill");
    assert!((ext_fill[2] - (OP_PROGRESS_TRACK_WIDTH * 0.72)).abs() < 1.0);
    assert_eq!(
        format_status_summary(&rt.state),
        "Extracting \"release.zip\" — 72% (180.0 MB / 250.0 MB)"
    );
    press_key(&mut rt, Key::Escape, Mods::default());
    assert!(extract_ctrl.is_cancelled());
    assert_eq!(format_status_summary(&rt.state), "Cancelling…");

    // 4. Settling restores shortcut hints and produces zero idle redraws.
    rt.update(|s, tx| s.finish_op_outcome(crate::ops::OpOutcome::Cancelled, tx));
    rt.frame(0.0);
    assert!(rt.state.active_op.is_none());
    assert!(rt.find("op-progress-track").is_none());
    assert!(rt.find("status-shortcuts").is_some());

    let mut polled_changed = true;
    rt.update(|s, tx| {
        polled_changed = s.poll(1.0, tx);
    });
    assert!(
        !polled_changed,
        "settled window after archive cancel must produce zero idle poll redraws"
    );
}

#[test]
fn status_bar_and_quick_look_render_dir_size_totals_delayed_cancel_and_metadata_cards() {
    use crate::dir_size::{DirSizeProgress, DirSizeResult, PaneDirSizeResult};
    use crate::preview::{DirSizeDisplay, MetadataPreview, PreviewContent, PreviewState};

    let mut rt = runtime(sample_state());

    // 1. Completed active-pane total + child sizes render in status bar and keep opposite pane independent.
    let src_path = rt.state.left.entries[1]
        .as_local_path()
        .expect("local src")
        .to_path_buf();
    rt.update(|s, _| {
        s.left.apply_pane_dir_size(PaneDirSizeResult {
            total: DirSizeResult {
                bytes: 4_800_000_000,
                file_count: 900,
                skipped_dirs: 0,
            },
            child_sizes: vec![(
                src_path.clone(),
                DirSizeResult {
                    bytes: 684_200,
                    file_count: 48,
                    skipped_dirs: 0,
                },
            )],
        });
        s.left.select_index(1);
    });
    rt.frame(0.0);
    assert_eq!(
        format_status_summary(&rt.state),
        "3 items (Total: 4.8 GB) • 1 selected (684.2 KB)"
    );

    // Partial total prefixes with `~`.
    rt.update(|s, _| {
        s.left.dir_total_size = Some(DirSizeResult {
            bytes: 4_800_000_000,
            file_count: 900,
            skipped_dirs: 2,
        });
    });
    rt.frame(0.0);
    assert_eq!(
        format_status_summary(&rt.state),
        "3 items (Total: ~4.8 GB) • 1 selected (684.2 KB)"
    );

    // Multi-selection combining a calculated folder and a regular file includes both in combined size.
    rt.update(|s, _| {
        assert!(s.left.extend_selection_down());
    });
    rt.frame(0.0);
    assert!(
        format_status_summary(&rt.state).contains("2 selected (684.5 KB)"),
        "got {}",
        format_status_summary(&rt.state)
    );

    // 2. Delayed reveal (200ms) shows live progress and clickable Cancel (Esc), yielding to active_op.
    rt.update(|s, tx| {
        assert!(s.calculate_active_pane_size(tx));
    });
    rt.frame(0.0);
    assert!(
        rt.find("dir-size-cancel-btn").is_none(),
        "cancel control must stay hidden before reveal delay"
    );
    assert!(rt.find("status-shortcuts").is_some());

    let (job_id, load_gen, ctrl) = {
        let job = rt.state.active_pane_size_job().expect("active size job");
        (job.job_id, job.pane_load_gen, job.control.clone())
    };
    rt.state
        .set_pane_size_job_revealed_for_test(PaneSide::Left, true);
    rt.update(|s, _| {
        assert!(s.update_pane_size_progress(
            PaneSide::Left,
            load_gen,
            job_id,
            DirSizeProgress {
                bytes_so_far: 1_400_000_000,
                files_so_far: 12_340,
            },
        ));
    });
    rt.frame(0.0);
    assert!(rt.find("dir-size-cancel-btn").is_some());
    assert!(rt.find("status-shortcuts").is_none());
    assert_eq!(
        format_status_summary(&rt.state),
        "Calculating folder size… (1.4 GB, 12,340 files)"
    );

    // Active mutating transfer progress retains status-bar priority over dir-size progress.
    let op_ctrl = crate::ops::TransferControl::new();
    rt.update(|s, _| {
        s.active_op = Some(crate::app::ActiveOp::for_archive(
            77,
            op_ctrl,
            crate::app::LiveOpProgress {
                kind: crate::app::OpProgressKind::Compress,
                entry_name: "movie.mov".to_owned(),
                current_item: 1,
                total_items: 1,
                bytes_done: 500_000,
                bytes_total: Some(1_000_000),
                files_done: 0,
            },
            true,
        ));
    });
    rt.frame(0.0);
    assert!(rt.find("op-progress-track").is_some());
    assert!(rt.find("dir-size-cancel-btn").is_none());

    // Clearing active_op restores dir-size cancel button; clicking it cancels cleanly with zero idle redraws.
    rt.update(|s, _| {
        s.active_op = None;
    });
    rt.frame(0.0);
    assert!(rt.find("dir-size-cancel-btn").is_some());
    rt.click("dir-size-cancel-btn");
    rt.frame(0.0);
    assert!(ctrl.is_cancelled());
    assert!(rt.state.active_pane_size_job().is_none());
    assert!(rt.find("dir-size-cancel-btn").is_none());
    assert!(rt.find("status-shortcuts").is_some());

    let mut polled_changed = true;
    rt.update(|s, tx| {
        polled_changed = s.poll(1.0, tx);
    });
    assert!(
        !polled_changed,
        "settled window must produce zero idle poll redraws"
    );

    // 3. Quick Look metadata card renders Size row for Calculating/Ready/Partial and omits it for `..`.
    let dir_entry = rt.state.left.entries[1].clone();
    let partial_meta = MetadataPreview {
        kind_label: "Folder".to_owned(),
        size_label: "--".to_owned(),
        packed_label: None,
        dir_size: DirSizeDisplay::Ready(DirSizeResult {
            bytes: 1_200_000_000,
            file_count: 4_321,
            skipped_dirs: 2,
        }),
        modified_label: "2m ago".to_owned(),
        permissions_label: "rwxr-xr-x (0755)".to_owned(),
        item_count_label: Some("12 items".to_owned()),
        display_path: "~/Projects/zeropane/src".to_owned(),
        note: None,
        thumbnail_eligible: false,
        thumbnail: None,
    };
    rt.update(|s, _| {
        s.preview = Some(PreviewState::ready(
            PaneSide::Right,
            &dir_entry,
            "Folder",
            PreviewContent::Metadata(partial_meta),
        ));
    });
    rt.frame(0.0);
    assert!(rt.find("quick-look-metadata-size").is_some());
    assert!(rt.find("quick-look-metadata-note").is_some());

    // Parent (`..`) metadata card omits `quick-look-metadata-size`.
    let parent_entry = rt.state.left.entries[0].clone();
    let parent_meta = MetadataPreview {
        kind_label: "Parent folder".to_owned(),
        size_label: "--".to_owned(),
        packed_label: None,
        dir_size: DirSizeDisplay::None,
        modified_label: "2m ago".to_owned(),
        permissions_label: "rwxr-xr-x (0755)".to_owned(),
        item_count_label: Some("8 items".to_owned()),
        display_path: "~/Projects".to_owned(),
        note: None,
        thumbnail_eligible: false,
        thumbnail: None,
    };
    rt.update(|s, _| {
        s.preview = Some(PreviewState::ready(
            PaneSide::Right,
            &parent_entry,
            "Parent folder",
            PreviewContent::Metadata(parent_meta),
        ));
    });
    rt.frame(0.0);
    assert!(rt.find("quick-look-metadata-size").is_none());
}

#[test]
fn quick_look_thumbnail_hybrid_layout_and_teardown() {
    use crate::preview::{ImageStatus, ThumbnailPreview};

    let mut rt = runtime(sample_state());
    let entry = DirEntry::from_parts(
        "Q4-Roadmap.docx".to_owned(),
        PathBuf::from("/Users/demo/Documents/Q4-Roadmap.docx"),
        EntryKind::File,
        Some(428_400),
        "12m ago".to_owned(),
    );

    // 1. Metadata-only state renders centered metadata card without thumbnail stage.
    let mut meta_only = sample_metadata(
        "Word document",
        Some(
            "Preview for this file type is not yet supported — press Return to open with the default macOS app.",
        ),
    );
    meta_only.thumbnail_eligible = true;
    rt.update(|s, _| {
        s.preview = Some(PreviewState::ready(
            PaneSide::Right,
            &entry,
            "Word document",
            PreviewContent::Metadata(meta_only.clone()),
        ));
    });
    rt.frame(0.0);
    assert!(rt.find("quick-look-metadata-body").is_some());
    assert!(rt.find("quick-look-metadata-card").is_some());
    assert!(rt.find("quick-look-thumbnail-body").is_none());
    assert!(rt.find("quick-look-thumbnail-canvas").is_none());

    // 2. Pending thumbnail upload keeps metadata card cleanly (no flash/placeholder).
    let pending_img = sample_image(320, 420);
    let mut meta_pending = meta_only.clone();
    meta_pending.thumbnail = Some(ThumbnailPreview {
        image: pending_img.clone(),
        status: ImageStatus::Pending,
    });
    rt.update(|s, _| {
        s.preview = Some(PreviewState::ready(
            PaneSide::Right,
            &entry,
            "Word document",
            PreviewContent::Metadata(meta_pending),
        ));
    });
    rt.frame(0.0);
    assert!(rt.find("quick-look-metadata-card").is_some());
    assert!(rt.find("quick-look-thumbnail-body").is_none());

    // 3. Ready thumbnail upgrades smoothly to hybrid thumbnail stage + compact metadata strip.
    let mut meta_ready = meta_only;
    meta_ready.thumbnail = Some(ThumbnailPreview {
        image: pending_img,
        status: ImageStatus::Ready([320, 420]),
    });
    rt.update(|s, _| {
        s.preview = Some(PreviewState::ready(
            PaneSide::Right,
            &entry,
            "Word document",
            PreviewContent::Metadata(meta_ready),
        ));
    });
    rt.frame(0.0);
    assert!(rt.find("quick-look-metadata-card").is_none());
    assert!(rt.find("quick-look-thumbnail-body").is_some());
    assert!(rt.find("quick-look-thumbnail-stage").is_some());
    assert!(rt.find("quick-look-thumbnail-canvas").is_some());
    assert!(rt.find("quick-look-thumbnail-meta").is_some());
    assert!(rt.find("quick-look-metadata-size").is_some());
    assert!(rt.find("quick-look-thumbnail-hint").is_some());

    let [_, stage_y, stage_w, stage_h] = rect_of(&rt, "quick-look-thumbnail-stage");
    let [_, meta_y, meta_w, meta_h] = rect_of(&rt, "quick-look-thumbnail-meta");
    assert!(stage_w > 100.0 && stage_h >= 160.0);
    assert!(meta_w > 100.0 && meta_h > 60.0);
    assert!(
        stage_y + stage_h <= meta_y + 1.0,
        "thumbnail stage must sit above the compact metadata strip"
    );

    // 4. Closing Quick Look tears down the hybrid view and restores the opposite pane.
    rt.update(|s, tx| s.close_preview(tx));
    rt.frame(0.0);
    assert!(rt.find("quick-look-thumbnail-body").is_none());
    assert!(rt.find("quick-look-header").is_none());
    assert!(rt.find("pane-right").is_some());
}

#[test]
fn format_archive_summary_handles_zip64_u64_max_without_overflow() {
    let huge = crate::preview::ArchivePreview {
        entries: Vec::new(),
        total_entries: 1,
        total_uncompressed: u64::MAX,
        total_compressed: 1_024,
        has_encrypted: false,
        truncated: false,
    };
    let summary = super::preview::format_archive_summary(&huge);
    assert!(summary.contains("99% saved"), "got: {summary}");
}

#[test]
fn connect_server_popover_remote_badge_and_metadata_quick_look_render_and_interact() {
    use crate::location::{Location, RemotePath, SshTarget};
    use crate::ssh::config::SshHostEntry;

    let mut state = sample_state();
    let host = SshTarget::new("prod-web");
    let base = RemotePath::new(host.clone(), "/var/log");
    let entries = vec![
        DirEntry::parent_row(RemotePath::new(host.clone(), "/var")),
        DirEntry::from_parts(
            "nginx".to_owned(),
            base.join("nginx"),
            EntryKind::Directory,
            None,
            "2m ago".to_owned(),
        )
        .with_mode(Some(0o040_755)),
        DirEntry::from_parts(
            "syslog".to_owned(),
            base.join("syslog"),
            EntryKind::File,
            Some(4_096),
            "1m ago".to_owned(),
        )
        .with_mode(Some(0o100_644)),
    ];
    state.left = PaneState::with_entries(Location::Ssh(base), entries, 2);
    let mut rt = runtime(state);

    // 1. Remote pane header displays the [SSH] host badge and titlebar shows active SSH trigger.
    assert!(rt.find("ssh-trigger").is_some());
    assert!(rt.find("ssh-active-dot").is_some());
    assert!(rt.find("pane-left-ssh-badge").is_some());
    assert!(rt.find("pane-right-ssh-badge").is_none());

    // 2. Opening Quick Look on a remote text file starts debounced loading, while moving to a
    //    remote directory renders an immediate zero-download metadata card with no thumbnail.
    rt.update(|s, tx| s.open_preview_for_active(tx));
    rt.frame(0.0);
    assert!(rt.find("quick-look-header").is_some());
    assert!(rt.find("quick-look-loading").is_some());
    assert!(rt.state.pending_remote_preview.is_some());

    rt.state.left.select_index(1); // nginx directory
    rt.update(|s, tx| s.refresh_preview_for_active(tx));
    rt.frame(0.0);
    assert!(rt.find("quick-look-metadata-card").is_some());
    assert!(rt.find("quick-look-thumbnail-body").is_none());

    // 3. Opening Connect to Server via ⌘K/menu dismisses Bookmarks cleanly, and clicking ssh-trigger toggles it.
    rt.update(|s, tx| {
        let _ = s.open_bookmarks_popover(tx);
    });
    rt.frame(0.0);
    assert!(rt.find("bookmarks-popover").is_some());

    rt.update(|s, tx| {
        let _ = s.toggle_connect_server_popover(tx);
    });
    rt.frame(0.0);
    assert!(rt.find("bookmarks-popover").is_none());
    assert!(rt.find("connect-server-popover").is_some());
    assert!(rt.find("connect-server-input").is_some());

    // Closing and reopening via clicking the SSH titlebar trigger button.
    rt.update(|s, tx| {
        let _ = s.close_connect_server_popover(Some(tx));
    });
    rt.frame(0.0);
    assert!(rt.find("connect-server-popover").is_none());

    rt.click("ssh-trigger");
    rt.frame(0.0);
    assert!(rt.find("connect-server-popover").is_some());

    // Populate discovered hosts + active session and verify live filtering and Disconnect button.
    rt.update(|s, _| {
        s.open_connect_server_popover_with_items(
            vec![
                SshHostEntry {
                    alias: "prod-web".to_owned(),
                    hostname: Some("10.0.1.10".to_owned()),
                    user: Some("deploy".to_owned()),
                    port: None,
                    proxy_jump: Some("bastion".to_owned()),
                },
                SshHostEntry {
                    alias: "staging-api".to_owned(),
                    hostname: Some("10.0.2.20".to_owned()),
                    user: Some("ops".to_owned()),
                    port: Some(2222),
                    proxy_jump: None,
                },
            ],
            vec![host],
        );
    });
    rt.frame(0.0);
    assert!(rt.find("ssh-active-0").is_some());
    assert!(rt.find("ssh-disconnect-0").is_some());
    assert!(rt.find("ssh-host-0").is_some());
    assert!(rt.find("ssh-host-1").is_some());

    // Filtering narrows the visible host list in memory.
    rt.update(|s, _| {
        s.connect_server_edit = rune::TextEdit::new("staging".to_owned());
        s.on_connect_server_input_changed();
    });
    rt.frame(0.0);
    assert!(rt.find("ssh-host-0").is_some());
    assert!(rt.find("ssh-host-1").is_none());

    // Clicking Disconnect transitions the remote pane back to its local fallback directory.
    rt.click("ssh-disconnect-0");
    rt.frame(0.0);
    assert!(!rt.state.left.is_remote());
    assert!(rt.find("pane-left-ssh-badge").is_none());

    // Clicking backdrop closes the Connect to Server popover cleanly.
    rt.pointer_down(40.0, 400.0);
    rt.pointer_up(40.0, 400.0);
    rt.frame(0.0);
    assert!(rt.state.connect_server.is_none());
    assert!(rt.find("connect-server-popover").is_none());
}

#[test]
fn remote_delete_banner_status_hints_and_delete_progress_render_and_interact() {
    use crate::app::{ActiveOp, LiveOpProgress, OpProgressKind, RemoteDeletePrompt};
    use crate::location::{RemotePath, SshTarget};
    use crate::ops::TransferControl;

    let host = SshTarget::new("prod-web");
    let remote_dir = RemotePath::new(host.clone(), "/var/log");
    let left_entries = vec![
        DirEntry::parent_row(RemotePath::new(host, "/var")),
        DirEntry::from_parts(
            "syslog".to_owned(),
            remote_dir.join("syslog"),
            EntryKind::File,
            Some(2_048),
            "just now".to_owned(),
        ),
    ];
    let left = PaneState::with_entries(Location::Ssh(remote_dir.clone()), left_entries, 1);
    let state = AppState::with_panes(
        left,
        sample_right_pane(),
        PaneSide::Left,
        Some(PathBuf::from("/Users/demo")),
    );
    let mut rt = runtime(state);

    // 1. Remote active pane switches bottom status bar shortcut hint to `[F8 / ⌘⌫] Delete`.
    assert_eq!(
        status_shortcut_hints(&rt.state),
        REMOTE_STATUS_SHORTCUT_HINTS
    );
    assert!(REMOTE_STATUS_SHORTCUT_HINTS.contains("[F8 / ⌘⌫] Delete"));

    // Switching to local right pane restores `[F8 / ⌘⌫] Trash`.
    rt.update(|s, tx| s.switch_active_pane(tx));
    rt.frame(0.0);
    assert_eq!(status_shortcut_hints(&rt.state), STATUS_SHORTCUT_HINTS);
    rt.update(|s, tx| s.switch_active_pane(tx));
    rt.frame(0.0);

    // 2. Remote permanent-delete confirmation banner renders above status bar and handles Cancel.
    rt.update(|s, _| {
        s.pending_remote_delete = Some(RemoteDeletePrompt {
            source_pane: PaneSide::Left,
            targets: vec![remote_dir.join("syslog")],
            display_names: vec!["syslog".to_owned()],
        });
    });
    rt.frame(0.0);
    assert!(rt.find("remote-delete-banner").is_some());
    assert!(rt.find("remote-delete-confirm").is_some());
    assert!(rt.find("remote-delete-cancel").is_some());
    let banner_rect = rect_of(&rt, "remote-delete-banner");
    let bar_rect = rect_of(&rt, "status-bar");
    assert!(banner_rect[1] + banner_rect[3] <= bar_rect[1] + 1.0);

    rt.click("remote-delete-cancel");
    rt.frame(0.0);
    assert!(rt.state.pending_remote_delete.is_none());
    assert!(rt.find("remote-delete-banner").is_none());

    // 3. Indeterminate recursive remote delete progress renders item count and Cancel button.
    let del_control = TransferControl::new();
    let del_control_clone = del_control.clone();
    rt.update(|s, _| {
        s.active_op = Some(ActiveOp::for_remote_delete(
            5,
            PaneSide::Left,
            del_control_clone,
            LiveOpProgress {
                kind: OpProgressKind::Delete,
                entry_name: "build".to_owned(),
                current_item: 1,
                total_items: 1,
                bytes_done: 0,
                bytes_total: None,
                files_done: 142,
            },
            true,
        ));
    });
    rt.frame(0.0);
    assert!(rt.find("op-progress-track").is_some());
    assert!(rt.find("op-cancel-btn").is_some());
    assert_eq!(
        format_status_summary(&rt.state),
        "Deleting \"build\" — 142 items"
    );
    rt.click("op-cancel-btn");
    rt.frame(0.0);
    assert!(del_control.is_cancelled());
}

#[test]
fn zip_pane_renders_archive_badge_internal_path_and_read_only_status_hints() {
    use crate::location::{Location, ZipPath};

    let archive = PathBuf::from("/Users/demo/Downloads/release.zip");
    let cwd = ZipPath::new(&archive, "src/ui");
    let entries = vec![
        DirEntry::parent_row(cwd.parent_location()),
        DirEntry::from_parts(
            "pane.rs".to_owned(),
            Location::Zip(cwd.join("pane.rs")),
            EntryKind::File,
            Some(2_048),
            "2026-12-26".to_owned(),
        ),
    ];
    let left = PaneState::with_entries(Location::Zip(cwd), entries, 1);
    let state = AppState::with_panes(
        left,
        sample_right_pane(),
        PaneSide::Left,
        Some(PathBuf::from("/Users/demo")),
    );
    let mut rt = runtime(state);
    rt.frame(0.0);

    assert!(rt.find("pane-left-zip-badge").is_some());
    assert!(rt.find("pane-right-zip-badge").is_none());
    assert_eq!(status_shortcut_hints(&rt.state), ZIP_STATUS_SHORTCUT_HINTS);
    assert!(ZIP_STATUS_SHORTCUT_HINTS.contains("[F5] Copy"));
    assert!(!ZIP_STATUS_SHORTCUT_HINTS.contains("[F6]"));
    assert!(!ZIP_STATUS_SHORTCUT_HINTS.contains("[F2]"));
    assert!(!ZIP_STATUS_SHORTCUT_HINTS.contains("[F7]"));
    assert!(!ZIP_STATUS_SHORTCUT_HINTS.contains("[F8"));

    // Active drag from `.zip` pane uses Copy-only status hint (`[Esc] Cancel`).
    let payload = rt
        .state
        .build_row_drag_payload(PaneSide::Left, 1)
        .expect("zip drag payload");
    rt.update(|s, tx| s.begin_file_drag(PaneSide::Left, 1, &payload, tx));
    rt.frame(0.0);
    assert_eq!(status_shortcut_hints(&rt.state), EXTERNAL_DROP_STATUS_HINTS);
    rt.state.end_file_drag(rune::PayloadDragOutcome::Cancelled);

    // Dragging from local right pane over read-only `.zip` left pane shows live refusal summary
    // and `[Esc] Cancel` hint without highlighting the `.zip` pane as an accepted drop target.
    let local_payload = rt
        .state
        .build_row_drag_payload(PaneSide::Right, 1)
        .expect("local right drag payload");
    rt.update(|s, tx| {
        s.begin_file_drag(PaneSide::Right, 1, &local_payload, tx);
        let zip_cwd = s.left.cwd.clone();
        s.update_drag_hover(
            DropTarget::Pane(PaneSide::Left),
            zip_cwd,
            None,
            rune::PayloadHoverPhase::Enter,
            tx,
        );
    });
    rt.frame(0.0);
    assert_eq!(
        format_status_summary(&rt.state),
        "Cannot copy into ZIP archive — ZIP archives are read-only"
    );
    assert_eq!(status_shortcut_hints(&rt.state), EXTERNAL_DROP_STATUS_HINTS);
    rt.state.end_file_drag(rune::PayloadDragOutcome::Cancelled);

    // Dragging from right local pane activated it, so standard local shortcut hints are restored.
    rt.frame(0.0);
    assert_eq!(status_shortcut_hints(&rt.state), STATUS_SHORTCUT_HINTS);

    // Switching back to left `.zip` pane restores ZIP shortcut hints.
    rt.update(|s, tx| s.switch_active_pane(tx));
    rt.frame(0.0);
    assert_eq!(status_shortcut_hints(&rt.state), ZIP_STATUS_SHORTCUT_HINTS);
}

#[test]
fn editor_picker_popover_renders_keyboard_navigation_backdrop_choose_other_and_context_menus() {
    use crate::app::EditorPickerState;
    use crate::editor::{EditorOption, EditorPreference, KnownEditor};
    use crate::location::{SshTarget, ZipPath};

    assert!(STATUS_SHORTCUT_HINTS.contains("[F4] Edit"));
    assert!(!REMOTE_STATUS_SHORTCUT_HINTS.contains("[F4]"));
    assert!(!ZIP_STATUS_SHORTCUT_HINTS.contains("[F4]"));

    let mut rt = runtime(sample_state());

    // Hidden by default at startup.
    assert!(rt.find("editor-picker-popover").is_none());

    // Loading state renders cleanly while async scan is in flight.
    rt.update(|s, _| {
        s.editor_picker = Some(EditorPickerState {
            loading: true,
            items: Vec::new(),
            selected: 0,
            scan_generation: 1,
            pending_launch: None,
        });
    });
    rt.frame(0.0);
    assert!(rt.find("editor-picker-popover").is_some());
    assert!(rt.find("editor-picker-loading").is_some());
    assert!(rt.find("editor-picker-choose-other").is_some());

    // Seed detected editors + missing configured editor.
    let seeded = vec![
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
        EditorOption {
            preference: EditorPreference::Known(KnownEditor::Cursor),
            display_name: "Cursor".to_owned(),
            app_path: None,
            available: false,
        },
    ];
    rt.update(|s, _| {
        s.editor_app = Some(EditorPreference::Known(KnownEditor::Cursor));
        s.open_editor_picker_with_items(seeded.clone());
    });
    rt.frame(0.0);
    assert!(rt.find("editor-picker-item-0").is_some());
    assert!(rt.find("editor-picker-item-1").is_some());
    assert!(rt.find("editor-picker-item-2").is_some());
    assert_eq!(rt.state.editor_picker.as_ref().map(|p| p.selected), Some(2));

    // ArrowUp + Enter selects Zed via keyboard and closes popover cleanly.
    rt.key(KeyEvent {
        key: Key::Up,
        mods: Mods::NONE,
    });
    rt.key(KeyEvent {
        key: Key::Enter,
        mods: Mods::NONE,
    });
    rt.frame(0.0);
    assert_eq!(
        rt.state.editor_app,
        Some(EditorPreference::Known(KnownEditor::Zed))
    );
    assert!(rt.state.editor_picker.is_none());
    assert!(rt.find("editor-picker-popover").is_none());

    // Reopen, click backdrop outside card to dismiss without changing preference.
    rt.update(|s, _| {
        s.open_editor_picker_with_items(seeded);
    });
    rt.frame(0.0);
    assert!(rt.find("editor-picker-backdrop").is_some());
    let card = rect_of(&rt, "editor-picker-popover");
    let outside_x = (card[0] - 40.0).max(12.0);
    let outside_y = card[1] + card[3] * 0.5;
    rt.pointer_down(outside_x, outside_y);
    rt.pointer_up(outside_x, outside_y);
    rt.frame(0.0);
    assert!(rt.state.editor_picker.is_none());
    assert_eq!(
        rt.state.editor_app,
        Some(EditorPreference::Known(KnownEditor::Zed))
    );

    // Reopen and click `Choose Other…` triggers Rune's native open file dialog.
    rt.update(|s, tx| {
        let _ = s.open_editor_picker(tx);
    });
    rt.frame(0.0);
    rt.click("editor-picker-choose-other");
    rt.frame(0.0);
    assert!(rt.file_dialog().is_some());
    rt.resolve_file_dialog(None).expect("cancel file dialog");
    rt.frame(0.0);
    rt.key(KeyEvent {
        key: Key::Escape,
        mods: Mods::NONE,
    });
    rt.frame(0.0);
    assert!(rt.state.editor_picker.is_none());

    // Context menu presence/omission across local, SSH, and `.zip` panes.
    let local_file = DirEntry::from_parts(
        "notes.md".to_owned(),
        PathBuf::from("/Users/demo/notes.md"),
        EntryKind::File,
        Some(42),
        "1m ago".to_owned(),
    );
    let local_dir = DirEntry::from_parts(
        "src".to_owned(),
        PathBuf::from("/Users/demo/src"),
        EntryKind::Directory,
        None,
        "1m ago".to_owned(),
    );
    let local_app = DirEntry::from_parts(
        "Safari.app".to_owned(),
        PathBuf::from("/Applications/Safari.app"),
        EntryKind::AppBundle,
        None,
        "1m ago".to_owned(),
    );
    let remote_file = DirEntry::from_parts(
        "nginx.conf".to_owned(),
        Location::ssh(SshTarget::new("prod-web"), "/etc/nginx.conf"),
        EntryKind::File,
        Some(128),
        "1m ago".to_owned(),
    );
    let zip_file = DirEntry::from_parts(
        "readme.txt".to_owned(),
        Location::Zip(ZipPath::new(
            PathBuf::from("/Users/demo/bundle.zip"),
            "readme.txt",
        )),
        EntryKind::File,
        Some(64),
        "1m ago".to_owned(),
    );

    assert_eq!(
        rt.state
            .build_entry_context_menu(&local_file)
            .find("open-editor-entry")
            .map(|i| i.title()),
        Some("Open in Zed")
    );
    assert_eq!(
        rt.state
            .build_entry_context_menu(&local_dir)
            .find("open-editor-entry")
            .map(|i| i.title()),
        Some("Open in Zed")
    );
    assert!(
        rt.state
            .build_entry_context_menu(&local_app)
            .find("open-editor-entry")
            .is_none()
    );
    assert!(
        rt.state
            .build_entry_context_menu(&remote_file)
            .find("open-editor-entry")
            .is_none()
    );
    assert!(
        rt.state
            .build_entry_context_menu(&zip_file)
            .find("open-editor-entry")
            .is_none()
    );

    // Unconfigured editor uses `Open in Editor…` wording on local entries and pane background.
    rt.state.editor_app = None;
    assert_eq!(
        rt.state
            .build_entry_context_menu(&local_file)
            .find("open-editor-entry")
            .map(|i| i.title()),
        Some("Open in Editor…")
    );
    assert_eq!(
        rt.state
            .build_pane_context_menu_with_clipboard(PaneSide::Left, 0, false)
            .find("open-editor-pane")
            .map(|i| (i.title(), i.is_enabled())),
        Some(("Open in Editor…", true))
    );

    // Unreadable local pane disables `Open in Editor…`.
    rt.state.left.load_state = PaneLoadState::Error("No access".to_owned());
    assert_eq!(
        rt.state
            .build_pane_context_menu_with_clipboard(PaneSide::Left, 0, false)
            .find("open-editor-pane")
            .map(|i| i.is_enabled()),
        Some(false)
    );

    // Remote SSH and `.zip` pane backgrounds omit `Open in Editor…`.
    rt.state.left = PaneState::with_entries(
        Location::ssh(SshTarget::new("prod-web"), "/srv/app"),
        vec![remote_file],
        0,
    );
    assert!(
        rt.state
            .build_pane_context_menu_with_clipboard(PaneSide::Left, 0, false)
            .find("open-editor-pane")
            .is_none()
    );
    rt.state.left = PaneState::with_entries(
        Location::Zip(ZipPath::root(PathBuf::from("/Users/demo/bundle.zip"))),
        vec![zip_file],
        0,
    );
    assert!(
        rt.state
            .build_pane_context_menu_with_clipboard(PaneSide::Left, 0, false)
            .find("open-editor-pane")
            .is_none()
    );
}
