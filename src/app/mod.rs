//! Application state, dual-pane coordination, Quick Look preview pipeline, file operations,
//! keyboard routing, and off-thread directory loading.

mod bookmarks;
mod dir_size;
mod drag_drop;
mod external;
mod input;
mod navigation;
mod operations;
mod preview;
mod ssh;

#[cfg(test)]
mod tests;

pub use bookmarks::{BookmarksPopoverState, QuickAccessItem, QuickAccessKind};
pub use dir_size::{ActiveDirSizeJob, ActivePreviewSizeJob};
pub use drag_drop::{
    ActiveDragState, DropTarget, ExternalDragOutState, ExternalDropState, FileDragPayload,
};
#[cfg(any(test, feature = "devtools"))]
pub use drag_drop::{DragSourceItem, HoveredDropTarget};
#[cfg(test)]
pub use drag_drop::{
    is_ephemeral_external_drop, is_valid_drop_destination, is_valid_drop_location_destination,
    is_valid_external_drop_destination, resolve_drag_transfer_kind,
    resolve_external_drag_transfer_kind, resolve_location_drag_transfer_kind,
};
#[cfg(test)]
pub use external::FinderLaunchRequest;
pub use external::{EditorPickerState, TerminalPickerState};
#[cfg(test)]
pub use operations::PROGRESS_SHOW_DELAY;
pub use operations::{
    ActiveOp, ConflictPrompt, InternalClipboard, LiveOpProgress, QueuedTransfer, RemoteDeletePrompt,
};
#[cfg(any(test, feature = "devtools"))]
pub use operations::{BatchProgress, OpProgressKind};
#[cfg(test)]
pub use preview::ThumbnailOutcome;
pub use preview::{
    ActivePreviewThumbnailJob, ActiveRemotePreviewJob, ActiveZipPreviewJob, PendingRemotePreview,
    PendingZipPreview,
};
pub use ssh::{CONNECT_SERVER_INPUT_KEY, ConnectServerPopoverState};

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use rune::{AppHandle, ImageCache, Latest, Mods, TextEdit, Tx, Waker, WindowGeometry};
use rune_kit_core::ansi_log::AnsiLog;
use rune_kit_core::diff::DiffState;

use crate::editor::EditorPreference;
use crate::fs::{self, EntryKind};
use crate::location::Location;
use crate::ops::UndoEntry;
use crate::pane::{PaneSide, PaneState};
use crate::preview::{PdfPageOutcome, PreviewOutcome, PreviewState};
use crate::ssh::session::{RemoteFsBackend, SshSessionManager};
use crate::state_store::{self, PersistedState};
use crate::terminal::TerminalPreference;
use crate::watcher::DirWatcher;
use crate::zip_fs::ZipIndexCache;

/// Maximum interval between two clicks on the same row to treat them as a double-click.
const DOUBLE_CLICK_WINDOW: Duration = Duration::from_millis(400);

/// Debounce window for cursor-following local Quick Look preview requests.
const PREVIEW_DEBOUNCE: Duration = Duration::from_millis(35);

/// Debounce window before launching an SFTP prefix read for remote Quick Look previews.
pub const REMOTE_PREVIEW_DEBOUNCE: Duration = Duration::from_millis(150);

/// Active progress refresh interval while a Quick Look media clip is playing or seeking (~20 Hz).
const MEDIA_PROGRESS_POLL_INTERVAL: Duration = Duration::from_millis(50);

/// Relative seek step in seconds for `-5s` / `+5s` buttons and `←` / `→` media shortcuts.
pub const MEDIA_SEEK_STEP_SECS: f64 = 5.0;

/// Target Retina display scale for scaled Quick Look image decodes.
const IMAGE_DECODE_SCALE: f32 = 2.0;

/// Idle window after which the type-ahead filename query resets lazily on the next keystroke.
pub const TYPE_AHEAD_TIMEOUT: Duration = Duration::from_millis(700);

/// Maximum number of in-memory file-operation undo entries retained per session.
pub const MAX_UNDO_HISTORY: usize = 50;

/// Stable element key for the inline pane-header direct path navigation text input.
pub const PATH_JUMP_INPUT_KEY: &str = "path-jump-input";

/// Stable element key for the inline filename rename text input inside the active selected row.
pub const RENAME_INPUT_KEY: &str = "inline-rename-input";

/// Stable element key for the inline new-folder creation text input inside the active pane.
pub const NEW_FOLDER_INPUT_KEY: &str = "new-folder-input";

/// Stable element key for the inline new-file creation text input inside the active pane.
pub const NEW_FILE_INPUT_KEY: &str = "new-file-input";

/// Active direct path navigation session shown in the top bar (`⇧⌘G` / `⌘L`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PathJumpMeta {
    pub target_pane: PaneSide,
    pub error: Option<String>,
}

/// Active inline filename rename session shown inside the active pane's selected row (`F2`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RenameMeta {
    pub side: PaneSide,
    pub index: usize,
    pub src_path: Location,
    pub original_name: String,
    pub error: Option<String>,
}

/// Active inline new-folder creation session shown beneath the active pane's column headers (`⇧⌘N` / `F7`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewFolderMeta {
    pub side: PaneSide,
    pub parent_dir: Location,
    pub error: Option<String>,
}

/// Active inline new-file creation session shown beneath the active pane's column headers (`⌥⌘N` / `⇧F4`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewFileMeta {
    pub side: PaneSide,
    pub parent_dir: Location,
    pub error: Option<String>,
}

#[derive(Clone, Debug)]
struct TypeAheadState {
    query: String,
    last_key_at: Instant,
}

#[derive(Clone, Copy, Debug)]
struct ClickRecord {
    side: PaneSide,
    index: usize,
    at: Instant,
}

pub struct AppState {
    pub left: PaneState,
    pub right: PaneState,
    pub active: PaneSide,
    /// Whether Unix dotfiles (entries starting with `.`, excluding `..`) are displayed. Defaults to `true`.
    pub show_hidden: bool,
    /// Whether Quick Look text and source previews wrap long lines by default. Defaults to `true`.
    pub preview_wrap: bool,
    /// Preferred macOS terminal application used by `Open in <Terminal>` (defaults to `Terminal.app`).
    pub terminal_app: TerminalPreference,
    /// Preferred macOS GUI editor application used by `F4` / `Open in <Editor>` (defaults to `None`).
    pub editor_app: Option<EditorPreference>,
    pub home_dir: Option<PathBuf>,
    pub app_handle: Option<AppHandle<AppState>>,
    pub status_notice: Option<String>,
    /// User-saved bookmarked directories (local paths and remote SSH locations, capped at `MAX_BOOKMARKS`).
    pub bookmarks: Vec<Location>,
    /// Canonicalized paths corresponding to `bookmarks` so per-frame UI checks avoid disk I/O.
    canonical_bookmarks: Vec<Option<PathBuf>>,
    /// Active Bookmarks popover state (when open via `⌘B` or titlebar button).
    pub bookmarks_popover: Option<BookmarksPopoverState>,
    /// Active on-demand Terminal App picker popover state (when open via `zeropane > Terminal App…`).
    pub terminal_picker: Option<TerminalPickerState>,
    terminal_scan_gen: u64,
    /// Active on-demand Editor App picker popover state (when open via `zeropane > Editor App…` or first-use `F4`).
    pub editor_picker: Option<EditorPickerState>,
    editor_scan_gen: u64,
    /// Active on-demand Connect to Server popover state (when open via `⌘K` or titlebar `SSH`).
    pub connect_server: Option<ConnectServerPopoverState>,
    /// Owned single-line text editor state bound to `connect_server`.
    pub connect_server_edit: TextEdit,
    ssh_config_scan_gen: u64,
    /// Thread-safe SSH/SFTP backend shared with off-thread directory load tasks.
    pub ssh_backend: Arc<dyn RemoteFsBackend>,
    /// Bounded 2-slot cache of parsed `.zip` virtual archive indexes shared with worker tasks.
    pub(crate) zip_cache: Arc<Mutex<ZipIndexCache>>,
    #[cfg(test)]
    sync_remote_backend: bool,
    /// Cooperative cancellation flags for in-flight directory loads (`[Left, Right]`).
    pane_load_cancel: [Option<Arc<AtomicBool>>; 2],
    /// Pending parsed SSH connect requests for in-flight `connect_ssh_pane` calls (`[Left, Right]`)
    /// so swapping panes mid-handshake re-dispatches Home / `~`-relative targets accurately.
    pending_ssh_connect: [Option<crate::location::ParsedSshLocation>; 2],
    /// Last known local directory per pane (`[Left, Right]`), persisted to `state.conf` so app
    /// startup never initiates automatic SSH network connections.
    last_local_dirs: [PathBuf; 2],
    #[cfg(test)]
    pub last_terminal_launch: Option<(TerminalPreference, PathBuf)>,
    #[cfg(test)]
    pub last_editor_launch: Option<(EditorPreference, Vec<PathBuf>)>,
    #[cfg(test)]
    pub last_finder_launch: Option<FinderLaunchRequest>,
    /// Last non-maximized/non-fullscreen logical window size reported by `App::on_window_geometry`.
    pub window_size: Option<(u32, u32)>,
    /// Optional path to persist lightweight session state (`None` in headless scenes/tests).
    pub persistence_path: Option<PathBuf>,
    last_saved_state: Option<PersistedState>,
    state_writer: state_store::AsyncStateWriter,
    /// Active opposite-pane Quick Look preview (if open). Shadowed `PaneState` stays intact.
    pub preview: Option<PreviewState>,
    /// Independent per-pane on-demand directory size calculation jobs (`[Left, Right]`).
    pub pane_size_jobs: [Option<ActiveDirSizeJob>; 2],
    next_dir_size_job_id: u64,
    /// Active Quick Look directory size calculation job (if any).
    pub preview_size_job: Option<ActivePreviewSizeJob>,
    /// Active Quick Look macOS thumbnail generation job (if any).
    pub preview_thumbnail_job: Option<ActivePreviewThumbnailJob>,
    preview_thumbnail_gen: u64,
    /// Pending debounced remote Quick Look SFTP fetch waiting for cursor settle (`150 ms`).
    pub pending_remote_preview: Option<PendingRemotePreview>,
    /// Active off-thread cancellable remote Quick Look fetch job (if any).
    pub active_remote_preview: Option<ActiveRemotePreviewJob>,
    remote_preview_gen: u64,
    /// Pending debounced virtual `.zip` Quick Look decompression waiting for cursor settle (`35 ms`).
    pub pending_zip_preview: Option<PendingZipPreview>,
    /// Active off-thread cancellable virtual `.zip` Quick Look decompression job (if any).
    pub active_zip_preview: Option<ActiveZipPreviewJob>,
    zip_preview_gen: u64,
    /// Currently running background file operation (if any).
    pub active_op: Option<ActiveOp>,
    next_op_id: u64,
    /// Pending destination name conflict awaiting user resolution (if any).
    pub pending_conflict: Option<ConflictPrompt>,
    /// Pending permanent deletion confirmation prompt for remote SSH entries (if any).
    pub pending_remote_delete: Option<RemoteDeletePrompt>,
    /// In-memory clipboard slot for entries copied from remote SSH or virtual `.zip` panes (`⌘C`).
    pub internal_clipboard: Option<InternalClipboard>,
    /// Bounded in-memory undo stack for recent reversible file operations (`MAX_UNDO_HISTORY`).
    pub undo_stack: VecDeque<UndoEntry>,
    /// In-memory redo stack populated by undo and cleared on any new mutating file operation.
    pub redo_stack: Vec<UndoEntry>,
    /// Active in-app file drag-and-drop session state (if any).
    pub active_drag: Option<ActiveDragState>,
    /// Active external macOS file drag-in hover state (if any).
    pub external_drop: Option<ExternalDropState>,
    /// Active native macOS drag-out session handed off from zeropane (if any).
    pub external_drag_out: Option<ExternalDragOutState>,
    /// Latest modifier key state tracked via `App::on_modifiers` and drag pointer actions.
    pub active_mods: Mods,
    /// Active inline pane-header direct path editor metadata (when open via click, `⇧⌘G`, or `⌘L`).
    pub path_jump: Option<PathJumpMeta>,
    /// Owned single-line text editor state bound to `path_jump` so `on_edit` never panics.
    pub path_jump_edit: TextEdit,
    /// Active inline filename rename session metadata (when open via `F2`).
    pub rename: Option<RenameMeta>,
    /// Owned single-line text editor state bound to `rename` so `on_edit` never panics.
    pub rename_edit: TextEdit,
    /// Active inline new-folder creation session metadata (when open via `⇧⌘N` / `F7`).
    pub new_folder: Option<NewFolderMeta>,
    /// Owned single-line text editor state bound to `new_folder` so `on_edit` never panics.
    pub new_folder_edit: TextEdit,
    /// Active inline new-file creation session metadata (when open via `⌥⌘N` / `⇧F4`).
    pub new_file: Option<NewFileMeta>,
    /// Owned single-line text editor state bound to `new_file` so `on_edit` never panics.
    pub new_file_edit: TextEdit,
    /// Owned single-line text editor state for the left pane's inline quick filter (`⌘F`).
    pub left_filter_edit: TextEdit,
    /// Owned single-line text editor state for the right pane's inline quick filter (`⌘F`).
    pub right_filter_edit: TextEdit,
    /// Owned diff viewer state backing active Quick Look `.diff` / `.patch` previews.
    pub diff_preview_state: DiffState,
    /// Owned ANSI log buffer backing active Quick Look ANSI log previews.
    pub ansi_log_state: AnsiLog,
    preview_loader: Latest<PreviewOutcome>,
    pdf_page_loader: Latest<PdfPageOutcome>,
    preview_rev: u64,
    waker: Option<Waker>,
    image_cache: Option<ImageCache>,
    last_click: Option<ClickRecord>,
    type_ahead: Option<TypeAheadState>,
    dir_watcher: Option<DirWatcher>,
    deferred_watch_refresh: [bool; 2],
    /// `true` while the window is closed in macOS `keep_running` standby.
    pub window_closed: bool,
}

impl AppState {
    #[must_use]
    pub fn new(
        start_dir: PathBuf,
        home_dir: Option<PathBuf>,
        app_handle: Option<AppHandle<AppState>>,
    ) -> Self {
        Self::from_persisted(
            start_dir,
            home_dir,
            app_handle,
            PersistedState::default(),
            None,
        )
    }

    /// Creates an application state initialized from `persisted` state with graceful fallback to
    /// `default_dir` whenever a saved pane directory no longer exists on disk.
    #[must_use]
    pub fn from_persisted(
        default_dir: PathBuf,
        home_dir: Option<PathBuf>,
        app_handle: Option<AppHandle<AppState>>,
        persisted: PersistedState,
        persistence_path: Option<PathBuf>,
    ) -> Self {
        let left_dir = persisted
            .left_dir
            .as_ref()
            .filter(|dir| dir.is_dir())
            .cloned()
            .unwrap_or_else(|| default_dir.clone());
        let right_dir = persisted
            .right_dir
            .as_ref()
            .filter(|dir| dir.is_dir())
            .cloned()
            .unwrap_or(default_dir);

        let last_local_dirs = [left_dir.clone(), right_dir.clone()];
        let mut left = PaneState::new(left_dir);
        left.sort = persisted.left_sort;
        let mut right = PaneState::new(right_dir);
        right.sort = persisted.right_sort;

        let last_saved_state = persistence_path.as_ref().map(|_| persisted.clone());
        let canonical_bookmarks = persisted
            .bookmarks
            .iter()
            .map(|loc| {
                loc.as_local_path()
                    .and_then(|path| std::fs::canonicalize(path).ok())
            })
            .collect();

        Self {
            left,
            right,
            active: PaneSide::Left,
            show_hidden: persisted.show_hidden,
            preview_wrap: persisted.preview_wrap,
            terminal_app: persisted.terminal_app,
            editor_app: persisted.editor_app,
            home_dir,
            app_handle,
            status_notice: None,
            bookmarks: persisted.bookmarks,
            canonical_bookmarks,
            bookmarks_popover: None,
            terminal_picker: None,
            terminal_scan_gen: 0,
            editor_picker: None,
            editor_scan_gen: 0,
            connect_server: None,
            connect_server_edit: TextEdit::default(),
            ssh_config_scan_gen: 0,
            ssh_backend: Arc::new(SshSessionManager::new()),
            zip_cache: Arc::new(Mutex::new(ZipIndexCache::default())),
            #[cfg(test)]
            sync_remote_backend: false,
            pane_load_cancel: [None, None],
            pending_ssh_connect: [None, None],
            last_local_dirs,
            #[cfg(test)]
            last_terminal_launch: None,
            #[cfg(test)]
            last_editor_launch: None,
            #[cfg(test)]
            last_finder_launch: None,
            window_size: persisted.window_size,
            persistence_path,
            last_saved_state,
            state_writer: state_store::AsyncStateWriter::default(),
            preview: None,
            pane_size_jobs: [None, None],
            next_dir_size_job_id: 1,
            preview_size_job: None,
            preview_thumbnail_job: None,
            preview_thumbnail_gen: 0,
            pending_remote_preview: None,
            active_remote_preview: None,
            remote_preview_gen: 0,
            pending_zip_preview: None,
            active_zip_preview: None,
            zip_preview_gen: 0,
            active_op: None,
            next_op_id: 1,
            pending_conflict: None,
            pending_remote_delete: None,
            internal_clipboard: None,
            undo_stack: VecDeque::new(),
            redo_stack: Vec::new(),
            active_drag: None,
            external_drop: None,
            external_drag_out: None,
            active_mods: Mods::default(),
            path_jump: None,
            path_jump_edit: TextEdit::default(),
            rename: None,
            rename_edit: TextEdit::default(),
            new_folder: None,
            new_folder_edit: TextEdit::default(),
            new_file: None,
            new_file_edit: TextEdit::default(),
            left_filter_edit: TextEdit::default(),
            right_filter_edit: TextEdit::default(),
            diff_preview_state: DiffState::default(),
            ansi_log_state: AnsiLog::new(),
            preview_loader: Latest::default().debounce(PREVIEW_DEBOUNCE),
            pdf_page_loader: Latest::default(),
            preview_rev: 0,
            waker: None,
            image_cache: None,
            last_click: None,
            type_ahead: None,
            dir_watcher: None,
            deferred_watch_refresh: [false, false],
            window_closed: false,
        }
    }

    /// Creates a deterministic state with pre-populated panes for unit tests.
    #[cfg(test)]
    #[must_use]
    pub fn with_panes(
        left: PaneState,
        right: PaneState,
        active: PaneSide,
        home_dir: Option<PathBuf>,
    ) -> Self {
        let fallback_dir = left
            .local_cwd()
            .or_else(|| right.local_cwd())
            .map(Path::to_path_buf)
            .or_else(|| home_dir.clone())
            .unwrap_or_else(|| PathBuf::from("/"));
        let mut state = Self::from_persisted(
            fallback_dir.clone(),
            home_dir,
            None,
            PersistedState::default(),
            None,
        );
        let left_local = left
            .local_cwd()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| fallback_dir.clone());
        let right_local = right
            .local_cwd()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| fallback_dir.clone());
        state.left = left;
        state.right = right;
        state.last_local_dirs = [left_local, right_local];
        state.active = active;
        state
    }

    /// Resets workspace and transient state cleanly before populating a deterministic devtools
    /// demo scene so no preview, popover, drag, job, or preference leaks across scenes.
    #[cfg(any(test, feature = "devtools"))]
    pub fn reset_for_scene(
        &mut self,
        left: PaneState,
        right: PaneState,
        active: PaneSide,
        home_dir: Option<PathBuf>,
    ) {
        self.teardown_preview_resources();
        self.cancel_all_dir_size_jobs();
        self.cancel_all_pane_loads();
        self.disconnect_all_ssh_sessions();
        self.clear_zip_caches();
        let fallback_local = home_dir.clone().unwrap_or_else(|| PathBuf::from("/"));
        let left_local = left
            .local_cwd()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| fallback_local.clone());
        let right_local = right
            .local_cwd()
            .map(Path::to_path_buf)
            .unwrap_or(fallback_local);
        self.home_dir = home_dir;
        self.left = left;
        self.right = right;
        self.last_local_dirs = [left_local, right_local];
        self.active = active;
        self.show_hidden = true;
        self.preview_wrap = true;
        self.terminal_app = TerminalPreference::default();
        self.editor_app = None;
        self.status_notice = None;
        self.preview = None;
        self.active_op = None;
        self.pending_conflict = None;
        self.pending_remote_delete = None;
        self.internal_clipboard = None;
        self.undo_stack.clear();
        self.redo_stack.clear();
        self.active_drag = None;
        self.external_drop = None;
        self.external_drag_out = None;
        self.active_mods = Mods::default();
        self.path_jump = None;
        self.path_jump_edit = TextEdit::default();
        self.rename = None;
        self.rename_edit = TextEdit::default();
        self.new_folder = None;
        self.new_folder_edit = TextEdit::default();
        self.new_file = None;
        self.new_file_edit = TextEdit::default();
        self.left_filter_edit = TextEdit::default();
        self.right_filter_edit = TextEdit::default();
        self.bookmarks.clear();
        self.canonical_bookmarks.clear();
        self.bookmarks_popover = None;
        self.terminal_picker = None;
        self.editor_picker = None;
        self.connect_server = None;
        self.connect_server_edit = TextEdit::default();
        self.type_ahead = None;
        self.last_click = None;
        self.persistence_path = None;
        self.last_saved_state = None;
    }

    /// Attaches Rune's window `Waker` to the off-thread preview loaders and image cache (`AppSpec::setup`).
    pub fn setup(&mut self, waker: Waker) {
        self.waker = Some(waker.clone());
        self.preview_loader.set_waker(waker.clone());
        self.pdf_page_loader.set_waker(waker.clone());
        self.image_cache = Some(ImageCache::new(waker));
    }

    /// Drains settled Quick Look preview results and observes image decode readiness (`AppSpec::poll`).
    ///
    /// Returns `true` only when visible state changed so idle windows produce zero redraws.
    pub fn poll(&mut self, _now: f64, tx: &mut Tx) -> bool {
        let mut changed = false;

        if let Some(outcome) = self.preview_loader.take()
            && self.apply_preview_outcome(outcome, tx)
        {
            changed = true;
        }

        if self.poll_remote_preview(tx) {
            changed = true;
        }

        if self.poll_zip_preview(tx) {
            changed = true;
        }

        if let Some(page_outcome) = self.pdf_page_loader.take()
            && self.apply_pdf_page_outcome(page_outcome, tx)
        {
            changed = true;
        }

        if self.poll_preview_thumbnail(tx) {
            changed = true;
        }

        if self.poll_image_readiness() {
            changed = true;
        }

        if self.poll_media_playback(tx) {
            changed = true;
        }

        if self.poll_op_progress() {
            changed = true;
        }

        if self.poll_dir_size_progress() {
            changed = true;
        }

        if changed {
            tx.instant();
        }
        changed
    }

    /// Borrows the specified pane.
    #[must_use]
    pub const fn pane(&self, side: PaneSide) -> &PaneState {
        match side {
            PaneSide::Left => &self.left,
            PaneSide::Right => &self.right,
        }
    }

    /// Mutably borrows the specified pane.
    pub const fn pane_mut(&mut self, side: PaneSide) -> &mut PaneState {
        match side {
            PaneSide::Left => &mut self.left,
            PaneSide::Right => &mut self.right,
        }
    }

    /// Borrows the currently active pane.
    #[must_use]
    pub const fn active_pane(&self) -> &PaneState {
        self.pane(self.active)
    }

    /// Mutably borrows the currently active pane.
    pub const fn active_pane_mut(&mut self) -> &mut PaneState {
        self.pane_mut(self.active)
    }

    /// Borrows the quick-filter text editor state for `side`.
    #[must_use]
    pub const fn filter_edit(&self, side: PaneSide) -> &TextEdit {
        match side {
            PaneSide::Left => &self.left_filter_edit,
            PaneSide::Right => &self.right_filter_edit,
        }
    }

    /// Mutably borrows the quick-filter text editor state for `side`.
    pub const fn filter_edit_mut(&mut self, side: PaneSide) -> &mut TextEdit {
        match side {
            PaneSide::Left => &mut self.left_filter_edit,
            PaneSide::Right => &mut self.right_filter_edit,
        }
    }

    fn dismiss_inline_editors(&mut self, tx: &mut Tx) {
        self.clear_type_ahead();
        self.cancel_path_jump(tx);
        self.cancel_rename(tx);
        self.cancel_new_folder(tx);
        self.cancel_new_file(tx);
    }

    fn dismiss_popovers(&mut self, tx: Option<&mut Tx>) {
        self.close_bookmarks_popover();
        self.close_terminal_picker();
        self.close_editor_picker();
        let _ = self.close_connect_server_popover(tx);
    }

    fn dismiss_transient_ui(&mut self, tx: &mut Tx) {
        self.dismiss_popovers(Some(tx));
        self.dismiss_inline_editors(tx);
    }

    /// Spawns a background worker tied to `self.active_op`. If thread creation fails, rolls back
    /// `self.active_op`, re-syncs the undo menu, and surfaces an error notice so file mutations
    /// can never remain permanently locked out.
    pub(super) fn spawn_op_worker(
        &mut self,
        name: &'static str,
        task: impl FnOnce() + Send + 'static,
    ) {
        if let Err(err) = rune::task::spawn(name, task) {
            self.active_op = None;
            self.sync_standard_undo_menu();
            self.status_notice = Some(format!("Could not start background task: {err}"));
        }
    }

    /// Triggers asynchronous initial directory loads for both panes after frame 1 (`App::on_ready`)
    /// and starts macOS FSEvents watching for the two open pane directories.
    pub fn start_initial_loads(&mut self) {
        let left_dir = self.left.cwd.clone();
        let right_dir = self.right.cwd.clone();
        self.sync_standard_undo_menu();
        self.ensure_directory_watcher();
        self.navigate_pane(PaneSide::Left, left_dir, None);
        self.navigate_pane(PaneSide::Right, right_dir, None);
    }

    /// Starts the macOS FSEvents watcher when running with a live `AppHandle`.
    fn ensure_directory_watcher(&mut self) {
        if self.dir_watcher.is_some() {
            return;
        }
        let Some(handle) = self.app_handle.clone() else {
            return;
        };
        if let Ok(watcher) = DirWatcher::new(move |left_dirty, right_dirty| {
            handle.update_if(move |state, tx| {
                state.handle_fs_watch_event(left_dirty, right_dirty, tx)
            });
        }) {
            self.dir_watcher = Some(watcher);
        }
    }

    /// Synchronizes macOS FSEvents subscriptions with the two currently open panes:
    /// local panes watch their directory directly, virtual `.zip` panes watch their enclosing
    /// local parent directory (filtered to the archive filename), and SSH panes are skipped.
    fn sync_directory_watcher(&mut self) {
        let left_target = pane_watch_target(&self.left);
        let right_target = pane_watch_target(&self.right);
        if let Some(watcher) = self.dir_watcher.as_mut() {
            watcher.set_panes_with_targets(left_target, right_target);
        }
    }

    /// Stops macOS FSEvents watching and tears down the coalescer worker thread cleanly.
    pub fn stop_directory_watcher(&mut self) {
        if let Some(mut watcher) = self.dir_watcher.take() {
            watcher.stop();
        }
    }

    /// Enters low-resource macOS standby when the window closes (`App::on_close`):
    /// tears down active previews/media, cancels background jobs and transient UI, stops FSEvents
    /// watching, and flushes persisted state while keeping the process alive.
    pub fn handle_window_close(&mut self) {
        self.window_closed = true;
        self.teardown_preview_resources();
        if let Some(prev) = self.preview.take() {
            let was_markdown = matches!(prev.content, crate::preview::PreviewContent::Markdown(_));
            drop(prev);
            if was_markdown {
                rune_kit_core::markdown::trim_unused();
            }
        }
        self.dismiss_popovers(None);
        self.clear_type_ahead();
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
        self.active_drag = None;
        self.external_drop = None;
        self.external_drag_out = None;
        self.last_click = None;
        self.pending_conflict = None;
        self.pending_remote_delete = None;
        self.internal_clipboard = None;
        self.deferred_watch_refresh = [false, false];
        self.cancel_all_dir_size_jobs();
        self.cancel_all_pane_loads();
        self.disconnect_all_ssh_sessions();
        self.clear_zip_caches();
        self.stop_directory_watcher();
        self.flush_persisted_state();
    }

    /// Cancels any in-flight file operation and tears down all resources on application quit (`⌘Q`).
    pub fn handle_app_quit(&mut self) {
        if let Some(op) = self.active_op.as_mut() {
            op.cancelling = true;
            if let Some(control) = op.control.as_ref() {
                control.cancel();
            }
        }
        self.handle_window_close();
    }

    /// Returns `true` when any inline modal confirmation banner (`ConflictPrompt` or
    /// `RemoteDeletePrompt`) is currently open above the status bar.
    #[must_use]
    pub const fn has_modal_banner(&self) -> bool {
        self.pending_conflict.is_some() || self.pending_remote_delete.is_some()
    }

    /// Restores FSEvents watching and quietly refreshes both panes when reopening from closed
    /// macOS standby (`App::on_reopen`). Returns `false` so Rune's default reopen handler
    /// restores and activates the window.
    pub fn handle_window_reopen(&mut self, _has_visible_windows: bool, tx: &mut Tx) -> bool {
        if self.window_closed {
            self.window_closed = false;
            self.ensure_directory_watcher();
            self.sync_directory_watcher();
            if self.active_op.is_none() && !self.has_modal_banner() {
                self.refresh_pane_quietly(PaneSide::Left, tx);
                self.refresh_pane_quietly(PaneSide::Right, tx);
            }
            tx.instant();
        }
        false
    }

    /// Drops any cached `.zip` virtual archive indexes not referenced by either pane.
    ///
    /// Because opposite-pane Quick Look overlays `self.preview` without clearing the shadowed
    /// pane's `PaneState.cwd`, a `.zip` pane covered by Quick Look keeps its cached index.
    pub fn reconcile_zip_caches(&self) {
        let mut keep: Vec<&Path> = Vec::with_capacity(2);
        if let Some(left_zip) = self.left.zip_archive_path() {
            keep.push(left_zip);
        }
        if let Some(right_zip) = self.right.zip_archive_path()
            && !keep.contains(&right_zip)
        {
            keep.push(right_zip);
        }
        self.zip_cache
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .retain_archives(&keep);
    }

    /// Drops all cached `.zip` virtual archive indexes immediately (used on standby `⌘W` and quit `⌘Q`).
    pub fn clear_zip_caches(&self) {
        self.zip_cache
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clear();
    }

    /// Reopens or activates the workspace window (`File -> New Window`, `⌘N`).
    pub fn reopen_window(&mut self, tx: &mut Tx) {
        let _ = self.handle_window_reopen(false, tx);
        if let Some(handle) = self.app_handle.as_ref() {
            handle.open();
        }
    }

    /// Synchronizes the native macOS menu bar and Dock bookmarks menu with the latest bookmarks
    /// and preferred terminal/editor applications.
    pub fn sync_native_menus(&self) {
        let Some(handle) = self.app_handle.as_ref() else {
            return;
        };
        let items = crate::menu::build_native_menu_items(
            self.home_dir.as_deref(),
            &self.bookmarks,
            &self.terminal_app,
            self.editor_app.as_ref(),
        );
        let _ = handle.set_menu(items);
        self.sync_standard_undo_menu();
    }

    /// Handles a coalesced macOS FSEvents dirty notification for the left and/or right pane.
    ///
    /// Quietly refreshes affected panes off the UI thread (preserving cursor, scroll, active quick
    /// filter, multi-selection, and existing status notices, while updating an open Quick Look
    /// preview) and defers refreshes while inline editing is active.
    pub fn handle_fs_watch_event(
        &mut self,
        left_dirty: bool,
        right_dirty: bool,
        tx: &mut Tx,
    ) -> bool {
        if self.active_op.is_some() || self.has_modal_banner() {
            if left_dirty {
                self.deferred_watch_refresh[pane_side_index(PaneSide::Left)] = true;
            }
            if right_dirty {
                self.deferred_watch_refresh[pane_side_index(PaneSide::Right)] = true;
            }
            return false;
        }
        let mut refreshed_sync = false;
        for (side, dirty) in [(PaneSide::Left, left_dirty), (PaneSide::Right, right_dirty)] {
            if !dirty {
                continue;
            }
            if self.is_inline_editing_blocking_refresh(side) {
                self.deferred_watch_refresh[pane_side_index(side)] = true;
                continue;
            }
            self.deferred_watch_refresh[pane_side_index(side)] = false;
            let did_sync_update = self.refresh_pane_quietly(side, tx);
            if self.app_handle.is_none() && did_sync_update {
                refreshed_sync = true;
            }
        }
        refreshed_sync
    }

    /// Flushes any automatic FSEvents refreshes that were deferred while inline editing was active.
    pub fn flush_deferred_watch_refresh(&mut self, tx: &mut Tx) {
        if self.active_op.is_some() || self.has_modal_banner() {
            return;
        }
        for side in [PaneSide::Left, PaneSide::Right] {
            let idx = pane_side_index(side);
            if self.deferred_watch_refresh[idx] && !self.is_inline_editing_blocking_refresh(side) {
                self.deferred_watch_refresh[idx] = false;
                self.refresh_pane_quietly(side, tx);
            }
        }
    }

    fn is_inline_editing_blocking_refresh(&self, side: PaneSide) -> bool {
        self.path_jump.is_some()
            || self.rename.as_ref().is_some_and(|r| r.side == side)
            || self.new_folder.as_ref().is_some_and(|nf| nf.side == side)
            || self.new_file.as_ref().is_some_and(|nf| nf.side == side)
    }

    fn refresh_pane_quietly(&mut self, side: PaneSide, tx: &mut Tx) -> bool {
        let selected_name = self
            .pane(side)
            .selected_entry()
            .filter(|entry| entry.kind != EntryKind::Parent)
            .map(|entry| entry.name.clone());
        if let Some(zip_dir) = self.pane(side).cwd.as_zip().cloned() {
            return self.refresh_zip_pane_quietly(
                side,
                zip_dir,
                selected_name,
                side == self.active,
                tx,
            );
        }
        self.refresh_pane_with_options(side, selected_name, side == self.active, tx);
        true
    }

    /// Builds a snapshot of lightweight persistent state from the current workspace.
    ///
    /// Always persists the last local directories (never remote SSH locations) so launching
    /// zeropane never initiates automatic network connections at startup.
    #[must_use]
    pub fn persisted_snapshot(&self) -> PersistedState {
        PersistedState {
            show_hidden: self.show_hidden,
            preview_wrap: self.preview_wrap,
            terminal_app: self.terminal_app.clone(),
            editor_app: self.editor_app.clone(),
            left_dir: Some(
                self.left
                    .local_cwd()
                    .map(Path::to_path_buf)
                    .unwrap_or_else(|| self.last_local_dirs[0].clone()),
            ),
            right_dir: Some(
                self.right
                    .local_cwd()
                    .map(Path::to_path_buf)
                    .unwrap_or_else(|| self.last_local_dirs[1].clone()),
            ),
            left_sort: self.left.sort,
            right_sort: self.right.sort,
            window_size: self.window_size,
            bookmarks: self.bookmarks.clone(),
        }
    }

    /// Persists the current lightweight state atomically when persistence is enabled and state
    /// differs from the last saved snapshot.
    ///
    /// When running with a live `AppHandle`, disk I/O (including `file.sync_all()`) runs on a
    /// serialized on-demand background thread so the UI thread never blocks during `on_close`,
    /// `on_quit`, or preference toggles. In headless/unit tests (`app_handle.is_none()`), writes
    /// run synchronously so test assertions observe the saved file immediately.
    pub fn flush_persisted_state(&mut self) {
        let Some(path) = self.persistence_path.as_deref() else {
            return;
        };
        let snapshot = self.persisted_snapshot();
        if self.last_saved_state.as_ref() == Some(&snapshot) {
            return;
        }
        if self.app_handle.is_some() {
            self.last_saved_state = Some(snapshot.clone());
            self.state_writer.enqueue(path.to_path_buf(), snapshot);
        } else if state_store::save_to_path(path, &snapshot).is_ok() {
            self.last_saved_state = Some(snapshot);
        }
    }

    /// Hands Rune's `QuitCleanup` token to the background persistence writer so interactive quit
    /// waits (bounded by the hook timeout) for any in-flight `state.conf` save to complete without
    /// blocking the main thread.
    pub fn handle_quit_cleanup(&mut self, cleanup: rune::QuitCleanup) {
        self.state_writer.when_idle(move || cleanup.finish());
    }

    /// Passively records the native window's logical size from `App::on_window_geometry`.
    ///
    /// Always returns `false` so geometry observation triggers zero extra redraws.
    pub fn record_window_geometry(&mut self, geometry: WindowGeometry) -> bool {
        if let Some(size) = logical_window_size(
            geometry.physical_size,
            geometry.scale_factor,
            geometry.maximized,
            geometry.full_screen,
        ) {
            self.window_size = Some(size);
        }
        false
    }
}

fn pane_watch_target(
    pane: &PaneState,
) -> Option<(PathBuf, Option<PathBuf>, Option<std::ffi::OsString>)> {
    match &pane.cwd {
        Location::Local(dir) => Some((dir.clone(), pane.canonical_cwd.clone(), None)),
        Location::Zip(zip) => Some((
            zip.archive_parent_dir(),
            None,
            zip.archive.file_name().map(std::ffi::OsStr::to_os_string),
        )),
        Location::Ssh(_) => None,
    }
}

fn read_directory_listing_safe(dir: &Path) -> Result<fs::DirListing, String> {
    match std::panic::catch_unwind(|| fs::read_directory_listing(dir, SystemTime::now())) {
        Ok(result) => result,
        Err(_) => Err(format!("Unexpected error reading {}", dir.display())),
    }
}

fn pane_side_index(side: PaneSide) -> usize {
    match side {
        PaneSide::Left => 0,
        PaneSide::Right => 1,
    }
}

fn logical_window_size(
    physical_size: (u32, u32),
    scale_factor: f64,
    maximized: bool,
    full_screen: bool,
) -> Option<(u32, u32)> {
    if maximized
        || full_screen
        || physical_size.0 == 0
        || physical_size.1 == 0
        || !scale_factor.is_finite()
        || scale_factor <= 0.0
    {
        return None;
    }
    let logical_w = (f64::from(physical_size.0) / scale_factor).round();
    let logical_h = (f64::from(physical_size.1) / scale_factor).round();
    if logical_w <= 0.0 || logical_h <= 0.0 {
        return None;
    }
    Some(state_store::clamp_window_size(
        logical_w as u32,
        logical_h as u32,
    ))
}

fn same_directory(a: &Path, b: &Path) -> bool {
    if a == b {
        return true;
    }
    match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        (Ok(ca), Ok(cb)) => ca == cb,
        _ => false,
    }
}

fn path_is_same_or_descendant(candidate: &Path, ancestor: &Path) -> bool {
    if candidate == ancestor || candidate.starts_with(ancestor) {
        return true;
    }
    match (
        std::fs::canonicalize(candidate),
        std::fs::canonicalize(ancestor),
    ) {
        (Ok(cc), Ok(ca)) => cc == ca || cc.starts_with(&ca),
        _ => false,
    }
}

fn canonicalize_existing_prefix(path: &Path) -> PathBuf {
    for ancestor in path.ancestors() {
        if let Ok(canon) = std::fs::canonicalize(ancestor) {
            return match path.strip_prefix(ancestor) {
                Ok(rest) if !rest.as_os_str().is_empty() => canon.join(rest),
                _ => canon,
            };
        }
    }
    path.to_path_buf()
}

fn rewrite_path_prefix(cwd: &Path, old_prefix: &Path, new_prefix: &Path) -> Option<PathBuf> {
    if let Ok(rel) = cwd.strip_prefix(old_prefix) {
        return Some(if rel.as_os_str().is_empty() {
            new_prefix.to_path_buf()
        } else {
            new_prefix.join(rel)
        });
    }
    let canon_cwd = canonicalize_existing_prefix(cwd);
    let canon_old = canonicalize_existing_prefix(old_prefix);
    let rel = canon_cwd.strip_prefix(&canon_old).ok()?;
    Some(if rel.as_os_str().is_empty() {
        new_prefix.to_path_buf()
    } else {
        new_prefix.join(rel)
    })
}
