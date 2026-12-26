//! File transfer orchestration, clipboard copy/paste/move, Trash, conflicts, and bounded Undo/Redo.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};

use rune::{ClipboardContent, StandardUndoItem, StandardUndoState, Tx};

use crate::fs::EntryKind;
use crate::ops::{
    self, ConflictInfo, ConflictResolution, HistoryFailure, HistoryFailureKind, HistoryOutcome,
    MoveRecord, OpOutcome, TransferItem, TransferKind, UndoDirection, UndoEntry,
};
use crate::pane::PaneSide;

use super::{
    AppState, MAX_UNDO_HISTORY, path_is_same_or_descendant, rewrite_path_prefix, same_directory,
};

/// A single queued file transfer step (used for single cross-pane transfers and multi-file pastes).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QueuedTransfer {
    pub kind: TransferKind,
    pub item: TransferItem,
}

/// Conflict resolution remembered when "Apply to All" is enabled during a batch transfer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BatchConflictAction {
    KeepBoth,
    Overwrite,
    Skip,
}

/// Aggregated progress and conflict policy for a single or multi-item file transfer batch.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BatchProgress {
    pub kind: TransferKind,
    pub total: usize,
    pub completed: usize,
    pub skipped: usize,
    pub errors: Vec<String>,
    pub apply_all: Option<BatchConflictAction>,
    pub source_pane: Option<PaneSide>,
    /// Non-overwritten moves completed so far in this batch, committed as one `UndoEntry::Move`.
    pub recorded_moves: Vec<MoveRecord>,
}

impl BatchProgress {
    /// Creates progress tracking for a single transfer item.
    #[must_use]
    pub const fn single(kind: TransferKind) -> Self {
        Self {
            kind,
            total: 1,
            completed: 0,
            skipped: 0,
            errors: Vec::new(),
            apply_all: None,
            source_pane: None,
            recorded_moves: Vec::new(),
        }
    }

    /// Creates progress tracking for a batch of `total` transfer items.
    #[must_use]
    pub fn batch(kind: TransferKind, total: usize, source_pane: Option<PaneSide>) -> Self {
        Self {
            kind,
            total: total.max(1),
            completed: 0,
            skipped: 0,
            errors: Vec::new(),
            apply_all: None,
            source_pane,
            recorded_moves: Vec::new(),
        }
    }

    /// Returns `true` when this transfer originated from a multi-item batch (`total > 1`).
    #[must_use]
    pub const fn is_batch(&self) -> bool {
        self.total > 1
    }
}

/// Tracks an in-flight background file operation so concurrent conflicting mutations are guarded.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ActiveOp {
    pub remaining: VecDeque<QueuedTransfer>,
    pub progress: Option<BatchProgress>,
}

impl ActiveOp {
    pub(super) fn single() -> Self {
        Self {
            remaining: VecDeque::new(),
            progress: None,
        }
    }
}

/// Active destination name-conflict prompt rendered in the inline confirmation banner.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConflictPrompt {
    pub info: ConflictInfo,
    pub remaining: VecDeque<QueuedTransfer>,
    pub progress: BatchProgress,
    pub apply_to_all_checked: bool,
}

impl ConflictPrompt {
    /// Creates a single-item conflict prompt without batch controls.
    #[must_use]
    pub fn single(info: ConflictInfo) -> Self {
        let kind = info.kind;
        Self {
            info,
            remaining: VecDeque::new(),
            progress: BatchProgress::single(kind),
            apply_to_all_checked: false,
        }
    }

    /// Returns `true` when this conflict occurred inside a multi-item batch transfer.
    #[must_use]
    pub const fn is_batch(&self) -> bool {
        self.progress.is_batch()
    }

    /// Returns the number of items left in the batch including the currently conflicting entry.
    #[must_use]
    pub fn remaining_including_current(&self) -> usize {
        self.remaining.len() + 1
    }
}

impl AppState {
    /// (used when no editable text field has keyboard focus).
    #[must_use]
    pub fn standard_undo_state(&self) -> StandardUndoState {
        if self.active_op.is_some()
            || self.pending_conflict.is_some()
            || self.terminal_picker.is_some()
            || self.bookmarks_popover.is_some()
        {
            return StandardUndoState {
                undo: StandardUndoItem::disabled(),
                redo: StandardUndoItem::disabled(),
            };
        }

        let undo = match self.undo_stack.back() {
            Some(entry) => {
                StandardUndoItem::enabled_with_title(entry.menu_title(UndoDirection::Undo))
            }
            None => StandardUndoItem::disabled(),
        };
        let redo = match self.redo_stack.last() {
            Some(entry) => {
                StandardUndoItem::enabled_with_title(entry.menu_title(UndoDirection::Redo))
            }
            None => StandardUndoItem::disabled(),
        };

        StandardUndoState { undo, redo }
    }

    /// Synchronizes macOS standard `Edit -> Undo` / `Edit -> Redo` enablement and Finder-style
    /// titles with the current history, busy, and modal state.
    pub fn sync_standard_undo_menu(&self) {
        if let Some(handle) = self.app_handle.as_ref() {
            handle.set_standard_undo_state(Some(self.standard_undo_state()));
        }
    }

    /// Initiates a cross-pane copy (`F5`) or move (`F6`) from the active pane to the opposite pane,
    /// operating on all multi-selected entries (or the focused entry) in display order.
    pub fn trigger_cross_pane_transfer(&mut self, kind: TransferKind, tx: &mut Tx) {
        self.clear_type_ahead();
        if !self.ensure_not_busy() {
            return;
        }
        let targets = self.active_pane().action_targets();
        if targets.is_empty() {
            if self
                .active_pane()
                .selected_entry()
                .is_some_and(|entry| entry.kind == EntryKind::Parent)
            {
                self.status_notice = Some(format!(
                    "Cannot {} parent directory (..)",
                    kind.infinitive()
                ));
            } else {
                self.status_notice = Some("No item selected".to_owned());
            }
            return;
        }
        let dst_dir = self.pane(self.active.opposite()).cwd.clone();
        let queue: VecDeque<QueuedTransfer> = targets
            .into_iter()
            .map(|entry| QueuedTransfer {
                kind,
                item: TransferItem {
                    src: entry.path,
                    dst_dir: dst_dir.clone(),
                },
            })
            .collect();
        self.start_transfer_queue(queue, Some(self.active), tx);
    }

    /// Immediately moves the active pane's selected entry (or all multi-selected entries) to the
    /// macOS Trash (`F8` / `⌘⌫`).
    pub fn trigger_trash_selected(&mut self) {
        self.clear_type_ahead();
        if !self.ensure_not_busy() {
            return;
        }
        let targets = self.active_pane().action_targets();
        if targets.is_empty() {
            return;
        }

        if targets.len() == 1 {
            let entry = &targets[0];
            self.status_notice = Some(format!("Moving \"{}\" to Trash…", entry.name));
            self.active_op = Some(ActiveOp::single());
            self.sync_standard_undo_menu();

            let Some(handle) = self.app_handle.clone() else {
                return;
            };

            let path = entry.path.clone();
            let _ = rune::task::spawn("zeropane trash", move || {
                let outcome = ops::trash_entry(&path);
                handle.update_if(move |state, tx| {
                    state.finish_op_outcome(outcome, tx);
                    true
                });
            });
            return;
        }

        let paths: Vec<PathBuf> = targets.into_iter().map(|entry| entry.path).collect();
        self.status_notice = Some(format!("Moving {} items to Trash…", paths.len()));
        self.active_op = Some(ActiveOp::single());
        self.sync_standard_undo_menu();

        let Some(handle) = self.app_handle.clone() else {
            return;
        };

        let _ = rune::task::spawn("zeropane trash batch", move || {
            let outcome = ops::trash_entries(&paths);
            handle.update_if(move |state, tx| {
                state.finish_op_outcome(outcome, tx);
                true
            });
        });
    }

    /// Copies the active pane's selected entry (or all multi-selected entries) as macOS file URLs
    /// to the system clipboard (`⌘C`).
    pub fn copy_selected_to_clipboard(&mut self, tx: &mut Tx) {
        self.clear_type_ahead();
        let targets = self.active_pane().action_targets();
        if targets.is_empty() {
            if self
                .active_pane()
                .selected_entry()
                .is_some_and(|entry| entry.kind == EntryKind::Parent)
            {
                self.status_notice = Some("Cannot copy parent directory (..)".to_owned());
            } else {
                self.status_notice = Some("No item selected".to_owned());
            }
            return;
        }

        if targets.len() == 1 {
            let entry = &targets[0];
            let content =
                ClipboardContent::new(entry.name.clone()).with_files([entry.path.clone()]);
            tx.copy_rich(content);
            self.status_notice = Some(format!("Copied \"{}\" to clipboard", entry.name));
            return;
        }

        let label = targets
            .iter()
            .map(|entry| entry.name.as_str())
            .collect::<Vec<_>>()
            .join("\n");
        let paths: Vec<PathBuf> = targets.into_iter().map(|entry| entry.path).collect();
        let count = paths.len();
        let content = ClipboardContent::new(label).with_files(paths);
        tx.copy_rich(content);
        self.status_notice = Some(format!("Copied {count} items to clipboard"));
    }

    /// Reads file URLs from the macOS clipboard asynchronously and copies (`⌘V`) or moves (`⌥⌘V`)
    /// them into the active pane's current directory.
    pub fn paste_from_clipboard(&mut self, kind: TransferKind, tx: &mut Tx) {
        self.clear_type_ahead();
        if !self.ensure_not_busy() {
            return;
        }
        tx.read_clipboard(
            move |state: &mut AppState, content: &ClipboardContent, tx: &mut Tx| {
                state.handle_clipboard_files(kind, content.files(), tx);
            },
        );
    }

    /// Starts queued transfers for file paths delivered from the macOS clipboard.
    pub fn handle_clipboard_files(&mut self, kind: TransferKind, files: &[PathBuf], tx: &mut Tx) {
        if !self.ensure_not_busy() {
            return;
        }
        if files.is_empty() {
            self.status_notice = Some("No files in clipboard".to_owned());
            return;
        }
        let dst_dir = self.active_pane().cwd.clone();
        let queue: VecDeque<QueuedTransfer> = files
            .iter()
            .cloned()
            .map(|src| QueuedTransfer {
                kind,
                item: TransferItem {
                    src,
                    dst_dir: dst_dir.clone(),
                },
            })
            .collect();
        self.start_transfer_queue(queue, None, tx);
    }

    /// Resolves the active inline destination conflict prompt (`KeepBoth` or `Overwrite`).
    pub fn resolve_conflict(&mut self, resolution: ConflictResolution, tx: &mut Tx) {
        let Some(prompt) = self.pending_conflict.take() else {
            return;
        };
        if resolution == ConflictResolution::Overwrite && !prompt.info.allow_overwrite {
            self.pending_conflict = Some(prompt);
            return;
        }
        let mut progress = prompt.progress;
        if prompt.apply_to_all_checked && progress.is_batch() {
            progress.apply_all = Some(match resolution {
                ConflictResolution::KeepBoth => BatchConflictAction::KeepBoth,
                ConflictResolution::Overwrite => BatchConflictAction::Overwrite,
            });
        }
        let step = QueuedTransfer {
            kind: prompt.info.kind,
            item: TransferItem {
                src: prompt.info.src,
                dst_dir: prompt.info.dst_dir,
            },
        };
        self.run_transfer_step(step, Some(resolution), prompt.remaining, progress, tx);
    }

    /// Skips the conflicting entry in a batch transfer and continues remaining queued items (`S`).
    pub fn skip_conflict(&mut self, tx: &mut Tx) {
        let Some(prompt) = self.pending_conflict.take() else {
            return;
        };
        let mut progress = prompt.progress;
        if prompt.apply_to_all_checked && progress.is_batch() {
            progress.apply_all = Some(BatchConflictAction::Skip);
        }
        progress.skipped += 1;
        self.advance_or_finish_batch(prompt.remaining, progress, None, tx);
    }

    /// Toggles the "Apply to All" option on an active batch conflict prompt (`A`).
    pub fn toggle_conflict_apply_all(&mut self) {
        if let Some(prompt) = self.pending_conflict.as_mut()
            && prompt.is_batch()
            && !prompt.remaining.is_empty()
        {
            prompt.apply_to_all_checked = !prompt.apply_to_all_checked;
        }
    }

    /// Dismisses the active conflict banner without mutating remaining queued items.
    pub fn cancel_conflict(&mut self) {
        if let Some(prompt) = self.pending_conflict.take() {
            if !prompt.progress.recorded_moves.is_empty() {
                self.push_undo_entry(UndoEntry::Move(prompt.progress.recorded_moves));
            }
            if prompt.progress.completed > 0 {
                let verb = prompt.progress.kind.past_tense().to_lowercase();
                let count = prompt.progress.completed;
                let noun = if count == 1 { "item" } else { "items" };
                self.status_notice = Some(format!(
                    "Operation cancelled ({count} {noun} {verb} before cancelling)"
                ));
            } else {
                self.status_notice = Some("Operation cancelled".to_owned());
            }
            self.sync_standard_undo_menu();
        }
    }

    pub(super) fn push_undo_entry(&mut self, entry: UndoEntry) {
        self.redo_stack.clear();
        if self.undo_stack.len() >= MAX_UNDO_HISTORY {
            self.undo_stack.pop_front();
        }
        self.undo_stack.push_back(entry);
        self.sync_standard_undo_menu();
    }

    fn clear_redo_history(&mut self) {
        self.redo_stack.clear();
        self.sync_standard_undo_menu();
    }

    fn push_opposite_history(&mut self, direction: UndoDirection, entry: UndoEntry) {
        match direction {
            UndoDirection::Undo => self.redo_stack.push(entry),
            UndoDirection::Redo => {
                if self.undo_stack.len() >= MAX_UNDO_HISTORY {
                    self.undo_stack.pop_front();
                }
                self.undo_stack.push_back(entry);
            }
        }
        self.sync_standard_undo_menu();
    }

    fn restore_source_history(&mut self, direction: UndoDirection, entry: UndoEntry) {
        match direction {
            UndoDirection::Undo => self.undo_stack.push_back(entry),
            UndoDirection::Redo => self.redo_stack.push(entry),
        }
        self.sync_standard_undo_menu();
    }

    /// Undoes the most recent reversible file operation off the UI thread (`⌘Z`).
    pub fn trigger_undo(&mut self, tx: &mut Tx) {
        self.trigger_history(UndoDirection::Undo, tx);
    }

    /// Redoes the most recently undone file operation off the UI thread (`⇧⌘Z`).
    pub fn trigger_redo(&mut self, tx: &mut Tx) {
        self.trigger_history(UndoDirection::Redo, tx);
    }

    fn trigger_history(&mut self, direction: UndoDirection, tx: &mut Tx) {
        self.clear_type_ahead();
        if !self.ensure_not_busy() {
            return;
        }
        let next_entry = match direction {
            UndoDirection::Undo => self.undo_stack.pop_back(),
            UndoDirection::Redo => self.redo_stack.pop(),
        };
        let Some(entry) = next_entry else {
            self.status_notice = Some(
                match direction {
                    UndoDirection::Undo => "Nothing to undo",
                    UndoDirection::Redo => "Nothing to redo",
                }
                .to_owned(),
            );
            return;
        };

        self.status_notice = Some(format_history_busy_notice(direction, &entry));
        self.active_op = Some(ActiveOp::single());
        self.sync_standard_undo_menu();

        let Some(handle) = self.app_handle.clone() else {
            let outcome = ops::execute_history_entry(direction, &entry);
            self.finish_history_outcome(direction, entry, outcome, tx);
            return;
        };

        let task_name = match direction {
            UndoDirection::Undo => "zeropane undo",
            UndoDirection::Redo => "zeropane redo",
        };
        let _ = rune::task::spawn(task_name, move || {
            let outcome = ops::execute_history_entry(direction, &entry);
            handle.update_if(move |state, tx| {
                state.finish_history_outcome(direction, entry, outcome, tx);
                true
            });
        });
    }

    /// Applies the outcome of an off-thread undo or redo operation, updating stacks, refreshing
    /// affected panes and Quick Look, and reporting concise status bar feedback.
    pub fn finish_history_outcome(
        &mut self,
        direction: UndoDirection,
        entry: UndoEntry,
        outcome: HistoryOutcome,
        tx: &mut Tx,
    ) {
        self.active_op = None;
        let past = direction.past_tense();

        match outcome {
            HistoryOutcome::Moved { moved, failures } => {
                if moved.is_empty() {
                    if failures
                        .iter()
                        .any(|failure| failure.kind == HistoryFailureKind::Retryable)
                    {
                        self.restore_source_history(direction, entry);
                    }
                    self.status_notice = Some(format_history_move_failure(direction, &failures));
                    self.sync_standard_undo_menu();
                    return;
                }

                self.refresh_panes_after_history_moves(direction, &moved, tx);
                let moved_count = moved.len();
                let single_name = (moved_count == 1).then(|| {
                    let target = match direction {
                        UndoDirection::Undo => &moved[0].src,
                        UndoDirection::Redo => &moved[0].dst,
                    };
                    path_display_name(target)
                });
                self.push_opposite_history(direction, UndoEntry::Move(moved));

                self.status_notice = Some(if failures.is_empty() {
                    if let Some(name) = single_name {
                        format!("{past} move of \"{name}\"")
                    } else {
                        format!("{past} move of {moved_count} items")
                    }
                } else {
                    format_partial_history_move_summary(direction, moved_count, &failures)
                });
            }
            HistoryOutcome::Renamed { from, to } => {
                let to_name = path_display_name(&to);
                self.refresh_panes_after_rename(&from, &to, &to_name, tx);
                self.push_opposite_history(direction, entry);
                self.status_notice = Some(format!("{past} rename to \"{to_name}\""));
            }
            HistoryOutcome::RemovedFolder { path } => {
                let name = path_display_name(&path);
                for side in [PaneSide::Left, PaneSide::Right] {
                    let cwd = self.pane(side).cwd.clone();
                    if path.parent().is_some_and(|dir| same_directory(&cwd, dir))
                        || path_is_same_or_descendant(&cwd, &path)
                    {
                        self.pane_mut(side).clear_selection();
                    }
                }
                self.refresh_panes_after_removal(&path, tx);
                self.push_opposite_history(direction, entry);
                self.status_notice = Some(format!("{past} new folder \"{name}\""));
            }
            HistoryOutcome::RecreatedFolder { path } => {
                let name = path_display_name(&path);
                self.refresh_panes_after_create(&path, &name, tx);
                self.push_opposite_history(direction, entry);
                self.status_notice = Some(format!("{past} new folder \"{name}\""));
            }
            HistoryOutcome::Failed(failure) => {
                if failure.kind == HistoryFailureKind::Retryable {
                    self.restore_source_history(direction, entry);
                }
                self.status_notice = Some(failure.message);
            }
        }
        self.sync_standard_undo_menu();
    }

    fn refresh_panes_after_history_moves(
        &mut self,
        direction: UndoDirection,
        moved: &[MoveRecord],
        tx: &mut Tx,
    ) {
        for side in [PaneSide::Left, PaneSide::Right] {
            let cwd = self.pane(side).cwd.clone();
            let mut select_name: Option<String> = None;
            let mut in_src_or_inside = false;

            for record in moved {
                let (from, to) = match direction {
                    UndoDirection::Undo => (record.dst.as_path(), record.src.as_path()),
                    UndoDirection::Redo => (record.src.as_path(), record.dst.as_path()),
                };
                if to.parent().is_some_and(|dir| same_directory(&cwd, dir)) {
                    select_name = to.file_name().map(|n| n.to_string_lossy().into_owned());
                }
                if from.parent().is_some_and(|dir| same_directory(&cwd, dir))
                    || path_is_same_or_descendant(&cwd, from)
                {
                    in_src_or_inside = true;
                }
            }

            if in_src_or_inside {
                self.pane_mut(side).clear_selection();
            }
            if select_name.is_some() {
                self.refresh_pane(side, select_name, tx);
            } else if in_src_or_inside {
                self.refresh_pane(side, None, tx);
            }
        }
    }

    /// Applies the outcome of a finished background file operation, refreshes affected panes,
    /// and drains any remaining queued transfers.
    pub fn finish_op_outcome(&mut self, outcome: OpOutcome, tx: &mut Tx) {
        let (remaining, progress) = match self.active_op.take() {
            Some(op) => (op.remaining, op.progress),
            None => (VecDeque::new(), None),
        };

        match outcome {
            OpOutcome::Conflict(info) => {
                let mut progress = progress.unwrap_or_else(|| BatchProgress::single(info.kind));
                match progress.apply_all {
                    Some(BatchConflictAction::Skip) => {
                        progress.skipped += 1;
                        self.advance_or_finish_batch(remaining, progress, None, tx);
                        return;
                    }
                    Some(BatchConflictAction::KeepBoth) => {
                        let step = QueuedTransfer {
                            kind: info.kind,
                            item: TransferItem {
                                src: info.src,
                                dst_dir: info.dst_dir,
                            },
                        };
                        self.run_transfer_step(
                            step,
                            Some(ConflictResolution::KeepBoth),
                            remaining,
                            progress,
                            tx,
                        );
                        return;
                    }
                    Some(BatchConflictAction::Overwrite) if info.allow_overwrite => {
                        let step = QueuedTransfer {
                            kind: info.kind,
                            item: TransferItem {
                                src: info.src,
                                dst_dir: info.dst_dir,
                            },
                        };
                        self.run_transfer_step(
                            step,
                            Some(ConflictResolution::Overwrite),
                            remaining,
                            progress,
                            tx,
                        );
                        return;
                    }
                    Some(BatchConflictAction::Overwrite) => {
                        // Never allow "Apply to All" Overwrite to self-overwrite a same-dir copy.
                        progress.apply_all = None;
                    }
                    None => {}
                }

                self.dismiss_inline_editors(tx);
                self.pending_conflict = Some(ConflictPrompt {
                    info,
                    remaining,
                    progress,
                    apply_to_all_checked: false,
                });
                self.status_notice = None;
            }
            OpOutcome::Transferred {
                kind,
                src,
                dst,
                overwritten,
            } => {
                self.clear_redo_history();
                let dst_name = path_display_name(&dst);
                self.refresh_panes_after_transfer(kind, &src, &dst, tx);
                let mut progress = progress.unwrap_or_else(|| BatchProgress::single(kind));
                progress.completed += 1;
                if kind == TransferKind::Move && !overwritten {
                    progress.recorded_moves.push(MoveRecord { src, dst });
                }
                self.advance_or_finish_batch(remaining, progress, Some(&dst_name), tx);
            }
            OpOutcome::Trashed { path } => {
                self.clear_redo_history();
                let name = path_display_name(&path);
                self.active_pane_mut().clear_selection();
                self.refresh_panes_after_removal(&path, tx);
                self.status_notice = Some(format!("Moved \"{name}\" to Trash"));
            }
            OpOutcome::TrashedBatch { trashed, errors } => {
                self.active_pane_mut().clear_selection();
                if !trashed.is_empty() {
                    self.clear_redo_history();
                    self.refresh_panes_after_batch_removal(&trashed, tx);
                }
                self.status_notice = Some(format_trash_batch_summary(&trashed, &errors));
            }
            OpOutcome::Renamed { old_path, new_path } => {
                let new_name = path_display_name(&new_path);
                self.refresh_panes_after_rename(&old_path, &new_path, &new_name, tx);
                self.push_undo_entry(UndoEntry::Rename { old_path, new_path });
                self.status_notice = Some(format!("Renamed to \"{new_name}\""));
            }
            OpOutcome::CreatedFolder { path } => {
                let folder_name = path_display_name(&path);
                self.refresh_panes_after_create(&path, &folder_name, tx);
                self.push_undo_entry(UndoEntry::CreateFolder { path });
                if folder_name.starts_with('.') && !self.show_hidden {
                    self.status_notice = Some(format!(
                        "Created \"{folder_name}\" (hidden — press ⇧⌘. to show)"
                    ));
                } else {
                    self.status_notice = Some(format!("Created folder \"{folder_name}\""));
                }
            }
            OpOutcome::NoOp(msg) => {
                if let Some(mut progress) = progress
                    && progress.is_batch()
                {
                    progress.skipped += 1;
                    self.advance_or_finish_batch(remaining, progress, None, tx);
                } else {
                    self.status_notice = Some(msg);
                }
            }
            OpOutcome::Error(msg) => {
                if let Some(mut progress) = progress
                    && progress.is_batch()
                {
                    progress.errors.push(msg);
                    self.advance_or_finish_batch(remaining, progress, None, tx);
                } else {
                    self.status_notice = Some(msg);
                }
            }
        }
        self.sync_standard_undo_menu();
    }

    pub(super) fn ensure_not_busy(&mut self) -> bool {
        if self.active_op.is_some() {
            self.status_notice = Some("Another file operation is in progress".to_owned());
            return false;
        }
        self.pending_conflict.is_none()
    }

    pub(super) fn start_transfer_queue(
        &mut self,
        mut queue: VecDeque<QueuedTransfer>,
        source_pane: Option<PaneSide>,
        tx: &mut Tx,
    ) {
        let total = queue.len();
        let Some(first) = queue.pop_front() else {
            return;
        };
        let progress = BatchProgress::batch(first.kind, total, source_pane);
        self.run_transfer_step(first, None, queue, progress, tx);
    }

    fn advance_or_finish_batch(
        &mut self,
        mut remaining: VecDeque<QueuedTransfer>,
        progress: BatchProgress,
        last_dst_name: Option<&str>,
        tx: &mut Tx,
    ) {
        if let Some(next) = remaining.pop_front() {
            self.run_transfer_step(next, None, remaining, progress, tx);
            return;
        }
        if let Some(source_side) = progress.source_pane {
            self.pane_mut(source_side).clear_selection();
        }
        let summary = format_batch_transfer_summary(&progress, last_dst_name);
        if !progress.recorded_moves.is_empty() {
            self.push_undo_entry(UndoEntry::Move(progress.recorded_moves));
        }
        self.status_notice = Some(summary);
    }

    fn run_transfer_step(
        &mut self,
        step: QueuedTransfer,
        resolution: Option<ConflictResolution>,
        remaining: VecDeque<QueuedTransfer>,
        progress: BatchProgress,
        tx: &mut Tx,
    ) {
        let name = path_display_name(&step.item.src);
        let notice = if progress.is_batch() {
            let current = (progress.completed + progress.skipped + progress.errors.len() + 1)
                .min(progress.total);
            format!(
                "{} {current}/{} \"{name}\"…",
                step.kind.progressive(),
                progress.total
            )
        } else {
            format!("{} \"{name}\"…", step.kind.progressive())
        };
        self.status_notice = Some(notice);
        self.active_op = Some(ActiveOp {
            remaining,
            progress: Some(progress),
        });
        self.sync_standard_undo_menu();

        let kind = step.kind;
        let src = step.item.src;
        let dst_dir = step.item.dst_dir;

        let Some(handle) = self.app_handle.clone() else {
            let outcome = ops::execute_transfer(kind, &src, &dst_dir, resolution);
            self.finish_op_outcome(outcome, tx);
            return;
        };

        let task_name = match kind {
            TransferKind::Copy => "zeropane copy",
            TransferKind::Move => "zeropane move",
        };
        let _ = rune::task::spawn(task_name, move || {
            let outcome = ops::execute_transfer(kind, &src, &dst_dir, resolution);
            handle.update_if(move |state, tx| {
                state.finish_op_outcome(outcome, tx);
                true
            });
        });
    }

    fn refresh_panes_after_transfer(
        &mut self,
        kind: TransferKind,
        src: &Path,
        dst: &Path,
        tx: &mut Tx,
    ) {
        let src_parent = src.parent();
        let dst_parent = dst.parent();
        let dst_name = dst.file_name().map(|n| n.to_string_lossy().into_owned());

        for side in [PaneSide::Left, PaneSide::Right] {
            let cwd = self.pane(side).cwd.clone();
            let in_dst = dst_parent.is_some_and(|dir| same_directory(&cwd, dir));
            let in_src_parent = kind == TransferKind::Move
                && src_parent.is_some_and(|dir| same_directory(&cwd, dir));
            let inside_moved = kind == TransferKind::Move && path_is_same_or_descendant(&cwd, src);

            if in_dst {
                self.refresh_pane(side, dst_name.clone(), tx);
            } else if in_src_parent || inside_moved {
                self.refresh_pane(side, None, tx);
            }
        }
    }

    fn refresh_panes_after_removal(&mut self, removed_path: &Path, tx: &mut Tx) {
        self.refresh_panes_after_batch_removal(&[removed_path.to_path_buf()], tx);
    }

    pub(super) fn refresh_panes_after_batch_removal(
        &mut self,
        removed_paths: &[PathBuf],
        tx: &mut Tx,
    ) {
        for side in [PaneSide::Left, PaneSide::Right] {
            let cwd = self.pane(side).cwd.clone();
            let affected = removed_paths.iter().any(|removed_path| {
                let in_parent = removed_path
                    .parent()
                    .is_some_and(|dir| same_directory(&cwd, dir));
                in_parent || path_is_same_or_descendant(&cwd, removed_path)
            });
            if affected {
                self.refresh_pane(side, None, tx);
            }
        }
    }

    fn refresh_panes_after_rename(
        &mut self,
        old_path: &Path,
        new_path: &Path,
        new_name: &str,
        tx: &mut Tx,
    ) {
        let parent = new_path.parent();
        for side in [PaneSide::Left, PaneSide::Right] {
            self.pane_mut(side)
                .rewrite_history_prefix(|dir| rewrite_path_prefix(dir, old_path, new_path));
            let cwd = self.pane(side).cwd.clone();
            if parent.is_some_and(|dir| same_directory(&cwd, dir)) {
                self.refresh_pane(side, Some(new_name.to_owned()), tx);
            } else if let Some(updated_cwd) = rewrite_path_prefix(&cwd, old_path, new_path) {
                self.pane_mut(side).cwd = updated_cwd;
                self.refresh_pane(side, None, tx);
            }
        }
    }

    fn refresh_panes_after_create(&mut self, created_path: &Path, folder_name: &str, tx: &mut Tx) {
        let parent = created_path.parent();
        for side in [PaneSide::Left, PaneSide::Right] {
            let cwd = self.pane(side).cwd.clone();
            if parent.is_some_and(|dir| same_directory(&cwd, dir)) {
                let select_name = if side == self.active {
                    Some(folder_name.to_owned())
                } else {
                    None
                };
                self.refresh_pane(side, select_name, tx);
            }
        }
    }
}

fn format_history_busy_notice(direction: UndoDirection, entry: &UndoEntry) -> String {
    let verb = direction.progressive();
    match entry {
        UndoEntry::Move(records) => match records.as_slice() {
            [only] => {
                let path = match direction {
                    UndoDirection::Undo => &only.dst,
                    UndoDirection::Redo => &only.src,
                };
                format!("{verb} move of \"{}\"…", path_display_name(path))
            }
            many => format!("{verb} move of {} items…", many.len()),
        },
        UndoEntry::Rename { old_path, new_path } => {
            let path = match direction {
                UndoDirection::Undo => new_path,
                UndoDirection::Redo => old_path,
            };
            format!("{verb} rename of \"{}\"…", path_display_name(path))
        }
        UndoEntry::CreateFolder { path } => {
            format!("{verb} new folder \"{}\"…", path_display_name(path))
        }
    }
}

fn format_history_move_failure(direction: UndoDirection, failures: &[HistoryFailure]) -> String {
    match failures {
        [] => format!("Could not {} move", direction.infinitive()),
        [single] => single.message.clone(),
        [first, ..] => format!(
            "Could not {} move ({} failed: {})",
            direction.infinitive(),
            failures.len(),
            first.message
        ),
    }
}

fn format_partial_history_move_summary(
    direction: UndoDirection,
    moved_count: usize,
    failures: &[HistoryFailure],
) -> String {
    let past = direction.past_tense();
    let noun = if moved_count == 1 { "item" } else { "items" };
    let first_err = failures
        .first()
        .map_or("unknown error", |f| f.message.as_str());
    format!(
        "{past} move of {moved_count} {noun} ({} failed: {first_err})",
        failures.len()
    )
}

fn format_batch_transfer_summary(progress: &BatchProgress, last_dst_name: Option<&str>) -> String {
    if !progress.is_batch() {
        if progress.completed > 0 {
            let name = last_dst_name.unwrap_or_default();
            return format!("{} \"{name}\"", progress.kind.past_tense());
        }
        if progress.skipped > 0 {
            return "Skipped 1 item".to_owned();
        }
        if let Some(err) = progress.errors.first() {
            return err.clone();
        }
        return "Operation completed".to_owned();
    }

    let noun = |n: usize| if n == 1 { "item" } else { "items" };
    let mut details = Vec::new();
    if progress.skipped > 0 {
        details.push(format!("{} skipped", progress.skipped));
    }
    if !progress.errors.is_empty() {
        details.push(format!(
            "{} failed: {}",
            progress.errors.len(),
            progress.errors[0]
        ));
    }

    if progress.completed > 0 {
        let base = format!(
            "{} {} {}",
            progress.kind.past_tense(),
            progress.completed,
            noun(progress.completed)
        );
        if details.is_empty() {
            base
        } else {
            format!("{base} ({})", details.join(", "))
        }
    } else if progress.skipped > 0 {
        let base = format!("Skipped {} {}", progress.skipped, noun(progress.skipped));
        if progress.errors.is_empty() {
            base
        } else {
            format!(
                "{base} ({} failed: {})",
                progress.errors.len(),
                progress.errors[0]
            )
        }
    } else if progress.errors.len() == 1 {
        progress.errors[0].clone()
    } else if !progress.errors.is_empty() {
        format!(
            "Failed to {} {} items ({})",
            progress.kind.infinitive(),
            progress.errors.len(),
            progress.errors[0]
        )
    } else {
        "Operation completed".to_owned()
    }
}

fn path_display_name(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string())
}

fn format_trash_batch_summary(trashed: &[PathBuf], errors: &[String]) -> String {
    let noun = |n: usize| if n == 1 { "item" } else { "items" };
    if errors.is_empty() {
        return match trashed.len() {
            0 => "No items moved to Trash".to_owned(),
            1 => format!("Moved \"{}\" to Trash", path_display_name(&trashed[0])),
            n => format!("Moved {n} items to Trash"),
        };
    }

    if !trashed.is_empty() {
        let n = trashed.len();
        return format!(
            "Moved {n} {} to Trash ({} failed: {})",
            noun(n),
            errors.len(),
            errors[0]
        );
    }

    if errors.len() == 1 {
        errors[0].clone()
    } else {
        format!(
            "Failed to move {} items to Trash ({})",
            errors.len(),
            errors[0]
        )
    }
}
