//! Floating popovers, conflict banner, and drag preview pill overlays.

use rune::{Align, Color, El, ScrollSpec, Side, col, el, row, text, text_input};

use crate::app::{
    AppState, BookmarksPopoverState, CONNECT_SERVER_INPUT_KEY, ConflictPrompt,
    ConnectServerPopoverState, EditorPickerState, RemoteDeletePrompt, TerminalPickerState,
};
use crate::editor::EditorPreference;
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
        for (bm_idx, location) in state.bookmarks.iter().enumerate() {
            let combined_idx = qa_len + bm_idx;
            let is_selected = popover.selected == combined_idx;
            let digit_badge = POPOVER_DIGITS.get(combined_idx).copied();
            let title = location.bookmark_title();
            let sub_path = location.bookmark_subtitle(state.home_dir.as_deref());
            let is_remote = location.is_remote();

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

            let title_line = if is_remote {
                let badge_bg = if is_selected {
                    p.text_on_accent.alpha(0.22)
                } else {
                    p.active_accent.alpha(0.18)
                };
                let badge_border = if is_selected {
                    p.text_on_accent.alpha(0.42)
                } else {
                    p.active_accent.alpha(0.45)
                };
                let badge_fg = if is_selected {
                    p.text_on_accent
                } else {
                    p.active_accent
                };
                row()
                    .w_full()
                    .min_w(0.0)
                    .center_y()
                    .gap(5.0)
                    .child(
                        el().key(format!("bookmarks-ssh-badge-{bm_idx}"))
                            .px(4.5)
                            .py(0.5)
                            .radius(3.0)
                            .fill(badge_bg)
                            .border(hair, badge_border)
                            .a11y_hidden()
                            .child(text("SSH").font(theme::FONT_META).color(badge_fg)),
                    )
                    .child(
                        text(title.as_str())
                            .grow(1.0)
                            .min_w(0.0)
                            .font(theme::FONT_LABEL)
                            .color(title_color)
                            .truncate(),
                    )
            } else {
                row().w_full().min_w(0.0).center_y().child(
                    text(title.as_str())
                        .grow(1.0)
                        .min_w(0.0)
                        .font(theme::FONT_LABEL)
                        .color(title_color)
                        .truncate(),
                )
            };

            let mut jump_btn = row()
                .key(format!("bookmarks-jump-{bm_idx}"))
                .role("button")
                .label(if is_remote {
                    format!("Open SSH bookmark {title}")
                } else {
                    format!("Open bookmark {title}")
                })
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
                            col().grow(1.0).min_w(0.0).gap(1.0).child(title_line).child(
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

pub(super) fn editor_picker_backdrop() -> El {
    el().key("editor-picker-backdrop")
        .w_full()
        .h_full()
        .anchored_backdrop("titlebar")
        .on_press(|s: &mut AppState| {
            let _ = s.close_editor_picker();
        })
}

pub(super) fn editor_picker_card(
    p: &'static Palette,
    state: &AppState,
    picker: &EditorPickerState,
    hair: f32,
) -> El {
    let header = row()
        .key("editor-picker-header")
        .w_full()
        .h(34.0)
        .px(12.0)
        .center_y()
        .justify_between()
        .border_sides([0.0, 0.0, hair, 0.0], p.border_subtle)
        .child(
            text("Editor App")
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
                if matches!(item.preference, EditorPreference::Custom(_)) {
                    38.0
                } else {
                    30.0
                }
            })
            .sum();
        (24.0 + rows_h + 14.0).min(300.0)
    };

    let mut list = col()
        .key("editor-picker-scroll")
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
            "editor-picker-loading",
            "Scanning installed editors…",
        ));
    } else if picker.items.is_empty() {
        list = list.child(popover_empty_row(
            p,
            "editor-picker-empty",
            "No editors found",
        ));
    } else {
        list = list.child(popover_section_label(p, "INSTALLED EDITORS"));
        for (idx, item) in picker.items.iter().enumerate() {
            let is_selected = picker.selected == idx;
            let is_active = state.editor_app.as_ref() == Some(&item.preference);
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
                EditorPreference::Custom(path) => {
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
                EditorPreference::Known(_) => col().grow(1.0).min_w(0.0).child(
                    text(&item.display_name)
                        .font(theme::FONT_BODY)
                        .color(title_color)
                        .truncate(),
                ),
            };

            let row_height = if matches!(item.preference, EditorPreference::Custom(_)) {
                36.0
            } else {
                28.0
            };

            let mut item_row = row()
                .key(format!("editor-picker-item-{idx}"))
                .role("button")
                .label(format!("Select editor {}", item.display_name))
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
                .on_press(move |s: &mut AppState, tx: &mut rune::Tx| {
                    let _ = s.select_editor_picker_index(idx, tx);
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
            }

            list = list.child(el().w_full().px(6.0).child(item_row));
        }
    }

    let footer = popover_footer_button(
        p,
        "editor-picker-footer",
        "editor-picker-choose-other",
        "Choose Other Application",
        text("Choose Other…")
            .font(theme::FONT_META)
            .color(p.text_primary),
        ".app",
        hair,
        AppState::choose_custom_editor_app,
    );

    col()
        .key("editor-picker-popover")
        .role("dialog")
        .label("Editor App")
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
    let read_only_zip = drag.hovered_read_only_zip.is_some();
    let is_copy = !read_only_zip && state.resolved_active_drag_kind() == Some(TransferKind::Copy);
    let icon = entry_icon(p, first.kind, false);
    let label = if first.kind == EntryKind::Directory {
        format!("{}/", first.name)
    } else {
        first.name.clone()
    };

    let border_color = if read_only_zip {
        p.error_border
    } else {
        p.active_accent.alpha(0.85)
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
        .border(1.0, border_color)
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

    if read_only_zip {
        pill = pill.child(
            el().key("drag-preview-readonly-badge")
                .h(18.0)
                .px(6.0)
                .center()
                .radius(9.0)
                .fill(p.error_bg)
                .child(text("Read-only").font(theme::FONT_META).color(p.error_text)),
        );
    } else if is_copy {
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
    let dst_label = match &info.dst_dir {
        crate::location::Location::Local(path) => {
            fs::abbreviate_home(path, state.home_dir.as_deref())
        }
        crate::location::Location::Ssh(remote) => {
            format!("{} ({})", remote.path, remote.target.display_label())
        }
        crate::location::Location::Zip(zip) => zip.archive_relative_label(),
    };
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

pub(super) fn remote_delete_banner(
    p: &'static Palette,
    prompt: &RemoteDeletePrompt,
    hair: f32,
) -> El {
    let host = prompt.host_label();
    let prompt_text = if prompt.targets.len() == 1 {
        let name = prompt
            .display_names
            .first()
            .map(String::as_str)
            .unwrap_or_else(|| prompt.targets[0].display_name());
        format!("Permanently delete \"{name}\" on {host}? This cannot be undone.")
    } else {
        format!(
            "Permanently delete {} items on {host}? This cannot be undone.",
            prompt.targets.len()
        )
    };

    let actions = row()
        .key("remote-delete-actions")
        .center_y()
        .gap(8.0)
        .child(
            el().key("remote-delete-confirm")
                .role("button")
                .label("Delete Permanently")
                .focusable(true)
                .h(26.0)
                .px(10.0)
                .center()
                .radius(5.0)
                .fill(p.btn_danger_bg)
                .hover(p.btn_danger_hover)
                .press(p.btn_danger_press)
                .border_sides([hair, hair, hair, hair], p.error_border)
                .on_press(|s: &mut AppState, tx: &mut rune::Tx| {
                    s.confirm_remote_delete(tx);
                })
                .child(
                    text("[D] Delete Permanently")
                        .font(theme::FONT_META)
                        .color(p.btn_danger_text)
                        .a11y_hidden(),
                ),
        )
        .child(
            el().key("remote-delete-cancel")
                .role("button")
                .label("Cancel")
                .focusable(true)
                .h(26.0)
                .px(10.0)
                .center()
                .radius(5.0)
                .fill(p.preview_badge_bg)
                .hover(p.preview_badge_hover)
                .press(p.preview_badge_press)
                .border_sides([hair, hair, hair, hair], p.border)
                .on_press(|s: &mut AppState| {
                    s.cancel_remote_delete();
                })
                .child(
                    text("[Esc] Cancel")
                        .font(theme::FONT_META)
                        .color(p.text_secondary)
                        .a11y_hidden(),
                ),
        );

    row()
        .key("remote-delete-banner")
        .role("alert")
        .label(prompt_text.clone())
        .w_full()
        .h(theme::CONFLICT_BANNER_HEIGHT)
        .px(14.0)
        .center_y()
        .justify_between()
        .gap(12.0)
        .fill(p.error_bg)
        .border_sides([hair, 0.0, 0.0, 0.0], p.error_border)
        .child(
            row()
                .key("remote-delete-message")
                .grow(1.0)
                .min_w(0.0)
                .center_y()
                .gap(8.0)
                .child(theme::warning_icon(p.error_text))
                .child(
                    text(prompt_text)
                        .font(theme::FONT_LABEL)
                        .color(p.text_primary)
                        .truncate(),
                ),
        )
        .child(actions)
}

pub(super) fn connect_server_backdrop() -> El {
    el().key("connect-server-backdrop")
        .w_full()
        .h_full()
        .anchored_backdrop("ssh-trigger")
        .on_press(|s: &mut AppState, tx: &mut rune::Tx| {
            let _ = s.close_connect_server_popover(Some(tx));
        })
}

pub(super) fn connect_server_popover_card(
    p: &'static Palette,
    state: &AppState,
    popover: &ConnectServerPopoverState,
    hair: f32,
) -> El {
    let pane_target = match state.active {
        PaneSide::Left => "Left Pane",
        PaneSide::Right => "Right Pane",
    };

    let header = row()
        .key("connect-server-header")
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
                    text("Connect to Server")
                        .font(theme::FONT_TITLE)
                        .color(p.text_primary),
                )
                .child(text(pane_target).font(theme::FONT_META).color(p.text_muted)),
        )
        .child(
            text("[Return] Connect  [Esc]")
                .font(theme::FONT_META)
                .color(p.text_muted),
        );

    let input_border = if popover.error.is_some() {
        p.error_border
    } else {
        p.active_accent
    };

    let mut input_block = col()
        .key("connect-server-input-section")
        .w_full()
        .px(10.0)
        .py(8.0)
        .gap(5.0)
        .border_sides([0.0, 0.0, hair, 0.0], p.border_subtle)
        .child(
            row()
                .w_full()
                .h(28.0)
                .px(8.0)
                .gap(6.0)
                .center_y()
                .radius(5.0)
                .fill(p.pane_bg)
                .border(1.0, input_border)
                .child(
                    text("ssh://")
                        .font(theme::FONT_META)
                        .color(p.text_muted)
                        .a11y_hidden(),
                )
                .child(
                    text_input(&state.connect_server_edit, theme::FONT_LABEL)
                        .key(CONNECT_SERVER_INPUT_KEY)
                        .label("SSH host or ssh:// URI")
                        .single_line()
                        .placeholder("Filter hosts or enter user@host/path", p.text_muted)
                        .color(p.text_primary)
                        .caret(p.active_accent, p.row_selected_active.alpha(0.45))
                        .grow(1.0)
                        .min_w(0.0)
                        .on_edit(|s: &mut AppState| &mut s.connect_server_edit)
                        .on_input_change(|s: &mut AppState, _| {
                            s.on_connect_server_input_changed();
                        })
                        .on_submit(|s: &mut AppState, tx| {
                            let _ = s.submit_connect_server(tx);
                        })
                        .on_input_key(|s: &mut AppState, ev, tx| {
                            s.handle_connect_server_key(ev, tx)
                        }),
                ),
        );

    if let Some(error) = &popover.error {
        input_block = input_block.child(
            text(error.as_str())
                .key("connect-server-error")
                .font(theme::FONT_META)
                .color(p.error_text),
        );
    }

    let active_targets = state.active_ssh_targets();
    let filtered_hosts = state.connect_server_filtered_hosts();

    let active_height = if active_targets.is_empty() {
        0.0
    } else {
        #[expect(
            clippy::cast_precision_loss,
            reason = "active SSH target count is tiny (at most 2 panes)"
        )]
        {
            28.0 + (active_targets.len() as f32) * 32.0 + 10.0
        }
    };
    let hosts_height = if popover.loading || filtered_hosts.is_empty() {
        56.0
    } else {
        let rows_h: f32 = filtered_hosts
            .iter()
            .map(|h| if h.subtitle().is_empty() { 30.0 } else { 38.0 })
            .sum();
        26.0 + rows_h + 20.0
    };
    let list_height = (active_height + hosts_height).min(340.0);

    let mut list = col()
        .key("connect-server-scroll")
        .w_full()
        .h(list_height)
        .shrink()
        .min_h(0.0)
        .py(6.0)
        .gap(2.0)
        .scroll(ScrollSpec::default());

    if !active_targets.is_empty() {
        list = list.child(popover_section_label(p, "ACTIVE CONNECTIONS"));
        for (idx, target) in active_targets.iter().enumerate() {
            let label = target.display_label();
            let target_for_disconnect = target.clone();
            let active_row = row()
                .key(format!("ssh-active-{idx}"))
                .w_full()
                .h(30.0)
                .px(10.0)
                .gap(8.0)
                .center_y()
                .justify_between()
                .radius(5.0)
                .fill(p.pane_bg.alpha(0.55))
                .child(
                    row()
                        .grow(1.0)
                        .min_w(0.0)
                        .center_y()
                        .gap(8.0)
                        .child(
                            el().size(6.0, 6.0)
                                .radius(3.0)
                                .fill(p.active_accent)
                                .a11y_hidden(),
                        )
                        .child(
                            text(label.as_str())
                                .font(theme::FONT_LABEL)
                                .color(p.text_primary)
                                .truncate(),
                        ),
                )
                .child(
                    el().key(format!("ssh-disconnect-{idx}"))
                        .role("button")
                        .label(format!("Disconnect {label}"))
                        .focusable(true)
                        .h(22.0)
                        .px(8.0)
                        .center()
                        .radius(4.0)
                        .fill(p.preview_badge_bg)
                        .hover(p.preview_badge_hover)
                        .press(p.preview_badge_press)
                        .border_sides([hair, hair, hair, hair], p.border)
                        .on_press(move |s: &mut AppState, tx: &mut rune::Tx| {
                            let _ = s.disconnect_ssh_target(&target_for_disconnect, tx);
                        })
                        .child(
                            text("Disconnect")
                                .font(theme::FONT_META)
                                .color(p.text_secondary)
                                .a11y_hidden(),
                        ),
                );
            list = list.child(el().w_full().px(6.0).child(active_row));
        }
        list = list.child(
            el().w_full()
                .px(12.0)
                .py(4.0)
                .child(el().w_full().h(hair).fill(p.border_subtle))
                .a11y_hidden(),
        );
    }

    list = list.child(popover_section_label(p, "SSH CONFIG HOSTS"));

    if popover.loading {
        list = list.child(popover_empty_row(
            p,
            "connect-server-loading",
            "Loading ~/.ssh/config…",
        ));
    } else if filtered_hosts.is_empty() {
        let query = state.connect_server_edit.text.trim();
        if query.is_empty() {
            list = list.child(popover_empty_row(
                p,
                "connect-server-empty",
                "No hosts in ~/.ssh/config — type host or ssh:// URI",
            ));
        } else {
            list = list.child(
                row()
                    .key("connect-server-custom-hint")
                    .w_full()
                    .px(14.0)
                    .py(8.0)
                    .child(
                        text(format!("Press Return to connect to \"{query}\""))
                            .font(theme::FONT_META)
                            .color(p.text_secondary)
                            .truncate(),
                    ),
            );
        }
    } else {
        for (idx, host) in filtered_hosts.iter().enumerate() {
            let is_selected = popover.selected == idx;
            let is_connected = active_targets
                .iter()
                .any(|t| t.host == host.alias && t.user.is_none() && t.port.is_none());
            let subtitle = host.subtitle();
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
            let alias = host.alias.clone();
            let row_h = if subtitle.is_empty() { 28.0 } else { 36.0 };

            let mut label_col = col().grow(1.0).min_w(0.0).gap(1.0).child(
                text(host.alias.as_str())
                    .font(theme::FONT_LABEL)
                    .color(title_color)
                    .truncate(),
            );
            if !subtitle.is_empty() {
                label_col = label_col.child(
                    text(subtitle)
                        .font(theme::FONT_META)
                        .color(sub_color)
                        .truncate(),
                );
            }

            let mut host_row = row()
                .key(format!("ssh-host-{idx}"))
                .role("button")
                .label(format!("Connect to {}", host.alias))
                .w_full()
                .h(row_h)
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
                    let _ = s.activate_connect_server_host(&alias, tx);
                })
                .child(label_col);

            if is_connected {
                host_row = host_row.child(
                    text("Connected")
                        .font(theme::FONT_META)
                        .color(if is_selected {
                            p.text_on_accent
                        } else {
                            p.active_accent
                        })
                        .a11y_hidden(),
                );
            }

            list = list.child(el().w_full().px(6.0).child(host_row));
        }
    }

    col()
        .key("connect-server-popover")
        .role("dialog")
        .label("Connect to Server")
        .w(380.0)
        .max_h(460.0)
        .radius(8.0)
        .fill(p.toolbar_bg)
        .border(1.0, p.border)
        .shadow(12.0, 28.0, Color::srgb(0x000000).alpha(0.45))
        .anchored_fit("ssh-trigger", Side::Bottom, Align::End, 6.0)
        .child(header)
        .child(input_block)
        .child(list)
}
