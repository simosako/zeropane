//! Dark dual-pane workspace UI aligned with `design/mock.jpg`.

use std::fmt::Write as _;
use std::sync::atomic::Ordering;
use std::time::Instant;

use rune::{Cx, El, GrowthSpec, ScrollPos, ScrollSpec, col, el, row, text};

use crate::app::AppState;
use crate::fs::{self, DirEntry, EntryKind};
use crate::pane::{PaneLoadState, PaneSide, PaneState, ROW_HEIGHT};
use crate::theme::{self, Palette};

/// Root view for the zeropane window.
#[must_use]
pub fn view(state: &AppState, cx: &mut Cx<AppState>) -> El {
    let p = theme::dark_palette();
    let hair = (1.0 / cx.env().scale).max(0.5);
    let insets = cx.chrome_insets();

    col()
        .key("zeropane-window")
        .role("window")
        .w_full()
        .h_full()
        .fill(p.pane_bg)
        .child(titlebar(p, insets, hair))
        .child(top_bar(p, state, hair))
        .child(dual_panes(p, state, hair))
        .child(status_bar(p, state, hair))
}

fn titlebar(p: Palette, insets: rune::ChromeInsets, hair: f32) -> El {
    let leading = if insets.leading > 0.0 {
        insets.leading + 16.0
    } else {
        14.0
    };
    let trailing = insets.trailing.max(14.0);

    row()
        .key("titlebar")
        .w_full()
        .h(theme::TITLEBAR_HEIGHT)
        .pl(leading)
        .pr(trailing)
        .center_y()
        .fill(p.titlebar_bg)
        .border_sides([0.0, 0.0, hair, 0.0], p.border)
        .window_drag()
        .child(
            text("zeropane")
                .key("window-title")
                .font(theme::FONT_TITLE)
                .color(p.text_primary),
        )
}

fn top_bar(p: Palette, state: &AppState, hair: f32) -> El {
    let active_pane = state.active_pane();
    let title = fs::dir_title(&active_pane.cwd);
    let display_path = state.display_path(state.active);
    let breadcrumb = format!("{title}  —  {display_path}");
    let pane_badge = match state.active {
        PaneSide::Left => "Left Pane",
        PaneSide::Right => "Right Pane",
    };

    row()
        .key("top-bar")
        .w_full()
        .h(theme::TOOLBAR_HEIGHT)
        .px(14.0)
        .center_y()
        .justify_between()
        .fill(p.toolbar_bg)
        .border_sides([0.0, 0.0, hair, 0.0], p.border)
        .child(
            row()
                .key("top-bar-path")
                .grow(1.0)
                .min_w(0.0)
                .center_y()
                .gap(8.0)
                .child(theme::folder_icon(p.icon_folder))
                .child(
                    text(breadcrumb)
                        .key("active-path-label")
                        .font(theme::FONT_LABEL)
                        .color(p.text_primary)
                        .truncate(),
                ),
        )
        .child(
            el().key("active-pane-badge")
                .role("status")
                .label(format!("Active: {pane_badge}"))
                .h(22.0)
                .px(8.0)
                .center()
                .radius(5.0)
                .fill(p.row_selected_inactive)
                .child(
                    text(pane_badge)
                        .key("active-pane-badge-text")
                        .font(theme::FONT_META)
                        .color(p.text_secondary)
                        .a11y_hidden(),
                ),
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
    let is_active = state.active == side;
    let path_label = state.display_path(side);
    let header_key = match side {
        PaneSide::Left => "pane-left-header",
        PaneSide::Right => "pane-right-header",
    };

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
        .child(pane_header(
            p,
            side,
            header_key,
            &path_label,
            is_active,
            hair,
        ))
        .child(pane_body(p, state, side, is_active, hair))
}

fn pane_header(
    p: Palette,
    side: PaneSide,
    key: &'static str,
    path_label: &str,
    is_active: bool,
    hair: f32,
) -> El {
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
        .child(theme::folder_icon(folder_color))
        .child(
            text(path_label)
                .key("pane-path")
                .font(theme::FONT_LABEL)
                .color(text_color)
                .truncate(),
        )
}

/// Renders the pane's interior body.
///
/// Separated from `pane_shell` so Change 2 (`quick-look-preview`) can swap the opposite pane
/// body into a Quick Look preview without disturbing pane chrome or retained directory state.
fn pane_body(p: Palette, state: &AppState, side: PaneSide, is_active: bool, hair: f32) -> El {
    let pane = state.pane(side);

    col()
        .key(match side {
            PaneSide::Left => "pane-left-body",
            PaneSide::Right => "pane-right-body",
        })
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .child(column_headers(p, side, hair))
        .child(pane_content(p, pane, side, is_active))
}

fn column_headers(p: Palette, side: PaneSide, hair: f32) -> El {
    row()
        .key(match side {
            PaneSide::Left => "pane-left-columns",
            PaneSide::Right => "pane-right-columns",
        })
        .w_full()
        .h(theme::COLUMN_HEADER_HEIGHT)
        .px(18.0)
        .center_y()
        .gap(8.0)
        .fill(p.pane_bg)
        .border_sides([0.0, 0.0, hair, 0.0], p.border_subtle)
        .on_press(move |s: &mut AppState| s.set_active_pane(side))
        .child(
            row()
                .key("col-name")
                .grow(1.0)
                .min_w(0.0)
                .center_y()
                .justify_between()
                .pr(6.0)
                .child(
                    text("Name")
                        .font(theme::FONT_HEADER)
                        .color(p.text_secondary),
                )
                .child(
                    text("^")
                        .font(theme::FONT_META)
                        .color(p.text_muted)
                        .a11y_hidden(),
                ),
        )
        .child(
            row()
                .key("col-size")
                .w(theme::SIZE_COL_WIDTH)
                .center_y()
                .justify_end()
                .child(
                    text("Size")
                        .font(theme::FONT_HEADER)
                        .color(p.text_secondary),
                ),
        )
        .child(
            row()
                .key("col-date")
                .w(theme::DATE_COL_WIDTH)
                .center_y()
                .justify_end()
                .child(
                    text("Date Modified")
                        .font(theme::FONT_HEADER)
                        .color(p.text_secondary),
                ),
        )
}

fn pane_content(p: Palette, pane: &PaneState, side: PaneSide, is_active: bool) -> El {
    match &pane.load_state {
        PaneLoadState::Error(message) => error_state(p, side, message),
        PaneLoadState::Loading if pane.entries.is_empty() => empty_or_loading_state(
            p,
            side,
            "Loading directory…",
            match side {
                PaneSide::Left => "pane-left-loading",
                PaneSide::Right => "pane-right-loading",
            },
        ),
        PaneLoadState::Ready if pane.entries.is_empty() => empty_or_loading_state(
            p,
            side,
            "Empty directory",
            match side {
                PaneSide::Left => "pane-left-empty",
                PaneSide::Right => "pane-right-empty",
            },
        ),
        _ => virtual_entry_list(p, pane, side, is_active),
    }
}

fn virtual_entry_list(p: Palette, pane: &PaneState, side: PaneSide, is_active: bool) -> El {
    let count = pane.entries.len();
    let version = (pane.revision, is_active, pane.selected);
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
                        let selected = index == current_pane.selected;
                        let pane_active = s.active == side;
                        entry_row(p, side, index, entry, selected, pane_active)
                    },
                ),
        )
}

fn entry_row(
    p: Palette,
    side: PaneSide,
    index: usize,
    entry: &DirEntry,
    selected: bool,
    pane_active: bool,
) -> El {
    let active_selected = selected && pane_active;
    let inactive_selected = selected && !pane_active;

    let bg = if active_selected {
        p.row_selected_active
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
        .fill(bg)
        .on_press(move |s: &mut AppState, tx: &mut rune::Tx| {
            s.click_row(side, index, Instant::now(), tx);
        });

    if !selected {
        row_el = row_el.hover(p.row_hover).press(p.row_press);
    }

    let leading_dot = if active_selected {
        el().size(4.5, 4.5)
            .radius(2.25)
            .fill(p.text_on_accent)
            .a11y_hidden()
    } else {
        el().size(4.5, 4.5).a11y_hidden()
    };

    row().w_full().h(ROW_HEIGHT).px(6.0).child(
        row_el
            .child(leading_dot)
            .child(icon)
            .child(
                text(display_name)
                    .grow(1.0)
                    .min_w(0.0)
                    .font(theme::FONT_BODY)
                    .color(name_color)
                    .truncate()
                    .a11y_hidden(),
            )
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
    label: &'static str,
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
        .on_press(move |s: &mut AppState| s.set_active_pane(side))
        .child(
            text(label)
                .font(theme::FONT_META)
                .color(p.text_muted)
                .a11y_hidden(),
        )
}

fn status_bar(p: Palette, state: &AppState, hair: f32) -> El {
    let summary = format_status_summary(state);

    row()
        .key("status-bar")
        .w_full()
        .h(theme::STATUSBAR_HEIGHT)
        .px(14.0)
        .center_y()
        .justify_between()
        .fill(p.statusbar_bg)
        .border_sides([hair, 0.0, 0.0, 0.0], p.border)
        .child(
            text(summary)
                .key("status-summary")
                .role("status")
                .font(theme::FONT_META)
                .color(p.text_secondary)
                .truncate(),
        )
        .child(
            text("[Tab] Switch Pane   [Return] Open   [⌘↑ / ⌫] Parent")
                .key("status-shortcuts")
                .font(theme::FONT_META)
                .color(p.text_muted),
        )
}

fn format_status_summary(state: &AppState) -> String {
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
    use rune::{App, AppSpec, Env, Key, KeyEvent, Mods, Runtime};
    use std::path::PathBuf;

    fn sample_left_pane() -> PaneState {
        let base = PathBuf::from("/Users/sim/Projects/zeropane");
        PaneState::with_entries(
            base.clone(),
            vec![
                DirEntry::parent_row(PathBuf::from("/Users/sim/Projects")),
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
        let base = PathBuf::from("/Users/sim/Documents");
        PaneState::with_entries(
            base.clone(),
            vec![
                DirEntry::parent_row(PathBuf::from("/Users/sim")),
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
            Some(PathBuf::from("/Users/sim")),
        )
    }

    fn runtime(state: AppState) -> Runtime<AppState> {
        let spec = AppSpec::new("zeropane", (1180.0, 740.0), sample_state, view);
        let mut rt = App::new(spec)
            .init(move || state)
            .on_key_capture(AppState::on_key_capture)
            .headless_runtime((1180.0, 740.0), Env::new(true, 1.0));
        rt.frame(0.0);
        rt
    }

    #[test]
    fn renders_dual_pane_chrome_and_updates_status_on_tab_switch() {
        let mut rt = runtime(sample_state());

        assert!(rt.find("top-bar").is_some());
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

        let (x, y) = rt.find("r-1").expect("right pane row 1");
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(0.0);

        assert_eq!(rt.state.active, PaneSide::Right);
        assert_eq!(rt.state.right.selected, 1);
    }

    #[test]
    fn error_pane_renders_alert_and_parent_recovery_button() {
        let mut state = sample_state();
        let generation = state
            .right
            .begin_navigation(PathBuf::from("/Users/sim/Secret"), None);
        state.apply_load_result(
            PaneSide::Right,
            generation,
            Err("Permission denied: /Users/sim/Secret".to_owned()),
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
        assert_eq!(rt.state.right.cwd, PathBuf::from("/Users/sim"));
    }
}
