//! Application state, dual-pane coordination, Quick Look preview pipeline, keyboard routing,
//! and off-thread directory loading.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

use rune::{AppHandle, ImageCache, ImageLimits, Key, KeyEvent, Latest, Tx, Waker};

use crate::fs::{self, DirEntry, EntryKind};
use crate::pane::{PaneSide, PaneState};
use crate::preview::{
    self, IMAGE_PREVIEW_MAX_PT, ImagePreview, ImageStatus, PreviewContent, PreviewOutcome,
    PreviewPayload, PreviewState,
};

/// Maximum interval between two clicks on the same row to treat them as a double-click.
const DOUBLE_CLICK_WINDOW: Duration = Duration::from_millis(400);

/// Debounce window for cursor-following Quick Look preview requests.
const PREVIEW_DEBOUNCE: Duration = Duration::from_millis(35);

/// Target Retina display scale for scaled Quick Look image decodes.
const IMAGE_DECODE_SCALE: f32 = 2.0;

#[derive(Clone, Copy, Debug)]
struct ClickRecord {
    side: PaneSide,
    index: usize,
    at: Instant,
}

/// Root state for the zeropane window.
pub struct AppState {
    pub left: PaneState,
    pub right: PaneState,
    pub active: PaneSide,
    pub home_dir: Option<PathBuf>,
    pub app_handle: Option<AppHandle<AppState>>,
    pub status_notice: Option<String>,
    /// Active opposite-pane Quick Look preview (if open). Shadowed `PaneState` stays intact.
    pub preview: Option<PreviewState>,
    preview_loader: Latest<PreviewOutcome>,
    preview_rev: u64,
    image_cache: Option<ImageCache>,
    last_click: Option<ClickRecord>,
}

impl AppState {
    /// Creates a new live application state starting both panes in `start_dir`.
    #[must_use]
    pub fn new(
        start_dir: PathBuf,
        home_dir: Option<PathBuf>,
        app_handle: Option<AppHandle<AppState>>,
    ) -> Self {
        Self {
            left: PaneState::new(start_dir.clone()),
            right: PaneState::new(start_dir),
            active: PaneSide::Left,
            home_dir,
            app_handle,
            status_notice: None,
            preview: None,
            preview_loader: Latest::default().debounce(PREVIEW_DEBOUNCE),
            preview_rev: 0,
            image_cache: None,
            last_click: None,
        }
    }

    /// Creates a deterministic state with pre-populated panes (for headless scenes and tests).
    #[cfg(test)]
    #[must_use]
    pub fn with_panes(
        left: PaneState,
        right: PaneState,
        active: PaneSide,
        home_dir: Option<PathBuf>,
    ) -> Self {
        Self {
            left,
            right,
            active,
            home_dir,
            app_handle: None,
            status_notice: None,
            preview: None,
            preview_loader: Latest::default().debounce(PREVIEW_DEBOUNCE),
            preview_rev: 0,
            image_cache: None,
            last_click: None,
        }
    }

    /// Attaches Rune's window `Waker` to the off-thread preview loader and image cache (`AppSpec::setup`).
    pub fn setup(&mut self, waker: Waker) {
        self.preview_loader.set_waker(waker.clone());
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

        if self.poll_image_readiness() {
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

    /// Returns the active Quick Look preview if it currently shadows `side`.
    #[must_use]
    pub fn preview_for(&self, side: PaneSide) -> Option<&PreviewState> {
        self.preview.as_ref().filter(|p| p.target_pane == side)
    }

    /// Switches active focus between the left and right panes, closing Quick Look first if open.
    pub fn switch_active_pane(&mut self, tx: &mut Tx) {
        if self.preview.is_some() {
            self.close_preview(tx);
        }
        self.set_active_pane(self.active.opposite());
    }

    /// Sets active focus to `side`, refreshing both panes so active/inactive highlight updates.
    pub fn set_active_pane(&mut self, side: PaneSide) {
        if self.active != side {
            if self.preview.as_ref().is_some_and(|p| p.target_pane == side) {
                self.preview_loader.cancel();
                self.preview = None;
            }
            self.active = side;
            self.status_notice = None;
            self.left.revision = self.left.revision.wrapping_add(1);
            self.right.revision = self.right.revision.wrapping_add(1);
        }
    }

    /// Toggles opposite-pane Quick Look preview mode on or off.
    pub fn toggle_preview(&mut self, tx: &mut Tx) {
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

    /// Closes Quick Look, cancels in-flight work, drops payload memory, and restores opposite scroll.
    pub fn close_preview(&mut self, tx: &mut Tx) {
        self.preview_loader.cancel();
        if let Some(prev) = self.preview.take() {
            let target = prev.target_pane;
            let saved_y = self.pane(target).current_scroll_y();
            self.pane_mut(target).revision = self.pane(target).revision.wrapping_add(1);
            tx.scroll_to_instant(target.scroll_key(), 0.0, saved_y);
            tx.instant();
        }
    }

    /// Refreshes the open Quick Look preview to track the active pane's current selection.
    pub fn refresh_preview_for_active(&mut self, tx: &mut Tx) {
        if self.preview.is_none() {
            return;
        }
        let target = self.active.opposite();
        self.preview_loader.cancel();
        let rev = self.next_preview_rev();

        let Some(entry) = self.active_pane().selected_entry().cloned() else {
            self.preview = Some(PreviewState::empty(target, rev));
            return;
        };

        let preview_state = PreviewState::loading_for_entry(target, &entry, rev);
        let scroll_key = preview_state.scroll_key();
        self.preview = Some(preview_state);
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
        let content = match outcome.payload {
            PreviewPayload::Text(text) => PreviewContent::Text(text),
            PreviewPayload::Metadata(meta) => PreviewContent::Metadata(meta),
            PreviewPayload::Error(msg) => PreviewContent::Error(msg),
            PreviewPayload::StartImage { fallback_meta } => {
                let cache = self
                    .image_cache
                    .get_or_insert_with(|| ImageCache::new(std::sync::Arc::new(|| {})));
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

    fn poll_image_readiness(&mut self) -> bool {
        let Some(preview) = self.preview.as_mut() else {
            return false;
        };
        let PreviewContent::Image(img) = &mut preview.content else {
            return false;
        };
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

    fn next_preview_rev(&mut self) -> u64 {
        self.preview_rev = self.preview_rev.wrapping_add(1).max(1);
        self.preview_rev
    }

    /// Triggers asynchronous initial directory loads for both panes after frame 1 (`App::on_ready`).
    pub fn start_initial_loads(&mut self) {
        let left_dir = self.left.cwd.clone();
        let right_dir = self.right.cwd.clone();
        self.navigate_pane(PaneSide::Left, left_dir, None);
        self.navigate_pane(PaneSide::Right, right_dir, None);
    }

    /// Navigates `side` to `target_dir` off the UI thread with generation fencing.
    pub fn navigate_pane(
        &mut self,
        side: PaneSide,
        target_dir: PathBuf,
        select_child_name: Option<String>,
    ) {
        self.status_notice = None;
        let generation = self
            .pane_mut(side)
            .begin_navigation(target_dir.clone(), select_child_name);

        let Some(handle) = self.app_handle.clone() else {
            return;
        };

        let task_name = match side {
            PaneSide::Left => "zeropane read left dir",
            PaneSide::Right => "zeropane read right dir",
        };
        let _ = rune::task::spawn(task_name, move || {
            let result = fs::read_directory_entries(&target_dir, SystemTime::now());
            handle.update_if(move |state, tx| {
                let changed = state.apply_load_result(side, generation, result);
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

    /// Applies an asynchronous directory load result for `side` if `generation` is still current.
    pub fn apply_load_result(
        &mut self,
        side: PaneSide,
        generation: u64,
        result: Result<Vec<DirEntry>, String>,
    ) -> bool {
        self.pane_mut(side).apply_load_result(generation, result)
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
        self.set_active_pane(side);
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

    /// Scrolls the active pane's viewport if keyboard navigation moved selection off-screen.
    pub fn sync_active_scroll(&mut self, tx: &mut Tx) {
        let side = self.active;
        if let Some(target_y) = self.pane(side).target_scroll_for_selection() {
            self.pane(side).set_scroll_y(target_y);
            tx.scroll_to_y(side.scroll_key(), target_y);
        }
    }

    /// Window-wide capture-phase keyboard handler.
    ///
    /// Claims pane navigation and Quick Look keys while leaving standard macOS shortcuts
    /// (`⌘Q`, `⌘W`, `⌘M`, `⌘H`) untouched so native menu bar and system actions work normally.
    pub fn on_key_capture(&mut self, ev: &KeyEvent, tx: &mut Tx) -> bool {
        if tx.text_focused() {
            return false;
        }

        let no_mods = !ev.mods.cmd && !ev.mods.ctrl && !ev.mods.alt && !ev.mods.shift;
        let cmd_only = ev.mods.cmd && !ev.mods.ctrl && !ev.mods.alt && !ev.mods.shift;

        match &ev.key {
            Key::Text(s) if no_mods && s == " " => {
                self.toggle_preview(tx);
                true
            }
            Key::Escape if no_mods && self.preview.is_some() => {
                self.close_preview(tx);
                true
            }
            Key::Tab if no_mods => {
                self.switch_active_pane(tx);
                true
            }
            Key::Up if cmd_only => {
                self.navigate_parent(self.active);
                true
            }
            Key::Up if no_mods => {
                if self.active_pane_mut().move_up() {
                    self.sync_active_scroll(tx);
                    if self.preview.is_some() {
                        self.refresh_preview_for_active(tx);
                    }
                }
                true
            }
            Key::Down if no_mods => {
                if self.active_pane_mut().move_down() {
                    self.sync_active_scroll(tx);
                    if self.preview.is_some() {
                        self.refresh_preview_for_active(tx);
                    }
                }
                true
            }
            Key::Home if no_mods => {
                if self.active_pane_mut().move_home() {
                    self.sync_active_scroll(tx);
                    if self.preview.is_some() {
                        self.refresh_preview_for_active(tx);
                    }
                }
                true
            }
            Key::End if no_mods => {
                if self.active_pane_mut().move_end() {
                    self.sync_active_scroll(tx);
                    if self.preview.is_some() {
                        self.refresh_preview_for_active(tx);
                    }
                }
                true
            }
            Key::PageUp if no_mods => {
                if self.active_pane_mut().page_up() {
                    self.sync_active_scroll(tx);
                    if self.preview.is_some() {
                        self.refresh_preview_for_active(tx);
                    }
                }
                true
            }
            Key::PageDown if no_mods => {
                if self.active_pane_mut().page_down() {
                    self.sync_active_scroll(tx);
                    if self.preview.is_some() {
                        self.refresh_preview_for_active(tx);
                    }
                }
                true
            }
            Key::Enter if no_mods => {
                self.activate_selected(self.active, tx);
                true
            }
            Key::Backspace if no_mods => {
                self.navigate_parent(self.active);
                true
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pane::PaneLoadState;
    use rune::{App, AppSpec, Env, Mods, Runtime, el};
    use rune_highlights::Lang;

    fn fixture_entries(base: &str) -> Vec<DirEntry> {
        vec![
            DirEntry::parent_row(PathBuf::from("/Users/sim")),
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
            PathBuf::from("/Users/sim/Projects/zeropane"),
            fixture_entries("/Users/sim/Projects/zeropane"),
            1,
        );
        let right = PaneState::with_entries(
            PathBuf::from("/Users/sim/Documents"),
            fixture_entries("/Users/sim/Documents"),
            0,
        );
        AppState::with_panes(
            left,
            right,
            PaneSide::Left,
            Some(PathBuf::from("/Users/sim")),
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

    fn send_key(rt: &mut Runtime<AppState>, key: Key, mods: Mods) {
        rt.key(KeyEvent { key, mods });
        rt.frame(0.0);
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
            PathBuf::from("/Users/sim/Projects/zeropane/src")
        );
        assert_eq!(rt.state.left.load_state, PaneLoadState::Loading);
        assert_eq!(rt.state.right.cwd, right_before);
        assert_eq!(rt.state.right.load_state, PaneLoadState::Ready);
    }

    #[test]
    fn backspace_and_cmd_up_navigate_to_parent_and_schedule_reselect() {
        let mut rt = runtime_with_keys(fixture_state());

        send_key(&mut rt, Key::Backspace, Mods::default());
        assert_eq!(rt.state.left.cwd, PathBuf::from("/Users/sim/Projects"));
        assert_eq!(
            rt.state.left.pending_select_name.as_deref(),
            Some("zeropane")
        );

        let cmd_mods = Mods {
            cmd: true,
            ..Mods::default()
        };
        send_key(&mut rt, Key::Up, cmd_mods);
        assert_eq!(rt.state.left.cwd, PathBuf::from("/Users/sim"));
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
        assert_eq!(rt.state.right.cwd, PathBuf::from("/Users/sim/Documents"));

        let t1 = t0 + Duration::from_millis(120);
        rt.update(|state, tx| state.click_row(PaneSide::Right, 1, t1, tx));
        rt.frame(0.0);
        assert_eq!(
            rt.state.right.cwd,
            PathBuf::from("/Users/sim/Documents/src")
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
            .begin_navigation(PathBuf::from("/Users/sim/A"), None);
        let second_gen = state
            .left
            .begin_navigation(PathBuf::from("/Users/sim/B"), None);

        assert!(!state.apply_load_result(PaneSide::Left, first_gen, Ok(Vec::new())));
        assert_eq!(state.left.load_state, PaneLoadState::Loading);

        assert!(state.apply_load_result(
            PaneSide::Left,
            second_gen,
            Ok(fixture_entries("/Users/sim/B"))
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
            path: PathBuf::from("/Users/sim/Projects/zeropane/other.rs"),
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
            path: PathBuf::from("/Users/sim/Projects/zeropane/Cargo.toml"),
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
}
