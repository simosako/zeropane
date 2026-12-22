use std::collections::HashMap;
use std::path::{Path, PathBuf};

use rune::{MenuItem, Shortcut};

use crate::app::{AppState, QuickAccessItem, QuickAccessKind};
use crate::terminal::TerminalPreference;
use crate::{branding, fs};

/// Builds a menu item in a named top-level menu with an optional `keys_first` macOS key equivalent.
#[must_use]
pub fn menu_item_with_shortcut(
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

/// Builds the complete custom native menu snapshot (macOS menu bar + Dock bookmarks menu)
/// by resolving currently available Quick Access directories on disk.
#[must_use]
pub fn build_native_menu_items(
    home_dir: Option<&Path>,
    bookmarks: &[PathBuf],
    terminal_app: &TerminalPreference,
) -> Vec<MenuItem<AppState>> {
    let quick_access = QuickAccessKind::available_items(home_dir);
    build_native_menu_items_with_quick_access(home_dir, &quick_access, bookmarks, terminal_app)
}

/// Builds the complete custom native menu snapshot from an explicit Quick Access list and user
/// bookmarks slice (separated for deterministic unit testing).
#[must_use]
pub fn build_native_menu_items_with_quick_access(
    home_dir: Option<&Path>,
    quick_access: &[QuickAccessItem],
    bookmarks: &[PathBuf],
    terminal_app: &TerminalPreference,
) -> Vec<MenuItem<AppState>> {
    let mut items = Vec::with_capacity(17 + quick_access.len() + bookmarks.len() + 1);

    // Application menu (custom About replacement + on-demand Terminal App selector).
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
    items.push(MenuItem::separator().menu("File"));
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
        "Toggle Bookmark",
        "go-toggle-bookmark",
        "Go",
        "cmd+d",
        |state, tx| {
            let _ = state.toggle_bookmark_active(tx);
            tx.instant();
        },
    ));
    items.push(menu_item_with_shortcut(
        "Home",
        "go-home",
        "Go",
        "cmd+shift+h",
        |state, tx| {
            let _ = state.jump_quick_access(QuickAccessKind::Home, tx);
            tx.instant();
        },
    ));
    items.push(menu_item_with_shortcut(
        "Desktop",
        "go-desktop",
        "Go",
        "cmd+shift+d",
        |state, tx| {
            let _ = state.jump_quick_access(QuickAccessKind::Desktop, tx);
            tx.instant();
        },
    ));
    items.push(menu_item_with_shortcut(
        "Documents",
        "go-documents",
        "Go",
        "cmd+shift+o",
        |state, tx| {
            let _ = state.jump_quick_access(QuickAccessKind::Documents, tx);
            tx.instant();
        },
    ));
    items.push(menu_item_with_shortcut(
        "Downloads",
        "go-downloads",
        "Go",
        "cmd+alt+l",
        |state, tx| {
            let _ = state.jump_quick_access(QuickAccessKind::Downloads, tx);
            tx.instant();
        },
    ));
    items.push(menu_item_with_shortcut(
        "Applications",
        "go-applications",
        "Go",
        "cmd+shift+a",
        |state, tx| {
            let _ = state.jump_quick_access(QuickAccessKind::Applications, tx);
            tx.instant();
        },
    ));

    // macOS Dock menu: Quick Access locations + optional separator + user bookmarks.
    let mut title_counts: HashMap<String, usize> =
        HashMap::with_capacity(quick_access.len() + bookmarks.len());
    for qa in quick_access {
        *title_counts
            .entry(qa.kind.label().to_lowercase())
            .or_insert(0) += 1;
    }
    let bookmark_titles: Vec<String> = bookmarks.iter().map(|path| fs::dir_title(path)).collect();
    for title in &bookmark_titles {
        *title_counts.entry(title.to_lowercase()).or_insert(0) += 1;
    }

    for qa in quick_access {
        let target = qa.path.clone();
        items.push(
            MenuItem::with_action(qa.kind.label(), move |state: &mut AppState, tx| {
                let _ = state.open_dock_bookmark(target.clone(), tx);
                tx.instant();
            })
            .id(qa.kind.dock_id())
            .dock(),
        );
    }

    if !quick_access.is_empty() && !bookmarks.is_empty() {
        items.push(MenuItem::separator().dock());
    }

    for (idx, (path, base_title)) in bookmarks.iter().zip(bookmark_titles.iter()).enumerate() {
        let count = title_counts
            .get(&base_title.to_lowercase())
            .copied()
            .unwrap_or(0);
        let display_title = if count > 1 {
            fs::abbreviate_home(path, home_dir)
        } else {
            base_title.clone()
        };
        let target = path.clone();
        items.push(
            MenuItem::with_action(display_title, move |state: &mut AppState, tx| {
                let _ = state.open_dock_bookmark(target.clone(), tx);
                tx.instant();
            })
            .id(format!("dock-bookmark-{idx}"))
            .dock(),
        );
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
        use crate::terminal::KnownTerminal;

        let default_term = TerminalPreference::default();
        let items = build_native_menu_items_with_quick_access(
            Some(Path::new("/Users/demo")),
            &sample_quick_access(),
            &[],
            &default_term,
        );

        let expected_shortcuts = [
            ("file-new-window", "File", "super+n"),
            ("file-new-folder", "File", "shift+super+n"),
            ("file-open-in-terminal", "File", "ctrl+super+t"),
            ("view-quick-filter", "View", "super+f"),
            ("view-toggle-hidden", "View", "shift+super+period"),
            ("view-toggle-preview-wrap", "View", "alt+z"),
            ("go-back", "Go", "super+bracketleft"),
            ("go-forward", "Go", "super+bracketright"),
            ("go-bookmarks", "Go", "super+b"),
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
        }

        let open_term = items
            .iter()
            .find(|i| i.item_id() == "file-open-in-terminal")
            .expect("file-open-in-terminal item");
        assert_eq!(open_term.title(), "Open in Terminal");

        let app_picker = items
            .iter()
            .find(|i| i.item_id() == "app-terminal-picker")
            .expect("app-terminal-picker item");
        assert_eq!(app_picker.location(), &MenuLocation::App);
        assert_eq!(app_picker.title(), "Terminal App…");

        // Dynamic terminal title updates cleanly when configured to another app.
        let ghostty = TerminalPreference::Known(KnownTerminal::Ghostty);
        let ghostty_items = build_native_menu_items_with_quick_access(
            Some(Path::new("/Users/demo")),
            &sample_quick_access(),
            &[],
            &ghostty,
        );
        let ghostty_open = ghostty_items
            .iter()
            .find(|i| i.item_id() == "file-open-in-terminal")
            .expect("ghostty open item");
        assert_eq!(ghostty_open.title(), "Open in Ghostty");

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
        let bookmarks = vec![
            PathBuf::from("/Users/demo/Projects/zeropane"),
            PathBuf::from("/Users/demo/Work/docs"),
            PathBuf::from("/Users/demo/Personal/docs"),
            PathBuf::from("/Users/demo/Archive/Desktop"),
        ];
        let items = build_native_menu_items_with_quick_access(
            Some(Path::new("/Users/demo")),
            &sample_quick_access(),
            &bookmarks,
            &TerminalPreference::default(),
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
        // 6 Quick Access + 1 separator + 4 user bookmarks.
        assert_eq!(dock_items.len(), 11);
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
            ]
        );
    }
}
