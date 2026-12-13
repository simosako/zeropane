//! Per-pane directory state, cursor navigation, and viewport scroll math.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use crate::fs::{DirEntry, EntryKind};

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
    pub selected: usize,
    /// Latest vertical scroll offset shared lock-free with `El::on_scroll_offset` so manual
    /// scrolling triggers zero view rebuilds while keyboard navigation stays viewport-aware.
    pub scroll_y: Arc<AtomicU32>,
    pub viewport_height: f32,
    pub load_gen: u64,
    pub load_state: PaneLoadState,
    pub pending_select_name: Option<String>,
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
            selected: 0,
            scroll_y: Arc::new(AtomicU32::new(0.0_f32.to_bits())),
            viewport_height: DEFAULT_PAGE_ROWS as f32 * ROW_HEIGHT,
            load_gen: 0,
            load_state: PaneLoadState::Loading,
            pending_select_name: None,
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
            selected: clamped,
            scroll_y: Arc::new(AtomicU32::new(0.0_f32.to_bits())),
            viewport_height: DEFAULT_PAGE_ROWS as f32 * ROW_HEIGHT,
            load_gen: 1,
            load_state: PaneLoadState::Ready,
            pending_select_name: None,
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
        self.load_state = PaneLoadState::Loading;
        self.bump_revision();
        self.load_gen
    }

    /// Applies an asynchronous directory load result if `generation` matches the latest request.
    ///
    /// Returns `true` when the state changed (stale results are ignored and return `false`).
    pub fn apply_load_result(
        &mut self,
        generation: u64,
        result: Result<Vec<DirEntry>, String>,
    ) -> bool {
        if generation != self.load_gen {
            return false;
        }
        match result {
            Ok(entries) => {
                let desired_name = self.pending_select_name.take();
                let next_selected = desired_name
                    .as_deref()
                    .and_then(|name| entries.iter().position(|entry| entry.name == name))
                    .unwrap_or(0);
                self.entries = entries;
                self.selected = if self.entries.is_empty() {
                    0
                } else {
                    next_selected.min(self.entries.len() - 1)
                };
                self.set_scroll_y(0.0);
                self.load_state = PaneLoadState::Ready;
            }
            Err(message) => {
                self.pending_select_name = None;
                self.entries.clear();
                self.selected = 0;
                self.set_scroll_y(0.0);
                self.load_state = PaneLoadState::Error(message);
            }
        }
        self.bump_revision();
        true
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

    /// Selects a specific row index (clamped). Returns `true` if the selection changed.
    pub fn select_index(&mut self, index: usize) -> bool {
        if self.entries.is_empty() {
            return false;
        }
        let clamped = index.min(self.entries.len() - 1);
        if clamped == self.selected {
            return false;
        }
        self.selected = clamped;
        self.bump_revision();
        true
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

        assert!(!pane.apply_load_result(stale_gen, Ok(sample_entries(5))));
        assert_eq!(pane.load_state, PaneLoadState::Loading);

        assert!(pane.apply_load_result(active_gen, Ok(sample_entries(5))));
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
}
