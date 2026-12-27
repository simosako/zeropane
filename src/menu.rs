use std::collections::HashMap;
use std::path::Path;

use rune::{MenuItem, Shortcut};

use crate::app::{AppState, QuickAccessItem, QuickAccessKind};
use crate::branding;
use crate::editor::{self, EditorPreference};
use crate::location::Location;
use crate::terminal::TerminalPreference;

/// Builds a menu item in a named top-level menu with an optional `keys_first` macOS key equivalent.
#[must_use]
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

#[must_use]
fn dock_bookmark_item(
    title: impl Into<String>,
    id: impl Into<String>,
    target: Location,
) -> MenuItem<AppState> {
    MenuItem::with_action(title, move |state: &mut AppState, tx| {
        let _ = state.open_dock_bookmark(target.clone(), tx);
        tx.instant();
    })
    .id(id)
    .dock()
}

/// Builds the complete custom native menu snapshot (macOS menu bar + Dock bookmarks menu)
/// by resolving currently available Quick Access directories on disk.
#[must_use]
pub fn build_native_menu_items(
    home_dir: Option<&Path>,
    bookmarks: &[Location],
    terminal_app: &TerminalPreference,
    editor_app: Option<&EditorPreference>,
) -> Vec<MenuItem<AppState>> {
    let quick_access = QuickAccessKind::available_items(home_dir);
    build_native_menu_items_with_quick_access(
        home_dir,
        &quick_access,
        bookmarks,
        terminal_app,
        editor_app,
    )
}

/// Builds the complete custom native menu snapshot from an explicit Quick Access list and user
/// bookmarks slice (separated for deterministic unit testing).
#[must_use]
pub fn build_native_menu_items_with_quick_access(
    home_dir: Option<&Path>,
    quick_access: &[QuickAccessItem],
    bookmarks: &[Location],
    terminal_app: &TerminalPreference,
    editor_app: Option<&EditorPreference>,
) -> Vec<MenuItem<AppState>> {
    let mut items = Vec::with_capacity(29 + quick_access.len() + bookmarks.len() + 1);

    // Application menu (custom About replacement + on-demand Terminal/Editor App selectors).
    items.push(MenuItem::about("About zeropane", |_, _| {
        branding::show_about_panel();
    }));
    items.push(
        MenuItem::new("Terminal App…", |state: &mut AppState, tx| {
            let _ = state.open_terminal_picker(tx);
            tx.instant();
        })
        .id("app-terminal-picker"),
    );
    items.push(
        MenuItem::new("Editor App…", |state: &mut AppState, tx| {
            let _ = state.open_editor_picker(tx);
            tx.instant();
        })
        .id("app-editor-picker"),
    );

    // File menu.
    items.push(menu_item_with_shortcut(
        "New Window",
        "file-new-window",
        "File",
        "cmd+n",
        |state, tx| {
            state.reopen_window(tx);
            tx.instant();
        },
    ));
    items.push(menu_item_with_shortcut(
        "New Folder",
        "file-new-folder",
        "File",
        "cmd+shift+n",
        |state, tx| {
            let _ = state.start_new_folder(tx);
            tx.instant();
        },
    ));
    items.push(menu_item_with_shortcut(
        "New File",
        "file-new-file",
        "File",
        "alt+cmd+n",
        |state, tx| {
            let _ = state.start_new_file(tx);
            tx.instant();
        },
    ));
    items.push(MenuItem::separator().menu("File"));
    let open_editor_title = editor::open_menu_title(editor_app);
    items.push(menu_item_with_shortcut(
        &open_editor_title,
        "file-open-in-editor",
        "File",
        "f4",
        |state, tx| {
            let _ = state.open_active_selection_in_editor(tx);
            tx.instant();
        },
    ));
    let open_terminal_title = terminal_app.open_menu_title();
    items.push(menu_item_with_shortcut(
        &open_terminal_title,
        "file-open-in-terminal",
        "File",
        "ctrl+cmd+t",
        |state, tx| {
            let _ = state.open_active_pane_in_terminal(tx);
            tx.instant();
        },
    ));
    items.push(menu_item_with_shortcut(
        "Reveal in Finder",
        "file-reveal-in-finder",
        "File",
        "alt+cmd+r",
        |state, tx| {
            let _ = state.reveal_active_in_finder(tx);
            tx.instant();
        },
    ));
    items.push(MenuItem::separator().menu("File"));
    items.push(
        MenuItem::new("Compress", |state: &mut AppState, tx| {
            state.trigger_compress_selected(tx);
            tx.instant();
        })
        .id("file-compress")
        .menu("File"),
    );
    items.push(
        MenuItem::new("Extract", |state: &mut AppState, tx| {
            state.trigger_extract_selected(tx);
            tx.instant();
        })
        .id("file-extract")
        .menu("File"),
    );

    // Edit menu (merged cleanly into macOS standard Edit menu).
    items.push(menu_item_with_shortcut(
        "Copy Path",
        "edit-copy-path",
        "Edit",
        "alt+cmd+c",
        |state, tx| {
            let _ = state.copy_selected_paths_to_clipboard(tx);
            tx.instant();
        },
    ));

    // View menu.
    items.push(menu_item_with_shortcut(
        "Filter…",
        "view-quick-filter",
        "View",
        "cmd+f",
        |state, tx| {
            let _ = state.open_quick_filter(tx);
            tx.instant();
        },
    ));
    items.push(menu_item_with_shortcut(
        "Toggle Hidden Files",
        "view-toggle-hidden",
        "View",
        "cmd+shift+.",
        |state, tx| {
            state.toggle_show_hidden(tx);
            tx.instant();
        },
    ));
    items.push(menu_item_with_shortcut(
        "Wrap Preview Lines",
        "view-toggle-preview-wrap",
        "View",
        "alt+z",
        |state, tx| {
            state.toggle_preview_wrap(tx);
        },
    ));
    items.push(menu_item_with_shortcut(
        "Calculate Folder Size",
        "view-calculate-folder-size",
        "View",
        "ctrl+cmd+s",
        |state, tx| {
            let _ = state.calculate_active_pane_size(tx);
            tx.instant();
        },
    ));
    items.push(MenuItem::separator().menu("View"));
    items.push(menu_item_with_shortcut(
        "Swap Panes",
        "view-swap-panes",
        "View",
        "cmd+u",
        |state, tx| {
            let _ = state.swap_panes(tx);
        },
    ));
    items.push(menu_item_with_shortcut(
        "Match Opposite Pane",
        "view-match-opposite-pane",
        "View",
        "cmd+shift+u",
        |state, tx| {
            let _ = state.match_opposite_pane(tx);
        },
    ));

    // Go menu.
    items.push(menu_item_with_shortcut(
        "Back",
        "go-back",
        "Go",
        "cmd+[",
        |state, tx| {
            let _ = state.go_back(state.active, tx);
            tx.instant();
        },
    ));
    items.push(menu_item_with_shortcut(
        "Forward",
        "go-forward",
        "Go",
        "cmd+]",
        |state, tx| {
            let _ = state.go_forward(state.active, tx);
            tx.instant();
        },
    ));
    items.push(menu_item_with_shortcut(
        "Bookmarks…",
        "go-bookmarks",
        "Go",
        "cmd+b",
        |state, tx| {
            let _ = state.toggle_bookmarks_popover(tx);
            tx.instant();
        },
    ));
    items.push(menu_item_with_shortcut(
        "Connect to Server…",
        "go-connect-server",
        "Go",
        "cmd+k",
        |state, tx| {
            let _ = state.toggle_connect_server_popover(tx);
            tx.instant();
        },
    ));
    items.push(menu_item_with_shortcut(
        "Toggle Bookmark",
        "go-toggle-bookmark",
        "Go",
        "cmd+d",
        |state, tx| {
            let _ = state.toggle_bookmark_active(tx);
            tx.instant();
        },
    ));
    const GO_QUICK_ACCESS: [(QuickAccessKind, &str, &str, &str); 5] = [
        (QuickAccessKind::Home, "Home", "go-home", "cmd+shift+h"),
        (
            QuickAccessKind::Desktop,
            "Desktop",
            "go-desktop",
            "cmd+shift+d",
        ),
        (
            QuickAccessKind::Documents,
            "Documents",
            "go-documents",
            "cmd+shift+o",
        ),
        (
            QuickAccessKind::Downloads,
            "Downloads",
            "go-downloads",
            "cmd+alt+l",
        ),
        (
            QuickAccessKind::Applications,
            "Applications",
            "go-applications",
            "cmd+shift+a",
        ),
    ];
    for (kind, title, id, accelerator) in GO_QUICK_ACCESS {
        let mut item = MenuItem::with_action(title, move |state: &mut AppState, tx| {
            let _ = state.jump_quick_access(kind, tx);
            tx.instant();
        })
        .id(id)
        .menu("Go");
        if let Ok(shortcut) = accelerator.parse::<Shortcut>() {
            item = item.key_equivalent(shortcut).keys_first();
        }
        items.push(item);
    }

    // macOS Dock menu: Quick Access locations + optional separator + user bookmarks.
    let mut title_counts: HashMap<String, usize> =
        HashMap::with_capacity(quick_access.len() + bookmarks.len());
    for qa in quick_access {
        *title_counts
            .entry(qa.kind.label().to_lowercase())
            .or_insert(0) += 1;
    }
    let bookmark_titles: Vec<(String, String)> = bookmarks
        .iter()
        .map(|location| {
            let title = location.dock_bookmark_label();
            let lower = title.to_lowercase();
            *title_counts.entry(lower.clone()).or_insert(0) += 1;
            (title, lower)
        })
        .collect();

    for qa in quick_access {
        items.push(dock_bookmark_item(
            qa.kind.label(),
            qa.kind.dock_id(),
            Location::Local(qa.path.clone()),
        ));
    }

    if !quick_access.is_empty() && !bookmarks.is_empty() {
        items.push(MenuItem::separator().dock());
    }

    for (idx, (location, (base_title, lower))) in bookmarks.iter().zip(bookmark_titles).enumerate()
    {
        let count = title_counts.get(&lower).copied().unwrap_or(0);
        let display_title = if count > 1 {
            location.dock_bookmark_disambiguated_label(home_dir)
        } else {
            base_title
        };
        items.push(dock_bookmark_item(
            display_title,
            format!("dock-bookmark-{idx}"),
            location.clone(),
        ));
    }

    items
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;
    use std::path::PathBuf;

    use rune::MenuLocation;

    use super::*;

    fn sample_quick_access() -> Vec<QuickAccessItem> {
        vec![
            QuickAccessItem {
                kind: QuickAccessKind::Home,
                path: PathBuf::from("/Users/demo"),
            },
            QuickAccessItem {
                kind: QuickAccessKind::Desktop,
                path: PathBuf::from("/Users/demo/Desktop"),
            },
            QuickAccessItem {
                kind: QuickAccessKind::Documents,
                path: PathBuf::from("/Users/demo/Documents"),
            },
            QuickAccessItem {
                kind: QuickAccessKind::Downloads,
                path: PathBuf::from("/Users/demo/Downloads"),
            },
            QuickAccessItem {
                kind: QuickAccessKind::Applications,
                path: PathBuf::from("/Applications"),
            },
            QuickAccessItem {
                kind: QuickAccessKind::Volumes,
                path: PathBuf::from("/Volumes"),
            },
        ]
    }

    #[test]
    fn menu_items_attach_expected_keys_first_shortcuts() {
        use crate::editor::KnownEditor;
        use crate::terminal::KnownTerminal;

        let default_term = TerminalPreference::default();
        let items = build_native_menu_items_with_quick_access(
            Some(Path::new("/Users/demo")),
            &sample_quick_access(),
            &[],
            &default_term,
            None,
        );

        let expected_shortcuts = [
            ("file-new-window", "File", "super+n"),
            ("file-new-folder", "File", "shift+super+n"),
            ("file-new-file", "File", "alt+super+n"),
            ("file-open-in-editor", "File", "f4"),
            ("file-open-in-terminal", "File", "ctrl+super+t"),
            ("file-reveal-in-finder", "File", "alt+super+r"),
            ("edit-copy-path", "Edit", "alt+super+c"),
            ("view-quick-filter", "View", "super+f"),
            ("view-toggle-hidden", "View", "shift+super+period"),
            ("view-toggle-preview-wrap", "View", "alt+z"),
            ("view-calculate-folder-size", "View", "ctrl+super+s"),
            ("view-swap-panes", "View", "super+u"),
            ("view-match-opposite-pane", "View", "shift+super+u"),
            ("go-back", "Go", "super+bracketleft"),
            ("go-forward", "Go", "super+bracketright"),
            ("go-bookmarks", "Go", "super+b"),
            ("go-connect-server", "Go", "super+k"),
            ("go-toggle-bookmark", "Go", "super+d"),
            ("go-home", "Go", "shift+super+h"),
            ("go-desktop", "Go", "shift+super+d"),
            ("go-documents", "Go", "shift+super+o"),
            ("go-downloads", "Go", "alt+super+l"),
            ("go-applications", "Go", "shift+super+a"),
        ];

        for (id, menu_name, expected) in expected_shortcuts {
            let item = items
                .iter()
                .find(|i| i.item_id() == id)
                .unwrap_or_else(|| panic!("missing menu item {id}"));
            assert_eq!(item.location(), &MenuLocation::Named(menu_name.to_owned()));
            assert_eq!(
                item.key_equivalent_shortcut()
                    .map(ToString::to_string)
                    .as_deref(),
                Some(expected)
            );
            assert!(item.is_keys_first());
            if id == "file-open-in-editor" {
                assert_eq!(item.title(), "Open in Editor…");
            } else if id == "file-new-file" {
                assert_eq!(item.title(), "New File");
            } else if id == "file-open-in-terminal" {
                assert_eq!(item.title(), "Open in Terminal");
            } else if id == "file-reveal-in-finder" {
                assert_eq!(item.title(), "Reveal in Finder");
            } else if id == "edit-copy-path" {
                assert_eq!(item.title(), "Copy Path");
            } else if id == "view-calculate-folder-size" {
                assert_eq!(item.title(), "Calculate Folder Size");
            } else if id == "view-swap-panes" {
                assert_eq!(item.title(), "Swap Panes");
            } else if id == "view-match-opposite-pane" {
                assert_eq!(item.title(), "Match Opposite Pane");
            }
        }

        let view_items: Vec<_> = items
            .iter()
            .filter(|i| i.location() == &MenuLocation::Named("View".to_owned()))
            .collect();
        let swap_pos = view_items
            .iter()
            .position(|i| i.item_id() == "view-swap-panes")
            .expect("view-swap-panes in View menu");
        assert!(swap_pos > 0 && view_items[swap_pos - 1].is_separator());
        assert_eq!(
            view_items[swap_pos + 1].item_id(),
            "view-match-opposite-pane"
        );

        let app_picker = items
            .iter()
            .find(|i| i.item_id() == "app-terminal-picker")
            .expect("app-terminal-picker item");
        assert_eq!(app_picker.location(), &MenuLocation::App);
        assert_eq!(app_picker.title(), "Terminal App…");

        let editor_picker = items
            .iter()
            .find(|i| i.item_id() == "app-editor-picker")
            .expect("app-editor-picker item");
        assert_eq!(editor_picker.location(), &MenuLocation::App);
        assert_eq!(editor_picker.title(), "Editor App…");

        for (id, expected_title) in [("file-compress", "Compress"), ("file-extract", "Extract")] {
            let item = items
                .iter()
                .find(|i| i.item_id() == id)
                .unwrap_or_else(|| panic!("missing menu item {id}"));
            assert_eq!(item.location(), &MenuLocation::Named("File".to_owned()));
            assert_eq!(item.title(), expected_title);
            assert!(
                item.key_equivalent_shortcut().is_none(),
                "{id} should not bind a conflicting global shortcut"
            );
        }

        // Dynamic terminal and editor titles update cleanly when configured to other apps.
        let ghostty = TerminalPreference::Known(KnownTerminal::Ghostty);
        let zed = EditorPreference::Known(KnownEditor::Zed);
        let configured_items = build_native_menu_items_with_quick_access(
            Some(Path::new("/Users/demo")),
            &sample_quick_access(),
            &[],
            &ghostty,
            Some(&zed),
        );
        let ghostty_open = configured_items
            .iter()
            .find(|i| i.item_id() == "file-open-in-terminal")
            .expect("ghostty open item");
        assert_eq!(ghostty_open.title(), "Open in Ghostty");
        let zed_open = configured_items
            .iter()
            .find(|i| i.item_id() == "file-open-in-editor")
            .expect("zed open item");
        assert_eq!(zed_open.title(), "Open in Zed");

        assert_eq!(
            items.iter().filter(|i| i.is_about()).count(),
            1,
            "exactly one custom About item must be present"
        );
    }

    #[test]
    fn dock_menu_omits_separator_when_user_bookmarks_are_empty() {
        let items = build_native_menu_items_with_quick_access(
            Some(Path::new("/Users/demo")),
            &sample_quick_access(),
            &[],
            &TerminalPreference::default(),
            None,
        );
        let dock_items: Vec<_> = items
            .iter()
            .filter(|i| i.location() == &MenuLocation::Dock)
            .collect();

        assert_eq!(dock_items.len(), 6);
        assert!(dock_items.iter().all(|i| !i.is_separator()));
        let titles: Vec<_> = dock_items.iter().map(|i| i.title()).collect();
        assert_eq!(
            titles,
            vec![
                "Home",
                "Desktop",
                "Documents",
                "Downloads",
                "Applications",
                "Volumes"
            ]
        );
    }

    #[test]
    fn dock_menu_includes_separator_unique_ids_and_disambiguates_duplicate_titles() {
        use crate::location::SshTarget;

        let prod = SshTarget::new("prod-web");
        let bookmarks = vec![
            Location::local("/Users/demo/Projects/zeropane"),
            Location::local("/Users/demo/Work/docs"),
            Location::local("/Users/demo/Personal/docs"),
            Location::local("/Users/demo/Archive/Desktop"),
            Location::ssh(prod.clone(), "/var/www/app"),
            Location::ssh(prod.clone(), "/srv/api/logs"),
            Location::ssh(prod.clone(), "/var/backup/logs"),
            Location::ssh(SshTarget::new("gc-ts"), "/"),
        ];
        let items = build_native_menu_items_with_quick_access(
            Some(Path::new("/Users/demo")),
            &sample_quick_access(),
            &bookmarks,
            &TerminalPreference::default(),
            None,
        );

        // Verify global ID uniqueness across all non-separator items (menu bar + Dock).
        let mut seen_ids = HashSet::new();
        for item in &items {
            if !item.is_separator() {
                assert!(
                    seen_ids.insert(item.item_id()),
                    "duplicate menu item id: {}",
                    item.item_id()
                );
            }
        }

        let dock_items: Vec<_> = items
            .iter()
            .filter(|i| i.location() == &MenuLocation::Dock)
            .collect();
        // 6 Quick Access + 1 separator + 8 user bookmarks.
        assert_eq!(dock_items.len(), 15);
        assert!(dock_items[6].is_separator());

        let bookmark_entries: Vec<_> = dock_items[7..]
            .iter()
            .map(|i| (i.item_id(), i.title()))
            .collect();
        assert_eq!(
            bookmark_entries,
            vec![
                ("dock-bookmark-0", "zeropane"),
                ("dock-bookmark-1", "~/Work/docs"),
                ("dock-bookmark-2", "~/Personal/docs"),
                ("dock-bookmark-3", "~/Archive/Desktop"),
                ("dock-bookmark-4", "app (SSH: prod-web)"),
                ("dock-bookmark-5", "SSH: prod-web:/srv/api/logs"),
                ("dock-bookmark-6", "SSH: prod-web:/var/backup/logs"),
                ("dock-bookmark-7", "gc-ts (/)"),
            ]
        );
    }
}
