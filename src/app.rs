//! Application state, dual-pane coordination, Quick Look preview pipeline, file operations,
//! keyboard routing, and off-thread directory loading.

use std::collections::{HashSet, VecDeque};
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use rune::{
    AppHandle, ClipboardContent, DragItem, DragOperation, DragOperations, DragOutcome,
    DropFeedback, DropInfo, FileDialogOptions, FileDialogResult, FileDragId, ImageCache,
    ImageLimits, Key, KeyEvent, Latest, Mods, PayloadDragOutcome, PayloadHoverPhase, Player,
    PlayerState, PointerPress, PopupItem, PopupMenu, Shortcut, StandardUndoItem, StandardUndoState,
    TextEdit, Tx, Waker, WindowGeometry,
};
use rune_kit_core::ansi_log::AnsiLog;
use rune_kit_core::diff::{DiffMode, DiffState};

use crate::finder::{self, FinderLaunchError, MAX_REVEAL_BATCH};
use crate::fs::{self, DirEntry, EntryKind, JumpTarget, SortColumn, SortDirection, SortSpec};
use crate::ops::{
    self, ConflictInfo, ConflictResolution, HistoryFailure, HistoryFailureKind, HistoryOutcome,
    MoveRecord, OpOutcome, TransferItem, TransferKind, UndoDirection, UndoEntry,
};
use crate::pane::{PaneLoadState, PaneSide, PaneState};
use crate::preview::{
    self, AnsiLogPreviewMeta, DiffPreviewMeta, IMAGE_PREVIEW_MAX_PT, ImagePreview, ImageStatus,
    MarkdownPreview, MarkdownViewMode, MediaKind, MediaPreview, MermaidPreview, MermaidViewMode,
    PdfDocumentPreview, PdfPageOutcome, PdfPageStatus, PreviewContent, PreviewOutcome,
    PreviewPayload, PreviewState,
};
use crate::state_store::{self, MAX_BOOKMARKS, PersistedState};
use crate::terminal::{self, TerminalLaunchError, TerminalOption, TerminalPreference};
use crate::watcher::DirWatcher;

/// Maximum interval between two clicks on the same row to treat them as a double-click.
const DOUBLE_CLICK_WINDOW: Duration = Duration::from_millis(400);

/// Debounce window for cursor-following Quick Look preview requests.
const PREVIEW_DEBOUNCE: Duration = Duration::from_millis(35);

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

const CTX_OPEN: &str = "open";
const CTX_OPEN_PARENT: &str = "open-parent";
const CTX_QUICK_LOOK: &str = "quick-look";
const CTX_RENAME: &str = "rename";
const CTX_COPY_OPPOSITE: &str = "copy-opposite";
const CTX_MOVE_OPPOSITE: &str = "move-opposite";
const CTX_COPY_CLIPBOARD: &str = "copy-clipboard";
const CTX_COPY_PATH: &str = "copy-path";
const CTX_COPY_PANE_PATH: &str = "copy-pane-path";
const CTX_REVEAL_IN_FINDER: &str = "reveal-in-finder";
const CTX_OPEN_FINDER_PANE: &str = "open-finder-pane";
const CTX_TRASH: &str = "trash";
const CTX_CLEAR_SELECTION: &str = "clear-selection";
const CTX_NEW_FOLDER: &str = "new-folder";
const CTX_OPEN_TERMINAL_PANE: &str = "open-terminal-pane";
const CTX_OPEN_TERMINAL_ENTRY: &str = "open-terminal-entry";
const CTX_PASTE_COPY: &str = "paste-copy";
const CTX_PASTE_MOVE: &str = "paste-move";
const CTX_REFRESH: &str = "refresh";
const CTX_TOGGLE_HIDDEN: &str = "toggle-hidden";
const CTX_SORT_NAME: &str = "sort-name";
const CTX_SORT_SIZE: &str = "sort-size";
const CTX_SORT_MODIFIED: &str = "sort-modified";
const CTX_SORT_ASC: &str = "sort-asc";
const CTX_SORT_DESC: &str = "sort-desc";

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
    pub src_path: PathBuf,
    pub original_name: String,
    pub error: Option<String>,
}

/// Active inline new-folder creation session shown beneath the active pane's column headers (`⇧⌘N` / `F7`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewFolderMeta {
    pub side: PaneSide,
    pub parent_dir: PathBuf,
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
    fn single() -> Self {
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

/// Active state for the on-demand Terminal App picker popover (`zeropane > Terminal App…`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TerminalPickerState {
    /// `true` while the on-demand off-UI-thread terminal scan is still running.
    pub loading: bool,
    /// Detected terminals (plus the configured terminal marked unavailable if missing on disk).
    pub items: Vec<TerminalOption>,
    /// Highlighted row index inside `items`.
    pub selected: usize,
    /// Generation counter used to discard stale scan completions.
    pub scan_generation: u64,
}

/// Lightweight metadata for a single dragged filesystem entry inside an in-app drag payload.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DragSourceItem {
    pub path: PathBuf,
    pub name: String,
    pub kind: EntryKind,
}

/// Typed in-app drag payload carried via Rune's `DragPayload`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileDragPayload {
    pub source_side: PaneSide,
    pub source_dev_id: Option<u64>,
    pub items: Vec<DragSourceItem>,
}

/// Identifies the specific UI drop target currently hovered by an active drag.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DropTarget {
    Pane(PaneSide),
    DirectoryRow {
        side: PaneSide,
        index: usize,
        path: PathBuf,
    },
    ParentRow {
        side: PaneSide,
        path: PathBuf,
    },
}

impl DropTarget {
    /// Returns the pane side owning this drop target.
    #[must_use]
    pub const fn side(&self) -> PaneSide {
        match self {
            Self::Pane(side) | Self::DirectoryRow { side, .. } | Self::ParentRow { side, .. } => {
                *side
            }
        }
    }
}

/// Resolved destination metadata for the currently hovered drop target.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HoveredDropTarget {
    pub target: DropTarget,
    pub dst_dir: PathBuf,
    pub dst_dev_id: Option<u64>,
}

/// Live UI state for an active in-app file drag session.
#[derive(Clone, Debug)]
pub struct ActiveDragState {
    pub payload: FileDragPayload,
    /// O(1) lookup set for dimming dragged source rows in the source pane.
    pub source_paths: HashSet<PathBuf>,
    pub hovered_target: Option<HoveredDropTarget>,
}

/// Live UI state for an active external macOS file drag hovering over zeropane.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExternalDropState {
    pub drag_id: Option<FileDragId>,
    pub source_probe_path: Option<PathBuf>,
    pub source_dev_id: Option<u64>,
    pub source_ephemeral: bool,
    pub mods: Mods,
    pub allowed: DragOperations,
    pub resolved_kind: TransferKind,
    pub source_paths: Vec<PathBuf>,
    pub hovered_target: Option<HoveredDropTarget>,
    pub item_count: usize,
}

/// Live UI state for an active native macOS drag-out session handed off from zeropane.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExternalDragOutState {
    pub source_side: PaneSide,
    pub source_paths: HashSet<PathBuf>,
    pub item_names: Vec<String>,
}

/// Pure lexical guard validating whether `sources` may be dropped into `dst_dir`.
///
/// Rejects empty source slices, same-directory drops (for both Move and Copy), self-drops,
/// and drops into any descendant of a dragged directory without performing UI-thread disk I/O.
#[must_use]
pub fn is_valid_drop_destination(sources: &[PathBuf], dst_dir: &Path) -> bool {
    if sources.is_empty() {
        return false;
    }
    sources
        .iter()
        .all(|src| is_valid_drop_source_path(src, dst_dir))
}

/// Pure lexical check detecting whether an external drag carries macOS-staged promises, image
/// payloads, Rune hover stand-ins, or transient staging paths that MUST remain Copy-only.
///
/// Performs zero disk I/O so it is safe to call on every hover/feedback frame.
#[must_use]
pub fn is_ephemeral_external_drop(paths: &[PathBuf]) -> bool {
    let rune_drops_dir = std::env::temp_dir().join("rune-drops");
    paths.iter().any(|path| {
        if !path.is_absolute() || path.starts_with(&rune_drops_dir) {
            return true;
        }
        let parent_comps: Vec<&str> = path
            .parent()
            .into_iter()
            .flat_map(Path::components)
            .filter_map(|comp| match comp {
                Component::Normal(s) => s.to_str(),
                _ => None,
            })
            .collect();
        if parent_comps.iter().any(|&c| {
            c == "rune-drops"
                || c == "TemporaryItems"
                || c == ".TemporaryItems"
                || c == "Mail Downloads"
                || c.starts_with("NSIRD_")
                || c.starts_with("(A Document Being Saved By ")
        }) {
            return true;
        }
        parent_comps.windows(4).any(|w| {
            w[0] == "Containers" && w[2] == "Data" && matches!(w[3], "tmp" | "TemporaryItems")
        })
    })
}

/// Pure lexical guard validating whether external `sources` may be dropped into `dst_dir`
/// for the resolved `kind` (`Move` or `Copy`) without performing UI-thread disk I/O.
///
/// Always rejects empty slices, self-drops, and drops into any descendant of a dragged directory.
/// When `kind == TransferKind::Move`, also rejects same-parent drops (matching Finder's no-op
/// behavior); when `kind == TransferKind::Copy`, same-parent drops remain permitted and route
/// safely through the non-overwrite inline conflict banner.
#[must_use]
pub fn is_valid_external_drop_destination(
    sources: &[PathBuf],
    dst_dir: &Path,
    kind: TransferKind,
) -> bool {
    if sources.is_empty() {
        return false;
    }
    sources.iter().all(|src| match kind {
        TransferKind::Move => is_valid_drop_source_path(src, dst_dir),
        TransferKind::Copy => dst_dir != src && !dst_dir.starts_with(src),
    })
}

/// Resolves whether an external macOS file drag performs a Move or Copy under macOS Finder rules,
/// constrained by the drag source's allowed [`DragOperations`] and ephemeral Copy-only safety:
/// - Ephemeral drops (promises, images, Rune staged drops): Copy only (never Move).
/// - `⌥ Option` held (including `⌥+⌘`): Copy if allowed (safety takes precedence over `⌘`).
/// - `⌘ Command` held alone: Move if allowed, else Copy if allowed.
/// - No modifiers: Move only when `source_dev_id` and `dst_dev_id` are both known and equal and
///   `allowed` permits Move; otherwise Copy if allowed (failing safe while probing or across
///   volumes).
#[must_use]
pub const fn resolve_external_drag_transfer_kind(
    source_dev_id: Option<u64>,
    dst_dev_id: Option<u64>,
    mods: Mods,
    allowed: DragOperations,
    is_ephemeral: bool,
) -> Option<TransferKind> {
    if is_ephemeral {
        return if allowed.contains(DragOperation::Copy) {
            Some(TransferKind::Copy)
        } else {
            None
        };
    }
    if mods.alt {
        return if allowed.contains(DragOperation::Copy) {
            Some(TransferKind::Copy)
        } else {
            None
        };
    }
    if mods.cmd {
        if allowed.contains(DragOperation::Move) {
            return Some(TransferKind::Move);
        }
        return if allowed.contains(DragOperation::Copy) {
            Some(TransferKind::Copy)
        } else {
            None
        };
    }
    if let (Some(src), Some(dst)) = (source_dev_id, dst_dev_id)
        && src == dst
        && allowed.contains(DragOperation::Move)
    {
        return Some(TransferKind::Move);
    }
    if allowed.contains(DragOperation::Copy) {
        Some(TransferKind::Copy)
    } else {
        None
    }
}

/// Resolves the final [`TransferKind`] for a completed external file drop.
///
/// Honors `drop_op` (`Tx::drop_operation`) for WYSIWYG consistency with the native cursor badge
/// displayed at release time while enforcing ephemeral Copy-only safety, falling back to
/// [`resolve_external_drag_transfer_kind`] when `drop_op` is `None`.
#[must_use]
pub fn resolve_external_drop_execution_kind(
    paths: &[PathBuf],
    source_dev_id: Option<u64>,
    dst_dev_id: Option<u64>,
    mods: Mods,
    allowed: DragOperations,
    drop_op: Option<DragOperation>,
) -> Option<TransferKind> {
    let ephemeral = is_ephemeral_external_drop(paths);
    if ephemeral {
        return if allowed.is_empty() || allowed.contains(DragOperation::Copy) {
            Some(TransferKind::Copy)
        } else {
            None
        };
    }
    match drop_op {
        Some(DragOperation::Move) => Some(TransferKind::Move),
        Some(DragOperation::Copy) => Some(TransferKind::Copy),
        Some(_) => None,
        None => {
            resolve_external_drag_transfer_kind(source_dev_id, dst_dev_id, mods, allowed, false)
        }
    }
}

fn is_valid_drop_items(items: &[DragSourceItem], dst_dir: &Path) -> bool {
    if items.is_empty() {
        return false;
    }
    items
        .iter()
        .all(|item| is_valid_drop_source_path(&item.path, dst_dir))
}

fn is_valid_drop_source_path(src: &Path, dst_dir: &Path) -> bool {
    if src.parent() == Some(dst_dir) {
        return false;
    }
    if dst_dir == src || dst_dir.starts_with(src) {
        return false;
    }
    true
}

/// Resolves whether a drag-and-drop transfer performs a Move or Copy under macOS Finder rules:
/// - `⌥ Option` held → Copy (takes precedence over `⌘ Command` for safety).
/// - `⌘ Command` held → Move.
/// - Cross-volume (`source_dev_id != dst_dev_id` when both are known) → Copy.
/// - Same-volume (or unknown synthetic device IDs) → Move.
#[must_use]
pub const fn resolve_drag_transfer_kind(
    source_dev_id: Option<u64>,
    dst_dev_id: Option<u64>,
    mods: Mods,
) -> TransferKind {
    if mods.alt {
        return TransferKind::Copy;
    }
    if mods.cmd {
        return TransferKind::Move;
    }
    match (source_dev_id, dst_dev_id) {
        (Some(src), Some(dst)) if src != dst => TransferKind::Copy,
        _ => TransferKind::Move,
    }
}

/// Root state for the zeropane window.
/// Recorded macOS Finder launch request inspected in headless unit/runtime tests.
#[cfg(test)]
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FinderLaunchRequest {
    Reveal(Vec<PathBuf>),
    OpenDir(PathBuf),
}

/// Internal description of an off-thread Finder launch used to format status feedback.
#[derive(Clone, Debug)]
enum FinderDispatch {
    Reveal {
        paths: Vec<PathBuf>,
        single_name: Option<String>,
    },
    OpenDir {
        dir: PathBuf,
        batch_overflow_count: Option<usize>,
    },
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
    pub home_dir: Option<PathBuf>,
    pub app_handle: Option<AppHandle<AppState>>,
    pub status_notice: Option<String>,
    /// User-saved bookmarked directories (ordered, deduplicated, capped at `MAX_BOOKMARKS`).
    pub bookmarks: Vec<PathBuf>,
    /// Canonicalized paths corresponding to `bookmarks` so per-frame UI checks avoid disk I/O.
    canonical_bookmarks: Vec<Option<PathBuf>>,
    /// Active Bookmarks popover state (when open via `⌘B` or titlebar button).
    pub bookmarks_popover: Option<BookmarksPopoverState>,
    /// Active on-demand Terminal App picker popover state (when open via `zeropane > Terminal App…`).
    pub terminal_picker: Option<TerminalPickerState>,
    terminal_scan_gen: u64,
    #[cfg(test)]
    pub last_terminal_launch: Option<(TerminalPreference, PathBuf)>,
    #[cfg(test)]
    pub last_finder_launch: Option<FinderLaunchRequest>,
    /// Last non-maximized/non-fullscreen logical window size reported by `App::on_window_geometry`.
    pub window_size: Option<(u32, u32)>,
    /// Optional path to persist lightweight session state (`None` in headless scenes/tests).
    pub persistence_path: Option<PathBuf>,
    last_saved_state: Option<PersistedState>,
    /// Active opposite-pane Quick Look preview (if open). Shadowed `PaneState` stays intact.
    pub preview: Option<PreviewState>,
    /// Currently running background file operation (if any).
    pub active_op: Option<ActiveOp>,
    /// Pending destination name conflict awaiting user resolution (if any).
    pub pending_conflict: Option<ConflictPrompt>,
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
    /// Creates a new live application state starting both panes in `start_dir`.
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

        let mut left = PaneState::new(left_dir);
        left.sort = persisted.left_sort;
        let mut right = PaneState::new(right_dir);
        right.sort = persisted.right_sort;

        let last_saved_state = persistence_path.as_ref().map(|_| persisted.clone());
        let canonical_bookmarks = persisted
            .bookmarks
            .iter()
            .map(|path| std::fs::canonicalize(path).ok())
            .collect();

        Self {
            left,
            right,
            active: PaneSide::Left,
            show_hidden: persisted.show_hidden,
            preview_wrap: persisted.preview_wrap,
            terminal_app: persisted.terminal_app,
            home_dir,
            app_handle,
            status_notice: None,
            bookmarks: persisted.bookmarks,
            canonical_bookmarks,
            bookmarks_popover: None,
            terminal_picker: None,
            terminal_scan_gen: 0,
            #[cfg(test)]
            last_terminal_launch: None,
            #[cfg(test)]
            last_finder_launch: None,
            window_size: persisted.window_size,
            persistence_path,
            last_saved_state,
            preview: None,
            active_op: None,
            pending_conflict: None,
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
        let mut state = Self::from_persisted(
            left.cwd.clone(),
            home_dir,
            None,
            PersistedState::default(),
            None,
        );
        state.left = left;
        state.right = right;
        state.active = active;
        state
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

        if let Some(page_outcome) = self.pdf_page_loader.take()
            && self.apply_pdf_page_outcome(page_outcome, tx)
        {
            changed = true;
        }

        if self.poll_image_readiness() {
            changed = true;
        }

        if self.poll_media_playback(tx) {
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

    /// Closes an empty quick-filter bar on `side` while preserving non-empty active filters.
    fn close_empty_filter_bar(&mut self, side: PaneSide) {
        if self.pane(side).filter_open && !self.pane(side).has_active_filter() {
            self.pane_mut(side).filter_open = false;
            *self.filter_edit_mut(side) = TextEdit::default();
        }
    }

    /// Returns the active Quick Look preview if it currently shadows `side`.
    #[must_use]
    pub fn preview_for(&self, side: PaneSide) -> Option<&PreviewState> {
        self.preview.as_ref().filter(|p| p.target_pane == side)
    }

    fn dismiss_inline_editors(&mut self, tx: &mut Tx) {
        self.clear_type_ahead();
        self.cancel_path_jump(tx);
        self.cancel_rename(tx);
        self.cancel_new_folder(tx);
    }

    fn dismiss_popovers(&mut self) {
        self.close_bookmarks_popover();
        self.close_terminal_picker();
    }

    fn teardown_preview_resources(&mut self) {
        self.preview_loader.cancel();
        self.pdf_page_loader.cancel();
        self.stop_active_media();
        self.clear_aux_preview_states();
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

    /// Handles a primary click on empty pane space: dismisses active inline editors (such as
    /// inline rename), activates `side`, and closes any empty quick-filter bar without altering
    /// the pane's current row selection.
    pub fn click_pane_background(&mut self, side: PaneSide, tx: &mut Tx) {
        self.dismiss_inline_editors(tx);
        self.set_active_pane(side);
        self.close_empty_filter_bar(side);
        self.last_click = None;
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
            self.left.revision = self.left.revision.wrapping_add(1);
            self.right.revision = self.right.revision.wrapping_add(1);
        }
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
            self.pane_mut(target).revision = self.pane(target).revision.wrapping_add(1);
            tx.scroll_to_instant(target.scroll_key(), 0.0, saved_y);
            tx.instant();
        }
    }

    /// Toggles soft line wrapping for Quick Look text, source, diff, and ANSI log previews (`⌥Z`).
    pub fn toggle_preview_wrap(&mut self, tx: &mut Tx) {
        if self.pending_conflict.is_some() {
            return;
        }
        self.preview_wrap = !self.preview_wrap;
        self.diff_preview_state.set_wrap(self.preview_wrap);
        if let Some(preview) = self.preview.as_mut() {
            preview.revision = preview.revision.wrapping_add(1);
            if self.preview_wrap {
                tx.scroll_to_instant(preview.scroll_key(), 0.0, 0.0);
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
        if self.pending_conflict.is_some() {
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
        if self.pending_conflict.is_some() {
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
        if self.pending_conflict.is_some() {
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
        if self.pending_conflict.is_some() {
            return false;
        }
        let Some(preview) = self.preview.as_mut() else {
            return false;
        };
        let path = preview.source_path.clone();
        let PreviewContent::Pdf(pdf) = &mut preview.content else {
            return false;
        };
        if pdf.page_count <= 1 {
            return false;
        }

        let max_idx = (pdf.page_count - 1) as isize;
        let target = (pdf.page_index as isize + delta).clamp(0, max_idx) as usize;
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
            self.pdf_page_loader
                .request((path, target, doc), |(p, idx, d)| {
                    preview::rasterize_pdf_page(p, &d, idx)
                });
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
        if self.pending_conflict.is_some() {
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
        if self.pending_conflict.is_some() || !delta_secs.is_finite() {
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
        if self.pending_conflict.is_some() || !target_secs.is_finite() {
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
        if self.pending_conflict.is_some() {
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
    fn poll_media_playback(&mut self, tx: &mut Tx) -> bool {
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

        let preview_state = PreviewState::loading_for_entry(target, &entry, rev);
        let scroll_key = preview_state.scroll_key();
        self.preview = Some(preview_state);
        if was_markdown {
            rune_kit_core::markdown::trim_unused();
        }
        tx.scroll_to_instant(scroll_key, 0.0, 0.0);

        let home_dir = self.home_dir.clone();
        let entry_path = entry.path;
        let entry_kind = entry.kind;
        self.preview_loader
            .request((entry_path, entry_kind, home_dir), |(path, kind, home)| {
                preview::load_preview(&path, kind, home.as_deref(), SystemTime::now())
            });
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
        self.stop_active_media();
        self.clear_aux_preview_states();
        let content =
            match outcome.payload {
                PreviewPayload::Text(text) => PreviewContent::Text(text),
                PreviewPayload::Markdown(loaded) => {
                    let images = if loaded.local_images.is_empty() {
                        Vec::new()
                    } else {
                        let cache = self.ensure_image_cache();
                        let limits = ImageLimits::new().with_first_frame_only(true);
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
                    let player = match loaded.kind {
                        MediaKind::Video => {
                            let player = Player::file(&outcome.path);
                            // Videos start paused on their poster frame; unmute when audio exists
                            // so clicking Play behaves naturally like Finder Quick Look.
                            player.set_muted(!loaded.has_sound);
                            player
                        }
                        MediaKind::Audio => Player::audio(outcome.path.as_path()),
                    };
                    if let Some(waker) = self.waker.clone() {
                        player.set_waker(waker);
                    }
                    PreviewContent::Media(Box::new(MediaPreview::from_player(*loaded, player)))
                }
                PreviewPayload::Archive(archive) => PreviewContent::Archive(archive),
                PreviewPayload::Metadata(meta) => PreviewContent::Metadata(meta),
                PreviewPayload::Error(msg) => PreviewContent::Error(msg),
                PreviewPayload::StartImage { fallback_meta } => {
                    let cache = self.ensure_image_cache();
                    let limits = ImageLimits::new().with_first_frame_only(true);
                    let image = cache.file_scaled_with_limits(
                        &outcome.path,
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
                }
            };

        let rev = self.next_preview_rev();
        if let Some(preview_mut) = self.preview.as_mut() {
            preview_mut.kind_label = outcome.kind_label;
            if outcome.file_size.is_some() {
                preview_mut.file_size = outcome.file_size;
            }
            preview_mut.content = content;
            preview_mut.revision = rev;
        }
        tx.scroll_to_instant(scroll_key, 0.0, 0.0);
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

    fn poll_image_readiness(&mut self) -> bool {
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
            _ => false,
        }
    }

    fn next_preview_rev(&mut self) -> u64 {
        self.preview_rev = self.preview_rev.wrapping_add(1).max(1);
        self.preview_rev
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

    /// Synchronizes macOS FSEvents subscriptions with the two currently open pane directories.
    fn sync_directory_watcher(&mut self) {
        if let Some(watcher) = self.dir_watcher.as_mut() {
            watcher.set_panes(&self.left.cwd, &self.right.cwd);
        }
    }

    /// Stops macOS FSEvents watching and tears down the coalescer worker thread cleanly.
    pub fn stop_directory_watcher(&mut self) {
        if let Some(mut watcher) = self.dir_watcher.take() {
            watcher.stop();
        }
    }

    /// Enters low-resource macOS standby when the window closes (`App::on_close`):
    /// stops FSEvents watching and flushes persisted state while keeping the process alive.
    pub fn handle_window_close(&mut self) {
        self.window_closed = true;
        self.close_terminal_picker();
        self.stop_directory_watcher();
        self.flush_persisted_state();
    }

    /// Restores FSEvents watching and quietly refreshes both panes when reopening from closed
    /// macOS standby (`App::on_reopen`). Returns `false` so Rune's default reopen handler
    /// restores and activates the window.
    pub fn handle_window_reopen(&mut self, _has_visible_windows: bool, tx: &mut Tx) -> bool {
        if self.window_closed {
            self.window_closed = false;
            self.ensure_directory_watcher();
            self.sync_directory_watcher();
            if self.active_op.is_none() && self.pending_conflict.is_none() {
                self.refresh_pane_quietly(PaneSide::Left, tx);
                self.refresh_pane_quietly(PaneSide::Right, tx);
            }
            tx.instant();
        }
        false
    }

    /// Reopens or activates the workspace window (`File -> New Window`, `⌘N`).
    pub fn reopen_window(&mut self, tx: &mut Tx) {
        let _ = self.handle_window_reopen(false, tx);
        if let Some(handle) = self.app_handle.as_ref() {
            handle.open();
        }
    }

    /// Synchronizes the native macOS menu bar and Dock bookmarks menu with the latest bookmarks
    /// and preferred terminal application.
    pub fn sync_native_menus(&self) {
        let Some(handle) = self.app_handle.as_ref() else {
            return;
        };
        let items = crate::menu::build_native_menu_items(
            self.home_dir.as_deref(),
            &self.bookmarks,
            &self.terminal_app,
        );
        let _ = handle.set_menu(items);
        self.sync_standard_undo_menu();
    }

    /// Computes the current app-level macOS `Edit -> Undo` and `Edit -> Redo` menu item state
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

    /// Opens a directory selected from the macOS Dock right-click menu in the left pane,
    /// bringing the window to the front (or reopening it from closed standby) while preserving
    /// the right pane and deferring navigation during an active transfer or conflict prompt.
    pub fn open_dock_bookmark(&mut self, path: PathBuf, tx: &mut Tx) -> bool {
        let was_closed = self.window_closed;
        if was_closed {
            self.window_closed = false;
            self.ensure_directory_watcher();
            self.sync_directory_watcher();
            if self.active_op.is_none() && self.pending_conflict.is_none() {
                self.refresh_pane_quietly(PaneSide::Right, tx);
            }
        }
        if let Some(handle) = self.app_handle.as_ref() {
            handle.open();
        }
        if self.active_op.is_some() || self.pending_conflict.is_some() {
            if self.pending_conflict.is_none() {
                self.status_notice = Some("File operation in progress".to_owned());
            }
            return false;
        }

        self.bookmarks_popover = None;
        self.terminal_picker = None;
        self.sync_standard_undo_menu();
        self.clear_type_ahead();
        self.cancel_path_jump(tx);
        self.cancel_rename(tx);
        self.cancel_new_folder(tx);
        self.close_empty_filter_bar(PaneSide::Left);
        if self
            .preview
            .as_ref()
            .is_some_and(|p| p.target_pane == PaneSide::Left)
        {
            self.close_preview(tx);
        }
        tx.blur();

        if !path.is_dir() {
            if was_closed {
                self.refresh_pane_quietly(PaneSide::Left, tx);
            }
            let display = fs::abbreviate_home(&path, self.home_dir.as_deref());
            self.status_notice = Some(format!("Folder not found: {display}"));
            return false;
        }

        self.set_active_pane(PaneSide::Left);
        self.navigate_pane(PaneSide::Left, path, None);
        true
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
        if self.active_op.is_some() || self.pending_conflict.is_some() {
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
            self.refresh_pane_quietly(side, tx);
            if self.app_handle.is_none() {
                refreshed_sync = true;
            }
        }
        refreshed_sync
    }

    /// Flushes any automatic FSEvents refreshes that were deferred while inline editing was active.
    pub fn flush_deferred_watch_refresh(&mut self, tx: &mut Tx) {
        if self.active_op.is_some() || self.pending_conflict.is_some() {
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
    }

    fn refresh_pane_quietly(&mut self, side: PaneSide, tx: &mut Tx) {
        let selected_name = self
            .pane(side)
            .selected_entry()
            .filter(|entry| entry.kind != EntryKind::Parent)
            .map(|entry| entry.name.clone());
        self.refresh_pane_with_options(side, selected_name, side == self.active, tx);
    }

    /// Navigates `side` to `target_dir` off the UI thread with generation fencing and records the
    /// departed directory onto that pane's back history stack.
    pub fn navigate_pane(
        &mut self,
        side: PaneSide,
        target_dir: PathBuf,
        select_child_name: Option<String>,
    ) {
        self.navigate_pane_with_history(side, target_dir, select_child_name, true);
    }

    fn navigate_pane_with_history(
        &mut self,
        side: PaneSide,
        target_dir: PathBuf,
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
        *self.filter_edit_mut(side) = TextEdit::default();
        self.status_notice = None;
        if record_history {
            self.pane_mut(side).record_history(&target_dir);
        }
        let generation = self
            .pane_mut(side)
            .begin_navigation(target_dir.clone(), select_child_name);
        self.deferred_watch_refresh[pane_side_index(side)] = false;
        self.sync_directory_watcher();

        let Some(handle) = self.app_handle.clone() else {
            return;
        };

        let task_name = match side {
            PaneSide::Left => "zeropane read left dir",
            PaneSide::Right => "zeropane read right dir",
        };
        let _ = rune::task::spawn(task_name, move || {
            let result = read_directory_listing_safe(&target_dir);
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

    /// Navigates `side` back one entry in its directory history (`⌘[`), restoring cursor proximity.
    pub fn go_back(&mut self, side: PaneSide, tx: &mut Tx) -> bool {
        if self.pending_conflict.is_some() {
            return false;
        }
        self.dismiss_inline_editors(tx);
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
        if self.pending_conflict.is_some() {
            return false;
        }
        self.dismiss_inline_editors(tx);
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
        self.pane_mut(side)
            .apply_listing_result(generation, result, show_hidden)
    }

    /// Applies an asynchronous directory load result for `side` if `generation` is still current.
    #[allow(dead_code)]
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
        self.clear_type_ahead();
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

    fn select_sort_column_for_menu(&mut self, side: PaneSide, column: SortColumn, tx: &mut Tx) {
        if self.pane(side).sort.column == column {
            return;
        }
        self.set_pane_sort(side, SortSpec::new(column, column.default_direction()), tx);
    }

    /// Navigates `side` up to its parent directory, scheduling the exited folder to be reselected.
    pub fn navigate_parent(&mut self, side: PaneSide) -> bool {
        let cwd = &self.pane(side).cwd;
        let Some(parent) = cwd.parent().map(Path::to_path_buf) else {
            return false;
        };
        let exited_name = cwd
            .file_name()
            .map(|name| name.to_string_lossy().into_owned());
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
        self.dismiss_popovers();
        self.cancel_rename(tx);
        let side = self.active;
        let selected_name = self.selected_non_parent_name(side);
        self.status_notice = Some("Refreshed".to_owned());
        self.refresh_pane_with_options(side, selected_name, true, tx);
    }

    /// Manually refreshes both left and right panes simultaneously in place (`⇧⌘R`).
    pub fn refresh_both_panes(&mut self, tx: &mut Tx) {
        self.clear_type_ahead();
        self.dismiss_popovers();
        self.cancel_rename(tx);
        let active_side = self.active;
        for side in [PaneSide::Left, PaneSide::Right] {
            let selected_name = self.selected_non_parent_name(side);
            self.refresh_pane_with_options(side, selected_name, side == active_side, tx);
        }
        self.status_notice = Some("Refreshed both panes".to_owned());
    }

    fn refresh_pane_with_options(
        &mut self,
        side: PaneSide,
        select_name: Option<String>,
        force_preview_refresh: bool,
        tx: &mut Tx,
    ) {
        let target_dir = self.pane(side).cwd.clone();
        let fallback_index = self.pane(side).selected;
        let generation = self
            .pane_mut(side)
            .begin_refresh(select_name, fallback_index);

        let Some(handle) = self.app_handle.clone() else {
            // In headless unit tests without a live AppHandle, apply synchronously if target exists.
            if target_dir.is_dir() {
                let result = fs::read_directory_listing(&target_dir, SystemTime::now());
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
            let result = read_directory_listing_safe(&target_dir);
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
        if self.pending_conflict.is_some() {
            return;
        }
        self.set_active_pane(side);
        self.clear_type_ahead();
        self.close_bookmarks_popover();
        self.cancel_rename(tx);
        self.cancel_new_folder(tx);
        self.close_empty_filter_bar(side);
        let initial = self.display_path(side);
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
        let resolved = fs::resolve_jump_path(
            &self.path_jump_edit.text,
            &self.pane(target_pane).cwd,
            self.home_dir.as_deref(),
        );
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
        self.clear_type_ahead();
        if !self.ensure_not_busy() {
            return false;
        }
        self.close_bookmarks_popover();
        self.cancel_path_jump(tx);
        self.cancel_new_folder(tx);
        self.close_empty_filter_bar(self.active);

        let side = self.active;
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

        if ops::rename_would_collide(&src_path, &trimmed) {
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

        let Some(handle) = self.app_handle.clone() else {
            let outcome = ops::execute_rename(&src_path, &trimmed);
            self.finish_op_outcome(outcome, tx);
            return true;
        };

        let _ = rune::task::spawn("zeropane rename", move || {
            let outcome = ops::execute_rename(&src_path, &trimmed);
            handle.update_if(move |state, tx| {
                state.finish_op_outcome(outcome, tx);
                true
            });
        });
        true
    }

    /// Starts inline new-folder creation (`⇧⌘N` / `F7`) inside the active pane with a unique
    /// macOS-style default name pre-selected for immediate replacement.
    pub fn start_new_folder(&mut self, tx: &mut Tx) -> bool {
        self.clear_type_ahead();
        if !self.ensure_not_busy() {
            return false;
        }
        if matches!(self.active_pane().load_state, PaneLoadState::Error(_)) {
            return false;
        }
        self.close_bookmarks_popover();
        self.cancel_path_jump(tx);
        self.cancel_rename(tx);
        self.close_empty_filter_bar(self.active);

        let side = self.active;
        let parent_dir = self.pane(side).cwd.clone();
        let initial = ops::default_new_folder_name(&parent_dir);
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

    /// Opens and focuses the inline quick-filter bar (`⌘F`) for the active pane with zero disk I/O.
    pub fn open_quick_filter(&mut self, tx: &mut Tx) -> bool {
        if self.pending_conflict.is_some() {
            return false;
        }
        self.clear_type_ahead();
        self.close_bookmarks_popover();
        self.cancel_path_jump(tx);
        self.cancel_rename(tx);
        self.cancel_new_folder(tx);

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

    /// Builds a snapshot of lightweight persistent state from the current workspace.
    #[must_use]
    pub fn persisted_snapshot(&self) -> PersistedState {
        PersistedState {
            show_hidden: self.show_hidden,
            preview_wrap: self.preview_wrap,
            terminal_app: self.terminal_app.clone(),
            left_dir: Some(self.left.cwd.clone()),
            right_dir: Some(self.right.cwd.clone()),
            left_sort: self.left.sort,
            right_sort: self.right.sort,
            window_size: self.window_size,
            bookmarks: self.bookmarks.clone(),
        }
    }

    /// Persists the current lightweight state atomically when persistence is enabled and state
    /// differs from the last saved snapshot.
    pub fn flush_persisted_state(&mut self) {
        let Some(path) = self.persistence_path.as_deref() else {
            return;
        };
        let snapshot = self.persisted_snapshot();
        if self.last_saved_state.as_ref() == Some(&snapshot) {
            return;
        }
        if state_store::save_to_path(path, &snapshot).is_ok() {
            self.last_saved_state = Some(snapshot);
        }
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

    /// Returns `true` if the active pane's current directory is bookmarked without touching the
    /// filesystem on the UI thread.
    #[must_use]
    pub fn is_active_dir_bookmarked(&self) -> bool {
        let pane = self.active_pane();
        let cwd = pane.cwd.as_path();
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

    /// Resolves currently available macOS Quick Access directories.
    #[must_use]
    pub fn available_quick_access(&self) -> Vec<QuickAccessItem> {
        QuickAccessKind::available_items(self.home_dir.as_deref())
    }

    /// Toggles the on-demand Bookmarks popover (`⌘B`).
    pub fn toggle_bookmarks_popover(&mut self, tx: &mut Tx) -> bool {
        if self.bookmarks_popover.is_some() {
            self.close_bookmarks_popover()
        } else {
            self.open_bookmarks_popover(tx)
        }
    }

    /// Opens the on-demand Bookmarks popover anchored below the titlebar trigger (`⌘B`).
    pub fn open_bookmarks_popover(&mut self, tx: &mut Tx) -> bool {
        if self.pending_conflict.is_some() {
            return false;
        }
        self.clear_type_ahead();
        self.close_terminal_picker();
        self.cancel_path_jump(tx);
        self.cancel_rename(tx);
        self.cancel_new_folder(tx);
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

    /// Opens the on-demand Terminal App picker popover (`zeropane > Terminal App…`), scanning
    /// standard macOS application directories off the UI thread only when invoked.
    pub fn open_terminal_picker(&mut self, tx: &mut Tx) -> bool {
        if self.window_closed {
            self.reopen_window(tx);
        }
        if self.pending_conflict.is_some() {
            return false;
        }
        self.clear_type_ahead();
        self.close_bookmarks_popover();
        self.cancel_path_jump(tx);
        self.cancel_rename(tx);
        self.cancel_new_folder(tx);
        self.close_empty_filter_bar(self.active);
        tx.blur();

        self.terminal_scan_gen = self.terminal_scan_gen.wrapping_add(1);
        let generation = self.terminal_scan_gen;

        if let Some(handle) = self.app_handle.clone() {
            let current = self.terminal_app.clone();
            let home_dir = self.home_dir.clone();
            self.terminal_picker = Some(TerminalPickerState {
                loading: true,
                items: Vec::new(),
                selected: 0,
                scan_generation: generation,
            });
            let _ = rune::task::spawn("zeropane-terminal-scan", move || {
                let items = terminal::scan_installed_terminals(&current, home_dir.as_deref());
                handle.update(move |s, tx| {
                    s.apply_terminal_scan_results(generation, items);
                    tx.instant();
                });
            });
        } else {
            // Headless runs and tests stay deterministic without scanning host `/Applications`.
            let mut items = vec![TerminalOption {
                preference: TerminalPreference::default(),
                display_name: "Terminal".to_owned(),
                app_path: Some(PathBuf::from("/System/Applications/Utilities/Terminal.app")),
                available: true,
                is_default: true,
            }];
            if self.terminal_app != TerminalPreference::default() {
                items.push(TerminalOption {
                    preference: self.terminal_app.clone(),
                    display_name: self.terminal_app.display_name().to_owned(),
                    app_path: None,
                    available: false,
                    is_default: false,
                });
            }
            let selected = items
                .iter()
                .position(|item| item.preference == self.terminal_app)
                .unwrap_or(0);
            self.terminal_picker = Some(TerminalPickerState {
                loading: false,
                items,
                selected,
                scan_generation: generation,
            });
        }
        self.sync_standard_undo_menu();
        true
    }

    /// Opens the Terminal App picker with deterministic items (for headless scenes and tests).
    pub fn open_terminal_picker_with_items(&mut self, items: Vec<TerminalOption>) {
        self.terminal_scan_gen = self.terminal_scan_gen.wrapping_add(1);
        let selected = items
            .iter()
            .position(|item| item.preference == self.terminal_app)
            .unwrap_or(0);
        self.terminal_picker = Some(TerminalPickerState {
            loading: false,
            items,
            selected,
            scan_generation: self.terminal_scan_gen,
        });
        self.sync_standard_undo_menu();
    }

    /// Applies an off-thread terminal scan result when `generation` matches the open picker.
    pub fn apply_terminal_scan_results(&mut self, generation: u64, items: Vec<TerminalOption>) {
        let Some(picker) = self.terminal_picker.as_mut() else {
            return;
        };
        if picker.scan_generation != generation {
            return;
        }
        let selected = items
            .iter()
            .position(|item| item.preference == self.terminal_app)
            .unwrap_or(0);
        picker.loading = false;
        picker.items = items;
        picker.selected = selected;
    }

    /// Closes the Terminal App picker popover and discards transient scan results from memory.
    pub fn close_terminal_picker(&mut self) -> bool {
        let closed = self.terminal_picker.take().is_some();
        if closed {
            self.sync_standard_undo_menu();
        }
        closed
    }

    /// Moves selection down inside the open Terminal App picker popover.
    pub fn terminal_picker_move_down(&mut self) -> bool {
        let Some(picker) = self.terminal_picker.as_mut() else {
            return false;
        };
        if picker.items.is_empty() {
            return false;
        }
        let next = (picker.selected + 1).min(picker.items.len() - 1);
        let changed = next != picker.selected;
        picker.selected = next;
        changed
    }

    /// Moves selection up inside the open Terminal App picker popover.
    pub fn terminal_picker_move_up(&mut self) -> bool {
        let Some(picker) = self.terminal_picker.as_mut() else {
            return false;
        };
        let next = picker.selected.saturating_sub(1);
        let changed = next != picker.selected;
        picker.selected = next;
        changed
    }

    /// Activates item `index` inside the Terminal App picker popover.
    pub fn select_terminal_picker_index(&mut self, index: usize) -> bool {
        let target = self
            .terminal_picker
            .as_ref()
            .and_then(|picker| picker.items.get(index))
            .map(|item| item.preference.clone());
        let Some(pref) = target else {
            return false;
        };
        self.set_terminal_preference(pref);
        true
    }

    /// Activates the currently highlighted entry inside the Terminal App picker popover.
    pub fn activate_terminal_picker_selected(&mut self) -> bool {
        let Some(selected) = self.terminal_picker.as_ref().map(|picker| picker.selected) else {
            return false;
        };
        self.select_terminal_picker_index(selected)
    }

    /// Updates the preferred terminal application, persists `state.conf`, refreshes native menu
    /// titles, and closes any open Terminal App picker popover.
    pub fn set_terminal_preference(&mut self, pref: TerminalPreference) {
        let display_name = pref.display_name().to_owned();
        self.terminal_app = pref;
        self.terminal_picker = None;
        self.status_notice = Some(format!("Terminal set to {display_name}"));
        self.flush_persisted_state();
        self.sync_native_menus();
    }

    /// Opens the native macOS `NSOpenPanel` so the user can choose a custom `.app` terminal.
    pub fn choose_custom_terminal_app(&mut self, tx: &mut Tx) {
        let options = FileDialogOptions {
            title: "Choose Terminal Application".to_owned(),
            directory: Some(PathBuf::from("/Applications")),
            filters: vec![("Applications".to_owned(), vec!["app".to_owned()])],
            add_to_recent: false,
            ..FileDialogOptions::default()
        };
        tx.open_file(options, |s: &mut AppState, result: FileDialogResult, _| {
            s.handle_custom_terminal_dialog_result(result);
        });
    }

    /// Processes the native file dialog answer from `Choose Other…`.
    pub fn handle_custom_terminal_dialog_result(&mut self, result: FileDialogResult) {
        match result {
            Ok(Some(path)) => {
                match terminal::normalize_selected_app(&path, self.home_dir.as_deref()) {
                    Ok(pref) => self.set_terminal_preference(pref),
                    Err(err) => {
                        self.status_notice = Some(err);
                    }
                }
            }
            Ok(None) => {}
            Err(err) => {
                self.status_notice = Some(format!("Could not choose application: {err}"));
            }
        }
    }

    /// Opens the active pane's current directory in the configured macOS terminal (`⌃⌘T` / `File`
    /// menu), always targeting the pane's current directory even when a folder row is focused.
    pub fn open_active_pane_in_terminal(&mut self, tx: &mut Tx) -> bool {
        if self.window_closed {
            return false;
        }
        self.open_pane_in_terminal(self.active, tx)
    }

    /// Opens `side`'s current directory in the configured macOS terminal.
    pub fn open_pane_in_terminal(&mut self, side: PaneSide, tx: &mut Tx) -> bool {
        if matches!(self.pane(side).load_state, PaneLoadState::Error(_)) {
            self.status_notice = Some("Cannot open terminal: directory unavailable".to_owned());
            return false;
        }
        let dir = self.pane(side).cwd.clone();
        self.open_directory_in_terminal(dir, tx)
    }

    /// Launches the configured macOS terminal targeting `dir` off the UI thread.
    ///
    /// Headless runs and automated tests record the request and report status without spawning
    /// external macOS terminal processes.
    pub fn open_directory_in_terminal(&mut self, dir: PathBuf, tx: &mut Tx) -> bool {
        self.clear_type_ahead();
        self.close_bookmarks_popover();
        self.close_terminal_picker();
        self.cancel_path_jump(tx);
        self.cancel_rename(tx);
        self.cancel_new_folder(tx);

        let pref = self.terminal_app.clone();
        if let Some(handle) = self.app_handle.clone() {
            let home_dir = self.home_dir.clone();
            let _ = rune::task::spawn("zeropane-terminal-launch", move || {
                let outcome = terminal::launch_in_terminal(&pref, &dir, home_dir.as_deref());
                handle.update(move |s, tx| {
                    s.finish_terminal_launch(&pref, &dir, outcome);
                    tx.instant();
                });
            });
        } else {
            #[cfg(test)]
            {
                self.last_terminal_launch = Some((pref.clone(), dir.clone()));
            }
            self.finish_terminal_launch(&pref, &dir, Ok(()));
        }
        true
    }

    /// Updates `status_notice` after an off-thread terminal launch completes or fails.
    pub fn finish_terminal_launch(
        &mut self,
        pref: &TerminalPreference,
        dir: &Path,
        outcome: Result<(), TerminalLaunchError>,
    ) {
        match outcome {
            Ok(()) => {
                let display_name = pref.display_name();
                let short_dir = fs::abbreviate_home(dir, self.home_dir.as_deref());
                self.status_notice = Some(format!("Opened {display_name} in {short_dir}"));
            }
            Err(err) => {
                self.status_notice = Some(err.to_string());
            }
        }
    }

    /// Reveals the active pane's selected entry (or multi-selection) in macOS Finder (`⌥⌘R` /
    /// `File -> Reveal in Finder`), falling back to opening the active pane's directory when no
    /// real entry is selected or when selection exceeds `MAX_REVEAL_BATCH`.
    pub fn reveal_active_in_finder(&mut self, tx: &mut Tx) -> bool {
        if self.window_closed {
            return false;
        }
        self.reveal_pane_selection_in_finder(self.active, tx)
    }

    /// Reveals `side`'s selected item(s) in macOS Finder, or opens `side`'s current directory
    /// when no real item is selected or the selection exceeds `MAX_REVEAL_BATCH`.
    pub fn reveal_pane_selection_in_finder(&mut self, side: PaneSide, tx: &mut Tx) -> bool {
        if self.window_closed {
            return false;
        }
        let targets = self.pane(side).action_targets();
        if targets.is_empty() {
            return self.open_pane_in_finder(side, tx);
        }
        if targets.len() > MAX_REVEAL_BATCH {
            if matches!(self.pane(side).load_state, PaneLoadState::Error(_)) {
                self.status_notice =
                    Some("Cannot open in Finder: directory unavailable".to_owned());
                return false;
            }
            let dir = self.pane(side).cwd.clone();
            return self.launch_finder(
                FinderDispatch::OpenDir {
                    dir,
                    batch_overflow_count: Some(targets.len()),
                },
                tx,
            );
        }

        let single_name = (targets.len() == 1).then(|| targets[0].name.clone());
        let paths: Vec<PathBuf> = targets.into_iter().map(|entry| entry.path).collect();
        self.launch_finder(FinderDispatch::Reveal { paths, single_name }, tx)
    }

    /// Opens `side`'s current directory in macOS Finder off the UI thread.
    pub fn open_pane_in_finder(&mut self, side: PaneSide, tx: &mut Tx) -> bool {
        if self.window_closed {
            return false;
        }
        if matches!(self.pane(side).load_state, PaneLoadState::Error(_)) {
            self.status_notice = Some("Cannot open in Finder: directory unavailable".to_owned());
            return false;
        }
        let dir = self.pane(side).cwd.clone();
        self.launch_finder(
            FinderDispatch::OpenDir {
                dir,
                batch_overflow_count: None,
            },
            tx,
        )
    }

    /// Executes a macOS Finder launch off the UI thread, recording requests safely without
    /// spawning external Finder processes during headless runs or automated tests.
    fn launch_finder(&mut self, request: FinderDispatch, tx: &mut Tx) -> bool {
        self.clear_type_ahead();
        self.close_bookmarks_popover();
        self.close_terminal_picker();
        self.cancel_path_jump(tx);
        self.cancel_rename(tx);
        self.cancel_new_folder(tx);

        if let Some(handle) = self.app_handle.clone() {
            let _ = rune::task::spawn("zeropane-finder-launch", move || {
                let outcome = match &request {
                    FinderDispatch::Reveal { paths, .. } => finder::reveal_in_finder(paths),
                    FinderDispatch::OpenDir { dir, .. } => finder::open_dir_in_finder(dir),
                };
                handle.update(move |s, tx| {
                    s.finish_finder_launch(&request, outcome);
                    tx.instant();
                });
            });
        } else {
            #[cfg(test)]
            {
                self.last_finder_launch = Some(match &request {
                    FinderDispatch::Reveal { paths, .. } => {
                        FinderLaunchRequest::Reveal(paths.clone())
                    }
                    FinderDispatch::OpenDir { dir, .. } => {
                        FinderLaunchRequest::OpenDir(dir.clone())
                    }
                });
            }
            self.finish_finder_launch(&request, Ok(()));
        }
        true
    }

    /// Updates `status_notice` after an off-thread Finder launch completes or fails.
    fn finish_finder_launch(
        &mut self,
        request: &FinderDispatch,
        outcome: Result<(), FinderLaunchError>,
    ) {
        match outcome {
            Ok(()) => match request {
                FinderDispatch::Reveal {
                    paths,
                    single_name: Some(name),
                } if paths.len() == 1 => {
                    self.status_notice = Some(format!("Revealed \"{name}\" in Finder"));
                }
                FinderDispatch::Reveal { paths, .. } => {
                    self.status_notice = Some(format!("Revealed {} items in Finder", paths.len()));
                }
                FinderDispatch::OpenDir {
                    dir,
                    batch_overflow_count: Some(count),
                } => {
                    let short_dir = fs::abbreviate_home(dir, self.home_dir.as_deref());
                    self.status_notice = Some(format!(
                        "Opened {short_dir} in Finder ({count} items exceeds reveal limit)"
                    ));
                }
                FinderDispatch::OpenDir {
                    dir,
                    batch_overflow_count: None,
                } => {
                    let short_dir = fs::abbreviate_home(dir, self.home_dir.as_deref());
                    self.status_notice = Some(format!("Opened {short_dir} in Finder"));
                }
            },
            Err(err) => {
                self.status_notice = Some(err.to_string());
            }
        }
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
                Some(qa.path.clone())
            } else {
                let bm_idx = index.saturating_sub(pop.quick_access.len());
                self.bookmarks.get(bm_idx).cloned()
            }
        };
        let Some(path) = target else {
            return false;
        };
        self.bookmarks_popover = None;
        self.sync_standard_undo_menu();
        self.clear_type_ahead();
        self.cancel_path_jump(tx);
        self.cancel_rename(tx);
        self.cancel_new_folder(tx);
        tx.blur();
        let side = self.active;
        self.navigate_pane(side, path, None);
        true
    }

    /// Adds or removes the active pane's current directory from user bookmarks (`⌘D`).
    pub fn toggle_bookmark_active(&mut self, _tx: &mut Tx) -> bool {
        if self.pending_conflict.is_some() {
            return false;
        }
        let cwd = self.active_pane().cwd.clone();
        let label = fs::dir_title(&cwd);
        if let Some(pos) = self.bookmarks.iter().position(|b| same_directory(b, &cwd)) {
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
        if self.bookmarks.len() >= MAX_BOOKMARKS {
            self.status_notice = Some(format!("Bookmark limit reached ({MAX_BOOKMARKS})"));
            return false;
        }
        let canon = self
            .active_pane()
            .canonical_cwd
            .clone()
            .or_else(|| std::fs::canonicalize(&cwd).ok());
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
        let label = fs::dir_title(&removed);
        self.clamp_popover_selection();
        self.status_notice = Some(format!("Removed bookmark \"{label}\""));
        self.flush_persisted_state();
        self.sync_native_menus();
        true
    }

    /// Jumps the active pane directly to a standard macOS Quick Access folder (`⇧⌘H`, `⇧⌘D`,
    /// `⇧⌘O`, `⌥⌘L`, `⇧⌘A`).
    pub fn jump_quick_access(&mut self, kind: QuickAccessKind, tx: &mut Tx) -> bool {
        if self.pending_conflict.is_some() {
            return false;
        }
        self.bookmarks_popover = None;
        self.sync_standard_undo_menu();
        self.clear_type_ahead();
        self.cancel_path_jump(tx);
        self.cancel_rename(tx);
        self.cancel_new_folder(tx);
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

        if ops::folder_name_exists(&parent_dir, &trimmed) {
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

        let Some(handle) = self.app_handle.clone() else {
            let outcome = ops::execute_create_folder(&parent_dir, &trimmed);
            self.finish_op_outcome(outcome, tx);
            return true;
        };

        let _ = rune::task::spawn("zeropane create folder", move || {
            let outcome = ops::execute_create_folder(&parent_dir, &trimmed);
            handle.update_if(move |state, tx| {
                state.finish_op_outcome(outcome, tx);
                true
            });
        });
        true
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

    /// Copies the absolute POSIX path(s) of the active pane's selected entry or multi-selection
    /// as plain text (`⌥⌘C` / `Edit -> Copy Path`), falling back to the active pane's current
    /// directory when no real entry is selected (such as on `..` or in an empty folder).
    pub fn copy_selected_paths_to_clipboard(&mut self, tx: &mut Tx) -> bool {
        if self.window_closed {
            return false;
        }
        self.clear_type_ahead();
        let targets = self.active_pane().action_targets();
        if targets.is_empty() {
            return self.copy_pane_path_to_clipboard(self.active, tx);
        }

        if targets.len() == 1 {
            let entry = &targets[0];
            let text = finder::format_paths_for_clipboard(std::slice::from_ref(&entry.path));
            tx.copy(text);
            self.status_notice = Some(format!("Copied path for \"{}\"", entry.name));
            return true;
        }

        let paths: Vec<PathBuf> = targets.into_iter().map(|entry| entry.path).collect();
        let count = paths.len();
        let text = finder::format_paths_for_clipboard(&paths);
        tx.copy(text);
        self.status_notice = Some(format!("Copied {count} paths"));
        true
    }

    /// Copies `side`'s current directory absolute POSIX path as plain text to the clipboard.
    pub fn copy_pane_path_to_clipboard(&mut self, side: PaneSide, tx: &mut Tx) -> bool {
        if self.window_closed {
            return false;
        }
        self.clear_type_ahead();
        let dir = self.pane(side).cwd.clone();
        let text = finder::format_paths_for_clipboard(std::slice::from_ref(&dir));
        tx.copy(text);
        let short_dir = fs::abbreviate_home(&dir, self.home_dir.as_deref());
        self.status_notice = Some(format!("Copied path \"{short_dir}\""));
        true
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

    fn push_undo_entry(&mut self, entry: UndoEntry) {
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

    fn ensure_not_busy(&mut self) -> bool {
        if self.active_op.is_some() {
            self.status_notice = Some("Another file operation is in progress".to_owned());
            return false;
        }
        self.pending_conflict.is_none()
    }

    fn start_transfer_queue(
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

    /// Returns `true` when no transfer, conflict banner, popover, or inline editor blocks starting a drag.
    #[must_use]
    pub fn can_start_file_drag(&self) -> bool {
        self.active_op.is_none()
            && self.pending_conflict.is_none()
            && self.rename.is_none()
            && self.new_folder.is_none()
            && self.path_jump.is_none()
            && self.bookmarks_popover.is_none()
    }

    /// Builds an in-app [`FileDragPayload`] for row `index` in `side` following macOS Finder rules.
    ///
    /// Returns `None` for the synthetic `..` parent row, unready panes, or while another mutating
    /// workflow/editor/popover is active.
    #[must_use]
    pub fn build_row_drag_payload(&self, side: PaneSide, index: usize) -> Option<FileDragPayload> {
        if !self.can_start_file_drag() {
            return None;
        }
        let pane = self.pane(side);
        if pane.load_state != PaneLoadState::Ready {
            return None;
        }
        let entry = pane.entries.get(index)?;
        if entry.kind == EntryKind::Parent {
            return None;
        }

        let multi_targets = pane
            .is_multi_selected(index)
            .then(|| pane.action_targets())
            .filter(|targets| targets.len() >= 2);

        let (items, source_dev_id) = match multi_targets {
            Some(targets) => {
                let dev_id = targets.first().and_then(|e| e.dev_id).or(pane.dev_id);
                let items = targets
                    .into_iter()
                    .map(|e| DragSourceItem {
                        path: e.path,
                        name: e.name,
                        kind: e.kind,
                    })
                    .collect();
                (items, dev_id)
            }
            None => (
                vec![DragSourceItem {
                    path: entry.path.clone(),
                    name: entry.name.clone(),
                    kind: entry.kind,
                }],
                entry.dev_id.or(pane.dev_id),
            ),
        };

        Some(FileDragPayload {
            source_side: side,
            source_dev_id,
            items,
        })
    }

    /// Starts an active in-app file drag, applying Finder selection semantics and dimming source rows.
    pub fn begin_file_drag(
        &mut self,
        side: PaneSide,
        index: usize,
        payload: &FileDragPayload,
        tx: &mut Tx,
    ) {
        self.clear_type_ahead();
        self.last_click = None;
        self.status_notice = None;
        tx.blur();
        self.set_active_pane(side);

        let keep_multi =
            self.pane(side).is_multi_selected(index) && self.pane(side).action_target_count() >= 2;
        if !keep_multi {
            let changed = self.pane_mut(side).select_index(index);
            if changed && self.preview.is_some() {
                self.refresh_preview_for_active(tx);
            }
        }

        let source_paths = payload.items.iter().map(|i| i.path.clone()).collect();
        self.active_mods = tx.mods();
        self.active_drag = Some(ActiveDragState {
            payload: payload.clone(),
            source_paths,
            hovered_target: None,
        });
        self.pane_mut(side).bump_revision();
    }

    /// Returns `true` if `target` can accept `payload` without self/descendant/same-dir violations.
    #[must_use]
    pub fn accepts_file_drop_target(&self, payload: &FileDragPayload, target: &DropTarget) -> bool {
        if self.active_op.is_some() || self.pending_conflict.is_some() {
            return false;
        }
        let target_side = target.side();
        if self.preview_for(target_side).is_some() {
            return false;
        }
        let pane = self.pane(target_side);
        if pane.load_state != PaneLoadState::Ready {
            return false;
        }
        match target {
            DropTarget::Pane(side) => {
                *side != payload.source_side && is_valid_drop_items(&payload.items, &pane.cwd)
            }
            DropTarget::DirectoryRow { path, .. } | DropTarget::ParentRow { path, .. } => {
                is_valid_drop_items(&payload.items, path)
            }
        }
    }

    /// Updates hovered drop target state and bumps virtual row revisions only on target changes.
    pub fn update_drag_hover(
        &mut self,
        target: DropTarget,
        dst_dir: PathBuf,
        dst_dev_id: Option<u64>,
        phase: PayloadHoverPhase,
        tx: &mut Tx,
    ) {
        self.active_mods = tx.mods();
        match phase {
            PayloadHoverPhase::Leave => {
                let clear_side = self.active_drag.as_mut().and_then(|drag| {
                    let matches = drag
                        .hovered_target
                        .as_ref()
                        .is_some_and(|hovered| hovered.target == target);
                    if matches {
                        drag.hovered_target = None;
                        Some(target.side())
                    } else {
                        None
                    }
                });
                if let Some(side) = clear_side {
                    self.pane_mut(side).bump_revision();
                }
            }
            PayloadHoverPhase::Enter | PayloadHoverPhase::Over => {
                let new_side = target.side();
                let next_hover = HoveredDropTarget {
                    target,
                    dst_dir,
                    dst_dev_id,
                };
                let changed_sides = self.active_drag.as_mut().and_then(|drag| {
                    if drag.hovered_target.as_ref() == Some(&next_hover) {
                        return None;
                    }
                    let prev_side = drag.hovered_target.as_ref().map(|h| h.target.side());
                    drag.hovered_target = Some(next_hover);
                    Some((prev_side, new_side))
                });
                if let Some((prev_side, new_side)) = changed_sides {
                    self.pane_mut(new_side).bump_revision();
                    if let Some(prev) = prev_side
                        && prev != new_side
                    {
                        self.pane_mut(prev).bump_revision();
                    }
                }
            }
        }
    }

    /// Builds a native macOS [`DragItem`] for row `index` in `side` when handing off to an OS
    /// drag-out session (`El::drag_out`).
    ///
    /// Prefers the already-captured items from `active_drag` so a scrolled or virtualized row
    /// hands off the exact single or multi-selected set, advertises Copy, Move, and Link so
    /// Finder applies standard macOS volume and modifier semantics, and keeps `within_app`
    /// disabled so a handed-off drag cannot re-drop back into zeropane.
    #[must_use]
    pub fn build_row_drag_out_item(&self, side: PaneSide, index: usize) -> Option<DragItem> {
        let mut item = DragItem::new();
        let mut count = 0usize;
        if let Some(drag) = &self.active_drag {
            for entry in &drag.payload.items {
                item = item.file(entry.path.clone());
                count += 1;
            }
        } else if let Some(payload) = self.build_row_drag_payload(side, index) {
            for entry in payload.items {
                item = item.file(entry.path);
                count += 1;
            }
        }
        if count == 0 {
            return None;
        }
        Some(item.allow_move().allow(DragOperation::Link))
    }

    /// Clears active in-app drag dimming and hover highlights cleanly on drop, Escape, or cancel,
    /// or promotes source dimming into `external_drag_out` on window-exit handoff.
    pub fn end_file_drag(&mut self, outcome: PayloadDragOutcome) {
        let Some(drag) = self.active_drag.take() else {
            return;
        };
        let source_side = drag.payload.source_side;
        if outcome == PayloadDragOutcome::HandedOff {
            let item_names = drag.payload.items.into_iter().map(|i| i.name).collect();
            self.external_drag_out = Some(ExternalDragOutState {
                source_side,
                source_paths: drag.source_paths,
                item_names,
            });
            if let Some(hovered) = drag.hovered_target {
                self.pane_mut(hovered.target.side()).bump_revision();
            }
            return;
        }
        self.pane_mut(source_side).bump_revision();
        if let Some(hovered) = drag.hovered_target {
            let hover_side = hovered.target.side();
            if hover_side != source_side {
                self.pane_mut(hover_side).bump_revision();
            }
        }
    }

    /// Marks source rows dimmed when a native OS drag-out session starts (`El::on_drag_start`).
    ///
    /// When the session started via `PayloadDragOutcome::HandedOff`, `external_drag_out` is
    /// already populated and preserved without resetting.
    pub fn begin_external_drag_out(&mut self, side: PaneSide, index: usize, _tx: &mut Tx) {
        if self.external_drag_out.is_some() {
            return;
        }
        let Some(payload) = self.build_row_drag_payload(side, index) else {
            return;
        };
        let source_paths = payload.items.iter().map(|i| i.path.clone()).collect();
        let item_names = payload.items.into_iter().map(|i| i.name).collect();
        self.external_drag_out = Some(ExternalDragOutState {
            source_side: side,
            source_paths,
            item_names,
        });
        self.pane_mut(side).bump_revision();
    }

    /// Finalizes a native macOS drag-out session (`El::on_drag_end`), clearing dimming and
    /// synchronizing panes/Quick Look without deleting source files from zeropane.
    pub fn end_external_drag_out(&mut self, outcome: DragOutcome, tx: &mut Tx) {
        let Some(drag_out) = self.external_drag_out.take() else {
            return;
        };
        let source_side = drag_out.source_side;
        self.pane_mut(source_side).bump_revision();

        let format_item_desc = |names: &[String]| {
            if let [single] = names {
                format!("\"{single}\"")
            } else {
                format!("{} items", names.len())
            }
        };

        match outcome {
            DragOutcome::Moved => {
                let source_paths: Vec<PathBuf> = drag_out.source_paths.into_iter().collect();
                let item_desc = format_item_desc(&drag_out.item_names);
                self.pane_mut(source_side).clear_selection();
                if self.preview.as_ref().is_some_and(|preview| {
                    source_paths
                        .iter()
                        .any(|moved| path_is_same_or_descendant(&preview.source_path, moved))
                }) {
                    self.close_preview(tx);
                }
                self.refresh_panes_after_batch_removal(&source_paths, tx);
                self.status_notice = Some(format!("Moved {item_desc}"));
            }
            DragOutcome::Copied => {
                let item_desc = format_item_desc(&drag_out.item_names);
                self.pane_mut(source_side).clear_selection();
                self.status_notice = Some(format!("Copied {item_desc}"));
            }
            DragOutcome::Linked => {
                let item_desc = format_item_desc(&drag_out.item_names);
                self.pane_mut(source_side).clear_selection();
                self.status_notice = Some(format!("Linked {item_desc}"));
            }
            DragOutcome::Cancelled | DragOutcome::NotAccepted | DragOutcome::Escaped | _ => {}
        }
    }

    /// Records live modifier key changes from `App::on_modifiers` for mid-drag Copy/Move switching.
    pub fn update_modifiers(&mut self, mods: Mods, _tx: &mut Tx) {
        if self.active_mods != mods {
            self.active_mods = mods;
        }
    }

    /// Returns the currently resolved Move/Copy operation for an active in-app drag (if any).
    #[must_use]
    pub fn resolved_active_drag_kind(&self) -> Option<TransferKind> {
        let drag = self.active_drag.as_ref()?;
        let dst_dev_id = drag.hovered_target.as_ref().and_then(|h| h.dst_dev_id);
        Some(resolve_drag_transfer_kind(
            drag.payload.source_dev_id,
            dst_dev_id,
            self.active_mods,
        ))
    }

    /// Returns `true` if `path` in `side` is currently dimmed as part of an active in-app drag
    /// or handed-off native macOS drag-out session.
    #[must_use]
    pub fn is_path_dragged(&self, side: PaneSide, path: &Path) -> bool {
        let in_app = self.active_drag.as_ref().is_some_and(|drag| {
            drag.payload.source_side == side && drag.source_paths.contains(path)
        });
        let external_out = self
            .external_drag_out
            .as_ref()
            .is_some_and(|drag| drag.source_side == side && drag.source_paths.contains(path));
        in_app || external_out
    }

    /// Handles an accepted in-app file drop, resolving Finder Move/Copy semantics and enqueuing
    /// the transfer onto the off-thread queue.
    pub fn handle_file_drop(
        &mut self,
        payload: &FileDragPayload,
        target: &DropTarget,
        dst_dir: &Path,
        dst_dev_id: Option<u64>,
        tx: &mut Tx,
    ) {
        let mods = tx.mods();
        self.active_mods = mods;
        if !self.accepts_file_drop_target(payload, target) {
            self.end_file_drag(PayloadDragOutcome::Cancelled);
            return;
        }
        let kind = resolve_drag_transfer_kind(payload.source_dev_id, dst_dev_id, mods);
        let sources: Vec<PathBuf> = payload.items.iter().map(|i| i.path.clone()).collect();
        let source_side = payload.source_side;
        self.end_file_drag(PayloadDragOutcome::Dropped);
        self.enqueue_dropped_transfer(sources, dst_dir, kind, Some(source_side), tx);
    }

    /// Returns the currently hovered drop target for either an active in-app drag or an active
    /// external macOS file drag-in.
    #[must_use]
    pub fn hovered_drop_target(&self) -> Option<&HoveredDropTarget> {
        self.active_drag
            .as_ref()
            .and_then(|drag| drag.hovered_target.as_ref())
            .or_else(|| {
                self.external_drop
                    .as_ref()
                    .and_then(|drag| drag.hovered_target.as_ref())
            })
    }

    /// Returns `true` when no transfer, conflict banner, popover, or inline editor blocks
    /// accepting an external macOS file drop.
    #[must_use]
    pub fn can_accept_external_drop(&self) -> bool {
        self.can_start_file_drag()
    }

    /// Returns `true` if `target` can accept an external macOS file drop carrying `paths`
    /// (operation-independent guards: pane readiness, no Quick Look/modal blocker, non-empty,
    /// and no self or descendant drop). Operation-dependent checks such as same-parent Move
    /// refusal are evaluated in [`Self::evaluate_external_drop_feedback`] so holding `⌥ Option`
    /// mid-hover can enable same-folder Copy cleanly.
    #[must_use]
    pub fn accepts_external_drop_target(&self, paths: &[PathBuf], target: &DropTarget) -> bool {
        if !self.can_accept_external_drop() {
            return false;
        }
        let target_side = target.side();
        if self.preview_for(target_side).is_some() {
            return false;
        }
        let pane = self.pane(target_side);
        if pane.load_state != PaneLoadState::Ready {
            return false;
        }
        let dst_dir = match target {
            DropTarget::Pane(_) => pane.cwd.as_path(),
            DropTarget::DirectoryRow { path, .. } | DropTarget::ParentRow { path, .. } => {
                path.as_path()
            }
        };
        is_valid_external_drop_destination(paths, dst_dir, TransferKind::Copy)
    }

    /// Evaluates native [`DropFeedback`] (`Move`, `Copy`, or refused `None`) for an external
    /// macOS file drag hovering `target` without performing UI-thread disk I/O.
    #[must_use]
    pub fn evaluate_external_drop_feedback(
        &self,
        target: &DropTarget,
        dst_dir: &Path,
        dst_dev_id: Option<u64>,
        info: &DropInfo<'_>,
    ) -> DropFeedback {
        let paths = info.paths();
        if !self.accepts_external_drop_target(paths, target) {
            return DropFeedback::none();
        }
        let ephemeral = is_ephemeral_external_drop(paths);
        let source_dev_id = self
            .external_drop
            .as_ref()
            .filter(|drag| drag.drag_id == Some(info.drag_id()))
            .and_then(|drag| drag.source_dev_id);
        let Some(kind) = resolve_external_drag_transfer_kind(
            source_dev_id,
            dst_dev_id,
            info.mods(),
            info.allowed(),
            ephemeral,
        ) else {
            return DropFeedback::none();
        };
        if !is_valid_external_drop_destination(paths, dst_dir, kind) {
            return DropFeedback::none();
        }
        match kind {
            TransferKind::Move => DropFeedback::move_files(),
            TransferKind::Copy => DropFeedback::copy(),
        }
    }

    /// Applies the off-thread `source_dev_id` probe result if the probed `drag_id` is still active.
    ///
    /// Returns `true` if `external_drop` state changed (promoting Copy → Move or clearing an
    /// invalid same-parent Move highlight so the UI redraws and native feedback refreshes).
    pub fn apply_external_source_dev_id(
        &mut self,
        drag_id: Option<FileDragId>,
        dev_id: Option<u64>,
    ) -> bool {
        let Some(drag) = self.external_drop.as_mut() else {
            return false;
        };
        if drag.drag_id != drag_id {
            return false;
        }
        let prev_dev_id = drag.source_dev_id;
        let prev_kind = drag.resolved_kind;
        let prev_hover_side = drag.hovered_target.as_ref().map(|h| h.target.side());
        drag.source_dev_id = dev_id;

        let dst_dev_id = drag.hovered_target.as_ref().and_then(|h| h.dst_dev_id);
        let next_kind = resolve_external_drag_transfer_kind(
            drag.source_dev_id,
            dst_dev_id,
            drag.mods,
            drag.allowed,
            drag.source_ephemeral,
        );
        let mut cleared_side = None;
        match next_kind {
            Some(kind) => {
                drag.resolved_kind = kind;
                let invalid_now = drag.hovered_target.as_ref().is_some_and(|hovered| {
                    !drag.source_paths.is_empty()
                        && !is_valid_external_drop_destination(
                            &drag.source_paths,
                            &hovered.dst_dir,
                            kind,
                        )
                });
                if invalid_now {
                    drag.hovered_target = None;
                    cleared_side = prev_hover_side;
                }
            }
            None => {
                if drag.hovered_target.take().is_some() {
                    cleared_side = prev_hover_side;
                }
            }
        }
        let changed = prev_dev_id != drag.source_dev_id
            || prev_kind != drag.resolved_kind
            || cleared_side.is_some();
        if let Some(side) = cleared_side {
            self.pane_mut(side).bump_revision();
        }
        changed
    }

    fn spawn_external_source_dev_probe(&self, drag_id: Option<FileDragId>, probe_path: PathBuf) {
        let Some(handle) = self.app_handle.clone() else {
            return;
        };
        let _ = rune::task::spawn("zeropane-ext-drag-dev-probe", move || {
            let dev_id = fs::device_id(&probe_path);
            handle.update_if(move |state, _tx| state.apply_external_source_dev_id(drag_id, dev_id));
        });
    }

    fn ensure_external_drop_session(&mut self, tx: &Tx) {
        let drag_id = tx.drag_id();
        let tx_paths = tx.drag_paths();
        let raw_allowed = tx.drag_operations();
        let mods = if raw_allowed.is_empty() && tx.drop_operation().is_none() {
            self.active_mods
        } else {
            tx.drag_mods()
        };
        let allowed = if raw_allowed.is_empty() {
            DragOperations::COPY | DragOperations::MOVE
        } else {
            raw_allowed
        };
        let ephemeral = tx_paths.is_some_and(is_ephemeral_external_drop);
        let item_count = tx_paths.map_or(1, |paths| paths.len().max(1));

        let same_session = self.external_drop.as_ref().is_some_and(|drag| {
            drag_id.is_none() || drag.drag_id.is_none() || drag.drag_id == drag_id
        });
        if !same_session {
            self.clear_external_drop();
        }

        let probe_to_spawn = if let Some(drag) = self.external_drop.as_mut() {
            if drag.drag_id.is_none() {
                drag.drag_id = drag_id;
            }
            drag.mods = mods;
            if !raw_allowed.is_empty() {
                drag.allowed = raw_allowed;
            }
            if let Some(paths) = tx_paths {
                drag.item_count = item_count;
                drag.source_ephemeral = ephemeral;
                if drag.source_paths != paths {
                    drag.source_paths = paths.to_vec();
                }
                if !ephemeral && drag.source_probe_path.is_none() {
                    if let Some(probe) = paths.iter().find(|p| p.is_absolute()).cloned() {
                        drag.source_probe_path = Some(probe.clone());
                        Some((drag.drag_id, probe))
                    } else {
                        None
                    }
                } else {
                    None
                }
            } else {
                None
            }
        } else {
            let source_paths = tx_paths.map_or_else(Vec::new, <[PathBuf]>::to_vec);
            let source_probe_path = if ephemeral {
                None
            } else {
                source_paths.iter().find(|p| p.is_absolute()).cloned()
            };
            let initial_kind =
                resolve_external_drag_transfer_kind(None, None, mods, allowed, ephemeral)
                    .unwrap_or(TransferKind::Copy);
            let spawn = source_probe_path
                .as_ref()
                .map(|probe| (drag_id, probe.clone()));
            self.external_drop = Some(ExternalDropState {
                drag_id,
                source_probe_path,
                source_dev_id: None,
                source_ephemeral: ephemeral,
                mods,
                allowed,
                resolved_kind: initial_kind,
                source_paths,
                hovered_target: None,
                item_count,
            });
            spawn
        };

        if let Some((probe_drag_id, probe_path)) = probe_to_spawn {
            self.spawn_external_source_dev_probe(probe_drag_id, probe_path);
        }
    }

    fn sync_external_drop_target(
        &mut self,
        target: DropTarget,
        dst_dir: PathBuf,
        dst_dev_id: Option<u64>,
        tx: &Tx,
    ) {
        if !self.can_accept_external_drop() {
            self.clear_external_drop();
            return;
        }
        self.ensure_external_drop_session(tx);
        let Some(drag) = self.external_drop.as_mut() else {
            return;
        };
        let resolved_opt = resolve_external_drag_transfer_kind(
            drag.source_dev_id,
            dst_dev_id,
            drag.mods,
            drag.allowed,
            drag.source_ephemeral,
        );
        let valid_kind = resolved_opt.filter(|&kind| {
            drag.source_paths.is_empty()
                || is_valid_external_drop_destination(&drag.source_paths, &dst_dir, kind)
        });
        if let Some(kind) = resolved_opt {
            drag.resolved_kind = kind;
        }
        let next_hover = valid_kind.map(|_| HoveredDropTarget {
            target,
            dst_dir,
            dst_dev_id,
        });
        if drag.hovered_target == next_hover {
            return;
        }
        let prev_side = drag.hovered_target.as_ref().map(|h| h.target.side());
        let next_side = next_hover.as_ref().map(|h| h.target.side());
        drag.hovered_target = next_hover;
        if let Some(side) = next_side {
            self.pane_mut(side).bump_revision();
        }
        if let Some(prev) = prev_side
            && Some(prev) != next_side
        {
            self.pane_mut(prev).bump_revision();
        }
    }

    /// Updates hover highlight and status state for an active external macOS file drag-in,
    /// bumping virtual row revisions only when the highlighted target actually changes.
    pub fn update_external_drop_hover(
        &mut self,
        target: DropTarget,
        dst_dir: PathBuf,
        dst_dev_id: Option<u64>,
        over: bool,
        tx: &mut Tx,
    ) {
        if !over {
            let cleared_side = self.external_drop.as_mut().and_then(|drag| {
                let matches = drag
                    .hovered_target
                    .as_ref()
                    .is_some_and(|hovered| hovered.target == target);
                if matches {
                    let side = target.side();
                    drag.hovered_target = None;
                    Some(side)
                } else {
                    None
                }
            });
            if let Some(side) = cleared_side {
                self.pane_mut(side).bump_revision();
            }
            return;
        }
        self.sync_external_drop_target(target, dst_dir, dst_dev_id, tx);
    }

    /// Refreshes external drag state as the pointer moves or modifier keys (`⌥` / `⌘`) toggle
    /// over `target`, keeping target highlight and status bar feedback synchronized live.
    pub fn update_external_drop_move(
        &mut self,
        target: DropTarget,
        dst_dir: PathBuf,
        dst_dev_id: Option<u64>,
        tx: &mut Tx,
    ) {
        self.sync_external_drop_target(target, dst_dir, dst_dev_id, tx);
    }

    /// Initializes or clears external drop-in session state when a window-level OS file drag
    /// enters or exits (`App::on_file_drag`).
    pub fn handle_window_file_drag(&mut self, active: bool, tx: &mut Tx) {
        if active {
            if self.can_accept_external_drop() {
                self.ensure_external_drop_session(tx);
            }
        } else {
            self.clear_external_drop();
        }
    }

    fn take_external_drop(&mut self) -> Option<ExternalDropState> {
        let drag = self.external_drop.take()?;
        if let Some(hovered) = &drag.hovered_target {
            self.pane_mut(hovered.target.side()).bump_revision();
        }
        Some(drag)
    }

    fn clear_external_drop(&mut self) {
        let _ = self.take_external_drop();
    }

    /// Handles an accepted external macOS file drop: resolves Finder Move/Copy semantics
    /// (honoring `tx.drop_operation()` for WYSIWYG consistency while enforcing ephemeral Copy-only
    /// safety), activates the destination pane, and enqueues the off-thread transfer.
    pub fn handle_external_file_drop(
        &mut self,
        paths: &[PathBuf],
        target: &DropTarget,
        dst_dir: &Path,
        dst_dev_id: Option<u64>,
        tx: &mut Tx,
    ) -> bool {
        let prev_drag = self.take_external_drop();
        if !self.accepts_external_drop_target(paths, target) {
            return false;
        }
        let source_dev_id = prev_drag
            .as_ref()
            .filter(|drag| {
                tx.drag_id().is_none() || drag.drag_id.is_none() || drag.drag_id == tx.drag_id()
            })
            .and_then(|drag| drag.source_dev_id);
        let raw_allowed = tx.drag_operations();
        let allowed = if raw_allowed.is_empty() {
            prev_drag
                .as_ref()
                .map_or(DragOperations::COPY | DragOperations::MOVE, |d| d.allowed)
        } else {
            raw_allowed
        };
        let mods = if raw_allowed.is_empty() && tx.drop_operation().is_none() {
            prev_drag.as_ref().map_or(self.active_mods, |d| d.mods)
        } else {
            tx.drag_mods()
        };
        let Some(kind) = resolve_external_drop_execution_kind(
            paths,
            source_dev_id,
            dst_dev_id,
            mods,
            allowed,
            tx.drop_operation(),
        ) else {
            return false;
        };
        if !is_valid_external_drop_destination(paths, dst_dir, kind) {
            return false;
        }
        self.clear_type_ahead();
        self.last_click = None;
        self.status_notice = None;
        tx.blur();
        self.set_active_pane(target.side());
        self.enqueue_external_dropped_transfer(paths.to_vec(), dst_dir, kind, tx)
    }

    fn enqueue_validated_transfers(
        &mut self,
        sources: Vec<PathBuf>,
        dst_dir: &Path,
        kind: TransferKind,
        source_pane: Option<PaneSide>,
        tx: &mut Tx,
    ) {
        let queue = sources
            .into_iter()
            .map(|src| QueuedTransfer {
                kind,
                item: TransferItem {
                    src,
                    dst_dir: dst_dir.to_path_buf(),
                },
            })
            .collect();
        self.start_transfer_queue(queue, source_pane, tx);
    }

    /// Enqueues an external OS file drop onto the off-thread transfer queue as `kind` (`Move` or
    /// `Copy`), validating operation-aware lexical destination guards first.
    pub fn enqueue_external_dropped_transfer(
        &mut self,
        sources: Vec<PathBuf>,
        dst_dir: &Path,
        kind: TransferKind,
        tx: &mut Tx,
    ) -> bool {
        if !self.ensure_not_busy() || !is_valid_external_drop_destination(&sources, dst_dir, kind) {
            return false;
        }
        self.enqueue_validated_transfers(sources, dst_dir, kind, None, tx);
        true
    }

    /// Shared drop-transfer entrypoint reusable by both in-app drops and future external OS drops.
    pub fn enqueue_dropped_transfer(
        &mut self,
        sources: Vec<PathBuf>,
        dst_dir: &Path,
        kind: TransferKind,
        source_pane: Option<PaneSide>,
        tx: &mut Tx,
    ) -> bool {
        if !self.ensure_not_busy() || !is_valid_drop_destination(&sources, dst_dir) {
            return false;
        }
        self.enqueue_validated_transfers(sources, dst_dir, kind, source_pane, tx);
        true
    }

    fn refresh_panes_after_removal(&mut self, removed_path: &Path, tx: &mut Tx) {
        self.refresh_panes_after_batch_removal(&[removed_path.to_path_buf()], tx);
    }

    fn refresh_panes_after_batch_removal(&mut self, removed_paths: &[PathBuf], tx: &mut Tx) {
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
                match tx.open_path(&entry.path) {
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

    /// Returns `true` when file-mutating actions are allowed (no busy operation or conflict banner).
    #[must_use]
    pub const fn can_mutate(&self) -> bool {
        self.active_op.is_none() && self.pending_conflict.is_none()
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

        let mut menu = PopupMenu::new()
            .item(popup_item(CTX_OPEN, "Open", Some("enter")))
            .item(popup_item(CTX_QUICK_LOOK, quick_look_title, Some("space")));
        if entry.kind == EntryKind::Directory {
            menu = menu.item(popup_item(
                CTX_OPEN_TERMINAL_ENTRY,
                self.terminal_app.open_menu_title(),
                None,
            ));
        }
        menu.item(popup_item(
            CTX_REVEAL_IN_FINDER,
            "Reveal in Finder",
            Some("alt+cmd+r"),
        ))
        .separator()
        .item(popup_item(CTX_RENAME, "Rename", Some("f2")).enabled(can_mutate))
        .item(
            popup_item(CTX_COPY_OPPOSITE, "Copy to Opposite Pane", Some("f5")).enabled(can_mutate),
        )
        .item(
            popup_item(CTX_MOVE_OPPOSITE, "Move to Opposite Pane", Some("f6")).enabled(can_mutate),
        )
        .item(popup_item(CTX_COPY_CLIPBOARD, "Copy", Some("cmd+c")))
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
        PopupMenu::new()
            .item(popup_item(
                CTX_REVEAL_IN_FINDER,
                "Reveal in Finder",
                Some("alt+cmd+r"),
            ))
            .separator()
            .item(
                popup_item(
                    CTX_COPY_OPPOSITE,
                    format!("Copy {count} Items to Opposite Pane"),
                    Some("f5"),
                )
                .enabled(can_mutate),
            )
            .item(
                popup_item(
                    CTX_MOVE_OPPOSITE,
                    format!("Move {count} Items to Opposite Pane"),
                    Some("f6"),
                )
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
            .item(popup_item(CTX_REFRESH, "Refresh", Some("cmd+r")))
    }

    /// Builds a native macOS context menu for empty pane background space.
    #[must_use]
    pub fn build_pane_context_menu(
        &self,
        side: PaneSide,
        clipboard_file_count: usize,
    ) -> PopupMenu {
        let readable = !matches!(self.pane(side).load_state, PaneLoadState::Error(_));
        let can_mutate = self.can_mutate();
        let can_create = can_mutate && readable;
        let can_paste = can_create && clipboard_file_count > 0;
        let (paste_title, move_here_title) = match clipboard_file_count {
            0 => ("Paste".to_owned(), "Move Items Here".to_owned()),
            1 => ("Paste Item".to_owned(), "Move Item Here".to_owned()),
            n => (format!("Paste {n} Items"), format!("Move {n} Items Here")),
        };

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

        PopupMenu::new()
            .item(
                popup_item(CTX_NEW_FOLDER, "New Folder…", Some("cmd+shift+n")).enabled(can_create),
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
            .separator()
            .item(popup_item(CTX_PASTE_COPY, paste_title, Some("cmd+v")).enabled(can_paste))
            .item(popup_item(CTX_PASTE_MOVE, move_here_title, Some("alt+cmd+v")).enabled(can_paste))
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
                let clipboard_file_count = content.files().len();
                let menu = state.build_pane_context_menu(side, clipboard_file_count);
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
            CTX_OPEN_PARENT => {
                let _ = self.navigate_parent(side);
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
                self.trigger_trash_selected();
            }
            CTX_CLEAR_SELECTION => {
                if self.pane_mut(side).clear_selection() {
                    self.status_notice = None;
                }
            }
            CTX_NEW_FOLDER => {
                let _ = self.start_new_folder(tx);
            }
            CTX_OPEN_TERMINAL_PANE => {
                let _ = self.open_pane_in_terminal(side, tx);
            }
            CTX_OPEN_TERMINAL_ENTRY => {
                if let Some(entry) = self.pane(side).selected_entry().cloned()
                    && entry.kind == EntryKind::Directory
                {
                    let _ = self.open_directory_in_terminal(entry.path, tx);
                }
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

    fn handle_conflict_key(&mut self, ev: &KeyEvent, no_mods: bool, tx: &mut Tx) -> bool {
        let Some(conflict) = self.pending_conflict.as_ref() else {
            return false;
        };
        let allow_overwrite = conflict.info.allow_overwrite;
        let is_batch = conflict.is_batch();
        let has_remaining = !conflict.remaining.is_empty();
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

    fn handle_terminal_picker_key(
        &mut self,
        ev: &KeyEvent,
        no_mods: bool,
        cmd_ctrl_only: bool,
        tx: &mut Tx,
    ) -> bool {
        if cmd_ctrl_only && is_letter_key(&ev.key, tx.key_base(), 't') {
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

        if cmd_ctrl_only && is_letter_key(&ev.key, tx.key_base(), 't') {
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

        if self.pending_conflict.is_some() {
            return self.handle_conflict_key(ev, no_mods, tx);
        }
        if self.terminal_picker.is_some() {
            return self.handle_terminal_picker_key(ev, no_mods, cmd_ctrl_only, tx);
        }
        if self.bookmarks_popover.is_some() {
            return self.handle_bookmarks_popover_key(ev, tx);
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
                self.trigger_trash_selected();
                true
            }
            Key::Backspace if cmd_only => {
                self.trigger_trash_selected();
                true
            }
            Key::Command(c) if cmd_only && c.eq_ignore_ascii_case(&'c') => {
                self.copy_selected_to_clipboard(tx);
                true
            }
            Key::Command(c) if cmd_only && c.eq_ignore_ascii_case(&'v') => {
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
                let had_type_ahead = self.type_ahead.take().is_some();
                if self.preview.is_some() {
                    self.close_preview(tx);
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

    /// Formats the active pane's directory path with `~` home abbreviation.
    #[must_use]
    pub fn display_path(&self, side: PaneSide) -> String {
        fs::abbreviate_home(&self.pane(side).cwd, self.home_dir.as_deref())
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

fn popup_item(id: &str, title: impl Into<String>, shortcut: Option<&str>) -> PopupItem {
    let mut item = PopupItem::new(id, title);
    if let Some(accel) = shortcut
        && let Ok(parsed) = accel.parse::<Shortcut>()
    {
        item = item.key_equivalent(parsed);
    }
    item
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

fn is_letter_key(key: &Key, key_base: Option<char>, target: char) -> bool {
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

fn is_char_key(key: &Key, key_base: Option<char>, target: char) -> bool {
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
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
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

/// Returns `true` only for safe external link schemes (`http://`, `https://`, `mailto:`).
fn is_allowed_external_url(url: &str) -> bool {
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pane::PaneLoadState;
    use crate::test_support::{TestDir, build_test_pdf};
    use rune::{App, AppSpec, Env, Mods, Runtime, el};
    use rune_highlights::Lang;

    fn wait_for_image_ready(image: &rune::Image) {
        let _ = image.wait();
        let deadline = Instant::now() + Duration::from_secs(2);
        while !image.is_ready() && image.error().is_none() && Instant::now() < deadline {
            std::thread::yield_now();
        }
    }

    fn temp_workspace(tag: &str) -> (TestDir, PathBuf, PathBuf) {
        let root = TestDir::new(&format!("app-{tag}"));
        let left = root.join("left");
        let right = root.join("right");
        std::fs::create_dir_all(&left).expect("create left dir");
        std::fs::create_dir_all(&right).expect("create right dir");
        (root, left, right)
    }

    fn real_dir_state(left_dir: &Path, right_dir: &Path) -> AppState {
        let left_listing =
            fs::read_directory_listing(left_dir, SystemTime::now()).expect("read left");
        let right_listing =
            fs::read_directory_listing(right_dir, SystemTime::now()).expect("read right");
        let left_sel = usize::from(left_listing.entries.len() > 1);
        let right_sel = usize::from(right_listing.entries.len() > 1);
        let mut left_pane =
            PaneState::with_entries(left_dir.to_path_buf(), left_listing.entries, left_sel);
        left_pane.dev_id = left_listing.dev_id;
        left_pane.parent_dev_id = left_listing.parent_dev_id;
        let mut right_pane =
            PaneState::with_entries(right_dir.to_path_buf(), right_listing.entries, right_sel);
        right_pane.dev_id = right_listing.dev_id;
        right_pane.parent_dev_id = right_listing.parent_dev_id;
        AppState::with_panes(left_pane, right_pane, PaneSide::Left, None)
    }

    fn entry_index(pane: &PaneState, name: &str) -> usize {
        pane.entries
            .iter()
            .position(|e| e.name == name)
            .unwrap_or_else(|| panic!("missing entry {name}"))
    }

    fn fixture_entries(base: &str) -> Vec<DirEntry> {
        vec![
            DirEntry::parent_row(PathBuf::from("/Users/demo")),
            DirEntry::from_parts(
                "src".to_owned(),
                PathBuf::from(base).join("src"),
                EntryKind::Directory,
                None,
                "2m ago".to_owned(),
            ),
            DirEntry::from_parts(
                "Cargo.toml".to_owned(),
                PathBuf::from(base).join("Cargo.toml"),
                EntryKind::File,
                Some(342),
                "2m ago".to_owned(),
            ),
            DirEntry::from_parts(
                "Safari.app".to_owned(),
                PathBuf::from(base).join("Safari.app"),
                EntryKind::AppBundle,
                None,
                "1d ago".to_owned(),
            ),
        ]
    }

    fn fixture_state() -> AppState {
        let left = PaneState::with_entries(
            PathBuf::from("/Users/demo/Projects/zeropane"),
            fixture_entries("/Users/demo/Projects/zeropane"),
            1,
        );
        let right = PaneState::with_entries(
            PathBuf::from("/Users/demo/Documents"),
            fixture_entries("/Users/demo/Documents"),
            0,
        );
        AppState::with_panes(
            left,
            right,
            PaneSide::Left,
            Some(PathBuf::from("/Users/demo")),
        )
    }

    fn runtime_with_keys(state: AppState) -> Runtime<AppState> {
        let spec = AppSpec::new("test", (900.0, 600.0), fixture_state, |_, _| el());
        let mut rt = App::new(spec)
            .init(move || state)
            .on_key_capture(AppState::on_key_capture)
            .headless_runtime((900.0, 600.0), Env::new(true, 1.0));
        rt.frame(0.0);
        rt
    }

    fn runtime_with_view(state: AppState) -> Runtime<AppState> {
        let spec = AppSpec::new("test", (1200.0, 760.0), fixture_state, crate::ui::view);
        let mut rt = App::new(spec)
            .init(move || state)
            .on_key_capture(AppState::on_key_capture)
            .headless_runtime((1200.0, 760.0), Env::new(true, 1.0));
        rt.frame(0.0);
        rt
    }

    fn send_key(rt: &mut Runtime<AppState>, key: Key, mods: Mods) {
        rt.key(KeyEvent { key, mods });
        rt.frame(0.0);
    }

    fn assert_key_captured(rt: &mut Runtime<AppState>, key: Key, mods: Mods) {
        rt.update(|s, tx| {
            assert!(
                s.on_key_capture(&KeyEvent { key, mods }, tx),
                "expected key capture"
            );
        });
    }

    #[test]
    fn tab_switches_active_pane_and_preserves_independent_selection() {
        let mut rt = runtime_with_keys(fixture_state());
        assert_eq!(rt.state.active, PaneSide::Left);
        assert_eq!(rt.state.left.selected, 1);
        assert_eq!(rt.state.right.selected, 0);

        send_key(&mut rt, Key::Tab, Mods::default());
        assert_eq!(rt.state.active, PaneSide::Right);

        send_key(&mut rt, Key::Down, Mods::default());
        assert_eq!(rt.state.right.selected, 1);
        assert_eq!(rt.state.left.selected, 1);

        send_key(&mut rt, Key::Tab, Mods::default());
        assert_eq!(rt.state.active, PaneSide::Left);
    }

    #[test]
    fn enter_on_directory_navigates_active_pane_only() {
        let mut rt = runtime_with_keys(fixture_state());
        let right_before = rt.state.right.cwd.clone();

        // Selected index 1 in left pane is "src" directory.
        send_key(&mut rt, Key::Enter, Mods::default());
        assert_eq!(
            rt.state.left.cwd,
            PathBuf::from("/Users/demo/Projects/zeropane/src")
        );
        assert_eq!(rt.state.left.load_state, PaneLoadState::Loading);
        assert_eq!(rt.state.right.cwd, right_before);
        assert_eq!(rt.state.right.load_state, PaneLoadState::Ready);
    }

    #[test]
    fn backspace_and_cmd_up_navigate_to_parent_and_schedule_reselect() {
        let mut rt = runtime_with_keys(fixture_state());

        send_key(&mut rt, Key::Backspace, Mods::default());
        assert_eq!(rt.state.left.cwd, PathBuf::from("/Users/demo/Projects"));
        assert_eq!(
            rt.state.left.pending_select_name.as_deref(),
            Some("zeropane")
        );

        let cmd_mods = Mods {
            cmd: true,
            ..Mods::default()
        };
        send_key(&mut rt, Key::Up, cmd_mods);
        assert_eq!(rt.state.left.cwd, PathBuf::from("/Users/demo"));
        assert_eq!(
            rt.state.left.pending_select_name.as_deref(),
            Some("Projects")
        );
    }

    #[test]
    fn single_and_double_click_select_and_open_directory() {
        let mut rt = runtime_with_keys(fixture_state());
        let t0 = Instant::now();

        rt.update(|state, tx| state.click_row(PaneSide::Right, 1, t0, tx));
        rt.frame(0.0);
        assert_eq!(rt.state.active, PaneSide::Right);
        assert_eq!(rt.state.right.selected, 1);
        assert_eq!(rt.state.right.cwd, PathBuf::from("/Users/demo/Documents"));

        let t1 = t0 + Duration::from_millis(120);
        rt.update(|state, tx| state.click_row(PaneSide::Right, 1, t1, tx));
        rt.frame(0.0);
        assert_eq!(
            rt.state.right.cwd,
            PathBuf::from("/Users/demo/Documents/src")
        );
    }

    #[test]
    fn standard_macos_command_shortcuts_are_not_consumed() {
        let mut rt = runtime_with_keys(fixture_state());
        // Open Quick Look first to confirm shortcuts still pass through in preview mode.
        send_key(&mut rt, Key::Text(" ".to_owned()), Mods::default());
        assert!(rt.state.preview.is_some());

        let cmd_mods = Mods {
            cmd: true,
            ..Mods::default()
        };

        for ch in ['q', 'w', 'm', 'h'] {
            let mut consumed = false;
            rt.update(|state, tx| {
                consumed = state.on_key_capture(
                    &KeyEvent {
                        key: Key::Command(ch),
                        mods: cmd_mods,
                    },
                    tx,
                );
            });
            assert!(!consumed, "expected Cmd+{ch} to pass through to macOS");
        }
    }

    #[test]
    fn stale_async_directory_load_is_ignored() {
        let mut state = fixture_state();
        let first_gen = state
            .left
            .begin_navigation(PathBuf::from("/Users/demo/A"), None);
        let second_gen = state
            .left
            .begin_navigation(PathBuf::from("/Users/demo/B"), None);

        assert!(!state.apply_load_result(PaneSide::Left, first_gen, Ok(Vec::new())));
        assert_eq!(state.left.load_state, PaneLoadState::Loading);

        assert!(state.apply_load_result(
            PaneSide::Left,
            second_gen,
            Ok(fixture_entries("/Users/demo/B"))
        ));
        assert_eq!(state.left.load_state, PaneLoadState::Ready);
    }

    #[test]
    fn space_toggles_opposite_pane_preview_and_cursor_movement_updates_target() {
        let mut rt = runtime_with_keys(fixture_state());
        let right_cwd_before = rt.state.right.cwd.clone();
        let right_entries_before = rt.state.right.entries.len();

        // Left pane active -> Space opens preview in Right pane.
        send_key(&mut rt, Key::Text(" ".to_owned()), Mods::default());
        let preview = rt.state.preview.as_ref().expect("preview open");
        assert_eq!(preview.target_pane, PaneSide::Right);
        assert_eq!(preview.entry_name, "src");

        // Moving cursor down in Left pane updates preview target to Cargo.toml.
        send_key(&mut rt, Key::Down, Mods::default());
        let preview = rt.state.preview.as_ref().expect("preview stays open");
        assert_eq!(preview.target_pane, PaneSide::Right);
        assert_eq!(preview.entry_name, "Cargo.toml");

        // Pressing Space again closes preview and leaves Right pane intact.
        send_key(&mut rt, Key::Text(" ".to_owned()), Mods::default());
        assert!(rt.state.preview.is_none());
        assert_eq!(rt.state.right.cwd, right_cwd_before);
        assert_eq!(rt.state.right.entries.len(), right_entries_before);

        // Switch to Right pane -> Space opens preview in Left pane.
        send_key(&mut rt, Key::Tab, Mods::default());
        assert_eq!(rt.state.active, PaneSide::Right);
        send_key(&mut rt, Key::Text(" ".to_owned()), Mods::default());
        assert_eq!(
            rt.state.preview.as_ref().map(|p| p.target_pane),
            Some(PaneSide::Left)
        );

        // Escape closes Quick Look.
        send_key(&mut rt, Key::Escape, Mods::default());
        assert!(rt.state.preview.is_none());
    }

    #[test]
    fn tab_closes_quick_look_and_switches_active_pane() {
        let mut rt = runtime_with_keys(fixture_state());
        send_key(&mut rt, Key::Text(" ".to_owned()), Mods::default());
        assert_eq!(
            rt.state.preview.as_ref().map(|p| p.target_pane),
            Some(PaneSide::Right)
        );

        send_key(&mut rt, Key::Tab, Mods::default());
        assert!(rt.state.preview.is_none());
        assert_eq!(rt.state.active, PaneSide::Right);
    }

    #[test]
    fn apply_preview_outcome_updates_matching_path_and_ignores_stale_outcome() {
        let mut rt = runtime_with_keys(fixture_state());
        send_key(&mut rt, Key::Down, Mods::default()); // select Cargo.toml
        send_key(&mut rt, Key::Text(" ".to_owned()), Mods::default());

        let stale = PreviewOutcome {
            path: PathBuf::from("/Users/demo/Projects/zeropane/other.rs"),
            kind_label: "Rust source file".to_owned(),
            file_size: Some(10),
            payload: PreviewPayload::Text(preview::highlight_text_source(
                "fn x() {}",
                Lang::PLAIN,
                9,
                false,
            )),
        };

        let mut applied_stale = true;
        rt.update(|state, tx| {
            applied_stale = state.apply_preview_outcome(stale, tx);
        });
        assert!(!applied_stale);

        let fresh = PreviewOutcome {
            path: PathBuf::from("/Users/demo/Projects/zeropane/Cargo.toml"),
            kind_label: "TOML configuration".to_owned(),
            file_size: Some(342),
            payload: PreviewPayload::Text(preview::highlight_text_source(
                "[package]\nname = \"zeropane\"\n",
                Lang::from_name("toml").unwrap_or(Lang::PLAIN),
                342,
                false,
            )),
        };

        let mut applied_fresh = false;
        rt.update(|state, tx| {
            applied_fresh = state.apply_preview_outcome(fresh, tx);
        });
        assert!(applied_fresh);
        assert!(matches!(
            rt.state.preview.as_ref().map(|p| &p.content),
            Some(PreviewContent::Text(_))
        ));
    }

    #[test]
    fn apply_archive_preview_outcome_updates_subtitle_and_releases_on_switch_or_close() {
        use crate::preview::{ArchiveEntry, ArchivePreview};

        let mut state = fixture_state();
        let zip_path = PathBuf::from("/Users/demo/Projects/zeropane/release.zip");
        state.left = PaneState::with_entries(
            PathBuf::from("/Users/demo/Projects/zeropane"),
            vec![
                DirEntry::from_parts(
                    "release.zip".to_owned(),
                    zip_path.clone(),
                    EntryKind::File,
                    Some(4_096),
                    "1m ago".to_owned(),
                ),
                DirEntry::from_parts(
                    "README.md".to_owned(),
                    PathBuf::from("/Users/demo/Projects/zeropane/README.md"),
                    EntryKind::File,
                    Some(512),
                    "2m ago".to_owned(),
                ),
            ],
            0,
        );
        let mut rt = runtime_with_keys(state);

        // Open Quick Look on release.zip
        send_key(&mut rt, Key::Text(" ".to_owned()), Mods::default());
        assert_eq!(
            rt.state.preview.as_ref().map(|p| p.kind_label.as_str()),
            Some("ZIP archive")
        );

        let archive = ArchivePreview {
            entries: vec![
                ArchiveEntry {
                    path: "docs/".to_owned(),
                    is_dir: true,
                    uncompressed_size: 0,
                    compressed_size: 0,
                    encrypted: false,
                },
                ArchiveEntry {
                    path: "docs/guide.md".to_owned(),
                    is_dir: false,
                    uncompressed_size: 8_192,
                    compressed_size: 2_048,
                    encrypted: false,
                },
            ],
            total_entries: 2,
            total_uncompressed: 8_192,
            total_compressed: 2_048,
            has_encrypted: false,
            truncated: false,
        };

        let outcome = PreviewOutcome {
            path: zip_path,
            kind_label: "ZIP archive".to_owned(),
            file_size: Some(4_096),
            payload: PreviewPayload::Archive(archive),
        };
        let mut applied = false;
        rt.update(|s, tx| {
            applied = s.apply_preview_outcome(outcome, tx);
        });
        assert!(applied);
        assert!(matches!(
            rt.state.preview.as_ref().map(|p| &p.content),
            Some(PreviewContent::Archive(_))
        ));
        assert_eq!(
            rt.state.preview.as_ref().map(PreviewState::subtitle),
            Some("4.1 KB • ZIP archive • 2 items".to_owned())
        );

        // Switching cursor replaces the archive payload with loading state for the new selection
        send_key(&mut rt, Key::Down, Mods::default());
        assert!(matches!(
            rt.state.preview.as_ref().map(|p| &p.content),
            Some(PreviewContent::Loading)
        ));

        // Closing Quick Look drops preview state completely
        send_key(&mut rt, Key::Escape, Mods::default());
        assert!(rt.state.preview.is_none());
    }

    #[test]
    fn is_allowed_external_url_allows_only_http_https_and_mailto() {
        assert!(is_allowed_external_url(
            "https://github.com/simosako/zeropane"
        ));
        assert!(is_allowed_external_url("HTTP://example.com/docs"));
        assert!(is_allowed_external_url("mailto:dev@example.com"));
        assert!(!is_allowed_external_url("javascript:alert(1)"));
        assert!(!is_allowed_external_url("file:///etc/passwd"));
        assert!(!is_allowed_external_url("#section"));
        assert!(!is_allowed_external_url("./local.md"));
        assert!(!is_allowed_external_url("https://"));
    }

    #[test]
    fn markdown_preview_mode_toggle_lazy_source_and_unsafe_link_blocking() {
        use crate::preview::{MarkdownImageRef, MarkdownLoaded};
        use std::sync::Arc;

        let (_root, left, right) = temp_workspace("md-preview");
        let img_path = left.join("dot.png");
        // Write embedded valid PNG icon bytes so ImageCache decodes a real local image.
        std::fs::write(&img_path, crate::branding::APP_ICON_PNG).expect("write png");
        let md_path = left.join("README.md");
        std::fs::write(&md_path, "# Hello\n\n![dot](dot.png)\n").expect("write md");

        let mut rt = runtime_with_keys(real_dir_state(&left, &right));
        let md_idx = entry_index(&rt.state.left, "README.md");
        rt.state.left.select_index(md_idx);
        send_key(&mut rt, Key::Text(" ".to_owned()), Mods::default());

        let outcome = PreviewOutcome {
            path: md_path,
            kind_label: "Markdown document".to_owned(),
            file_size: Some(26),
            payload: PreviewPayload::Markdown(MarkdownLoaded {
                source: Arc::from("# Hello\n\n![dot](dot.png)\n"),
                total_bytes: 26,
                shown_bytes: 26,
                truncated: false,
                local_images: vec![MarkdownImageRef {
                    raw_src: "dot.png".to_owned(),
                    resolved_path: img_path,
                }],
            }),
        };

        let mut applied = false;
        rt.update(|s, tx| {
            applied = s.apply_preview_outcome(outcome, tx);
        });
        assert!(applied);

        // Wait for local image decode and confirm poll_image_readiness settles pending_images to 0.
        if let Some(PreviewContent::Markdown(md)) = rt.state.preview.as_ref().map(|p| &p.content) {
            assert_eq!(md.mode, MarkdownViewMode::Rendered);
            assert!(md.source_cache.is_none());
            assert_eq!(md.images.len(), 1);
            wait_for_image_ready(&md.images[0].1);
        } else {
            panic!("expected Markdown preview content");
        }
        let _ = rt.state.poll_image_readiness();
        if let Some(PreviewContent::Markdown(md)) = rt.state.preview.as_ref().map(|p| &p.content) {
            assert_eq!(md.pending_images, 0);
        }
        assert!(!rt.state.poll_image_readiness());

        // Toggle to Source mode lazily builds syntax-highlighted cache
        let rev_before = rt.state.preview.as_ref().expect("preview").revision;
        rt.update(|s, tx| s.toggle_markdown_view_mode(tx));
        if let Some(p) = rt.state.preview.as_ref() {
            assert!(p.revision > rev_before);
            match &p.content {
                PreviewContent::Markdown(md) => {
                    assert_eq!(md.mode, MarkdownViewMode::Source);
                    assert!(md.source_cache.is_some());
                }
                other => panic!("expected Markdown content, got {other:?}"),
            }
        }

        // Toggle back to Rendered mode
        rt.update(|s, tx| s.toggle_markdown_view_mode(tx));
        if let Some(PreviewContent::Markdown(md)) = rt.state.preview.as_ref().map(|p| &p.content) {
            assert_eq!(md.mode, MarkdownViewMode::Rendered);
        }

        let mut blocked = true;
        rt.update(|s, tx| {
            s.status_notice = None;
            blocked = s.open_markdown_link("javascript:alert(1)", tx);
        });
        assert!(!blocked);
        assert!(rt.state.status_notice.is_none());

        // Close releases preview cleanly
        send_key(&mut rt, Key::Escape, Mods::default());
        assert!(rt.state.preview.is_none());
    }

    #[test]
    fn f5_copies_and_f6_moves_across_panes_and_syncs_quick_look() {
        let (_root, left, right) = temp_workspace("f5-f6");
        std::fs::write(left.join("alpha.txt"), b"alpha").expect("write alpha");
        std::fs::write(left.join("beta.txt"), b"beta").expect("write beta");

        let mut rt = runtime_with_keys(real_dir_state(&left, &right));
        assert_eq!(
            rt.state.left.selected_entry().map(|e| e.name.as_str()),
            Some("alpha.txt")
        );

        // F5 copies alpha.txt into right pane and refreshes right pane.
        send_key(&mut rt, Key::Function(5), Mods::default());
        assert!(left.join("alpha.txt").exists());
        assert_eq!(
            std::fs::read(right.join("alpha.txt")).expect("read copied alpha"),
            b"alpha"
        );
        assert_eq!(
            rt.state.right.selected_entry().map(|e| e.name.as_str()),
            Some("alpha.txt")
        );

        // Select beta.txt, open Quick Look, then F6 move beta.txt to right pane.
        send_key(&mut rt, Key::Down, Mods::default());
        assert_eq!(
            rt.state.left.selected_entry().map(|e| e.name.as_str()),
            Some("beta.txt")
        );
        send_key(&mut rt, Key::Text(" ".to_owned()), Mods::default());
        assert_eq!(
            rt.state.preview.as_ref().map(|p| p.entry_name.as_str()),
            Some("beta.txt")
        );

        send_key(&mut rt, Key::Function(6), Mods::default());
        assert!(!left.join("beta.txt").exists());
        assert_eq!(
            std::fs::read(right.join("beta.txt")).expect("read moved beta"),
            b"beta"
        );
        // Active pane refreshed and Quick Look automatically moved off removed beta.txt.
        assert_eq!(
            rt.state.left.selected_entry().map(|e| e.name.as_str()),
            Some("alpha.txt")
        );
        assert_eq!(
            rt.state.preview.as_ref().map(|p| p.entry_name.as_str()),
            Some("alpha.txt")
        );
    }

    #[test]
    fn conflict_banner_routes_cancel_keep_both_overwrite_and_preserves_cmd_shortcuts() {
        let (_root, left, right) = temp_workspace("conflict-keys");
        std::fs::write(left.join("doc.txt"), b"from-left").expect("write left doc");
        std::fs::write(right.join("doc.txt"), b"from-right").expect("write right doc");

        let mut rt = runtime_with_keys(real_dir_state(&left, &right));

        // F5 detects existing doc.txt in right pane and opens conflict banner.
        send_key(&mut rt, Key::Function(5), Mods::default());
        assert!(rt.state.pending_conflict.is_some());
        assert!(
            rt.state
                .pending_conflict
                .as_ref()
                .is_some_and(|c| c.info.allow_overwrite)
        );

        // Standard macOS Cmd+Q still passes through while conflict banner is open.
        let cmd_mods = Mods {
            cmd: true,
            ..Mods::default()
        };
        let mut consumed = true;
        rt.update(|state, tx| {
            consumed = state.on_key_capture(
                &KeyEvent {
                    key: Key::Command('q'),
                    mods: cmd_mods,
                },
                tx,
            );
        });
        assert!(!consumed);

        // Escape cancels without changing disk state.
        send_key(&mut rt, Key::Escape, Mods::default());
        assert!(rt.state.pending_conflict.is_none());
        assert_eq!(
            std::fs::read(right.join("doc.txt")).expect("read unchanged"),
            b"from-right"
        );

        // Trigger again and press Enter (Keep Both) -> creates "doc 2.txt".
        send_key(&mut rt, Key::Function(5), Mods::default());
        assert!(rt.state.pending_conflict.is_some());
        send_key(&mut rt, Key::Enter, Mods::default());
        assert!(rt.state.pending_conflict.is_none());
        assert_eq!(
            std::fs::read(right.join("doc 2.txt")).expect("read kept"),
            b"from-left"
        );
        assert_eq!(
            std::fs::read(right.join("doc.txt")).expect("read original"),
            b"from-right"
        );

        // Trigger again and press 'o' (Overwrite) -> replaces doc.txt.
        send_key(&mut rt, Key::Function(5), Mods::default());
        assert!(rt.state.pending_conflict.is_some());
        send_key(&mut rt, Key::Text("o".to_owned()), Mods::default());
        assert!(rt.state.pending_conflict.is_none());
        assert_eq!(
            std::fs::read(right.join("doc.txt")).expect("read overwritten"),
            b"from-left"
        );

        // Same-dir copy disallows overwrite ('o' stays on prompt) and allows 'k' (Keep Both).
        let mut rt_same = runtime_with_keys(real_dir_state(&left, &left));
        send_key(&mut rt_same, Key::Function(5), Mods::default());
        assert!(
            rt_same
                .state
                .pending_conflict
                .as_ref()
                .is_some_and(|c| !c.info.allow_overwrite)
        );
        send_key(&mut rt_same, Key::Text("o".to_owned()), Mods::default());
        assert!(rt_same.state.pending_conflict.is_some());
        send_key(&mut rt_same, Key::Text("k".to_owned()), Mods::default());
        assert!(rt_same.state.pending_conflict.is_none());
        assert!(left.join("doc 2.txt").exists());
    }

    #[test]
    fn clipboard_cmd_c_cmd_v_and_option_cmd_v_copy_and_move_files() {
        let (_root, left, right) = temp_workspace("clipboard");
        std::fs::write(left.join("clip.txt"), b"clip-body").expect("write clip");

        let mut rt = runtime_with_keys(real_dir_state(&left, &right));
        let mem = rune::clipboard::memory();
        rt.use_clipboard(&mem);

        let cmd = Mods {
            cmd: true,
            ..Mods::default()
        };
        let cmd_alt = Mods {
            cmd: true,
            alt: true,
            ..Mods::default()
        };

        // Empty clipboard paste reports concise notice.
        send_key(&mut rt, Key::Command('v'), cmd);
        rt.frame(0.0);
        assert_eq!(
            rt.state.status_notice.as_deref(),
            Some("No files in clipboard")
        );

        // Cmd+C copies clip.txt file URL into the clipboard.
        send_key(&mut rt, Key::Command('c'), cmd);
        rt.frame(0.0);
        assert_eq!(
            mem.content().map(|c| c.files().to_vec()),
            Some(vec![left.join("clip.txt")])
        );

        // Switch to right pane and Cmd+V paste-copies clip.txt.
        send_key(&mut rt, Key::Tab, Mods::default());
        send_key(&mut rt, Key::Command('v'), cmd);
        rt.frame(0.0);
        assert!(left.join("clip.txt").exists());
        assert_eq!(
            std::fs::read(right.join("clip.txt")).expect("read pasted copy"),
            b"clip-body"
        );

        // Remove copied file in right pane, then Option+Cmd+V moves clip.txt into right pane.
        std::fs::remove_file(right.join("clip.txt")).expect("remove copy");
        send_key(&mut rt, Key::Command('v'), cmd_alt);
        rt.frame(0.0);
        assert!(!left.join("clip.txt").exists());
        assert_eq!(
            std::fs::read(right.join("clip.txt")).expect("read pasted move"),
            b"clip-body"
        );
    }

    #[test]
    fn trash_shortcuts_ignore_parent_guard_busy_ops_and_refresh_on_completion() {
        let (_root, left, right) = temp_workspace("trash-guard");
        std::fs::write(left.join("a.txt"), b"a").expect("write a");
        std::fs::write(left.join("b.txt"), b"b").expect("write b");

        let mut rt = runtime_with_keys(real_dir_state(&left, &right));
        // Move up to ".." parent row: F8 and Cmd+Backspace must do nothing.
        send_key(&mut rt, Key::Up, Mods::default());
        assert_eq!(
            rt.state.left.selected_entry().map(|e| e.kind),
            Some(EntryKind::Parent)
        );
        send_key(&mut rt, Key::Function(8), Mods::default());
        assert!(rt.state.active_op.is_none());
        send_key(
            &mut rt,
            Key::Backspace,
            Mods {
                cmd: true,
                ..Mods::default()
            },
        );
        assert!(rt.state.active_op.is_none());

        // Select a.txt and trigger F8 -> sets active_op, overlapping F5 is guarded.
        send_key(&mut rt, Key::Down, Mods::default());
        send_key(&mut rt, Key::Function(8), Mods::default());
        assert!(rt.state.active_op.is_some());

        send_key(&mut rt, Key::Function(5), Mods::default());
        assert_eq!(
            rt.state.status_notice.as_deref(),
            Some("Another file operation is in progress")
        );

        // Simulate worker completing Trash removal of a.txt -> pane refreshes and keeps cursor near index 1 (b.txt).
        std::fs::remove_file(left.join("a.txt")).expect("simulate trashed file");
        let trashed_path = left.join("a.txt");
        rt.update(|state, tx| {
            state.finish_op_outcome(OpOutcome::Trashed { path: trashed_path }, tx);
        });
        assert!(rt.state.active_op.is_none());
        assert_eq!(
            rt.state.left.selected_entry().map(|e| e.name.as_str()),
            Some("b.txt")
        );
        assert_eq!(
            rt.state.status_notice.as_deref(),
            Some("Moved \"a.txt\" to Trash")
        );
    }

    fn type_ahead_entries(base: &str, names: &[(&str, EntryKind)]) -> Vec<DirEntry> {
        let mut entries = vec![DirEntry::parent_row(PathBuf::from("/Users/demo"))];
        for &(name, kind) in names {
            entries.push(DirEntry::from_parts(
                name.to_owned(),
                PathBuf::from(base).join(name),
                kind,
                (kind == EntryKind::File).then_some(256),
                "1m ago".to_owned(),
            ));
        }
        entries
    }

    #[test]
    fn type_ahead_refines_prefix_resets_after_700ms_and_syncs_scroll() {
        let names = [
            ("alpha.txt", EntryKind::File),
            ("Cargo.lock", EntryKind::File),
            ("Cargo.toml", EntryKind::File),
            ("notes.md", EntryKind::File),
            ("README.md", EntryKind::File),
            ("src", EntryKind::Directory),
            ("zebra.rs", EntryKind::File),
        ];
        let mut left = PaneState::with_entries(
            PathBuf::from("/Users/demo/work"),
            type_ahead_entries("/Users/demo/work", &names),
            0,
        );
        // Make viewport small (3 rows) so jumping to zebra.rs (index 7) must scroll.
        left.viewport_height = crate::pane::ROW_HEIGHT * 3.0;
        let right = PaneState::with_entries(
            PathBuf::from("/Users/demo/other"),
            type_ahead_entries("/Users/demo/other", &names),
            0,
        );
        let mut rt = runtime_with_keys(AppState::with_panes(
            left,
            right,
            PaneSide::Left,
            Some(PathBuf::from("/Users/demo")),
        ));

        let t0 = Instant::now();
        // Rapid prefix typing within 700ms: "cargo.t" narrows from Cargo.lock to Cargo.toml.
        rt.update(|s, tx| {
            assert!(s.handle_type_ahead_at("c", t0, tx));
        });
        assert_eq!(
            rt.state.left.selected_entry().map(|e| e.name.as_str()),
            Some("Cargo.lock")
        );

        let mut t = t0;
        for ch in ["a", "r", "g", "o", ".", "t"] {
            t += Duration::from_millis(100);
            rt.update(|s, tx| {
                assert!(s.handle_type_ahead_at(ch, t, tx));
            });
        }
        assert_eq!(
            rt.state.left.selected_entry().map(|e| e.name.as_str()),
            Some("Cargo.toml")
        );

        // Exactly at 700ms boundary still refines ("cargo.tx" -> no match, keeps Cargo.toml).
        let t_boundary = t + TYPE_AHEAD_TIMEOUT;
        rt.update(|s, tx| {
            assert!(s.handle_type_ahead_at("x", t_boundary, tx));
        });
        assert_eq!(
            rt.state.left.selected_entry().map(|e| e.name.as_str()),
            Some("Cargo.toml")
        );

        // After > 700ms, buffer resets lazily and 'z' jumps to zebra.rs + scrolls viewport.
        let t_expired = t_boundary + TYPE_AHEAD_TIMEOUT + Duration::from_millis(1);
        rt.update(|s, tx| {
            assert!(s.handle_type_ahead_at("z", t_expired, tx));
        });
        assert_eq!(
            rt.state.left.selected_entry().map(|e| e.name.as_str()),
            Some("zebra.rs")
        );
        assert!(rt.state.left.current_scroll_y() > 0.0);
    }

    #[test]
    fn type_ahead_repeated_letter_cycles_unless_doubled_prefix_matches() {
        // Case 1: No entry starts with "ff" -> repeated 'f' cycles and wraps around.
        let cycle_names = [
            ("alpha.txt", EntryKind::File),
            ("foo.rs", EntryKind::File),
            ("format.rs", EntryKind::File),
            ("notes.md", EntryKind::File),
        ];
        let mut rt = runtime_with_keys(AppState::with_panes(
            PaneState::with_entries(
                PathBuf::from("/Users/demo/work"),
                type_ahead_entries("/Users/demo/work", &cycle_names),
                0,
            ),
            PaneState::with_entries(PathBuf::from("/Users/demo/other"), Vec::new(), 0),
            PaneSide::Left,
            None,
        ));

        let t0 = Instant::now();
        rt.update(|s, tx| assert!(s.handle_type_ahead_at("f", t0, tx)));
        assert_eq!(
            rt.state.left.selected_entry().map(|e| e.name.as_str()),
            Some("foo.rs")
        );
        rt.update(|s, tx| {
            assert!(s.handle_type_ahead_at("f", t0 + Duration::from_millis(150), tx));
        });
        assert_eq!(
            rt.state.left.selected_entry().map(|e| e.name.as_str()),
            Some("format.rs")
        );
        rt.update(|s, tx| {
            assert!(s.handle_type_ahead_at("f", t0 + Duration::from_millis(300), tx));
        });
        assert_eq!(
            rt.state.left.selected_entry().map(|e| e.name.as_str()),
            Some("foo.rs")
        );

        // Case 2: An entry starts with "ff" -> pressing 'f' twice matches "ffmpeg" instead of cycling.
        let doubled_names = [
            ("ffmpeg", EntryKind::Directory),
            ("foo.rs", EntryKind::File),
            ("format.rs", EntryKind::File),
        ];
        let mut rt_doubled = runtime_with_keys(AppState::with_panes(
            PaneState::with_entries(
                PathBuf::from("/Users/demo/work"),
                type_ahead_entries("/Users/demo/work", &doubled_names),
                0,
            ),
            PaneState::with_entries(PathBuf::from("/Users/demo/other"), Vec::new(), 0),
            PaneSide::Left,
            None,
        ));

        rt_doubled.update(|s, tx| assert!(s.handle_type_ahead_at("f", t0, tx)));
        assert_eq!(
            rt_doubled
                .state
                .left
                .selected_entry()
                .map(|e| e.name.as_str()),
            Some("ffmpeg")
        );
        rt_doubled.update(|s, tx| {
            assert!(s.handle_type_ahead_at("f", t0 + Duration::from_millis(150), tx));
        });
        assert_eq!(
            rt_doubled
                .state
                .left
                .selected_entry()
                .map(|e| e.name.as_str()),
            Some("ffmpeg")
        );
    }

    #[test]
    fn type_ahead_supports_f_then_space_quick_look_and_updates_open_preview() {
        let names = [
            ("Cargo.toml", EntryKind::File),
            ("foo.rs", EntryKind::File),
            ("README.md", EntryKind::File),
        ];
        let mut rt = runtime_with_keys(AppState::with_panes(
            PaneState::with_entries(
                PathBuf::from("/Users/demo/work"),
                type_ahead_entries("/Users/demo/work", &names),
                0,
            ),
            PaneState::with_entries(
                PathBuf::from("/Users/demo/other"),
                type_ahead_entries("/Users/demo/other", &names),
                0,
            ),
            PaneSide::Left,
            None,
        ));

        // Typing 'f' jumps to foo.rs, then Space immediately opens Quick Look on foo.rs and clears buffer.
        send_key(&mut rt, Key::Text("f".to_owned()), Mods::default());
        assert_eq!(
            rt.state.left.selected_entry().map(|e| e.name.as_str()),
            Some("foo.rs")
        );
        assert!(rt.state.type_ahead.is_some());

        send_key(&mut rt, Key::Text(" ".to_owned()), Mods::default());
        assert!(rt.state.type_ahead.is_none());
        assert_eq!(
            rt.state.preview.as_ref().map(|p| p.entry_name.as_str()),
            Some("foo.rs")
        );

        // Typing 'R' (with Shift) while Quick Look is open jumps to README.md and updates Quick Look.
        send_key(
            &mut rt,
            Key::Text("R".to_owned()),
            Mods {
                shift: true,
                ..Mods::default()
            },
        );
        assert_eq!(
            rt.state.left.selected_entry().map(|e| e.name.as_str()),
            Some("README.md")
        );
        assert_eq!(
            rt.state.preview.as_ref().map(|p| p.entry_name.as_str()),
            Some("README.md")
        );

        // Navigation key clears the buffer so subsequent 'c' starts a fresh query immediately.
        send_key(&mut rt, Key::Up, Mods::default());
        assert!(rt.state.type_ahead.is_none());
        send_key(&mut rt, Key::Text("c".to_owned()), Mods::default());
        assert_eq!(
            rt.state.left.selected_entry().map(|e| e.name.as_str()),
            Some("Cargo.toml")
        );
    }

    #[test]
    fn conflict_banner_and_modifiers_take_precedence_over_type_ahead() {
        let (_root, left, right) = temp_workspace("type-ahead-conflict");
        std::fs::write(left.join("doc.txt"), b"left").expect("write left doc");
        std::fs::write(left.join("keep.txt"), b"keep").expect("write left keep");
        std::fs::write(right.join("doc.txt"), b"right").expect("write right doc");

        let mut rt = runtime_with_keys(real_dir_state(&left, &right));
        assert_eq!(
            rt.state.left.selected_entry().map(|e| e.name.as_str()),
            Some("doc.txt")
        );

        // Modifier-held text keys (Ctrl/Alt) are not consumed by type-ahead.
        for mods in [
            Mods {
                ctrl: true,
                ..Mods::default()
            },
            Mods {
                alt: true,
                ..Mods::default()
            },
        ] {
            let mut consumed = true;
            rt.update(|s, tx| {
                consumed = s.on_key_capture(
                    &KeyEvent {
                        key: Key::Text("k".to_owned()),
                        mods,
                    },
                    tx,
                );
            });
            assert!(!consumed);
            assert_eq!(
                rt.state.left.selected_entry().map(|e| e.name.as_str()),
                Some("doc.txt")
            );
        }

        // Open conflict banner via F5; pressing 'k' resolves Keep Both instead of jumping to keep.txt.
        send_key(&mut rt, Key::Function(5), Mods::default());
        assert!(rt.state.pending_conflict.is_some());
        send_key(&mut rt, Key::Text("k".to_owned()), Mods::default());
        assert!(rt.state.pending_conflict.is_none());
        assert!(right.join("doc 2.txt").exists());
        assert_eq!(
            rt.state.left.selected_entry().map(|e| e.name.as_str()),
            Some("doc.txt")
        );
    }

    #[test]
    fn cmd_r_and_shift_cmd_r_refresh_panes_and_reload_open_quick_look() {
        let (_root, left, right) = temp_workspace("manual-refresh");
        std::fs::write(left.join("beta.txt"), b"v1").expect("write beta");
        std::fs::write(right.join("right-a.txt"), b"a").expect("write right-a");

        let mut rt = runtime_with_keys(real_dir_state(&left, &right));
        assert_eq!(
            rt.state.left.selected_entry().map(|e| e.name.as_str()),
            Some("beta.txt")
        );

        // Open Quick Look on beta.txt.
        send_key(&mut rt, Key::Text(" ".to_owned()), Mods::default());
        let rev_before = rt.state.preview.as_ref().expect("preview open").revision;

        // Externally add a file before beta.txt in left and a file in right.
        std::fs::write(left.join("alpha.txt"), b"new").expect("write alpha");
        std::fs::write(right.join("right-b.txt"), b"b").expect("write right-b");

        // Cmd+R refreshes left pane only, keeps beta.txt selected despite index shift,
        // and reloads Quick Look preview.
        let cmd = Mods {
            cmd: true,
            ..Mods::default()
        };
        send_key(&mut rt, Key::Command('r'), cmd);
        assert_eq!(rt.state.status_notice.as_deref(), Some("Refreshed"));
        assert!(rt.state.left.entries.iter().any(|e| e.name == "alpha.txt"));
        assert_eq!(
            rt.state.left.selected_entry().map(|e| e.name.as_str()),
            Some("beta.txt")
        );
        assert!(
            rt.state
                .preview
                .as_ref()
                .expect("preview still open")
                .revision
                > rev_before
        );
        assert!(
            !rt.state
                .right
                .entries
                .iter()
                .any(|e| e.name == "right-b.txt")
        );

        // Shift+Cmd+R refreshes both panes.
        let cmd_shift = Mods {
            cmd: true,
            shift: true,
            ..Mods::default()
        };
        send_key(&mut rt, Key::Command('R'), cmd_shift);
        assert_eq!(
            rt.state.status_notice.as_deref(),
            Some("Refreshed both panes")
        );
        assert!(
            rt.state
                .right
                .entries
                .iter()
                .any(|e| e.name == "right-b.txt")
        );
    }

    #[test]
    fn path_jump_opens_submits_directory_and_file_handles_errors_and_cancels() {
        let (root, left, right) = temp_workspace("path-jump");
        let sub = left.join("nested");
        std::fs::create_dir_all(&sub).expect("create nested");
        let note = sub.join("note.txt");
        std::fs::write(&note, b"hello").expect("write note");
        std::fs::write(left.join("dup.txt"), b"l").expect("write left dup");
        std::fs::write(right.join("dup.txt"), b"r").expect("write right dup");

        let mut state = real_dir_state(&left, &right);
        state.home_dir = Some(root.to_path_buf());
        let mut rt = runtime_with_keys(state);

        // Shift+Cmd+G opens path jump prefilled with abbreviated home path and selects all text.
        let cmd_shift = Mods {
            cmd: true,
            shift: true,
            ..Mods::default()
        };
        send_key(&mut rt, Key::Command('g'), cmd_shift);
        assert_eq!(
            rt.state.path_jump.as_ref().map(|j| j.target_pane),
            Some(PaneSide::Left)
        );
        assert_eq!(rt.state.path_jump_edit.text, "~/left");
        assert_eq!(rt.state.path_jump_edit.anchor, 0);
        assert_eq!(rt.state.path_jump_edit.focus, "~/left".len());

        // Submitting an invalid path keeps editor open with text intact and surfaces an error.
        let mut ok = true;
        rt.update(|s, tx| {
            s.path_jump_edit.text = "~/missing-dir".to_owned();
            ok = s.submit_path_jump(tx);
        });
        assert!(!ok);
        assert!(rt.state.path_jump.is_some());
        assert_eq!(rt.state.path_jump_edit.text, "~/missing-dir");
        assert!(
            rt.state
                .path_jump
                .as_ref()
                .and_then(|j| j.error.as_deref())
                .is_some_and(|msg| msg.contains("Path not found"))
        );

        // Submitting a valid tilde directory navigates left pane only and closes editor.
        rt.update(|s, tx| {
            s.path_jump_edit.text = "~/left/nested".to_owned();
            ok = s.submit_path_jump(tx);
        });
        assert!(ok);
        assert!(rt.state.path_jump.is_none());
        assert_eq!(rt.state.left.cwd, sub);
        assert_eq!(rt.state.right.cwd, right);

        // Cmd+L opens path jump again; submitting a file path navigates to parent and selects file.
        let cmd = Mods {
            cmd: true,
            ..Mods::default()
        };
        send_key(&mut rt, Key::Command('l'), cmd);
        assert!(rt.state.path_jump.is_some());
        rt.update(|s, tx| {
            s.path_jump_edit.text = note.display().to_string();
            ok = s.submit_path_jump(tx);
        });
        assert!(ok);
        assert_eq!(rt.state.left.cwd, sub);
        assert_eq!(
            rt.state.left.pending_select_name.as_deref(),
            Some("note.txt")
        );

        // Cancel closes without mutating cwd.
        send_key(&mut rt, Key::Command('l'), cmd);
        assert!(rt.state.path_jump.is_some());
        rt.update(|s, tx| s.cancel_path_jump(tx));
        assert!(rt.state.path_jump.is_none());
        assert_eq!(rt.state.left.cwd, sub);

        // Conflict banner takes precedence over path jump shortcuts and per-pane path clicks.
        let mut rt_conflict = runtime_with_keys(real_dir_state(&left, &right));
        // Select dup.txt (after "nested" dir).
        rt_conflict.state.left.select_by_prefix("dup");
        send_key(&mut rt_conflict, Key::Function(5), Mods::default());
        assert!(rt_conflict.state.pending_conflict.is_some());
        send_key(&mut rt_conflict, Key::Command('l'), cmd);
        assert!(rt_conflict.state.path_jump.is_none());
        rt_conflict.update(|s, tx| s.open_path_jump_for(PaneSide::Right, tx));
        assert!(rt_conflict.state.path_jump.is_none());
        assert_eq!(rt_conflict.state.active, PaneSide::Left);
    }

    #[test]
    fn open_path_jump_for_activates_inactive_pane_and_switches_cleanly() {
        let (root, left, right) = temp_workspace("path-jump-per-pane");
        let mut state = real_dir_state(&left, &right);
        state.home_dir = Some(root.to_path_buf());
        let mut rt = runtime_with_keys(state);
        assert_eq!(rt.state.active, PaneSide::Left);

        // Opening path jump for the inactive right pane activates it and prefills right path.
        rt.update(|s, tx| s.open_path_jump_for(PaneSide::Right, tx));
        assert_eq!(rt.state.active, PaneSide::Right);
        assert_eq!(
            rt.state.path_jump.as_ref().map(|j| j.target_pane),
            Some(PaneSide::Right)
        );
        assert_eq!(rt.state.path_jump_edit.text, "~/right");
        assert_eq!(rt.state.path_jump_edit.anchor, 0);
        assert_eq!(rt.state.path_jump_edit.focus, "~/right".len());

        // Switching active pane cancels open path jump.
        rt.update(|s, _| s.set_active_pane(PaneSide::Left));
        assert_eq!(rt.state.active, PaneSide::Left);
        assert!(rt.state.path_jump.is_none());
        assert!(rt.state.path_jump_edit.text.is_empty());

        // Opening path jump directly on left pane while right was editing replaces cleanly.
        rt.update(|s, tx| s.open_path_jump_for(PaneSide::Right, tx));
        assert_eq!(
            rt.state.path_jump.as_ref().map(|j| j.target_pane),
            Some(PaneSide::Right)
        );
        rt.update(|s, tx| s.open_path_jump_for(PaneSide::Left, tx));
        assert_eq!(rt.state.active, PaneSide::Left);
        assert_eq!(
            rt.state.path_jump.as_ref().map(|j| j.target_pane),
            Some(PaneSide::Left)
        );
        assert_eq!(rt.state.path_jump_edit.text, "~/left");
    }

    #[test]
    fn f2_inline_rename_selection_validation_collision_and_case_only_rename() {
        let (_root, left, right) = temp_workspace("inline-rename");
        std::fs::create_dir_all(left.join("v1.2.3")).expect("create version dir");
        std::fs::create_dir_all(left.join("Notes.app")).expect("create app bundle");
        std::fs::write(left.join("readme.md"), b"hello").expect("write readme");
        std::fs::write(left.join("existing.md"), b"keep").expect("write existing");

        let mut rt = runtime_with_keys(real_dir_state(&left, &right));

        // 1. Parent row (..) ignores F2.
        rt.state.left.select_index(0);
        assert_eq!(
            rt.state.left.selected_entry().map(|e| e.kind),
            Some(EntryKind::Parent)
        );
        send_key(&mut rt, Key::Function(2), Mods::default());
        assert!(rt.state.rename.is_none());

        // 2. Directory selects full name even when it contains dots (v1.2.3).
        assert!(rt.state.left.select_by_prefix("v1.2.3"));
        send_key(&mut rt, Key::Function(2), Mods::default());
        assert_eq!(rt.state.rename_edit.text, "v1.2.3");
        assert_eq!(
            (rt.state.rename_edit.anchor, rt.state.rename_edit.focus),
            (0, 6)
        );
        rt.update(|s, tx| s.cancel_rename(tx));
        assert!(rt.state.rename.is_none());

        // 3. App bundle selects base name before ".app".
        assert!(rt.state.left.select_by_prefix("notes.app"));
        send_key(&mut rt, Key::Function(2), Mods::default());
        assert_eq!(rt.state.rename_edit.text, "Notes.app");
        assert_eq!(
            (rt.state.rename_edit.anchor, rt.state.rename_edit.focus),
            (0, 5)
        );
        rt.update(|s, tx| s.cancel_rename(tx));

        // 4. Regular file selects stem before extension ("readme").
        assert!(rt.state.left.select_by_prefix("readme.md"));
        send_key(&mut rt, Key::Function(2), Mods::default());
        assert_eq!(rt.state.rename_edit.text, "readme.md");
        assert_eq!(
            (rt.state.rename_edit.anchor, rt.state.rename_edit.focus),
            (0, 6)
        );

        // 5. Invalid name keeps editor open with user text intact and surfaces error; editing clears it.
        let mut ok = true;
        rt.update(|s, tx| {
            s.rename_edit.text = "bad/name.md".to_owned();
            ok = s.submit_rename(tx);
        });
        assert!(!ok);
        assert!(rt.state.rename.is_some());
        assert_eq!(rt.state.rename_edit.text, "bad/name.md");
        assert!(
            rt.state
                .rename
                .as_ref()
                .and_then(|r| r.error.as_deref())
                .is_some_and(|msg| msg.contains("'/'"))
        );
        rt.update(|s, _| s.clear_rename_error());
        assert!(
            rt.state
                .rename
                .as_ref()
                .and_then(|r| r.error.as_ref())
                .is_none()
        );

        // 6. Distinct-entry collision keeps editor open and does not overwrite existing.md.
        rt.update(|s, tx| {
            s.rename_edit.text = "existing.md".to_owned();
            ok = s.submit_rename(tx);
        });
        assert!(!ok);
        assert!(rt.state.rename.is_some());
        assert_eq!(
            std::fs::read(left.join("existing.md")).expect("read existing"),
            b"keep"
        );

        // 7. Unchanged name closes editor cleanly as a no-op.
        rt.update(|s, tx| {
            s.rename_edit.text = "readme.md".to_owned();
            ok = s.submit_rename(tx);
        });
        assert!(ok);
        assert!(rt.state.rename.is_none());

        // 8. Case-only rename on APFS succeeds and refreshes pane with updated casing.
        send_key(&mut rt, Key::Function(2), Mods::default());
        rt.update(|s, tx| {
            s.rename_edit.text = "README.md".to_owned();
            ok = s.submit_rename(tx);
        });
        assert!(ok);
        assert!(rt.state.rename.is_none());
        assert_eq!(
            rt.state.left.selected_entry().map(|e| e.name.as_str()),
            Some("README.md")
        );
        assert_eq!(
            rt.state.status_notice.as_deref(),
            Some("Renamed to \"README.md\"")
        );
    }

    #[test]
    fn inline_rename_synchronizes_quick_look_opposite_pane_and_cancel_triggers() {
        let (_root, left, _right) = temp_workspace("inline-rename-sync");
        let docs = left.join("docs");
        let nested = docs.join("sub");
        std::fs::create_dir_all(&nested).expect("create nested docs");
        std::fs::write(nested.join("child.txt"), b"inside").expect("write child");
        std::fs::write(left.join("guide.txt"), b"v1").expect("write guide");

        // Opposite (Right) pane is currently browsing inside left/docs/sub.
        let mut rt = runtime_with_keys(real_dir_state(&left, &nested));

        // 1. Renaming docs -> manual rewrites Right pane's cwd to .../manual/sub and refreshes.
        assert!(rt.state.left.select_by_prefix("docs"));
        send_key(&mut rt, Key::Function(2), Mods::default());
        let mut ok = false;
        rt.update(|s, tx| {
            s.rename_edit.text = "manual".to_owned();
            ok = s.submit_rename(tx);
        });
        assert!(ok);
        assert_eq!(rt.state.right.cwd, left.join("manual").join("sub"));
        assert!(rt.state.right.entries.iter().any(|e| e.name == "child.txt"));

        // 2. Renaming a file while Quick Look is open reloads Quick Look for the new path.
        assert!(rt.state.left.select_by_prefix("guide.txt"));
        send_key(&mut rt, Key::Text(" ".to_owned()), Mods::default());
        assert_eq!(
            rt.state.preview.as_ref().map(|p| p.entry_name.as_str()),
            Some("guide.txt")
        );
        send_key(&mut rt, Key::Function(2), Mods::default());
        rt.update(|s, tx| {
            s.rename_edit.text = "handbook.txt".to_owned();
            ok = s.submit_rename(tx);
        });
        assert!(ok);
        assert_eq!(
            rt.state.left.selected_entry().map(|e| e.name.as_str()),
            Some("handbook.txt")
        );
        assert_eq!(
            rt.state.preview.as_ref().map(|p| p.entry_name.as_str()),
            Some("handbook.txt")
        );
        assert_eq!(
            rt.state.preview.as_ref().map(|p| p.source_path.as_path()),
            Some(left.join("handbook.txt").as_path())
        );

        // 3. Switching panes, clicking another row, or opening path jump cancels inline rename.
        send_key(&mut rt, Key::Function(2), Mods::default());
        assert!(rt.state.rename.is_some());
        rt.update(|s, tx| s.open_path_jump(tx));
        assert!(rt.state.rename.is_none());
        assert!(rt.state.path_jump.is_some());

        // Opening rename cancels path jump.
        rt.update(|s, tx| {
            assert!(s.start_rename(tx));
        });
        assert!(rt.state.path_jump.is_none());
        assert!(rt.state.rename.is_some());

        // Clicking another row cancels rename.
        rt.update(|s, tx| s.click_row(PaneSide::Left, 0, Instant::now(), tx));
        assert!(rt.state.rename.is_none());

        // Conflict banner blocks F2.
        std::fs::write(left.join("manual/sub/handbook.txt"), b"dup").expect("write dup");
        assert!(rt.state.left.select_by_prefix("handbook.txt"));
        send_key(&mut rt, Key::Function(5), Mods::default());
        assert!(rt.state.pending_conflict.is_some());
        send_key(&mut rt, Key::Function(2), Mods::default());
        assert!(rt.state.rename.is_none());
    }

    #[test]
    fn new_folder_creates_directory_handles_validation_hidden_dotfiles_and_cancellation() {
        let (_root, left, right) = temp_workspace("new-folder");
        std::fs::write(left.join("existing.txt"), b"hello").expect("write existing");

        let mut rt = runtime_with_keys(real_dir_state(&left, &right));

        // 1. Shift+Cmd+N opens new folder editor with unique default name selected.
        let cmd_shift = Mods {
            cmd: true,
            shift: true,
            ..Mods::default()
        };
        send_key(&mut rt, Key::Command('n'), cmd_shift);
        assert!(rt.state.new_folder.is_some());
        assert_eq!(rt.state.new_folder_edit.text, "untitled folder");
        assert_eq!(rt.state.new_folder_edit.anchor, 0);
        assert_eq!(rt.state.new_folder_edit.focus, "untitled folder".len());

        // Validation errors keep the editor open with user text intact.
        let mut ok = true;
        rt.update(|s, tx| {
            s.new_folder_edit.text = "bad/name".to_owned();
            ok = s.submit_new_folder(tx);
        });
        assert!(!ok);
        assert!(rt.state.new_folder.is_some());
        assert_eq!(rt.state.new_folder_edit.text, "bad/name");
        assert!(
            rt.state
                .new_folder
                .as_ref()
                .and_then(|m| m.error.as_deref())
                .is_some_and(|e| e.contains('/'))
        );

        // Editing clears the error notice.
        rt.update(|s, _| s.clear_new_folder_error());
        assert!(
            rt.state
                .new_folder
                .as_ref()
                .is_some_and(|m| m.error.is_none())
        );

        // Collision with existing entry keeps editor open.
        rt.update(|s, tx| {
            s.new_folder_edit.text = "existing.txt".to_owned();
            ok = s.submit_new_folder(tx);
        });
        assert!(!ok);
        assert!(rt.state.new_folder.is_some());
        assert!(
            rt.state
                .new_folder
                .as_ref()
                .and_then(|m| m.error.as_deref())
                .is_some_and(|e| e.contains("already exists"))
        );

        // Submitting default name creates directory on disk and selects it in active pane.
        rt.update(|s, tx| {
            s.new_folder_edit.text = "untitled folder".to_owned();
            ok = s.submit_new_folder(tx);
        });
        assert!(ok);
        assert!(rt.state.new_folder.is_none());
        assert!(left.join("untitled folder").is_dir());
        assert_eq!(
            rt.state.left.selected_entry().map(|e| e.name.as_str()),
            Some("untitled folder")
        );
        assert_eq!(
            rt.state.status_notice.as_deref(),
            Some("Created folder \"untitled folder\"")
        );

        // 2. Pressing F7 now prefills "untitled folder 2" and Escape/cancel closes cleanly.
        send_key(&mut rt, Key::Function(7), Mods::default());
        assert_eq!(rt.state.new_folder_edit.text, "untitled folder 2");
        rt.update(|s, tx| s.cancel_new_folder(tx));
        assert!(rt.state.new_folder.is_none());

        // 3. Creating a dotfile folder while hidden files are off succeeds and warns clearly.
        send_key(&mut rt, Key::Command('.'), cmd_shift);
        assert!(!rt.state.show_hidden);
        send_key(&mut rt, Key::Function(7), Mods::default());
        rt.update(|s, tx| {
            s.new_folder_edit.text = ".config".to_owned();
            ok = s.submit_new_folder(tx);
        });
        assert!(ok);
        assert!(left.join(".config").is_dir());
        assert!(rt.state.left.entries.iter().all(|e| e.name != ".config"));
        assert!(
            rt.state
                .status_notice
                .as_deref()
                .is_some_and(|m| m.contains(".config") && m.contains("hidden"))
        );

        // 4. Mutual exclusion & error-state guard.
        send_key(&mut rt, Key::Function(7), Mods::default());
        assert!(rt.state.new_folder.is_some());
        rt.update(|s, tx| s.open_path_jump(tx));
        assert!(rt.state.new_folder.is_none());
        assert!(rt.state.path_jump.is_some());
        rt.update(|s, tx| {
            assert!(s.start_new_folder(tx));
        });
        assert!(rt.state.path_jump.is_none());
        assert!(rt.state.new_folder.is_some());
        rt.update(|s, tx| s.click_row(PaneSide::Left, 0, Instant::now(), tx));
        assert!(rt.state.new_folder.is_none());

        // Pane in error state cannot open new folder bar.
        rt.state.left.load_state = PaneLoadState::Error("Permission denied".to_owned());
        send_key(&mut rt, Key::Function(7), Mods::default());
        assert!(rt.state.new_folder.is_none());
    }

    #[test]
    fn toggle_show_hidden_and_per_pane_sorting_shortcuts_work_independently() {
        use crate::fs::SortSpec;

        let (_root, left, right) = temp_workspace("hidden-sort");
        std::fs::write(left.join(".env"), b"SECRET=1").expect("write .env");
        std::fs::write(left.join("small.txt"), b"a").expect("write small");
        std::fs::write(left.join("large.bin"), vec![0u8; 4096]).expect("write large");
        std::fs::write(right.join(".hidden"), b"h").expect("write .hidden");
        std::fs::write(right.join("alpha.txt"), b"123").expect("write alpha");
        std::fs::write(right.join("zeta.txt"), b"1234567890").expect("write zeta");

        let mut rt = runtime_with_keys(real_dir_state(&left, &right));

        // Dotfiles are visible by default.
        assert!(rt.state.show_hidden);
        assert!(rt.state.left.entries.iter().any(|e| e.name == ".env"));
        assert!(rt.state.right.entries.iter().any(|e| e.name == ".hidden"));

        // Select ".env" and open Quick Look, then toggle hidden files off via shifted ">".
        assert!(rt.state.left.select_by_prefix(".env"));
        send_key(&mut rt, Key::Text(" ".to_owned()), Mods::default());
        assert_eq!(
            rt.state.preview.as_ref().map(|p| p.entry_name.as_str()),
            Some(".env")
        );

        let cmd_shift = Mods {
            cmd: true,
            shift: true,
            ..Mods::default()
        };
        send_key(&mut rt, Key::Text(">".to_owned()), cmd_shift);
        assert!(!rt.state.show_hidden);
        assert!(rt.state.left.entries.iter().all(|e| e.name != ".env"));
        assert!(rt.state.right.entries.iter().all(|e| e.name != ".hidden"));
        // Quick Look synchronized to the newly clamped visible selection.
        assert_ne!(
            rt.state.preview.as_ref().map(|p| p.entry_name.as_str()),
            Some(".env")
        );

        // Toggle back on via Key::Command('.').
        send_key(&mut rt, Key::Command('.'), cmd_shift);
        assert!(rt.state.show_hidden);
        assert!(rt.state.left.entries.iter().any(|e| e.name == ".env"));
        assert!(rt.state.right.entries.iter().any(|e| e.name == ".hidden"));

        // Close Quick Look, then sort Left pane by Size (Ctrl+Cmd+2) -> Descending.
        send_key(&mut rt, Key::Text(" ".to_owned()), Mods::default());
        let cmd_ctrl = Mods {
            cmd: true,
            ctrl: true,
            ..Mods::default()
        };
        send_key(&mut rt, Key::Text("2".to_owned()), cmd_ctrl);
        assert_eq!(
            rt.state.left.sort,
            SortSpec::new(SortColumn::Size, SortDirection::Descending)
        );
        // Right pane sort stays independent (default Name ascending).
        assert_eq!(rt.state.right.sort, SortSpec::default());
        let left_files: Vec<&str> = rt
            .state
            .left
            .entries
            .iter()
            .filter(|e| e.kind == EntryKind::File)
            .map(|e| e.name.as_str())
            .collect();
        assert_eq!(left_files[0], "large.bin");

        // Pressing Ctrl+Cmd+2 again reverses Left pane to Size ascending.
        send_key(&mut rt, Key::Text("2".to_owned()), cmd_ctrl);
        assert_eq!(
            rt.state.left.sort,
            SortSpec::new(SortColumn::Size, SortDirection::Ascending)
        );

        // Switch to Name (Ctrl+Cmd+1) -> Ascending; Modified (Ctrl+Cmd+3) -> Descending.
        send_key(&mut rt, Key::Text("1".to_owned()), cmd_ctrl);
        assert_eq!(
            rt.state.left.sort,
            SortSpec::new(SortColumn::Name, SortDirection::Ascending)
        );
        send_key(&mut rt, Key::Text("3".to_owned()), cmd_ctrl);
        assert_eq!(
            rt.state.left.sort,
            SortSpec::new(SortColumn::Modified, SortDirection::Descending)
        );
        assert_eq!(rt.state.right.sort, SortSpec::default());
    }

    #[test]
    fn multi_selection_keyboard_and_pointer_routing_and_text_input_cmd_a() {
        let (_root, left, right) = temp_workspace("multi-select-nav");
        std::fs::write(left.join("a.txt"), b"alpha").expect("write a");
        std::fs::write(left.join("b.txt"), b"beta").expect("write b");
        std::fs::write(left.join("c.txt"), b"gamma").expect("write c");
        std::fs::write(right.join("r1.txt"), b"r1").expect("write r1");
        std::fs::write(right.join("r2.txt"), b"r2").expect("write r2");

        let mut rt = runtime_with_keys(real_dir_state(&left, &right));
        assert!(rt.state.left.select_by_prefix("a.txt"));

        // Open Quick Look, then Shift+Down extends selection and updates Quick Look to focused row.
        send_key(&mut rt, Key::Text(" ".to_owned()), Mods::default());
        assert_eq!(
            rt.state.preview.as_ref().map(|p| p.entry_name.as_str()),
            Some("a.txt")
        );

        let shift = Mods {
            shift: true,
            ..Mods::default()
        };
        send_key(&mut rt, Key::Down, shift);
        assert_eq!(
            rt.state
                .left
                .action_targets()
                .into_iter()
                .map(|e| e.name)
                .collect::<Vec<_>>(),
            vec!["a.txt", "b.txt"]
        );
        assert_eq!(
            rt.state.preview.as_ref().map(|p| p.entry_name.as_str()),
            Some("b.txt")
        );

        // First Escape closes Quick Look while preserving multi-selection; second clears selection.
        send_key(&mut rt, Key::Escape, Mods::default());
        assert!(rt.state.preview.is_none());
        assert!(rt.state.left.has_multi_selection());
        send_key(&mut rt, Key::Escape, Mods::default());
        assert!(!rt.state.left.has_multi_selection());

        // Cmd+A selects all visible non-parent entries.
        let cmd = Mods {
            cmd: true,
            ..Mods::default()
        };
        send_key(&mut rt, Key::Command('a'), cmd);
        assert_eq!(rt.state.left.action_targets().len(), 3);
        assert!(!rt.state.left.is_row_selected(0));

        // Cmd+Click on right pane activates right pane and preserves left pane's selection.
        rt.update(|s, tx| s.cmd_click_row(PaneSide::Right, 1, tx));
        assert_eq!(rt.state.active, PaneSide::Right);
        assert_eq!(rt.state.left.action_targets().len(), 3);
        rt.update(|s, tx| s.shift_click_row(PaneSide::Right, 2, tx));
        assert_eq!(rt.state.right.action_targets().len(), 2);

        // When a text input is focused, Cmd+A must NOT alter pane selection.
        rt.update(|s, _| {
            let _ = s.pane_mut(PaneSide::Right).clear_selection();
        });
        assert!(!rt.state.right.has_multi_selection());
        let mut rt_input = runtime_with_view(real_dir_state(&left, &right));
        rt_input.update(|s, tx| s.open_path_jump(tx));
        rt_input.frame(0.0);
        // Move text caret to end first, then Cmd+A selects the input text without selecting pane rows.
        send_key(&mut rt_input, Key::Right, Mods::default());
        send_key(&mut rt_input, Key::Command('a'), cmd);
        assert!(!rt_input.state.left.has_multi_selection());
        assert_eq!(rt_input.state.path_jump_edit.anchor, 0);
        assert_eq!(
            rt_input.state.path_jump_edit.focus,
            rt_input.state.path_jump_edit.text.len()
        );
    }

    #[test]
    fn batch_copy_move_trash_and_clipboard_act_on_all_selected_entries() {
        let (root, left, right) = temp_workspace("batch-ops");
        std::fs::write(left.join("one.txt"), b"1").expect("write one");
        std::fs::write(left.join("two.txt"), b"22").expect("write two");
        std::fs::write(left.join("three.txt"), b"333").expect("write three");

        let mut rt = runtime_with_keys(real_dir_state(&left, &right));
        let cmd = Mods {
            cmd: true,
            ..Mods::default()
        };

        // 1. Select all 3 files and press F5 -> copies all 3 in display order & clears selection.
        send_key(&mut rt, Key::Command('a'), cmd);
        assert_eq!(rt.state.left.action_targets().len(), 3);
        send_key(&mut rt, Key::Function(5), Mods::default());
        assert!(right.join("one.txt").is_file());
        assert!(right.join("two.txt").is_file());
        assert!(right.join("three.txt").is_file());
        assert!(!rt.state.left.has_multi_selection());
        assert_eq!(rt.state.status_notice.as_deref(), Some("Copied 3 items"));

        // 2. Cmd+C with 2 selected items writes both paths to clipboard and reports count.
        assert!(rt.state.left.select_by_prefix("one.txt"));
        send_key(
            &mut rt,
            Key::Down,
            Mods {
                shift: true,
                ..Mods::default()
            },
        );
        send_key(&mut rt, Key::Command('c'), cmd);
        assert_eq!(
            rt.state.status_notice.as_deref(),
            Some("Copied 2 items to clipboard")
        );

        // 3. Move 2 selected files to a fresh right directory via F6.
        let move_dst = root.join("move-dst");
        std::fs::create_dir(&move_dst).expect("create move dst");
        rt.state.right.cwd = move_dst.clone();
        send_key(&mut rt, Key::Function(6), Mods::default());
        assert!(!left.join("one.txt").exists());
        assert!(!left.join("three.txt").exists());
        assert!(move_dst.join("one.txt").is_file());
        assert!(move_dst.join("three.txt").is_file());
        assert!(!rt.state.left.has_multi_selection());
        assert_eq!(rt.state.status_notice.as_deref(), Some("Moved 2 items"));

        // 4. TrashedBatch outcome clears selection, refreshes once, and reports partial errors.
        std::fs::remove_file(move_dst.join("one.txt")).expect("sim trash one");
        std::fs::remove_file(move_dst.join("three.txt")).expect("sim trash three");
        rt.state.active = PaneSide::Right;
        rt.update(|s, tx| {
            s.finish_op_outcome(
                OpOutcome::TrashedBatch {
                    trashed: vec![move_dst.join("one.txt"), move_dst.join("three.txt")],
                    errors: Vec::new(),
                },
                tx,
            );
        });
        assert_eq!(
            rt.state.status_notice.as_deref(),
            Some("Moved 2 items to Trash")
        );

        rt.update(|s, tx| {
            s.finish_op_outcome(
                OpOutcome::TrashedBatch {
                    trashed: vec![move_dst.join("one.txt")],
                    errors: vec!["Cannot trash missing.txt: not found".to_owned()],
                },
                tx,
            );
        });
        assert_eq!(
            rt.state.status_notice.as_deref(),
            Some("Moved 1 item to Trash (1 failed: Cannot trash missing.txt: not found)")
        );
    }

    #[test]
    fn batch_conflict_resolution_supports_skip_apply_to_all_cancel_and_same_dir_guard() {
        let (root, left, right) = temp_workspace("batch-conflict");
        std::fs::write(left.join("a.txt"), b"src-a").expect("write src a");
        std::fs::write(left.join("b.txt"), b"src-b").expect("write src b");
        std::fs::write(left.join("c.txt"), b"src-c").expect("write src c");
        std::fs::write(right.join("a.txt"), b"dst-a").expect("write dst a");
        std::fs::write(right.join("b.txt"), b"dst-b").expect("write dst b");

        let mut rt = runtime_with_keys(real_dir_state(&left, &right));
        let cmd = Mods {
            cmd: true,
            ..Mods::default()
        };

        // 1. Copy all 3: a.txt conflicts -> press S (Skip) -> b.txt conflicts -> press A + K -> c.txt copies.
        send_key(&mut rt, Key::Command('a'), cmd);
        send_key(&mut rt, Key::Function(5), Mods::default());
        assert_eq!(
            rt.state.pending_conflict.as_ref().map(|p| (
                p.info.target_name.as_str(),
                p.is_batch(),
                p.remaining.len()
            )),
            Some(("a.txt", true, 2))
        );

        send_key(&mut rt, Key::Text("s".to_owned()), Mods::default());
        assert_eq!(
            std::fs::read(right.join("a.txt")).expect("read dst a"),
            b"dst-a"
        );
        assert_eq!(
            rt.state
                .pending_conflict
                .as_ref()
                .map(|p| (p.info.target_name.as_str(), p.remaining.len())),
            Some(("b.txt", 1))
        );

        // Toggle Apply to All (A) then Keep Both (K).
        send_key(&mut rt, Key::Text("a".to_owned()), Mods::default());
        assert!(
            rt.state
                .pending_conflict
                .as_ref()
                .is_some_and(|p| p.apply_to_all_checked)
        );
        send_key(&mut rt, Key::Text("k".to_owned()), Mods::default());
        assert!(rt.state.pending_conflict.is_none());
        assert_eq!(
            std::fs::read(right.join("b 2.txt")).expect("read kept b"),
            b"src-b"
        );
        assert_eq!(
            std::fs::read(right.join("c.txt")).expect("read copied c"),
            b"src-c"
        );
        assert_eq!(
            rt.state.status_notice.as_deref(),
            Some("Copied 2 items (1 skipped)")
        );

        // 2. Apply to All + Overwrite resolves both a.txt and b.txt without re-prompting.
        assert!(rt.state.left.select_by_prefix("a.txt"));
        send_key(
            &mut rt,
            Key::Down,
            Mods {
                shift: true,
                ..Mods::default()
            },
        );
        send_key(&mut rt, Key::Function(5), Mods::default());
        assert_eq!(
            rt.state
                .pending_conflict
                .as_ref()
                .map(|p| p.info.target_name.as_str()),
            Some("a.txt")
        );
        send_key(&mut rt, Key::Text("a".to_owned()), Mods::default());
        send_key(&mut rt, Key::Text("o".to_owned()), Mods::default());
        assert!(rt.state.pending_conflict.is_none());
        assert_eq!(
            std::fs::read(right.join("a.txt")).expect("read overwritten a"),
            b"src-a"
        );
        assert_eq!(
            std::fs::read(right.join("b.txt")).expect("read overwritten b"),
            b"src-b"
        );
        assert_eq!(rt.state.status_notice.as_deref(), Some("Copied 2 items"));

        // 3. Cancel mid-batch discards remaining unstarted items cleanly while keeping completed ones.
        let cancel_dst = root.join("cancel-dst");
        std::fs::create_dir(&cancel_dst).expect("create cancel dst");
        std::fs::write(cancel_dst.join("b.txt"), b"keep-existing-b").expect("write existing b");
        rt.state.right.cwd = cancel_dst.clone();
        send_key(&mut rt, Key::Command('a'), cmd);
        send_key(&mut rt, Key::Function(5), Mods::default());
        // a.txt copied, b.txt hit conflict, c.txt still queued.
        assert!(cancel_dst.join("a.txt").is_file());
        assert!(!cancel_dst.join("c.txt").exists());
        assert_eq!(
            rt.state
                .pending_conflict
                .as_ref()
                .map(|p| p.info.target_name.as_str()),
            Some("b.txt")
        );
        send_key(&mut rt, Key::Escape, Mods::default());
        assert!(rt.state.pending_conflict.is_none());
        assert_eq!(
            std::fs::read(cancel_dst.join("b.txt")).expect("read untouched b"),
            b"keep-existing-b"
        );
        assert!(!cancel_dst.join("c.txt").exists());
        assert_eq!(
            rt.state.status_notice.as_deref(),
            Some("Operation cancelled (1 item copied before cancelling)")
        );

        // 4. Safety guard: Apply to All Overwrite never self-overwrites a same-directory copy.
        rt.update(|s, tx| {
            let mut progress = BatchProgress::batch(TransferKind::Copy, 2, None);
            progress.apply_all = Some(BatchConflictAction::Overwrite);
            s.active_op = Some(ActiveOp {
                remaining: VecDeque::new(),
                progress: Some(progress),
            });
            s.finish_op_outcome(
                OpOutcome::Conflict(ConflictInfo {
                    kind: TransferKind::Copy,
                    src: left.join("a.txt"),
                    dst_dir: left.clone(),
                    target_name: "a.txt".to_owned(),
                    allow_overwrite: false,
                }),
                tx,
            );
        });
        assert!(
            rt.state
                .pending_conflict
                .as_ref()
                .is_some_and(|p| !p.info.allow_overwrite && p.progress.apply_all.is_none())
        );
    }

    #[test]
    fn context_menu_builders_set_labels_shortcuts_destructive_checkmarks_and_guards() {
        let mut state = fixture_state();
        let entry = state.left.entries[2].clone(); // Cargo.toml

        // 1. Single entry menu in normal state.
        let single = state.build_entry_context_menu(&entry);
        assert_eq!(single.find(CTX_OPEN).map(|i| i.title()), Some("Open"));
        assert_eq!(
            single.find(CTX_QUICK_LOOK).map(|i| i.title()),
            Some("Quick Look")
        );
        assert!(single.find(CTX_RENAME).is_some_and(|i| i.is_enabled()));
        assert!(
            single
                .find(CTX_COPY_CLIPBOARD)
                .and_then(|i| i.key_equivalent_shortcut())
                .is_some()
        );
        assert!(
            single
                .find(CTX_TRASH)
                .is_some_and(|i| i.is_enabled() && i.is_destructive())
        );

        // When Quick Look is open on the same path, title flips to "Close Quick Look".
        state.preview = Some(PreviewState::loading_for_entry(PaneSide::Right, &entry, 1));
        let single_ql = state.build_entry_context_menu(&entry);
        assert_eq!(
            single_ql.find(CTX_QUICK_LOOK).map(|i| i.title()),
            Some("Close Quick Look")
        );

        // Busy active_op disables mutating items in both single and batch menus.
        state.active_op = Some(ActiveOp::single());
        let busy_single = state.build_entry_context_menu(&entry);
        assert!(
            busy_single
                .find(CTX_RENAME)
                .is_some_and(|i| !i.is_enabled())
        );
        assert!(
            busy_single
                .find(CTX_COPY_OPPOSITE)
                .is_some_and(|i| !i.is_enabled())
        );
        assert!(busy_single.find(CTX_TRASH).is_some_and(|i| !i.is_enabled()));
        assert!(busy_single.find(CTX_OPEN).is_some_and(|i| i.is_enabled()));

        let busy_batch = state.build_batch_context_menu(3);
        assert_eq!(
            busy_batch.find(CTX_COPY_OPPOSITE).map(|i| i.title()),
            Some("Copy 3 Items to Opposite Pane")
        );
        assert_eq!(
            busy_batch.find(CTX_TRASH).map(|i| i.title()),
            Some("Move 3 Items to Trash")
        );
        assert!(
            busy_batch
                .find(CTX_TRASH)
                .is_some_and(|i| !i.is_enabled() && i.is_destructive())
        );
        assert!(
            busy_batch
                .find(CTX_CLEAR_SELECTION)
                .is_some_and(|i| i.is_enabled())
        );
        state.active_op = None;

        // 2. Parent `..` menu exposes only safe navigation/pane actions.
        let parent_menu = state.build_parent_context_menu(PaneSide::Left);
        assert!(parent_menu.find(CTX_OPEN_PARENT).is_some());
        assert!(parent_menu.find(CTX_NEW_FOLDER).is_some());
        assert!(parent_menu.find(CTX_REFRESH).is_some());
        assert!(parent_menu.find(CTX_RENAME).is_none());
        assert!(parent_menu.find(CTX_TRASH).is_none());
        assert!(parent_menu.find(CTX_COPY_OPPOSITE).is_none());

        // 3. Pane background menu reflects clipboard count, hidden toggle, sort submenu, and errors.
        let pane_empty = state.build_pane_context_menu(PaneSide::Left, 0);
        assert!(
            pane_empty
                .find(CTX_NEW_FOLDER)
                .is_some_and(|i| i.is_enabled())
        );
        assert!(
            pane_empty
                .find(CTX_PASTE_COPY)
                .is_some_and(|i| !i.is_enabled())
        );
        assert!(
            pane_empty
                .find(CTX_PASTE_MOVE)
                .is_some_and(|i| !i.is_enabled())
        );
        assert!(
            pane_empty
                .find(CTX_TOGGLE_HIDDEN)
                .is_some_and(|i| i.is_checked())
        );
        assert!(
            pane_empty
                .find(CTX_SORT_NAME)
                .is_some_and(|i| i.is_checked())
        );
        assert!(
            pane_empty
                .find(CTX_SORT_ASC)
                .is_some_and(|i| i.is_checked())
        );
        assert!(
            pane_empty
                .find(CTX_SORT_DESC)
                .is_some_and(|i| !i.is_checked())
        );

        let pane_clip = state.build_pane_context_menu(PaneSide::Left, 2);
        assert_eq!(
            pane_clip
                .find(CTX_PASTE_COPY)
                .map(|i| (i.title(), i.is_enabled())),
            Some(("Paste 2 Items", true))
        );
        assert_eq!(
            pane_clip
                .find(CTX_PASTE_MOVE)
                .map(|i| (i.title(), i.is_enabled())),
            Some(("Move 2 Items Here", true))
        );

        state.left.load_state = PaneLoadState::Error("Permission denied".to_owned());
        let pane_err = state.build_pane_context_menu(PaneSide::Left, 2);
        assert!(
            pane_err
                .find(CTX_NEW_FOLDER)
                .is_some_and(|i| !i.is_enabled())
        );
        assert!(
            pane_err
                .find(CTX_PASTE_COPY)
                .is_some_and(|i| !i.is_enabled())
        );
    }

    #[test]
    fn context_menu_row_selection_preservation_and_action_dispatch() {
        let (root, left, right) = temp_workspace("ctx-menu");
        std::fs::write(left.join("alpha.txt"), b"alpha").expect("write alpha");
        std::fs::write(left.join("beta.txt"), b"beta").expect("write beta");
        std::fs::write(left.join("gamma.txt"), b"gamma").expect("write gamma");
        std::fs::write(right.join("other.txt"), b"other").expect("write other");

        let mem_clip = rune::clipboard::memory();
        let mut rt = runtime_with_keys(real_dir_state(&left, &right));
        rt.use_clipboard(&mem_clip);
        let press = PointerPress { x: 120.0, y: 120.0 };

        // 1. Multi-select alpha & beta; right-clicking beta preserves multi-selection and opens batch menu.
        let _ = rt.state.left.select_index(1);
        assert!(rt.state.left.select_range_to(2));
        rt.update(|s, tx| s.open_row_context_menu(PaneSide::Left, 2, press, tx));
        rt.frame(0.0);
        assert_eq!(rt.state.left.action_targets().len(), 2);
        let menu = rt.popup_menu().expect("batch popup menu");
        assert_eq!(
            menu.find(CTX_COPY_OPPOSITE).map(|i| i.title()),
            Some("Copy 2 Items to Opposite Pane")
        );
        rt.resolve_popup(Some(CTX_COPY_OPPOSITE))
            .expect("resolve batch copy");
        rt.frame(0.0);
        assert!(right.join("alpha.txt").is_file());
        assert!(right.join("beta.txt").is_file());
        assert!(!rt.state.left.has_multi_selection());

        // 2. Right-clicking an unselected row (gamma) replaces prior multi-selection and opens single menu.
        assert!(rt.state.left.select_all());
        assert!(rt.state.left.select_range_to(2));
        rt.update(|s, tx| s.open_row_context_menu(PaneSide::Left, 3, press, tx));
        rt.frame(0.0);
        assert!(!rt.state.left.has_multi_selection());
        assert_eq!(
            rt.state.left.selected_entry().map(|e| e.name.as_str()),
            Some("gamma.txt")
        );
        assert_eq!(
            rt.popup_menu()
                .and_then(|m| m.find(CTX_RENAME))
                .map(|i| i.title()),
            Some("Rename")
        );
        rt.resolve_popup(Some(CTX_QUICK_LOOK))
            .expect("resolve quick look");
        rt.frame(0.0);
        assert_eq!(
            rt.state.preview.as_ref().map(|p| p.entry_name.as_str()),
            Some("gamma.txt")
        );
        rt.update(|s, tx| s.close_preview(tx));
        rt.frame(0.0);

        // 3. Right-clicking `..` opens safe parent menu without Trash/Rename.
        rt.update(|s, tx| s.open_row_context_menu(PaneSide::Left, 0, press, tx));
        rt.frame(0.0);
        let parent_menu = rt.popup_menu().expect("parent popup menu");
        assert!(parent_menu.find(CTX_OPEN_PARENT).is_some());
        assert!(parent_menu.find(CTX_TRASH).is_none());
        rt.resolve_popup(None).expect("dismiss parent menu");
        rt.frame(0.0);

        // 4. Pane background menu checks clipboard on demand and runs Paste + Sort By cleanly.
        let paste_dst = root.join("paste-dst");
        std::fs::create_dir(&paste_dst).expect("create paste dst");
        rt.state.right = PaneState::with_entries(
            paste_dst.clone(),
            fs::read_directory_entries(&paste_dst, SystemTime::now()).expect("read paste dst"),
            0,
        );
        // Empty clipboard -> Paste disabled.
        rt.update(|s, tx| s.open_pane_context_menu(PaneSide::Right, press, tx));
        rt.frame(0.0);
        rt.frame(0.0);
        assert!(
            rt.popup_menu()
                .and_then(|m| m.find(CTX_PASTE_COPY))
                .is_some_and(|i| !i.is_enabled())
        );
        rt.resolve_popup(Some(CTX_SORT_SIZE))
            .expect("resolve sort size");
        rt.frame(0.0);
        assert_eq!(
            rt.state.right.sort,
            SortSpec::new(SortColumn::Size, SortDirection::Descending)
        );
        assert_eq!(rt.state.left.sort, SortSpec::default());

        // Populate clipboard with 2 files -> Paste 2 Items enabled and copies into right pane.
        let clip_content = ClipboardContent::new("alpha.txt\ngamma.txt")
            .with_files([left.join("alpha.txt"), left.join("gamma.txt")]);
        rt.update(move |_, tx| tx.copy_rich(clip_content));
        rt.frame(0.0);
        rt.update(|s, tx| s.open_pane_context_menu(PaneSide::Right, press, tx));
        rt.frame(0.0);
        rt.frame(0.0);
        assert_eq!(
            rt.popup_menu()
                .and_then(|m| m.find(CTX_PASTE_COPY))
                .map(|i| (i.title(), i.is_enabled())),
            Some(("Paste 2 Items", true))
        );
        rt.resolve_popup(Some(CTX_PASTE_COPY))
            .expect("resolve paste copy");
        rt.frame(0.0);
        rt.frame(0.0);
        assert!(paste_dst.join("alpha.txt").is_file());
        assert!(paste_dst.join("gamma.txt").is_file());
    }

    #[test]
    fn history_shortcuts_navigate_independently_and_restore_selection_and_recover_errors() {
        let (root, dir_a, right_dir) = temp_workspace("history-nav");
        let dir_b = root.join("dir_b");
        let dir_c = root.join("dir_c");
        std::fs::create_dir(&dir_b).expect("create dir_b");
        std::fs::create_dir(&dir_c).expect("create dir_c");
        std::fs::write(dir_a.join("alpha.txt"), "a").expect("write alpha");
        std::fs::write(dir_a.join("beta.txt"), "b").expect("write beta");
        std::fs::write(dir_b.join("gamma.txt"), "g").expect("write gamma");
        std::fs::write(dir_c.join("delta.txt"), "d").expect("write delta");
        std::fs::write(right_dir.join("stay.txt"), "s").expect("write stay");

        let mut rt = runtime_with_keys(real_dir_state(&dir_a, &right_dir));
        // Select beta.txt (index 2) in dir_a.
        let _ = rt.state.left.select_index(2);
        assert_eq!(
            rt.state.left.selected_entry().map(|e| e.name.as_str()),
            Some("beta.txt")
        );

        // Navigate left: dir_a -> dir_b -> dir_c.
        rt.state.navigate_pane(PaneSide::Left, dir_b.clone(), None);
        let gen_b = rt.state.left.load_gen;
        let entries_b = fs::read_directory_entries(&dir_b, SystemTime::now()).expect("read b");
        assert!(
            rt.state
                .apply_load_result(PaneSide::Left, gen_b, Ok(entries_b))
        );
        let _ = rt.state.left.select_index(1); // gamma.txt

        rt.state.navigate_pane(PaneSide::Left, dir_c.clone(), None);
        let gen_c = rt.state.left.load_gen;
        let entries_c = fs::read_directory_entries(&dir_c, SystemTime::now()).expect("read c");
        assert!(
            rt.state
                .apply_load_result(PaneSide::Left, gen_c, Ok(entries_c))
        );

        assert!(rt.state.left.can_go_back());
        assert!(!rt.state.left.can_go_forward());
        assert!(!rt.state.right.can_go_back());

        // Cmd+[ goes back to dir_b and schedules gamma.txt selection.
        rt.update(|s, tx| {
            assert!(s.on_key_capture(
                &KeyEvent {
                    key: Key::Command('['),
                    mods: rune::Mods::CMD,
                },
                tx,
            ));
        });
        assert_eq!(rt.state.left.cwd, dir_b);
        assert_eq!(
            rt.state.left.pending_select_name.as_deref(),
            Some("gamma.txt")
        );
        let gen_back1 = rt.state.left.load_gen;
        let entries_b2 = fs::read_directory_entries(&dir_b, SystemTime::now()).expect("read b2");
        assert!(
            rt.state
                .apply_load_result(PaneSide::Left, gen_back1, Ok(entries_b2))
        );
        assert_eq!(
            rt.state.left.selected_entry().map(|e| e.name.as_str()),
            Some("gamma.txt")
        );
        assert!(rt.state.left.can_go_forward());

        // Cmd+[ again returns to dir_a and restores beta.txt; right pane stays untouched.
        rt.update(|s, tx| {
            assert!(s.go_back(PaneSide::Left, tx));
        });
        assert_eq!(rt.state.left.cwd, dir_a);
        assert_eq!(
            rt.state.left.pending_select_name.as_deref(),
            Some("beta.txt")
        );
        assert_eq!(rt.state.right.cwd, right_dir);
        assert!(!rt.state.left.can_go_back());

        // No-op at stack bound.
        rt.update(|s, tx| {
            assert!(!s.go_back(PaneSide::Left, tx));
        });

        // Cmd+] goes forward to dir_b.
        rt.update(|s, tx| {
            assert!(s.on_key_capture(
                &KeyEvent {
                    key: Key::Command(']'),
                    mods: rune::Mods::CMD,
                },
                tx,
            ));
        });
        assert_eq!(rt.state.left.cwd, dir_b);

        // Deleting dir_c externally and going forward surfaces non-crashing Error while Back works.
        std::fs::remove_dir_all(&dir_c).expect("remove dir_c");
        rt.update(|s, tx| {
            assert!(s.go_forward(PaneSide::Left, tx));
        });
        assert_eq!(rt.state.left.cwd, dir_c);
        let gen_missing = rt.state.left.load_gen;
        let err_res = fs::read_directory_entries(&dir_c, SystemTime::now());
        assert!(err_res.is_err());
        assert!(
            rt.state
                .apply_load_result(PaneSide::Left, gen_missing, err_res)
        );
        assert!(matches!(rt.state.left.load_state, PaneLoadState::Error(_)));
        rt.update(|s, tx| {
            assert!(s.go_back(PaneSide::Left, tx));
        });
        assert_eq!(rt.state.left.cwd, dir_b);
    }

    #[test]
    fn quick_filter_keyboard_flow_esc_priority_pane_switch_and_quick_look() {
        let (_root, left, right) = temp_workspace("quick-filter-flow");
        let sub_dir = left.join("docs_sub");
        std::fs::create_dir_all(&sub_dir).expect("create sub dir");
        std::fs::write(sub_dir.join("inside.txt"), "inside\n").expect("write inside");
        std::fs::write(left.join("alpha.rs"), "fn alpha() {}\n").expect("write alpha");
        std::fs::write(left.join("beta.rs"), "fn beta() {}\n").expect("write beta");
        std::fs::write(left.join("notes.md"), "# notes\n").expect("write notes");
        std::fs::write(right.join("other.txt"), "hello\n").expect("write other");

        let mut rt = runtime_with_keys(real_dir_state(&left, &right));
        let _ = rt.state.left.select_index(0); // `..`

        // Cmd+F opens quick filter on active pane.
        rt.update(|s, tx| {
            assert!(s.on_key_capture(
                &KeyEvent {
                    key: Key::Command('f'),
                    mods: rune::Mods::CMD,
                },
                tx,
            ));
        });
        assert!(rt.state.left.filter_open);

        // Live typing "rs" narrows entries to `..`, alpha.rs, beta.rs and jumps cursor to alpha.rs.
        rt.update(|s, tx| {
            s.left_filter_edit = TextEdit::new("rs".to_owned());
            s.update_filter_query(PaneSide::Left, tx);
        });
        let names: Vec<&str> = rt
            .state
            .left
            .entries
            .iter()
            .map(|e| e.name.as_str())
            .collect();
        assert_eq!(names, vec!["..", "alpha.rs", "beta.rs"]);
        assert_eq!(
            rt.state.left.selected_entry().map(|e| e.name.as_str()),
            Some("alpha.rs")
        );

        // Down arrow in filter input moves selection to beta.rs.
        rt.update(|s, tx| {
            assert!(s.handle_filter_input_key(
                PaneSide::Left,
                &KeyEvent {
                    key: Key::Down,
                    mods: rune::Mods::NONE,
                },
                tx,
            ));
        });
        assert_eq!(
            rt.state.left.selected_entry().map(|e| e.name.as_str()),
            Some("beta.rs")
        );

        // Shift+Return blurs focus back to the filtered list without opening beta.rs.
        rt.update(|s, tx| {
            assert!(s.handle_filter_input_key(
                PaneSide::Left,
                &KeyEvent {
                    key: Key::Enter,
                    mods: rune::Mods::SHIFT,
                },
                tx,
            ));
        });
        assert!(rt.state.left.has_active_filter());

        // Space opens Quick Look on filtered entry, Cmd+A selects only filtered real entries.
        rt.update(|s, tx| s.toggle_preview(tx));
        assert_eq!(
            rt.state.preview.as_ref().map(|p| p.entry_name.as_str()),
            Some("beta.rs")
        );
        rt.update(|s, tx| s.select_all_active(tx));
        assert_eq!(rt.state.left.action_targets().len(), 2);

        // Esc priority: 1) closes Quick Look, 2) clears multi-selection, 3) clears quick filter.
        rt.update(|s, tx| {
            assert!(s.on_key_capture(
                &KeyEvent {
                    key: Key::Escape,
                    mods: rune::Mods::NONE,
                },
                tx,
            ));
        });
        assert!(rt.state.preview.is_none());
        assert!(rt.state.left.has_multi_selection());
        assert!(rt.state.left.has_active_filter());

        rt.update(|s, tx| {
            assert!(s.on_key_capture(
                &KeyEvent {
                    key: Key::Escape,
                    mods: rune::Mods::NONE,
                },
                tx,
            ));
        });
        assert!(!rt.state.left.has_multi_selection());
        assert!(rt.state.left.has_active_filter());

        // Switching panes preserves non-empty filter on Left; opening empty filter on Right and
        // switching back auto-closes the empty filter bar on Right.
        rt.update(|s, tx| s.switch_active_pane(tx));
        assert_eq!(rt.state.active, PaneSide::Right);
        assert!(rt.state.left.has_active_filter());
        rt.update(|s, tx| {
            assert!(s.open_quick_filter(tx));
        });
        assert!(rt.state.right.filter_open);
        rt.update(|s, tx| s.switch_active_pane(tx));
        assert_eq!(rt.state.active, PaneSide::Left);
        assert!(!rt.state.right.filter_open);
        assert!(rt.state.left.has_active_filter());

        // Third Esc on Left clears the quick filter and restores all 4 real items in memory.
        rt.update(|s, tx| {
            assert!(s.on_key_capture(
                &KeyEvent {
                    key: Key::Escape,
                    mods: rune::Mods::NONE,
                },
                tx,
            ));
        });
        assert!(!rt.state.left.has_active_filter());
        assert!(!rt.state.left.filter_open);
        assert_eq!(rt.state.left.item_count(), 4);

        // Return on zero-match query blurs safely without navigating up to `..`.
        rt.update(|s, tx| {
            assert!(s.open_quick_filter(tx));
            s.left_filter_edit = TextEdit::new("zzzz-no-match".to_owned());
            s.update_filter_query(PaneSide::Left, tx);
            s.submit_quick_filter(PaneSide::Left, tx);
        });
        assert_eq!(rt.state.left.cwd, left);
        assert!(rt.state.left.has_active_filter());

        // Filtering to a folder and pressing Return enters the folder immediately in one press
        // and clears the quick filter.
        rt.update(|s, tx| {
            assert!(s.open_quick_filter(tx));
            s.left_filter_edit = TextEdit::new("docs".to_owned());
            s.update_filter_query(PaneSide::Left, tx);
            assert_eq!(
                s.left.selected_entry().map(|e| e.name.as_str()),
                Some("docs_sub")
            );
            s.submit_quick_filter(PaneSide::Left, tx);
        });
        assert_eq!(rt.state.left.cwd, sub_dir);
        assert!(!rt.state.left.has_active_filter());
        assert!(!rt.state.left.filter_open);
    }

    #[test]
    fn bookmarks_toggle_and_finder_quick_access_shortcuts() {
        let (root, left, right) = temp_workspace("bookmarks-shortcuts");
        let fake_home = root.join("home");
        let desktop = fake_home.join("Desktop");
        let documents = fake_home.join("Documents");
        let downloads = fake_home.join("Downloads");
        std::fs::create_dir_all(&desktop).expect("create desktop");
        std::fs::create_dir_all(&documents).expect("create documents");
        std::fs::create_dir_all(&downloads).expect("create downloads");

        let mut state = real_dir_state(&left, &right);
        state.home_dir = Some(fake_home.clone());
        let mut rt = runtime_with_keys(state);

        // Cmd+D adds active pane directory to bookmarks, second Cmd+D removes it (no duplicates).
        assert_key_captured(&mut rt, Key::Command('d'), Mods::CMD);
        assert_eq!(rt.state.bookmarks, vec![left]);
        assert!(rt.state.is_active_dir_bookmarked());

        assert_key_captured(&mut rt, Key::Command('d'), Mods::CMD);
        assert!(rt.state.bookmarks.is_empty());

        // Finder shortcuts jump active pane directly without affecting right pane.
        assert_key_captured(&mut rt, Key::Command('d'), Mods::CMD | Mods::SHIFT);
        assert_eq!(rt.state.left.cwd, desktop);
        assert_eq!(rt.state.right.cwd, right);

        assert_key_captured(&mut rt, Key::Command('l'), Mods::CMD | Mods::ALT);
        assert_eq!(rt.state.left.cwd, downloads);

        assert_key_captured(&mut rt, Key::Command('o'), Mods::CMD | Mods::SHIFT);
        assert_eq!(rt.state.left.cwd, documents);

        assert_key_captured(&mut rt, Key::Command('h'), Mods::CMD | Mods::SHIFT);
        assert_eq!(rt.state.left.cwd, fake_home);
    }

    #[test]
    fn is_active_dir_bookmarked_matches_symlink_alias_via_cached_canonical_paths() {
        let (root, left, right) = temp_workspace("bookmarks-symlink-cache");
        let alias = root.join("left-link");
        std::os::unix::fs::symlink(&left, &alias).expect("create symlink alias");

        let state = real_dir_state(&left, &right);
        let mut rt = runtime_with_keys(state);

        // Bookmark the real directory, then navigate to its symlink alias.
        assert_key_captured(&mut rt, Key::Command('d'), Mods::CMD);
        assert!(rt.state.is_active_dir_bookmarked());

        rt.update(|s, _tx| {
            s.navigate_pane(PaneSide::Left, alias.clone(), None);
            let gen_id = s.left.load_gen;
            let listing = fs::read_directory_listing(&alias, SystemTime::now());
            assert!(s.apply_listing_result(PaneSide::Left, gen_id, listing));
        });
        assert_eq!(rt.state.left.cwd, alias);
        assert!(rt.state.is_active_dir_bookmarked());

        // Toggling again from the symlink alias removes the matching bookmark.
        assert_key_captured(&mut rt, Key::Command('d'), Mods::CMD);
        assert!(rt.state.bookmarks.is_empty());
        assert!(!rt.state.is_active_dir_bookmarked());
    }

    #[test]
    fn bookmarks_popover_keyboard_jump_delete_and_escape() {
        let (root, left, right) = temp_workspace("bookmarks-popover-keys");
        let fake_home = root.join("home");
        let desktop = fake_home.join("Desktop");
        let proj = root.join("proj");
        std::fs::create_dir_all(&desktop).expect("create desktop");
        std::fs::create_dir_all(&proj).expect("create proj");

        let mut state = real_dir_state(&left, &right);
        state.home_dir = Some(fake_home.clone());
        state.bookmarks.push(left);
        state.bookmarks.push(proj.clone());
        let mut rt = runtime_with_keys(state);

        // Cmd+B opens Bookmarks popover; digit '2' jumps immediately to 2nd item (Desktop) and closes.
        assert_key_captured(&mut rt, Key::Command('b'), Mods::CMD);
        assert!(rt.state.bookmarks_popover.is_some());
        assert_key_captured(&mut rt, Key::Text("2".to_owned()), Mods::NONE);
        assert!(rt.state.bookmarks_popover.is_none());
        assert_eq!(rt.state.left.cwd, desktop);

        // Re-open with deterministic 2 quick access + 2 bookmarks; Down + Backspace removes first bookmark.
        rt.state.open_bookmarks_popover_with_items(vec![
            QuickAccessItem {
                kind: QuickAccessKind::Home,
                path: fake_home,
            },
            QuickAccessItem {
                kind: QuickAccessKind::Desktop,
                path: desktop,
            },
        ]);
        assert_key_captured(&mut rt, Key::Down, Mods::NONE);
        assert_key_captured(&mut rt, Key::Down, Mods::NONE);
        assert_key_captured(&mut rt, Key::Backspace, Mods::NONE);
        assert_eq!(rt.state.bookmarks, vec![proj.clone()]);
        assert_eq!(
            rt.state.bookmarks_popover.as_ref().map(|p| p.selected),
            Some(2)
        );

        // Return jumps to remaining bookmark (`proj`) and closes popover.
        assert_key_captured(&mut rt, Key::Enter, Mods::NONE);
        assert!(rt.state.bookmarks_popover.is_none());
        assert_eq!(rt.state.left.cwd, proj);

        // Escape closes without changing directories.
        rt.update(|s, tx| assert!(s.toggle_bookmarks_popover(tx)));
        assert_key_captured(&mut rt, Key::Escape, Mods::NONE);
        assert!(rt.state.bookmarks_popover.is_none());
        assert_eq!(rt.state.left.cwd, proj);
    }

    #[test]
    fn persisted_state_restores_valid_dirs_falls_back_missing_and_flushes_cleanly() {
        let (root, left, right) = temp_workspace("state-persist");
        let missing = root.join("deleted-folder");
        let state_file = root.join("app-support").join("state.conf");

        let seeded = PersistedState {
            show_hidden: false,
            preview_wrap: false,
            terminal_app: crate::terminal::TerminalPreference::default(),
            left_dir: Some(left.clone()),
            right_dir: Some(missing),
            left_sort: SortSpec::new(SortColumn::Size, SortDirection::Descending),
            right_sort: SortSpec::new(SortColumn::Modified, SortDirection::Ascending),
            window_size: Some((1340, 820)),
            bookmarks: vec![left.clone()],
        };
        state_store::save_to_path(&state_file, &seeded).expect("save seeded state");

        let loaded = state_store::load_from_path(&state_file);
        let mut rt = runtime_with_keys(AppState::from_persisted(
            right.clone(),
            Some(root.to_path_buf()),
            None,
            loaded,
            Some(state_file.clone()),
        ));

        // Valid left_dir restored; missing right_dir fell back to default_dir (`right`).
        assert_eq!(rt.state.left.cwd, left);
        assert_eq!(rt.state.right.cwd, right);
        assert!(!rt.state.show_hidden);
        assert_eq!(
            rt.state.left.sort,
            SortSpec::new(SortColumn::Size, SortDirection::Descending)
        );
        assert_eq!(
            rt.state.right.sort,
            SortSpec::new(SortColumn::Modified, SortDirection::Ascending)
        );
        assert_eq!(rt.state.window_size, Some((1340, 820)));
        assert_eq!(rt.state.bookmarks, vec![left.clone()]);

        // Toggling hidden files and computing logical window size flushes cleanly.
        rt.update(|s, tx| {
            s.toggle_show_hidden(tx);
        });
        assert_eq!(
            logical_window_size((2880, 1800), 2.0, true, false),
            None,
            "maximized geometry must not overwrite normal saved size"
        );
        rt.state.window_size = logical_window_size((2880, 1800), 2.0, false, false);
        rt.state.flush_persisted_state();

        let reloaded = state_store::load_from_path(&state_file);
        assert!(reloaded.show_hidden);
        assert_eq!(reloaded.left_dir, Some(left));
        assert_eq!(reloaded.right_dir, Some(right));
        assert_eq!(reloaded.window_size, Some((1440, 900)));
    }

    #[test]
    fn fs_watch_event_quietly_refreshes_preserves_notice_syncs_quick_look_and_defers_inline_edits()
    {
        let (_root, left, right) = temp_workspace("fs-watch-app");
        std::fs::write(left.join("alpha.txt"), "v1\n").expect("write alpha");
        std::fs::write(right.join("beta.txt"), "b1\n").expect("write beta");

        let mut rt = runtime_with_keys(real_dir_state(&left, &right));
        let _ = rt.state.left.select_index(1); // alpha.txt
        rt.state.status_notice = Some("Keep my notice".to_owned());

        // Open Quick Look on alpha.txt.
        rt.update(|s, tx| s.toggle_preview(tx));
        let prev_rev = rt.state.preview.as_ref().map(|p| p.revision);
        assert!(prev_rev.is_some());

        // External file created in left_dir; quiet FSEvents refresh updates Left, preserves notice,
        // keeps alpha.txt selected, and reloads open Quick Look.
        std::fs::write(left.join("created.txt"), "new\n").expect("write created");
        rt.update(|s, tx| {
            let _ = s.handle_fs_watch_event(true, false, tx);
        });
        assert_eq!(
            rt.state.status_notice.as_deref(),
            Some("Keep my notice"),
            "quiet watch refresh must not overwrite user status notice"
        );
        assert_eq!(rt.state.left.item_count(), 2);
        assert_eq!(
            rt.state.left.selected_entry().map(|e| e.name.as_str()),
            Some("alpha.txt")
        );
        assert_ne!(rt.state.preview.as_ref().map(|p| p.revision), prev_rev);

        // During inline rename on Left, watch refresh for Left is deferred without disrupting rename,
        // and flushes cleanly when rename cancels.
        rt.update(|s, tx| {
            assert!(s.start_rename(tx));
        });
        std::fs::write(left.join("during_rename.txt"), "x\n").expect("write during rename");
        rt.update(|s, tx| {
            let _ = s.handle_fs_watch_event(true, false, tx);
        });
        assert!(rt.state.rename.is_some());
        assert_eq!(
            rt.state.left.item_count(),
            2,
            "deferred refresh must not mutate list while renaming"
        );
        rt.update(|s, tx| s.cancel_rename(tx));
        assert!(rt.state.rename.is_none());
        assert_eq!(
            rt.state.left.item_count(),
            3,
            "deferred refresh must flush immediately once rename cancels"
        );

        // During inline path jump, watch refresh for Right is deferred and flushes on cancel.
        rt.update(|s, tx| s.open_path_jump(tx));
        std::fs::write(right.join("during_jump.txt"), "y\n").expect("write during jump");
        rt.update(|s, tx| {
            let _ = s.handle_fs_watch_event(false, true, tx);
        });
        assert!(rt.state.path_jump.is_some());
        assert_eq!(rt.state.right.item_count(), 1);
        rt.update(|s, tx| s.cancel_path_jump(tx));
        assert_eq!(rt.state.right.item_count(), 2);

        // During active conflict prompt, watch events are safely suppressed.
        rt.state.pending_conflict = Some(ConflictPrompt::single(ConflictInfo {
            kind: TransferKind::Copy,
            src: left.join("alpha.txt"),
            dst_dir: right.clone(),
            target_name: "beta.txt".to_owned(),
            allow_overwrite: true,
        }));
        std::fs::write(right.join("during_conflict.txt"), "z\n").expect("write during conflict");
        rt.update(|s, tx| {
            assert!(!s.handle_fs_watch_event(false, true, tx));
        });
        assert_eq!(rt.state.right.item_count(), 2);
    }

    #[test]
    fn dock_bookmark_opens_left_pane_preserves_right_dismisses_left_preview_and_guards_busy_missing()
     {
        let (root, left, right) = temp_workspace("dock-bookmark-open");
        let target = root.join("target-folder");
        let second_target = root.join("second-target");
        std::fs::create_dir_all(&target).expect("create target");
        std::fs::create_dir_all(&second_target).expect("create second target");
        std::fs::write(left.join("left.txt"), "left\n").expect("write left");
        std::fs::write(right.join("right.txt"), "right\n").expect("write right");
        std::fs::write(target.join("inside.txt"), "inside\n").expect("write inside");

        let mut rt = runtime_with_keys(real_dir_state(&left, &right));
        // Switch focus to Right and open Quick Look on the opposite (Left) pane.
        rt.update(|s, tx| s.switch_active_pane(tx));
        assert_eq!(rt.state.active, PaneSide::Right);
        let _ = rt.state.right.select_index(1); // right.txt
        rt.update(|s, tx| s.toggle_preview(tx));
        assert_eq!(
            rt.state.preview.as_ref().map(|p| p.target_pane),
            Some(PaneSide::Left)
        );
        rt.update(|s, tx| {
            let _ = s.open_bookmarks_popover(tx);
        });
        assert!(rt.state.bookmarks_popover.is_some());

        // Picking a Dock bookmark dismisses popover & Left Quick Look, activates Left,
        // navigates Left to `target`, and preserves Right directory and selection.
        rt.update(|s, tx| {
            assert!(s.open_dock_bookmark(target.clone(), tx));
        });
        assert_eq!(rt.state.active, PaneSide::Left);
        assert_eq!(rt.state.left.cwd, target);
        assert_eq!(rt.state.right.cwd, right);
        assert_eq!(
            rt.state.right.selected_entry().map(|e| e.name.as_str()),
            Some("right.txt")
        );
        assert!(rt.state.preview.is_none());
        assert!(rt.state.bookmarks_popover.is_none());

        // Invoking a Dock MenuItem built by `menu::build_native_menu_items_with_quick_access`
        // routes through the exact same left-pane navigation path.
        let items = crate::menu::build_native_menu_items_with_quick_access(
            rt.state.home_dir.as_deref(),
            &[],
            std::slice::from_ref(&second_target),
            &rt.state.terminal_app,
        );
        let dock_item = items
            .iter()
            .find(|i| i.item_id() == "dock-bookmark-0")
            .expect("dock bookmark item");
        rt.update(|s, tx| {
            assert!(dock_item.invoke(s, tx));
        });
        assert_eq!(rt.state.active, PaneSide::Left);
        assert_eq!(rt.state.left.cwd, second_target);
        assert_eq!(rt.state.right.cwd, right);

        // Missing folder leaves current directory intact and reports concise notice.
        let missing = root.join("does-not-exist");
        rt.update(|s, tx| {
            assert!(!s.open_dock_bookmark(missing, tx));
        });
        assert_eq!(rt.state.left.cwd, second_target);
        assert!(
            rt.state
                .status_notice
                .as_deref()
                .is_some_and(|n| n.starts_with("Folder not found:")),
            "expected missing folder notice, got {:?}",
            rt.state.status_notice
        );

        // Active background file operation defers navigation safely.
        rt.state.active_op = Some(ActiveOp::single());
        rt.update(|s, tx| {
            assert!(!s.open_dock_bookmark(target.clone(), tx));
        });
        assert_eq!(rt.state.left.cwd, second_target);
        assert_eq!(
            rt.state.status_notice.as_deref(),
            Some("File operation in progress")
        );
        rt.state.active_op = None;

        // Pending conflict prompt also defers navigation without clearing the prompt.
        rt.state.pending_conflict = Some(ConflictPrompt::single(ConflictInfo {
            kind: TransferKind::Copy,
            src: left.join("left.txt"),
            dst_dir: right,
            target_name: "right.txt".to_owned(),
            allow_overwrite: true,
        }));
        rt.update(|s, tx| {
            assert!(!s.open_dock_bookmark(target.clone(), tx));
        });
        assert_eq!(rt.state.left.cwd, second_target);
        assert!(rt.state.pending_conflict.is_some());
    }

    #[test]
    fn standby_close_and_reopen_lifecycle_flushes_state_and_refreshes_panes() {
        let (root, left, right) = temp_workspace("standby-lifecycle");
        let dock_target = root.join("dock-target");
        std::fs::create_dir_all(&dock_target).expect("create dock target");
        std::fs::write(left.join("l1.txt"), "1\n").expect("write l1");
        std::fs::write(right.join("r1.txt"), "1\n").expect("write r1");

        let state_file = root.join("state.conf");
        let mut state = real_dir_state(&left, &right);
        state.persistence_path = Some(state_file.clone());
        state.bookmarks.push(dock_target.clone());
        let mut rt = runtime_with_keys(state);

        // Closing the window enters standby and flushes persisted state.
        rt.state.handle_window_close();
        assert!(rt.state.window_closed);
        assert!(state_file.is_file());
        let saved = state_store::load_from_path(&state_file);
        assert_eq!(saved.bookmarks, vec![dock_target.clone()]);

        // Files created while closed are picked up when Dock icon reopen runs.
        std::fs::write(left.join("l2.txt"), "2\n").expect("write l2");
        std::fs::write(right.join("r2.txt"), "2\n").expect("write r2");
        rt.update(|s, tx| {
            assert!(!s.handle_window_reopen(false, tx));
        });
        assert!(!rt.state.window_closed);
        assert_eq!(rt.state.left.item_count(), 2);
        assert_eq!(rt.state.right.item_count(), 2);

        // Closing again and picking a Dock bookmark exits standby, refreshes Right,
        // and opens target in Left.
        rt.state.handle_window_close();
        assert!(rt.state.window_closed);
        std::fs::write(right.join("r3.txt"), "3\n").expect("write r3");
        rt.update(|s, tx| {
            assert!(s.open_dock_bookmark(dock_target.clone(), tx));
        });
        assert!(!rt.state.window_closed);
        assert_eq!(rt.state.active, PaneSide::Left);
        assert_eq!(rt.state.left.cwd, dock_target);
        assert_eq!(rt.state.right.item_count(), 3);

        // Closing again and invoking `reopen_window` (File -> New Window) restores both panes.
        rt.state.handle_window_close();
        assert!(rt.state.window_closed);
        std::fs::write(right.join("r4.txt"), "4\n").expect("write r4");
        rt.update(|s, tx| s.reopen_window(tx));
        assert!(!rt.state.window_closed);
        assert_eq!(rt.state.right.item_count(), 4);
    }

    #[test]
    fn preview_wrap_toggle_persists_bumps_revision_and_respects_inline_edit_and_conflict() {
        let (root, left, right) = temp_workspace("preview-wrap-toggle");
        std::fs::write(left.join("notes.md"), "long line\n").expect("write notes");
        let state_file = root.join("state.conf");

        let mut state = real_dir_state(&left, &right);
        state.persistence_path = Some(state_file.clone());
        let mut rt = runtime_with_view(state);
        assert!(rt.state.preview_wrap, "preview wrap must default to true");

        // Open Quick Look on notes.md.
        let _ = rt.state.left.select_index(1);
        rt.update(|s, tx| s.toggle_preview(tx));
        rt.frame(0.0);
        let rev_before = rt.state.preview.as_ref().expect("preview open").revision;

        // Option+Z toggles wrap off, bumps preview revision, and persists to state.conf.
        let alt_mods = Mods::ALT;
        send_key(&mut rt, Key::Text("z".into()), alt_mods);
        assert!(!rt.state.preview_wrap);
        assert_eq!(
            rt.state.preview.as_ref().expect("preview open").revision,
            rev_before + 1
        );
        assert!(!state_store::load_from_path(&state_file).preview_wrap);

        // Option+Z again toggles wrap back on and persists true.
        send_key(&mut rt, Key::Text("z".into()), alt_mods);
        assert!(rt.state.preview_wrap);
        assert!(state_store::load_from_path(&state_file).preview_wrap);

        // Pending conflict banner suppresses toggle cleanly.
        rt.state.pending_conflict = Some(ConflictPrompt::single(ConflictInfo {
            kind: TransferKind::Copy,
            src: left.join("notes.md"),
            dst_dir: right,
            target_name: "notes.md".to_owned(),
            allow_overwrite: true,
        }));
        send_key(&mut rt, Key::Text("z".into()), alt_mods);
        assert!(rt.state.preview_wrap);
        rt.state.pending_conflict = None;

        // Inline path-jump focus lets text editing retain priority over Option+Z.
        rt.update(|s, tx| s.open_path_jump(tx));
        rt.frame(0.0);
        send_key(&mut rt, Key::Text("z".into()), alt_mods);
        assert!(
            rt.state.preview_wrap,
            "Option+Z must not toggle preview wrap while an inline text field has focus"
        );
    }

    #[test]
    fn pdf_preview_paginates_clamps_discards_stale_and_respects_focus_guards() {
        let (_root, left, right) = temp_workspace("pdf-preview-pagination");
        let pdf_path = left.join("manual.pdf");
        std::fs::write(&pdf_path, build_test_pdf(3)).expect("write 3-page pdf");

        let mut rt = runtime_with_view(real_dir_state(&left, &right));

        // Select manual.pdf (index 1 after `..`) and open Quick Look.
        let _ = rt.state.left.select_index(1);
        rt.update(|s, tx| s.toggle_preview(tx));
        let outcome = preview::load_preview(&pdf_path, EntryKind::File, None, SystemTime::now());
        rt.update(|s, tx| {
            assert!(s.apply_preview_outcome(outcome, tx));
        });

        let doc = match &rt.state.preview.as_ref().expect("preview open").content {
            PreviewContent::Pdf(pdf) => {
                assert_eq!(pdf.page_count, 3);
                assert_eq!(pdf.page_index, 0);
                let img = pdf.image.as_ref().expect("page 0 image");
                wait_for_image_ready(img);
                pdf.doc.clone().expect("pdf doc handle")
            }
            other => panic!("expected Pdf preview, got {other:?}"),
        };
        assert!(
            rt.state
                .preview
                .as_ref()
                .expect("preview")
                .subtitle()
                .contains("3 pages")
        );

        // Poll settles page 0 to Ready, and a subsequent poll returns false (0 idle redraws).
        let _ = rt.state.poll_image_readiness();
        assert!(matches!(
            &rt.state.preview.as_ref().expect("preview").content,
            PreviewContent::Pdf(pdf) if matches!(pdf.status, PdfPageStatus::Ready(_))
        ));
        assert!(!rt.state.poll_image_readiness());

        // Left arrow at page 0 clamps cleanly without changing page_index.
        send_key(&mut rt, Key::Left, Mods::default());
        assert!(matches!(
            &rt.state.preview.as_ref().expect("preview").content,
            PreviewContent::Pdf(pdf) if pdf.page_index == 0
        ));

        // Right arrow steps to page 1 and drops previous page image while loading.
        send_key(&mut rt, Key::Right, Mods::default());
        assert!(matches!(
            &rt.state.preview.as_ref().expect("preview").content,
            PreviewContent::Pdf(pdf) if pdf.page_index == 1 && pdf.status == PdfPageStatus::Loading && pdf.image.is_none()
        ));

        // Stale page outcomes (wrong page index or wrong path) are discarded.
        let stale_index = preview::rasterize_pdf_page(pdf_path.clone(), &doc, 0);
        let stale_path = preview::rasterize_pdf_page(left.join("other.pdf"), &doc, 1);
        rt.update(|s, tx| {
            assert!(!s.apply_pdf_page_outcome(stale_index, tx));
            assert!(!s.apply_pdf_page_outcome(stale_path, tx));
        });

        // Matching page 1 outcome applies cleanly and settles.
        let fresh_page1 = preview::rasterize_pdf_page(pdf_path, &doc, 1);
        rt.update(|s, tx| {
            assert!(s.apply_pdf_page_outcome(fresh_page1, tx));
        });
        if let PreviewContent::Pdf(pdf) = &rt.state.preview.as_ref().expect("preview").content {
            wait_for_image_ready(pdf.image.as_ref().expect("page 1 image"));
        }
        let _ = rt.state.poll_image_readiness();
        assert!(matches!(
            &rt.state.preview.as_ref().expect("preview").content,
            PreviewContent::Pdf(pdf) if matches!(pdf.status, PdfPageStatus::Ready(_))
        ));
        assert!(!rt.state.poll_image_readiness());

        // Inline text focus prevents ArrowLeft/ArrowRight from turning PDF pages.
        rt.update(|s, tx| s.open_path_jump(tx));
        rt.frame(0.0);
        send_key(&mut rt, Key::Right, Mods::default());
        assert!(matches!(
            &rt.state.preview.as_ref().expect("preview").content,
            PreviewContent::Pdf(pdf) if pdf.page_index == 1
        ));
        rt.update(|s, tx| s.cancel_path_jump(tx));
        rt.frame(0.0);

        // Bookmarks popover also shields ArrowRight from turning PDF pages.
        rt.update(|s, tx| {
            let _ = s.toggle_bookmarks_popover(tx);
        });
        send_key(&mut rt, Key::Right, Mods::default());
        assert!(matches!(
            &rt.state.preview.as_ref().expect("preview").content,
            PreviewContent::Pdf(pdf) if pdf.page_index == 1
        ));
        rt.state.close_bookmarks_popover();

        // Step to last page (2) and confirm upper clamp.
        send_key(&mut rt, Key::Right, Mods::default());
        send_key(&mut rt, Key::Right, Mods::default());
        assert!(matches!(
            &rt.state.preview.as_ref().expect("preview").content,
            PreviewContent::Pdf(pdf) if pdf.page_index == 2
        ));

        // Closing Quick Look releases the PDF preview payload.
        rt.update(|s, tx| s.close_preview(tx));
        assert!(rt.state.preview.is_none());
    }

    #[test]
    fn mermaid_preview_toggles_rendered_and_lazy_source_modes() {
        let (_root, left, right) = temp_workspace("mermaid-app");
        let mmd_path = left.join("diagram.mmd");
        std::fs::write(&mmd_path, "flowchart LR\n  A --> B\n").expect("write mmd");

        let mut rt = runtime_with_keys(real_dir_state(&left, &right));
        let mmd_idx = entry_index(&rt.state.left, "diagram.mmd");
        let _ = rt.state.left.select_index(mmd_idx);
        rt.update(|s, tx| s.toggle_preview(tx));
        let mmd_outcome =
            preview::load_preview(&mmd_path, EntryKind::File, None, SystemTime::now());
        rt.update(|s, tx| assert!(s.apply_preview_outcome(mmd_outcome, tx)));
        assert!(matches!(
            &rt.state.preview.as_ref().expect("preview").content,
            PreviewContent::Mermaid(m) if m.mode == MermaidViewMode::Rendered && m.source_cache.is_none()
        ));

        rt.update(|s, tx| s.toggle_mermaid_view_mode(tx));
        assert!(matches!(
            &rt.state.preview.as_ref().expect("preview").content,
            PreviewContent::Mermaid(m) if m.mode == MermaidViewMode::Source && m.source_cache.is_some()
        ));

        rt.update(|s, tx| s.toggle_mermaid_view_mode(tx));
        assert!(matches!(
            &rt.state.preview.as_ref().expect("preview").content,
            PreviewContent::Mermaid(m) if m.mode == MermaidViewMode::Rendered
        ));
    }

    #[test]
    fn diff_and_ansi_log_previews_sync_wrap_toggle_mode_and_clear_buffers() {
        let (_root, left, right) = temp_workspace("diff-ansi-app");
        let diff_path = left.join("fix.diff");
        let log_path = left.join("build.log");
        std::fs::write(
            &diff_path,
            concat!(
                "diff --git a/src/a.rs b/src/a.rs\n",
                "--- a/src/a.rs\n",
                "+++ b/src/a.rs\n",
                "@@ -1,2 +1,3 @@\n",
                " fn a() {\n",
                "-    old();\n",
                "+    new1();\n",
                "+    new2();\n",
                " }\n",
            ),
        )
        .expect("write diff");
        std::fs::write(&log_path, "\x1b[32mPASS\x1b[0m a\n\x1b[31mFAIL\x1b[0m b\n")
            .expect("write log");

        let mut rt = runtime_with_keys(real_dir_state(&left, &right));

        // 1. Diff: applies files into diff_preview_state, toggles Unified <-> Split, syncs Wrap.
        let diff_idx = entry_index(&rt.state.left, "fix.diff");
        let _ = rt.state.left.select_index(diff_idx);
        rt.update(|s, tx| s.toggle_preview(tx));
        let diff_outcome =
            preview::load_preview(&diff_path, EntryKind::File, None, SystemTime::now());
        rt.update(|s, tx| assert!(s.apply_preview_outcome(diff_outcome, tx)));
        assert_eq!(rt.state.diff_preview_state.files().len(), 1);
        assert_eq!(rt.state.diff_preview_state.mode(), DiffMode::Unified);
        assert!(rt.state.diff_preview_state.wrap());
        assert!(
            rt.state
                .preview
                .as_ref()
                .expect("preview")
                .subtitle()
                .contains("1 file • +2 −1")
        );

        rt.update(|s, tx| s.toggle_diff_view_mode(tx));
        assert_eq!(rt.state.diff_preview_state.mode(), DiffMode::Split);
        assert!(matches!(
            &rt.state.preview.as_ref().expect("preview").content,
            PreviewContent::Diff(d) if d.mode == DiffMode::Split
        ));

        rt.update(|s, tx| s.toggle_preview_wrap(tx));
        assert!(!rt.state.preview_wrap);
        assert!(!rt.state.diff_preview_state.wrap());

        // 2. Switching to ANSI log clears stale diff_preview_state and populates ansi_log_state.
        let log_idx = entry_index(&rt.state.left, "build.log");
        let _ = rt.state.left.select_index(log_idx);
        rt.update(|s, tx| s.refresh_preview_for_active(tx));
        assert!(
            rt.state.diff_preview_state.files().is_empty(),
            "refresh_preview_for_active must clear stale DiffState"
        );
        let log_outcome =
            preview::load_preview(&log_path, EntryKind::File, None, SystemTime::now());
        rt.update(|s, tx| assert!(s.apply_preview_outcome(log_outcome, tx)));
        assert_eq!(rt.state.ansi_log_state.line_count(), 2);
        assert!(matches!(
            &rt.state.preview.as_ref().expect("preview").content,
            PreviewContent::AnsiLog(_)
        ));

        // 3. Closing Quick Look clears both buffers cleanly.
        rt.update(|s, tx| s.close_preview(tx));
        assert!(rt.state.preview.is_none());
        assert!(rt.state.ansi_log_state.is_empty());
        assert!(rt.state.diff_preview_state.files().is_empty());
    }

    #[test]
    fn media_preview_lifecycle_controls_polling_and_keyboard_guards() {
        let (_root, left, right) = temp_workspace("media-preview");
        let wav_path = left.join("track.wav");
        // 10-second 8 kHz mono PCM WAV (160 KB) for deterministic real AVFoundation probing/playback.
        std::fs::write(&wav_path, preview::synth_pcm_wav_bytes(8_000, 80_000))
            .expect("write test wav");

        let mut rt = runtime_with_view(real_dir_state(&left, &right));
        let wav_idx = entry_index(&rt.state.left, "track.wav");
        let _ = rt.state.left.select_index(wav_idx);

        // Open Quick Look and apply off-thread probe outcome synchronously without racing
        // the debounced background preview loader.
        rt.update(|s, tx| {
            s.toggle_preview(tx);
            s.preview_loader.cancel();
            let _ = s.preview_loader.take();
        });
        let outcome = preview::load_preview(&wav_path, EntryKind::File, None, SystemTime::now());
        rt.update(|s, tx| {
            assert!(s.apply_preview_outcome(outcome, tx));
        });
        rt.frame(0.0);

        // Starts paused (zero autoplay) and unmuted for audio.
        assert!(rt.state.has_media_preview());
        let cloned_player = match &rt.state.preview.as_ref().expect("preview").content {
            PreviewContent::Media(media) => {
                assert_eq!(media.kind, MediaKind::Audio);
                assert!(!media.is_playing(), "media preview must start paused");
                assert!(!media.is_muted(), "audio preview must start unmuted");
                media.player.clone().expect("live player")
            }
            other => panic!("expected Media preview, got {other:?}"),
        };

        // Wait for AVFoundation's initial Loading -> Ready transition, absorb that one-time
        // observation, and confirm subsequent paused polls produce zero state changes.
        let ready_deadline = Instant::now() + Duration::from_secs(2);
        while matches!(cloned_player.state(), PlayerState::Loading)
            && Instant::now() < ready_deadline
        {
            std::thread::yield_now();
        }
        rt.update(|s, tx| {
            let _ = s.poll(0.0, tx);
            assert!(!s.poll(0.0, tx));
        });

        // Shift+Space toggles Play and Pause without closing Quick Look.
        let shift_mods = Mods {
            shift: true,
            ..Default::default()
        };
        send_key(&mut rt, Key::Text(" ".into()), shift_mods);
        assert!(rt.state.preview.is_some());
        assert!(cloned_player.is_playing());
        send_key(&mut rt, Key::Text(" ".into()), shift_mods);
        assert!(!cloned_player.is_playing());

        // Unmodified ArrowRight / ArrowLeft seek ±5s and clamp at [0, duration].
        send_key(&mut rt, Key::Right, Mods::default());
        assert!((cloned_player.time() - 5.0).abs() < 0.25);
        send_key(&mut rt, Key::Right, Mods::default());
        send_key(&mut rt, Key::Right, Mods::default());
        let dur = cloned_player.duration().unwrap_or(10.0);
        assert!((cloned_player.time() - dur).abs() < 0.25);
        send_key(&mut rt, Key::Left, Mods::default());
        assert!((cloned_player.time() - (dur - 5.0)).abs() < 0.25);
        send_key(&mut rt, Key::Left, Mods::default());
        send_key(&mut rt, Key::Left, Mods::default());
        assert!(cloned_player.time() <= 0.1);

        // Scrub drag (done=false) tracks scrub_target; commit (done=true) clears it and seeks.
        rt.update(|s, tx| {
            assert!(s.media_scrub(3.2, false, tx));
        });
        assert!(matches!(
            &rt.state.preview.as_ref().expect("preview").content,
            PreviewContent::Media(m) if m.scrub_target == Some(3.2)
        ));
        rt.update(|s, tx| {
            assert!(s.media_scrub(3.2, true, tx));
        });
        assert!(matches!(
            &rt.state.preview.as_ref().expect("preview").content,
            PreviewContent::Media(m) if m.scrub_target.is_none()
        ));
        assert!((cloned_player.time() - 3.2).abs() < 0.25);

        // Mute toggles audio output cleanly.
        rt.update(|s, tx| {
            assert!(s.media_toggle_mute(tx));
        });
        assert!(cloned_player.muted());
        rt.update(|s, tx| {
            assert!(s.media_toggle_mute(tx));
        });
        assert!(!cloned_player.muted());

        // Inline editor focus guards ArrowRight and Shift+Space from hijacking text input.
        rt.update(|s, tx| s.open_path_jump(tx));
        rt.frame(0.0);
        let time_before_guard = cloned_player.time();
        send_key(&mut rt, Key::Right, Mods::default());
        send_key(&mut rt, Key::Text(" ".into()), shift_mods);
        assert!(!cloned_player.is_playing());
        assert!((cloned_player.time() - time_before_guard).abs() < 0.1);
        rt.update(|s, tx| s.cancel_path_jump(tx));
        rt.frame(0.0);

        // Bookmarks popover guards ArrowRight and Shift+Space.
        rt.update(|s, tx| {
            let _ = s.toggle_bookmarks_popover(tx);
        });
        send_key(&mut rt, Key::Right, Mods::default());
        send_key(&mut rt, Key::Text(" ".into()), shift_mods);
        assert!(!cloned_player.is_playing());
        assert!((cloned_player.time() - time_before_guard).abs() < 0.1);
        rt.state.close_bookmarks_popover();

        // Start playback, then press unmodified Space -> closes Quick Look and pauses player immediately.
        send_key(&mut rt, Key::Text(" ".into()), shift_mods);
        assert!(cloned_player.is_playing());
        send_key(&mut rt, Key::Text(" ".into()), Mods::default());
        assert!(rt.state.preview.is_none());
        assert!(
            !cloned_player.is_playing(),
            "closing Quick Look must immediately pause the active Player"
        );
    }

    #[test]
    fn drag_transfer_kind_and_destination_validation_follow_finder_rules() {
        let none = Mods::default();
        let alt = Mods {
            alt: true,
            ..Mods::default()
        };
        let cmd = Mods {
            cmd: true,
            ..Mods::default()
        };
        let alt_cmd = Mods {
            alt: true,
            cmd: true,
            ..Mods::default()
        };

        // Finder volume defaults: same volume -> Move, cross volume -> Copy, unknown -> Move.
        assert_eq!(
            resolve_drag_transfer_kind(Some(1), Some(1), none),
            TransferKind::Move
        );
        assert_eq!(
            resolve_drag_transfer_kind(Some(1), Some(2), none),
            TransferKind::Copy
        );
        assert_eq!(
            resolve_drag_transfer_kind(None, Some(2), none),
            TransferKind::Move
        );
        assert_eq!(
            resolve_drag_transfer_kind(Some(1), None, none),
            TransferKind::Move
        );

        // Option forces Copy everywhere, including when combined with Command for safety.
        assert_eq!(
            resolve_drag_transfer_kind(Some(1), Some(1), alt),
            TransferKind::Copy
        );
        assert_eq!(
            resolve_drag_transfer_kind(Some(1), Some(2), alt),
            TransferKind::Copy
        );
        assert_eq!(
            resolve_drag_transfer_kind(Some(1), Some(1), alt_cmd),
            TransferKind::Copy
        );
        assert_eq!(
            resolve_drag_transfer_kind(Some(1), Some(2), alt_cmd),
            TransferKind::Copy
        );

        // Command alone forces Move even across volumes.
        assert_eq!(
            resolve_drag_transfer_kind(Some(1), Some(2), cmd),
            TransferKind::Move
        );
        assert_eq!(
            resolve_drag_transfer_kind(Some(1), Some(1), cmd),
            TransferKind::Move
        );

        // Destination validation guards.
        assert!(!is_valid_drop_destination(&[], Path::new("/dst")));
        assert!(is_valid_drop_destination(
            &[PathBuf::from("/left/a.txt")],
            Path::new("/right")
        ));
        assert!(is_valid_drop_destination(
            &[PathBuf::from("/left/a.txt")],
            Path::new("/left/sub")
        ));
        assert!(is_valid_drop_destination(
            &[PathBuf::from("/left/sub/a.txt")],
            Path::new("/left")
        ));

        // Same-directory drop is always rejected.
        assert!(!is_valid_drop_destination(
            &[PathBuf::from("/left/a.txt")],
            Path::new("/left")
        ));

        // Self-drop and descendant-drop are rejected; sibling with shared name prefix is allowed.
        assert!(!is_valid_drop_destination(
            &[PathBuf::from("/left/dir")],
            Path::new("/left/dir")
        ));
        assert!(!is_valid_drop_destination(
            &[PathBuf::from("/left/dir")],
            Path::new("/left/dir/nested")
        ));
        assert!(is_valid_drop_destination(
            &[PathBuf::from("/left/dir")],
            Path::new("/left/dir2")
        ));

        // Batch containing any invalid member rejects the destination.
        assert!(!is_valid_drop_destination(
            &[PathBuf::from("/left/a.txt"), PathBuf::from("/left/dir")],
            Path::new("/left/dir/sub")
        ));
    }

    #[test]
    fn drag_lifecycle_selection_guards_single_batch_drop_and_conflict_handoff() {
        let (_root, left, right) = temp_workspace("drag-lifecycle");
        let left_sub = left.join("sub");
        std::fs::create_dir(&left_sub).expect("create left sub");
        std::fs::write(left.join("alpha.txt"), b"alpha").expect("write alpha");
        std::fs::write(left.join("beta.txt"), b"beta").expect("write beta");
        std::fs::write(left.join("gamma.txt"), b"gamma").expect("write gamma");
        std::fs::write(right.join("other.txt"), b"other").expect("write other");

        let mut rt = runtime_with_keys(real_dir_state(&left, &right));

        // 1. Parent row `..` (index 0) cannot start a drag.
        assert!(rt.state.build_row_drag_payload(PaneSide::Left, 0).is_none());

        // 2. Dragging an unselected row from the inactive Right pane builds a single-item payload
        //    and activates Right pane on begin_file_drag.
        let right_idx = rt
            .state
            .right
            .entries
            .iter()
            .position(|e| e.name == "other.txt")
            .expect("other.txt index");
        let right_payload = rt
            .state
            .build_row_drag_payload(PaneSide::Right, right_idx)
            .expect("right payload");
        assert_eq!(right_payload.items.len(), 1);
        assert_eq!(right_payload.items[0].name, "other.txt");
        let rev_before = rt.state.right.revision;
        rt.update(|s, tx| {
            s.begin_file_drag(PaneSide::Right, right_idx, &right_payload, tx);
        });
        assert_eq!(rt.state.active, PaneSide::Right);
        assert!(
            rt.state
                .is_path_dragged(PaneSide::Right, &right.join("other.txt"))
        );
        assert!(rt.state.right.revision > rev_before);

        // Cancel clears active_drag and bumps revision.
        let rev_during = rt.state.right.revision;
        rt.state.end_file_drag(PayloadDragOutcome::Escaped);
        assert!(rt.state.active_drag.is_none());
        assert!(
            !rt.state
                .is_path_dragged(PaneSide::Right, &right.join("other.txt"))
        );
        assert!(rt.state.right.revision > rev_during);

        // 3. Multi-selection drag: select alpha.txt + beta.txt in Left pane.
        rt.state.set_active_pane(PaneSide::Left);
        let alpha_idx = rt
            .state
            .left
            .entries
            .iter()
            .position(|e| e.name == "alpha.txt")
            .expect("alpha idx");
        let beta_idx = rt
            .state
            .left
            .entries
            .iter()
            .position(|e| e.name == "beta.txt")
            .expect("beta idx");
        let gamma_idx = rt
            .state
            .left
            .entries
            .iter()
            .position(|e| e.name == "gamma.txt")
            .expect("gamma idx");

        rt.update(|s, tx| {
            s.click_row(PaneSide::Left, alpha_idx, Instant::now(), tx);
            s.cmd_click_row(PaneSide::Left, beta_idx, tx);
        });
        assert_eq!(rt.state.left.action_targets().len(), 2);

        // Dragging beta (part of multi-selection) carries BOTH alpha and beta in display order.
        let batch_payload = rt
            .state
            .build_row_drag_payload(PaneSide::Left, beta_idx)
            .expect("batch payload");
        let batch_names: Vec<&str> = batch_payload
            .items
            .iter()
            .map(|i| i.name.as_str())
            .collect();
        assert_eq!(batch_names, vec!["alpha.txt", "beta.txt"]);

        // Dragging gamma (NOT in multi-selection) carries only gamma and collapses selection on begin.
        let gamma_payload = rt
            .state
            .build_row_drag_payload(PaneSide::Left, gamma_idx)
            .expect("gamma payload");
        assert_eq!(gamma_payload.items.len(), 1);
        assert_eq!(gamma_payload.items[0].name, "gamma.txt");
        rt.update(|s, tx| {
            s.begin_file_drag(PaneSide::Left, gamma_idx, &gamma_payload, tx);
        });
        assert!(!rt.state.left.has_multi_selection());
        assert_eq!(rt.state.left.selected, gamma_idx);

        // Drop gamma into same-pane subfolder `sub/` (same volume -> Move).
        let sub_idx = rt
            .state
            .left
            .entries
            .iter()
            .position(|e| e.name == "sub")
            .expect("sub idx");
        let sub_target = DropTarget::DirectoryRow {
            side: PaneSide::Left,
            index: sub_idx,
            path: left_sub.clone(),
        };
        assert!(
            rt.state
                .accepts_file_drop_target(&gamma_payload, &sub_target)
        );
        // Same pane background is rejected even for valid files.
        assert!(
            !rt.state
                .accepts_file_drop_target(&gamma_payload, &DropTarget::Pane(PaneSide::Left))
        );
        let left_dev = rt.state.left.dev_id;
        rt.update(|s, tx| {
            s.handle_file_drop(&gamma_payload, &sub_target, &left_sub, left_dev, tx);
        });
        assert!(rt.state.active_drag.is_none());
        assert!(!left.join("gamma.txt").exists());
        assert!(left_sub.join("gamma.txt").is_file());
        assert_eq!(
            rt.state.status_notice.as_deref(),
            Some("Moved \"gamma.txt\"")
        );

        // 4. Busy/popover/inline-editor guards block drag initiation.
        rt.update(|s, tx| s.open_path_jump(tx));
        assert!(
            rt.state
                .build_row_drag_payload(PaneSide::Left, alpha_idx)
                .is_none()
        );
        rt.update(|s, tx| s.cancel_path_jump(tx));

        rt.update(|s, tx| {
            let _ = s.toggle_bookmarks_popover(tx);
        });
        assert!(
            rt.state
                .build_row_drag_payload(PaneSide::Left, alpha_idx)
                .is_none()
        );
        rt.state.close_bookmarks_popover();

        // 5. Batch drop with destination conflict triggers existing inline conflict banner.
        std::fs::write(right.join("alpha.txt"), b"existing").expect("write conflict");
        rt.update(|s, tx| {
            let ok = s.enqueue_dropped_transfer(
                vec![left.join("alpha.txt"), left.join("beta.txt")],
                &right,
                TransferKind::Copy,
                Some(PaneSide::Left),
                tx,
            );
            assert!(ok);
        });
        assert!(rt.state.pending_conflict.is_some());
        // While conflict banner is open, starting another drag is suppressed.
        assert!(
            rt.state
                .build_row_drag_payload(PaneSide::Left, alpha_idx)
                .is_none()
        );

        // Resolve conflict with Keep Both -> copies alpha (auto-renamed) and beta cleanly.
        rt.update(|s, tx| {
            s.resolve_conflict(ConflictResolution::KeepBoth, tx);
        });
        assert!(rt.state.pending_conflict.is_none());
        assert!(right.join("alpha 2.txt").is_file());
        assert!(right.join("beta.txt").is_file());
        assert!(left.join("alpha.txt").is_file());
        assert!(left.join("beta.txt").is_file());
        assert_eq!(rt.state.status_notice.as_deref(), Some("Copied 2 items"));
    }

    #[test]
    fn is_ephemeral_external_drop_detects_promises_images_and_staged_paths() {
        assert!(!is_ephemeral_external_drop(&[]));
        assert!(is_ephemeral_external_drop(&[PathBuf::from("File.png")]));
        assert!(is_ephemeral_external_drop(&[PathBuf::from("Image.png")]));
        assert!(is_ephemeral_external_drop(&[std::env::temp_dir()
            .join("rune-drops")
            .join("123-0")
            .join("Image.png")]));
        assert!(is_ephemeral_external_drop(&[PathBuf::from(
            "/private/var/folders/ab/cd/T/rune-drops/123-0/Shot.png"
        )]));
        assert!(is_ephemeral_external_drop(&[PathBuf::from(
            "/var/folders/ab/cd/T/TemporaryItems/NSIRD_screencaptureui_1/.Screenshot.png"
        )]));
        assert!(is_ephemeral_external_drop(&[PathBuf::from(
            "/Users/alice/Library/Containers/com.apple.mail/Data/tmp/photo.jpg"
        )]));
        assert!(is_ephemeral_external_drop(&[
            PathBuf::from("/Users/alice/Desktop/real.txt"),
            PathBuf::from("File.png"),
        ]));

        assert!(!is_ephemeral_external_drop(&[PathBuf::from(
            "/Users/alice/Desktop/photo.png"
        )]));
        assert!(!is_ephemeral_external_drop(&[PathBuf::from(
            "/Users/alice/Desktop/rune-drops"
        )]));
        assert!(!is_ephemeral_external_drop(&[PathBuf::from(
            "/Users/alice/Desktop/TemporaryItems.txt"
        )]));
        assert!(!is_ephemeral_external_drop(&[PathBuf::from(
            "/Volumes/Work/clip.mov"
        )]));
    }

    #[test]
    fn resolve_external_drag_transfer_kind_follows_finder_rules_and_clamps_safely() {
        let copy_move = DragOperations::COPY | DragOperations::MOVE;
        let copy_only = DragOperations::COPY;
        let move_only = DragOperations::MOVE;
        let link_only = DragOperations::LINK;
        let alt = Mods {
            alt: true,
            ..Mods::NONE
        };
        let cmd = Mods {
            cmd: true,
            ..Mods::NONE
        };
        let alt_cmd = Mods {
            alt: true,
            cmd: true,
            ..Mods::NONE
        };

        // Same-volume default -> Move; cross-volume default -> Copy.
        assert_eq!(
            resolve_external_drag_transfer_kind(Some(1), Some(1), Mods::NONE, copy_move, false),
            Some(TransferKind::Move)
        );
        assert_eq!(
            resolve_external_drag_transfer_kind(Some(1), Some(2), Mods::NONE, copy_move, false),
            Some(TransferKind::Copy)
        );
        // Pending or unknown source/destination dev_id fails safe to Copy.
        assert_eq!(
            resolve_external_drag_transfer_kind(None, Some(1), Mods::NONE, copy_move, false),
            Some(TransferKind::Copy)
        );
        assert_eq!(
            resolve_external_drag_transfer_kind(Some(1), None, Mods::NONE, copy_move, false),
            Some(TransferKind::Copy)
        );
        // ⌥ Option forces Copy even on same volume; ⌥+⌘ resolves safely to Copy.
        assert_eq!(
            resolve_external_drag_transfer_kind(Some(1), Some(1), alt, copy_move, false),
            Some(TransferKind::Copy)
        );
        assert_eq!(
            resolve_external_drag_transfer_kind(Some(1), Some(2), alt_cmd, copy_move, false),
            Some(TransferKind::Copy)
        );
        // ⌘ Command forces Move even across volumes (or while dev_id is pending).
        assert_eq!(
            resolve_external_drag_transfer_kind(Some(1), Some(2), cmd, copy_move, false),
            Some(TransferKind::Move)
        );
        assert_eq!(
            resolve_external_drag_transfer_kind(None, Some(2), cmd, copy_move, false),
            Some(TransferKind::Move)
        );
        // Source-allowed clamping: Copy-only source cannot Move even on same volume or with ⌘.
        assert_eq!(
            resolve_external_drag_transfer_kind(Some(1), Some(1), Mods::NONE, copy_only, false),
            Some(TransferKind::Copy)
        );
        assert_eq!(
            resolve_external_drag_transfer_kind(Some(1), Some(2), cmd, copy_only, false),
            Some(TransferKind::Copy)
        );
        // Move-only source refuses Copy requests and cross-volume defaults, accepts Move.
        assert_eq!(
            resolve_external_drag_transfer_kind(Some(1), Some(1), Mods::NONE, move_only, false),
            Some(TransferKind::Move)
        );
        assert_eq!(
            resolve_external_drag_transfer_kind(Some(1), Some(1), alt, move_only, false),
            None
        );
        assert_eq!(
            resolve_external_drag_transfer_kind(Some(1), Some(2), Mods::NONE, move_only, false),
            None
        );
        // Link-only source refuses both Move and Copy.
        assert_eq!(
            resolve_external_drag_transfer_kind(Some(1), Some(1), Mods::NONE, link_only, false),
            None
        );
        // Ephemeral drops ALWAYS resolve to Copy (if allowed), never Move even on same volume or ⌘.
        assert_eq!(
            resolve_external_drag_transfer_kind(Some(1), Some(1), Mods::NONE, copy_move, true),
            Some(TransferKind::Copy)
        );
        assert_eq!(
            resolve_external_drag_transfer_kind(Some(1), Some(1), cmd, copy_move, true),
            Some(TransferKind::Copy)
        );
        assert_eq!(
            resolve_external_drag_transfer_kind(Some(1), Some(1), Mods::NONE, move_only, true),
            None
        );
    }

    #[test]
    fn is_valid_external_drop_destination_guards_same_parent_move_and_self_or_descendant() {
        let dir = PathBuf::from("/tmp/ext-folder");
        let file_in_dir = dir.join("note.txt");
        let child_dir = dir.join("nested");
        let external_file = PathBuf::from("/tmp/elsewhere/photo.png");

        assert!(!is_valid_external_drop_destination(
            &[],
            &dir,
            TransferKind::Copy
        ));
        assert!(!is_valid_external_drop_destination(
            &[],
            &dir,
            TransferKind::Move
        ));
        assert!(is_valid_external_drop_destination(
            std::slice::from_ref(&external_file),
            &dir,
            TransferKind::Copy
        ));
        assert!(is_valid_external_drop_destination(
            std::slice::from_ref(&external_file),
            &dir,
            TransferKind::Move
        ));
        // Same-parent drop is refused for Move (Finder no-op) and allowed for Copy (conflict flow).
        assert!(!is_valid_external_drop_destination(
            std::slice::from_ref(&file_in_dir),
            &dir,
            TransferKind::Move
        ));
        assert!(is_valid_external_drop_destination(
            std::slice::from_ref(&file_in_dir),
            &dir,
            TransferKind::Copy
        ));
        // Self and descendant directory drops remain forbidden for both Move and Copy.
        for kind in [TransferKind::Move, TransferKind::Copy] {
            assert!(!is_valid_external_drop_destination(
                std::slice::from_ref(&dir),
                &dir,
                kind
            ));
            assert!(!is_valid_external_drop_destination(
                std::slice::from_ref(&dir),
                &child_dir,
                kind
            ));
            assert!(!is_valid_external_drop_destination(
                &[external_file.clone(), dir.clone()],
                &child_dir,
                kind
            ));
        }
    }

    #[test]
    fn external_drop_target_guards_hover_and_async_dev_id_probe() {
        let (_root, left, right) = temp_workspace("ext-val");
        let left_sub = left.join("sub");
        std::fs::create_dir_all(&left_sub).expect("create left/sub");
        std::fs::write(left.join("a.txt"), b"a").expect("write a");
        std::fs::write(right.join("b.txt"), b"b").expect("write b");

        let mut rt = runtime_with_keys(real_dir_state(&left, &right));
        rt.state.left.dev_id = Some(42);
        rt.state.right.dev_id = Some(99);
        let ext = vec![PathBuf::from("/tmp/elsewhere/photo.png")];
        assert!(
            rt.state
                .accepts_external_drop_target(&ext, &DropTarget::Pane(PaneSide::Left))
        );
        assert!(
            rt.state
                .accepts_external_drop_target(&ext, &DropTarget::Pane(PaneSide::Right))
        );

        // Quick Look on Right pane rejects drops on Right while Left remains valid.
        let ql_entry = rt.state.left.entries[1].clone();
        rt.state.preview = Some(PreviewState::loading_for_entry(
            PaneSide::Right,
            &ql_entry,
            1,
        ));
        assert!(
            !rt.state
                .accepts_external_drop_target(&ext, &DropTarget::Pane(PaneSide::Right))
        );
        assert!(
            rt.state
                .accepts_external_drop_target(&ext, &DropTarget::Pane(PaneSide::Left))
        );
        rt.state.preview = None;

        // Unready/error pane rejects drops.
        rt.state.right.load_state = PaneLoadState::Error("denied".to_owned());
        assert!(
            !rt.state
                .accepts_external_drop_target(&ext, &DropTarget::Pane(PaneSide::Right))
        );
        rt.state.right.load_state = PaneLoadState::Ready;

        // Inline editors and popovers suppress external drops.
        rt.update(|s, tx| s.open_path_jump(tx));
        assert!(
            !rt.state
                .accepts_external_drop_target(&ext, &DropTarget::Pane(PaneSide::Left))
        );
        rt.update(|s, tx| s.cancel_path_jump(tx));

        rt.update(|s, tx| {
            let _ = s.toggle_bookmarks_popover(tx);
        });
        assert!(
            !rt.state
                .accepts_external_drop_target(&ext, &DropTarget::Pane(PaneSide::Left))
        );
        rt.state.close_bookmarks_popover();

        // Unified hovered_drop_target reflects external_drop when no in-app drag is active.
        assert!(rt.state.hovered_drop_target().is_none());
        let target = DropTarget::DirectoryRow {
            side: PaneSide::Left,
            index: 1,
            path: left_sub.clone(),
        };
        rt.update(|s, tx| {
            s.update_external_drop_hover(target.clone(), left_sub.clone(), Some(42), true, tx);
        });
        assert_eq!(
            rt.state.hovered_drop_target().map(|h| &h.target),
            Some(&target)
        );
        // Before off-thread dev_id probe completes, resolved_kind stays safely Copy.
        let drag_id = FileDragId::from_non_zero(std::num::NonZeroU64::new(7).expect("nonzero"));
        let stale_id = FileDragId::from_non_zero(std::num::NonZeroU64::new(6).expect("nonzero"));
        {
            let ext_state = rt.state.external_drop.as_mut().expect("external drop");
            ext_state.drag_id = Some(drag_id);
            assert_eq!(ext_state.resolved_kind, TransferKind::Copy);
        }
        // Stale drag ID probe result is ignored.
        assert!(
            !rt.state
                .apply_external_source_dev_id(Some(stale_id), Some(42))
        );
        assert_eq!(
            rt.state.external_drop.as_ref().map(|d| d.resolved_kind),
            Some(TransferKind::Copy)
        );
        // Matching same-volume dev_id promotes resolved_kind from Copy to Move.
        assert!(
            rt.state
                .apply_external_source_dev_id(Some(drag_id), Some(42))
        );
        assert_eq!(
            rt.state.external_drop.as_ref().map(|d| d.resolved_kind),
            Some(TransferKind::Move)
        );
        // Different volume dev_id resolves to Copy.
        assert!(
            rt.state
                .apply_external_source_dev_id(Some(drag_id), Some(99))
        );
        assert_eq!(
            rt.state.external_drop.as_ref().map(|d| d.resolved_kind),
            Some(TransferKind::Copy)
        );
    }

    #[test]
    fn external_drop_lifecycle_supports_move_copy_ephemeral_and_same_parent_rules() {
        let (root, left, right) = temp_workspace("ext-life");
        let external = root.join("external");
        let staged_dir = root.join("rune-drops").join("1-0");
        std::fs::create_dir_all(&external).expect("create external");
        std::fs::create_dir_all(&staged_dir).expect("create staged");
        std::fs::write(left.join("keep.txt"), b"keep").expect("write keep");
        std::fs::write(left.join("keep2.txt"), b"keep2").expect("write keep2");
        std::fs::write(right.join("existing.txt"), b"existing").expect("write existing");
        std::fs::write(external.join("ext1.txt"), b"one").expect("write ext1");
        std::fs::write(external.join("ext2.txt"), b"two").expect("write ext2");
        std::fs::write(external.join("move_me.txt"), b"mv").expect("write move_me");
        std::fs::write(staged_dir.join("Shot.png"), b"png").expect("write shot");

        let mut rt = runtime_with_keys(real_dir_state(&left, &right));
        rt.state.left.dev_id = Some(10);
        rt.state.right.dev_id = Some(10);

        // Multi-select items in Left pane so we verify external drop on Right preserves Left selection.
        let keep_idx = entry_index(&rt.state.left, "keep.txt");
        let keep2_idx = entry_index(&rt.state.left, "keep2.txt");
        rt.update(|s, tx| {
            s.click_row(PaneSide::Left, keep_idx, Instant::now(), tx);
            s.cmd_click_row(PaneSide::Left, keep2_idx, tx);
        });
        assert_eq!(rt.state.active, PaneSide::Left);
        assert_eq!(rt.state.left.action_targets().len(), 2);

        // Hover on Right pane bumps revision once; redundant hover does not bump again.
        let rev_before = rt.state.right.revision;
        rt.update(|s, tx| {
            s.update_external_drop_hover(
                DropTarget::Pane(PaneSide::Right),
                right.clone(),
                Some(10),
                true,
                tx,
            );
        });
        let rev_hovered = rt.state.right.revision;
        assert!(rev_hovered > rev_before);
        rt.update(|s, tx| {
            s.update_external_drop_hover(
                DropTarget::Pane(PaneSide::Right),
                right.clone(),
                Some(10),
                true,
                tx,
            );
        });
        assert_eq!(rt.state.right.revision, rev_hovered);

        // Window-level file drag leave clears external_drop and bumps revision.
        rt.update(|s, tx| {
            s.handle_window_file_drag(false, tx);
        });
        assert!(rt.state.external_drop.is_none());
        assert!(rt.state.right.revision > rev_hovered);

        // 1. Same-volume external drop with probed source_dev_id == dst_dev_id performs Move.
        rt.update(|s, tx| {
            s.update_external_drop_hover(
                DropTarget::Pane(PaneSide::Right),
                right.clone(),
                Some(10),
                true,
                tx,
            );
            s.apply_external_source_dev_id(None, Some(10));
            let ok = s.handle_external_file_drop(
                &[external.join("move_me.txt")],
                &DropTarget::Pane(PaneSide::Right),
                &right,
                Some(10),
                tx,
            );
            assert!(ok);
        });
        assert_eq!(rt.state.active, PaneSide::Right);
        assert!(rt.state.external_drop.is_none());
        assert!(right.join("move_me.txt").is_file());
        assert!(!external.join("move_me.txt").exists());
        assert_eq!(rt.state.left.action_targets().len(), 2);
        assert_eq!(
            rt.state.status_notice.as_deref(),
            Some("Moved \"move_me.txt\"")
        );

        // 2. Cross-volume external drop (source_dev_id=20 != dst_dev_id=10) copies both files.
        let dropped = vec![external.join("ext1.txt"), external.join("ext2.txt")];
        rt.update(|s, tx| {
            s.update_external_drop_hover(
                DropTarget::Pane(PaneSide::Right),
                right.clone(),
                Some(10),
                true,
                tx,
            );
            s.apply_external_source_dev_id(None, Some(20));
            let ok = s.handle_external_file_drop(
                &dropped,
                &DropTarget::Pane(PaneSide::Right),
                &right,
                Some(10),
                tx,
            );
            assert!(ok);
        });
        assert!(right.join("ext1.txt").is_file());
        assert!(right.join("ext2.txt").is_file());
        assert!(external.join("ext1.txt").is_file());
        assert!(external.join("ext2.txt").is_file());
        assert_eq!(rt.state.status_notice.as_deref(), Some("Copied 2 items"));

        // 3. Ephemeral staged drop always copies even when source_dev_id == dst_dev_id.
        let staged_file = staged_dir.join("Shot.png");
        rt.update(|s, tx| {
            s.update_external_drop_hover(
                DropTarget::Pane(PaneSide::Right),
                right.clone(),
                Some(10),
                true,
                tx,
            );
            s.apply_external_source_dev_id(None, Some(10));
            let ok = s.handle_external_file_drop(
                std::slice::from_ref(&staged_file),
                &DropTarget::Pane(PaneSide::Right),
                &right,
                Some(10),
                tx,
            );
            assert!(ok);
        });
        assert!(right.join("Shot.png").is_file());
        assert!(
            staged_file.is_file(),
            "ephemeral staged source must be copied, not moved"
        );

        // 4. Same-parent external Move is refused (no mutation, no conflict banner).
        let same_parent = vec![right.join("existing.txt")];
        rt.update(|s, tx| {
            s.update_external_drop_hover(
                DropTarget::Pane(PaneSide::Right),
                right.clone(),
                Some(10),
                true,
                tx,
            );
            s.apply_external_source_dev_id(None, Some(10));
            let ok = s.handle_external_file_drop(
                &same_parent,
                &DropTarget::Pane(PaneSide::Right),
                &right,
                Some(10),
                tx,
            );
            assert!(!ok);
        });
        assert!(rt.state.pending_conflict.is_none());
        assert!(right.join("existing.txt").is_file());

        // 5. Same-parent external Copy (⌥ held) opens non-overwrite conflict banner (`Keep Both` / `Cancel`).
        rt.state.active_mods = Mods {
            alt: true,
            ..Mods::NONE
        };
        rt.update(|s, tx| {
            let ok = s.handle_external_file_drop(
                &same_parent,
                &DropTarget::Pane(PaneSide::Right),
                &right,
                Some(10),
                tx,
            );
            assert!(ok);
        });
        rt.state.active_mods = Mods::NONE;
        let conflict = rt
            .state
            .pending_conflict
            .as_ref()
            .expect("same-parent conflict banner");
        assert!(!conflict.info.allow_overwrite);

        rt.update(|s, tx| {
            s.resolve_conflict(ConflictResolution::KeepBoth, tx);
        });
        assert!(rt.state.pending_conflict.is_none());
        assert!(right.join("existing.txt").is_file());
        assert!(right.join("existing 2.txt").is_file());
    }

    #[test]
    fn drag_out_item_builds_single_and_multi_selection_with_copy_move_link_and_no_within_app() {
        let (_root, left, right) = temp_workspace("drag-out-item");
        std::fs::write(left.join("a.txt"), b"a").expect("write a");
        std::fs::write(left.join("b.txt"), b"b").expect("write b");

        let mut rt = runtime_with_keys(real_dir_state(&left, &right));

        // Synthetic parent row `..` produces no DragItem.
        assert!(
            rt.state
                .build_row_drag_out_item(PaneSide::Left, 0)
                .is_none()
        );

        let a_idx = entry_index(&rt.state.left, "a.txt");
        let b_idx = entry_index(&rt.state.left, "b.txt");

        // Single row fallback path advertises Copy, Move, and Link without within_app.
        let single = rt
            .state
            .build_row_drag_out_item(PaneSide::Left, a_idx)
            .expect("single drag out");
        assert_eq!(single.paths(), &[left.join("a.txt")]);
        assert!(single.offers(DragOperation::Copy));
        assert!(single.allows_move());
        assert!(single.offers(DragOperation::Link));
        assert!(!single.drops_within_app());

        // Multi-selection active in-app drag takes precedence over raw row index.
        rt.update(|s, tx| {
            s.click_row(PaneSide::Left, a_idx, Instant::now(), tx);
            s.cmd_click_row(PaneSide::Left, b_idx, tx);
        });
        let batch_payload = rt
            .state
            .build_row_drag_payload(PaneSide::Left, b_idx)
            .expect("batch payload");
        rt.update(|s, tx| {
            s.begin_file_drag(PaneSide::Left, b_idx, &batch_payload, tx);
        });

        let handed = rt
            .state
            .build_row_drag_out_item(PaneSide::Left, b_idx)
            .expect("handed drag out");
        assert_eq!(handed.paths(), &[left.join("a.txt"), left.join("b.txt")]);
        assert!(handed.offers(DragOperation::Copy));
        assert!(handed.allows_move());
        assert!(handed.offers(DragOperation::Link));
        assert!(!handed.drops_within_app());

        // Dimming covers external_drag_out as well as active_drag.
        rt.state.end_file_drag(PayloadDragOutcome::HandedOff);
        assert!(rt.state.active_drag.is_none());
        assert!(rt.state.external_drag_out.is_some());
        assert!(
            rt.state
                .is_path_dragged(PaneSide::Left, &left.join("a.txt"))
        );
        assert!(
            rt.state
                .is_path_dragged(PaneSide::Left, &left.join("b.txt"))
        );
    }

    #[test]
    fn drag_out_lifecycle_handles_handoff_moved_copied_linked_and_cancelled() {
        let (_root, left, right) = temp_workspace("drag-out-life");
        std::fs::write(left.join("one.txt"), b"one").expect("write one");
        std::fs::write(left.join("two.txt"), b"two").expect("write two");
        std::fs::write(left.join("three.txt"), b"three").expect("write three");

        let mut rt = runtime_with_keys(real_dir_state(&left, &right));

        let one_idx = entry_index(&rt.state.left, "one.txt");
        let two_idx = entry_index(&rt.state.left, "two.txt");

        // 1. Cancelled drag-out restores dimming and preserves multi-selection & files.
        rt.update(|s, tx| {
            s.click_row(PaneSide::Left, one_idx, Instant::now(), tx);
            s.cmd_click_row(PaneSide::Left, two_idx, tx);
        });
        let payload = rt
            .state
            .build_row_drag_payload(PaneSide::Left, two_idx)
            .expect("payload");
        rt.update(|s, tx| {
            s.begin_file_drag(PaneSide::Left, two_idx, &payload, tx);
            s.update_drag_hover(
                DropTarget::Pane(PaneSide::Right),
                right.clone(),
                s.right.dev_id,
                PayloadHoverPhase::Enter,
                tx,
            );
        });
        let right_rev_before = rt.state.right.revision;
        rt.state.end_file_drag(PayloadDragOutcome::HandedOff);
        // Hover highlight cleared on Right pane while Left source dimming persists.
        assert!(rt.state.hovered_drop_target().is_none());
        assert!(rt.state.right.revision > right_rev_before);
        assert!(
            rt.state
                .is_path_dragged(PaneSide::Left, &left.join("one.txt"))
        );

        // begin_external_drag_out after HandedOff preserves existing external_drag_out.
        rt.update(|s, tx| s.begin_external_drag_out(PaneSide::Left, two_idx, tx));
        assert_eq!(
            rt.state
                .external_drag_out
                .as_ref()
                .map(|d| d.source_paths.len()),
            Some(2)
        );

        let left_rev_before_cancel = rt.state.left.revision;
        rt.update(|s, tx| s.end_external_drag_out(DragOutcome::Cancelled, tx));
        assert!(rt.state.external_drag_out.is_none());
        assert!(rt.state.left.revision > left_rev_before_cancel);
        assert!(rt.state.left.has_multi_selection());
        assert!(left.join("one.txt").is_file());
        assert!(left.join("two.txt").is_file());

        // Escaped and NotAccepted also clear dimming cleanly while preserving selection and files.
        for outcome in [DragOutcome::Escaped, DragOutcome::NotAccepted] {
            rt.update(|s, tx| s.begin_external_drag_out(PaneSide::Left, two_idx, tx));
            assert!(rt.state.external_drag_out.is_some());
            rt.update(|s, tx| s.end_external_drag_out(outcome, tx));
            assert!(rt.state.external_drag_out.is_none());
            assert!(rt.state.left.has_multi_selection());
            assert!(left.join("one.txt").is_file());
            assert!(left.join("two.txt").is_file());
        }

        // 2. Copied clears multi-selection and reports status without touching files.
        rt.update(|s, tx| s.begin_external_drag_out(PaneSide::Left, two_idx, tx));
        rt.update(|s, tx| s.end_external_drag_out(DragOutcome::Copied, tx));
        assert!(!rt.state.left.has_multi_selection());
        assert_eq!(rt.state.status_notice.as_deref(), Some("Copied 2 items"));
        assert!(left.join("one.txt").is_file());
        assert!(left.join("two.txt").is_file());

        // 3. Linked clears selection and reports status.
        rt.update(|s, tx| s.begin_external_drag_out(PaneSide::Left, one_idx, tx));
        rt.update(|s, tx| s.end_external_drag_out(DragOutcome::Linked, tx));
        assert_eq!(
            rt.state.status_notice.as_deref(),
            Some("Linked \"one.txt\"")
        );

        // 4. Moved does NOT delete source files itself, refreshes affected panes, and closes Quick Look if previewed.
        let ql_entry = rt.state.left.entries[one_idx].clone();
        rt.state.preview = Some(PreviewState::loading_for_entry(
            PaneSide::Right,
            &ql_entry,
            1,
        ));
        rt.update(|s, tx| s.begin_external_drag_out(PaneSide::Left, one_idx, tx));
        // Simulate Finder having moved `one.txt` off disk, while `two.txt` stays untouched.
        std::fs::remove_file(left.join("one.txt")).expect("simulate finder move");
        rt.update(|s, tx| s.end_external_drag_out(DragOutcome::Moved, tx));
        assert!(rt.state.preview.is_none());
        assert_eq!(rt.state.status_notice.as_deref(), Some("Moved \"one.txt\""));
        // Also verify zeropane never unlinks a file itself if an external target misreports Moved.
        let two_now = rt
            .state
            .left
            .entries
            .iter()
            .position(|e| e.name == "two.txt")
            .expect("two idx");
        rt.update(|s, tx| s.begin_external_drag_out(PaneSide::Left, two_now, tx));
        rt.update(|s, tx| s.end_external_drag_out(DragOutcome::Moved, tx));
        assert!(left.join("two.txt").is_file());
    }

    #[test]
    fn terminal_context_menus_expose_open_in_terminal_for_pane_and_directories_only() {
        use crate::terminal::KnownTerminal;

        let (_root, left, right) = temp_workspace("term-ctx");
        let sub_dir = left.join("subdir");
        let app_bundle = left.join("Sample.app");
        std::fs::create_dir_all(&sub_dir).expect("create subdir");
        std::fs::create_dir_all(&app_bundle).expect("create fake app bundle");
        std::fs::write(left.join("readme.md"), "hi").expect("write file");

        let mut rt = runtime_with_keys(real_dir_state(&left, &right));

        // 1. Empty pane context menu has `Open in Terminal` (`ctrl+super+t`) enabled when readable.
        let pane_menu = rt.state.build_pane_context_menu(PaneSide::Left, 0);
        let pane_open = pane_menu
            .find(CTX_OPEN_TERMINAL_PANE)
            .expect("pane context menu must include Open in Terminal");
        assert_eq!(pane_open.title(), "Open in Terminal");
        assert!(pane_open.is_enabled());
        assert_eq!(
            pane_open
                .key_equivalent_shortcut()
                .map(ToString::to_string)
                .as_deref(),
            Some("ctrl+super+t")
        );

        // 2. Unreadable pane disables `Open in Terminal`.
        rt.state.right.load_state = PaneLoadState::Error("Permission denied".to_owned());
        let err_pane_menu = rt.state.build_pane_context_menu(PaneSide::Right, 0);
        let err_open = err_pane_menu
            .find(CTX_OPEN_TERMINAL_PANE)
            .expect("error pane menu item");
        assert!(!err_open.is_enabled());
        rt.state.right.load_state = PaneLoadState::Ready;

        // 3. Regular directory row includes `Open in Terminal` (no shortcut), whereas file, `.app`,
        //    parent `..`, and multi-selection batch menus omit it.
        let dir_entry = rt
            .state
            .left
            .entries
            .iter()
            .find(|e| e.name == "subdir")
            .cloned()
            .expect("subdir entry");
        let app_entry = rt
            .state
            .left
            .entries
            .iter()
            .find(|e| e.name == "Sample.app")
            .cloned()
            .expect("app bundle entry");
        let file_entry = rt
            .state
            .left
            .entries
            .iter()
            .find(|e| e.name == "readme.md")
            .cloned()
            .expect("file entry");

        let dir_menu = rt.state.build_entry_context_menu(&dir_entry);
        let dir_open = dir_menu
            .find(CTX_OPEN_TERMINAL_ENTRY)
            .expect("directory entry menu must include Open in Terminal");
        assert_eq!(dir_open.title(), "Open in Terminal");
        assert!(dir_open.key_equivalent_shortcut().is_none());

        assert!(
            rt.state
                .build_entry_context_menu(&file_entry)
                .find(CTX_OPEN_TERMINAL_ENTRY)
                .is_none()
        );
        assert!(
            rt.state
                .build_entry_context_menu(&app_entry)
                .find(CTX_OPEN_TERMINAL_ENTRY)
                .is_none()
        );
        assert!(
            rt.state
                .build_parent_context_menu(PaneSide::Left)
                .find(CTX_OPEN_TERMINAL_ENTRY)
                .is_none()
        );
        assert!(
            rt.state
                .build_parent_context_menu(PaneSide::Left)
                .find(CTX_OPEN_TERMINAL_PANE)
                .is_none()
        );
        assert!(
            rt.state
                .build_batch_context_menu(2)
                .find(CTX_OPEN_TERMINAL_ENTRY)
                .is_none()
        );
        assert!(
            rt.state
                .build_batch_context_menu(2)
                .find(CTX_OPEN_TERMINAL_PANE)
                .is_none()
        );

        // 4. Changing preferred terminal updates context menu labels dynamically.
        rt.state
            .set_terminal_preference(TerminalPreference::Known(KnownTerminal::Ghostty));
        let ghostty_pane_menu = rt.state.build_pane_context_menu(PaneSide::Left, 0);
        assert_eq!(
            ghostty_pane_menu
                .find(CTX_OPEN_TERMINAL_PANE)
                .map(|i| i.title()),
            Some("Open in Ghostty")
        );
        let ghostty_dir_menu = rt.state.build_entry_context_menu(&dir_entry);
        assert_eq!(
            ghostty_dir_menu
                .find(CTX_OPEN_TERMINAL_ENTRY)
                .map(|i| i.title()),
            Some("Open in Ghostty")
        );

        // 5. Dispatching directory-row action opens that specific subdirectory; pane action opens pane cwd.
        let dir_idx = entry_index(&rt.state.left, "subdir");
        rt.state.left.select_index(dir_idx);
        rt.update(|s, tx| {
            s.handle_context_menu_action(PaneSide::Left, CTX_OPEN_TERMINAL_ENTRY, tx);
        });
        assert_eq!(
            rt.state.last_terminal_launch,
            Some((TerminalPreference::Known(KnownTerminal::Ghostty), sub_dir))
        );

        rt.update(|s, tx| {
            s.handle_context_menu_action(PaneSide::Right, CTX_OPEN_TERMINAL_PANE, tx);
        });
        assert_eq!(rt.state.active, PaneSide::Right);
        assert_eq!(
            rt.state.last_terminal_launch,
            Some((TerminalPreference::Known(KnownTerminal::Ghostty), right))
        );
    }

    #[test]
    fn ctrl_cmd_t_always_opens_active_pane_cwd_and_respects_modals_and_errors() {
        use crate::terminal::KnownTerminal;

        let (_root, left, right) = temp_workspace("term-shortcut");
        let sub_dir = left.join("alpha");
        std::fs::create_dir_all(&sub_dir).expect("create alpha dir");

        let mut rt = runtime_with_keys(real_dir_state(&left, &right));
        let alpha_idx = entry_index(&rt.state.left, "alpha");
        rt.state.left.select_index(alpha_idx);

        // Even with cursor resting on subdirectory `alpha`, `⌃⌘T` opens the active pane's cwd (`left`).
        let ctrl_cmd = Mods::CMD | Mods::CTRL;
        send_key(&mut rt, Key::Text("t".into()), ctrl_cmd);
        assert_eq!(
            rt.state.last_terminal_launch,
            Some((TerminalPreference::default(), left.clone()))
        );

        // When Bookmarks popover is open, `⌃⌘T` is consumed cleanly without launching.
        rt.state.last_terminal_launch = None;
        rt.update(|s, tx| {
            let _ = s.open_bookmarks_popover(tx);
        });
        send_key(&mut rt, Key::Text("t".into()), ctrl_cmd);
        assert!(rt.state.last_terminal_launch.is_none());
        rt.state.close_bookmarks_popover();

        // When the active pane is in an error state, `⌃⌘T` reports error and does not launch.
        rt.state.left.load_state = PaneLoadState::Error("No access".to_owned());
        send_key(&mut rt, Key::Text("t".into()), ctrl_cmd);
        assert!(rt.state.last_terminal_launch.is_none());
        assert!(
            rt.state
                .status_notice
                .as_deref()
                .is_some_and(|n| n.contains("directory unavailable"))
        );

        // Explicit missing-app launch error mentions the app and `Terminal App…` without fallback.
        rt.state.finish_terminal_launch(
            &TerminalPreference::Known(KnownTerminal::Ghostty),
            &left,
            Err(TerminalLaunchError::AppNotFound {
                display_name: "Ghostty".to_owned(),
            }),
        );
        let notice = rt
            .state
            .status_notice
            .as_deref()
            .expect("missing app notice");
        assert!(notice.contains("Ghostty"));
        assert!(notice.contains("Terminal App"));
    }

    #[test]
    fn terminal_picker_keyboard_persistence_choose_other_and_standby_reopen() {
        use crate::terminal::KnownTerminal;

        let (root, left, _right) = temp_workspace("term-picker");
        let state_file = root.join("app-support").join("state.conf");
        let custom_app = root.join("CustomTerm.app");
        let invalid_file = root.join("not_an_app.txt");
        std::fs::create_dir_all(&custom_app).expect("fake custom .app");
        std::fs::write(&invalid_file, "nope").expect("plain file");

        let mut rt = runtime_with_keys(AppState::from_persisted(
            left,
            Some(root.to_path_buf()),
            None,
            PersistedState::default(),
            Some(state_file.clone()),
        ));

        // Startup defaults to macOS Terminal and keeps picker closed (zero startup scan).
        assert_eq!(rt.state.terminal_app, TerminalPreference::default());
        assert!(rt.state.terminal_picker.is_none());

        // Opening Terminal App picker while closed in standby reopens the window cleanly.
        rt.state.window_closed = true;
        rt.update(|s, tx| {
            assert!(s.open_terminal_picker(tx));
        });
        assert!(!rt.state.window_closed);
        assert!(rt.state.terminal_picker.is_some());

        // Stale scan results are ignored; matching generation populates options.
        let active_gen = rt
            .state
            .terminal_picker
            .as_ref()
            .expect("picker open")
            .scan_generation;
        rt.state
            .apply_terminal_scan_results(active_gen + 99, vec![]);
        assert!(
            !rt.state
                .terminal_picker
                .as_ref()
                .expect("picker")
                .items
                .is_empty()
        );

        let scanned = vec![
            TerminalOption {
                preference: TerminalPreference::Known(KnownTerminal::Terminal),
                display_name: "Terminal".to_owned(),
                app_path: Some(PathBuf::from("/System/Applications/Utilities/Terminal.app")),
                available: true,
                is_default: true,
            },
            TerminalOption {
                preference: TerminalPreference::Known(KnownTerminal::Ghostty),
                display_name: "Ghostty".to_owned(),
                app_path: Some(PathBuf::from("/Applications/Ghostty.app")),
                available: true,
                is_default: false,
            },
            TerminalOption {
                preference: TerminalPreference::Known(KnownTerminal::Alacritty),
                display_name: "Alacritty".to_owned(),
                app_path: Some(PathBuf::from("/Applications/Alacritty.app")),
                available: true,
                is_default: false,
            },
        ];
        rt.state
            .apply_terminal_scan_results(active_gen, scanned.clone());
        assert_eq!(
            rt.state.terminal_picker.as_ref().expect("picker").selected,
            0
        );

        // Down + Enter selects Ghostty, persists to `state.conf`, and closes picker cleanly.
        rt.key(KeyEvent {
            key: Key::Down,
            mods: Mods::default(),
        });
        rt.key(KeyEvent {
            key: Key::Enter,
            mods: Mods::default(),
        });
        rt.frame(0.0);
        assert_eq!(
            rt.state.terminal_app,
            TerminalPreference::Known(KnownTerminal::Ghostty)
        );
        assert!(rt.state.terminal_picker.is_none());
        assert_eq!(
            state_store::load_from_path(&state_file).terminal_app,
            TerminalPreference::Known(KnownTerminal::Ghostty)
        );

        // Re-open picker -> highlights Ghostty (index 1); Escape closes without changing preference.
        rt.state.open_terminal_picker_with_items(scanned);
        assert_eq!(
            rt.state.terminal_picker.as_ref().expect("picker").selected,
            1
        );
        rt.key(KeyEvent {
            key: Key::Down,
            mods: Mods::default(),
        });
        rt.key(KeyEvent {
            key: Key::Escape,
            mods: Mods::default(),
        });
        rt.frame(0.0);
        assert!(rt.state.terminal_picker.is_none());
        assert_eq!(
            rt.state.terminal_app,
            TerminalPreference::Known(KnownTerminal::Ghostty)
        );

        // Choose Other… via native file dialog: invalid file is rejected, valid `.app` persists.
        rt.update(|s, tx| s.choose_custom_terminal_app(tx));
        rt.frame(0.0);
        assert!(rt.file_dialog().is_some());
        rt.resolve_file_dialog(Some(invalid_file))
            .expect("resolve invalid file");
        rt.frame(0.0);
        assert_eq!(
            rt.state.terminal_app,
            TerminalPreference::Known(KnownTerminal::Ghostty)
        );
        assert!(
            rt.state
                .status_notice
                .as_deref()
                .is_some_and(|n| n.contains(".app"))
        );

        rt.update(|s, tx| s.choose_custom_terminal_app(tx));
        rt.frame(0.0);
        rt.resolve_file_dialog(Some(custom_app.clone()))
            .expect("resolve custom app");
        rt.frame(0.0);
        assert_eq!(
            rt.state.terminal_app,
            TerminalPreference::Custom(custom_app.clone())
        );
        assert_eq!(
            state_store::load_from_path(&state_file).terminal_app,
            TerminalPreference::Custom(custom_app)
        );
    }

    #[test]
    fn undo_history_enforces_cap_records_safe_mixed_batch_moves_and_clears_redo_on_mutations() {
        let (_root, left, right) = temp_workspace("undo-recording");
        let a = left.join("a.txt");
        let b = left.join("b.txt");
        let c = left.join("c.txt");
        std::fs::write(&a, b"a").expect("write a");
        std::fs::write(&b, b"b").expect("write b");
        std::fs::write(&c, b"c").expect("write c");
        // Pre-populate b.txt in right so batch move triggers a conflict on b.
        std::fs::write(right.join("b.txt"), b"old b").expect("write old b");

        let mut rt = runtime_with_keys(real_dir_state(&left, &right));
        rt.state.left.select_all();
        rt.update(|s, tx| s.trigger_cross_pane_transfer(TransferKind::Move, tx));
        assert!(rt.state.pending_conflict.is_some());
        // Overwrite b.txt -> c.txt moves cleanly -> recorded batch should contain only a and c.
        rt.update(|s, tx| s.resolve_conflict(ConflictResolution::Overwrite, tx));
        assert!(rt.state.pending_conflict.is_none());
        assert_eq!(rt.state.undo_stack.len(), 1);
        assert_eq!(
            rt.state.undo_stack.back(),
            Some(&UndoEntry::Move(vec![
                MoveRecord {
                    src: a.clone(),
                    dst: right.join("a.txt"),
                },
                MoveRecord {
                    src: c.clone(),
                    dst: right.join("c.txt"),
                },
            ]))
        );

        // Mid-batch cancel after a safe move still records the completed move.
        let d = left.join("d.txt");
        let e = left.join("e.txt");
        std::fs::write(&d, b"d").expect("write d");
        std::fs::write(&e, b"e").expect("write e");
        std::fs::write(right.join("e.txt"), b"old e").expect("write old e");
        rt.update(|s, tx| s.refresh_pane(PaneSide::Left, None, tx));
        rt.state.left.select_all();
        rt.update(|s, tx| s.trigger_cross_pane_transfer(TransferKind::Move, tx));
        assert!(rt.state.pending_conflict.is_some());
        rt.state.cancel_conflict();
        assert_eq!(rt.state.undo_stack.len(), 2);
        assert_eq!(
            rt.state.undo_stack.back(),
            Some(&UndoEntry::Move(vec![MoveRecord {
                src: d.clone(),
                dst: right.join("d.txt"),
            }]))
        );

        // Copy and Trash clear redo_stack without adding to undo_stack.
        rt.state.redo_stack.push(UndoEntry::CreateFolder {
            path: left.join("ghost"),
        });
        rt.update(|s, tx| {
            s.finish_op_outcome(
                OpOutcome::Transferred {
                    kind: TransferKind::Copy,
                    src: e.clone(),
                    dst: right.join("e 2.txt"),
                    overwritten: false,
                },
                tx,
            )
        });
        assert!(rt.state.redo_stack.is_empty());
        assert_eq!(rt.state.undo_stack.len(), 2);

        rt.state.redo_stack.push(UndoEntry::CreateFolder {
            path: left.join("ghost2"),
        });
        // Empty TrashedBatch does not clear redo_stack; non-empty TrashedBatch does.
        rt.update(|s, tx| {
            s.finish_op_outcome(
                OpOutcome::TrashedBatch {
                    trashed: Vec::new(),
                    errors: vec!["not found".to_owned()],
                },
                tx,
            )
        });
        assert_eq!(rt.state.redo_stack.len(), 1);
        rt.update(|s, tx| {
            s.finish_op_outcome(
                OpOutcome::TrashedBatch {
                    trashed: vec![e.clone()],
                    errors: Vec::new(),
                },
                tx,
            )
        });
        assert!(rt.state.redo_stack.is_empty());

        // Stack cap evicts oldest entry beyond MAX_UNDO_HISTORY.
        rt.state.undo_stack.clear();
        for i in 0..(MAX_UNDO_HISTORY + 5) {
            rt.state.push_undo_entry(UndoEntry::CreateFolder {
                path: left.join(format!("dir-{i}")),
            });
        }
        assert_eq!(rt.state.undo_stack.len(), MAX_UNDO_HISTORY);
        assert_eq!(
            rt.state.undo_stack.front(),
            Some(&UndoEntry::CreateFolder {
                path: left.join("dir-5"),
            })
        );
        assert_eq!(
            rt.state.undo_stack.back(),
            Some(&UndoEntry::CreateFolder {
                path: left.join(format!("dir-{}", MAX_UNDO_HISTORY + 4)),
            })
        );
    }

    #[test]
    fn trigger_undo_and_redo_handle_move_keep_both_batch_rename_and_new_folder() {
        let (_root, left, right) = temp_workspace("undo-redo-roundtrip");
        let report = left.join("report.txt");
        let existing = right.join("report.txt");
        std::fs::write(&report, b"new report").expect("write report");
        std::fs::write(&existing, b"existing report").expect("write existing");

        let mut rt = runtime_with_keys(real_dir_state(&left, &right));

        // Empty stacks report concise notices without mutating anything.
        rt.update(|s, tx| s.trigger_undo(tx));
        assert_eq!(rt.state.status_notice.as_deref(), Some("Nothing to undo"));
        rt.update(|s, tx| s.trigger_redo(tx));
        assert_eq!(rt.state.status_notice.as_deref(), Some("Nothing to redo"));

        // 1. Keep Both move -> Undo restores original name, Redo restores Keep Both destination.
        rt.state.left.selected = entry_index(&rt.state.left, "report.txt");
        rt.update(|s, tx| s.trigger_cross_pane_transfer(TransferKind::Move, tx));
        assert!(rt.state.pending_conflict.is_some());
        rt.update(|s, tx| s.resolve_conflict(ConflictResolution::KeepBoth, tx));
        let kept_dst = right.join("report 2.txt");
        assert!(kept_dst.exists() && !report.exists());

        rt.update(|s, tx| s.trigger_undo(tx));
        assert!(report.exists() && !kept_dst.exists());
        assert_eq!(
            rt.state.left.selected_entry().map(|e| e.name.as_str()),
            Some("report.txt")
        );
        assert_eq!(
            rt.state.status_notice.as_deref(),
            Some("Undid move of \"report.txt\"")
        );

        rt.update(|s, tx| s.trigger_redo(tx));
        assert!(!report.exists() && kept_dst.exists());
        assert_eq!(
            rt.state.right.selected_entry().map(|e| e.name.as_str()),
            Some("report 2.txt")
        );
        assert_eq!(
            rt.state.status_notice.as_deref(),
            Some("Redid move of \"report 2.txt\"")
        );

        // 2. Batch move -> Undo & Redo as a single step.
        let one = left.join("one.txt");
        let two = left.join("two.txt");
        std::fs::write(&one, b"1").expect("write one");
        std::fs::write(&two, b"2").expect("write two");
        rt.update(|s, tx| s.refresh_pane(PaneSide::Left, None, tx));
        rt.state.left.select_all();
        rt.update(|s, tx| s.trigger_cross_pane_transfer(TransferKind::Move, tx));
        assert!(right.join("one.txt").exists() && right.join("two.txt").exists());

        rt.update(|s, tx| s.trigger_undo(tx));
        assert!(one.exists() && two.exists());
        assert!(!right.join("one.txt").exists() && !right.join("two.txt").exists());
        assert_eq!(
            rt.state.status_notice.as_deref(),
            Some("Undid move of 2 items")
        );

        rt.update(|s, tx| s.trigger_redo(tx));
        assert!(right.join("one.txt").exists() && right.join("two.txt").exists());
        assert_eq!(
            rt.state.status_notice.as_deref(),
            Some("Redid move of 2 items")
        );

        // 3. Inline rename (including APFS case-only rename) -> Undo & Redo.
        let note = left.join("notes.md");
        std::fs::write(&note, b"hello").expect("write notes");
        rt.update(|s, tx| s.refresh_pane(PaneSide::Left, Some("notes.md".to_owned()), tx));
        rt.update(|s, tx| {
            let outcome = ops::execute_rename(&note, "NOTES.md");
            s.finish_op_outcome(outcome, tx);
        });
        rt.update(|s, tx| s.trigger_undo(tx));
        assert_eq!(
            rt.state.status_notice.as_deref(),
            Some("Undid rename to \"notes.md\"")
        );
        rt.update(|s, tx| s.trigger_redo(tx));
        assert_eq!(
            rt.state.status_notice.as_deref(),
            Some("Redid rename to \"NOTES.md\"")
        );

        // 4. New folder -> Undo removes empty dir, Redo recreates and selects it.
        rt.update(|s, tx| {
            let outcome = ops::execute_create_folder(&left, "scratch");
            s.finish_op_outcome(outcome, tx);
        });
        let scratch = left.join("scratch");
        assert!(scratch.is_dir());

        rt.update(|s, tx| s.trigger_undo(tx));
        assert!(!scratch.exists());
        assert_eq!(
            rt.state.status_notice.as_deref(),
            Some("Undid new folder \"scratch\"")
        );

        rt.update(|s, tx| s.trigger_redo(tx));
        assert!(scratch.is_dir());
        assert_eq!(
            rt.state.left.selected_entry().map(|e| e.name.as_str()),
            Some("scratch")
        );
        assert_eq!(
            rt.state.status_notice.as_deref(),
            Some("Redid new folder \"scratch\"")
        );
    }

    #[test]
    fn trigger_undo_retention_policy_handles_collision_retry_stale_drop_partial_batch_and_guards() {
        let (_root, left, right) = temp_workspace("undo-retention");
        let mut rt = runtime_with_keys(real_dir_state(&left, &right));

        // Push an earlier valid entry (folder1), then a newer entry (folder2) that gets externally deleted.
        let folder1 = left.join("folder1");
        let folder2 = left.join("folder2");
        rt.update(|s, tx| {
            let o1 = ops::execute_create_folder(&left, "folder1");
            s.finish_op_outcome(o1, tx);
            let o2 = ops::execute_create_folder(&left, "folder2");
            s.finish_op_outcome(o2, tx);
        });
        assert_eq!(rt.state.undo_stack.len(), 2);

        // Externally remove folder2 -> Undo drops stale folder2 (Unrecoverable), leaving folder1 reachable.
        std::fs::remove_dir(&folder2).expect("externally remove folder2");
        rt.update(|s, tx| s.trigger_undo(tx));
        assert_eq!(rt.state.undo_stack.len(), 1);
        assert!(rt.state.redo_stack.is_empty());

        // Put a file inside folder1 -> Undo refuses as Retryable and retains folder1 on undo_stack.
        let child = folder1.join("inside.txt");
        std::fs::write(&child, b"keep").expect("write child");
        rt.update(|s, tx| s.trigger_undo(tx));
        assert!(folder1.is_dir() && child.exists());
        assert_eq!(rt.state.undo_stack.len(), 1);
        assert!(
            rt.state
                .status_notice
                .as_deref()
                .is_some_and(|n| n.contains("not empty"))
        );

        // Remove child and retry Undo -> succeeds cleanly now!
        std::fs::remove_file(&child).expect("remove child");
        rt.update(|s, tx| s.trigger_undo(tx));
        assert!(!folder1.exists());
        assert!(rt.state.undo_stack.is_empty());
        assert_eq!(rt.state.redo_stack.len(), 1);

        // Collision on Redo retains entry; clearing collision lets retry succeed.
        std::fs::write(&folder1, b"blocker").expect("create blocker");
        rt.update(|s, tx| s.trigger_redo(tx));
        assert_eq!(rt.state.redo_stack.len(), 1);
        assert!(
            rt.state
                .status_notice
                .as_deref()
                .is_some_and(|n| n.contains("already exists"))
        );
        std::fs::remove_file(&folder1).expect("clear blocker");
        rt.update(|s, tx| s.trigger_redo(tx));
        assert!(folder1.is_dir());
        assert!(rt.state.redo_stack.is_empty());

        // Partial batch move Undo pushes only the actually moved subset onto redo_stack.
        let p1_src = left.join("p1.txt");
        let p2_src = left.join("p2.txt");
        let p1_dst = right.join("p1.txt");
        let p2_dst = right.join("p2.txt");
        std::fs::write(&p1_dst, b"1").expect("write p1_dst");
        std::fs::write(&p2_dst, b"2").expect("write p2_dst");
        std::fs::write(&p1_src, b"collision").expect("write p1 collision");
        rt.state.undo_stack.push_back(UndoEntry::Move(vec![
            MoveRecord {
                src: p1_src.clone(),
                dst: p1_dst.clone(),
            },
            MoveRecord {
                src: p2_src.clone(),
                dst: p2_dst.clone(),
            },
        ]));
        rt.update(|s, tx| s.trigger_undo(tx));
        assert!(p2_src.exists() && !p2_dst.exists());
        assert!(p1_dst.exists());
        assert_eq!(
            rt.state.redo_stack.last(),
            Some(&UndoEntry::Move(vec![MoveRecord {
                src: p2_src,
                dst: p2_dst,
            }]))
        );
        assert!(
            rt.state
                .status_notice
                .as_deref()
                .is_some_and(|n| n.contains("1 item") && n.contains("1 failed"))
        );

        // Busy guard and active conflict guard prevent overlapping Undo/Redo.
        rt.state.active_op = Some(ActiveOp::single());
        let before_undo = rt.state.undo_stack.len();
        rt.update(|s, tx| s.trigger_undo(tx));
        assert_eq!(rt.state.undo_stack.len(), before_undo);
        assert_eq!(
            rt.state.status_notice.as_deref(),
            Some("Another file operation is in progress")
        );
        rt.state.active_op = None;

        rt.state.pending_conflict = Some(ConflictPrompt::single(ConflictInfo {
            kind: TransferKind::Copy,
            src: left.join("x"),
            dst_dir: right.clone(),
            target_name: "x".to_owned(),
            allow_overwrite: true,
        }));
        let before_redo = rt.state.redo_stack.len();
        rt.update(|s, tx| s.trigger_redo(tx));
        assert_eq!(rt.state.redo_stack.len(), before_redo);
    }

    #[test]
    fn cmd_z_and_shift_cmd_z_invoke_undo_redo_and_yield_to_focused_text_inputs() {
        let (_root, left, right) = temp_workspace("undo-shortcuts");
        let file = left.join("alpha.txt");
        std::fs::write(&file, b"hello").expect("write alpha");

        let mut rt = runtime_with_view(real_dir_state(&left, &right));
        rt.state.left.selected = entry_index(&rt.state.left, "alpha.txt");

        // Move via F6 -> Undo via Cmd+Z -> Redo via Shift+Cmd+Z.
        send_key(&mut rt, Key::Function(6), Mods::default());
        assert!(!file.exists() && right.join("alpha.txt").exists());
        assert_eq!(rt.state.undo_stack.len(), 1);

        send_key(&mut rt, Key::Command('z'), Mods::CMD);
        assert!(file.exists() && !right.join("alpha.txt").exists());
        assert_eq!(rt.state.undo_stack.len(), 0);
        assert_eq!(rt.state.redo_stack.len(), 1);

        send_key(&mut rt, Key::Command('z'), Mods::CMD | Mods::SHIFT);
        assert!(!file.exists() && right.join("alpha.txt").exists());
        assert_eq!(rt.state.undo_stack.len(), 1);
        assert_eq!(rt.state.redo_stack.len(), 0);

        // Open inline rename on the moved file (in right pane) -> focused text input must receive
        // Cmd+Z / Shift+Cmd+Z instead of triggering file-operation Undo/Redo.
        send_key(&mut rt, Key::Tab, Mods::default());
        rt.state.right.selected = entry_index(&rt.state.right, "alpha.txt");
        send_key(&mut rt, Key::Function(2), Mods::default());
        assert!(rt.state.rename.is_some());
        send_key(&mut rt, Key::Command('z'), Mods::CMD);
        send_key(&mut rt, Key::Command('z'), Mods::CMD | Mods::SHIFT);
        assert!(!file.exists() && right.join("alpha.txt").exists());
        assert_eq!(rt.state.undo_stack.len(), 1);
        send_key(&mut rt, Key::Escape, Mods::default());
        assert!(rt.state.rename.is_none());

        // Open path jump (Cmd+L) -> focused text input isolates Cmd+Z.
        send_key(&mut rt, Key::Command('l'), Mods::CMD);
        assert!(rt.state.path_jump.is_some());
        send_key(&mut rt, Key::Command('z'), Mods::CMD);
        assert!(!file.exists() && right.join("alpha.txt").exists());
        assert_eq!(rt.state.undo_stack.len(), 1);
        send_key(&mut rt, Key::Escape, Mods::default());
        assert!(rt.state.path_jump.is_none());

        // Open quick filter (Cmd+F) -> focused text input isolates Cmd+Z.
        send_key(&mut rt, Key::Command('f'), Mods::CMD);
        assert!(rt.state.right.filter_open);
        send_key(&mut rt, Key::Command('z'), Mods::CMD);
        assert!(!file.exists() && right.join("alpha.txt").exists());
        assert_eq!(rt.state.undo_stack.len(), 1);
        send_key(&mut rt, Key::Escape, Mods::default());

        // Closing filter restores normal capture so Cmd+Z undoes the move again.
        send_key(&mut rt, Key::Command('z'), Mods::CMD);
        assert!(file.exists() && !right.join("alpha.txt").exists());
        assert_eq!(rt.state.redo_stack.len(), 1);
    }

    #[test]
    fn standard_undo_state_tracks_history_titles_and_disables_when_empty_busy_or_modal() {
        let (_guard, left, right) = temp_workspace("undo_menu_state");
        let file = left.join("notes.md");
        std::fs::write(&file, b"hello").expect("write notes.md");

        let mut rt = runtime_with_keys(real_dir_state(&left, &right));

        // Initially both Undo and Redo are disabled with default titles.
        assert_eq!(
            rt.state.standard_undo_state(),
            StandardUndoState {
                undo: StandardUndoItem::disabled(),
                redo: StandardUndoItem::disabled(),
            }
        );

        // After moving notes.md, Undo shows Finder-style title and Redo stays disabled.
        send_key(&mut rt, Key::Function(6), Mods::default());
        assert_eq!(
            rt.state.standard_undo_state(),
            StandardUndoState {
                undo: StandardUndoItem::enabled_with_title("Undo Move \"notes.md\""),
                redo: StandardUndoItem::disabled(),
            }
        );

        // While busy or displaying modals, both Undo and Redo are disabled.
        rt.state.active_op = Some(ActiveOp::single());
        assert_eq!(
            rt.state.standard_undo_state(),
            StandardUndoState {
                undo: StandardUndoItem::disabled(),
                redo: StandardUndoItem::disabled(),
            }
        );
        rt.state.active_op = None;

        rt.state.open_bookmarks_popover_with_items(Vec::new());
        assert_eq!(
            rt.state.standard_undo_state(),
            StandardUndoState {
                undo: StandardUndoItem::disabled(),
                redo: StandardUndoItem::disabled(),
            }
        );
        rt.state.close_bookmarks_popover();

        rt.state.open_terminal_picker_with_items(Vec::new());
        assert_eq!(
            rt.state.standard_undo_state(),
            StandardUndoState {
                undo: StandardUndoItem::disabled(),
                redo: StandardUndoItem::disabled(),
            }
        );
        rt.state.close_terminal_picker();

        rt.state.pending_conflict = Some(ConflictPrompt::single(ConflictInfo {
            kind: TransferKind::Move,
            src: right.join("notes.md"),
            dst_dir: left.clone(),
            target_name: "notes.md".to_owned(),
            allow_overwrite: true,
        }));
        assert_eq!(
            rt.state.standard_undo_state(),
            StandardUndoState {
                undo: StandardUndoItem::disabled(),
                redo: StandardUndoItem::disabled(),
            }
        );
        rt.state.pending_conflict = None;

        // After Undo, Undo is disabled and Redo shows Finder-style title.
        send_key(&mut rt, Key::Command('z'), Mods::CMD);
        assert_eq!(
            rt.state.standard_undo_state(),
            StandardUndoState {
                undo: StandardUndoItem::disabled(),
                redo: StandardUndoItem::enabled_with_title("Redo Move \"notes.md\""),
            }
        );

        // After Redo, Undo is enabled again and Redo is disabled.
        send_key(&mut rt, Key::Command('z'), Mods::CMD | Mods::SHIFT);
        assert_eq!(
            rt.state.standard_undo_state(),
            StandardUndoState {
                undo: StandardUndoItem::enabled_with_title("Undo Move \"notes.md\""),
                redo: StandardUndoItem::disabled(),
            }
        );
    }

    #[test]
    fn copy_path_option_cmd_c_copies_plain_text_for_single_multi_parent_and_pane_background() {
        let (_root, left, right) = temp_workspace("copy-path");
        std::fs::write(left.join("alpha.txt"), b"alpha").expect("write alpha");
        std::fs::write(left.join("beta.txt"), b"beta").expect("write beta");

        let mem = rune::clipboard::memory();
        let mut rt = runtime_with_keys(real_dir_state(&left, &right));
        rt.use_clipboard(&mem);

        let cmd_alt = Mods::CMD | Mods::ALT;
        let alpha_path = left.join("alpha.txt");
        let beta_path = left.join("beta.txt");

        // 1. Single selection: `⌥⌘C` writes plain POSIX path with zero file-URL attachments.
        let alpha_idx = entry_index(&rt.state.left, "alpha.txt");
        let _ = rt.state.left.select_index(alpha_idx);
        send_key(&mut rt, Key::Text("c".into()), cmd_alt);
        rt.frame(0.0);
        let clip = mem.content().expect("single path clipboard content");
        assert_eq!(clip.text(), alpha_path.to_string_lossy().as_ref());
        assert!(clip.files().is_empty());
        assert_eq!(
            rt.state.status_notice.as_deref(),
            Some("Copied path for \"alpha.txt\"")
        );

        // A subsequent `⌘V` must see zero clipboard files and not copy any file.
        send_key(&mut rt, Key::Tab, Mods::default());
        send_key(&mut rt, Key::Command('v'), Mods::CMD);
        rt.frame(0.0);
        assert_eq!(
            rt.state.status_notice.as_deref(),
            Some("No files in clipboard")
        );
        assert!(!right.join("alpha.txt").exists());

        // 2. Multi-selection: `⌥⌘C` joins absolute POSIX paths with `\n` in display order.
        send_key(&mut rt, Key::Tab, Mods::default());
        let alpha_idx = entry_index(&rt.state.left, "alpha.txt");
        let beta_idx = entry_index(&rt.state.left, "beta.txt");
        let _ = rt.state.left.select_index(alpha_idx);
        assert!(rt.state.left.select_range_to(beta_idx));
        send_key(&mut rt, Key::Text("c".into()), cmd_alt);
        rt.frame(0.0);
        let clip = mem.content().expect("multi path clipboard content");
        assert_eq!(
            clip.text(),
            format!("{}\n{}", alpha_path.display(), beta_path.display())
        );
        assert!(clip.files().is_empty());
        assert_eq!(rt.state.status_notice.as_deref(), Some("Copied 2 paths"));

        // 3. Cursor on synthetic `..` parent row falls back to the active pane's current directory.
        let _ = rt.state.left.select_index(0);
        send_key(&mut rt, Key::Text("c".into()), cmd_alt);
        rt.frame(0.0);
        let clip = mem.content().expect("fallback cwd clipboard content");
        assert_eq!(clip.text(), left.to_string_lossy().as_ref());
        assert!(clip.files().is_empty());
        assert!(
            rt.state
                .status_notice
                .as_deref()
                .is_some_and(|n| n.starts_with("Copied path \""))
        );

        // 4. Empty pane background `Copy Folder Path` copies that pane's cwd and activates it.
        rt.update(|s, tx| s.handle_context_menu_action(PaneSide::Right, CTX_COPY_PANE_PATH, tx));
        rt.frame(0.0);
        assert_eq!(rt.state.active, PaneSide::Right);
        let clip = mem.content().expect("pane cwd clipboard content");
        assert_eq!(clip.text(), right.to_string_lossy().as_ref());
        assert!(clip.files().is_empty());

        // 5. Window-closed standby rejects menu-triggered path copy cleanly.
        rt.state.window_closed = true;
        let mut copied = true;
        rt.update(|s, tx| {
            copied = s.copy_selected_paths_to_clipboard(tx);
        });
        assert!(!copied);
    }

    #[test]
    fn reveal_in_finder_option_cmd_r_handles_single_batch_fallback_overflow_errors_and_standby() {
        let (_root, left, right) = temp_workspace("reveal-finder");
        std::fs::write(left.join("alpha.txt"), b"alpha").expect("write alpha");
        std::fs::write(left.join("beta.txt"), b"beta").expect("write beta");

        let mut rt = runtime_with_keys(real_dir_state(&left, &right));
        let cmd_alt = Mods::CMD | Mods::ALT;
        let alpha_path = left.join("alpha.txt");
        let beta_path = left.join("beta.txt");

        // 1. Single entry selection reveals that entry via `-R`.
        let alpha_idx = entry_index(&rt.state.left, "alpha.txt");
        let _ = rt.state.left.select_index(alpha_idx);
        send_key(&mut rt, Key::Text("r".into()), cmd_alt);
        assert_eq!(
            rt.state.last_finder_launch,
            Some(FinderLaunchRequest::Reveal(vec![alpha_path.clone()]))
        );
        assert_eq!(
            rt.state.status_notice.as_deref(),
            Some("Revealed \"alpha.txt\" in Finder")
        );

        // 2. Multi-selection reveals all selected items in one batch.
        let beta_idx = entry_index(&rt.state.left, "beta.txt");
        assert!(rt.state.left.select_range_to(beta_idx));
        send_key(&mut rt, Key::Text("r".into()), cmd_alt);
        assert_eq!(
            rt.state.last_finder_launch,
            Some(FinderLaunchRequest::Reveal(vec![alpha_path, beta_path]))
        );
        assert_eq!(
            rt.state.status_notice.as_deref(),
            Some("Revealed 2 items in Finder")
        );

        // 3. Cursor on `..` (no real entry selected) falls back to opening the active pane's cwd.
        let _ = rt.state.left.select_index(0);
        send_key(&mut rt, Key::Text("r".into()), cmd_alt);
        assert_eq!(
            rt.state.last_finder_launch,
            Some(FinderLaunchRequest::OpenDir(left.clone()))
        );
        assert!(
            rt.state
                .status_notice
                .as_deref()
                .is_some_and(|n| n.ends_with(" in Finder"))
        );

        // 4. Selection exceeding MAX_REVEAL_BATCH falls back to opening cwd with a clear notice.
        let mut many_entries = vec![DirEntry::from_parts(
            "..".to_owned(),
            left.parent().unwrap_or(&left).to_path_buf(),
            EntryKind::Parent,
            None,
            "—".to_owned(),
        )];
        for idx in 0..=MAX_REVEAL_BATCH {
            let name = format!("item-{idx:03}.txt");
            many_entries.push(DirEntry::from_parts(
                name.clone(),
                left.join(&name),
                EntryKind::File,
                Some(1),
                "—".to_owned(),
            ));
        }
        rt.state.left = PaneState::with_entries(left.clone(), many_entries, 1);
        assert!(rt.state.left.select_all());
        assert_eq!(rt.state.left.action_target_count(), MAX_REVEAL_BATCH + 1);
        send_key(&mut rt, Key::Text("r".into()), cmd_alt);
        assert_eq!(
            rt.state.last_finder_launch,
            Some(FinderLaunchRequest::OpenDir(left.clone()))
        );
        assert!(
            rt.state
                .status_notice
                .as_deref()
                .is_some_and(|n| n.contains("exceeds reveal limit"))
        );

        // 5. Unreadable pane refuses Open in Finder with explicit status notice.
        rt.state.last_finder_launch = None;
        rt.state.right.load_state = PaneLoadState::Error("Permission denied".to_owned());
        rt.update(|s, tx| {
            assert!(!s.open_pane_in_finder(PaneSide::Right, tx));
        });
        assert!(rt.state.last_finder_launch.is_none());
        assert_eq!(
            rt.state.status_notice.as_deref(),
            Some("Cannot open in Finder: directory unavailable")
        );

        // 6. Launch errors surface cleanly in the status bar.
        rt.state.finish_finder_launch(
            &FinderDispatch::Reveal {
                paths: vec![left.join("gone.txt")],
                single_name: Some("gone.txt".to_owned()),
            },
            Err(FinderLaunchError::PathNotFound {
                path: left.join("gone.txt"),
            }),
        );
        assert!(
            rt.state
                .status_notice
                .as_deref()
                .is_some_and(|n| n.contains("\"gone.txt\" no longer exists"))
        );

        // 7. Window-closed standby ignores Reveal/Open in Finder cleanly.
        rt.state.last_finder_launch = None;
        rt.state.window_closed = true;
        rt.update(|s, tx| {
            assert!(!s.reveal_active_in_finder(tx));
            assert!(!s.open_pane_in_finder(PaneSide::Left, tx));
        });
        assert!(rt.state.last_finder_launch.is_none());
    }

    #[test]
    fn external_shortcuts_yield_to_inline_text_inputs_and_modal_overlays() {
        let (_root, left, right) = temp_workspace("external-modal-guard");
        std::fs::write(left.join("doc.txt"), b"doc").expect("write doc");

        let mem = rune::clipboard::memory();
        let mut rt = runtime_with_keys(real_dir_state(&left, &right));
        rt.use_clipboard(&mem);
        let cmd_alt = Mods::CMD | Mods::ALT;

        // 1. Bookmarks popover blocks `⌥⌘C` and `⌥⌘R`.
        rt.update(|s, tx| {
            let _ = s.open_bookmarks_popover(tx);
        });
        send_key(&mut rt, Key::Text("c".into()), cmd_alt);
        send_key(&mut rt, Key::Text("r".into()), cmd_alt);
        rt.frame(0.0);
        assert!(mem.content().is_none());
        assert!(rt.state.last_finder_launch.is_none());
        rt.state.close_bookmarks_popover();

        // 2. Terminal picker popover blocks `⌥⌘C` and `⌥⌘R`.
        rt.state.open_terminal_picker_with_items(Vec::new());
        send_key(&mut rt, Key::Text("c".into()), cmd_alt);
        send_key(&mut rt, Key::Text("r".into()), cmd_alt);
        rt.frame(0.0);
        assert!(mem.content().is_none());
        assert!(rt.state.last_finder_launch.is_none());
        rt.state.close_terminal_picker();

        // 3. Conflict banner blocks `⌥⌘C` and `⌥⌘R`.
        rt.state.pending_conflict = Some(ConflictPrompt::single(ConflictInfo {
            kind: TransferKind::Copy,
            src: left.join("doc.txt"),
            dst_dir: right.clone(),
            target_name: "doc.txt".to_owned(),
            allow_overwrite: true,
        }));
        send_key(&mut rt, Key::Text("c".into()), cmd_alt);
        send_key(&mut rt, Key::Text("r".into()), cmd_alt);
        rt.frame(0.0);
        assert!(mem.content().is_none());
        assert!(rt.state.last_finder_launch.is_none());
        rt.state.pending_conflict = None;

        // 4. Focused inline text input yields cleanly (`on_key_capture` returns `false`).
        let mut rt_text = runtime_with_view(real_dir_state(&left, &right));
        rt_text.use_clipboard(&mem);
        rt_text.update(|s, tx| {
            assert!(s.start_rename(tx));
        });
        rt_text.frame(0.0);
        let mut copy_consumed = true;
        let mut reveal_consumed = true;
        rt_text.update(|s, tx| {
            copy_consumed = s.on_key_capture(
                &KeyEvent {
                    key: Key::Text("c".into()),
                    mods: cmd_alt,
                },
                tx,
            );
            reveal_consumed = s.on_key_capture(
                &KeyEvent {
                    key: Key::Text("r".into()),
                    mods: cmd_alt,
                },
                tx,
            );
        });
        assert!(!copy_consumed);
        assert!(!reveal_consumed);
        assert!(mem.content().is_none());
        assert!(rt_text.state.last_finder_launch.is_none());
    }

    #[test]
    fn external_context_menus_expose_copy_path_and_finder_actions_and_dispatch() {
        let (_root, left, right) = temp_workspace("external-ctx");
        let sub_dir = left.join("subdir");
        std::fs::create_dir(&sub_dir).expect("create subdir");
        let file_path = left.join("notes.md");
        std::fs::write(&file_path, b"notes").expect("write notes");

        let mem = rune::clipboard::memory();
        let mut rt = runtime_with_keys(real_dir_state(&left, &right));
        rt.use_clipboard(&mem);

        // 1. Single file entry includes Reveal in Finder & Copy Path (and omits Open in Terminal).
        let file_entry = rt
            .state
            .left
            .entries
            .iter()
            .find(|e| e.name == "notes.md")
            .cloned()
            .expect("notes.md entry");
        let file_menu = rt.state.build_entry_context_menu(&file_entry);
        assert!(file_menu.find(CTX_OPEN_TERMINAL_ENTRY).is_none());
        assert_eq!(
            file_menu.find(CTX_REVEAL_IN_FINDER).map(|i| i.title()),
            Some("Reveal in Finder")
        );
        assert_eq!(
            file_menu.find(CTX_COPY_PATH).map(|i| i.title()),
            Some("Copy Path")
        );

        // 2. Regular directory entry includes Open in Terminal, Reveal in Finder, and Copy Path.
        let dir_entry = rt
            .state
            .left
            .entries
            .iter()
            .find(|e| e.name == "subdir")
            .cloned()
            .expect("subdir entry");
        let dir_menu = rt.state.build_entry_context_menu(&dir_entry);
        assert!(dir_menu.find(CTX_OPEN_TERMINAL_ENTRY).is_some());
        assert!(dir_menu.find(CTX_REVEAL_IN_FINDER).is_some());
        assert!(dir_menu.find(CTX_COPY_PATH).is_some());

        // 3. Batch multi-selection menu includes Reveal in Finder & Copy N Paths.
        let batch_menu = rt.state.build_batch_context_menu(2);
        assert_eq!(
            batch_menu.find(CTX_REVEAL_IN_FINDER).map(|i| i.title()),
            Some("Reveal in Finder")
        );
        assert_eq!(
            batch_menu.find(CTX_COPY_PATH).map(|i| i.title()),
            Some("Copy 2 Paths")
        );

        // 4. Synthetic `..` parent menu stays minimal and omits Finder/Copy Path items.
        let parent_menu = rt.state.build_parent_context_menu(PaneSide::Left);
        assert!(parent_menu.find(CTX_REVEAL_IN_FINDER).is_none());
        assert!(parent_menu.find(CTX_COPY_PATH).is_none());
        assert!(parent_menu.find(CTX_OPEN_FINDER_PANE).is_none());
        assert!(parent_menu.find(CTX_COPY_PANE_PATH).is_none());

        // 5. Empty pane background menu exposes Open in Finder & Copy Folder Path, and disables
        // only Open in Finder (while keeping Copy Folder Path enabled) on unreadable panes.
        let pane_ok = rt.state.build_pane_context_menu(PaneSide::Left, 0);
        assert_eq!(
            pane_ok
                .find(CTX_OPEN_FINDER_PANE)
                .map(|i| (i.title(), i.is_enabled())),
            Some(("Open in Finder", true))
        );
        assert_eq!(
            pane_ok
                .find(CTX_COPY_PANE_PATH)
                .map(|i| (i.title(), i.is_enabled())),
            Some(("Copy Folder Path", true))
        );

        rt.state.right.load_state = PaneLoadState::Error("Unavailable".to_owned());
        let pane_err = rt.state.build_pane_context_menu(PaneSide::Right, 0);
        assert!(
            pane_err
                .find(CTX_OPEN_FINDER_PANE)
                .is_some_and(|i| !i.is_enabled())
        );
        assert!(
            pane_err
                .find(CTX_COPY_PANE_PATH)
                .is_some_and(|i| i.is_enabled())
        );

        // 6. Dispatching row/pane actions executes Reveal in Finder, Open in Finder, and Copy Path.
        let file_idx = entry_index(&rt.state.left, "notes.md");
        let _ = rt.state.left.select_index(file_idx);
        rt.update(|s, tx| {
            s.handle_context_menu_action(PaneSide::Left, CTX_REVEAL_IN_FINDER, tx);
        });
        assert_eq!(
            rt.state.last_finder_launch,
            Some(FinderLaunchRequest::Reveal(vec![file_path.clone()]))
        );

        rt.update(|s, tx| {
            s.handle_context_menu_action(PaneSide::Left, CTX_COPY_PATH, tx);
        });
        rt.frame(0.0);
        assert_eq!(
            mem.content().map(|c| c.text().to_owned()),
            Some(file_path.to_string_lossy().into_owned())
        );

        rt.update(|s, tx| {
            s.handle_context_menu_action(PaneSide::Left, CTX_OPEN_FINDER_PANE, tx);
        });
        assert_eq!(
            rt.state.last_finder_launch,
            Some(FinderLaunchRequest::OpenDir(left))
        );
    }
}
