//! Floating popovers, conflict banner, and drag preview pill overlays.

use rune::{Align, Color, El, ScrollSpec, Side, col, el, row, text};

use crate::app::{AppState, BookmarksPopoverState, ConflictPrompt, TerminalPickerState};
use crate::fs::{self, EntryKind};
use crate::ops::{ConflictResolution, TransferKind};
use crate::pane::PaneSide;
use crate::terminal::TerminalPreference;
use crate::theme::{self, Palette};

use super::entry_icon;

fn popover_empty_row(p: &'static Palette, key: &'static str, message: &'static str) -> El {
    row()
        .key(key)
        .w_full()
        .px(14.0)
        .py(8.0)
        .child(text(message).font(theme::FONT_META).color(p.text_muted))
}

#[expect(
    clippy::too_many_arguments,
    reason = "private popover footer builder taking explicit palette/key/a11y/action fields"
)]
fn popover_footer_button(
    p: &'static Palette,
    footer_key: &'static str,
    btn_key: &'static str,
    label: &'static str,
    leading: El,
    hint: &'static str,
    hair: f32,
    on_press: fn(&mut AppState, &mut rune::Tx),
) -> El {
    el().key(footer_key)
        .w_full()
        .px(6.0)
        .py(6.0)
        .border_sides([hair, 0.0, 0.0, 0.0], p.border_subtle)
        .child(
            row()
                .key(btn_key)
                .role("button")
                .label(label)
                .w_full()
                .h(28.0)
                .px(10.0)
                .center_y()
                .justify_between()
                .radius(5.0)
                .fill(p.pane_bg)
                .hover(p.row_hover)
                .press(p.row_press)
                .border_sides([hair, hair, hair, hair], p.border_subtle)
                .on_press(on_press)
                .child(leading)
                .child(
                    text(hint)
                        .font(theme::FONT_META)
                        .color(p.text_muted)
                        .a11y_hidden(),
                ),
        )
}

pub(super) fn bookmarks_backdrop() -> El {
    el().key("bookmarks-backdrop")
        .w_full()
        .h_full()
        .anchored_backdrop("bookmarks-trigger")
        .on_press(|s: &mut AppState| {
            let _ = s.close_bookmarks_popover();
        })
}

pub(super) fn bookmarks_popover_card(
    p: &'static Palette,
    state: &AppState,
    popover: &BookmarksPopoverState,
    hair: f32,
) -> El {
    let pane_target = match state.active {
        PaneSide::Left => "Left Pane",
        PaneSide::Right => "Right Pane",
    };

    let header = row()
        .key("bookmarks-popover-header")
        .w_full()
        .h(34.0)
        .px(12.0)
        .center_y()
        .justify_between()
        .border_sides([0.0, 0.0, hair, 0.0], p.border_subtle)
        .child(
            row()
                .center_y()
                .gap(8.0)
                .child(
                    text("Bookmarks")
                        .font(theme::FONT_TITLE)
                        .color(p.text_primary),
                )
                .child(text(pane_target).font(theme::FONT_META).color(p.text_muted)),
        )
        .child(
            text("1–9 Jump  [Esc]")
                .font(theme::FONT_META)
                .color(p.text_muted),
        );

    let qa_height = if popover.quick_access.is_empty() {
        0.0
    } else {
        #[expect(
            clippy::cast_precision_loss,
            reason = "quick access list has at most 5 items"
        )]
        {
            24.0 + (popover.quick_access.len() as f32) * 30.0
        }
    };
    let bm_height = if state.bookmarks.is_empty() {
        34.0
    } else {
        #[expect(
            clippy::cast_precision_loss,
            reason = "bookmarks list is bounded by MAX_BOOKMARKS (32)"
        )]
        {
            (state.bookmarks.len() as f32) * 36.0
        }
    };
    let list_height = (qa_height + 36.0 + bm_height + 16.0).min(360.0);

    let mut list = col()
        .key("bookmarks-popover-scroll")
        .w_full()
        .h(list_height)
        .shrink()
        .min_h(0.0)
        .py(6.0)
        .gap(2.0)
        .scroll(ScrollSpec::default());

    const POPOVER_DIGITS: [&str; 9] = ["1", "2", "3", "4", "5", "6", "7", "8", "9"];

    if !popover.quick_access.is_empty() {
        list = list.child(popover_section_label(p, "QUICK ACCESS"));
        for (idx, item) in popover.quick_access.iter().enumerate() {
            let is_selected = popover.selected == idx;
            let digit_badge = POPOVER_DIGITS.get(idx).copied();
            let row_bg = if is_selected {
                p.row_selected_active
            } else {
                Color::TRANSPARENT
            };
            let title_color = if is_selected {
                p.text_on_accent
            } else {
                p.text_primary
            };
            let meta_color = if is_selected {
                p.text_on_accent.alpha(0.85)
            } else {
                p.text_muted
            };
            let icon_color = if is_selected {
                p.text_on_accent
            } else {
                p.icon_folder
            };

            let mut item_row = row()
                .key(format!("bookmarks-qa-{idx}"))
                .role("button")
                .label(format!("Go to {}", item.kind.label()))
                .w_full()
                .h(28.0)
                .px(10.0)
                .gap(8.0)
                .center_y()
                .justify_between()
                .radius(5.0)
                .fill(row_bg)
                .hover(if is_selected {
                    p.row_selected_active
                } else {
                    p.row_hover
                })
                .press(p.row_press)
                .on_press(move |s: &mut AppState, tx: &mut rune::Tx| {
                    let _ = s.activate_popover_index(idx, tx);
                })
                .child(
                    row()
                        .grow(1.0)
                        .min_w(0.0)
                        .center_y()
                        .gap(8.0)
                        .child(theme::folder_icon(icon_color))
                        .child(
                            text(item.kind.label())
                                .font(theme::FONT_BODY)
                                .color(title_color)
                                .truncate(),
                        ),
                );

            let mut badges = row().center_y().gap(6.0);
            if let Some(shortcut) = item.kind.shortcut_hint() {
                badges = badges.child(
                    text(shortcut)
                        .font(theme::FONT_META)
                        .color(meta_color)
                        .a11y_hidden(),
                );
            }
            if let Some(digit) = digit_badge {
                badges = badges.child(popover_digit_badge(p, digit, is_selected));
            }
            item_row = item_row.child(badges);

            list = list.child(el().w_full().px(6.0).child(item_row));
        }
    }

    list = list
        .child(
            el().w_full()
                .px(12.0)
                .py(4.0)
                .child(el().w_full().h(hair).fill(p.border_subtle))
                .a11y_hidden(),
        )
        .child(popover_section_label(p, "BOOKMARKS"));

    if state.bookmarks.is_empty() {
        list = list.child(popover_empty_row(
            p,
            "bookmarks-empty",
            "No bookmarks yet — press ⌘D to add current folder",
        ));
    } else {
        let qa_len = popover.quick_access.len();
        for (bm_idx, path) in state.bookmarks.iter().enumerate() {
            let combined_idx = qa_len + bm_idx;
            let is_selected = popover.selected == combined_idx;
            let digit_badge = POPOVER_DIGITS.get(combined_idx).copied();
            let title = fs::dir_title(path);
            let sub_path = fs::abbreviate_home(path, state.home_dir.as_deref());

            let row_bg = if is_selected {
                p.row_selected_active
            } else {
                Color::TRANSPARENT
            };
            let title_color = if is_selected {
                p.text_on_accent
            } else {
                p.text_primary
            };
            let sub_color = if is_selected {
                p.text_on_accent.alpha(0.78)
            } else {
                p.text_muted
            };
            let icon_color = if is_selected {
                p.text_on_accent
            } else {
                p.active_accent
            };

            let mut jump_btn = row()
                .key(format!("bookmarks-jump-{bm_idx}"))
                .role("button")
                .label(format!("Open bookmark {title}"))
                .grow(1.0)
                .min_w(0.0)
                .h(34.0)
                .px(8.0)
                .gap(8.0)
                .center_y()
                .justify_between()
                .radius(5.0)
                .hover(if is_selected {
                    p.row_selected_active
                } else {
                    p.row_hover
                })
                .press(p.row_press)
                .on_press(move |s: &mut AppState, tx: &mut rune::Tx| {
                    let _ = s.activate_popover_index(combined_idx, tx);
                })
                .child(
                    row()
                        .grow(1.0)
                        .min_w(0.0)
                        .center_y()
                        .gap(8.0)
                        .child(theme::bookmark_icon(icon_color, true))
                        .child(
                            col()
                                .grow(1.0)
                                .min_w(0.0)
                                .gap(1.0)
                                .child(
                                    text(title.as_str())
                                        .font(theme::FONT_LABEL)
                                        .color(title_color)
                                        .truncate(),
                                )
                                .child(
                                    text(sub_path)
                                        .font(theme::FONT_META)
                                        .color(sub_color)
                                        .truncate(),
                                ),
                        ),
                );
            if let Some(digit) = digit_badge {
                jump_btn = jump_btn.child(popover_digit_badge(p, digit, is_selected));
            }

            let remove_btn = el()
                .key(format!("bookmarks-remove-{bm_idx}"))
                .role("button")
                .label(format!("Remove bookmark {title}"))
                .w(22.0)
                .h(22.0)
                .center()
                .radius(4.0)
                .hover(if is_selected {
                    p.text_on_accent.alpha(0.18)
                } else {
                    p.row_hover
                })
                .press(p.row_press)
                .on_press(move |s: &mut AppState| {
                    let _ = s.remove_bookmark_at(bm_idx);
                })
                .child(
                    text("×")
                        .font(theme::FONT_LABEL)
                        .color(if is_selected {
                            p.text_on_accent
                        } else {
                            p.text_muted
                        })
                        .a11y_hidden(),
                );

            let outer_row = row()
                .key(format!("bookmarks-item-{bm_idx}"))
                .w_full()
                .px(2.0)
                .gap(4.0)
                .center_y()
                .radius(5.0)
                .fill(row_bg)
                .child(jump_btn)
                .child(remove_btn);

            list = list.child(el().w_full().px(6.0).child(outer_row));
        }
    }

    let is_bookmarked = state.is_active_dir_bookmarked();
    let toggle_label = if is_bookmarked {
        "Remove Current Folder Bookmark"
    } else {
        "Bookmark Current Folder"
    };
    let footer = popover_footer_button(
        p,
        "bookmarks-popover-footer",
        "bookmarks-toggle-current",
        toggle_label,
        row()
            .center_y()
            .gap(6.0)
            .child(theme::bookmark_icon(p.active_accent, is_bookmarked))
            .child(
                text(toggle_label)
                    .font(theme::FONT_META)
                    .color(p.text_primary),
            ),
        "⌘D",
        hair,
        |s, tx| {
            let _ = s.toggle_bookmark_active(tx);
        },
    );

    col()
        .key("bookmarks-popover")
        .role("dialog")
        .label("Bookmarks")
        .w(340.0)
        .max_h(440.0)
        .radius(8.0)
        .fill(p.toolbar_bg)
        .border(1.0, p.border)
        .shadow(12.0, 28.0, Color::srgb(0x000000).alpha(0.45))
        .anchored_fit("bookmarks-trigger", Side::Bottom, Align::End, 6.0)
        .child(header)
        .child(list)
        .child(footer)
}

pub(super) fn terminal_picker_backdrop() -> El {
    el().key("terminal-picker-backdrop")
        .w_full()
        .h_full()
        .anchored_backdrop("titlebar")
        .on_press(|s: &mut AppState| {
            let _ = s.close_terminal_picker();
        })
}

pub(super) fn terminal_picker_card(
    p: &'static Palette,
    state: &AppState,
    picker: &TerminalPickerState,
    hair: f32,
) -> El {
    let header = row()
        .key("terminal-picker-header")
        .w_full()
        .h(34.0)
        .px(12.0)
        .center_y()
        .justify_between()
        .border_sides([0.0, 0.0, hair, 0.0], p.border_subtle)
        .child(
            text("Terminal App")
                .font(theme::FONT_TITLE)
                .color(p.text_primary),
        )
        .child(
            text("[Return] Select  [Esc]")
                .font(theme::FONT_META)
                .color(p.text_muted),
        );

    let body_height = if picker.loading || picker.items.is_empty() {
        44.0
    } else {
        let rows_h: f32 = picker
            .items
            .iter()
            .map(|item| {
                if matches!(item.preference, TerminalPreference::Custom(_)) {
                    38.0
                } else {
                    30.0
                }
            })
            .sum();
        (24.0 + rows_h + 14.0).min(300.0)
    };

    let mut list = col()
        .key("terminal-picker-scroll")
        .w_full()
        .h(body_height)
        .shrink()
        .min_h(0.0)
        .py(6.0)
        .gap(2.0)
        .scroll(ScrollSpec::default());

    if picker.loading {
        list = list.child(popover_empty_row(
            p,
            "terminal-picker-loading",
            "Scanning installed terminals…",
        ));
    } else if picker.items.is_empty() {
        list = list.child(popover_empty_row(
            p,
            "terminal-picker-empty",
            "No terminals found",
        ));
    } else {
        list = list.child(popover_section_label(p, "INSTALLED TERMINALS"));
        for (idx, item) in picker.items.iter().enumerate() {
            let is_selected = picker.selected == idx;
            let is_active = item.preference == state.terminal_app;
            let row_bg = if is_selected {
                p.row_selected_active
            } else {
                Color::TRANSPARENT
            };
            let title_color = if is_selected {
                p.text_on_accent
            } else if item.available {
                p.text_primary
            } else {
                p.text_muted
            };
            let meta_color = if is_selected {
                p.text_on_accent.alpha(0.82)
            } else if !item.available {
                p.error_text
            } else {
                p.text_muted
            };

            let check_col = el().w(14.0).center().child(
                text(if is_active { "✓" } else { "" })
                    .font(theme::FONT_LABEL)
                    .color(if is_selected {
                        p.text_on_accent
                    } else {
                        p.active_accent
                    })
                    .a11y_hidden(),
            );

            let label_block = match &item.preference {
                TerminalPreference::Custom(path) => {
                    let sub_path = fs::abbreviate_home(path, state.home_dir.as_deref());
                    col()
                        .grow(1.0)
                        .min_w(0.0)
                        .gap(1.0)
                        .child(
                            text(&item.display_name)
                                .font(theme::FONT_LABEL)
                                .color(title_color)
                                .truncate(),
                        )
                        .child(
                            text(sub_path)
                                .font(theme::FONT_META)
                                .color(if is_selected {
                                    p.text_on_accent.alpha(0.78)
                                } else {
                                    p.text_muted
                                })
                                .truncate(),
                        )
                }
                TerminalPreference::Known(_) => col().grow(1.0).min_w(0.0).child(
                    text(&item.display_name)
                        .font(theme::FONT_BODY)
                        .color(title_color)
                        .truncate(),
                ),
            };

            let row_height = if matches!(item.preference, TerminalPreference::Custom(_)) {
                36.0
            } else {
                28.0
            };

            let mut item_row = row()
                .key(format!("terminal-picker-item-{idx}"))
                .role("button")
                .label(format!("Select terminal {}", item.display_name))
                .checked(is_active)
                .w_full()
                .h(row_height)
                .px(10.0)
                .gap(8.0)
                .center_y()
                .justify_between()
                .radius(5.0)
                .fill(row_bg)
                .hover(if is_selected {
                    p.row_selected_active
                } else {
                    p.row_hover
                })
                .press(p.row_press)
                .on_press(move |s: &mut AppState| {
                    let _ = s.select_terminal_picker_index(idx);
                })
                .child(
                    row()
                        .grow(1.0)
                        .min_w(0.0)
                        .center_y()
                        .gap(8.0)
                        .child(check_col)
                        .child(label_block),
                );

            if !item.available {
                item_row = item_row.child(
                    text("not found")
                        .font(theme::FONT_META)
                        .color(meta_color)
                        .a11y_hidden(),
                );
            } else if item.is_default {
                item_row = item_row.child(
                    text("default")
                        .font(theme::FONT_META)
                        .color(meta_color)
                        .a11y_hidden(),
                );
            }

            list = list.child(el().w_full().px(6.0).child(item_row));
        }
    }

    let footer = popover_footer_button(
        p,
        "terminal-picker-footer",
        "terminal-picker-choose-other",
        "Choose Other Application",
        text("Choose Other…")
            .font(theme::FONT_META)
            .color(p.text_primary),
        ".app",
        hair,
        AppState::choose_custom_terminal_app,
    );

    col()
        .key("terminal-picker-popover")
        .role("dialog")
        .label("Terminal App")
        .w(320.0)
        .max_h(390.0)
        .radius(8.0)
        .fill(p.toolbar_bg)
        .border(1.0, p.border)
        .shadow(12.0, 28.0, Color::srgb(0x000000).alpha(0.45))
        .anchored_fit("titlebar", Side::Bottom, Align::Center, 12.0)
        .child(header)
        .child(list)
        .child(footer)
}

fn popover_section_label(p: &'static Palette, label: &'static str) -> El {
    row().w_full().px(14.0).pt(4.0).pb(2.0).child(
        text(label)
            .font(theme::FONT_HEADER)
            .color(p.text_muted)
            .a11y_hidden(),
    )
}

fn popover_digit_badge(p: &'static Palette, digit: &str, is_selected: bool) -> El {
    el().w(18.0)
        .h(18.0)
        .center()
        .radius(4.0)
        .fill(if is_selected {
            p.text_on_accent.alpha(0.20)
        } else {
            p.pane_bg
        })
        .border(
            1.0,
            if is_selected {
                p.text_on_accent.alpha(0.35)
            } else {
                p.border_subtle
            },
        )
        .child(
            text(digit)
                .font(theme::FONT_META)
                .color(if is_selected {
                    p.text_on_accent
                } else {
                    p.text_muted
                })
                .a11y_hidden(),
        )
}

pub(super) fn drag_preview_pill(p: &'static Palette, state: &AppState) -> El {
    let Some(drag) = &state.active_drag else {
        return el();
    };
    let count = drag.payload.items.len();
    let Some(first) = drag.payload.items.first() else {
        return el();
    };
    let is_copy = state.resolved_active_drag_kind() == Some(TransferKind::Copy);
    let icon = entry_icon(p, first.kind, false);
    let label = if first.kind == EntryKind::Directory {
        format!("{}/", first.name)
    } else {
        first.name.clone()
    };

    let mut pill = row()
        .key("drag-preview-pill")
        .max_w(260.0)
        .h(30.0)
        .px(10.0)
        .center_y()
        .gap(7.0)
        .radius(8.0)
        .fill(p.preview_card_bg)
        .border(1.0, p.active_accent.alpha(0.85))
        .child(icon)
        .child(
            text(label)
                .font(theme::FONT_BODY)
                .color(p.text_primary)
                .truncate(),
        );

    if count > 1 {
        pill = pill.child(
            el().key("drag-preview-count")
                .h(18.0)
                .min_w(18.0)
                .px(5.0)
                .center()
                .radius(9.0)
                .fill(p.active_accent)
                .child(
                    text(count.to_string())
                        .font(theme::FONT_META)
                        .color(p.text_on_accent),
                ),
        );
    }

    if is_copy {
        pill = pill.child(
            el().key("drag-preview-copy-badge")
                .h(18.0)
                .px(6.0)
                .center()
                .radius(9.0)
                .fill(p.drag_copy_badge_bg)
                .child(
                    text("+ Copy")
                        .font(theme::FONT_META)
                        .color(p.drag_copy_badge_text),
                ),
        );
    }

    pill
}

pub(super) fn conflict_banner(
    p: &'static Palette,
    state: &AppState,
    conflict: &ConflictPrompt,
    hair: f32,
) -> El {
    let info = &conflict.info;
    let is_batch = conflict.is_batch();
    let has_remaining = !conflict.remaining.is_empty();
    let dst_label = fs::abbreviate_home(&info.dst_dir, state.home_dir.as_deref());
    let base_prompt = if info.allow_overwrite {
        format!("\"{}\" already exists in {dst_label}", info.target_name)
    } else {
        format!(
            "\"{}\" is already in {dst_label} — create a duplicate copy?",
            info.target_name
        )
    };
    let prompt_text = if is_batch && conflict.remaining_including_current() > 1 {
        format!(
            "{base_prompt} ({} remaining)",
            conflict.remaining_including_current()
        )
    } else {
        base_prompt
    };

    let mut actions =
        row()
            .key("conflict-actions")
            .center_y()
            .gap(if is_batch { 6.0 } else { 8.0 });

    if is_batch && has_remaining {
        let checked = conflict.apply_to_all_checked;
        let toggle_fill = if checked {
            p.row_selected_active.alpha(0.32)
        } else {
            p.preview_badge_bg
        };
        let toggle_border = if checked { p.active_accent } else { p.border };
        let toggle_color = if checked {
            p.text_on_accent
        } else {
            p.text_secondary
        };
        let toggle_label = if checked {
            "✓ [A] Apply to All"
        } else {
            "[A] Apply to All"
        };
        actions = actions.child(
            el().key("conflict-apply-all")
                .role("checkbox")
                .label("Apply to All")
                .checked(checked)
                .focusable(true)
                .h(26.0)
                .px(8.0)
                .center()
                .radius(5.0)
                .fill(toggle_fill)
                .hover(p.preview_badge_hover)
                .press(p.preview_badge_press)
                .border_sides([hair, hair, hair, hair], toggle_border)
                .on_press(|s: &mut AppState| {
                    s.toggle_conflict_apply_all();
                })
                .child(
                    text(toggle_label)
                        .font(theme::FONT_META)
                        .color(toggle_color)
                        .a11y_hidden(),
                ),
        );
    }

    actions = actions.child(
        el().key("conflict-keep-both")
            .role("button")
            .label("Keep Both")
            .focusable(true)
            .h(26.0)
            .px(if is_batch { 8.0 } else { 10.0 })
            .center()
            .radius(5.0)
            .fill(p.btn_primary_bg)
            .hover(p.btn_primary_hover)
            .press(p.btn_primary_press)
            .on_press(|s: &mut AppState, tx: &mut rune::Tx| {
                s.resolve_conflict(ConflictResolution::KeepBoth, tx);
            })
            .child(
                text("[Return / K] Keep Both")
                    .font(theme::FONT_META)
                    .color(p.text_on_accent)
                    .a11y_hidden(),
            ),
    );

    if info.allow_overwrite {
        actions = actions.child(
            el().key("conflict-overwrite")
                .role("button")
                .label("Overwrite")
                .focusable(true)
                .h(26.0)
                .px(if is_batch { 8.0 } else { 10.0 })
                .center()
                .radius(5.0)
                .fill(p.btn_danger_bg)
                .hover(p.btn_danger_hover)
                .press(p.btn_danger_press)
                .border_sides([hair, hair, hair, hair], p.error_border)
                .on_press(|s: &mut AppState, tx: &mut rune::Tx| {
                    s.resolve_conflict(ConflictResolution::Overwrite, tx);
                })
                .child(
                    text("[O] Overwrite")
                        .font(theme::FONT_META)
                        .color(p.btn_danger_text)
                        .a11y_hidden(),
                ),
        );
    }

    if is_batch {
        actions = actions.child(
            el().key("conflict-skip")
                .role("button")
                .label("Skip")
                .focusable(true)
                .h(26.0)
                .px(8.0)
                .center()
                .radius(5.0)
                .fill(p.preview_badge_bg)
                .hover(p.preview_badge_hover)
                .press(p.preview_badge_press)
                .border_sides([hair, hair, hair, hair], p.border)
                .on_press(|s: &mut AppState, tx: &mut rune::Tx| {
                    s.skip_conflict(tx);
                })
                .child(
                    text("[S] Skip")
                        .font(theme::FONT_META)
                        .color(p.text_primary)
                        .a11y_hidden(),
                ),
        );
    }

    actions = actions.child(
        el().key("conflict-cancel")
            .role("button")
            .label("Cancel")
            .focusable(true)
            .h(26.0)
            .px(if is_batch { 8.0 } else { 10.0 })
            .center()
            .radius(5.0)
            .fill(p.preview_badge_bg)
            .hover(p.preview_badge_hover)
            .press(p.preview_badge_press)
            .border_sides([hair, hair, hair, hair], p.border)
            .on_press(|s: &mut AppState| {
                s.cancel_conflict();
            })
            .child(
                text("[Esc] Cancel")
                    .font(theme::FONT_META)
                    .color(p.text_secondary)
                    .a11y_hidden(),
            ),
    );

    row()
        .key("conflict-banner")
        .role("alert")
        .label(prompt_text.clone())
        .w_full()
        .h(theme::CONFLICT_BANNER_HEIGHT)
        .px(14.0)
        .center_y()
        .justify_between()
        .gap(12.0)
        .fill(p.conflict_bg)
        .border_sides([hair, 0.0, 0.0, 0.0], p.conflict_border)
        .child(
            row()
                .key("conflict-message")
                .grow(1.0)
                .min_w(0.0)
                .center_y()
                .gap(8.0)
                .child(theme::warning_icon(p.conflict_accent))
                .child(
                    text(prompt_text)
                        .font(theme::FONT_LABEL)
                        .color(p.text_primary)
                        .truncate(),
                ),
        )
        .child(actions)
}
