//! File transfer orchestration, clipboard copy/paste/move, Trash, conflicts, and bounded Undo/Redo.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use rune::{AppHandle, ClipboardContent, StandardUndoItem, StandardUndoState, Tx};

use crate::archive;
use crate::fs::{self, DirEntry, EntryKind, entry_display_name};
use crate::location::{Location, RemotePath, ZipPath};
use crate::ops::{
    self, ConflictInfo, ConflictResolution, HistoryFailure, HistoryFailureKind, HistoryOutcome,
    MoveRecord, OpOutcome, TransferControl, TransferItem, TransferKind, TransferProgress,
    UndoDirection, UndoEntry,
};
use crate::pane::{PaneLoadState, PaneSide};
use crate::remote_ops;

use super::{
    AppState, MAX_UNDO_HISTORY, pane_side_index, path_is_same_or_descendant, rewrite_path_prefix,
    same_directory,
};

/// Delay before revealing the status-bar progress bar and `Cancel` button so fast APFS clones
/// and atomic renames complete without visual flicker.
pub const PROGRESS_SHOW_DELAY: Duration = Duration::from_millis(200);

/// Minimum interval between worker-emitted UI progress updates (at most ~10 updates/sec).
pub const PROGRESS_EMIT_INTERVAL: Duration = Duration::from_millis(100);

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
    /// Start timestamp for the current uninterrupted transfer run (used for delayed progress reveal).
    pub started_at: Instant,
    /// `true` once the batch has crossed `PROGRESS_SHOW_DELAY` and revealed the progress bar.
    pub progress_visible: bool,
}

impl BatchProgress {
    /// Creates progress tracking for a single transfer item.
    #[must_use]
    pub fn single(kind: TransferKind) -> Self {
        Self {
            kind,
            total: 1,
            completed: 0,
            skipped: 0,
            errors: Vec::new(),
            apply_all: None,
            source_pane: None,
            recorded_moves: Vec::new(),
            started_at: Instant::now(),
            progress_visible: false,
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
            started_at: Instant::now(),
            progress_visible: false,
        }
    }

    /// Returns `true` when this transfer originated from a multi-item batch (`total > 1`).
    #[must_use]
    pub const fn is_batch(&self) -> bool {
        self.total > 1
    }

    /// Returns the 1-based index of the currently executing item in this batch.
    #[must_use]
    pub fn current_item_index(&self) -> usize {
        (self.completed + self.skipped + self.errors.len() + 1).min(self.total)
    }
}

/// High-level operation verb displayed in the bottom status bar during long-running operations.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OpProgressKind {
    Copy,
    Move,
    Compress,
    Extract,
    Delete,
}

impl OpProgressKind {
    /// Progressive verb for busy status notices (e.g., `"Copying"`, `"Compressing"`, `"Deleting"`).
    #[must_use]
    pub const fn progressive(self) -> &'static str {
        match self {
            Self::Copy => "Copying",
            Self::Move => "Moving",
            Self::Compress => "Compressing",
            Self::Extract => "Extracting",
            Self::Delete => "Deleting",
        }
    }
}

impl From<TransferKind> for OpProgressKind {
    fn from(kind: TransferKind) -> Self {
        match kind {
            TransferKind::Copy => Self::Copy,
            TransferKind::Move => Self::Move,
        }
    }
}

/// Live progress snapshot displayed in the bottom status bar for long-running transfers and
/// archive operations.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LiveOpProgress {
    pub kind: OpProgressKind,
    pub entry_name: String,
    pub current_item: usize,
    pub total_items: usize,
    pub bytes_done: u64,
    pub bytes_total: Option<u64>,
    pub files_done: u64,
}

impl LiveOpProgress {
    /// Returns the rounded 0..=100 percentage of the active item when its byte total is known.
    #[must_use]
    pub fn item_percent(&self) -> Option<u8> {
        let total = self.bytes_total.filter(|&t| t > 0)?;
        let done = self.bytes_done.min(total);
        Some(
            ((done as f64 / total as f64) * 100.0)
                .round()
                .clamp(0.0, 100.0) as u8,
        )
    }

    /// Returns the normalized `0.0..=1.0` fill fraction for the status bar progress track,
    /// or `None` when total progress is indeterminate.
    #[must_use]
    pub fn fraction(&self) -> Option<f32> {
        if self.kind == OpProgressKind::Delete {
            return None;
        }
        if matches!(
            self.kind,
            OpProgressKind::Compress | OpProgressKind::Extract
        ) || self.total_items <= 1
        {
            let total = self.bytes_total.filter(|&t| t > 0)?;
            let done = self.bytes_done.min(total);
            return Some((done as f64 / total as f64).clamp(0.0, 1.0) as f32);
        }

        let done_items = self.current_item.saturating_sub(1);
        if let Some(total) = self.bytes_total.filter(|&t| t > 0) {
            let item_frac = (self.bytes_done.min(total) as f64 / total as f64).clamp(0.0, 1.0);
            Some(((done_items as f64 + item_frac) / self.total_items as f64).clamp(0.0, 1.0) as f32)
        } else if done_items > 0 {
            Some((done_items as f64 / self.total_items as f64).clamp(0.0, 1.0) as f32)
        } else {
            None
        }
    }

    /// Formats a concise status-bar summary (determinate or indeterminate).
    #[must_use]
    pub fn format_summary(&self) -> String {
        let prefix = match self.kind {
            OpProgressKind::Compress if self.total_items > 1 => {
                format!("Compressing {} items", self.total_items)
            }
            OpProgressKind::Delete if self.total_items > 1 => {
                format!("Deleting {} items", self.total_items)
            }
            OpProgressKind::Compress | OpProgressKind::Extract | OpProgressKind::Delete => {
                format!("{} \"{}\"", self.kind.progressive(), self.entry_name)
            }
            OpProgressKind::Copy | OpProgressKind::Move if self.total_items > 1 => {
                format!(
                    "{} {}/{} \"{}\"",
                    self.kind.progressive(),
                    self.current_item,
                    self.total_items,
                    self.entry_name
                )
            }
            OpProgressKind::Copy | OpProgressKind::Move => {
                format!("{} \"{}\"", self.kind.progressive(), self.entry_name)
            }
        };

        if self.kind == OpProgressKind::Delete {
            return if self.files_done > 0 {
                let item_noun = if self.files_done == 1 {
                    "item"
                } else {
                    "items"
                };
                format!("{prefix} — {} {item_noun}", self.files_done)
            } else {
                format!("{prefix}…")
            };
        }

        if let Some(total) = self.bytes_total.filter(|&t| t > 0) {
            let pct = self.item_percent().unwrap_or(0);
            let done = fs::format_bytes(self.bytes_done.min(total));
            let total_label = fs::format_bytes(total);
            format!("{prefix} — {pct}% ({done} / {total_label})")
        } else if self.bytes_done > 0 || self.files_done > 0 {
            let done = fs::format_bytes(self.bytes_done);
            if self.files_done > 0 {
                let file_noun = if self.files_done == 1 {
                    "file"
                } else {
                    "files"
                };
                format!("{prefix} — {done} ({} {file_noun})", self.files_done)
            } else {
                format!("{prefix} — {done}")
            }
        } else {
            format!("{prefix}…")
        }
    }
}

/// Tracks an in-flight background file operation so concurrent conflicting mutations are guarded
/// and long-running transfers can display delayed progress and cooperative cancellation.
#[derive(Clone, Debug)]
pub struct ActiveOp {
    pub op_id: u64,
    pub remaining: VecDeque<QueuedTransfer>,
    pub progress: Option<BatchProgress>,
    pub active_step: Option<TransferItem>,
    pub source_pane: Option<PaneSide>,
    pub control: Option<TransferControl>,
    pub started_at: Instant,
    pub progress_visible: bool,
    pub cancelling: bool,
    pub live_progress: Option<LiveOpProgress>,
}

impl ActiveOp {
    pub(super) fn single() -> Self {
        Self::single_for_pane(None)
    }

    pub(super) fn single_for_pane(source_pane: Option<PaneSide>) -> Self {
        Self {
            op_id: 0,
            remaining: VecDeque::new(),
            progress: None,
            active_step: None,
            source_pane,
            control: None,
            started_at: Instant::now(),
            progress_visible: false,
            cancelling: false,
            live_progress: None,
        }
    }

    /// Constructs a cancellable transfer `ActiveOp` (used by transfer execution, tests, and
    /// headless devtools scenes).
    #[must_use]
    pub fn for_transfer(
        op_id: u64,
        remaining: VecDeque<QueuedTransfer>,
        progress: BatchProgress,
        active_step: TransferItem,
        control: TransferControl,
        live_progress: LiveOpProgress,
    ) -> Self {
        let started_at = progress.started_at;
        let progress_visible = progress.progress_visible;
        let source_pane = progress.source_pane;
        Self {
            op_id,
            remaining,
            progress: Some(progress),
            active_step: Some(active_step),
            source_pane,
            control: Some(control),
            started_at,
            progress_visible,
            cancelling: false,
            live_progress: Some(live_progress),
        }
    }

    /// Constructs a cancellable archive (`Compress` / `Extract`) `ActiveOp`.
    #[must_use]
    pub fn for_archive(
        op_id: u64,
        control: TransferControl,
        live_progress: LiveOpProgress,
        progress_visible: bool,
    ) -> Self {
        Self {
            op_id,
            remaining: VecDeque::new(),
            progress: None,
            active_step: None,
            source_pane: None,
            control: Some(control),
            started_at: Instant::now(),
            progress_visible,
            cancelling: false,
            live_progress: Some(live_progress),
        }
    }

    /// Constructs a cancellable remote permanent-delete `ActiveOp`.
    #[must_use]
    pub fn for_remote_delete(
        op_id: u64,
        source_pane: PaneSide,
        control: TransferControl,
        live_progress: LiveOpProgress,
        progress_visible: bool,
    ) -> Self {
        Self {
            op_id,
            remaining: VecDeque::new(),
            progress: None,
            active_step: None,
            source_pane: Some(source_pane),
            control: Some(control),
            started_at: Instant::now(),
            progress_visible,
            cancelling: false,
            live_progress: Some(live_progress),
        }
    }

    fn with_source_pane(mut self, source_pane: PaneSide) -> Self {
        self.source_pane = Some(source_pane);
        self
    }

    /// Returns `true` when the status bar should display the compact progress track and Cancel
    /// button for this operation.
    #[must_use]
    pub const fn shows_progress_bar(&self) -> bool {
        self.progress_visible && self.control.is_some() && self.live_progress.is_some()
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
    #[cfg(any(test, feature = "devtools"))]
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

/// Pending permanent deletion confirmation prompt rendered above the status bar for remote
/// SSH panes (which have no macOS Trash recovery).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RemoteDeletePrompt {
    pub source_pane: PaneSide,
    pub targets: Vec<RemotePath>,
    pub display_names: Vec<String>,
}

impl RemoteDeletePrompt {
    /// Returns the SSH target display label (`[user@]host[:port]`) for the banner copy.
    #[must_use]
    pub fn host_label(&self) -> String {
        self.targets
            .first()
            .map_or_else(|| "remote host".to_owned(), |t| t.target.display_label())
    }
}

/// In-memory clipboard slot holding entries copied from a remote SSH pane or read-only virtual
/// `.zip` pane (`⌘C`).
///
/// Automatically yields to the macOS system clipboard whenever local file URLs are present.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum InternalClipboard {
    Remote(Vec<RemotePath>),
    Zip(Vec<ZipPath>),
}

impl InternalClipboard {
    /// Returns the number of clipboard items stored.
    #[must_use]
    pub fn len(&self) -> usize {
        match self {
            Self::Remote(items) => items.len(),
            Self::Zip(items) => items.len(),
        }
    }

    /// Returns `true` when no items are stored.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Returns `true` when paste-move (`⌥⌘V` / `Move Items Here`) is permitted for these entries.
    #[must_use]
    pub const fn supports_move(&self) -> bool {
        matches!(self, Self::Remote(_))
    }
}

impl AppState {
    /// Computes native macOS `Edit -> Undo` / `Edit -> Redo` enablement and Finder-style titles
    /// (used when no editable text field has keyboard focus).
    #[must_use]
    pub fn standard_undo_state(&self) -> StandardUndoState {
        if self.active_op.is_some()
            || self.has_modal_banner()
            || self.terminal_picker.is_some()
            || self.editor_picker.is_some()
            || self.connect_server.is_some()
            || self.bookmarks_popover.is_some()
        {
            return StandardUndoState::disabled();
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

        StandardUndoState::new(undo, redo)
    }

    /// Synchronizes macOS standard `Edit -> Undo` / `Edit -> Redo` enablement and Finder-style
    /// titles with the current history, busy, and modal state.
    pub fn sync_standard_undo_menu(&self) {
        if let Some(handle) = self.app_handle.as_ref() {
            handle.set_standard_undo_state(Some(self.standard_undo_state()));
        }
    }

    fn active_action_targets_or_notice(
        &mut self,
        parent_verb: &str,
        empty_notice: &str,
    ) -> Option<Vec<DirEntry>> {
        let targets = self.active_pane().action_targets();
        if targets.is_empty() {
            if self
                .active_pane()
                .selected_entry()
                .is_some_and(|entry| entry.kind == EntryKind::Parent)
            {
                self.status_notice = Some(format!("Cannot {parent_verb} parent directory (..)"));
            } else {
                self.status_notice = Some(empty_notice.to_owned());
            }
            return None;
        }
        Some(targets)
    }

    /// Initiates a cross-pane copy (`F5`) or move (`F6`) from the active pane to the opposite pane,
    /// operating on all multi-selected entries (or the focused entry) in display order across any
    /// combination of local, remote SSH, and read-only virtual `.zip` (Copy-only) source panes.
    pub fn trigger_cross_pane_transfer(&mut self, kind: TransferKind, tx: &mut Tx) {
        if self.window_closed {
            return;
        }
        self.clear_type_ahead();
        if !self.ensure_not_busy() {
            return;
        }
        if self.active_pane().is_zip() && kind == TransferKind::Move {
            self.status_notice = Some("ZIP archives are read-only".to_owned());
            return;
        }
        let Some(targets) =
            self.active_action_targets_or_notice(kind.infinitive(), "No item selected")
        else {
            return;
        };
        let opposite = self.pane(self.active.opposite());
        if opposite.is_zip() {
            self.status_notice = Some(format!(
                "Cannot {} into ZIP archive — ZIP archives are read-only",
                kind.infinitive()
            ));
            tx.instant();
            return;
        }
        if matches!(opposite.load_state, PaneLoadState::Error(_)) {
            self.status_notice = Some("Destination folder is unavailable".to_owned());
            return;
        }
        let dst_dir = opposite.cwd.clone();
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

    /// Compresses the active pane's selected entry (or all multi-selected entries) into a
    /// Finder-compatible `.zip` archive in the active pane's current directory off the UI thread.
    pub fn trigger_compress_selected(&mut self, tx: &mut Tx) {
        if self.window_closed {
            return;
        }
        self.clear_type_ahead();
        if !self.ensure_not_busy() {
            return;
        }
        if self.active_pane().is_zip() {
            self.status_notice = Some("ZIP archives are read-only".to_owned());
            tx.instant();
            return;
        }
        if matches!(self.active_pane().load_state, PaneLoadState::Error(_)) {
            self.status_notice = Some("Cannot compress in an unreadable folder".to_owned());
            return;
        }
        let Some(targets) = self.active_action_targets_or_notice("compress", "No item selected")
        else {
            return;
        };

        let source_pane = self.active;
        let Some(dst_dir) = self.active_pane().local_cwd().map(Path::to_path_buf) else {
            self.status_notice = Some("Compress is only available for local folders".to_owned());
            return;
        };
        let sources: Vec<PathBuf> = targets
            .iter()
            .filter_map(|entry| entry.as_local_path().map(Path::to_path_buf))
            .collect();
        let total_items = sources.len();
        let entry_name = targets[0].name.clone();
        let live_progress = LiveOpProgress {
            kind: OpProgressKind::Compress,
            entry_name,
            current_item: 1,
            total_items,
            bytes_done: 0,
            bytes_total: None,
            files_done: 0,
        };
        let notice = live_progress.format_summary();
        let op_id = self.allocate_op_id();
        let control = TransferControl::new();
        let worker_control = control.clone();

        if self.app_handle.is_some() {
            tx.wake_after(PROGRESS_SHOW_DELAY);
        }

        self.status_notice = Some(notice);
        self.active_op = Some(
            ActiveOp::for_archive(op_id, control, live_progress, false)
                .with_source_pane(source_pane),
        );
        self.sync_standard_undo_menu();

        let started_at = Instant::now();
        let Some(handle) = self.app_handle.clone() else {
            let outcome = archive::compress_entries_with_progress(
                &sources,
                &dst_dir,
                &worker_control,
                |_| {},
            );
            self.finish_op_outcome(outcome, tx);
            return;
        };

        self.spawn_op_worker("zeropane compress", move || {
            let mut emit = make_progress_emitter(&handle, op_id, &worker_control, started_at);
            let outcome = archive::compress_entries_with_progress(
                &sources,
                &dst_dir,
                &worker_control,
                |snap| emit(snap),
            );
            handle.update_if(move |state, tx| {
                state.finish_op_outcome(outcome, tx);
                true
            });
        });
    }

    /// Extracts the active pane's single selected `.zip` archive in place off the UI thread.
    pub fn trigger_extract_selected(&mut self, tx: &mut Tx) {
        if self.window_closed {
            return;
        }
        self.clear_type_ahead();
        if !self.ensure_not_busy() {
            return;
        }
        if self.active_pane().is_zip() {
            self.status_notice =
                Some("Extract is only available for local .zip archives".to_owned());
            return;
        }
        if matches!(self.active_pane().load_state, PaneLoadState::Error(_)) {
            self.status_notice = Some("Cannot extract in an unreadable folder".to_owned());
            return;
        }
        let Some(targets) =
            self.active_action_targets_or_notice("extract", "No .zip archive selected")
        else {
            return;
        };
        if targets.len() != 1 {
            self.status_notice = Some("Select a single .zip archive to extract".to_owned());
            return;
        }

        let entry = &targets[0];
        if !archive::is_zip_entry(entry) {
            self.status_notice = Some(format!("\"{}\" is not a .zip archive", entry.name));
            return;
        }

        let source_pane = self.active;
        let Some(archive_path) = entry.as_local_path().map(Path::to_path_buf) else {
            self.status_notice = Some("Extract is only available for local folders".to_owned());
            return;
        };
        let live_progress = LiveOpProgress {
            kind: OpProgressKind::Extract,
            entry_name: entry.name.clone(),
            current_item: 1,
            total_items: 1,
            bytes_done: 0,
            bytes_total: None,
            files_done: 0,
        };
        let notice = live_progress.format_summary();
        let op_id = self.allocate_op_id();
        let control = TransferControl::new();
        let worker_control = control.clone();

        if self.app_handle.is_some() {
            tx.wake_after(PROGRESS_SHOW_DELAY);
        }

        self.status_notice = Some(notice);
        self.active_op = Some(
            ActiveOp::for_archive(op_id, control, live_progress, false)
                .with_source_pane(source_pane),
        );
        self.sync_standard_undo_menu();

        let started_at = Instant::now();
        let Some(handle) = self.app_handle.clone() else {
            let outcome =
                archive::extract_archive_with_progress(&archive_path, &worker_control, |_| {});
            self.finish_op_outcome(outcome, tx);
            return;
        };

        self.spawn_op_worker("zeropane extract", move || {
            let mut emit = make_progress_emitter(&handle, op_id, &worker_control, started_at);
            let outcome =
                archive::extract_archive_with_progress(&archive_path, &worker_control, |snap| {
                    emit(snap);
                });
            handle.update_if(move |state, tx| {
                state.finish_op_outcome(outcome, tx);
                true
            });
        });
    }

    /// Moves the active pane's selected local entries to the macOS Trash, or opens the inline
    /// permanent-delete confirmation banner when the active pane is a remote SSH pane (`F8` / `⌘⌫`).
    pub fn trigger_trash_selected(&mut self, tx: &mut Tx) {
        if self.window_closed {
            return;
        }
        self.clear_type_ahead();
        if !self.ensure_not_busy() {
            return;
        }
        if self.active_pane().is_zip() {
            self.status_notice = Some("ZIP archives are read-only".to_owned());
            tx.instant();
            return;
        }
        let targets = self.active_pane().action_targets();
        if targets.is_empty() {
            if self
                .active_pane()
                .selected_entry()
                .is_some_and(|entry| entry.kind == EntryKind::Parent)
            {
                self.status_notice = Some("Cannot delete parent directory (..)".to_owned());
            }
            return;
        }

        let source_pane = self.active;
        if self.active_pane().is_remote() {
            let remote_targets: Vec<RemotePath> = targets
                .iter()
                .filter_map(|entry| entry.path.as_ssh().cloned())
                .collect();
            if remote_targets.is_empty() {
                return;
            }
            let display_names: Vec<String> = targets.into_iter().map(|entry| entry.name).collect();
            self.dismiss_transient_ui(tx);
            self.pending_remote_delete = Some(RemoteDeletePrompt {
                source_pane,
                targets: remote_targets,
                display_names,
            });
            self.status_notice = None;
            self.sync_standard_undo_menu();
            return;
        }
        if targets.len() == 1 {
            let entry = &targets[0];
            let Some(path) = entry.as_local_path().map(Path::to_path_buf) else {
                return;
            };
            self.status_notice = Some(format!("Moving \"{}\" to Trash…", entry.name));
            self.active_op = Some(ActiveOp::single_for_pane(Some(source_pane)));
            self.sync_standard_undo_menu();

            let Some(handle) = self.app_handle.clone() else {
                return;
            };

            self.spawn_op_worker("zeropane trash", move || {
                let outcome = ops::trash_entry(&path);
                handle.update_if(move |state, tx| {
                    state.finish_op_outcome(outcome, tx);
                    true
                });
            });
            return;
        }

        let paths: Vec<PathBuf> = targets
            .into_iter()
            .filter_map(|entry| entry.as_local_path().map(Path::to_path_buf))
            .collect();
        self.status_notice = Some(format!("Moving {} items to Trash…", paths.len()));
        self.active_op = Some(ActiveOp::single_for_pane(Some(source_pane)));
        self.sync_standard_undo_menu();

        let Some(handle) = self.app_handle.clone() else {
            return;
        };

        self.spawn_op_worker("zeropane trash batch", move || {
            let outcome = ops::trash_entries(&paths);
            handle.update_if(move |state, tx| {
                state.finish_op_outcome(outcome, tx);
                true
            });
        });
    }

    /// Confirms the active inline remote permanent-delete prompt (`[D]` or `Delete Permanently`
    /// button) and launches recursive off-thread deletion with cooperative `Escape` cancellation.
    pub fn confirm_remote_delete(&mut self, tx: &mut Tx) {
        let Some(prompt) = self.pending_remote_delete.take() else {
            return;
        };
        if prompt.targets.is_empty() {
            self.sync_standard_undo_menu();
            return;
        }

        let entry_name = prompt
            .display_names
            .first()
            .cloned()
            .unwrap_or_else(|| prompt.targets[0].display_name().to_owned());
        let total_items = prompt.targets.len();
        let live_progress = LiveOpProgress {
            kind: OpProgressKind::Delete,
            entry_name,
            current_item: 1,
            total_items,
            bytes_done: 0,
            bytes_total: None,
            files_done: 0,
        };
        let notice = live_progress.format_summary();
        let op_id = self.allocate_op_id();
        let control = TransferControl::new();
        let worker_control = control.clone();
        let started_at = Instant::now();

        if self.app_handle.is_some() {
            tx.wake_after(PROGRESS_SHOW_DELAY);
        }

        self.status_notice = Some(notice);
        self.active_op = Some(ActiveOp::for_remote_delete(
            op_id,
            prompt.source_pane,
            control,
            live_progress,
            false,
        ));
        self.sync_standard_undo_menu();

        let targets = prompt.targets;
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
            let outcome = remote_ops::delete_remote_entries_with_progress(
                backend.as_ref(),
                &targets,
                &worker_control,
                |_| {},
            );
            self.finish_op_outcome(outcome, tx);
            return;
        }

        let Some(handle) = self.app_handle.clone() else {
            return;
        };
        self.spawn_op_worker("zeropane remote delete", move || {
            let mut emit = make_progress_emitter(&handle, op_id, &worker_control, started_at);
            let outcome = remote_ops::delete_remote_entries_with_progress(
                backend.as_ref(),
                &targets,
                &worker_control,
                |snap| emit(snap),
            );
            handle.update_if(move |state, tx| {
                state.finish_op_outcome(outcome, tx);
                true
            });
        });
    }

    /// Cancels the active inline remote permanent-delete confirmation banner safely (`Esc`).
    pub fn cancel_remote_delete(&mut self) {
        if self.pending_remote_delete.take().is_some() {
            self.status_notice = Some("Deletion cancelled".to_owned());
            self.sync_standard_undo_menu();
        }
    }

    /// Copies the active pane's selected entry (or all multi-selected entries) to the clipboard
    /// (`⌘C`): macOS file URLs for local panes (clearing any internal clipboard), or zeropane's
    /// in-memory clipboard for remote SSH and virtual `.zip` panes (clearing stale macOS file URLs
    /// via plain text copy so precedence stays deterministic with zero polling).
    pub fn copy_selected_to_clipboard(&mut self, tx: &mut Tx) {
        if self.window_closed {
            return;
        }
        self.clear_type_ahead();
        let Some(targets) = self.active_action_targets_or_notice("copy", "No item selected") else {
            return;
        };

        if self.active_pane().is_zip() {
            let label = targets
                .iter()
                .map(|entry| entry.name.as_str())
                .collect::<Vec<_>>()
                .join("\n");
            let single_name = (targets.len() == 1).then(|| targets[0].name.clone());
            let items: Vec<ZipPath> = targets
                .into_iter()
                .filter_map(|entry| entry.path.as_zip().cloned())
                .collect();
            if items.is_empty() {
                return;
            }
            let count = items.len();
            self.internal_clipboard = Some(InternalClipboard::Zip(items));
            // Writing plain text without `.with_files(...)` clears any stale local file URLs from
            // the macOS pasteboard so subsequent `⌘V` deterministically prefers these `.zip` items
            // until the user copies local files again.
            tx.copy_rich(ClipboardContent::new(label));
            self.status_notice = Some(if let Some(name) = single_name {
                format!("Copied \"{name}\" to clipboard")
            } else {
                format!("Copied {count} items to clipboard")
            });
            return;
        }

        if self.active_pane().is_remote() {
            let label = targets
                .iter()
                .map(|entry| entry.name.as_str())
                .collect::<Vec<_>>()
                .join("\n");
            let single_name = (targets.len() == 1).then(|| targets[0].name.clone());
            let items: Vec<RemotePath> = targets
                .into_iter()
                .filter_map(|entry| entry.path.as_ssh().cloned())
                .collect();
            if items.is_empty() {
                return;
            }
            let count = items.len();
            self.internal_clipboard = Some(InternalClipboard::Remote(items));
            // Writing plain text without `.with_files(...)` clears any stale local file URLs from
            // the macOS pasteboard so subsequent `⌘V` deterministically prefers these remote items
            // until the user copies local files again.
            tx.copy_rich(ClipboardContent::new(label));
            self.status_notice = Some(if let Some(name) = single_name {
                format!("Copied \"{name}\" to clipboard")
            } else {
                format!("Copied {count} items to clipboard")
            });
            return;
        }

        self.internal_clipboard = None;
        if targets.len() == 1 {
            let entry = &targets[0];
            let Some(path) = entry.as_local_path().map(Path::to_path_buf) else {
                return;
            };
            let content = ClipboardContent::new(entry.name.clone()).with_files([path]);
            tx.copy_rich(content);
            self.status_notice = Some(format!("Copied \"{}\" to clipboard", entry.name));
            return;
        }

        let label = targets
            .iter()
            .map(|entry| entry.name.as_str())
            .collect::<Vec<_>>()
            .join("\n");
        let paths: Vec<PathBuf> = targets
            .into_iter()
            .filter_map(|entry| entry.as_local_path().map(Path::to_path_buf))
            .collect();
        let count = paths.len();
        let content = ClipboardContent::new(label).with_files(paths);
        tx.copy_rich(content);
        self.status_notice = Some(format!("Copied {count} items to clipboard"));
    }

    /// Reads file URLs from the macOS clipboard asynchronously (falling back to zeropane's
    /// in-memory remote clipboard when no local file URLs are present) and copies (`⌘V`) or moves
    /// (`⌥⌘V`) them into the active local or remote pane's current directory.
    pub fn paste_from_clipboard(&mut self, kind: TransferKind, tx: &mut Tx) {
        if self.window_closed {
            return;
        }
        self.clear_type_ahead();
        if !self.ensure_not_busy() {
            return;
        }
        if self.active_pane().is_zip() {
            self.status_notice =
                Some("Cannot paste into ZIP archive — ZIP archives are read-only".to_owned());
            tx.instant();
            return;
        }
        if matches!(self.active_pane().load_state, PaneLoadState::Error(_)) {
            self.status_notice = Some("Destination folder is unavailable".to_owned());
            return;
        }
        tx.read_clipboard(
            move |state: &mut AppState, content: &ClipboardContent, tx: &mut Tx| {
                state.handle_clipboard_files(kind, content.files(), tx);
            },
        );
    }

    /// Starts queued transfers for file paths delivered from the macOS clipboard, or falls back
    /// to zeropane's in-memory remote clipboard when system file URLs are absent.
    pub fn handle_clipboard_files(&mut self, kind: TransferKind, files: &[PathBuf], tx: &mut Tx) {
        if !self.ensure_not_busy() {
            return;
        }
        if matches!(self.active_pane().load_state, PaneLoadState::Error(_)) {
            self.status_notice = Some("Destination folder is unavailable".to_owned());
            return;
        }
        let dst_dir = self.active_pane().cwd.clone();
        if dst_dir.is_zip() {
            self.status_notice = Some("ZIP archives are read-only".to_owned());
            return;
        }
        if !files.is_empty() {
            // Newer local files on the macOS clipboard take precedence over any older virtual copy.
            self.internal_clipboard = None;
            let queue: VecDeque<QueuedTransfer> = files
                .iter()
                .cloned()
                .map(|src| QueuedTransfer {
                    kind,
                    item: TransferItem {
                        src: Location::Local(src),
                        dst_dir: dst_dir.clone(),
                    },
                })
                .collect();
            self.start_transfer_queue(queue, None, tx);
            return;
        }

        if let Some(clip) = self.internal_clipboard.clone()
            && !clip.is_empty()
        {
            match clip {
                InternalClipboard::Remote(items) => {
                    let queue: VecDeque<QueuedTransfer> = items
                        .into_iter()
                        .map(|src| QueuedTransfer {
                            kind,
                            item: TransferItem {
                                src: Location::Ssh(src),
                                dst_dir: dst_dir.clone(),
                            },
                        })
                        .collect();
                    self.start_transfer_queue(queue, None, tx);
                }
                InternalClipboard::Zip(items) => {
                    if kind == TransferKind::Move {
                        self.status_notice =
                            Some("ZIP archives are read-only — press ⌘V to copy".to_owned());
                        return;
                    }
                    let queue: VecDeque<QueuedTransfer> = items
                        .into_iter()
                        .map(|src| QueuedTransfer {
                            kind: TransferKind::Copy,
                            item: TransferItem {
                                src: Location::Zip(src),
                                dst_dir: dst_dir.clone(),
                            },
                        })
                        .collect();
                    self.start_transfer_queue(queue, None, tx);
                }
            }
            return;
        }

        self.status_notice = Some("No files in clipboard".to_owned());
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
        // Reset reveal timer after pausing on a conflict banner so fast APFS clones stay flicker-free.
        progress.started_at = Instant::now();
        progress.progress_visible = false;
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
        progress.started_at = Instant::now();
        progress.progress_visible = false;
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
        if self.window_closed {
            return;
        }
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
        let entry_fallback = entry.clone();
        if let Err(err) = rune::task::spawn(task_name, move || {
            let outcome = ops::execute_history_entry(direction, &entry);
            handle.update_if(move |state, tx| {
                state.finish_history_outcome(direction, entry, outcome, tx);
                true
            });
        }) {
            self.active_op = None;
            self.restore_source_history(direction, entry_fallback);
            self.status_notice = Some(format!("Could not start background task: {err}"));
        }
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
                    entry_display_name(target)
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
                let to_name = entry_display_name(&to);
                self.refresh_panes_after_rename(
                    &Location::Local(from),
                    &Location::Local(to),
                    &to_name,
                    tx,
                );
                self.push_opposite_history(direction, entry);
                self.status_notice = Some(format!("{past} rename to \"{to_name}\""));
            }
            HistoryOutcome::RemovedFolder { path } => {
                let name = entry_display_name(&path);
                for side in [PaneSide::Left, PaneSide::Right] {
                    let Some(cwd) = self.pane(side).local_cwd().map(Path::to_path_buf) else {
                        continue;
                    };
                    if path.parent().is_some_and(|dir| same_directory(&cwd, dir))
                        || path_is_same_or_descendant(&cwd, &path)
                    {
                        self.pane_mut(side).clear_selection();
                    }
                }
                self.refresh_panes_after_removal(&Location::Local(path), tx);
                self.push_opposite_history(direction, entry);
                self.status_notice = Some(format!("{past} new folder \"{name}\""));
            }
            HistoryOutcome::RecreatedFolder { path } => {
                let name = entry_display_name(&path);
                self.refresh_panes_after_create(&Location::Local(path), &name, tx);
                self.push_opposite_history(direction, entry);
                self.status_notice = Some(format!("{past} new folder \"{name}\""));
            }
            HistoryOutcome::RemovedFile { path } => {
                let name = entry_display_name(&path);
                for side in [PaneSide::Left, PaneSide::Right] {
                    let Some(cwd) = self.pane(side).local_cwd().map(Path::to_path_buf) else {
                        continue;
                    };
                    if path.parent().is_some_and(|dir| same_directory(&cwd, dir)) {
                        self.pane_mut(side).clear_selection();
                    }
                }
                self.refresh_panes_after_removal(&Location::Local(path), tx);
                self.push_opposite_history(direction, entry);
                self.status_notice = Some(format!("{past} new file \"{name}\""));
            }
            HistoryOutcome::RecreatedFile { path } => {
                let name = entry_display_name(&path);
                self.refresh_panes_after_create(&Location::Local(path), &name, tx);
                self.push_opposite_history(direction, entry);
                self.status_notice = Some(format!("{past} new file \"{name}\""));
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
            let Some(cwd) = self.pane(side).local_cwd().map(Path::to_path_buf) else {
                continue;
            };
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

    /// Requests cooperative cancellation of the currently running copy/move transfer.
    ///
    /// Returns `true` when a cancellable transfer is active (idempotent if already cancelling).
    pub fn cancel_active_op(&mut self) -> bool {
        let Some(op) = self.active_op.as_mut() else {
            return false;
        };
        let Some(control) = op.control.as_ref() else {
            return false;
        };
        control.cancel();
        op.cancelling = true;
        self.status_notice = Some("Cancelling…".to_owned());
        true
    }

    /// Reveals the status-bar progress indicator once a running transfer crosses `PROGRESS_SHOW_DELAY`.
    ///
    /// Returns `true` only on the single transition from hidden to visible so settled windows and
    /// already-visible transfers never cause spurious redraws.
    pub(super) fn poll_op_progress(&mut self) -> bool {
        self.poll_op_progress_at(Instant::now())
    }

    /// Deterministic clock-injected variant of [`Self::poll_op_progress`].
    pub(crate) fn poll_op_progress_at(&mut self, now: Instant) -> bool {
        let Some(op) = self.active_op.as_mut() else {
            return false;
        };
        if op.control.is_none() || op.progress_visible {
            return false;
        }
        if now.saturating_duration_since(op.started_at) >= PROGRESS_SHOW_DELAY {
            op.progress_visible = true;
            if let Some(batch) = op.progress.as_mut() {
                batch.progress_visible = true;
            }
            return true;
        }
        false
    }

    /// Applies a throttled worker progress snapshot for `op_id`.
    ///
    /// Returns `false` (producing zero redraws) when `op_id` is stale or the operation has
    /// already finished or entered the cancelling state.
    pub fn apply_op_progress(&mut self, op_id: u64, progress: &TransferProgress) -> bool {
        let Some(op) = self.active_op.as_mut() else {
            return false;
        };
        if op.op_id != op_id || op.cancelling {
            return false;
        }
        op.progress_visible = true;
        if let Some(batch) = op.progress.as_mut() {
            batch.progress_visible = true;
        }
        if let Some(live) = op.live_progress.as_mut() {
            live.bytes_done = progress.bytes_done;
            live.bytes_total = progress.bytes_total;
            live.files_done = progress.files_done;
        }
        true
    }

    fn allocate_op_id(&mut self) -> u64 {
        let id = self.next_op_id;
        self.next_op_id = self.next_op_id.wrapping_add(1).max(1);
        id
    }

    /// Applies the outcome of a finished background file operation, refreshes affected panes,
    /// and drains any remaining queued transfers.
    pub fn finish_op_outcome(&mut self, outcome: OpOutcome, tx: &mut Tx) {
        let (remaining, progress, active_step, source_pane, was_cancelling, live_entry_name) =
            match self.active_op.take() {
                Some(op) => {
                    let cancelling = op.cancelling
                        || op
                            .control
                            .as_ref()
                            .is_some_and(TransferControl::is_cancelled);
                    let entry_name = op.live_progress.map(|live| live.entry_name);
                    (
                        op.remaining,
                        op.progress,
                        op.active_step,
                        op.source_pane,
                        cancelling,
                        entry_name,
                    )
                }
                None => (VecDeque::new(), None, None, None, false, None),
            };

        match outcome {
            OpOutcome::Conflict(info) => {
                if was_cancelling {
                    self.finish_cancelled_batch(progress, active_step.as_ref(), tx);
                    self.sync_standard_undo_menu();
                    return;
                }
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

                self.dismiss_transient_ui(tx);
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
                if src.is_local() || dst.is_local() {
                    self.clear_redo_history();
                }
                let dst_name = dst.display_name();
                self.refresh_panes_after_transfer(kind, &src, &dst, overwritten, tx);
                let mut progress = progress.unwrap_or_else(|| BatchProgress::single(kind));
                progress.completed += 1;
                if kind == TransferKind::Move
                    && !overwritten
                    && let (Location::Local(src_path), Location::Local(dst_path)) = (src, dst)
                {
                    progress.recorded_moves.push(MoveRecord {
                        src: src_path,
                        dst: dst_path,
                    });
                }
                if was_cancelling && !remaining.is_empty() {
                    self.finish_cancelled_batch(Some(progress), active_step.as_ref(), tx);
                } else {
                    self.advance_or_finish_batch(remaining, progress, Some(&dst_name), tx);
                }
            }
            OpOutcome::Trashed { path } => {
                self.clear_redo_history();
                let name = entry_display_name(&path);
                self.pane_mut(source_pane.unwrap_or(self.active))
                    .clear_selection();
                self.refresh_panes_after_removal(&Location::Local(path), tx);
                self.status_notice = Some(format!("Moved \"{name}\" to Trash"));
            }
            OpOutcome::TrashedBatch { trashed, errors } => {
                self.pane_mut(source_pane.unwrap_or(self.active))
                    .clear_selection();
                if !trashed.is_empty() {
                    self.clear_redo_history();
                    let locs: Vec<Location> =
                        trashed.iter().cloned().map(Location::Local).collect();
                    self.refresh_panes_after_batch_removal(&locs, tx);
                }
                self.status_notice = Some(format_trash_batch_summary(&trashed, &errors));
            }
            OpOutcome::DeletedRemote { path } => {
                let name = path.display_name().to_owned();
                self.pane_mut(source_pane.unwrap_or(self.active))
                    .clear_selection();
                self.refresh_panes_after_removal(&Location::Ssh(path), tx);
                self.status_notice = Some(format!("Permanently deleted \"{name}\""));
            }
            OpOutcome::DeletedRemoteBatch { deleted, errors } => {
                self.pane_mut(source_pane.unwrap_or(self.active))
                    .clear_selection();
                if !deleted.is_empty() {
                    let locs: Vec<Location> = deleted.iter().cloned().map(Location::Ssh).collect();
                    self.refresh_panes_after_batch_removal(&locs, tx);
                }
                self.status_notice = Some(format_remote_delete_batch_summary(&deleted, &errors));
            }
            OpOutcome::Renamed { old_path, new_path } => {
                let new_name = new_path.display_name();
                self.refresh_panes_after_rename(&old_path, &new_path, &new_name, tx);
                if let (Location::Local(old_local), Location::Local(new_local)) =
                    (old_path, new_path)
                {
                    self.push_undo_entry(UndoEntry::Rename {
                        old_path: old_local,
                        new_path: new_local,
                    });
                }
                self.status_notice = Some(format!("Renamed to \"{new_name}\""));
            }
            OpOutcome::CreatedFolder { path } => {
                let folder_name = path.display_name();
                self.refresh_panes_after_create(&path, &folder_name, tx);
                if let Location::Local(local_path) = path {
                    self.push_undo_entry(UndoEntry::CreateFolder { path: local_path });
                }
                if folder_name.starts_with('.') && !self.show_hidden {
                    self.status_notice = Some(format!(
                        "Created \"{folder_name}\" (hidden — press ⇧⌘. to show)"
                    ));
                } else {
                    self.status_notice = Some(format!("Created folder \"{folder_name}\""));
                }
            }
            OpOutcome::CreatedFile { path } => {
                let file_name = path.display_name();
                self.refresh_panes_after_create(&path, &file_name, tx);
                if let Location::Local(local_path) = path {
                    self.push_undo_entry(UndoEntry::CreateFile { path: local_path });
                }
                if file_name.starts_with('.') && !self.show_hidden {
                    self.status_notice = Some(format!(
                        "Created \"{file_name}\" (hidden — press ⇧⌘. to show)"
                    ));
                } else {
                    self.status_notice = Some(format!("Created file \"{file_name}\""));
                }
            }
            OpOutcome::Archived {
                output_path,
                item_count,
            } => {
                self.clear_redo_history();
                self.pane_mut(source_pane.unwrap_or(self.active))
                    .clear_selection();
                let out_name = entry_display_name(&output_path);
                self.refresh_panes_after_create(&Location::Local(output_path), &out_name, tx);
                self.status_notice = Some(if item_count > 1 {
                    format!("Compressed {item_count} items to \"{out_name}\"")
                } else if let Some(src_name) = live_entry_name {
                    format!("Compressed \"{src_name}\" to \"{out_name}\"")
                } else {
                    format!("Compressed to \"{out_name}\"")
                });
            }
            OpOutcome::Extracted {
                output_path,
                archive_name,
            } => {
                self.clear_redo_history();
                let out_name = entry_display_name(&output_path);
                self.refresh_panes_after_create(&Location::Local(output_path), &out_name, tx);
                self.status_notice =
                    Some(format!("Extracted \"{archive_name}\" to \"{out_name}\""));
            }
            OpOutcome::NoOp(msg) => {
                if was_cancelling {
                    self.finish_cancelled_batch(progress, active_step.as_ref(), tx);
                } else if let Some(mut progress) = progress
                    && progress.is_batch()
                {
                    progress.skipped += 1;
                    self.advance_or_finish_batch(remaining, progress, None, tx);
                } else {
                    self.status_notice = Some(msg);
                }
            }
            OpOutcome::Cancelled => {
                self.finish_cancelled_batch(progress, active_step.as_ref(), tx);
            }
            OpOutcome::Error(msg) => {
                if was_cancelling {
                    self.finish_cancelled_batch(progress, active_step.as_ref(), tx);
                } else if let Some(mut progress) = progress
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
        self.reconcile_ssh_sessions();
        self.flush_deferred_watch_refresh(tx);
    }

    fn finish_cancelled_batch(
        &mut self,
        progress: Option<BatchProgress>,
        active_step: Option<&TransferItem>,
        tx: &mut Tx,
    ) {
        let mut refreshed = [false, false];
        if let Some(step) = active_step {
            let src_parent = step.src.parent();
            for (idx, side) in [(0, PaneSide::Left), (1, PaneSide::Right)] {
                let cwd = self.pane(side).cwd.clone();
                let in_dst = same_location_dir(&cwd, &step.dst_dir);
                let in_src = src_parent
                    .as_ref()
                    .is_some_and(|dir| same_location_dir(&cwd, dir));
                if in_dst || in_src {
                    self.refresh_pane(side, None, tx);
                    refreshed[idx] = true;
                }
            }
        } else if let Some(source_side) = progress.as_ref().and_then(|p| p.source_pane) {
            let idx = pane_side_index(source_side);
            self.refresh_pane(source_side, None, tx);
            refreshed[idx] = true;
        } else if self.active_pane().is_remote() {
            // Cancelled recursive remote delete: refresh active remote pane to show actual server state.
            let side = self.active;
            self.refresh_pane(side, None, tx);
            refreshed[pane_side_index(side)] = true;
        }

        if let Some(progress) = progress {
            if progress.completed > 0
                && let Some(source_side) = progress.source_pane
            {
                self.pane_mut(source_side).clear_selection();
                let idx = pane_side_index(source_side);
                if !refreshed[idx] {
                    self.refresh_pane(source_side, None, tx);
                }
            }
            if !progress.recorded_moves.is_empty() {
                self.push_undo_entry(UndoEntry::Move(progress.recorded_moves));
            }
            if progress.completed > 0 {
                let verb = progress.kind.past_tense().to_lowercase();
                let count = progress.completed;
                let noun = if count == 1 { "item" } else { "items" };
                self.status_notice = Some(format!(
                    "Operation cancelled ({count} {noun} {verb} before cancelling)"
                ));
            } else {
                self.status_notice = Some("Operation cancelled".to_owned());
            }
        } else {
            self.status_notice = Some("Operation cancelled".to_owned());
        }
    }

    pub(super) fn ensure_not_busy(&mut self) -> bool {
        if self.active_op.is_some() {
            self.status_notice = Some("Another file operation is in progress".to_owned());
            return false;
        }
        !self.has_modal_banner()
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
        mut progress: BatchProgress,
        tx: &mut Tx,
    ) {
        let name = step.item.src.display_name();
        let current_item = progress.current_item_index();
        let notice = if progress.is_batch() {
            format!(
                "{} {current_item}/{} \"{name}\"…",
                step.kind.progressive(),
                progress.total
            )
        } else {
            format!("{} \"{name}\"…", step.kind.progressive())
        };

        if !progress.progress_visible {
            let remaining_delay = PROGRESS_SHOW_DELAY.saturating_sub(progress.started_at.elapsed());
            if remaining_delay.is_zero() {
                progress.progress_visible = true;
            } else if self.app_handle.is_some() {
                tx.wake_after(remaining_delay);
            }
        }

        let op_id = self.allocate_op_id();
        let control = TransferControl::new();
        let worker_control = control.clone();
        let batch_started_at = progress.started_at;
        let live_progress = LiveOpProgress {
            kind: OpProgressKind::from(step.kind),
            entry_name: name,
            current_item,
            total_items: progress.total,
            bytes_done: 0,
            bytes_total: None,
            files_done: 0,
        };

        self.status_notice = Some(notice);
        self.active_op = Some(ActiveOp::for_transfer(
            op_id,
            remaining,
            progress,
            step.item.clone(),
            control,
            live_progress,
        ));
        self.sync_standard_undo_menu();

        let kind = step.kind;
        let src = step.item.src;
        let dst_dir = step.item.dst_dir;
        let backend = Arc::clone(&self.ssh_backend);
        let zip_cache = Arc::clone(&self.zip_cache);

        let run_sync = self.app_handle.is_none() || {
            #[cfg(test)]
            {
                self.sync_remote_backend && (src.is_remote() || dst_dir.is_remote())
            }
            #[cfg(not(test))]
            {
                false
            }
        };

        if run_sync {
            let outcome = remote_ops::execute_location_transfer_with_progress(
                backend.as_ref(),
                zip_cache.as_ref(),
                kind,
                &src,
                &dst_dir,
                resolution,
                &worker_control,
                |_| {},
            );
            self.finish_op_outcome(outcome, tx);
            return;
        }

        let Some(handle) = self.app_handle.clone() else {
            return;
        };

        let task_name = match kind {
            TransferKind::Copy => "zeropane copy",
            TransferKind::Move => "zeropane move",
        };
        self.spawn_op_worker(task_name, move || {
            let mut emit = make_progress_emitter(&handle, op_id, &worker_control, batch_started_at);
            let outcome = remote_ops::execute_location_transfer_with_progress(
                backend.as_ref(),
                zip_cache.as_ref(),
                kind,
                &src,
                &dst_dir,
                resolution,
                &worker_control,
                |snap| emit(snap),
            );
            handle.update_if(move |state, tx| {
                state.finish_op_outcome(outcome, tx);
                true
            });
        });
    }

    fn refresh_panes_after_transfer(
        &mut self,
        kind: TransferKind,
        src: &Location,
        dst: &Location,
        overwritten: bool,
        tx: &mut Tx,
    ) {
        let src_parent = src.parent();
        let dst_parent = dst.parent();
        let dst_name = dst.file_name();
        let preview_hit = self
            .preview
            .as_ref()
            .is_some_and(|p| &p.source_path == dst || &p.source_path == src);
        let force_preview = overwritten || preview_hit;

        for side in [PaneSide::Left, PaneSide::Right] {
            let cwd = self.pane(side).cwd.clone();
            let in_dst = dst_parent
                .as_ref()
                .is_some_and(|dir| same_location_dir(&cwd, dir));
            let in_src_parent = kind == TransferKind::Move
                && src_parent
                    .as_ref()
                    .is_some_and(|dir| same_location_dir(&cwd, dir));
            let inside_moved =
                kind == TransferKind::Move && location_is_same_or_descendant(&cwd, src);

            if in_dst {
                self.refresh_pane_with_options(
                    side,
                    dst_name.clone(),
                    force_preview && side == self.active,
                    tx,
                );
            } else if in_src_parent || inside_moved {
                self.refresh_pane_with_options(
                    side,
                    None,
                    force_preview && side == self.active,
                    tx,
                );
            }
        }

        if preview_hit
            && kind == TransferKind::Move
            && self.preview.as_ref().is_some_and(|p| &p.source_path == src)
        {
            self.refresh_preview_for_active(tx);
        }
    }

    fn refresh_panes_after_removal(&mut self, removed_path: &Location, tx: &mut Tx) {
        self.refresh_panes_after_batch_removal(std::slice::from_ref(removed_path), tx);
    }

    pub(super) fn refresh_panes_after_batch_removal(
        &mut self,
        removed_paths: &[Location],
        tx: &mut Tx,
    ) {
        let preview_deleted = self.preview.as_ref().is_some_and(|preview| {
            removed_paths
                .iter()
                .any(|removed| location_is_same_or_descendant(&preview.source_path, removed))
        });

        for side in [PaneSide::Left, PaneSide::Right] {
            let cwd = self.pane(side).cwd.clone();
            let affected = removed_paths.iter().any(|removed_path| {
                let in_parent = removed_path
                    .parent()
                    .as_ref()
                    .is_some_and(|dir| same_location_dir(&cwd, dir));
                in_parent || location_is_same_or_descendant(&cwd, removed_path)
            });
            if affected {
                self.refresh_pane(side, None, tx);
            }
        }

        if preview_deleted {
            self.close_preview(tx);
        }
    }

    fn refresh_panes_after_rename(
        &mut self,
        old_path: &Location,
        new_path: &Location,
        new_name: &str,
        tx: &mut Tx,
    ) {
        let parent = new_path.parent();
        let mut cwd_changed = false;
        let preview_renamed = self
            .preview
            .as_ref()
            .is_some_and(|p| location_is_same_or_descendant(&p.source_path, old_path));

        for side in [PaneSide::Left, PaneSide::Right] {
            self.pane_mut(side)
                .rewrite_history_prefix(|dir| rewrite_location_prefix(dir, old_path, new_path));
            let cwd = self.pane(side).cwd.clone();
            if parent
                .as_ref()
                .is_some_and(|dir| same_location_dir(&cwd, dir))
            {
                self.refresh_pane_with_options(
                    side,
                    Some(new_name.to_owned()),
                    preview_renamed && side == self.active,
                    tx,
                );
            } else if let Some(updated_cwd) = rewrite_location_prefix(&cwd, old_path, new_path) {
                if let Some(local) = updated_cwd.as_local_path() {
                    self.last_local_dirs[pane_side_index(side)] = local.to_path_buf();
                }
                let pane = self.pane_mut(side);
                pane.cwd = updated_cwd;
                pane.canonical_cwd = None;
                pane.dev_id = None;
                cwd_changed = true;
                self.refresh_pane(side, None, tx);
            }
        }
        if cwd_changed {
            self.sync_directory_watcher();
        }
    }

    fn refresh_panes_after_create(
        &mut self,
        created_path: &Location,
        folder_name: &str,
        tx: &mut Tx,
    ) {
        let parent = created_path.parent();
        for side in [PaneSide::Left, PaneSide::Right] {
            let cwd = self.pane(side).cwd.clone();
            if parent
                .as_ref()
                .is_some_and(|dir| same_location_dir(&cwd, dir))
            {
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

fn same_location_dir(a: &Location, b: &Location) -> bool {
    match (a, b) {
        (Location::Local(pa), Location::Local(pb)) => same_directory(pa, pb),
        (Location::Ssh(ra), Location::Ssh(rb)) => ra == rb,
        _ => false,
    }
}

fn location_is_same_or_descendant(candidate: &Location, ancestor: &Location) -> bool {
    match (candidate, ancestor) {
        (Location::Local(c), Location::Local(a)) => path_is_same_or_descendant(c, a),
        (Location::Zip(zip), Location::Local(a)) => path_is_same_or_descendant(&zip.archive, a),
        _ => candidate.is_same_or_descendant_of(ancestor),
    }
}

fn rewrite_location_prefix(
    candidate: &Location,
    old_prefix: &Location,
    new_prefix: &Location,
) -> Option<Location> {
    match (candidate, old_prefix, new_prefix) {
        (Location::Local(c), Location::Local(old), Location::Local(new)) => {
            rewrite_path_prefix(c, old, new).map(Location::Local)
        }
        (Location::Zip(zip), Location::Local(old), Location::Local(new)) => {
            rewrite_path_prefix(&zip.archive, old, new).map(|archive| {
                Location::Zip(ZipPath {
                    archive,
                    inner_path: zip.inner_path.clone(),
                })
            })
        }
        _ => candidate.rewrite_prefix(old_prefix, new_prefix),
    }
}

fn format_remote_delete_batch_summary(deleted: &[RemotePath], errors: &[String]) -> String {
    let noun = |n: usize| if n == 1 { "item" } else { "items" };
    if errors.is_empty() {
        return match deleted.len() {
            0 => "No items deleted".to_owned(),
            1 => format!("Permanently deleted \"{}\"", deleted[0].display_name()),
            n => format!("Permanently deleted {n} items"),
        };
    }
    if !deleted.is_empty() {
        let n = deleted.len();
        return format!(
            "Permanently deleted {n} {} ({} failed: {})",
            noun(n),
            errors.len(),
            errors[0]
        );
    }
    if errors.len() == 1 {
        errors[0].clone()
    } else {
        format!("Failed to delete {} items ({})", errors.len(), errors[0])
    }
}

/// Creates a throttled progress-emitting callback shared by background transfer, compress, and
/// extract workers.
fn make_progress_emitter<'a>(
    handle: &'a AppHandle<AppState>,
    op_id: u64,
    control: &'a TransferControl,
    started_at: Instant,
) -> impl FnMut(&TransferProgress) + 'a {
    let mut last_emit: Option<Instant> = None;
    move |snap: &TransferProgress| {
        if control.is_cancelled() {
            return;
        }
        if started_at.elapsed() < PROGRESS_SHOW_DELAY {
            return;
        }
        if last_emit.is_some_and(|prev| prev.elapsed() < PROGRESS_EMIT_INTERVAL) {
            return;
        }
        last_emit = Some(Instant::now());
        let cloned = snap.clone();
        handle.update_if(move |state, _tx| state.apply_op_progress(op_id, &cloned));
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
                format!("{verb} move of \"{}\"…", entry_display_name(path))
            }
            many => format!("{verb} move of {} items…", many.len()),
        },
        UndoEntry::Rename { old_path, new_path } => {
            let path = match direction {
                UndoDirection::Undo => new_path,
                UndoDirection::Redo => old_path,
            };
            format!("{verb} rename of \"{}\"…", entry_display_name(path))
        }
        UndoEntry::CreateFolder { path } => {
            format!("{verb} new folder \"{}\"…", entry_display_name(path))
        }
        UndoEntry::CreateFile { path } => {
            format!("{verb} new file \"{}\"…", entry_display_name(path))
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

fn format_trash_batch_summary(trashed: &[PathBuf], errors: &[String]) -> String {
    let noun = |n: usize| if n == 1 { "item" } else { "items" };
    if errors.is_empty() {
        return match trashed.len() {
            0 => "No items moved to Trash".to_owned(),
            1 => format!("Moved \"{}\" to Trash", entry_display_name(&trashed[0])),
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
