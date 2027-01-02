//! Pane focus switching, directory navigation, history, sorting, refresh, and inline editors.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::SystemTime;

use rune::{Key, KeyEvent, TextEdit, Tx};

#[cfg(test)]
use crate::fs::DirEntry;
use crate::fs::{self, EntryKind, JumpTarget, SortColumn, SortDirection, SortSpec};
use crate::location::{self, Location, ParsedSshLocation, ZipPath};
use crate::ops;
use crate::pane::{PaneLoadState, PaneSide};
use crate::preview::PreviewContent;
use crate::zip_fs;

use super::input::{is_char_key, is_letter_key};
use super::{
    ActiveOp, AppState, NEW_FILE_INPUT_KEY, NEW_FOLDER_INPUT_KEY, NewFileMeta, NewFolderMeta,
    PATH_JUMP_INPUT_KEY, PathJumpMeta, RENAME_INPUT_KEY, RenameMeta, pane_side_index,
    read_directory_listing_safe,
};

struct SwappedPaneLoad {
    cwd: Location,
    is_loading: bool,
    pending_select_name: Option<String>,
    pending_ssh_connect: Option<ParsedSshLocation>,
}

impl AppState {
    /// Closes an empty quick-filter bar on `side` while preserving non-empty active filters.
    pub(super) fn close_empty_filter_bar(&mut self, side: PaneSide) {
        if self.pane(side).filter_open && !self.pane(side).has_active_filter() {
            self.pane_mut(side).filter_open = false;
            *self.filter_edit_mut(side) = TextEdit::default();
        }
    }

    /// Switches active focus between the left and right panes, closing Quick Look first if open.
    pub fn switch_active_pane(&mut self, tx: &mut Tx) {
        self.dismiss_inline_editors(tx);
        self.close_empty_filter_bar(self.active);
        tx.blur();
        if self.preview.is_some() {
            self.close_preview(tx);
        }
        self.set_active_pane(self.active.opposite());
    }

    /// Exchanges the left and right panes instantaneously in memory (`⌘U`, `View -> Swap Panes`)
    /// with zero disk or network I/O for ready panes, keeping active focus on the same physical
    /// side and closing any open Quick Look preview first.
    pub fn swap_panes(&mut self, tx: &mut Tx) -> bool {
        if self.window_closed || self.has_modal_banner() {
            return false;
        }
        self.dismiss_transient_ui(tx);
        self.close_empty_filter_bar(PaneSide::Left);
        self.close_empty_filter_bar(PaneSide::Right);
        self.last_click = None;
        if let Some(drag) = self.active_drag.as_mut() {
            drag.payload.source_side = drag.payload.source_side.opposite();
            drag.hovered_target = None;
        }
        if let Some(ext_out) = self.external_drag_out.as_mut() {
            ext_out.source_side = ext_out.source_side.opposite();
        }
        if let Some(ext) = self.external_drop.as_mut() {
            ext.hovered_target = None;
        }
        tx.blur();
        if self.preview.is_some() {
            self.close_preview(tx);
        }

        let _ = self.cancel_pane_size_job(PaneSide::Left);
        let _ = self.cancel_pane_size_job(PaneSide::Right);

        let left_in_flight = self.capture_and_cancel_in_flight_load(PaneSide::Left);
        let right_in_flight = self.capture_and_cancel_in_flight_load(PaneSide::Right);

        std::mem::swap(&mut self.left, &mut self.right);
        std::mem::swap(&mut self.left_filter_edit, &mut self.right_filter_edit);
        self.last_local_dirs.swap(0, 1);
        self.deferred_watch_refresh.swap(0, 1);

        if let Some(op) = self.active_op.as_mut() {
            if let Some(side) = op.source_pane.as_mut() {
                *side = side.opposite();
            }
            if let Some(progress) = op.progress.as_mut()
                && let Some(side) = progress.source_pane.as_mut()
            {
                *side = side.opposite();
            }
        }

        // Fence out any pre-swap callbacks targeting either side even if both panes shared the
        // same load_gen prior to swapping (including zip quiet refreshes and symlink stats).
        let fenced_gen = self
            .left
            .load_gen
            .max(self.right.load_gen)
            .wrapping_add(1)
            .max(1);
        self.left.load_gen = fenced_gen;
        self.right.load_gen = fenced_gen;

        if let Some(load) = left_in_flight {
            self.redispatch_swapped_load(PaneSide::Right, load, tx);
        }
        if let Some(load) = right_in_flight {
            self.redispatch_swapped_load(PaneSide::Left, load, tx);
        }

        self.left.bump_revision();
        self.right.bump_revision();
        tx.scroll_to_instant(
            PaneSide::Left.scroll_key(),
            0.0,
            self.left.current_scroll_y(),
        );
        tx.scroll_to_instant(
            PaneSide::Right.scroll_key(),
            0.0,
            self.right.current_scroll_y(),
        );
        self.sync_directory_watcher();
        self.status_notice = Some("Swapped panes".to_owned());
        self.flush_persisted_state();
        tx.instant();
        true
    }

    fn capture_and_cancel_in_flight_load(&mut self, side: PaneSide) -> Option<SwappedPaneLoad> {
        let idx = pane_side_index(side);
        let had_cancel = self.pane_load_cancel[idx].take().is_some_and(|flag| {
            flag.store(true, Ordering::Relaxed);
            true
        });
        let pending_ssh_connect = self.pending_ssh_connect[idx].take();
        let pane = self.pane(side);
        let is_loading = matches!(pane.load_state, PaneLoadState::Loading);
        if !had_cancel && !is_loading {
            return None;
        }
        Some(SwappedPaneLoad {
            cwd: pane.cwd.clone(),
            is_loading,
            pending_select_name: pane.pending_select_name.clone(),
            pending_ssh_connect,
        })
    }

    fn redispatch_swapped_load(&mut self, new_side: PaneSide, load: SwappedPaneLoad, tx: &mut Tx) {
        if load.is_loading {
            if let Some(parsed) = load.pending_ssh_connect {
                self.connect_ssh_pane_with_history(new_side, parsed, false, tx);
            } else {
                self.navigate_pane_with_history(
                    new_side,
                    load.cwd,
                    load.pending_select_name,
                    false,
                );
            }
        } else {
            self.refresh_pane_with_options(new_side, load.pending_select_name, false, tx);
        }
    }

    /// Navigates the opposite pane to the active pane's current location (`⇧⌘U`,
    /// `View -> Match Opposite Pane`), closing Quick Look first, preserving active focus and the
    /// opposite pane's sort order, and focusing the active pane's selected entry when present.
    pub fn match_opposite_pane(&mut self, tx: &mut Tx) -> bool {
        if self.window_closed || self.has_modal_banner() {
            return false;
        }
        if matches!(self.active_pane().load_state, PaneLoadState::Error(_)) {
            return false;
        }
        self.dismiss_transient_ui(tx);
        self.close_empty_filter_bar(self.active);
        self.last_click = None;
        tx.blur();
        if self.preview.is_some() {
            self.close_preview(tx);
        }

        let opposite = self.active.opposite();
        let target_dir = self.active_pane().cwd.clone();
        if self.pane(opposite).cwd == target_dir {
            self.status_notice = Some("Opposite pane already matches".to_owned());
            tx.instant();
            return true;
        }

        let select_name = self.selected_non_parent_name(self.active);
        self.navigate_pane(opposite, target_dir, select_name);
        if self.status_notice.is_none() {
            self.status_notice = Some("Matched opposite pane".to_owned());
        }
        tx.instant();
        true
    }

    /// Handles a primary click on empty pane space: dismisses active inline editors (such as
    /// inline rename), activates `side`, and closes any empty quick-filter bar without altering
    /// the pane's current row selection.
    pub fn click_pane_background(&mut self, side: PaneSide, tx: &mut Tx) {
        self.dismiss_inline_editors(tx);
        self.set_active_pane(side);
        self.close_empty_filter_bar(side);
        self.last_click = None;
        self.flush_deferred_watch_refresh(tx);
    }

    /// Sets active focus to `side`, refreshing both panes so active/inactive highlight updates.
    pub fn set_active_pane(&mut self, side: PaneSide) {
        if self.active != side {
            let prev = self.active;
            self.clear_type_ahead();
            self.close_empty_filter_bar(prev);
            if self.path_jump.take().is_some() {
                self.path_jump_edit = TextEdit::default();
            }
            if self.rename.take().is_some() {
                self.rename_edit = TextEdit::default();
            }
            if self.new_folder.take().is_some() {
                self.new_folder_edit = TextEdit::default();
            }
            if self.new_file.take().is_some() {
                self.new_file_edit = TextEdit::default();
            }
            if self.preview.as_ref().is_some_and(|p| p.target_pane == side) {
                self.teardown_preview_resources();
                if let Some(prev_preview) = self.preview.take() {
                    let was_markdown = matches!(prev_preview.content, PreviewContent::Markdown(_));
                    drop(prev_preview);
                    if was_markdown {
                        rune_kit_core::markdown::trim_unused();
                    }
                }
            }
            self.active = side;
            self.status_notice = None;
            self.left.bump_revision();
            self.right.bump_revision();
        }
    }

    /// Navigates `side` to `target_dir` off the UI thread with generation fencing and records the
    /// departed directory onto that pane's back history stack.
    pub fn navigate_pane(
        &mut self,
        side: PaneSide,
        target_dir: impl Into<Location>,
        select_child_name: Option<String>,
    ) {
        self.navigate_pane_with_history(side, target_dir.into(), select_child_name, true);
    }

    pub(super) fn prepare_pane_navigation(
        &mut self,
        side: PaneSide,
        target_dir: Location,
        select_child_name: Option<String>,
        record_history: bool,
    ) {
        self.clear_type_ahead();
        if self.rename.as_ref().is_some_and(|r| r.side == side) {
            self.rename = None;
            self.rename_edit = TextEdit::default();
        }
        if self.new_folder.as_ref().is_some_and(|nf| nf.side == side) {
            self.new_folder = None;
            self.new_folder_edit = TextEdit::default();
        }
        if self.new_file.as_ref().is_some_and(|nf| nf.side == side) {
            self.new_file = None;
            self.new_file_edit = TextEdit::default();
        }
        *self.filter_edit_mut(side) = TextEdit::default();
        self.status_notice = None;
        if let Some(drag) = self.active_drag.as_mut() {
            drag.payload.source_side = drag.payload.source_side.opposite();
            drag.hovered_target = None;
        }
        if let Some(ext_out) = self.external_drag_out.as_mut() {
            ext_out.source_side = ext_out.source_side.opposite();
        }
        if let Some(ext) = self.external_drop.as_mut() {
            ext.hovered_target = None;
        }
        let _ = self.cancel_pane_size_job(side);
        if side == self.active && self.preview.is_some() {
            self.teardown_preview_resources();
        }
        if let Some(local) = target_dir.as_local_path() {
            self.last_local_dirs[pane_side_index(side)] = local.to_path_buf();
        }
        if record_history {
            self.pane_mut(side).record_history(&target_dir);
        }
        let _ = self
            .pane_mut(side)
            .begin_navigation(target_dir, select_child_name);
        let idx = pane_side_index(side);
        if let Some(prev) = self.pane_load_cancel[idx].take() {
            prev.store(true, Ordering::Relaxed);
        }
        self.pending_ssh_connect[idx] = None;
        self.deferred_watch_refresh[idx] = false;
        self.sync_directory_watcher();
        self.reconcile_ssh_sessions();
        self.reconcile_zip_caches();
    }

    /// Validates and opens a local `.zip` archive as a read-only virtual directory off the UI
    /// thread without leaving the current local directory if the archive is corrupt or unreadable.
    pub fn enter_zip_archive(
        &mut self,
        side: PaneSide,
        archive_path: PathBuf,
        tx: &mut Tx,
    ) -> bool {
        let expected_gen = self.pane(side).load_gen;
        let expected_cwd = self.pane(side).cwd.clone();
        let cache = Arc::clone(&self.zip_cache);

        if let Some(handle) = self.app_handle.clone() {
            let task_name = match side {
                PaneSide::Left => "zeropane open left zip",
                PaneSide::Right => "zeropane open right zip",
            };
            let _ = rune::task::spawn(task_name, move || {
                let outcome = zip_fs::read_zip_directory_listing(
                    &cache,
                    &ZipPath::root(&archive_path),
                    SystemTime::now(),
                );
                handle.update_if(move |state, tx| {
                    state.finish_enter_zip_archive(
                        side,
                        expected_gen,
                        &expected_cwd,
                        archive_path,
                        outcome,
                        tx,
                    )
                });
            });
            return true;
        }

        let outcome = zip_fs::read_zip_directory_listing(
            &cache,
            &ZipPath::root(&archive_path),
            SystemTime::now(),
        );
        self.finish_enter_zip_archive(side, expected_gen, &expected_cwd, archive_path, outcome, tx)
    }

    fn finish_enter_zip_archive(
        &mut self,
        side: PaneSide,
        expected_gen: u64,
        expected_cwd: &Location,
        archive_path: PathBuf,
        outcome: Result<fs::DirListing, String>,
        tx: &mut Tx,
    ) -> bool {
        if self.pane(side).load_gen != expected_gen || self.pane(side).cwd != *expected_cwd {
            self.reconcile_zip_caches();
            return false;
        }

        match outcome {
            Ok(listing) => {
                let target = Location::zip_root(archive_path);
                self.prepare_pane_navigation(side, target, None, true);
                let generation = self.pane(side).load_gen;
                let changed = self.apply_listing_result(side, generation, Ok(listing));
                if changed {
                    self.reconcile_zip_caches();
                    tx.scroll_to_instant(side.scroll_key(), 0.0, 0.0);
                    if let Some(target_y) = self.pane(side).target_scroll_for_selection() {
                        self.pane(side).set_scroll_y(target_y);
                        tx.scroll_to_instant(side.scroll_key(), 0.0, target_y);
                    }
                    if side == self.active && self.preview.is_some() {
                        self.refresh_preview_for_active(tx);
                    }
                }
                true
            }
            Err(err) => {
                self.status_notice = Some(err);
                self.reconcile_zip_caches();
                true
            }
        }
    }

    fn navigate_pane_with_history(
        &mut self,
        side: PaneSide,
        target_dir: Location,
        select_child_name: Option<String>,
        record_history: bool,
    ) {
        self.prepare_pane_navigation(side, target_dir.clone(), select_child_name, record_history);
        let generation = self.pane(side).load_gen;
        let cancel = self.reset_pane_load_cancel(side);

        match target_dir {
            Location::Local(local_dir) => {
                let Some(handle) = self.app_handle.clone() else {
                    return;
                };
                let task_name = match side {
                    PaneSide::Left => "zeropane read left dir",
                    PaneSide::Right => "zeropane read right dir",
                };
                let _ = rune::task::spawn(task_name, move || {
                    let result = read_directory_listing_safe(&local_dir);
                    handle.update_if(move |state, tx| {
                        let changed = state.apply_listing_result(side, generation, result);
                        if changed {
                            tx.scroll_to_instant(side.scroll_key(), 0.0, 0.0);
                            if let Some(target_y) = state.pane(side).target_scroll_for_selection() {
                                state.pane(side).set_scroll_y(target_y);
                                tx.scroll_to_instant(side.scroll_key(), 0.0, target_y);
                            }
                            if side == state.active && state.preview.is_some() {
                                state.refresh_preview_for_active(tx);
                            }
                        }
                        changed
                    });
                });
            }
            Location::Ssh(remote_dir) => {
                let backend = Arc::clone(&self.ssh_backend);
                if let Some(handle) = self.app_handle.clone() {
                    let task_name = match side {
                        PaneSide::Left => "zeropane read left ssh dir",
                        PaneSide::Right => "zeropane read right ssh dir",
                    };
                    let _ = rune::task::spawn(task_name, move || {
                        let result = backend.list_dir(&remote_dir, SystemTime::now(), &|| {
                            cancel.load(Ordering::Relaxed)
                        });
                        handle.update_if(move |state, tx| {
                            let changed = state.apply_listing_result(side, generation, result);
                            if changed {
                                state.reconcile_ssh_sessions();
                                tx.scroll_to_instant(side.scroll_key(), 0.0, 0.0);
                                if let Some(target_y) =
                                    state.pane(side).target_scroll_for_selection()
                                {
                                    state.pane(side).set_scroll_y(target_y);
                                    tx.scroll_to_instant(side.scroll_key(), 0.0, target_y);
                                }
                                if side == state.active && state.preview.is_some() {
                                    state.refresh_preview_for_active(tx);
                                }
                            }
                            changed
                        });
                    });
                } else {
                    #[cfg(test)]
                    if self.sync_remote_backend {
                        let result = backend.list_dir(&remote_dir, SystemTime::now(), &|| {
                            cancel.load(Ordering::Relaxed)
                        });
                        if self.apply_listing_result(side, generation, result) {
                            self.reconcile_ssh_sessions();
                        }
                    }
                }
            }
            Location::Zip(zip_dir) => {
                let cache = Arc::clone(&self.zip_cache);
                if let Some(handle) = self.app_handle.clone() {
                    let task_name = match side {
                        PaneSide::Left => "zeropane read left zip dir",
                        PaneSide::Right => "zeropane read right zip dir",
                    };
                    let _ = rune::task::spawn(task_name, move || {
                        let result =
                            zip_fs::read_zip_directory_listing(&cache, &zip_dir, SystemTime::now());
                        handle.update_if(move |state, tx| {
                            let changed = state.apply_listing_result(side, generation, result);
                            if changed {
                                state.reconcile_zip_caches();
                                tx.scroll_to_instant(side.scroll_key(), 0.0, 0.0);
                                if let Some(target_y) =
                                    state.pane(side).target_scroll_for_selection()
                                {
                                    state.pane(side).set_scroll_y(target_y);
                                    tx.scroll_to_instant(side.scroll_key(), 0.0, target_y);
                                }
                                if side == state.active && state.preview.is_some() {
                                    state.refresh_preview_for_active(tx);
                                }
                            }
                            changed
                        });
                    });
                } else {
                    let result =
                        zip_fs::read_zip_directory_listing(&cache, &zip_dir, SystemTime::now());
                    if self.apply_listing_result(side, generation, result) {
                        self.reconcile_zip_caches();
                    }
                }
            }
        }
    }

    /// Navigates `side` back one entry in its directory history (`⌘[`), restoring cursor proximity.
    pub fn go_back(&mut self, side: PaneSide, tx: &mut Tx) -> bool {
        if self.window_closed || self.has_modal_banner() {
            return false;
        }
        self.dismiss_transient_ui(tx);
        self.set_active_pane(side);
        let Some(entry) = self.pane_mut(side).pop_back_push_forward() else {
            return false;
        };
        tx.blur();
        self.navigate_pane_with_history(side, entry.dir, entry.selected_name, false);
        true
    }

    /// Navigates `side` forward one entry in its directory history (`⌘]`), restoring cursor proximity.
    pub fn go_forward(&mut self, side: PaneSide, tx: &mut Tx) -> bool {
        if self.window_closed || self.has_modal_banner() {
            return false;
        }
        self.dismiss_transient_ui(tx);
        self.set_active_pane(side);
        let Some(entry) = self.pane_mut(side).pop_forward_push_back() else {
            return false;
        };
        tx.blur();
        self.navigate_pane_with_history(side, entry.dir, entry.selected_name, false);
        true
    }

    /// Applies an asynchronous directory listing result for `side` if `generation` is still current.
    pub fn apply_listing_result(
        &mut self,
        side: PaneSide,
        generation: u64,
        result: Result<fs::DirListing, String>,
    ) -> bool {
        let show_hidden = self.show_hidden;
        let changed = self
            .pane_mut(side)
            .apply_listing_result(generation, result, show_hidden);
        if changed {
            let idx = pane_side_index(side);
            self.pane_load_cancel[idx] = None;
            self.pending_ssh_connect[idx] = None;
            self.note_remote_truncation_if_needed(side);
        }
        changed
    }

    /// Applies an asynchronous directory load result for `side` if `generation` is still current.
    #[cfg(test)]
    pub fn apply_load_result(
        &mut self,
        side: PaneSide,
        generation: u64,
        result: Result<Vec<DirEntry>, String>,
    ) -> bool {
        let show_hidden = self.show_hidden;
        self.pane_mut(side)
            .apply_load_result(generation, result, show_hidden)
    }

    /// Toggles visibility of dotfiles across both panes in memory without disk I/O (`⇧⌘.`).
    pub fn toggle_show_hidden(&mut self, tx: &mut Tx) {
        if self.window_closed {
            return;
        }
        self.clear_type_ahead();
        self.cancel_rename(tx);
        let prev_active_path = self.active_pane().selected_entry().map(|e| e.path.clone());

        self.show_hidden = !self.show_hidden;
        let show = self.show_hidden;

        for side in [PaneSide::Left, PaneSide::Right] {
            if self.pane_mut(side).set_show_hidden(show) {
                let scroll_y = self.pane(side).current_scroll_y();
                tx.scroll_to_instant(side.scroll_key(), 0.0, scroll_y);
            }
        }

        self.sync_active_scroll(tx);

        if self.preview.is_some() {
            let next_active_path = self.active_pane().selected_entry().map(|e| e.path.clone());
            if prev_active_path != next_active_path {
                self.refresh_preview_for_active(tx);
            }
        }

        self.status_notice = Some(if show {
            "Showing hidden files".to_owned()
        } else {
            "Hiding hidden files".to_owned()
        });
        self.flush_persisted_state();
    }

    /// Changes or reverses the sort order of `side` independently in memory without disk I/O.
    pub fn toggle_sort_column(&mut self, side: PaneSide, column: SortColumn, tx: &mut Tx) {
        let next_sort = self.pane(side).sort.toggled(column);
        self.set_pane_sort(side, next_sort, tx);
    }

    /// Applies an explicit `SortSpec` to `side` independently in memory without disk I/O.
    pub fn set_pane_sort(&mut self, side: PaneSide, sort: SortSpec, tx: &mut Tx) {
        self.dismiss_inline_editors(tx);
        self.set_active_pane(side);

        let prev_active_path = self.active_pane().selected_entry().map(|e| e.path.clone());
        if self.pane_mut(side).set_sort(sort) {
            self.sync_active_scroll(tx);
            if self.preview.is_some() {
                let next_active_path = self.active_pane().selected_entry().map(|e| e.path.clone());
                if prev_active_path != next_active_path {
                    self.refresh_preview_for_active(tx);
                }
            }
            let spec = self.pane(side).sort;
            let direction = match spec.direction {
                SortDirection::Ascending => "ascending",
                SortDirection::Descending => "descending",
            };
            self.status_notice = Some(format!("Sorted by {} ({direction})", spec.column.label()));
            self.flush_persisted_state();
        }
    }

    pub(super) fn select_sort_column_for_menu(
        &mut self,
        side: PaneSide,
        column: SortColumn,
        tx: &mut Tx,
    ) {
        if self.pane(side).sort.column == column {
            return;
        }
        self.set_pane_sort(side, SortSpec::new(column, column.default_direction()), tx);
    }

    /// Navigates `side` up to its parent directory, scheduling the exited folder to be reselected.
    pub fn navigate_parent(&mut self, side: PaneSide) -> bool {
        let cwd = &self.pane(side).cwd;
        let Some(parent) = cwd.parent() else {
            return false;
        };
        let exited_name = cwd.file_name();
        self.navigate_pane(side, parent, exited_name);
        true
    }

    /// Refreshes `side` in-place off the UI thread while preserving cursor proximity and scroll.
    pub fn refresh_pane(&mut self, side: PaneSide, select_name: Option<String>, tx: &mut Tx) {
        self.refresh_pane_with_options(side, select_name, false, tx);
    }

    fn selected_non_parent_name(&self, side: PaneSide) -> Option<String> {
        self.pane(side)
            .selected_entry()
            .filter(|entry| entry.kind != EntryKind::Parent)
            .map(|entry| entry.name.clone())
    }

    /// Manually refreshes the active pane in place (`⌘R`), preserving selection and reloading any
    /// open Quick Look preview.
    pub fn refresh_active_pane(&mut self, tx: &mut Tx) {
        self.clear_type_ahead();
        self.dismiss_popovers(Some(tx));
        self.cancel_rename(tx);
        let side = self.active;
        let selected_name = self.selected_non_parent_name(side);
        self.status_notice = Some("Refreshed".to_owned());
        self.refresh_pane_with_options(side, selected_name, true, tx);
    }

    /// Manually refreshes both left and right panes simultaneously in place (`⇧⌘R`).
    pub fn refresh_both_panes(&mut self, tx: &mut Tx) {
        self.clear_type_ahead();
        self.dismiss_popovers(Some(tx));
        self.cancel_rename(tx);
        let active_side = self.active;
        for side in [PaneSide::Left, PaneSide::Right] {
            let selected_name = self.selected_non_parent_name(side);
            self.refresh_pane_with_options(side, selected_name, side == active_side, tx);
        }
        self.status_notice = Some("Refreshed both panes".to_owned());
    }

    pub(super) fn refresh_pane_with_options(
        &mut self,
        side: PaneSide,
        select_name: Option<String>,
        force_preview_refresh: bool,
        tx: &mut Tx,
    ) {
        if let Some(drag) = self.active_drag.as_mut() {
            drag.payload.source_side = drag.payload.source_side.opposite();
            drag.hovered_target = None;
        }
        if let Some(ext_out) = self.external_drag_out.as_mut() {
            ext_out.source_side = ext_out.source_side.opposite();
        }
        if let Some(ext) = self.external_drop.as_mut() {
            ext.hovered_target = None;
        }
        let _ = self.cancel_pane_size_job(side);
        if force_preview_refresh && side == self.active && self.preview.is_some() {
            self.teardown_preview_resources();
        }
        let target_dir = self.pane(side).cwd.clone();
        let fallback_index = self.pane(side).selected;
        let generation = self
            .pane_mut(side)
            .begin_refresh(select_name, fallback_index);
        let cancel = self.reset_pane_load_cancel(side);

        match target_dir {
            Location::Local(local_dir) => {
                let Some(handle) = self.app_handle.clone() else {
                    // In headless unit tests without a live AppHandle, apply synchronously if target exists.
                    if local_dir.is_dir() {
                        let result = fs::read_directory_listing(&local_dir, SystemTime::now());
                        self.finish_pane_refresh_with_options(
                            side,
                            generation,
                            result,
                            force_preview_refresh,
                            tx,
                        );
                    }
                    return;
                };

                let task_name = match side {
                    PaneSide::Left => "zeropane refresh left dir",
                    PaneSide::Right => "zeropane refresh right dir",
                };
                let _ = rune::task::spawn(task_name, move || {
                    let result = read_directory_listing_safe(&local_dir);
                    handle.update_if(move |state, tx| {
                        state.finish_pane_refresh_with_options(
                            side,
                            generation,
                            result,
                            force_preview_refresh,
                            tx,
                        )
                    });
                });
            }
            Location::Ssh(remote_dir) => {
                let backend = Arc::clone(&self.ssh_backend);
                if let Some(handle) = self.app_handle.clone() {
                    let task_name = match side {
                        PaneSide::Left => "zeropane refresh left ssh dir",
                        PaneSide::Right => "zeropane refresh right ssh dir",
                    };
                    let _ = rune::task::spawn(task_name, move || {
                        let result = backend.list_dir(&remote_dir, SystemTime::now(), &|| {
                            cancel.load(Ordering::Relaxed)
                        });
                        handle.update_if(move |state, tx| {
                            state.finish_pane_refresh_with_options(
                                side,
                                generation,
                                result,
                                force_preview_refresh,
                                tx,
                            )
                        });
                    });
                } else {
                    #[cfg(test)]
                    if self.sync_remote_backend {
                        let result = backend.list_dir(&remote_dir, SystemTime::now(), &|| {
                            cancel.load(Ordering::Relaxed)
                        });
                        self.finish_pane_refresh_with_options(
                            side,
                            generation,
                            result,
                            force_preview_refresh,
                            tx,
                        );
                    }
                }
            }
            Location::Zip(zip_dir) => {
                let cache = Arc::clone(&self.zip_cache);
                if let Some(handle) = self.app_handle.clone() {
                    let task_name = match side {
                        PaneSide::Left => "zeropane refresh left zip dir",
                        PaneSide::Right => "zeropane refresh right zip dir",
                    };
                    let _ = rune::task::spawn(task_name, move || {
                        let result =
                            zip_fs::read_zip_directory_listing(&cache, &zip_dir, SystemTime::now());
                        handle.update_if(move |state, tx| {
                            let changed = state.finish_pane_refresh_with_options(
                                side,
                                generation,
                                result,
                                force_preview_refresh,
                                tx,
                            );
                            if changed {
                                state.reconcile_zip_caches();
                            }
                            changed
                        });
                    });
                } else {
                    let result =
                        zip_fs::read_zip_directory_listing(&cache, &zip_dir, SystemTime::now());
                    if self.finish_pane_refresh_with_options(
                        side,
                        generation,
                        result,
                        force_preview_refresh,
                        tx,
                    ) {
                        self.reconcile_zip_caches();
                    }
                }
            }
        }
    }

    /// Quietly revalidates an open `.zip` pane after an FSEvents notification or window reopen.
    ///
    /// When the archive's `(len, mtime)` fingerprint is unchanged, returns `false` with zero
    /// Central Directory re-parsing and zero UI redraws. When modified or deleted, re-indexes or
    /// surfaces a recoverable error state.
    pub(super) fn refresh_zip_pane_quietly(
        &mut self,
        side: PaneSide,
        zip_dir: ZipPath,
        select_name: Option<String>,
        force_preview_refresh: bool,
        tx: &mut Tx,
    ) -> bool {
        let expected_gen = self.pane(side).load_gen;
        let expected_cwd = self.pane(side).cwd.clone();
        let cache = Arc::clone(&self.zip_cache);

        if let Some(handle) = self.app_handle.clone() {
            let task_name = match side {
                PaneSide::Left => "zeropane revalidate left zip",
                PaneSide::Right => "zeropane revalidate right zip",
            };
            let _ = rune::task::spawn(task_name, move || {
                match zip_fs::revalidate_zip_directory_quiet(&cache, &zip_dir, SystemTime::now()) {
                    zip_fs::ZipQuietRefresh::Unchanged => {
                        // Unchanged archive fingerprint: zero UI wakeups and zero redraws.
                    }
                    zip_fs::ZipQuietRefresh::Reloaded(result) => {
                        handle.update_if(move |state, tx| {
                            if state.pane(side).load_gen != expected_gen
                                || state.pane(side).cwd != expected_cwd
                            {
                                state.reconcile_zip_caches();
                                return false;
                            }
                            let fallback_index = state.pane(side).selected;
                            let generation = state
                                .pane_mut(side)
                                .begin_refresh(select_name, fallback_index);
                            let changed = state.finish_pane_refresh_with_options(
                                side,
                                generation,
                                result,
                                force_preview_refresh,
                                tx,
                            );
                            if changed {
                                state.reconcile_zip_caches();
                            }
                            changed
                        });
                    }
                }
            });
            return false;
        }

        match zip_fs::revalidate_zip_directory_quiet(&cache, &zip_dir, SystemTime::now()) {
            zip_fs::ZipQuietRefresh::Unchanged => false,
            zip_fs::ZipQuietRefresh::Reloaded(result) => {
                let fallback_index = self.pane(side).selected;
                let generation = self
                    .pane_mut(side)
                    .begin_refresh(select_name, fallback_index);
                let changed = self.finish_pane_refresh_with_options(
                    side,
                    generation,
                    result,
                    force_preview_refresh,
                    tx,
                );
                if changed {
                    self.reconcile_zip_caches();
                }
                changed
            }
        }
    }

    fn finish_pane_refresh_with_options(
        &mut self,
        side: PaneSide,
        generation: u64,
        result: Result<fs::DirListing, String>,
        force_preview_refresh: bool,
        tx: &mut Tx,
    ) -> bool {
        let changed = self.apply_listing_result(side, generation, result);
        if changed {
            let scroll_y = self.pane(side).current_scroll_y();
            tx.scroll_to_instant(side.scroll_key(), 0.0, scroll_y);
            if let Some(target_y) = self.pane(side).target_scroll_for_selection() {
                self.pane(side).set_scroll_y(target_y);
                tx.scroll_to_instant(side.scroll_key(), 0.0, target_y);
            }
            if side == self.active && self.preview.is_some() {
                let preview_stale = match (
                    self.preview.as_ref().map(|p| &p.source_path),
                    self.active_pane().selected_entry().map(|e| &e.path),
                ) {
                    (Some(prev_path), Some(sel_path)) => prev_path != sel_path,
                    (Some(_), None) => true,
                    (None, _) => false,
                };
                if force_preview_refresh || preview_stale {
                    self.refresh_preview_for_active(tx);
                }
            }
        }
        changed
    }

    /// Opens the inline pane-header direct path editor (`⇧⌘G` / `⌘L`) prefilled with the active
    /// pane's path.
    pub fn open_path_jump(&mut self, tx: &mut Tx) {
        self.open_path_jump_for(self.active, tx);
    }

    /// Activates `side` (when inactive) and opens the inline direct path editor inside `side`'s
    /// pane header, prefilled and selected with that pane's current directory path.
    pub fn open_path_jump_for(&mut self, side: PaneSide, tx: &mut Tx) {
        if self.window_closed || self.has_modal_banner() {
            return;
        }
        self.set_active_pane(side);
        self.dismiss_transient_ui(tx);
        self.close_empty_filter_bar(side);
        let initial = if self.pane(side).is_remote() || self.pane(side).is_zip() {
            self.pane(side).cwd.to_editor_string()
        } else {
            self.display_path(side)
        };
        let mut edit = TextEdit::new(initial);
        edit.anchor = 0;
        edit.focus = edit.text.len();
        self.path_jump_edit = edit;
        self.path_jump = Some(PathJumpMeta {
            target_pane: side,
            error: None,
        });
        tx.focus(PATH_JUMP_INPUT_KEY, true);
    }

    /// Clears the inline validation error message on the active path editor when the user edits text.
    pub fn clear_path_jump_error(&mut self) {
        if let Some(jump) = self.path_jump.as_mut() {
            jump.error = None;
        }
    }

    /// Cancels inline direct path editing without changing either pane's directory.
    pub fn cancel_path_jump(&mut self, tx: &mut Tx) {
        if self.path_jump.take().is_some() {
            self.path_jump_edit = TextEdit::default();
            tx.blur();
            self.flush_deferred_watch_refresh(tx);
        }
    }

    /// Validates and navigates to the path currently entered in the inline pane-header path editor.
    ///
    /// Returns `true` when navigation started and the editor closed; returns `false` when the path
    /// is invalid (keeping the editor open with the user's text intact so they can fix it).
    pub fn submit_path_jump(&mut self, tx: &mut Tx) -> bool {
        let Some(target_pane) = self.path_jump.as_ref().map(|jump| jump.target_pane) else {
            return false;
        };
        let raw = self.path_jump_edit.text.trim().to_owned();
        if raw.is_empty() {
            if let Some(jump) = self.path_jump.as_mut() {
                jump.error = Some("Enter a path".to_owned());
            }
            tx.focus(PATH_JUMP_INPUT_KEY, true);
            return false;
        }

        if location::is_ssh_uri(&raw) {
            match location::parse_ssh_uri(&raw) {
                Ok(parsed) => {
                    self.path_jump = None;
                    self.path_jump_edit = TextEdit::default();
                    tx.blur();
                    self.connect_ssh_pane(target_pane, parsed, tx);
                    self.flush_deferred_watch_refresh(tx);
                    return true;
                }
                Err(message) => {
                    if let Some(jump) = self.path_jump.as_mut() {
                        jump.error = Some(message);
                    }
                    tx.focus(PATH_JUMP_INPUT_KEY, true);
                    return false;
                }
            }
        }

        if let Some(remote_cwd) = self.pane(target_pane).cwd.as_ssh().cloned() {
            if let Some(local_raw) = location::strip_file_uri(&raw)
                .map(str::to_owned)
                .or_else(|| (raw == "~" || raw.starts_with("~/")).then(|| raw.clone()))
            {
                let fallback = self.fallback_local_dir(target_pane);
                return self.finish_local_path_jump(
                    target_pane,
                    fs::resolve_jump_path(&local_raw, &fallback, self.home_dir.as_deref()),
                    tx,
                );
            }
            let next_remote = remote_cwd.join(&raw);
            self.path_jump = None;
            self.path_jump_edit = TextEdit::default();
            tx.blur();
            self.navigate_pane(target_pane, Location::Ssh(next_remote), None);
            self.flush_deferred_watch_refresh(tx);
            return true;
        }

        if let Some(zip_cwd) = self.pane(target_pane).cwd.as_zip().cloned() {
            return self.submit_zip_path_jump(target_pane, &zip_cwd, &raw, tx);
        }

        let Some(local_cwd) = self.pane(target_pane).local_cwd().map(Path::to_path_buf) else {
            return false;
        };
        let resolved = fs::resolve_jump_path(&raw, &local_cwd, self.home_dir.as_deref());
        self.finish_local_path_jump(target_pane, resolved, tx)
    }

    fn submit_zip_path_jump(
        &mut self,
        target_pane: PaneSide,
        zip_cwd: &ZipPath,
        raw: &str,
        tx: &mut Tx,
    ) -> bool {
        let local_candidate = if let Some(file_path) = location::strip_file_uri(raw) {
            Some(PathBuf::from(file_path))
        } else if raw == "~" {
            self.home_dir.clone()
        } else if let Some(rest) = raw.strip_prefix("~/") {
            self.home_dir
                .as_ref()
                .map(|home| home.join(rest.trim_start_matches('/')))
        } else if raw.starts_with('/') {
            Some(PathBuf::from(raw))
        } else {
            None
        };

        // Case 1: Explicit `<current_archive>` or `<current_archive>/<inner_path>`.
        if let Some(candidate) = local_candidate.as_ref()
            && let Ok(rel) = candidate.strip_prefix(&zip_cwd.archive)
        {
            let inner = rel.to_string_lossy();
            let target_zip = ZipPath::new(&zip_cwd.archive, inner.as_ref());
            return self.finish_zip_path_jump(target_pane, target_zip, tx);
        }

        // Case 2: Explicit `~`, `~/...`, or `file://...` escapes to local filesystem.
        if raw == "~" || raw.starts_with("~/") || location::strip_file_uri(raw).is_some() {
            let local_raw = location::strip_file_uri(raw).unwrap_or(raw);
            let parent = zip_cwd.archive_parent_dir();
            let resolved = fs::resolve_jump_path(local_raw, &parent, self.home_dir.as_deref());
            return self.finish_local_path_jump(target_pane, resolved, tx);
        }

        // Case 3: Leading `/` — prefer an existing local path (e.g. `/tmp`), otherwise resolve
        // inside the active `.zip` archive (e.g. `/docs` or `/src/ui`).
        if raw.starts_with('/') {
            let local_path = Path::new(raw);
            if local_path.exists() {
                let parent = zip_cwd.archive_parent_dir();
                let resolved = fs::resolve_jump_path(raw, &parent, self.home_dir.as_deref());
                return self.finish_local_path_jump(target_pane, resolved, tx);
            }
            let target_zip = ZipPath::new(&zip_cwd.archive, raw);
            return self.finish_zip_path_jump(target_pane, target_zip, tx);
        }

        // Case 4: Relative path resolved against `zip_cwd` (escaping to local when ascending past root).
        match zip_cwd.resolve_relative(raw) {
            Location::Zip(target_zip) => self.finish_zip_path_jump(target_pane, target_zip, tx),
            Location::Local(local_target) => {
                let parent = zip_cwd.archive_parent_dir();
                let resolved = fs::resolve_jump_path(
                    &local_target.to_string_lossy(),
                    &parent,
                    self.home_dir.as_deref(),
                );
                self.finish_local_path_jump(target_pane, resolved, tx)
            }
            Location::Ssh(_) => false,
        }
    }

    fn finish_zip_path_jump(
        &mut self,
        target_pane: PaneSide,
        target_zip: ZipPath,
        tx: &mut Tx,
    ) -> bool {
        // Fast path: reuse already-cached archive index without touching disk on the UI thread.
        let cached = self
            .zip_cache
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get_by_archive(&target_zip.archive);
        if let Some(index) = cached {
            return self.apply_zip_path_jump_index(target_pane, target_zip, Ok(index), tx);
        }

        // Cache miss with a live `AppHandle`: parse the Central Directory off the UI thread so
        // large uncached `.zip` archives never stall UI rendering.
        if let Some(handle) = self.app_handle.clone() {
            let zip_cache = Arc::clone(&self.zip_cache);
            let archive_path = target_zip.archive.clone();
            let spawn_res = rune::task::spawn("zeropane zip path jump", move || {
                let outcome = zip_fs::load_or_get_archive_index(&zip_cache, &archive_path);
                handle.update(move |state, tx| {
                    if state
                        .path_jump
                        .as_ref()
                        .is_some_and(|j| j.target_pane == target_pane)
                    {
                        let _ =
                            state.apply_zip_path_jump_index(target_pane, target_zip, outcome, tx);
                    }
                    tx.instant();
                });
            });
            if let Err(err) = spawn_res {
                if let Some(jump) = self.path_jump.as_mut() {
                    jump.error = Some(format!("Could not inspect archive: {err}"));
                }
                tx.focus(PATH_JUMP_INPUT_KEY, true);
                return false;
            }
            return true;
        }

        let outcome = zip_fs::load_or_get_archive_index(&self.zip_cache, &target_zip.archive);
        self.apply_zip_path_jump_index(target_pane, target_zip, outcome, tx)
    }

    fn apply_zip_path_jump_index(
        &mut self,
        target_pane: PaneSide,
        target_zip: ZipPath,
        outcome: Result<Arc<zip_fs::ZipArchiveIndex>, String>,
        tx: &mut Tx,
    ) -> bool {
        let index = match outcome {
            Ok(idx) => idx,
            Err(message) => {
                if let Some(jump) = self.path_jump.as_mut() {
                    jump.error = Some(message);
                }
                tx.focus(PATH_JUMP_INPUT_KEY, true);
                return false;
            }
        };

        if index.directory_exists(&target_zip.inner_path) {
            self.path_jump = None;
            self.path_jump_edit = TextEdit::default();
            tx.blur();
            self.navigate_pane(target_pane, Location::Zip(target_zip), None);
            self.flush_deferred_watch_refresh(tx);
            return true;
        }

        if let Some(node) = index.lookup_node(&target_zip.inner_path) {
            let parent = target_zip.parent_location();
            let select_name = Some(node.name.clone());
            self.path_jump = None;
            self.path_jump_edit = TextEdit::default();
            tx.blur();
            self.navigate_pane(target_pane, parent, select_name);
            self.flush_deferred_watch_refresh(tx);
            return true;
        }

        if let Some(jump) = self.path_jump.as_mut() {
            jump.error = Some(format!(
                "Path not found in archive: {}",
                target_zip.header_path_label()
            ));
        }
        tx.focus(PATH_JUMP_INPUT_KEY, true);
        false
    }

    fn finish_local_path_jump(
        &mut self,
        target_pane: PaneSide,
        resolved: Result<JumpTarget, String>,
        tx: &mut Tx,
    ) -> bool {
        match resolved {
            Ok(JumpTarget::Directory(dir)) => {
                self.path_jump = None;
                self.path_jump_edit = TextEdit::default();
                tx.blur();
                self.navigate_pane(target_pane, dir, None);
                self.flush_deferred_watch_refresh(tx);
                true
            }
            Ok(JumpTarget::SelectInParent { dir, entry_name }) => {
                self.path_jump = None;
                self.path_jump_edit = TextEdit::default();
                tx.blur();
                self.navigate_pane(target_pane, dir, Some(entry_name));
                self.flush_deferred_watch_refresh(tx);
                true
            }
            Err(message) => {
                if let Some(jump) = self.path_jump.as_mut() {
                    jump.error = Some(message);
                }
                tx.focus(PATH_JUMP_INPUT_KEY, true);
                false
            }
        }
    }

    /// Starts inline renaming (`F2`) on the active pane's selected entry with Finder-style base-name
    /// pre-selection. Ignores the synthetic `..` parent row and active busy/conflict states.
    pub fn start_rename(&mut self, tx: &mut Tx) -> bool {
        if self.window_closed {
            return false;
        }
        self.clear_type_ahead();
        if !self.ensure_not_busy() {
            return false;
        }
        self.dismiss_transient_ui(tx);
        self.close_empty_filter_bar(self.active);

        let side = self.active;
        if self.pane(side).is_zip() {
            self.status_notice = Some("ZIP archives are read-only".to_owned());
            return false;
        }
        let index = self.pane(side).selected;
        let Some(entry) = self.pane(side).selected_entry().cloned() else {
            return false;
        };
        if entry.kind == EntryKind::Parent {
            return false;
        }
        self.pane_mut(side).clear_selection();

        self.sync_active_scroll(tx);

        let selection_end = ops::rename_selection_end(&entry.name, entry.kind);
        let mut edit = TextEdit::new(entry.name.clone());
        edit.anchor = 0;
        edit.focus = selection_end;

        self.rename_edit = edit;
        self.rename = Some(RenameMeta {
            side,
            index,
            src_path: entry.path,
            original_name: entry.name,
            error: None,
        });
        self.status_notice = None;
        tx.focus(RENAME_INPUT_KEY, false);
        true
    }

    /// Clears any inline rename validation error once the user edits the filename text.
    pub fn clear_rename_error(&mut self) {
        if let Some(meta) = self.rename.as_mut()
            && meta.error.take().is_some()
        {
            self.status_notice = None;
        }
    }

    /// Cancels inline renaming without modifying the filesystem and returns focus to the workspace.
    pub fn cancel_rename(&mut self, tx: &mut Tx) {
        if let Some(meta) = self.rename.take() {
            self.rename_edit = TextEdit::default();
            if meta.error.is_some() {
                self.status_notice = None;
            }
            tx.blur();
            self.flush_deferred_watch_refresh(tx);
        }
    }

    /// Validates and executes the active inline rename off the UI thread.
    ///
    /// Returns `true` when the editor closed (either as a no-op or after dispatching rename);
    /// returns `false` when validation or collision checks fail, preserving the user's text.
    pub fn submit_rename(&mut self, tx: &mut Tx) -> bool {
        let Some(meta) = self.rename.as_ref() else {
            return false;
        };
        let meta_side = meta.side;
        let src_path = meta.src_path.clone();
        let original_name = meta.original_name.clone();

        let trimmed = match ops::validate_entry_name(&self.rename_edit.text) {
            Ok(name) => name.to_owned(),
            Err(msg) => {
                if let Some(meta_mut) = self.rename.as_mut() {
                    meta_mut.error = Some(msg.clone());
                }
                self.status_notice = Some(msg);
                tx.focus(RENAME_INPUT_KEY, false);
                return false;
            }
        };

        if trimmed == original_name {
            self.cancel_rename(tx);
            return true;
        }

        let collides = match &src_path {
            Location::Local(local_path) => ops::rename_would_collide(local_path, &trimmed),
            Location::Ssh(_) => crate::remote_ops::remote_name_exists_in_listing(
                &self.pane(meta_side).entries,
                &trimmed,
            ),
            Location::Zip(_) => false,
        };
        if collides {
            let msg = format!("\"{trimmed}\" already exists");
            if let Some(meta_mut) = self.rename.as_mut() {
                meta_mut.error = Some(msg.clone());
            }
            self.status_notice = Some(msg);
            tx.focus(RENAME_INPUT_KEY, false);
            return false;
        }

        if !self.ensure_not_busy() {
            return false;
        }

        self.rename = None;
        self.rename_edit = TextEdit::default();
        tx.blur();

        self.status_notice = Some(format!("Renaming \"{original_name}\"…"));
        self.active_op = Some(ActiveOp::single());
        self.sync_standard_undo_menu();

        match src_path {
            Location::Local(local_src) => {
                let Some(handle) = self.app_handle.clone() else {
                    let outcome = ops::execute_rename(&local_src, &trimmed);
                    self.finish_op_outcome(outcome, tx);
                    return true;
                };
                self.spawn_op_worker("zeropane rename", move || {
                    let outcome = ops::execute_rename(&local_src, &trimmed);
                    handle.update_if(move |state, tx| {
                        state.finish_op_outcome(outcome, tx);
                        true
                    });
                });
            }
            Location::Ssh(remote_src) => {
                let backend = Arc::clone(&self.ssh_backend);
                let run_sync = self.app_handle.is_none() || {
                    #[cfg(test)]
                    {
                        self.sync_remote_backend
                    }
                    #[cfg(not(test))]
                    {
                        false
                    }
                };
                if run_sync {
                    let outcome = crate::remote_ops::execute_remote_rename(
                        backend.as_ref(),
                        &remote_src,
                        &trimmed,
                    );
                    self.finish_op_outcome(outcome, tx);
                    return true;
                }
                let Some(handle) = self.app_handle.clone() else {
                    return true;
                };
                self.spawn_op_worker("zeropane remote rename", move || {
                    let outcome = crate::remote_ops::execute_remote_rename(
                        backend.as_ref(),
                        &remote_src,
                        &trimmed,
                    );
                    handle.update_if(move |state, tx| {
                        state.finish_op_outcome(outcome, tx);
                        true
                    });
                });
            }
            Location::Zip(_) => {
                self.active_op = None;
                self.status_notice = Some("ZIP archives are read-only".to_owned());
                self.sync_standard_undo_menu();
                return false;
            }
        }
        true
    }

    /// Starts inline new-folder creation (`⇧⌘N` / `F7`) inside the active pane with a unique
    /// macOS-style default name pre-selected for immediate replacement.
    pub fn start_new_folder(&mut self, tx: &mut Tx) -> bool {
        if self.window_closed {
            return false;
        }
        self.clear_type_ahead();
        if !self.ensure_not_busy() {
            return false;
        }
        if matches!(self.active_pane().load_state, PaneLoadState::Error(_)) {
            return false;
        }
        self.dismiss_transient_ui(tx);
        self.close_empty_filter_bar(self.active);

        let side = self.active;
        let parent_dir = self.pane(side).cwd.clone();
        let initial = match &parent_dir {
            Location::Local(local_dir) => ops::default_new_folder_name(local_dir),
            Location::Ssh(_) => {
                crate::remote_ops::default_new_remote_folder_name(&self.pane(side).entries)
            }
            Location::Zip(_) => {
                self.status_notice = Some("ZIP archives are read-only".to_owned());
                return false;
            }
        };
        let mut edit = TextEdit::new(initial);
        edit.anchor = 0;
        edit.focus = edit.text.len();

        self.new_folder_edit = edit;
        self.new_folder = Some(NewFolderMeta {
            side,
            parent_dir,
            error: None,
        });
        self.status_notice = None;
        tx.focus(NEW_FOLDER_INPUT_KEY, true);
        true
    }

    /// Starts inline new empty file creation (`⌥⌘N` / `⇧F4`) inside the active pane with an empty
    /// focused input displaying a filename placeholder.
    pub fn start_new_file(&mut self, tx: &mut Tx) -> bool {
        if self.window_closed {
            return false;
        }
        self.clear_type_ahead();
        if !self.ensure_not_busy() {
            return false;
        }
        if matches!(self.active_pane().load_state, PaneLoadState::Error(_)) {
            return false;
        }
        self.dismiss_transient_ui(tx);
        self.close_empty_filter_bar(self.active);

        let side = self.active;
        let parent_dir = self.pane(side).cwd.clone();
        if parent_dir.is_zip() {
            self.status_notice = Some("ZIP archives are read-only".to_owned());
            return false;
        }

        self.new_file_edit = TextEdit::default();
        self.new_file = Some(NewFileMeta {
            side,
            parent_dir,
            error: None,
        });
        self.status_notice = None;
        tx.focus(NEW_FILE_INPUT_KEY, true);
        true
    }

    /// Opens and focuses the inline quick-filter bar (`⌘F`) for the active pane with zero disk I/O.
    pub fn open_quick_filter(&mut self, tx: &mut Tx) -> bool {
        if self.window_closed || self.has_modal_banner() {
            return false;
        }
        self.dismiss_transient_ui(tx);

        let side = self.active;
        let current_query = self.pane(side).filter_query.clone();
        let mut edit = TextEdit::new(current_query);
        edit.anchor = 0;
        edit.focus = edit.text.len();
        *self.filter_edit_mut(side) = edit;
        self.pane_mut(side).filter_open = true;
        self.status_notice = None;
        tx.focus(side.filter_input_key(), true);
        true
    }

    /// Applies the current text in `side`'s quick-filter input live in memory without disk I/O.
    pub fn update_filter_query(&mut self, side: PaneSide, tx: &mut Tx) {
        self.set_active_pane(side);
        let query = self.filter_edit(side).text.clone();
        let show_hidden = self.show_hidden;
        let prev_path = self.pane(side).selected_entry().map(|e| e.path.clone());

        if self.pane_mut(side).set_filter_query(query, show_hidden) {
            let scroll_y = self.pane(side).current_scroll_y();
            tx.scroll_to_instant(side.scroll_key(), 0.0, scroll_y);
            if let Some(target_y) = self.pane(side).target_scroll_for_selection() {
                self.pane(side).set_scroll_y(target_y);
                tx.scroll_to_instant(side.scroll_key(), 0.0, target_y);
            }
            if side == self.active && self.preview.is_some() {
                let next_path = self.pane(side).selected_entry().map(|e| e.path.clone());
                if prev_path != next_path {
                    self.refresh_preview_for_active(tx);
                }
            }
        }
    }

    /// Returns keyboard focus from `side`'s quick-filter input to the pane list without opening
    /// the selected entry (`⇧Return`), keeping any non-empty filter active (or closing when empty).
    pub fn blur_quick_filter(&mut self, side: PaneSide, tx: &mut Tx) {
        self.set_active_pane(side);
        self.close_empty_filter_bar(side);
        tx.blur();
    }

    /// Commits `side`'s quick-filter input (`Return`), blurring the input and immediately opening
    /// or entering the selected entry unless the active filter currently has zero real matches.
    pub fn submit_quick_filter(&mut self, side: PaneSide, tx: &mut Tx) {
        self.set_active_pane(side);
        let skip_zero_match_parent =
            self.pane(side).has_active_filter() && self.pane(side).item_count() == 0;
        self.close_empty_filter_bar(side);
        tx.blur();
        if !skip_zero_match_parent {
            let _ = self.activate_selected(side, tx);
        }
    }

    /// Clears `side`'s quick-filter query, closes its filter bar, restores filtered entries in
    /// memory without disk I/O, and returns focus to the pane workspace.
    pub fn clear_quick_filter(&mut self, side: PaneSide, tx: &mut Tx) -> bool {
        let show_hidden = self.show_hidden;
        let prev_path = self.pane(side).selected_entry().map(|e| e.path.clone());
        *self.filter_edit_mut(side) = TextEdit::default();
        let cleared = self.pane_mut(side).clear_filter(show_hidden);
        if cleared {
            let scroll_y = self.pane(side).current_scroll_y();
            tx.scroll_to_instant(side.scroll_key(), 0.0, scroll_y);
            if let Some(target_y) = self.pane(side).target_scroll_for_selection() {
                self.pane(side).set_scroll_y(target_y);
                tx.scroll_to_instant(side.scroll_key(), 0.0, target_y);
            }
            if side == self.active && self.preview.is_some() {
                let next_path = self.pane(side).selected_entry().map(|e| e.path.clone());
                if prev_path != next_path {
                    self.refresh_preview_for_active(tx);
                }
            }
            tx.blur();
        }
        cleared
    }

    /// Moves selection down inside `side` while the quick-filter input retains keyboard focus.
    pub fn filter_move_down(&mut self, side: PaneSide, tx: &mut Tx) {
        self.set_active_pane(side);
        if self.pane_mut(side).move_down() {
            self.sync_active_scroll(tx);
            if self.preview.is_some() {
                self.refresh_preview_for_active(tx);
            }
        }
    }

    /// Moves selection up inside `side` while the quick-filter input retains keyboard focus.
    pub fn filter_move_up(&mut self, side: PaneSide, tx: &mut Tx) {
        self.set_active_pane(side);
        if self.pane_mut(side).move_up() {
            self.sync_active_scroll(tx);
            if self.preview.is_some() {
                self.refresh_preview_for_active(tx);
            }
        }
    }

    /// Intercepts navigation and dismissal keys while `side`'s quick-filter input has focus.
    pub fn handle_filter_input_key(&mut self, side: PaneSide, ev: &KeyEvent, tx: &mut Tx) -> bool {
        let no_mods = !ev.mods.cmd && !ev.mods.ctrl && !ev.mods.alt && !ev.mods.shift;
        let shift_only = ev.mods.shift && !ev.mods.cmd && !ev.mods.ctrl && !ev.mods.alt;
        let cmd_only = ev.mods.cmd && !ev.mods.ctrl && !ev.mods.alt && !ev.mods.shift;

        if cmd_only && is_char_key(&ev.key, tx.key_base(), '[') {
            let _ = self.go_back(side, tx);
            return true;
        }
        if cmd_only && is_char_key(&ev.key, tx.key_base(), ']') {
            let _ = self.go_forward(side, tx);
            return true;
        }
        if cmd_only && is_letter_key(&ev.key, tx.key_base(), 'f') {
            let edit = self.filter_edit_mut(side);
            edit.anchor = 0;
            edit.focus = edit.text.len();
            return true;
        }

        match &ev.key {
            Key::Escape if no_mods => {
                let _ = self.clear_quick_filter(side, tx);
                true
            }
            Key::Enter if shift_only => {
                self.blur_quick_filter(side, tx);
                true
            }
            Key::Down if no_mods => {
                self.filter_move_down(side, tx);
                true
            }
            Key::Up if no_mods => {
                self.filter_move_up(side, tx);
                true
            }
            Key::Tab if no_mods => {
                self.switch_active_pane(tx);
                true
            }
            _ => false,
        }
    }

    /// Clears any inline new-folder validation error once the user edits the folder name text.
    pub fn clear_new_folder_error(&mut self) {
        if let Some(meta) = self.new_folder.as_mut()
            && meta.error.take().is_some()
        {
            self.status_notice = None;
        }
    }

    /// Cancels inline new-folder creation without mutating the filesystem and restores focus.
    pub fn cancel_new_folder(&mut self, tx: &mut Tx) {
        if let Some(meta) = self.new_folder.take() {
            self.new_folder_edit = TextEdit::default();
            if meta.error.is_some() {
                self.status_notice = None;
            }
            tx.blur();
            self.flush_deferred_watch_refresh(tx);
        }
    }

    /// Validates and creates the requested folder off the UI thread.
    ///
    /// Returns `true` when creation was dispatched and the editor closed; returns `false` when
    /// validation or collision checks fail, preserving the user's input text.
    pub fn submit_new_folder(&mut self, tx: &mut Tx) -> bool {
        let Some(meta) = self.new_folder.as_ref() else {
            return false;
        };
        let meta_side = meta.side;
        let parent_dir = meta.parent_dir.clone();

        let trimmed = match ops::validate_entry_name(&self.new_folder_edit.text) {
            Ok(name) => name.to_owned(),
            Err(msg) => {
                if let Some(meta_mut) = self.new_folder.as_mut() {
                    meta_mut.error = Some(msg.clone());
                }
                self.status_notice = Some(msg);
                tx.focus(NEW_FOLDER_INPUT_KEY, true);
                return false;
            }
        };

        let exists = match &parent_dir {
            Location::Local(local_dir) => ops::entry_name_exists(local_dir, &trimmed),
            Location::Ssh(_) => crate::remote_ops::remote_name_exists_in_listing(
                &self.pane(meta_side).entries,
                &trimmed,
            ),
            Location::Zip(_) => false,
        };
        if exists {
            let msg = format!("\"{trimmed}\" already exists");
            if let Some(meta_mut) = self.new_folder.as_mut() {
                meta_mut.error = Some(msg.clone());
            }
            self.status_notice = Some(msg);
            tx.focus(NEW_FOLDER_INPUT_KEY, true);
            return false;
        }

        if !self.ensure_not_busy() {
            return false;
        }

        self.new_folder = None;
        self.new_folder_edit = TextEdit::default();
        tx.blur();

        self.status_notice = Some(format!("Creating folder \"{trimmed}\"…"));
        self.active_op = Some(ActiveOp::single());
        self.sync_standard_undo_menu();

        match parent_dir {
            Location::Local(local_parent) => {
                let Some(handle) = self.app_handle.clone() else {
                    let outcome = ops::execute_create_folder(&local_parent, &trimmed);
                    self.finish_op_outcome(outcome, tx);
                    return true;
                };
                self.spawn_op_worker("zeropane create folder", move || {
                    let outcome = ops::execute_create_folder(&local_parent, &trimmed);
                    handle.update_if(move |state, tx| {
                        state.finish_op_outcome(outcome, tx);
                        true
                    });
                });
            }
            Location::Ssh(remote_parent) => {
                let backend = Arc::clone(&self.ssh_backend);
                let run_sync = self.app_handle.is_none() || {
                    #[cfg(test)]
                    {
                        self.sync_remote_backend
                    }
                    #[cfg(not(test))]
                    {
                        false
                    }
                };
                if run_sync {
                    let outcome = crate::remote_ops::execute_remote_create_folder(
                        backend.as_ref(),
                        &remote_parent,
                        &trimmed,
                    );
                    self.finish_op_outcome(outcome, tx);
                    return true;
                }
                let Some(handle) = self.app_handle.clone() else {
                    return true;
                };
                self.spawn_op_worker("zeropane remote create folder", move || {
                    let outcome = crate::remote_ops::execute_remote_create_folder(
                        backend.as_ref(),
                        &remote_parent,
                        &trimmed,
                    );
                    handle.update_if(move |state, tx| {
                        state.finish_op_outcome(outcome, tx);
                        true
                    });
                });
            }
            Location::Zip(_) => {
                self.active_op = None;
                self.status_notice = Some("ZIP archives are read-only".to_owned());
                self.sync_standard_undo_menu();
                return false;
            }
        }
        true
    }

    /// Clears any inline new-file validation error once the user edits the file name text.
    pub fn clear_new_file_error(&mut self) {
        if let Some(meta) = self.new_file.as_mut()
            && meta.error.take().is_some()
        {
            self.status_notice = None;
        }
    }

    /// Cancels inline new-file creation without mutating the filesystem and restores focus.
    pub fn cancel_new_file(&mut self, tx: &mut Tx) {
        if let Some(meta) = self.new_file.take() {
            self.new_file_edit = TextEdit::default();
            if meta.error.is_some() {
                self.status_notice = None;
            }
            tx.blur();
            self.flush_deferred_watch_refresh(tx);
        }
    }

    /// Validates and creates the requested 0-byte file atomically off the UI thread.
    ///
    /// Returns `true` when creation was dispatched and the editor closed; returns `false` when
    /// validation or collision checks fail, preserving the user's input text.
    pub fn submit_new_file(&mut self, tx: &mut Tx) -> bool {
        let Some(meta) = self.new_file.as_ref() else {
            return false;
        };
        let meta_side = meta.side;
        let parent_dir = meta.parent_dir.clone();

        let trimmed = match ops::validate_entry_name(&self.new_file_edit.text) {
            Ok(name) => name.to_owned(),
            Err(msg) => {
                if let Some(meta_mut) = self.new_file.as_mut() {
                    meta_mut.error = Some(msg.clone());
                }
                self.status_notice = Some(msg);
                tx.focus(NEW_FILE_INPUT_KEY, true);
                return false;
            }
        };

        let exists = match &parent_dir {
            Location::Local(local_dir) => ops::entry_name_exists(local_dir, &trimmed),
            Location::Ssh(_) => crate::remote_ops::remote_name_exists_in_listing(
                &self.pane(meta_side).entries,
                &trimmed,
            ),
            Location::Zip(_) => false,
        };
        if exists {
            let msg = format!("\"{trimmed}\" already exists");
            if let Some(meta_mut) = self.new_file.as_mut() {
                meta_mut.error = Some(msg.clone());
            }
            self.status_notice = Some(msg);
            tx.focus(NEW_FILE_INPUT_KEY, true);
            return false;
        }

        if !self.ensure_not_busy() {
            return false;
        }

        self.new_file = None;
        self.new_file_edit = TextEdit::default();
        tx.blur();

        self.status_notice = Some(format!("Creating file \"{trimmed}\"…"));
        self.active_op = Some(ActiveOp::single());
        self.sync_standard_undo_menu();

        match parent_dir {
            Location::Local(local_parent) => {
                let Some(handle) = self.app_handle.clone() else {
                    let outcome = ops::execute_create_file(&local_parent, &trimmed);
                    self.finish_op_outcome(outcome, tx);
                    return true;
                };
                self.spawn_op_worker("zeropane create file", move || {
                    let outcome = ops::execute_create_file(&local_parent, &trimmed);
                    handle.update_if(move |state, tx| {
                        state.finish_op_outcome(outcome, tx);
                        true
                    });
                });
            }
            Location::Ssh(remote_parent) => {
                let backend = Arc::clone(&self.ssh_backend);
                let run_sync = self.app_handle.is_none() || {
                    #[cfg(test)]
                    {
                        self.sync_remote_backend
                    }
                    #[cfg(not(test))]
                    {
                        false
                    }
                };
                if run_sync {
                    let outcome = crate::remote_ops::execute_remote_create_file(
                        backend.as_ref(),
                        &remote_parent,
                        &trimmed,
                    );
                    self.finish_op_outcome(outcome, tx);
                    return true;
                }
                let Some(handle) = self.app_handle.clone() else {
                    return true;
                };
                self.spawn_op_worker("zeropane remote create file", move || {
                    let outcome = crate::remote_ops::execute_remote_create_file(
                        backend.as_ref(),
                        &remote_parent,
                        &trimmed,
                    );
                    handle.update_if(move |state, tx| {
                        state.finish_op_outcome(outcome, tx);
                        true
                    });
                });
            }
            Location::Zip(_) => {
                self.active_op = None;
                self.status_notice = Some("ZIP archives are read-only".to_owned());
                self.sync_standard_undo_menu();
                return false;
            }
        }
        true
    }

    /// Formats the active pane's directory path (`~`-abbreviated for local, POSIX path for remote).
    #[must_use]
    pub fn display_path(&self, side: PaneSide) -> String {
        self.pane(side)
            .cwd
            .header_path_label(self.home_dir.as_deref())
    }
}
