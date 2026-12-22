//! Opposite-pane Quick Look preview models, file classification, bounded syntax-highlighted
//! text loading, and off-thread metadata extraction.

use std::cmp::Ordering;
use std::collections::HashSet;
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::SystemTime;

use rune::{Image, PageImage, PdfPreview, PdfPreviewError, Player, PlayerState, Span, probe_media};
use rune_highlights::{Highlighter, Lang};
use rune_kit_core::ansi_log::AnsiLog;
use rune_kit_core::diff::{self, DiffMode, FileDiff, LineKind};
use rune_kit_core::markdown::{self, Block};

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

/// Maximum archive entries stored for Quick Look preview so large archives stay instant.
pub const ARCHIVE_PREVIEW_MAX_ENTRIES: usize = 2_000;

/// Maximum ZIP Central Directory bytes read into memory (4 MiB).
pub const ARCHIVE_CD_MAX_BYTES: usize = 4 * 1024 * 1024;

/// Maximum distinct local images decoded per Markdown preview.
pub const MARKDOWN_MAX_LOCAL_IMAGES: usize = 16;

/// Maximum pixel length on the longer edge when rasterizing a PDF preview page (960 pt × 2x Retina).
pub const PDF_PREVIEW_MAX_EDGE_PX: u32 = 1_920;

/// Maximum PDF file size accepted for Quick Look preview (matches Rune's 64 MiB CoreGraphics cap).
pub const PDF_PREVIEW_MAX_BYTES: usize = PdfPreview::MAX_INPUT_BYTES;

/// High-level preview rendering classification for a filesystem entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PreviewKind {
    Code {
        lang: Lang,
        kind_label: &'static str,
    },
    Markdown {
        kind_label: &'static str,
    },
    Mermaid {
        kind_label: &'static str,
    },
    Diff {
        kind_label: &'static str,
    },
    AnsiLog {
        kind_label: &'static str,
    },
    PlainText {
        kind_label: &'static str,
    },
    Image {
        kind_label: &'static str,
    },
    Pdf {
        kind_label: &'static str,
    },
    Video {
        kind_label: &'static str,
    },
    Audio {
        kind_label: &'static str,
    },
    Archive {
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
            | Self::Markdown { kind_label }
            | Self::Mermaid { kind_label }
            | Self::Diff { kind_label }
            | Self::AnsiLog { kind_label }
            | Self::PlainText { kind_label }
            | Self::Image { kind_label }
            | Self::Pdf { kind_label }
            | Self::Video { kind_label }
            | Self::Audio { kind_label }
            | Self::Archive { kind_label }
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

/// One entry inside a read-only archive preview listing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ArchiveEntry {
    pub path: String,
    pub is_dir: bool,
    pub uncompressed_size: u64,
    pub compressed_size: u64,
    pub encrypted: bool,
}

/// Bounded read-only archive contents preview.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ArchivePreview {
    pub entries: Vec<ArchiveEntry>,
    pub total_entries: u64,
    pub total_uncompressed: u64,
    pub total_compressed: u64,
    pub has_encrypted: bool,
    pub truncated: bool,
}

/// Active presentation mode for a Quick Look Markdown preview.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MarkdownViewMode {
    Rendered,
    Source,
}

/// Resolved local image reference discovered inside a Markdown document.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MarkdownImageRef {
    pub raw_src: String,
    pub resolved_path: PathBuf,
}

/// Off-thread loaded Markdown payload handed to the UI thread.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MarkdownLoaded {
    pub source: Arc<str>,
    pub total_bytes: u64,
    pub shown_bytes: usize,
    pub truncated: bool,
    pub local_images: Vec<MarkdownImageRef>,
}

/// Active Markdown preview state holding shared source, lazy raw highlight cache, and local images.
#[derive(Clone, Debug)]
pub struct MarkdownPreview {
    pub source: Arc<str>,
    pub total_bytes: u64,
    pub shown_bytes: usize,
    pub truncated: bool,
    pub mode: MarkdownViewMode,
    pub source_cache: Option<TextPreview>,
    pub images: Vec<(String, Image)>,
    pub pending_images: usize,
}

impl MarkdownPreview {
    /// Builds a rendered Markdown preview with pre-resolved image handles (useful for scenes/tests).
    #[must_use]
    pub fn rendered(
        source: impl Into<Arc<str>>,
        total_bytes: u64,
        truncated: bool,
        images: Vec<(String, Image)>,
    ) -> Self {
        let source = source.into();
        let shown_bytes = source.len();
        let pending_images = images
            .iter()
            .filter(|(_, img)| !img.is_ready() && img.error().is_none())
            .count();
        Self {
            source,
            total_bytes,
            shown_bytes,
            truncated,
            mode: MarkdownViewMode::Rendered,
            source_cache: None,
            images,
            pending_images,
        }
    }

    /// Lazily builds and caches syntax-highlighted raw Markdown source on first switch to `Source`.
    pub fn ensure_source_cache(&mut self) -> &TextPreview {
        self.source_cache.get_or_insert_with(|| {
            let lang = Lang::from_name("markdown").unwrap_or(Lang::PLAIN);
            highlight_text_source(&self.source, lang, self.total_bytes, self.truncated)
        })
    }
}

/// Render lifecycle of the active page inside a Quick Look PDF preview.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PdfPageStatus {
    Loading,
    Ready([u32; 2]),
    Error(String),
}

/// Off-thread opened PDF document and initial rasterized page handed to the UI thread.
#[derive(Clone, Debug)]
pub struct PdfLoaded {
    pub doc: Arc<PdfPreview>,
    pub page_count: usize,
    pub page_index: usize,
    pub page_image: PageImage,
    pub fallback_meta: MetadataPreview,
}

/// Off-thread rasterization result for an on-demand PDF page turn.
#[derive(Clone, Debug)]
pub struct PdfPageOutcome {
    pub path: PathBuf,
    pub page_index: usize,
    pub result: Result<PageImage, String>,
}

/// Active Quick Look PDF preview state retaining only the currently displayed page image.
#[derive(Clone, Debug)]
pub struct PdfDocumentPreview {
    /// Opened CoreGraphics PDF handle (`None` for deterministic headless scenes/tests).
    pub doc: Option<Arc<PdfPreview>>,
    pub page_count: usize,
    pub page_index: usize,
    pub image: Option<Image>,
    pub status: PdfPageStatus,
    pub fallback_meta: MetadataPreview,
}

impl PdfDocumentPreview {
    /// Builds a deterministic ready PDF preview for headless scenes and unit tests.
    #[must_use]
    pub fn ready(
        doc: Option<Arc<PdfPreview>>,
        page_count: usize,
        page_index: usize,
        image: Image,
        dims: [u32; 2],
        fallback_meta: MetadataPreview,
    ) -> Self {
        let clamped_count = page_count.max(1);
        let clamped_index = page_index.min(clamped_count - 1);
        Self {
            doc,
            page_count: clamped_count,
            page_index: clamped_index,
            image: Some(image),
            status: PdfPageStatus::Ready(dims),
            fallback_meta,
        }
    }
}

/// Active presentation mode for a standalone Quick Look Mermaid preview.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MermaidViewMode {
    Rendered,
    Source,
}

/// Off-thread loaded Mermaid diagram source handed to the UI thread.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MermaidLoaded {
    pub source: Arc<str>,
    pub total_bytes: u64,
    pub shown_bytes: usize,
    pub truncated: bool,
}

/// Active standalone Mermaid diagram preview with lazy raw source highlighting.
#[derive(Clone, Debug)]
pub struct MermaidPreview {
    pub source: Arc<str>,
    pub total_bytes: u64,
    pub shown_bytes: usize,
    pub truncated: bool,
    pub mode: MermaidViewMode,
    pub source_cache: Option<TextPreview>,
}

impl MermaidPreview {
    /// Builds a rendered standalone Mermaid preview ready for display or scenes/tests.
    #[must_use]
    pub fn rendered(source: impl Into<Arc<str>>, total_bytes: u64, truncated: bool) -> Self {
        let source = source.into();
        let shown_bytes = source.len();
        Self {
            source,
            total_bytes,
            shown_bytes,
            truncated,
            mode: MermaidViewMode::Rendered,
            source_cache: None,
        }
    }

    /// Lazily builds and caches raw monospace lines on first switch to `Source` mode (or fallback).
    pub fn ensure_source_cache(&mut self) -> &TextPreview {
        self.source_cache.get_or_insert_with(|| {
            highlight_text_source(&self.source, Lang::PLAIN, self.total_bytes, self.truncated)
        })
    }
}

/// Off-thread parsed unified diff/patch payload handed to the UI thread.
#[derive(Clone, Debug)]
pub struct DiffLoaded {
    pub files: Vec<FileDiff>,
    pub file_count: usize,
    pub additions: usize,
    pub deletions: usize,
    pub total_bytes: u64,
    pub shown_bytes: usize,
    pub truncated: bool,
}

/// Lightweight metadata for an active Quick Look diff preview (rows live in `AppState::diff_preview_state`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DiffPreviewMeta {
    pub file_count: usize,
    pub additions: usize,
    pub deletions: usize,
    pub total_bytes: u64,
    pub shown_bytes: usize,
    pub truncated: bool,
    pub mode: DiffMode,
}

/// Off-thread parsed ANSI-colored log payload handed to the UI thread.
#[derive(Clone, Debug)]
pub struct AnsiLogLoaded {
    pub log: AnsiLog,
    pub total_bytes: u64,
    pub shown_bytes: usize,
    pub truncated: bool,
}

/// Lightweight metadata for an active Quick Look ANSI log preview (rows live in `AppState::ansi_log_state`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AnsiLogPreviewMeta {
    pub total_bytes: u64,
    pub shown_bytes: usize,
    pub truncated: bool,
}

/// Media stream category for native macOS AVFoundation Quick Look playback previews.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MediaKind {
    Video,
    Audio,
}

/// Off-thread probed container metadata handed to the UI thread before creating a `Player`.
#[derive(Clone, Debug)]
pub struct MediaLoaded {
    pub kind: MediaKind,
    pub duration: Option<f64>,
    pub natural_size: Option<(u32, u32)>,
    pub has_sound: bool,
    pub fallback_meta: MetadataPreview,
}

/// Active native video or audio Quick Look preview state.
#[derive(Clone, Debug)]
pub struct MediaPreview {
    pub kind: MediaKind,
    /// Native Rune `Player` handle (`None` only in synthetic headless video scenes).
    pub player: Option<Player>,
    /// Synthetic poster image used by deterministic headless video scenes when `player` is `None`.
    pub scene_poster: Option<Image>,
    pub duration: Option<f64>,
    pub natural_size: Option<(u32, u32)>,
    pub has_sound: bool,
    pub fallback_meta: MetadataPreview,
    /// Active scrub drag target in seconds (overrides live player time while dragging).
    pub scrub_target: Option<f64>,
    /// Last observed playback state for minimal-diff `AppState::poll` updates.
    pub last_state: PlayerState,
    pub last_playing: bool,
    pub last_seeking: bool,
    pub last_muted: bool,
    pub last_time: f64,
}

impl MediaPreview {
    /// Creates an active paused media preview backed by a live `rune::Player`.
    #[must_use]
    pub fn from_player(loaded: MediaLoaded, player: Player) -> Self {
        let last_state = player.state();
        let last_playing = player.is_playing();
        let last_seeking = player.is_seeking();
        let last_muted = player.muted();
        let last_time = player.time();
        Self {
            kind: loaded.kind,
            player: Some(player),
            scene_poster: None,
            duration: loaded.duration,
            natural_size: loaded.natural_size,
            has_sound: loaded.has_sound,
            fallback_meta: loaded.fallback_meta,
            scrub_target: None,
            last_state,
            last_playing,
            last_seeking,
            last_muted,
            last_time,
        }
    }

    /// Creates a deterministic paused media preview for headless scenes and UI tests.
    #[must_use]
    pub fn ready_scene(
        kind: MediaKind,
        player: Option<Player>,
        scene_poster: Option<Image>,
        duration: Option<f64>,
        natural_size: Option<(u32, u32)>,
        has_sound: bool,
        fallback_meta: MetadataPreview,
    ) -> Self {
        let last_muted = player.as_ref().map_or(!has_sound, Player::muted);
        let last_state = player.as_ref().map_or(PlayerState::Ready, Player::state);
        Self {
            kind,
            player,
            scene_poster,
            duration,
            natural_size,
            has_sound,
            fallback_meta,
            scrub_target: None,
            last_state,
            last_playing: false,
            last_seeking: false,
            last_muted,
            last_time: 0.0,
        }
    }

    /// Returns the known positive clip duration in seconds, preferring live player metadata.
    #[must_use]
    pub fn effective_duration(&self) -> Option<f64> {
        self.player
            .as_ref()
            .and_then(Player::duration)
            .or(self.duration)
            .filter(|d| d.is_finite() && *d > 0.0)
    }

    /// Returns the upright video display dimensions `(width, height)` when available.
    #[must_use]
    pub fn effective_size(&self) -> Option<(u32, u32)> {
        self.player
            .as_ref()
            .and_then(Player::natural_size)
            .or(self.natural_size)
            .filter(|&(w, h)| w > 0 && h > 0)
    }

    /// Returns whether this media clip has a playable audio track.
    #[must_use]
    pub fn effective_has_sound(&self) -> bool {
        self.player
            .as_ref()
            .and_then(Player::has_sound)
            .unwrap_or(self.has_sound)
    }

    /// Returns the displayed playback position in seconds (active scrub drag target or live time).
    #[must_use]
    pub fn displayed_time(&self) -> f64 {
        let raw = self
            .scrub_target
            .unwrap_or_else(|| self.player.as_ref().map_or(self.last_time, Player::time));
        let clamped = if raw.is_finite() { raw.max(0.0) } else { 0.0 };
        match self.effective_duration() {
            Some(dur) => clamped.min(dur),
            None => clamped,
        }
    }

    /// Returns the current lifecycle state of the underlying player (or `Ready` in synthetic scenes).
    #[must_use]
    pub fn state(&self) -> PlayerState {
        self.player
            .as_ref()
            .map_or_else(|| self.last_state.clone(), Player::state)
    }

    /// Returns whether playback is currently active.
    #[must_use]
    pub fn is_playing(&self) -> bool {
        self.player
            .as_ref()
            .map_or(self.last_playing, Player::is_playing)
    }

    /// Returns whether audio output is currently muted.
    #[must_use]
    pub fn is_muted(&self) -> bool {
        self.player.as_ref().map_or(self.last_muted, Player::muted)
    }
}

/// Body content currently rendered inside the Quick Look pane.
#[derive(Clone, Debug)]
pub enum PreviewContent {
    Loading,
    Text(TextPreview),
    Markdown(MarkdownPreview),
    Mermaid(MermaidPreview),
    Diff(DiffPreviewMeta),
    AnsiLog(AnsiLogPreviewMeta),
    Image(ImagePreview),
    Pdf(PdfDocumentPreview),
    Media(Box<MediaPreview>),
    Archive(ArchivePreview),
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
        match &self.content {
            PreviewContent::Image(img) => {
                if let ImageStatus::Ready([w, h]) = img.status {
                    parts.push(format!("{w} × {h} px"));
                }
            }
            PreviewContent::Archive(archive) => {
                parts.push(format_item_count(archive.total_entries));
            }
            PreviewContent::Pdf(pdf) => {
                parts.push(format_page_count(pdf.page_count));
            }
            PreviewContent::Media(media) => {
                if media.kind == MediaKind::Video
                    && let Some((w, h)) = media.effective_size()
                {
                    parts.push(format!("{w} × {h}"));
                }
                if let Some(dur) = media.effective_duration() {
                    parts.push(format_media_duration(dur));
                }
            }
            PreviewContent::Diff(diff) => {
                parts.push(format_diff_summary(
                    diff.file_count,
                    diff.additions,
                    diff.deletions,
                ));
            }
            _ => {}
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
    Markdown(MarkdownLoaded),
    Mermaid(MermaidLoaded),
    Diff(Box<DiffLoaded>),
    AnsiLog(Box<AnsiLogLoaded>),
    /// Signals the UI thread to kick off scaled decoding on `ImageCache` after debounce settles.
    StartImage {
        fallback_meta: MetadataPreview,
    },
    Pdf(Box<PdfLoaded>),
    Media(Box<MediaLoaded>),
    Archive(ArchivePreview),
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

    if ext == "pdf" {
        return PreviewKind::Pdf {
            kind_label: "PDF document",
        };
    }

    if let Some(kind_label) = classify_video_extension(&ext) {
        return PreviewKind::Video { kind_label };
    }

    if let Some(kind_label) = classify_audio_extension(&ext) {
        return PreviewKind::Audio { kind_label };
    }

    if let Some(kind_label) = classify_archive_extension(&ext) {
        return PreviewKind::Archive { kind_label };
    }

    if let Some(kind_label) = classify_unsupported_binary_extension(&ext) {
        return PreviewKind::Metadata { kind_label };
    }

    if matches!(ext.as_str(), "md" | "markdown") {
        return PreviewKind::Markdown {
            kind_label: "Markdown document",
        };
    }

    if matches!(ext.as_str(), "mmd" | "mermaid") {
        return PreviewKind::Mermaid {
            kind_label: "Mermaid diagram",
        };
    }

    if matches!(ext.as_str(), "diff" | "patch") {
        return PreviewKind::Diff {
            kind_label: "Diff patch",
        };
    }

    if matches!(ext.as_str(), "ansi" | "ans") {
        return PreviewKind::AnsiLog {
            kind_label: "ANSI log",
        };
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

fn classify_unsupported_binary_extension(ext: &str) -> Option<&'static str> {
    match ext {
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
        "heic" | "heif" | "avif" | "psd" => Some("Image file"),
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
        PreviewKind::Markdown { kind_label } => {
            load_markdown_preview(path, kind_label, home_dir, now)
        }
        PreviewKind::Mermaid { kind_label } => {
            load_mermaid_preview(path, kind_label, home_dir, now)
        }
        PreviewKind::Diff { kind_label } => load_diff_preview(path, kind_label, home_dir, now),
        PreviewKind::AnsiLog { kind_label } => {
            load_ansi_log_preview(path, kind_label, home_dir, now)
        }
        PreviewKind::PlainText { kind_label } => {
            load_text_or_binary_preview(path, Lang::PLAIN, kind_label, home_dir, now)
        }
        PreviewKind::Image { kind_label } => load_image_handoff(path, kind_label, home_dir, now),
        PreviewKind::Pdf { kind_label } => load_pdf_preview(path, kind_label, home_dir, now),
        PreviewKind::Video { kind_label } | PreviewKind::Audio { kind_label } => {
            load_media_preview(path, kind_label, home_dir, now)
        }
        PreviewKind::Archive { kind_label } => load_zip_preview(path, kind_label, home_dir, now),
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

const ZIP_EOCD_SIG: u32 = 0x0605_4b50;
const ZIP64_LOCATOR_SIG: u32 = 0x0706_4b50;
const ZIP64_EOCD_SIG: u32 = 0x0606_4b50;
const ZIP_CD_HEADER_SIG: u32 = 0x0201_4b50;
const ZIP64_EXTRA_ID: u16 = 0x0001;
const ZIP_EOCD_MIN_LEN: usize = 22;
const ZIP_MAX_COMMENT_LEN: usize = 65_535;
const ZIP64_LOCATOR_LEN: usize = 20;
const ZIP64_EOCD_MIN_LEN: usize = 56;
const ZIP_CD_HEADER_LEN: usize = 46;

#[derive(Debug)]
enum ZipReadError {
    Io(std::io::Error),
    Invalid(&'static str),
}

impl From<std::io::Error> for ZipReadError {
    fn from(err: std::io::Error) -> Self {
        Self::Io(err)
    }
}

struct ZipCentralDirectorySpec {
    total_entries: u64,
    cd_size: u64,
    cd_offset: u64,
    cd_end_bound: u64,
}

/// Inspects a `.zip` file off-thread by reading only its Central Directory under strict bounds.
#[must_use]
pub fn load_zip_preview(
    path: &Path,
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

    let file_size = file.metadata().ok().map(|m| m.len());

    match read_zip_central_directory_with_limits(
        &mut file,
        ARCHIVE_PREVIEW_MAX_ENTRIES,
        ARCHIVE_CD_MAX_BYTES,
    ) {
        Ok(archive) => PreviewOutcome {
            path: path.to_path_buf(),
            kind_label: kind_label.to_owned(),
            file_size,
            payload: PreviewPayload::Archive(archive),
        },
        Err(ZipReadError::Invalid(reason)) => load_metadata_outcome(
            path,
            EntryKind::File,
            kind_label,
            home_dir,
            now,
            Some(format!("Unable to inspect ZIP archive: {reason}.")),
        ),
        Err(ZipReadError::Io(err)) => PreviewOutcome {
            path: path.to_path_buf(),
            kind_label: kind_label.to_owned(),
            file_size,
            payload: PreviewPayload::Error(format_read_error(path, &err)),
        },
    }
}

fn read_zip_central_directory_with_limits(
    file: &mut File,
    max_entries: usize,
    max_cd_bytes: usize,
) -> Result<ArchivePreview, ZipReadError> {
    let file_len = file.metadata()?.len();
    let spec = locate_zip_central_directory(file, file_len)?;

    if spec.total_entries == 0 {
        return Ok(ArchivePreview {
            entries: Vec::new(),
            total_entries: 0,
            total_uncompressed: 0,
            total_compressed: 0,
            has_encrypted: false,
            truncated: false,
        });
    }

    if spec.cd_size > spec.cd_end_bound {
        return Err(ZipReadError::Invalid(
            "ZIP Central Directory exceeds archive size",
        ));
    }

    let cd_capped = spec.cd_size > max_cd_bytes as u64;
    let read_len = spec.cd_size.min(max_cd_bytes as u64) as usize;
    let cd_buf = read_central_directory_bytes(file, &spec, read_len)?;

    let mut entries = Vec::with_capacity((spec.total_entries as usize).min(max_entries));
    let mut total_uncompressed = 0u64;
    let mut total_compressed = 0u64;
    let mut has_encrypted = false;
    let mut truncated = cd_capped;
    let mut cursor = 0usize;
    let mut parsed_count = 0u64;

    while parsed_count < spec.total_entries {
        if cursor.saturating_add(ZIP_CD_HEADER_LEN) > cd_buf.len() {
            if cd_capped {
                truncated = true;
                break;
            }
            return Err(ZipReadError::Invalid("Truncated ZIP Central Directory"));
        }

        if read_u32_le(&cd_buf, cursor) != Some(ZIP_CD_HEADER_SIG) {
            return Err(ZipReadError::Invalid(
                "Invalid ZIP Central Directory header",
            ));
        }

        let version_made_by = read_u16_le(&cd_buf, cursor + 4)
            .ok_or(ZipReadError::Invalid("Truncated ZIP header"))?;
        let flags = read_u16_le(&cd_buf, cursor + 8)
            .ok_or(ZipReadError::Invalid("Truncated ZIP header"))?;
        let comp_u32 = read_u32_le(&cd_buf, cursor + 20)
            .ok_or(ZipReadError::Invalid("Truncated ZIP header"))?;
        let uncomp_u32 = read_u32_le(&cd_buf, cursor + 24)
            .ok_or(ZipReadError::Invalid("Truncated ZIP header"))?;
        let name_len = read_u16_le(&cd_buf, cursor + 28)
            .ok_or(ZipReadError::Invalid("Truncated ZIP header"))? as usize;
        let extra_len = read_u16_le(&cd_buf, cursor + 30)
            .ok_or(ZipReadError::Invalid("Truncated ZIP header"))? as usize;
        let comment_len = read_u16_le(&cd_buf, cursor + 32)
            .ok_or(ZipReadError::Invalid("Truncated ZIP header"))?
            as usize;
        let external_attrs = read_u32_le(&cd_buf, cursor + 38)
            .ok_or(ZipReadError::Invalid("Truncated ZIP header"))?;

        let name_start = cursor + ZIP_CD_HEADER_LEN;
        let Some(extra_start) = name_start.checked_add(name_len) else {
            return Err(ZipReadError::Invalid("ZIP entry length overflow"));
        };
        let Some(comment_start) = extra_start.checked_add(extra_len) else {
            return Err(ZipReadError::Invalid("ZIP entry length overflow"));
        };
        let Some(next_cursor) = comment_start.checked_add(comment_len) else {
            return Err(ZipReadError::Invalid("ZIP entry length overflow"));
        };

        if next_cursor > cd_buf.len() {
            if cd_capped {
                truncated = true;
                break;
            }
            return Err(ZipReadError::Invalid(
                "Truncated ZIP Central Directory entry",
            ));
        }

        let (uncompressed_size, compressed_size) = if uncomp_u32 == u32::MAX || comp_u32 == u32::MAX
        {
            resolve_zip64_entry_sizes(&cd_buf[extra_start..comment_start], uncomp_u32, comp_u32)?
        } else {
            (u64::from(uncomp_u32), u64::from(comp_u32))
        };

        let encrypted = (flags & 0x0001) != 0 || (flags & 0x0040) != 0;
        total_uncompressed = total_uncompressed.saturating_add(uncompressed_size);
        total_compressed = total_compressed.saturating_add(compressed_size);
        has_encrypted |= encrypted;

        if entries.len() < max_entries {
            let path = String::from_utf8_lossy(&cd_buf[name_start..extra_start]).into_owned();
            let host_os = version_made_by >> 8;
            let is_unix_dir =
                matches!(host_os, 3 | 19) && (((external_attrs >> 16) & 0o170_000) == 0o040_000);
            let is_dos_dir = host_os == 0 && (external_attrs & 0x10) != 0;
            let is_dir = path.ends_with('/') || is_unix_dir || is_dos_dir;
            entries.push(ArchiveEntry {
                path,
                is_dir,
                uncompressed_size,
                compressed_size,
                encrypted,
            });
        } else {
            truncated = true;
        }

        parsed_count += 1;
        cursor = next_cursor;
    }

    if parsed_count < spec.total_entries {
        truncated = true;
    }

    entries.sort_by(|a, b| cmp_ascii_case_insensitive(&a.path, &b.path));

    Ok(ArchivePreview {
        entries,
        total_entries: spec.total_entries,
        total_uncompressed,
        total_compressed,
        has_encrypted,
        truncated,
    })
}

fn locate_zip_central_directory(
    file: &mut File,
    file_len: u64,
) -> Result<ZipCentralDirectorySpec, ZipReadError> {
    if file_len < ZIP_EOCD_MIN_LEN as u64 {
        return Err(ZipReadError::Invalid("Not a valid ZIP archive"));
    }

    let tail_len = file_len.min((ZIP_EOCD_MIN_LEN + ZIP_MAX_COMMENT_LEN) as u64) as usize;
    let tail_start = file_len - tail_len as u64;
    file.seek(SeekFrom::Start(tail_start))?;
    let mut tail = vec![0u8; tail_len];
    file.read_exact(&mut tail)?;

    let eocd_rel = (0..=tail_len - ZIP_EOCD_MIN_LEN).rev().find(|&pos| {
        if read_u32_le(&tail, pos) != Some(ZIP_EOCD_SIG) {
            return false;
        }
        let Some(comment_len) = read_u16_le(&tail, pos + 20) else {
            return false;
        };
        pos + ZIP_EOCD_MIN_LEN + usize::from(comment_len) == tail_len
    });

    let Some(eocd_rel) = eocd_rel else {
        return Err(ZipReadError::Invalid(
            "End of Central Directory record not found",
        ));
    };

    let eocd_offset = tail_start + eocd_rel as u64;
    let disk_number =
        read_u16_le(&tail, eocd_rel + 4).ok_or(ZipReadError::Invalid("Invalid ZIP EOCD record"))?;
    let cd_start_disk =
        read_u16_le(&tail, eocd_rel + 6).ok_or(ZipReadError::Invalid("Invalid ZIP EOCD record"))?;
    let entries_on_disk =
        read_u16_le(&tail, eocd_rel + 8).ok_or(ZipReadError::Invalid("Invalid ZIP EOCD record"))?;
    let entries_total = read_u16_le(&tail, eocd_rel + 10)
        .ok_or(ZipReadError::Invalid("Invalid ZIP EOCD record"))?;
    let cd_size = read_u32_le(&tail, eocd_rel + 12)
        .ok_or(ZipReadError::Invalid("Invalid ZIP EOCD record"))?;
    let cd_offset = read_u32_le(&tail, eocd_rel + 16)
        .ok_or(ZipReadError::Invalid("Invalid ZIP EOCD record"))?;

    // Check for an immediately preceding ZIP64 EOCD Locator.
    if eocd_offset >= ZIP64_LOCATOR_LEN as u64 {
        let mut locator = [0u8; ZIP64_LOCATOR_LEN];
        if eocd_rel >= ZIP64_LOCATOR_LEN {
            locator.copy_from_slice(&tail[eocd_rel - ZIP64_LOCATOR_LEN..eocd_rel]);
        } else {
            file.seek(SeekFrom::Start(eocd_offset - ZIP64_LOCATOR_LEN as u64))?;
            file.read_exact(&mut locator)?;
        }

        if read_u32_le(&locator, 0) == Some(ZIP64_LOCATOR_SIG) {
            return parse_zip64_eocd(file, &locator, eocd_offset);
        }
    }

    if disk_number == u16::MAX
        || cd_start_disk == u16::MAX
        || entries_on_disk == u16::MAX
        || entries_total == u16::MAX
        || cd_size == u32::MAX
        || cd_offset == u32::MAX
    {
        return Err(ZipReadError::Invalid("Invalid or incomplete ZIP64 header"));
    }

    if disk_number != 0 || cd_start_disk != 0 || entries_on_disk != entries_total {
        return Err(ZipReadError::Invalid(
            "Multi-disk ZIP archives are not supported",
        ));
    }

    Ok(ZipCentralDirectorySpec {
        total_entries: u64::from(entries_total),
        cd_size: u64::from(cd_size),
        cd_offset: u64::from(cd_offset),
        cd_end_bound: eocd_offset,
    })
}

fn parse_zip64_eocd(
    file: &mut File,
    locator: &[u8; ZIP64_LOCATOR_LEN],
    eocd_offset: u64,
) -> Result<ZipCentralDirectorySpec, ZipReadError> {
    let zip64_eocd_disk =
        read_u32_le(locator, 4).ok_or(ZipReadError::Invalid("Invalid ZIP64 locator"))?;
    let zip64_eocd_offset =
        read_u64_le(locator, 8).ok_or(ZipReadError::Invalid("Invalid ZIP64 locator"))?;
    let total_disks =
        read_u32_le(locator, 16).ok_or(ZipReadError::Invalid("Invalid ZIP64 locator"))?;

    if zip64_eocd_disk != 0 || total_disks > 1 {
        return Err(ZipReadError::Invalid(
            "Multi-disk ZIP archives are not supported",
        ));
    }

    let locator_offset = eocd_offset - ZIP64_LOCATOR_LEN as u64;
    if zip64_eocd_offset
        .checked_add(ZIP64_EOCD_MIN_LEN as u64)
        .is_none_or(|end| end > locator_offset)
    {
        return Err(ZipReadError::Invalid("Invalid ZIP64 EOCD offset"));
    }

    file.seek(SeekFrom::Start(zip64_eocd_offset))?;
    let mut rec = [0u8; ZIP64_EOCD_MIN_LEN];
    file.read_exact(&mut rec)?;

    if read_u32_le(&rec, 0) != Some(ZIP64_EOCD_SIG) {
        return Err(ZipReadError::Invalid("Invalid ZIP64 EOCD signature"));
    }
    let record_size =
        read_u64_le(&rec, 4).ok_or(ZipReadError::Invalid("Invalid ZIP64 EOCD record"))?;
    if record_size < 44 {
        return Err(ZipReadError::Invalid("Truncated ZIP64 EOCD record"));
    }

    let disk_number =
        read_u32_le(&rec, 16).ok_or(ZipReadError::Invalid("Invalid ZIP64 EOCD record"))?;
    let cd_start_disk =
        read_u32_le(&rec, 20).ok_or(ZipReadError::Invalid("Invalid ZIP64 EOCD record"))?;
    let entries_on_disk =
        read_u64_le(&rec, 24).ok_or(ZipReadError::Invalid("Invalid ZIP64 EOCD record"))?;
    let entries_total =
        read_u64_le(&rec, 32).ok_or(ZipReadError::Invalid("Invalid ZIP64 EOCD record"))?;
    let cd_size =
        read_u64_le(&rec, 40).ok_or(ZipReadError::Invalid("Invalid ZIP64 EOCD record"))?;
    let cd_offset =
        read_u64_le(&rec, 48).ok_or(ZipReadError::Invalid("Invalid ZIP64 EOCD record"))?;

    if disk_number != 0 || cd_start_disk != 0 || entries_on_disk != entries_total {
        return Err(ZipReadError::Invalid(
            "Multi-disk ZIP archives are not supported",
        ));
    }

    Ok(ZipCentralDirectorySpec {
        total_entries: entries_total,
        cd_size,
        cd_offset,
        cd_end_bound: zip64_eocd_offset,
    })
}

fn read_central_directory_bytes(
    file: &mut File,
    spec: &ZipCentralDirectorySpec,
    read_len: usize,
) -> Result<Vec<u8>, ZipReadError> {
    let mut buf = vec![0u8; read_len];

    if spec
        .cd_offset
        .checked_add(read_len as u64)
        .is_some_and(|end| end <= spec.cd_end_bound)
    {
        file.seek(SeekFrom::Start(spec.cd_offset))?;
        file.read_exact(&mut buf)?;
        if read_u32_le(&buf, 0) == Some(ZIP_CD_HEADER_SIG) {
            return Ok(buf);
        }
    }

    // Handle prepended SFX stubs where `cd_offset` is relative to archive start rather than 0.
    let Some(sfx_offset) = spec.cd_end_bound.checked_sub(spec.cd_size) else {
        return Err(ZipReadError::Invalid(
            "Invalid ZIP Central Directory offset",
        ));
    };
    if sfx_offset != spec.cd_offset
        && sfx_offset
            .checked_add(read_len as u64)
            .is_some_and(|end| end <= spec.cd_end_bound)
    {
        file.seek(SeekFrom::Start(sfx_offset))?;
        file.read_exact(&mut buf)?;
        if read_u32_le(&buf, 0) == Some(ZIP_CD_HEADER_SIG) {
            return Ok(buf);
        }
    }

    Err(ZipReadError::Invalid(
        "Invalid ZIP Central Directory header",
    ))
}

fn resolve_zip64_entry_sizes(
    extra: &[u8],
    uncomp_u32: u32,
    comp_u32: u32,
) -> Result<(u64, u64), ZipReadError> {
    let mut pos = 0usize;
    while pos.saturating_add(4) <= extra.len() {
        let header_id =
            read_u16_le(extra, pos).ok_or(ZipReadError::Invalid("Invalid ZIP extra field"))?;
        let data_size = read_u16_le(extra, pos + 2)
            .ok_or(ZipReadError::Invalid("Invalid ZIP extra field"))?
            as usize;
        let data_start = pos + 4;
        let Some(data_end) = data_start.checked_add(data_size) else {
            return Err(ZipReadError::Invalid("Invalid ZIP extra field length"));
        };
        if data_end > extra.len() {
            return Err(ZipReadError::Invalid("Truncated ZIP extra field"));
        }

        if header_id == ZIP64_EXTRA_ID {
            let block = &extra[data_start..data_end];
            let mut off = 0usize;
            let uncompressed = if uncomp_u32 == u32::MAX {
                let val = read_u64_le(block, off)
                    .ok_or(ZipReadError::Invalid("Truncated ZIP64 extra field"))?;
                off += 8;
                val
            } else {
                u64::from(uncomp_u32)
            };
            let compressed = if comp_u32 == u32::MAX {
                read_u64_le(block, off)
                    .ok_or(ZipReadError::Invalid("Truncated ZIP64 extra field"))?
            } else {
                u64::from(comp_u32)
            };
            return Ok((uncompressed, compressed));
        }

        pos = data_end;
    }

    Err(ZipReadError::Invalid("Missing ZIP64 extra field"))
}

/// Formats a non-negative integer with thousands separators (e.g., `15,432`).
#[must_use]
pub fn format_thousands(n: u64) -> String {
    let digits = n.to_string();
    let len = digits.len();
    if len <= 3 {
        return digits;
    }
    let mut out = String::with_capacity(len + (len - 1) / 3);
    for (idx, ch) in digits.chars().enumerate() {
        if idx > 0 && (len - idx).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

/// Formats an item count with singular/plural noun and thousands separators (e.g., `1 item`, `2,000 items`).
#[must_use]
pub fn format_item_count(count: u64) -> String {
    let noun = if count == 1 { "item" } else { "items" };
    format!("{} {noun}", format_thousands(count))
}

/// Formats a PDF page count with singular/plural noun and thousands separators (e.g., `1 page`, `12 pages`).
#[must_use]
pub fn format_page_count(count: usize) -> String {
    let noun = if count == 1 { "page" } else { "pages" };
    format!("{} {noun}", format_thousands(count as u64))
}

/// Formats a media duration or playback position as `M:SS` or `H:MM:SS` (e.g., `0:34`, `1:02:05`).
#[must_use]
pub fn format_media_duration(seconds: f64) -> String {
    let total = if seconds.is_finite() && seconds > 0.0 {
        seconds.floor() as u64
    } else {
        0
    };
    let hours = total / 3_600;
    let minutes = (total % 3_600) / 60;
    let secs = total % 60;
    if hours > 0 {
        format!("{hours}:{minutes:02}:{secs:02}")
    } else {
        format!("{minutes}:{secs:02}")
    }
}

/// Synthesizes a valid minimal 16-bit mono PCM WAV buffer in memory (used by headless scenes and tests).
#[must_use]
pub fn synth_pcm_wav_bytes(sample_rate: u32, frame_count: usize) -> Vec<u8> {
    let data_len = (frame_count.saturating_mul(2)) as u32;
    let riff_size = 36u32.saturating_add(data_len);
    let byte_rate = sample_rate.saturating_mul(2);
    let mut out = Vec::with_capacity(44 + data_len as usize);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&riff_size.to_le_bytes());
    out.extend_from_slice(b"WAVE");
    out.extend_from_slice(b"fmt ");
    out.extend_from_slice(&16u32.to_le_bytes()); // PCM fmt chunk size
    out.extend_from_slice(&1u16.to_le_bytes()); // PCM format
    out.extend_from_slice(&1u16.to_le_bytes()); // mono
    out.extend_from_slice(&sample_rate.to_le_bytes());
    out.extend_from_slice(&byte_rate.to_le_bytes());
    out.extend_from_slice(&2u16.to_le_bytes()); // block align
    out.extend_from_slice(&16u16.to_le_bytes()); // bits per sample
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_len.to_le_bytes());
    out.resize(44 + data_len as usize, 0);
    out
}

/// Formats a diff file/line summary for the Quick Look subtitle (e.g., `2 files • +14 −6`).
#[must_use]
pub fn format_diff_summary(file_count: usize, additions: usize, deletions: usize) -> String {
    let noun = if file_count == 1 { "file" } else { "files" };
    format!(
        "{} {noun} • +{} −{}",
        format_thousands(file_count as u64),
        format_thousands(additions as u64),
        format_thousands(deletions as u64)
    )
}

/// Returns `true` when `source` contains at least one ANSI CSI escape prefix (`ESC [`).
#[must_use]
pub fn contains_ansi_csi(source: &str) -> bool {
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

fn cmp_ascii_case_insensitive(a: &str, b: &str) -> Ordering {
    for (ba, bb) in a.bytes().zip(b.bytes()) {
        let ord = ba.to_ascii_lowercase().cmp(&bb.to_ascii_lowercase());
        if ord != Ordering::Equal {
            return ord;
        }
    }
    a.len().cmp(&b.len()).then_with(|| a.cmp(b))
}

fn read_u16_le(buf: &[u8], offset: usize) -> Option<u16> {
    let bytes: [u8; 2] = buf.get(offset..offset.checked_add(2)?)?.try_into().ok()?;
    Some(u16::from_le_bytes(bytes))
}

fn read_u32_le(buf: &[u8], offset: usize) -> Option<u32> {
    let bytes: [u8; 4] = buf.get(offset..offset.checked_add(4)?)?.try_into().ok()?;
    Some(u32::from_le_bytes(bytes))
}

fn read_u64_le(buf: &[u8], offset: usize) -> Option<u64> {
    let bytes: [u8; 8] = buf.get(offset..offset.checked_add(8)?)?.try_into().ok()?;
    Some(u64::from_le_bytes(bytes))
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

/// Probes a local media file off the UI thread via AVFoundation (`rune::probe_media`) without
/// creating a `Player`, falling back to structured metadata on unreadable, corrupt, or zero-track files.
#[must_use]
pub fn load_media_preview(
    path: &Path,
    kind_label: &'static str,
    home_dir: Option<&Path>,
    now: SystemTime,
) -> PreviewOutcome {
    let meta_outcome =
        load_metadata_outcome(path, EntryKind::File, kind_label, home_dir, now, None);
    let (mut fallback_meta, file_size) = match meta_outcome.payload {
        PreviewPayload::Metadata(meta) => (meta, meta_outcome.file_size),
        PreviewPayload::Error(err) => {
            return PreviewOutcome {
                path: path.to_path_buf(),
                kind_label: kind_label.to_owned(),
                file_size: None,
                payload: PreviewPayload::Error(err),
            };
        }
        other => {
            return PreviewOutcome {
                path: path.to_path_buf(),
                kind_label: kind_label.to_owned(),
                file_size: meta_outcome.file_size,
                payload: other,
            };
        }
    };

    match probe_media(path) {
        Ok(info) => {
            let kind = if info.natural_size.is_some() {
                MediaKind::Video
            } else if info.has_sound {
                MediaKind::Audio
            } else {
                fallback_meta.note = Some(
                    "Unable to preview media: file contains no playable video or audio track."
                        .to_owned(),
                );
                return PreviewOutcome {
                    path: path.to_path_buf(),
                    kind_label: kind_label.to_owned(),
                    file_size,
                    payload: PreviewPayload::Metadata(fallback_meta),
                };
            };

            PreviewOutcome {
                path: path.to_path_buf(),
                kind_label: kind_label.to_owned(),
                file_size,
                payload: PreviewPayload::Media(Box::new(MediaLoaded {
                    kind,
                    duration: info.duration,
                    natural_size: info.natural_size,
                    has_sound: info.has_sound,
                    fallback_meta,
                })),
            }
        }
        Err(err) => {
            fallback_meta.note = Some(format!("Unable to preview media: {err}"));
            PreviewOutcome {
                path: path.to_path_buf(),
                kind_label: kind_label.to_owned(),
                file_size,
                payload: PreviewPayload::Metadata(fallback_meta),
            }
        }
    }
}

/// Opens a bounded PDF file off the UI thread and rasterizes its first page for Quick Look.
#[must_use]
pub fn load_pdf_preview(
    path: &Path,
    kind_label: &'static str,
    home_dir: Option<&Path>,
    now: SystemTime,
) -> PreviewOutcome {
    load_pdf_preview_with_limit(path, kind_label, home_dir, now, PDF_PREVIEW_MAX_BYTES)
}

fn load_pdf_preview_with_limit(
    path: &Path,
    kind_label: &'static str,
    home_dir: Option<&Path>,
    now: SystemTime,
    max_bytes: usize,
) -> PreviewOutcome {
    let meta_outcome =
        load_metadata_outcome(path, EntryKind::File, kind_label, home_dir, now, None);
    let (mut fallback_meta, file_size) = match meta_outcome.payload {
        PreviewPayload::Metadata(meta) => (meta, meta_outcome.file_size),
        PreviewPayload::Error(err) => {
            return PreviewOutcome {
                path: path.to_path_buf(),
                kind_label: kind_label.to_owned(),
                file_size: None,
                payload: PreviewPayload::Error(err),
            };
        }
        other => {
            return PreviewOutcome {
                path: path.to_path_buf(),
                kind_label: kind_label.to_owned(),
                file_size: meta_outcome.file_size,
                payload: other,
            };
        }
    };

    if file_size.is_some_and(|len| len > max_bytes as u64) {
        fallback_meta.note = Some(pdf_size_limit_note(max_bytes));
        return PreviewOutcome {
            path: path.to_path_buf(),
            kind_label: kind_label.to_owned(),
            file_size,
            payload: PreviewPayload::Metadata(fallback_meta),
        };
    }

    let file = match File::open(path) {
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
    let mut bytes = Vec::with_capacity(
        file_size
            .and_then(|len| usize::try_from(len).ok())
            .unwrap_or(0)
            .min(max_bytes),
    );
    if let Err(err) = file
        .take((max_bytes as u64).saturating_add(1))
        .read_to_end(&mut bytes)
    {
        return PreviewOutcome {
            path: path.to_path_buf(),
            kind_label: kind_label.to_owned(),
            file_size: None,
            payload: PreviewPayload::Error(format_read_error(path, &err)),
        };
    }

    if bytes.len() > max_bytes {
        fallback_meta.note = Some(pdf_size_limit_note(max_bytes));
        return PreviewOutcome {
            path: path.to_path_buf(),
            kind_label: kind_label.to_owned(),
            file_size: file_size
                .filter(|&len| len > max_bytes as u64)
                .or(Some(bytes.len() as u64)),
            payload: PreviewPayload::Metadata(fallback_meta),
        };
    }

    let doc = match PdfPreview::open(Arc::from(bytes)) {
        Ok(doc) => Arc::new(doc),
        Err(err) => {
            fallback_meta.note = Some(pdf_error_note(&err));
            return PreviewOutcome {
                path: path.to_path_buf(),
                kind_label: kind_label.to_owned(),
                file_size,
                payload: PreviewPayload::Metadata(fallback_meta),
            };
        }
    };

    let page_count = doc.page_count();
    if page_count == 0 {
        fallback_meta.note = Some(pdf_error_note(&PdfPreviewError::InvalidPdf));
        return PreviewOutcome {
            path: path.to_path_buf(),
            kind_label: kind_label.to_owned(),
            file_size,
            payload: PreviewPayload::Metadata(fallback_meta),
        };
    }

    let page_image = match doc.rasterize(0, PDF_PREVIEW_MAX_EDGE_PX) {
        Ok(img) => img,
        Err(err) => {
            fallback_meta.note = Some(pdf_error_note(&err));
            return PreviewOutcome {
                path: path.to_path_buf(),
                kind_label: kind_label.to_owned(),
                file_size,
                payload: PreviewPayload::Metadata(fallback_meta),
            };
        }
    };

    PreviewOutcome {
        path: path.to_path_buf(),
        kind_label: kind_label.to_owned(),
        file_size,
        payload: PreviewPayload::Pdf(Box::new(PdfLoaded {
            doc,
            page_count,
            page_index: 0,
            page_image,
            fallback_meta,
        })),
    }
}

/// Rasterizes a single zero-based PDF page off the UI thread for on-demand pagination.
#[must_use]
pub fn rasterize_pdf_page(
    path: PathBuf,
    doc: Arc<PdfPreview>,
    page_index: usize,
) -> PdfPageOutcome {
    let result = doc
        .rasterize(page_index, PDF_PREVIEW_MAX_EDGE_PX)
        .map_err(|err| err.to_string());
    PdfPageOutcome {
        path,
        page_index,
        result,
    }
}

fn pdf_size_limit_note(max_bytes: usize) -> String {
    if max_bytes == PDF_PREVIEW_MAX_BYTES {
        "PDF exceeds the 64 MiB quick preview limit — press Return to open with the default macOS app."
            .to_owned()
    } else {
        format!(
            "PDF exceeds the {} quick preview limit — press Return to open with the default macOS app.",
            zfs::format_bytes(max_bytes as u64)
        )
    }
}

fn pdf_error_note(err: &PdfPreviewError) -> String {
    match err {
        PdfPreviewError::TooLarge => pdf_size_limit_note(PDF_PREVIEW_MAX_BYTES),
        PdfPreviewError::InvalidPdf => {
            "PDF is password-protected, empty, or malformed — press Return to open with the default macOS app."
                .to_owned()
        }
        PdfPreviewError::Unsupported => {
            "PDF preview is unavailable on this target — press Return to open with the default macOS app."
                .to_owned()
        }
        PdfPreviewError::InvalidDimensions
        | PdfPreviewError::PageOutOfRange
        | PdfPreviewError::RenderFailed => {
            "Unable to render PDF page — press Return to open with the default macOS app."
                .to_owned()
        }
        _ => format!(
            "Unable to preview PDF ({err}) — press Return to open with the default macOS app."
        ),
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
) -> BoundedUtf8Outcome {
    let mut file = match File::open(path) {
        Ok(file) => file,
        Err(err) => {
            return BoundedUtf8Outcome::Fallback(Box::new(PreviewOutcome {
                path: path.to_path_buf(),
                kind_label: kind_label.to_owned(),
                file_size: None,
                payload: PreviewPayload::Error(format_read_error(path, &err)),
            }));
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
        return BoundedUtf8Outcome::Fallback(Box::new(PreviewOutcome {
            path: path.to_path_buf(),
            kind_label: kind_label.to_owned(),
            file_size: meta_len,
            payload: PreviewPayload::Error(format_read_error(path, &err)),
        }));
    }

    let truncated = buf.len() > TEXT_PREVIEW_MAX_BYTES;
    if truncated {
        buf.truncate(TEXT_PREVIEW_MAX_BYTES);
    }

    let total_bytes = meta_len.unwrap_or(buf.len() as u64);

    // Reject obvious binary payloads containing NUL bytes in the sniff window.
    let sniff_len = buf.len().min(BINARY_SNIFF_BYTES);
    if buf[..sniff_len].contains(&0) {
        return BoundedUtf8Outcome::Fallback(Box::new(load_metadata_outcome(
            path,
            EntryKind::File,
            "Binary file",
            home_dir,
            now,
            Some(
                "Binary content cannot be displayed as text — press Return to open with the default macOS app."
                    .to_owned(),
            ),
        )));
    }

    let Some(valid_len) = bounded_utf8_valid_len(&buf, truncated) else {
        return BoundedUtf8Outcome::Fallback(Box::new(load_metadata_outcome(
            path,
            EntryKind::File,
            "Binary file",
            home_dir,
            now,
            Some(
                "Non-UTF-8 content cannot be displayed as text — press Return to open with the default macOS app."
                    .to_owned(),
            ),
        )));
    };
    buf.truncate(valid_len);

    // `valid_len` is verified UTF-8 above, so conversion succeeds without scanning again.
    let Ok(source) = String::from_utf8(buf) else {
        return BoundedUtf8Outcome::Fallback(Box::new(load_metadata_outcome(
            path,
            EntryKind::File,
            "Binary file",
            home_dir,
            now,
            Some(
                "Non-UTF-8 content cannot be displayed as text — press Return to open with the default macOS app."
                    .to_owned(),
            ),
        )));
    };

    BoundedUtf8Outcome::Text {
        source,
        total_bytes,
        truncated,
    }
}

/// Reads up to `TEXT_PREVIEW_MAX_BYTES` from a Markdown file and discovers bounded local images.
#[must_use]
pub fn load_markdown_preview(
    path: &Path,
    kind_label: &'static str,
    home_dir: Option<&Path>,
    now: SystemTime,
) -> PreviewOutcome {
    match read_bounded_utf8_text(path, kind_label, home_dir, now) {
        BoundedUtf8Outcome::Fallback(outcome) => *outcome,
        BoundedUtf8Outcome::Text {
            source,
            total_bytes,
            truncated,
        } => {
            let local_images = extract_local_markdown_images(path.parent(), &source);
            let shown_bytes = source.len();
            PreviewOutcome {
                path: path.to_path_buf(),
                kind_label: kind_label.to_owned(),
                file_size: Some(total_bytes),
                payload: PreviewPayload::Markdown(MarkdownLoaded {
                    source: Arc::from(source),
                    total_bytes,
                    shown_bytes,
                    truncated,
                    local_images,
                }),
            }
        }
    }
}

fn extract_local_markdown_images(base_dir: Option<&Path>, source: &str) -> Vec<MarkdownImageRef> {
    let blocks = markdown::parse(source);
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    collect_local_images_from_blocks(&blocks, base_dir, &mut seen, &mut out);
    out
}

fn collect_local_images_from_blocks(
    blocks: &[Block],
    base_dir: Option<&Path>,
    seen: &mut HashSet<String>,
    out: &mut Vec<MarkdownImageRef>,
) {
    for block in blocks {
        if out.len() >= MARKDOWN_MAX_LOCAL_IMAGES {
            return;
        }
        match block {
            Block::Image { src, .. } => {
                if !seen.insert(src.clone()) {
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

fn resolve_local_markdown_image(base_dir: Option<&Path>, raw_src: &str) -> Option<PathBuf> {
    let trimmed = raw_src.trim();
    if trimmed.is_empty() {
        return None;
    }

    // Reject remote or non-file URI schemes so previewing Markdown never performs network I/O.
    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("http://")
        || lower.starts_with("https://")
        || lower.starts_with("data:")
        || lower.starts_with("mailto:")
        || lower.starts_with("javascript:")
        || lower.starts_with("ftp://")
    {
        return None;
    }

    let (candidate, prefer_decoded) = if lower.starts_with("file://") {
        let rest = &trimmed[7..];
        let path_part = if rest
            .get(..10)
            .is_some_and(|p| p.eq_ignore_ascii_case("localhost/"))
        {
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
pub fn load_mermaid_preview(
    path: &Path,
    kind_label: &'static str,
    home_dir: Option<&Path>,
    now: SystemTime,
) -> PreviewOutcome {
    match read_bounded_utf8_text(path, kind_label, home_dir, now) {
        BoundedUtf8Outcome::Fallback(outcome) => *outcome,
        BoundedUtf8Outcome::Text {
            source,
            total_bytes,
            truncated,
        } => {
            let shown_bytes = source.len();
            PreviewOutcome {
                path: path.to_path_buf(),
                kind_label: kind_label.to_owned(),
                file_size: Some(total_bytes),
                payload: PreviewPayload::Mermaid(MermaidLoaded {
                    source: Arc::from(source),
                    total_bytes,
                    shown_bytes,
                    truncated,
                }),
            }
        }
    }
}

/// Reads and parses up to `TEXT_PREVIEW_MAX_BYTES` from a `.diff` / `.patch` file off the UI thread.
///
/// Falls back cleanly to syntax-highlighted text when the file parses to zero diff entries.
#[must_use]
pub fn load_diff_preview(
    path: &Path,
    kind_label: &'static str,
    home_dir: Option<&Path>,
    now: SystemTime,
) -> PreviewOutcome {
    match read_bounded_utf8_text(path, kind_label, home_dir, now) {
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
                return PreviewOutcome {
                    path: path.to_path_buf(),
                    kind_label: kind_label.to_owned(),
                    file_size: Some(total_bytes),
                    payload: PreviewPayload::Text(preview),
                };
            }
            let file_count = files.len();
            let (additions, deletions) = count_diff_lines(&files);
            let shown_bytes = source.len();
            PreviewOutcome {
                path: path.to_path_buf(),
                kind_label: kind_label.to_owned(),
                file_size: Some(total_bytes),
                payload: PreviewPayload::Diff(Box::new(DiffLoaded {
                    files,
                    file_count,
                    additions,
                    deletions,
                    total_bytes,
                    shown_bytes,
                    truncated,
                })),
            }
        }
    }
}

/// Reads and parses up to `TEXT_PREVIEW_MAX_BYTES` from an ANSI-colored log file off the UI thread.
#[must_use]
pub fn load_ansi_log_preview(
    path: &Path,
    kind_label: &'static str,
    home_dir: Option<&Path>,
    now: SystemTime,
) -> PreviewOutcome {
    match read_bounded_utf8_text(path, kind_label, home_dir, now) {
        BoundedUtf8Outcome::Fallback(outcome) => *outcome,
        BoundedUtf8Outcome::Text {
            source,
            total_bytes,
            truncated,
        } => {
            let shown_bytes = source.len();
            let log = AnsiLog::parse(&source);
            PreviewOutcome {
                path: path.to_path_buf(),
                kind_label: kind_label.to_owned(),
                file_size: Some(total_bytes),
                payload: PreviewPayload::AnsiLog(Box::new(AnsiLogLoaded {
                    log,
                    total_bytes,
                    shown_bytes,
                    truncated,
                })),
            }
        }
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
    match read_bounded_utf8_text(path, kind_label, home_dir, now) {
        BoundedUtf8Outcome::Fallback(outcome) => *outcome,
        BoundedUtf8Outcome::Text {
            source,
            total_bytes,
            truncated,
        } => {
            if lang == Lang::PLAIN && contains_ansi_csi(&source) {
                let shown_bytes = source.len();
                let log = AnsiLog::parse(&source);
                return PreviewOutcome {
                    path: path.to_path_buf(),
                    kind_label: "ANSI log".to_owned(),
                    file_size: Some(total_bytes),
                    payload: PreviewPayload::AnsiLog(Box::new(AnsiLogLoaded {
                        log,
                        total_bytes,
                        shown_bytes,
                        truncated,
                    })),
                };
            }
            let preview = highlight_text_source(&source, lang, total_bytes, truncated);
            PreviewOutcome {
                path: path.to_path_buf(),
                kind_label: kind_label.to_owned(),
                file_size: Some(total_bytes),
                payload: PreviewPayload::Text(preview),
            }
        }
    }
}

/// Returns the valid UTF-8 prefix length of `buf`, trimming an incomplete trailing multi-byte sequence when `truncated`.
fn bounded_utf8_valid_len(buf: &[u8], truncated: bool) -> Option<usize> {
    match std::str::from_utf8(buf) {
        Ok(_) => Some(buf.len()),
        Err(err) if truncated && err.error_len().is_none() => {
            // Cut fell mid-character at the read cap; keep the valid UTF-8 prefix.
            Some(err.valid_up_to())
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
            classify_path(Path::new("/work/README.MD"), EntryKind::File),
            PreviewKind::Markdown {
                kind_label: "Markdown document"
            }
        ));
        assert!(matches!(
            classify_path(Path::new("/work/guide.markdown"), EntryKind::File),
            PreviewKind::Markdown {
                kind_label: "Markdown document"
            }
        ));
        assert!(matches!(
            classify_path(Path::new("/work/archive.ZIP"), EntryKind::File),
            PreviewKind::Archive {
                kind_label: "ZIP archive"
            }
        ));
        assert!(matches!(
            classify_path(Path::new("/work/release.tar.gz"), EntryKind::File),
            PreviewKind::Metadata {
                kind_label: "Archive file"
            }
        ));
        assert!(matches!(
            classify_path(Path::new("/work/bundle.7z"), EntryKind::File),
            PreviewKind::Metadata {
                kind_label: "Archive file"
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

    struct SyntheticZipEntry<'a> {
        name: &'a [u8],
        flags: u16,
        compressed_size: u64,
        uncompressed_size: u64,
        version_made_by: u16,
        external_attrs: u32,
        force_zip64_extra: bool,
    }

    fn build_synthetic_zip(
        entries: &[SyntheticZipEntry<'_>],
        force_zip64_eocd: bool,
        disk_number: u16,
        comment: &[u8],
    ) -> Vec<u8> {
        let mut cd = Vec::new();
        for entry in entries {
            let need_uncomp64 =
                entry.force_zip64_extra || entry.uncompressed_size >= u64::from(u32::MAX);
            let need_comp64 =
                entry.force_zip64_extra || entry.compressed_size >= u64::from(u32::MAX);
            let mut extra = Vec::new();
            if need_uncomp64 || need_comp64 {
                let mut z64 = Vec::new();
                if need_uncomp64 {
                    z64.extend_from_slice(&entry.uncompressed_size.to_le_bytes());
                }
                if need_comp64 {
                    z64.extend_from_slice(&entry.compressed_size.to_le_bytes());
                }
                extra.extend_from_slice(&ZIP64_EXTRA_ID.to_le_bytes());
                extra.extend_from_slice(&(z64.len() as u16).to_le_bytes());
                extra.extend_from_slice(&z64);
            }

            let comp_u32 = if need_comp64 {
                u32::MAX
            } else {
                entry.compressed_size as u32
            };
            let uncomp_u32 = if need_uncomp64 {
                u32::MAX
            } else {
                entry.uncompressed_size as u32
            };

            cd.extend_from_slice(&ZIP_CD_HEADER_SIG.to_le_bytes());
            cd.extend_from_slice(&entry.version_made_by.to_le_bytes());
            cd.extend_from_slice(&20u16.to_le_bytes()); // version needed
            cd.extend_from_slice(&entry.flags.to_le_bytes());
            cd.extend_from_slice(&8u16.to_le_bytes()); // deflate
            cd.extend_from_slice(&0u16.to_le_bytes()); // mod time
            cd.extend_from_slice(&0u16.to_le_bytes()); // mod date
            cd.extend_from_slice(&0u32.to_le_bytes()); // crc32
            cd.extend_from_slice(&comp_u32.to_le_bytes());
            cd.extend_from_slice(&uncomp_u32.to_le_bytes());
            cd.extend_from_slice(&(entry.name.len() as u16).to_le_bytes());
            cd.extend_from_slice(&(extra.len() as u16).to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes()); // comment len
            cd.extend_from_slice(&0u16.to_le_bytes()); // disk start
            cd.extend_from_slice(&0u16.to_le_bytes()); // internal attrs
            cd.extend_from_slice(&entry.external_attrs.to_le_bytes());
            cd.extend_from_slice(&0u32.to_le_bytes()); // local header offset
            cd.extend_from_slice(entry.name);
            cd.extend_from_slice(&extra);
        }

        let mut out = Vec::new();
        if !entries.is_empty() {
            // Simulate local file headers + compressed payloads preceding the Central Directory.
            out.extend_from_slice(b"PK\x03\x04dummy-local-entry-payload-bytes");
        }
        let cd_offset = out.len() as u64;
        let cd_size = cd.len() as u64;
        out.extend_from_slice(&cd);

        let use_zip64 = force_zip64_eocd || entries.len() >= usize::from(u16::MAX);
        if use_zip64 {
            let zip64_eocd_offset = out.len() as u64;
            out.extend_from_slice(&ZIP64_EOCD_SIG.to_le_bytes());
            out.extend_from_slice(&44u64.to_le_bytes()); // remaining size
            out.extend_from_slice(&45u16.to_le_bytes()); // version made by
            out.extend_from_slice(&45u16.to_le_bytes()); // version needed
            out.extend_from_slice(&u32::from(disk_number).to_le_bytes());
            out.extend_from_slice(&0u32.to_le_bytes()); // cd start disk
            out.extend_from_slice(&(entries.len() as u64).to_le_bytes());
            out.extend_from_slice(&(entries.len() as u64).to_le_bytes());
            out.extend_from_slice(&cd_size.to_le_bytes());
            out.extend_from_slice(&cd_offset.to_le_bytes());

            // ZIP64 EOCD Locator
            out.extend_from_slice(&ZIP64_LOCATOR_SIG.to_le_bytes());
            out.extend_from_slice(&u32::from(disk_number).to_le_bytes());
            out.extend_from_slice(&zip64_eocd_offset.to_le_bytes());
            out.extend_from_slice(&1u32.to_le_bytes()); // total disks
        }

        let eocd_entries = if use_zip64 {
            u16::MAX
        } else {
            entries.len() as u16
        };
        let eocd_cd_size = if use_zip64 { u32::MAX } else { cd_size as u32 };
        let eocd_cd_offset = if use_zip64 {
            u32::MAX
        } else {
            cd_offset as u32
        };

        out.extend_from_slice(&ZIP_EOCD_SIG.to_le_bytes());
        out.extend_from_slice(&disk_number.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&eocd_entries.to_le_bytes());
        out.extend_from_slice(&eocd_entries.to_le_bytes());
        out.extend_from_slice(&eocd_cd_size.to_le_bytes());
        out.extend_from_slice(&eocd_cd_offset.to_le_bytes());
        out.extend_from_slice(&(comment.len() as u16).to_le_bytes());
        out.extend_from_slice(comment);
        out
    }

    #[test]
    fn load_zip_preview_reads_sorted_entries_utf8_lossy_and_encryption() {
        let dir = temp_test_dir("zip-valid");
        let zip_path = dir.join("bundle.zip");
        let bytes = build_synthetic_zip(
            &[
                SyntheticZipEntry {
                    name: "src/main.rs".as_bytes(),
                    flags: 0x0801, // UTF-8 + encrypted
                    compressed_size: 512,
                    uncompressed_size: 2_048,
                    version_made_by: 3 << 8,
                    external_attrs: 0o100_644 << 16,
                    force_zip64_extra: false,
                },
                SyntheticZipEntry {
                    name: "docs/".as_bytes(),
                    flags: 0x0800,
                    compressed_size: 0,
                    uncompressed_size: 0,
                    version_made_by: 3 << 8,
                    external_attrs: 0o040_755 << 16,
                    force_zip64_extra: false,
                },
                SyntheticZipEntry {
                    name: "ドキュメント/議事録.md".as_bytes(),
                    flags: 0x0800,
                    compressed_size: 100,
                    uncompressed_size: 100, // stored
                    version_made_by: 3 << 8,
                    external_attrs: 0o100_644 << 16,
                    force_zip64_extra: false,
                },
                SyntheticZipEntry {
                    name: b"legacy/\x82\xa0.txt",
                    flags: 0,
                    compressed_size: 40,
                    uncompressed_size: 80,
                    version_made_by: 0,
                    external_attrs: 0,
                    force_zip64_extra: false,
                },
            ],
            false,
            0,
            b"archive comment",
        );
        fs::write(&zip_path, bytes).expect("write zip");

        let outcome = load_preview(&zip_path, EntryKind::File, None, SystemTime::now());
        assert_eq!(outcome.kind_label, "ZIP archive");
        match outcome.payload {
            PreviewPayload::Archive(archive) => {
                assert_eq!(archive.total_entries, 4);
                assert_eq!(archive.entries.len(), 4);
                assert_eq!(archive.total_uncompressed, 2_228);
                assert_eq!(archive.total_compressed, 652);
                assert!(archive.has_encrypted);
                assert!(!archive.truncated);

                // Sorted ASCII case-insensitively
                assert_eq!(archive.entries[0].path, "docs/");
                assert!(archive.entries[0].is_dir);
                assert_eq!(archive.entries[1].path, "legacy/\u{FFFD}\u{FFFD}.txt");
                assert!(!archive.entries[1].is_dir);
                assert_eq!(archive.entries[2].path, "src/main.rs");
                assert!(archive.entries[2].encrypted);
                assert_eq!(archive.entries[3].path, "ドキュメント/議事録.md");
            }
            other => panic!("expected Archive preview, got {other:?}"),
        }

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn load_zip_preview_handles_empty_zip_and_zip64_sizes() {
        let dir = temp_test_dir("zip-empty-z64");

        // 1. Empty ZIP
        let empty_path = dir.join("empty.zip");
        fs::write(&empty_path, build_synthetic_zip(&[], false, 0, b"")).expect("write empty zip");
        let empty_outcome = load_preview(&empty_path, EntryKind::File, None, SystemTime::now());
        match empty_outcome.payload {
            PreviewPayload::Archive(archive) => {
                assert!(archive.entries.is_empty());
                assert_eq!(archive.total_entries, 0);
                assert!(!archive.truncated);
                assert!(!archive.has_encrypted);
            }
            other => panic!("expected empty Archive preview, got {other:?}"),
        }

        // 2. ZIP64 with >4 GiB file sizes
        let z64_path = dir.join("huge.zip");
        let big_uncomp = 5_u64 * 1024 * 1024 * 1024;
        let big_comp = 4_500_000_000_u64;
        let z64_bytes = build_synthetic_zip(
            &[SyntheticZipEntry {
                name: b"backup.img",
                flags: 0x0800,
                compressed_size: big_comp,
                uncompressed_size: big_uncomp,
                version_made_by: 3 << 8,
                external_attrs: 0o100_644 << 16,
                force_zip64_extra: true,
            }],
            true,
            0,
            b"",
        );
        fs::write(&z64_path, z64_bytes).expect("write zip64");
        let z64_outcome = load_preview(&z64_path, EntryKind::File, None, SystemTime::now());
        match z64_outcome.payload {
            PreviewPayload::Archive(archive) => {
                assert_eq!(archive.total_entries, 1);
                assert_eq!(archive.entries[0].path, "backup.img");
                assert_eq!(archive.entries[0].uncompressed_size, big_uncomp);
                assert_eq!(archive.entries[0].compressed_size, big_comp);
                assert_eq!(archive.total_uncompressed, big_uncomp);
                assert_eq!(archive.total_compressed, big_comp);
            }
            other => panic!("expected ZIP64 Archive preview, got {other:?}"),
        }

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn load_zip_preview_enforces_entry_cap_and_cd_byte_cap() {
        let dir = temp_test_dir("zip-caps");

        let names: Vec<String> = (0..12).map(|i| format!("item-{i:02}.txt")).collect();
        let specs: Vec<SyntheticZipEntry<'_>> = names
            .iter()
            .map(|name| SyntheticZipEntry {
                name: name.as_bytes(),
                flags: 0x0800,
                compressed_size: 10,
                uncompressed_size: 20,
                version_made_by: 3 << 8,
                external_attrs: 0o100_644 << 16,
                force_zip64_extra: false,
            })
            .collect();

        let zip_path = dir.join("many.zip");
        fs::write(&zip_path, build_synthetic_zip(&specs, false, 0, b"")).expect("write zip");

        // Entry cap truncation
        let mut file = File::open(&zip_path).expect("open zip");
        let entry_capped =
            read_zip_central_directory_with_limits(&mut file, 5, ARCHIVE_CD_MAX_BYTES)
                .expect("entry-capped read");
        assert!(entry_capped.truncated);
        assert_eq!(entry_capped.entries.len(), 5);
        assert_eq!(entry_capped.total_entries, 12);
        assert_eq!(entry_capped.total_uncompressed, 240);

        // Central Directory byte cap truncation (each header is 46 + 11 = 57 bytes -> cap at 130 yields 2 entries)
        let cd_capped =
            read_zip_central_directory_with_limits(&mut file, ARCHIVE_PREVIEW_MAX_ENTRIES, 130)
                .expect("cd-capped read");
        assert!(cd_capped.truncated);
        assert_eq!(cd_capped.entries.len(), 2);
        assert_eq!(cd_capped.total_entries, 12);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn load_zip_preview_falls_back_to_metadata_on_corrupt_non_zip_or_multidisk() {
        let dir = temp_test_dir("zip-fallback");

        // 1. Non-ZIP bytes with .zip extension
        let fake_zip = dir.join("not-a-zip.zip");
        fs::write(&fake_zip, b"hello plain bytes not a zip").expect("write fake zip");
        let fake_outcome = load_preview(&fake_zip, EntryKind::File, None, SystemTime::now());
        match fake_outcome.payload {
            PreviewPayload::Metadata(meta) => {
                assert_eq!(meta.kind_label, "ZIP archive");
                assert!(
                    meta.note
                        .as_deref()
                        .is_some_and(|n| n.contains("Unable to inspect ZIP archive"))
                );
            }
            other => panic!("expected Metadata fallback for non-zip, got {other:?}"),
        }

        // 2. Truncated ZIP (valid EOCD pointing to truncated Central Directory)
        let mut truncated_bytes = build_synthetic_zip(
            &[SyntheticZipEntry {
                name: b"a.txt",
                flags: 0x0800,
                compressed_size: 5,
                uncompressed_size: 10,
                version_made_by: 3 << 8,
                external_attrs: 0o100_644 << 16,
                force_zip64_extra: false,
            }],
            false,
            0,
            b"",
        );
        // Corrupt CD header signature at the non-zero Central Directory offset
        let cd_pos = b"PK\x03\x04dummy-local-entry-payload-bytes".len();
        truncated_bytes[cd_pos] = 0x00;
        let corrupt_zip = dir.join("corrupt.zip");
        fs::write(&corrupt_zip, truncated_bytes).expect("write corrupt zip");
        let corrupt_outcome = load_preview(&corrupt_zip, EntryKind::File, None, SystemTime::now());
        assert!(matches!(
            corrupt_outcome.payload,
            PreviewPayload::Metadata(_)
        ));

        // 3. Multi-disk ZIP archive
        let multidisk_zip = dir.join("split.zip");
        let multidisk_bytes = build_synthetic_zip(
            &[SyntheticZipEntry {
                name: b"part.bin",
                flags: 0x0800,
                compressed_size: 10,
                uncompressed_size: 20,
                version_made_by: 3 << 8,
                external_attrs: 0o100_644 << 16,
                force_zip64_extra: false,
            }],
            false,
            1, // non-zero disk number
            b"",
        );
        fs::write(&multidisk_zip, multidisk_bytes).expect("write multidisk zip");
        let md_outcome = load_preview(&multidisk_zip, EntryKind::File, None, SystemTime::now());
        match md_outcome.payload {
            PreviewPayload::Metadata(meta) => {
                assert!(
                    meta.note
                        .as_deref()
                        .is_some_and(|n| n.contains("Multi-disk ZIP archives are not supported"))
                );
            }
            other => panic!("expected Metadata fallback for multi-disk zip, got {other:?}"),
        }

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn load_markdown_preview_handles_256k_cap_binary_fallback_and_bounded_local_images() {
        let dir = temp_test_dir("markdown");
        let img_dir = dir.join("assets");
        fs::create_dir_all(&img_dir).expect("create assets");

        // Create 18 distinct local PNG files + 1 spaced filename for percent-decoding + 1 file:// URL target
        for idx in 0..18 {
            fs::write(img_dir.join(format!("pic-{idx:02}.png")), b"stub").expect("write png");
        }
        let spaced = img_dir.join("my photo.png");
        fs::write(&spaced, b"stub").expect("write spaced png");
        let abs_img = img_dir.join("abs.jpg");
        fs::write(&abs_img, b"stub").expect("write abs jpg");

        // 1. Local relative, percent-encoded, absolute, file://, duplicate, remote, missing, and >16 cap
        let mut md = String::from("# Title\n\n");
        md.push_str("![remote](https://example.com/banner.png)\n\n");
        md.push_str("![missing](./assets/does-not-exist.png)\n\n");
        md.push_str("![non-image](./assets/notes.txt)\n\n");
        md.push_str("![spaced](assets/my%20photo.png)\n\n");
        md.push_str("![dup](assets/my%20photo.png)\n\n");
        md.push_str(&format!("![abs]({})\n\n", abs_img.display()));
        md.push_str(&format!(
            "![file-url](file://{})\n\n",
            spaced.display().to_string().replace(' ', "%20")
        ));
        for idx in 0..18 {
            md.push_str(&format!("![p{idx}](./assets/pic-{idx:02}.png)\n\n"));
        }

        let md_path = dir.join("README.md");
        fs::write(&md_path, &md).expect("write markdown");

        let outcome = load_preview(&md_path, EntryKind::File, None, SystemTime::now());
        assert_eq!(outcome.kind_label, "Markdown document");
        match outcome.payload {
            PreviewPayload::Markdown(loaded) => {
                assert!(!loaded.truncated);
                assert_eq!(loaded.local_images.len(), MARKDOWN_MAX_LOCAL_IMAGES);
                assert_eq!(loaded.local_images[0].raw_src, "assets/my%20photo.png");
                assert_eq!(loaded.local_images[0].resolved_path, spaced);
                assert_eq!(loaded.local_images[1].resolved_path, abs_img);
                assert!(
                    loaded
                        .local_images
                        .iter()
                        .all(|img| !img.raw_src.starts_with("https://")),
                    "remote URLs must never be resolved as local images"
                );
            }
            other => panic!("expected Markdown preview, got {other:?}"),
        }

        // 2. Large Markdown >256 KiB is cleanly capped on UTF-8 boundary
        let mut huge = String::with_capacity(TEXT_PREVIEW_MAX_BYTES + 64);
        huge.push_str("# ");
        while huge.len() < TEXT_PREVIEW_MAX_BYTES + 30 {
            huge.push('あ');
        }
        let huge_path = dir.join("large.md");
        fs::write(&huge_path, huge.as_bytes()).expect("write large md");
        let huge_outcome = load_preview(&huge_path, EntryKind::File, None, SystemTime::now());
        match huge_outcome.payload {
            PreviewPayload::Markdown(loaded) => {
                assert!(loaded.truncated);
                assert!(loaded.shown_bytes <= TEXT_PREVIEW_MAX_BYTES);
                assert_eq!(loaded.total_bytes, huge.len() as u64);
            }
            other => panic!("expected truncated Markdown preview, got {other:?}"),
        }

        // 3. Binary file disguised with .md extension falls back to Metadata("Binary file")
        let bin_md = dir.join("corrupt.md");
        fs::write(&bin_md, b"\x00\x01\x02not markdown").expect("write binary md");
        let bin_outcome = load_preview(&bin_md, EntryKind::File, None, SystemTime::now());
        match bin_outcome.payload {
            PreviewPayload::Metadata(meta) => {
                assert_eq!(meta.kind_label, "Binary file");
            }
            other => panic!("expected Metadata fallback for binary .md, got {other:?}"),
        }

        let _ = fs::remove_dir_all(&dir);
    }

    fn build_minimal_pdf(page_count: usize) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(b"%PDF-1.4\n");

        let mut offsets = Vec::with_capacity(2 + page_count);

        // Object 1: Catalog
        offsets.push(out.len());
        out.extend_from_slice(b"1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n");

        // Object 2: Pages
        offsets.push(out.len());
        let kids: String = (0..page_count)
            .map(|i| format!("{} 0 R", 3 + i))
            .collect::<Vec<_>>()
            .join(" ");
        out.extend_from_slice(
            format!("2 0 obj\n<< /Type /Pages /Kids [{kids}] /Count {page_count} >>\nendobj\n")
                .as_bytes(),
        );

        // Objects 3..: Page entries with distinct media box sizes so page 0 and page 1 differ
        for i in 0..page_count {
            offsets.push(out.len());
            let obj_num = 3 + i;
            let (w, h) = if i % 2 == 0 { (200, 300) } else { (300, 200) };
            out.extend_from_slice(
                format!(
                    "{obj_num} 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {w} {h}] >>\nendobj\n"
                )
                .as_bytes(),
            );
        }

        let xref_offset = out.len();
        let total_objs = 1 + offsets.len();
        out.extend_from_slice(format!("xref\n0 {total_objs}\n").as_bytes());
        out.extend_from_slice(b"0000000000 65535 f \n");
        for off in &offsets {
            out.extend_from_slice(format!("{off:010} 00000 n \n").as_bytes());
        }
        out.extend_from_slice(
            format!(
                "trailer\n<< /Size {total_objs} /Root 1 0 R >>\nstartxref\n{xref_offset}\n%%EOF\n"
            )
            .as_bytes(),
        );
        out
    }

    #[test]
    fn classify_path_routes_icns_and_pdf_case_insensitively() {
        assert!(matches!(
            classify_path(Path::new("/Applications/AppIcon.icns"), EntryKind::File),
            PreviewKind::Image {
                kind_label: "macOS Icon"
            }
        ));
        assert!(matches!(
            classify_path(Path::new("/Applications/APPICON.ICNS"), EntryKind::File),
            PreviewKind::Image {
                kind_label: "macOS Icon"
            }
        ));
        assert!(matches!(
            classify_path(Path::new("/docs/manual.pdf"), EntryKind::File),
            PreviewKind::Pdf {
                kind_label: "PDF document"
            }
        ));
        assert!(matches!(
            classify_path(Path::new("/docs/REPORT.PDF"), EntryKind::File),
            PreviewKind::Pdf {
                kind_label: "PDF document"
            }
        ));
    }

    #[test]
    fn load_pdf_preview_renders_pages_and_falls_back_on_oversized_or_invalid_inputs() {
        let dir = temp_test_dir("pdf");

        // 1. Valid 2-page PDF opens off-thread, rasterizes page 0, and supports page 1 rasterization
        let pdf_path = dir.join("guide.pdf");
        let pdf_bytes = build_minimal_pdf(2);
        fs::write(&pdf_path, &pdf_bytes).expect("write valid pdf");

        let outcome = load_preview(&pdf_path, EntryKind::File, None, SystemTime::now());
        assert_eq!(outcome.kind_label, "PDF document");
        assert_eq!(outcome.file_size, Some(pdf_bytes.len() as u64));

        match outcome.payload {
            PreviewPayload::Pdf(loaded) => {
                assert_eq!(loaded.page_count, 2);
                assert_eq!(loaded.page_index, 0);
                // Page 0 is portrait 200x300 -> height is longer edge (1920), width < height
                assert_eq!(loaded.page_image.height, PDF_PREVIEW_MAX_EDGE_PX);
                assert!(loaded.page_image.width < loaded.page_image.height);
                assert_eq!(
                    loaded.page_image.rgba.len(),
                    (loaded.page_image.width as usize) * (loaded.page_image.height as usize) * 4
                );

                // Page 1 is landscape 300x200 -> width is longer edge (1920), width > height
                let page1 = rasterize_pdf_page(pdf_path.clone(), Arc::clone(&loaded.doc), 1);
                assert_eq!(page1.page_index, 1);
                let img1 = page1.result.expect("page 1 rasterization");
                assert_eq!(img1.width, PDF_PREVIEW_MAX_EDGE_PX);
                assert!(img1.width > img1.height);
            }
            other => panic!("expected Pdf payload for valid PDF, got {other:?}"),
        }

        // 2. Oversized PDF pre-check falls back to metadata without reading full file
        let oversized =
            load_pdf_preview_with_limit(&pdf_path, "PDF document", None, SystemTime::now(), 32);
        match oversized.payload {
            PreviewPayload::Metadata(meta) => {
                assert_eq!(meta.kind_label, "PDF document");
                assert!(
                    meta.note
                        .as_deref()
                        .is_some_and(|n| n.contains("exceeds") && n.contains("limit")),
                    "unexpected oversized note: {:?}",
                    meta.note
                );
            }
            other => panic!("expected Metadata fallback for oversized PDF, got {other:?}"),
        }

        // 3. Corrupt / non-PDF file falls back to metadata cleanly
        let bad_pdf = dir.join("broken.pdf");
        fs::write(&bad_pdf, b"not a real pdf document").expect("write bad pdf");
        let bad_outcome = load_preview(&bad_pdf, EntryKind::File, None, SystemTime::now());
        match bad_outcome.payload {
            PreviewPayload::Metadata(meta) => {
                assert_eq!(meta.kind_label, "PDF document");
                assert!(
                    meta.note
                        .as_deref()
                        .is_some_and(|n| n.contains("password-protected, empty, or malformed")),
                    "unexpected corrupt note: {:?}",
                    meta.note
                );
            }
            other => panic!("expected Metadata fallback for corrupt PDF, got {other:?}"),
        }

        // 4. Page count formatting helper
        assert_eq!(format_page_count(1), "1 page");
        assert_eq!(format_page_count(12), "12 pages");
        assert_eq!(format_page_count(1_250), "1,250 pages");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn classify_path_routes_mermaid_diff_and_ansi_logs_case_insensitively() {
        assert!(matches!(
            classify_path(Path::new("/docs/flow.mmd"), EntryKind::File),
            PreviewKind::Mermaid {
                kind_label: "Mermaid diagram"
            }
        ));
        assert!(matches!(
            classify_path(Path::new("/docs/ARCH.MERMAID"), EntryKind::File),
            PreviewKind::Mermaid {
                kind_label: "Mermaid diagram"
            }
        ));
        assert!(matches!(
            classify_path(Path::new("/work/fix.diff"), EntryKind::File),
            PreviewKind::Diff {
                kind_label: "Diff patch"
            }
        ));
        assert!(matches!(
            classify_path(Path::new("/work/CHANGE.PATCH"), EntryKind::File),
            PreviewKind::Diff {
                kind_label: "Diff patch"
            }
        ));
        assert!(matches!(
            classify_path(Path::new("/logs/build.ansi"), EntryKind::File),
            PreviewKind::AnsiLog {
                kind_label: "ANSI log"
            }
        ));
        assert!(matches!(
            classify_path(Path::new("/logs/OUT.ANS"), EntryKind::File),
            PreviewKind::AnsiLog {
                kind_label: "ANSI log"
            }
        ));
        assert!(contains_ansi_csi("\x1b[32mPASS\x1b[0m"));
        assert!(!contains_ansi_csi("plain log line without escapes"));
    }

    #[test]
    fn load_developer_rich_previews_handles_mermaid_diff_ansi_truncation_and_fallbacks() {
        let dir = temp_test_dir("dev-rich");

        // 1. Valid standalone Mermaid + 256 KiB truncation + binary fallback
        let mmd_path = dir.join("arch.mmd");
        fs::write(&mmd_path, "flowchart LR\n  A[Start] --> B[End]\n").expect("write mmd");
        match load_preview(&mmd_path, EntryKind::File, None, SystemTime::now()).payload {
            PreviewPayload::Mermaid(loaded) => {
                assert!(!loaded.truncated);
                assert!(loaded.source.contains("flowchart LR"));
            }
            other => panic!("expected Mermaid payload, got {other:?}"),
        }

        let big_mmd = dir.join("big.mermaid");
        let mut big_mmd_src = String::from("flowchart TD\n");
        while big_mmd_src.len() < TEXT_PREVIEW_MAX_BYTES + 128 {
            big_mmd_src.push_str("  A --> B\n");
        }
        fs::write(&big_mmd, &big_mmd_src).expect("write big mmd");
        match load_preview(&big_mmd, EntryKind::File, None, SystemTime::now()).payload {
            PreviewPayload::Mermaid(loaded) => {
                assert!(loaded.truncated);
                assert!(loaded.shown_bytes <= TEXT_PREVIEW_MAX_BYTES);
            }
            other => panic!("expected truncated Mermaid payload, got {other:?}"),
        }

        let bin_mmd = dir.join("bad.mmd");
        fs::write(&bin_mmd, b"\x00\x01binary").expect("write bin mmd");
        assert!(matches!(
            load_preview(&bin_mmd, EntryKind::File, None, SystemTime::now()).payload,
            PreviewPayload::Metadata(_)
        ));

        // 2. Valid unified diff + non-diff fallback + 256 KiB truncation + summary formatting
        let sample_diff = concat!(
            "diff --git a/src/lib.rs b/src/lib.rs\n",
            "--- a/src/lib.rs\n",
            "+++ b/src/lib.rs\n",
            "@@ -1,3 +1,4 @@\n",
            " fn main() {\n",
            "-    println!(\"old\");\n",
            "+    println!(\"new\");\n",
            "+    println!(\"more\");\n",
            " }\n",
        );
        let diff_path = dir.join("change.diff");
        fs::write(&diff_path, sample_diff).expect("write diff");
        match load_preview(&diff_path, EntryKind::File, None, SystemTime::now()).payload {
            PreviewPayload::Diff(loaded) => {
                assert_eq!(loaded.file_count, 1);
                assert_eq!(loaded.additions, 2);
                assert_eq!(loaded.deletions, 1);
                assert!(!loaded.truncated);
            }
            other => panic!("expected Diff payload, got {other:?}"),
        }
        assert_eq!(format_diff_summary(1, 2, 1), "1 file • +2 −1");
        assert_eq!(format_diff_summary(3, 1_200, 45), "3 files • +1,200 −45");

        let non_diff = dir.join("notes.patch");
        fs::write(&non_diff, "just plain notes, not a unified diff\n").expect("write non-diff");
        assert!(
            matches!(
                load_preview(&non_diff, EntryKind::File, None, SystemTime::now()).payload,
                PreviewPayload::Text(_)
            ),
            "empty/non-diff .patch should fall back to syntax-highlighted text"
        );

        let big_diff = dir.join("huge.diff");
        let mut big_diff_src = String::from(sample_diff);
        while big_diff_src.len() < TEXT_PREVIEW_MAX_BYTES + 128 {
            big_diff_src.push_str("+extra line\n");
        }
        fs::write(&big_diff, &big_diff_src).expect("write huge diff");
        match load_preview(&big_diff, EntryKind::File, None, SystemTime::now()).payload {
            PreviewPayload::Diff(loaded) => {
                assert!(loaded.truncated);
                assert!(loaded.shown_bytes <= TEXT_PREVIEW_MAX_BYTES);
            }
            other => panic!("expected truncated Diff payload, got {other:?}"),
        }

        // 3. ANSI log (.ansi and auto-detected .log) vs plain .log without escapes
        let ansi_log = dir.join("cargo-test.log");
        fs::write(
            &ansi_log,
            "\x1b[1;32mPASS\x1b[0m preview::tests\n\x1b[31mFAIL\x1b[0m sample\n",
        )
        .expect("write ansi log");
        let ansi_outcome = load_preview(&ansi_log, EntryKind::File, None, SystemTime::now());
        assert_eq!(ansi_outcome.kind_label, "ANSI log");
        match ansi_outcome.payload {
            PreviewPayload::AnsiLog(loaded) => {
                assert!(!loaded.truncated);
                assert_eq!(loaded.log.line_count(), 2);
                assert_eq!(
                    loaded.log.plain_text(),
                    "PASS preview::tests\nFAIL sample\n"
                );
            }
            other => panic!("expected AnsiLog payload for ANSI .log, got {other:?}"),
        }

        let plain_log = dir.join("plain.log");
        fs::write(&plain_log, "2026-12-20 INFO started cleanly\n").expect("write plain log");
        let plain_outcome = load_preview(&plain_log, EntryKind::File, None, SystemTime::now());
        assert_eq!(plain_outcome.kind_label, "Plain text");
        assert!(
            matches!(plain_outcome.payload, PreviewPayload::Text(_)),
            "plain .log without ANSI escapes must stay on lightweight Text preview"
        );

        let big_ansi = dir.join("huge.ansi");
        let mut big_ansi_src = String::new();
        while big_ansi_src.len() < TEXT_PREVIEW_MAX_BYTES + 128 {
            big_ansi_src.push_str("\x1b[32mok\x1b[0m line\n");
        }
        fs::write(&big_ansi, &big_ansi_src).expect("write huge ansi");
        match load_preview(&big_ansi, EntryKind::File, None, SystemTime::now()).payload {
            PreviewPayload::AnsiLog(loaded) => {
                assert!(loaded.truncated);
                assert!(loaded.shown_bytes <= TEXT_PREVIEW_MAX_BYTES);
            }
            other => panic!("expected truncated AnsiLog payload, got {other:?}"),
        }

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn classifies_native_media_extensions_and_keeps_unsupported_containers_on_metadata() {
        for (file, expected_label) in [
            ("clip.mp4", "MP4 video"),
            ("CLIP.MP4", "MP4 video"),
            ("capture.mov", "QuickTime movie"),
            ("movie.M4V", "M4V video"),
        ] {
            let kind = classify_path(Path::new(file), EntryKind::File);
            assert_eq!(
                kind,
                PreviewKind::Video {
                    kind_label: expected_label
                },
                "expected Video for {file}"
            );
        }

        for (file, expected_label) in [
            ("song.mp3", "MP3 audio"),
            ("TRACK.M4A", "MPEG-4 audio"),
            ("sample.wav", "WAV audio"),
            ("voice.aac", "AAC audio"),
            ("clip.aif", "AIFF audio"),
            ("master.AIFF", "AIFF audio"),
            ("lossless.flac", "FLAC audio"),
            ("ringtone.caf", "Core Audio"),
        ] {
            let kind = classify_path(Path::new(file), EntryKind::File);
            assert_eq!(
                kind,
                PreviewKind::Audio {
                    kind_label: expected_label
                },
                "expected Audio for {file}"
            );
        }

        for file in [
            "movie.mkv",
            "clip.avi",
            "web.webm",
            "video.ogv",
            "audio.ogg",
            "voice.oga",
            "stream.opus",
        ] {
            assert!(
                matches!(
                    classify_path(Path::new(file), EntryKind::File),
                    PreviewKind::Metadata { .. }
                ),
                "unsupported container {file} must remain on Metadata fallback"
            );
        }
    }

    #[test]
    fn formats_media_duration_and_subtitles() {
        assert_eq!(format_media_duration(0.0), "0:00");
        assert_eq!(format_media_duration(-4.0), "0:00");
        assert_eq!(format_media_duration(f64::NAN), "0:00");
        assert_eq!(format_media_duration(5.9), "0:05");
        assert_eq!(format_media_duration(65.0), "1:05");
        assert_eq!(format_media_duration(3_665.2), "1:01:05");

        let meta = MetadataPreview {
            kind_label: "MP4 video".to_owned(),
            size_label: "4.2 MB".to_owned(),
            modified_label: "1m ago".to_owned(),
            permissions_label: "rw-r--r-- (0644)".to_owned(),
            item_count_label: None,
            display_path: "~/Movies/demo.mp4".to_owned(),
            note: None,
        };
        let video_entry = DirEntry::from_parts(
            "demo.mp4".to_owned(),
            PathBuf::from("/tmp/demo.mp4"),
            EntryKind::File,
            Some(4_200_000),
            "1m ago".to_owned(),
        );
        let video_preview = PreviewState::ready(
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
        );
        assert_eq!(
            video_preview.subtitle(),
            "4.2 MB • MP4 video • 1920 × 1080 • 1:34"
        );

        let audio_entry = DirEntry::from_parts(
            "track.wav".to_owned(),
            PathBuf::from("/tmp/track.wav"),
            EntryKind::File,
            Some(32_044),
            "1m ago".to_owned(),
        );
        let audio_preview = PreviewState::ready(
            PaneSide::Right,
            &audio_entry,
            "WAV audio",
            PreviewContent::Media(Box::new(MediaPreview::ready_scene(
                MediaKind::Audio,
                None,
                None,
                Some(222.0),
                None,
                true,
                meta,
            ))),
        );
        assert_eq!(audio_preview.subtitle(), "32.0 KB • WAV audio • 3:42");
    }

    #[test]
    fn loads_valid_wav_off_thread_and_falls_back_on_corrupt_media() {
        let dir = std::env::temp_dir().join(format!(
            "zeropane-media-test-{}",
            SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .map_or(0, |d| d.as_nanos())
        ));
        fs::create_dir_all(&dir).expect("create media test dir");

        // 1. Valid 2-second 8 kHz mono PCM WAV probed by AVFoundation.
        let wav_path = dir.join("tone.wav");
        fs::write(&wav_path, synth_pcm_wav_bytes(8_000, 16_000)).expect("write wav");
        let wav_outcome = load_preview(&wav_path, EntryKind::File, None, SystemTime::now());
        assert_eq!(wav_outcome.kind_label, "WAV audio");
        match wav_outcome.payload {
            PreviewPayload::Media(loaded) => {
                assert_eq!(loaded.kind, MediaKind::Audio);
                assert!(loaded.has_sound);
                assert_eq!(loaded.natural_size, None);
                let dur = loaded.duration.expect("probed WAV duration");
                assert!((dur - 2.0).abs() < 0.1, "expected ~2.0s WAV, got {dur}");
            }
            other => panic!("expected Media payload for valid WAV, got {other:?}"),
        }

        // 2. Corrupt MP4 falls back cleanly to Metadata with error note.
        let bad_mp4 = dir.join("corrupt.mp4");
        fs::write(&bad_mp4, b"not a valid mp4 container").expect("write bad mp4");
        match load_preview(&bad_mp4, EntryKind::File, None, SystemTime::now()).payload {
            PreviewPayload::Metadata(meta) => {
                assert!(
                    meta.note
                        .as_deref()
                        .is_some_and(|n| n.contains("Unable to preview media")),
                    "expected error note on corrupt MP4, got {:?}",
                    meta.note
                );
            }
            other => panic!("expected Metadata fallback for corrupt MP4, got {other:?}"),
        }

        // 3. Empty MP3 falls back cleanly to Metadata with error note.
        let empty_mp3 = dir.join("empty.mp3");
        fs::write(&empty_mp3, b"").expect("write empty mp3");
        match load_preview(&empty_mp3, EntryKind::File, None, SystemTime::now()).payload {
            PreviewPayload::Metadata(meta) => {
                assert!(meta.note.is_some(), "expected fallback note on empty MP3");
            }
            other => panic!("expected Metadata fallback for empty MP3, got {other:?}"),
        }

        let _ = fs::remove_dir_all(&dir);
    }
}
