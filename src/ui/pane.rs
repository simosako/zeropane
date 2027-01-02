//! Directory pane chrome, headers, inline editors, virtualized entry rows, and drag/drop row wiring.

use std::borrow::Cow;
use std::fmt::Write as _;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Instant;

use rune::{
    DragOutcome, DragPayload, DropFeedback, DropInfo, El, GrowthSpec, Key, Mods,
    PayloadDragOutcome, PayloadHover, PointerPress, ScrollPos, ScrollSpec, col, el, row, text,
    text_input,
};

use crate::app::{
    AppState, DropTarget, FileDragPayload, NEW_FILE_INPUT_KEY, NEW_FOLDER_INPUT_KEY, NewFileMeta,
    NewFolderMeta, PATH_JUMP_INPUT_KEY, PathJumpMeta, RENAME_INPUT_KEY, RenameMeta,
};
use crate::fs::{DirEntry, EntryKind, SortColumn, SortSpec};
use crate::pane::{PaneLoadState, PaneSide, ROW_HEIGHT};
use crate::theme::{self, Palette};

use super::overlays::drag_preview_pill;
use super::{StackKey, entry_icon};

fn pane_path_jump(p: &'static Palette, state: &AppState, jump: &PathJumpMeta) -> El {
    let border_color = if jump.error.is_some() {
        p.error_border
    } else {
        p.active_accent
    };

    row()
        .key("path-jump-bar")
        .grow(1.0)
        .min_w(0.0)
        .h(26.0)
        .px(6.0)
        .gap(8.0)
        .center_y()
        .radius(5.0)
        .fill(p.pane_bg)
        .border(1.0, border_color)
        .on_background_press(|_: &mut AppState, tx: &mut rune::Tx| {
            tx.focus(PATH_JUMP_INPUT_KEY, false);
        })
        .child(theme::folder_icon(p.icon_folder))
        .child(
            text_input(&state.path_jump_edit, theme::FONT_LABEL)
                .key(PATH_JUMP_INPUT_KEY)
                .label("Go to folder path")
                .single_line()
                .select_all_on_focus(true)
                .placeholder("Enter path or ssh://host/path", p.text_muted)
                .color(p.text_primary)
                .caret(p.active_accent, p.row_selected_active.alpha(0.45))
                .grow(1.0)
                .min_w(0.0)
                .on_edit(|s: &mut AppState| &mut s.path_jump_edit)
                .on_input_change(|s: &mut AppState, _| s.clear_path_jump_error())
                .on_submit(|s: &mut AppState, tx| {
                    let _ = s.submit_path_jump(tx);
                })
                .on_input_key(|s: &mut AppState, ev, tx| {
                    if ev.key == Key::Escape {
                        s.cancel_path_jump(tx);
                        true
                    } else {
                        false
                    }
                }),
        )
}

pub(super) fn pane_header(p: &'static Palette, state: &AppState, side: PaneSide, hair: f32) -> El {
    let is_active = state.active == side;
    let pane = state.pane(side);
    let can_back = pane.can_go_back();
    let can_forward = pane.can_go_forward();
    let path_label = state.display_path(side);
    let indicator_color = if is_active {
        p.active_accent
    } else {
        p.border_subtle
    };
    let folder_color = if is_active {
        p.icon_folder
    } else {
        p.icon_folder_muted
    };
    let text_color = if is_active {
        p.text_primary
    } else {
        p.text_secondary
    };
    let (key, back_key, forward_key, path_key, ssh_badge_key, zip_badge_key) = match side {
        PaneSide::Left => (
            "pane-left-header",
            "pane-left-back",
            "pane-left-forward",
            "pane-left-path",
            "pane-left-ssh-badge",
            "pane-left-zip-badge",
        ),
        PaneSide::Right => (
            "pane-right-header",
            "pane-right-back",
            "pane-right-forward",
            "pane-right-path",
            "pane-right-ssh-badge",
            "pane-right-zip-badge",
        ),
    };

    let nav_button = |btn_key: &'static str,
                      glyph: &'static str,
                      a11y_label: &'static str,
                      enabled: bool,
                      go_back_dir: bool| {
        let mut btn = el()
            .key(btn_key)
            .role("button")
            .label(a11y_label)
            .size(20.0, 20.0)
            .center()
            .radius(4.0);
        let glyph_color = if enabled {
            if is_active {
                p.text_primary
            } else {
                p.text_secondary
            }
        } else {
            p.text_muted.alpha(0.4)
        };
        if enabled {
            btn = btn
                .focusable(true)
                .hover(p.row_hover)
                .press(p.row_press)
                .on_press(move |s: &mut AppState, tx: &mut rune::Tx| {
                    if go_back_dir {
                        let _ = s.go_back(side, tx);
                    } else {
                        let _ = s.go_forward(side, tx);
                    }
                });
        }
        btn.child(
            text(glyph)
                .font(theme::FONT_LABEL)
                .color(glyph_color)
                .a11y_hidden(),
        )
    };

    let path_area = if let Some(jump) = state
        .path_jump
        .as_ref()
        .filter(|jump| jump.target_pane == side)
    {
        pane_path_jump(p, state, jump)
    } else {
        let mut path_btn = row()
            .key(path_key)
            .role("button")
            .label(format!("Edit path: {path_label}"))
            .grow(1.0)
            .min_w(0.0)
            .h(26.0)
            .px(6.0)
            .radius(5.0)
            .center_y()
            .gap(8.0)
            .hover_fill(p.row_hover)
            .on_press(move |s: &mut AppState, tx: &mut rune::Tx| {
                s.open_path_jump_for(side, tx);
            });
        if let Some(ssh_target) = pane.ssh_target() {
            let host_label = ssh_target.display_label();
            let badge_border = if is_active {
                p.active_accent.alpha(0.55)
            } else {
                p.border
            };
            path_btn = path_btn.child(
                row()
                    .key(ssh_badge_key)
                    .h(18.0)
                    .px(6.0)
                    .gap(4.0)
                    .center_y()
                    .radius(4.0)
                    .fill(p.preview_badge_bg)
                    .border_sides([hair, hair, hair, hair], badge_border)
                    .child(
                        text("SSH")
                            .font(theme::FONT_META)
                            .color(if is_active {
                                p.active_accent
                            } else {
                                p.text_muted
                            })
                            .a11y_hidden(),
                    )
                    .child(
                        text(host_label)
                            .font(theme::FONT_META)
                            .color(text_color)
                            .truncate(),
                    ),
            );
        } else if let Some(zip_path) = pane.cwd.as_zip() {
            let archive_name = zip_path.archive_name();
            let badge_border = if is_active {
                p.active_accent.alpha(0.55)
            } else {
                p.border
            };
            path_btn = path_btn.child(
                row()
                    .key(zip_badge_key)
                    .h(18.0)
                    .max_w(220.0)
                    .px(6.0)
                    .gap(4.0)
                    .center_y()
                    .radius(4.0)
                    .fill(p.preview_badge_bg)
                    .border_sides([hair, hair, hair, hair], badge_border)
                    .child(
                        text("ZIP")
                            .font(theme::FONT_META)
                            .color(if is_active {
                                p.active_accent
                            } else {
                                p.text_muted
                            })
                            .a11y_hidden(),
                    )
                    .child(
                        text(archive_name)
                            .font(theme::FONT_META)
                            .color(text_color)
                            .truncate(),
                    ),
            );
        } else {
            path_btn = path_btn.child(theme::folder_icon(folder_color));
        }
        path_btn.child(
            text(path_label)
                .key("pane-path")
                .grow(1.0)
                .min_w(0.0)
                .font(theme::FONT_LABEL)
                .color(text_color)
                .truncate(),
        )
    };

    row()
        .key(key)
        .w_full()
        .h(theme::PANE_HEADER_HEIGHT)
        .px(12.0)
        .center_y()
        .gap(8.0)
        .fill(p.pane_header_bg)
        .border_sides([0.0, 0.0, hair, 0.0], p.border_subtle)
        .on_press(move |s: &mut AppState, tx: &mut rune::Tx| {
            s.click_pane_background(side, tx);
        })
        .child(
            el().key("active-dot")
                .size(6.0, 6.0)
                .radius(3.0)
                .fill(indicator_color)
                .a11y_hidden(),
        )
        .child(
            row()
                .center_y()
                .gap(2.0)
                .child(nav_button(back_key, "‹", "Go Back", can_back, true))
                .child(nav_button(
                    forward_key,
                    "›",
                    "Go Forward",
                    can_forward,
                    false,
                )),
        )
        .child(path_area)
}

/// Renders the pane's interior directory listing, column headers, and inline filter/new-folder bars.
pub(super) fn pane_body(
    p: &'static Palette,
    state: &AppState,
    side: PaneSide,
    is_active: bool,
    hair: f32,
) -> El {
    let sort = state.pane(side).sort;
    let mut body = col()
        .key(match side {
            PaneSide::Left => "pane-left-body",
            PaneSide::Right => "pane-right-body",
        })
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .child(column_headers(p, side, sort, hair));

    if state.pane(side).shows_filter_bar() {
        body = body.child(quick_filter_bar(p, state, side, is_active, hair));
    }

    if let Some(meta) = state.new_folder.as_ref().filter(|nf| nf.side == side) {
        body = body.child(new_folder_bar(p, state, meta, hair));
    }

    if let Some(meta) = state.new_file.as_ref().filter(|nf| nf.side == side) {
        body = body.child(new_file_bar(p, state, meta, hair));
    }

    body.child(pane_content(p, state, side, is_active))
}

fn quick_filter_bar(
    p: &'static Palette,
    state: &AppState,
    side: PaneSide,
    is_active: bool,
    hair: f32,
) -> El {
    let pane = state.pane(side);
    let (bar_key, count_key, clear_key) = match side {
        PaneSide::Left => (
            "pane-left-filter-bar",
            "pane-left-filter-count",
            "pane-left-filter-clear",
        ),
        PaneSide::Right => (
            "pane-right-filter-bar",
            "pane-right-filter-count",
            "pane-right-filter-clear",
        ),
    };
    let border_color = if is_active { p.active_accent } else { p.border };
    let (count_label, count_color): (std::borrow::Cow<'static, str>, rune::Color) =
        if pane.has_active_filter() {
            let visible = pane.item_count();
            let total = pane.unfiltered_item_count(state.show_hidden);
            if visible == 0 {
                (std::borrow::Cow::Borrowed("0 matches"), p.error_text)
            } else {
                (
                    std::borrow::Cow::Owned(format!("{visible} of {total}")),
                    p.text_muted,
                )
            }
        } else {
            (
                std::borrow::Cow::Borrowed("[↑↓] Move  [↩] Open  [Esc] Close"),
                p.text_muted,
            )
        };

    let input_box = row()
        .grow(1.0)
        .min_w(0.0)
        .h(24.0)
        .px(8.0)
        .gap(8.0)
        .center_y()
        .radius(5.0)
        .fill(p.pane_bg)
        .border(1.0, border_color)
        .child(
            text("Filter")
                .font(theme::FONT_META)
                .color(p.text_muted)
                .a11y_hidden(),
        )
        .child(
            text_input(state.filter_edit(side), theme::FONT_BODY)
                .key(side.filter_input_key())
                .label("Quick filter entries")
                .single_line()
                .placeholder("Filter current folder…", p.text_muted)
                .color(p.text_primary)
                .caret(p.active_accent, p.row_selected_active.alpha(0.45))
                .grow(1.0)
                .min_w(0.0)
                .on_edit(move |s: &mut AppState| s.filter_edit_mut(side))
                .on_input_change(move |s: &mut AppState, tx| s.update_filter_query(side, tx))
                .on_submit(move |s: &mut AppState, tx| s.submit_quick_filter(side, tx))
                .on_input_key(move |s: &mut AppState, ev, tx| {
                    s.handle_filter_input_key(side, ev, tx)
                }),
        )
        .child(
            text(count_label)
                .key(count_key)
                .font(theme::FONT_META)
                .color(count_color),
        )
        .child(
            el().key(clear_key)
                .role("button")
                .label("Clear filter")
                .focusable(true)
                .size(18.0, 18.0)
                .center()
                .radius(4.0)
                .hover(p.row_hover)
                .press(p.row_press)
                .on_press(move |s: &mut AppState, tx: &mut rune::Tx| {
                    let _ = s.clear_quick_filter(side, tx);
                })
                .child(
                    text("×")
                        .font(theme::FONT_META)
                        .color(p.text_secondary)
                        .a11y_hidden(),
                ),
        );

    row()
        .key(bar_key)
        .w_full()
        .h(34.0)
        .px(12.0)
        .center_y()
        .fill(p.pane_header_bg)
        .border_sides([0.0, 0.0, hair, 0.0], p.border_subtle)
        .on_background_press(move |_: &mut AppState, tx: &mut rune::Tx| {
            tx.focus(side.filter_input_key(), false);
        })
        .child(input_box)
}

fn column_headers(p: &'static Palette, side: PaneSide, sort: SortSpec, hair: f32) -> El {
    let (columns_key, indicator_key, name_key, size_key, date_key) = match side {
        PaneSide::Left => (
            "pane-left-columns",
            "pane-left-sort-indicator",
            "pane-left-col-name",
            "pane-left-col-size",
            "pane-left-col-date",
        ),
        PaneSide::Right => (
            "pane-right-columns",
            "pane-right-sort-indicator",
            "pane-right-col-name",
            "pane-right-col-size",
            "pane-right-col-date",
        ),
    };
    let arrow = sort.direction.indicator();

    let build_col = |key: &'static str,
                     col_kind: SortColumn,
                     caption: &'static str,
                     label: &'static str,
                     width: Option<f32>|
     -> El {
        let active = sort.column == col_kind;
        let mut btn = row()
            .key(key)
            .role("button")
            .label(label)
            .h(22.0)
            .px(4.0)
            .center_y()
            .radius(4.0)
            .hover(p.row_hover)
            .press(p.row_press)
            .on_press(move |s: &mut AppState, tx: &mut rune::Tx| {
                s.toggle_sort_column(side, col_kind, tx);
            });
        btn = match width {
            Some(w) => btn.w(w).justify_end().gap(4.0),
            None => btn.grow(1.0).min_w(0.0).justify_between(),
        };
        btn = btn.child(
            text(caption)
                .font(theme::FONT_HEADER)
                .color(if active {
                    p.text_primary
                } else {
                    p.text_secondary
                })
                .a11y_hidden(),
        );
        if active {
            btn = btn.child(
                text(arrow)
                    .key(indicator_key)
                    .font(theme::FONT_META)
                    .color(p.text_muted)
                    .a11y_hidden(),
            );
        }
        btn
    };

    row()
        .key(columns_key)
        .w_full()
        .h(theme::COLUMN_HEADER_HEIGHT)
        .px(14.0)
        .center_y()
        .gap(8.0)
        .fill(p.pane_bg)
        .border_sides([0.0, 0.0, hair, 0.0], p.border_subtle)
        .child(build_col(
            name_key,
            SortColumn::Name,
            "Name",
            "Sort by Name",
            None,
        ))
        .child(build_col(
            size_key,
            SortColumn::Size,
            "Size",
            "Sort by Size",
            Some(theme::SIZE_COL_WIDTH),
        ))
        .child(build_col(
            date_key,
            SortColumn::Modified,
            "Date Modified",
            "Sort by Date Modified",
            Some(theme::DATE_COL_WIDTH),
        ))
}

struct InlineCreateBarSpec<'a> {
    bar_key: &'static str,
    box_key: &'static str,
    input_key: &'static str,
    error_key: &'static str,
    hints_key: &'static str,
    label: &'static str,
    placeholder: &'static str,
    select_all_on_focus: bool,
    icon: El,
    edit_state: &'a rune::TextEdit,
    error: Option<&'a str>,
    on_edit: fn(&mut AppState) -> &mut rune::TextEdit,
    on_clear_error: fn(&mut AppState),
    on_submit: fn(&mut AppState, &mut rune::Tx) -> bool,
    on_cancel: fn(&mut AppState, &mut rune::Tx),
}

fn inline_create_bar(p: &'static Palette, spec: InlineCreateBarSpec<'_>, hair: f32) -> El {
    let border_color = if spec.error.is_some() {
        p.error_border
    } else {
        p.active_accent
    };
    let on_clear_error = spec.on_clear_error;
    let on_submit = spec.on_submit;
    let on_cancel = spec.on_cancel;
    let input_key = spec.input_key;

    let mut input_el = text_input(spec.edit_state, theme::FONT_BODY)
        .key(spec.input_key)
        .label(spec.label)
        .single_line()
        .placeholder(spec.placeholder, p.text_muted)
        .color(p.text_primary)
        .caret(p.active_accent, p.row_selected_active.alpha(0.45))
        .grow(1.0)
        .min_w(0.0)
        .on_edit(spec.on_edit)
        .on_input_change(move |s: &mut AppState, _| on_clear_error(s))
        .on_submit(move |s: &mut AppState, tx| {
            let _ = on_submit(s, tx);
        })
        .on_input_key(move |s: &mut AppState, ev, tx| {
            if ev.key == Key::Escape {
                on_cancel(s, tx);
                true
            } else {
                false
            }
        });
    if spec.select_all_on_focus {
        input_el = input_el.select_all_on_focus(true);
    }

    let mut input_box = row()
        .key(spec.box_key)
        .grow(1.0)
        .min_w(0.0)
        .h(24.0)
        .px(8.0)
        .gap(8.0)
        .center_y()
        .radius(5.0)
        .fill(p.pane_bg)
        .border(1.0, border_color)
        .child(spec.icon)
        .child(input_el);

    if let Some(err) = spec.error {
        input_box = input_box.child(
            text(err)
                .key(spec.error_key)
                .font(theme::FONT_META)
                .color(p.error_text)
                .truncate(),
        );
    } else {
        input_box = input_box.child(
            text("[Return] Create  [Esc] Cancel")
                .key(spec.hints_key)
                .font(theme::FONT_META)
                .color(p.text_muted),
        );
    }

    row()
        .key(spec.bar_key)
        .w_full()
        .h(34.0)
        .px(12.0)
        .center_y()
        .fill(p.pane_header_bg)
        .border_sides([0.0, 0.0, hair, 0.0], p.border_subtle)
        .on_background_press(move |_: &mut AppState, tx: &mut rune::Tx| {
            tx.focus(input_key, false);
        })
        .child(input_box)
}

fn new_folder_bar(p: &'static Palette, state: &AppState, meta: &NewFolderMeta, hair: f32) -> El {
    inline_create_bar(
        p,
        InlineCreateBarSpec {
            bar_key: "new-folder-bar",
            box_key: "new-folder-box",
            input_key: NEW_FOLDER_INPUT_KEY,
            error_key: "new-folder-error",
            hints_key: "new-folder-hints",
            label: "New folder name",
            placeholder: "New folder name",
            select_all_on_focus: true,
            icon: theme::folder_icon(p.icon_folder),
            edit_state: &state.new_folder_edit,
            error: meta.error.as_deref(),
            on_edit: |s| &mut s.new_folder_edit,
            on_clear_error: AppState::clear_new_folder_error,
            on_submit: AppState::submit_new_folder,
            on_cancel: AppState::cancel_new_folder,
        },
        hair,
    )
}

fn new_file_bar(p: &'static Palette, state: &AppState, meta: &NewFileMeta, hair: f32) -> El {
    inline_create_bar(
        p,
        InlineCreateBarSpec {
            bar_key: "new-file-bar",
            box_key: "new-file-box",
            input_key: NEW_FILE_INPUT_KEY,
            error_key: "new-file-error",
            hints_key: "new-file-hints",
            label: "New file name",
            placeholder: "New file name (e.g. notes.md)",
            select_all_on_focus: false,
            icon: theme::file_icon(p.icon_file),
            edit_state: &state.new_file_edit,
            error: meta.error.as_deref(),
            on_edit: |s| &mut s.new_file_edit,
            on_clear_error: AppState::clear_new_file_error,
            on_submit: AppState::submit_new_file,
            on_cancel: AppState::cancel_new_file,
        },
        hair,
    )
}

fn pane_content(p: &'static Palette, state: &AppState, side: PaneSide, is_active: bool) -> El {
    let pane = state.pane(side);
    let content = match &pane.load_state {
        PaneLoadState::Error(message) => return error_state(p, state, side, message),
        PaneLoadState::Loading if pane.entries.is_empty() => {
            return empty_or_loading_state(
                p,
                side,
                "Loading directory…",
                match side {
                    PaneSide::Left => "pane-left-loading",
                    PaneSide::Right => "pane-right-loading",
                },
            );
        }
        PaneLoadState::Ready if pane.entries.is_empty() => {
            let empty_msg: Cow<'_, str> = if pane.has_active_filter() {
                Cow::Owned(format!("No items match \"{}\"", pane.filter_query))
            } else {
                Cow::Borrowed("Empty directory")
            };
            empty_or_loading_state(
                p,
                side,
                empty_msg.as_ref(),
                match side {
                    PaneSide::Left => "pane-left-empty",
                    PaneSide::Right => "pane-right-empty",
                },
            )
        }
        _ => virtual_entry_list(p, state, side, is_active),
    };

    if pane.load_state != PaneLoadState::Ready {
        return content;
    }

    let pane_drop_highlighted = state
        .hovered_drop_target()
        .is_some_and(|h| h.target == DropTarget::Pane(side));

    let mut drop_container = content
        .accepts_payload(move |s: &AppState, payload: &DragPayload| {
            payload.downcast_ref::<FileDragPayload>().is_some_and(|p| {
                s.accepts_file_drop_target(p, &DropTarget::Pane(side))
                    || s.is_read_only_zip_drop_target(p, side)
            })
        })
        .on_payload_hover(
            move |s: &mut AppState, hover: &PayloadHover, tx: &mut rune::Tx| {
                let dst_dir = s.pane(side).cwd.clone();
                let dst_dev_id = s.pane(side).dev_id;
                s.update_drag_hover(
                    DropTarget::Pane(side),
                    dst_dir,
                    dst_dev_id,
                    hover.phase(),
                    tx,
                );
            },
        )
        .on_payload_drop_as(
            move |s: &mut AppState, payload: &FileDragPayload, _pt, tx: &mut rune::Tx| {
                let dst_dir = s.pane(side).cwd.clone();
                let dst_dev_id = s.pane(side).dev_id;
                s.handle_file_drop(payload, &DropTarget::Pane(side), &dst_dir, dst_dev_id, tx);
            },
        )
        .accepts_drag(move |s: &AppState, paths: &[std::path::PathBuf]| {
            s.accepts_external_drop_target(paths, &DropTarget::Pane(side))
        })
        .drop_feedback(move |s: &AppState, info: &DropInfo<'_>| {
            let pane = s.pane(side);
            s.evaluate_external_drop_feedback(&DropTarget::Pane(side), &pane.cwd, pane.dev_id, info)
        })
        .on_drop_hover(move |s: &mut AppState, over: bool, tx: &mut rune::Tx| {
            let dst_dir = s.pane(side).cwd.clone();
            let dst_dev_id = s.pane(side).dev_id;
            s.update_external_drop_hover(DropTarget::Pane(side), dst_dir, dst_dev_id, over, tx);
        })
        .on_drop_move(move |s: &mut AppState, _pt, tx: &mut rune::Tx| {
            let dst_dir = s.pane(side).cwd.clone();
            let dst_dev_id = s.pane(side).dev_id;
            s.update_external_drop_move(DropTarget::Pane(side), dst_dir, dst_dev_id, tx);
        })
        .on_drop_files(
            move |s: &mut AppState, paths: &[std::path::PathBuf], tx: &mut rune::Tx| {
                let dst_dir = s.pane(side).cwd.clone();
                let dst_dev_id = s.pane(side).dev_id;
                s.handle_external_file_drop(
                    paths,
                    &DropTarget::Pane(side),
                    &dst_dir,
                    dst_dev_id,
                    tx,
                );
            },
        );

    if pane_drop_highlighted {
        drop_container = drop_container
            .fill(p.active_accent.alpha(0.06))
            .border(1.5, p.active_accent);
    }

    drop_container
}

fn virtual_entry_list(
    p: &'static Palette,
    state: &AppState,
    side: PaneSide,
    is_active: bool,
) -> El {
    let pane = state.pane(side);
    let count = pane.entries.len();
    let rename_ver = state
        .rename
        .as_ref()
        .filter(|r| r.side == side)
        .map(|r| (&r.src_path, r.error.is_some(), &state.rename_edit));
    let version = (pane.revision, is_active, pane.selected, rename_ver);
    let scroll_tracker = Arc::clone(&pane.scroll_y);

    col()
        .key(side.scroll_key())
        .role("listbox")
        .label(match side {
            PaneSide::Left => "Left directory entries",
            PaneSide::Right => "Right directory entries",
        })
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .py(4.0)
        .scroll(ScrollSpec::default())
        .on_scroll_offset(move |pos: ScrollPos| {
            scroll_tracker.store(pos.offset[1].max(0.0).to_bits(), Ordering::Relaxed);
        })
        .on_layout(move |s: &mut AppState, rect: [f32; 4]| {
            let height = (rect[3] - 8.0).max(ROW_HEIGHT);
            s.pane_mut(side).viewport_height = height;
        })
        .on_secondary_press(
            move |s: &mut AppState, press: PointerPress, tx: &mut rune::Tx| {
                s.open_pane_context_menu(side, press, tx);
            },
        )
        .child(
            col()
                .w_full()
                .growth(GrowthSpec::default())
                .virtual_rows_version(version)
                .virtual_rows_key_with(
                    count,
                    ROW_HEIGHT,
                    move |_: &AppState, index: usize, emit: &mut dyn FnMut(&str)| {
                        let mut buf = StackKey::new();
                        let prefix = match side {
                            PaneSide::Left => "l-",
                            PaneSide::Right => "r-",
                        };
                        let _ = write!(&mut buf, "{prefix}{index}");
                        emit(buf.as_str());
                    },
                    move |s: &AppState, index: usize| {
                        let current_pane = s.pane(side);
                        let Some(entry) = current_pane.entries.get(index) else {
                            return el().h(ROW_HEIGHT);
                        };
                        let selected = current_pane.is_row_selected(index);
                        let is_cursor = index == current_pane.selected;
                        let pane_active = s.active == side;
                        let renaming = s
                            .rename
                            .as_ref()
                            .filter(|r| r.side == side && entry.path == r.src_path);
                        let row_state = RowRenderState {
                            side,
                            index,
                            selected,
                            is_cursor,
                            pane_active,
                            renaming,
                        };
                        entry_row(p, s, entry, row_state)
                    },
                ),
        )
}

fn row_drop_info(
    s: &AppState,
    side: PaneSide,
    index: usize,
) -> Option<(DropTarget, crate::location::Location, Option<u64>)> {
    let pane = s.pane(side);
    let entry = pane.entries.get(index)?;
    let loc = entry.path.clone();
    match entry.kind {
        EntryKind::Directory => Some((
            DropTarget::DirectoryRow {
                side,
                index,
                path: loc.clone(),
            },
            loc,
            entry.dev_id.or(pane.dev_id),
        )),
        EntryKind::Parent => Some((
            DropTarget::ParentRow {
                side,
                path: loc.clone(),
            },
            loc,
            entry.dev_id.or(pane.parent_dev_id),
        )),
        EntryKind::File | EntryKind::AppBundle => None,
    }
}

struct RowRenderState<'a> {
    side: PaneSide,
    index: usize,
    selected: bool,
    is_cursor: bool,
    pane_active: bool,
    renaming: Option<&'a RenameMeta>,
}

fn entry_row(
    p: &'static Palette,
    state: &AppState,
    entry: &DirEntry,
    row_state: RowRenderState<'_>,
) -> El {
    let RowRenderState {
        side,
        index,
        selected,
        is_cursor,
        pane_active,
        renaming,
    } = row_state;
    let active_selected = selected && pane_active;
    let inactive_selected = selected && !pane_active;
    let active_primary = active_selected && is_cursor;
    let active_secondary = active_selected && !is_cursor;
    let is_renaming = renaming.is_some();
    let is_drop_highlighted = state
        .hovered_drop_target()
        .is_some_and(|h| match &h.target {
            DropTarget::DirectoryRow { side: hs, path, .. } => {
                *hs == side && entry.kind == EntryKind::Directory && entry.path == *path
            }
            DropTarget::ParentRow { side: hs, path } => {
                *hs == side && entry.kind == EntryKind::Parent && entry.path == *path
            }
            DropTarget::Pane(_) => false,
        });

    let bg = if is_drop_highlighted {
        p.active_accent.alpha(0.22)
    } else if active_primary {
        p.row_selected_active
    } else if active_secondary {
        p.row_selected_active.alpha(0.55)
    } else if inactive_selected {
        p.row_selected_inactive
    } else {
        rune::Color::TRANSPARENT
    };

    let name_color = if active_selected {
        p.text_on_accent
    } else {
        p.text_primary
    };
    let meta_color = if active_selected {
        p.text_on_accent.alpha(0.88)
    } else {
        p.text_secondary
    };

    let icon = entry_icon(p, entry.kind, active_selected);

    let display_name: Cow<'_, str> = match entry.kind {
        EntryKind::Directory => Cow::Owned(format!("{}/", entry.name)),
        EntryKind::Parent | EntryKind::AppBundle | EntryKind::File => Cow::Borrowed(&entry.name),
    };

    let mut row_el = row()
        .role("option")
        .label(display_name.as_ref())
        .checked(selected)
        .w_full()
        .h(ROW_HEIGHT)
        .px(12.0)
        .center_y()
        .gap(8.0)
        .radius(6.0)
        .fill(bg);

    if is_drop_highlighted {
        row_el = row_el.border(1.5, p.active_accent);
    } else if is_cursor && !selected && pane_active {
        row_el = row_el.border(1.0, p.active_accent.alpha(0.6));
    }

    if state.is_location_dragged(side, &entry.path) {
        row_el = row_el.opacity(0.45);
    }

    if !is_renaming {
        row_el = row_el
            .on_press(move |s: &mut AppState, tx: &mut rune::Tx| {
                s.click_row(side, index, Instant::now(), tx);
            })
            .on_press_with(Mods::CMD, move |s: &mut AppState, tx: &mut rune::Tx| {
                s.cmd_click_row(side, index, tx);
            })
            .on_press_with(Mods::SHIFT, move |s: &mut AppState, tx: &mut rune::Tx| {
                s.shift_click_row(side, index, tx);
            })
            .on_secondary_press(
                move |s: &mut AppState, press: PointerPress, tx: &mut rune::Tx| {
                    s.open_row_context_menu(side, index, press, tx);
                },
            );

        if entry.kind != EntryKind::Parent {
            row_el = row_el
                .on_drag_payload(move |s: &AppState| {
                    s.build_row_drag_payload(side, index).map(DragPayload::new)
                })
                .drag_preview(move |s: &AppState| drag_preview_pill(p, s))
                .drag_preview_opacity(0.95)
                .drag_ghost_offset(10.0, 10.0)
                .on_payload_drag_start(
                    move |s: &mut AppState, payload: &DragPayload, tx: &mut rune::Tx| {
                        if let Some(file_payload) = payload.downcast_ref::<FileDragPayload>() {
                            s.begin_file_drag(side, index, file_payload, tx);
                        }
                    },
                )
                .on_payload_drag_end(
                    move |s: &mut AppState, outcome: PayloadDragOutcome, _tx: &mut rune::Tx| {
                        s.end_file_drag(outcome);
                    },
                )
                .drag_out(move |s: &AppState| s.build_row_drag_out_item(side, index))
                .on_drag_start(move |s: &mut AppState, tx: &mut rune::Tx| {
                    s.begin_external_drag_out(side, index, tx);
                })
                .on_drag_end(
                    move |s: &mut AppState, outcome: DragOutcome, tx: &mut rune::Tx| {
                        s.end_external_drag_out(outcome, tx);
                    },
                );
        }

        if matches!(entry.kind, EntryKind::Directory | EntryKind::Parent) {
            row_el = row_el
                .accepts_payload(move |s: &AppState, payload: &DragPayload| {
                    let Some((target, _, _)) = row_drop_info(s, side, index) else {
                        return false;
                    };
                    payload
                        .downcast_ref::<FileDragPayload>()
                        .is_some_and(|p| s.accepts_file_drop_target(p, &target))
                })
                .on_payload_hover(
                    move |s: &mut AppState, hover: &PayloadHover, tx: &mut rune::Tx| {
                        if let Some((target, dst_dir, dev_id)) = row_drop_info(s, side, index) {
                            s.update_drag_hover(target, dst_dir, dev_id, hover.phase(), tx);
                        }
                    },
                )
                .on_payload_drop_as(
                    move |s: &mut AppState, payload: &FileDragPayload, _pt, tx: &mut rune::Tx| {
                        if let Some((target, dst_dir, dev_id)) = row_drop_info(s, side, index) {
                            s.handle_file_drop(payload, &target, &dst_dir, dev_id, tx);
                        }
                    },
                )
                .accepts_drag(move |s: &AppState, paths: &[PathBuf]| {
                    row_drop_info(s, side, index).is_some_and(|(target, _, _)| {
                        s.accepts_external_drop_target(paths, &target)
                    })
                })
                .drop_feedback(move |s: &AppState, info: &DropInfo<'_>| {
                    row_drop_info(s, side, index).map_or_else(
                        DropFeedback::none,
                        |(target, dst_dir, dev_id)| {
                            s.evaluate_external_drop_feedback(&target, &dst_dir, dev_id, info)
                        },
                    )
                })
                .on_drop_hover(move |s: &mut AppState, over: bool, tx: &mut rune::Tx| {
                    if let Some((target, dst_dir, dev_id)) = row_drop_info(s, side, index) {
                        s.update_external_drop_hover(target, dst_dir, dev_id, over, tx);
                    }
                })
                .on_drop_move(move |s: &mut AppState, _pt, tx: &mut rune::Tx| {
                    if let Some((target, dst_dir, dev_id)) = row_drop_info(s, side, index) {
                        s.update_external_drop_move(target, dst_dir, dev_id, tx);
                    }
                })
                .on_drop_files(
                    move |s: &mut AppState, paths: &[PathBuf], tx: &mut rune::Tx| {
                        if let Some((target, dst_dir, dev_id)) = row_drop_info(s, side, index) {
                            s.handle_external_file_drop(paths, &target, &dst_dir, dev_id, tx);
                        }
                    },
                );
        }
    }

    if !selected {
        row_el = row_el.hover(p.row_hover).press(p.row_press);
    }

    let leading_dot = if active_primary {
        el().size(4.5, 4.5)
            .radius(2.25)
            .fill(p.text_on_accent)
            .a11y_hidden()
    } else if active_secondary {
        el().size(4.5, 4.5)
            .radius(2.25)
            .fill(p.text_on_accent.alpha(0.75))
            .a11y_hidden()
    } else {
        el().size(4.5, 4.5).a11y_hidden()
    };

    let name_cell = if let Some(meta) = renaming {
        let border_color = if meta.error.is_some() {
            p.error_border
        } else {
            p.active_accent
        };
        row()
            .key("inline-rename-box")
            .grow(1.0)
            .min_w(0.0)
            .h(22.0)
            .px(6.0)
            .center_y()
            .radius(4.0)
            .fill(p.pane_bg)
            .border(1.0, border_color)
            .on_background_press(|_: &mut AppState, tx: &mut rune::Tx| {
                tx.focus(RENAME_INPUT_KEY, false);
            })
            .child(
                text_input(&state.rename_edit, theme::FONT_BODY)
                    .key(RENAME_INPUT_KEY)
                    .label(format!("Rename {}", entry.name))
                    .single_line()
                    .color(p.text_primary)
                    .caret(p.active_accent, p.row_selected_active.alpha(0.45))
                    .grow(1.0)
                    .min_w(0.0)
                    .on_edit(|s: &mut AppState| &mut s.rename_edit)
                    .on_input_change(|s: &mut AppState, _| s.clear_rename_error())
                    .on_submit(|s: &mut AppState, tx| {
                        let _ = s.submit_rename(tx);
                    })
                    .on_input_key(|s: &mut AppState, ev, tx| {
                        if ev.key == Key::Escape {
                            s.cancel_rename(tx);
                            true
                        } else {
                            false
                        }
                    }),
            )
    } else {
        text(display_name.as_ref())
            .grow(1.0)
            .min_w(0.0)
            .font(theme::FONT_BODY)
            .color(name_color)
            .truncate()
            .a11y_hidden()
    };

    row().w_full().h(ROW_HEIGHT).px(6.0).child(
        row_el
            .child(leading_dot)
            .child(icon)
            .child(name_cell)
            .child(
                row()
                    .w(theme::SIZE_COL_WIDTH)
                    .center_y()
                    .justify_end()
                    .child(
                        text(entry.size_label.as_str())
                            .font(theme::FONT_META)
                            .color(meta_color)
                            .a11y_hidden(),
                    ),
            )
            .child(
                row()
                    .w(theme::DATE_COL_WIDTH)
                    .center_y()
                    .justify_end()
                    .child(
                        text(entry.modified_label.as_str())
                            .font(theme::FONT_META)
                            .color(meta_color)
                            .a11y_hidden(),
                    ),
            ),
    )
}

fn error_state(p: &'static Palette, state: &AppState, side: PaneSide, message: &str) -> El {
    let err_key = match side {
        PaneSide::Left => "pane-left-error",
        PaneSide::Right => "pane-right-error",
    };
    let back_key = match side {
        PaneSide::Left => "pane-left-error-parent",
        PaneSide::Right => "pane-right-error-parent",
    };
    let local_key = match side {
        PaneSide::Left => "pane-left-error-local",
        PaneSide::Right => "pane-right-error-local",
    };
    let pane = state.pane(side);
    let has_parent = pane.cwd.parent().is_some();
    let remote_target = pane.ssh_target().cloned();

    let mut actions = row().gap(8.0).center_y();
    if has_parent {
        actions = actions.child(
            el().key(back_key)
                .role("button")
                .label("Go to Parent")
                .focusable(true)
                .h(28.0)
                .px(12.0)
                .center()
                .radius(6.0)
                .fill(p.row_selected_inactive)
                .hover(p.row_hover)
                .press(p.row_press)
                .on_press(move |s: &mut AppState| {
                    s.set_active_pane(side);
                    s.navigate_parent(side);
                })
                .child(
                    text("Go to Parent (⌫)")
                        .font(theme::FONT_META)
                        .color(p.text_primary)
                        .a11y_hidden(),
                ),
        );
    }
    if let Some(target) = remote_target {
        let btn_label = if has_parent {
            "Disconnect"
        } else {
            "Back to Local"
        };
        actions = actions.child(
            el().key(local_key)
                .role("button")
                .label(btn_label)
                .focusable(true)
                .h(28.0)
                .px(12.0)
                .center()
                .radius(6.0)
                .fill(p.row_selected_inactive)
                .hover(p.row_hover)
                .press(p.row_press)
                .on_press(move |s: &mut AppState, tx: &mut rune::Tx| {
                    s.set_active_pane(side);
                    let _ = s.disconnect_ssh_target(&target, tx);
                })
                .child(
                    text(btn_label)
                        .font(theme::FONT_META)
                        .color(p.text_primary)
                        .a11y_hidden(),
                ),
        );
    }

    col()
        .key(err_key)
        .role("alert")
        .label(message)
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .px(20.0)
        .py(20.0)
        .center()
        .gap(12.0)
        .on_press(move |s: &mut AppState, tx: &mut rune::Tx| {
            s.click_pane_background(side, tx);
        })
        .on_secondary_press(
            move |s: &mut AppState, press: PointerPress, tx: &mut rune::Tx| {
                s.open_pane_context_menu(side, press, tx);
            },
        )
        .child(
            col()
                .max_w(420.0)
                .px(16.0)
                .py(16.0)
                .gap(10.0)
                .radius(8.0)
                .fill(p.error_bg)
                .border_sides([1.0, 1.0, 1.0, 1.0], p.error_border)
                .child(
                    text("Unable to open directory")
                        .font(theme::FONT_LABEL)
                        .color(p.error_text),
                )
                .child(
                    text(message)
                        .font(theme::FONT_META)
                        .color(p.text_secondary)
                        .wrap(),
                )
                .child(actions),
        )
}

fn empty_or_loading_state(
    p: &'static Palette,
    side: PaneSide,
    label: &str,
    key: &'static str,
) -> El {
    col()
        .key(key)
        .role("status")
        .label(label)
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .center()
        .on_press(move |s: &mut AppState, tx: &mut rune::Tx| {
            s.click_pane_background(side, tx);
        })
        .on_secondary_press(
            move |s: &mut AppState, press: PointerPress, tx: &mut rune::Tx| {
                s.open_pane_context_menu(side, press, tx);
            },
        )
        .child(
            text(label)
                .font(theme::FONT_META)
                .color(p.text_muted)
                .a11y_hidden(),
        )
}
