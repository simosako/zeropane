#![forbid(unsafe_code)]

mod app;
mod branding;
mod fs;
mod ops;
mod pane;
mod preview;
mod state_store;
mod theme;
mod ui;
mod watcher;

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::Arc;

use rune::{App, AppSpec, ColorScheme, ImageCache, MacWindowOptions, MenuItem, Shortcut, TextEdit};
use rune_highlights::Lang;

use crate::app::{
    AppState, BatchProgress, ConflictPrompt, NewFolderMeta, PathJumpMeta, QueuedTransfer,
    QuickAccessItem, QuickAccessKind, RenameMeta,
};
use crate::fs::{DirEntry, EntryKind, SortColumn, SortDirection, SortSpec};
use crate::ops::{ConflictInfo, TransferItem, TransferKind};
use crate::pane::{PaneSide, PaneState};
use crate::preview::{ImagePreview, ImageStatus, MetadataPreview, PreviewContent, PreviewState};

const DEFAULT_WINDOW_SIZE: (f32, f32) = (1200.0, 760.0);

fn demo_left_pane() -> PaneState {
    let base = PathBuf::from("/Users/sim/Projects/zeropane");
    PaneState::with_entries(
        base.clone(),
        vec![
            DirEntry::parent_row(PathBuf::from("/Users/sim/Projects")),
            DirEntry::from_parts(
                "assets".to_owned(),
                base.join("assets"),
                EntryKind::Directory,
                None,
                "2m ago".to_owned(),
            ),
            DirEntry::from_parts(
                "design".to_owned(),
                base.join("design"),
                EntryKind::Directory,
                None,
                "5m ago".to_owned(),
            ),
            DirEntry::from_parts(
                "src".to_owned(),
                base.join("src"),
                EntryKind::Directory,
                None,
                "2m ago".to_owned(),
            ),
            DirEntry::from_parts(
                "app.rs".to_owned(),
                base.join("app.rs"),
                EntryKind::File,
                Some(5_100),
                "2m ago".to_owned(),
            ),
            DirEntry::from_parts(
                "Cargo.lock".to_owned(),
                base.join("Cargo.lock"),
                EntryKind::File,
                Some(4_100),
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
                "LICENSE".to_owned(),
                base.join("LICENSE"),
                EntryKind::File,
                Some(1_100),
                "2m ago".to_owned(),
            ),
            DirEntry::from_parts(
                "main.rs".to_owned(),
                base.join("main.rs"),
                EntryKind::File,
                Some(2_600),
                "2m ago".to_owned(),
            ),
            DirEntry::from_parts(
                "README.md".to_owned(),
                base.join("README.md"),
                EntryKind::File,
                Some(1_800),
                "2m ago".to_owned(),
            ),
            DirEntry::from_parts(
                "ui.rs".to_owned(),
                base.join("ui.rs"),
                EntryKind::File,
                Some(6_400),
                "2m ago".to_owned(),
            ),
        ],
        8,
    )
}

fn demo_right_pane() -> PaneState {
    let base = PathBuf::from("/Users/sim/Applications");
    PaneState::with_entries(
        base.clone(),
        vec![
            DirEntry::parent_row(PathBuf::from("/Users/sim")),
            DirEntry::from_parts(
                "Utilities".to_owned(),
                base.join("Utilities"),
                EntryKind::Directory,
                None,
                "3d ago".to_owned(),
            ),
            DirEntry::from_parts(
                "Ghostty.app".to_owned(),
                base.join("Ghostty.app"),
                EntryKind::AppBundle,
                None,
                "2h ago".to_owned(),
            ),
            DirEntry::from_parts(
                "Safari.app".to_owned(),
                base.join("Safari.app"),
                EntryKind::AppBundle,
                None,
                "1d ago".to_owned(),
            ),
            DirEntry::from_parts(
                "ReleaseNotes.md".to_owned(),
                base.join("ReleaseNotes.md"),
                EntryKind::File,
                Some(12_400),
                "14m ago".to_owned(),
            ),
            DirEntry::from_parts(
                "zeropane.dmg".to_owned(),
                base.join("zeropane.dmg"),
                EntryKind::File,
                Some(4_800_000),
                "2026-12-10".to_owned(),
            ),
        ],
        2,
    )
}

fn apply_demo_scene(state: &mut AppState, active: PaneSide) {
    state.home_dir = Some(PathBuf::from("/Users/sim"));
    state.left = demo_left_pane();
    state.right = demo_right_pane();
    state.active = active;
    state.status_notice = None;
    state.preview = None;
    state.active_op = None;
    state.pending_conflict = None;
    state.path_jump = None;
    state.path_jump_edit = TextEdit::default();
    state.rename = None;
    state.rename_edit = TextEdit::default();
    state.new_folder = None;
    state.new_folder_edit = TextEdit::default();
    state.left_filter_edit = TextEdit::default();
    state.right_filter_edit = TextEdit::default();
    state.bookmarks.clear();
    state.bookmarks_popover = None;
    state.persistence_path = None;
}

fn scene_default(state: &mut AppState) {
    apply_demo_scene(state, PaneSide::Left);
}

fn scene_right_active(state: &mut AppState) {
    apply_demo_scene(state, PaneSide::Right);
}

fn scene_error(state: &mut AppState) {
    apply_demo_scene(state, PaneSide::Right);
    let generation = state
        .right
        .begin_navigation(PathBuf::from("/Users/sim/Library/Protected"), None);
    state.apply_load_result(
        PaneSide::Right,
        generation,
        Err("Permission denied: /Users/sim/Library/Protected".to_owned()),
    );
}

fn scene_preview_code(state: &mut AppState) {
    apply_demo_scene(state, PaneSide::Left);
    let sample_code = concat!(
        "use rune::{App, AppSpec, ColorScheme, MacWindowOptions};\n",
        "use std::path::PathBuf;\n",
        "\n",
        "/// Launches the lightweight dual-pane macOS file manager.\n",
        "fn menu_item_with_shortcut(
    title: &str,
    id: &str,
    menu: &str,
    accelerator: &str,
    action: fn(&mut AppState, &mut rune::Tx),
) -> MenuItem<AppState> {
    let mut item = MenuItem::new(title, action).id(id).menu(menu);
    if let Ok(shortcut) = accelerator.parse::<Shortcut>() {
        item = item.key_equivalent(shortcut).keys_first();
    }
    item
}

fn main() {\n",
        "    rune::prewarm_gpu();\n",
        "    let start_dir = PathBuf::from(\"/Users/demo/Projects/zeropane\");\n",
        "    let spec = AppSpec::new(\"zeropane\", (1200.0, 760.0), init, view);\n",
        "    App::new(spec)\n",
        "        .color_scheme(ColorScheme::Dark)\n",
        "        .frame_latency(1)\n",
        "        .macos_window(MacWindowOptions::default())\n",
        "        .run();\n",
        "}\n",
    );
    if let Some(entry) = state.left.selected_entry().cloned() {
        let lang = Lang::from_name("rust").unwrap_or(Lang::PLAIN);
        let text_preview = preview::highlight_text_source(
            sample_code,
            lang,
            entry.size_bytes.unwrap_or(2_600),
            false,
        );
        state.preview = Some(PreviewState::ready(
            PaneSide::Right,
            &entry,
            "Rust source file",
            PreviewContent::Text(text_preview),
        ));
    }
}

fn scene_preview_image(state: &mut AppState) {
    apply_demo_scene(state, PaneSide::Left);
    let entry = DirEntry::from_parts(
        "wallpaper-dark.png".to_owned(),
        PathBuf::from("/Users/sim/Projects/zeropane/design/wallpaper-dark.png"),
        EntryKind::File,
        Some(184_200),
        "5m ago".to_owned(),
    );
    let width = 320u32;
    let height = 200u32;
    let mut rgba = vec![0u8; (width * height * 4) as usize];
    for y in 0..height {
        for x in 0..width {
            let idx = ((y * width + x) * 4) as usize;
            let fx = x as f32 / width as f32;
            let fy = y as f32 / height as f32;
            rgba[idx] = (28.0 + 90.0 * fx) as u8;
            rgba[idx + 1] = (46.0 + 115.0 * (1.0 - fy)) as u8;
            rgba[idx + 2] = (92.0 + 130.0 * (fx * 0.5 + fy * 0.5)) as u8;
            rgba[idx + 3] = 255;
        }
    }
    let cache = ImageCache::new(Arc::new(|| {}));
    let image = cache.rgba(width, height, rgba);
    let _ = image.wait();

    let fallback_meta = MetadataPreview {
        kind_label: "PNG image".to_owned(),
        size_label: "184.2 KB (184200 bytes)".to_owned(),
        modified_label: "5m ago".to_owned(),
        permissions_label: "rw-r--r-- (0644)".to_owned(),
        item_count_label: None,
        display_path: "~/Projects/zeropane/design/wallpaper-dark.png".to_owned(),
        note: None,
    };

    state.preview = Some(PreviewState::ready(
        PaneSide::Right,
        &entry,
        "PNG image",
        PreviewContent::Image(ImagePreview {
            image,
            status: ImageStatus::Ready([width, height]),
            fallback_meta,
        }),
    ));
}

fn scene_preview_metadata(state: &mut AppState) {
    apply_demo_scene(state, PaneSide::Right);
    state.right.select_index(5); // zeropane.dmg
    if let Some(entry) = state.right.selected_entry().cloned() {
        let meta = MetadataPreview {
            kind_label: "macOS Disk Image".to_owned(),
            size_label: "4.8 MB (4800000 bytes)".to_owned(),
            modified_label: "2026-12-10".to_owned(),
            permissions_label: "rw-r--r-- (0644)".to_owned(),
            item_count_label: None,
            display_path: "~/Applications/zeropane.dmg".to_owned(),
            note: Some(
                "Preview for this file type is not yet supported — press Return to open with the default macOS app."
                    .to_owned(),
            ),
        };
        state.preview = Some(PreviewState::ready(
            PaneSide::Left,
            &entry,
            "macOS Disk Image",
            PreviewContent::Metadata(meta),
        ));
    }
}

fn scene_conflict_banner(state: &mut AppState) {
    apply_demo_scene(state, PaneSide::Left);
    state.pending_conflict = Some(ConflictPrompt::single(ConflictInfo {
        kind: TransferKind::Copy,
        src: PathBuf::from("/Users/sim/Projects/zeropane/README.md"),
        dst_dir: PathBuf::from("/Users/sim/Applications"),
        target_name: "README.md".to_owned(),
        allow_overwrite: true,
    }));
}

fn scene_conflict_same_dir(state: &mut AppState) {
    apply_demo_scene(state, PaneSide::Left);
    state.right = demo_left_pane();
    state.pending_conflict = Some(ConflictPrompt::single(ConflictInfo {
        kind: TransferKind::Copy,
        src: PathBuf::from("/Users/sim/Projects/zeropane/main.rs"),
        dst_dir: PathBuf::from("/Users/sim/Projects/zeropane"),
        target_name: "main.rs".to_owned(),
        allow_overwrite: false,
    }));
}

fn scene_path_jump(state: &mut AppState) {
    apply_demo_scene(state, PaneSide::Left);
    let mut edit = TextEdit::new("~/Projects/zeropane");
    edit.anchor = 0;
    edit.focus = edit.text.len();
    state.path_jump_edit = edit;
    state.path_jump = Some(PathJumpMeta {
        target_pane: PaneSide::Left,
        error: None,
    });
}

fn scene_inline_rename(state: &mut AppState) {
    apply_demo_scene(state, PaneSide::Left);
    let index = state.left.selected;
    if let Some(entry) = state.left.selected_entry().cloned() {
        let selection_end = ops::rename_selection_end(&entry.name, entry.kind);
        let mut edit = TextEdit::new(entry.name.clone());
        edit.anchor = 0;
        edit.focus = selection_end;
        edit.focused = true;
        state.rename_edit = edit;
        state.rename = Some(RenameMeta {
            side: PaneSide::Left,
            index,
            src_path: entry.path,
            original_name: entry.name,
            error: None,
        });
    }
}

fn scene_new_folder(state: &mut AppState) {
    apply_demo_scene(state, PaneSide::Left);
    let mut edit = TextEdit::new("untitled folder");
    edit.anchor = 0;
    edit.focus = edit.text.len();
    edit.focused = true;
    state.new_folder_edit = edit;
    state.new_folder = Some(NewFolderMeta {
        side: PaneSide::Left,
        parent_dir: state.left.cwd.clone(),
        error: None,
    });
}

fn scene_sorted_hidden(state: &mut AppState) {
    apply_demo_scene(state, PaneSide::Left);
    state.show_hidden = false;
    state
        .left
        .set_sort(SortSpec::new(SortColumn::Size, SortDirection::Descending));
    state
        .right
        .set_sort(SortSpec::new(SortColumn::Name, SortDirection::Descending));
}

fn scene_multi_select(state: &mut AppState) {
    apply_demo_scene(state, PaneSide::Left);
    let _ = state.left.select_index(3);
    let _ = state.left.select_range_to(6);
    let _ = state.right.select_index(2);
    let _ = state.right.select_range_to(3);
}

fn scene_conflict_batch(state: &mut AppState) {
    scene_multi_select(state);
    state.pending_conflict = Some(ConflictPrompt {
        info: ConflictInfo {
            kind: TransferKind::Copy,
            src: PathBuf::from("/Users/sim/Projects/zeropane/README.md"),
            dst_dir: PathBuf::from("/Users/sim/Applications"),
            target_name: "README.md".to_owned(),
            allow_overwrite: true,
        },
        remaining: VecDeque::from([
            QueuedTransfer {
                kind: TransferKind::Copy,
                item: TransferItem {
                    src: PathBuf::from("/Users/sim/Projects/zeropane/Cargo.toml"),
                    dst_dir: PathBuf::from("/Users/sim/Applications"),
                },
            },
            QueuedTransfer {
                kind: TransferKind::Copy,
                item: TransferItem {
                    src: PathBuf::from("/Users/sim/Projects/zeropane/main.rs"),
                    dst_dir: PathBuf::from("/Users/sim/Applications"),
                },
            },
        ]),
        progress: BatchProgress::batch(TransferKind::Copy, 3, Some(PaneSide::Left)),
        apply_to_all_checked: true,
    });
}

fn scene_quick_filter(state: &mut AppState) {
    apply_demo_scene(state, PaneSide::Left);
    state
        .left
        .record_history(std::path::Path::new("/Users/sim/Projects/zeropane/src"));
    state.left.filter_open = true;
    state.left_filter_edit = TextEdit::new("rs".to_owned());
    let _ = state
        .left
        .set_filter_query("rs".to_owned(), state.show_hidden);
}

fn scene_bookmarks_popover(state: &mut AppState) {
    apply_demo_scene(state, PaneSide::Left);
    state.bookmarks = vec![
        PathBuf::from("/Users/sim/Projects/zeropane"),
        PathBuf::from("/Users/sim/Documents/Notes"),
        PathBuf::from("/Users/sim/Downloads/Releases"),
    ];
    state.open_bookmarks_popover_with_items(vec![
        QuickAccessItem {
            kind: QuickAccessKind::Home,
            path: PathBuf::from("/Users/sim"),
        },
        QuickAccessItem {
            kind: QuickAccessKind::Desktop,
            path: PathBuf::from("/Users/sim/Desktop"),
        },
        QuickAccessItem {
            kind: QuickAccessKind::Documents,
            path: PathBuf::from("/Users/sim/Documents"),
        },
        QuickAccessItem {
            kind: QuickAccessKind::Downloads,
            path: PathBuf::from("/Users/sim/Downloads"),
        },
        QuickAccessItem {
            kind: QuickAccessKind::Applications,
            path: PathBuf::from("/Applications"),
        },
        QuickAccessItem {
            kind: QuickAccessKind::Volumes,
            path: PathBuf::from("/Volumes"),
        },
    ]);
}

fn is_headless_cli_run() -> bool {
    std::env::args().skip(1).any(|arg| {
        matches!(
            arg.as_str(),
            "--snap"
                | "--tree"
                | "--script"
                | "--scene"
                | "--list-scenes"
                | "--list-keys"
                | "--help"
                | "-h"
        ) || arg.starts_with("--snap=")
            || arg.starts_with("--tree=")
            || arg.starts_with("--script=")
            || arg.starts_with("--scene=")
    })
}

fn fallback_state() -> AppState {
    AppState::new(fs::default_start_dir(), fs::home_dir(), None)
}

fn menu_item_with_shortcut(
    title: &str,
    id: &str,
    menu: &str,
    accelerator: &str,
    action: fn(&mut AppState, &mut rune::Tx),
) -> MenuItem<AppState> {
    let mut item = MenuItem::new(title, action).id(id).menu(menu);
    if let Ok(shortcut) = accelerator.parse::<Shortcut>() {
        item = item.key_equivalent(shortcut).keys_first();
    }
    item
}

fn main() {
    rune::prewarm_gpu();
    rune::set_app_id("dev.zeropane.app");
    let _ = branding::install_app_icon();

    let headless = is_headless_cli_run();
    let home_dir = fs::home_dir();
    let persistence_path = if headless {
        None
    } else {
        state_store::default_state_path(home_dir.as_deref())
    };
    let persisted = persistence_path
        .as_deref()
        .map(state_store::load_from_path)
        .unwrap_or_default();
    let initial_window_size = persisted.window_size.map_or(DEFAULT_WINDOW_SIZE, |(w, h)| {
        #[allow(clippy::cast_precision_loss)]
        (w as f32, h as f32)
    });

    let spec = AppSpec::<AppState> {
        setup: Some(AppState::setup),
        poll: Some(AppState::poll),
        scenes: &[
            ("default", scene_default),
            ("right-active", scene_right_active),
            ("error", scene_error),
            ("preview-code", scene_preview_code),
            ("preview-image", scene_preview_image),
            ("preview-metadata", scene_preview_metadata),
            ("conflict-banner", scene_conflict_banner),
            ("conflict-same-dir", scene_conflict_same_dir),
            ("path-jump", scene_path_jump),
            ("inline-rename", scene_inline_rename),
            ("new-folder", scene_new_folder),
            ("sorted-hidden", scene_sorted_hidden),
            ("multi-select", scene_multi_select),
            ("conflict-batch", scene_conflict_batch),
            ("quick-filter", scene_quick_filter),
            ("bookmarks-popover", scene_bookmarks_popover),
        ],
        ..AppSpec::new("zeropane", initial_window_size, fallback_state, ui::view)
    };

    let app = App::new(spec)
        .color_scheme(ColorScheme::Dark)
        .frame_latency(1)
        .macos_window(MacWindowOptions::default())
        .standard_menus()
        .menu_item(MenuItem::about("About zeropane", |_, _| {
            branding::show_about_panel();
        }))
        .menu_item(menu_item_with_shortcut(
            "New Folder",
            "file-new-folder",
            "File",
            "cmd+shift+n",
            |state, tx| {
                let _ = state.start_new_folder(tx);
                tx.instant();
            },
        ))
        .menu_item(menu_item_with_shortcut(
            "Filter…",
            "view-quick-filter",
            "View",
            "cmd+f",
            |state, tx| {
                let _ = state.open_quick_filter(tx);
                tx.instant();
            },
        ))
        .menu_item(menu_item_with_shortcut(
            "Toggle Hidden Files",
            "view-toggle-hidden",
            "View",
            "cmd+shift+.",
            |state, tx| {
                state.toggle_show_hidden(tx);
                tx.instant();
            },
        ))
        .menu_item(menu_item_with_shortcut(
            "Back",
            "go-back",
            "Go",
            "cmd+[",
            |state, tx| {
                let _ = state.go_back(state.active, tx);
                tx.instant();
            },
        ))
        .menu_item(menu_item_with_shortcut(
            "Forward",
            "go-forward",
            "Go",
            "cmd+]",
            |state, tx| {
                let _ = state.go_forward(state.active, tx);
                tx.instant();
            },
        ))
        .menu_item(menu_item_with_shortcut(
            "Bookmarks…",
            "go-bookmarks",
            "Go",
            "cmd+b",
            |state, tx| {
                let _ = state.toggle_bookmarks_popover(tx);
                tx.instant();
            },
        ))
        .menu_item(menu_item_with_shortcut(
            "Toggle Bookmark",
            "go-toggle-bookmark",
            "Go",
            "cmd+d",
            |state, tx| {
                let _ = state.toggle_bookmark_active(tx);
                tx.instant();
            },
        ))
        .menu_item(menu_item_with_shortcut(
            "Home",
            "go-home",
            "Go",
            "cmd+shift+h",
            |state, tx| {
                let _ = state.jump_quick_access(QuickAccessKind::Home, tx);
                tx.instant();
            },
        ))
        .menu_item(menu_item_with_shortcut(
            "Desktop",
            "go-desktop",
            "Go",
            "cmd+shift+d",
            |state, tx| {
                let _ = state.jump_quick_access(QuickAccessKind::Desktop, tx);
                tx.instant();
            },
        ))
        .menu_item(menu_item_with_shortcut(
            "Documents",
            "go-documents",
            "Go",
            "cmd+shift+o",
            |state, tx| {
                let _ = state.jump_quick_access(QuickAccessKind::Documents, tx);
                tx.instant();
            },
        ))
        .menu_item(menu_item_with_shortcut(
            "Downloads",
            "go-downloads",
            "Go",
            "cmd+alt+l",
            |state, tx| {
                let _ = state.jump_quick_access(QuickAccessKind::Downloads, tx);
                tx.instant();
            },
        ))
        .menu_item(menu_item_with_shortcut(
            "Applications",
            "go-applications",
            "Go",
            "cmd+shift+a",
            |state, tx| {
                let _ = state.jump_quick_access(QuickAccessKind::Applications, tx);
                tx.instant();
            },
        ))
        .on_key_capture(AppState::on_key_capture)
        .on_window_geometry(|state, geometry, _| state.record_window_geometry(geometry))
        .on_close(|state, _| {
            state.stop_directory_watcher();
            state.flush_persisted_state();
        })
        .on_quit(|state, _| {
            state.stop_directory_watcher();
            state.flush_persisted_state();
        });

    let handle = app.handle();
    let ready_handle = handle.clone();

    app.init(move || {
        AppState::from_persisted(
            fs::default_start_dir(),
            home_dir,
            Some(handle),
            persisted,
            persistence_path,
        )
    })
    .on_ready(move |_| {
        ready_handle.update(|state, tx| {
            state.start_initial_loads();
            tx.instant();
        });
    })
    .run();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn menu_items_attach_expected_keys_first_shortcuts() {
        let new_folder = menu_item_with_shortcut(
            "New Folder",
            "file-new-folder",
            "File",
            "cmd+shift+n",
            |_, _| {},
        );
        assert_eq!(
            new_folder
                .key_equivalent_shortcut()
                .map(ToString::to_string)
                .as_deref(),
            Some("shift+super+n")
        );
        assert!(new_folder.is_keys_first());

        let toggle_hidden = menu_item_with_shortcut(
            "Toggle Hidden Files",
            "view-toggle-hidden",
            "View",
            "cmd+shift+.",
            |_, _| {},
        );
        assert_eq!(
            toggle_hidden
                .key_equivalent_shortcut()
                .map(ToString::to_string)
                .as_deref(),
            Some("shift+super+period")
        );
        assert!(toggle_hidden.is_keys_first());

        let quick_filter =
            menu_item_with_shortcut("Filter…", "view-quick-filter", "View", "cmd+f", |_, _| {});
        assert_eq!(
            quick_filter
                .key_equivalent_shortcut()
                .map(ToString::to_string)
                .as_deref(),
            Some("super+f")
        );
        assert!(quick_filter.is_keys_first());

        let go_back = menu_item_with_shortcut("Back", "go-back", "Go", "cmd+[", |_, _| {});
        assert_eq!(
            go_back
                .key_equivalent_shortcut()
                .map(ToString::to_string)
                .as_deref(),
            Some("super+bracketleft")
        );
        assert!(go_back.is_keys_first());

        let go_forward = menu_item_with_shortcut("Forward", "go-forward", "Go", "cmd+]", |_, _| {});
        assert_eq!(
            go_forward
                .key_equivalent_shortcut()
                .map(ToString::to_string)
                .as_deref(),
            Some("super+bracketright")
        );
        assert!(go_forward.is_keys_first());

        for (title, id, accel, expected) in [
            ("Bookmarks…", "go-bookmarks", "cmd+b", "super+b"),
            ("Toggle Bookmark", "go-toggle-bookmark", "cmd+d", "super+d"),
            ("Home", "go-home", "cmd+shift+h", "shift+super+h"),
            ("Desktop", "go-desktop", "cmd+shift+d", "shift+super+d"),
            ("Documents", "go-documents", "cmd+shift+o", "shift+super+o"),
            ("Downloads", "go-downloads", "cmd+alt+l", "alt+super+l"),
            (
                "Applications",
                "go-applications",
                "cmd+shift+a",
                "shift+super+a",
            ),
        ] {
            let item = menu_item_with_shortcut(title, id, "Go", accel, |_, _| {});
            assert_eq!(
                item.key_equivalent_shortcut()
                    .map(ToString::to_string)
                    .as_deref(),
                Some(expected)
            );
            assert!(item.is_keys_first());
        }
    }
}
