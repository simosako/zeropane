//! On-demand directory size calculation job lifecycle, cancellation, progress reveal, and fencing.

use std::path::{Path, PathBuf};
use std::time::Instant;

use rune::Tx;

use crate::dir_size::{self, DirSizeProgress, DirSizeResult, PaneDirSizeResult};
use crate::fs::{self, EntryKind};
use crate::ops::TransferControl;
use crate::pane::{PaneLoadState, PaneSide};
use crate::preview::{self, DirSizeDisplay, PreviewContent};

use super::operations::PROGRESS_SHOW_DELAY;
use super::{AppState, pane_side_index};

/// Scope of an active per-pane directory size calculation job.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PaneSizeJobMode {
    /// Single-pass calculation of the pane's current directory total and all immediate children.
    FullPane,
    /// Targeted calculation of one or more selected directories / `.app` bundles.
    SelectedEntries,
}

/// Active read-only background directory size calculation attached to one pane.
#[derive(Clone, Debug)]
pub struct ActiveDirSizeJob {
    pub job_id: u64,
    pub pane_load_gen: u64,
    pub mode: PaneSizeJobMode,
    pub control: TransferControl,
    pub started_at: Instant,
    pub reveal_progress: bool,
    pub progress: DirSizeProgress,
}

impl ActiveDirSizeJob {
    /// Returns `true` once the reveal delay has elapsed and the status bar should show live progress.
    #[must_use]
    pub const fn shows_progress(&self) -> bool {
        self.reveal_progress
    }

    /// Formats the compact status-bar progress line for this size calculation job.
    #[must_use]
    pub fn format_summary(&self) -> String {
        let prefix = match self.mode {
            PaneSizeJobMode::FullPane => "Calculating folder size…",
            PaneSizeJobMode::SelectedEntries => "Calculating size…",
        };
        if self.progress.bytes_so_far > 0 || self.progress.files_so_far > 0 {
            let bytes = fs::format_bytes(self.progress.bytes_so_far);
            let files = preview::format_thousands(self.progress.files_so_far);
            let noun = if self.progress.files_so_far == 1 {
                "file"
            } else {
                "files"
            };
            format!("{prefix} ({bytes}, {files} {noun})")
        } else {
            prefix.to_owned()
        }
    }
}

/// Active read-only background recursive size calculation driven by Quick Look preview.
#[derive(Clone, Debug)]
pub struct ActivePreviewSizeJob {
    pub job_id: u64,
    pub path: PathBuf,
    pub control: TransferControl,
}

impl AppState {
    fn next_dir_size_job_id(&mut self) -> u64 {
        let id = self.next_dir_size_job_id;
        self.next_dir_size_job_id = self.next_dir_size_job_id.wrapping_add(1).max(1);
        id
    }

    /// Returns the running directory size calculation job for `side`, if any.
    #[must_use]
    pub fn pane_size_job(&self, side: PaneSide) -> Option<&ActiveDirSizeJob> {
        self.pane_size_jobs[pane_side_index(side)].as_ref()
    }

    /// Returns the running directory size calculation job for the active pane, if any.
    #[must_use]
    pub fn active_pane_size_job(&self) -> Option<&ActiveDirSizeJob> {
        self.pane_size_job(self.active)
    }

    /// Cooperatively cancels any running directory size calculation job on `side`.
    pub fn cancel_pane_size_job(&mut self, side: PaneSide) -> bool {
        if let Some(job) = self.pane_size_jobs[pane_side_index(side)].take() {
            job.control.cancel();
            true
        } else {
            false
        }
    }

    /// Cooperatively cancels any running Quick Look directory size calculation job.
    pub fn cancel_preview_size_job(&mut self) -> bool {
        if let Some(job) = self.preview_size_job.take() {
            job.control.cancel();
            true
        } else {
            false
        }
    }

    /// Cooperatively cancels all active pane and Quick Look directory size calculations.
    pub fn cancel_all_dir_size_jobs(&mut self) {
        let _ = self.cancel_pane_size_job(PaneSide::Left);
        let _ = self.cancel_pane_size_job(PaneSide::Right);
        let _ = self.cancel_preview_size_job();
    }

    /// Triggers single-pass directory size calculation for the active pane (`⌃⌘S` / `View` menu).
    pub fn calculate_active_pane_size(&mut self, tx: &mut Tx) -> bool {
        self.calculate_pane_size(self.active, tx)
    }

    /// Triggers single-pass directory size calculation for `side`, populating both the status bar
    /// folder total and all immediate child directory / `.app` bundle `Size` cells on completion.
    pub fn calculate_pane_size(&mut self, side: PaneSide, tx: &mut Tx) -> bool {
        if self.window_closed || self.pending_conflict.is_some() {
            return false;
        }
        if matches!(self.pane(side).load_state, PaneLoadState::Error(_)) {
            return false;
        }

        self.clear_type_ahead();
        self.status_notice = None;
        let _ = self.cancel_pane_size_job(side);

        let Some(cwd) = self.pane(side).local_cwd().map(Path::to_path_buf) else {
            self.status_notice =
                Some("Folder size calculation is only available for local folders".to_owned());
            return false;
        };
        let load_gen = self.pane(side).load_gen;
        let job_id = self.next_dir_size_job_id();
        let control = TransferControl::new();

        self.pane_size_jobs[pane_side_index(side)] = Some(ActiveDirSizeJob {
            job_id,
            pane_load_gen: load_gen,
            mode: PaneSizeJobMode::FullPane,
            control: control.clone(),
            started_at: Instant::now(),
            reveal_progress: false,
            progress: DirSizeProgress::default(),
        });
        tx.wake_after(PROGRESS_SHOW_DELAY);

        if let Some(handle) = self.app_handle.clone() {
            let worker_control = control;
            let _ = rune::task::spawn("zeropane-pane-dir-size", move || {
                let progress_handle = handle.clone();
                let progress_control = worker_control.clone();
                let result =
                    dir_size::calculate_pane_directory(&cwd, &worker_control, move |progress| {
                        if !progress_control.is_cancelled() {
                            progress_handle.update_if(move |s, _| {
                                s.update_pane_size_progress(side, load_gen, job_id, progress)
                            });
                        }
                    });
                match result {
                    Some(pane_result) if !worker_control.is_cancelled() => {
                        handle.update_if(move |s, tx| {
                            s.finish_pane_dir_size(side, load_gen, job_id, pane_result, tx)
                        });
                    }
                    _ => {
                        handle.update_if(move |s, _| s.clear_finished_pane_size_job(side, job_id));
                    }
                }
            });
        } else if cwd.is_dir()
            && let Some(pane_result) = dir_size::calculate_pane_directory(&cwd, &control, |_| {})
        {
            let _ = self.finish_pane_dir_size(side, load_gen, job_id, pane_result, tx);
        }

        true
    }

    /// Triggers recursive size calculation for the selected directory / `.app` bundle target(s)
    /// in `side` (`Calculate Size` / `Calculate Sizes` context menus).
    pub fn calculate_selected_dir_sizes(&mut self, side: PaneSide, tx: &mut Tx) -> bool {
        if self.window_closed || self.pending_conflict.is_some() {
            return false;
        }
        if matches!(self.pane(side).load_state, PaneLoadState::Error(_)) {
            return false;
        }

        if self.pane(side).is_remote() {
            self.status_notice =
                Some("Folder size calculation is only available for local folders".to_owned());
            return false;
        }
        let targets: Vec<PathBuf> = self
            .pane(side)
            .action_target_entries()
            .filter(|entry| matches!(entry.kind, EntryKind::Directory | EntryKind::AppBundle))
            .filter_map(|entry| entry.as_local_path().map(Path::to_path_buf))
            .collect();
        if targets.is_empty() {
            return false;
        }

        self.clear_type_ahead();
        self.status_notice = None;
        let _ = self.cancel_pane_size_job(side);

        let load_gen = self.pane(side).load_gen;
        let job_id = self.next_dir_size_job_id();
        let control = TransferControl::new();

        self.pane_size_jobs[pane_side_index(side)] = Some(ActiveDirSizeJob {
            job_id,
            pane_load_gen: load_gen,
            mode: PaneSizeJobMode::SelectedEntries,
            control: control.clone(),
            started_at: Instant::now(),
            reveal_progress: false,
            progress: DirSizeProgress::default(),
        });
        tx.wake_after(PROGRESS_SHOW_DELAY);

        if let Some(handle) = self.app_handle.clone() {
            let worker_control = control;
            let _ = rune::task::spawn("zeropane-entries-dir-size", move || {
                let progress_handle = handle.clone();
                let progress_control = worker_control.clone();
                let result =
                    dir_size::calculate_entries_sizes(&targets, &worker_control, move |progress| {
                        if !progress_control.is_cancelled() {
                            progress_handle.update_if(move |s, _| {
                                s.update_pane_size_progress(side, load_gen, job_id, progress)
                            });
                        }
                    });
                match result {
                    Some(entries) if !worker_control.is_cancelled() => {
                        handle.update_if(move |s, tx| {
                            s.finish_selected_dir_sizes(side, load_gen, job_id, &entries, tx)
                        });
                    }
                    _ => {
                        handle.update_if(move |s, _| s.clear_finished_pane_size_job(side, job_id));
                    }
                }
            });
        } else if targets.iter().all(|path| path.exists())
            && let Some(entries) = dir_size::calculate_entries_sizes(&targets, &control, |_| {})
        {
            let _ = self.finish_selected_dir_sizes(side, load_gen, job_id, &entries, tx);
        }

        true
    }

    /// Applies a throttled running-total progress update to an active pane size job when fenced.
    pub fn update_pane_size_progress(
        &mut self,
        side: PaneSide,
        expected_load_gen: u64,
        job_id: u64,
        progress: DirSizeProgress,
    ) -> bool {
        if self.pane(side).load_gen != expected_load_gen {
            return false;
        }
        let Some(job) = self.pane_size_jobs[pane_side_index(side)].as_mut() else {
            return false;
        };
        if job.job_id != job_id
            || job.pane_load_gen != expected_load_gen
            || job.control.is_cancelled()
        {
            return false;
        }
        job.progress = progress;
        if !job.reveal_progress && job.started_at.elapsed() >= PROGRESS_SHOW_DELAY {
            job.reveal_progress = true;
        }
        job.reveal_progress && side == self.active
    }

    fn take_valid_pane_size_job(
        &mut self,
        side: PaneSide,
        expected_load_gen: u64,
        job_id: u64,
    ) -> bool {
        let idx = pane_side_index(side);
        let valid = self.pane(side).load_gen == expected_load_gen
            && self.pane_size_jobs[idx].as_ref().is_some_and(|job| {
                job.job_id == job_id
                    && job.pane_load_gen == expected_load_gen
                    && !job.control.is_cancelled()
            });
        if valid {
            self.pane_size_jobs[idx] = None;
        }
        valid
    }

    /// Applies a completed full-pane directory size result when generation and job ID still match.
    pub fn finish_pane_dir_size(
        &mut self,
        side: PaneSide,
        expected_load_gen: u64,
        job_id: u64,
        result: PaneDirSizeResult,
        tx: &mut Tx,
    ) -> bool {
        if !self.take_valid_pane_size_job(side, expected_load_gen, job_id) {
            return false;
        }
        self.pane_mut(side).apply_pane_dir_size(result);
        if side == self.active {
            self.sync_active_scroll(tx);
            self.sync_preview_dir_size_from_active_pane();
        }
        tx.instant();
        true
    }

    /// Applies completed targeted directory / `.app` bundle sizes when generation and job ID match.
    pub fn finish_selected_dir_sizes(
        &mut self,
        side: PaneSide,
        expected_load_gen: u64,
        job_id: u64,
        results: &[(PathBuf, DirSizeResult)],
        tx: &mut Tx,
    ) -> bool {
        if !self.take_valid_pane_size_job(side, expected_load_gen, job_id) {
            return false;
        }
        let changed = self.pane_mut(side).apply_calculated_entries_sizes(results);
        if changed && side == self.active {
            self.sync_active_scroll(tx);
            self.sync_preview_dir_size_from_active_pane();
        }
        tx.instant();
        true
    }

    /// Starts automatic off-UI-thread recursive size calculation for an active Quick Look directory
    /// or `.app` bundle preview.
    pub(super) fn start_preview_dir_size(
        &mut self,
        pane_side: PaneSide,
        pane_load_gen: u64,
        path: PathBuf,
        tx: &mut Tx,
    ) {
        let _ = self.cancel_preview_size_job();
        let job_id = self.next_dir_size_job_id();
        let control = TransferControl::new();
        self.preview_size_job = Some(ActivePreviewSizeJob {
            job_id,
            path: path.clone(),
            control: control.clone(),
        });

        if let Some(handle) = self.app_handle.clone() {
            let worker_control = control;
            let _ = rune::task::spawn("zeropane-preview-dir-size", move || {
                let progress_handle = handle.clone();
                let progress_control = worker_control.clone();
                let progress_path = path.clone();
                let result =
                    dir_size::calculate_dir_size(&path, &worker_control, move |progress| {
                        if !progress_control.is_cancelled() {
                            let p = progress_path.clone();
                            progress_handle.update_if(move |s, _| {
                                s.update_preview_dir_size_progress(job_id, &p, progress)
                            });
                        }
                    });
                match result {
                    Some(res) if !worker_control.is_cancelled() => {
                        handle.update_if(move |s, tx| {
                            s.finish_preview_dir_size(
                                job_id,
                                pane_side,
                                pane_load_gen,
                                &path,
                                res,
                                tx,
                            )
                        });
                    }
                    _ => {
                        handle.update_if(move |s, _| s.clear_finished_preview_size_job(job_id));
                    }
                }
            });
        } else if path.is_dir()
            && let Some(res) = dir_size::calculate_dir_size(&path, &control, |_| {})
        {
            let _ = self.finish_preview_dir_size(job_id, pane_side, pane_load_gen, &path, res, tx);
        }
    }

    /// Applies a throttled running-total progress update to an active Quick Look directory preview.
    pub fn update_preview_dir_size_progress(
        &mut self,
        job_id: u64,
        path: &Path,
        progress: DirSizeProgress,
    ) -> bool {
        let valid = self.preview_size_job.as_ref().is_some_and(|job| {
            job.job_id == job_id && job.path == path && !job.control.is_cancelled()
        });
        if !valid {
            return false;
        }
        let Some(preview) = self.preview.as_mut() else {
            return false;
        };
        if preview.source_path != path {
            return false;
        }
        if let PreviewContent::Metadata(meta) = &mut preview.content {
            meta.dir_size = DirSizeDisplay::Calculating {
                bytes_so_far: progress.bytes_so_far,
                files_so_far: progress.files_so_far,
            };
            preview.revision = preview.revision.wrapping_add(1);
            return true;
        }
        false
    }

    /// Applies a completed Quick Look directory size calculation to both the preview metadata card
    /// and the active pane's matching `Size` column (when not cancelled or stale).
    pub fn finish_preview_dir_size(
        &mut self,
        job_id: u64,
        pane_side: PaneSide,
        expected_load_gen: u64,
        path: &Path,
        result: DirSizeResult,
        tx: &mut Tx,
    ) -> bool {
        let valid = self.preview_size_job.as_ref().is_some_and(|job| {
            job.job_id == job_id && job.path == path && !job.control.is_cancelled()
        });
        if !valid {
            return false;
        }
        self.preview_size_job = None;

        let mut changed = false;
        if let Some(preview) = self.preview.as_mut()
            && preview.source_path == path
            && let PreviewContent::Metadata(meta) = &mut preview.content
        {
            meta.dir_size = DirSizeDisplay::Ready(result);
            preview.file_size = Some(result.bytes);
            preview.revision = preview.revision.wrapping_add(1);
            changed = true;
        }

        if self.pane(pane_side).load_gen == expected_load_gen
            && self
                .pane_mut(pane_side)
                .apply_calculated_entry_size(path, result)
        {
            if pane_side == self.active {
                self.sync_active_scroll(tx);
            }
            changed = true;
        }

        if changed {
            tx.instant();
        }
        changed
    }

    fn clear_finished_preview_size_job(&mut self, job_id: u64) -> bool {
        if self
            .preview_size_job
            .as_ref()
            .is_some_and(|job| job.job_id == job_id)
        {
            self.preview_size_job = None;
            return true;
        }
        false
    }

    /// Synchronizes an open Quick Look metadata preview if a pane calculation just populated its size.
    fn sync_preview_dir_size_from_active_pane(&mut self) {
        let Some(preview_path) = self
            .preview
            .as_ref()
            .and_then(|p| p.source_path.as_local_path().map(Path::to_path_buf))
        else {
            return;
        };
        let Some(cached) = self.active_pane().calculated_dir_size(&preview_path) else {
            return;
        };
        if self
            .preview_size_job
            .as_ref()
            .is_some_and(|job| job.path == preview_path)
        {
            let _ = self.cancel_preview_size_job();
        }
        if let Some(preview) = self.preview.as_mut()
            && let PreviewContent::Metadata(meta) = &mut preview.content
            && matches!(
                preview.entry_kind,
                EntryKind::Directory | EntryKind::AppBundle
            )
        {
            meta.dir_size = DirSizeDisplay::Ready(cached);
            preview.file_size = Some(cached.bytes);
            preview.revision = preview.revision.wrapping_add(1);
        }
    }

    fn clear_finished_pane_size_job(&mut self, side: PaneSide, job_id: u64) -> bool {
        let idx = pane_side_index(side);
        if self.pane_size_jobs[idx]
            .as_ref()
            .is_some_and(|job| job.job_id == job_id)
        {
            self.pane_size_jobs[idx] = None;
            return true;
        }
        false
    }

    /// Reveals the delayed status-bar calculation readout once `PROGRESS_SHOW_DELAY` elapses.
    pub(super) fn poll_dir_size_progress(&mut self) -> bool {
        let mut changed = false;
        for (idx, side) in [(0, PaneSide::Left), (1, PaneSide::Right)] {
            if let Some(job) = self.pane_size_jobs[idx].as_mut()
                && !job.reveal_progress
                && !job.control.is_cancelled()
                && job.started_at.elapsed() >= PROGRESS_SHOW_DELAY
            {
                job.reveal_progress = true;
                if side == self.active {
                    changed = true;
                }
            }
        }
        changed
    }

    /// Deterministic test helper to force-reveal an active pane size job's status-bar progress.
    #[cfg(test)]
    pub fn set_pane_size_job_revealed_for_test(&mut self, side: PaneSide, revealed: bool) {
        if let Some(job) = self.pane_size_jobs[pane_side_index(side)].as_mut() {
            job.reveal_progress = revealed;
        }
    }
}
