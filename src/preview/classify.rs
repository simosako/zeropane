//! File-type classification for opposite-pane Quick Look previews.

use std::path::Path;

use rune_highlights::Lang;

use crate::fs::EntryKind;

use super::PreviewKind;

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

    let mut ext_buf = [0u8; 16];
    let Some(ext) = lowercase_ascii_ext(path, &mut ext_buf) else {
        return PreviewKind::PlainText {
            kind_label: "Plain text",
        };
    };

    if let Some(kind_label) = classify_image_extension(ext) {
        return PreviewKind::Image { kind_label };
    }

    if ext == "pdf" {
        return PreviewKind::Pdf {
            kind_label: "PDF document",
        };
    }

    if let Some(kind_label) = classify_video_extension(ext) {
        return PreviewKind::Video { kind_label };
    }

    if let Some(kind_label) = classify_audio_extension(ext) {
        return PreviewKind::Audio { kind_label };
    }

    if let Some(kind_label) = classify_archive_extension(ext) {
        return PreviewKind::Archive { kind_label };
    }

    if let Some(kind_label) = classify_metadata_extension(ext) {
        return PreviewKind::Metadata { kind_label };
    }

    if matches!(ext, "md" | "markdown") {
        return PreviewKind::Markdown {
            kind_label: "Markdown document",
        };
    }

    if matches!(ext, "mmd" | "mermaid") {
        return PreviewKind::Mermaid {
            kind_label: "Mermaid diagram",
        };
    }

    if matches!(ext, "diff" | "patch") {
        return PreviewKind::Diff {
            kind_label: "Diff patch",
        };
    }

    if matches!(ext, "ansi" | "ans") {
        return PreviewKind::AnsiLog {
            kind_label: "ANSI log",
        };
    }

    // Keep `.log` files on the plain-text path so ANSI-escaped logs auto-upgrade to `AnsiLog`
    // and plain logs stay on the lightweight text path even though `rune-highlights` recognizes
    // `"log"`.
    if ext == "log" {
        return PreviewKind::PlainText {
            kind_label: "Plain text",
        };
    }

    if let Some((lang, kind_label)) = classify_code_extension(ext) {
        return PreviewKind::Code { lang, kind_label };
    }

    if let Some(lang) = Lang::from_name(ext)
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

pub(super) fn classify_image_extension(ext: &str) -> Option<&'static str> {
    match ext {
        "png" => Some("PNG image"),
        "jpg" | "jpeg" => Some("JPEG image"),
        "gif" => Some("GIF image"),
        "webp" => Some("WebP image"),
        "bmp" => Some("BMP image"),
        "ico" => Some("ICO icon"),
        "icns" => Some("macOS Icon"),
        "svg" | "svgz" => Some("SVG vector image"),
        _ => None,
    }
}

fn classify_video_extension(ext: &str) -> Option<&'static str> {
    match ext {
        "mp4" => Some("MP4 video"),
        "mov" => Some("QuickTime movie"),
        "m4v" => Some("M4V video"),
        _ => None,
    }
}

fn classify_audio_extension(ext: &str) -> Option<&'static str> {
    match ext {
        "mp3" => Some("MP3 audio"),
        "m4a" => Some("MPEG-4 audio"),
        "wav" => Some("WAV audio"),
        "aac" => Some("AAC audio"),
        "aif" | "aiff" => Some("AIFF audio"),
        "flac" => Some("FLAC audio"),
        "caf" => Some("Core Audio"),
        _ => None,
    }
}

fn classify_archive_extension(ext: &str) -> Option<&'static str> {
    match ext {
        "zip" => Some("ZIP archive"),
        _ => None,
    }
}

/// Returns `true` when `path` is a known non-thumbnailable binary, system, or archive file that
/// should never trigger an out-of-process `QLThumbnailGenerator` request.
#[must_use]
pub fn is_thumbnail_skipped(path: &Path) -> bool {
    if let Some(name) = path.file_name().and_then(|n| n.to_str())
        && name.eq_ignore_ascii_case(".DS_Store")
    {
        return true;
    }

    let mut ext_buf = [0u8; 16];
    let Some(ext) = lowercase_ascii_ext(path, &mut ext_buf) else {
        return false;
    };

    matches!(
        ext,
        "wasm"
            | "o"
            | "a"
            | "dylib"
            | "so"
            | "exe"
            | "dll"
            | "bin"
            | "class"
            | "jar"
            | "dmg"
            | "pkg"
            | "sqlite"
            | "sqlite3"
            | "db"
            | "tar"
            | "gz"
            | "tgz"
            | "bz2"
            | "xz"
            | "zst"
            | "7z"
            | "rar"
    )
}

/// Lowercases an ASCII extension onto a stack buffer (zero heap allocations for known extensions).
fn lowercase_ascii_ext<'a>(path: &Path, buf: &'a mut [u8; 16]) -> Option<&'a str> {
    let raw_ext = path.extension().and_then(|e| e.to_str())?;
    if raw_ext.len() > buf.len() || !raw_ext.is_ascii() {
        return None;
    }
    for (dst, &byte) in buf.iter_mut().zip(raw_ext.as_bytes()) {
        *dst = byte.to_ascii_lowercase();
    }
    std::str::from_utf8(&buf[..raw_ext.len()]).ok()
}

fn classify_metadata_extension(ext: &str) -> Option<&'static str> {
    match ext {
        // Non-thumbnailable disk images, packages, archives, databases, and native binaries
        "dmg" => Some("macOS Disk Image"),
        "pkg" => Some("macOS Installer Package"),
        "tar" | "gz" | "tgz" | "bz2" | "xz" | "zst" | "7z" | "rar" => Some("Archive file"),
        "ogg" | "oga" | "opus" => Some("Audio file"),
        "mkv" | "avi" | "webm" | "ogv" => Some("Video file"),
        "ttf" | "otf" | "woff" | "woff2" => Some("Font file"),
        "sqlite" | "sqlite3" | "db" => Some("Database file"),
        "wasm" | "o" | "a" | "dylib" | "so" | "exe" | "dll" | "bin" | "class" | "jar" => {
            Some("Binary file")
        }
        // Microsoft Office
        "doc" | "docx" => Some("Word document"),
        "xls" | "xlsx" => Some("Excel spreadsheet"),
        "ppt" | "pptx" => Some("PowerPoint presentation"),
        // Apple iWork, OpenDocument, Rich Text, and e-books
        "pages" => Some("Pages document"),
        "numbers" => Some("Numbers spreadsheet"),
        "key" => Some("Keynote presentation"),
        "odt" | "ods" | "odp" => Some("OpenDocument file"),
        "rtf" => Some("Rich Text document"),
        "epub" => Some("EPUB e-book"),
        // Modern / pro image and design formats
        "heic" | "heif" => Some("HEIF image"),
        "avif" => Some("AVIF image"),
        "tif" | "tiff" => Some("TIFF image"),
        "psd" => Some("Photoshop document"),
        "ai" => Some("Illustrator document"),
        "eps" => Some("EPS document"),
        "dng" | "cr2" | "cr3" | "nef" | "arw" | "raf" | "orf" | "rw2" => Some("RAW image"),
        // 3D models
        "usdz" => Some("USDZ 3D model"),
        "obj" => Some("3D model"),
        _ => None,
    }
}

fn classify_code_extension(ext: &str) -> Option<(Lang, &'static str)> {
    let (alias, label) = match ext {
        "rs" => ("rust", "Rust source file"),
        "toml" => ("toml", "TOML configuration"),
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
        "wgsl" => ("wgsl", "WGSL shader"),
        "glsl" | "vert" | "frag" => ("glsl", "GLSL shader"),
        "dockerfile" => ("dockerfile", "Dockerfile"),
        "nix" => ("nix", "Nix expression"),
        _ => return None,
    };
    let lang = Lang::from_name(alias).unwrap_or(Lang::PLAIN);
    Some((lang, label))
}
