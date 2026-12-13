//! Application state, dual-pane coordination, keyboard routing, and off-thread directory loading.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

use rune::{AppHandle, Key, KeyEvent, Tx};

use crate::fs::{self, DirEntry, EntryKind};
use crate::pane::{PaneSide, PaneState};

/// Maximum interval between two clicks on the same row to treat them as a double-click.
const DOUBLE_CLICK_WINDOW: Duration = Duration::from_millis(400);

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
            last_click: None,
        }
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

    /// Switches active focus between the left and right panes.
    pub fn switch_active_pane(&mut self) {
        self.set_active_pane(self.active.opposite());
    }

    /// Sets active focus to `side`, refreshing both panes so active/inactive highlight updates.
    pub fn set_active_pane(&mut self, side: PaneSide) {
        if self.active != side {
            self.active = side;
            self.status_notice = None;
            self.left.revision = self.left.revision.wrapping_add(1);
            self.right.revision = self.right.revision.wrapping_add(1);
        }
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

        self.pane_mut(side).select_index(index);

        if is_double_click {
            self.last_click = None;
            self.activate_selected(side, tx);
        } else {
            self.last_click = Some(ClickRecord {
                side,
                index,
                at: now,
            });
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
    /// Claims pane navigation keys while leaving standard macOS shortcuts (`⌘Q`, `⌘W`, `⌘M`, `⌘H`)
    /// untouched so native menu bar and system actions work normally.
    pub fn on_key_capture(&mut self, ev: &KeyEvent, tx: &mut Tx) -> bool {
        if tx.text_focused() {
            return false;
        }

        let no_mods = !ev.mods.cmd && !ev.mods.ctrl && !ev.mods.alt && !ev.mods.shift;
        let cmd_only = ev.mods.cmd && !ev.mods.ctrl && !ev.mods.alt && !ev.mods.shift;

        match ev.key {
            Key::Tab if no_mods => {
                self.switch_active_pane();
                true
            }
            Key::Up if cmd_only => {
                self.navigate_parent(self.active);
                true
            }
            Key::Up if no_mods => {
                if self.active_pane_mut().move_up() {
                    self.sync_active_scroll(tx);
                }
                true
            }
            Key::Down if no_mods => {
                if self.active_pane_mut().move_down() {
                    self.sync_active_scroll(tx);
                }
                true
            }
            Key::Home if no_mods => {
                if self.active_pane_mut().move_home() {
                    self.sync_active_scroll(tx);
                }
                true
            }
            Key::End if no_mods => {
                if self.active_pane_mut().move_end() {
                    self.sync_active_scroll(tx);
                }
                true
            }
            Key::PageUp if no_mods => {
                if self.active_pane_mut().page_up() {
                    self.sync_active_scroll(tx);
                }
                true
            }
            Key::PageDown if no_mods => {
                if self.active_pane_mut().page_down() {
                    self.sync_active_scroll(tx);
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
}
