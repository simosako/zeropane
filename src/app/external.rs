//! External macOS app integrations: Open in Editor, Editor App picker, Open in Terminal,
//! Terminal App picker, Reveal/Open in Finder, and Copy Path.

use std::path::{Path, PathBuf};

use rune::{FileDialogOptions, FileDialogResult, Tx};

use crate::editor::{
    self, EditorLaunchError, EditorOption, EditorPreference, KnownEditor, MAX_EDITOR_OPEN_BATCH,
};
use crate::finder::{self, FinderLaunchError, MAX_REVEAL_BATCH};
use crate::fs::{self, EntryKind};
use crate::pane::{PaneLoadState, PaneSide};
use crate::terminal::{self, TerminalLaunchError, TerminalOption, TerminalPreference};

use super::AppState;

/// Active state for the on-demand Editor App picker popover (`zeropane > Editor App…` or first-use `F4`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EditorPickerState {
    /// `true` while the on-demand off-UI-thread editor scan is still running.
    pub loading: bool,
    /// Detected editors (plus the configured editor marked unavailable if missing on disk).
    pub items: Vec<EditorOption>,
    /// Highlighted row index inside `items`.
    pub selected: usize,
    /// Generation counter used to discard stale scan completions.
    pub scan_generation: u64,
    /// Optional pending local path(s) to launch immediately once the user picks an editor.
    pub pending_launch: Option<Vec<PathBuf>>,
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

/// Recorded macOS Finder launch request inspected in headless unit/runtime tests.
#[cfg(test)]
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FinderLaunchRequest {
    Reveal(Vec<PathBuf>),
    OpenDir(PathBuf),
}

/// Internal description of an off-thread Finder launch used to format status feedback.
#[derive(Clone, Debug)]
pub(super) enum FinderDispatch {
    Reveal {
        paths: Vec<PathBuf>,
        single_name: Option<String>,
    },
    OpenDir {
        dir: PathBuf,
        batch_overflow_count: Option<usize>,
    },
}

impl AppState {
    /// Opens the on-demand Editor App picker popover (`zeropane > Editor App…`), scanning
    /// standard macOS application directories off the UI thread only when invoked.
    pub fn open_editor_picker(&mut self, tx: &mut Tx) -> bool {
        self.open_editor_picker_with_pending(None, tx)
    }

    /// Opens the on-demand Editor App picker popover, optionally retaining `pending_launch`
    /// path(s) to open immediately once the user picks an editor.
    pub fn open_editor_picker_with_pending(
        &mut self,
        pending_launch: Option<Vec<PathBuf>>,
        tx: &mut Tx,
    ) -> bool {
        if self.window_closed {
            self.reopen_window(tx);
        }
        if self.has_modal_banner() {
            return false;
        }
        self.dismiss_transient_ui(tx);
        self.close_empty_filter_bar(self.active);
        tx.blur();

        self.editor_scan_gen = self.editor_scan_gen.wrapping_add(1);
        let generation = self.editor_scan_gen;

        if let Some(handle) = self.app_handle.clone() {
            let current = self.editor_app.clone();
            let home_dir = self.home_dir.clone();
            self.editor_picker = Some(EditorPickerState {
                loading: true,
                items: Vec::new(),
                selected: 0,
                scan_generation: generation,
                pending_launch,
            });
            let _ = rune::task::spawn("zeropane-editor-scan", move || {
                let items = editor::scan_installed_editors(current.as_ref(), home_dir.as_deref());
                handle.update(move |s, tx| {
                    s.apply_editor_scan_results(generation, items);
                    tx.instant();
                });
            });
        } else {
            // Headless runs and tests stay deterministic without scanning host `/Applications`.
            let mut items = vec![
                EditorOption {
                    preference: EditorPreference::Known(KnownEditor::VsCode),
                    display_name: KnownEditor::VsCode.display_name().to_owned(),
                    app_path: Some(PathBuf::from("/Applications/Visual Studio Code.app")),
                    available: true,
                },
                EditorOption {
                    preference: EditorPreference::Known(KnownEditor::TextEdit),
                    display_name: KnownEditor::TextEdit.display_name().to_owned(),
                    app_path: Some(PathBuf::from("/System/Applications/TextEdit.app")),
                    available: true,
                },
            ];
            if let Some(current) = self.editor_app.as_ref()
                && !items.iter().any(|item| &item.preference == current)
            {
                items.push(EditorOption {
                    preference: current.clone(),
                    display_name: current.display_name().to_owned(),
                    app_path: None,
                    available: false,
                });
            }
            let selected = self
                .editor_app
                .as_ref()
                .and_then(|current| items.iter().position(|item| &item.preference == current))
                .unwrap_or(0);
            self.editor_picker = Some(EditorPickerState {
                loading: false,
                items,
                selected,
                scan_generation: generation,
                pending_launch,
            });
        }
        self.sync_standard_undo_menu();
        true
    }

    /// Opens the Editor App picker with deterministic items (for headless scenes and tests).
    #[cfg(any(test, feature = "devtools"))]
    pub fn open_editor_picker_with_items(&mut self, items: Vec<EditorOption>) {
        self.editor_scan_gen = self.editor_scan_gen.wrapping_add(1);
        let selected = self
            .editor_app
            .as_ref()
            .and_then(|current| items.iter().position(|item| &item.preference == current))
            .unwrap_or(0);
        self.editor_picker = Some(EditorPickerState {
            loading: false,
            items,
            selected,
            scan_generation: self.editor_scan_gen,
            pending_launch: None,
        });
        self.sync_standard_undo_menu();
    }

    /// Applies an off-thread editor scan result when `generation` matches the open picker.
    pub fn apply_editor_scan_results(&mut self, generation: u64, items: Vec<EditorOption>) {
        let Some(picker) = self.editor_picker.as_mut() else {
            return;
        };
        if picker.scan_generation != generation {
            return;
        }
        let selected = self
            .editor_app
            .as_ref()
            .and_then(|current| items.iter().position(|item| &item.preference == current))
            .unwrap_or(0);
        picker.loading = false;
        picker.items = items;
        picker.selected = selected;
    }

    /// Closes the Editor App picker popover, discarding transient scan results and any pending
    /// launch targets from memory.
    pub fn close_editor_picker(&mut self) -> bool {
        let closed = self.editor_picker.take().is_some();
        if closed {
            self.sync_standard_undo_menu();
        }
        closed
    }

    /// Moves selection down inside the open Editor App picker popover.
    pub fn editor_picker_move_down(&mut self) -> bool {
        let Some(picker) = self.editor_picker.as_mut() else {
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

    /// Moves selection up inside the open Editor App picker popover.
    pub fn editor_picker_move_up(&mut self) -> bool {
        let Some(picker) = self.editor_picker.as_mut() else {
            return false;
        };
        let next = picker.selected.saturating_sub(1);
        let changed = next != picker.selected;
        picker.selected = next;
        changed
    }

    /// Activates item `index` inside the Editor App picker popover.
    pub fn select_editor_picker_index(&mut self, index: usize, tx: &mut Tx) -> bool {
        let target = self
            .editor_picker
            .as_ref()
            .and_then(|picker| picker.items.get(index))
            .map(|item| item.preference.clone());
        let Some(pref) = target else {
            return false;
        };
        self.set_editor_preference(pref, tx);
        true
    }

    /// Activates the currently highlighted entry inside the Editor App picker popover.
    pub fn activate_editor_picker_selected(&mut self, tx: &mut Tx) -> bool {
        let Some(selected) = self.editor_picker.as_ref().map(|picker| picker.selected) else {
            return false;
        };
        self.select_editor_picker_index(selected, tx)
    }

    /// Updates the preferred editor application, persists `state.conf`, refreshes native menu
    /// titles, closes the Editor App picker popover, and immediately launches any pending targets
    /// captured from a first-use `F4` / `Open in Editor…` action.
    pub fn set_editor_preference(&mut self, pref: EditorPreference, tx: &mut Tx) {
        let pending = self
            .editor_picker
            .take()
            .and_then(|picker| picker.pending_launch);
        let display_name = pref.display_name().to_owned();
        self.editor_app = Some(pref);
        self.flush_persisted_state();
        self.sync_native_menus();
        self.sync_standard_undo_menu();
        if let Some(paths) = pending
            && !paths.is_empty()
        {
            self.launch_paths_in_editor(paths, tx);
        } else {
            self.status_notice = Some(format!("Editor set to {display_name}"));
        }
    }

    /// Opens the native macOS `NSOpenPanel` so the user can choose a custom `.app` editor.
    pub fn choose_custom_editor_app(&mut self, tx: &mut Tx) {
        let options = FileDialogOptions {
            title: "Choose Editor Application".to_owned(),
            directory: Some(PathBuf::from("/Applications")),
            filters: vec![("Applications".to_owned(), vec!["app".to_owned()])],
            add_to_recent: false,
            ..FileDialogOptions::default()
        };
        tx.open_file(options, |s: &mut AppState, result: FileDialogResult, tx| {
            s.handle_custom_editor_dialog_result(result, tx);
        });
    }

    /// Processes the native file dialog answer from `Choose Other…` in the Editor App picker.
    pub fn handle_custom_editor_dialog_result(&mut self, result: FileDialogResult, tx: &mut Tx) {
        match result {
            Ok(Some(path)) => {
                match editor::normalize_selected_app(&path, self.home_dir.as_deref()) {
                    Ok(pref) => self.set_editor_preference(pref, tx),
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

    /// Opens the active pane's selected regular file(s) and/or regular directory(ies) in the
    /// configured macOS editor (`F4` / `File -> Open in <Editor>`), opening the on-demand Editor
    /// App picker with those targets pending when no editor is configured yet.
    pub fn open_active_selection_in_editor(&mut self, tx: &mut Tx) -> bool {
        if self.window_closed {
            return false;
        }
        self.open_pane_selection_in_editor(self.active, tx)
    }

    /// Opens `side`'s selected regular file(s) and/or regular directory(ies) in the configured
    /// macOS editor, excluding `.app` bundles, `..`, remote SSH panes, and `.zip` panes.
    pub fn open_pane_selection_in_editor(&mut self, side: PaneSide, tx: &mut Tx) -> bool {
        if self.window_closed {
            return false;
        }
        if !self.pane(side).cwd.is_local() {
            self.status_notice =
                Some("Open in Editor is only available for local files and folders".to_owned());
            return false;
        }
        if matches!(self.pane(side).load_state, PaneLoadState::Error(_)) {
            self.status_notice = Some("Cannot open in editor: directory unavailable".to_owned());
            return false;
        }
        let targets: Vec<&fs::DirEntry> = self.pane(side).action_target_entries().collect();
        if targets.is_empty() {
            self.status_notice = Some("Select a file or folder to open in editor".to_owned());
            return false;
        }
        let eligible: Vec<PathBuf> = targets
            .into_iter()
            .filter(|entry| matches!(entry.kind, EntryKind::File | EntryKind::Directory))
            .filter_map(|entry| entry.as_local_path().map(Path::to_path_buf))
            .collect();
        if eligible.is_empty() {
            self.status_notice = Some("Cannot open .app bundles in editor".to_owned());
            return false;
        }
        if eligible.len() > MAX_EDITOR_OPEN_BATCH {
            self.status_notice = Some(format!(
                "Too many items selected to open in editor (max {MAX_EDITOR_OPEN_BATCH})"
            ));
            return false;
        }
        self.launch_paths_in_editor(eligible, tx)
    }

    /// Opens `side`'s current local directory in the configured macOS editor (used by the empty
    /// pane background context menu).
    pub fn open_pane_in_editor(&mut self, side: PaneSide, tx: &mut Tx) -> bool {
        if self.window_closed {
            return false;
        }
        let Some(dir) = self.pane(side).local_cwd().map(Path::to_path_buf) else {
            self.status_notice =
                Some("Open in Editor is only available for local files and folders".to_owned());
            return false;
        };
        if matches!(self.pane(side).load_state, PaneLoadState::Error(_)) {
            self.status_notice = Some("Cannot open in editor: directory unavailable".to_owned());
            return false;
        }
        self.launch_paths_in_editor(vec![dir], tx)
    }

    /// Launches the configured macOS editor targeting `paths` off the UI thread, or opens the
    /// on-demand Editor App picker with `paths` pending when no editor is configured yet.
    ///
    /// Headless runs and automated tests record the request and report status without spawning
    /// external macOS editor processes.
    pub(super) fn launch_paths_in_editor(&mut self, paths: Vec<PathBuf>, tx: &mut Tx) -> bool {
        if paths.is_empty() {
            return false;
        }
        let Some(pref) = self.editor_app.clone() else {
            return self.open_editor_picker_with_pending(Some(paths), tx);
        };
        self.dismiss_transient_ui(tx);

        if let Some(handle) = self.app_handle.clone() {
            let home_dir = self.home_dir.clone();
            let _ = rune::task::spawn("zeropane-editor-launch", move || {
                let outcome = editor::launch_in_editor(&pref, &paths, home_dir.as_deref());
                handle.update(move |s, tx| {
                    s.finish_editor_launch(&pref, &paths, outcome);
                    tx.instant();
                });
            });
        } else {
            #[cfg(test)]
            {
                self.last_editor_launch = Some((pref.clone(), paths.clone()));
            }
            self.finish_editor_launch(&pref, &paths, Ok(()));
        }
        true
    }

    /// Updates `status_notice` after an off-thread editor launch completes or fails.
    pub fn finish_editor_launch(
        &mut self,
        pref: &EditorPreference,
        paths: &[PathBuf],
        outcome: Result<(), EditorLaunchError>,
    ) {
        match outcome {
            Ok(()) => {
                let display_name = pref.display_name();
                if paths.len() == 1 {
                    let target = paths[0].file_name().and_then(|n| n.to_str()).map_or_else(
                        || fs::abbreviate_home(&paths[0], self.home_dir.as_deref()),
                        |name| format!("\"{name}\""),
                    );
                    self.status_notice = Some(format!("Opened {target} in {display_name}"));
                } else {
                    self.status_notice =
                        Some(format!("Opened {} items in {display_name}", paths.len()));
                }
            }
            Err(err) => {
                self.status_notice = Some(err.to_string());
            }
        }
    }

    /// Opens the on-demand Terminal App picker popover (`zeropane > Terminal App…`), scanning
    /// standard macOS application directories off the UI thread only when invoked.
    pub fn open_terminal_picker(&mut self, tx: &mut Tx) -> bool {
        if self.window_closed {
            self.reopen_window(tx);
        }
        if self.has_modal_banner() {
            return false;
        }
        self.dismiss_transient_ui(tx);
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
    #[cfg(any(test, feature = "devtools"))]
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
        self.sync_standard_undo_menu();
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
        if self.window_closed {
            return false;
        }
        let Some(dir) = self.pane(side).local_cwd().map(Path::to_path_buf) else {
            self.status_notice =
                Some("Open in Terminal is only available for local folders".to_owned());
            return false;
        };
        if matches!(self.pane(side).load_state, PaneLoadState::Error(_)) {
            self.status_notice = Some("Cannot open terminal: directory unavailable".to_owned());
            return false;
        }
        self.open_directory_in_terminal(dir, tx)
    }

    /// Launches the configured macOS terminal targeting `dir` off the UI thread.
    ///
    /// Headless runs and automated tests record the request and report status without spawning
    /// external macOS terminal processes.
    pub fn open_directory_in_terminal(&mut self, dir: PathBuf, tx: &mut Tx) -> bool {
        self.dismiss_transient_ui(tx);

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
        if !self.pane(side).cwd.is_local() {
            self.status_notice =
                Some("Reveal in Finder is only available for local folders".to_owned());
            return false;
        }
        let targets: Vec<&crate::fs::DirEntry> = self.pane(side).action_target_entries().collect();
        if targets.is_empty() {
            return self.open_pane_in_finder(side, tx);
        }
        if targets.len() > MAX_REVEAL_BATCH {
            if matches!(self.pane(side).load_state, PaneLoadState::Error(_)) {
                self.status_notice =
                    Some("Cannot open in Finder: directory unavailable".to_owned());
                return false;
            }
            let Some(dir) = self.pane(side).local_cwd().map(Path::to_path_buf) else {
                return false;
            };
            return self.launch_finder(
                FinderDispatch::OpenDir {
                    dir,
                    batch_overflow_count: Some(targets.len()),
                },
                tx,
            );
        }

        let single_name = (targets.len() == 1).then(|| targets[0].name.clone());
        let paths: Vec<PathBuf> = targets
            .into_iter()
            .filter_map(|entry| entry.as_local_path().map(Path::to_path_buf))
            .collect();
        self.launch_finder(FinderDispatch::Reveal { paths, single_name }, tx)
    }

    /// Opens `side`'s current directory in macOS Finder off the UI thread.
    pub fn open_pane_in_finder(&mut self, side: PaneSide, tx: &mut Tx) -> bool {
        if self.window_closed {
            return false;
        }
        let Some(dir) = self.pane(side).local_cwd().map(Path::to_path_buf) else {
            self.status_notice =
                Some("Reveal in Finder is only available for local folders".to_owned());
            return false;
        };
        if matches!(self.pane(side).load_state, PaneLoadState::Error(_)) {
            self.status_notice = Some("Cannot open in Finder: directory unavailable".to_owned());
            return false;
        }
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
        self.dismiss_transient_ui(tx);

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
    pub(super) fn finish_finder_launch(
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
            let text = entry.posix_path_string();
            tx.copy(text);
            self.status_notice = Some(format!("Copied path for \"{}\"", entry.name));
            return true;
        }

        let count = targets.len();
        let text = targets
            .into_iter()
            .map(|entry| entry.posix_path_string())
            .collect::<Vec<_>>()
            .join("\n");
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
        let cwd = &self.pane(side).cwd;
        let text = cwd.posix_path_string();
        let short_dir = match cwd.as_zip() {
            Some(zip) => zip.archive_relative_label(),
            None => cwd.header_path_label(self.home_dir.as_deref()),
        };
        tx.copy(text);
        self.status_notice = Some(format!("Copied path \"{short_dir}\""));
        true
    }
}
