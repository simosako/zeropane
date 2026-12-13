//! Opposite-pane Quick Look preview models, file classification, bounded syntax-highlighted
//! text loading, and off-thread metadata extraction.

use std::fs::{self, File};
use std::io::Read;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use rune::{Image, Span};
use rune_highlights::{Highlighter, Lang};

use crate::fs::{self as zfs, DirEntry, EntryKind};
use crate::pane::PaneSide;
use crate::theme;

/// Maximum bytes read from a text or source code file for Quick Look preview (256 KiB).
pub const TEXT_PREVIEW_MAX_BYTES: usize = 256 * 1024;

/// Maximum UTF-8 bytes rendered on a single code line before truncating with `…`.
pub const MAX_LINE_BYTES: usize = 1024;

/// Prefix length inspected for NUL bytes when sniffing binary files.
pub const BINARY_SNIFF_BYTES: usize = 8 * 1024;

/// Maximum directory entries counted during metadata preview so large folders stay instant.
pub const DIR_COUNT_LIMIT: usize = 1_000;

/// Maximum display dimension (in logical points) requested for scaled Quick Look image decodes.
pub const IMAGE_PREVIEW_MAX_PT: f32 = 960.0;

/// High-level preview rendering classification for a filesystem entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PreviewKind {
    Code {
        lang: Lang,
        kind_label: &'static str,
    },
    PlainText {
        kind_label: &'static str,
    },
    Image {
        kind_label: &'static str,
    },
    Metadata {
        kind_label: &'static str,
    },
}

impl PreviewKind {
    /// Human-readable kind label shown in the Quick Look subtitle and metadata view.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Code { kind_label, .. }
            | Self::PlainText { kind_label }
            | Self::Image { kind_label }
            | Self::Metadata { kind_label } => kind_label,
        }
    }
}

/// One pre-highlighted monospace line ready for virtualized `rune::rich` rendering.
#[derive(Clone, Debug)]
pub struct HighlightedLine {
    pub text: String,
    pub spans: Vec<Span>,
}

/// Bounded UTF-8 text or syntax-highlighted source preview.
#[derive(Clone, Debug)]
pub struct TextPreview {
    pub lines: Vec<HighlightedLine>,
    pub total_bytes: u64,
    pub shown_bytes: usize,
    pub truncated: bool,
}

/// Observed decode lifecycle of an active scaled image preview.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ImageStatus {
    Pending,
    Ready([u32; 2]),
    Error(String),
}

/// Active scaled image preview handle paired with fallback metadata for error recovery.
#[derive(Clone, Debug)]
pub struct ImagePreview {
    pub image: Image,
    pub status: ImageStatus,
    pub fallback_meta: MetadataPreview,
}

/// Structured metadata view used for directories, `.app` bundles, binaries, and unsupported files.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MetadataPreview {
    pub kind_label: String,
    pub size_label: String,
    pub modified_label: String,
    pub permissions_label: String,
    pub item_count_label: Option<String>,
    pub display_path: String,
    pub note: Option<String>,
}

/// Body content currently rendered inside the Quick Look pane.
#[derive(Clone, Debug)]
pub enum PreviewContent {
    Loading,
    Text(TextPreview),
    Image(ImagePreview),
    Metadata(MetadataPreview),
    Empty,
    Error(String),
}

/// Active opposite-pane Quick Look preview state owned by `AppState`.
#[derive(Clone, Debug)]
pub struct PreviewState {
    /// Pane currently shadowed by the Quick Look preview (always opposite `AppState.active`).
    pub target_pane: PaneSide,
    /// Full path of the previewed entry (empty when active pane has no selection).
    pub source_path: PathBuf,
    /// Display name shown in `Quick Look: <name>`.
    pub entry_name: String,
    /// Entry classification used to choose the header/fallback icon.
    pub entry_kind: EntryKind,
    /// File byte size when known.
    pub file_size: Option<u64>,
    /// Human-readable file kind subtitle (e.g., `Rust source file`, `PNG image`, `Directory`).
    pub kind_label: String,
    /// Current rendered preview payload.
    pub content: PreviewContent,
    /// Monotonically incremented whenever preview content changes so virtualized code rows refresh.
    pub revision: u64,
}

impl PreviewState {
    /// Creates a new loading Quick Look state targeting `target_pane` for `entry`.
    #[must_use]
    pub fn loading_for_entry(target_pane: PaneSide, entry: &DirEntry, revision: u64) -> Self {
        let classified = classify_path(&entry.path, entry.kind);
        Self {
            target_pane,
            source_path: entry.path.clone(),
            entry_name: entry.name.clone(),
            entry_kind: entry.kind,
            file_size: entry.size_bytes,
            kind_label: classified.label().to_owned(),
            content: PreviewContent::Loading,
            revision,
        }
    }

    /// Creates an empty-selection Quick Look placeholder when the active directory has no entries.
    #[must_use]
    pub fn empty(target_pane: PaneSide, revision: u64) -> Self {
        Self {
            target_pane,
            source_path: PathBuf::new(),
            entry_name: "No selection".to_owned(),
            entry_kind: EntryKind::File,
            file_size: None,
            kind_label: "Empty directory".to_owned(),
            content: PreviewContent::Empty,
            revision,
        }
    }

    /// Builds a deterministic ready preview state (for headless scenes and tests).
    #[must_use]
    pub fn ready(
        target_pane: PaneSide,
        entry: &DirEntry,
        kind_label: impl Into<String>,
        content: PreviewContent,
    ) -> Self {
        Self {
            target_pane,
            source_path: entry.path.clone(),
            entry_name: entry.name.clone(),
            entry_kind: entry.kind,
            file_size: entry.size_bytes,
            kind_label: kind_label.into(),
            content,
            revision: 1,
        }
    }

    /// Formats the subtitle line beneath `Quick Look: <name>` (e.g., `2.6 KB • Rust source file`).
    #[must_use]
    pub fn subtitle(&self) -> String {
        let mut parts: Vec<String> = Vec::with_capacity(3);
        if let Some(bytes) = self.file_size {
            parts.push(zfs::format_bytes(bytes));
        }
        if !self.kind_label.is_empty() {
            parts.push(self.kind_label.clone());
        }
        if let PreviewContent::Image(img) = &self.content
            && let ImageStatus::Ready([w, h]) = img.status
        {
            parts.push(format!("{w} × {h} px"));
        }
        parts.join(" • ")
    }

    /// Stable scroll container key for scrollable preview content.
    #[must_use]
    pub const fn scroll_key(&self) -> &'static str {
        match self.target_pane {
            PaneSide::Left => "preview-left-scroll",
            PaneSide::Right => "preview-right-scroll",
        }
    }
}

/// Off-thread preview work result delivered via `rune::Latest<PreviewOutcome>`.
#[derive(Clone, Debug)]
pub struct PreviewOutcome {
    pub path: PathBuf,
    pub kind_label: String,
    pub file_size: Option<u64>,
    pub payload: PreviewPayload,
}

/// Concrete payload produced by the off-thread preview loader.
#[derive(Clone, Debug)]
pub enum PreviewPayload {
    Text(TextPreview),
    /// Signals the UI thread to kick off scaled decoding on `ImageCache` after debounce settles.
    StartImage {
        fallback_meta: MetadataPreview,
    },
    Metadata(MetadataPreview),
    Error(String),
}

/// Classifies `path` and `entry_kind` into code, plain text, image, or metadata fallback.
#[must_use]
pub fn classify_path(path: &Path, entry_kind: EntryKind) -> PreviewKind {
    match entry_kind {
        EntryKind::Parent => {
            return PreviewKind::Metadata {
                kind_label: "Parent directory",
            };
        }
        EntryKind::Directory => {
            return PreviewKind::Metadata {
                kind_label: "Directory",
            };
        }
        EntryKind::AppBundle => {
            return PreviewKind::Metadata {
                kind_label: "macOS Application",
            };
        }
        EntryKind::File => {}
    }

    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or_default();

    // Check special filenames first (dotfiles and extensionless build files).
    if let Some(kind) = classify_special_filename(file_name) {
        return kind;
    }

    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase);

    let Some(ext) = ext else {
        return PreviewKind::PlainText {
            kind_label: "Plain text",
        };
    };

    if let Some(kind_label) = classify_image_extension(&ext) {
        return PreviewKind::Image { kind_label };
    }

    if let Some(kind_label) = classify_unsupported_binary_extension(&ext) {
        return PreviewKind::Metadata { kind_label };
    }

    if let Some((lang, kind_label)) = classify_code_extension(&ext) {
        return PreviewKind::Code { lang, kind_label };
    }

    if let Some(lang) = Lang::from_name(&ext)
        && lang != Lang::PLAIN
    {
        return PreviewKind::Code {
            lang,
            kind_label: "Source file",
        };
    }

    PreviewKind::PlainText {
        kind_label: "Plain text",
    }
}

fn classify_special_filename(name: &str) -> Option<PreviewKind> {
    if name.eq_ignore_ascii_case(".DS_Store") {
        return Some(PreviewKind::Metadata {
            kind_label: "macOS metadata file",
        });
    }
    if name.eq_ignore_ascii_case("Cargo.lock") {
        return Some(PreviewKind::Code {
            lang: Lang::from_name("toml").unwrap_or(Lang::PLAIN),
            kind_label: "Cargo lockfile",
        });
    }
    if name.eq_ignore_ascii_case("Makefile") || name.eq_ignore_ascii_case("GNUmakefile") {
        return Some(PreviewKind::Code {
            lang: Lang::from_name("makefile").unwrap_or(Lang::PLAIN),
            kind_label: "Makefile",
        });
    }
    if name.eq_ignore_ascii_case("Dockerfile") || name.eq_ignore_ascii_case("Containerfile") {
        return Some(PreviewKind::Code {
            lang: Lang::from_name("dockerfile").unwrap_or(Lang::PLAIN),
            kind_label: "Dockerfile",
        });
    }
    if matches!(
        name,
        ".zshrc" | ".zprofile" | ".zshenv" | ".bashrc" | ".bash_profile" | ".profile"
    ) {
        return Some(PreviewKind::Code {
            lang: Lang::from_name("bash").unwrap_or(Lang::PLAIN),
            kind_label: "Shell configuration",
        });
    }
    if matches!(
        name,
        ".gitignore" | ".gitattributes" | ".editorconfig" | ".env" | "LICENSE" | "README"
    ) {
        return Some(PreviewKind::PlainText {
            kind_label: "Plain text",
        });
    }
    None
}

fn classify_image_extension(ext: &str) -> Option<&'static str> {
    match ext {
        "png" => Some("PNG image"),
        "jpg" | "jpeg" => Some("JPEG image"),
        "gif" => Some("GIF image"),
        "webp" => Some("WebP image"),
        "bmp" => Some("BMP image"),
        "ico" => Some("ICO icon"),
        "svg" | "svgz" => Some("SVG vector image"),
        _ => None,
    }
}

fn classify_unsupported_binary_extension(ext: &str) -> Option<&'static str> {
    match ext {
        "pdf" => Some("PDF document"),
        "dmg" => Some("macOS Disk Image"),
        "pkg" => Some("macOS Installer Package"),
        "zip" | "tar" | "gz" | "tgz" | "bz2" | "xz" | "zst" | "7z" | "rar" => Some("Archive file"),
        "mp3" | "m4a" | "wav" | "flac" | "ogg" | "aac" | "aiff" => Some("Audio file"),
        "mp4" | "mov" | "mkv" | "avi" | "webm" | "m4v" => Some("Video file"),
        "ttf" | "otf" | "woff" | "woff2" => Some("Font file"),
        "sqlite" | "sqlite3" | "db" => Some("Database file"),
        "wasm" | "o" | "a" | "dylib" | "so" | "exe" | "dll" | "bin" | "class" | "jar" => {
            Some("Binary file")
        }
        "icns" | "heic" | "heif" | "avif" | "psd" => Some("Image file"),
        _ => None,
    }
}

fn classify_code_extension(ext: &str) -> Option<(Lang, &'static str)> {
    let (alias, label) = match ext {
        "rs" => ("rust", "Rust source file"),
        "toml" => ("toml", "TOML configuration"),
        "md" | "markdown" => ("markdown", "Markdown document"),
        "json" | "jsonc" => ("json", "JSON document"),
        "json5" => ("json5", "JSON5 document"),
        "jsonl" => ("jsonl", "JSON Lines file"),
        "yaml" | "yml" => ("yaml", "YAML document"),
        "ts" | "mts" | "cts" => ("typescript", "TypeScript source file"),
        "tsx" => ("tsx", "TSX source file"),
        "js" | "mjs" | "cjs" => ("javascript", "JavaScript source file"),
        "jsx" => ("jsx", "JSX source file"),
        "py" => ("python", "Python source file"),
        "swift" => ("swift", "Swift source file"),
        "sh" | "bash" | "zsh" => ("bash", "Shell script"),
        "c" | "h" => ("c", "C source file"),
        "cc" | "cpp" | "cxx" | "hpp" | "hxx" | "hh" => ("cpp", "C++ source file"),
        "m" | "mm" => ("objc", "Objective-C source file"),
        "go" => ("go", "Go source file"),
        "java" => ("java", "Java source file"),
        "kt" | "kts" => ("kotlin", "Kotlin source file"),
        "rb" => ("ruby", "Ruby source file"),
        "html" | "htm" => ("html", "HTML document"),
        "css" => ("css", "CSS stylesheet"),
        "scss" => ("scss", "SCSS stylesheet"),
        "sql" => ("sql", "SQL script"),
        "xml" | "plist" | "xsd" => ("xml", "XML document"),
        "zig" | "zon" => ("zig", "Zig source file"),
        "lua" => ("lua", "Lua script"),
        "diff" | "patch" => ("diff", "Diff patch"),
        "wgsl" => ("wgsl", "WGSL shader"),
        "glsl" | "vert" | "frag" => ("glsl", "GLSL shader"),
        "dockerfile" => ("dockerfile", "Dockerfile"),
        "nix" => ("nix", "Nix expression"),
        _ => return None,
    };
    let lang = Lang::from_name(alias).unwrap_or(Lang::PLAIN);
    Some((lang, label))
}

/// Runs off the UI thread to build the preview outcome for a selected entry.
#[must_use]
pub fn load_preview(
    path: &Path,
    entry_kind: EntryKind,
    home_dir: Option<&Path>,
    now: SystemTime,
) -> PreviewOutcome {
    let classified = classify_path(path, entry_kind);

    match classified {
        PreviewKind::Code { lang, kind_label } => {
            load_text_or_binary_preview(path, lang, kind_label, home_dir, now)
        }
        PreviewKind::PlainText { kind_label } => {
            load_text_or_binary_preview(path, Lang::PLAIN, kind_label, home_dir, now)
        }
        PreviewKind::Image { kind_label } => load_image_handoff(path, kind_label, home_dir, now),
        PreviewKind::Metadata { kind_label } => {
            let note = match entry_kind {
                EntryKind::File => Some(
                    "Preview for this file type is not yet supported — press Return to open with the default macOS app."
                        .to_owned(),
                ),
                EntryKind::AppBundle => {
                    Some("Press Return to launch this macOS application.".to_owned())
                }
                EntryKind::Directory | EntryKind::Parent => None,
            };
            load_metadata_outcome(path, entry_kind, kind_label, home_dir, now, note)
        }
    }
}

fn load_image_handoff(
    path: &Path,
    kind_label: &'static str,
    home_dir: Option<&Path>,
    now: SystemTime,
) -> PreviewOutcome {
    let meta_outcome =
        load_metadata_outcome(path, EntryKind::File, kind_label, home_dir, now, None);
    match meta_outcome.payload {
        PreviewPayload::Metadata(fallback_meta) => PreviewOutcome {
            path: path.to_path_buf(),
            kind_label: kind_label.to_owned(),
            file_size: meta_outcome.file_size,
            payload: PreviewPayload::StartImage { fallback_meta },
        },
        PreviewPayload::Error(err) => PreviewOutcome {
            path: path.to_path_buf(),
            kind_label: kind_label.to_owned(),
            file_size: None,
            payload: PreviewPayload::Error(err),
        },
        other => PreviewOutcome {
            path: path.to_path_buf(),
            kind_label: kind_label.to_owned(),
            file_size: meta_outcome.file_size,
            payload: other,
        },
    }
}

/// Reads up to `TEXT_PREVIEW_MAX_BYTES` from `path`, falling back to binary metadata if needed.
#[must_use]
pub fn load_text_or_binary_preview(
    path: &Path,
    lang: Lang,
    kind_label: &'static str,
    home_dir: Option<&Path>,
    now: SystemTime,
) -> PreviewOutcome {
    let mut file = match File::open(path) {
        Ok(file) => file,
        Err(err) => {
            return PreviewOutcome {
                path: path.to_path_buf(),
                kind_label: kind_label.to_owned(),
                file_size: None,
                payload: PreviewPayload::Error(format_read_error(path, &err)),
            };
        }
    };

    let meta_len = file.metadata().ok().map(|m| m.len());
    let mut buf = Vec::with_capacity(
        meta_len
            .map_or(8 * 1024, |n| n.min(TEXT_PREVIEW_MAX_BYTES as u64) as usize)
            .min(TEXT_PREVIEW_MAX_BYTES + 1),
    );

    if let Err(err) = file
        .by_ref()
        .take((TEXT_PREVIEW_MAX_BYTES + 1) as u64)
        .read_to_end(&mut buf)
    {
        return PreviewOutcome {
            path: path.to_path_buf(),
            kind_label: kind_label.to_owned(),
            file_size: meta_len,
            payload: PreviewPayload::Error(format_read_error(path, &err)),
        };
    }

    let truncated = buf.len() > TEXT_PREVIEW_MAX_BYTES;
    if truncated {
        buf.truncate(TEXT_PREVIEW_MAX_BYTES);
    }

    let total_bytes = meta_len.unwrap_or(buf.len() as u64);

    // Reject obvious binary payloads containing NUL bytes in the sniff window.
    let sniff_len = buf.len().min(BINARY_SNIFF_BYTES);
    if buf[..sniff_len].contains(&0) {
        return load_metadata_outcome(
            path,
            EntryKind::File,
            "Binary file",
            home_dir,
            now,
            Some(
                "Binary content cannot be displayed as text — press Return to open with the default macOS app."
                    .to_owned(),
            ),
        );
    }

    let source = match decode_bounded_utf8(&buf, truncated) {
        Some(text) => text,
        None => {
            return load_metadata_outcome(
                path,
                EntryKind::File,
                "Binary file",
                home_dir,
                now,
                Some(
                    "Non-UTF-8 content cannot be displayed as text — press Return to open with the default macOS app."
                        .to_owned(),
                ),
            );
        }
    };

    let preview = highlight_text_source(source, lang, total_bytes, truncated);
    PreviewOutcome {
        path: path.to_path_buf(),
        kind_label: kind_label.to_owned(),
        file_size: Some(total_bytes),
        payload: PreviewPayload::Text(preview),
    }
}

/// Decodes `buf` as UTF-8, trimming an incomplete trailing multi-byte sequence when `truncated`.
fn decode_bounded_utf8(buf: &[u8], truncated: bool) -> Option<&str> {
    match std::str::from_utf8(buf) {
        Ok(s) => Some(s),
        Err(err) if truncated && err.error_len().is_none() => {
            // Cut fell mid-character at the read cap; keep the valid UTF-8 prefix.
            std::str::from_utf8(&buf[..err.valid_up_to()]).ok()
        }
        Err(_) => None,
    }
}

/// Highlights `source` using `rune-highlights` and builds virtual-row-ready lines with capped width.
#[must_use]
pub fn highlight_text_source(
    source: &str,
    lang: Lang,
    total_bytes: u64,
    truncated: bool,
) -> TextPreview {
    let syntax = theme::dark_syntax_palette();
    let tokens = if lang == Lang::PLAIN || source.is_empty() {
        Vec::new()
    } else {
        // Fresh short-lived highlighter drops its linear memory immediately after lexing.
        let mut highlighter = Highlighter::new();
        highlighter.highlight(lang, source)
    };

    let mut lines = Vec::new();
    let bytes = source.as_bytes();
    let mut line_start = 0usize;
    let mut tok_idx = 0usize;

    while line_start <= bytes.len() {
        let mut line_end = line_start;
        while line_end < bytes.len() && bytes[line_end] != b'\n' {
            line_end += 1;
        }
        let content_end = if line_end > line_start && bytes[line_end - 1] == b'\r' {
            line_end - 1
        } else {
            line_end
        };

        while tok_idx < tokens.len() && tokens[tok_idx].0.end <= line_start {
            tok_idx += 1;
        }

        let raw_line = &source[line_start..content_end];
        let highlighted = build_highlighted_line(raw_line, line_start, &tokens[tok_idx..], &syntax);
        lines.push(highlighted);

        if line_end >= bytes.len() {
            break;
        }
        line_start = line_end + 1;
        // Avoid trailing phantom blank row after a final newline.
        if line_start == bytes.len() {
            break;
        }
    }

    if lines.is_empty() {
        lines.push(HighlightedLine {
            text: String::new(),
            spans: Vec::new(),
        });
    }

    TextPreview {
        lines,
        total_bytes,
        shown_bytes: source.len(),
        truncated,
    }
}

fn build_highlighted_line(
    raw_line: &str,
    line_start: usize,
    tokens: &[(std::ops::Range<usize>, rune_highlights::Token)],
    syntax: &theme::SyntaxPalette,
) -> HighlightedLine {
    let mut expanded = String::with_capacity(raw_line.len().min(MAX_LINE_BYTES));
    let mut byte_map = vec![0usize; raw_line.len() + 1];
    let mut raw_prefix_end = 0usize;
    let mut line_truncated = false;

    for (byte_idx, ch) in raw_line.char_indices() {
        let char_len = ch.len_utf8();
        let expanded_len = if ch == '\t' { 4 } else { char_len };
        if expanded.len() + expanded_len > MAX_LINE_BYTES {
            line_truncated = true;
            break;
        }

        let out_start = expanded.len();
        if ch == '\t' {
            expanded.push_str("    ");
        } else {
            expanded.push(ch);
        }
        let out_end = expanded.len();

        for slot in &mut byte_map[byte_idx..byte_idx + char_len] {
            *slot = out_start;
        }
        raw_prefix_end = byte_idx + char_len;
        byte_map[raw_prefix_end] = out_end;
    }

    let capped_end_abs = line_start + raw_prefix_end;
    let mut spans = Vec::new();
    for (range, tok) in tokens {
        if range.start >= capped_end_abs {
            break;
        }
        let start_abs = range.start.max(line_start);
        let end_abs = range.end.min(capped_end_abs);
        if start_abs >= end_abs {
            continue;
        }
        let mapped_start = byte_map[start_abs - line_start];
        let mapped_end = byte_map[end_abs - line_start];
        if mapped_start < mapped_end {
            spans.push(
                Span::new(mapped_start, mapped_end).color(theme::syntax_color(tok.name(), syntax)),
            );
        }
    }

    if line_truncated {
        expanded.push('…');
    }

    HighlightedLine {
        text: expanded,
        spans,
    }
}

/// Gathers filesystem metadata (size, modified time, POSIX mode, bounded dir count) off-thread.
#[must_use]
pub fn load_metadata_outcome(
    path: &Path,
    entry_kind: EntryKind,
    kind_label: &str,
    home_dir: Option<&Path>,
    now: SystemTime,
    note: Option<String>,
) -> PreviewOutcome {
    let metadata = match fs::metadata(path).or_else(|_| fs::symlink_metadata(path)) {
        Ok(meta) => meta,
        Err(err) => {
            return PreviewOutcome {
                path: path.to_path_buf(),
                kind_label: kind_label.to_owned(),
                file_size: None,
                payload: PreviewPayload::Error(format_read_error(path, &err)),
            };
        }
    };

    let file_size = if entry_kind == EntryKind::File {
        Some(metadata.len())
    } else {
        None
    };

    let size_label = match file_size {
        Some(bytes) => format!("{} ({bytes} bytes)", zfs::format_bytes(bytes)),
        None => "--".to_owned(),
    };

    let modified_label = zfs::format_modified(metadata.modified().ok(), now);
    let permissions_label = format_posix_permissions(metadata.permissions().mode());
    let item_count_label = match entry_kind {
        EntryKind::Directory | EntryKind::Parent => count_directory_items_bounded(path),
        EntryKind::AppBundle | EntryKind::File => None,
    };

    PreviewOutcome {
        path: path.to_path_buf(),
        kind_label: kind_label.to_owned(),
        file_size,
        payload: PreviewPayload::Metadata(MetadataPreview {
            kind_label: kind_label.to_owned(),
            size_label,
            modified_label,
            permissions_label,
            item_count_label,
            display_path: zfs::abbreviate_home(path, home_dir),
            note,
        }),
    }
}

/// Counts entries in `dir` up to `DIR_COUNT_LIMIT` so large folders never stall Quick Look.
fn count_directory_items_bounded(dir: &Path) -> Option<String> {
    let entries = fs::read_dir(dir).ok()?;
    let mut count = 0usize;
    for entry in entries {
        if entry.is_err() {
            continue;
        }
        count += 1;
        if count > DIR_COUNT_LIMIT {
            return Some(format!("{DIR_COUNT_LIMIT}+ items"));
        }
    }
    let noun = if count == 1 { "item" } else { "items" };
    Some(format!("{count} {noun}"))
}

/// Formats UNIX permission bits as `rwxr-xr-x (0755)`.
#[must_use]
pub fn format_posix_permissions(mode: u32) -> String {
    let bits = mode & 0o777;
    let mut text = String::with_capacity(16);
    for shift in [6, 3, 0] {
        let triad = (bits >> shift) & 0o7;
        text.push(if triad & 0o4 != 0 { 'r' } else { '-' });
        text.push(if triad & 0o2 != 0 { 'w' } else { '-' });
        text.push(if triad & 0o1 != 0 { 'x' } else { '-' });
    }
    format!("{text} ({bits:04o})")
}

fn format_read_error(path: &Path, err: &std::io::Error) -> String {
    match err.kind() {
        std::io::ErrorKind::PermissionDenied => {
            format!("Permission denied: {}", path.display())
        }
        std::io::ErrorKind::NotFound => format!("Item not found: {}", path.display()),
        _ => format!("Cannot preview {}: {err}", path.display()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::UNIX_EPOCH;

    fn temp_test_dir(tag: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let dir = std::env::temp_dir().join(format!(
            "zeropane-preview-test-{tag}-{}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).expect("create temp test dir");
        dir
    }

    #[test]
    fn classify_path_recognizes_code_images_apps_and_binaries() {
        assert!(matches!(
            classify_path(Path::new("/work/main.rs"), EntryKind::File),
            PreviewKind::Code {
                kind_label: "Rust source file",
                ..
            }
        ));
        assert!(matches!(
            classify_path(Path::new("/work/Cargo.toml"), EntryKind::File),
            PreviewKind::Code {
                kind_label: "TOML configuration",
                ..
            }
        ));
        assert!(matches!(
            classify_path(Path::new("/work/Cargo.lock"), EntryKind::File),
            PreviewKind::Code {
                kind_label: "Cargo lockfile",
                ..
            }
        ));
        assert!(matches!(
            classify_path(Path::new("/work/photo.JPG"), EntryKind::File),
            PreviewKind::Image {
                kind_label: "JPEG image"
            }
        ));
        assert!(matches!(
            classify_path(Path::new("/work/logo.svg"), EntryKind::File),
            PreviewKind::Image {
                kind_label: "SVG vector image"
            }
        ));
        assert!(matches!(
            classify_path(Path::new("/work/README.txt"), EntryKind::File),
            PreviewKind::PlainText {
                kind_label: "Plain text"
            }
        ));
        assert!(matches!(
            classify_path(Path::new("/work/zeropane.dmg"), EntryKind::File),
            PreviewKind::Metadata {
                kind_label: "macOS Disk Image"
            }
        ));
        assert!(matches!(
            classify_path(Path::new("/Applications/Safari.app"), EntryKind::AppBundle),
            PreviewKind::Metadata {
                kind_label: "macOS Application"
            }
        ));
        assert!(matches!(
            classify_path(Path::new("/work/src"), EntryKind::Directory),
            PreviewKind::Metadata {
                kind_label: "Directory"
            }
        ));
    }

    #[test]
    fn highlight_text_source_produces_colored_spans_and_handles_tabs_and_long_lines() {
        let src = "fn main() {\n\tlet msg = \"hello\";\n}\n";
        let rust_lang = Lang::from_name("rust").expect("rust lang");
        let preview = highlight_text_source(src, rust_lang, src.len() as u64, false);

        assert_eq!(preview.lines.len(), 3);
        assert_eq!(preview.lines[0].text, "fn main() {");
        assert!(
            !preview.lines[0].spans.is_empty(),
            "expected syntax highlight spans on Rust fn declaration"
        );
        // Tab expanded to 4 spaces
        assert_eq!(preview.lines[1].text, "    let msg = \"hello\";");
        assert!(
            preview.lines[1]
                .spans
                .iter()
                .all(|span| (span.end as usize) <= preview.lines[1].text.len()),
            "every span must stay within expanded UTF-8 line bounds"
        );

        // Plain text produces no syntax spans
        let plain = highlight_text_source("hello world", Lang::PLAIN, 11, false);
        assert_eq!(plain.lines.len(), 1);
        assert!(plain.lines[0].spans.is_empty());

        // Very long single line is capped cleanly at MAX_LINE_BYTES + ellipsis
        let long_line = "a".repeat(MAX_LINE_BYTES + 250);
        let capped = highlight_text_source(&long_line, Lang::PLAIN, long_line.len() as u64, false);
        assert!(capped.lines[0].text.ends_with('…'));
        assert_eq!(capped.lines[0].text.len(), MAX_LINE_BYTES + '…'.len_utf8());
    }

    #[test]
    fn load_text_preview_enforces_256k_cap_utf8_boundary_and_binary_fallback() {
        let dir = temp_test_dir("text-cap");

        // Multi-byte UTF-8 file exceeding TEXT_PREVIEW_MAX_BYTES where cut lands mid-codepoint.
        let mut large = String::with_capacity(TEXT_PREVIEW_MAX_BYTES + 64);
        large.push('x'); // offset by 1 so 3-byte Japanese chars cross 256 KiB boundary
        while large.len() < TEXT_PREVIEW_MAX_BYTES + 30 {
            large.push('あ');
        }
        let large_path = dir.join("large.txt");
        fs::write(&large_path, large.as_bytes()).expect("write large utf8 file");

        let outcome = load_preview(&large_path, EntryKind::File, None, SystemTime::now());
        match outcome.payload {
            PreviewPayload::Text(text) => {
                assert!(text.truncated);
                assert!(text.shown_bytes <= TEXT_PREVIEW_MAX_BYTES);
                assert_eq!(text.total_bytes, large.len() as u64);
            }
            other => panic!("expected Text preview, got {other:?}"),
        }

        // Binary file with NUL bytes falls back to Metadata("Binary file")
        let bin_path = dir.join("payload.dat");
        fs::write(&bin_path, b"\x7fELF\x00\x01\x02binary").expect("write binary");
        let bin_outcome = load_preview(&bin_path, EntryKind::File, None, SystemTime::now());
        match bin_outcome.payload {
            PreviewPayload::Metadata(meta) => {
                assert_eq!(meta.kind_label, "Binary file");
                assert!(meta.note.is_some());
            }
            other => panic!("expected Metadata fallback for binary, got {other:?}"),
        }

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn load_metadata_handles_directories_apps_permissions_and_missing_paths() {
        let dir = temp_test_dir("meta");
        fs::write(dir.join("a.txt"), b"hello").expect("write a.txt");
        fs::write(dir.join("b.txt"), b"world").expect("write b.txt");
        let app_dir = dir.join("Demo.app");
        fs::create_dir(&app_dir).expect("create app dir");

        let dir_outcome = load_preview(&dir, EntryKind::Directory, None, SystemTime::now());
        match dir_outcome.payload {
            PreviewPayload::Metadata(meta) => {
                assert_eq!(meta.kind_label, "Directory");
                assert_eq!(meta.item_count_label.as_deref(), Some("3 items"));
                assert!(meta.permissions_label.contains('('));
            }
            other => panic!("expected directory metadata, got {other:?}"),
        }

        let app_outcome = load_preview(&app_dir, EntryKind::AppBundle, None, SystemTime::now());
        match app_outcome.payload {
            PreviewPayload::Metadata(meta) => {
                assert_eq!(meta.kind_label, "macOS Application");
                assert_eq!(meta.item_count_label, None);
            }
            other => panic!("expected app metadata, got {other:?}"),
        }

        let missing = dir.join("does-not-exist.rs");
        let err_outcome = load_preview(&missing, EntryKind::File, None, SystemTime::now());
        match err_outcome.payload {
            PreviewPayload::Error(msg) => assert!(msg.contains("Item not found")),
            other => panic!("expected Error for missing path, got {other:?}"),
        }

        assert_eq!(format_posix_permissions(0o100_755), "rwxr-xr-x (0755)");
        assert_eq!(format_posix_permissions(0o100_644), "rw-r--r-- (0644)");

        let _ = fs::remove_dir_all(&dir);
    }
}
