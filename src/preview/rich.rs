//! Bounded UTF-8 text, syntax highlighting, Markdown, Mermaid, Diff, and ANSI log preview loaders.

use std::collections::HashSet;
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::SystemTime;

use rune::Span;
use rune_highlights::{Highlighter, Lang};
use rune_kit_core::ansi_log::AnsiLog;
use rune_kit_core::diff::{self, FileDiff, LineKind};
use rune_kit_core::markdown::{self, Block};

use crate::fs::{DirEntry, EntryKind};
use crate::location::Location;
use crate::theme;

use super::classify::{classify_image_extension, is_thumbnail_skipped};
use super::{
    AnsiLogLoaded, BINARY_SNIFF_BYTES, DiffLoaded, HighlightedLine, MARKDOWN_MAX_LOCAL_IMAGES,
    MAX_LINE_BYTES, MarkdownImageRef, MarkdownLoaded, MermaidLoaded, PreviewKind, PreviewOutcome,
    PreviewPayload, TEXT_PREVIEW_MAX_BYTES, TextPreview, build_remote_metadata,
    build_zip_metadata_with_note, format_read_error, load_metadata_outcome, write_count,
    write_thousands,
};

pub(super) fn write_diff_summary(
    out: &mut String,
    file_count: usize,
    additions: usize,
    deletions: usize,
) {
    write_count(out, file_count as u64, "file", "files");
    out.push_str(" • +");
    write_thousands(out, additions as u64);
    out.push_str(" −");
    write_thousands(out, deletions as u64);
}

/// Returns `true` when `source` contains at least one ANSI CSI escape prefix (`ESC [`).
#[must_use]
pub(super) fn contains_ansi_csi(source: &str) -> bool {
    source.as_bytes().windows(2).any(|w| w == b"\x1b[")
}

/// Counts total added and removed lines across parsed `FileDiff` entries.
#[must_use]
pub fn count_diff_lines(files: &[FileDiff]) -> (usize, usize) {
    let mut additions = 0usize;
    let mut deletions = 0usize;
    for file in files {
        for hunk in &file.hunks {
            for line in &hunk.lines {
                match line.kind {
                    LineKind::Added => additions += 1,
                    LineKind::Removed => deletions += 1,
                    LineKind::Context => {}
                }
            }
        }
    }
    (additions, deletions)
}

#[derive(Clone, Copy)]
pub(super) enum BinaryDecodeReason {
    NulByte,
    InvalidUtf8,
}

/// Validates bounded bytes as UTF-8, rejecting NUL bytes in the sniff window and trimming any
/// trailing incomplete UTF-8 sequence when truncated at the read cap.
fn decode_bounded_utf8(mut buf: Vec<u8>, truncated: bool) -> Result<String, BinaryDecodeReason> {
    let sniff_len = buf.len().min(BINARY_SNIFF_BYTES);
    if buf[..sniff_len].contains(&0) {
        return Err(BinaryDecodeReason::NulByte);
    }

    match String::from_utf8(buf) {
        Ok(source) => Ok(source),
        Err(err) if truncated && err.utf8_error().error_len().is_none() => {
            let valid_len = err.utf8_error().valid_up_to();
            buf = err.into_bytes();
            buf.truncate(valid_len);
            String::from_utf8(buf).map_err(|_| BinaryDecodeReason::InvalidUtf8)
        }
        Err(_) => Err(BinaryDecodeReason::InvalidUtf8),
    }
}

enum BoundedUtf8Outcome {
    Text {
        source: String,
        total_bytes: u64,
        truncated: bool,
    },
    Fallback(Box<PreviewOutcome>),
}

fn read_bounded_utf8_text(
    path: &Path,
    kind_label: &'static str,
    home_dir: Option<&Path>,
    now: SystemTime,
    allow_thumbnail_fallback: bool,
) -> BoundedUtf8Outcome {
    let mut file = match File::open(path) {
        Ok(file) => file,
        Err(err) => {
            return BoundedUtf8Outcome::Fallback(Box::new(PreviewOutcome::error(
                path,
                kind_label,
                None,
                format_read_error(path, &err),
            )));
        }
    };

    let meta_len = file.metadata().ok().map(|m| m.len());
    let cap = meta_len.map_or(8 * 1024, |n| {
        n.min((TEXT_PREVIEW_MAX_BYTES + 1) as u64) as usize
    });
    let mut buf = Vec::with_capacity(cap);

    if let Err(err) = file
        .by_ref()
        .take((TEXT_PREVIEW_MAX_BYTES + 1) as u64)
        .read_to_end(&mut buf)
    {
        return BoundedUtf8Outcome::Fallback(Box::new(PreviewOutcome::error(
            path,
            kind_label,
            meta_len,
            format_read_error(path, &err),
        )));
    }

    let truncated = buf.len() > TEXT_PREVIEW_MAX_BYTES;
    if truncated {
        buf.truncate(TEXT_PREVIEW_MAX_BYTES);
    }

    let total_bytes = meta_len.unwrap_or(buf.len() as u64);

    match decode_bounded_utf8(buf, truncated) {
        Ok(source) => BoundedUtf8Outcome::Text {
            source,
            total_bytes,
            truncated,
        },
        Err(BinaryDecodeReason::NulByte) => {
            BoundedUtf8Outcome::Fallback(Box::new(load_metadata_outcome(
                path,
                EntryKind::File,
                "Binary file",
                home_dir,
                now,
                Some(
                    "Binary content cannot be displayed as text — press Return to open with the default macOS app."
                        .to_owned(),
                ),
                allow_thumbnail_fallback,
            )))
        }
        Err(BinaryDecodeReason::InvalidUtf8) => {
            BoundedUtf8Outcome::Fallback(Box::new(load_metadata_outcome(
                path,
                EntryKind::File,
                "Binary file",
                home_dir,
                now,
                Some(
                    "Non-UTF-8 content cannot be displayed as text — press Return to open with the default macOS app."
                        .to_owned(),
                ),
                allow_thumbnail_fallback,
            )))
        }
    }
}

/// Builds a bounded text/code/Markdown/Mermaid/Diff/ANSI-log [`PreviewOutcome`] purely from
/// already-fetched/decompressed bytes, delegating NUL-byte or invalid-UTF-8 fallback metadata to
/// `on_binary`.
#[must_use]
fn build_bounded_bytes_text_outcome(
    location: Location,
    classified: PreviewKind,
    kind_label: &str,
    bytes: Vec<u8>,
    total_bytes: u64,
    truncated: bool,
    on_binary: impl FnOnce(BinaryDecodeReason) -> PreviewOutcome,
) -> PreviewOutcome {
    let source = match decode_bounded_utf8(bytes, truncated) {
        Ok(source) => source,
        Err(reason) => return on_binary(reason),
    };

    build_rich_outcome_from_source(
        location,
        classified,
        kind_label,
        source,
        total_bytes,
        truncated,
        Vec::new(),
    )
}

/// Builds a remote text/code/Markdown/Mermaid/Diff/ANSI-log [`PreviewOutcome`] purely from
/// bounded in-memory bytes fetched via SFTP prefix read (zero extra SFTP requests).
#[must_use]
pub(super) fn build_remote_text_outcome(
    entry: &DirEntry,
    classified: PreviewKind,
    remote_kind_label: &str,
    bytes: Vec<u8>,
    total_size: Option<u64>,
    truncated: bool,
) -> PreviewOutcome {
    let total_bytes = total_size
        .or(entry.size_bytes)
        .unwrap_or(bytes.len() as u64);
    let location = entry.path.clone();

    build_bounded_bytes_text_outcome(
        location.clone(),
        classified,
        remote_kind_label,
        bytes,
        total_bytes,
        truncated,
        |reason| {
            let note = match reason {
                BinaryDecodeReason::NulByte => {
                    "Remote binary content cannot be displayed as text.".to_owned()
                }
                BinaryDecodeReason::InvalidUtf8 => {
                    "Remote non-UTF-8 content cannot be displayed as text.".to_owned()
                }
            };
            let meta = build_remote_metadata(
                entry,
                Some("Remote Binary file"),
                Some(total_bytes),
                Some(note),
            );
            PreviewOutcome::for_location(
                location,
                "Remote Binary file",
                Some(total_bytes),
                PreviewPayload::Metadata(meta),
            )
        },
    )
}

/// Builds a virtual `.zip` text/code/Markdown/Mermaid/Diff/ANSI-log [`PreviewOutcome`] purely
/// from bounded in-memory decompressed bytes (zero local disk or nested archive image lookups).
#[must_use]
pub(super) fn build_zip_text_outcome(
    entry: &DirEntry,
    node: &crate::zip_fs::ZipVirtualNode,
    home_dir: Option<&Path>,
    classified: PreviewKind,
    zip_kind_label: &str,
    bytes: Vec<u8>,
    truncated: bool,
) -> PreviewOutcome {
    let total_bytes = node.uncompressed_size;
    let location = entry.path.clone();

    build_bounded_bytes_text_outcome(
        location.clone(),
        classified,
        zip_kind_label,
        bytes,
        total_bytes,
        truncated,
        |reason| {
            let note = match reason {
                BinaryDecodeReason::NulByte => {
                    "Binary content inside ZIP archive cannot be displayed as text.".to_owned()
                }
                BinaryDecodeReason::InvalidUtf8 => {
                    "Non-UTF-8 content inside ZIP archive cannot be displayed as text.".to_owned()
                }
            };
            let mut meta =
                build_zip_metadata_with_note(entry, Some(node), None, home_dir, Some(note));
            meta.kind_label = "Binary file (ZIP)".to_owned();
            PreviewOutcome::for_location(
                location,
                "Binary file (ZIP)",
                Some(total_bytes),
                PreviewPayload::Metadata(meta),
            )
        },
    )
}

fn build_rich_outcome_from_source(
    location: Location,
    classified: PreviewKind,
    kind_label: &str,
    source: String,
    total_bytes: u64,
    truncated: bool,
    markdown_local_images: Vec<MarkdownImageRef>,
) -> PreviewOutcome {
    match classified {
        PreviewKind::Markdown { .. } => {
            let shown_bytes = source.len();
            PreviewOutcome::for_location(
                location,
                kind_label,
                Some(total_bytes),
                PreviewPayload::Markdown(MarkdownLoaded {
                    source: Arc::from(source),
                    total_bytes,
                    shown_bytes,
                    truncated,
                    local_images: markdown_local_images,
                }),
            )
        }
        PreviewKind::Mermaid { .. } => {
            let shown_bytes = source.len();
            PreviewOutcome::for_location(
                location,
                kind_label,
                Some(total_bytes),
                PreviewPayload::Mermaid(MermaidLoaded {
                    source: Arc::from(source),
                    total_bytes,
                    shown_bytes,
                    truncated,
                }),
            )
        }
        PreviewKind::Diff { .. } => {
            let files = diff::parse(&source);
            if files.is_empty() {
                let lang = Lang::from_name("diff").unwrap_or(Lang::PLAIN);
                let preview = highlight_text_source(&source, lang, total_bytes, truncated);
                return PreviewOutcome::for_location(
                    location,
                    kind_label,
                    Some(total_bytes),
                    PreviewPayload::Text(preview),
                );
            }
            let file_count = files.len();
            let (additions, deletions) = count_diff_lines(&files);
            let shown_bytes = source.len();
            PreviewOutcome::for_location(
                location,
                kind_label,
                Some(total_bytes),
                PreviewPayload::Diff(Box::new(DiffLoaded {
                    files,
                    file_count,
                    additions,
                    deletions,
                    total_bytes,
                    shown_bytes,
                    truncated,
                })),
            )
        }
        PreviewKind::AnsiLog { .. } => PreviewOutcome::for_location(
            location,
            kind_label,
            Some(total_bytes),
            PreviewPayload::AnsiLog(Box::new(AnsiLogLoaded {
                log: AnsiLog::parse(&source),
                total_bytes,
                shown_bytes: source.len(),
                truncated,
            })),
        ),
        PreviewKind::PlainText { .. } => {
            if contains_ansi_csi(&source) {
                let ansi_label = if location.is_remote() {
                    "Remote ANSI log"
                } else if location.is_zip() {
                    "ANSI log (ZIP)"
                } else {
                    "ANSI log"
                };
                return PreviewOutcome::for_location(
                    location,
                    ansi_label,
                    Some(total_bytes),
                    PreviewPayload::AnsiLog(Box::new(AnsiLogLoaded {
                        log: AnsiLog::parse(&source),
                        total_bytes,
                        shown_bytes: source.len(),
                        truncated,
                    })),
                );
            }
            let preview = highlight_text_source(&source, Lang::PLAIN, total_bytes, truncated);
            PreviewOutcome::for_location(
                location,
                kind_label,
                Some(total_bytes),
                PreviewPayload::Text(preview),
            )
        }
        PreviewKind::Code { lang, .. } => {
            let preview = highlight_text_source(&source, lang, total_bytes, truncated);
            PreviewOutcome::for_location(
                location,
                kind_label,
                Some(total_bytes),
                PreviewPayload::Text(preview),
            )
        }
        _ => {
            let preview = highlight_text_source(&source, Lang::PLAIN, total_bytes, truncated);
            PreviewOutcome::for_location(
                location,
                kind_label,
                Some(total_bytes),
                PreviewPayload::Text(preview),
            )
        }
    }
}

/// Reads up to `TEXT_PREVIEW_MAX_BYTES` from a Markdown file and discovers bounded local images.
#[must_use]
pub(super) fn load_markdown_preview(
    path: &Path,
    kind_label: &'static str,
    home_dir: Option<&Path>,
    now: SystemTime,
) -> PreviewOutcome {
    match read_bounded_utf8_text(path, kind_label, home_dir, now, false) {
        BoundedUtf8Outcome::Fallback(outcome) => *outcome,
        BoundedUtf8Outcome::Text {
            source,
            total_bytes,
            truncated,
        } => {
            let local_images = extract_local_markdown_images(path.parent(), &source);
            let shown_bytes = source.len();
            PreviewOutcome::new(
                path,
                kind_label,
                Some(total_bytes),
                PreviewPayload::Markdown(MarkdownLoaded {
                    source: Arc::from(source),
                    total_bytes,
                    shown_bytes,
                    truncated,
                    local_images,
                }),
            )
        }
    }
}

pub(super) fn extract_local_markdown_images(
    base_dir: Option<&Path>,
    source: &str,
) -> Vec<MarkdownImageRef> {
    let blocks = markdown::parse(source);
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    collect_local_images_from_blocks(&blocks, base_dir, &mut seen, &mut out);
    out
}

fn collect_local_images_from_blocks<'a>(
    blocks: &'a [Block],
    base_dir: Option<&Path>,
    seen: &mut HashSet<&'a str>,
    out: &mut Vec<MarkdownImageRef>,
) {
    for block in blocks {
        if out.len() >= MARKDOWN_MAX_LOCAL_IMAGES {
            return;
        }
        match block {
            Block::Image { src, .. } => {
                if !seen.insert(src.as_str()) {
                    continue;
                }
                if let Some(resolved_path) = resolve_local_markdown_image(base_dir, src) {
                    out.push(MarkdownImageRef {
                        raw_src: src.clone(),
                        resolved_path,
                    });
                }
            }
            Block::List { items, .. } => {
                for item in items {
                    collect_local_images_from_blocks(item, base_dir, seen, out);
                    if out.len() >= MARKDOWN_MAX_LOCAL_IMAGES {
                        return;
                    }
                }
            }
            Block::Quote(inner) => {
                collect_local_images_from_blocks(inner, base_dir, seen, out);
            }
            _ => {}
        }
    }
}

fn starts_with_ignore_ascii_case(s: &str, prefix: &str) -> bool {
    s.as_bytes()
        .get(..prefix.len())
        .is_some_and(|head| head.eq_ignore_ascii_case(prefix.as_bytes()))
}

fn resolve_local_markdown_image(base_dir: Option<&Path>, raw_src: &str) -> Option<PathBuf> {
    let trimmed = raw_src.trim();
    if trimmed.is_empty() {
        return None;
    }

    // Reject remote or non-file URI schemes so previewing Markdown never performs network I/O.
    if starts_with_ignore_ascii_case(trimmed, "http://")
        || starts_with_ignore_ascii_case(trimmed, "https://")
        || starts_with_ignore_ascii_case(trimmed, "data:")
        || starts_with_ignore_ascii_case(trimmed, "mailto:")
        || starts_with_ignore_ascii_case(trimmed, "javascript:")
        || starts_with_ignore_ascii_case(trimmed, "ftp://")
    {
        return None;
    }

    let (candidate, prefer_decoded) = if starts_with_ignore_ascii_case(trimmed, "file://") {
        let rest = &trimmed[7..];
        let path_part = if starts_with_ignore_ascii_case(rest, "localhost/") {
            &rest[9..]
        } else {
            rest
        };
        (path_part, true)
    } else {
        (trimmed, false)
    };

    let candidate_no_frag = candidate.split(['#', '?']).next().unwrap_or(candidate);
    if candidate_no_frag.is_empty() {
        return None;
    }

    let check_path = |raw: &str| -> Option<PathBuf> {
        let path = Path::new(raw);
        let resolved = if path.is_absolute() {
            path.to_path_buf()
        } else {
            base_dir?.join(path)
        };
        let ext = resolved
            .extension()
            .and_then(|e| e.to_str())
            .map(str::to_ascii_lowercase)?;
        classify_image_extension(&ext)?;
        resolved.is_file().then_some(resolved)
    };

    if prefer_decoded {
        if let Some(decoded) = percent_decode_utf8(candidate_no_frag)
            && let Some(found) = check_path(&decoded)
        {
            return Some(found);
        }
        return check_path(candidate_no_frag);
    }

    if let Some(found) = check_path(candidate_no_frag) {
        return Some(found);
    }
    percent_decode_utf8(candidate_no_frag).and_then(|decoded| check_path(&decoded))
}

fn percent_decode_utf8(input: &str) -> Option<String> {
    if !input.as_bytes().contains(&b'%') {
        return None;
    }
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(hi), Some(lo)) = (hex_nibble(bytes[i + 1]), hex_nibble(bytes[i + 2]))
        {
            out.push((hi << 4) | lo);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8(out).ok()
}

fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// Reads up to `TEXT_PREVIEW_MAX_BYTES` from a standalone Mermaid file off the UI thread.
#[must_use]
pub(super) fn load_mermaid_preview(
    path: &Path,
    kind_label: &'static str,
    home_dir: Option<&Path>,
    now: SystemTime,
) -> PreviewOutcome {
    match read_bounded_utf8_text(path, kind_label, home_dir, now, false) {
        BoundedUtf8Outcome::Fallback(outcome) => *outcome,
        BoundedUtf8Outcome::Text {
            source,
            total_bytes,
            truncated,
        } => {
            let shown_bytes = source.len();
            PreviewOutcome::new(
                path,
                kind_label,
                Some(total_bytes),
                PreviewPayload::Mermaid(MermaidLoaded {
                    source: Arc::from(source),
                    total_bytes,
                    shown_bytes,
                    truncated,
                }),
            )
        }
    }
}

/// Reads and parses up to `TEXT_PREVIEW_MAX_BYTES` from a `.diff` / `.patch` file off the UI thread.
///
/// Falls back cleanly to syntax-highlighted text when the file parses to zero diff entries.
#[must_use]
pub(super) fn load_diff_preview(
    path: &Path,
    kind_label: &'static str,
    home_dir: Option<&Path>,
    now: SystemTime,
) -> PreviewOutcome {
    match read_bounded_utf8_text(path, kind_label, home_dir, now, false) {
        BoundedUtf8Outcome::Fallback(outcome) => *outcome,
        BoundedUtf8Outcome::Text {
            source,
            total_bytes,
            truncated,
        } => {
            let files = diff::parse(&source);
            if files.is_empty() {
                let lang = Lang::from_name("diff").unwrap_or(Lang::PLAIN);
                let preview = highlight_text_source(&source, lang, total_bytes, truncated);
                return PreviewOutcome::new(
                    path,
                    kind_label,
                    Some(total_bytes),
                    PreviewPayload::Text(preview),
                );
            }
            let file_count = files.len();
            let (additions, deletions) = count_diff_lines(&files);
            let shown_bytes = source.len();
            PreviewOutcome::new(
                path,
                kind_label,
                Some(total_bytes),
                PreviewPayload::Diff(Box::new(DiffLoaded {
                    files,
                    file_count,
                    additions,
                    deletions,
                    total_bytes,
                    shown_bytes,
                    truncated,
                })),
            )
        }
    }
}

fn build_ansi_log_outcome(
    path: &Path,
    kind_label: &str,
    source: &str,
    total_bytes: u64,
    truncated: bool,
) -> PreviewOutcome {
    PreviewOutcome::new(
        path,
        kind_label,
        Some(total_bytes),
        PreviewPayload::AnsiLog(Box::new(AnsiLogLoaded {
            log: AnsiLog::parse(source),
            total_bytes,
            shown_bytes: source.len(),
            truncated,
        })),
    )
}

/// Reads and parses up to `TEXT_PREVIEW_MAX_BYTES` from an ANSI-colored log file off the UI thread.
#[must_use]
pub(super) fn load_ansi_log_preview(
    path: &Path,
    kind_label: &'static str,
    home_dir: Option<&Path>,
    now: SystemTime,
) -> PreviewOutcome {
    match read_bounded_utf8_text(path, kind_label, home_dir, now, false) {
        BoundedUtf8Outcome::Fallback(outcome) => *outcome,
        BoundedUtf8Outcome::Text {
            source,
            total_bytes,
            truncated,
        } => build_ansi_log_outcome(path, kind_label, &source, total_bytes, truncated),
    }
}

/// Reads up to `TEXT_PREVIEW_MAX_BYTES` from `path`, falling back to binary metadata if needed.
#[must_use]
pub(super) fn load_text_or_binary_preview(
    path: &Path,
    lang: Lang,
    kind_label: &'static str,
    home_dir: Option<&Path>,
    now: SystemTime,
) -> PreviewOutcome {
    let allow_thumbnail_fallback = lang == Lang::PLAIN && !is_thumbnail_skipped(path);
    match read_bounded_utf8_text(path, kind_label, home_dir, now, allow_thumbnail_fallback) {
        BoundedUtf8Outcome::Fallback(outcome) => *outcome,
        BoundedUtf8Outcome::Text {
            source,
            total_bytes,
            truncated,
        } => {
            if lang == Lang::PLAIN && contains_ansi_csi(&source) {
                return build_ansi_log_outcome(path, "ANSI log", &source, total_bytes, truncated);
            }
            let preview = highlight_text_source(&source, lang, total_bytes, truncated);
            PreviewOutcome::new(
                path,
                kind_label,
                Some(total_bytes),
                PreviewPayload::Text(preview),
            )
        }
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
    let mut byte_map = Vec::new();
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
        let highlighted = build_highlighted_line(
            raw_line,
            line_start,
            &tokens[tok_idx..],
            &syntax,
            &mut byte_map,
        );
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
    byte_map: &mut Vec<usize>,
) -> HighlightedLine {
    // Fast path: lines without tabs within the byte cap have 1:1 raw-to-output byte offsets.
    if raw_line.len() <= MAX_LINE_BYTES && !raw_line.as_bytes().contains(&b'\t') {
        let capped_end_abs = line_start + raw_line.len();
        let mut spans = Vec::new();
        for (range, tok) in tokens {
            if range.start >= capped_end_abs {
                break;
            }
            let start_abs = range.start.max(line_start);
            let end_abs = range.end.min(capped_end_abs);
            if start_abs < end_abs {
                spans.push(
                    Span::new(start_abs - line_start, end_abs - line_start)
                        .color(theme::syntax_color(tok.name(), syntax)),
                );
            }
        }
        return HighlightedLine {
            text: raw_line.to_owned(),
            spans,
        };
    }

    let mut expanded = String::with_capacity(raw_line.len().min(MAX_LINE_BYTES));
    let has_tokens = tokens
        .first()
        .is_some_and(|(range, _)| range.start < line_start + raw_line.len());
    if has_tokens {
        byte_map.clear();
        byte_map.resize(raw_line.len().min(MAX_LINE_BYTES) + 1, 0);
    }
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

        raw_prefix_end = byte_idx + char_len;
        if has_tokens {
            for slot in &mut byte_map[byte_idx..raw_prefix_end] {
                *slot = out_start;
            }
            byte_map[raw_prefix_end] = out_end;
        }
    }

    let mut spans = Vec::new();
    if has_tokens {
        let capped_end_abs = line_start + raw_prefix_end;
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
                    Span::new(mapped_start, mapped_end)
                        .color(theme::syntax_color(tok.name(), syntax)),
                );
            }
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
