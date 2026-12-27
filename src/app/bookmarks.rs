//! Built-in macOS Quick Access locations, user bookmarks popover, and Dock bookmark actions.

use std::path::{Path, PathBuf};

use rune::Tx;

use crate::fs;
use crate::location::Location;
use crate::pane::{PaneLoadState, PaneSide};
use crate::state_store::MAX_BOOKMARKS;

use super::{AppState, same_directory};

/// Built-in macOS Quick Access locations exposed in the Bookmarks popover and `Go` menu.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum QuickAccessKind {
    Home,
    Desktop,
    Documents,
    Downloads,
    Applications,
    Volumes,
}

impl QuickAccessKind {
    /// Display order inside the Bookmarks popover Quick Access section.
    pub const ALL: [Self; 6] = [
        Self::Home,
        Self::Desktop,
        Self::Documents,
        Self::Downloads,
        Self::Applications,
        Self::Volumes,
    ];

    /// Human-readable label shown in the popover and menus.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Home => "Home",
            Self::Desktop => "Desktop",
            Self::Documents => "Documents",
            Self::Downloads => "Downloads",
            Self::Applications => "Applications",
            Self::Volumes => "Volumes",
        }
    }

    /// Standard macOS Finder shortcut badge shown beside Quick Access entries.
    #[must_use]
    pub const fn shortcut_hint(self) -> Option<&'static str> {
        match self {
            Self::Home => Some("⇧⌘H"),
            Self::Desktop => Some("⇧⌘D"),
            Self::Documents => Some("⇧⌘O"),
            Self::Downloads => Some("⌥⌘L"),
            Self::Applications => Some("⇧⌘A"),
            Self::Volumes => None,
        }
    }

    /// Stable, globally unique native menu identifier for macOS Dock entries.
    #[must_use]
    pub const fn dock_id(self) -> &'static str {
        match self {
            Self::Home => "dock-qa-home",
            Self::Desktop => "dock-qa-desktop",
            Self::Documents => "dock-qa-documents",
            Self::Downloads => "dock-qa-downloads",
            Self::Applications => "dock-qa-applications",
            Self::Volumes => "dock-qa-volumes",
        }
    }

    /// Resolves currently available macOS Quick Access directories on disk.
    #[must_use]
    pub fn available_items(home_dir: Option<&Path>) -> Vec<QuickAccessItem> {
        Self::ALL
            .into_iter()
            .filter_map(|kind| {
                let path = kind.resolve_path(home_dir)?;
                if matches!(kind, Self::Home) || path.is_dir() {
                    Some(QuickAccessItem { kind, path })
                } else {
                    None
                }
            })
            .collect()
    }

    /// Resolves this location's filesystem path on macOS.
    #[must_use]
    pub fn resolve_path(self, home_dir: Option<&Path>) -> Option<PathBuf> {
        match self {
            Self::Home => Some(
                home_dir
                    .map(Path::to_path_buf)
                    .unwrap_or_else(|| PathBuf::from("/")),
            ),
            Self::Desktop => home_dir.map(|h| h.join("Desktop")),
            Self::Documents => home_dir.map(|h| h.join("Documents")),
            Self::Downloads => home_dir.map(|h| h.join("Downloads")),
            Self::Applications => Some(PathBuf::from("/Applications")),
            Self::Volumes => Some(PathBuf::from("/Volumes")),
        }
    }
}

/// Resolved Quick Access entry displayed inside the Bookmarks popover.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QuickAccessItem {
    pub kind: QuickAccessKind,
    pub path: PathBuf,
}

/// Active state for the on-demand Bookmarks popover (`⌘B`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BookmarksPopoverState {
    /// Highlighted row index across `quick_access` followed by `AppState::bookmarks`.
    pub selected: usize,
    /// Snapshot of available macOS Quick Access items when the popover opened.
    pub quick_access: Vec<QuickAccessItem>,
}

impl AppState {
    /// Opens a local or remote SSH directory selected from the macOS Dock right-click menu in the
    /// left pane, bringing the window to the front (or reopening it from closed standby) while
    /// preserving the right pane and deferring navigation during an active transfer or conflict
    /// prompt.
    pub fn open_dock_bookmark(&mut self, target: impl Into<Location>, tx: &mut Tx) -> bool {
        let target = target.into();
        let was_closed = self.window_closed;
        if was_closed {
            self.window_closed = false;
            self.ensure_directory_watcher();
            self.sync_directory_watcher();
            if self.active_op.is_none() && !self.has_modal_banner() {
                self.refresh_pane_quietly(PaneSide::Right, tx);
            }
        }
        if let Some(handle) = self.app_handle.as_ref() {
            handle.open();
        }
        if self.active_op.is_some() || self.has_modal_banner() {
            if !self.has_modal_banner() {
                self.status_notice = Some("File operation in progress".to_owned());
            }
            return false;
        }

        self.dismiss_transient_ui(tx);
        self.close_empty_filter_bar(PaneSide::Left);
        if self
            .preview
            .as_ref()
            .is_some_and(|p| p.target_pane == PaneSide::Left)
        {
            self.close_preview(tx);
        }
        tx.blur();

        if let Some(path) = target.as_local_path()
            && !path.is_dir()
        {
            if was_closed {
                self.refresh_pane_quietly(PaneSide::Left, tx);
            }
            let display = fs::abbreviate_home(path, self.home_dir.as_deref());
            self.status_notice = Some(format!("Folder not found: {display}"));
            return false;
        }

        self.set_active_pane(PaneSide::Left);
        self.navigate_pane(PaneSide::Left, target, None);
        true
    }

    /// Returns `true` if the active pane's current local or remote SSH directory is bookmarked
    /// without touching the filesystem or network on the UI thread.
    #[must_use]
    pub fn is_active_dir_bookmarked(&self) -> bool {
        let pane = self.active_pane();
        match &pane.cwd {
            Location::Local(cwd) => {
                if self.bookmarks.iter().any(|saved| saved == cwd) {
                    return true;
                }
                let Some(canon_cwd) = pane.canonical_cwd.as_deref() else {
                    return false;
                };
                self.canonical_bookmarks
                    .iter()
                    .any(|canon| canon.as_deref() == Some(canon_cwd))
            }
            Location::Ssh(remote) => self
                .bookmarks
                .iter()
                .any(|saved| saved.as_ssh() == Some(remote)),
            Location::Zip(_) => false,
        }
    }

    /// Resolves currently available macOS Quick Access directories.
    #[must_use]
    pub fn available_quick_access(&self) -> Vec<QuickAccessItem> {
        QuickAccessKind::available_items(self.home_dir.as_deref())
    }

    /// Toggles the on-demand Bookmarks popover (`⌘B`).
    pub fn toggle_bookmarks_popover(&mut self, tx: &mut Tx) -> bool {
        if self.window_closed {
            return false;
        }
        if self.bookmarks_popover.is_some() {
            self.close_bookmarks_popover()
        } else {
            self.open_bookmarks_popover(tx)
        }
    }

    /// Opens the on-demand Bookmarks popover anchored below the titlebar trigger (`⌘B`).
    pub fn open_bookmarks_popover(&mut self, tx: &mut Tx) -> bool {
        if self.window_closed || self.has_modal_banner() {
            return false;
        }
        self.dismiss_transient_ui(tx);
        self.close_empty_filter_bar(self.active);
        tx.blur();

        let quick_access = self.available_quick_access();
        self.bookmarks_popover = Some(BookmarksPopoverState {
            selected: 0,
            quick_access,
        });
        self.sync_standard_undo_menu();
        true
    }

    /// Opens the Bookmarks popover with explicit deterministic Quick Access entries (for scenes/tests).
    #[cfg(any(test, feature = "devtools"))]
    pub fn open_bookmarks_popover_with_items(&mut self, quick_access: Vec<QuickAccessItem>) {
        self.bookmarks_popover = Some(BookmarksPopoverState {
            selected: 0,
            quick_access,
        });
        self.sync_standard_undo_menu();
    }

    /// Closes the Bookmarks popover if currently open.
    pub fn close_bookmarks_popover(&mut self) -> bool {
        let closed = self.bookmarks_popover.take().is_some();
        if closed {
            self.sync_standard_undo_menu();
        }
        closed
    }

    /// Returns total selectable entries currently visible inside the open Bookmarks popover.
    #[must_use]
    pub fn popover_item_count(&self) -> usize {
        self.bookmarks_popover
            .as_ref()
            .map_or(0, |pop| pop.quick_access.len() + self.bookmarks.len())
    }

    /// Moves selection down inside the open Bookmarks popover.
    pub fn popover_move_down(&mut self) -> bool {
        let total = self.popover_item_count();
        let Some(pop) = self.bookmarks_popover.as_mut() else {
            return false;
        };
        if total == 0 {
            return false;
        }
        let next = (pop.selected + 1).min(total - 1);
        let changed = next != pop.selected;
        pop.selected = next;
        changed
    }

    /// Moves selection up inside the open Bookmarks popover.
    pub fn popover_move_up(&mut self) -> bool {
        let Some(pop) = self.bookmarks_popover.as_mut() else {
            return false;
        };
        let next = pop.selected.saturating_sub(1);
        let changed = next != pop.selected;
        pop.selected = next;
        changed
    }

    /// Navigates the active pane to popover item `index` (Quick Access or user Bookmark) and closes
    /// the popover.
    pub fn activate_popover_index(&mut self, index: usize, tx: &mut Tx) -> bool {
        let target = {
            let Some(pop) = self.bookmarks_popover.as_ref() else {
                return false;
            };
            if let Some(qa) = pop.quick_access.get(index) {
                Some(Location::Local(qa.path.clone()))
            } else {
                let bm_idx = index.saturating_sub(pop.quick_access.len());
                self.bookmarks.get(bm_idx).cloned()
            }
        };
        let Some(location) = target else {
            return false;
        };
        self.dismiss_transient_ui(tx);
        tx.blur();
        let side = self.active;
        self.navigate_pane(side, location, None);
        true
    }

    /// Adds or removes the active pane's current local or readable remote SSH directory from user
    /// bookmarks (`⌘D`).
    pub fn toggle_bookmark_active(&mut self, _tx: &mut Tx) -> bool {
        if self.window_closed || self.has_modal_banner() {
            return false;
        }
        let pane = self.active_pane();
        let cwd = pane.cwd.clone();
        let canon_cwd = pane.canonical_cwd.clone();
        let is_ready = pane.load_state == PaneLoadState::Ready;
        let label = cwd.bookmark_title();

        let existing_pos = match &cwd {
            Location::Local(local_cwd) => self
                .bookmarks
                .iter()
                .position(|b| b == local_cwd)
                .or_else(|| {
                    let target_canon = canon_cwd.as_deref()?;
                    self.canonical_bookmarks
                        .iter()
                        .position(|saved| saved.as_deref() == Some(target_canon))
                })
                .or_else(|| {
                    self.bookmarks.iter().position(|b| {
                        b.as_local_path()
                            .is_some_and(|saved_local| same_directory(saved_local, local_cwd))
                    })
                }),
            Location::Ssh(remote) => self
                .bookmarks
                .iter()
                .position(|b| b.as_ssh() == Some(remote)),
            Location::Zip(_) => {
                self.status_notice =
                    Some("Bookmarks are not supported inside .zip archives".to_owned());
                return false;
            }
        };

        if let Some(pos) = existing_pos {
            self.bookmarks.remove(pos);
            if pos < self.canonical_bookmarks.len() {
                self.canonical_bookmarks.remove(pos);
            }
            self.clamp_popover_selection();
            self.status_notice = Some(format!("Removed bookmark \"{label}\""));
            self.flush_persisted_state();
            self.sync_native_menus();
            return true;
        }

        if !is_ready {
            self.status_notice = Some("Cannot bookmark an unreadable directory".to_owned());
            return false;
        }

        if self.bookmarks.len() >= MAX_BOOKMARKS {
            self.status_notice = Some(format!("Bookmark limit reached ({MAX_BOOKMARKS})"));
            return false;
        }

        let canon = match &cwd {
            Location::Local(local_cwd) => {
                canon_cwd.or_else(|| std::fs::canonicalize(local_cwd).ok())
            }
            Location::Ssh(_) | Location::Zip(_) => None,
        };
        self.bookmarks.push(cwd);
        self.canonical_bookmarks.push(canon);
        self.clamp_popover_selection();
        self.status_notice = Some(format!("Bookmarked \"{label}\""));
        self.flush_persisted_state();
        self.sync_native_menus();
        true
    }

    /// Removes the user bookmark at `bookmark_index` (0-based within `self.bookmarks`).
    pub fn remove_bookmark_at(&mut self, bookmark_index: usize) -> bool {
        if bookmark_index >= self.bookmarks.len() {
            return false;
        }
        let removed = self.bookmarks.remove(bookmark_index);
        if bookmark_index < self.canonical_bookmarks.len() {
            self.canonical_bookmarks.remove(bookmark_index);
        }
        let label = removed.bookmark_title();
        self.clamp_popover_selection();
        self.status_notice = Some(format!("Removed bookmark \"{label}\""));
        self.flush_persisted_state();
        self.sync_native_menus();
        true
    }

    /// Jumps the active pane directly to a standard macOS Quick Access folder (`⇧⌘H`, `⇧⌘D`,
    /// `⇧⌘O`, `⌥⌘L`, `⇧⌘A`).
    pub fn jump_quick_access(&mut self, kind: QuickAccessKind, tx: &mut Tx) -> bool {
        if self.window_closed {
            self.reopen_window(tx);
        }
        if self.has_modal_banner() {
            return false;
        }
        self.dismiss_transient_ui(tx);
        self.close_empty_filter_bar(self.active);
        tx.blur();

        let Some(path) = kind.resolve_path(self.home_dir.as_deref()) else {
            self.status_notice = Some(format!("{} folder is unavailable", kind.label()));
            return false;
        };
        if !path.is_dir() {
            self.status_notice = Some(format!("{} folder not found", kind.label()));
            return false;
        }
        let side = self.active;
        self.navigate_pane(side, path, None);
        true
    }

    fn clamp_popover_selection(&mut self) {
        let total = self.popover_item_count();
        if let Some(pop) = self.bookmarks_popover.as_mut() {
            if total == 0 {
                pop.selected = 0;
            } else if pop.selected >= total {
                pop.selected = total - 1;
            }
        }
    }
}
