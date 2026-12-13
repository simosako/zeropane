//! Per-pane directory state, cursor navigation, and viewport scroll math.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

#[cfg(test)]
use crate::fs::SortColumn;
use crate::fs::{self, DirEntry, EntryKind, SortSpec};

/// Fixed row height in logical points for virtualized pane listings.
pub const ROW_HEIGHT: f32 = 28.0;

/// Default visible row count assumed for `PageUp`/`PageDown` before layout reports viewport height.
const DEFAULT_PAGE_ROWS: usize = 16;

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
    pub cwd: PathBuf,
    pub entries: Vec<DirEntry>,
    /// Dotfiles moved out of `entries` when hidden files are toggled off (zero cloning/duplication).
    hidden_entries: Vec<DirEntry>,
    /// Independent per-pane sort column and direction (defaults to `Name` ascending).
    pub sort: SortSpec,
    pub selected: usize,
    /// Explicitly multi-selected entry paths (empty during standard single-item browsing; never
    /// contains the synthetic `..` parent row).
    selected_paths: HashSet<PathBuf>,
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
}

impl PaneState {
    /// Creates a new pane initialized at `cwd` in the `Loading` state.
    #[must_use]
    pub fn new(cwd: PathBuf) -> Self {
        Self {
            cwd,
            entries: Vec::new(),
            hidden_entries: Vec::new(),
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
        }
    }

    /// Creates a pre-populated pane for deterministic scenes and tests.
    #[must_use]
    pub fn with_entries(cwd: PathBuf, entries: Vec<DirEntry>, selected: usize) -> Self {
        let clamped = if entries.is_empty() {
            0
        } else {
            selected.min(entries.len() - 1)
        };
        Self {
            cwd,
            entries,
            hidden_entries: Vec::new(),
            sort: SortSpec::default(),
            selected: clamped,
            selected_paths: HashSet::new(),
            selection_anchor: None,
            scroll_y: Arc::new(AtomicU32::new(0.0_f32.to_bits())),
            viewport_height: DEFAULT_PAGE_ROWS as f32 * ROW_HEIGHT,
            load_gen: 1,
            load_state: PaneLoadState::Ready,
            pending_select_name: None,
            pending_fallback_index: None,
            revision: 1,
        }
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

    /// Marks the start of a new directory navigation, returning the new generation token.
    pub fn begin_navigation(
        &mut self,
        target_dir: PathBuf,
        select_child_name: Option<String>,
    ) -> u64 {
        self.load_gen = self.load_gen.wrapping_add(1).max(1);
        self.cwd = target_dir;
        self.pending_select_name = select_child_name;
        self.pending_fallback_index = None;
        self.selected_paths.clear();
        self.selection_anchor = None;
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
        self.load_gen
    }

    /// Applies an asynchronous directory load result if `generation` matches the latest request,
    /// partitioning hidden dotfiles according to `show_hidden` and sorting by this pane's `sort`.
    ///
    /// Returns `true` when the state changed (stale results are ignored and return `false`).
    pub fn apply_load_result(
        &mut self,
        generation: u64,
        result: Result<Vec<DirEntry>, String>,
        show_hidden: bool,
    ) -> bool {
        if generation != self.load_gen {
            return false;
        }
        let fallback_index = self.pending_fallback_index.take();
        match result {
            Ok(raw_entries) => {
                self.hidden_entries.clear();
                let mut visible = if show_hidden {
                    raw_entries
                } else {
                    let mut kept = Vec::with_capacity(raw_entries.len());
                    for entry in raw_entries {
                        if fs::is_hidden_entry(&entry) {
                            self.hidden_entries.push(entry);
                        } else {
                            kept.push(entry);
                        }
                    }
                    kept
                };
                fs::sort_entries(&mut visible, self.sort);

                let desired_name = self.pending_select_name.take();
                let next_selected = desired_name
                    .as_deref()
                    .and_then(|name| visible.iter().position(|entry| entry.name == name))
                    .unwrap_or_else(|| fallback_index.unwrap_or(0));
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
                self.pending_select_name = None;
                self.entries.clear();
                self.hidden_entries.clear();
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

    /// Shows or hides dotfiles in memory without disk I/O or entry cloning.
    ///
    /// Preserves selection on the same entry when still visible (or clamps to the nearest surviving
    /// row when the selected entry becomes hidden). Returns `true` if visible rows changed.
    pub fn set_show_hidden(&mut self, show_hidden: bool) -> bool {
        let selected_name = self.selected_entry().map(|entry| entry.name.clone());
        let anchor_path = self
            .selection_anchor
            .and_then(|idx| self.entries.get(idx))
            .map(|entry| entry.path.clone());
        let prev_index = self.selected;

        if show_hidden {
            if self.hidden_entries.is_empty() {
                return false;
            }
            self.entries.append(&mut self.hidden_entries);
            fs::sort_entries(&mut self.entries, self.sort);
        } else {
            if !self.entries.iter().any(fs::is_hidden_entry) {
                return false;
            }
            let existing = std::mem::take(&mut self.entries);
            let mut visible = Vec::with_capacity(existing.len());
            for entry in existing {
                if fs::is_hidden_entry(&entry) {
                    self.hidden_entries.push(entry);
                } else {
                    visible.push(entry);
                }
            }
            self.entries = visible;
        }

        self.restore_selection_after_transform(selected_name.as_deref(), prev_index);
        self.restore_anchor_by_path(anchor_path.as_deref());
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
        let selected_name = self.selected_entry().map(|entry| entry.name.clone());
        let anchor_path = self
            .selection_anchor
            .and_then(|idx| self.entries.get(idx))
            .map(|entry| entry.path.clone());
        let prev_index = self.selected;
        self.sort = sort;
        fs::sort_entries(&mut self.entries, self.sort);
        self.restore_selection_after_transform(selected_name.as_deref(), prev_index);
        self.restore_anchor_by_path(anchor_path.as_deref());
        self.prune_selection_to_visible();
        self.bump_revision();
        true
    }

    fn restore_anchor_by_path(&mut self, anchor_path: Option<&Path>) {
        self.selection_anchor =
            anchor_path.and_then(|path| self.entries.iter().position(|entry| entry.path == path));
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

    /// Returns `true` when `index` refers to a non-parent entry in the multi-selection set.
    #[must_use]
    pub fn is_multi_selected(&self, index: usize) -> bool {
        self.entries.get(index).is_some_and(|entry| {
            entry.kind != EntryKind::Parent && self.selected_paths.contains(&entry.path)
        })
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
            let visible: HashSet<&Path> = self
                .entries
                .iter()
                .filter(|entry| entry.kind != EntryKind::Parent)
                .map(|entry| entry.path.as_path())
                .collect();
            self.selected_paths
                .retain(|path| visible.contains(path.as_path()));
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

    /// Returns the entries that file operations (`F5`/`F6`/`F8`/`Cmd+C`) should act on in display
    /// order, always excluding the synthetic `..` parent row.
    #[must_use]
    pub fn action_targets(&self) -> Vec<DirEntry> {
        if !self.selected_paths.is_empty() {
            return self
                .entries
                .iter()
                .filter(|entry| {
                    entry.kind != EntryKind::Parent && self.selected_paths.contains(&entry.path)
                })
                .cloned()
                .collect();
        }
        self.selected_entry()
            .filter(|entry| entry.kind != EntryKind::Parent)
            .cloned()
            .into_iter()
            .collect()
    }

    /// Summarizes the active selection without allocating:
    /// `(selected_count, total_regular_file_bytes, selected_regular_file_count)`.
    #[must_use]
    pub fn selected_summary(&self) -> (usize, u64, usize) {
        if !self.selected_paths.is_empty() {
            let mut count = 0usize;
            let mut total_bytes = 0u64;
            let mut file_count = 0usize;
            for entry in &self.entries {
                if entry.kind != EntryKind::Parent && self.selected_paths.contains(&entry.path) {
                    count += 1;
                    if entry.kind == EntryKind::File
                        && let Some(bytes) = entry.size_bytes
                    {
                        total_bytes = total_bytes.saturating_add(bytes);
                        file_count += 1;
                    }
                }
            }
            return (count, total_bytes, file_count);
        }
        match self.selected_entry() {
            Some(entry) if entry.kind != EntryKind::Parent => {
                if entry.kind == EntryKind::File
                    && let Some(bytes) = entry.size_bytes
                {
                    (1, bytes, 1)
                } else {
                    (1, 0, 0)
                }
            }
            _ => (0, 0, 0),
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
            entry.kind != EntryKind::Parent && entry.name.to_lowercase().starts_with(prefix_lower)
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
                entry.kind != EntryKind::Parent && entry.name.to_lowercase().starts_with(ch_lower)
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

    fn bump_revision(&mut self) {
        self.revision = self.revision.wrapping_add(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_entries(count: usize) -> Vec<DirEntry> {
        let mut entries = vec![DirEntry::parent_row(PathBuf::from("/"))];
        for i in 0..count {
            let name = format!("file-{i:02}.rs");
            entries.push(DirEntry::from_parts(
                name.clone(),
                PathBuf::from("/work").join(name),
                EntryKind::File,
                Some(1024),
                "2m ago".to_owned(),
            ));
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
        let visible_names: Vec<&str> = pane.entries.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(visible_names, vec!["..", "src", "Cargo.toml"]);
        assert_eq!(pane.hidden_entries.len(), 2);
        assert_eq!(
            pane.selected_entry().map(|e| e.name.as_str()),
            Some("Cargo.toml")
        );

        // Calling hide again is a no-op.
        assert!(!pane.set_show_hidden(false));

        // Reveal dotfiles: hidden_entries drains back into entries in sorted order.
        assert!(pane.set_show_hidden(true));
        let all_names: Vec<&str> = pane.entries.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(all_names, vec!["..", ".git", "src", ".env", "Cargo.toml"]);
        assert!(pane.hidden_entries.is_empty());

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
            DirEntry::from_parts(
                "alpha.txt".to_owned(),
                PathBuf::from("/work/alpha.txt"),
                EntryKind::File,
                Some(50),
                "old".to_owned(),
            )
            .with_modified_at(Some(t1)),
            DirEntry::from_parts(
                "zeta.bin".to_owned(),
                PathBuf::from("/work/zeta.bin"),
                EntryKind::File,
                Some(5_000),
                "new".to_owned(),
            )
            .with_modified_at(Some(t2)),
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
        assert_eq!(
            pane.entries
                .iter()
                .map(|e| e.name.as_str())
                .collect::<Vec<_>>(),
            vec!["..", "zeta.bin", "alpha.txt"]
        );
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
        assert_eq!(
            pane.entries
                .iter()
                .map(|e| e.name.as_str())
                .collect::<Vec<_>>(),
            vec!["..", "alpha.txt", "zeta.bin"]
        );
        assert_eq!(
            pane.selected_entry().map(|e| e.name.as_str()),
            Some("alpha.txt")
        );

        // Apply load result with show_hidden = false keeps sort and partitions dotfiles.
        let gen_id = pane.begin_navigation(PathBuf::from("/work"), None);
        let incoming = vec![
            DirEntry::parent_row(PathBuf::from("/")),
            DirEntry::from_parts(
                ".secret".to_owned(),
                PathBuf::from("/work/.secret"),
                EntryKind::File,
                Some(9_999),
                "new".to_owned(),
            ),
            DirEntry::from_parts(
                "b.txt".to_owned(),
                PathBuf::from("/work/b.txt"),
                EntryKind::File,
                Some(300),
                "new".to_owned(),
            ),
            DirEntry::from_parts(
                "a.txt".to_owned(),
                PathBuf::from("/work/a.txt"),
                EntryKind::File,
                Some(100),
                "old".to_owned(),
            ),
        ];
        assert!(pane.apply_load_result(gen_id, Ok(incoming), false));
        assert_eq!(
            pane.entries
                .iter()
                .map(|e| e.name.as_str())
                .collect::<Vec<_>>(),
            vec!["..", "a.txt", "b.txt"]
        );
        assert_eq!(pane.hidden_entries.len(), 1);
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
        let names: Vec<String> = pane.action_targets().into_iter().map(|e| e.name).collect();
        assert_eq!(names, vec!["alpha.txt", "beta.txt", "gamma.txt"]);
        assert_eq!(pane.selected_summary(), (3, 384, 3));

        // Contract upward back to beta.
        assert!(pane.extend_selection_up());
        assert_eq!(pane.selected, 2);
        let names: Vec<String> = pane.action_targets().into_iter().map(|e| e.name).collect();
        assert_eq!(names, vec!["alpha.txt", "beta.txt"]);

        // Extend upward past anchor onto `..` (index 0): `..` is never included.
        assert!(pane.extend_selection_up());
        assert!(pane.extend_selection_up());
        assert_eq!(pane.selected, 0);
        assert!(!pane.is_row_selected(0));
        assert!(pane.is_row_selected(1));
        let names: Vec<String> = pane.action_targets().into_iter().map(|e| e.name).collect();
        assert_eq!(names, vec!["alpha.txt"]);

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
        let names: Vec<String> = pane.action_targets().into_iter().map(|e| e.name).collect();
        assert_eq!(names, vec!["alpha.txt", "gamma.txt"]);

        // Cmd+Click on gamma again removes gamma while keeping alpha selected.
        assert!(pane.toggle_selection_at(3));
        assert!(pane.is_row_selected(1));
        assert!(!pane.is_row_selected(3));
        let names: Vec<String> = pane.action_targets().into_iter().map(|e| e.name).collect();
        assert_eq!(names, vec!["alpha.txt"]);

        // Cmd+Click on alpha removes the last item and exits multi-selection.
        assert!(pane.toggle_selection_at(1));
        assert!(!pane.has_multi_selection());
        assert!(pane.is_row_selected(1));
    }

    #[test]
    fn select_all_and_preserve_or_prune_across_sort_hide_and_refresh() {
        let entries = vec![
            DirEntry::parent_row(PathBuf::from("/")),
            DirEntry::from_parts(
                "docs".to_owned(),
                PathBuf::from("/work/docs"),
                EntryKind::Directory,
                None,
                "1m ago".to_owned(),
            ),
            DirEntry::from_parts(
                ".env".to_owned(),
                PathBuf::from("/work/.env"),
                EntryKind::File,
                Some(64),
                "1m ago".to_owned(),
            ),
            DirEntry::from_parts(
                "alpha.txt".to_owned(),
                PathBuf::from("/work/alpha.txt"),
                EntryKind::File,
                Some(200),
                "1m ago".to_owned(),
            ),
            DirEntry::from_parts(
                "zeta.bin".to_owned(),
                PathBuf::from("/work/zeta.bin"),
                EntryKind::File,
                Some(5_000),
                "1m ago".to_owned(),
            ),
        ];
        let mut pane = PaneState::with_entries(PathBuf::from("/work"), entries, 0);

        // Cmd+A selects all 4 real entries, skips `..`, and reports directory + file summary.
        assert!(pane.select_all());
        assert!(!pane.is_row_selected(0));
        assert_eq!(pane.selected_summary(), (4, 5_264, 3));

        // Re-sorting by Size preserves all 4 selected paths in the new display order.
        assert!(pane.toggle_sort_column(SortColumn::Size));
        let sorted_names: Vec<String> = pane.action_targets().into_iter().map(|e| e.name).collect();
        assert_eq!(sorted_names, vec!["docs", "zeta.bin", "alpha.txt", ".env"]);

        // Hiding dotfiles prunes `.env` cleanly from selection.
        assert!(pane.set_show_hidden(false));
        let visible_names: Vec<String> =
            pane.action_targets().into_iter().map(|e| e.name).collect();
        assert_eq!(visible_names, vec!["docs", "zeta.bin", "alpha.txt"]);
        assert_eq!(pane.selected_summary(), (3, 5_200, 2));

        // In-place refresh prunes externally deleted `zeta.bin` while keeping surviving selections.
        let gen_id = pane.begin_refresh(None, 1);
        let remaining = vec![
            DirEntry::parent_row(PathBuf::from("/")),
            DirEntry::from_parts(
                "docs".to_owned(),
                PathBuf::from("/work/docs"),
                EntryKind::Directory,
                None,
                "1m ago".to_owned(),
            ),
            DirEntry::from_parts(
                "alpha.txt".to_owned(),
                PathBuf::from("/work/alpha.txt"),
                EntryKind::File,
                Some(200),
                "1m ago".to_owned(),
            ),
        ];
        assert!(pane.apply_load_result(gen_id, Ok(remaining), false));
        let surviving: Vec<String> = pane.action_targets().into_iter().map(|e| e.name).collect();
        assert_eq!(surviving, vec!["docs", "alpha.txt"]);

        // Full directory navigation clears multi-selection.
        let _ = pane.begin_navigation(PathBuf::from("/other"), None);
        assert!(!pane.has_multi_selection());
    }
}
