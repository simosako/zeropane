//! Per-pane directory state, cursor navigation, and viewport scroll math.

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use crate::dir_size::{DirSizeResult, PaneDirSizeResult};
use crate::fs::{self, DirEntry, EntryKind, SortColumn, SortSpec};
use crate::location::{Location, SshTarget};

/// Fixed row height in logical points for virtualized pane listings.
pub const ROW_HEIGHT: f32 = 28.0;

/// Default visible row count assumed for `PageUp`/`PageDown` before layout reports viewport height.
const DEFAULT_PAGE_ROWS: usize = 16;

/// Maximum number of back or forward directory history entries retained per pane.
pub const MAX_HISTORY_LEN: usize = 64;

/// A single directory navigation history snapshot preserving cursor proximity.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HistoryEntry {
    pub dir: Location,
    pub selected_name: Option<String>,
}

/// Identifies one of the two side-by-side file panes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PaneSide {
    Left,
    Right,
}

impl PaneSide {
    /// Returns the opposite pane side.
    #[must_use]
    pub const fn opposite(self) -> Self {
        match self {
            Self::Left => Self::Right,
            Self::Right => Self::Left,
        }
    }

    /// Stable key prefix used for Rune element keys and scroll containers.
    #[must_use]
    pub const fn key_prefix(self) -> &'static str {
        match self {
            Self::Left => "pane-left",
            Self::Right => "pane-right",
        }
    }

    /// Stable scroll viewport key used with `Tx::scroll_to_y`.
    #[must_use]
    pub const fn scroll_key(self) -> &'static str {
        match self {
            Self::Left => "pane-left-scroll",
            Self::Right => "pane-right-scroll",
        }
    }

    /// Stable element key for this pane's inline quick-filter text input.
    #[must_use]
    pub const fn filter_input_key(self) -> &'static str {
        match self {
            Self::Left => "pane-left-filter-input",
            Self::Right => "pane-right-filter-input",
        }
    }
}

/// Aggregated summary of the active selection within a pane.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SelectionSummary {
    /// Total number of selected non-parent entries.
    pub count: usize,
    /// Combined byte size of selected entries with known sizes (regular files + calculated dirs/apps).
    pub known_bytes: u64,
    /// Number of selected entries contributing to `known_bytes`.
    pub known_count: usize,
    /// Whether any included calculated directory/bundle size was partial.
    pub any_partial: bool,
}

/// Loading lifecycle of a pane's directory read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PaneLoadState {
    Loading,
    Ready,
    Error(String),
}

/// Independent state for a single directory pane.
#[derive(Clone, Debug)]
pub struct PaneState {
    pub cwd: Location,
    /// Cached canonical path of `cwd` resolved off the UI thread during local directory loads.
    pub canonical_cwd: Option<PathBuf>,
    /// Cached POSIX device ID (`st_dev`) of `cwd` captured off the UI thread during local directory loads.
    pub dev_id: Option<u64>,
    /// Cached POSIX device ID (`st_dev`) of `cwd.parent()` captured off the UI thread during local loads.
    pub parent_dev_id: Option<u64>,
    /// `true` when the latest remote directory listing stopped at the safety entry cap.
    pub truncated: bool,
    pub entries: Vec<DirEntry>,
    /// Loaded entries currently excluded from `entries` by hidden-files toggle or quick filter
    /// (moved by value with zero entry cloning).
    stashed_entries: Vec<DirEntry>,
    /// Active case-insensitive substring quick-filter query for this pane's current directory.
    pub filter_query: String,
    /// Whether this pane's inline quick-filter bar is explicitly open.
    pub filter_open: bool,
    /// Bounded per-pane Back navigation history stack (newest at back).
    back_history: VecDeque<HistoryEntry>,
    /// Bounded per-pane Forward navigation history stack (newest at back).
    forward_history: VecDeque<HistoryEntry>,
    /// Independent per-pane sort column and direction (defaults to `Name` ascending).
    pub sort: SortSpec,
    pub selected: usize,
    /// Explicitly multi-selected entry locations (empty during standard single-item browsing; never
    /// contains the synthetic `..` parent row).
    selected_paths: HashSet<Location>,
    /// Row anchor for `Shift+Arrow` and `Shift+Click` contiguous range selection.
    selection_anchor: Option<usize>,
    /// Latest vertical scroll offset shared lock-free with `El::on_scroll_offset` so manual
    /// scrolling triggers zero view rebuilds while keyboard navigation stays viewport-aware.
    pub scroll_y: Arc<AtomicU32>,
    pub viewport_height: f32,
    pub load_gen: u64,
    pub load_state: PaneLoadState,
    pub pending_select_name: Option<String>,
    /// Optional fallback selection index used by in-place reloads after file operations.
    pub pending_fallback_index: Option<usize>,
    /// Bumped whenever entry rows or selection styling change so virtual rows stay fresh.
    pub revision: u64,
    /// On-demand calculated total size for `cwd` (in-memory only; cleared on navigate/refresh).
    pub dir_total_size: Option<DirSizeResult>,
    /// In-memory map of on-demand calculated sizes for immediate child directories/`.app` bundles
    /// in `cwd` (cleared on navigate/refresh; enables instant Quick Look reuse).
    calculated_dir_sizes: HashMap<PathBuf, DirSizeResult>,
}

impl PaneState {
    /// Creates a new pane initialized at `cwd` in the `Loading` state.
    #[must_use]
    pub fn new(cwd: impl Into<Location>) -> Self {
        Self {
            cwd: cwd.into(),
            canonical_cwd: None,
            dev_id: None,
            parent_dev_id: None,
            truncated: false,
            entries: Vec::new(),
            stashed_entries: Vec::new(),
            filter_query: String::new(),
            filter_open: false,
            back_history: VecDeque::new(),
            forward_history: VecDeque::new(),
            sort: SortSpec::default(),
            selected: 0,
            selected_paths: HashSet::new(),
            selection_anchor: None,
            scroll_y: Arc::new(AtomicU32::new(0.0_f32.to_bits())),
            viewport_height: DEFAULT_PAGE_ROWS as f32 * ROW_HEIGHT,
            load_gen: 0,
            load_state: PaneLoadState::Loading,
            pending_select_name: None,
            pending_fallback_index: None,
            revision: 1,
            dir_total_size: None,
            calculated_dir_sizes: HashMap::new(),
        }
    }

    /// Creates a pre-populated pane for deterministic scenes and tests.
    #[cfg(any(test, feature = "devtools"))]
    #[must_use]
    pub fn with_entries(cwd: impl Into<Location>, entries: Vec<DirEntry>, selected: usize) -> Self {
        let clamped = if entries.is_empty() {
            0
        } else {
            selected.min(entries.len() - 1)
        };
        let mut pane = Self::new(cwd);
        pane.entries = entries;
        pane.selected = clamped;
        pane.load_gen = 1;
        pane.load_state = PaneLoadState::Ready;
        pane
    }

    /// Borrows the current directory as a local [`Path`] when this pane is showing a local folder.
    #[must_use]
    pub fn local_cwd(&self) -> Option<&Path> {
        self.cwd.as_local_path()
    }

    /// Returns `true` when this pane is displaying a remote SSH directory.
    #[must_use]
    pub const fn is_remote(&self) -> bool {
        self.cwd.is_remote()
    }

    /// Returns `true` when this pane is browsing inside a read-only virtual `.zip` archive.
    #[must_use]
    pub const fn is_zip(&self) -> bool {
        self.cwd.is_zip()
    }

    /// Borrows this pane's remote [`SshTarget`] when displaying an SSH directory.
    #[must_use]
    pub const fn ssh_target(&self) -> Option<&SshTarget> {
        self.cwd.ssh_target()
    }

    /// Borrows the enclosing local `.zip` archive path when displaying a virtual `.zip` pane.
    #[must_use]
    pub fn zip_archive_path(&self) -> Option<&Path> {
        self.cwd.zip_archive_path()
    }

    /// Reads the latest tracked vertical scroll offset in logical points.
    #[must_use]
    pub fn current_scroll_y(&self) -> f32 {
        f32::from_bits(self.scroll_y.load(Ordering::Relaxed))
    }

    /// Stores the latest vertical scroll offset in logical points.
    pub fn set_scroll_y(&self, y: f32) {
        self.scroll_y.store(y.max(0.0).to_bits(), Ordering::Relaxed);
    }

    /// Returns `true` when this pane has at least one Back history entry.
    #[must_use]
    pub fn can_go_back(&self) -> bool {
        !self.back_history.is_empty()
    }

    /// Returns `true` when this pane has at least one Forward history entry.
    #[must_use]
    pub fn can_go_forward(&self) -> bool {
        !self.forward_history.is_empty()
    }

    /// Captures the pane's current directory and selected non-parent entry name for history.
    #[must_use]
    pub fn current_history_entry(&self) -> HistoryEntry {
        let selected_name = self
            .selected_entry()
            .filter(|entry| entry.kind != EntryKind::Parent)
            .map(|entry| entry.name.clone());
        HistoryEntry {
            dir: self.cwd.clone(),
            selected_name,
        }
    }

    fn push_bounded_history(stack: &mut VecDeque<HistoryEntry>, entry: HistoryEntry) {
        if stack.len() >= MAX_HISTORY_LEN {
            stack.pop_front();
        }
        stack.push_back(entry);
    }

    /// Records the current directory onto the back stack when navigating to a different directory,
    /// clearing the forward stack and respecting [`MAX_HISTORY_LEN`].
    pub fn record_history(&mut self, target_dir: &Location) {
        if *target_dir == self.cwd {
            return;
        }
        let current = self.current_history_entry();
        Self::push_bounded_history(&mut self.back_history, current);
        self.forward_history.clear();
    }

    /// Pops the most recent Back history entry and pushes the current directory onto Forward.
    pub fn pop_back_push_forward(&mut self) -> Option<HistoryEntry> {
        let target = self.back_history.pop_back()?;
        let current = self.current_history_entry();
        Self::push_bounded_history(&mut self.forward_history, current);
        Some(target)
    }

    /// Pops the most recent Forward history entry and pushes the current directory onto Back.
    pub fn pop_forward_push_back(&mut self) -> Option<HistoryEntry> {
        let target = self.forward_history.pop_back()?;
        let current = self.current_history_entry();
        Self::push_bounded_history(&mut self.back_history, current);
        Some(target)
    }

    /// Rewrites matching local or remote directory path prefixes across both history stacks
    /// (e.g., after inline rename).
    pub fn rewrite_history_prefix(&mut self, rewrite: impl Fn(&Location) -> Option<Location>) {
        for entry in self
            .back_history
            .iter_mut()
            .chain(self.forward_history.iter_mut())
        {
            if let Some(updated) = rewrite(&entry.dir) {
                entry.dir = updated;
            }
        }
    }

    /// Marks the start of a new directory navigation, returning the new generation token.
    pub fn begin_navigation(
        &mut self,
        target_dir: impl Into<Location>,
        select_child_name: Option<String>,
    ) -> u64 {
        self.load_gen = self.load_gen.wrapping_add(1).max(1);
        self.cwd = target_dir.into();
        self.canonical_cwd = None;
        self.dev_id = None;
        self.parent_dev_id = None;
        self.truncated = false;
        self.stashed_entries.clear();
        self.filter_query.clear();
        self.filter_open = false;
        self.pending_select_name = select_child_name;
        self.pending_fallback_index = None;
        self.selected_paths.clear();
        self.selection_anchor = None;
        self.dir_total_size = None;
        self.calculated_dir_sizes.clear();
        self.load_state = PaneLoadState::Loading;
        self.bump_revision();
        self.load_gen
    }

    /// Marks the start of an in-place directory refresh after a file mutation.
    ///
    /// Keeps existing rows visible while the worker re-reads the directory, then selects
    /// `select_name` if found or preserves cursor proximity near `fallback_index`.
    pub fn begin_refresh(&mut self, select_name: Option<String>, fallback_index: usize) -> u64 {
        self.load_gen = self.load_gen.wrapping_add(1).max(1);
        self.pending_select_name = select_name;
        self.pending_fallback_index = Some(fallback_index);
        self.dir_total_size = None;
        self.calculated_dir_sizes.clear();
        self.load_gen
    }

    /// Applies an asynchronous directory listing result if `generation` matches the latest request,
    /// updating cached device IDs, partitioning hidden dotfiles and active quick-filter exclusions,
    /// and sorting by this pane's `sort`.
    ///
    /// Returns `true` when the state changed (stale results are ignored and return `false`).
    pub fn apply_listing_result(
        &mut self,
        generation: u64,
        result: Result<fs::DirListing, String>,
        show_hidden: bool,
    ) -> bool {
        if generation != self.load_gen {
            return false;
        }
        self.dir_total_size = None;
        self.calculated_dir_sizes.clear();
        let fallback_index = self.pending_fallback_index.take();
        match result {
            Ok(listing) => {
                self.canonical_cwd = listing.canonical_cwd;
                self.dev_id = listing.dev_id;
                self.parent_dev_id = listing.parent_dev_id;
                self.truncated = listing.truncated;
                let raw_entries = listing.entries;
                self.stashed_entries.clear();
                let filter_lower = self.filter_query.to_lowercase();
                let mut visible = if show_hidden && filter_lower.is_empty() {
                    raw_entries
                } else {
                    let mut kept = Vec::with_capacity(raw_entries.len());
                    for entry in raw_entries {
                        if entry_matches_view(&entry, show_hidden, &filter_lower) {
                            kept.push(entry);
                        } else {
                            self.stashed_entries.push(entry);
                        }
                    }
                    kept
                };
                fs::sort_entries(&mut visible, self.sort);

                let desired_name = self.pending_select_name.take();
                let next_selected = desired_name
                    .as_deref()
                    .and_then(|name| visible.iter().position(|entry| entry.name == name))
                    .unwrap_or_else(|| {
                        if let Some(fallback) = fallback_index {
                            fallback
                        } else if !filter_lower.is_empty() {
                            visible
                                .iter()
                                .position(|entry| entry.kind != EntryKind::Parent)
                                .unwrap_or(0)
                        } else {
                            0
                        }
                    });
                self.entries = visible;
                self.selected = if self.entries.is_empty() {
                    0
                } else {
                    next_selected.min(self.entries.len() - 1)
                };
                if fallback_index.is_none() {
                    self.selected_paths.clear();
                    self.selection_anchor = None;
                    self.set_scroll_y(0.0);
                } else {
                    self.prune_selection_to_visible();
                    self.clamp_scroll_to_bounds();
                }
                self.load_state = PaneLoadState::Ready;
            }
            Err(message) => {
                self.canonical_cwd = None;
                self.dev_id = None;
                self.parent_dev_id = None;
                self.truncated = false;
                self.pending_select_name = None;
                self.entries.clear();
                self.stashed_entries.clear();
                self.selected = 0;
                self.selected_paths.clear();
                self.selection_anchor = None;
                self.set_scroll_y(0.0);
                self.load_state = PaneLoadState::Error(message);
            }
        }
        self.bump_revision();
        true
    }

    /// Applies an asynchronous directory load result if `generation` matches the latest request,
    /// partitioning hidden dotfiles and active quick-filter exclusions and sorting by this pane's `sort`.
    ///
    /// Returns `true` when the state changed (stale results are ignored and return `false`).
    #[cfg(test)]
    pub fn apply_load_result(
        &mut self,
        generation: u64,
        result: Result<Vec<DirEntry>, String>,
        show_hidden: bool,
    ) -> bool {
        let mapped = result.map(|entries| fs::DirListing {
            entries,
            dev_id: None,
            parent_dev_id: None,
            canonical_cwd: None,
            truncated: false,
        });
        self.apply_listing_result(generation, mapped, show_hidden)
    }

    /// Shows or hides dotfiles in memory without disk I/O or entry cloning, composing with any
    /// active quick filter on this pane.
    ///
    /// Preserves selection on the same entry when still visible (or clamps to the nearest surviving
    /// row when the selected entry becomes hidden). Returns `true` if visible rows changed.
    pub fn set_show_hidden(&mut self, show_hidden: bool) -> bool {
        self.repartition_entries(show_hidden, false)
    }

    /// Updates this pane's in-memory case-insensitive substring quick filter with zero disk I/O
    /// and zero entry cloning.
    ///
    /// Returns `true` when visible rows or selection changed.
    pub fn set_filter_query(&mut self, query: String, show_hidden: bool) -> bool {
        if self.filter_query == query {
            return false;
        }
        let prefer_real_match = !query.is_empty();
        self.filter_query = query;
        self.repartition_entries(show_hidden, prefer_real_match)
    }

    /// Clears this pane's quick-filter query and closes the filter bar, restoring any filtered-out
    /// entries matching `show_hidden` in memory without disk I/O.
    ///
    /// Returns `true` if the filter was open or non-empty.
    pub fn clear_filter(&mut self, show_hidden: bool) -> bool {
        if !self.filter_open && self.filter_query.is_empty() {
            return false;
        }
        self.filter_open = false;
        let had_query = !self.filter_query.is_empty();
        self.filter_query.clear();
        if had_query {
            let _ = self.repartition_entries(show_hidden, false);
        }
        true
    }

    /// Returns `true` when this pane has a non-empty quick-filter query applied.
    #[must_use]
    pub fn has_active_filter(&self) -> bool {
        !self.filter_query.is_empty()
    }

    /// Returns `true` when this pane should render its inline quick-filter bar.
    #[must_use]
    pub fn shows_filter_bar(&self) -> bool {
        self.filter_open || !self.filter_query.is_empty()
    }

    /// Returns total real filesystem items respecting `show_hidden` (both visible and filtered-out),
    /// with zero allocations.
    #[must_use]
    pub fn unfiltered_item_count(&self, show_hidden: bool) -> usize {
        self.entries
            .iter()
            .chain(self.stashed_entries.iter())
            .filter(|entry| {
                entry.kind != EntryKind::Parent && (show_hidden || !fs::is_hidden_entry(entry))
            })
            .count()
    }

    /// Moves entries between `entries` and `stashed_entries` by value (zero cloning) to match
    /// `(show_hidden, self.filter_query)`, re-sorting visible rows and preserving selection.
    fn repartition_entries(&mut self, show_hidden: bool, prefer_real_match: bool) -> bool {
        let prev_selected = self
            .selected_entry()
            .map(|entry| (entry.kind, entry.name.clone()));
        let anchor_path = self
            .selection_anchor
            .and_then(|idx| self.entries.get(idx))
            .map(|entry| entry.path.clone());
        let prev_index = self.selected;

        let filter_lower = self.filter_query.to_lowercase();
        let existing_visible = std::mem::take(&mut self.entries);
        let existing_stashed = std::mem::take(&mut self.stashed_entries);

        let mut next_visible = Vec::with_capacity(existing_visible.len());
        let mut next_stashed = Vec::with_capacity(existing_stashed.len());
        let mut membership_changed = false;

        for entry in existing_visible {
            if entry_matches_view(&entry, show_hidden, &filter_lower) {
                next_visible.push(entry);
            } else {
                next_stashed.push(entry);
                membership_changed = true;
            }
        }
        for entry in existing_stashed {
            if entry_matches_view(&entry, show_hidden, &filter_lower) {
                next_visible.push(entry);
                membership_changed = true;
            } else {
                next_stashed.push(entry);
            }
        }

        if membership_changed {
            fs::sort_entries(&mut next_visible, self.sort);
        }

        self.entries = next_visible;
        self.stashed_entries = next_stashed;

        if prefer_real_match && !filter_lower.is_empty() {
            if self.entries.is_empty() {
                self.selected = 0;
            } else {
                let preserved_real = prev_selected
                    .as_ref()
                    .filter(|(kind, _)| *kind != EntryKind::Parent)
                    .and_then(|(_, name)| {
                        self.entries.iter().position(|entry| entry.name == *name)
                    });
                self.selected = preserved_real
                    .or_else(|| {
                        self.entries
                            .iter()
                            .position(|entry| entry.kind != EntryKind::Parent)
                    })
                    .unwrap_or(0);
            }
        } else {
            let prev_name = prev_selected.as_ref().map(|(_, name)| name.as_str());
            self.restore_selection_after_transform(prev_name, prev_index);
        }

        let selection_changed = self.selected != prev_index;
        if !membership_changed && !selection_changed {
            return false;
        }

        self.restore_anchor_by_path(anchor_path.as_ref());
        self.prune_selection_to_visible();
        self.clamp_scroll_to_bounds();
        self.bump_revision();
        true
    }

    /// Switches or reverses this pane's sort column in memory without disk I/O.
    ///
    /// Preserves selection on the currently selected entry when present.
    #[cfg(test)]
    pub fn toggle_sort_column(&mut self, column: SortColumn) -> bool {
        self.set_sort(self.sort.toggled(column))
    }

    /// Applies an explicit `SortSpec` to this pane in memory, preserving the selected entry.
    pub fn set_sort(&mut self, sort: SortSpec) -> bool {
        if self.sort == sort {
            return false;
        }
        self.sort = sort;
        self.resort_preserving_selection(false);
        self.bump_revision();
        true
    }

    fn resort_preserving_selection(&mut self, clamp_scroll: bool) {
        let selected_name = self.selected_entry().map(|entry| entry.name.clone());
        let anchor_path = self
            .selection_anchor
            .and_then(|idx| self.entries.get(idx))
            .map(|entry| entry.path.clone());
        let prev_index = self.selected;
        fs::sort_entries(&mut self.entries, self.sort);
        self.restore_selection_after_transform(selected_name.as_deref(), prev_index);
        self.restore_anchor_by_path(anchor_path.as_ref());
        self.prune_selection_to_visible();
        if clamp_scroll {
            self.clamp_scroll_to_bounds();
        }
    }

    fn restore_anchor_by_path(&mut self, anchor_path: Option<&Location>) {
        self.selection_anchor =
            anchor_path.and_then(|path| self.entries.iter().position(|entry| entry.path == *path));
    }

    fn restore_selection_after_transform(&mut self, selected_name: Option<&str>, fallback: usize) {
        if self.entries.is_empty() {
            self.selected = 0;
            return;
        }
        let next = selected_name
            .and_then(|name| self.entries.iter().position(|entry| entry.name == name))
            .unwrap_or(fallback);
        self.selected = next.min(self.entries.len() - 1);
    }

    fn clamp_scroll_to_bounds(&self) {
        let max_scroll = (self.entries.len() as f32 * ROW_HEIGHT - self.viewport_height).max(0.0);
        let clamped_y = self.current_scroll_y().min(max_scroll);
        self.set_scroll_y(clamped_y);
    }

    /// Returns the currently selected entry, if any.
    #[must_use]
    pub fn selected_entry(&self) -> Option<&DirEntry> {
        self.entries.get(self.selected)
    }

    /// Returns the number of real filesystem items (excluding the synthetic `..` parent row).
    #[must_use]
    pub fn item_count(&self) -> usize {
        self.entries
            .iter()
            .filter(|entry| entry.kind != EntryKind::Parent)
            .count()
    }

    /// Selects a specific row index (clamped) and clears any active multi-selection.
    /// Returns `true` if the cursor or multi-selection changed.
    pub fn select_index(&mut self, index: usize) -> bool {
        if self.entries.is_empty() {
            return self.clear_selection();
        }
        let clamped = index.min(self.entries.len() - 1);
        let cleared = self.clear_selection();
        if clamped == self.selected {
            return cleared;
        }
        self.selected = clamped;
        self.bump_revision();
        true
    }

    /// Returns `true` when explicit multi-selection is active on this pane.
    #[cfg(test)]
    #[must_use]
    pub fn has_multi_selection(&self) -> bool {
        !self.selected_paths.is_empty()
    }

    fn is_selected_non_parent(&self, entry: &DirEntry) -> bool {
        entry.kind != EntryKind::Parent && self.selected_paths.contains(&entry.path)
    }

    /// Returns `true` when `index` refers to a non-parent entry in the multi-selection set.
    #[must_use]
    pub fn is_multi_selected(&self, index: usize) -> bool {
        self.entries
            .get(index)
            .is_some_and(|entry| self.is_selected_non_parent(entry))
    }

    /// Returns `true` when `index` should render as selected (in single-item mode, the cursor row;
    /// in multi-selection mode, any row present in `selected_paths`).
    #[must_use]
    pub fn is_row_selected(&self, index: usize) -> bool {
        if self.selected_paths.is_empty() {
            index == self.selected && index < self.entries.len()
        } else {
            self.is_multi_selected(index)
        }
    }

    /// Clears the multi-selection set and anchor. Returns `true` if multi-selection was active.
    pub fn clear_selection(&mut self) -> bool {
        self.selection_anchor = None;
        if self.selected_paths.is_empty() {
            return false;
        }
        self.selected_paths.clear();
        self.bump_revision();
        true
    }

    /// Drops any selected paths that are no longer present in `self.entries`.
    pub fn prune_selection_to_visible(&mut self) {
        if !self.selected_paths.is_empty() {
            if self.selected_paths.len() <= 8 {
                self.selected_paths.retain(|path| {
                    self.entries
                        .iter()
                        .any(|entry| entry.kind != EntryKind::Parent && entry.path == *path)
                });
            } else {
                let visible: HashSet<&Location> = self
                    .entries
                    .iter()
                    .filter(|entry| entry.kind != EntryKind::Parent)
                    .map(|entry| &entry.path)
                    .collect();
                self.selected_paths.retain(|path| visible.contains(path));
            }
        }
        if self.selected_paths.is_empty() {
            self.selection_anchor = None;
        } else if let Some(anchor) = self.selection_anchor
            && anchor >= self.entries.len()
        {
            self.selection_anchor = self.entries.len().checked_sub(1);
        }
    }

    /// Extends or contracts a contiguous range selection from `selection_anchor` (defaulting to
    /// the current cursor row) to `target_index` inclusively, excluding `..`.
    pub fn select_range_to(&mut self, target_index: usize) -> bool {
        if self.entries.is_empty() {
            return false;
        }
        let clamped = target_index.min(self.entries.len() - 1);
        let anchor = self
            .selection_anchor
            .unwrap_or(self.selected)
            .min(self.entries.len() - 1);
        let lo = anchor.min(clamped);
        let hi = anchor.max(clamped);

        let mut next_selected = HashSet::with_capacity(hi - lo + 1);
        for entry in &self.entries[lo..=hi] {
            if entry.kind != EntryKind::Parent {
                next_selected.insert(entry.path.clone());
            }
        }

        let changed = self.selected != clamped
            || self.selection_anchor != Some(anchor)
            || self.selected_paths != next_selected;
        self.selection_anchor = Some(anchor);
        self.selected_paths = next_selected;
        self.selected = clamped;
        if changed {
            self.bump_revision();
        }
        changed
    }

    /// Extends or contracts range selection upward by one row (`Shift+Up`).
    pub fn extend_selection_up(&mut self) -> bool {
        if self.entries.is_empty() {
            return false;
        }
        self.select_range_to(self.selected.saturating_sub(1))
    }

    /// Extends or contracts range selection downward by one row (`Shift+Down`).
    pub fn extend_selection_down(&mut self) -> bool {
        if self.entries.is_empty() {
            return false;
        }
        self.select_range_to(self.selected.saturating_add(1))
    }

    /// Toggles `index` in or out of multi-selection (`Cmd+Click`), seeding the previously focused
    /// non-parent entry if multi-selection was not yet active. Always excludes `..`.
    pub fn toggle_selection_at(&mut self, index: usize) -> bool {
        let Some(clicked) = self.entries.get(index) else {
            return false;
        };
        if clicked.kind == EntryKind::Parent {
            return false;
        }
        let clicked_path = clicked.path.clone();

        if self.selected_paths.is_empty() {
            if self.selected != index
                && let Some(prev) = self.entries.get(self.selected)
                && prev.kind != EntryKind::Parent
            {
                self.selected_paths.insert(prev.path.clone());
            }
            self.selected_paths.insert(clicked_path);
        } else if !self.selected_paths.remove(&clicked_path) {
            self.selected_paths.insert(clicked_path);
        }

        self.selected = index;
        self.selection_anchor = (!self.selected_paths.is_empty()).then_some(index);
        self.bump_revision();
        true
    }

    /// Adds all visible non-parent (`..`) entries to the multi-selection set (`Cmd+A`).
    pub fn select_all(&mut self) -> bool {
        let mut next = HashSet::new();
        let mut first_non_parent = None;
        for (idx, entry) in self.entries.iter().enumerate() {
            if entry.kind != EntryKind::Parent {
                if first_non_parent.is_none() {
                    first_non_parent = Some(idx);
                }
                next.insert(entry.path.clone());
            }
        }
        let Some(first_idx) = first_non_parent else {
            return false;
        };
        let next_cursor = if self
            .entries
            .get(self.selected)
            .is_some_and(|entry| entry.kind == EntryKind::Parent)
        {
            first_idx
        } else {
            self.selected
        };
        let changed = self.selected_paths != next || self.selected != next_cursor;
        self.selected_paths = next;
        self.selected = next_cursor;
        self.selection_anchor = Some(first_idx);
        if changed {
            self.bump_revision();
        }
        changed
    }

    /// Borrows actionable non-parent entries in display order without cloning `DirEntry` values.
    pub fn action_target_entries(&self) -> impl Iterator<Item = &DirEntry> {
        let multi = !self.selected_paths.is_empty();
        let selected = self.selected;
        self.entries
            .iter()
            .enumerate()
            .filter_map(move |(idx, entry)| {
                if entry.kind == EntryKind::Parent {
                    return None;
                }
                if multi {
                    self.selected_paths.contains(&entry.path).then_some(entry)
                } else {
                    (idx == selected).then_some(entry)
                }
            })
    }

    /// Returns the number of actionable non-parent entries without allocating.
    #[must_use]
    pub fn action_target_count(&self) -> usize {
        self.action_target_entries().count()
    }

    /// Returns the entries that file operations (`F5`/`F6`/`F8`/`Cmd+C`) should act on in display
    /// order, always excluding the synthetic `..` parent row.
    #[must_use]
    pub fn action_targets(&self) -> Vec<DirEntry> {
        self.action_target_entries().cloned().collect()
    }

    /// Returns a cached on-demand calculated size for `path` in this pane's current directory, if any.
    #[must_use]
    pub fn calculated_dir_size(&self, path: &Path) -> Option<DirSizeResult> {
        self.calculated_dir_sizes.get(path).copied()
    }

    /// Applies an on-demand calculated size to a matching directory or `.app` bundle entry in this
    /// pane (updating both visible and stashed entries), re-sorting in place when sorted by `Size`.
    pub fn apply_calculated_entry_size(&mut self, path: &Path, result: DirSizeResult) -> bool {
        let mut visible_changed = false;
        let matched = apply_size_to_slice(&mut self.entries, path, result, &mut visible_changed)
            || apply_size_to_slice(&mut self.stashed_entries, path, result, &mut false);
        if matched {
            self.calculated_dir_sizes.insert(path.to_path_buf(), result);
        }
        if visible_changed {
            self.finish_size_update_visible();
        }
        matched
    }

    /// Applies a batch of on-demand calculated sizes to matching entries in this pane (both visible
    /// and stashed), re-sorting once in place when sorted by `Size`.
    pub fn apply_calculated_entries_sizes(&mut self, updates: &[(PathBuf, DirSizeResult)]) -> bool {
        if updates.is_empty() {
            return false;
        }
        let mut visible_changed = false;
        let mut any_changed = false;

        if updates.len() <= 8 {
            for (path, result) in updates {
                let matched =
                    apply_size_to_slice(&mut self.entries, path, *result, &mut visible_changed)
                        || apply_size_to_slice(
                            &mut self.stashed_entries,
                            path,
                            *result,
                            &mut false,
                        );
                if matched {
                    self.calculated_dir_sizes.insert(path.clone(), *result);
                    any_changed = true;
                }
            }
        } else {
            let lookup: HashMap<&Path, DirSizeResult> = updates
                .iter()
                .map(|(path, result)| (path.as_path(), *result))
                .collect();
            for (entries, is_visible) in [
                (&mut self.entries, true),
                (&mut self.stashed_entries, false),
            ] {
                for entry in entries.iter_mut() {
                    if matches!(entry.kind, EntryKind::Directory | EntryKind::AppBundle)
                        && let Some(local_path) = entry.as_local_path()
                        && let Some(&result) = lookup.get(local_path)
                    {
                        let key = local_path.to_path_buf();
                        entry.apply_calculated_size(result.bytes, result.is_partial());
                        self.calculated_dir_sizes.insert(key, result);
                        visible_changed |= is_visible;
                        any_changed = true;
                    }
                }
            }
        }

        if visible_changed {
            self.finish_size_update_visible();
        }

        any_changed
    }

    fn finish_size_update_visible(&mut self) {
        if self.sort.column == SortColumn::Size {
            self.resort_preserving_selection(true);
        }
        self.bump_revision();
    }

    /// Applies a completed single-pass pane directory size calculation, storing `total` for the
    /// status bar and populating all matching immediate child directory / `.app` bundle `Size` cells.
    pub fn apply_pane_dir_size(&mut self, result: PaneDirSizeResult) -> bool {
        self.dir_total_size = Some(result.total);
        let entries_updated = self.apply_calculated_entries_sizes(&result.child_sizes);
        if !entries_updated {
            self.bump_revision();
        }
        true
    }

    /// Summarizes the active selection without allocating, including regular files and any
    /// directories or `.app` bundles whose sizes have been calculated on demand.
    #[must_use]
    pub fn selected_summary(&self) -> SelectionSummary {
        if !self.selected_paths.is_empty() {
            let mut summary = SelectionSummary::default();
            for entry in &self.entries {
                if self.is_selected_non_parent(entry) {
                    summary.count += 1;
                    if let Some(bytes) = entry.size_bytes {
                        summary.known_bytes = summary.known_bytes.saturating_add(bytes);
                        summary.known_count += 1;
                        summary.any_partial |= entry.size_partial;
                    }
                }
            }
            return summary;
        }
        match self.selected_entry() {
            Some(entry) if entry.kind != EntryKind::Parent => {
                if let Some(bytes) = entry.size_bytes {
                    SelectionSummary {
                        count: 1,
                        known_bytes: bytes,
                        known_count: 1,
                        any_partial: entry.size_partial,
                    }
                } else {
                    SelectionSummary {
                        count: 1,
                        known_bytes: 0,
                        known_count: 0,
                        any_partial: false,
                    }
                }
            }
            _ => SelectionSummary::default(),
        }
    }

    /// Moves selection down by one row.
    pub fn move_down(&mut self) -> bool {
        self.select_index(self.selected.saturating_add(1))
    }

    /// Moves selection up by one row.
    pub fn move_up(&mut self) -> bool {
        self.select_index(self.selected.saturating_sub(1))
    }

    /// Moves selection to the first row.
    pub fn move_home(&mut self) -> bool {
        self.select_index(0)
    }

    /// Moves selection to the last row.
    pub fn move_end(&mut self) -> bool {
        self.select_index(self.entries.len().saturating_sub(1))
    }

    /// Moves selection down by one page.
    pub fn page_down(&mut self) -> bool {
        let step = self.page_step();
        self.select_index(self.selected.saturating_add(step))
    }

    /// Moves selection up by one page.
    pub fn page_up(&mut self) -> bool {
        let step = self.page_step();
        self.select_index(self.selected.saturating_sub(step))
    }

    /// Selects the first non-parent (`..`) entry whose name starts with `prefix_lower`
    /// (case-insensitive).
    ///
    /// Returns `true` if a matching entry exists (even when it is already selected),
    /// and `false` when `prefix_lower` is empty or no entry matches.
    pub fn select_by_prefix(&mut self, prefix_lower: &str) -> bool {
        if prefix_lower.is_empty() {
            return false;
        }
        let Some(index) = self.entries.iter().position(|entry| {
            entry.kind != EntryKind::Parent && starts_with_ignore_case(&entry.name, prefix_lower)
        }) else {
            return false;
        };
        let _ = self.select_index(index);
        true
    }

    /// Cycles selection forward to the next non-parent (`..`) entry whose name starts with
    /// `ch_lower` (case-insensitive), wrapping around to the top of the list.
    ///
    /// Returns `true` if the selection moved to a different entry.
    pub fn cycle_by_char(&mut self, ch_lower: &str) -> bool {
        if ch_lower.is_empty() || self.entries.is_empty() {
            return false;
        }
        let current = self.selected.min(self.entries.len() - 1);
        let next = (current + 1..self.entries.len())
            .chain(0..=current)
            .find(|&idx| {
                let entry = &self.entries[idx];
                entry.kind != EntryKind::Parent && starts_with_ignore_case(&entry.name, ch_lower)
            });
        match next {
            Some(index) => self.select_index(index),
            None => false,
        }
    }

    /// Computes a new vertical scroll offset if the selected row is currently outside the viewport.
    #[must_use]
    pub fn target_scroll_for_selection(&self) -> Option<f32> {
        if self.entries.is_empty() || self.viewport_height <= 0.0 {
            return None;
        }
        let row_top = self.selected as f32 * ROW_HEIGHT;
        let row_bottom = row_top + ROW_HEIGHT;
        let view_top = self.current_scroll_y();
        let view_bottom = view_top + self.viewport_height;

        if row_top < view_top {
            Some(row_top)
        } else if row_bottom > view_bottom {
            Some((row_bottom - self.viewport_height).max(0.0))
        } else {
            None
        }
    }

    fn page_step(&self) -> usize {
        if self.viewport_height <= ROW_HEIGHT {
            DEFAULT_PAGE_ROWS
        } else {
            ((self.viewport_height / ROW_HEIGHT).floor() as usize)
                .saturating_sub(1)
                .max(1)
        }
    }

    pub fn bump_revision(&mut self) {
        self.revision = self.revision.wrapping_add(1);
    }
}

fn apply_size_to_slice(
    entries: &mut [DirEntry],
    path: &Path,
    result: DirSizeResult,
    mark_changed: &mut bool,
) -> bool {
    for entry in entries {
        if entry.as_local_path() == Some(path)
            && matches!(entry.kind, EntryKind::Directory | EntryKind::AppBundle)
        {
            entry.apply_calculated_size(result.bytes, result.is_partial());
            *mark_changed = true;
            return true;
        }
    }
    false
}

fn starts_with_ignore_case(haystack: &str, needle_lower: &str) -> bool {
    if haystack.is_ascii() {
        if !needle_lower.is_ascii() {
            return false;
        }
        return haystack
            .as_bytes()
            .get(..needle_lower.len())
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case(needle_lower.as_bytes()));
    }
    let mut hay_chars = haystack.chars().flat_map(char::to_lowercase);
    for expected in needle_lower.chars() {
        if hay_chars.next() != Some(expected) {
            return false;
        }
    }
    true
}

fn contains_ignore_case(haystack: &str, needle_lower: &str) -> bool {
    if needle_lower.is_empty() {
        return true;
    }
    if haystack.is_ascii() {
        if !needle_lower.is_ascii() {
            return false;
        }
        return haystack
            .as_bytes()
            .windows(needle_lower.len())
            .any(|window| window.eq_ignore_ascii_case(needle_lower.as_bytes()));
    }
    haystack.to_lowercase().contains(needle_lower)
}

fn entry_matches_view(entry: &DirEntry, show_hidden: bool, filter_lower: &str) -> bool {
    if entry.kind == EntryKind::Parent {
        return true;
    }
    if !show_hidden && fs::is_hidden_entry(entry) {
        return false;
    }
    contains_ignore_case(&entry.name, filter_lower)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file_entry(name: &str, size: u64) -> DirEntry {
        DirEntry::from_parts(
            name.to_owned(),
            PathBuf::from("/work").join(name),
            EntryKind::File,
            Some(size),
            "1m ago".to_owned(),
        )
    }

    fn dir_entry(name: &str) -> DirEntry {
        DirEntry::from_parts(
            name.to_owned(),
            PathBuf::from("/work").join(name),
            EntryKind::Directory,
            None,
            "1m ago".to_owned(),
        )
    }

    fn visible_names(pane: &PaneState) -> Vec<&str> {
        pane.entries.iter().map(|e| e.name.as_str()).collect()
    }

    fn target_names(pane: &PaneState) -> Vec<String> {
        pane.action_targets().into_iter().map(|e| e.name).collect()
    }

    fn sample_entries(count: usize) -> Vec<DirEntry> {
        let mut entries = vec![DirEntry::parent_row(PathBuf::from("/"))];
        for i in 0..count {
            entries.push(file_entry(&format!("file-{i:02}.rs"), 1024));
        }
        entries
    }

    #[test]
    fn cursor_navigation_clamps_and_respects_page_bounds() {
        let mut pane = PaneState::with_entries(PathBuf::from("/work"), sample_entries(25), 0);
        pane.viewport_height = ROW_HEIGHT * 10.0;

        assert!(!pane.move_up());
        assert_eq!(pane.selected, 0);

        assert!(pane.move_down());
        assert_eq!(pane.selected, 1);

        assert!(pane.page_down());
        assert_eq!(pane.selected, 10);

        assert!(pane.move_end());
        assert_eq!(pane.selected, 25);
        assert!(!pane.move_down());

        assert!(pane.page_up());
        assert_eq!(pane.selected, 16);

        assert!(pane.move_home());
        assert_eq!(pane.selected, 0);
    }

    #[test]
    fn apply_load_result_reselects_exited_child_and_drops_stale_gen() {
        let mut pane = PaneState::new(PathBuf::from("/work/src"));
        let stale_gen = pane.begin_navigation(PathBuf::from("/work"), Some("src".to_owned()));
        let active_gen =
            pane.begin_navigation(PathBuf::from("/work"), Some("file-02.rs".to_owned()));

        assert!(!pane.apply_load_result(stale_gen, Ok(sample_entries(5)), true));
        assert_eq!(pane.load_state, PaneLoadState::Loading);

        assert!(pane.apply_load_result(active_gen, Ok(sample_entries(5)), true));
        assert_eq!(pane.load_state, PaneLoadState::Ready);
        assert_eq!(
            pane.selected_entry().map(|e| e.name.as_str()),
            Some("file-02.rs")
        );
        assert_eq!(pane.item_count(), 5);
    }

    #[test]
    fn target_scroll_keeps_selected_row_in_viewport() {
        let mut pane = PaneState::with_entries(PathBuf::from("/work"), sample_entries(30), 0);
        pane.viewport_height = ROW_HEIGHT * 5.0;
        pane.set_scroll_y(0.0);

        assert_eq!(pane.target_scroll_for_selection(), None);

        pane.select_index(6);
        // Row 6 spans [6*28, 7*28]; bottom aligns at 7*28 - 5*28 = 2*28
        assert_eq!(pane.target_scroll_for_selection(), Some(2.0 * ROW_HEIGHT));

        pane.set_scroll_y(5.0 * ROW_HEIGHT);
        pane.select_index(2);
        assert_eq!(pane.target_scroll_for_selection(), Some(2.0 * ROW_HEIGHT));
    }

    #[test]
    fn begin_refresh_preserves_cursor_proximity_and_scroll_without_loading_flash() {
        let mut pane = PaneState::with_entries(PathBuf::from("/work"), sample_entries(10), 4);
        pane.viewport_height = ROW_HEIGHT * 5.0;
        pane.set_scroll_y(2.0 * ROW_HEIGHT);

        // Simulate deleting item at index 4 so only 3 entries remain after reload.
        let gen_id = pane.begin_refresh(Some("file-03.rs".to_owned()), 4);
        assert_eq!(pane.load_state, PaneLoadState::Ready);
        assert_eq!(pane.entries.len(), 11);

        let shorter = sample_entries(2); // length 3 ("..", file-00, file-01)
        assert!(pane.apply_load_result(gen_id, Ok(shorter), true));
        assert_eq!(pane.selected, 2); // clamped to last surviving row
        assert_eq!(pane.current_scroll_y(), 0.0); // clamped to max scroll for 3 rows

        // Refresh selecting a newly created name jumps to that entry.
        let gen2 = pane.begin_refresh(Some("file-04.rs".to_owned()), 1);
        assert!(pane.apply_load_result(gen2, Ok(sample_entries(6)), true));
        assert_eq!(
            pane.selected_entry().map(|e| e.name.as_str()),
            Some("file-04.rs")
        );
    }

    fn named_entries(names: &[(&str, EntryKind)]) -> Vec<DirEntry> {
        let mut entries = vec![DirEntry::parent_row(PathBuf::from("/"))];
        for &(name, kind) in names {
            entries.push(DirEntry::from_parts(
                name.to_owned(),
                PathBuf::from("/work").join(name),
                kind,
                (kind == EntryKind::File).then_some(128),
                "1m ago".to_owned(),
            ));
        }
        entries
    }

    #[test]
    fn select_by_prefix_jumps_case_insensitively_and_skips_parent() {
        let entries = named_entries(&[
            (".gitignore", EntryKind::File),
            ("Cargo.lock", EntryKind::File),
            ("Cargo.toml", EntryKind::File),
            ("README.md", EntryKind::File),
            ("src", EntryKind::Directory),
        ]);
        let mut pane = PaneState::with_entries(PathBuf::from("/work"), entries, 0);

        // Leading dot skips synthetic ".." parent row and selects ".gitignore".
        assert!(pane.select_by_prefix("."));
        assert_eq!(
            pane.selected_entry().map(|e| e.name.as_str()),
            Some(".gitignore")
        );

        // Single-character case-insensitive match picks the first "c" entry.
        assert!(pane.select_by_prefix("c"));
        assert_eq!(
            pane.selected_entry().map(|e| e.name.as_str()),
            Some("Cargo.lock")
        );

        // Multi-character prefix refines selection to Cargo.toml.
        assert!(pane.select_by_prefix("cargo.t"));
        assert_eq!(
            pane.selected_entry().map(|e| e.name.as_str()),
            Some("Cargo.toml")
        );

        // Matching an already-selected prefix still reports true without losing selection.
        let rev_before = pane.revision;
        assert!(pane.select_by_prefix("cargo.t"));
        assert_eq!(pane.revision, rev_before);

        // Non-matching query and empty query preserve current selection.
        assert!(!pane.select_by_prefix("zzz"));
        assert!(!pane.select_by_prefix(""));
        assert_eq!(
            pane.selected_entry().map(|e| e.name.as_str()),
            Some("Cargo.toml")
        );
    }

    #[test]
    fn cycle_by_char_advances_and_wraps_around_skipping_parent() {
        let entries = named_entries(&[
            ("alpha.txt", EntryKind::File),
            ("ffmpeg", EntryKind::Directory),
            ("foo.rs", EntryKind::File),
            ("format.rs", EntryKind::File),
            ("zebra.txt", EntryKind::File),
        ]);
        let mut pane = PaneState::with_entries(PathBuf::from("/work"), entries, 0);

        // Jump to first 'f' match ("ffmpeg"), then cycle through all 'f' entries and wrap around.
        assert!(pane.select_by_prefix("f"));
        assert_eq!(
            pane.selected_entry().map(|e| e.name.as_str()),
            Some("ffmpeg")
        );

        assert!(pane.cycle_by_char("f"));
        assert_eq!(
            pane.selected_entry().map(|e| e.name.as_str()),
            Some("foo.rs")
        );

        assert!(pane.cycle_by_char("f"));
        assert_eq!(
            pane.selected_entry().map(|e| e.name.as_str()),
            Some("format.rs")
        );

        // Wrap around back to "ffmpeg".
        assert!(pane.cycle_by_char("f"));
        assert_eq!(
            pane.selected_entry().map(|e| e.name.as_str()),
            Some("ffmpeg")
        );

        // Cycling a unique match or non-existent letter leaves selection unchanged and returns false.
        assert!(pane.select_by_prefix("z"));
        assert!(!pane.cycle_by_char("z"));
        assert!(!pane.cycle_by_char("q"));
        assert_eq!(
            pane.selected_entry().map(|e| e.name.as_str()),
            Some("zebra.txt")
        );
    }

    #[test]
    fn set_show_hidden_moves_dotfiles_without_io_and_preserves_or_clamps_selection() {
        let entries = named_entries(&[
            (".git", EntryKind::Directory),
            ("src", EntryKind::Directory),
            (".env", EntryKind::File),
            ("Cargo.toml", EntryKind::File),
        ]);
        let mut pane = PaneState::with_entries(PathBuf::from("/work"), entries, 0);
        // Select Cargo.toml (index 4).
        assert!(pane.select_index(4));
        assert_eq!(
            pane.selected_entry().map(|e| e.name.as_str()),
            Some("Cargo.toml")
        );

        // Hide dotfiles: ".." stays, ".git" and ".env" move to hidden_entries, Cargo.toml stays selected.
        assert!(pane.set_show_hidden(false));
        assert_eq!(visible_names(&pane), vec!["..", "src", "Cargo.toml"]);
        assert_eq!(pane.stashed_entries.len(), 2);
        assert_eq!(
            pane.selected_entry().map(|e| e.name.as_str()),
            Some("Cargo.toml")
        );

        // Calling hide again is a no-op.
        assert!(!pane.set_show_hidden(false));

        // Reveal dotfiles: hidden_entries drains back into entries in sorted order.
        assert!(pane.set_show_hidden(true));
        assert_eq!(
            visible_names(&pane),
            vec!["..", ".git", "src", ".env", "Cargo.toml"]
        );
        assert!(pane.stashed_entries.is_empty());

        // Select a dotfile (".env"), then hide dotfiles: selection clamps cleanly to surviving row.
        assert!(pane.select_by_prefix(".env"));
        assert!(pane.set_show_hidden(false));
        assert_eq!(
            pane.selected_entry().map(|e| e.name.as_str()),
            Some("Cargo.toml")
        );
    }

    #[test]
    fn toggle_sort_column_sorts_in_memory_and_tracks_selected_entry() {
        use crate::fs::SortDirection;
        use std::time::{Duration, UNIX_EPOCH};

        let t1 = UNIX_EPOCH + Duration::from_secs(100);
        let t2 = UNIX_EPOCH + Duration::from_secs(200);
        let entries = vec![
            DirEntry::parent_row(PathBuf::from("/")),
            file_entry("alpha.txt", 50).with_modified_at(Some(t1)),
            file_entry("zeta.bin", 5_000).with_modified_at(Some(t2)),
        ];

        let mut pane = PaneState::with_entries(PathBuf::from("/work"), entries, 1);
        assert_eq!(
            pane.selected_entry().map(|e| e.name.as_str()),
            Some("alpha.txt")
        );

        // Switch to Size -> defaults to Descending (zeta.bin first), alpha.txt stays selected.
        assert!(pane.toggle_sort_column(SortColumn::Size));
        assert_eq!(
            pane.sort,
            SortSpec::new(SortColumn::Size, SortDirection::Descending)
        );
        assert_eq!(visible_names(&pane), vec!["..", "zeta.bin", "alpha.txt"]);
        assert_eq!(
            pane.selected_entry().map(|e| e.name.as_str()),
            Some("alpha.txt")
        );

        // Toggle Size again -> Ascending.
        assert!(pane.toggle_sort_column(SortColumn::Size));
        assert_eq!(
            pane.sort,
            SortSpec::new(SortColumn::Size, SortDirection::Ascending)
        );
        assert_eq!(visible_names(&pane), vec!["..", "alpha.txt", "zeta.bin"]);
        assert_eq!(
            pane.selected_entry().map(|e| e.name.as_str()),
            Some("alpha.txt")
        );

        // Apply load result with show_hidden = false keeps sort and partitions dotfiles.
        let gen_id = pane.begin_navigation(PathBuf::from("/work"), None);
        let incoming = vec![
            DirEntry::parent_row(PathBuf::from("/")),
            file_entry(".secret", 9_999),
            file_entry("b.txt", 300),
            file_entry("a.txt", 100),
        ];
        assert!(pane.apply_load_result(gen_id, Ok(incoming), false));
        assert_eq!(visible_names(&pane), vec!["..", "a.txt", "b.txt"]);
        assert_eq!(pane.stashed_entries.len(), 1);
    }

    #[test]
    fn shift_range_selection_extends_contracts_and_excludes_parent() {
        let entries = named_entries(&[
            ("alpha.txt", EntryKind::File),
            ("beta.txt", EntryKind::File),
            ("gamma.txt", EntryKind::File),
            ("delta.txt", EntryKind::File),
        ]);
        let mut pane = PaneState::with_entries(PathBuf::from("/work"), entries, 1);

        // Extend downward twice: alpha, beta, gamma selected.
        assert!(pane.extend_selection_down());
        assert!(pane.extend_selection_down());
        assert_eq!(pane.selected, 3);
        assert_eq!(
            target_names(&pane),
            vec!["alpha.txt", "beta.txt", "gamma.txt"]
        );
        assert_eq!(
            pane.selected_summary(),
            SelectionSummary {
                count: 3,
                known_bytes: 384,
                known_count: 3,
                any_partial: false,
            }
        );

        // Contract upward back to beta.
        assert!(pane.extend_selection_up());
        assert_eq!(pane.selected, 2);
        assert_eq!(target_names(&pane), vec!["alpha.txt", "beta.txt"]);

        // Extend upward past anchor onto `..` (index 0): `..` is never included.
        assert!(pane.extend_selection_up());
        assert!(pane.extend_selection_up());
        assert_eq!(pane.selected, 0);
        assert!(!pane.is_row_selected(0));
        assert!(pane.is_row_selected(1));
        assert_eq!(target_names(&pane), vec!["alpha.txt"]);

        // Plain move clears multi-selection cleanly.
        assert!(pane.move_down());
        assert!(!pane.has_multi_selection());
        assert_eq!(pane.selected, 1);
    }

    #[test]
    fn toggle_selection_seeds_previous_row_and_ignores_parent() {
        let entries = named_entries(&[
            ("alpha.txt", EntryKind::File),
            ("beta.txt", EntryKind::File),
            ("gamma.txt", EntryKind::File),
        ]);
        let mut pane = PaneState::with_entries(PathBuf::from("/work"), entries, 1);

        // Cmd+Click on `..` is ignored.
        assert!(!pane.toggle_selection_at(0));
        assert!(!pane.has_multi_selection());

        // Cmd+Click on gamma seeds alpha (previously focused) and adds gamma.
        assert!(pane.toggle_selection_at(3));
        assert_eq!(pane.selected, 3);
        assert!(pane.is_row_selected(1));
        assert!(!pane.is_row_selected(2));
        assert!(pane.is_row_selected(3));
        assert_eq!(target_names(&pane), vec!["alpha.txt", "gamma.txt"]);

        // Cmd+Click on gamma again removes gamma while keeping alpha selected.
        assert!(pane.toggle_selection_at(3));
        assert!(pane.is_row_selected(1));
        assert!(!pane.is_row_selected(3));
        assert_eq!(target_names(&pane), vec!["alpha.txt"]);

        // Cmd+Click on alpha removes the last item and exits multi-selection.
        assert!(pane.toggle_selection_at(1));
        assert!(!pane.has_multi_selection());
        assert!(pane.is_row_selected(1));
    }

    #[test]
    fn select_all_and_preserve_or_prune_across_sort_hide_and_refresh() {
        let entries = vec![
            DirEntry::parent_row(PathBuf::from("/")),
            dir_entry("docs"),
            file_entry(".env", 64),
            file_entry("alpha.txt", 200),
            file_entry("zeta.bin", 5_000),
        ];
        let mut pane = PaneState::with_entries(PathBuf::from("/work"), entries, 0);

        // Cmd+A selects all 4 real entries, skips `..`, and reports directory + file summary.
        assert!(pane.select_all());
        assert!(!pane.is_row_selected(0));
        assert_eq!(
            pane.selected_summary(),
            SelectionSummary {
                count: 4,
                known_bytes: 5_264,
                known_count: 3,
                any_partial: false,
            }
        );

        // Re-sorting by Size preserves all 4 selected paths in the new display order.
        assert!(pane.toggle_sort_column(SortColumn::Size));
        assert_eq!(
            target_names(&pane),
            vec!["docs", "zeta.bin", "alpha.txt", ".env"]
        );

        // Hiding dotfiles prunes `.env` cleanly from selection.
        assert!(pane.set_show_hidden(false));
        assert_eq!(target_names(&pane), vec!["docs", "zeta.bin", "alpha.txt"]);
        assert_eq!(
            pane.selected_summary(),
            SelectionSummary {
                count: 3,
                known_bytes: 5_200,
                known_count: 2,
                any_partial: false,
            }
        );

        // In-place refresh prunes externally deleted `zeta.bin` while keeping surviving selections.
        let gen_id = pane.begin_refresh(None, 1);
        let remaining = vec![
            DirEntry::parent_row(PathBuf::from("/")),
            dir_entry("docs"),
            file_entry("alpha.txt", 200),
        ];
        assert!(pane.apply_load_result(gen_id, Ok(remaining), false));
        assert_eq!(target_names(&pane), vec!["docs", "alpha.txt"]);

        // Full directory navigation clears multi-selection.
        let _ = pane.begin_navigation(PathBuf::from("/other"), None);
        assert!(!pane.has_multi_selection());
    }

    #[test]
    fn calculated_sizes_update_visible_and_stashed_entries_resort_and_clear_on_reload() {
        let entries = vec![
            DirEntry::parent_row(PathBuf::from("/")),
            dir_entry(".hidden_dir"),
            dir_entry("alpha"),
            dir_entry("beta"),
            file_entry("readme.txt", 100),
        ];
        let mut pane = PaneState::with_entries(PathBuf::from("/work"), entries, 2);

        // Hide dotfiles and sort by Size descending before applying calculated sizes.
        assert!(pane.set_show_hidden(false));
        assert!(pane.toggle_sort_column(SortColumn::Size));
        assert_eq!(
            pane.selected_entry().map(|e| e.name.as_str()),
            Some("alpha")
        );

        let pane_result = PaneDirSizeResult {
            total: DirSizeResult {
                bytes: 9_100,
                file_count: 10,
                skipped_dirs: 1,
            },
            child_sizes: vec![
                (
                    PathBuf::from("/work/.hidden_dir"),
                    DirSizeResult {
                        bytes: 5_000,
                        file_count: 4,
                        skipped_dirs: 0,
                    },
                ),
                (
                    PathBuf::from("/work/alpha"),
                    DirSizeResult {
                        bytes: 1_000,
                        file_count: 2,
                        skipped_dirs: 0,
                    },
                ),
                (
                    PathBuf::from("/work/beta"),
                    DirSizeResult {
                        bytes: 3_000,
                        file_count: 3,
                        skipped_dirs: 1,
                    },
                ),
            ],
        };

        assert!(pane.apply_pane_dir_size(pane_result));
        assert_eq!(pane.dir_total_size.map(|r| r.bytes), Some(9_100));
        // Sorted by Size descending: beta (3 KB) moves ahead of alpha (1 KB), selection stays on alpha!
        let visible_names: Vec<&str> = pane.entries.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(visible_names, vec!["..", "beta", "alpha", "readme.txt"]);
        assert_eq!(
            pane.selected_entry().map(|e| e.name.as_str()),
            Some("alpha")
        );
        assert_eq!(pane.entries[1].size_label, "~3.0 KB");
        assert_eq!(pane.entries[2].size_label, "1.0 KB");

        // Multi-selection summary includes calculated dirs and propagates partial flag.
        assert!(pane.select_all());
        assert_eq!(
            pane.selected_summary(),
            SelectionSummary {
                count: 3,
                known_bytes: 4_100,
                known_count: 3,
                any_partial: true,
            }
        );

        // Revealing hidden files keeps `.hidden_dir`'s calculated size intact and sorts it first!
        assert!(pane.set_show_hidden(true));
        let revealed_names: Vec<&str> = pane.entries.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(
            revealed_names,
            vec!["..", ".hidden_dir", "beta", "alpha", "readme.txt"]
        );
        assert_eq!(
            pane.calculated_dir_size(Path::new("/work/.hidden_dir"))
                .map(|r| r.bytes),
            Some(5_000)
        );

        // Refresh or navigation clears dir_total_size and cached entry sizes.
        let gen_id = pane.begin_refresh(None, 1);
        assert!(pane.dir_total_size.is_none());
        assert!(pane.calculated_dir_size(Path::new("/work/alpha")).is_none());
        let _ = pane.apply_load_result(gen_id, Ok(vec![dir_entry("alpha")]), true);
        assert_eq!(pane.entries[0].size_label, "--");
    }

    #[test]
    fn history_records_bounds_dedups_and_restores_cursor_names() {
        let entries = named_entries(&[
            ("alpha.txt", EntryKind::File),
            ("beta.txt", EntryKind::File),
        ]);
        let mut pane = PaneState::with_entries(PathBuf::from("/a"), entries, 2);
        assert!(!pane.can_go_back());
        assert!(!pane.can_go_forward());

        // Duplicate navigation to the same directory does not push onto back stack.
        pane.record_history(&Location::local("/a"));
        assert!(!pane.can_go_back());

        // Navigate /a (beta.txt selected) -> /b -> /c.
        pane.record_history(&Location::local("/b"));
        let _ = pane.begin_navigation(PathBuf::from("/b"), None);
        pane.entries = named_entries(&[("gamma.txt", EntryKind::File)]);
        pane.selected = 1;
        pane.record_history(&Location::local("/c"));
        let _ = pane.begin_navigation(PathBuf::from("/c"), None);

        assert!(pane.can_go_back());
        assert!(!pane.can_go_forward());

        // Pop Back -> /b with gamma.txt preserved, /c pushed to Forward.
        let back1 = pane.pop_back_push_forward().expect("back entry");
        assert_eq!(back1.dir, PathBuf::from("/b"));
        assert_eq!(back1.selected_name.as_deref(), Some("gamma.txt"));
        assert!(pane.can_go_forward());
        let _ = pane.begin_navigation(back1.dir, back1.selected_name);

        // Pop Back -> /a with beta.txt preserved.
        let back2 = pane.pop_back_push_forward().expect("second back entry");
        assert_eq!(back2.dir, PathBuf::from("/a"));
        assert_eq!(back2.selected_name.as_deref(), Some("beta.txt"));
        assert!(!pane.can_go_back());
        let _ = pane.begin_navigation(back2.dir, back2.selected_name);

        // Pop Forward -> /b.
        let fwd1 = pane.pop_forward_push_back().expect("forward entry");
        assert_eq!(fwd1.dir, PathBuf::from("/b"));
        assert!(pane.can_go_back());
        assert!(pane.can_go_forward());
        let _ = pane.begin_navigation(fwd1.dir, fwd1.selected_name);

        // New non-history navigation clears Forward stack.
        pane.record_history(&Location::local("/d"));
        assert!(!pane.can_go_forward());

        // Bounded stack cap (MAX_HISTORY_LEN) evicts oldest entries.
        for i in 0..(MAX_HISTORY_LEN + 10) {
            let next = Location::local(format!("/dir-{i}"));
            pane.record_history(&next);
            pane.cwd = next;
        }
        assert_eq!(pane.back_history.len(), MAX_HISTORY_LEN);
        assert_eq!(
            pane.back_history.front().map(|e| &e.dir),
            Some(&Location::local("/dir-9"))
        );

        // Prefix rewrite updates matching ancestors across stacks.
        let old_dir = Location::local("/dir-9");
        let new_dir = Location::local("/renamed-9");
        pane.rewrite_history_prefix(|loc| loc.rewrite_prefix(&old_dir, &new_dir));
        assert_eq!(
            pane.back_history.front().map(|e| &e.dir),
            Some(&Location::local("/renamed-9"))
        );
    }

    #[test]
    fn quick_filter_partitions_in_memory_and_composes_with_hidden_sort_and_refresh() {
        let entries = vec![
            DirEntry::parent_row(PathBuf::from("/")),
            dir_entry("src"),
            file_entry(".rustfmt.toml", 80),
            file_entry("Cargo.toml", 400),
            file_entry("main.rs", 1200),
            file_entry("README.md", 900),
        ];
        // Start with cursor on `..` (index 0).
        let mut pane = PaneState::with_entries(PathBuf::from("/work"), entries, 0);
        assert_eq!(pane.unfiltered_item_count(true), 5);
        assert_eq!(pane.unfiltered_item_count(false), 4);

        // Filtering by "TOML" (case-insensitive) keeps `..`, `.rustfmt.toml`, and `Cargo.toml`,
        // and jumps selection off `..` onto the first matching real entry.
        assert!(pane.set_filter_query("TOML".to_owned(), true));
        assert_eq!(
            visible_names(&pane),
            vec!["..", ".rustfmt.toml", "Cargo.toml"]
        );
        assert_eq!(pane.selected, 1);
        assert_eq!(pane.item_count(), 2);
        assert_eq!(pane.unfiltered_item_count(true), 5);

        // Hiding dotfiles while filtered removes `.rustfmt.toml` and preserves `Cargo.toml`.
        assert!(pane.set_show_hidden(false));
        assert_eq!(visible_names(&pane), vec!["..", "Cargo.toml"]);
        assert_eq!(pane.selected, 1);
        assert_eq!(pane.unfiltered_item_count(false), 4);

        // Clearing filter restores all non-hidden entries cleanly without disk I/O.
        assert!(pane.clear_filter(false));
        assert_eq!(
            visible_names(&pane),
            vec!["..", "src", "Cargo.toml", "main.rs", "README.md"]
        );

        // Re-applying filter while hidden files are off shows only `Cargo.toml`, then revealing
        // hidden files brings `.rustfmt.toml` into the filtered view cleanly.
        assert!(pane.set_filter_query("toml".to_owned(), false));
        assert_eq!(visible_names(&pane), vec!["..", "Cargo.toml"]);
        assert!(pane.set_show_hidden(true));
        assert_eq!(
            visible_names(&pane),
            vec!["..", ".rustfmt.toml", "Cargo.toml"]
        );
        let gen_id = pane.begin_refresh(None, 1);
        let refreshed = vec![
            DirEntry::parent_row(PathBuf::from("/")),
            file_entry("build.toml", 300),
            file_entry("README.md", 900),
        ];
        assert!(pane.apply_load_result(gen_id, Ok(refreshed), true));
        assert_eq!(visible_names(&pane), vec!["..", "build.toml"]);
        assert_eq!(pane.unfiltered_item_count(true), 2);

        // Navigating to a new directory clears the active filter cleanly.
        let _ = pane.begin_navigation(PathBuf::from("/next"), None);
        assert!(!pane.has_active_filter());
        assert!(!pane.filter_open);
    }

    #[test]
    fn apply_listing_result_updates_and_clears_cached_device_ids() {
        let mut pane = PaneState::new(PathBuf::from("/Volumes/External/sub"));
        assert_eq!(pane.dev_id, None);
        assert_eq!(pane.parent_dev_id, None);

        let gen1 = pane.begin_navigation(PathBuf::from("/Volumes/External/sub"), None);
        let listing = fs::DirListing {
            entries: vec![
                DirEntry::parent_row(PathBuf::from("/Volumes/External")).with_dev_id(Some(20)),
            ],
            dev_id: Some(20),
            parent_dev_id: Some(10),
            canonical_cwd: None,
            truncated: false,
        };
        assert!(pane.apply_listing_result(gen1, Ok(listing), true));
        assert_eq!(pane.dev_id, Some(20));
        assert_eq!(pane.parent_dev_id, Some(10));

        // Stale generation is ignored without overwriting cached IDs.
        assert!(!pane.apply_listing_result(gen1 - 1, Err("stale".to_owned()), true));
        assert_eq!(pane.dev_id, Some(20));
        assert_eq!(pane.parent_dev_id, Some(10));

        // Refresh error clears cached IDs cleanly.
        let gen2 = pane.begin_refresh(None, 0);
        assert!(pane.apply_listing_result(gen2, Err("denied".to_owned()), true));
        assert_eq!(pane.dev_id, None);
        assert_eq!(pane.parent_dev_id, None);
    }

    #[test]
    fn remote_pane_supports_history_multi_selection_and_truncation_flag() {
        let host = SshTarget::new("prod-web");
        let start = Location::ssh(host.clone(), "/var/log");
        let mut pane = PaneState::new(start.clone());
        assert!(pane.is_remote());
        assert_eq!(pane.local_cwd(), None);
        assert_eq!(pane.ssh_target(), Some(&host));

        let gen1 = pane.begin_navigation(start, None);
        let listing = fs::DirListing {
            entries: vec![
                DirEntry::parent_row(Location::ssh(host.clone(), "/var")),
                DirEntry::from_parts(
                    "nginx".to_owned(),
                    Location::ssh(host.clone(), "/var/log/nginx"),
                    EntryKind::Directory,
                    None,
                    "2m ago".to_owned(),
                ),
                DirEntry::from_parts(
                    "syslog".to_owned(),
                    Location::ssh(host.clone(), "/var/log/syslog"),
                    EntryKind::File,
                    Some(4096),
                    "1m ago".to_owned(),
                ),
            ],
            dev_id: None,
            parent_dev_id: None,
            canonical_cwd: None,
            truncated: true,
        };
        assert!(pane.apply_listing_result(gen1, Ok(listing), true));
        assert!(pane.truncated);
        assert!(pane.select_all());
        assert_eq!(pane.action_target_count(), 2);

        let next = Location::ssh(host.clone(), "/var/log/nginx");
        pane.record_history(&next);
        let _ = pane.begin_navigation(next, None);
        assert!(!pane.truncated);
        assert!(pane.can_go_back());
        let back = pane.pop_back_push_forward().expect("remote back history");
        assert_eq!(back.dir, Location::ssh(host, "/var/log"));
    }
}
