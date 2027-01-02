//! Opposite-pane Quick Look preview UI (code, Markdown, Mermaid, diff, ANSI log, image, PDF, media, archive, metadata).

use std::borrow::Cow;
use std::fmt::Write as _;
use std::sync::{Arc, LazyLock};

use rune::{Color, El, GrowthSpec, PlayerState, ScrollSpec, SurfaceFit, col, el, rich, row, text};
use rune_kit_core::ansi_log::LogView;
use rune_kit_core::diff::{DiffMode, DiffView};
use rune_kit_core::{ControlSize, Kit, Markdown, MarkdownStyle, MissingImage, Slider, mermaid};

use crate::app::{AppState, MEDIA_SEEK_STEP_SECS};
use crate::fs;
use crate::pane::{PaneSide, ROW_HEIGHT};
use crate::preview::{
    self, AnsiLogPreviewMeta, ArchivePreview, DiffPreviewMeta, ImagePreview, ImageStatus,
    MarkdownPreview, MarkdownViewMode, MediaKind, MediaPreview, MermaidPreview, MermaidViewMode,
    MetadataPreview, PdfDocumentPreview, PdfPageStatus, PreviewContent, PreviewState, TextPreview,
};
use crate::theme::{self, Palette};

use super::{StackKey, badge_action_button, entry_icon, toggle_pill_button};

pub(super) fn preview_pane_shell(
    p: &'static Palette,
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

fn preview_header(
    p: &'static Palette,
    preview: &PreviewState,
    preview_wrap: bool,
    hair: f32,
) -> El {
    let icon = entry_icon(p, preview.entry_kind, false);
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
        let label = if is_source {
            "Raw Markdown Source: On (switch to Rendered)"
        } else {
            "Raw Markdown Source: Off (switch to Source)"
        };
        actions = actions.child(toggle_pill_button(
            p,
            "quick-look-md-mode",
            "Source",
            label,
            is_source,
            hair,
            AppState::toggle_markdown_view_mode,
        ));
    }

    if let Some(mode) = mermaid_mode {
        let is_source = mode == MermaidViewMode::Source;
        let label = if is_source {
            "Raw Mermaid Source: On (switch to Rendered)"
        } else {
            "Raw Mermaid Source: Off (switch to Source)"
        };
        actions = actions.child(toggle_pill_button(
            p,
            "quick-look-mermaid-mode",
            "Source",
            label,
            is_source,
            hair,
            AppState::toggle_mermaid_view_mode,
        ));
    }

    if let Some(mode) = diff_mode {
        let is_split = mode == DiffMode::Split;
        let label = if is_split {
            "Split Diff Layout: On (switch to Unified)"
        } else {
            "Split Diff Layout: Off (switch to Split)"
        };
        actions = actions.child(toggle_pill_button(
            p,
            "quick-look-diff-mode",
            "Split",
            label,
            is_split,
            hair,
            AppState::toggle_diff_view_mode,
        ));
    }

    if show_wrap {
        let caption = if preview_wrap {
            "Wrap: On"
        } else {
            "Wrap: Off"
        };
        let label = if preview_wrap {
            "Line Wrap: On (Option+Z)"
        } else {
            "Line Wrap: Off (Option+Z)"
        };
        actions = actions.child(toggle_pill_button(
            p,
            "quick-look-wrap",
            caption,
            label,
            preview_wrap,
            hair,
            AppState::toggle_preview_wrap,
        ));
    }

    actions = actions.child(badge_action_button(
        p,
        "quick-look-close",
        "[Space] Close Preview",
        "Close Preview",
        true,
        p.text_secondary,
        hair,
        AppState::close_preview,
    ));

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

fn preview_body(p: &'static Palette, state: &AppState, preview: &PreviewState, hair: f32) -> El {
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

fn preview_status_placeholder(p: &'static Palette, key: &'static str, label: &'static str) -> El {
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

fn preview_error_body(p: &'static Palette, message: &str) -> El {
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
    p: &'static Palette,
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
        container = container.child(preview_truncated_banner(
            p,
            text_preview.shown_bytes,
            text_preview.total_bytes,
            hair,
        ));
    }

    let mut list = col().growth(GrowthSpec::default());
    if preview_wrap {
        list = list.w_full();
    }
    let list = list
        .virtual_rows_version((revision, preview_wrap))
        .virtual_rows_key_with(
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

static DARK_KIT: LazyLock<Kit> = LazyLock::new(|| Kit::neutral(true));

static MARKDOWN_STYLE: LazyLock<MarkdownStyle> = LazyLock::new(|| {
    let p = theme::dark_palette();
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
});

static MERMAID_STYLE: LazyLock<MarkdownStyle> = LazyLock::new(|| {
    MARKDOWN_STYLE
        .clone()
        .diagram_max_width(520.0)
        .diagram_min_scale(0.5)
});

fn preview_markdown_body(
    p: &'static Palette,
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
        container = container.child(preview_truncated_banner(
            p,
            md.shown_bytes,
            md.total_bytes,
            hair,
        ));
    }

    let mut md_builder = Markdown::from_shared(Arc::clone(&md.source))
        .key("quick-look-markdown-doc")
        .scroll_wide(true)
        .wrap_anywhere(true)
        .tasks_read_only()
        .missing_image(MissingImage::AltText)
        .on_link_tx(|s: &mut AppState, url: &str, tx: &mut rune::Tx| {
            let _ = s.open_markdown_link(url, tx);
        });
    // Only attach a custom `.images(...)` resolver when local images exist; omitting it enables
    // Rune's built-in Markdown render memoization cache on text-only Markdown files.
    if !md.images.is_empty() {
        let images = Arc::clone(&md.images);
        md_builder = md_builder.images(move |src| {
            images
                .iter()
                .find(|(raw, _)| raw == src)
                .map(|(_, img)| img.clone())
        });
    }
    let doc = md_builder.render(&MARKDOWN_STYLE);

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

fn preview_info_banner(p: &'static Palette, key: &'static str, message: String, hair: f32) -> El {
    row()
        .key(key)
        .role("status")
        .w_full()
        .px(16.0)
        .py(6.0)
        .fill(p.preview_banner_bg)
        .border_sides([0.0, 0.0, hair, 0.0], p.border_subtle)
        .child(
            text(message)
                .font(theme::FONT_META)
                .color(p.preview_banner_text)
                .truncate(),
        )
}

fn preview_truncated_banner(
    p: &'static Palette,
    shown_bytes: usize,
    total_bytes: u64,
    hair: f32,
) -> El {
    let shown = fs::format_bytes(shown_bytes as u64);
    let total = fs::format_bytes(total_bytes);
    preview_info_banner(
        p,
        "quick-look-truncated",
        format!("Showing first {shown} of {total} (truncated for fast preview)"),
        hair,
    )
}

fn preview_mermaid_body(
    p: &'static Palette,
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
    match mermaid::try_drawing(&mmd.source, &MERMAID_STYLE, 520.0) {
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
    p: &'static Palette,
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

    let diff_el = DiffView::new(
        |s: &AppState| &s.diff_preview_state,
        |s: &mut AppState| &mut s.diff_preview_state,
    )
    .key(preview.scroll_key())
    .build(state, &DARK_KIT);

    container.child(col().w_full().grow(1.0).min_h(0.0).child(diff_el))
}

fn preview_ansi_log_body(
    p: &'static Palette,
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

    let log_el = LogView::new(|s: &AppState| &s.ansi_log_state)
        .style(theme::FONT_CODE)
        .wrap(preview_wrap)
        .wrap_anywhere(preview_wrap)
        .line_numbers(true)
        .plain()
        .pad_x(16.0)
        .pad_y(12.0)
        .label(format!("ANSI log preview of {}", preview.entry_name))
        .build(state, &DARK_KIT)
        .key(preview.scroll_key());

    container.child(col().w_full().grow(1.0).min_h(0.0).child(log_el))
}

fn preview_image_body(
    p: &'static Palette,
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

fn preview_pdf_body(
    p: &'static Palette,
    preview: &PreviewState,
    pdf: &PdfDocumentPreview,
    hair: f32,
) -> El {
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

        let prev_btn = badge_action_button(
            p,
            "quick-look-pdf-prev",
            "◀ Prev",
            "Previous PDF page (Left Arrow)",
            can_prev,
            p.text_primary,
            hair,
            |s, tx| {
                let _ = s.pdf_prev_page(tx);
            },
        );
        let next_btn = badge_action_button(
            p,
            "quick-look-pdf-next",
            "Next ▶",
            "Next PDF page (Right Arrow)",
            can_next,
            p.text_primary,
            hair,
            |s, tx| {
                let _ = s.pdf_next_page(tx);
            },
        );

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

fn preview_media_body(
    p: &'static Palette,
    preview: &PreviewState,
    media: &MediaPreview,
    hair: f32,
) -> El {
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
                .fill(p.video_stage_bg)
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

    let mut time_label = String::with_capacity(20);
    let _ = write!(
        &mut time_label,
        "{} / {}",
        preview::format_media_duration(shown_time),
        preview::format_media_duration(duration)
    );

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
        .build(&DARK_KIT);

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

    let back_btn = badge_action_button(
        p,
        "quick-look-media-back",
        "-5s",
        "Seek back 5 seconds (Left Arrow)",
        can_seek,
        p.text_primary,
        hair,
        media_seek_back_action,
    );
    let forward_btn = badge_action_button(
        p,
        "quick-look-media-forward",
        "+5s",
        "Seek forward 5 seconds (Right Arrow)",
        can_seek,
        p.text_primary,
        hair,
        media_seek_forward_action,
    );

    let mute_btn = if has_sound {
        let mute_label = if is_muted {
            "Mute: On (click to unmute)"
        } else {
            "Mute: Off (click to mute)"
        };
        toggle_pill_button(
            p,
            "quick-look-media-mute",
            "Mute",
            mute_label,
            is_muted,
            hair,
            |s, tx| {
                let _ = s.media_toggle_mute(tx);
            },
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

pub(super) fn format_archive_summary(archive: &ArchivePreview) -> String {
    let mut out = preview::format_item_count(archive.total_entries);
    let _ = write!(
        &mut out,
        " • {} uncompressed",
        fs::format_bytes(archive.total_uncompressed)
    );
    if archive.total_uncompressed > 0 && archive.total_compressed < archive.total_uncompressed {
        let saved_pct = (u128::from(archive.total_uncompressed - archive.total_compressed) * 100)
            / u128::from(archive.total_uncompressed);
        if saved_pct > 0 {
            let _ = write!(&mut out, " • {saved_pct}% saved");
        }
    }
    out
}

fn preview_archive_body(
    p: &'static Palette,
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
        container = container.child(preview_info_banner(
            p,
            "quick-look-archive-truncated",
            format!("Showing first {shown} of {total} items (truncated for fast preview)"),
            hair,
        ));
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

                let (size_label, packed_label): (Cow<'static, str>, Cow<'static, str>) =
                    if entry.is_dir {
                        (Cow::Borrowed("--"), Cow::Borrowed("--"))
                    } else {
                        (
                            Cow::Owned(fs::format_bytes(entry.uncompressed_size)),
                            Cow::Owned(fs::format_bytes(entry.compressed_size)),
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
                            text(size_label.as_ref())
                                .font(theme::FONT_META)
                                .color(p.text_secondary),
                        ),
                    )
                    .child(
                        row().w(theme::SIZE_COL_WIDTH).justify_end().child(
                            text(packed_label.as_ref())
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
    p: &'static Palette,
    preview: &PreviewState,
    meta: &MetadataPreview,
    error_note: Option<String>,
    hair: f32,
) -> El {
    if error_note.is_none()
        && let Some(thumb) = meta.thumbnail.as_ref()
        && let ImageStatus::Ready([width, height]) = thumb.status
    {
        return preview_thumbnail_hybrid_body(
            p,
            preview,
            meta,
            &thumb.image,
            [width, height],
            hair,
        );
    }

    let icon = entry_icon(p, preview.entry_kind, false);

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
        .child(metadata_row(p, "Kind", &meta.kind_label, None));

    if let Some(items) = &meta.item_count_label {
        card = card.child(metadata_row(p, "Contents", items, None));
    }

    if let Some(dir_size_label) = meta.dir_size.format_row_label() {
        card = card.child(metadata_row(
            p,
            "Size",
            &dir_size_label,
            Some("quick-look-metadata-size"),
        ));
    } else if meta.item_count_label.is_none() {
        card = card.child(metadata_row(
            p,
            "Size",
            &meta.size_label,
            Some("quick-look-metadata-size"),
        ));
    }

    if let Some(packed) = &meta.packed_label {
        card = card.child(metadata_row(
            p,
            "Packed",
            packed,
            Some("quick-look-metadata-packed"),
        ));
    }

    card = card
        .child(metadata_row(p, "Modified", &meta.modified_label, None))
        .child(metadata_row(
            p,
            "Permissions",
            &meta.permissions_label,
            None,
        ))
        .child(metadata_row(p, "Location", &meta.display_path, None));

    let partial_note = meta.dir_size.partial_note();
    let combined_note: Option<Cow<'_, str>> = match (partial_note, meta.note.as_deref()) {
        (Some(partial), Some(note)) => Some(Cow::Owned(format!("{partial}. {note}"))),
        (Some(partial), None) => Some(Cow::Owned(partial)),
        (None, Some(note)) => Some(Cow::Borrowed(note)),
        (None, None) => None,
    };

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
    } else if let Some(note) = combined_note {
        card = card.child(
            col()
                .key("quick-look-metadata-note")
                .w_full()
                .px(12.0)
                .py(8.0)
                .radius(6.0)
                .fill(p.preview_banner_bg)
                .child(
                    text(note.as_ref())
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

fn preview_thumbnail_hybrid_body(
    p: &'static Palette,
    preview: &PreviewState,
    meta: &MetadataPreview,
    image: &rune::Image,
    [width, height]: [u32; 2],
    hair: f32,
) -> El {
    let stage = col()
        .key("quick-look-thumbnail-stage")
        .w_full()
        .grow(1.0)
        .min_h(160.0)
        .px(20.0)
        .py(16.0)
        .center()
        .child(
            col()
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .padding(12.0)
                .center()
                .radius(8.0)
                .fill(p.preview_card_bg)
                .border_sides([hair, hair, hair, hair], p.border_subtle)
                .child(
                    el().key("quick-look-thumbnail-canvas")
                        .role("img")
                        .label(format!(
                            "{} thumbnail ({width} × {height} px)",
                            preview.entry_name
                        ))
                        .w_full()
                        .grow(1.0)
                        .min_h(0.0)
                        .radius(4.0)
                        .clip_rounded(4.0)
                        .pixels_fit(image.pixels(), SurfaceFit::Fit),
                ),
        );

    let meta_strip = col()
        .key("quick-look-thumbnail-meta")
        .w_full()
        .px(20.0)
        .py(14.0)
        .gap(6.0)
        .fill(p.preview_card_bg)
        .border_sides([hair.max(1.0), 0.0, 0.0, 0.0], p.border_subtle)
        .child(metadata_row(p, "Kind", &meta.kind_label, None))
        .child(metadata_row(
            p,
            "Size",
            &meta.size_label,
            Some("quick-look-metadata-size"),
        ))
        .child(metadata_row(p, "Modified", &meta.modified_label, None))
        .child(metadata_row(p, "Location", &meta.display_path, None))
        .child(
            text("Quick Look thumbnail — press Return to open with the default macOS app.")
                .key("quick-look-thumbnail-hint")
                .font(theme::FONT_META)
                .color(p.text_muted)
                .truncate(),
        );

    col()
        .key("quick-look-thumbnail-body")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .child(stage)
        .child(meta_strip)
}

fn media_seek_back_action(s: &mut AppState, tx: &mut rune::Tx) {
    let _ = s.media_seek_relative(-MEDIA_SEEK_STEP_SECS, tx);
}

fn media_seek_forward_action(s: &mut AppState, tx: &mut rune::Tx) {
    let _ = s.media_seek_relative(MEDIA_SEEK_STEP_SECS, tx);
}

fn metadata_row(
    p: &'static Palette,
    label: &'static str,
    value: &str,
    value_key: Option<&'static str>,
) -> El {
    let mut val = text(value)
        .grow(1.0)
        .min_w(0.0)
        .font(theme::FONT_META)
        .color(p.text_primary)
        .truncate();
    if let Some(key) = value_key {
        val = val.key(key);
    }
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
        .child(val)
}
