//! Dark dual-pane workspace UI aligned with `design/mock.jpg`.

mod overlays;
mod pane;
mod preview;

#[cfg(test)]
mod tests;

use rune::{Color, Cx, El, col, el, row, text};

use crate::app::{ActiveDirSizeJob, ActiveOp, AppState, LiveOpProgress};
use crate::fs::{self, EntryKind};
use crate::ops::TransferKind;
use crate::pane::{PaneLoadState, PaneSide};
use crate::theme::{self, Palette};

use overlays::{
    bookmarks_backdrop, bookmarks_popover_card, conflict_banner, connect_server_backdrop,
    connect_server_popover_card, editor_picker_backdrop, editor_picker_card, remote_delete_banner,
    terminal_picker_backdrop, terminal_picker_card,
};
use pane::{pane_body, pane_header};
use preview::preview_pane_shell;

/// Bottom status bar shortcut hint text in normal browsing mode on local panes.
pub const STATUS_SHORTCUT_HINTS: &str = "[Tab] Switch Pane  [Space] Quick Look  [F2] Rename  [F4] Edit  [F5] Copy  [F6] Move  [F7] New Folder  [F8 / ⌘⌫] Trash";

/// Bottom status bar shortcut hint text in normal browsing mode on remote SSH panes.
pub const REMOTE_STATUS_SHORTCUT_HINTS: &str = "[Tab] Switch Pane  [Space] Quick Look  [F2] Rename  [F5] Copy  [F6] Move  [F7] New Folder  [F8 / ⌘⌫] Delete";

/// Bottom status bar shortcut hint text in normal browsing mode inside a read-only virtual `.zip` pane.
pub const ZIP_STATUS_SHORTCUT_HINTS: &str =
    "Read-only ZIP  [Tab] Switch Pane  [Space] Quick Look  [F5] Copy  [Backspace] Exit / Up";

/// Bottom status bar shortcut hint text while inline direct path editing is active.
pub const PATH_JUMP_STATUS_HINTS: &str = "[Return] Go   [Esc] Cancel";

/// Bottom status bar shortcut hint text while an in-app file drag is active.
pub const DRAG_STATUS_HINTS: &str = "[⌥] Copy   [⌘] Move   [Esc] Cancel";

/// Bottom status bar shortcut hint text while an external macOS file drag hovers over zeropane.
pub const EXTERNAL_DROP_STATUS_HINTS: &str = "[Esc] Cancel";

/// Compact status-bar progress track width in logical pixels.
const OP_PROGRESS_TRACK_WIDTH: f32 = 110.0;

/// Compact status-bar progress track height in logical pixels.
const OP_PROGRESS_TRACK_HEIGHT: f32 = 6.0;

/// Static indicator width in logical pixels when total transfer bytes are indeterminate.
const OP_PROGRESS_INDETERMINATE_WIDTH: f32 = 36.0;

/// Root view for the zeropane window.
#[must_use]
pub fn view(state: &AppState, cx: &mut Cx<AppState>) -> El {
    let p = theme::dark_palette();
    let scale = cx.env().scale;
    let hair = if scale.is_finite() && scale > 0.0 {
        (1.0 / scale).max(0.5)
    } else {
        1.0
    };
    let insets = cx.chrome_insets();

    let mut root = col()
        .key("zeropane-window")
        .role("window")
        .w_full()
        .h_full()
        .fill(p.pane_bg)
        .child(titlebar(p, state, insets, hair))
        .child(dual_panes(p, state, hair));

    if let Some(delete_prompt) = &state.pending_remote_delete {
        root = root.child(remote_delete_banner(p, delete_prompt, hair));
    } else if let Some(conflict) = &state.pending_conflict {
        root = root.child(conflict_banner(p, state, conflict, hair));
    }

    root = root.child(status_bar(p, state, hair));

    if let Some(popover) = &state.bookmarks_popover {
        root = root
            .child(bookmarks_backdrop())
            .child(bookmarks_popover_card(p, state, popover, hair));
    }

    if let Some(popover) = &state.connect_server {
        root = root
            .child(connect_server_backdrop())
            .child(connect_server_popover_card(p, state, popover, hair));
    }

    if let Some(picker) = &state.terminal_picker {
        root = root
            .child(terminal_picker_backdrop())
            .child(terminal_picker_card(p, state, picker, hair));
    }

    if let Some(picker) = &state.editor_picker {
        root = root
            .child(editor_picker_backdrop())
            .child(editor_picker_card(p, state, picker, hair));
    }

    root
}

fn titlebar(p: &'static Palette, state: &AppState, insets: rune::ChromeInsets, hair: f32) -> El {
    let leading = if insets.leading > 0.0 {
        insets.leading + 16.0
    } else {
        14.0
    };
    let trailing = insets.trailing.max(14.0);

    let mut controls = row().key("titlebar-trailing").center_y().gap(8.0);
    if !state.show_hidden {
        controls = controls.child(
            el().key("hidden-files-indicator")
                .role("button")
                .label("Hidden files off — click or press Shift+Command+Period to show")
                .focusable(true)
                .h(22.0)
                .px(8.0)
                .center()
                .radius(5.0)
                .fill(p.row_selected_inactive)
                .hover(p.row_hover)
                .press(p.row_press)
                .border_sides([hair, hair, hair, hair], p.border)
                .on_press(|s: &mut AppState, tx: &mut rune::Tx| {
                    s.toggle_show_hidden(tx);
                })
                .child(
                    text("Hidden Off")
                        .key("hidden-files-indicator-text")
                        .font(theme::FONT_META)
                        .color(p.text_secondary)
                        .a11y_hidden(),
                ),
        );
    }

    let ssh_open = state.connect_server.is_some();
    let ssh_active = state.has_active_ssh_session();
    let ssh_border = if ssh_open {
        p.active_accent
    } else if ssh_active {
        p.active_accent.alpha(0.55)
    } else {
        p.border
    };
    let ssh_fill = if ssh_open {
        p.preview_badge_hover
    } else {
        p.row_selected_inactive
    };
    let mut ssh_btn = row()
        .key("ssh-trigger")
        .role("button")
        .label("Connect to Server (Command+K)")
        .focusable(true)
        .h(22.0)
        .px(8.0)
        .gap(5.0)
        .center_y()
        .radius(5.0)
        .fill(ssh_fill)
        .hover(p.row_hover)
        .press(p.row_press)
        .border_sides([hair, hair, hair, hair], ssh_border)
        .on_press(|s: &mut AppState, tx: &mut rune::Tx| {
            let _ = s.toggle_connect_server_popover(tx);
        });
    if ssh_active {
        ssh_btn = ssh_btn.child(
            el().key("ssh-active-dot")
                .size(6.0, 6.0)
                .radius(3.0)
                .fill(p.active_accent)
                .a11y_hidden(),
        );
    }
    ssh_btn = ssh_btn.child(
        text("SSH")
            .key("ssh-trigger-text")
            .font(theme::FONT_META)
            .color(if ssh_open || ssh_active {
                p.text_primary
            } else {
                p.text_secondary
            })
            .a11y_hidden(),
    );
    controls = controls.child(ssh_btn);

    let popover_open = state.bookmarks_popover.is_some();
    let active_bookmarked = state.is_active_dir_bookmarked();
    let trigger_border = if popover_open {
        p.active_accent
    } else {
        p.border
    };
    let trigger_fill = if popover_open {
        p.preview_badge_hover
    } else {
        p.row_selected_inactive
    };
    let icon_color = if active_bookmarked || popover_open {
        p.active_accent
    } else {
        p.text_secondary
    };
    controls = controls.child(
        row()
            .key("bookmarks-trigger")
            .role("button")
            .label("Bookmarks (Command+B)")
            .focusable(true)
            .h(22.0)
            .px(8.0)
            .gap(5.0)
            .center_y()
            .radius(5.0)
            .fill(trigger_fill)
            .hover(p.row_hover)
            .press(p.row_press)
            .border_sides([hair, hair, hair, hair], trigger_border)
            .on_press(|s: &mut AppState, tx: &mut rune::Tx| {
                let _ = s.toggle_bookmarks_popover(tx);
            })
            .child(theme::bookmark_icon(icon_color, active_bookmarked))
            .child(
                text("Bookmarks")
                    .key("bookmarks-trigger-text")
                    .font(theme::FONT_META)
                    .color(if popover_open {
                        p.text_primary
                    } else {
                        p.text_secondary
                    })
                    .a11y_hidden(),
            ),
    );

    row()
        .key("titlebar")
        .w_full()
        .h(theme::TITLEBAR_HEIGHT)
        .pl(leading)
        .pr(trailing)
        .gap(10.0)
        .center_y()
        .fill(p.titlebar_bg)
        .border_sides([0.0, 0.0, hair, 0.0], p.border)
        .child(
            row()
                .key("titlebar-drag")
                .grow(1.0)
                .min_w(0.0)
                .h_full()
                .center_y()
                .window_drag()
                .child(
                    text("zeropane")
                        .key("window-title")
                        .font(theme::FONT_TITLE)
                        .color(p.text_primary)
                        .truncate(),
                ),
        )
        .child(controls)
}

pub(super) fn entry_icon(p: &'static Palette, kind: EntryKind, on_accent: bool) -> El {
    match kind {
        EntryKind::Parent | EntryKind::Directory => theme::folder_icon(if on_accent {
            p.text_on_accent
        } else {
            p.icon_folder
        }),
        EntryKind::AppBundle => theme::app_icon(if on_accent {
            p.text_on_accent
        } else {
            p.icon_app
        }),
        EntryKind::File => theme::file_icon(if on_accent {
            p.text_on_accent
        } else {
            p.icon_file
        }),
    }
}

pub(super) fn toggle_pill_button(
    p: &'static Palette,
    key: &'static str,
    caption: &'static str,
    label: &'static str,
    active: bool,
    hair: f32,
    on_press: fn(&mut AppState, &mut rune::Tx),
) -> El {
    let border = if active { p.active_accent } else { p.border };
    let fill = if active {
        p.preview_badge_hover
    } else {
        p.preview_badge_bg
    };
    let text_color = if active {
        p.text_primary
    } else {
        p.text_secondary
    };
    el().key(key)
        .role("button")
        .label(label)
        .checked(active)
        .focusable(true)
        .h(26.0)
        .px(10.0)
        .center()
        .radius(5.0)
        .fill(fill)
        .hover(p.preview_badge_hover)
        .press(p.preview_badge_press)
        .border_sides([hair, hair, hair, hair], border)
        .on_press(on_press)
        .child(
            text(caption)
                .font(theme::FONT_META)
                .color(text_color)
                .a11y_hidden(),
        )
}

#[expect(
    clippy::too_many_arguments,
    reason = "private widget builder taking explicit palette/key/a11y/action fields"
)]
pub(super) fn badge_action_button(
    p: &'static Palette,
    key: &'static str,
    caption: &'static str,
    label: &'static str,
    enabled: bool,
    text_color: Color,
    hair: f32,
    on_press: fn(&mut AppState, &mut rune::Tx),
) -> El {
    let mut btn = el()
        .key(key)
        .role("button")
        .label(label)
        .focusable(enabled)
        .h(26.0)
        .px(10.0)
        .center()
        .radius(5.0)
        .fill(p.preview_badge_bg)
        .border_sides([hair, hair, hair, hair], p.border)
        .child(
            text(caption)
                .font(theme::FONT_META)
                .color(if enabled { text_color } else { p.text_muted })
                .a11y_hidden(),
        );
    if enabled {
        btn = btn
            .hover(p.preview_badge_hover)
            .press(p.preview_badge_press)
            .on_press(on_press);
    }
    btn
}

fn dual_panes(p: &'static Palette, state: &AppState, hair: f32) -> El {
    row()
        .key("dual-panes")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .child(pane_shell(p, state, PaneSide::Left, hair))
        .child(
            el().key("pane-divider")
                .w(hair.max(1.0))
                .h_full()
                .fill(p.border)
                .a11y_hidden(),
        )
        .child(pane_shell(p, state, PaneSide::Right, hair))
}

fn pane_shell(p: &'static Palette, state: &AppState, side: PaneSide, hair: f32) -> El {
    if let Some(preview) = state.preview_for(side) {
        return preview_pane_shell(p, state, preview, side, hair);
    }

    let is_active = state.active == side;

    col()
        .key(side.key_prefix())
        .role("region")
        .label(match side {
            PaneSide::Left => "Left file pane",
            PaneSide::Right => "Right file pane",
        })
        .grow(1.0)
        .min_w(0.0)
        .min_h(0.0)
        .h_full()
        .fill(p.pane_bg)
        .on_press(move |s: &mut AppState, tx: &mut rune::Tx| {
            s.click_pane_background(side, tx);
        })
        .child(pane_header(p, state, side, hair))
        .child(pane_body(p, state, side, is_active, hair))
}

fn status_shortcut_hints(state: &AppState) -> &'static str {
    if let Some(drag) = &state.active_drag {
        if drag.payload.is_zip() || drag.hovered_read_only_zip.is_some() {
            EXTERNAL_DROP_STATUS_HINTS
        } else {
            DRAG_STATUS_HINTS
        }
    } else if let Some(ext) = &state.external_drop {
        if ext.source_ephemeral {
            EXTERNAL_DROP_STATUS_HINTS
        } else {
            DRAG_STATUS_HINTS
        }
    } else if state.path_jump.is_some() {
        PATH_JUMP_STATUS_HINTS
    } else if state.active_pane().is_zip() {
        ZIP_STATUS_SHORTCUT_HINTS
    } else if state.active_pane().is_remote() {
        REMOTE_STATUS_SHORTCUT_HINTS
    } else {
        STATUS_SHORTCUT_HINTS
    }
}

fn status_bar(p: &'static Palette, state: &AppState, hair: f32) -> El {
    let summary = format_status_summary(state);
    let has_error = state.rename.as_ref().is_some_and(|r| r.error.is_some())
        || state.path_jump.as_ref().is_some_and(|j| j.error.is_some())
        || state
            .active_drag
            .as_ref()
            .is_some_and(|d| d.hovered_read_only_zip.is_some());
    let summary_color = if has_error {
        p.error_text
    } else {
        p.text_secondary
    };

    let trailing = if let Some(op) = state
        .active_op
        .as_ref()
        .filter(|op| op.shows_progress_bar())
        && let Some(live) = op.live_progress.as_ref()
    {
        op_progress_controls(p, op, live, hair)
    } else if state
        .active_pane_size_job()
        .is_some_and(ActiveDirSizeJob::shows_progress)
    {
        dir_size_cancel_control(p, hair)
    } else {
        text(status_shortcut_hints(state))
            .key("status-shortcuts")
            .font(theme::FONT_META)
            .color(p.text_muted)
    };

    row()
        .key("status-bar")
        .w_full()
        .h(theme::STATUSBAR_HEIGHT)
        .px(14.0)
        .center_y()
        .justify_between()
        .gap(12.0)
        .fill(p.statusbar_bg)
        .border_sides([hair, 0.0, 0.0, 0.0], p.border)
        .child(
            text(summary)
                .key("status-summary")
                .role("status")
                .grow(1.0)
                .min_w(0.0)
                .font(theme::FONT_META)
                .color(summary_color)
                .truncate(),
        )
        .child(trailing)
}

fn op_progress_controls(
    p: &'static Palette,
    op: &ActiveOp,
    live: &LiveOpProgress,
    hair: f32,
) -> El {
    let track = if let Some(frac) = live.fraction() {
        let fill_w =
            (OP_PROGRESS_TRACK_WIDTH * frac.clamp(0.0, 1.0)).clamp(0.0, OP_PROGRESS_TRACK_WIDTH);
        row()
            .key("op-progress-track")
            .w(OP_PROGRESS_TRACK_WIDTH)
            .h(OP_PROGRESS_TRACK_HEIGHT)
            .radius(3.0)
            .fill(p.border_subtle)
            .clip_x()
            .child(
                el().key("op-progress-fill")
                    .w(fill_w)
                    .h_full()
                    .radius(3.0)
                    .fill(p.active_accent)
                    .a11y_hidden(),
            )
    } else {
        row()
            .key("op-progress-track")
            .w(OP_PROGRESS_TRACK_WIDTH)
            .h(OP_PROGRESS_TRACK_HEIGHT)
            .radius(3.0)
            .fill(p.border_subtle)
            .center()
            .clip_x()
            .child(
                el().key("op-progress-fill")
                    .w(OP_PROGRESS_INDETERMINATE_WIDTH)
                    .h_full()
                    .radius(3.0)
                    .fill(p.active_accent)
                    .a11y_hidden(),
            )
    };

    let enabled = !op.cancelling;
    let mut cancel_btn = el()
        .key("op-cancel-btn")
        .role("button")
        .label("Cancel operation (Escape)")
        .focusable(enabled)
        .h(20.0)
        .px(8.0)
        .center()
        .radius(4.0)
        .fill(p.preview_badge_bg)
        .border_sides([hair, hair, hair, hair], p.border)
        .child(
            text("Cancel (Esc)")
                .key("op-cancel-btn-text")
                .font(theme::FONT_META)
                .color(if enabled {
                    p.text_primary
                } else {
                    p.text_muted
                })
                .a11y_hidden(),
        );
    if enabled {
        cancel_btn = cancel_btn
            .hover(p.preview_badge_hover)
            .press(p.preview_badge_press)
            .on_press(|s: &mut AppState, _tx: &mut rune::Tx| {
                let _ = s.cancel_active_op();
            });
    }

    row()
        .key("op-progress-controls")
        .center_y()
        .gap(8.0)
        .child(track)
        .child(cancel_btn)
}

fn dir_size_cancel_control(p: &'static Palette, hair: f32) -> El {
    el().key("dir-size-cancel-btn")
        .role("button")
        .label("Cancel directory size calculation (Escape)")
        .focusable(true)
        .h(20.0)
        .px(8.0)
        .center()
        .radius(4.0)
        .fill(p.preview_badge_bg)
        .hover(p.preview_badge_hover)
        .press(p.preview_badge_press)
        .border_sides([hair, hair, hair, hair], p.border)
        .on_press(|s: &mut AppState, tx: &mut rune::Tx| {
            if s.cancel_pane_size_job(s.active) {
                tx.instant();
            }
        })
        .child(
            text("Cancel (Esc)")
                .key("dir-size-cancel-btn-text")
                .font(theme::FONT_META)
                .color(p.text_primary)
                .a11y_hidden(),
        )
}

fn format_status_summary(state: &AppState) -> String {
    if let Some(drag) = &state.active_drag {
        if drag.hovered_read_only_zip.is_some() {
            return "Cannot copy into ZIP archive — ZIP archives are read-only".to_owned();
        }
        let item_desc = if let [first] = drag.payload.items.as_slice() {
            format!("\"{}\"", first.name)
        } else {
            format!("{} items", drag.payload.items.len())
        };
        if let Some(hovered) = &drag.hovered_target {
            let action = match state
                .resolved_active_drag_kind()
                .unwrap_or(TransferKind::Move)
            {
                TransferKind::Copy => "Copy",
                TransferKind::Move => "Move",
            };
            let dst_display = hovered.dst_dir.header_path_label(state.home_dir.as_deref());
            return format!("{action} {item_desc} → {dst_display}");
        }
        return format!("Dragging {item_desc}…");
    }
    if let Some(ext) = &state.external_drop {
        let item_desc = if ext.item_count == 1 {
            "1 item".to_owned()
        } else {
            format!("{} items", ext.item_count)
        };
        if let Some(hovered) = &ext.hovered_target {
            let action = match ext.resolved_kind {
                TransferKind::Copy => "Copy",
                TransferKind::Move => "Move",
            };
            let dst_display = hovered.dst_dir.header_path_label(state.home_dir.as_deref());
            return format!("{action} {item_desc} → {dst_display}");
        }
        let verb = match ext.resolved_kind {
            TransferKind::Copy => "copy",
            TransferKind::Move => "move",
        };
        return format!("Drop to {verb} {item_desc}…");
    }
    if let Some(error) = state.path_jump.as_ref().and_then(|j| j.error.as_deref()) {
        return error.to_owned();
    }
    if let Some(op) = &state.active_op {
        if op.cancelling {
            return "Cancelling…".to_owned();
        }
        if op.shows_progress_bar()
            && let Some(live) = &op.live_progress
        {
            return live.format_summary();
        }
    }
    if let Some(job) = state
        .active_pane_size_job()
        .filter(|job| job.shows_progress())
    {
        return job.format_summary();
    }
    if let Some(notice) = &state.status_notice {
        return notice.clone();
    }
    let pane = state.active_pane();
    match &pane.load_state {
        PaneLoadState::Loading => "Loading…".to_owned(),
        PaneLoadState::Error(_) => "Error reading directory".to_owned(),
        PaneLoadState::Ready => {
            let count = pane.item_count();
            let noun = if count == 1 { "item" } else { "items" };
            let base = if let Some(total) = pane.dir_total_size {
                let total_label = fs::format_calculated_size(total.bytes, total.is_partial());
                format!("{count} {noun} (Total: {total_label})")
            } else {
                format!("{count} {noun}")
            };
            let sel = pane.selected_summary();
            if sel.count >= 2 {
                if sel.known_count > 0 {
                    let size_label = fs::format_calculated_size(sel.known_bytes, sel.any_partial);
                    format!("{base} • {} selected ({size_label})", sel.count)
                } else {
                    format!("{base} • {} selected", sel.count)
                }
            } else {
                match pane.selected_entry() {
                    Some(entry) if entry.size_bytes.is_some() => {
                        format!("{base} • 1 selected ({})", entry.size_label)
                    }
                    Some(entry) if entry.kind != EntryKind::Parent => {
                        format!("{base} • 1 selected ({})", entry.name)
                    }
                    _ => base,
                }
            }
        }
    }
}

/// Tiny stack-allocated UTF-8 buffer for zero-allocation virtual row keys (`<= 32` bytes).
pub(super) struct StackKey {
    buf: [u8; 32],
    len: usize,
}

impl StackKey {
    const fn new() -> Self {
        Self {
            buf: [0; 32],
            len: 0,
        }
    }

    fn as_str(&self) -> &str {
        std::str::from_utf8(&self.buf[..self.len]).unwrap_or("")
    }
}

impl std::fmt::Write for StackKey {
    fn write_str(&mut self, s: &str) -> std::fmt::Result {
        let avail = self.buf.len().saturating_sub(self.len);
        let bytes = s.as_bytes();
        if bytes.len() <= avail {
            self.buf[self.len..self.len + bytes.len()].copy_from_slice(bytes);
            self.len += bytes.len();
            Ok(())
        } else {
            let cut = s.floor_char_boundary(avail);
            self.buf[self.len..self.len + cut].copy_from_slice(&bytes[..cut]);
            self.len += cut;
            Err(std::fmt::Error)
        }
    }
}
