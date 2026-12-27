//! Pointer selection, native context menus, type-ahead jump, and global keyboard routing.

use std::time::Instant;

use rune::{ClipboardContent, Key, KeyEvent, PointerPress, PopupItem, PopupMenu, Shortcut, Tx};

use crate::fs::{DirEntry, EntryKind, SortColumn, SortDirection, SortSpec};
use crate::ops::{ConflictResolution, TransferKind};
use crate::pane::{PaneLoadState, PaneSide};

use super::{
    AppState, ClickRecord, DOUBLE_CLICK_WINDOW, MEDIA_SEEK_STEP_SECS, QuickAccessKind,
    TYPE_AHEAD_TIMEOUT, TypeAheadState,
};

pub(super) const CTX_OPEN: &str = "open";
pub(super) const CTX_OPEN_DEFAULT_APP: &str = "open-default-app";
pub(super) const CTX_OPEN_PARENT: &str = "open-parent";
pub(super) const CTX_EXIT_ARCHIVE: &str = "exit-archive";
pub(super) const CTX_QUICK_LOOK: &str = "quick-look";
pub(super) const CTX_RENAME: &str = "rename";
pub(super) const CTX_COPY_OPPOSITE: &str = "copy-opposite";
pub(super) const CTX_MOVE_OPPOSITE: &str = "move-opposite";
pub(super) const CTX_COMPRESS: &str = "compress";
pub(super) const CTX_EXTRACT: &str = "extract";
pub(super) const CTX_COPY_CLIPBOARD: &str = "copy-clipboard";
pub(super) const CTX_COPY_PATH: &str = "copy-path";
pub(super) const CTX_COPY_PANE_PATH: &str = "copy-pane-path";
pub(super) const CTX_REVEAL_IN_FINDER: &str = "reveal-in-finder";
pub(super) const CTX_OPEN_FINDER_PANE: &str = "open-finder-pane";
pub(super) const CTX_TRASH: &str = "trash";
pub(super) const CTX_CLEAR_SELECTION: &str = "clear-selection";
pub(super) const CTX_NEW_FOLDER: &str = "new-folder";
pub(super) const CTX_NEW_FILE: &str = "new-file";
pub(super) const CTX_OPEN_EDITOR_PANE: &str = "open-editor-pane";
pub(super) const CTX_OPEN_EDITOR_ENTRY: &str = "open-editor-entry";
pub(super) const CTX_OPEN_TERMINAL_PANE: &str = "open-terminal-pane";
pub(super) const CTX_OPEN_TERMINAL_ENTRY: &str = "open-terminal-entry";
pub(super) const CTX_CALC_SIZE: &str = "calculate-size";
pub(super) const CTX_CALC_SIZES: &str = "calculate-sizes";
pub(super) const CTX_CALC_FOLDER_SIZE: &str = "calculate-folder-size";
pub(super) const CTX_PASTE_COPY: &str = "paste-copy";
pub(super) const CTX_PASTE_MOVE: &str = "paste-move";
pub(super) const CTX_REFRESH: &str = "refresh";
pub(super) const CTX_TOGGLE_HIDDEN: &str = "toggle-hidden";
pub(super) const CTX_SORT_NAME: &str = "sort-name";
pub(super) const CTX_SORT_SIZE: &str = "sort-size";
pub(super) const CTX_SORT_MODIFIED: &str = "sort-modified";
pub(super) const CTX_SORT_ASC: &str = "sort-asc";
pub(super) const CTX_SORT_DESC: &str = "sort-desc";
pub(super) const CTX_DISCONNECT_SSH: &str = "disconnect-ssh";

impl AppState {
    /// Activates the currently selected row in `side` (enter directory or launch file/`.app` natively).
    pub fn activate_selected(&mut self, side: PaneSide, tx: &mut Tx) -> bool {
        let Some(entry) = self.pane(side).selected_entry().cloned() else {
            return false;
        };

        match entry.kind {
            EntryKind::Parent => self.navigate_parent(side),
            EntryKind::Directory => {
                self.navigate_pane(side, entry.path, None);
                true
            }
            EntryKind::AppBundle | EntryKind::File => {
                if entry.is_remote() {
                    if entry.is_symlink {
                        self.activate_remote_symlink(side, entry, tx);
                        return true;
                    }
                    self.set_active_pane(side);
                    self.open_preview_for_active(tx);
                    return true;
                }
                if entry.is_zip() {
                    self.set_active_pane(side);
                    self.open_preview_for_active(tx);
                    return true;
                }
                let Some(local_path) = entry.as_local_path() else {
                    return false;
                };
                if crate::archive::is_zip_entry(&entry) {
                    return self.enter_zip_archive(side, local_path.to_path_buf(), tx);
                }
                match tx.open_path(local_path) {
                    Ok(()) => {
                        self.status_notice = Some(format!("Opened {}", entry.name));
                    }
                    Err(err) => {
                        self.status_notice = Some(format!("Could not open {}: {err}", entry.name));
                    }
                }
                true
            }
        }
    }

    /// Handles a row click: activates the clicked pane, moves selection, and opens on double-click.
    pub fn click_row(&mut self, side: PaneSide, index: usize, now: Instant, tx: &mut Tx) {
        self.clear_type_ahead();
        self.cancel_path_jump(tx);
        self.cancel_rename(tx);
        self.cancel_new_folder(tx);
        self.cancel_new_file(tx);
        self.set_active_pane(side);
        self.close_empty_filter_bar(side);
        tx.blur();
        self.status_notice = None;

        let is_double_click = self.last_click.is_some_and(|prev| {
            prev.side == side
                && prev.index == index
                && now.saturating_duration_since(prev.at) <= DOUBLE_CLICK_WINDOW
        });

        let selection_changed = self.pane_mut(side).select_index(index);

        if is_double_click {
            self.last_click = None;
            self.activate_selected(side, tx);
        } else {
            self.last_click = Some(ClickRecord {
                side,
                index,
                at: now,
            });
            if selection_changed && self.preview.is_some() && side == self.active {
                self.refresh_preview_for_active(tx);
            }
        }
    }

    /// Handles a `⌘+Click` on a row: activates `side`, toggles `index` in multi-selection without
    /// triggering double-click activation, and updates Quick Look to the focused cursor entry.
    pub fn cmd_click_row(&mut self, side: PaneSide, index: usize, tx: &mut Tx) {
        self.clear_type_ahead();
        self.cancel_path_jump(tx);
        self.cancel_rename(tx);
        self.cancel_new_folder(tx);
        self.cancel_new_file(tx);
        self.set_active_pane(side);
        self.close_empty_filter_bar(side);
        tx.blur();
        self.status_notice = None;
        self.last_click = None;

        if self.pane_mut(side).toggle_selection_at(index) {
            self.sync_active_scroll(tx);
            if self.preview.is_some() && side == self.active {
                self.refresh_preview_for_active(tx);
            }
        }
    }

    /// Handles a `⇧+Click` on a row: activates `side`, selects a contiguous range from the pane's
    /// anchor to `index` inclusively (excluding `..`), and updates Quick Look to the cursor entry.
    pub fn shift_click_row(&mut self, side: PaneSide, index: usize, tx: &mut Tx) {
        self.clear_type_ahead();
        self.cancel_path_jump(tx);
        self.cancel_rename(tx);
        self.cancel_new_folder(tx);
        self.cancel_new_file(tx);
        self.set_active_pane(side);
        self.close_empty_filter_bar(side);
        tx.blur();
        self.status_notice = None;
        self.last_click = None;

        if self.pane_mut(side).select_range_to(index) {
            self.sync_active_scroll(tx);
            if self.preview.is_some() && side == self.active {
                self.refresh_preview_for_active(tx);
            }
        }
    }

    /// Returns `true` when file-mutating actions are allowed (no busy operation, conflict banner,
    /// or permanent-delete confirmation banner).
    #[must_use]
    pub const fn can_mutate(&self) -> bool {
        self.active_op.is_none() && !self.has_modal_banner()
    }

    /// Builds a native macOS context menu for a single non-parent entry row.
    #[must_use]
    pub fn build_entry_context_menu(&self, entry: &DirEntry) -> PopupMenu {
        let can_mutate = self.can_mutate();
        let quick_look_open = self
            .preview
            .as_ref()
            .is_some_and(|preview| preview.source_path == entry.path);
        let quick_look_title = if quick_look_open {
            "Close Quick Look"
        } else {
            "Quick Look"
        };

        let can_transfer_opposite = can_mutate
            && !self.pane(self.active.opposite()).is_zip()
            && !matches!(
                self.pane(self.active.opposite()).load_state,
                PaneLoadState::Error(_)
            );

        if entry.is_zip() {
            let mut menu = PopupMenu::new();
            if entry.kind == EntryKind::Directory {
                menu = menu.item(popup_item(CTX_OPEN, "Open", Some("enter")));
            }
            return menu
                .item(popup_item(CTX_QUICK_LOOK, quick_look_title, Some("space")))
                .separator()
                .item(
                    popup_item(CTX_COPY_OPPOSITE, "Copy to Opposite Pane", Some("f5"))
                        .enabled(can_transfer_opposite),
                )
                .item(popup_item(CTX_COPY_CLIPBOARD, "Copy", Some("cmd+c")))
                .item(popup_item(CTX_COPY_PATH, "Copy Path", Some("alt+cmd+c")))
                .separator()
                .item(popup_item(CTX_REFRESH, "Refresh", Some("cmd+r")))
                .item(popup_item(CTX_EXIT_ARCHIVE, "Exit Archive", None));
        }

        if entry.is_remote() {
            let mut menu = PopupMenu::new();
            if entry.kind == EntryKind::Directory || entry.is_symlink {
                menu = menu.item(popup_item(CTX_OPEN, "Open", Some("enter")));
            }
            return menu
                .item(popup_item(CTX_QUICK_LOOK, quick_look_title, Some("space")))
                .separator()
                .item(popup_item(CTX_RENAME, "Rename", Some("f2")).enabled(can_mutate))
                .item(
                    popup_item(CTX_COPY_OPPOSITE, "Copy to Opposite Pane", Some("f5"))
                        .enabled(can_transfer_opposite),
                )
                .item(
                    popup_item(CTX_MOVE_OPPOSITE, "Move to Opposite Pane", Some("f6"))
                        .enabled(can_transfer_opposite),
                )
                .item(popup_item(CTX_COPY_CLIPBOARD, "Copy", Some("cmd+c")))
                .item(popup_item(CTX_COPY_PATH, "Copy Path", Some("alt+cmd+c")))
                .separator()
                .item(
                    popup_item(CTX_TRASH, "Delete Permanently", Some("cmd+backspace"))
                        .enabled(can_mutate)
                        .destructive(true),
                )
                .separator()
                .item(popup_item(CTX_REFRESH, "Refresh", Some("cmd+r")))
                .item(popup_item(CTX_DISCONNECT_SSH, "Disconnect", None));
        }

        let is_local_zip = crate::archive::is_zip_entry(entry);
        let mut menu = PopupMenu::new().item(popup_item(CTX_OPEN, "Open", Some("enter")));
        if is_local_zip {
            menu = menu.item(popup_item(
                CTX_OPEN_DEFAULT_APP,
                "Open with Default App",
                None,
            ));
        }
        menu = menu.item(popup_item(CTX_QUICK_LOOK, quick_look_title, Some("space")));
        if matches!(entry.kind, EntryKind::File | EntryKind::Directory) {
            menu = menu.item(popup_item(
                CTX_OPEN_EDITOR_ENTRY,
                crate::editor::open_menu_title(self.editor_app.as_ref()),
                Some("f4"),
            ));
        }
        if entry.kind == EntryKind::Directory {
            menu = menu.item(popup_item(
                CTX_OPEN_TERMINAL_ENTRY,
                self.terminal_app.open_menu_title(),
                None,
            ));
        }
        if matches!(entry.kind, EntryKind::Directory | EntryKind::AppBundle) {
            menu = menu.item(popup_item(CTX_CALC_SIZE, "Calculate Size", None));
        }
        let mut menu = menu
            .item(popup_item(
                CTX_REVEAL_IN_FINDER,
                "Reveal in Finder",
                Some("alt+cmd+r"),
            ))
            .separator()
            .item(popup_item(CTX_RENAME, "Rename", Some("f2")).enabled(can_mutate))
            .item(
                popup_item(CTX_COPY_OPPOSITE, "Copy to Opposite Pane", Some("f5"))
                    .enabled(can_transfer_opposite),
            )
            .item(
                popup_item(CTX_MOVE_OPPOSITE, "Move to Opposite Pane", Some("f6"))
                    .enabled(can_transfer_opposite),
            );
        if crate::archive::is_zip_entry(entry) {
            menu = menu.item(popup_item(CTX_EXTRACT, "Extract", None).enabled(can_mutate));
        } else {
            menu = menu.item(
                popup_item(CTX_COMPRESS, format!("Compress \"{}\"", entry.name), None)
                    .enabled(can_mutate),
            );
        }
        menu.item(popup_item(CTX_COPY_CLIPBOARD, "Copy", Some("cmd+c")))
            .item(popup_item(CTX_COPY_PATH, "Copy Path", Some("alt+cmd+c")))
            .separator()
            .item(
                popup_item(CTX_TRASH, "Move to Trash", Some("cmd+backspace"))
                    .enabled(can_mutate)
                    .destructive(true),
            )
    }

    /// Builds a native macOS context menu for an active multi-selection of `count` entries.
    #[must_use]
    pub fn build_batch_context_menu(&self, count: usize) -> PopupMenu {
        let can_mutate = self.can_mutate();
        let can_transfer_opposite = can_mutate
            && !self.pane(self.active.opposite()).is_zip()
            && !matches!(
                self.pane(self.active.opposite()).load_state,
                PaneLoadState::Error(_)
            );

        if self.active_pane().is_zip() {
            return PopupMenu::new()
                .item(
                    popup_item(
                        CTX_COPY_OPPOSITE,
                        format!("Copy {count} Items to Opposite Pane"),
                        Some("f5"),
                    )
                    .enabled(can_transfer_opposite),
                )
                .item(popup_item(
                    CTX_COPY_CLIPBOARD,
                    format!("Copy {count} Items"),
                    Some("cmd+c"),
                ))
                .item(popup_item(
                    CTX_COPY_PATH,
                    format!("Copy {count} Paths"),
                    Some("alt+cmd+c"),
                ))
                .separator()
                .item(popup_item(
                    CTX_CLEAR_SELECTION,
                    "Clear Selection",
                    Some("escape"),
                ))
                .separator()
                .item(popup_item(CTX_REFRESH, "Refresh", Some("cmd+r")))
                .item(popup_item(CTX_EXIT_ARCHIVE, "Exit Archive", None));
        }

        if self.active_pane().is_remote() {
            return PopupMenu::new()
                .item(
                    popup_item(
                        CTX_COPY_OPPOSITE,
                        format!("Copy {count} Items to Opposite Pane"),
                        Some("f5"),
                    )
                    .enabled(can_transfer_opposite),
                )
                .item(
                    popup_item(
                        CTX_MOVE_OPPOSITE,
                        format!("Move {count} Items to Opposite Pane"),
                        Some("f6"),
                    )
                    .enabled(can_transfer_opposite),
                )
                .item(popup_item(
                    CTX_COPY_CLIPBOARD,
                    format!("Copy {count} Items"),
                    Some("cmd+c"),
                ))
                .item(popup_item(
                    CTX_COPY_PATH,
                    format!("Copy {count} Paths"),
                    Some("alt+cmd+c"),
                ))
                .separator()
                .item(
                    popup_item(
                        CTX_TRASH,
                        format!("Delete {count} Items Permanently"),
                        Some("cmd+backspace"),
                    )
                    .enabled(can_mutate)
                    .destructive(true),
                )
                .separator()
                .item(popup_item(
                    CTX_CLEAR_SELECTION,
                    "Clear Selection",
                    Some("escape"),
                ))
                .separator()
                .item(popup_item(CTX_DISCONNECT_SSH, "Disconnect", None));
        }

        let has_editor_target = self
            .active_pane()
            .action_target_entries()
            .any(|entry| matches!(entry.kind, EntryKind::File | EntryKind::Directory));
        let has_dir_or_app = self
            .active_pane()
            .action_target_entries()
            .any(|entry| matches!(entry.kind, EntryKind::Directory | EntryKind::AppBundle));
        let mut menu = PopupMenu::new();
        if has_editor_target {
            menu = menu.item(popup_item(
                CTX_OPEN_EDITOR_ENTRY,
                crate::editor::open_items_menu_title(self.editor_app.as_ref(), count),
                Some("f4"),
            ));
        }
        menu = menu.item(popup_item(
            CTX_REVEAL_IN_FINDER,
            "Reveal in Finder",
            Some("alt+cmd+r"),
        ));
        if has_dir_or_app {
            menu = menu.item(popup_item(CTX_CALC_SIZES, "Calculate Sizes", None));
        }
        menu.separator()
            .item(
                popup_item(
                    CTX_COPY_OPPOSITE,
                    format!("Copy {count} Items to Opposite Pane"),
                    Some("f5"),
                )
                .enabled(can_transfer_opposite),
            )
            .item(
                popup_item(
                    CTX_MOVE_OPPOSITE,
                    format!("Move {count} Items to Opposite Pane"),
                    Some("f6"),
                )
                .enabled(can_transfer_opposite),
            )
            .item(
                popup_item(CTX_COMPRESS, format!("Compress {count} Items"), None)
                    .enabled(can_mutate),
            )
            .item(popup_item(
                CTX_COPY_CLIPBOARD,
                format!("Copy {count} Items"),
                Some("cmd+c"),
            ))
            .item(popup_item(
                CTX_COPY_PATH,
                format!("Copy {count} Paths"),
                Some("alt+cmd+c"),
            ))
            .separator()
            .item(
                popup_item(
                    CTX_TRASH,
                    format!("Move {count} Items to Trash"),
                    Some("cmd+backspace"),
                )
                .enabled(can_mutate)
                .destructive(true),
            )
            .separator()
            .item(popup_item(
                CTX_CLEAR_SELECTION,
                "Clear Selection",
                Some("escape"),
            ))
    }

    /// Builds a minimal safe context menu for the synthetic `..` parent directory row.
    #[must_use]
    pub fn build_parent_context_menu(&self, side: PaneSide) -> PopupMenu {
        let can_create =
            self.can_mutate() && !matches!(self.pane(side).load_state, PaneLoadState::Error(_));
        if let Some(zip_cwd) = self.pane(side).cwd.as_zip() {
            let mut menu = PopupMenu::new();
            if zip_cwd.is_root() {
                menu = menu.item(popup_item(CTX_EXIT_ARCHIVE, "Exit Archive", Some("enter")));
            } else {
                menu = menu
                    .item(popup_item(
                        CTX_OPEN_PARENT,
                        "Open Parent Folder",
                        Some("enter"),
                    ))
                    .item(popup_item(CTX_EXIT_ARCHIVE, "Exit Archive", None));
            }
            return menu
                .separator()
                .item(popup_item(CTX_REFRESH, "Refresh", Some("cmd+r")));
        }
        if self.pane(side).is_remote() {
            return PopupMenu::new()
                .item(popup_item(
                    CTX_OPEN_PARENT,
                    "Open Parent Folder",
                    Some("enter"),
                ))
                .separator()
                .item(
                    popup_item(CTX_NEW_FOLDER, "New Folder…", Some("cmd+shift+n"))
                        .enabled(can_create),
                )
                .item(popup_item(CTX_NEW_FILE, "New File…", Some("alt+cmd+n")).enabled(can_create))
                .item(popup_item(CTX_REFRESH, "Refresh", Some("cmd+r")))
                .item(popup_item(CTX_DISCONNECT_SSH, "Disconnect", None));
        }
        PopupMenu::new()
            .item(popup_item(
                CTX_OPEN_PARENT,
                "Open Parent Folder",
                Some("enter"),
            ))
            .separator()
            .item(
                popup_item(CTX_NEW_FOLDER, "New Folder…", Some("cmd+shift+n")).enabled(can_create),
            )
            .item(popup_item(CTX_NEW_FILE, "New File…", Some("alt+cmd+n")).enabled(can_create))
            .item(popup_item(CTX_REFRESH, "Refresh", Some("cmd+r")))
    }

    /// Builds a native macOS context menu for empty pane background space.
    #[cfg(test)]
    #[must_use]
    pub fn build_pane_context_menu(
        &self,
        side: PaneSide,
        clipboard_file_count: usize,
    ) -> PopupMenu {
        let allows_move = clipboard_file_count > 0
            && self
                .internal_clipboard
                .as_ref()
                .is_none_or(crate::app::InternalClipboard::supports_move);
        self.build_pane_context_menu_with_clipboard(side, clipboard_file_count, allows_move)
    }

    /// Builds a native macOS context menu for empty pane background space with explicit clipboard
    /// paste-move capability (disabled when the clipboard holds read-only `.zip` entries).
    #[must_use]
    pub fn build_pane_context_menu_with_clipboard(
        &self,
        side: PaneSide,
        clipboard_file_count: usize,
        clipboard_allows_move: bool,
    ) -> PopupMenu {
        let sort = self.pane(side).sort;
        let sort_submenu = PopupMenu::new()
            .item(PopupItem::new(CTX_SORT_NAME, "Name").checked(sort.column == SortColumn::Name))
            .item(PopupItem::new(CTX_SORT_SIZE, "Size").checked(sort.column == SortColumn::Size))
            .item(
                PopupItem::new(CTX_SORT_MODIFIED, "Date Modified")
                    .checked(sort.column == SortColumn::Modified),
            )
            .separator()
            .item(
                PopupItem::new(CTX_SORT_ASC, "Ascending")
                    .checked(sort.direction == SortDirection::Ascending),
            )
            .item(
                PopupItem::new(CTX_SORT_DESC, "Descending")
                    .checked(sort.direction == SortDirection::Descending),
            );

        let readable = !matches!(self.pane(side).load_state, PaneLoadState::Error(_));
        let can_mutate = self.can_mutate();
        let can_create = can_mutate && readable;
        let can_paste = can_create && clipboard_file_count > 0;
        let can_paste_move = can_paste && clipboard_allows_move;
        let (paste_title, move_here_title) = match clipboard_file_count {
            0 => ("Paste".to_owned(), "Move Items Here".to_owned()),
            1 => ("Paste Item".to_owned(), "Move Item Here".to_owned()),
            n => (format!("Paste {n} Items"), format!("Move {n} Items Here")),
        };

        if self.pane(side).is_zip() {
            return PopupMenu::new()
                .item(popup_item(CTX_COPY_PANE_PATH, "Copy Folder Path", None))
                .separator()
                .item(popup_item(CTX_REFRESH, "Refresh", Some("cmd+r")))
                .item(
                    popup_item(CTX_TOGGLE_HIDDEN, "Show Hidden Files", Some("cmd+shift+."))
                        .checked(self.show_hidden),
                )
                .submenu("Sort By", sort_submenu)
                .separator()
                .item(popup_item(CTX_EXIT_ARCHIVE, "Exit Archive", None));
        }

        if self.pane(side).is_remote() {
            return PopupMenu::new()
                .item(
                    popup_item(CTX_NEW_FOLDER, "New Folder…", Some("cmd+shift+n"))
                        .enabled(can_create),
                )
                .item(popup_item(CTX_NEW_FILE, "New File…", Some("alt+cmd+n")).enabled(can_create))
                .item(popup_item(CTX_COPY_PANE_PATH, "Copy Folder Path", None))
                .separator()
                .item(popup_item(CTX_PASTE_COPY, paste_title, Some("cmd+v")).enabled(can_paste))
                .item(
                    popup_item(CTX_PASTE_MOVE, move_here_title, Some("alt+cmd+v"))
                        .enabled(can_paste_move),
                )
                .separator()
                .item(popup_item(CTX_REFRESH, "Refresh", Some("cmd+r")))
                .item(
                    popup_item(CTX_TOGGLE_HIDDEN, "Show Hidden Files", Some("cmd+shift+."))
                        .checked(self.show_hidden),
                )
                .submenu("Sort By", sort_submenu)
                .separator()
                .item(popup_item(CTX_DISCONNECT_SSH, "Disconnect", None));
        }

        PopupMenu::new()
            .item(
                popup_item(CTX_NEW_FOLDER, "New Folder…", Some("cmd+shift+n")).enabled(can_create),
            )
            .item(popup_item(CTX_NEW_FILE, "New File…", Some("alt+cmd+n")).enabled(can_create))
            .item(
                popup_item(
                    CTX_OPEN_EDITOR_PANE,
                    crate::editor::open_menu_title(self.editor_app.as_ref()),
                    None,
                )
                .enabled(readable),
            )
            .item(
                popup_item(
                    CTX_OPEN_TERMINAL_PANE,
                    self.terminal_app.open_menu_title(),
                    Some("ctrl+cmd+t"),
                )
                .enabled(readable),
            )
            .item(popup_item(CTX_OPEN_FINDER_PANE, "Open in Finder", None).enabled(readable))
            .item(popup_item(CTX_COPY_PANE_PATH, "Copy Folder Path", None))
            .item(
                popup_item(
                    CTX_CALC_FOLDER_SIZE,
                    "Calculate Folder Size",
                    Some("ctrl+cmd+s"),
                )
                .enabled(readable),
            )
            .separator()
            .item(popup_item(CTX_PASTE_COPY, paste_title, Some("cmd+v")).enabled(can_paste))
            .item(
                popup_item(CTX_PASTE_MOVE, move_here_title, Some("alt+cmd+v"))
                    .enabled(can_paste_move),
            )
            .separator()
            .item(popup_item(CTX_REFRESH, "Refresh", Some("cmd+r")))
            .item(
                popup_item(CTX_TOGGLE_HIDDEN, "Show Hidden Files", Some("cmd+shift+."))
                    .checked(self.show_hidden),
            )
            .submenu("Sort By", sort_submenu)
    }

    /// Handles a right-click / `⌃+Click` on entry row `index` in `side` using Finder-familiar
    /// selection preservation and opens the appropriate native macOS context menu.
    pub fn open_row_context_menu(
        &mut self,
        side: PaneSide,
        index: usize,
        press: PointerPress,
        tx: &mut Tx,
    ) {
        self.dismiss_inline_editors(tx);
        self.dismiss_popovers();
        self.set_active_pane(side);
        self.last_click = None;

        let Some(entry) = self.pane(side).entries.get(index).cloned() else {
            self.open_pane_context_menu(side, press, tx);
            return;
        };

        let multi_count = self.pane(side).action_target_count();
        let menu = if entry.kind == EntryKind::Parent {
            let changed = self.pane_mut(side).select_index(index);
            if changed && self.preview.is_some() {
                self.refresh_preview_for_active(tx);
            }
            self.build_parent_context_menu(side)
        } else if self.pane(side).is_multi_selected(index) && multi_count >= 2 {
            self.build_batch_context_menu(multi_count)
        } else {
            let changed = self.pane_mut(side).select_index(index);
            if changed && self.preview.is_some() {
                self.refresh_preview_for_active(tx);
            }
            self.build_entry_context_menu(&entry)
        };

        tx.popup_menu(menu, press, move |s: &mut AppState, picked, tx: &mut Tx| {
            if let Some(action_id) = picked {
                s.handle_context_menu_action(side, action_id, tx);
            }
        });
    }

    /// Handles a right-click / `⌃+Click` on empty pane space in `side`, inspecting the macOS
    /// clipboard on demand (no background polling) before presenting the pane context menu.
    pub fn open_pane_context_menu(&mut self, side: PaneSide, press: PointerPress, tx: &mut Tx) {
        self.dismiss_inline_editors(tx);
        self.dismiss_popovers();
        self.set_active_pane(side);
        self.last_click = None;

        tx.read_clipboard(
            move |state: &mut AppState, content: &ClipboardContent, tx: &mut Tx| {
                let (clipboard_file_count, clipboard_allows_move) = if !content.files().is_empty() {
                    (content.files().len(), true)
                } else if let Some(clip) = state.internal_clipboard.as_ref() {
                    (clip.len(), clip.supports_move())
                } else {
                    (0, false)
                };
                let menu = state.build_pane_context_menu_with_clipboard(
                    side,
                    clipboard_file_count,
                    clipboard_allows_move,
                );
                tx.popup_menu(menu, press, move |s: &mut AppState, picked, tx: &mut Tx| {
                    if let Some(action_id) = picked {
                        s.handle_context_menu_action(side, action_id, tx);
                    }
                });
            },
        );
    }

    /// Dispatches a picked native context menu action ID against `side`.
    pub fn handle_context_menu_action(&mut self, side: PaneSide, action_id: &str, tx: &mut Tx) {
        self.set_active_pane(side);
        match action_id {
            CTX_OPEN => {
                let _ = self.activate_selected(side, tx);
            }
            CTX_OPEN_DEFAULT_APP => {
                if let Some(entry) = self.pane(side).selected_entry().cloned()
                    && let Some(local_path) = entry.as_local_path()
                {
                    match tx.open_path(local_path) {
                        Ok(()) => {
                            self.status_notice = Some(format!("Opened {}", entry.name));
                        }
                        Err(err) => {
                            self.status_notice =
                                Some(format!("Could not open {}: {err}", entry.name));
                        }
                    }
                }
            }
            CTX_OPEN_PARENT => {
                let _ = self.navigate_parent(side);
            }
            CTX_EXIT_ARCHIVE => {
                if let Some(zip_cwd) = self.pane(side).cwd.as_zip().cloned() {
                    let parent_dir = zip_cwd.archive_parent_dir();
                    let archive_name = zip_cwd
                        .archive
                        .file_name()
                        .map(|name| name.to_string_lossy().into_owned());
                    self.navigate_pane(
                        side,
                        crate::location::Location::Local(parent_dir),
                        archive_name,
                    );
                }
            }
            CTX_QUICK_LOOK => {
                self.toggle_preview(tx);
            }
            CTX_RENAME => {
                let _ = self.start_rename(tx);
            }
            CTX_COPY_OPPOSITE => {
                self.trigger_cross_pane_transfer(TransferKind::Copy, tx);
            }
            CTX_MOVE_OPPOSITE => {
                self.trigger_cross_pane_transfer(TransferKind::Move, tx);
            }
            CTX_COMPRESS => {
                self.trigger_compress_selected(tx);
            }
            CTX_EXTRACT => {
                self.trigger_extract_selected(tx);
            }
            CTX_COPY_CLIPBOARD => {
                self.copy_selected_to_clipboard(tx);
            }
            CTX_COPY_PATH => {
                let _ = self.copy_selected_paths_to_clipboard(tx);
            }
            CTX_COPY_PANE_PATH => {
                let _ = self.copy_pane_path_to_clipboard(side, tx);
            }
            CTX_REVEAL_IN_FINDER => {
                let _ = self.reveal_pane_selection_in_finder(side, tx);
            }
            CTX_OPEN_FINDER_PANE => {
                let _ = self.open_pane_in_finder(side, tx);
            }
            CTX_TRASH => {
                self.trigger_trash_selected(tx);
            }
            CTX_CLEAR_SELECTION => {
                if self.pane_mut(side).clear_selection() {
                    self.status_notice = None;
                }
            }
            CTX_NEW_FOLDER => {
                let _ = self.start_new_folder(tx);
            }
            CTX_NEW_FILE => {
                let _ = self.start_new_file(tx);
            }
            CTX_OPEN_EDITOR_PANE => {
                let _ = self.open_pane_in_editor(side, tx);
            }
            CTX_OPEN_EDITOR_ENTRY => {
                let _ = self.open_pane_selection_in_editor(side, tx);
            }
            CTX_OPEN_TERMINAL_PANE => {
                let _ = self.open_pane_in_terminal(side, tx);
            }
            CTX_OPEN_TERMINAL_ENTRY => {
                if let Some(entry) = self.pane(side).selected_entry().cloned()
                    && entry.kind == EntryKind::Directory
                {
                    if let Some(local_path) = entry.as_local_path() {
                        let _ = self.open_directory_in_terminal(local_path.to_path_buf(), tx);
                    } else {
                        self.status_notice =
                            Some("Open in Terminal is only available for local folders".to_owned());
                    }
                }
            }
            CTX_CALC_SIZE | CTX_CALC_SIZES => {
                let _ = self.calculate_selected_dir_sizes(side, tx);
            }
            CTX_CALC_FOLDER_SIZE => {
                let _ = self.calculate_pane_size(side, tx);
            }
            CTX_PASTE_COPY => {
                self.paste_from_clipboard(TransferKind::Copy, tx);
            }
            CTX_PASTE_MOVE => {
                self.paste_from_clipboard(TransferKind::Move, tx);
            }
            CTX_REFRESH => {
                self.refresh_active_pane(tx);
            }
            CTX_TOGGLE_HIDDEN => {
                self.toggle_show_hidden(tx);
            }
            CTX_SORT_NAME => {
                self.select_sort_column_for_menu(side, SortColumn::Name, tx);
            }
            CTX_SORT_SIZE => {
                self.select_sort_column_for_menu(side, SortColumn::Size, tx);
            }
            CTX_SORT_MODIFIED => {
                self.select_sort_column_for_menu(side, SortColumn::Modified, tx);
            }
            CTX_SORT_ASC => {
                let col = self.pane(side).sort.column;
                self.set_pane_sort(side, SortSpec::new(col, SortDirection::Ascending), tx);
            }
            CTX_SORT_DESC => {
                let col = self.pane(side).sort.column;
                self.set_pane_sort(side, SortSpec::new(col, SortDirection::Descending), tx);
            }
            CTX_DISCONNECT_SSH => {
                if let Some(target) = self.pane(side).ssh_target().cloned() {
                    let _ = self.disconnect_ssh_target(&target, tx);
                }
            }
            _ => {}
        }
    }

    /// Extends or contracts contiguous multi-selection upward by one row (`⇧↑`).
    pub fn extend_selection_up(&mut self, tx: &mut Tx) {
        self.clear_type_ahead();
        self.status_notice = None;
        if self.active_pane_mut().extend_selection_up() {
            self.sync_active_scroll(tx);
            if self.preview.is_some() {
                self.refresh_preview_for_active(tx);
            }
        }
    }

    /// Extends or contracts contiguous multi-selection downward by one row (`⇧↓`).
    pub fn extend_selection_down(&mut self, tx: &mut Tx) {
        self.clear_type_ahead();
        self.status_notice = None;
        if self.active_pane_mut().extend_selection_down() {
            self.sync_active_scroll(tx);
            if self.preview.is_some() {
                self.refresh_preview_for_active(tx);
            }
        }
    }

    /// Selects all visible non-parent entries in the active pane (`⌘A`).
    pub fn select_all_active(&mut self, tx: &mut Tx) {
        self.clear_type_ahead();
        self.status_notice = None;
        let prev_selected = self.active_pane().selected;
        if self.active_pane_mut().select_all() && self.active_pane().selected != prev_selected {
            self.sync_active_scroll(tx);
            if self.preview.is_some() {
                self.refresh_preview_for_active(tx);
            }
        }
    }

    /// Scrolls the active pane's viewport if keyboard navigation moved selection off-screen.
    pub fn sync_active_scroll(&mut self, tx: &mut Tx) {
        let side = self.active;
        if let Some(target_y) = self.pane(side).target_scroll_for_selection() {
            self.pane(side).set_scroll_y(target_y);
            tx.scroll_to_y(side.scroll_key(), target_y);
        }
    }

    /// Clears any active type-ahead filename query buffer.
    pub fn clear_type_ahead(&mut self) {
        self.type_ahead = None;
    }

    /// Processes a printable type-ahead keystroke at timestamp `now` without using any background timer.
    ///
    /// Lazily resets the buffer when more than [`TYPE_AHEAD_TIMEOUT`] has elapsed since the previous
    /// keystroke, matches filenames case-insensitively by prefix (skipping `..`), cycles through
    /// entries on repeated single-character presses when no doubled-prefix match exists, scrolls the
    /// newly selected row into view, and refreshes an open Quick Look preview.
    pub fn handle_type_ahead_at(&mut self, text: &str, now: Instant, tx: &mut Tx) -> bool {
        if text.is_empty() || text == " " || text.chars().any(char::is_control) {
            return false;
        }

        let input_lower = text.to_lowercase();
        let active_query = self.type_ahead.take().and_then(|state| {
            (now.saturating_duration_since(state.last_key_at) <= TYPE_AHEAD_TIMEOUT)
                .then_some(state.query)
        });

        let prev_selected = self.active_pane().selected;
        let next_query = if let Some(mut query) = active_query {
            let is_repeated_single = query.chars().count() == 1 && query == input_lower;
            if is_repeated_single {
                let doubled = format!("{query}{input_lower}");
                if self.active_pane_mut().select_by_prefix(&doubled) {
                    doubled
                } else {
                    let _ = self.active_pane_mut().cycle_by_char(&input_lower);
                    query
                }
            } else {
                query.push_str(&input_lower);
                let _ = self.active_pane_mut().select_by_prefix(&query);
                query
            }
        } else {
            let _ = self.active_pane_mut().select_by_prefix(&input_lower);
            input_lower
        };

        self.type_ahead = Some(TypeAheadState {
            query: next_query,
            last_key_at: now,
        });

        if self.active_pane().selected != prev_selected {
            self.sync_active_scroll(tx);
            if self.preview.is_some() {
                self.refresh_preview_for_active(tx);
            }
        }

        true
    }

    fn finish_cursor_move(&mut self, moved: bool, tx: &mut Tx) {
        if moved {
            self.sync_active_scroll(tx);
            if self.preview.is_some() {
                self.refresh_preview_for_active(tx);
            }
        }
    }

    fn handle_remote_delete_key(&mut self, ev: &KeyEvent, no_mods: bool, tx: &mut Tx) -> bool {
        if self.pending_remote_delete.is_none() {
            return false;
        }
        if ev.mods.cmd {
            let cmd_only = !ev.mods.ctrl && !ev.mods.alt && !ev.mods.shift;
            if cmd_only
                && (is_letter_key(&ev.key, tx.key_base(), 'q')
                    || is_letter_key(&ev.key, tx.key_base(), 'w')
                    || is_letter_key(&ev.key, tx.key_base(), 'm')
                    || is_letter_key(&ev.key, tx.key_base(), 'h'))
            {
                return false;
            }
            return true;
        }
        self.clear_type_ahead();
        match &ev.key {
            Key::Text(s) if no_mods && s.eq_ignore_ascii_case("d") => {
                self.confirm_remote_delete(tx);
                true
            }
            Key::Escape if no_mods => {
                self.cancel_remote_delete();
                true
            }
            // Return and all other navigation/mutation keys are intentionally ignored so
            // accidental Return presses cannot permanently erase remote data.
            _ => true,
        }
    }

    fn handle_conflict_key(&mut self, ev: &KeyEvent, no_mods: bool, tx: &mut Tx) -> bool {
        let Some(conflict) = self.pending_conflict.as_ref() else {
            return false;
        };
        let allow_overwrite = conflict.info.allow_overwrite;
        let is_batch = conflict.is_batch();
        let has_remaining = !conflict.remaining.is_empty();
        let cmd_only = ev.mods.cmd && !ev.mods.ctrl && !ev.mods.alt && !ev.mods.shift;
        let cmd_shift_only = ev.mods.cmd && ev.mods.shift && !ev.mods.ctrl && !ev.mods.alt;
        let cmd_alt_only = ev.mods.cmd && ev.mods.alt && !ev.mods.ctrl && !ev.mods.shift;
        if (cmd_alt_only && is_letter_key(&ev.key, tx.key_base(), 'n'))
            || ((cmd_only || cmd_shift_only) && is_letter_key(&ev.key, tx.key_base(), 'u'))
        {
            return true;
        }
        if ev.mods.cmd {
            return false;
        }
        self.clear_type_ahead();
        match &ev.key {
            Key::Enter if no_mods => {
                self.resolve_conflict(ConflictResolution::KeepBoth, tx);
                true
            }
            Key::Text(s) if no_mods && s.eq_ignore_ascii_case("k") => {
                self.resolve_conflict(ConflictResolution::KeepBoth, tx);
                true
            }
            Key::Text(s) if no_mods && s.eq_ignore_ascii_case("o") => {
                if allow_overwrite {
                    self.resolve_conflict(ConflictResolution::Overwrite, tx);
                }
                true
            }
            Key::Text(s) if no_mods && is_batch && s.eq_ignore_ascii_case("s") => {
                self.skip_conflict(tx);
                true
            }
            Key::Text(s) if no_mods && is_batch && has_remaining && s.eq_ignore_ascii_case("a") => {
                self.toggle_conflict_apply_all();
                true
            }
            Key::Escape if no_mods => {
                self.cancel_conflict();
                true
            }
            _ => true,
        }
    }

    fn handle_editor_picker_key(
        &mut self,
        ev: &KeyEvent,
        no_mods: bool,
        cmd_ctrl_only: bool,
        cmd_alt_only: bool,
        tx: &mut Tx,
    ) -> bool {
        if (cmd_ctrl_only
            && (is_letter_key(&ev.key, tx.key_base(), 't')
                || is_letter_key(&ev.key, tx.key_base(), 's')))
            || (cmd_alt_only && is_letter_key(&ev.key, tx.key_base(), 'n'))
        {
            return true;
        }
        let cmd_only = ev.mods.cmd && !ev.mods.ctrl && !ev.mods.alt && !ev.mods.shift;
        if cmd_only && is_letter_key(&ev.key, tx.key_base(), 'k') {
            self.open_connect_server_popover(tx);
            return true;
        }
        if ev.mods.cmd {
            return false;
        }
        match &ev.key {
            Key::Escape if no_mods => {
                self.close_editor_picker();
                true
            }
            Key::Down if no_mods => {
                self.editor_picker_move_down();
                true
            }
            Key::Up if no_mods => {
                self.editor_picker_move_up();
                true
            }
            Key::Enter if no_mods => {
                let _ = self.activate_editor_picker_selected(tx);
                true
            }
            _ => true,
        }
    }

    fn handle_terminal_picker_key(
        &mut self,
        ev: &KeyEvent,
        no_mods: bool,
        cmd_ctrl_only: bool,
        cmd_alt_only: bool,
        tx: &mut Tx,
    ) -> bool {
        if (cmd_ctrl_only
            && (is_letter_key(&ev.key, tx.key_base(), 't')
                || is_letter_key(&ev.key, tx.key_base(), 's')))
            || (cmd_alt_only && is_letter_key(&ev.key, tx.key_base(), 'n'))
        {
            return true;
        }
        let cmd_only = ev.mods.cmd && !ev.mods.ctrl && !ev.mods.alt && !ev.mods.shift;
        if cmd_only && is_letter_key(&ev.key, tx.key_base(), 'k') {
            self.open_connect_server_popover(tx);
            return true;
        }
        if ev.mods.cmd {
            return false;
        }
        match &ev.key {
            Key::Escape if no_mods => {
                self.close_terminal_picker();
                true
            }
            Key::Down if no_mods => {
                self.terminal_picker_move_down();
                true
            }
            Key::Up if no_mods => {
                self.terminal_picker_move_up();
                true
            }
            Key::Enter if no_mods => {
                let _ = self.activate_terminal_picker_selected();
                true
            }
            _ => true,
        }
    }

    fn handle_bookmarks_popover_key(&mut self, ev: &KeyEvent, tx: &mut Tx) -> bool {
        let Some(pop) = self.bookmarks_popover.as_ref() else {
            return false;
        };
        let selected = pop.selected;
        let qa_len = pop.quick_access.len();
        let no_mods = !ev.mods.cmd && !ev.mods.ctrl && !ev.mods.alt && !ev.mods.shift;
        let cmd_only = ev.mods.cmd && !ev.mods.ctrl && !ev.mods.alt && !ev.mods.shift;
        let cmd_ctrl_only = ev.mods.cmd && ev.mods.ctrl && !ev.mods.alt && !ev.mods.shift;
        let cmd_alt_only = ev.mods.cmd && ev.mods.alt && !ev.mods.ctrl && !ev.mods.shift;

        if (cmd_ctrl_only
            && (is_letter_key(&ev.key, tx.key_base(), 't')
                || is_letter_key(&ev.key, tx.key_base(), 's')))
            || (cmd_alt_only && is_letter_key(&ev.key, tx.key_base(), 'n'))
        {
            return true;
        }
        if cmd_only && is_letter_key(&ev.key, tx.key_base(), 'k') {
            self.toggle_connect_server_popover(tx);
            return true;
        }
        if cmd_only && is_letter_key(&ev.key, tx.key_base(), 'b') {
            self.close_bookmarks_popover();
            return true;
        }
        if cmd_only && is_letter_key(&ev.key, tx.key_base(), 'd') {
            self.toggle_bookmark_active(tx);
            return true;
        }
        if let Some(kind) = match_quick_access_shortcut(ev, tx.key_base()) {
            self.jump_quick_access(kind, tx);
            return true;
        }
        if cmd_only && is_letter_key(&ev.key, tx.key_base(), 'k') {
            self.open_connect_server_popover(tx);
            return true;
        }
        if ev.mods.cmd {
            return false;
        }
        if no_mods && let Some(digit) = parse_jump_digit(&ev.key, tx.key_base()) {
            let _ = self.activate_popover_index(digit - 1, tx);
            return true;
        }

        match &ev.key {
            Key::Escape if no_mods => {
                self.close_bookmarks_popover();
                true
            }
            Key::Down if no_mods => {
                self.popover_move_down();
                true
            }
            Key::Up if no_mods => {
                self.popover_move_up();
                true
            }
            Key::Enter if no_mods => {
                let _ = self.activate_popover_index(selected, tx);
                true
            }
            Key::Backspace | Key::Delete if no_mods => {
                if selected >= qa_len {
                    self.remove_bookmark_at(selected - qa_len);
                }
                true
            }
            _ => true,
        }
    }

    /// Window-wide capture-phase keyboard handler.
    ///
    /// Claims pane navigation, Quick Look, file operation shortcuts, and type-ahead filename
    /// selection while leaving standard macOS shortcuts (`⌘Q`, `⌘W`, `⌘M`, `⌘H`) untouched so
    /// native menu bar actions work normally.
    pub fn on_key_capture(&mut self, ev: &KeyEvent, tx: &mut Tx) -> bool {
        if tx.text_focused() {
            return false;
        }

        let no_mods = !ev.mods.cmd && !ev.mods.ctrl && !ev.mods.alt && !ev.mods.shift;
        let shift_only = ev.mods.shift && !ev.mods.cmd && !ev.mods.ctrl && !ev.mods.alt;
        let alt_only = ev.mods.alt && !ev.mods.cmd && !ev.mods.ctrl && !ev.mods.shift;
        let type_ahead_mods = !ev.mods.cmd && !ev.mods.ctrl && !ev.mods.alt;
        let cmd_only = ev.mods.cmd && !ev.mods.ctrl && !ev.mods.alt && !ev.mods.shift;
        let cmd_shift_only = ev.mods.cmd && ev.mods.shift && !ev.mods.ctrl && !ev.mods.alt;
        let cmd_alt_only = ev.mods.cmd && ev.mods.alt && !ev.mods.ctrl && !ev.mods.shift;
        let cmd_ctrl_only = ev.mods.cmd && ev.mods.ctrl && !ev.mods.alt && !ev.mods.shift;

        if self.pending_remote_delete.is_some() {
            return self.handle_remote_delete_key(ev, no_mods, tx);
        }
        if self.pending_conflict.is_some() {
            return self.handle_conflict_key(ev, no_mods, tx);
        }
        if (cmd_only || cmd_shift_only) && is_letter_key(&ev.key, tx.key_base(), 'u') {
            if cmd_shift_only {
                let _ = self.match_opposite_pane(tx);
            } else {
                let _ = self.swap_panes(tx);
            }
            return true;
        }
        if self.connect_server.is_some() {
            return self.handle_connect_server_key(ev, tx) || !ev.mods.cmd;
        }
        if self.editor_picker.is_some() {
            return self.handle_editor_picker_key(ev, no_mods, cmd_ctrl_only, cmd_alt_only, tx);
        }
        if self.terminal_picker.is_some() {
            return self.handle_terminal_picker_key(ev, no_mods, cmd_ctrl_only, cmd_alt_only, tx);
        }
        if self.bookmarks_popover.is_some() {
            return self.handle_bookmarks_popover_key(ev, tx);
        }

        if cmd_alt_only && is_letter_key(&ev.key, tx.key_base(), 'n') {
            let _ = self.start_new_file(tx);
            return true;
        }
        if cmd_alt_only && is_letter_key(&ev.key, tx.key_base(), 'c') {
            let _ = self.copy_selected_paths_to_clipboard(tx);
            return true;
        }
        if cmd_alt_only && is_letter_key(&ev.key, tx.key_base(), 'r') {
            let _ = self.reveal_active_in_finder(tx);
            return true;
        }
        if cmd_alt_only && is_letter_key(&ev.key, tx.key_base(), 'v') {
            self.paste_from_clipboard(TransferKind::Move, tx);
            return true;
        }
        if let Some(kind) = match_quick_access_shortcut(ev, tx.key_base()) {
            self.jump_quick_access(kind, tx);
            return true;
        }
        if cmd_shift_only && is_letter_key(&ev.key, tx.key_base(), 'z') {
            self.trigger_redo(tx);
            return true;
        }
        if cmd_shift_only && is_letter_key(&ev.key, tx.key_base(), 'r') {
            self.refresh_both_panes(tx);
            return true;
        }
        if cmd_shift_only && is_letter_key(&ev.key, tx.key_base(), 'g') {
            self.open_path_jump(tx);
            return true;
        }
        if cmd_shift_only && is_letter_key(&ev.key, tx.key_base(), 'n') {
            self.start_new_folder(tx);
            return true;
        }
        if cmd_shift_only && is_period_key(&ev.key, tx.key_base()) {
            self.toggle_show_hidden(tx);
            return true;
        }
        if alt_only && is_letter_key(&ev.key, tx.key_base(), 'z') {
            self.toggle_preview_wrap(tx);
            return true;
        }
        if cmd_ctrl_only && is_char_key(&ev.key, tx.key_base(), '1') {
            self.toggle_sort_column(self.active, SortColumn::Name, tx);
            return true;
        }
        if cmd_ctrl_only && is_char_key(&ev.key, tx.key_base(), '2') {
            self.toggle_sort_column(self.active, SortColumn::Size, tx);
            return true;
        }
        if cmd_ctrl_only && is_char_key(&ev.key, tx.key_base(), '3') {
            self.toggle_sort_column(self.active, SortColumn::Modified, tx);
            return true;
        }
        if cmd_ctrl_only && is_letter_key(&ev.key, tx.key_base(), 't') {
            self.open_active_pane_in_terminal(tx);
            return true;
        }
        if cmd_ctrl_only && is_letter_key(&ev.key, tx.key_base(), 's') {
            let _ = self.calculate_active_pane_size(tx);
            return true;
        }
        if cmd_only && is_letter_key(&ev.key, tx.key_base(), 'k') {
            self.toggle_connect_server_popover(tx);
            return true;
        }
        if cmd_only && is_letter_key(&ev.key, tx.key_base(), 'b') {
            self.toggle_bookmarks_popover(tx);
            return true;
        }
        if cmd_only && is_letter_key(&ev.key, tx.key_base(), 'd') {
            self.toggle_bookmark_active(tx);
            return true;
        }
        if cmd_only && is_char_key(&ev.key, tx.key_base(), '[') {
            self.go_back(self.active, tx);
            return true;
        }
        if cmd_only && is_char_key(&ev.key, tx.key_base(), ']') {
            self.go_forward(self.active, tx);
            return true;
        }
        if cmd_only && is_letter_key(&ev.key, tx.key_base(), 'f') {
            self.open_quick_filter(tx);
            return true;
        }
        if cmd_only && is_letter_key(&ev.key, tx.key_base(), 'r') {
            self.refresh_active_pane(tx);
            return true;
        }
        if cmd_only && is_letter_key(&ev.key, tx.key_base(), 'l') {
            self.open_path_jump(tx);
            return true;
        }
        if cmd_only && is_letter_key(&ev.key, tx.key_base(), 'z') {
            self.trigger_undo(tx);
            return true;
        }
        if cmd_only && is_letter_key(&ev.key, tx.key_base(), 'a') {
            self.select_all_active(tx);
            return true;
        }

        match &ev.key {
            Key::Function(2) if no_mods => {
                self.start_rename(tx);
                true
            }
            Key::Function(4) if no_mods => {
                let _ = self.open_active_selection_in_editor(tx);
                true
            }
            Key::Function(4) if shift_only => {
                let _ = self.start_new_file(tx);
                true
            }
            Key::Function(5) if no_mods => {
                self.trigger_cross_pane_transfer(TransferKind::Copy, tx);
                true
            }
            Key::Function(6) if no_mods => {
                self.trigger_cross_pane_transfer(TransferKind::Move, tx);
                true
            }
            Key::Function(7) if no_mods => {
                self.start_new_folder(tx);
                true
            }
            Key::Function(8) if no_mods => {
                self.trigger_trash_selected(tx);
                true
            }
            Key::Backspace if cmd_only => {
                self.trigger_trash_selected(tx);
                true
            }
            _ if cmd_only && is_letter_key(&ev.key, tx.key_base(), 'c') => {
                self.copy_selected_to_clipboard(tx);
                true
            }
            _ if cmd_only && is_letter_key(&ev.key, tx.key_base(), 'v') => {
                self.paste_from_clipboard(TransferKind::Copy, tx);
                true
            }
            Key::Text(s) if no_mods && s == " " => {
                self.toggle_preview(tx);
                true
            }
            Key::Text(s) if shift_only && s == " " && self.has_media_preview() => {
                self.clear_type_ahead();
                self.media_toggle_play(tx);
                true
            }
            Key::Escape if no_mods => {
                if self.cancel_active_op() {
                    self.clear_type_ahead();
                    return true;
                }
                let had_type_ahead = self.type_ahead.take().is_some();
                if self.preview.is_some() {
                    self.close_preview(tx);
                    true
                } else if self.cancel_pane_size_job(self.active) {
                    true
                } else if self.active_pane_mut().clear_selection()
                    || self.clear_quick_filter(self.active, tx)
                {
                    self.status_notice = None;
                    true
                } else {
                    had_type_ahead
                }
            }
            Key::Tab if no_mods => {
                self.switch_active_pane(tx);
                true
            }
            Key::Up if cmd_only => {
                self.clear_type_ahead();
                self.navigate_parent(self.active);
                true
            }
            Key::Up if shift_only => {
                self.extend_selection_up(tx);
                true
            }
            Key::Down if shift_only => {
                self.extend_selection_down(tx);
                true
            }
            Key::Up if no_mods => {
                self.clear_type_ahead();
                let moved = self.active_pane_mut().move_up();
                self.finish_cursor_move(moved, tx);
                true
            }
            Key::Down if no_mods => {
                self.clear_type_ahead();
                let moved = self.active_pane_mut().move_down();
                self.finish_cursor_move(moved, tx);
                true
            }
            Key::Left if no_mods && self.has_multipage_pdf_preview() => {
                self.clear_type_ahead();
                self.pdf_prev_page(tx);
                true
            }
            Key::Right if no_mods && self.has_multipage_pdf_preview() => {
                self.clear_type_ahead();
                self.pdf_next_page(tx);
                true
            }
            Key::Left if no_mods && self.has_media_preview() => {
                self.clear_type_ahead();
                self.media_seek_relative(-MEDIA_SEEK_STEP_SECS, tx);
                true
            }
            Key::Right if no_mods && self.has_media_preview() => {
                self.clear_type_ahead();
                self.media_seek_relative(MEDIA_SEEK_STEP_SECS, tx);
                true
            }
            Key::Home if no_mods => {
                self.clear_type_ahead();
                let moved = self.active_pane_mut().move_home();
                self.finish_cursor_move(moved, tx);
                true
            }
            Key::End if no_mods => {
                self.clear_type_ahead();
                let moved = self.active_pane_mut().move_end();
                self.finish_cursor_move(moved, tx);
                true
            }
            Key::PageUp if no_mods => {
                self.clear_type_ahead();
                let moved = self.active_pane_mut().page_up();
                self.finish_cursor_move(moved, tx);
                true
            }
            Key::PageDown if no_mods => {
                self.clear_type_ahead();
                let moved = self.active_pane_mut().page_down();
                self.finish_cursor_move(moved, tx);
                true
            }
            Key::Enter if no_mods => {
                self.clear_type_ahead();
                self.activate_selected(self.active, tx);
                true
            }
            Key::Backspace if no_mods => {
                self.clear_type_ahead();
                self.navigate_parent(self.active);
                true
            }
            Key::Text(s) if type_ahead_mods && s != " " => {
                self.handle_type_ahead_at(s, Instant::now(), tx)
            }
            _ => false,
        }
    }
}

fn popup_item(id: &str, title: impl Into<String>, shortcut: Option<&str>) -> PopupItem {
    let mut item = PopupItem::new(id, title);
    if let Some(accel) = shortcut
        && let Ok(parsed) = accel.parse::<Shortcut>()
    {
        item = item.key_equivalent(parsed);
    }
    item
}

fn match_quick_access_shortcut(ev: &KeyEvent, key_base: Option<char>) -> Option<QuickAccessKind> {
    let cmd_shift_only = ev.mods.cmd && ev.mods.shift && !ev.mods.ctrl && !ev.mods.alt;
    let cmd_alt_only = ev.mods.cmd && ev.mods.alt && !ev.mods.ctrl && !ev.mods.shift;
    if cmd_shift_only {
        for (ch, kind) in [
            ('h', QuickAccessKind::Home),
            ('d', QuickAccessKind::Desktop),
            ('o', QuickAccessKind::Documents),
            ('a', QuickAccessKind::Applications),
        ] {
            if is_letter_key(&ev.key, key_base, ch) {
                return Some(kind);
            }
        }
    } else if cmd_alt_only && is_letter_key(&ev.key, key_base, 'l') {
        return Some(QuickAccessKind::Downloads);
    }
    None
}

pub(super) fn is_letter_key(key: &Key, key_base: Option<char>, target: char) -> bool {
    if key_base.is_some_and(|c| c.eq_ignore_ascii_case(&target)) {
        return true;
    }
    matches!(key, Key::Command(c) if c.eq_ignore_ascii_case(&target))
        || matches!(key, Key::Text(s) if s.len() == 1 && s.as_bytes()[0].eq_ignore_ascii_case(&(target as u8)))
}

fn is_period_key(key: &Key, key_base: Option<char>) -> bool {
    if key_base == Some('.') {
        return true;
    }
    matches!(key, Key::Command('.') | Key::Command('>'))
        || matches!(key, Key::Text(s) if s == "." || s == ">")
}

pub(super) fn is_char_key(key: &Key, key_base: Option<char>, target: char) -> bool {
    if key_base == Some(target) {
        return true;
    }
    matches!(key, Key::Command(c) if *c == target)
        || matches!(key, Key::Text(s) if s.len() == 1 && s.starts_with(target))
}

fn parse_jump_digit(key: &Key, key_base: Option<char>) -> Option<usize> {
    if let Some(c) = key_base
        && ('1'..='9').contains(&c)
    {
        return Some((c as u8 - b'0') as usize);
    }
    if let Key::Text(s) = key {
        let mut chars = s.chars();
        if let (Some(c), None) = (chars.next(), chars.next())
            && ('1'..='9').contains(&c)
        {
            return Some((c as u8 - b'0') as usize);
        }
    }
    None
}
