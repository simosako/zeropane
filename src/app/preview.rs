//! Opposite-pane Quick Look preview lifecycle, media/PDF controls, and image cache polling.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant, SystemTime};

use rune::{ImageCache, ImageLimits, Player, PlayerState, Tx};
use rune_kit_core::diff::DiffMode;

use crate::fs::{DirEntry, EntryKind};
use crate::macos_ql_thumb::{self, ThumbnailCancelHandle, ThumbnailPixels};
use crate::pane::PaneSide;
use crate::preview::{
    self, AnsiLogPreviewMeta, DiffPreviewMeta, DirSizeDisplay, IMAGE_PREVIEW_MAX_PT, ImagePreview,
    ImageStatus, MarkdownPreview, MarkdownViewMode, MediaKind, MediaPreview, MermaidPreview,
    MermaidViewMode, PdfDocumentPreview, PdfPageOutcome, PdfPageStatus, PreviewContent,
    PreviewOutcome, PreviewPayload, PreviewState, ThumbnailPreview,
};

use super::{
    AppState, IMAGE_DECODE_SCALE, MEDIA_PROGRESS_POLL_INTERVAL, PREVIEW_DEBOUNCE,
    REMOTE_PREVIEW_DEBOUNCE,
};

/// Pending debounced virtual `.zip` Quick Look decompression waiting for cursor settle (`35 ms`).
pub struct PendingZipPreview {
    pub generation: u64,
    pub due_at: Instant,
    pub entry: DirEntry,
}

/// Active off-thread cancellable virtual `.zip` Quick Look decompression job owned by `AppState`.
pub struct ActiveZipPreviewJob {
    pub generation: u64,
    pub cancel: Arc<AtomicBool>,
    rx: mpsc::Receiver<(u64, Option<PreviewOutcome>)>,
}

/// Pending debounced remote Quick Look SFTP fetch waiting for cursor settle (`150 ms`).
pub struct PendingRemotePreview {
    pub generation: u64,
    pub due_at: Instant,
    pub entry: DirEntry,
}

/// Active off-thread cancellable remote Quick Look fetch job owned by `AppState`.
pub struct ActiveRemotePreviewJob {
    pub generation: u64,
    pub cancel: Arc<AtomicBool>,
    rx: mpsc::Receiver<(u64, Option<PreviewOutcome>)>,
}

/// Off-thread macOS Quick Look thumbnail completion payload delivered to the UI thread.
#[derive(Clone, Debug)]
pub struct ThumbnailOutcome {
    pub path: PathBuf,
    pub generation: u64,
    pub pixels: Option<ThumbnailPixels>,
}

/// Active cancellable background Quick Look thumbnail generation job owned by `AppState`.
pub struct ActivePreviewThumbnailJob {
    pub generation: u64,
    pub path: PathBuf,
    pub cancel: ThumbnailCancelHandle,
    rx: Option<mpsc::Receiver<ThumbnailOutcome>>,
}

impl AppState {
    /// Returns the active Quick Look preview if it currently shadows `side`.
    #[must_use]
    pub fn preview_for(&self, side: PaneSide) -> Option<&PreviewState> {
        self.preview.as_ref().filter(|p| p.target_pane == side)
    }

    pub(super) fn teardown_preview_resources(&mut self) {
        self.preview_loader.cancel();
        self.pdf_page_loader.cancel();
        let _ = self.cancel_remote_preview_job();
        let _ = self.cancel_zip_preview_job();
        let _ = self.cancel_preview_size_job();
        let _ = self.cancel_preview_thumbnail_job();
        self.stop_active_media();
        self.clear_aux_preview_states();
    }

    /// Cancels any pending `.zip` Quick Look debounce timer or running decompression job.
    pub fn cancel_zip_preview_job(&mut self) -> bool {
        self.zip_preview_gen = self.zip_preview_gen.wrapping_add(1).max(1);
        let had_pending = self.pending_zip_preview.take().is_some();
        let had_active = if let Some(job) = self.active_zip_preview.take() {
            job.cancel.store(true, Ordering::Relaxed);
            true
        } else {
            false
        };
        had_pending || had_active
    }

    fn schedule_zip_preview(&mut self, entry: DirEntry, delay: Duration, tx: &mut Tx) {
        let generation = self.zip_preview_gen;
        if delay.is_zero() {
            self.spawn_zip_preview_now(generation, entry, tx);
            return;
        }
        self.pending_zip_preview = Some(PendingZipPreview {
            generation,
            due_at: Instant::now() + delay,
            entry,
        });
        tx.wake_after(delay);
    }

    fn spawn_zip_preview_now(&mut self, generation: u64, entry: DirEntry, tx: &mut Tx) {
        if generation != self.zip_preview_gen {
            return;
        }
        if let Some(waker) = self.waker.clone() {
            let cancel = Arc::new(AtomicBool::new(false));
            let worker_cancel = Arc::clone(&cancel);
            let zip_cache = Arc::clone(&self.zip_cache);
            let home_dir = self.home_dir.clone();
            let (out_tx, out_rx) = mpsc::sync_channel(1);
            let _ = rune::task::spawn("zeropane-zip-preview", move || {
                let outcome = preview::load_zip_entry_preview(
                    zip_cache.as_ref(),
                    &entry,
                    home_dir.as_deref(),
                    &|| worker_cancel.load(Ordering::Relaxed),
                );
                if !worker_cancel.load(Ordering::Relaxed) {
                    let _ = out_tx.send((generation, outcome));
                    waker();
                }
            });
            self.active_zip_preview = Some(ActiveZipPreviewJob {
                generation,
                cancel,
                rx: out_rx,
            });
            return;
        }

        #[cfg(test)]
        {
            let outcome = preview::load_zip_entry_preview(
                self.zip_cache.as_ref(),
                &entry,
                self.home_dir.as_deref(),
                &|| false,
            );
            if let Some(outcome) = outcome {
                let _ = self.apply_preview_outcome(outcome, tx);
            }
        }
        #[cfg(not(test))]
        let _ = tx;
    }

    /// Fires a settled `.zip` Quick Look debounce timer and drains completed off-thread results.
    pub(super) fn poll_zip_preview(&mut self, tx: &mut Tx) -> bool {
        let mut changed = false;

        if let Some(pending) = self.pending_zip_preview.as_ref() {
            let now = Instant::now();
            if now >= pending.due_at {
                if let Some(pending) = self.pending_zip_preview.take() {
                    self.spawn_zip_preview_now(pending.generation, pending.entry, tx);
                    changed = true;
                }
            } else {
                tx.wake_after(pending.due_at.saturating_duration_since(now));
            }
        }

        let received = match self.active_zip_preview.as_ref() {
            Some(job) => match job.rx.try_recv() {
                Ok(msg) => Some(Ok((job.generation, msg))),
                Err(mpsc::TryRecvError::Empty) => None,
                Err(mpsc::TryRecvError::Disconnected) => Some(Err(())),
            },
            None => None,
        };

        if let Some(res) = received {
            self.active_zip_preview = None;
            if let Ok((job_gen, (generation, Some(outcome)))) = res
                && job_gen == self.zip_preview_gen
                && generation == self.zip_preview_gen
                && self.apply_preview_outcome(outcome, tx)
            {
                changed = true;
            }
        }

        changed
    }

    /// Cancels any pending remote Quick Look debounce timer or running SFTP preview fetch.
    pub fn cancel_remote_preview_job(&mut self) -> bool {
        self.remote_preview_gen = self.remote_preview_gen.wrapping_add(1).max(1);
        let had_pending = self.pending_remote_preview.take().is_some();
        let had_active = if let Some(job) = self.active_remote_preview.take() {
            job.cancel.store(true, Ordering::Relaxed);
            true
        } else {
            false
        };
        had_pending || had_active
    }

    fn schedule_remote_preview(&mut self, entry: DirEntry, delay: Duration, tx: &mut Tx) {
        let generation = self.remote_preview_gen;
        if delay.is_zero() {
            self.spawn_remote_preview_now(generation, entry, tx);
            return;
        }
        self.pending_remote_preview = Some(PendingRemotePreview {
            generation,
            due_at: Instant::now() + delay,
            entry,
        });
        tx.wake_after(delay);
    }

    fn spawn_remote_preview_now(&mut self, generation: u64, entry: DirEntry, tx: &mut Tx) {
        if generation != self.remote_preview_gen {
            return;
        }
        if let Some(waker) = self.waker.clone() {
            let cancel = Arc::new(AtomicBool::new(false));
            let worker_cancel = Arc::clone(&cancel);
            let backend = Arc::clone(&self.ssh_backend);
            let (out_tx, out_rx) = mpsc::sync_channel(1);
            let _ = rune::task::spawn("zeropane-remote-preview", move || {
                let outcome = preview::load_remote_preview(backend.as_ref(), &entry, &|| {
                    worker_cancel.load(Ordering::Relaxed)
                });
                if !worker_cancel.load(Ordering::Relaxed) {
                    let _ = out_tx.send((generation, outcome));
                    waker();
                }
            });
            self.active_remote_preview = Some(ActiveRemotePreviewJob {
                generation,
                cancel,
                rx: out_rx,
            });
            return;
        }

        #[cfg(test)]
        if self.sync_remote_backend {
            let outcome =
                preview::load_remote_preview(self.ssh_backend.as_ref(), &entry, &|| false);
            if let Some(outcome) = outcome {
                let _ = self.apply_preview_outcome(outcome, tx);
            }
        }
        #[cfg(not(test))]
        let _ = tx;
    }

    /// Fires a settled remote Quick Look debounce timer and drains completed off-thread results.
    pub(super) fn poll_remote_preview(&mut self, tx: &mut Tx) -> bool {
        let mut changed = false;

        if let Some(pending) = self.pending_remote_preview.as_ref() {
            let now = Instant::now();
            if now >= pending.due_at {
                if let Some(pending) = self.pending_remote_preview.take() {
                    self.spawn_remote_preview_now(pending.generation, pending.entry, tx);
                    changed = true;
                }
            } else {
                tx.wake_after(pending.due_at.saturating_duration_since(now));
            }
        }

        let received = match self.active_remote_preview.as_ref() {
            Some(job) => match job.rx.try_recv() {
                Ok(msg) => Some(Ok((job.generation, msg))),
                Err(mpsc::TryRecvError::Empty) => None,
                Err(mpsc::TryRecvError::Disconnected) => Some(Err(())),
            },
            None => None,
        };

        if let Some(res) = received {
            self.active_remote_preview = None;
            if let Ok((job_gen, (generation, Some(outcome)))) = res
                && job_gen == self.remote_preview_gen
                && generation == self.remote_preview_gen
                && self.apply_preview_outcome(outcome, tx)
            {
                changed = true;
            }
        }

        changed
    }

    /// Cooperatively cancels any running Quick Look thumbnail generation job (`cancelRequest:`).
    pub fn cancel_preview_thumbnail_job(&mut self) -> bool {
        self.preview_thumbnail_gen = self.preview_thumbnail_gen.wrapping_add(1).max(1);
        if let Some(job) = self.preview_thumbnail_job.take() {
            job.cancel.cancel();
            true
        } else {
            false
        }
    }

    fn start_preview_thumbnail(&mut self, path: PathBuf) {
        let _ = self.cancel_preview_thumbnail_job();
        let generation = self.preview_thumbnail_gen;
        let cancel = ThumbnailCancelHandle::new();

        let rx = if let Some(waker) = self.waker.clone() {
            let (tx, rx) = mpsc::sync_channel::<ThumbnailOutcome>(1);
            let worker_path = path.clone();
            let worker_cancel = cancel.clone();
            let _ = rune::task::spawn("zeropane-ql-thumbnail", move || {
                let pixels = macos_ql_thumb::generate_thumbnail(
                    &worker_path,
                    macos_ql_thumb::THUMBNAIL_MAX_PT,
                    macos_ql_thumb::THUMBNAIL_SCALE,
                    macos_ql_thumb::THUMBNAIL_TIMEOUT,
                    &worker_cancel,
                );
                if !worker_cancel.is_cancelled() {
                    let _ = tx.send(ThumbnailOutcome {
                        path: worker_path,
                        generation,
                        pixels,
                    });
                    waker();
                }
            });
            Some(rx)
        } else {
            None
        };

        self.preview_thumbnail_job = Some(ActivePreviewThumbnailJob {
            generation,
            path,
            cancel,
            rx,
        });
    }

    pub(super) fn poll_preview_thumbnail(&mut self, tx: &mut Tx) -> bool {
        let outcome = match self
            .preview_thumbnail_job
            .as_ref()
            .and_then(|job| job.rx.as_ref())
        {
            Some(rx) => match rx.try_recv() {
                Ok(outcome) => outcome,
                Err(mpsc::TryRecvError::Empty) => return false,
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.preview_thumbnail_job = None;
                    return false;
                }
            },
            None => return false,
        };
        self.apply_thumbnail_outcome(outcome, tx)
    }

    /// Applies an off-thread macOS Quick Look thumbnail result if generation and path still match.
    pub fn apply_thumbnail_outcome(&mut self, outcome: ThumbnailOutcome, tx: &mut Tx) -> bool {
        let matches_job = self.preview_thumbnail_job.as_ref().is_some_and(|job| {
            job.generation == outcome.generation
                && job.path == outcome.path
                && !job.cancel.is_cancelled()
        });
        if !matches_job {
            return false;
        }
        self.preview_thumbnail_job = None;

        let matches_preview = self.preview.as_ref().is_some_and(|preview| {
            preview.source_path == outcome.path
                && matches!(preview.content, PreviewContent::Metadata(_))
        });
        if !matches_preview {
            return false;
        }

        let Some(pixels) = outcome.pixels else {
            return false;
        };

        let dims = [pixels.width, pixels.height];
        let image = self
            .ensure_image_cache()
            .rgba(pixels.width, pixels.height, pixels.rgba);
        let status = if image.error().is_some() {
            return false;
        } else if image.is_ready() {
            ImageStatus::Ready(dims)
        } else {
            ImageStatus::Pending
        };

        let rev = self.next_preview_rev();
        if let Some(preview) = self.preview.as_mut()
            && let PreviewContent::Metadata(meta) = &mut preview.content
        {
            meta.thumbnail = Some(ThumbnailPreview { image, status });
            preview.revision = rev;
            tx.instant();
            return true;
        }
        false
    }

    fn ensure_image_cache(&mut self) -> &mut ImageCache {
        self.image_cache
            .get_or_insert_with(|| ImageCache::new(Arc::new(|| {})))
    }

    fn upload_pdf_page_image(
        &mut self,
        page_image: rune::PageImage,
    ) -> (rune::Image, PdfPageStatus) {
        let dims = [page_image.width, page_image.height];
        let image =
            self.ensure_image_cache()
                .rgba(page_image.width, page_image.height, page_image.rgba);
        let status = if let Some(err) = image.error() {
            PdfPageStatus::Error(err.to_string())
        } else if image.is_ready() {
            PdfPageStatus::Ready(dims)
        } else {
            PdfPageStatus::Loading
        };
        (image, status)
    }

    /// Toggles opposite-pane Quick Look preview mode on or off.
    pub fn toggle_preview(&mut self, tx: &mut Tx) {
        self.clear_type_ahead();
        if self.preview.is_some() {
            self.close_preview(tx);
        } else {
            self.open_preview_for_active(tx);
        }
    }

    /// Opens Quick Look in the pane opposite `self.active` for the currently selected entry.
    pub fn open_preview_for_active(&mut self, tx: &mut Tx) {
        let target = self.active.opposite();
        let rev = self.next_preview_rev();
        self.preview = Some(PreviewState::empty(target, rev));
        self.refresh_preview_for_active(tx);
    }

    /// Clears owned auxiliary preview buffers (`DiffState` and `AnsiLog`) to release memory promptly.
    fn clear_aux_preview_states(&mut self) {
        if !self.diff_preview_state.files().is_empty() {
            self.diff_preview_state.set_files(Vec::new());
        }
        if !self.ansi_log_state.is_empty() {
            self.ansi_log_state.clear();
        }
    }

    /// Pauses and releases any active Quick Look media `Player` immediately so audio silences at once.
    fn stop_active_media(&mut self) {
        if let Some(preview) = self.preview.as_mut()
            && let PreviewContent::Media(media) = &mut preview.content
            && let Some(player) = media.player.take()
        {
            player.pause();
            drop(player);
        }
    }

    /// Closes Quick Look, cancels in-flight work, drops payload memory, and restores opposite scroll.
    pub fn close_preview(&mut self, tx: &mut Tx) {
        self.teardown_preview_resources();
        if let Some(prev) = self.preview.take() {
            let was_markdown = matches!(prev.content, PreviewContent::Markdown(_));
            let target = prev.target_pane;
            drop(prev);
            if was_markdown {
                rune_kit_core::markdown::trim_unused();
            }
            let saved_y = self.pane(target).current_scroll_y();
            self.pane_mut(target).bump_revision();
            tx.scroll_to_instant(target.scroll_key(), 0.0, saved_y);
            tx.instant();
        }
    }

    /// Toggles soft line wrapping for Quick Look text, source, diff, and ANSI log previews (`⌥Z`).
    pub fn toggle_preview_wrap(&mut self, tx: &mut Tx) {
        if self.window_closed || self.has_modal_banner() {
            return;
        }
        self.preview_wrap = !self.preview_wrap;
        self.diff_preview_state.set_wrap(self.preview_wrap);
        if let Some(preview) = self.preview.as_mut() {
            preview.revision = preview.revision.wrapping_add(1);
            if !self.preview_wrap {
                // Reset any horizontal offset left over from a previous unwrapped session when
                // re-enabling horizontal scrolling, without disturbing the vertical reading anchor.
                tx.scroll_to_x(preview.scroll_viewport_key(), 0.0);
            }
        }
        self.status_notice = Some(if self.preview_wrap {
            "Preview line wrap: On".to_owned()
        } else {
            "Preview line wrap: Off".to_owned()
        });
        self.flush_persisted_state();
        tx.instant();
    }

    /// Switches an active Markdown Quick Look preview between `Rendered` and raw `Source` views.
    pub fn toggle_markdown_view_mode(&mut self, tx: &mut Tx) {
        if self.has_modal_banner() {
            return;
        }
        let Some(preview) = self.preview.as_mut() else {
            return;
        };
        let scroll_key = preview.scroll_key();
        let PreviewContent::Markdown(md) = &mut preview.content else {
            return;
        };
        match md.mode {
            MarkdownViewMode::Rendered => {
                md.ensure_source_cache();
                md.mode = MarkdownViewMode::Source;
            }
            MarkdownViewMode::Source => {
                md.mode = MarkdownViewMode::Rendered;
            }
        }
        preview.revision = preview.revision.wrapping_add(1);
        tx.scroll_to_instant(scroll_key, 0.0, 0.0);
        tx.instant();
    }

    /// Switches a standalone Mermaid Quick Look preview between `Rendered` and raw `Source` views.
    pub fn toggle_mermaid_view_mode(&mut self, tx: &mut Tx) {
        if self.has_modal_banner() {
            return;
        }
        let Some(preview) = self.preview.as_mut() else {
            return;
        };
        let scroll_key = preview.scroll_key();
        let PreviewContent::Mermaid(mmd) = &mut preview.content else {
            return;
        };
        match mmd.mode {
            MermaidViewMode::Rendered => {
                mmd.ensure_source_cache();
                mmd.mode = MermaidViewMode::Source;
            }
            MermaidViewMode::Source => {
                mmd.mode = MermaidViewMode::Rendered;
            }
        }
        preview.revision = preview.revision.wrapping_add(1);
        tx.scroll_to_instant(scroll_key, 0.0, 0.0);
        tx.instant();
    }

    /// Switches an active Diff Quick Look preview between `Unified` and `Split` layouts.
    pub fn toggle_diff_view_mode(&mut self, tx: &mut Tx) {
        if self.has_modal_banner() {
            return;
        }
        let Some(preview) = self.preview.as_mut() else {
            return;
        };
        let PreviewContent::Diff(diff_meta) = &mut preview.content else {
            return;
        };
        let next_mode = match diff_meta.mode {
            DiffMode::Unified => DiffMode::Split,
            DiffMode::Split => DiffMode::Unified,
        };
        diff_meta.mode = next_mode;
        self.diff_preview_state.set_mode(next_mode);
        preview.revision = preview.revision.wrapping_add(1);
        tx.instant();
    }

    /// Opens a clicked external Markdown link (`http://`, `https://`, `mailto:`) via macOS defaults.
    pub fn open_markdown_link(&mut self, url: &str, tx: &mut Tx) -> bool {
        let trimmed = url.trim();
        if !is_allowed_external_url(trimmed) {
            return false;
        }
        match tx.open_url(trimmed) {
            Ok(()) => {
                self.status_notice = Some(format!("Opened {trimmed}"));
                tx.instant();
                true
            }
            Err(err) => {
                self.status_notice = Some(format!("Could not open link: {err}"));
                tx.instant();
                false
            }
        }
    }

    /// Returns `true` when Quick Look is displaying a multi-page PDF document.
    #[must_use]
    pub fn has_multipage_pdf_preview(&self) -> bool {
        self.preview.as_ref().is_some_and(|p| {
            matches!(
                &p.content,
                PreviewContent::Pdf(pdf) if pdf.page_count > 1
            )
        })
    }

    /// Steps a multi-page PDF Quick Look preview backward by one page, clamping at page 0.
    pub fn pdf_prev_page(&mut self, tx: &mut Tx) -> bool {
        self.step_pdf_page(-1, tx)
    }

    /// Steps a multi-page PDF Quick Look preview forward by one page, clamping at the last page.
    pub fn pdf_next_page(&mut self, tx: &mut Tx) -> bool {
        self.step_pdf_page(1, tx)
    }

    fn step_pdf_page(&mut self, delta: isize, tx: &mut Tx) -> bool {
        if self.has_modal_banner() {
            return false;
        }
        let Some(preview) = self.preview.as_mut() else {
            return false;
        };
        let Some(path) = preview.source_path.as_local_path().map(Path::to_path_buf) else {
            return false;
        };
        let PreviewContent::Pdf(pdf) = &mut preview.content else {
            return false;
        };
        if pdf.page_count <= 1 {
            return false;
        }

        let target = pdf
            .page_index
            .saturating_add_signed(delta)
            .min(pdf.page_count - 1);
        if target == pdf.page_index {
            return false;
        }

        pdf.page_index = target;
        let doc = pdf.doc.clone();
        if let Some(doc) = doc {
            // Release the previous page image immediately so only one page texture is retained.
            pdf.image = None;
            pdf.status = PdfPageStatus::Loading;
            preview.revision = preview.revision.wrapping_add(1);
            if self.waker.is_some() {
                self.pdf_page_loader
                    .request((path, target, doc), |(p, idx, d)| {
                        preview::rasterize_pdf_page(p, &d, idx)
                    });
            }
        } else {
            preview.revision = preview.revision.wrapping_add(1);
        }
        tx.instant();
        true
    }

    /// Returns `true` when Quick Look is displaying an active playable video or audio preview.
    #[must_use]
    pub fn has_media_preview(&self) -> bool {
        self.preview.as_ref().is_some_and(|p| {
            matches!(
                &p.content,
                PreviewContent::Media(media) if !matches!(media.state(), PlayerState::Failed(_))
            )
        })
    }

    /// Toggles playback (Play / Pause / Replay) on the active Quick Look media preview.
    pub fn media_toggle_play(&mut self, tx: &mut Tx) -> bool {
        if self.has_modal_banner() {
            return false;
        }
        let Some(preview) = self.preview.as_mut() else {
            return false;
        };
        let PreviewContent::Media(media) = &mut preview.content else {
            return false;
        };
        if matches!(media.state(), PlayerState::Failed(_)) {
            return false;
        }

        if let Some(player) = media.player.as_ref() {
            if player.is_playing() {
                player.pause();
            } else {
                player.play();
            }
            media.last_playing = player.is_playing();
            media.last_state = player.state();
            if media.last_playing || player.is_seeking() {
                tx.wake_after(MEDIA_PROGRESS_POLL_INTERVAL);
            }
        } else {
            media.last_playing = !media.last_playing;
            media.last_state = if media.last_playing {
                PlayerState::Playing
            } else {
                PlayerState::Ready
            };
        }

        preview.revision = preview.revision.wrapping_add(1);
        tx.instant();
        true
    }

    /// Seeks the active Quick Look media preview by `delta_secs`, clamped to clip bounds.
    pub fn media_seek_relative(&mut self, delta_secs: f64, tx: &mut Tx) -> bool {
        if self.has_modal_banner() || !delta_secs.is_finite() {
            return false;
        }
        let Some(preview) = self.preview.as_mut() else {
            return false;
        };
        let PreviewContent::Media(media) = &mut preview.content else {
            return false;
        };
        if matches!(media.state(), PlayerState::Failed(_)) {
            return false;
        }

        let base = media.displayed_time();
        let mut target = (base + delta_secs).max(0.0);
        if let Some(dur) = media.effective_duration() {
            target = target.min(dur);
        }
        media.scrub_target = None;
        media.last_time = target;

        if let Some(player) = media.player.as_ref() {
            player.seek(target);
            media.last_state = player.state();
            if player.is_playing() || player.is_seeking() {
                tx.wake_after(MEDIA_PROGRESS_POLL_INTERVAL);
            }
        }

        preview.revision = preview.revision.wrapping_add(1);
        tx.instant();
        true
    }

    /// Handles scrub slider drag (`done == false` → `seek_fast`) and commit (`done == true` → `seek`).
    pub fn media_scrub(&mut self, target_secs: f64, done: bool, tx: &mut Tx) -> bool {
        if self.has_modal_banner() || !target_secs.is_finite() {
            return false;
        }
        let Some(preview) = self.preview.as_mut() else {
            return false;
        };
        let PreviewContent::Media(media) = &mut preview.content else {
            return false;
        };
        if matches!(media.state(), PlayerState::Failed(_)) {
            return false;
        }

        let mut clamped = target_secs.max(0.0);
        if let Some(dur) = media.effective_duration() {
            clamped = clamped.min(dur);
        }

        if done {
            media.scrub_target = None;
            media.last_time = clamped;
            if let Some(player) = media.player.as_ref() {
                player.seek(clamped);
            }
        } else {
            media.scrub_target = Some(clamped);
            if let Some(player) = media.player.as_ref() {
                player.seek_fast(clamped);
            }
        }

        if media
            .player
            .as_ref()
            .is_some_and(|p| p.is_playing() || p.is_seeking())
        {
            tx.wake_after(MEDIA_PROGRESS_POLL_INTERVAL);
        }

        preview.revision = preview.revision.wrapping_add(1);
        tx.instant();
        true
    }

    /// Toggles audio mute on the active Quick Look media preview (no-op when clip has no sound track).
    pub fn media_toggle_mute(&mut self, tx: &mut Tx) -> bool {
        if self.has_modal_banner() {
            return false;
        }
        let Some(preview) = self.preview.as_mut() else {
            return false;
        };
        let PreviewContent::Media(media) = &mut preview.content else {
            return false;
        };
        if matches!(media.state(), PlayerState::Failed(_)) || !media.effective_has_sound() {
            return false;
        }

        let next_muted = !media.is_muted();
        if let Some(player) = media.player.as_ref() {
            player.set_muted(next_muted);
        }
        media.last_muted = next_muted;
        preview.revision = preview.revision.wrapping_add(1);
        tx.instant();
        true
    }

    /// Observes live `Player` state and playback position; schedules wakeups strictly while playing or seeking.
    pub(super) fn poll_media_playback(&mut self, tx: &mut Tx) -> bool {
        let Some(preview) = self.preview.as_mut() else {
            return false;
        };
        let PreviewContent::Media(media) = &mut preview.content else {
            return false;
        };
        let Some(player) = media.player.as_ref() else {
            return false;
        };

        let playing = player.is_playing();
        let seeking = player.is_seeking();
        if playing || seeking {
            tx.wake_after(MEDIA_PROGRESS_POLL_INTERVAL);
        }

        let state = player.state();
        let muted = player.muted();
        let time = player.time();
        let time_changed = (time - media.last_time).abs() >= 0.05;
        let changed = state != media.last_state
            || playing != media.last_playing
            || seeking != media.last_seeking
            || muted != media.last_muted
            || time_changed;

        if changed {
            media.last_state = state;
            media.last_playing = playing;
            media.last_seeking = seeking;
            media.last_muted = muted;
            media.last_time = time;
            if let Some(dur) = player.duration().filter(|d| d.is_finite() && *d > 0.0) {
                media.duration = Some(dur);
            }
            if let Some(size) = player.natural_size().filter(|&(w, h)| w > 0 && h > 0) {
                media.natural_size = Some(size);
            }
            if let Some(sound) = player.has_sound() {
                media.has_sound = sound;
            }
            preview.revision = preview.revision.wrapping_add(1);
        }
        changed
    }

    /// Opens Quick Look immediately for a specific remote entry (used after on-demand remote
    /// symlink `STAT` resolves to a regular file). Eligible text/code/image files launch bounded
    /// SFTP preview immediately without cursor debounce; unsupported or oversized entries render
    /// zero-download metadata cards.
    pub(super) fn open_remote_preview_for_resolved_entry(&mut self, entry: &DirEntry, tx: &mut Tx) {
        let target = self.active.opposite();
        self.teardown_preview_resources();
        let was_markdown = self
            .preview
            .as_ref()
            .is_some_and(|p| matches!(p.content, PreviewContent::Markdown(_)));
        let rev = self.next_preview_rev();

        let (preview_state, should_fetch) = if preview::is_remote_preview_fetchable(entry) {
            (PreviewState::loading_for_entry(target, entry, rev), true)
        } else {
            (PreviewState::remote_metadata(target, entry, rev), false)
        };
        let scroll_key = preview_state.scroll_key();
        self.preview = Some(preview_state);
        if was_markdown {
            rune_kit_core::markdown::trim_unused();
        }
        tx.scroll_to_instant(scroll_key, 0.0, 0.0);
        if should_fetch {
            self.schedule_remote_preview(entry.clone(), Duration::ZERO, tx);
        }
        tx.instant();
    }

    /// Refreshes the open Quick Look preview to track the active pane's current selection.
    pub fn refresh_preview_for_active(&mut self, tx: &mut Tx) {
        if self.preview.is_none() {
            return;
        }
        let target = self.active.opposite();
        self.teardown_preview_resources();
        let was_markdown = self
            .preview
            .as_ref()
            .is_some_and(|p| matches!(p.content, PreviewContent::Markdown(_)));
        let rev = self.next_preview_rev();

        let Some(entry) = self.active_pane().selected_entry().cloned() else {
            self.preview = Some(PreviewState::empty(target, rev));
            if was_markdown {
                rune_kit_core::markdown::trim_unused();
            }
            return;
        };

        if self.active_pane().is_zip() || entry.is_zip() {
            let index = entry
                .path
                .zip_archive_path()
                .or_else(|| self.active_pane().zip_archive_path())
                .and_then(|archive| {
                    self.zip_cache
                        .lock()
                        .ok()
                        .and_then(|guard| guard.get_by_archive(archive))
                });
            let (node, child_count) = match (entry.path.as_zip(), index.as_deref()) {
                (Some(zip_path), Some(idx)) => (
                    idx.lookup_node(&zip_path.inner_path),
                    (entry.kind == EntryKind::Directory)
                        .then(|| idx.direct_child_count(&zip_path.inner_path))
                        .flatten(),
                ),
                _ => (None, None),
            };
            if preview::is_zip_preview_decompressible(&entry, node) {
                let preview_state = PreviewState::loading_for_entry(target, &entry, rev);
                let scroll_key = preview_state.scroll_key();
                self.preview = Some(preview_state);
                if was_markdown {
                    rune_kit_core::markdown::trim_unused();
                }
                tx.scroll_to_instant(scroll_key, 0.0, 0.0);
                self.schedule_zip_preview(entry, PREVIEW_DEBOUNCE, tx);
            } else {
                let preview_state = PreviewState::zip_metadata(
                    target,
                    &entry,
                    node,
                    child_count,
                    self.home_dir.as_deref(),
                    rev,
                );
                let scroll_key = preview_state.scroll_key();
                self.preview = Some(preview_state);
                if was_markdown {
                    rune_kit_core::markdown::trim_unused();
                }
                tx.scroll_to_instant(scroll_key, 0.0, 0.0);
            }
            return;
        }

        if entry.is_remote() {
            if preview::is_remote_preview_fetchable(&entry) {
                let preview_state = PreviewState::loading_for_entry(target, &entry, rev);
                let scroll_key = preview_state.scroll_key();
                self.preview = Some(preview_state);
                if was_markdown {
                    rune_kit_core::markdown::trim_unused();
                }
                tx.scroll_to_instant(scroll_key, 0.0, 0.0);
                self.schedule_remote_preview(entry, REMOTE_PREVIEW_DEBOUNCE, tx);
            } else {
                let preview_state = PreviewState::remote_metadata(target, &entry, rev);
                let scroll_key = preview_state.scroll_key();
                self.preview = Some(preview_state);
                if was_markdown {
                    rune_kit_core::markdown::trim_unused();
                }
                tx.scroll_to_instant(scroll_key, 0.0, 0.0);
            }
            return;
        }

        let preview_state = PreviewState::loading_for_entry(target, &entry, rev);
        let scroll_key = preview_state.scroll_key();
        self.preview = Some(preview_state);
        if was_markdown {
            rune_kit_core::markdown::trim_unused();
        }
        tx.scroll_to_instant(scroll_key, 0.0, 0.0);

        if self.waker.is_some()
            && let Some(entry_path) = entry.as_local_path().map(Path::to_path_buf)
        {
            let home_dir = self.home_dir.clone();
            let entry_kind = entry.kind;
            self.preview_loader.request(
                (entry_path, entry_kind, home_dir),
                |(path, kind, home)| {
                    preview::load_preview(&path, kind, home.as_deref(), SystemTime::now())
                },
            );
        }
    }

    /// Applies an off-thread `PreviewOutcome` if Quick Look is still open on the same path.
    pub fn apply_preview_outcome(&mut self, outcome: PreviewOutcome, tx: &mut Tx) -> bool {
        let Some(preview) = self.preview.as_ref() else {
            return false;
        };
        if preview.source_path != outcome.path {
            return false;
        }

        let scroll_key = preview.scroll_key();
        let entry_kind = preview.entry_kind;
        let outcome_path = outcome.path.clone();
        let local_path = outcome_path.as_local_path().map(Path::to_path_buf);
        let cached_dir_size = if matches!(entry_kind, EntryKind::Directory | EntryKind::AppBundle) {
            local_path
                .as_deref()
                .and_then(|p| self.active_pane().calculated_dir_size(p))
        } else {
            None
        };
        let mut start_dir_size_calc = false;
        let mut start_thumbnail_job = false;
        let mut resolved_file_size = outcome.file_size;

        self.stop_active_media();
        self.clear_aux_preview_states();
        let _ = self.cancel_preview_size_job();
        let _ = self.cancel_preview_thumbnail_job();
        let content =
            match outcome.payload {
                PreviewPayload::Text(text) => PreviewContent::Text(text),
                PreviewPayload::Markdown(loaded) => {
                    let images = if loaded.local_images.is_empty() {
                        Vec::new()
                    } else {
                        let cache = self.ensure_image_cache();
                        let limits = ImageLimits::new()
                            .with_first_frame_only(true)
                            .with_max_encoded_bytes(crate::preview::LOCAL_IMAGE_PREVIEW_MAX_BYTES);
                        loaded
                            .local_images
                            .into_iter()
                            .map(|img_ref| {
                                let image = cache.file_scaled_with_limits(
                                    &img_ref.resolved_path,
                                    IMAGE_PREVIEW_MAX_PT,
                                    IMAGE_DECODE_SCALE,
                                    limits,
                                );
                                (img_ref.raw_src, image)
                            })
                            .collect()
                    };
                    PreviewContent::Markdown(MarkdownPreview::rendered(
                        loaded.source,
                        loaded.total_bytes,
                        loaded.truncated,
                        images,
                    ))
                }
                PreviewPayload::Mermaid(loaded) => PreviewContent::Mermaid(
                    MermaidPreview::rendered(loaded.source, loaded.total_bytes, loaded.truncated),
                ),
                PreviewPayload::Diff(loaded) => {
                    self.diff_preview_state.set_files(loaded.files);
                    self.diff_preview_state.set_mode(DiffMode::Unified);
                    self.diff_preview_state.set_wrap(self.preview_wrap);
                    PreviewContent::Diff(DiffPreviewMeta {
                        file_count: loaded.file_count,
                        additions: loaded.additions,
                        deletions: loaded.deletions,
                        total_bytes: loaded.total_bytes,
                        shown_bytes: loaded.shown_bytes,
                        truncated: loaded.truncated,
                        mode: DiffMode::Unified,
                    })
                }
                PreviewPayload::AnsiLog(loaded) => {
                    self.ansi_log_state = loaded.log;
                    PreviewContent::AnsiLog(AnsiLogPreviewMeta {
                        total_bytes: loaded.total_bytes,
                        shown_bytes: loaded.shown_bytes,
                        truncated: loaded.truncated,
                    })
                }
                PreviewPayload::Pdf(loaded) => {
                    let (image, status) = self.upload_pdf_page_image(loaded.page_image);
                    PreviewContent::Pdf(PdfDocumentPreview {
                        doc: Some(loaded.doc),
                        page_count: loaded.page_count,
                        page_index: loaded.page_index,
                        image: Some(image),
                        status,
                        fallback_meta: loaded.fallback_meta,
                    })
                }
                PreviewPayload::Media(loaded) => {
                    if let Some(media_path) = outcome.path.as_local_path() {
                        let player = match loaded.kind {
                            MediaKind::Video => {
                                let player = Player::file(media_path);
                                // Videos start paused on their poster frame; unmute when audio exists
                                // so clicking Play behaves naturally like Finder Quick Look.
                                player.set_muted(!loaded.has_sound);
                                player
                            }
                            MediaKind::Audio => Player::audio(media_path),
                        };
                        if let Some(waker) = self.waker.clone() {
                            player.set_waker(waker);
                        }
                        PreviewContent::Media(Box::new(MediaPreview::from_player(*loaded, player)))
                    } else {
                        PreviewContent::Metadata(loaded.fallback_meta)
                    }
                }
                PreviewPayload::Archive(archive) => PreviewContent::Archive(archive),
                PreviewPayload::Metadata(mut meta) => {
                    if local_path.is_some()
                        && matches!(entry_kind, EntryKind::Directory | EntryKind::AppBundle)
                    {
                        if let Some(cached) = cached_dir_size {
                            meta.dir_size = DirSizeDisplay::Ready(cached);
                            resolved_file_size = Some(cached.bytes);
                        } else {
                            meta.dir_size = DirSizeDisplay::Calculating {
                                bytes_so_far: 0,
                                files_so_far: 0,
                            };
                            start_dir_size_calc = true;
                        }
                    } else if local_path.is_some()
                        && entry_kind == EntryKind::File
                        && meta.thumbnail_eligible
                    {
                        start_thumbnail_job = true;
                    }
                    PreviewContent::Metadata(meta)
                }
                PreviewPayload::Error(msg) => PreviewContent::Error(msg),
                PreviewPayload::StartImage { fallback_meta } => {
                    if let Some(img_path) = outcome.path.as_local_path() {
                        let cache = self.ensure_image_cache();
                        let limits = ImageLimits::new()
                            .with_first_frame_only(true)
                            .with_max_encoded_bytes(crate::preview::LOCAL_IMAGE_PREVIEW_MAX_BYTES);
                        let image = cache.file_scaled_with_limits(
                            img_path,
                            IMAGE_PREVIEW_MAX_PT,
                            IMAGE_DECODE_SCALE,
                            limits,
                        );
                        let status = if let Some(err) = image.error() {
                            ImageStatus::Error(err.to_string())
                        } else if image.is_ready() {
                            ImageStatus::Ready(image.size().unwrap_or([0, 0]))
                        } else {
                            ImageStatus::Pending
                        };
                        PreviewContent::Image(ImagePreview {
                            image,
                            status,
                            fallback_meta,
                        })
                    } else {
                        PreviewContent::Metadata(fallback_meta)
                    }
                }
                PreviewPayload::StartImageBytes {
                    bytes,
                    is_svg,
                    fallback_meta,
                } => {
                    // Decode remote image bytes purely in memory (zero local temp files).
                    let cache = self.ensure_image_cache();
                    let image = if is_svg {
                        cache.svg(bytes, IMAGE_PREVIEW_MAX_PT, IMAGE_DECODE_SCALE)
                    } else {
                        let limits = ImageLimits::new().with_first_frame_only(true);
                        cache.load_scaled_with_limits(
                            bytes,
                            IMAGE_PREVIEW_MAX_PT,
                            IMAGE_DECODE_SCALE,
                            limits,
                        )
                    };
                    let status = if let Some(err) = image.error() {
                        ImageStatus::Error(err.to_string())
                    } else if image.is_ready() {
                        ImageStatus::Ready(image.size().unwrap_or([0, 0]))
                    } else {
                        ImageStatus::Pending
                    };
                    PreviewContent::Image(ImagePreview {
                        image,
                        status,
                        fallback_meta,
                    })
                }
            };

        let rev = self.next_preview_rev();
        if let Some(preview_mut) = self.preview.as_mut() {
            preview_mut.kind_label = outcome.kind_label;
            if resolved_file_size.is_some() {
                preview_mut.file_size = resolved_file_size;
            }
            preview_mut.content = content;
            preview_mut.revision = rev;
        }
        tx.scroll_to_instant(scroll_key, 0.0, 0.0);
        if let Some(local_path) = local_path {
            if start_dir_size_calc {
                let active_side = self.active;
                let active_load_gen = self.pane(active_side).load_gen;
                self.start_preview_dir_size(active_side, active_load_gen, local_path, tx);
            } else if start_thumbnail_job {
                self.start_preview_thumbnail(local_path);
            }
        }
        true
    }

    /// Applies an off-thread `PdfPageOutcome` if Quick Look is still showing the matching PDF and page.
    pub fn apply_pdf_page_outcome(&mut self, outcome: PdfPageOutcome, tx: &mut Tx) -> bool {
        let matches_target = self.preview.as_ref().is_some_and(|preview| {
            preview.source_path == outcome.path
                && matches!(
                    &preview.content,
                    PreviewContent::Pdf(pdf) if pdf.page_index == outcome.page_index
                )
        });
        if !matches_target {
            return false;
        }

        let uploaded = match outcome.result {
            Ok(page_image) => {
                let (image, status) = self.upload_pdf_page_image(page_image);
                (Some(image), status)
            }
            Err(err) => (None, PdfPageStatus::Error(err)),
        };

        let rev = self.next_preview_rev();
        if let Some(preview) = self.preview.as_mut()
            && let PreviewContent::Pdf(pdf) = &mut preview.content
        {
            pdf.image = uploaded.0;
            pdf.status = uploaded.1;
            preview.revision = rev;
        }
        tx.instant();
        true
    }

    pub(super) fn poll_image_readiness(&mut self) -> bool {
        let Some(preview) = self.preview.as_mut() else {
            return false;
        };
        match &mut preview.content {
            PreviewContent::Image(img) => {
                if img.status != ImageStatus::Pending {
                    return false;
                }

                if let Some(err) = img.image.error() {
                    img.status = ImageStatus::Error(err.to_string());
                    preview.revision = preview.revision.wrapping_add(1);
                    return true;
                }
                if img.image.is_ready() {
                    let dims = img.image.size().unwrap_or([0, 0]);
                    img.status = ImageStatus::Ready(dims);
                    preview.revision = preview.revision.wrapping_add(1);
                    return true;
                }
                false
            }
            PreviewContent::Pdf(pdf) => {
                if pdf.status != PdfPageStatus::Loading {
                    return false;
                }
                let Some(img) = pdf.image.as_ref() else {
                    return false;
                };
                if let Some(err) = img.error() {
                    pdf.status = PdfPageStatus::Error(err.to_string());
                    preview.revision = preview.revision.wrapping_add(1);
                    return true;
                }
                if img.is_ready() {
                    let dims = img.size().unwrap_or([0, 0]);
                    pdf.status = PdfPageStatus::Ready(dims);
                    preview.revision = preview.revision.wrapping_add(1);
                    return true;
                }
                false
            }
            PreviewContent::Markdown(md) => {
                if md.pending_images == 0 {
                    return false;
                }
                let still_pending = md
                    .images
                    .iter()
                    .filter(|(_, img)| !img.is_ready() && img.error().is_none())
                    .count();
                if still_pending < md.pending_images {
                    md.pending_images = still_pending;
                    preview.revision = preview.revision.wrapping_add(1);
                    return true;
                }
                false
            }
            PreviewContent::Metadata(meta) => {
                let Some(thumb) = meta.thumbnail.as_mut() else {
                    return false;
                };
                if thumb.status != ImageStatus::Pending {
                    return false;
                }
                if thumb.image.error().is_some() {
                    meta.thumbnail = None;
                    preview.revision = preview.revision.wrapping_add(1);
                    return true;
                }
                if thumb.image.is_ready() {
                    let dims = thumb.image.size().unwrap_or([0, 0]);
                    thumb.status = ImageStatus::Ready(dims);
                    preview.revision = preview.revision.wrapping_add(1);
                    return true;
                }
                false
            }
            _ => false,
        }
    }

    fn next_preview_rev(&mut self) -> u64 {
        self.preview_rev = self.preview_rev.wrapping_add(1).max(1);
        self.preview_rev
    }
}

/// Returns `true` only for safe external link schemes (`http://`, `https://`, `mailto:`).
pub(super) fn is_allowed_external_url(url: &str) -> bool {
    let Some((scheme, rest)) = url.split_once(':') else {
        return false;
    };
    if scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https") {
        rest.starts_with("//") && rest.len() > 2
    } else if scheme.eq_ignore_ascii_case("mailto") {
        !rest.is_empty()
    } else {
        false
    }
}
