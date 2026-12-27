//! In-app and Finder-compatible external drag-and-drop state, validation, feedback, and handoff.

use std::collections::HashSet;
use std::path::{Component, Path, PathBuf};

use rune::{
    DragItem, DragOperation, DragOperations, DragOutcome, DropFeedback, DropInfo, FileDragId, Mods,
    PayloadDragOutcome, PayloadHoverPhase, Tx,
};

use crate::fs::{self, EntryKind};
use crate::location::{Location, SshTarget};
use crate::ops::{TransferItem, TransferKind};
use crate::pane::{PaneLoadState, PaneSide};

use super::{AppState, QueuedTransfer, path_is_same_or_descendant};

/// Lightweight metadata for a single dragged filesystem entry inside an in-app drag payload.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DragSourceItem {
    pub path: Location,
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

impl FileDragPayload {
    /// Returns `true` when this drag originated from a remote SSH pane.
    #[must_use]
    pub fn is_remote(&self) -> bool {
        self.items.first().is_some_and(|item| item.path.is_remote())
    }

    /// Returns `true` when this drag originated from a read-only virtual `.zip` pane.
    #[must_use]
    pub fn is_zip(&self) -> bool {
        self.items.first().is_some_and(|item| item.path.is_zip())
    }

    /// Returns the SSH target when dragging from a remote pane, or `None` for local/zip drags.
    #[must_use]
    pub fn source_ssh_target(&self) -> Option<&SshTarget> {
        self.items.first().and_then(|item| item.path.ssh_target())
    }
}

/// Identifies the specific UI drop target currently hovered by an active drag.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DropTarget {
    Pane(PaneSide),
    DirectoryRow {
        side: PaneSide,
        index: usize,
        path: Location,
    },
    ParentRow {
        side: PaneSide,
        path: Location,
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
    pub dst_dir: Location,
    pub dst_dev_id: Option<u64>,
}

/// Live UI state for an active in-app file drag session.
#[derive(Clone, Debug)]
pub struct ActiveDragState {
    pub payload: FileDragPayload,
    /// O(1) lookup set for dimming dragged source rows in the source pane.
    pub source_paths: HashSet<Location>,
    pub hovered_target: Option<HoveredDropTarget>,
    /// Set when the pointer hovers over a read-only virtual `.zip` pane so the UI can surface a
    /// live refusal notice without highlighting the pane as an accepted drop target.
    pub hovered_read_only_zip: Option<PaneSide>,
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
#[cfg(test)]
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
/// Performs zero disk I/O and zero heap allocations so it is safe to call on every hover frame.
#[must_use]
pub fn is_ephemeral_external_drop(paths: &[PathBuf]) -> bool {
    use std::sync::LazyLock;
    static RUNE_DROPS_DIR: LazyLock<PathBuf> =
        LazyLock::new(|| std::env::temp_dir().join("rune-drops"));

    let rune_drops_dir = RUNE_DROPS_DIR.as_path();
    paths.iter().any(|path| {
        if !path.is_absolute() || path.starts_with(rune_drops_dir) {
            return true;
        }
        let Some(parent) = path.parent() else {
            return false;
        };
        let mut window: [Option<&str>; 4] = [None; 4];
        for comp in parent.components() {
            let Component::Normal(os) = comp else {
                continue;
            };
            let Some(c) = os.to_str() else {
                continue;
            };
            if c == "rune-drops"
                || c == "TemporaryItems"
                || c == ".TemporaryItems"
                || c == "Mail Downloads"
                || c.starts_with("NSIRD_")
                || c.starts_with("(A Document Being Saved By ")
            {
                return true;
            }
            window.rotate_left(1);
            window[3] = Some(c);
            if matches!(
                window,
                [
                    Some("Containers"),
                    Some(_),
                    Some("Data"),
                    Some("tmp" | "TemporaryItems")
                ]
            ) {
                return true;
            }
        }
        false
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

/// Validates whether dropping external local `paths` onto `dst_dir` (local or remote SSH) is
/// permitted for `kind`:
/// - Local destinations preserve all existing self/descendant and same-parent Move guards.
/// - Remote SSH destinations can never equal or contain local sources, so any non-empty slice is
///   structurally valid.
#[must_use]
pub fn is_valid_external_drop_location(
    paths: &[PathBuf],
    dst_dir: &Location,
    kind: TransferKind,
) -> bool {
    match dst_dir {
        Location::Local(local) => is_valid_external_drop_destination(paths, local, kind),
        Location::Ssh(_) => !paths.is_empty(),
        Location::Zip(_) => false,
    }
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

fn is_valid_drop_items(items: &[DragSourceItem], dst_dir: &Location) -> bool {
    if items.is_empty() {
        return false;
    }
    items
        .iter()
        .all(|item| is_valid_drop_source_location(&item.path, dst_dir))
}

/// Pure lexical guard validating whether local or remote `sources` may be dropped into `dst_dir`.
///
/// Rejects empty source slices, same-parent drops, self-drops, and drops into any descendant of a
/// dragged directory on the same local filesystem or SSH target (respecting POSIX segment
/// boundaries so `/var/log2` is not treated as a descendant of `/var/log`).
#[must_use]
pub fn is_valid_drop_location_destination(sources: &[Location], dst_dir: &Location) -> bool {
    if sources.is_empty() {
        return false;
    }
    sources
        .iter()
        .all(|src| is_valid_drop_source_location(src, dst_dir))
}

fn is_valid_drop_source_location(src: &Location, dst_dir: &Location) -> bool {
    if dst_dir.is_zip() {
        return false;
    }
    if src.is_zip() {
        return true;
    }
    if src.parent().as_ref() == Some(dst_dir) {
        return false;
    }
    if dst_dir.is_same_or_descendant_of(src) {
        return false;
    }
    true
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

/// Resolves whether a local-to-local drag-and-drop transfer performs a Move or Copy under macOS
/// Finder rules:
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

/// Resolves whether an in-app drag-and-drop transfer across local and/or remote SSH locations
/// performs a Move or Copy following macOS Finder volume and modifier rules:
/// - `⌥ Option` held (including `⌥+⌘`) → Copy.
/// - `⌘ Command` held alone → Move.
/// - `(Local, Local)` → same-volume Move, cross-volume Copy.
/// - `(Ssh(a), Ssh(b))` with `a == b` → Move (same remote host).
/// - `(Local, Ssh)` | `(Ssh, Local)` | `(Ssh(a), Ssh(b))` with `a != b` → Copy.
#[must_use]
pub fn resolve_location_drag_transfer_kind(
    source_ssh: Option<&SshTarget>,
    source_dev_id: Option<u64>,
    dst_ssh: Option<&SshTarget>,
    dst_dev_id: Option<u64>,
    mods: Mods,
) -> TransferKind {
    if mods.alt {
        return TransferKind::Copy;
    }
    if mods.cmd {
        return TransferKind::Move;
    }
    match (source_ssh, dst_ssh) {
        (None, None) => resolve_drag_transfer_kind(source_dev_id, dst_dev_id, mods),
        (Some(src_host), Some(dst_host)) if src_host == dst_host => TransferKind::Move,
        _ => TransferKind::Copy,
    }
}

impl AppState {
    /// Returns `true` when no transfer, modal banner, popover, or inline editor blocks starting a drag.
    #[must_use]
    pub fn can_start_file_drag(&self) -> bool {
        self.active_op.is_none()
            && !self.has_modal_banner()
            && self.rename.is_none()
            && self.new_folder.is_none()
            && self.new_file.is_none()
            && self.path_jump.is_none()
            && self.bookmarks_popover.is_none()
            && self.terminal_picker.is_none()
            && self.editor_picker.is_none()
            && self.connect_server.is_none()
    }

    /// Builds an in-app [`FileDragPayload`] for row `index` in `side` following macOS Finder rules
    /// for local, remote SSH, and read-only virtual `.zip` (Copy-only) panes.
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
            hovered_read_only_zip: None,
        });
        self.pane_mut(side).bump_revision();
    }

    /// Returns `true` if `target` can accept `payload` without self/descendant/same-dir violations.
    #[must_use]
    pub fn accepts_file_drop_target(&self, payload: &FileDragPayload, target: &DropTarget) -> bool {
        if self.active_op.is_some() || self.has_modal_banner() {
            return false;
        }
        let target_side = target.side();
        if self.preview_for(target_side).is_some() {
            return false;
        }
        let pane = self.pane(target_side);
        if pane.load_state != PaneLoadState::Ready || pane.is_zip() {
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

    /// Returns `true` when `side` is a ready read-only virtual `.zip` pane (without Quick Look
    /// shadowing it) receiving a cross-pane drag, so the pane can surface live hover and drop
    /// refusal notices in the status bar without ever accepting or mutating the archive.
    #[must_use]
    pub fn is_read_only_zip_drop_target(&self, payload: &FileDragPayload, side: PaneSide) -> bool {
        if self.active_op.is_some() || self.has_modal_banner() {
            return false;
        }
        if self.preview_for(side).is_some() || payload.source_side == side {
            return false;
        }
        let pane = self.pane(side);
        pane.load_state == PaneLoadState::Ready && pane.is_zip()
    }

    /// Updates hovered drop target state and bumps virtual row revisions only on target changes.
    pub fn update_drag_hover(
        &mut self,
        target: DropTarget,
        dst_dir: Location,
        dst_dev_id: Option<u64>,
        phase: PayloadHoverPhase,
        tx: &mut Tx,
    ) {
        self.active_mods = tx.mods();
        if self.pane(target.side()).is_zip() || dst_dir.is_zip() {
            let side = target.side();
            match phase {
                PayloadHoverPhase::Leave => {
                    if let Some(drag) = self.active_drag.as_mut()
                        && drag.hovered_read_only_zip == Some(side)
                    {
                        drag.hovered_read_only_zip = None;
                    }
                }
                PayloadHoverPhase::Enter | PayloadHoverPhase::Over => {
                    let prev_side = self.active_drag.as_mut().and_then(|drag| {
                        drag.hovered_read_only_zip = Some(side);
                        drag.hovered_target.take().map(|h| h.target.side())
                    });
                    if let Some(prev) = prev_side {
                        self.pane_mut(prev).bump_revision();
                    }
                }
            }
            return;
        }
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
                    drag.hovered_read_only_zip = None;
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
            if drag.payload.is_remote() || drag.payload.is_zip() {
                return None;
            }
            for entry in &drag.payload.items {
                let local = entry.path.as_local_path()?;
                item = item.file(local.to_path_buf());
                count += 1;
            }
        } else if let Some(payload) = self.build_row_drag_payload(side, index) {
            if payload.is_remote() || payload.is_zip() {
                return None;
            }
            for entry in payload.items {
                let local = entry.path.as_local_path()?;
                item = item.file(local.to_path_buf());
                count += 1;
            }
        }
        if count == 0 {
            return None;
        }
        Some(item.allow_move().allow(DragOperation::Link))
    }

    /// Clears active in-app drag dimming and hover highlights cleanly on drop, Escape, or cancel,
    /// or promotes source dimming into `external_drag_out` on window-exit handoff (local only).
    pub fn end_file_drag(&mut self, outcome: PayloadDragOutcome) {
        let Some(drag) = self.active_drag.take() else {
            return;
        };
        let source_side = drag.payload.source_side;
        if outcome == PayloadDragOutcome::HandedOff
            && !drag.payload.is_remote()
            && !drag.payload.is_zip()
        {
            let item_names = drag.payload.items.into_iter().map(|i| i.name).collect();
            let local_paths: HashSet<PathBuf> = drag
                .source_paths
                .into_iter()
                .filter_map(|loc| loc.as_local_path().map(Path::to_path_buf))
                .collect();
            self.external_drag_out = Some(ExternalDragOutState {
                source_side,
                source_paths: local_paths,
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
    /// already populated and preserved without resetting. Remote panes never hand off to external
    /// OS drag-out.
    pub fn begin_external_drag_out(&mut self, side: PaneSide, index: usize, _tx: &mut Tx) {
        if self.external_drag_out.is_some() {
            return;
        }
        let Some(payload) = self.build_row_drag_payload(side, index) else {
            return;
        };
        if payload.is_remote() || payload.is_zip() {
            return;
        }
        let source_paths: HashSet<PathBuf> = payload
            .items
            .iter()
            .filter_map(|i| i.path.as_local_path().map(Path::to_path_buf))
            .collect();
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
                    preview.source_path.as_local_path().is_some_and(|src| {
                        source_paths
                            .iter()
                            .any(|moved| path_is_same_or_descendant(src, moved))
                    })
                }) {
                    self.close_preview(tx);
                }
                let removed_locs: Vec<crate::location::Location> = source_paths
                    .into_iter()
                    .map(crate::location::Location::Local)
                    .collect();
                self.refresh_panes_after_batch_removal(&removed_locs, tx);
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
        if drag.payload.is_zip() {
            return Some(TransferKind::Copy);
        }
        let dst_dev_id = drag.hovered_target.as_ref().and_then(|h| h.dst_dev_id);
        let dst_ssh = drag
            .hovered_target
            .as_ref()
            .and_then(|h| h.dst_dir.ssh_target());
        let src_ssh = drag.payload.source_ssh_target();
        if drag.hovered_target.is_none() {
            return Some(resolve_drag_transfer_kind(
                drag.payload.source_dev_id,
                None,
                self.active_mods,
            ));
        }
        Some(resolve_location_drag_transfer_kind(
            src_ssh,
            drag.payload.source_dev_id,
            dst_ssh,
            dst_dev_id,
            self.active_mods,
        ))
    }

    /// Returns `true` if `location` in `side` is currently dimmed as part of an active in-app drag
    /// or handed-off native macOS drag-out session.
    #[must_use]
    pub fn is_location_dragged(&self, side: PaneSide, location: &Location) -> bool {
        let in_app = self.active_drag.as_ref().is_some_and(|drag| {
            drag.payload.source_side == side && drag.source_paths.contains(location)
        });
        let external_out = location.as_local_path().is_some_and(|path| {
            self.external_drag_out
                .as_ref()
                .is_some_and(|drag| drag.source_side == side && drag.source_paths.contains(path))
        });
        in_app || external_out
    }

    /// Returns `true` if local `path` in `side` is currently dimmed as part of an active drag.
    #[cfg(test)]
    #[must_use]
    pub fn is_path_dragged(&self, side: PaneSide, path: &Path) -> bool {
        self.is_location_dragged(side, &Location::Local(path.to_path_buf()))
    }

    /// Handles an accepted in-app file drop across local or remote locations, resolving Finder
    /// Move/Copy semantics and enqueuing the transfer onto the off-thread queue.
    pub fn handle_file_drop(
        &mut self,
        payload: &FileDragPayload,
        target: &DropTarget,
        dst_dir: &Location,
        dst_dev_id: Option<u64>,
        tx: &mut Tx,
    ) {
        let mods = tx.mods();
        self.active_mods = mods;
        if dst_dir.is_zip() || self.pane(target.side()).is_zip() {
            self.end_file_drag(PayloadDragOutcome::Cancelled);
            self.status_notice =
                Some("Cannot copy into ZIP archive — ZIP archives are read-only".to_owned());
            tx.instant();
            return;
        }
        if !self.accepts_file_drop_target(payload, target) {
            self.end_file_drag(PayloadDragOutcome::Cancelled);
            return;
        }
        let kind = if payload.is_zip() {
            TransferKind::Copy
        } else {
            resolve_location_drag_transfer_kind(
                payload.source_ssh_target(),
                payload.source_dev_id,
                dst_dir.ssh_target(),
                dst_dev_id,
                mods,
            )
        };
        let sources: Vec<Location> = payload.items.iter().map(|i| i.path.clone()).collect();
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
        if pane.load_state != PaneLoadState::Ready || pane.is_zip() {
            return false;
        }
        let dst_dir = match target {
            DropTarget::Pane(_) => &pane.cwd,
            DropTarget::DirectoryRow { path, .. } | DropTarget::ParentRow { path, .. } => path,
        };
        is_valid_external_drop_location(paths, dst_dir, TransferKind::Copy)
    }

    /// Evaluates native [`DropFeedback`] (`Move`, `Copy`, or refused `None`) for an external
    /// macOS file drag hovering `target` without performing UI-thread disk or network I/O.
    #[must_use]
    pub fn evaluate_external_drop_feedback(
        &self,
        target: &DropTarget,
        dst_dir: &Location,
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
        let effective_dst_dev_id = if dst_dir.is_remote() {
            None
        } else {
            dst_dev_id
        };
        let Some(kind) = resolve_external_drag_transfer_kind(
            source_dev_id,
            effective_dst_dev_id,
            info.mods(),
            info.allowed(),
            ephemeral,
        ) else {
            return DropFeedback::none();
        };
        if !is_valid_external_drop_location(paths, dst_dir, kind) {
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
                        && !is_valid_external_drop_location(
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
        dst_dir: Location,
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
        let effective_dst_dev_id = if dst_dir.is_remote() {
            None
        } else {
            dst_dev_id
        };
        let resolved_opt = resolve_external_drag_transfer_kind(
            drag.source_dev_id,
            effective_dst_dev_id,
            drag.mods,
            drag.allowed,
            drag.source_ephemeral,
        );
        let valid_kind = resolved_opt.filter(|&kind| {
            drag.source_paths.is_empty()
                || is_valid_external_drop_location(&drag.source_paths, &dst_dir, kind)
        });
        if let Some(kind) = resolved_opt {
            drag.resolved_kind = kind;
        }
        let next_hover = valid_kind.map(|_| HoveredDropTarget {
            target,
            dst_dir,
            dst_dev_id: effective_dst_dev_id,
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
        dst_dir: impl Into<Location>,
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
        self.sync_external_drop_target(target, dst_dir.into(), dst_dev_id, tx);
    }

    /// Refreshes external drag state as the pointer moves or modifier keys (`⌥` / `⌘`) toggle
    /// over `target`, keeping target highlight and status bar feedback synchronized live.
    pub fn update_external_drop_move(
        &mut self,
        target: DropTarget,
        dst_dir: impl Into<Location>,
        dst_dev_id: Option<u64>,
        tx: &mut Tx,
    ) {
        self.sync_external_drop_target(target, dst_dir.into(), dst_dev_id, tx);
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

    /// Handles an accepted external macOS file drop onto a local or remote SSH target:
    /// resolves Finder Move/Copy semantics (honoring `tx.drop_operation()` for WYSIWYG
    /// consistency while enforcing ephemeral Copy-only safety and treating remote targets as
    /// cross-volume), activates the destination pane, and enqueues the off-thread transfer.
    pub fn handle_external_file_drop(
        &mut self,
        paths: &[PathBuf],
        target: &DropTarget,
        dst_dir: &Location,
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
        let effective_dst_dev_id = if dst_dir.is_remote() {
            None
        } else {
            dst_dev_id
        };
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
            effective_dst_dev_id,
            mods,
            allowed,
            tx.drop_operation(),
        ) else {
            return false;
        };
        if !is_valid_external_drop_location(paths, dst_dir, kind) {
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
        sources: Vec<Location>,
        dst_dir: &Location,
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
                    dst_dir: dst_dir.clone(),
                },
            })
            .collect();
        self.start_transfer_queue(queue, source_pane, tx);
    }

    /// Enqueues an external OS file drop onto the off-thread transfer queue as `kind` (`Move` or
    /// `Copy`) for either a local or remote SSH destination directory, validating operation-aware
    /// destination guards first.
    pub fn enqueue_external_dropped_transfer(
        &mut self,
        sources: Vec<PathBuf>,
        dst_dir: &Location,
        kind: TransferKind,
        tx: &mut Tx,
    ) -> bool {
        if !self.ensure_not_busy() || !is_valid_external_drop_location(&sources, dst_dir, kind) {
            return false;
        }
        let loc_sources = sources.into_iter().map(Location::Local).collect();
        self.enqueue_validated_transfers(loc_sources, dst_dir, kind, None, tx);
        true
    }

    /// Shared drop-transfer entrypoint for validated in-app file drops across local or remote panes.
    pub fn enqueue_dropped_transfer(
        &mut self,
        sources: Vec<Location>,
        dst_dir: &Location,
        kind: TransferKind,
        source_pane: Option<PaneSide>,
        tx: &mut Tx,
    ) -> bool {
        if !self.ensure_not_busy() || !is_valid_drop_location_destination(&sources, dst_dir) {
            return false;
        }
        self.enqueue_validated_transfers(sources, dst_dir, kind, source_pane, tx);
        true
    }
}
