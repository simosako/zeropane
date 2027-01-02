//! Dark visual palette, typography tokens, and lightweight vector icons calibrated to `design/mock.jpg`.

use std::sync::LazyLock;

use rune::{Color, El, LineCap, Path, Shape, TextStyle, canvas};

/// Calibrated dark-theme colors decoded cleanly from sRGB hex into Rune's linear `Color`.
#[derive(Clone, Copy, Debug)]
pub struct Palette {
    pub titlebar_bg: Color,
    pub toolbar_bg: Color,
    pub pane_bg: Color,
    pub pane_header_bg: Color,
    pub statusbar_bg: Color,
    pub border: Color,
    pub border_subtle: Color,
    pub row_hover: Color,
    pub row_press: Color,
    pub row_selected_active: Color,
    pub row_selected_inactive: Color,
    pub text_primary: Color,
    pub text_secondary: Color,
    pub text_muted: Color,
    pub text_on_accent: Color,
    pub icon_folder: Color,
    pub icon_folder_muted: Color,
    pub icon_file: Color,
    pub icon_app: Color,
    pub active_accent: Color,
    pub error_bg: Color,
    pub error_border: Color,
    pub error_text: Color,
    pub preview_bg: Color,
    pub preview_header_bg: Color,
    pub preview_card_bg: Color,
    pub preview_badge_bg: Color,
    pub preview_badge_hover: Color,
    pub preview_badge_press: Color,
    pub preview_banner_bg: Color,
    pub preview_banner_text: Color,
    pub code_text: Color,
    pub conflict_bg: Color,
    pub conflict_border: Color,
    pub conflict_accent: Color,
    pub btn_primary_bg: Color,
    pub btn_primary_hover: Color,
    pub btn_primary_press: Color,
    pub btn_danger_bg: Color,
    pub btn_danger_hover: Color,
    pub btn_danger_press: Color,
    pub btn_danger_text: Color,
    pub drag_copy_badge_bg: Color,
    pub drag_copy_badge_text: Color,
    pub video_stage_bg: Color,
}

/// Syntax-highlighting token colors tuned for dark Quick Look code previews (`design/mock.jpg`).
#[derive(Clone, Copy, Debug)]
pub struct SyntaxPalette {
    pub default: Color,
    pub keyword: Color,
    pub string: Color,
    pub comment: Color,
    pub function: Color,
    pub type_name: Color,
    pub number: Color,
    pub constant: Color,
    pub attribute: Color,
    pub property: Color,
    pub operator: Color,
    pub tag: Color,
    pub diff_plus: Color,
    pub diff_minus: Color,
}

static DARK_PALETTE: LazyLock<Palette> = LazyLock::new(|| Palette {
    titlebar_bg: Color::srgb(0x26282C),
    toolbar_bg: Color::srgb(0x212327),
    pane_bg: Color::srgb(0x1C1E22),
    pane_header_bg: Color::srgb(0x1F2126),
    statusbar_bg: Color::srgb(0x212327),
    border: Color::srgb(0x32353D),
    border_subtle: Color::srgb(0x282B32),
    row_hover: Color::srgb(0x252830),
    row_press: Color::srgb(0x2B2F38),
    row_selected_active: Color::srgb(0x0D6CE8),
    row_selected_inactive: Color::srgb(0x2B2F3A),
    text_primary: Color::srgb(0xE6E8EC),
    text_secondary: Color::srgb(0x99A0AD),
    text_muted: Color::srgb(0x6D7482),
    text_on_accent: Color::srgb(0xFFFFFF),
    icon_folder: Color::srgb(0x4BA3FF),
    icon_folder_muted: Color::srgb(0x3E7EC2),
    icon_file: Color::srgb(0x9BA3B2),
    icon_app: Color::srgb(0x6EC6FF),
    active_accent: Color::srgb(0x3B8BFF),
    error_bg: Color::srgb(0x2E1F23),
    error_border: Color::srgb(0x6B323B),
    error_text: Color::srgb(0xF49BA3),
    preview_bg: Color::srgb(0x1D222B),
    preview_header_bg: Color::srgb(0x20252F),
    preview_card_bg: Color::srgb(0x242A35),
    preview_badge_bg: Color::srgb(0x2B313E),
    preview_badge_hover: Color::srgb(0x343C4C),
    preview_badge_press: Color::srgb(0x3C4557),
    preview_banner_bg: Color::srgb(0x282F3D),
    preview_banner_text: Color::srgb(0xB8C3D6),
    code_text: Color::srgb(0xDCE2EC),
    conflict_bg: Color::srgb(0x282522),
    conflict_border: Color::srgb(0x7A5A2B),
    conflict_accent: Color::srgb(0xE8B056),
    btn_primary_bg: Color::srgb(0x0D6CE8),
    btn_primary_hover: Color::srgb(0x1E7BF5),
    btn_primary_press: Color::srgb(0x0A5CC7),
    btn_danger_bg: Color::srgb(0x52262C),
    btn_danger_hover: Color::srgb(0x6B2F37),
    btn_danger_press: Color::srgb(0x3F1C21),
    btn_danger_text: Color::srgb(0xFAD2D6),
    drag_copy_badge_bg: Color::srgb(0x1E8E4E),
    drag_copy_badge_text: Color::srgb(0xFFFFFF),
    video_stage_bg: Color::srgb(0x101319),
});

static DARK_SYNTAX_PALETTE: LazyLock<SyntaxPalette> = LazyLock::new(|| SyntaxPalette {
    default: Color::srgb(0xDCE2EC),
    keyword: Color::srgb(0xC792EA),
    string: Color::srgb(0x7FD4B0),
    comment: Color::srgb(0x747E91),
    function: Color::srgb(0x6DB6FF),
    type_name: Color::srgb(0xF0C674),
    number: Color::srgb(0xF6B26B),
    constant: Color::srgb(0xF6B26B),
    attribute: Color::srgb(0xE0A86A),
    property: Color::srgb(0x9AD1FF),
    operator: Color::srgb(0xA6B2C5),
    tag: Color::srgb(0xF07178),
    diff_plus: Color::srgb(0x7FD4B0),
    diff_minus: Color::srgb(0xF48A92),
});

/// Returns the default dark palette aligned with `design/mock.jpg`.
#[must_use]
pub fn dark_palette() -> &'static Palette {
    &DARK_PALETTE
}

/// Returns the dark syntax-highlighting palette aligned with `design/mock.jpg`.
#[must_use]
pub fn dark_syntax_palette() -> SyntaxPalette {
    *DARK_SYNTAX_PALETTE
}

/// Maps a `rune-highlights` Zed capture name to its dark-theme syntax color.
#[must_use]
pub fn syntax_color(token_name: &str, syntax: &SyntaxPalette) -> Color {
    match token_name {
        "link_uri" => return syntax.string,
        "constructor" => return syntax.function,
        "enum" | "variant" | "namespace" | "title" => return syntax.type_name,
        "number" => return syntax.number,
        "boolean" | "label" => return syntax.constant,
        "preproc" => return syntax.attribute,
        "variable.parameter" | "variable.special" | "link_text" => return syntax.property,
        "diff.plus" => return syntax.diff_plus,
        "diff.minus" => return syntax.diff_minus,
        "operator" => return syntax.operator,
        _ => {}
    }
    match token_name.split('.').next().unwrap_or(token_name) {
        "keyword" => syntax.keyword,
        "string" => syntax.string,
        "comment" => syntax.comment,
        "function" => syntax.function,
        "type" => syntax.type_name,
        "constant" => syntax.constant,
        "attribute" => syntax.attribute,
        "property" => syntax.property,
        "tag" | "selector" => syntax.tag,
        "punctuation" => syntax.operator,
        _ => syntax.default,
    }
}

// Typography tokens
pub const FONT_TITLE: TextStyle = TextStyle::new(13.0, 600.0);
pub const FONT_LABEL: TextStyle = TextStyle::new(12.5, 500.0);
pub const FONT_BODY: TextStyle = TextStyle::new(13.0, 400.0);
pub const FONT_META: TextStyle = TextStyle::new(11.5, 400.0);
pub const FONT_HEADER: TextStyle = TextStyle::new(11.5, 500.0);
pub const FONT_PREVIEW_TITLE: TextStyle = TextStyle::new(13.5, 600.0);
pub const FONT_CODE: TextStyle = TextStyle {
    line_height: CODE_LINE_HEIGHT,
    ..TextStyle::new(12.5, 400.0).mono()
};

// Layout dimensions
pub const TITLEBAR_HEIGHT: f32 = 34.0;
pub const PANE_HEADER_HEIGHT: f32 = 34.0;
pub const PREVIEW_HEADER_HEIGHT: f32 = 54.0;
pub const COLUMN_HEADER_HEIGHT: f32 = 26.0;
pub const CONFLICT_BANNER_HEIGHT: f32 = 44.0;
pub const STATUSBAR_HEIGHT: f32 = 28.0;
pub const CODE_LINE_HEIGHT: f32 = 20.0;
pub const SIZE_COL_WIDTH: f32 = 76.0;
pub const DATE_COL_WIDTH: f32 = 96.0;

static FOLDER_PATH: LazyLock<Path> = LazyLock::new(|| {
    Path::from_svg(
        "M 1.5 3.5 C 1.5 2.67 2.17 2 3 2 H 6.2 L 7.6 3.5 H 12.5 C 13.33 3.5 14 4.17 14 5 V 11.5 C 14 12.33 13.33 13 12.5 13 H 3 C 2.17 13 1.5 12.33 1.5 11.5 Z",
    )
});
static FILE_OUTLINE_PATH: LazyLock<Path> =
    LazyLock::new(|| Path::from_svg("M 3.2 1.8 H 9.2 L 12.2 4.8 V 13.2 H 3.2 Z"));
static FILE_FOLD_PATH: LazyLock<Path> = LazyLock::new(|| Path::from_svg("M 9.0 2.0 V 5.0 H 12.0"));
static APP_TILE_PATH: LazyLock<Path> = LazyLock::new(|| {
    Path::from_svg(
        "M 3.2 2 H 11.8 C 12.7 2 13.5 2.8 13.5 3.7 V 11.3 C 13.5 12.2 12.7 13 11.8 13 H 3.2 C 2.3 13 1.5 12.2 1.5 11.3 V 3.7 C 1.5 2.8 2.3 2 3.2 2 Z",
    )
});
static APP_SPARK_PATH: LazyLock<Path> =
    LazyLock::new(|| Path::from_svg("M 7.5 4.4 L 10.2 10.6 H 4.8 Z"));
static WARNING_TRIANGLE_PATH: LazyLock<Path> =
    LazyLock::new(|| Path::from_svg("M 7.5 2.0 L 13.4 12.6 H 1.6 Z"));
static WARNING_STEM_PATH: LazyLock<Path> = LazyLock::new(|| Path::from_svg("M 7.5 5.6 V 8.8"));
static WARNING_DOT_PATH: LazyLock<Path> = LazyLock::new(|| Path::from_svg("M 7.5 10.6 V 10.9"));
static BOOKMARK_RIBBON_PATH: LazyLock<Path> = LazyLock::new(|| {
    Path::from_svg(
        "M 3.0 1.8 H 10.0 C 10.45 1.8 10.8 2.15 10.8 2.6 V 11.4 L 6.5 8.8 L 2.2 11.4 V 2.6 C 2.2 2.15 2.55 1.8 3.0 1.8 Z",
    )
});

/// Renders a crisp 15×15 vector folder icon.
#[must_use]
pub fn folder_icon(color: Color) -> El {
    let shape = Shape::new().fill_path(&FOLDER_PATH, color);
    canvas(shape).size(15.0, 15.0).a11y_hidden()
}

/// Renders a crisp 15×15 vector document icon.
#[must_use]
pub fn file_icon(color: Color) -> El {
    let shape = Shape::new()
        .stroke_path(&FILE_OUTLINE_PATH, 1.25, LineCap::Round, color)
        .stroke_path(&FILE_FOLD_PATH, 1.15, LineCap::Round, color);
    canvas(shape).size(15.0, 15.0).a11y_hidden()
}

/// Renders a crisp 15×15 macOS application bundle icon (rounded app tile).
#[must_use]
pub fn app_icon(color: Color) -> El {
    let shape = Shape::new()
        .stroke_path(&APP_TILE_PATH, 1.25, LineCap::Round, color)
        .fill_path(&APP_SPARK_PATH, color);
    canvas(shape).size(15.0, 15.0).a11y_hidden()
}

/// Renders a crisp 15×15 vector warning triangle icon for conflict confirmation prompts.
#[must_use]
pub fn warning_icon(color: Color) -> El {
    let shape = Shape::new()
        .stroke_path(&WARNING_TRIANGLE_PATH, 1.25, LineCap::Round, color)
        .stroke_path(&WARNING_STEM_PATH, 1.35, LineCap::Round, color)
        .stroke_path(&WARNING_DOT_PATH, 1.6, LineCap::Round, color);
    canvas(shape).size(15.0, 15.0).a11y_hidden()
}

/// Renders a crisp 13×13 bookmark ribbon icon (filled when the current folder is bookmarked).
#[must_use]
pub fn bookmark_icon(color: Color, filled: bool) -> El {
    let shape = if filled {
        Shape::new().fill_path(&BOOKMARK_RIBBON_PATH, color)
    } else {
        Shape::new().stroke_path(&BOOKMARK_RIBBON_PATH, 1.2, LineCap::Round, color)
    };
    canvas(shape).size(13.0, 13.0).a11y_hidden()
}
