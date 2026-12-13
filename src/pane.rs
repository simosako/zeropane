//! Per-pane directory state, cursor navigation, and viewport scroll math.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use crate::fs::{self, DirEntry, EntryKind, SortColumn, SortSpec};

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
                    self.set_scroll_y(0.0);
                } else {
                    self.clamp_scroll_to_bounds();
                }
                self.load_state = PaneLoadState::Ready;
            }
            Err(message) => {
                self.pending_select_name = None;
                self.entries.clear();
                self.hidden_entries.clear();
                self.selected = 0;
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
        self.clamp_scroll_to_bounds();
        self.bump_revision();
        true
    }

    /// Switches or reverses this pane's sort column in memory without disk I/O.
    ///
    /// Preserves selection on the currently selected entry when present.
    pub fn toggle_sort_column(&mut self, column: SortColumn) -> bool {
        self.set_sort(self.sort.toggled(column))
    }

    /// Applies an explicit `SortSpec` to this pane in memory, preserving the selected entry.
    pub fn set_sort(&mut self, sort: SortSpec) -> bool {
        if self.sort == sort {
            return false;
        }
        let selected_name = self.selected_entry().map(|entry| entry.name.clone());
        let prev_index = self.selected;
        self.sort = sort;
        fs::sort_entries(&mut self.entries, self.sort);
        self.restore_selection_after_transform(selected_name.as_deref(), prev_index);
        self.bump_revision();
        true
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
}
