//! SSH remote connection workflow, Connect to Server (`⌘K`) popover, on-demand remote symlink
//! resolution, and zero-idle session lifecycle coordination.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::SystemTime;

use rune::{Key, KeyEvent, TextEdit, Tx};

use crate::fs::{self, DirEntry, EntryKind};
use crate::location::{
    Location, ParsedSshLocation, RemotePath, RemotePathSpec, SshTarget, is_ssh_uri,
    parse_connect_target,
};
use crate::pane::PaneSide;
use crate::ssh::config::{self, SshHostEntry};
#[cfg(test)]
use crate::ssh::session::RemoteFsBackend;
use crate::ssh::session::RemoteStatKind;
use crate::ssh::sftp::MAX_REMOTE_DIR_ENTRIES;

use super::input::is_letter_key;
use super::{AppState, pane_side_index};

/// Stable element key for the Connect to Server (`⌘K`) target/filter text input.
pub const CONNECT_SERVER_INPUT_KEY: &str = "connect-server-input";

/// Active state for the on-demand Connect to Server popover (`⌘K` / `Go -> Connect to Server…`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConnectServerPopoverState {
    /// `true` while on-demand off-UI-thread `~/.ssh/config` host discovery is running.
    pub loading: bool,
    /// Concrete SSH host entries discovered from `~/.ssh/config` (and bounded `Include` files).
    pub hosts: Vec<SshHostEntry>,
    /// Highlighted index within the currently filtered host list.
    pub selected: usize,
    /// Optional inline validation error shown when a custom target or URI fails to parse.
    pub error: Option<String>,
    /// Generation counter used to discard stale `~/.ssh/config` scan completions.
    pub scan_generation: u64,
    /// Optional deterministic active SSH targets override for headless scenes.
    pub demo_active_targets: Option<Vec<SshTarget>>,
}

impl AppState {
    /// Attaches a deterministic mock [`RemoteFsBackend`] for unit tests (never spawns `/usr/bin/ssh`).
    #[cfg(test)]
    pub fn set_remote_backend(&mut self, backend: Arc<dyn RemoteFsBackend>) {
        self.ssh_backend = backend;
        self.sync_remote_backend = true;
    }

    /// Returns currently active SSH session targets (using deterministic demo overrides when set).
    #[must_use]
    pub fn active_ssh_targets(&self) -> Vec<SshTarget> {
        if let Some(demo) = self
            .connect_server
            .as_ref()
            .and_then(|pop| pop.demo_active_targets.as_ref())
        {
            return demo.clone();
        }
        self.ssh_backend.active_targets()
    }

    /// Returns `true` if at least one remote SSH session is active (or shown in a demo scene).
    #[must_use]
    pub fn has_active_ssh_session(&self) -> bool {
        self.left.is_remote() || self.right.is_remote() || !self.active_ssh_targets().is_empty()
    }

    /// Toggles the on-demand Connect to Server popover (`⌘K`).
    pub fn toggle_connect_server_popover(&mut self, tx: &mut Tx) -> bool {
        if self.window_closed {
            self.reopen_window(tx);
        }
        if self.connect_server.is_some() {
            self.close_connect_server_popover(Some(tx))
        } else {
            self.open_connect_server_popover(tx)
        }
    }

    /// Opens the on-demand Connect to Server popover (`⌘K` / `Go -> Connect to Server…`),
    /// parsing `~/.ssh/config` off the UI thread only when invoked.
    pub fn open_connect_server_popover(&mut self, tx: &mut Tx) -> bool {
        if self.window_closed {
            self.reopen_window(tx);
        }
        if self.has_modal_banner() {
            return false;
        }
        self.dismiss_transient_ui(tx);
        self.close_empty_filter_bar(self.active);

        self.ssh_config_scan_gen = self.ssh_config_scan_gen.wrapping_add(1).max(1);
        let generation = self.ssh_config_scan_gen;
        self.connect_server_edit = TextEdit::default();

        if let Some(handle) = self.app_handle.clone() {
            let home_dir = self.home_dir.clone();
            self.connect_server = Some(ConnectServerPopoverState {
                loading: true,
                hosts: Vec::new(),
                selected: 0,
                error: None,
                scan_generation: generation,
                demo_active_targets: None,
            });
            let _ = rune::task::spawn("zeropane-ssh-config-scan", move || {
                let hosts = config::discover_ssh_hosts(home_dir.as_deref());
                handle.update(move |s, tx| {
                    s.apply_ssh_config_scan_results(generation, hosts);
                    tx.instant();
                });
            });
        } else {
            // Headless runs and unit tests stay deterministic without reading host `~/.ssh/config`.
            self.connect_server = Some(ConnectServerPopoverState {
                loading: false,
                hosts: Vec::new(),
                selected: 0,
                error: None,
                scan_generation: generation,
                demo_active_targets: None,
            });
        }

        tx.focus(CONNECT_SERVER_INPUT_KEY, true);
        self.sync_standard_undo_menu();
        true
    }

    /// Opens the Connect to Server popover with deterministic hosts and active sessions (for scenes/tests).
    #[cfg(any(test, feature = "devtools"))]
    pub fn open_connect_server_popover_with_items(
        &mut self,
        hosts: Vec<SshHostEntry>,
        active_targets: Vec<SshTarget>,
    ) {
        self.ssh_config_scan_gen = self.ssh_config_scan_gen.wrapping_add(1).max(1);
        self.connect_server_edit = TextEdit::default();
        self.connect_server = Some(ConnectServerPopoverState {
            loading: false,
            hosts,
            selected: 0,
            error: None,
            scan_generation: self.ssh_config_scan_gen,
            demo_active_targets: Some(active_targets),
        });
        self.sync_standard_undo_menu();
    }

    /// Applies an off-thread `~/.ssh/config` discovery result if `generation` matches.
    pub fn apply_ssh_config_scan_results(&mut self, generation: u64, hosts: Vec<SshHostEntry>) {
        let Some(pop) = self.connect_server.as_mut() else {
            return;
        };
        if pop.scan_generation != generation {
            return;
        }
        pop.loading = false;
        pop.hosts = hosts;
        self.clamp_connect_server_selection();
    }

    /// Closes the Connect to Server popover, discards parsed host entries, and blurs its input.
    pub fn close_connect_server_popover(&mut self, tx: Option<&mut Tx>) -> bool {
        let closed = self.connect_server.take().is_some();
        self.connect_server_edit = TextEdit::default();
        if closed {
            if let Some(tx) = tx {
                tx.blur();
            }
            self.sync_standard_undo_menu();
        }
        closed
    }

    /// Returns discovered SSH hosts matching the current filter query in declaration order.
    #[must_use]
    pub fn connect_server_filtered_hosts(&self) -> Vec<&SshHostEntry> {
        let Some(pop) = self.connect_server.as_ref() else {
            return Vec::new();
        };
        let query_lower = self.connect_server_edit.text.trim().to_lowercase();
        pop.hosts
            .iter()
            .filter(|host| host.matches_query(&query_lower))
            .collect()
    }

    /// Clears inline validation errors and clamps selection whenever the popover input text changes.
    pub fn on_connect_server_input_changed(&mut self) {
        if let Some(pop) = self.connect_server.as_mut() {
            pop.error = None;
            pop.selected = 0;
        }
        self.clamp_connect_server_selection();
    }

    fn clamp_connect_server_selection(&mut self) {
        let count = self.connect_server_filtered_hosts().len();
        if let Some(pop) = self.connect_server.as_mut() {
            if count == 0 {
                pop.selected = 0;
            } else {
                pop.selected = pop.selected.min(count - 1);
            }
        }
    }

    /// Moves selection down inside the filtered SSH host list.
    pub fn connect_server_move_down(&mut self) -> bool {
        let count = self.connect_server_filtered_hosts().len();
        let Some(pop) = self.connect_server.as_mut() else {
            return false;
        };
        if count == 0 {
            return false;
        }
        let next = (pop.selected + 1).min(count - 1);
        let changed = next != pop.selected;
        pop.selected = next;
        changed
    }

    /// Moves selection up inside the filtered SSH host list.
    pub fn connect_server_move_up(&mut self) -> bool {
        let Some(pop) = self.connect_server.as_mut() else {
            return false;
        };
        let next = pop.selected.saturating_sub(1);
        let changed = next != pop.selected;
        pop.selected = next;
        changed
    }

    /// Connects the active pane to a clicked or selected discovered SSH host alias.
    pub fn activate_connect_server_host(&mut self, alias: &str, tx: &mut Tx) -> bool {
        let parsed = ParsedSshLocation {
            target: SshTarget::new(alias),
            path: RemotePathSpec::Home,
        };
        self.close_connect_server_popover(Some(tx));
        let side = self.active;
        self.connect_ssh_pane(side, parsed, tx);
        true
    }

    /// Submits the Connect to Server popover (`Return`): connects to the highlighted discovered
    /// host match or parses a custom host / `ssh://` URI directly.
    pub fn submit_connect_server(&mut self, tx: &mut Tx) -> bool {
        let Some(selected) = self.connect_server.as_ref().map(|p| p.selected) else {
            return false;
        };
        let trimmed = self.connect_server_edit.text.trim().to_owned();
        let explicit_custom = is_ssh_uri(&trimmed)
            || trimmed.contains('@')
            || trimmed.contains(':')
            || trimmed.contains('/');

        if !explicit_custom {
            let highlighted_alias = self
                .connect_server_filtered_hosts()
                .get(selected)
                .map(|host| host.alias.clone());
            if let Some(alias) = highlighted_alias {
                return self.activate_connect_server_host(&alias, tx);
            }
        }

        match parse_connect_target(&trimmed) {
            Ok(parsed) => {
                self.close_connect_server_popover(Some(tx));
                let side = self.active;
                self.connect_ssh_pane(side, parsed, tx);
                true
            }
            Err(message) => {
                if let Some(pop) = self.connect_server.as_mut() {
                    pop.error = Some(message);
                }
                tx.focus(CONNECT_SERVER_INPUT_KEY, false);
                false
            }
        }
    }

    /// Intercepts keyboard navigation and dismissal while the Connect to Server popover is open.
    pub fn handle_connect_server_key(&mut self, ev: &KeyEvent, tx: &mut Tx) -> bool {
        let no_mods = !ev.mods.cmd && !ev.mods.ctrl && !ev.mods.alt && !ev.mods.shift;
        let cmd_only = ev.mods.cmd && !ev.mods.ctrl && !ev.mods.alt && !ev.mods.shift;

        if cmd_only && is_letter_key(&ev.key, tx.key_base(), 'k') {
            self.close_connect_server_popover(Some(tx));
            return true;
        }
        match &ev.key {
            Key::Escape if no_mods => {
                self.close_connect_server_popover(Some(tx));
                true
            }
            Key::Down if no_mods => {
                self.connect_server_move_down();
                true
            }
            Key::Up if no_mods => {
                self.connect_server_move_up();
                true
            }
            Key::Enter if no_mods => {
                let _ = self.submit_connect_server(tx);
                true
            }
            _ => false,
        }
    }

    /// Initiates a generation-fenced SSH/SFTP connection and directory listing on `side`.
    pub fn connect_ssh_pane(&mut self, side: PaneSide, parsed: ParsedSshLocation, tx: &mut Tx) {
        self.connect_ssh_pane_with_history(side, parsed, true, tx);
    }

    pub(super) fn connect_ssh_pane_with_history(
        &mut self,
        side: PaneSide,
        parsed: ParsedSshLocation,
        record_history: bool,
        tx: &mut Tx,
    ) {
        let provisional_path = match &parsed.path {
            RemotePathSpec::Home => "/".to_owned(),
            RemotePathSpec::HomeRelative(sub) => format!("/~/{sub}"),
            RemotePathSpec::Absolute(path) => path.clone(),
        };
        let provisional_loc =
            Location::Ssh(RemotePath::new(parsed.target.clone(), provisional_path));

        self.prepare_pane_navigation(side, provisional_loc, None, record_history);
        let generation = self.pane(side).load_gen;
        let cancel = self.reset_pane_load_cancel(side);
        self.pending_ssh_connect[pane_side_index(side)] = Some(parsed.clone());
        let backend = Arc::clone(&self.ssh_backend);
        let label = parsed.target.display_label();
        self.status_notice = Some(format!("Connecting to {label}…"));

        if let Some(handle) = self.app_handle.clone() {
            let task_name = match side {
                PaneSide::Left => "zeropane ssh connect left",
                PaneSide::Right => "zeropane ssh connect right",
            };
            let _ = rune::task::spawn(task_name, move || {
                let result = backend.list_parsed(&parsed, SystemTime::now(), &|| {
                    cancel.load(Ordering::Relaxed)
                });
                handle.update_if(move |state, tx| {
                    state.finish_ssh_connect(side, generation, result, tx)
                });
            });
            return;
        }

        #[cfg(test)]
        if self.sync_remote_backend {
            let result = backend.list_parsed(&parsed, SystemTime::now(), &|| {
                cancel.load(Ordering::Relaxed)
            });
            let _ = self.finish_ssh_connect(side, generation, result, tx);
        }
        #[cfg(not(test))]
        let _ = tx;
    }

    fn finish_ssh_connect(
        &mut self,
        side: PaneSide,
        generation: u64,
        result: Result<(RemotePath, fs::DirListing), String>,
        tx: &mut Tx,
    ) -> bool {
        if self.pane(side).load_gen != generation {
            return false;
        }
        self.status_notice = None;
        let listing_result = match result {
            Ok((resolved, listing)) => {
                self.pane_mut(side).cwd = Location::Ssh(resolved);
                Ok(listing)
            }
            Err(err) => Err(err),
        };
        let changed = self.apply_listing_result(side, generation, listing_result);
        if changed {
            self.reconcile_ssh_sessions();
            tx.scroll_to_instant(side.scroll_key(), 0.0, 0.0);
            if let Some(target_y) = self.pane(side).target_scroll_for_selection() {
                self.pane(side).set_scroll_y(target_y);
                tx.scroll_to_instant(side.scroll_key(), 0.0, target_y);
            }
            if side == self.active && self.preview.is_some() {
                self.refresh_preview_for_active(tx);
            }
        }
        changed
    }

    /// Resolves a remote symbolic link on demand via SFTP `STAT` when the user presses `Return` or
    /// double-clicks it (avoiding per-entry `STAT` round trips during directory listing).
    pub(super) fn activate_remote_symlink(&mut self, side: PaneSide, entry: DirEntry, tx: &mut Tx) {
        let Some(remote) = entry.path.as_ssh().cloned() else {
            return;
        };
        let generation = self.pane(side).load_gen;
        let backend = Arc::clone(&self.ssh_backend);

        if let Some(handle) = self.app_handle.clone() {
            let _ = rune::task::spawn("zeropane ssh stat symlink", move || {
                let outcome = backend.stat_follow(&remote);
                handle.update_if(move |state, tx| {
                    state.finish_remote_symlink_activation(side, generation, entry, outcome, tx)
                });
            });
            return;
        }

        #[cfg(test)]
        if self.sync_remote_backend {
            let outcome = backend.stat_follow(&remote);
            let _ = self.finish_remote_symlink_activation(side, generation, entry, outcome, tx);
        }
        #[cfg(not(test))]
        let _ = tx;
    }

    fn finish_remote_symlink_activation(
        &mut self,
        side: PaneSide,
        generation: u64,
        entry: DirEntry,
        outcome: Result<RemoteStatKind, String>,
        tx: &mut Tx,
    ) -> bool {
        if self.pane(side).load_gen != generation {
            return false;
        }
        match outcome {
            Ok(RemoteStatKind::Directory) => {
                self.navigate_pane(side, entry.path, None);
            }
            Ok(RemoteStatKind::File {
                size_bytes,
                mode,
                modified,
            }) => {
                // Resolved target is a regular file: build a non-symlink synthetic entry with
                // STAT metadata and open bounded Quick Look preview immediately (no debounce).
                let mut resolved_entry = entry;
                resolved_entry.is_symlink = false;
                resolved_entry.kind = EntryKind::File;
                if let Some(sz) = size_bytes {
                    resolved_entry.size_bytes = Some(sz);
                    resolved_entry.size_label = fs::format_size(EntryKind::File, Some(sz));
                }
                if mode.is_some() {
                    resolved_entry.mode = mode;
                }
                if modified.is_some() {
                    resolved_entry.modified_at = modified;
                    resolved_entry.modified_label =
                        fs::format_modified(modified, SystemTime::now());
                }
                self.set_active_pane(side);
                self.open_remote_preview_for_resolved_entry(&resolved_entry, tx);
            }
            Ok(RemoteStatKind::Other) => {
                self.status_notice = Some(format!(
                    "Cannot open special remote file \"{}\"",
                    entry.name
                ));
            }
            Err(err) => {
                self.status_notice = Some(format!(
                    "Broken or inaccessible symlink \"{}\": {err}",
                    entry.name
                ));
            }
        }
        true
    }

    /// Cancels any previous in-flight directory load on `side` and installs a fresh cancel flag.
    pub(super) fn reset_pane_load_cancel(&mut self, side: PaneSide) -> Arc<AtomicBool> {
        let idx = pane_side_index(side);
        if let Some(prev) = self.pane_load_cancel[idx].take() {
            prev.store(true, Ordering::Relaxed);
        }
        let next = Arc::new(AtomicBool::new(false));
        self.pane_load_cancel[idx] = Some(Arc::clone(&next));
        next
    }

    /// Signals cancellation to any in-flight directory loads on both panes.
    pub(super) fn cancel_all_pane_loads(&mut self) {
        for slot in &mut self.pane_load_cancel {
            if let Some(flag) = slot.take() {
                flag.store(true, Ordering::Relaxed);
            }
        }
        self.pending_ssh_connect = [None, None];
    }

    /// Reconciles active SSH sessions with both panes plus any in-flight remote operations,
    /// queued transfer steps, conflict/delete prompts, or remote previews.
    ///
    /// Because opposite-pane Quick Look overlays `self.preview` without clearing the shadowed
    /// pane's `PaneState.cwd`, a remote pane covered by Quick Look stays connected automatically.
    /// Any cached SSH target unreferenced by both panes and active background work is terminated
    /// promptly.
    pub fn reconcile_ssh_sessions(&self) {
        let mut keep: Vec<&SshTarget> = Vec::with_capacity(4);
        if let Some(t) = self.left.ssh_target() {
            keep.push(t);
        }
        if let Some(t) = self.right.ssh_target() {
            keep.push(t);
        }
        if let Some(op) = self.active_op.as_ref() {
            if let Some(step) = op.active_step.as_ref() {
                if let Some(r) = step.src.as_ssh() {
                    keep.push(&r.target);
                }
                if let Some(r) = step.dst_dir.as_ssh() {
                    keep.push(&r.target);
                }
            }
            for queued in &op.remaining {
                if let Some(r) = queued.item.src.as_ssh() {
                    keep.push(&r.target);
                }
                if let Some(r) = queued.item.dst_dir.as_ssh() {
                    keep.push(&r.target);
                }
            }
        }
        if let Some(conflict) = self.pending_conflict.as_ref() {
            if let Some(r) = conflict.info.src.as_ssh() {
                keep.push(&r.target);
            }
            if let Some(r) = conflict.info.dst_dir.as_ssh() {
                keep.push(&r.target);
            }
            for queued in &conflict.remaining {
                if let Some(r) = queued.item.src.as_ssh() {
                    keep.push(&r.target);
                }
                if let Some(r) = queued.item.dst_dir.as_ssh() {
                    keep.push(&r.target);
                }
            }
        }
        if let Some(del) = self.pending_remote_delete.as_ref() {
            for target in &del.targets {
                keep.push(&target.target);
            }
        }
        if let Some(pending) = self.pending_remote_preview.as_ref()
            && let Some(r) = pending.entry.path.as_ssh()
        {
            keep.push(&r.target);
        }
        if let Some(preview) = self.preview.as_ref()
            && let Some(r) = preview.source_path.as_ssh()
        {
            keep.push(&r.target);
        }

        for active in self.ssh_backend.active_targets() {
            if !keep.contains(&&active) {
                let _ = self.ssh_backend.disconnect(&active);
            }
        }
    }

    /// Explicitly disconnects `target` (from `⌘K` popover or remote pane context menu) and
    /// transitions any pane currently displaying `target` back to a readable local fallback folder.
    pub fn disconnect_ssh_target(&mut self, target: &SshTarget, tx: &mut Tx) -> bool {
        let mut affected = false;
        let disconnected = self.ssh_backend.disconnect(target);

        if let Some(pop) = self.connect_server.as_mut()
            && let Some(demo) = pop.demo_active_targets.as_mut()
        {
            let before = demo.len();
            demo.retain(|t| t != target);
            if demo.len() != before {
                affected = true;
            }
        }

        for side in [PaneSide::Left, PaneSide::Right] {
            if self.pane(side).ssh_target() == Some(target) {
                let fallback = self.fallback_local_dir(side);
                self.navigate_pane(side, fallback, None);
                affected = true;
            }
        }

        if disconnected || affected {
            self.status_notice = Some(format!("Disconnected from {}", target.display_label()));
            tx.instant();
            true
        } else {
            false
        }
    }

    /// Terminates all active SSH/SFTP sessions cleanly (used on `⌘W` standby and `⌘Q` quit).
    pub fn disconnect_all_ssh_sessions(&self) {
        self.ssh_backend.disconnect_all();
    }

    /// Returns a readable local fallback directory for `side` (preferring its last local folder).
    #[must_use]
    pub fn fallback_local_dir(&self, side: PaneSide) -> PathBuf {
        let last = &self.last_local_dirs[pane_side_index(side)];
        if last.is_dir() {
            return last.clone();
        }
        if let Some(home) = &self.home_dir
            && home.is_dir()
        {
            return home.clone();
        }
        PathBuf::from("/")
    }

    /// Sets a concise truncation notice when a bounded remote or virtual `.zip` directory hit its
    /// safety entry/Central Directory cap.
    pub(super) fn note_remote_truncation_if_needed(&mut self, side: PaneSide) {
        if !self.pane(side).truncated {
            return;
        }
        if self.pane(side).is_zip() {
            self.status_notice = Some(format!(
                "Archive listing truncated (limit: {} entries / 16 MiB Central Directory)",
                crate::zip_fs::VIRTUAL_MAX_ENTRIES
            ));
        } else {
            self.status_notice = Some(format!(
                "Showing first {} remote items (directory truncated)",
                MAX_REMOTE_DIR_ENTRIES
            ));
        }
    }
}
