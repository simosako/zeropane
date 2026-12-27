//! Opposite-pane Quick Look preview models, file classification, bounded syntax-highlighted
//! text loading, and off-thread metadata extraction.

mod classify;
mod media;
mod rich;
mod zip;

#[cfg(test)]
mod tests;

pub use classify::{classify_path, is_thumbnail_skipped};
pub use media::rasterize_pdf_page;
#[cfg(any(test, feature = "devtools"))]
pub use media::synth_pcm_wav_bytes;
#[cfg(any(test, feature = "devtools"))]
pub use rich::count_diff_lines;
pub use rich::highlight_text_source;

use std::fmt::Write as _;
use std::fs::{self, File};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

use rune::{Image, PageImage, PdfPreview, Player, PlayerState, Span};
use rune_highlights::Lang;
use rune_kit_core::ansi_log::AnsiLog;
use rune_kit_core::diff::{DiffMode, FileDiff};

use crate::dir_size::DirSizeResult;
use crate::fs::{self as zfs, DirEntry, EntryKind};
use crate::location::Location;
use crate::pane::PaneSide;
use crate::ssh::session::{RemoteFsBackend, RemoteFsError};

use media::{load_image_handoff, load_media_preview, load_pdf_preview};
use rich::{
    build_remote_text_outcome, build_zip_text_outcome, load_ansi_log_preview, load_diff_preview,
    load_markdown_preview, load_mermaid_preview, load_text_or_binary_preview, write_diff_summary,
};
use zip::load_zip_preview;

/// Maximum bytes read from a text or source code file for Quick Look preview (256 KiB).
pub const TEXT_PREVIEW_MAX_BYTES: usize = 256 * 1024;

/// Maximum remote image size downloaded into memory for Quick Look preview (4 MiB).
pub const REMOTE_IMAGE_PREVIEW_MAX_BYTES: usize = 4 * 1024 * 1024;

/// Maximum UTF-8 bytes rendered on a single code line before truncating with `…`.
const MAX_LINE_BYTES: usize = 1024;

/// Prefix length inspected for NUL bytes when sniffing binary files.
const BINARY_SNIFF_BYTES: usize = 8 * 1024;

/// Maximum directory entries counted during metadata preview so large folders stay instant.
const DIR_COUNT_LIMIT: usize = 1_000;

/// Maximum display dimension (in logical points) requested for scaled Quick Look image decodes.
pub const IMAGE_PREVIEW_MAX_PT: f32 = 960.0;

/// Maximum archive entries stored for Quick Look preview so large archives stay instant.
const ARCHIVE_PREVIEW_MAX_ENTRIES: usize = 2_000;

/// Maximum ZIP Central Directory bytes read into memory (4 MiB).
const ARCHIVE_CD_MAX_BYTES: usize = 4 * 1024 * 1024;

/// Maximum distinct local images decoded per Markdown preview.
const MARKDOWN_MAX_LOCAL_IMAGES: usize = 16;

/// Maximum pixel length on the longer edge when rasterizing a PDF preview page (960 pt × 2x Retina).
const PDF_PREVIEW_MAX_EDGE_PX: u32 = 1_920;

/// Maximum PDF file size accepted for Quick Look preview (matches Rune's 64 MiB CoreGraphics cap).
const PDF_PREVIEW_MAX_BYTES: usize = PdfPreview::MAX_INPUT_BYTES;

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

/// On-demand recursive directory size display state inside a Quick Look metadata card.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DirSizeDisplay {
    /// Regular files, binaries, and synthetic `..` parent rows (uses `MetadataPreview::size_label`).
    #[default]
    None,
    /// Recursive size calculation is currently running off the UI thread.
    Calculating {
        bytes_so_far: u64,
        files_so_far: u64,
    },
    /// Recursive size calculation completed.
    Ready(DirSizeResult),
}

impl DirSizeDisplay {
    /// Formats the `Size` value shown inside the Quick Look metadata card, if applicable.
    #[must_use]
    pub fn format_row_label(self) -> Option<String> {
        match self {
            Self::None => None,
            Self::Calculating {
                bytes_so_far: 0,
                files_so_far: 0,
            } => Some("Calculating…".to_owned()),
            Self::Calculating {
                bytes_so_far,
                files_so_far,
            } => {
                let noun = if files_so_far == 1 { "file" } else { "files" };
                Some(format!(
                    "Calculating… ({}, {} {noun})",
                    zfs::format_bytes(bytes_so_far),
                    format_thousands(files_so_far),
                ))
            }
            Self::Ready(res) => {
                let noun = if res.file_count == 1 { "file" } else { "files" };
                Some(format!(
                    "{} ({} bytes • {} {noun})",
                    zfs::format_calculated_size(res.bytes, res.is_partial()),
                    format_thousands(res.bytes),
                    format_thousands(res.file_count),
                ))
            }
        }
    }

    /// Formats a concise partial-result notice when unreadable subdirectories were skipped.
    #[must_use]
    pub fn partial_note(self) -> Option<String> {
        match self {
            Self::Ready(res) if res.skipped_dirs > 0 => {
                let noun = if res.skipped_dirs == 1 {
                    "folder"
                } else {
                    "folders"
                };
                Some(format!(
                    "{} unreadable {noun} skipped",
                    format_thousands(res.skipped_dirs)
                ))
            }
            _ => None,
        }
    }
}

/// Active macOS Quick Look content thumbnail attached progressively to a `MetadataPreview`.
#[derive(Clone, Debug)]
pub struct ThumbnailPreview {
    pub image: Image,
    pub status: ImageStatus,
}

/// Structured metadata view used for directories, `.app` bundles, binaries, and unsupported files.
#[derive(Clone, Debug)]
pub struct MetadataPreview {
    pub kind_label: String,
    pub size_label: String,
    /// Optional archive packed size + compression method/encryption summary (for virtual `.zip` entries).
    pub packed_label: Option<String>,
    pub dir_size: DirSizeDisplay,
    pub modified_label: String,
    pub permissions_label: String,
    pub item_count_label: Option<String>,
    pub display_path: String,
    pub note: Option<String>,
    /// `true` when this metadata preview is eligible for an async macOS Quick Look thumbnail.
    pub thumbnail_eligible: bool,
    /// Optional content thumbnail attached progressively once macOS returns a thumbnail image.
    pub thumbnail: Option<ThumbnailPreview>,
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
    pub images: Arc<[(String, Image)]>,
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
            images: Arc::from(images),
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
    #[cfg(any(test, feature = "devtools"))]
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
    #[cfg(any(test, feature = "devtools"))]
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
    /// Full location of the previewed entry (empty local path when active pane has no selection).
    pub source_path: Location,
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
        let kind_label = match &entry.path {
            Location::Local(path) => classify_path(path, entry.kind).label().to_owned(),
            Location::Ssh(_) => remote_entry_kind_label(entry),
            Location::Zip(_) => zip_entry_kind_label(entry, false),
        };
        Self {
            target_pane,
            source_path: entry.path.clone(),
            entry_name: entry.name.clone(),
            entry_kind: entry.kind,
            file_size: entry.size_bytes,
            kind_label,
            content: PreviewContent::Loading,
            revision,
        }
    }

    /// Builds a zero-download metadata-only Quick Look state for a remote SSH entry using only
    /// in-memory `DirEntry` fields (zero SFTP content reads, zero recursive size jobs, and zero
    /// macOS `QLThumbnailGenerator` requests).
    #[must_use]
    pub fn remote_metadata(target_pane: PaneSide, entry: &DirEntry, revision: u64) -> Self {
        let note = if is_remote_oversized_image(entry) {
            Some(remote_oversized_image_note())
        } else {
            Some(
                "Remote SSH preview is metadata-only for this entry (no remote file bytes downloaded)."
                    .to_owned(),
            )
        };
        Self::remote_metadata_with_note(target_pane, entry, revision, note)
    }

    /// Builds a zero-download remote metadata Quick Look state with a caller-supplied notice.
    #[must_use]
    pub fn remote_metadata_with_note(
        target_pane: PaneSide,
        entry: &DirEntry,
        revision: u64,
        note: Option<String>,
    ) -> Self {
        let meta = build_remote_metadata(entry, None, entry.size_bytes, note);
        let kind_label = meta.kind_label.clone();
        Self {
            target_pane,
            source_path: entry.path.clone(),
            entry_name: entry.name.clone(),
            entry_kind: entry.kind,
            file_size: entry.size_bytes,
            kind_label,
            content: PreviewContent::Metadata(meta),
            revision,
        }
    }

    /// Builds an immediate zero-decompression metadata Quick Look state for an entry inside a
    /// virtual `.zip` pane.
    #[must_use]
    pub fn zip_metadata(
        target_pane: PaneSide,
        entry: &DirEntry,
        node: Option<&crate::zip_fs::ZipVirtualNode>,
        child_count: Option<usize>,
        home_dir: Option<&Path>,
        revision: u64,
    ) -> Self {
        let meta = build_zip_metadata(entry, node, child_count, home_dir);
        let kind_label = meta.kind_label.clone();
        Self {
            target_pane,
            source_path: entry.path.clone(),
            entry_name: entry.name.clone(),
            entry_kind: entry.kind,
            file_size: entry.size_bytes,
            kind_label,
            content: PreviewContent::Metadata(meta),
            revision,
        }
    }

    /// Creates an empty-selection Quick Look placeholder when the active directory has no entries.
    #[must_use]
    pub fn empty(target_pane: PaneSide, revision: u64) -> Self {
        Self {
            target_pane,
            source_path: Location::Local(PathBuf::new()),
            entry_name: "No selection".to_owned(),
            entry_kind: EntryKind::File,
            file_size: None,
            kind_label: "Empty directory".to_owned(),
            content: PreviewContent::Empty,
            revision,
        }
    }

    /// Builds a deterministic ready preview state (for headless scenes and tests).
    #[cfg(any(test, feature = "devtools"))]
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
        let mut out = String::with_capacity(48);
        let push_sep = |out: &mut String| {
            if !out.is_empty() {
                out.push_str(" • ");
            }
        };
        if let PreviewContent::Metadata(meta) = &self.content
            && let DirSizeDisplay::Ready(res) = meta.dir_size
        {
            out.push_str(&zfs::format_calculated_size(res.bytes, res.is_partial()));
        } else if let Some(bytes) = self.file_size {
            out.push_str(&zfs::format_bytes(bytes));
        }
        if !self.kind_label.is_empty() {
            push_sep(&mut out);
            out.push_str(&self.kind_label);
        }
        match &self.content {
            PreviewContent::Image(img) => {
                if let ImageStatus::Ready([w, h]) = img.status {
                    push_sep(&mut out);
                    let _ = write!(&mut out, "{w} × {h} px");
                }
            }
            PreviewContent::Archive(archive) => {
                push_sep(&mut out);
                write_count(&mut out, archive.total_entries, "item", "items");
            }
            PreviewContent::Pdf(pdf) => {
                push_sep(&mut out);
                write_count(&mut out, pdf.page_count as u64, "page", "pages");
            }
            PreviewContent::Media(media) => {
                if media.kind == MediaKind::Video
                    && let Some((w, h)) = media.effective_size()
                {
                    push_sep(&mut out);
                    let _ = write!(&mut out, "{w} × {h}");
                }
                if let Some(dur) = media.effective_duration() {
                    push_sep(&mut out);
                    write_media_duration(&mut out, dur);
                }
            }
            PreviewContent::Diff(diff) => {
                push_sep(&mut out);
                write_diff_summary(&mut out, diff.file_count, diff.additions, diff.deletions);
            }
            _ => {}
        }
        out
    }

    /// Stable scroll container key for scrollable preview content.
    #[must_use]
    pub const fn scroll_key(&self) -> &'static str {
        match self.target_pane {
            PaneSide::Left => "preview-left-scroll",
            PaneSide::Right => "preview-right-scroll",
        }
    }

    /// Key path of the actual scrollable viewport element for the current preview content.
    ///
    /// `DiffView` and `LogView` wrap their internal `"scroll"` viewport beneath the keyed root,
    /// whereas text, Markdown, Mermaid, and archive views key the scroll viewport directly.
    #[must_use]
    pub const fn scroll_viewport_key(&self) -> &'static str {
        match (&self.content, self.target_pane) {
            (PreviewContent::Diff(_) | PreviewContent::AnsiLog(_), PaneSide::Left) => {
                "preview-left-scroll/scroll"
            }
            (PreviewContent::Diff(_) | PreviewContent::AnsiLog(_), PaneSide::Right) => {
                "preview-right-scroll/scroll"
            }
            (_, PaneSide::Left) => "preview-left-scroll",
            (_, PaneSide::Right) => "preview-right-scroll",
        }
    }
}

/// Off-thread preview work result delivered to the UI thread for both local and remote entries.
#[derive(Clone, Debug)]
pub struct PreviewOutcome {
    pub path: Location,
    pub kind_label: String,
    pub file_size: Option<u64>,
    pub payload: PreviewPayload,
}

impl PreviewOutcome {
    fn new(path: &Path, kind_label: &str, file_size: Option<u64>, payload: PreviewPayload) -> Self {
        Self::for_location(
            Location::Local(path.to_path_buf()),
            kind_label,
            file_size,
            payload,
        )
    }

    pub(crate) fn for_location(
        path: Location,
        kind_label: &str,
        file_size: Option<u64>,
        payload: PreviewPayload,
    ) -> Self {
        Self {
            path,
            kind_label: kind_label.to_owned(),
            file_size,
            payload,
        }
    }

    fn error(path: &Path, kind_label: &str, file_size: Option<u64>, message: String) -> Self {
        Self::new(path, kind_label, file_size, PreviewPayload::Error(message))
    }

    pub(crate) fn error_for_location(
        path: Location,
        kind_label: &str,
        file_size: Option<u64>,
        message: String,
    ) -> Self {
        Self::for_location(path, kind_label, file_size, PreviewPayload::Error(message))
    }

    fn metadata_fallback(
        path: &Path,
        kind_label: &str,
        file_size: Option<u64>,
        mut meta: MetadataPreview,
        note: String,
    ) -> Self {
        meta.note = Some(note);
        meta.thumbnail_eligible = false;
        meta.thumbnail = None;
        Self::new(path, kind_label, file_size, PreviewPayload::Metadata(meta))
    }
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
    /// Signals the UI thread to decode bounded remote image bytes directly in memory via
    /// `ImageCache` without writing any temporary files to local disk.
    StartImageBytes {
        bytes: Arc<[u8]>,
        is_svg: bool,
        fallback_meta: MetadataPreview,
    },
    Pdf(Box<PdfLoaded>),
    Media(Box<MediaLoaded>),
    Archive(ArchivePreview),
    Metadata(MetadataPreview),
    Error(String),
}

/// Human-readable kind label for a remote SSH entry derived purely from `DirEntry` fields.
#[must_use]
pub fn remote_entry_kind_label(entry: &DirEntry) -> String {
    if entry.kind == EntryKind::Parent {
        "Parent Folder".to_owned()
    } else if entry.is_symlink {
        "Remote Symbolic Link".to_owned()
    } else if entry.kind == EntryKind::Directory {
        "Remote Folder".to_owned()
    } else {
        let base = classify_path(Path::new(&entry.name), EntryKind::File).label();
        format!("Remote {base}")
    }
}

/// Builds a structured [`MetadataPreview`] for a remote SSH entry using only in-memory fields
/// (never triggering local disk I/O, recursive remote size traversal, or `QLThumbnailGenerator`).
#[must_use]
pub fn build_remote_metadata(
    entry: &DirEntry,
    kind_label_override: Option<&str>,
    file_size_override: Option<u64>,
    note: Option<String>,
) -> MetadataPreview {
    let kind_label = kind_label_override
        .map(str::to_owned)
        .unwrap_or_else(|| remote_entry_kind_label(entry));
    let size_label = match file_size_override {
        Some(bytes) => format!(
            "{} ({} bytes)",
            zfs::format_bytes(bytes),
            format_thousands(bytes)
        ),
        None => "--".to_owned(),
    };
    let permissions_label = entry
        .mode
        .map(zfs::format_posix_permissions)
        .unwrap_or_else(|| "--".to_owned());
    let modified_label = if entry.modified_label.is_empty() {
        "--".to_owned()
    } else {
        entry.modified_label.clone()
    };
    MetadataPreview {
        kind_label,
        size_label,
        packed_label: None,
        dir_size: DirSizeDisplay::None,
        modified_label,
        permissions_label,
        item_count_label: None,
        display_path: entry.path.to_editor_string(),
        note,
        thumbnail_eligible: false,
        thumbnail: None,
    }
}

/// Human-readable kind label for an entry inside a read-only virtual `.zip` pane.
#[must_use]
pub fn zip_entry_kind_label(entry: &DirEntry, encrypted: bool) -> String {
    if entry.kind == EntryKind::Parent {
        if entry.path.is_local() {
            "Enclosing Folder".to_owned()
        } else {
            "Parent Folder (ZIP)".to_owned()
        }
    } else if entry.is_symlink {
        "Archived Symbolic Link".to_owned()
    } else if entry.kind == EntryKind::Directory {
        "Archived Folder".to_owned()
    } else {
        let base = classify_path(Path::new(&entry.name), EntryKind::File).label();
        if encrypted {
            format!("Encrypted {base} (ZIP)")
        } else {
            format!("{base} (ZIP)")
        }
    }
}

/// Builds a structured zero-decompression [`MetadataPreview`] for an entry inside a virtual `.zip`
/// pane using only Central Directory metadata (never decompressing payloads, scanning directories,
/// or invoking macOS `QLThumbnailGenerator`).
#[must_use]
pub fn build_zip_metadata(
    entry: &DirEntry,
    node: Option<&crate::zip_fs::ZipVirtualNode>,
    child_count: Option<usize>,
    home_dir: Option<&Path>,
) -> MetadataPreview {
    let note = if node.is_some_and(|n| n.encrypted) {
        Some("Encrypted ZIP entry (metadata only; no archive payload decompressed).".to_owned())
    } else if let Some(n) = node.filter(|n| !n.is_dir && !matches!(n.compression_method, 0 | 8)) {
        let method = crate::zip_fs::compression_method_label(n.compression_method);
        Some(format!(
            "Unsupported ZIP compression method ({method}) — metadata only."
        ))
    } else if is_zip_oversized_image(entry, node) {
        Some(zip_oversized_image_note())
    } else {
        Some(
            "Read-only ZIP entry preview (metadata only; no archive payload decompressed)."
                .to_owned(),
        )
    };
    build_zip_metadata_with_note(entry, node, child_count, home_dir, note)
}

/// Builds a structured [`MetadataPreview`] for a virtual `.zip` entry with a caller-supplied note.
#[must_use]
pub(crate) fn build_zip_metadata_with_note(
    entry: &DirEntry,
    node: Option<&crate::zip_fs::ZipVirtualNode>,
    child_count: Option<usize>,
    home_dir: Option<&Path>,
    note: Option<String>,
) -> MetadataPreview {
    let encrypted = node.is_some_and(|n| n.encrypted);
    let kind_label = zip_entry_kind_label(entry, encrypted);
    let uncompressed_size = node
        .filter(|n| !n.is_dir)
        .map(|n| n.uncompressed_size)
        .or(entry.size_bytes);
    let size_label = match uncompressed_size {
        Some(bytes) => format!(
            "{} ({} bytes)",
            zfs::format_bytes(bytes),
            format_thousands(bytes)
        ),
        None => "--".to_owned(),
    };
    let packed_label = node.filter(|n| !n.is_dir).map(|n| {
        let method = crate::zip_fs::compression_method_label(n.compression_method);
        let packed = zfs::format_bytes(n.compressed_size);
        if n.encrypted {
            format!("{packed} ({method} • Encrypted)")
        } else {
            format!("{packed} ({method})")
        }
    });
    let item_count_label = (entry.kind == EntryKind::Directory)
        .then_some(child_count)
        .flatten()
        .map(|count| {
            if count == 1 {
                "1 item".to_owned()
            } else {
                format!("{} items", format_thousands(count as u64))
            }
        });
    let permissions_label = node
        .and_then(|n| n.unix_mode)
        .or(entry.mode)
        .map(zfs::format_posix_permissions)
        .unwrap_or_else(|| "--".to_owned());
    let modified_label = if entry.modified_label.is_empty() {
        "--".to_owned()
    } else {
        entry.modified_label.clone()
    };
    let display_path = match &entry.path {
        Location::Zip(zip) => zip.archive_relative_label(),
        Location::Local(path) => zfs::abbreviate_home(path, home_dir),
        Location::Ssh(remote) => remote.to_uri(),
    };
    MetadataPreview {
        kind_label,
        size_label,
        packed_label,
        dir_size: DirSizeDisplay::None,
        modified_label,
        permissions_label,
        item_count_label,
        display_path,
        note,
        thumbnail_eligible: false,
        thumbnail: None,
    }
}

/// Concise notice displayed when an automatic `.zip` image preview exceeds the `4 MiB` cap.
#[must_use]
pub fn zip_oversized_image_note() -> String {
    "Archived image exceeds the 4 MiB quick preview limit — automatic preview decompression skipped."
        .to_owned()
}

/// Returns `true` when `entry` is an unencrypted `Store`/`Deflate` image inside a `.zip` pane
/// whose Central Directory uncompressed size exceeds `4 MiB`.
#[must_use]
pub(crate) fn is_zip_oversized_image(
    entry: &DirEntry,
    node: Option<&crate::zip_fs::ZipVirtualNode>,
) -> bool {
    let Some(node) = node else {
        return false;
    };
    entry.is_zip()
        && entry.kind == EntryKind::File
        && !entry.is_symlink
        && !node.is_dir
        && !node.encrypted
        && matches!(node.compression_method, 0 | 8)
        && matches!(
            classify_path(Path::new(&entry.name), EntryKind::File),
            PreviewKind::Image { .. }
        )
        && node.uncompressed_size > crate::zip_extract::ZIP_IMAGE_PREVIEW_MAX_BYTES
}

/// Returns `true` when `entry` inside a virtual `.zip` pane is eligible for bounded on-demand
/// in-memory Quick Look decompression.
///
/// Virtual directories, `..`, symbolic links, encrypted entries, unsupported compression methods,
/// PDF, video, audio, nested `.zip` archives, binaries/unsupported files, and images exceeding
/// `4 MiB` return `false` so they render immediately as zero-decompression archive metadata cards.
#[must_use]
pub(crate) fn is_zip_preview_decompressible(
    entry: &DirEntry,
    node: Option<&crate::zip_fs::ZipVirtualNode>,
) -> bool {
    let Some(node) = node else {
        return false;
    };
    if !entry.is_zip()
        || entry.kind != EntryKind::File
        || entry.is_symlink
        || node.is_dir
        || node.encrypted
        || !matches!(node.compression_method, 0 | 8)
    {
        return false;
    }
    match classify_path(Path::new(&entry.name), EntryKind::File) {
        PreviewKind::Code { .. }
        | PreviewKind::Markdown { .. }
        | PreviewKind::Mermaid { .. }
        | PreviewKind::Diff { .. }
        | PreviewKind::AnsiLog { .. }
        | PreviewKind::PlainText { .. } => true,
        PreviewKind::Image { .. } => {
            node.uncompressed_size <= crate::zip_extract::ZIP_IMAGE_PREVIEW_MAX_BYTES
        }
        PreviewKind::Pdf { .. }
        | PreviewKind::Video { .. }
        | PreviewKind::Audio { .. }
        | PreviewKind::Archive { .. }
        | PreviewKind::Metadata { .. } => false,
    }
}

/// Runs off the UI thread to decompress and prepare a strictly size-capped in-memory Quick Look
/// preview for a virtual `.zip` entry, revalidating archive `(len, mtime)` via `zip_cache`.
///
/// Returns `None` if decompression was cancelled cooperatively before completing.
#[must_use]
pub(crate) fn load_zip_entry_preview(
    zip_cache: &Mutex<crate::zip_fs::ZipIndexCache>,
    entry: &DirEntry,
    home_dir: Option<&Path>,
    is_cancelled: &(dyn Fn() -> bool + Send + Sync),
) -> Option<PreviewOutcome> {
    if is_cancelled() {
        return None;
    }
    let Location::Zip(zip_path) = &entry.path else {
        return None;
    };

    let index = match crate::zip_fs::load_or_get_archive_index(zip_cache, &zip_path.archive) {
        Ok(index) => index,
        Err(err) => {
            let label = zip_entry_kind_label(entry, false);
            return Some(PreviewOutcome::error_for_location(
                entry.path.clone(),
                &label,
                entry.size_bytes,
                err,
            ));
        }
    };
    if is_cancelled() {
        return None;
    }

    let Some(node) = index.lookup_node(&zip_path.inner_path) else {
        let label = zip_entry_kind_label(entry, false);
        let meta = build_zip_metadata_with_note(
            entry,
            None,
            None,
            home_dir,
            Some("Entry no longer exists in ZIP archive.".to_owned()),
        );
        return Some(PreviewOutcome::for_location(
            entry.path.clone(),
            &label,
            entry.size_bytes,
            PreviewPayload::Metadata(meta),
        ));
    };

    let zip_label = zip_entry_kind_label(entry, node.encrypted);
    if !is_zip_preview_decompressible(entry, Some(node)) {
        let child_count = (entry.kind == EntryKind::Directory)
            .then(|| index.direct_child_count(&zip_path.inner_path))
            .flatten();
        let meta = build_zip_metadata(entry, Some(node), child_count, home_dir);
        return Some(PreviewOutcome::for_location(
            entry.path.clone(),
            &zip_label,
            (!node.is_dir).then_some(node.uncompressed_size),
            PreviewPayload::Metadata(meta),
        ));
    }

    let mut file = match File::open(&zip_path.archive) {
        Ok(file) => file,
        Err(err) => {
            let meta = build_zip_metadata_with_note(
                entry,
                Some(node),
                None,
                home_dir,
                Some(format!("Could not open ZIP archive: {err}")),
            );
            return Some(PreviewOutcome::for_location(
                entry.path.clone(),
                &zip_label,
                Some(node.uncompressed_size),
                PreviewPayload::Metadata(meta),
            ));
        }
    };
    let file_meta = match file.metadata() {
        Ok(m) => m,
        Err(err) => {
            let meta = build_zip_metadata_with_note(
                entry,
                Some(node),
                None,
                home_dir,
                Some(format!("Could not stat ZIP archive: {err}")),
            );
            return Some(PreviewOutcome::for_location(
                entry.path.clone(),
                &zip_label,
                Some(node.uncompressed_size),
                PreviewPayload::Metadata(meta),
            ));
        }
    };
    let file_len = file_meta.len();
    let file_modified = file_meta.modified().ok();
    if file_len != index.fingerprint.len || file_modified != index.fingerprint.modified {
        if let Ok(mut guard) = zip_cache.lock() {
            guard.invalidate_archive(&zip_path.archive);
        }
        let meta = build_zip_metadata_with_note(
            entry,
            Some(node),
            None,
            home_dir,
            Some("ZIP archive changed on disk — press ⌘R to refresh.".to_owned()),
        );
        return Some(PreviewOutcome::for_location(
            entry.path.clone(),
            &zip_label,
            Some(node.uncompressed_size),
            PreviewPayload::Metadata(meta),
        ));
    }

    let classified = classify_path(Path::new(&entry.name), EntryKind::File);
    match classified {
        PreviewKind::Code { .. }
        | PreviewKind::Markdown { .. }
        | PreviewKind::Mermaid { .. }
        | PreviewKind::Diff { .. }
        | PreviewKind::AnsiLog { .. }
        | PreviewKind::PlainText { .. } => {
            match crate::zip_extract::read_entry_prefix(
                &mut file,
                file_len,
                node,
                TEXT_PREVIEW_MAX_BYTES,
                is_cancelled,
            ) {
                Ok(prefix) => Some(build_zip_text_outcome(
                    entry,
                    node,
                    home_dir,
                    classified,
                    &zip_label,
                    prefix.bytes,
                    prefix.truncated,
                )),
                Err(crate::zip_extract::ZipPayloadError::Cancelled) => None,
                Err(err) => {
                    let meta = build_zip_metadata_with_note(
                        entry,
                        Some(node),
                        None,
                        home_dir,
                        Some(format!("Could not preview ZIP entry: {err}")),
                    );
                    Some(PreviewOutcome::for_location(
                        entry.path.clone(),
                        &zip_label,
                        Some(node.uncompressed_size),
                        PreviewPayload::Metadata(meta),
                    ))
                }
            }
        }
        PreviewKind::Image { .. } => {
            match crate::zip_extract::read_entry_bytes_bounded(
                &mut file,
                file_len,
                node,
                crate::zip_extract::ZIP_IMAGE_PREVIEW_MAX_BYTES,
                is_cancelled,
            ) {
                Ok(bytes) => {
                    let fallback_meta =
                        build_zip_metadata_with_note(entry, Some(node), None, home_dir, None);
                    Some(PreviewOutcome::for_location(
                        entry.path.clone(),
                        &zip_label,
                        Some(node.uncompressed_size),
                        PreviewPayload::StartImageBytes {
                            bytes: Arc::from(bytes),
                            is_svg: is_svg_filename(&entry.name),
                            fallback_meta,
                        },
                    ))
                }
                Err(crate::zip_extract::ZipPayloadError::Cancelled) => None,
                Err(err) => {
                    let meta = build_zip_metadata_with_note(
                        entry,
                        Some(node),
                        None,
                        home_dir,
                        Some(format!("Could not preview ZIP image: {err}")),
                    );
                    Some(PreviewOutcome::for_location(
                        entry.path.clone(),
                        &zip_label,
                        Some(node.uncompressed_size),
                        PreviewPayload::Metadata(meta),
                    ))
                }
            }
        }
        PreviewKind::Pdf { .. }
        | PreviewKind::Video { .. }
        | PreviewKind::Audio { .. }
        | PreviewKind::Archive { .. }
        | PreviewKind::Metadata { .. } => {
            let meta = build_zip_metadata(entry, Some(node), None, home_dir);
            Some(PreviewOutcome::for_location(
                entry.path.clone(),
                &zip_label,
                Some(node.uncompressed_size),
                PreviewPayload::Metadata(meta),
            ))
        }
    }
}

/// Concise notice displayed when an automatic remote image preview exceeds the `4 MiB` cap.
#[must_use]
pub fn remote_oversized_image_note() -> String {
    "Remote image exceeds the 4 MiB quick preview limit — automatic preview download skipped."
        .to_owned()
}

/// Returns `true` when `entry` is a remote image whose already-known size exceeds `4 MiB`.
#[must_use]
pub fn is_remote_oversized_image(entry: &DirEntry) -> bool {
    entry.is_remote()
        && entry.kind == EntryKind::File
        && !entry.is_symlink
        && matches!(
            classify_path(Path::new(&entry.name), EntryKind::File),
            PreviewKind::Image { .. }
        )
        && entry
            .size_bytes
            .is_some_and(|sz| sz > REMOTE_IMAGE_PREVIEW_MAX_BYTES as u64)
}

/// Returns `true` when `entry` is eligible for a bounded on-demand SFTP Quick Look content fetch.
///
/// Remote directories, `..`, unactivated symlinks, video, audio, PDF, ZIP archives, unsupported
/// binaries, and images already known to exceed `4 MiB` return `false` so they render immediately
/// as zero-download metadata cards without debounce or SFTP RPCs.
#[must_use]
pub fn is_remote_preview_fetchable(entry: &DirEntry) -> bool {
    if !entry.is_remote() || entry.kind != EntryKind::File || entry.is_symlink {
        return false;
    }
    match classify_path(Path::new(&entry.name), EntryKind::File) {
        PreviewKind::Code { .. }
        | PreviewKind::Markdown { .. }
        | PreviewKind::Mermaid { .. }
        | PreviewKind::Diff { .. }
        | PreviewKind::AnsiLog { .. }
        | PreviewKind::PlainText { .. } => true,
        PreviewKind::Image { .. } => entry
            .size_bytes
            .is_none_or(|sz| sz <= REMOTE_IMAGE_PREVIEW_MAX_BYTES as u64),
        PreviewKind::Pdf { .. }
        | PreviewKind::Video { .. }
        | PreviewKind::Audio { .. }
        | PreviewKind::Archive { .. }
        | PreviewKind::Metadata { .. } => false,
    }
}

fn is_svg_filename(name: &str) -> bool {
    Path::new(name)
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("svg") || ext.eq_ignore_ascii_case("svgz"))
}

/// Runs off the UI thread to fetch and prepare a strictly size-capped Quick Look preview for a
/// remote SSH entry via [`RemoteFsBackend::read_file_prefix`].
///
/// Returns `None` if the read was cancelled cooperatively before completing.
#[must_use]
pub fn load_remote_preview(
    backend: &dyn RemoteFsBackend,
    entry: &DirEntry,
    is_cancelled: &(dyn Fn() -> bool + Send + Sync),
) -> Option<PreviewOutcome> {
    if is_cancelled() {
        return None;
    }
    let Location::Ssh(remote_path) = &entry.path else {
        return None;
    };
    let classified = classify_path(Path::new(&entry.name), entry.kind);
    let remote_label = remote_entry_kind_label(entry);

    if entry.kind != EntryKind::File || entry.is_symlink {
        let meta = build_remote_metadata(
            entry,
            Some(&remote_label),
            entry.size_bytes,
            Some(
                "Remote SSH preview is metadata-only for this entry (no remote file bytes downloaded)."
                    .to_owned(),
            ),
        );
        return Some(PreviewOutcome::for_location(
            entry.path.clone(),
            &remote_label,
            entry.size_bytes,
            PreviewPayload::Metadata(meta),
        ));
    }

    match classified {
        PreviewKind::Code { .. }
        | PreviewKind::Markdown { .. }
        | PreviewKind::Mermaid { .. }
        | PreviewKind::Diff { .. }
        | PreviewKind::AnsiLog { .. }
        | PreviewKind::PlainText { .. } => {
            match backend.read_file_prefix(remote_path, TEXT_PREVIEW_MAX_BYTES, false, is_cancelled)
            {
                Ok(read) => Some(build_remote_text_outcome(
                    entry,
                    classified,
                    &remote_label,
                    read.bytes,
                    read.total_size,
                    read.truncated,
                )),
                Err(RemoteFsError::Cancelled) => None,
                Err(RemoteFsError::Message(err)) => Some(PreviewOutcome::error_for_location(
                    entry.path.clone(),
                    &remote_label,
                    entry.size_bytes,
                    err,
                )),
            }
        }
        PreviewKind::Image { .. } => {
            if entry
                .size_bytes
                .is_some_and(|sz| sz > REMOTE_IMAGE_PREVIEW_MAX_BYTES as u64)
            {
                let meta = build_remote_metadata(
                    entry,
                    Some(&remote_label),
                    entry.size_bytes,
                    Some(remote_oversized_image_note()),
                );
                return Some(PreviewOutcome::for_location(
                    entry.path.clone(),
                    &remote_label,
                    entry.size_bytes,
                    PreviewPayload::Metadata(meta),
                ));
            }

            match backend.read_file_prefix(
                remote_path,
                REMOTE_IMAGE_PREVIEW_MAX_BYTES,
                true,
                is_cancelled,
            ) {
                Ok(read) if read.truncated => {
                    let size = read.total_size.or(entry.size_bytes);
                    let meta = build_remote_metadata(
                        entry,
                        Some(&remote_label),
                        size,
                        Some(remote_oversized_image_note()),
                    );
                    Some(PreviewOutcome::for_location(
                        entry.path.clone(),
                        &remote_label,
                        size,
                        PreviewPayload::Metadata(meta),
                    ))
                }
                Ok(read) => {
                    let size = read
                        .total_size
                        .or(entry.size_bytes)
                        .or(Some(read.bytes.len() as u64));
                    let fallback_meta =
                        build_remote_metadata(entry, Some(&remote_label), size, None);
                    Some(PreviewOutcome::for_location(
                        entry.path.clone(),
                        &remote_label,
                        size,
                        PreviewPayload::StartImageBytes {
                            bytes: Arc::from(read.bytes),
                            is_svg: is_svg_filename(&entry.name),
                            fallback_meta,
                        },
                    ))
                }
                Err(RemoteFsError::Cancelled) => None,
                Err(RemoteFsError::Message(err)) => Some(PreviewOutcome::error_for_location(
                    entry.path.clone(),
                    &remote_label,
                    entry.size_bytes,
                    err,
                )),
            }
        }
        PreviewKind::Pdf { .. }
        | PreviewKind::Video { .. }
        | PreviewKind::Audio { .. }
        | PreviewKind::Archive { .. }
        | PreviewKind::Metadata { .. } => {
            let meta = build_remote_metadata(
                entry,
                Some(&remote_label),
                entry.size_bytes,
                Some(
                    "Remote SSH preview is metadata-only for this entry (no remote file bytes downloaded)."
                        .to_owned(),
                ),
            );
            Some(PreviewOutcome::for_location(
                entry.path.clone(),
                &remote_label,
                entry.size_bytes,
                PreviewPayload::Metadata(meta),
            ))
        }
    }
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
            let thumbnail_eligible = entry_kind == EntryKind::File && !is_thumbnail_skipped(path);
            load_metadata_outcome(
                path,
                entry_kind,
                kind_label,
                home_dir,
                now,
                note,
                thumbnail_eligible,
            )
        }
    }
}

fn write_thousands(out: &mut String, n: u64) {
    // Max `u64` is 20 digits + 6 commas = 26 ASCII bytes.
    let mut buf = [0u8; 26];
    let mut pos = buf.len();
    let mut rem = n;
    let mut group = 0u8;
    loop {
        if group == 3 {
            pos -= 1;
            buf[pos] = b',';
            group = 0;
        }
        pos -= 1;
        buf[pos] = b'0' + (rem % 10) as u8;
        rem /= 10;
        group += 1;
        if rem == 0 {
            break;
        }
    }
    if let Ok(formatted) = std::str::from_utf8(&buf[pos..]) {
        out.push_str(formatted);
    }
}

/// Formats a non-negative integer with thousands separators (e.g., `15,432`).
#[must_use]
pub fn format_thousands(n: u64) -> String {
    let mut out = String::with_capacity(8);
    write_thousands(&mut out, n);
    out
}

fn write_count(out: &mut String, count: u64, singular: &str, plural: &str) {
    write_thousands(out, count);
    out.push(' ');
    out.push_str(if count == 1 { singular } else { plural });
}

/// Formats an item count with singular/plural noun and thousands separators (e.g., `1 item`, `2,000 items`).
#[must_use]
pub fn format_item_count(count: u64) -> String {
    let mut out = String::with_capacity(16);
    write_count(&mut out, count, "item", "items");
    out
}

fn write_media_duration(out: &mut String, seconds: f64) {
    let total = if seconds.is_finite() && seconds > 0.0 {
        seconds.floor() as u64
    } else {
        0
    };
    let hours = total / 3_600;
    let minutes = (total % 3_600) / 60;
    let secs = total % 60;
    if hours > 0 {
        let _ = write!(out, "{hours}:{minutes:02}:{secs:02}");
    } else {
        let _ = write!(out, "{minutes}:{secs:02}");
    }
}

/// Formats a media duration or playback position as `M:SS` or `H:MM:SS` (e.g., `0:34`, `1:02:05`).
#[must_use]
pub fn format_media_duration(seconds: f64) -> String {
    let mut out = String::with_capacity(8);
    write_media_duration(&mut out, seconds);
    out
}

fn load_file_metadata(
    path: &Path,
    entry_kind: EntryKind,
    kind_label: &str,
    home_dir: Option<&Path>,
    now: SystemTime,
    note: Option<String>,
    thumbnail_eligible: bool,
) -> Result<(MetadataPreview, Option<u64>), String> {
    let metadata = fs::metadata(path)
        .or_else(|_| fs::symlink_metadata(path))
        .map_err(|err| format_read_error(path, &err))?;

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

    Ok((
        MetadataPreview {
            kind_label: kind_label.to_owned(),
            size_label,
            packed_label: None,
            dir_size: DirSizeDisplay::None,
            modified_label,
            permissions_label,
            item_count_label,
            display_path: zfs::abbreviate_home(path, home_dir),
            note,
            thumbnail_eligible,
            thumbnail: None,
        },
        file_size,
    ))
}

/// Gathers filesystem metadata (size, modified time, POSIX mode, bounded dir count) off-thread.
#[must_use]
fn load_metadata_outcome(
    path: &Path,
    entry_kind: EntryKind,
    kind_label: &str,
    home_dir: Option<&Path>,
    now: SystemTime,
    note: Option<String>,
    thumbnail_eligible: bool,
) -> PreviewOutcome {
    match load_file_metadata(
        path,
        entry_kind,
        kind_label,
        home_dir,
        now,
        note,
        thumbnail_eligible,
    ) {
        Ok((meta, file_size)) => {
            PreviewOutcome::new(path, kind_label, file_size, PreviewPayload::Metadata(meta))
        }
        Err(err) => PreviewOutcome::error(path, kind_label, None, err),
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
            return Some(format!(
                "{}+ items",
                format_thousands(DIR_COUNT_LIMIT as u64)
            ));
        }
    }
    Some(format_item_count(count as u64))
}

/// Formats UNIX permission bits as `rwxr-xr-x (0755)`.
#[must_use]
fn format_posix_permissions(mode: u32) -> String {
    let bits = mode & 0o777;
    let mut text = String::with_capacity(16);
    for shift in [6, 3, 0] {
        let triad = (bits >> shift) & 0o7;
        text.push(if triad & 0o4 != 0 { 'r' } else { '-' });
        text.push(if triad & 0o2 != 0 { 'w' } else { '-' });
        text.push(if triad & 0o1 != 0 { 'x' } else { '-' });
    }
    let _ = write!(&mut text, " ({bits:04o})");
    text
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
