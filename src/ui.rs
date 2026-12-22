//! Dark dual-pane workspace UI aligned with `design/mock.jpg`.

use std::fmt::Write as _;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Instant;

use rune::{
    Align, Color, Cx, DragOutcome, DragPayload, El, GrowthSpec, Key, Mods, PayloadDragOutcome,
    PayloadHover, PlayerState, PointerPress, ScrollPos, ScrollSpec, Side, SurfaceFit, col, el,
    rich, row, text, text_input,
};
use rune_kit_core::ansi_log::LogView;
use rune_kit_core::diff::{DiffMode, DiffView};
use rune_kit_core::{ControlSize, Kit, Markdown, MarkdownStyle, MissingImage, Slider, mermaid};

use crate::app::{
    AppState, BookmarksPopoverState, ConflictPrompt, DropTarget, FileDragPayload,
    MEDIA_SEEK_STEP_SECS, NEW_FOLDER_INPUT_KEY, NewFolderMeta, PATH_JUMP_INPUT_KEY, PathJumpMeta,
    RENAME_INPUT_KEY, RenameMeta, TerminalPickerState,
};
use crate::fs::{self, DirEntry, EntryKind, SortColumn, SortSpec};
use crate::ops::{ConflictResolution, TransferKind};
use crate::pane::{PaneLoadState, PaneSide, ROW_HEIGHT};
use crate::preview::{
    self, AnsiLogPreviewMeta, ArchivePreview, DiffPreviewMeta, ImagePreview, ImageStatus,
    MarkdownPreview, MarkdownViewMode, MediaKind, MediaPreview, MermaidPreview, MermaidViewMode,
    MetadataPreview, PdfDocumentPreview, PdfPageStatus, PreviewContent, PreviewState, TextPreview,
};
use crate::terminal::TerminalPreference;
use crate::theme::{self, Palette};

/// Bottom status bar shortcut hint text in normal browsing mode.
pub const STATUS_SHORTCUT_HINTS: &str = "[Tab] Switch Pane  [Space] Quick Look  [F2] Rename  [F5] Copy  [F6] Move  [F7] New Folder  [F8 / ⌘⌫] Trash";

/// Bottom status bar shortcut hint text while inline direct path editing is active.
pub const PATH_JUMP_STATUS_HINTS: &str = "[Return] Go   [Esc] Cancel";

/// Bottom status bar shortcut hint text while an in-app file drag is active.
pub const DRAG_STATUS_HINTS: &str = "[⌥] Copy   [⌘] Move   [Esc] Cancel";

/// Bottom status bar shortcut hint text while an external macOS file drag hovers over zeropane.
pub const EXTERNAL_DROP_STATUS_HINTS: &str = "[Esc] Cancel";

/// Root view for the zeropane window.
#[must_use]
pub fn view(state: &AppState, cx: &mut Cx<AppState>) -> El {
    let p = theme::dark_palette();
    let hair = (1.0 / cx.env().scale).max(0.5);
    let insets = cx.chrome_insets();

    let mut root = col()
        .key("zeropane-window")
        .role("window")
        .w_full()
        .h_full()
        .fill(p.pane_bg)
        .child(titlebar(p, state, insets, hair))
        .child(dual_panes(p, state, hair));

    if let Some(conflict) = &state.pending_conflict {
        root = root.child(conflict_banner(p, state, conflict, hair));
    }

    root = root.child(status_bar(p, state, hair));

    if let Some(popover) = &state.bookmarks_popover {
        root = root
            .child(bookmarks_backdrop())
            .child(bookmarks_popover_card(p, state, popover, hair));
    }

    if let Some(picker) = &state.terminal_picker {
        root = root
            .child(terminal_picker_backdrop())
            .child(terminal_picker_card(p, state, picker, hair));
    }

    root
}

fn titlebar(p: Palette, state: &AppState, insets: rune::ChromeInsets, hair: f32) -> El {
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

fn bookmarks_backdrop() -> El {
    el().key("bookmarks-backdrop")
        .w_full()
        .h_full()
        .anchored_backdrop("bookmarks-trigger")
        .on_press(|s: &mut AppState| {
            let _ = s.close_bookmarks_popover();
        })
}

fn bookmarks_popover_card(
    p: Palette,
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
        #[allow(clippy::cast_precision_loss)]
        {
            24.0 + (popover.quick_access.len() as f32) * 30.0
        }
    };
    let bm_height = if state.bookmarks.is_empty() {
        34.0
    } else {
        #[allow(clippy::cast_precision_loss)]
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

    if !popover.quick_access.is_empty() {
        list = list.child(popover_section_label(p, "QUICK ACCESS"));
        for (idx, item) in popover.quick_access.iter().enumerate() {
            let is_selected = popover.selected == idx;
            let digit_badge = (idx < 9).then(|| (idx + 1).to_string());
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
                badges = badges.child(popover_digit_badge(p, &digit, is_selected));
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
        list = list.child(
            row()
                .key("bookmarks-empty")
                .w_full()
                .px(14.0)
                .py(8.0)
                .child(
                    text("No bookmarks yet — press ⌘D to add current folder")
                        .font(theme::FONT_META)
                        .color(p.text_muted),
                ),
        );
    } else {
        let qa_len = popover.quick_access.len();
        for (bm_idx, path) in state.bookmarks.iter().enumerate() {
            let combined_idx = qa_len + bm_idx;
            let is_selected = popover.selected == combined_idx;
            let digit_badge = (combined_idx < 9).then(|| (combined_idx + 1).to_string());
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
                                    text(title)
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
                jump_btn = jump_btn.child(popover_digit_badge(p, &digit, is_selected));
            }

            let remove_btn = el()
                .key(format!("bookmarks-remove-{bm_idx}"))
                .role("button")
                .label(format!("Remove bookmark {}", fs::dir_title(path)))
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
    let footer = el()
        .key("bookmarks-popover-footer")
        .w_full()
        .px(6.0)
        .py(6.0)
        .border_sides([hair, 0.0, 0.0, 0.0], p.border_subtle)
        .child(
            row()
                .key("bookmarks-toggle-current")
                .role("button")
                .label(toggle_label)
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
                .on_press(|s: &mut AppState, tx: &mut rune::Tx| {
                    let _ = s.toggle_bookmark_active(tx);
                })
                .child(
                    row()
                        .center_y()
                        .gap(6.0)
                        .child(theme::bookmark_icon(p.active_accent, is_bookmarked))
                        .child(
                            text(toggle_label)
                                .font(theme::FONT_META)
                                .color(p.text_primary),
                        ),
                )
                .child(
                    text("⌘D")
                        .font(theme::FONT_META)
                        .color(p.text_muted)
                        .a11y_hidden(),
                ),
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

fn terminal_picker_backdrop() -> El {
    el().key("terminal-picker-backdrop")
        .w_full()
        .h_full()
        .anchored_backdrop("titlebar")
        .on_press(|s: &mut AppState| {
            let _ = s.close_terminal_picker();
        })
}

fn terminal_picker_card(
    p: Palette,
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
        list = list.child(
            row()
                .key("terminal-picker-loading")
                .w_full()
                .px(14.0)
                .py(8.0)
                .child(
                    text("Scanning installed terminals…")
                        .font(theme::FONT_META)
                        .color(p.text_muted),
                ),
        );
    } else if picker.items.is_empty() {
        list = list.child(
            row()
                .key("terminal-picker-empty")
                .w_full()
                .px(14.0)
                .py(8.0)
                .child(
                    text("No terminals found")
                        .font(theme::FONT_META)
                        .color(p.text_muted),
                ),
        );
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

    let footer = el()
        .key("terminal-picker-footer")
        .w_full()
        .px(6.0)
        .py(6.0)
        .border_sides([hair, 0.0, 0.0, 0.0], p.border_subtle)
        .child(
            row()
                .key("terminal-picker-choose-other")
                .role("button")
                .label("Choose Other Application")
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
                .on_press(|s: &mut AppState, tx: &mut rune::Tx| {
                    s.choose_custom_terminal_app(tx);
                })
                .child(
                    text("Choose Other…")
                        .font(theme::FONT_META)
                        .color(p.text_primary),
                )
                .child(
                    text(".app")
                        .font(theme::FONT_META)
                        .color(p.text_muted)
                        .a11y_hidden(),
                ),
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

fn popover_section_label(p: Palette, label: &'static str) -> El {
    row().w_full().px(14.0).pt(4.0).pb(2.0).child(
        text(label)
            .font(theme::FONT_HEADER)
            .color(p.text_muted)
            .a11y_hidden(),
    )
}

fn popover_digit_badge(p: Palette, digit: &str, is_selected: bool) -> El {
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

fn pane_path_jump(p: Palette, state: &AppState, jump: &PathJumpMeta) -> El {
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
        .child(theme::folder_icon(p.icon_folder))
        .child(
            text_input(&state.path_jump_edit, theme::FONT_LABEL)
                .key(PATH_JUMP_INPUT_KEY)
                .label("Go to folder path")
                .single_line()
                .select_all_on_focus(true)
                .placeholder("Enter path (e.g. ~/Projects or /tmp)", p.text_muted)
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

fn dual_panes(p: Palette, state: &AppState, hair: f32) -> El {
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

fn pane_shell(p: Palette, state: &AppState, side: PaneSide, hair: f32) -> El {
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
        .on_press(move |s: &mut AppState| s.set_active_pane(side))
        .child(pane_header(p, state, side, hair))
        .child(pane_body(p, state, side, is_active, hair))
}

fn preview_pane_shell(
    p: Palette,
    state: &AppState,
    preview: &PreviewState,
    side: PaneSide,
    hair: f32,
) -> El {
    col()
        .key(side.key_prefix())
        .role("region")
        .label(format!("Quick Look: {}", preview.entry_name))
        .grow(1.0)
        .min_w(0.0)
        .min_h(0.0)
        .h_full()
        .clip_rounded(0.0)
        .fill(p.preview_bg)
        .child(preview_header(p, preview, state.preview_wrap, hair))
        .child(preview_body(p, state, preview, hair))
}

fn preview_header(p: Palette, preview: &PreviewState, preview_wrap: bool, hair: f32) -> El {
    let icon = match preview.entry_kind {
        EntryKind::Parent | EntryKind::Directory => theme::folder_icon(p.icon_folder),
        EntryKind::AppBundle => theme::app_icon(p.icon_app),
        EntryKind::File => theme::file_icon(p.icon_file),
    };
    let title = format!("Quick Look: {}", preview.entry_name);
    let subtitle = preview.subtitle();
    let md_mode = match &preview.content {
        PreviewContent::Markdown(md) => Some(md.mode),
        _ => None,
    };
    let mermaid_mode = match &preview.content {
        PreviewContent::Mermaid(mmd) => Some(mmd.mode),
        _ => None,
    };
    let diff_mode = match &preview.content {
        PreviewContent::Diff(diff) => Some(diff.mode),
        _ => None,
    };
    let show_wrap = matches!(
        preview.content,
        PreviewContent::Text(_) | PreviewContent::Diff(_) | PreviewContent::AnsiLog(_)
    ) || md_mode == Some(MarkdownViewMode::Source)
        || mermaid_mode == Some(MermaidViewMode::Source);

    let mut actions = row().key("quick-look-actions").center_y().gap(8.0);
    if let Some(mode) = md_mode {
        let is_source = mode == MarkdownViewMode::Source;
        let mode_border = if is_source { p.active_accent } else { p.border };
        let mode_fill = if is_source {
            p.preview_badge_hover
        } else {
            p.preview_badge_bg
        };
        let mode_text_color = if is_source {
            p.text_primary
        } else {
            p.text_secondary
        };
        let mode_label = if is_source {
            "Raw Markdown Source: On (switch to Rendered)"
        } else {
            "Raw Markdown Source: Off (switch to Source)"
        };
        actions = actions.child(
            el().key("quick-look-md-mode")
                .role("button")
                .label(mode_label)
                .checked(is_source)
                .focusable(true)
                .h(26.0)
                .px(10.0)
                .center()
                .radius(5.0)
                .fill(mode_fill)
                .hover(p.preview_badge_hover)
                .press(p.preview_badge_press)
                .border_sides([hair, hair, hair, hair], mode_border)
                .on_press(|s: &mut AppState, tx: &mut rune::Tx| {
                    s.toggle_markdown_view_mode(tx);
                })
                .child(
                    text("Source")
                        .font(theme::FONT_META)
                        .color(mode_text_color)
                        .a11y_hidden(),
                ),
        );
    }

    if let Some(mode) = mermaid_mode {
        let is_source = mode == MermaidViewMode::Source;
        let mode_border = if is_source { p.active_accent } else { p.border };
        let mode_fill = if is_source {
            p.preview_badge_hover
        } else {
            p.preview_badge_bg
        };
        let mode_text_color = if is_source {
            p.text_primary
        } else {
            p.text_secondary
        };
        let mode_label = if is_source {
            "Raw Mermaid Source: On (switch to Rendered)"
        } else {
            "Raw Mermaid Source: Off (switch to Source)"
        };
        actions = actions.child(
            el().key("quick-look-mermaid-mode")
                .role("button")
                .label(mode_label)
                .checked(is_source)
                .focusable(true)
                .h(26.0)
                .px(10.0)
                .center()
                .radius(5.0)
                .fill(mode_fill)
                .hover(p.preview_badge_hover)
                .press(p.preview_badge_press)
                .border_sides([hair, hair, hair, hair], mode_border)
                .on_press(|s: &mut AppState, tx: &mut rune::Tx| {
                    s.toggle_mermaid_view_mode(tx);
                })
                .child(
                    text("Source")
                        .font(theme::FONT_META)
                        .color(mode_text_color)
                        .a11y_hidden(),
                ),
        );
    }

    if let Some(mode) = diff_mode {
        let is_split = mode == DiffMode::Split;
        let mode_border = if is_split { p.active_accent } else { p.border };
        let mode_fill = if is_split {
            p.preview_badge_hover
        } else {
            p.preview_badge_bg
        };
        let mode_text_color = if is_split {
            p.text_primary
        } else {
            p.text_secondary
        };
        let mode_label = if is_split {
            "Split Diff Layout: On (switch to Unified)"
        } else {
            "Split Diff Layout: Off (switch to Split)"
        };
        actions = actions.child(
            el().key("quick-look-diff-mode")
                .role("button")
                .label(mode_label)
                .checked(is_split)
                .focusable(true)
                .h(26.0)
                .px(10.0)
                .center()
                .radius(5.0)
                .fill(mode_fill)
                .hover(p.preview_badge_hover)
                .press(p.preview_badge_press)
                .border_sides([hair, hair, hair, hair], mode_border)
                .on_press(|s: &mut AppState, tx: &mut rune::Tx| {
                    s.toggle_diff_view_mode(tx);
                })
                .child(
                    text("Split")
                        .font(theme::FONT_META)
                        .color(mode_text_color)
                        .a11y_hidden(),
                ),
        );
    }

    if show_wrap {
        let wrap_border = if preview_wrap {
            p.active_accent
        } else {
            p.border
        };
        let wrap_fill = if preview_wrap {
            p.preview_badge_hover
        } else {
            p.preview_badge_bg
        };
        let wrap_text_color = if preview_wrap {
            p.text_primary
        } else {
            p.text_secondary
        };
        let wrap_caption = if preview_wrap {
            "Wrap: On"
        } else {
            "Wrap: Off"
        };
        let wrap_label = if preview_wrap {
            "Line Wrap: On (Option+Z)"
        } else {
            "Line Wrap: Off (Option+Z)"
        };
        actions = actions.child(
            el().key("quick-look-wrap")
                .role("button")
                .label(wrap_label)
                .checked(preview_wrap)
                .focusable(true)
                .h(26.0)
                .px(10.0)
                .center()
                .radius(5.0)
                .fill(wrap_fill)
                .hover(p.preview_badge_hover)
                .press(p.preview_badge_press)
                .border_sides([hair, hair, hair, hair], wrap_border)
                .on_press(|s: &mut AppState, tx: &mut rune::Tx| {
                    s.toggle_preview_wrap(tx);
                })
                .child(
                    text(wrap_caption)
                        .font(theme::FONT_META)
                        .color(wrap_text_color)
                        .a11y_hidden(),
                ),
        );
    }

    actions = actions.child(
        el().key("quick-look-close")
            .role("button")
            .label("Close Preview")
            .focusable(true)
            .h(26.0)
            .px(10.0)
            .center()
            .radius(5.0)
            .fill(p.preview_badge_bg)
            .hover(p.preview_badge_hover)
            .press(p.preview_badge_press)
            .border_sides([hair, hair, hair, hair], p.border)
            .on_press(|s: &mut AppState, tx: &mut rune::Tx| {
                s.close_preview(tx);
            })
            .child(
                text("[Space] Close Preview")
                    .font(theme::FONT_META)
                    .color(p.text_secondary)
                    .a11y_hidden(),
            ),
    );

    row()
        .key("quick-look-header")
        .w_full()
        .h(theme::PREVIEW_HEADER_HEIGHT)
        .px(16.0)
        .center_y()
        .justify_between()
        .gap(12.0)
        .fill(p.preview_header_bg)
        .border_sides([0.0, 0.0, hair, 0.0], p.border_subtle)
        .child(
            row()
                .key("quick-look-identity")
                .grow(1.0)
                .min_w(0.0)
                .center_y()
                .gap(10.0)
                .child(icon)
                .child(
                    col()
                        .grow(1.0)
                        .min_w(0.0)
                        .gap(2.0)
                        .child(
                            text(title)
                                .key("quick-look-title")
                                .font(theme::FONT_PREVIEW_TITLE)
                                .color(p.text_primary)
                                .truncate(),
                        )
                        .child(
                            text(subtitle)
                                .key("quick-look-subtitle")
                                .font(theme::FONT_META)
                                .color(p.text_secondary)
                                .truncate(),
                        ),
                ),
        )
        .child(actions)
}

fn preview_body(p: Palette, state: &AppState, preview: &PreviewState, hair: f32) -> El {
    let preview_wrap = state.preview_wrap;
    match &preview.content {
        PreviewContent::Loading => {
            preview_status_placeholder(p, "quick-look-loading", "Loading preview…")
        }
        PreviewContent::Empty => {
            preview_status_placeholder(p, "quick-look-empty", "No item selected to preview")
        }
        PreviewContent::Error(message) => preview_error_body(p, message),
        PreviewContent::Text(text_preview) => {
            preview_text_body(p, preview, text_preview, preview_wrap, hair)
        }
        PreviewContent::Markdown(md_preview) => {
            preview_markdown_body(p, preview, md_preview, preview_wrap, hair)
        }
        PreviewContent::Mermaid(mmd_preview) => {
            preview_mermaid_body(p, preview, mmd_preview, preview_wrap, hair)
        }
        PreviewContent::Diff(diff_meta) => preview_diff_body(p, state, preview, *diff_meta, hair),
        PreviewContent::AnsiLog(log_meta) => {
            preview_ansi_log_body(p, state, preview, *log_meta, preview_wrap, hair)
        }
        PreviewContent::Image(img_preview) => preview_image_body(p, preview, img_preview, hair),
        PreviewContent::Pdf(pdf_preview) => preview_pdf_body(p, preview, pdf_preview, hair),
        PreviewContent::Media(media) => preview_media_body(p, preview, media, hair),
        PreviewContent::Archive(archive) => preview_archive_body(p, preview, archive, hair),
        PreviewContent::Metadata(meta) => preview_metadata_body(p, preview, meta, None, hair),
    }
}

fn preview_status_placeholder(p: Palette, key: &'static str, label: &'static str) -> El {
    col()
        .key(key)
        .role("status")
        .label(label)
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .center()
        .child(
            text(label)
                .font(theme::FONT_META)
                .color(p.text_muted)
                .a11y_hidden(),
        )
}

fn preview_error_body(p: Palette, message: &str) -> El {
    col()
        .key("quick-look-error")
        .role("alert")
        .label(message)
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .px(20.0)
        .py(20.0)
        .center()
        .child(
            col()
                .max_w(420.0)
                .px(16.0)
                .py(16.0)
                .gap(8.0)
                .radius(8.0)
                .fill(p.error_bg)
                .border_sides([1.0, 1.0, 1.0, 1.0], p.error_border)
                .child(
                    text("Unable to preview item")
                        .font(theme::FONT_LABEL)
                        .color(p.error_text),
                )
                .child(
                    text(message)
                        .font(theme::FONT_META)
                        .color(p.text_secondary)
                        .wrap(),
                ),
        )
}

fn preview_text_body(
    p: Palette,
    preview: &PreviewState,
    text_preview: &TextPreview,
    preview_wrap: bool,
    hair: f32,
) -> El {
    let line_count = text_preview.lines.len();
    let revision = preview.revision;

    let mut container = col()
        .key("quick-look-text-body")
        .w_full()
        .grow(1.0)
        .min_h(0.0);

    if text_preview.truncated {
        let shown = fs::format_bytes(text_preview.shown_bytes as u64);
        let total = fs::format_bytes(text_preview.total_bytes);
        container = container.child(
            row()
                .key("quick-look-truncated")
                .role("status")
                .w_full()
                .px(16.0)
                .py(6.0)
                .fill(p.preview_banner_bg)
                .border_sides([0.0, 0.0, hair, 0.0], p.border_subtle)
                .child(
                    text(format!(
                        "Showing first {shown} of {total} (truncated for fast preview)"
                    ))
                    .font(theme::FONT_META)
                    .color(p.preview_banner_text)
                    .truncate(),
                ),
        );
    }

    let mut list = col().growth(GrowthSpec::default());
    if preview_wrap {
        list = list.w_full();
    }
    let list = list.virtual_rows_version(revision).virtual_rows_key_with(
        line_count,
        theme::CODE_LINE_HEIGHT,
        move |_: &AppState, index: usize, emit: &mut dyn FnMut(&str)| {
            let mut buf = StackKey::new();
            let _ = write!(&mut buf, "ql-{index}");
            emit(buf.as_str());
        },
        move |s: &AppState, index: usize| {
            let tp = match s.preview.as_ref().map(|pr| &pr.content) {
                Some(PreviewContent::Text(tp)) => tp,
                Some(PreviewContent::Markdown(md)) => match md.source_cache.as_ref() {
                    Some(tp) => tp,
                    None => return el().h(theme::CODE_LINE_HEIGHT),
                },
                Some(PreviewContent::Mermaid(mmd)) => match mmd.source_cache.as_ref() {
                    Some(tp) => tp,
                    None => return el().h(theme::CODE_LINE_HEIGHT),
                },
                _ => return el().h(theme::CODE_LINE_HEIGHT),
            };
            let Some(line) = tp.lines.get(index) else {
                return el().h(theme::CODE_LINE_HEIGHT);
            };
            if line.text.is_empty() {
                return el().w_full().h(theme::CODE_LINE_HEIGHT);
            }
            let base_el = if line.spans.is_empty() {
                text(line.text.as_str())
                    .font(theme::FONT_CODE)
                    .color(p.code_text)
            } else {
                rich(line.text.as_str(), line.spans.clone())
                    .font(theme::FONT_CODE)
                    .color(p.code_text)
            };
            if s.preview_wrap {
                row()
                    .w_full()
                    .min_h(theme::CODE_LINE_HEIGHT)
                    .child(base_el.w_full().min_w(0.0).wrap_anywhere())
            } else {
                row()
                    .h(theme::CODE_LINE_HEIGHT)
                    .center_y()
                    .child(base_el.nowrap())
            }
        },
    );

    let mut viewport = col()
        .key(preview.scroll_key())
        .role("document")
        .label(format!("Code preview of {}", preview.entry_name))
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .px(16.0)
        .py(12.0);
    viewport = if preview_wrap {
        viewport.scroll(ScrollSpec::default())
    } else {
        viewport.scroll_xy()
    };

    container.child(viewport.child(list))
}

fn zeropane_markdown_style(p: Palette) -> MarkdownStyle {
    MarkdownStyle::neutral(true)
        .text(p.text_primary)
        .muted(p.text_secondary)
        .link(p.active_accent)
        .link_hover(p.icon_folder)
        .inline_code_bg(p.preview_badge_bg)
        .inline_code_text(p.code_text)
        .code_block(p.preview_card_bg, p.border)
        .code_block_text(p.code_text)
        .code_block_font(theme::FONT_CODE)
        .body_font(theme::FONT_BODY)
        .quote(p.active_accent.alpha(0.65), 2.5, 12.0, p.text_secondary)
        .rule(p.border)
        .strong_weight(650.0)
        .paragraph_margin(0.0, 10.0)
        .image_margin(12.0, 12.0)
        .code_margin(10.0, 14.0)
        // Disable rune-mermaid's hover glow overlay so hovering nodes never obscures or shifts
        // scaled diagram labels and mouse movement over diagrams avoids extra repaints.
        .diagram_hover(Color::TRANSPARENT, false)
}

fn preview_markdown_body(
    p: Palette,
    preview: &PreviewState,
    md: &MarkdownPreview,
    preview_wrap: bool,
    hair: f32,
) -> El {
    if md.mode == MarkdownViewMode::Source
        && let Some(source_tp) = md.source_cache.as_ref()
    {
        return preview_text_body(p, preview, source_tp, preview_wrap, hair);
    }

    let mut container = col()
        .key("quick-look-markdown-body")
        .w_full()
        .grow(1.0)
        .min_h(0.0);

    if md.truncated {
        let shown = fs::format_bytes(md.shown_bytes as u64);
        let total = fs::format_bytes(md.total_bytes);
        container = container.child(
            row()
                .key("quick-look-truncated")
                .role("status")
                .w_full()
                .px(16.0)
                .py(6.0)
                .fill(p.preview_banner_bg)
                .border_sides([0.0, 0.0, hair, 0.0], p.border_subtle)
                .child(
                    text(format!(
                        "Showing first {shown} of {total} (truncated for fast preview)"
                    ))
                    .font(theme::FONT_META)
                    .color(p.preview_banner_text)
                    .truncate(),
                ),
        );
    }

    let images = md.images.clone();
    let style = zeropane_markdown_style(p);
    let doc = Markdown::from_shared(Arc::clone(&md.source))
        .key("quick-look-markdown-doc")
        .scroll_wide(true)
        .wrap_anywhere(true)
        .tasks_read_only()
        .missing_image(MissingImage::AltText)
        .images(move |src| {
            images
                .iter()
                .find(|(raw, _)| raw == src)
                .map(|(_, img)| img.clone())
        })
        .on_link_tx(|s: &mut AppState, url: &str, tx: &mut rune::Tx| {
            let _ = s.open_markdown_link(url, tx);
        })
        .render(&style);

    let viewport = col()
        .key(preview.scroll_key())
        .role("document")
        .label(format!("Markdown preview of {}", preview.entry_name))
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .px(20.0)
        .py(16.0)
        .scroll(ScrollSpec::default())
        .child(doc);

    container.child(viewport)
}

fn preview_truncated_banner(p: Palette, shown_bytes: usize, total_bytes: u64, hair: f32) -> El {
    let shown = fs::format_bytes(shown_bytes as u64);
    let total = fs::format_bytes(total_bytes);
    row()
        .key("quick-look-truncated")
        .role("status")
        .w_full()
        .px(16.0)
        .py(6.0)
        .fill(p.preview_banner_bg)
        .border_sides([0.0, 0.0, hair, 0.0], p.border_subtle)
        .child(
            text(format!(
                "Showing first {shown} of {total} (truncated for fast preview)"
            ))
            .font(theme::FONT_META)
            .color(p.preview_banner_text)
            .truncate(),
        )
}

fn preview_mermaid_body(
    p: Palette,
    preview: &PreviewState,
    mmd: &MermaidPreview,
    preview_wrap: bool,
    hair: f32,
) -> El {
    if mmd.mode == MermaidViewMode::Source
        && let Some(source_tp) = mmd.source_cache.as_ref()
    {
        return preview_text_body(p, preview, source_tp, preview_wrap, hair);
    }

    let mut container = col()
        .key("quick-look-mermaid-body")
        .w_full()
        .min_w(0.0)
        .grow(1.0)
        .min_h(0.0)
        .clip_rounded(0.0);

    if mmd.truncated {
        container = container.child(preview_truncated_banner(
            p,
            mmd.shown_bytes,
            mmd.total_bytes,
            hair,
        ));
    }

    // Fit typical diagrams inside a half-window preview pane while allowing smooth horizontal
    // and vertical scrolling for very wide flowcharts without overflowing into the opposite pane.
    let style = zeropane_markdown_style(p)
        .diagram_max_width(520.0)
        .diagram_min_scale(0.5);
    match mermaid::try_drawing(&mmd.source, &style, 520.0) {
        Ok(drawing) => {
            let card_w = drawing.size[0] + 32.0;
            let card = col()
                .key("quick-look-mermaid-card")
                .w(card_w)
                .min_w(card_w)
                .padding(16.0)
                .items_center()
                .radius(6.0)
                .fill(drawing.surface)
                .border_sides([hair, hair, hair, hair], drawing.surface_border)
                .child(drawing.el);
            let viewport = col()
                .key(preview.scroll_key())
                .role("document")
                .label(format!("Mermaid diagram preview of {}", preview.entry_name))
                .w_full()
                .min_w(0.0)
                .grow(1.0)
                .min_h(0.0)
                .px(20.0)
                .py(16.0)
                .scroll_xy()
                .child(card);
            container.child(viewport)
        }
        Err(err) => {
            container = container.child(
                row()
                    .key("quick-look-mermaid-error")
                    .role("status")
                    .w_full()
                    .px(16.0)
                    .py(6.0)
                    .fill(p.conflict_bg)
                    .border_sides([0.0, 0.0, hair, 0.0], p.conflict_border)
                    .child(
                        text(format!("Could not render Mermaid diagram: {err}"))
                            .font(theme::FONT_META)
                            .color(p.conflict_accent)
                            .truncate(),
                    ),
            );
            let viewport = col()
                .key(preview.scroll_key())
                .role("document")
                .label(format!("Mermaid source fallback of {}", preview.entry_name))
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .px(16.0)
                .py(12.0)
                .scroll(ScrollSpec::default())
                .child(
                    text(mmd.source.as_ref())
                        .font(theme::FONT_CODE)
                        .color(p.code_text)
                        .w_full()
                        .min_w(0.0)
                        .wrap_anywhere(),
                );
            container.child(viewport)
        }
    }
}

fn preview_diff_body(
    p: Palette,
    state: &AppState,
    preview: &PreviewState,
    diff_meta: DiffPreviewMeta,
    hair: f32,
) -> El {
    let mut container = col()
        .key("quick-look-diff-body")
        .w_full()
        .grow(1.0)
        .min_h(0.0);

    if diff_meta.truncated {
        container = container.child(preview_truncated_banner(
            p,
            diff_meta.shown_bytes,
            diff_meta.total_bytes,
            hair,
        ));
    }

    let kit = Kit::neutral(true);
    let diff_el = DiffView::new(
        |s: &AppState| &s.diff_preview_state,
        |s: &mut AppState| &mut s.diff_preview_state,
    )
    .key(preview.scroll_key())
    .build(state, &kit);

    container.child(col().w_full().grow(1.0).min_h(0.0).child(diff_el))
}

fn preview_ansi_log_body(
    p: Palette,
    state: &AppState,
    preview: &PreviewState,
    log_meta: AnsiLogPreviewMeta,
    preview_wrap: bool,
    hair: f32,
) -> El {
    let mut container = col()
        .key("quick-look-ansi-log-body")
        .w_full()
        .grow(1.0)
        .min_h(0.0);

    if log_meta.truncated {
        container = container.child(preview_truncated_banner(
            p,
            log_meta.shown_bytes,
            log_meta.total_bytes,
            hair,
        ));
    }

    let kit = Kit::neutral(true);
    let log_el = LogView::new(|s: &AppState| &s.ansi_log_state)
        .style(theme::FONT_CODE)
        .wrap(preview_wrap)
        .wrap_anywhere(preview_wrap)
        .line_numbers(true)
        .plain()
        .pad_x(16.0)
        .pad_y(12.0)
        .label(format!("ANSI log preview of {}", preview.entry_name))
        .build(state, &kit);

    container.child(col().w_full().grow(1.0).min_h(0.0).child(log_el))
}

fn preview_image_body(
    p: Palette,
    preview: &PreviewState,
    img_preview: &ImagePreview,
    hair: f32,
) -> El {
    match &img_preview.status {
        ImageStatus::Error(err) => preview_metadata_body(
            p,
            preview,
            &img_preview.fallback_meta,
            Some(format!("Unable to decode image: {err}")),
            hair,
        ),
        ImageStatus::Pending => {
            preview_status_placeholder(p, "quick-look-image-loading", "Decoding image…")
        }
        ImageStatus::Ready([width, height]) => col()
            .key("quick-look-image-body")
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .px(20.0)
            .py(20.0)
            .center()
            .gap(12.0)
            .child(
                el().key("quick-look-image-canvas")
                    .role("img")
                    .label(format!("{} ({width} × {height} px)", preview.entry_name))
                    .w_full()
                    .grow(1.0)
                    .min_h(0.0)
                    .radius(6.0)
                    .clip_rounded(6.0)
                    .pixels_fit(img_preview.image.pixels(), SurfaceFit::Fit),
            )
            .child(
                text(format!("{width} × {height} px"))
                    .key("quick-look-image-dims")
                    .font(theme::FONT_META)
                    .color(p.text_muted),
            ),
    }
}

fn preview_pdf_body(p: Palette, preview: &PreviewState, pdf: &PdfDocumentPreview, hair: f32) -> El {
    if let PdfPageStatus::Error(err) = &pdf.status {
        return preview_metadata_body(
            p,
            preview,
            &pdf.fallback_meta,
            Some(format!("Unable to render PDF page: {err}")),
            hair,
        );
    }

    let page_num = preview::format_thousands((pdf.page_index + 1) as u64);
    let page_total = preview::format_thousands(pdf.page_count as u64);

    let stage = match (&pdf.status, pdf.image.as_ref()) {
        (PdfPageStatus::Ready([width, height]), Some(img)) => col()
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .px(20.0)
            .py(16.0)
            .center()
            .child(
                el().key("quick-look-pdf-canvas")
                    .role("img")
                    .label(format!(
                        "{} — Page {page_num} of {page_total} ({width} × {height} px)",
                        preview.entry_name
                    ))
                    .w_full()
                    .grow(1.0)
                    .min_h(0.0)
                    .radius(4.0)
                    .clip_rounded(4.0)
                    .pixels_fit(img.pixels(), SurfaceFit::Fit),
            ),
        _ => preview_status_placeholder(p, "quick-look-pdf-loading", "Rendering page…"),
    };

    let mut container = col()
        .key("quick-look-pdf-body")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .child(stage);

    if pdf.page_count > 1 {
        let can_prev = pdf.page_index > 0;
        let can_next = pdf.page_index + 1 < pdf.page_count;

        let mut prev_btn = el()
            .key("quick-look-pdf-prev")
            .role("button")
            .label("Previous PDF page (Left Arrow)")
            .focusable(can_prev)
            .h(26.0)
            .px(10.0)
            .center()
            .radius(5.0)
            .fill(p.preview_badge_bg)
            .border_sides([hair, hair, hair, hair], p.border)
            .child(
                text("◀ Prev")
                    .font(theme::FONT_META)
                    .color(if can_prev {
                        p.text_primary
                    } else {
                        p.text_muted
                    })
                    .a11y_hidden(),
            );
        if can_prev {
            prev_btn = prev_btn
                .hover(p.preview_badge_hover)
                .press(p.preview_badge_press)
                .on_press(|s: &mut AppState, tx: &mut rune::Tx| {
                    let _ = s.pdf_prev_page(tx);
                });
        }

        let mut next_btn = el()
            .key("quick-look-pdf-next")
            .role("button")
            .label("Next PDF page (Right Arrow)")
            .focusable(can_next)
            .h(26.0)
            .px(10.0)
            .center()
            .radius(5.0)
            .fill(p.preview_badge_bg)
            .border_sides([hair, hair, hair, hair], p.border)
            .child(
                text("Next ▶")
                    .font(theme::FONT_META)
                    .color(if can_next {
                        p.text_primary
                    } else {
                        p.text_muted
                    })
                    .a11y_hidden(),
            );
        if can_next {
            next_btn = next_btn
                .hover(p.preview_badge_hover)
                .press(p.preview_badge_press)
                .on_press(|s: &mut AppState, tx: &mut rune::Tx| {
                    let _ = s.pdf_next_page(tx);
                });
        }

        let bar = row()
            .key("quick-look-pdf-pagination")
            .w_full()
            .px(16.0)
            .py(8.0)
            .center_y()
            .justify_between()
            .gap(12.0)
            .fill(p.pane_header_bg)
            .border_sides([hair, 0.0, 0.0, 0.0], p.border_subtle)
            .child(prev_btn)
            .child(
                text(format!("Page {page_num} / {page_total}  •  ← / →"))
                    .key("quick-look-pdf-page-indicator")
                    .role("status")
                    .font(theme::FONT_META)
                    .color(p.text_secondary),
            )
            .child(next_btn);

        container = container.child(bar);
    } else {
        container = container.child(
            row().w_full().pb(14.0).center().child(
                text("Page 1 / 1")
                    .key("quick-look-pdf-page-indicator")
                    .font(theme::FONT_META)
                    .color(p.text_muted),
            ),
        );
    }

    container
}

fn preview_media_body(p: Palette, preview: &PreviewState, media: &MediaPreview, hair: f32) -> El {
    let state = media.state();
    if let PlayerState::Failed(err) = state {
        return preview_metadata_body(
            p,
            preview,
            &media.fallback_meta,
            Some(format!("Unable to play media: {err}")),
            hair,
        );
    }

    let is_playing = media.is_playing();
    let is_ended = matches!(state, PlayerState::Ended);
    let duration = media.effective_duration().unwrap_or(0.0);
    let shown_time = media.displayed_time();
    let can_seek = duration > 0.0;
    let has_sound = media.effective_has_sound();
    let is_muted = media.is_muted();

    let stage = match media.kind {
        MediaKind::Video => {
            let mut canvas = el()
                .key("quick-look-video-canvas")
                .role("button")
                .label(format!(
                    "{} — click to {} (Shift+Space)",
                    preview.entry_name,
                    if is_playing { "pause" } else { "play" }
                ))
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .radius(6.0)
                .clip_rounded(6.0)
                .fill(Color::srgb(0x101319))
                .on_press(|s: &mut AppState, tx: &mut rune::Tx| {
                    let _ = s.media_toggle_play(tx);
                });
            if let Some(player) = media.player.as_ref() {
                canvas = canvas.video(player, SurfaceFit::Fit);
            } else if let Some(poster) = media.scene_poster.as_ref() {
                canvas = canvas.pixels_fit(poster.pixels(), SurfaceFit::Fit);
            }

            col()
                .key("quick-look-video-stage")
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .px(20.0)
                .py(16.0)
                .center()
                .child(canvas)
        }
        MediaKind::Audio => {
            let status_text = match state {
                PlayerState::Loading => "Loading audio…",
                PlayerState::Playing => "Playing",
                PlayerState::Ended => "Playback finished",
                _ => "Paused — click Play or press ⇧Space",
            };
            let badge_fill = if is_playing {
                p.btn_primary_bg
            } else {
                p.preview_badge_bg
            };
            let card = col()
                .key("quick-look-audio-card")
                .role("group")
                .label(format!("Audio preview of {}", preview.entry_name))
                .w_full()
                .max_w(420.0)
                .px(24.0)
                .py(24.0)
                .gap(12.0)
                .items_center()
                .radius(10.0)
                .fill(p.preview_card_bg)
                .border_sides([hair, hair, hair, hair], p.border)
                .child(
                    el().key("quick-look-audio-emblem")
                        .size(56.0, 56.0)
                        .radius(28.0)
                        .center()
                        .fill(badge_fill)
                        .border_sides([hair, hair, hair, hair], p.active_accent)
                        .child(
                            text("♪")
                                .font(theme::FONT_PREVIEW_TITLE)
                                .color(p.text_primary)
                                .a11y_hidden(),
                        ),
                )
                .child(
                    text(preview.entry_name.as_str())
                        .key("quick-look-audio-title")
                        .font(theme::FONT_PREVIEW_TITLE)
                        .color(p.text_primary)
                        .max_w(372.0)
                        .truncate(),
                )
                .child(
                    text(preview.subtitle())
                        .key("quick-look-audio-meta")
                        .font(theme::FONT_META)
                        .color(p.text_secondary)
                        .max_w(372.0)
                        .truncate(),
                )
                .child(
                    text(status_text)
                        .key("quick-look-audio-status")
                        .role("status")
                        .font(theme::FONT_META)
                        .color(p.text_muted),
                );

            col()
                .key("quick-look-audio-stage")
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .px(20.0)
                .py(16.0)
                .center()
                .child(card)
        }
    };

    let kit = Kit::neutral(true);
    let shown_str = preview::format_media_duration(shown_time);
    let total_str = preview::format_media_duration(duration);
    let time_label = format!("{shown_str} / {total_str}");

    let scrubber = Slider::new("quick-look-media-scrubber", shown_time as f32)
        .range(0.0..=(duration.max(1.0) as f32))
        .keyboard_step(MEDIA_SEEK_STEP_SECS as f32)
        .control_size(ControlSize::Small)
        .fill()
        .disabled(!can_seek)
        .label("Playback position")
        .hide_label()
        .value_text(time_label.clone())
        .on_change_tx(|s: &mut AppState, val, done, tx| {
            let _ = s.media_scrub(f64::from(val), done, tx);
        })
        .build(&kit);

    let scrub_row = row()
        .key("quick-look-media-scrub-row")
        .w_full()
        .center_y()
        .gap(10.0)
        .child(scrubber)
        .child(
            text(time_label)
                .key("quick-look-media-time")
                .font(theme::FONT_META)
                .color(p.text_secondary),
        );

    let (play_caption, play_a11y) = if is_playing {
        ("❚❚ Pause", "Pause playback (Shift+Space)")
    } else if is_ended {
        ("↺ Replay", "Replay from start (Shift+Space)")
    } else {
        ("▶ Play", "Play media (Shift+Space)")
    };

    let play_btn = el()
        .key("quick-look-media-play")
        .role("button")
        .label(play_a11y)
        .focusable(true)
        .h(26.0)
        .px(12.0)
        .center()
        .radius(5.0)
        .fill(if is_playing {
            p.preview_badge_hover
        } else {
            p.btn_primary_bg
        })
        .hover(if is_playing {
            p.preview_badge_press
        } else {
            p.btn_primary_hover
        })
        .press(if is_playing {
            p.preview_badge_press
        } else {
            p.btn_primary_press
        })
        .border_sides(
            [hair, hair, hair, hair],
            if is_playing {
                p.active_accent
            } else {
                p.btn_primary_bg
            },
        )
        .on_press(|s: &mut AppState, tx: &mut rune::Tx| {
            let _ = s.media_toggle_play(tx);
        })
        .child(
            text(play_caption)
                .font(theme::FONT_META)
                .color(if is_playing {
                    p.text_primary
                } else {
                    p.text_on_accent
                })
                .a11y_hidden(),
        );

    let make_seek_btn =
        |key: &'static str, caption: &'static str, a11y: &'static str, delta: f64| {
            let mut btn = el()
                .key(key)
                .role("button")
                .label(a11y)
                .focusable(can_seek)
                .h(26.0)
                .px(10.0)
                .center()
                .radius(5.0)
                .fill(p.preview_badge_bg)
                .border_sides([hair, hair, hair, hair], p.border)
                .child(
                    text(caption)
                        .font(theme::FONT_META)
                        .color(if can_seek {
                            p.text_primary
                        } else {
                            p.text_muted
                        })
                        .a11y_hidden(),
                );
            if can_seek {
                btn = btn
                    .hover(p.preview_badge_hover)
                    .press(p.preview_badge_press)
                    .on_press(move |s: &mut AppState, tx: &mut rune::Tx| {
                        let _ = s.media_seek_relative(delta, tx);
                    });
            }
            btn
        };

    let back_btn = make_seek_btn(
        "quick-look-media-back",
        "-5s",
        "Seek back 5 seconds (Left Arrow)",
        -MEDIA_SEEK_STEP_SECS,
    );
    let forward_btn = make_seek_btn(
        "quick-look-media-forward",
        "+5s",
        "Seek forward 5 seconds (Right Arrow)",
        MEDIA_SEEK_STEP_SECS,
    );

    let mute_btn = if has_sound {
        let mute_border = if is_muted { p.active_accent } else { p.border };
        let mute_fill = if is_muted {
            p.preview_badge_hover
        } else {
            p.preview_badge_bg
        };
        let mute_text = if is_muted {
            p.text_primary
        } else {
            p.text_secondary
        };
        let mute_label = if is_muted {
            "Mute: On (click to unmute)"
        } else {
            "Mute: Off (click to mute)"
        };
        el().key("quick-look-media-mute")
            .role("button")
            .label(mute_label)
            .checked(is_muted)
            .focusable(true)
            .h(26.0)
            .px(10.0)
            .center()
            .radius(5.0)
            .fill(mute_fill)
            .hover(p.preview_badge_hover)
            .press(p.preview_badge_press)
            .border_sides([hair, hair, hair, hair], mute_border)
            .on_press(|s: &mut AppState, tx: &mut rune::Tx| {
                let _ = s.media_toggle_mute(tx);
            })
            .child(
                text("Mute")
                    .font(theme::FONT_META)
                    .color(mute_text)
                    .a11y_hidden(),
            )
    } else {
        el().key("quick-look-media-mute")
            .role("status")
            .label("No audio track")
            .h(26.0)
            .px(10.0)
            .center()
            .radius(5.0)
            .fill(p.preview_badge_bg)
            .border_sides([hair, hair, hair, hair], p.border_subtle)
            .child(
                text("No audio")
                    .font(theme::FONT_META)
                    .color(p.text_muted)
                    .a11y_hidden(),
            )
    };

    let transport_row = row()
        .key("quick-look-media-transport")
        .w_full()
        .center_y()
        .justify_between()
        .gap(8.0)
        .child(
            row()
                .center_y()
                .gap(6.0)
                .child(play_btn)
                .child(back_btn)
                .child(forward_btn),
        )
        .child(
            row()
                .center_y()
                .gap(10.0)
                .child(
                    text("⇧Space • ← / →")
                        .font(theme::FONT_META)
                        .color(p.text_muted),
                )
                .child(mute_btn),
        );

    let controls = col()
        .key("quick-look-media-controls")
        .w_full()
        .px(16.0)
        .py(10.0)
        .gap(8.0)
        .fill(p.pane_header_bg)
        .border_sides([hair, 0.0, 0.0, 0.0], p.border_subtle)
        .child(scrub_row)
        .child(transport_row);

    col()
        .key("quick-look-media-body")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .child(stage)
        .child(controls)
}

fn format_archive_summary(archive: &ArchivePreview) -> String {
    let mut parts = Vec::with_capacity(3);
    parts.push(preview::format_item_count(archive.total_entries));
    parts.push(format!(
        "{} uncompressed",
        fs::format_bytes(archive.total_uncompressed)
    ));
    if archive.total_uncompressed > 0 && archive.total_compressed < archive.total_uncompressed {
        let saved_pct = ((archive.total_uncompressed - archive.total_compressed) * 100)
            / archive.total_uncompressed;
        if saved_pct > 0 {
            parts.push(format!("{saved_pct}% saved"));
        }
    }
    parts.join(" • ")
}

fn preview_archive_body(
    p: Palette,
    preview: &PreviewState,
    archive: &ArchivePreview,
    hair: f32,
) -> El {
    let mut container = col()
        .key("quick-look-archive-body")
        .w_full()
        .grow(1.0)
        .min_h(0.0);

    if archive.entries.is_empty() {
        return container.child(preview_status_placeholder(
            p,
            "quick-look-archive-empty",
            "Empty ZIP archive (0 items)",
        ));
    }

    let mut summary_strip = row()
        .key("quick-look-archive-summary")
        .role("status")
        .w_full()
        .px(16.0)
        .py(7.0)
        .center_y()
        .justify_between()
        .gap(8.0)
        .fill(p.pane_header_bg)
        .border_sides([0.0, 0.0, hair, 0.0], p.border_subtle)
        .child(
            text(format_archive_summary(archive))
                .grow(1.0)
                .min_w(0.0)
                .font(theme::FONT_META)
                .color(p.text_secondary)
                .truncate(),
        );

    if archive.has_encrypted {
        summary_strip = summary_strip.child(
            el().key("quick-look-archive-encrypted-badge")
                .px(7.0)
                .py(2.0)
                .radius(4.0)
                .fill(p.conflict_bg)
                .border_sides([hair, hair, hair, hair], p.conflict_border)
                .child(
                    text("Encrypted")
                        .font(theme::FONT_META)
                        .color(p.conflict_accent),
                ),
        );
    }

    container = container.child(summary_strip);

    if archive.truncated {
        let shown = preview::format_thousands(archive.entries.len() as u64);
        let total = preview::format_thousands(archive.total_entries);
        container = container.child(
            row()
                .key("quick-look-archive-truncated")
                .role("status")
                .w_full()
                .px(16.0)
                .py(6.0)
                .fill(p.preview_banner_bg)
                .border_sides([0.0, 0.0, hair, 0.0], p.border_subtle)
                .child(
                    text(format!(
                        "Showing first {shown} of {total} items (truncated for fast preview)"
                    ))
                    .font(theme::FONT_META)
                    .color(p.preview_banner_text)
                    .truncate(),
                ),
        );
    }

    let col_header = row()
        .key("quick-look-archive-columns")
        .w_full()
        .h(theme::COLUMN_HEADER_HEIGHT)
        .px(16.0)
        .center_y()
        .gap(10.0)
        .fill(p.pane_header_bg)
        .border_sides([0.0, 0.0, hair, 0.0], p.border_subtle)
        .child(
            text("Name")
                .grow(1.0)
                .min_w(0.0)
                .font(theme::FONT_HEADER)
                .color(p.text_secondary)
                .truncate(),
        )
        .child(
            row().w(theme::SIZE_COL_WIDTH).justify_end().child(
                text("Size")
                    .font(theme::FONT_HEADER)
                    .color(p.text_secondary),
            ),
        )
        .child(
            row().w(theme::SIZE_COL_WIDTH).justify_end().child(
                text("Packed")
                    .font(theme::FONT_HEADER)
                    .color(p.text_secondary),
            ),
        );

    let entry_count = archive.entries.len();
    let revision = preview.revision;
    let list = col()
        .w_full()
        .growth(GrowthSpec::default())
        .virtual_rows_version(revision)
        .virtual_rows_key_with(
            entry_count,
            ROW_HEIGHT,
            move |_: &AppState, index: usize, emit: &mut dyn FnMut(&str)| {
                let mut buf = StackKey::new();
                let _ = write!(&mut buf, "qa-{index}");
                emit(buf.as_str());
            },
            move |s: &AppState, index: usize| {
                let Some(PreviewContent::Archive(ar)) = s.preview.as_ref().map(|pr| &pr.content)
                else {
                    return el().h(ROW_HEIGHT);
                };
                let Some(entry) = ar.entries.get(index) else {
                    return el().h(ROW_HEIGHT);
                };

                let icon = if entry.is_dir {
                    theme::folder_icon(p.icon_folder)
                } else {
                    theme::file_icon(p.icon_file)
                };

                let path_el = if entry.is_dir && !entry.path.ends_with('/') {
                    text(format!("{}/", entry.path))
                } else {
                    text(entry.path.as_str())
                }
                .grow(1.0)
                .min_w(0.0)
                .font(theme::FONT_BODY)
                .color(p.text_primary)
                .truncate();

                let mut name_cell = row()
                    .grow(1.0)
                    .min_w(0.0)
                    .center_y()
                    .gap(8.0)
                    .child(icon)
                    .child(path_el);

                if entry.encrypted {
                    name_cell = name_cell.child(
                        el().px(5.0)
                            .py(1.0)
                            .radius(3.0)
                            .fill(p.conflict_bg)
                            .border_sides([hair, hair, hair, hair], p.conflict_border)
                            .child(
                                text("Locked")
                                    .font(theme::FONT_META)
                                    .color(p.conflict_accent),
                            ),
                    );
                }

                let (size_label, packed_label) = if entry.is_dir {
                    ("--".to_owned(), "--".to_owned())
                } else {
                    (
                        fs::format_bytes(entry.uncompressed_size),
                        fs::format_bytes(entry.compressed_size),
                    )
                };

                row()
                    .w_full()
                    .h(ROW_HEIGHT)
                    .px(16.0)
                    .center_y()
                    .gap(10.0)
                    .child(name_cell)
                    .child(
                        row().w(theme::SIZE_COL_WIDTH).justify_end().child(
                            text(size_label)
                                .font(theme::FONT_META)
                                .color(p.text_secondary),
                        ),
                    )
                    .child(
                        row().w(theme::SIZE_COL_WIDTH).justify_end().child(
                            text(packed_label)
                                .font(theme::FONT_META)
                                .color(p.text_muted),
                        ),
                    )
            },
        );

    let viewport = col()
        .key(preview.scroll_key())
        .role("list")
        .label(format!("Archive contents of {}", preview.entry_name))
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .py(4.0)
        .scroll(ScrollSpec::default())
        .child(list);

    container.child(col_header).child(viewport)
}

fn preview_metadata_body(
    p: Palette,
    preview: &PreviewState,
    meta: &MetadataPreview,
    error_note: Option<String>,
    hair: f32,
) -> El {
    let icon = match preview.entry_kind {
        EntryKind::Parent | EntryKind::Directory => theme::folder_icon(p.icon_folder),
        EntryKind::AppBundle => theme::app_icon(p.icon_app),
        EntryKind::File => theme::file_icon(p.icon_file),
    };

    let mut card = col()
        .key("quick-look-metadata-card")
        .w_full()
        .max_w(460.0)
        .px(20.0)
        .py(18.0)
        .gap(12.0)
        .radius(10.0)
        .fill(p.preview_card_bg)
        .border_sides([hair, hair, hair, hair], p.border)
        .child(
            row().w_full().center_y().gap(10.0).child(icon).child(
                col()
                    .grow(1.0)
                    .min_w(0.0)
                    .gap(2.0)
                    .child(
                        text(preview.entry_name.as_str())
                            .font(theme::FONT_PREVIEW_TITLE)
                            .color(p.text_primary)
                            .truncate(),
                    )
                    .child(
                        text(meta.kind_label.as_str())
                            .font(theme::FONT_META)
                            .color(p.text_secondary)
                            .truncate(),
                    ),
            ),
        )
        .child(el().w_full().h(hair.max(1.0)).fill(p.border_subtle))
        .child(metadata_row(p, "Kind", &meta.kind_label));

    if let Some(items) = &meta.item_count_label {
        card = card.child(metadata_row(p, "Contents", items));
    } else {
        card = card.child(metadata_row(p, "Size", &meta.size_label));
    }

    card = card
        .child(metadata_row(p, "Modified", &meta.modified_label))
        .child(metadata_row(p, "Permissions", &meta.permissions_label))
        .child(metadata_row(p, "Location", &meta.display_path));

    if let Some(err) = error_note {
        card = card.child(
            col()
                .w_full()
                .px(12.0)
                .py(8.0)
                .radius(6.0)
                .fill(p.error_bg)
                .border_sides([hair, hair, hair, hair], p.error_border)
                .child(
                    text(err)
                        .w_full()
                        .min_w(0.0)
                        .font(theme::FONT_META)
                        .color(p.error_text)
                        .wrap(),
                ),
        );
    } else if let Some(note) = &meta.note {
        card = card.child(
            col()
                .w_full()
                .px(12.0)
                .py(8.0)
                .radius(6.0)
                .fill(p.preview_banner_bg)
                .child(
                    text(note.as_str())
                        .w_full()
                        .min_w(0.0)
                        .font(theme::FONT_META)
                        .color(p.preview_banner_text)
                        .wrap(),
                ),
        );
    }

    col()
        .key("quick-look-metadata-body")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .px(20.0)
        .py(20.0)
        .center()
        .child(card)
}

fn metadata_row(p: Palette, label: &'static str, value: &str) -> El {
    row()
        .w_full()
        .center_y()
        .gap(12.0)
        .child(
            text(label)
                .w(88.0)
                .font(theme::FONT_META)
                .color(p.text_muted),
        )
        .child(
            text(value)
                .grow(1.0)
                .min_w(0.0)
                .font(theme::FONT_META)
                .color(p.text_primary)
                .truncate(),
        )
}

fn pane_header(p: Palette, state: &AppState, side: PaneSide, hair: f32) -> El {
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
    let (key, back_key, forward_key, path_key) = match side {
        PaneSide::Left => (
            "pane-left-header",
            "pane-left-back",
            "pane-left-forward",
            "pane-left-path",
        ),
        PaneSide::Right => (
            "pane-right-header",
            "pane-right-back",
            "pane-right-forward",
            "pane-right-path",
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
        row()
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
            })
            .child(theme::folder_icon(folder_color))
            .child(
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
        .on_press(move |s: &mut AppState| s.set_active_pane(side))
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

/// Renders the pane's interior body.
///
/// Separated from `pane_shell` so Change 2 (`quick-look-preview`) can swap the opposite pane
/// body into a Quick Look preview without disturbing pane chrome or retained directory state.
fn pane_body(p: Palette, state: &AppState, side: PaneSide, is_active: bool, hair: f32) -> El {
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

    body.child(pane_content(p, state, side, is_active))
}

fn quick_filter_bar(
    p: Palette,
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
    let (count_label, count_color) = if pane.has_active_filter() {
        let visible = pane.item_count();
        let total = pane.unfiltered_item_count(state.show_hidden);
        if visible == 0 {
            ("0 matches".to_owned(), p.error_text)
        } else {
            (format!("{visible} of {total}"), p.text_muted)
        }
    } else {
        ("[↑↓] Move  [↩] Open  [Esc] Close".to_owned(), p.text_muted)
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
        .child(input_box)
}

fn column_headers(p: Palette, side: PaneSide, sort: SortSpec, hair: f32) -> El {
    let (name_key, size_key, date_key) = match side {
        PaneSide::Left => (
            "pane-left-col-name",
            "pane-left-col-size",
            "pane-left-col-date",
        ),
        PaneSide::Right => (
            "pane-right-col-name",
            "pane-right-col-size",
            "pane-right-col-date",
        ),
    };

    let name_active = sort.column == SortColumn::Name;
    let size_active = sort.column == SortColumn::Size;
    let date_active = sort.column == SortColumn::Modified;
    let arrow = sort.direction.indicator();

    let mut name_col = row()
        .key(name_key)
        .role("button")
        .label("Sort by Name")
        .grow(1.0)
        .min_w(0.0)
        .h(22.0)
        .px(4.0)
        .center_y()
        .justify_between()
        .radius(4.0)
        .hover(p.row_hover)
        .press(p.row_press)
        .on_press(move |s: &mut AppState, tx: &mut rune::Tx| {
            s.toggle_sort_column(side, SortColumn::Name, tx);
        })
        .child(
            text("Name")
                .font(theme::FONT_HEADER)
                .color(if name_active {
                    p.text_primary
                } else {
                    p.text_secondary
                })
                .a11y_hidden(),
        );
    if name_active {
        name_col = name_col.child(
            text(arrow)
                .key(match side {
                    PaneSide::Left => "pane-left-sort-indicator",
                    PaneSide::Right => "pane-right-sort-indicator",
                })
                .font(theme::FONT_META)
                .color(p.text_muted)
                .a11y_hidden(),
        );
    }

    let mut size_col = row()
        .key(size_key)
        .role("button")
        .label("Sort by Size")
        .w(theme::SIZE_COL_WIDTH)
        .h(22.0)
        .px(4.0)
        .center_y()
        .justify_end()
        .gap(4.0)
        .radius(4.0)
        .hover(p.row_hover)
        .press(p.row_press)
        .on_press(move |s: &mut AppState, tx: &mut rune::Tx| {
            s.toggle_sort_column(side, SortColumn::Size, tx);
        })
        .child(
            text("Size")
                .font(theme::FONT_HEADER)
                .color(if size_active {
                    p.text_primary
                } else {
                    p.text_secondary
                })
                .a11y_hidden(),
        );
    if size_active {
        size_col = size_col.child(
            text(arrow)
                .key(match side {
                    PaneSide::Left => "pane-left-sort-indicator",
                    PaneSide::Right => "pane-right-sort-indicator",
                })
                .font(theme::FONT_META)
                .color(p.text_muted)
                .a11y_hidden(),
        );
    }

    let mut date_col = row()
        .key(date_key)
        .role("button")
        .label("Sort by Date Modified")
        .w(theme::DATE_COL_WIDTH)
        .h(22.0)
        .px(4.0)
        .center_y()
        .justify_end()
        .gap(4.0)
        .radius(4.0)
        .hover(p.row_hover)
        .press(p.row_press)
        .on_press(move |s: &mut AppState, tx: &mut rune::Tx| {
            s.toggle_sort_column(side, SortColumn::Modified, tx);
        })
        .child(
            text("Date Modified")
                .font(theme::FONT_HEADER)
                .color(if date_active {
                    p.text_primary
                } else {
                    p.text_secondary
                })
                .a11y_hidden(),
        );
    if date_active {
        date_col = date_col.child(
            text(arrow)
                .key(match side {
                    PaneSide::Left => "pane-left-sort-indicator",
                    PaneSide::Right => "pane-right-sort-indicator",
                })
                .font(theme::FONT_META)
                .color(p.text_muted)
                .a11y_hidden(),
        );
    }

    row()
        .key(match side {
            PaneSide::Left => "pane-left-columns",
            PaneSide::Right => "pane-right-columns",
        })
        .w_full()
        .h(theme::COLUMN_HEADER_HEIGHT)
        .px(14.0)
        .center_y()
        .gap(8.0)
        .fill(p.pane_bg)
        .border_sides([0.0, 0.0, hair, 0.0], p.border_subtle)
        .child(name_col)
        .child(size_col)
        .child(date_col)
}

fn new_folder_bar(p: Palette, state: &AppState, meta: &NewFolderMeta, hair: f32) -> El {
    let border_color = if meta.error.is_some() {
        p.error_border
    } else {
        p.active_accent
    };

    let mut input_box = row()
        .key("new-folder-box")
        .grow(1.0)
        .min_w(0.0)
        .h(24.0)
        .px(8.0)
        .gap(8.0)
        .center_y()
        .radius(5.0)
        .fill(p.pane_bg)
        .border(1.0, border_color)
        .child(theme::folder_icon(p.icon_folder))
        .child(
            text_input(&state.new_folder_edit, theme::FONT_BODY)
                .key(NEW_FOLDER_INPUT_KEY)
                .label("New folder name")
                .single_line()
                .select_all_on_focus(true)
                .placeholder("New folder name", p.text_muted)
                .color(p.text_primary)
                .caret(p.active_accent, p.row_selected_active.alpha(0.45))
                .grow(1.0)
                .min_w(0.0)
                .on_edit(|s: &mut AppState| &mut s.new_folder_edit)
                .on_input_change(|s: &mut AppState, _| s.clear_new_folder_error())
                .on_submit(|s: &mut AppState, tx| {
                    let _ = s.submit_new_folder(tx);
                })
                .on_input_key(|s: &mut AppState, ev, tx| {
                    if ev.key == Key::Escape {
                        s.cancel_new_folder(tx);
                        true
                    } else {
                        false
                    }
                }),
        );

    if let Some(err) = &meta.error {
        input_box = input_box.child(
            text(err)
                .key("new-folder-error")
                .font(theme::FONT_META)
                .color(p.error_text)
                .truncate(),
        );
    } else {
        input_box = input_box.child(
            text("[Return] Create  [Esc] Cancel")
                .key("new-folder-hints")
                .font(theme::FONT_META)
                .color(p.text_muted),
        );
    }

    row()
        .key("new-folder-bar")
        .w_full()
        .h(34.0)
        .px(12.0)
        .center_y()
        .fill(p.pane_header_bg)
        .border_sides([0.0, 0.0, hair, 0.0], p.border_subtle)
        .child(input_box)
}

fn pane_content(p: Palette, state: &AppState, side: PaneSide, is_active: bool) -> El {
    let pane = state.pane(side);
    let content = match &pane.load_state {
        PaneLoadState::Error(message) => return error_state(p, side, message),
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
            let empty_msg = if pane.has_active_filter() {
                format!("No items match \"{}\"", pane.filter_query)
            } else {
                "Empty directory".to_owned()
            };
            empty_or_loading_state(
                p,
                side,
                empty_msg,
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
            payload
                .downcast_ref::<FileDragPayload>()
                .is_some_and(|p| s.accepts_file_drop_target(p, &DropTarget::Pane(side)))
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
                s.handle_file_drop(payload, DropTarget::Pane(side), dst_dir, dst_dev_id, tx);
            },
        )
        .accepts_drag(move |s: &AppState, paths: &[std::path::PathBuf]| {
            s.accepts_external_drop_target(paths, &DropTarget::Pane(side))
        })
        .on_drop_hover(move |s: &mut AppState, over: bool, tx: &mut rune::Tx| {
            let dst_dir = s.pane(side).cwd.clone();
            s.update_external_drop_hover(DropTarget::Pane(side), dst_dir, over, tx);
        })
        .on_drop_files(
            move |s: &mut AppState, paths: &[std::path::PathBuf], tx: &mut rune::Tx| {
                let dst_dir = s.pane(side).cwd.clone();
                s.handle_external_file_drop(paths, DropTarget::Pane(side), dst_dir, tx);
            },
        );

    if pane_drop_highlighted {
        drop_container = drop_container
            .fill(p.active_accent.alpha(0.06))
            .border(1.5, p.active_accent);
    }

    drop_container
}

fn virtual_entry_list(p: Palette, state: &AppState, side: PaneSide, is_active: bool) -> El {
    let pane = state.pane(side);
    let count = pane.entries.len();
    let rename_ver = state
        .rename
        .as_ref()
        .filter(|r| r.side == side)
        .map(|r| (r.index, r.error.is_some(), &state.rename_edit));
    let version = (pane.revision, is_active, pane.selected, rename_ver);
    let scroll_tracker = pane.scroll_y.clone();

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
                            .filter(|r| r.side == side && r.index == index);
                        entry_row(
                            p,
                            s,
                            side,
                            index,
                            entry,
                            selected,
                            is_cursor,
                            pane_active,
                            renaming,
                        )
                    },
                ),
        )
}

#[allow(clippy::too_many_arguments)]
fn entry_row(
    p: Palette,
    state: &AppState,
    side: PaneSide,
    index: usize,
    entry: &DirEntry,
    selected: bool,
    is_cursor: bool,
    pane_active: bool,
    renaming: Option<&RenameMeta>,
) -> El {
    let active_selected = selected && pane_active;
    let inactive_selected = selected && !pane_active;
    let active_primary = active_selected && is_cursor;
    let active_secondary = active_selected && !is_cursor;
    let is_renaming = renaming.is_some();
    let is_drop_highlighted = state
        .hovered_drop_target()
        .is_some_and(|h| match &h.target {
            DropTarget::DirectoryRow { side: hs, path, .. } => {
                *hs == side && entry.kind == EntryKind::Directory && path == &entry.path
            }
            DropTarget::ParentRow { side: hs, path } => {
                *hs == side && entry.kind == EntryKind::Parent && path == &entry.path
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

    let icon = match entry.kind {
        EntryKind::Parent | EntryKind::Directory => theme::folder_icon(if active_selected {
            p.text_on_accent
        } else {
            p.icon_folder
        }),
        EntryKind::AppBundle => theme::app_icon(if active_selected {
            p.text_on_accent
        } else {
            p.icon_app
        }),
        EntryKind::File => theme::file_icon(if active_selected {
            p.text_on_accent
        } else {
            p.icon_file
        }),
    };

    let display_name = match entry.kind {
        EntryKind::Directory => format!("{}/", entry.name),
        EntryKind::Parent | EntryKind::AppBundle | EntryKind::File => entry.name.clone(),
    };

    let mut row_el = row()
        .role("option")
        .label(display_name.clone())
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

    if state.is_path_dragged(side, &entry.path) {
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
            let row_target = match entry.kind {
                EntryKind::Directory => DropTarget::DirectoryRow {
                    side,
                    index,
                    path: entry.path.clone(),
                },
                EntryKind::Parent => DropTarget::ParentRow {
                    side,
                    path: entry.path.clone(),
                },
                EntryKind::File | EntryKind::AppBundle => unreachable!(),
            };
            let accept_target = row_target.clone();
            let hover_target = row_target.clone();
            let hover_path = entry.path.clone();
            let hover_dev_id = match entry.kind {
                EntryKind::Parent => entry.dev_id.or(state.pane(side).parent_dev_id),
                EntryKind::Directory => entry.dev_id.or(state.pane(side).dev_id),
                EntryKind::File | EntryKind::AppBundle => None,
            };
            let drop_target = row_target.clone();
            let drop_path = entry.path.clone();
            let drop_dev_id = hover_dev_id;
            let ext_accept_target = row_target.clone();
            let ext_hover_target = row_target.clone();
            let ext_hover_path = entry.path.clone();
            let ext_drop_target = row_target;
            let ext_drop_path = entry.path.clone();

            row_el = row_el
                .accepts_payload(move |s: &AppState, payload: &DragPayload| {
                    payload
                        .downcast_ref::<FileDragPayload>()
                        .is_some_and(|p| s.accepts_file_drop_target(p, &accept_target))
                })
                .on_payload_hover(
                    move |s: &mut AppState, hover: &PayloadHover, tx: &mut rune::Tx| {
                        s.update_drag_hover(
                            hover_target.clone(),
                            hover_path.clone(),
                            hover_dev_id,
                            hover.phase(),
                            tx,
                        );
                    },
                )
                .on_payload_drop_as(
                    move |s: &mut AppState, payload: &FileDragPayload, _pt, tx: &mut rune::Tx| {
                        s.handle_file_drop(
                            payload,
                            drop_target.clone(),
                            drop_path.clone(),
                            drop_dev_id,
                            tx,
                        );
                    },
                )
                .accepts_drag(move |s: &AppState, paths: &[std::path::PathBuf]| {
                    s.accepts_external_drop_target(paths, &ext_accept_target)
                })
                .on_drop_hover(move |s: &mut AppState, over: bool, tx: &mut rune::Tx| {
                    s.update_external_drop_hover(
                        ext_hover_target.clone(),
                        ext_hover_path.clone(),
                        over,
                        tx,
                    );
                })
                .on_drop_files(
                    move |s: &mut AppState, paths: &[std::path::PathBuf], tx: &mut rune::Tx| {
                        s.handle_external_file_drop(
                            paths,
                            ext_drop_target.clone(),
                            ext_drop_path.clone(),
                            tx,
                        );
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
        text(display_name)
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

fn drag_preview_pill(p: Palette, state: &AppState) -> El {
    let Some(drag) = &state.active_drag else {
        return el();
    };
    let count = drag.payload.items.len();
    let Some(first) = drag.payload.items.first() else {
        return el();
    };
    let is_copy = state.resolved_active_drag_kind() == Some(TransferKind::Copy);
    let icon = match first.kind {
        EntryKind::Parent | EntryKind::Directory => theme::folder_icon(p.icon_folder),
        EntryKind::AppBundle => theme::app_icon(p.icon_app),
        EntryKind::File => theme::file_icon(p.icon_file),
    };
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

fn error_state(p: Palette, side: PaneSide, message: &str) -> El {
    let err_key = match side {
        PaneSide::Left => "pane-left-error",
        PaneSide::Right => "pane-right-error",
    };
    let back_key = match side {
        PaneSide::Left => "pane-left-error-parent",
        PaneSide::Right => "pane-right-error-parent",
    };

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
        .on_press(move |s: &mut AppState| s.set_active_pane(side))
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
                .child(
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
                ),
        )
}

fn empty_or_loading_state(
    p: Palette,
    side: PaneSide,
    label: impl Into<String>,
    key: &'static str,
) -> El {
    let label = label.into();
    col()
        .key(key)
        .role("status")
        .label(label.clone())
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .center()
        .on_press(move |s: &mut AppState| s.set_active_pane(side))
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

fn conflict_banner(p: Palette, state: &AppState, conflict: &ConflictPrompt, hair: f32) -> El {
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

fn status_shortcut_hints(state: &AppState) -> &'static str {
    if state.active_drag.is_some() {
        DRAG_STATUS_HINTS
    } else if state.external_drop.is_some() {
        EXTERNAL_DROP_STATUS_HINTS
    } else if state.path_jump.is_some() {
        PATH_JUMP_STATUS_HINTS
    } else {
        STATUS_SHORTCUT_HINTS
    }
}

fn status_bar(p: Palette, state: &AppState, hair: f32) -> El {
    let summary = format_status_summary(state);
    let has_error = state.rename.as_ref().is_some_and(|r| r.error.is_some())
        || state.path_jump.as_ref().is_some_and(|j| j.error.is_some());
    let summary_color = if has_error {
        p.error_text
    } else {
        p.text_secondary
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
        .child(
            text(status_shortcut_hints(state))
                .key("status-shortcuts")
                .font(theme::FONT_META)
                .color(p.text_muted),
        )
}

fn format_status_summary(state: &AppState) -> String {
    if let Some(drag) = &state.active_drag {
        let count = drag.payload.items.len();
        let item_desc = if count == 1 {
            format!("\"{}\"", drag.payload.items[0].name)
        } else {
            format!("{count} items")
        };
        if let Some(hovered) = &drag.hovered_target {
            let action = match state
                .resolved_active_drag_kind()
                .unwrap_or(TransferKind::Move)
            {
                TransferKind::Copy => "Copy",
                TransferKind::Move => "Move",
            };
            let dst_display = fs::abbreviate_home(&hovered.dst_dir, state.home_dir.as_deref());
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
            let dst_display = fs::abbreviate_home(&hovered.dst_dir, state.home_dir.as_deref());
            return format!("Copy {item_desc} → {dst_display}");
        }
        return format!("Drop to copy {item_desc}…");
    }
    if let Some(error) = state.path_jump.as_ref().and_then(|j| j.error.as_deref()) {
        return error.to_owned();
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
            let (selected_count, total_file_bytes, selected_file_count) = pane.selected_summary();
            if selected_count >= 2 {
                if selected_file_count > 0 {
                    let size_label = fs::format_size(EntryKind::File, Some(total_file_bytes));
                    format!("{count} {noun} • {selected_count} selected ({size_label})")
                } else {
                    format!("{count} {noun} • {selected_count} selected")
                }
            } else {
                match pane.selected_entry() {
                    Some(entry) if entry.kind == EntryKind::File => {
                        format!("{count} {noun} • 1 selected ({})", entry.size_label)
                    }
                    Some(entry) if entry.kind != EntryKind::Parent => {
                        format!("{count} {noun} • 1 selected ({})", entry.name)
                    }
                    _ => format!("{count} {noun}"),
                }
            }
        }
    }
}

/// Tiny stack-allocated UTF-8 buffer for zero-allocation virtual row keys (`<= 22` bytes).
struct StackKey {
    buf: [u8; 22],
    len: usize,
}

impl StackKey {
    const fn new() -> Self {
        Self {
            buf: [0; 22],
            len: 0,
        }
    }

    fn as_str(&self) -> &str {
        std::str::from_utf8(&self.buf[..self.len]).unwrap_or("")
    }
}

impl std::fmt::Write for StackKey {
    fn write_str(&mut self, s: &str) -> std::fmt::Result {
        let bytes = s.as_bytes();
        let avail = self.buf.len().saturating_sub(self.len);
        let n = bytes.len().min(avail);
        self.buf[self.len..self.len + n].copy_from_slice(&bytes[..n]);
        self.len += n;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pane::PaneState;
    use rune::{App, AppSpec, Env, Key, KeyEvent, Mods, Runtime};
    use std::path::PathBuf;

    fn sample_left_pane() -> PaneState {
        let base = PathBuf::from("/Users/demo/Projects/zeropane");
        PaneState::with_entries(
            base.clone(),
            vec![
                DirEntry::parent_row(PathBuf::from("/Users/demo/Projects")),
                DirEntry::from_parts(
                    "src".to_owned(),
                    base.join("src"),
                    EntryKind::Directory,
                    None,
                    "2m ago".to_owned(),
                ),
                DirEntry::from_parts(
                    "Cargo.toml".to_owned(),
                    base.join("Cargo.toml"),
                    EntryKind::File,
                    Some(342),
                    "2m ago".to_owned(),
                ),
                DirEntry::from_parts(
                    "main.rs".to_owned(),
                    base.join("main.rs"),
                    EntryKind::File,
                    Some(2_600),
                    "2m ago".to_owned(),
                ),
            ],
            3,
        )
    }

    fn sample_right_pane() -> PaneState {
        let base = PathBuf::from("/Users/demo/Documents");
        PaneState::with_entries(
            base.clone(),
            vec![
                DirEntry::parent_row(PathBuf::from("/Users/demo")),
                DirEntry::from_parts(
                    "Notes.md".to_owned(),
                    base.join("Notes.md"),
                    EntryKind::File,
                    Some(1_400),
                    "1h ago".to_owned(),
                ),
            ],
            1,
        )
    }

    fn sample_state() -> AppState {
        AppState::with_panes(
            sample_left_pane(),
            sample_right_pane(),
            PaneSide::Left,
            Some(PathBuf::from("/Users/demo")),
        )
    }

    fn runtime(state: AppState) -> Runtime<AppState> {
        let spec = AppSpec::new("zeropane", (1180.0, 740.0), sample_state, view);
        let mut rt = App::new(spec)
            .init(move || state)
            .on_key_capture(AppState::on_key_capture)
            .on_modifiers(AppState::update_modifiers)
            .headless_runtime((1180.0, 740.0), Env::new(true, 1.0));
        rt.frame(0.0);
        rt
    }

    #[test]
    fn renders_dual_pane_chrome_and_updates_status_on_tab_switch() {
        let mut rt = runtime(sample_state());

        assert!(rt.find("titlebar").is_some());
        assert!(rt.find("titlebar-drag").is_some());
        assert!(rt.find("titlebar-trailing").is_some());
        assert!(rt.find("bookmarks-trigger").is_some());
        assert!(rt.find("top-bar").is_none());
        assert!(rt.find("active-pane-badge").is_none());
        assert!(rt.find("pane-left").is_some());
        assert!(rt.find("pane-right").is_some());
        assert!(rt.find("status-bar").is_some());
        assert_eq!(
            format_status_summary(&rt.state),
            "3 items • 1 selected (2.6 KB)"
        );

        rt.key(KeyEvent {
            key: Key::Tab,
            mods: Mods::default(),
        });
        rt.frame(0.0);
        assert_eq!(rt.state.active, PaneSide::Right);
        assert_eq!(
            format_status_summary(&rt.state),
            "1 item • 1 selected (1.4 KB)"
        );
    }

    #[test]
    fn clicking_inactive_pane_row_activates_pane_and_selects_row() {
        let mut rt = runtime(sample_state());
        assert_eq!(rt.state.active, PaneSide::Left);

        let (x, y) = rt.find("r-0").expect("right pane row 0");
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(0.0);

        assert_eq!(rt.state.active, PaneSide::Right);
        assert_eq!(rt.state.right.selected, 0);

        let (x1, y1) = rt.find("r-1").expect("right pane row 1");
        rt.pointer_down(x1, y1);
        rt.pointer_up(x1, y1);
        rt.frame(0.0);
        assert_eq!(rt.state.right.selected, 1);

        // Clicking empty space below the last row in the inactive left pane activates left pane
        // without changing its selected row.
        let left_sel_before = rt.state.left.selected;
        rt.pointer_down(200.0, 620.0);
        rt.pointer_up(200.0, 620.0);
        rt.frame(0.0);
        assert_eq!(rt.state.active, PaneSide::Left);
        assert_eq!(rt.state.left.selected, left_sel_before);

        // Clicking empty space in the inactive right pane activates right pane immediately.
        rt.pointer_down(900.0, 620.0);
        rt.pointer_up(900.0, 620.0);
        rt.frame(0.0);
        assert_eq!(rt.state.active, PaneSide::Right);

        // Clicking an inactive left-pane row activates left pane AND moves selection to that row.
        let (lx, ly) = rt.find("l-1").expect("left pane row 1");
        rt.pointer_down(lx, ly);
        rt.pointer_up(lx, ly);
        rt.frame(0.0);
        assert_eq!(rt.state.active, PaneSide::Left);
        assert_eq!(rt.state.left.selected, 1);
    }

    #[test]
    fn error_pane_renders_alert_and_parent_recovery_button() {
        let mut state = sample_state();
        let generation = state
            .right
            .begin_navigation(PathBuf::from("/Users/demo/Secret"), None);
        state.apply_load_result(
            PaneSide::Right,
            generation,
            Err("Permission denied: /Users/demo/Secret".to_owned()),
        );

        let mut rt = runtime(state);
        assert!(rt.find("pane-right-error").is_some());
        let (x, y) = rt
            .find("pane-right-error-parent")
            .expect("error parent button");
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(0.0);

        assert_eq!(rt.state.active, PaneSide::Right);
        assert_eq!(rt.state.right.cwd, PathBuf::from("/Users/demo"));
    }

    #[test]
    fn space_renders_quick_look_in_opposite_pane_and_close_button_restores_listing() {
        let mut rt = runtime(sample_state());
        assert!(rt.find("pane-right-columns").is_some());
        assert!(rt.find("quick-look-header").is_none());

        // Press Space -> Right pane switches into Quick Look header while Left stays intact.
        rt.key(KeyEvent {
            key: Key::Text(" ".to_owned()),
            mods: Mods::default(),
        });
        rt.frame(0.0);

        assert!(rt.find("quick-look-header").is_some());
        assert!(rt.find("quick-look-close").is_some());
        assert!(rt.find("pane-left-columns").is_some());
        assert!(rt.find("pane-right-columns").is_none());

        // Click [Space] Close Preview button -> Right directory listing returns immediately.
        let (x, y) = rt.find("quick-look-close").expect("close preview button");
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(0.0);

        assert!(rt.state.preview.is_none());
        assert!(rt.find("quick-look-header").is_none());
        assert!(rt.find("pane-right-columns").is_some());
    }

    #[test]
    fn quick_look_renders_code_image_and_metadata_variants_cleanly() {
        use crate::preview::{self, ImagePreview, ImageStatus, MetadataPreview, PreviewState};
        use rune::ImageCache;
        use rune_highlights::Lang;
        use std::sync::Arc;

        // 1. Code preview with truncation banner
        let mut state = sample_state();
        let entry = state
            .left
            .selected_entry()
            .cloned()
            .expect("selected entry");
        let text_preview = preview::highlight_text_source(
            "fn main() {\n    println!(\"hi\");\n}\n",
            Lang::from_name("rust").unwrap_or(Lang::PLAIN),
            512_000,
            true,
        );
        state.preview = Some(PreviewState::ready(
            PaneSide::Right,
            &entry,
            "Rust source file",
            PreviewContent::Text(text_preview),
        ));
        let rt = runtime(state);
        assert!(rt.find("quick-look-text-body").is_some());
        assert!(rt.find("quick-look-truncated").is_some());
        assert!(rt.find("ql-0").is_some());

        // 2. Image preview with dimensions
        let mut img_state = sample_state();
        let cache = ImageCache::new(Arc::new(|| {}));
        let image = cache.rgba(16, 16, vec![120u8; 16 * 16 * 4]);
        let _ = image.wait();
        let fallback_meta = MetadataPreview {
            kind_label: "PNG image".to_owned(),
            size_label: "1.2 KB (1200 bytes)".to_owned(),
            modified_label: "1m ago".to_owned(),
            permissions_label: "rw-r--r-- (0644)".to_owned(),
            item_count_label: None,
            display_path: "~/Projects/zeropane/pic.png".to_owned(),
            note: None,
        };
        img_state.preview = Some(PreviewState::ready(
            PaneSide::Right,
            &entry,
            "PNG image",
            PreviewContent::Image(ImagePreview {
                image,
                status: ImageStatus::Ready([16, 16]),
                fallback_meta,
            }),
        ));
        let rt_img = runtime(img_state);
        assert!(rt_img.find("quick-look-image-body").is_some());
        assert!(rt_img.find("quick-look-image-canvas").is_some());
        assert!(rt_img.find("quick-look-image-dims").is_some());

        // 3. Metadata preview in Left pane + Tab closes and activates Left pane
        let mut meta_state = sample_state();
        meta_state.active = PaneSide::Right;
        let right_entry = meta_state
            .right
            .selected_entry()
            .cloned()
            .expect("right entry");
        meta_state.preview = Some(PreviewState::ready(
            PaneSide::Left,
            &right_entry,
            "Binary file",
            PreviewContent::Metadata(MetadataPreview {
                kind_label: "Binary file".to_owned(),
                size_label: "4.8 MB (4800000 bytes)".to_owned(),
                modified_label: "2026-12-10".to_owned(),
                permissions_label: "rw-r--r-- (0644)".to_owned(),
                item_count_label: None,
                display_path: "~/Documents/Notes.md".to_owned(),
                note: Some("Not supported".to_owned()),
            }),
        ));
        let mut rt_meta = runtime(meta_state);
        assert!(rt_meta.find("quick-look-metadata-card").is_some());

        rt_meta.key(KeyEvent {
            key: Key::Tab,
            mods: Mods::default(),
        });
        rt_meta.frame(0.0);
        assert!(rt_meta.state.preview.is_none());
        assert_eq!(rt_meta.state.active, PaneSide::Left);
        assert!(rt_meta.find("pane-left-columns").is_some());
    }

    #[test]
    fn quick_look_renders_archive_normal_encrypted_empty_and_truncated_states() {
        use crate::preview::{ArchiveEntry, ArchivePreview, PreviewState};

        let zip_entry = DirEntry::from_parts(
            "release.zip".to_owned(),
            PathBuf::from("/Users/demo/Projects/zeropane/release.zip"),
            EntryKind::File,
            Some(4_100_000),
            "1m ago".to_owned(),
        );

        // 1. Normal + encrypted archive
        let mut state = sample_state();
        state.preview = Some(PreviewState::ready(
            PaneSide::Right,
            &zip_entry,
            "ZIP archive",
            PreviewContent::Archive(ArchivePreview {
                entries: vec![
                    ArchiveEntry {
                        path: "docs/".to_owned(),
                        is_dir: true,
                        uncompressed_size: 0,
                        compressed_size: 0,
                        encrypted: false,
                    },
                    ArchiveEntry {
                        path: "docs/README.md".to_owned(),
                        is_dir: false,
                        uncompressed_size: 4_200,
                        compressed_size: 1_800,
                        encrypted: false,
                    },
                    ArchiveEntry {
                        path: "secret.key".to_owned(),
                        is_dir: false,
                        uncompressed_size: 1_024,
                        compressed_size: 512,
                        encrypted: true,
                    },
                ],
                total_entries: 3,
                total_uncompressed: 5_224,
                total_compressed: 2_312,
                has_encrypted: true,
                truncated: false,
            }),
        ));
        let rt = runtime(state);
        assert!(rt.find("quick-look-archive-body").is_some());
        assert!(rt.find("quick-look-archive-summary").is_some());
        assert!(rt.find("quick-look-archive-encrypted-badge").is_some());
        assert!(rt.find("quick-look-archive-columns").is_some());
        assert!(rt.find("quick-look-archive-truncated").is_none());
        assert!(rt.find("quick-look-wrap").is_none());
        assert!(rt.find("qa-0").is_some());
        assert!(rt.find("qa-2").is_some());

        // 2. Empty archive
        let mut empty_state = sample_state();
        empty_state.preview = Some(PreviewState::ready(
            PaneSide::Right,
            &zip_entry,
            "ZIP archive",
            PreviewContent::Archive(ArchivePreview {
                entries: Vec::new(),
                total_entries: 0,
                total_uncompressed: 0,
                total_compressed: 0,
                has_encrypted: false,
                truncated: false,
            }),
        ));
        let rt_empty = runtime(empty_state);
        assert!(rt_empty.find("quick-look-archive-body").is_some());
        assert!(rt_empty.find("quick-look-archive-empty").is_some());
        assert!(rt_empty.find("quick-look-archive-columns").is_none());
        assert!(rt_empty.find("quick-look-wrap").is_none());

        // 3. Truncated archive
        let mut trunc_state = sample_state();
        trunc_state.preview = Some(PreviewState::ready(
            PaneSide::Right,
            &zip_entry,
            "ZIP archive",
            PreviewContent::Archive(ArchivePreview {
                entries: vec![ArchiveEntry {
                    path: "item-0001.txt".to_owned(),
                    is_dir: false,
                    uncompressed_size: 512,
                    compressed_size: 256,
                    encrypted: false,
                }],
                total_entries: 15_432,
                total_uncompressed: 12_400_000,
                total_compressed: 4_100_000,
                has_encrypted: false,
                truncated: true,
            }),
        ));
        let rt_trunc = runtime(trunc_state);
        assert!(rt_trunc.find("quick-look-archive-truncated").is_some());
        assert!(
            rt_trunc
                .find("quick-look-archive-encrypted-badge")
                .is_none()
        );
        assert!(rt_trunc.find("qa-0").is_some());
    }

    #[test]
    fn quick_look_renders_markdown_rich_images_truncation_and_source_toggle() {
        use crate::preview::{MarkdownPreview, PreviewState};
        use rune::ImageCache;

        let md_entry = DirEntry::from_parts(
            "README.md".to_owned(),
            PathBuf::from("/Users/demo/Projects/zeropane/README.md"),
            EntryKind::File,
            Some(512_000),
            "1m ago".to_owned(),
        );
        let cache = ImageCache::new(Arc::new(|| {}));
        let image = cache.rgba(24, 24, vec![140u8; 24 * 24 * 4]);
        let _ = image.wait();

        let source = concat!(
            "# Heading\n\n",
            "A **bold** and *italic* note with [link](https://example.com).\n\n",
            "| Key | Value |\n| --- | --- |\n| Speed | Fast |\n\n",
            "![Local](local.png)\n\n",
            "![Remote](https://example.com/missing.png)\n",
        );

        let mut state = sample_state();
        state.preview = Some(PreviewState::ready(
            PaneSide::Right,
            &md_entry,
            "Markdown document",
            PreviewContent::Markdown(MarkdownPreview::rendered(
                source,
                512_000,
                true,
                vec![("local.png".to_owned(), image)],
            )),
        ));

        let mut rt = runtime(state);
        assert!(rt.find("quick-look-markdown-body").is_some());
        assert!(rt.find("quick-look-markdown-doc").is_some());
        assert!(rt.find("quick-look-truncated").is_some());
        assert!(rt.find("quick-look-md-mode").is_some());
        assert!(rt.find("quick-look-wrap").is_none());

        // Switch to Source mode via header toggle button
        rt.click("quick-look-md-mode");
        rt.frame(0.0);
        assert!(rt.find("quick-look-text-body").is_some());
        assert!(rt.find("quick-look-truncated").is_some());
        assert!(rt.find("quick-look-wrap").is_some());
        assert!(rt.find("quick-look-md-mode").is_some());
        assert!(rt.find("ql-0").is_some());

        // Switch back to Rendered mode
        rt.click("quick-look-md-mode");
        rt.frame(0.0);
        assert!(rt.find("quick-look-markdown-body").is_some());
        assert!(rt.find("quick-look-wrap").is_none());
    }

    #[test]
    fn conflict_banner_renders_actions_hides_self_overwrite_and_handles_cancel_click() {
        use crate::ops::{ConflictInfo, TransferKind};

        assert!(STATUS_SHORTCUT_HINTS.contains("[Tab] Switch Pane"));
        assert!(STATUS_SHORTCUT_HINTS.contains("[Space] Quick Look"));
        assert!(STATUS_SHORTCUT_HINTS.contains("[F5] Copy"));
        assert!(STATUS_SHORTCUT_HINTS.contains("[F6] Move"));
        assert!(STATUS_SHORTCUT_HINTS.contains("[F8 / ⌘⌫] Trash"));

        // 1. Distinct destination conflict renders Keep Both, Overwrite, and Cancel.
        let mut state = sample_state();
        state.pending_conflict = Some(ConflictPrompt::single(ConflictInfo {
            kind: TransferKind::Copy,
            src: PathBuf::from("/Users/demo/Projects/zeropane/main.rs"),
            dst_dir: PathBuf::from("/Users/demo/Documents"),
            target_name: "main.rs".to_owned(),
            allow_overwrite: true,
        }));
        let mut rt = runtime(state);
        assert!(rt.find("conflict-banner").is_some());
        assert!(rt.find("conflict-keep-both").is_some());
        assert!(rt.find("conflict-overwrite").is_some());
        let (cx, cy) = rt.find("conflict-cancel").expect("cancel button");

        rt.pointer_down(cx, cy);
        rt.pointer_up(cx, cy);
        rt.frame(0.0);
        assert!(rt.state.pending_conflict.is_none());
        assert!(rt.find("conflict-banner").is_none());
        assert_eq!(
            rt.state.status_notice.as_deref(),
            Some("Operation cancelled")
        );

        // 2. Same-dir copy hides Overwrite button to prevent destructive self-overwrite.
        let mut same_state = sample_state();
        same_state.pending_conflict = Some(ConflictPrompt::single(ConflictInfo {
            kind: TransferKind::Copy,
            src: PathBuf::from("/Users/demo/Projects/zeropane/main.rs"),
            dst_dir: PathBuf::from("/Users/demo/Projects/zeropane"),
            target_name: "main.rs".to_owned(),
            allow_overwrite: false,
        }));
        let rt_same = runtime(same_state);
        assert!(rt_same.find("conflict-banner").is_some());
        assert!(rt_same.find("conflict-keep-both").is_some());
        assert!(rt_same.find("conflict-overwrite").is_none());
        assert!(rt_same.find("conflict-cancel").is_some());
    }

    #[test]
    fn renders_japanese_filenames_and_preview_text() {
        use crate::preview::{self, PreviewState};
        use rune_highlights::Lang;

        let base = PathBuf::from("/Users/demo/ドキュメント");
        let left = PaneState::with_entries(
            base.clone(),
            vec![
                DirEntry::parent_row(PathBuf::from("/Users/demo")),
                DirEntry::from_parts(
                    "日本語フォルダ".to_owned(),
                    base.join("日本語フォルダ"),
                    EntryKind::Directory,
                    None,
                    "1m ago".to_owned(),
                ),
                DirEntry::from_parts(
                    "議事録メモ.md".to_owned(),
                    base.join("議事録メモ.md"),
                    EntryKind::File,
                    Some(512),
                    "just now".to_owned(),
                ),
            ],
            2,
        );
        let mut state = AppState::with_panes(
            left,
            sample_right_pane(),
            PaneSide::Left,
            Some(PathBuf::from("/Users/demo")),
        );
        if let Some(entry) = state.left.selected_entry().cloned() {
            let tp = preview::highlight_text_source(
                "# 日本語のテスト\nこれはクイックルックの動作確認です。\n",
                Lang::from_name("markdown").unwrap_or(Lang::PLAIN),
                64,
                false,
            );
            state.preview = Some(PreviewState::ready(
                PaneSide::Right,
                &entry,
                "Markdown document",
                PreviewContent::Text(tp),
            ));
        }
        let rt = runtime(state);
        assert!(rt.find("quick-look-text-body").is_some());
    }

    #[test]
    fn path_jump_ui_opens_submits_shows_errors_and_cancels_with_escape() {
        use std::time::{SystemTime, UNIX_EPOCH};

        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let root =
            std::env::temp_dir().join(format!("zeropane-ui-jump-{}-{nanos}", std::process::id()));
        let target = root.join("dest");
        std::fs::create_dir_all(&target).expect("create target dir");

        let left = PaneState::with_entries(root.clone(), Vec::new(), 0);
        let right = PaneState::with_entries(root.clone(), Vec::new(), 0);
        let mut rt = runtime(AppState::with_panes(
            left,
            right,
            PaneSide::Left,
            Some(root.clone()),
        ));

        // Closed by default: both pane paths are clickable and text_input is unmounted.
        assert!(rt.find("pane-left-path").is_some());
        assert!(rt.find("pane-right-path").is_some());
        assert!(rt.find(PATH_JUMP_INPUT_KEY).is_none());
        assert_eq!(status_shortcut_hints(&rt.state), STATUS_SHORTCUT_HINTS);

        // Shift+Cmd+G opens the inline pane-header path editor on the active left pane.
        let cmd_shift = Mods {
            cmd: true,
            shift: true,
            ..Mods::default()
        };
        rt.key(KeyEvent {
            key: Key::Command('g'),
            mods: cmd_shift,
        });
        rt.frame(0.0);
        assert!(rt.find("path-jump-bar").is_some());
        assert!(rt.find(PATH_JUMP_INPUT_KEY).is_some());
        assert!(rt.find("pane-left-path").is_none());
        assert!(rt.find("pane-right-path").is_some());
        assert!(rt.find("pane-left-back").is_some());
        assert!(rt.find("pane-left-forward").is_some());
        assert_eq!(status_shortcut_hints(&rt.state), PATH_JUMP_STATUS_HINTS);

        // Typing a non-existent path and pressing Enter surfaces error in status bar and keeps input open.
        rt.key(KeyEvent {
            key: Key::Text("~/no-such-folder".to_owned()),
            mods: Mods::default(),
        });
        rt.frame(0.0);
        rt.key(KeyEvent {
            key: Key::Enter,
            mods: Mods::default(),
        });
        rt.frame(0.0);
        assert!(format_status_summary(&rt.state).contains("Path not found"));
        assert!(rt.find(PATH_JUMP_INPUT_KEY).is_some());

        // Escape cancels path editing cleanly and restores the pane path and normal hints.
        rt.key(KeyEvent {
            key: Key::Escape,
            mods: Mods::default(),
        });
        rt.frame(0.0);
        assert!(rt.state.path_jump.is_none());
        assert!(rt.find(PATH_JUMP_INPUT_KEY).is_none());
        assert!(rt.find("pane-left-path").is_some());
        assert_eq!(status_shortcut_hints(&rt.state), STATUS_SHORTCUT_HINTS);

        // Clicking the inactive right pane's path activates right pane and opens inline editing there.
        rt.click("pane-right-path");
        rt.frame(0.0);
        assert_eq!(rt.state.active, PaneSide::Right);
        assert_eq!(
            rt.state.path_jump.as_ref().map(|j| j.target_pane),
            Some(PaneSide::Right)
        );
        assert!(rt.find("pane-right-path").is_none());
        assert!(rt.find("pane-left-path").is_some());
        assert!(rt.find(PATH_JUMP_INPUT_KEY).is_some());
        assert_eq!(status_shortcut_hints(&rt.state), PATH_JUMP_STATUS_HINTS);

        // Typing "~/dest" and pressing Enter navigates right pane only and closes editor.
        rt.key(KeyEvent {
            key: Key::Text("~/dest".to_owned()),
            mods: Mods::default(),
        });
        rt.frame(0.0);
        rt.key(KeyEvent {
            key: Key::Enter,
            mods: Mods::default(),
        });
        rt.frame(0.0);
        assert!(rt.state.path_jump.is_none());
        assert_eq!(rt.state.right.cwd, target);
        assert_eq!(rt.state.left.cwd, root);
        assert_eq!(status_shortcut_hints(&rt.state), STATUS_SHORTCUT_HINTS);

        // Clicking left pane's path activates left pane, edits left path, and navigates left pane.
        rt.click("pane-left-path");
        rt.frame(0.0);
        assert_eq!(rt.state.active, PaneSide::Left);
        assert_eq!(
            rt.state.path_jump.as_ref().map(|j| j.target_pane),
            Some(PaneSide::Left)
        );
        rt.key(KeyEvent {
            key: Key::Text("~/dest".to_owned()),
            mods: Mods::default(),
        });
        rt.frame(0.0);
        rt.key(KeyEvent {
            key: Key::Enter,
            mods: Mods::default(),
        });
        rt.frame(0.0);
        assert!(rt.state.path_jump.is_none());
        assert_eq!(rt.state.left.cwd, target);

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn status_bar_switches_hints_and_prioritizes_path_jump_errors() {
        let mut state = sample_state();
        state.status_notice = Some("Refreshed".to_owned());
        assert_eq!(status_shortcut_hints(&state), STATUS_SHORTCUT_HINTS);
        assert_eq!(format_status_summary(&state), "Refreshed");

        state.path_jump = Some(PathJumpMeta {
            target_pane: PaneSide::Left,
            error: None,
        });
        assert_eq!(status_shortcut_hints(&state), PATH_JUMP_STATUS_HINTS);
        assert_eq!(format_status_summary(&state), "Refreshed");

        state.path_jump = Some(PathJumpMeta {
            target_pane: PaneSide::Left,
            error: Some("Path not found: ~/missing".to_owned()),
        });
        assert_eq!(status_shortcut_hints(&state), PATH_JUMP_STATUS_HINTS);
        assert_eq!(format_status_summary(&state), "Path not found: ~/missing");

        let rt = runtime(state);
        assert!(rt.find("status-shortcuts").is_some());
        assert!(rt.find("status-summary").is_some());
    }

    #[test]
    fn inline_rename_ui_preselects_stem_renames_preserves_errors_and_cancels_with_escape() {
        use std::time::{SystemTime, UNIX_EPOCH};

        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let root =
            std::env::temp_dir().join(format!("zeropane-ui-rename-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(&root).expect("create root dir");
        let main_file = root.join("main.rs");
        let other_file = root.join("other.rs");
        std::fs::write(&main_file, b"fn main() {}").expect("write main.rs");
        std::fs::write(&other_file, b"fn other() {}").expect("write other.rs");

        let left_entries =
            fs::read_directory_entries(&root, SystemTime::now()).expect("read root dir");
        let main_idx = left_entries
            .iter()
            .position(|e| e.name == "main.rs")
            .expect("main.rs index");
        let left = PaneState::with_entries(root.clone(), left_entries, main_idx);
        let right = PaneState::with_entries(root.clone(), Vec::new(), 0);
        let mut rt = runtime(AppState::with_panes(
            left,
            right,
            PaneSide::Left,
            Some(root.clone()),
        ));

        // Closed by default: inline rename editor is unmounted.
        assert!(rt.find(RENAME_INPUT_KEY).is_none());

        // 1. F2 opens inline rename inside the selected row with stem "main" (0..4) selected.
        rt.key(KeyEvent {
            key: Key::Function(2),
            mods: Mods::default(),
        });
        rt.frame(0.0);
        assert!(rt.find("inline-rename-box").is_some());
        assert!(rt.find(RENAME_INPUT_KEY).is_some());
        assert_eq!(rt.state.rename_edit.text, "main.rs");
        assert_eq!(
            (rt.state.rename_edit.anchor, rt.state.rename_edit.focus),
            (0, 4)
        );

        // 2. Typing "entry" replaces only the pre-selected stem -> "entry.rs"; Enter renames on disk.
        rt.key(KeyEvent {
            key: Key::Text("entry".to_owned()),
            mods: Mods::default(),
        });
        rt.frame(0.0);
        assert_eq!(rt.state.rename_edit.text, "entry.rs");

        rt.key(KeyEvent {
            key: Key::Enter,
            mods: Mods::default(),
        });
        rt.frame(0.0);
        assert!(rt.state.rename.is_none());
        assert!(rt.find(RENAME_INPUT_KEY).is_none());
        assert!(root.join("entry.rs").exists());
        assert!(!main_file.exists());
        assert_eq!(
            rt.state.left.selected_entry().map(|e| e.name.as_str()),
            Some("entry.rs")
        );

        // 3. F2 again -> typing "other" collides with other.rs; Enter keeps editor open with error.
        rt.key(KeyEvent {
            key: Key::Function(2),
            mods: Mods::default(),
        });
        rt.frame(0.0);
        rt.key(KeyEvent {
            key: Key::Text("other".to_owned()),
            mods: Mods::default(),
        });
        rt.frame(0.0);
        assert_eq!(rt.state.rename_edit.text, "other.rs");

        rt.key(KeyEvent {
            key: Key::Enter,
            mods: Mods::default(),
        });
        rt.frame(0.0);
        assert!(rt.state.rename.is_some());
        assert!(rt.find(RENAME_INPUT_KEY).is_some());
        assert!(
            rt.state
                .status_notice
                .as_deref()
                .is_some_and(|msg| msg.contains("already exists"))
        );

        // 4. Escape cancels cleanly, unmounts text_input, and leaves entry.rs untouched.
        rt.key(KeyEvent {
            key: Key::Escape,
            mods: Mods::default(),
        });
        rt.frame(0.0);
        assert!(rt.state.rename.is_none());
        assert!(rt.find(RENAME_INPUT_KEY).is_none());
        assert!(root.join("entry.rs").exists());

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn column_header_clicks_hidden_indicator_and_new_folder_bar_work_in_ui() {
        use crate::fs::SortDirection;
        use std::time::{SystemTime, UNIX_EPOCH};

        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let root = std::env::temp_dir().join(format!(
            "zeropane-ui-sort-nf-{}-{nanos}",
            std::process::id()
        ));
        std::fs::create_dir_all(&root).expect("create root dir");
        std::fs::write(root.join(".env"), b"SECRET=1").expect("write .env");
        std::fs::write(root.join("small.txt"), b"a").expect("write small.txt");
        std::fs::write(root.join("large.bin"), vec![0u8; 2048]).expect("write large.bin");

        let left_entries =
            fs::read_directory_entries(&root, SystemTime::now()).expect("read left dir");
        let right_entries =
            fs::read_directory_entries(&root, SystemTime::now()).expect("read right dir");
        let left = PaneState::with_entries(root.clone(), left_entries, 1);
        let right = PaneState::with_entries(root.clone(), right_entries, 1);
        let mut rt = runtime(AppState::with_panes(
            left,
            right,
            PaneSide::Left,
            Some(root.clone()),
        ));

        // Default: dotfiles visible, no hidden indicator, no new-folder bar.
        assert!(rt.find("hidden-files-indicator").is_none());
        assert!(rt.find("new-folder-bar").is_none());

        // 1. Clicking Right pane's Size column header activates Right pane and sorts Right by Size descending.
        assert!(rt.find("pane-right-col-size").is_some());
        rt.click("pane-right-col-size");
        rt.frame(0.0);
        assert_eq!(rt.state.active, PaneSide::Right);
        assert_eq!(
            rt.state.right.sort,
            SortSpec::new(SortColumn::Size, SortDirection::Descending)
        );
        assert_eq!(rt.state.left.sort, SortSpec::default());

        // Clicking again toggles Right pane to Size ascending.
        rt.click("pane-right-col-size");
        rt.frame(0.0);
        assert_eq!(
            rt.state.right.sort,
            SortSpec::new(SortColumn::Size, SortDirection::Ascending)
        );

        // 2. Toggle hidden files off -> "Hidden Off" indicator appears and clicking it toggles back on.
        rt.key(KeyEvent {
            key: Key::Command('.'),
            mods: Mods {
                cmd: true,
                shift: true,
                ..Mods::default()
            },
        });
        rt.frame(0.0);
        assert!(!rt.state.show_hidden);
        assert!(rt.find("hidden-files-indicator").is_some());
        rt.click("hidden-files-indicator");
        rt.frame(0.0);
        assert!(rt.state.show_hidden);
        assert!(rt.find("hidden-files-indicator").is_none());

        // 3. F7 opens inline new-folder bar; typing "docs" + Enter creates folder and closes bar.
        rt.key(KeyEvent {
            key: Key::Function(7),
            mods: Mods::default(),
        });
        rt.frame(0.0);
        assert!(rt.find("new-folder-bar").is_some());
        assert!(rt.find(NEW_FOLDER_INPUT_KEY).is_some());

        rt.key(KeyEvent {
            key: Key::Text("docs".to_owned()),
            mods: Mods::default(),
        });
        rt.frame(0.0);
        assert_eq!(rt.state.new_folder_edit.text, "docs");

        rt.key(KeyEvent {
            key: Key::Enter,
            mods: Mods::default(),
        });
        rt.frame(0.0);
        assert!(rt.find("new-folder-bar").is_none());
        assert!(root.join("docs").is_dir());
        assert_eq!(
            rt.state.right.selected_entry().map(|e| e.name.as_str()),
            Some("docs")
        );

        // 4. F7 then Escape cancels cleanly.
        rt.key(KeyEvent {
            key: Key::Function(7),
            mods: Mods::default(),
        });
        rt.frame(0.0);
        assert!(rt.find("new-folder-bar").is_some());
        rt.key(KeyEvent {
            key: Key::Escape,
            mods: Mods::default(),
        });
        rt.frame(0.0);
        assert!(rt.find("new-folder-bar").is_none());

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn multi_selection_modifier_clicks_status_summary_and_batch_conflict_banner() {
        use crate::app::{BatchProgress, QueuedTransfer};
        use crate::ops::{ConflictInfo, TransferItem, TransferKind};
        use rune::PhysicalInput;
        use std::collections::VecDeque;

        let left_entries = vec![
            DirEntry::parent_row(PathBuf::from("/Users/demo/Projects")),
            DirEntry::from_parts(
                "docs".to_owned(),
                PathBuf::from("/Users/demo/Projects/zeropane/docs"),
                EntryKind::Directory,
                None,
                "5m ago".to_owned(),
            ),
            DirEntry::from_parts(
                "src".to_owned(),
                PathBuf::from("/Users/demo/Projects/zeropane/src"),
                EntryKind::Directory,
                None,
                "5m ago".to_owned(),
            ),
            DirEntry::from_parts(
                "Cargo.toml".to_owned(),
                PathBuf::from("/Users/demo/Projects/zeropane/Cargo.toml"),
                EntryKind::File,
                Some(1_024),
                "2m ago".to_owned(),
            ),
            DirEntry::from_parts(
                "README.md".to_owned(),
                PathBuf::from("/Users/demo/Projects/zeropane/README.md"),
                EntryKind::File,
                Some(2_048),
                "1m ago".to_owned(),
            ),
        ];
        let right_entries = vec![
            DirEntry::parent_row(PathBuf::from("/Users/demo")),
            DirEntry::from_parts(
                "notes.md".to_owned(),
                PathBuf::from("/Users/demo/Documents/notes.md"),
                EntryKind::File,
                Some(512),
                "1d ago".to_owned(),
            ),
        ];
        let state = AppState::with_panes(
            PaneState::with_entries(
                PathBuf::from("/Users/demo/Projects/zeropane"),
                left_entries,
                1,
            ),
            PaneState::with_entries(PathBuf::from("/Users/demo/Documents"), right_entries, 1),
            PaneSide::Left,
            Some(PathBuf::from("/Users/demo")),
        );
        let mut rt = runtime(state);

        // 1. Folders-only multi-selection via Shift+Click on row 2 ("src") omits file size suffix.
        let (x2, y2) = rt.find("l-2").expect("left row 2");
        rt.physical_input(PhysicalInput::Modifiers(Mods::SHIFT));
        rt.pointer_move(x2, y2);
        rt.pointer_down(x2, y2);
        rt.pointer_up(x2, y2);
        rt.physical_input(PhysicalInput::Modifiers(Mods::NONE));
        rt.frame(0.0);
        assert_eq!(rt.state.left.action_targets().len(), 2);
        assert_eq!(format_status_summary(&rt.state), "4 items • 2 selected");

        // 2. Cmd+Click on row 3 ("Cargo.toml") and row 4 ("README.md") sums regular file sizes.
        for key in ["l-3", "l-4"] {
            let (rx, ry) = rt.find(key).expect("left row");
            rt.physical_input(PhysicalInput::Modifiers(Mods::CMD));
            rt.pointer_move(rx, ry);
            rt.pointer_down(rx, ry);
            rt.pointer_up(rx, ry);
            rt.physical_input(PhysicalInput::Modifiers(Mods::NONE));
            rt.frame(0.0);
        }
        assert_eq!(rt.state.left.action_targets().len(), 4);
        assert_eq!(
            format_status_summary(&rt.state),
            "4 items • 4 selected (3.1 KB)"
        );

        // 3. Batch conflict banner renders Skip and Apply to All controls and handles clicks.
        rt.update(|s, _| {
            s.pending_conflict = Some(ConflictPrompt {
                info: ConflictInfo {
                    kind: TransferKind::Copy,
                    src: PathBuf::from("/Users/demo/Projects/zeropane/Cargo.toml"),
                    dst_dir: PathBuf::from("/Users/demo/Documents"),
                    target_name: "Cargo.toml".to_owned(),
                    allow_overwrite: true,
                },
                remaining: VecDeque::from([QueuedTransfer {
                    kind: TransferKind::Copy,
                    item: TransferItem {
                        src: PathBuf::from("/Users/demo/Projects/zeropane/README.md"),
                        dst_dir: PathBuf::from("/Users/demo/Documents"),
                    },
                }]),
                progress: BatchProgress::batch(TransferKind::Copy, 2, Some(PaneSide::Left)),
                apply_to_all_checked: false,
            });
        });
        rt.frame(0.0);
        assert!(rt.find("conflict-banner").is_some());
        assert!(rt.find("conflict-apply-all").is_some());
        assert!(rt.find("conflict-keep-both").is_some());
        assert!(rt.find("conflict-overwrite").is_some());
        assert!(rt.find("conflict-skip").is_some());
        assert!(rt.find("conflict-cancel").is_some());

        // Clicking Apply to All toggles the checked flag on ConflictPrompt.
        rt.click("conflict-apply-all");
        rt.frame(0.0);
        assert!(
            rt.state
                .pending_conflict
                .as_ref()
                .is_some_and(|p| p.apply_to_all_checked)
        );

        // Clicking Skip skips the first item and advances to the remaining queued item.
        rt.click("conflict-skip");
        rt.frame(0.0);
        assert!(rt.state.pending_conflict.is_none());
    }

    #[test]
    fn secondary_press_hits_rows_multi_selection_parent_and_empty_pane_background() {
        let mut state = sample_state();
        let mem_clip = rune::clipboard::memory();
        state.left.selected = 1;
        let mut rt = runtime(state);
        rt.use_clipboard(&mem_clip);

        let right_click = |rt: &mut Runtime<AppState>, x: f32, y: f32| {
            rt.pointer_move(x, y);
            rt.secondary_down(x, y);
            rt.secondary_up(x, y);
            rt.frame(0.0);
            rt.frame(0.0);
        };

        // 1. Right-click on unselected row in Right pane activates Right pane and opens single menu.
        let (rx1, ry1) = rt.find("r-1").expect("right row 1");
        right_click(&mut rt, rx1, ry1);
        assert_eq!(rt.state.active, PaneSide::Right);
        assert_eq!(rt.state.right.selected, 1);
        assert_eq!(
            rt.popup_menu()
                .and_then(|m| m.find("rename"))
                .map(|i| i.title()),
            Some("Rename")
        );
        rt.resolve_popup(None).expect("dismiss right row menu");
        rt.frame(0.0);

        // 2. Right-click on multi-selected row in Left pane preserves multi-selection and opens batch menu.
        rt.update(|s, _| {
            s.set_active_pane(PaneSide::Left);
            let _ = s.left.select_index(1);
            let _ = s.left.select_range_to(2);
        });
        rt.frame(0.0);
        let (lx2, ly2) = rt.find("l-2").expect("left row 2");
        right_click(&mut rt, lx2, ly2);
        assert_eq!(rt.state.left.action_targets().len(), 2);
        assert_eq!(
            rt.popup_menu()
                .and_then(|m| m.find("copy-opposite"))
                .map(|i| i.title()),
            Some("Copy 2 Items to Opposite Pane")
        );
        rt.resolve_popup(Some("clear-selection"))
            .expect("clear selection from context menu");
        rt.frame(0.0);
        assert!(!rt.state.left.has_multi_selection());

        // 3. Right-click on `..` row opens safe parent menu without Trash.
        let (lx0, ly0) = rt.find("l-0").expect("left parent row");
        right_click(&mut rt, lx0, ly0);
        let parent_menu = rt.popup_menu().expect("parent menu");
        assert!(parent_menu.find("open-parent").is_some());
        assert!(parent_menu.find("trash").is_none());
        rt.resolve_popup(None).expect("dismiss parent menu");
        rt.frame(0.0);

        // 4. Right-click empty background below rows in Right pane opens pane menu (not row menu).
        let (sx, sy) = rt.find("pane-right-scroll").expect("right scroll area");
        // Scroll area center is well below the 2 short rows in sample_state.
        right_click(&mut rt, sx, sy + 120.0);
        assert_eq!(rt.state.active, PaneSide::Right);
        let pane_menu = rt.popup_menu().expect("pane background menu");
        assert!(pane_menu.find("new-folder").is_some());
        assert!(pane_menu.find("sort-size").is_some());
        assert!(pane_menu.find("rename").is_none());
        rt.resolve_popup(Some("new-folder"))
            .expect("open new folder from pane context menu");
        rt.frame(0.0);
        assert!(rt.state.new_folder.is_some());
        assert!(rt.find("new-folder-bar").is_some());

        // 5. While inline rename is active on a row, row context menu is not attached to that row.
        rt.update(|s, tx| {
            s.cancel_new_folder(tx);
            s.set_active_pane(PaneSide::Left);
            let _ = s.left.select_index(1);
            assert!(s.start_rename(tx));
        });
        rt.frame(0.0);
        let (ix, iy) = rt.find(RENAME_INPUT_KEY).expect("rename text input");
        right_click(&mut rt, ix, iy);
        // Any popup opened on the rename input must be Rune's field menu, NOT our row menu.
        assert!(
            rt.popup_menu()
                .and_then(|m| m.find("copy-opposite"))
                .is_none()
        );
    }

    #[test]
    fn pane_header_history_buttons_and_quick_filter_bar_interactions() {
        let mut state = sample_state();
        state
            .left
            .record_history(std::path::Path::new("/Users/demo/Projects/other"));
        let mut rt = runtime(state);

        // Default view hides filter bars and renders Back/Forward buttons in both pane headers.
        assert!(rt.find("pane-left-back").is_some());
        assert!(rt.find("pane-left-forward").is_some());
        assert!(rt.find("pane-right-back").is_some());
        assert!(rt.find("pane-right-forward").is_some());
        assert!(rt.find("pane-left-filter-bar").is_none());
        assert!(rt.find("pane-right-filter-bar").is_none());

        // Clicking Left Back navigates Left pane back and enables Left Forward.
        rt.click("pane-left-back");
        rt.frame(0.0);
        assert!(rt.state.left.can_go_forward());
        assert!(!rt.state.left.can_go_back());

        // Clicking Left Forward returns forward and re-enables Left Back.
        rt.click("pane-left-forward");
        rt.frame(0.0);
        assert!(rt.state.left.can_go_back());
        assert!(!rt.state.left.can_go_forward());

        // Opening quick filter shows the inline filter bar and focuses its text input.
        rt.update(|s, tx| {
            // Re-populate entries for filtering after history navigation.
            s.left = sample_state().left;
            assert!(s.open_quick_filter(tx));
        });
        rt.frame(0.0);
        assert!(rt.find("pane-left-filter-bar").is_some());
        assert!(rt.find("pane-left-filter-input").is_some());
        assert!(rt.find("pane-left-filter-clear").is_some());

        // Typing into the focused filter input filters visible rows live in memory.
        rt.key(KeyEvent {
            key: Key::Text("main".to_owned()),
            mods: Mods::default(),
        });
        rt.frame(0.0);
        assert_eq!(rt.state.left.filter_query, "main");
        assert_eq!(rt.state.left.item_count(), 1);
        assert_eq!(rt.state.left.unfiltered_item_count(true), 3);
        assert!(rt.find("pane-left-filter-count").is_some());
        assert_eq!(
            rt.state.left.selected_entry().map(|e| e.name.as_str()),
            Some("main.rs")
        );

        // Clicking clear (×) restores all 3 real entries and closes the filter bar cleanly.
        rt.click("pane-left-filter-clear");
        rt.frame(0.0);
        assert!(!rt.state.left.has_active_filter());
        assert!(rt.find("pane-left-filter-bar").is_none());
        assert_eq!(rt.state.left.item_count(), 3);

        // Pressing Return from the focused filter input with a folder selected enters it in one press.
        rt.update(|s, tx| {
            assert!(s.open_quick_filter(tx));
        });
        rt.frame(0.0);
        rt.key(KeyEvent {
            key: Key::Text("src".to_owned()),
            mods: Mods::default(),
        });
        rt.frame(0.0);
        assert_eq!(
            rt.state.left.selected_entry().map(|e| e.name.as_str()),
            Some("src")
        );
        rt.key(KeyEvent {
            key: Key::Enter,
            mods: Mods::default(),
        });
        rt.frame(0.0);
        assert_eq!(
            rt.state.left.cwd,
            PathBuf::from("/Users/demo/Projects/zeropane/src")
        );
        assert!(!rt.state.left.has_active_filter());
        assert!(rt.find("pane-left-filter-bar").is_none());
    }

    #[test]
    fn bookmarks_popover_trigger_backdrop_jump_remove_and_keyboard_interactions() {
        use crate::app::{QuickAccessItem, QuickAccessKind};

        let mut state = sample_state();
        state.bookmarks = vec![
            PathBuf::from("/Users/demo/Projects/zeropane"),
            PathBuf::from("/Users/demo/Documents"),
        ];
        let mut rt = runtime(state);

        // Popover starts closed; titlebar trigger is visible.
        assert!(rt.find("bookmarks-trigger").is_some());
        assert!(rt.find("bookmarks-popover").is_none());

        // Clicking titlebar trigger opens the anchored popover and backdrop.
        rt.click("bookmarks-trigger");
        rt.frame(0.0);
        assert!(rt.state.bookmarks_popover.is_some());
        assert!(rt.find("bookmarks-popover").is_some());
        assert!(rt.find("bookmarks-backdrop").is_some());
        assert!(rt.find("bookmarks-toggle-current").is_some());

        // Clicking outside on backdrop dismisses the popover cleanly.
        rt.pointer_down(120.0, 400.0);
        rt.pointer_up(120.0, 400.0);
        rt.frame(0.0);
        assert!(rt.state.bookmarks_popover.is_none());
        assert!(rt.find("bookmarks-popover").is_none());

        // Seed deterministic Quick Access + 2 bookmarks and open popover.
        rt.update(|s, _| {
            s.open_bookmarks_popover_with_items(vec![
                QuickAccessItem {
                    kind: QuickAccessKind::Home,
                    path: PathBuf::from("/Users/demo"),
                },
                QuickAccessItem {
                    kind: QuickAccessKind::Applications,
                    path: PathBuf::from("/Applications"),
                },
            ]);
        });
        rt.frame(0.0);
        assert!(rt.find("bookmarks-qa-0").is_some());
        assert!(rt.find("bookmarks-jump-0").is_some());
        assert!(rt.find("bookmarks-remove-0").is_some());

        // Clicking remove (×) on bookmark 0 removes it WITHOUT navigating Left pane away.
        let before_cwd = rt.state.left.cwd.clone();
        rt.click("bookmarks-remove-0");
        rt.frame(0.0);
        assert_eq!(rt.state.left.cwd, before_cwd);
        assert_eq!(
            rt.state.bookmarks,
            vec![PathBuf::from("/Users/demo/Documents")]
        );
        assert!(rt.state.bookmarks_popover.is_some());

        // Clicking remaining bookmark jumps Left pane and closes popover.
        rt.click("bookmarks-jump-0");
        rt.frame(0.0);
        assert!(rt.state.bookmarks_popover.is_none());
        assert_eq!(rt.state.left.cwd, PathBuf::from("/Users/demo/Documents"));

        // Re-open and click footer toggle button to bookmark current folder (`/Users/demo/Documents` is already
        // bookmarked -> removes it -> shows empty hint).
        rt.click("bookmarks-trigger");
        rt.frame(0.0);
        rt.click("bookmarks-toggle-current");
        rt.frame(0.0);
        assert!(rt.state.bookmarks.is_empty());
        assert!(rt.find("bookmarks-empty").is_some());
    }

    #[test]
    fn quick_look_text_wrap_expands_rows_toggles_header_button_and_hides_for_metadata() {
        let mut rt = runtime(sample_state());
        let entry = DirEntry::from_parts(
            "README.md".to_owned(),
            PathBuf::from("/Users/demo/Projects/zeropane/README.md"),
            EntryKind::File,
            Some(512),
            "just now".to_owned(),
        );
        let long_line = "This is a deliberately very long Markdown paragraph intended to exceed the opposite Quick Look preview pane width multiple times so soft wrapping expands row height cleanly in Rune.".repeat(2);
        let text_preview = crate::preview::highlight_text_source(
            &format!("{long_line}\nshort line"),
            rune_highlights::Lang::PLAIN,
            512,
            false,
        );
        rt.state.preview = Some(PreviewState::ready(
            PaneSide::Right,
            &entry,
            "Markdown document",
            PreviewContent::Text(text_preview),
        ));
        rt.frame(0.0);

        let rect_of = |rt: &Runtime<AppState>, key: &str| -> [f32; 4] {
            rt.elements()
                .into_iter()
                .find(|el| el.key.as_deref() == Some(key))
                .unwrap_or_else(|| panic!("missing element {key}"))
                .rect
        };

        // Wrap defaults to On; header toggle is visible, long row wraps taller than one line,
        // and horizontal scroll max stays 0.
        assert!(rt.state.preview_wrap);
        assert!(rt.find("quick-look-wrap").is_some());
        let wrapped_rect = rect_of(&rt, "ql-0");
        let short_rect = rect_of(&rt, "ql-1");
        assert!(
            wrapped_rect[3] > theme::CODE_LINE_HEIGHT * 1.5,
            "expected wrapped row 0 to span multiple lines, got height {}",
            wrapped_rect[3]
        );
        assert!(
            (short_rect[3] - theme::CODE_LINE_HEIGHT).abs() < 1.0,
            "expected short row 1 height ~{}, got {}",
            theme::CODE_LINE_HEIGHT,
            short_rect[3]
        );
        let (wrapped_max_x, _) = rt
            .scroll_max_f64("preview-right-scroll")
            .expect("wrapped scroll max");
        assert!(
            wrapped_max_x <= 1.0,
            "expected no horizontal overflow when wrap is on, got max_x={wrapped_max_x}"
        );

        // Clicking Wrap toggles to Off; row 0 collapses back to single-line height and enables horizontal scroll.
        rt.click("quick-look-wrap");
        rt.frame(0.0);
        assert!(!rt.state.preview_wrap);
        let unwrapped_rect = rect_of(&rt, "ql-0");
        assert!(
            (unwrapped_rect[3] - theme::CODE_LINE_HEIGHT).abs() < 1.0,
            "expected unwrapped row 0 height ~{}, got {}",
            theme::CODE_LINE_HEIGHT,
            unwrapped_rect[3]
        );
        let (unwrapped_max_x, _) = rt
            .scroll_max_f64("preview-right-scroll")
            .expect("unwrapped scroll max");
        assert!(
            unwrapped_max_x > 100.0,
            "expected unwrapped long line to enable horizontal scrolling, got max_x={unwrapped_max_x}"
        );

        // Switching to a metadata preview hides the Wrap header toggle cleanly.
        rt.update(|s, _| {
            s.preview = Some(PreviewState::ready(
                PaneSide::Right,
                &entry,
                "Binary file",
                PreviewContent::Metadata(MetadataPreview {
                    kind_label: "Binary file".to_owned(),
                    size_label: "512 B".to_owned(),
                    modified_label: "just now".to_owned(),
                    permissions_label: "rw-r--r-- (0644)".to_owned(),
                    item_count_label: None,
                    display_path: "~/Projects/zeropane/README.md".to_owned(),
                    note: None,
                }),
            ));
        });
        rt.frame(0.0);
        assert!(rt.find("quick-look-wrap").is_none());
    }

    #[test]
    fn quick_look_pdf_body_renders_pagination_buttons_hides_wrap_and_handles_single_page() {
        let mut rt = runtime(sample_state());
        let entry = DirEntry::from_parts(
            "architecture.pdf".to_owned(),
            PathBuf::from("/Users/demo/Projects/zeropane/docs/architecture.pdf"),
            EntryKind::File,
            Some(245_760),
            "just now".to_owned(),
        );
        let cache = rune::ImageCache::new(Arc::new(|| {}));
        let rgba = vec![245u8; 64 * 96 * 4];
        let image = cache.rgba(64, 96, rgba);
        let _ = image.wait();

        let fallback_meta = MetadataPreview {
            kind_label: "PDF document".to_owned(),
            size_label: "245.8 KB (245760 bytes)".to_owned(),
            modified_label: "just now".to_owned(),
            permissions_label: "rw-r--r-- (0644)".to_owned(),
            item_count_label: None,
            display_path: "~/Projects/zeropane/docs/architecture.pdf".to_owned(),
            note: None,
        };

        // Multi-page PDF renders canvas + pagination bar and hides Wrap toggle.
        rt.state.preview = Some(PreviewState::ready(
            PaneSide::Right,
            &entry,
            "PDF document",
            PreviewContent::Pdf(PdfDocumentPreview::ready(
                None,
                3,
                0,
                image.clone(),
                [64, 96],
                fallback_meta.clone(),
            )),
        ));
        rt.frame(0.0);

        assert!(rt.find("quick-look-pdf-body").is_some());
        assert!(rt.find("quick-look-pdf-canvas").is_some());
        assert!(rt.find("quick-look-pdf-pagination").is_some());
        assert!(rt.find("quick-look-pdf-prev").is_some());
        assert!(rt.find("quick-look-pdf-next").is_some());
        assert!(rt.find("quick-look-wrap").is_none());
        assert!(rt.find("quick-look-md-mode").is_none());

        // Clicking Next advances from page 0 to page 1.
        rt.click("quick-look-pdf-next");
        rt.frame(0.0);
        assert!(matches!(
            &rt.state.preview.as_ref().expect("preview").content,
            PreviewContent::Pdf(pdf) if pdf.page_index == 1
        ));

        // Clicking Prev returns to page 0.
        rt.click("quick-look-pdf-prev");
        rt.frame(0.0);
        assert!(matches!(
            &rt.state.preview.as_ref().expect("preview").content,
            PreviewContent::Pdf(pdf) if pdf.page_index == 0
        ));

        // Single-page PDF omits Prev/Next buttons while showing the Page 1 / 1 caption.
        rt.update(|s, _| {
            s.preview = Some(PreviewState::ready(
                PaneSide::Right,
                &entry,
                "PDF document",
                PreviewContent::Pdf(PdfDocumentPreview::ready(
                    None,
                    1,
                    0,
                    image.clone(),
                    [64, 96],
                    fallback_meta.clone(),
                )),
            ));
        });
        rt.frame(0.0);
        assert!(rt.find("quick-look-pdf-pagination").is_none());
        assert!(rt.find("quick-look-pdf-page-indicator").is_some());

        // PDF page error falls back gracefully to metadata body.
        rt.update(|s, _| {
            s.preview = Some(PreviewState::ready(
                PaneSide::Right,
                &entry,
                "PDF document",
                PreviewContent::Pdf(PdfDocumentPreview {
                    doc: None,
                    page_count: 3,
                    page_index: 1,
                    image: None,
                    status: PdfPageStatus::Error("corrupt page stream".to_owned()),
                    fallback_meta: fallback_meta.clone(),
                }),
            ));
        });
        rt.frame(0.0);
        assert!(rt.find("quick-look-metadata-body").is_some());
    }

    #[test]
    fn quick_look_renders_mermaid_diff_and_ansi_log_with_header_toggles_and_fallbacks() {
        let mut rt = runtime(sample_state());

        // 1. Standalone Mermaid renders diagram, hides Wrap in Rendered mode, and toggles to Source with Wrap.
        let mmd_entry = DirEntry::from_parts(
            "flow.mmd".to_owned(),
            PathBuf::from("/Users/demo/Projects/zeropane/docs/flow.mmd"),
            EntryKind::File,
            Some(96),
            "just now".to_owned(),
        );
        rt.state.preview = Some(PreviewState::ready(
            PaneSide::Right,
            &mmd_entry,
            "Mermaid diagram",
            PreviewContent::Mermaid(MermaidPreview::rendered(
                "flowchart LR\n  A[Start] --> B[End]\n",
                96,
                false,
            )),
        ));
        rt.frame(0.0);
        assert!(rt.find("quick-look-mermaid-body").is_some());
        assert!(rt.find("quick-look-mermaid-card").is_some());
        assert!(rt.find("quick-look-mermaid-mode").is_some());
        assert!(rt.find("quick-look-wrap").is_none());
        assert!(rt.find("quick-look-mermaid-error").is_none());

        // Wide flowchart must stay inside the preview pane origin and enable horizontal scrolling.
        let wide_mmd = concat!(
            "flowchart TD\n",
            "  A[Active Pane Selection] --> B1[Markdown + Mermaid + Local Images]\n",
            "  A --> B2[Native Mermaid Vector Diagram]\n",
            "  A --> B3[Virtualized Unified and Split Diff]\n",
            "  A --> B4[ANSI SGR Colored Build Log]\n",
            "  A --> B5[CoreGraphics On-Demand PDF Page]\n",
            "  A --> B6[Zero-Decompress ZIP Central Directory]\n",
            "  A --> B7[Scaled ImageCache Raster Decode]\n",
            "  B1 & B2 & B3 & B4 & B5 & B6 & B7 --> Z[Opposite Pane GPU Render]\n",
        );
        rt.update(|s, _| {
            s.preview = Some(PreviewState::ready(
                PaneSide::Left,
                &mmd_entry,
                "Mermaid diagram",
                PreviewContent::Mermaid(MermaidPreview::rendered(
                    wide_mmd,
                    wide_mmd.len() as u64,
                    false,
                )),
            ));
        });
        rt.frame(0.0);
        let card_rect = rt
            .elements()
            .into_iter()
            .find(|el| el.key.as_deref() == Some("quick-look-mermaid-card"))
            .expect("mermaid card")
            .rect;
        assert!(
            card_rect[0] >= 0.0,
            "wide Mermaid card must not overflow left past pane origin, got x={}",
            card_rect[0]
        );
        let (max_x, _) = rt
            .scroll_max_f64("preview-left-scroll")
            .expect("mermaid scroll max");
        assert!(
            max_x > 10.0,
            "wide Mermaid diagram should enable horizontal scrolling, got max_x={max_x}"
        );

        rt.click("quick-look-mermaid-mode");
        rt.frame(0.0);
        assert!(rt.find("quick-look-text-body").is_some());
        assert!(rt.find("quick-look-wrap").is_some());

        // Invalid Mermaid renders error notice + source fallback without crashing.
        rt.update(|s, _| {
            s.preview = Some(PreviewState::ready(
                PaneSide::Right,
                &mmd_entry,
                "Mermaid diagram",
                PreviewContent::Mermaid(MermaidPreview::rendered(
                    "notAValidDiagramType\n  foo bar\n",
                    32,
                    true,
                )),
            ));
        });
        rt.frame(0.0);
        assert!(rt.find("quick-look-mermaid-error").is_some());
        assert!(rt.find("quick-look-truncated").is_some());

        // 2. Diff preview shows Split toggle and Wrap toggle, and switches layout on click.
        let diff_entry = DirEntry::from_parts(
            "fix.diff".to_owned(),
            PathBuf::from("/Users/demo/Projects/zeropane/fix.diff"),
            EntryKind::File,
            Some(320),
            "just now".to_owned(),
        );
        let parsed = rune_kit_core::diff::parse(concat!(
            "diff --git a/src/lib.rs b/src/lib.rs\n",
            "--- a/src/lib.rs\n",
            "+++ b/src/lib.rs\n",
            "@@ -1,2 +1,2 @@\n",
            "-let old = 1;\n",
            "+let new = 2;\n",
        ));
        rt.update(|s, _| {
            s.diff_preview_state.set_files(parsed);
            s.diff_preview_state.set_mode(DiffMode::Unified);
            s.diff_preview_state.set_wrap(true);
            s.preview = Some(PreviewState::ready(
                PaneSide::Right,
                &diff_entry,
                "Diff patch",
                PreviewContent::Diff(DiffPreviewMeta {
                    file_count: 1,
                    additions: 1,
                    deletions: 1,
                    total_bytes: 320,
                    shown_bytes: 320,
                    truncated: false,
                    mode: DiffMode::Unified,
                }),
            ));
        });
        rt.frame(0.0);
        assert!(rt.find("quick-look-diff-body").is_some());
        assert!(rt.find("quick-look-diff-mode").is_some());
        assert!(rt.find("quick-look-wrap").is_some());

        rt.click("quick-look-diff-mode");
        rt.frame(0.0);
        assert_eq!(rt.state.diff_preview_state.mode(), DiffMode::Split);

        // 3. ANSI log preview renders virtualized LogView with Wrap toggle and truncation banner.
        let log_entry = DirEntry::from_parts(
            "build.log".to_owned(),
            PathBuf::from("/Users/demo/Projects/zeropane/build.log"),
            EntryKind::File,
            Some(1_024),
            "just now".to_owned(),
        );
        rt.update(|s, _| {
            s.ansi_log_state = rune_kit_core::ansi_log::AnsiLog::parse(
                "\x1b[1;32mPASS\x1b[0m all tests\n\x1b[33mWARN\x1b[0m minor hint\n",
            );
            s.preview = Some(PreviewState::ready(
                PaneSide::Right,
                &log_entry,
                "ANSI log",
                PreviewContent::AnsiLog(AnsiLogPreviewMeta {
                    total_bytes: 300_000,
                    shown_bytes: 262_144,
                    truncated: true,
                }),
            ));
        });
        rt.frame(0.0);
        assert!(rt.find("quick-look-ansi-log-body").is_some());
        assert!(rt.find("quick-look-wrap").is_some());
        assert!(rt.find("quick-look-truncated").is_some());
    }

    #[test]
    fn quick_look_media_preview_renders_video_audio_controls_and_error_fallback() {
        let mut rt = runtime(sample_state());
        let meta = MetadataPreview {
            kind_label: "MP4 video".to_owned(),
            size_label: "4.3 MB".to_owned(),
            modified_label: "just now".to_owned(),
            permissions_label: "rw-r--r-- (0644)".to_owned(),
            item_count_label: None,
            display_path: "~/Movies/demo.mp4".to_owned(),
            note: None,
        };

        // 1. Video preview renders stage + transport controls, hides Wrap, and responds to clicks.
        let video_entry = DirEntry::from_parts(
            "demo.mp4".to_owned(),
            PathBuf::from("/Users/demo/Movies/demo.mp4"),
            EntryKind::File,
            Some(4_280_000),
            "just now".to_owned(),
        );
        rt.update(|s, _| {
            s.preview = Some(PreviewState::ready(
                PaneSide::Right,
                &video_entry,
                "MP4 video",
                PreviewContent::Media(Box::new(MediaPreview::ready_scene(
                    MediaKind::Video,
                    None,
                    None,
                    Some(94.0),
                    Some((1920, 1080)),
                    true,
                    meta.clone(),
                ))),
            ));
        });
        rt.frame(0.0);
        assert!(rt.find("quick-look-media-body").is_some());
        assert!(rt.find("quick-look-video-canvas").is_some());
        assert!(rt.find("quick-look-media-controls").is_some());
        assert!(rt.find("quick-look-media-scrubber").is_some());
        assert!(rt.find("quick-look-media-play").is_some());
        assert!(rt.find("quick-look-media-back").is_some());
        assert!(rt.find("quick-look-media-forward").is_some());
        assert!(rt.find("quick-look-media-mute").is_some());
        assert!(
            rt.find("quick-look-wrap").is_none(),
            "Wrap toggle must stay hidden for video previews"
        );

        // Clicking video canvas toggles play; clicking +5s advances time; clicking Mute toggles mute.
        rt.click("quick-look-video-canvas");
        rt.frame(0.0);
        assert!(matches!(
            &rt.state.preview.as_ref().expect("preview").content,
            PreviewContent::Media(m) if m.is_playing()
        ));
        rt.click("quick-look-media-forward");
        rt.frame(0.0);
        assert!(matches!(
            &rt.state.preview.as_ref().expect("preview").content,
            PreviewContent::Media(m) if (m.displayed_time() - 5.0).abs() < 0.01
        ));
        rt.click("quick-look-media-mute");
        rt.frame(0.0);
        assert!(matches!(
            &rt.state.preview.as_ref().expect("preview").content,
            PreviewContent::Media(m) if m.is_muted()
        ));

        // 2. Audio preview backed by real in-memory WAV Player renders audio card + controls.
        let audio_entry = DirEntry::from_parts(
            "jingle.wav".to_owned(),
            PathBuf::from("/Users/demo/Music/jingle.wav"),
            EntryKind::File,
            Some(32_044),
            "just now".to_owned(),
        );
        let wav = Arc::<[u8]>::from(preview::synth_pcm_wav_bytes(8_000, 16_000));
        let audio_player =
            rune::Player::audio_stream(rune::MediaStream::from_bytes(wav, "audio/wav", "wav"));
        rt.update(|s, _| {
            s.preview = Some(PreviewState::ready(
                PaneSide::Right,
                &audio_entry,
                "WAV audio",
                PreviewContent::Media(Box::new(MediaPreview::ready_scene(
                    MediaKind::Audio,
                    Some(audio_player),
                    None,
                    Some(2.0),
                    None,
                    true,
                    meta.clone(),
                ))),
            ));
        });
        rt.frame(0.0);
        assert!(rt.find("quick-look-audio-card").is_some());
        assert!(rt.find("quick-look-media-controls").is_some());
        assert!(rt.find("quick-look-wrap").is_none());

        // 3. Failed Player falls back gracefully to metadata view instead of rendering broken controls.
        let broken_player = rune::Player::file("/nonexistent/corrupt.ogg");
        rt.update(|s, _| {
            s.preview = Some(PreviewState::ready(
                PaneSide::Right,
                &video_entry,
                "MP4 video",
                PreviewContent::Media(Box::new(MediaPreview::ready_scene(
                    MediaKind::Video,
                    Some(broken_player),
                    None,
                    None,
                    None,
                    false,
                    meta,
                ))),
            ));
        });
        rt.frame(0.0);
        assert!(rt.find("quick-look-metadata-body").is_some());
        assert!(rt.find("quick-look-media-controls").is_none());
    }

    #[test]
    fn row_drag_source_preserves_clicks_and_activates_dimmed_preview_past_threshold() {
        let mut rt = runtime(sample_state());

        // 1. Short click below drag threshold selects row normally without starting a drag.
        let (cx, cy) = rt.find("l-2").expect("l-2 row");
        rt.pointer_down(cx, cy);
        rt.pointer_move(cx + 1.0, cy);
        rt.pointer_up(cx + 1.0, cy);
        rt.frame(0.0);
        assert!(!rt.is_app_dragging());
        assert!(rt.state.active_drag.is_none());
        assert_eq!(rt.state.left.selected, 2);

        // 2. Cmd+Click multi-selects l-2 and l-3 cleanly without triggering a drag.
        let (c3x, c3y) = rt.find("l-3").expect("l-3 row");
        rt.physical_input(rune::PhysicalInput::Modifiers(Mods::CMD));
        rt.pointer_down(c3x, c3y);
        rt.pointer_up(c3x, c3y);
        rt.physical_input(rune::PhysicalInput::Modifiers(Mods::default()));
        rt.frame(0.0);
        assert_eq!(rt.state.left.action_targets().len(), 2);
        assert!(!rt.is_app_dragging());

        // 3. Dragging past threshold from multi-selected row l-3 starts multi-item drag,
        //    dims both selected source rows, and keeps multi-selection intact.
        rt.pointer_down(c3x, c3y);
        rt.pointer_move(c3x + 30.0, c3y);
        rt.frame(0.0);
        assert!(rt.is_app_dragging());
        let drag = rt.state.active_drag.as_ref().expect("active drag");
        assert_eq!(drag.payload.items.len(), 2);
        assert!(
            rt.state
                .is_path_dragged(PaneSide::Left, &rt.state.left.entries[2].path)
        );
        assert!(
            rt.state
                .is_path_dragged(PaneSide::Left, &rt.state.left.entries[3].path)
        );

        // Releasing without a drop target ends drag cleanly and clears dimming.
        rt.pointer_up(c3x + 30.0, c3y);
        rt.frame(0.0);
        assert!(!rt.is_app_dragging());
        assert!(rt.state.active_drag.is_none());

        // 4. Parent row `..` (l-0) never starts a drag even past threshold.
        let (c0x, c0y) = rt.find("l-0").expect("l-0 parent row");
        rt.pointer_down(c0x, c0y);
        rt.pointer_move(c0x + 30.0, c0y);
        rt.frame(0.0);
        assert!(!rt.is_app_dragging());
        assert!(rt.state.active_drag.is_none());
        rt.pointer_up(c0x + 30.0, c0y);
        rt.frame(0.0);
    }

    #[test]
    fn headless_drag_and_drop_covers_targets_modifiers_guards_quick_look_and_escape() {
        use std::time::{SystemTime, UNIX_EPOCH};

        let root = std::env::temp_dir().join(format!(
            "zeropane-ui-dnd-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        let left = root.join("left");
        let left_sub = left.join("folder");
        let right = root.join("right");
        let right_sub = right.join("inbox");
        let right_app = right.join("Tool.app");
        std::fs::create_dir_all(&left_sub).expect("create left sub");
        std::fs::create_dir_all(&right_sub).expect("create right sub");
        std::fs::create_dir_all(&right_app).expect("create right app bundle");
        std::fs::write(left.join("one.txt"), b"1").expect("write one");
        std::fs::write(left.join("two.txt"), b"22").expect("write two");
        std::fs::write(left.join("three.txt"), b"333").expect("write three");
        std::fs::write(right.join("target.txt"), b"t").expect("write target");

        let make_state = |left_dev: Option<u64>, right_dev: Option<u64>| {
            let mut l_list =
                fs::read_directory_listing(&left, SystemTime::now()).expect("read left");
            let mut r_list =
                fs::read_directory_listing(&right, SystemTime::now()).expect("read right");
            if let Some(dev) = left_dev {
                for entry in &mut l_list.entries {
                    entry.dev_id = Some(dev);
                }
            }
            if let Some(dev) = right_dev {
                for entry in &mut r_list.entries {
                    entry.dev_id = Some(dev);
                }
            }
            let mut lp = PaneState::with_entries(left.clone(), l_list.entries, 1);
            lp.dev_id = left_dev.or(l_list.dev_id);
            lp.parent_dev_id = left_dev.or(l_list.parent_dev_id);
            let mut rp = PaneState::with_entries(right.clone(), r_list.entries, 1);
            rp.dev_id = right_dev.or(r_list.dev_id);
            rp.parent_dev_id = right_dev.or(r_list.parent_dev_id);
            AppState::with_panes(lp, rp, PaneSide::Left, None)
        };

        let row_key = |rt: &Runtime<AppState>, side: PaneSide, name: &str| -> String {
            let idx = rt
                .state
                .pane(side)
                .entries
                .iter()
                .position(|e| e.name == name)
                .unwrap_or_else(|| panic!("missing row {name} in {side:?}"));
            match side {
                PaneSide::Left => format!("l-{idx}"),
                PaneSide::Right => format!("r-{idx}"),
            }
        };

        // 1. Opposite pane drop onto `.app` bundle falls through to opposite pane `cwd` (Move on same volume),
        //    and live Option modifier switches status bar & action to Copy without releasing.
        let mut rt = runtime(make_state(Some(10), Some(10)));
        let (sx, sy) = rt
            .find(&row_key(&rt, PaneSide::Left, "one.txt"))
            .expect("one.txt");
        let (app_x, app_y) = rt
            .find(&row_key(&rt, PaneSide::Right, "Tool.app"))
            .expect("Tool.app");
        let (rsub_x, rsub_y) = rt
            .find(&row_key(&rt, PaneSide::Right, "inbox"))
            .expect("inbox");

        rt.pointer_down(sx, sy);
        // Hover over Right pane's `.app` row -> targets Right pane cwd (NOT Tool.app as a folder).
        rt.pointer_move(app_x, app_y);
        rt.frame(0.0);
        assert_eq!(
            rt.state
                .active_drag
                .as_ref()
                .and_then(|d| d.hovered_target.as_ref())
                .map(|h| &h.target),
            Some(&DropTarget::Pane(PaneSide::Right))
        );
        assert_eq!(
            rt.state.resolved_active_drag_kind(),
            Some(TransferKind::Move)
        );
        assert!(format_status_summary(&rt.state).starts_with("Move \"one.txt\" →"));
        assert_eq!(status_shortcut_hints(&rt.state), DRAG_STATUS_HINTS);

        // Toggle Option mid-drag -> live Copy switch!
        rt.physical_input(rune::PhysicalInput::Modifiers(Mods::ALT));
        rt.frame(0.0);
        assert_eq!(
            rt.state.resolved_active_drag_kind(),
            Some(TransferKind::Copy)
        );
        assert!(format_status_summary(&rt.state).starts_with("Copy \"one.txt\" →"));

        // Move into Right pane subfolder `inbox/` -> mutually exclusive row target supersedes pane target.
        rt.pointer_move(rsub_x, rsub_y);
        rt.frame(0.0);
        assert!(matches!(
            rt.state
                .active_drag
                .as_ref()
                .and_then(|d| d.hovered_target.as_ref())
                .map(|h| &h.target),
            Some(DropTarget::DirectoryRow {
                side: PaneSide::Right,
                ..
            })
        ));

        // Release with Option held -> copies one.txt into right/inbox, keeping source intact!
        rt.pointer_up(rsub_x, rsub_y);
        rt.physical_input(rune::PhysicalInput::Modifiers(Mods::default()));
        rt.frame(0.0);
        assert!(rt.state.active_drag.is_none());
        assert!(left.join("one.txt").is_file());
        assert!(right_sub.join("one.txt").is_file());
        assert_eq!(
            rt.state.status_notice.as_deref(),
            Some("Copied \"one.txt\"")
        );

        // 2. Same-pane background drop is rejected BOTH without modifiers AND with Option held.
        let (sx, sy) = rt
            .find(&row_key(&rt, PaneSide::Left, "one.txt"))
            .expect("one.txt");
        let (l_file_x, l_file_y) = rt
            .find(&row_key(&rt, PaneSide::Left, "two.txt"))
            .expect("two.txt");
        rt.physical_input(rune::PhysicalInput::Modifiers(Mods::ALT));
        rt.pointer_down(sx, sy);
        rt.pointer_move(l_file_x, l_file_y);
        rt.frame(0.0);
        assert!(rt.is_app_dragging());
        assert!(
            rt.state
                .active_drag
                .as_ref()
                .and_then(|d| d.hovered_target.as_ref())
                .is_none(),
            "same-pane background / file row must be rejected even with Option held"
        );
        rt.pointer_up(l_file_x, l_file_y);
        rt.physical_input(rune::PhysicalInput::Modifiers(Mods::default()));
        rt.frame(0.0);
        assert!(!left.join("one 2.txt").exists());

        // 3. Escape cancels an active drag over a valid target without mutating files.
        let (sx, sy) = rt
            .find(&row_key(&rt, PaneSide::Left, "one.txt"))
            .expect("one.txt");
        let (rx, ry) = rt
            .find(&row_key(&rt, PaneSide::Right, "target.txt"))
            .expect("target.txt");
        rt.pointer_down(sx, sy);
        rt.pointer_move(rx, ry);
        rt.frame(0.0);
        assert!(rt.state.active_drag.is_some());
        rt.key(Key::Escape.into());
        rt.frame(0.0);
        assert!(!rt.is_app_dragging());
        assert!(rt.state.active_drag.is_none());
        assert!(left.join("one.txt").is_file());
        assert!(!right.join("one.txt").exists());
        rt.pointer_up(rx, ry);
        rt.frame(0.0);

        // 4. Multi-file drop onto same-pane subfolder `folder/` moves both selected items,
        //    and dropping onto `..` parent row moves an item to parent directory `root`.
        let (x1, y1) = rt
            .find(&row_key(&rt, PaneSide::Left, "one.txt"))
            .expect("one.txt");
        let (x2, y2) = rt
            .find(&row_key(&rt, PaneSide::Left, "two.txt"))
            .expect("two.txt");
        let (lsub_x, lsub_y) = rt
            .find(&row_key(&rt, PaneSide::Left, "folder"))
            .expect("folder");
        rt.pointer_down(x1, y1);
        rt.pointer_up(x1, y1);
        rt.physical_input(rune::PhysicalInput::Modifiers(Mods::CMD));
        rt.pointer_down(x2, y2);
        rt.pointer_up(x2, y2);
        rt.physical_input(rune::PhysicalInput::Modifiers(Mods::default()));
        rt.frame(0.0);
        assert_eq!(rt.state.left.action_targets().len(), 2);

        rt.pointer_down(x2, y2);
        rt.pointer_move(lsub_x, lsub_y);
        rt.frame(0.0);
        assert!(format_status_summary(&rt.state).starts_with("Move 2 items →"));
        rt.pointer_up(lsub_x, lsub_y);
        rt.frame(0.0);
        assert!(!left.join("one.txt").exists());
        assert!(!left.join("two.txt").exists());
        assert!(left_sub.join("one.txt").is_file());
        assert!(left_sub.join("two.txt").is_file());
        assert!(!rt.state.left.has_multi_selection());
        assert_eq!(rt.state.status_notice.as_deref(), Some("Moved 2 items"));

        // Drop three.txt onto Left pane's `..` parent row -> moves three.txt into `root`.
        let (x3, y3) = rt
            .find(&row_key(&rt, PaneSide::Left, "three.txt"))
            .expect("three.txt");
        let (p_x, p_y) = rt.find("l-0").expect("l-0 parent row");
        rt.pointer_down(x3, y3);
        rt.pointer_move(p_x, p_y);
        rt.frame(0.0);
        assert!(matches!(
            rt.state
                .active_drag
                .as_ref()
                .and_then(|d| d.hovered_target.as_ref())
                .map(|h| &h.target),
            Some(DropTarget::ParentRow {
                side: PaneSide::Left,
                ..
            })
        ));
        rt.pointer_up(p_x, p_y);
        rt.frame(0.0);
        assert!(!left.join("three.txt").exists());
        assert!(root.join("three.txt").is_file());

        // 5. Cross-volume default Copy vs Command-forced Move, plus Quick Look rejection.
        std::fs::write(left.join("cross.txt"), b"xvol").expect("write cross");
        let mut rt_xvol = runtime(make_state(Some(100), Some(200)));
        let (cx, cy) = rt_xvol
            .find(&row_key(&rt_xvol, PaneSide::Left, "cross.txt"))
            .expect("cross.txt");
        let (rx, ry) = rt_xvol
            .find(&row_key(&rt_xvol, PaneSide::Right, "target.txt"))
            .expect("target.txt");
        rt_xvol.pointer_down(cx, cy);
        rt_xvol.pointer_move(rx, ry);
        rt_xvol.frame(0.0);
        assert_eq!(
            rt_xvol.state.resolved_active_drag_kind(),
            Some(TransferKind::Copy)
        );
        // Holding Command forces Move across volumes!
        rt_xvol.physical_input(rune::PhysicalInput::Modifiers(Mods::CMD));
        rt_xvol.frame(0.0);
        assert_eq!(
            rt_xvol.state.resolved_active_drag_kind(),
            Some(TransferKind::Move)
        );
        rt_xvol.pointer_up(rx, ry);
        rt_xvol.physical_input(rune::PhysicalInput::Modifiers(Mods::default()));
        rt_xvol.frame(0.0);
        assert!(!left.join("cross.txt").exists());
        assert!(right.join("cross.txt").is_file());

        // Quick Look open on Right pane rejects drops over Right pane while Left `folder/` stays valid.
        std::fs::write(left.join("ql.txt"), b"ql").expect("write ql");
        let mut rt_ql = runtime(make_state(Some(10), Some(10)));
        let ql_entry = rt_ql
            .state
            .left
            .entries
            .iter()
            .find(|e| e.name == "ql.txt")
            .expect("ql entry")
            .clone();
        rt_ql.state.preview = Some(PreviewState::loading_for_entry(
            PaneSide::Right,
            &ql_entry,
            1,
        ));
        rt_ql.frame(0.0);
        let (qx, qy) = rt_ql
            .find(&row_key(&rt_ql, PaneSide::Left, "ql.txt"))
            .expect("ql.txt");
        let (px, py) = rt_ql.find("pane-right").expect("preview pane");
        rt_ql.pointer_down(qx, qy);
        rt_ql.pointer_move(px, py);
        rt_ql.frame(0.0);
        assert!(rt_ql.is_app_dragging());
        assert!(
            rt_ql
                .state
                .active_drag
                .as_ref()
                .and_then(|d| d.hovered_target.as_ref())
                .is_none(),
            "Quick Look preview pane must reject drops"
        );
        rt_ql.pointer_up(px, py);
        rt_ql.frame(0.0);
        assert!(left.join("ql.txt").is_file());
        assert!(!right.join("ql.txt").exists());

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn headless_external_drop_in_covers_panes_folders_app_fallthrough_guards_and_conflicts() {
        use std::time::{SystemTime, UNIX_EPOCH};

        let root = std::env::temp_dir().join(format!(
            "zeropane-ui-ext-drop-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        let left = root.join("left");
        let left_sub = left.join("folder");
        let right = root.join("right");
        let right_sub = right.join("inbox");
        let right_app = right.join("Tool.app");
        let external = root.join("external");
        std::fs::create_dir_all(&left_sub).expect("create left sub");
        std::fs::create_dir_all(&right_sub).expect("create right sub");
        std::fs::create_dir_all(&right_app).expect("create right app bundle");
        std::fs::create_dir_all(&external).expect("create external");
        std::fs::write(left.join("left_file.txt"), b"l").expect("write left file");
        std::fs::write(right.join("target.txt"), b"t").expect("write target");
        std::fs::write(external.join("ext_a.txt"), b"ea").expect("write ext_a");
        std::fs::write(external.join("ext_b.txt"), b"eb").expect("write ext_b");
        std::fs::write(external.join("shot.png"), b"png-bytes").expect("write staged shot");

        let make_state = || {
            let left_listing =
                fs::read_directory_listing(&left, SystemTime::now()).expect("read left");
            let right_listing =
                fs::read_directory_listing(&right, SystemTime::now()).expect("read right");
            let mut lp = PaneState::with_entries(left.clone(), left_listing.entries, 1);
            lp.dev_id = left_listing.dev_id;
            lp.parent_dev_id = left_listing.parent_dev_id;
            let mut rp = PaneState::with_entries(right.clone(), right_listing.entries, 1);
            rp.dev_id = right_listing.dev_id;
            rp.parent_dev_id = right_listing.parent_dev_id;
            AppState::with_panes(lp, rp, PaneSide::Left, Some(root.clone()))
        };

        let row_key = |rt: &Runtime<AppState>, side: PaneSide, name: &str| -> String {
            let pane = rt.state.pane(side);
            let idx = pane
                .entries
                .iter()
                .position(|e| e.name == name)
                .unwrap_or_else(|| panic!("row {name:?} in {side:?}"));
            let prefix = match side {
                PaneSide::Left => "l-",
                PaneSide::Right => "r-",
            };
            format!("{prefix}{idx}")
        };

        let mut rt = runtime(make_state());
        let batch = vec![external.join("ext_a.txt"), external.join("ext_b.txt")];

        // 1. Hovering external files over Right pane `.app` bundle falls through to Pane(Right).
        let (app_x, app_y) = rt
            .find(&row_key(&rt, PaneSide::Right, "Tool.app"))
            .expect("Tool.app row");
        rt.drag_files(batch.clone(), Some((app_x, app_y)));
        rt.frame(0.0);
        assert_eq!(
            rt.state.hovered_drop_target().map(|h| &h.target),
            Some(&DropTarget::Pane(PaneSide::Right))
        );
        assert!(format_status_summary(&rt.state).starts_with("Copy 2 items →"));
        assert_eq!(status_shortcut_hints(&rt.state), EXTERNAL_DROP_STATUS_HINTS);

        // Moving onto Right pane regular folder `inbox/` switches highlight exclusively to DirectoryRow.
        let (rsub_x, rsub_y) = rt
            .find(&row_key(&rt, PaneSide::Right, "inbox"))
            .expect("inbox row");
        rt.drag_files_to(Some((rsub_x, rsub_y)));
        rt.frame(0.0);
        assert!(matches!(
            rt.state.hovered_drop_target().map(|h| &h.target),
            Some(DropTarget::DirectoryRow {
                side: PaneSide::Right,
                ..
            })
        ));

        // Dropping onto `inbox/` activates Right pane, copies both files, keeps originals, clears hover.
        rt.drop_files(batch, Some((rsub_x, rsub_y)));
        rt.frame(0.0);
        assert_eq!(rt.state.active, PaneSide::Right);
        assert!(rt.state.external_drop.is_none());
        assert!(right_sub.join("ext_a.txt").is_file());
        assert!(right_sub.join("ext_b.txt").is_file());
        assert!(external.join("ext_a.txt").is_file());
        assert!(external.join("ext_b.txt").is_file());
        assert_eq!(rt.state.status_notice.as_deref(), Some("Copied 2 items"));

        // 2. Dropping staged promise/image file onto Left pane `..` row activates Left and copies to `root`.
        let (lp_x, lp_y) = rt.find("l-0").expect("l-0 parent row");
        let staged = vec![external.join("shot.png")];
        rt.drag_files(staged.clone(), Some((lp_x, lp_y)));
        rt.frame(0.0);
        assert!(matches!(
            rt.state.hovered_drop_target().map(|h| &h.target),
            Some(DropTarget::ParentRow {
                side: PaneSide::Left,
                ..
            })
        ));
        assert!(format_status_summary(&rt.state).starts_with("Copy 1 item →"));
        rt.drop_files(staged, Some((lp_x, lp_y)));
        rt.frame(0.0);
        assert_eq!(rt.state.active, PaneSide::Left);
        assert!(rt.state.external_drop.is_none());
        assert!(root.join("shot.png").is_file());
        assert!(external.join("shot.png").is_file());

        // 3. Self-directory drop is rejected (no highlight, no mutation) and drag_files_leave clears cleanly.
        let (lsub_x, lsub_y) = rt
            .find(&row_key(&rt, PaneSide::Left, "folder"))
            .expect("left folder row");
        let self_dir = vec![left_sub.clone()];
        rt.drag_files(self_dir.clone(), Some((lsub_x, lsub_y)));
        rt.frame(0.0);
        // Folder row rejects self-drop, so hover falls through to Left pane (its parent), which IS valid for Copy!
        // Dropping `left` itself onto `left` pane or `left/folder` must be rejected at BOTH targets.
        rt.drag_files_leave();
        rt.frame(0.0);
        assert!(rt.state.external_drop.is_none());

        let ancestor_dir = vec![left.clone()];
        rt.drag_files(ancestor_dir.clone(), Some((lsub_x, lsub_y)));
        rt.frame(0.0);
        assert!(
            rt.state.hovered_drop_target().is_none(),
            "dropping directory onto itself or descendant must be refused"
        );
        rt.drop_files(ancestor_dir, Some((lsub_x, lsub_y)));
        rt.frame(0.0);
        assert!(!left_sub.join("left").exists());

        // 4. Drag leaving the window clears hover highlight immediately.
        let (rx, ry) = rt
            .find(&row_key(&rt, PaneSide::Right, "target.txt"))
            .expect("target.txt");
        rt.drag_files(vec![external.join("ext_a.txt")], Some((rx, ry)));
        rt.frame(0.0);
        assert_eq!(
            rt.state.hovered_drop_target().map(|h| &h.target),
            Some(&DropTarget::Pane(PaneSide::Right))
        );
        rt.drag_files_leave();
        rt.frame(0.0);
        assert!(rt.state.external_drop.is_none());

        // 5. Same-parent external drop opens safe conflict banner (`Keep Both` / `Cancel`, no Overwrite).
        rt.drop_files(vec![right.join("target.txt")], Some((rx, ry)));
        rt.frame(0.0);
        let conflict = rt
            .state
            .pending_conflict
            .as_ref()
            .expect("same-parent conflict");
        assert!(!conflict.info.allow_overwrite);

        // While conflict banner is open, further external drops are rejected.
        rt.drag_files(vec![external.join("ext_a.txt")], Some((rx, ry)));
        rt.frame(0.0);
        assert!(rt.state.hovered_drop_target().is_none());
        rt.drag_files_leave();
        rt.frame(0.0);

        rt.update(|s, tx| s.resolve_conflict(ConflictResolution::KeepBoth, tx));
        rt.frame(0.0);
        assert!(right.join("target 2.txt").is_file());

        // 6. Quick Look open on Right pane rejects external drops on Right pane.
        let mut rt_ql = runtime(make_state());
        let ql_entry = rt_ql.state.left.entries[1].clone();
        rt_ql.state.preview = Some(PreviewState::loading_for_entry(
            PaneSide::Right,
            &ql_entry,
            1,
        ));
        rt_ql.frame(0.0);
        let (px, py) = rt_ql.find("pane-right").expect("preview pane");
        rt_ql.drag_files(vec![external.join("ext_a.txt")], Some((px, py)));
        rt_ql.frame(0.0);
        assert!(rt_ql.state.hovered_drop_target().is_none());
        rt_ql.drop_files(vec![external.join("ext_a.txt")], Some((px, py)));
        rt_ql.frame(0.0);
        assert!(!right.join("ext_a.txt").exists());

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn terminal_picker_popover_renders_loading_items_missing_badge_backdrop_and_choose_other() {
        use crate::terminal::{KnownTerminal, TerminalOption};

        let mut rt = runtime(sample_state());

        // Hidden by default at startup.
        assert!(rt.find("terminal-picker-popover").is_none());

        // Loading state renders cleanly while async scan is in flight.
        rt.update(|s, _| {
            s.terminal_picker = Some(TerminalPickerState {
                loading: true,
                items: Vec::new(),
                selected: 0,
                scan_generation: 1,
            });
        });
        rt.frame(0.0);
        assert!(rt.find("terminal-picker-popover").is_some());
        assert!(rt.find("terminal-picker-loading").is_some());
        assert!(rt.find("terminal-picker-choose-other").is_some());

        // Seed detected terminals + missing configured terminal.
        rt.update(|s, _| {
            s.terminal_app = TerminalPreference::Known(KnownTerminal::Warp);
            s.open_terminal_picker_with_items(vec![
                TerminalOption {
                    preference: TerminalPreference::Known(KnownTerminal::Terminal),
                    display_name: "Terminal".to_owned(),
                    app_path: Some(PathBuf::from("/System/Applications/Utilities/Terminal.app")),
                    available: true,
                    is_default: true,
                },
                TerminalOption {
                    preference: TerminalPreference::Known(KnownTerminal::Ghostty),
                    display_name: "Ghostty".to_owned(),
                    app_path: Some(PathBuf::from("/Applications/Ghostty.app")),
                    available: true,
                    is_default: false,
                },
                TerminalOption {
                    preference: TerminalPreference::Known(KnownTerminal::Warp),
                    display_name: "Warp".to_owned(),
                    app_path: None,
                    available: false,
                    is_default: false,
                },
            ]);
        });
        rt.frame(0.0);
        assert!(rt.find("terminal-picker-item-0").is_some());
        assert!(rt.find("terminal-picker-item-1").is_some());
        assert!(rt.find("terminal-picker-item-2").is_some());

        // Clicking Ghostty selects it, closes popover, and updates status notice.
        rt.click("terminal-picker-item-1");
        rt.frame(0.0);
        assert_eq!(
            rt.state.terminal_app,
            TerminalPreference::Known(KnownTerminal::Ghostty)
        );
        assert!(rt.state.terminal_picker.is_none());
        assert!(rt.find("terminal-picker-popover").is_none());

        // Reopen and click backdrop outside card to dismiss without changing selection.
        rt.update(|s, tx| {
            let _ = s.open_terminal_picker(tx);
        });
        rt.frame(0.0);
        assert!(rt.find("terminal-picker-backdrop").is_some());
        rt.pointer_down(40.0, 500.0);
        rt.pointer_up(40.0, 500.0);
        rt.frame(0.0);
        assert!(rt.state.terminal_picker.is_none());
        assert_eq!(
            rt.state.terminal_app,
            TerminalPreference::Known(KnownTerminal::Ghostty)
        );

        // Reopen and click `Choose Other…` triggers Rune's native open file dialog.
        rt.update(|s, tx| {
            let _ = s.open_terminal_picker(tx);
        });
        rt.frame(0.0);
        rt.click("terminal-picker-choose-other");
        rt.frame(0.0);
        assert!(rt.file_dialog().is_some());
        rt.resolve_file_dialog(None).expect("cancel file dialog");
        rt.frame(0.0);
        assert_eq!(
            rt.state.terminal_app,
            TerminalPreference::Known(KnownTerminal::Ghostty)
        );
    }
}
