//! Filesystem enumeration, macOS `.app` bundle detection, and metadata formatting.

use std::cmp::Ordering;
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::{Component, Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::location::Location;

/// Active column used to sort entries within a pane.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum SortColumn {
    #[default]
    Name,
    Size,
    Modified,
}

impl SortColumn {
    /// Returns the intuitive initial direction when switching from another column.
    #[must_use]
    pub const fn default_direction(self) -> SortDirection {
        match self {
            Self::Name => SortDirection::Ascending,
            Self::Size | Self::Modified => SortDirection::Descending,
        }
    }

    /// Human-readable column title for status notices and accessibility labels.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Name => "Name",
            Self::Size => "Size",
            Self::Modified => "Date Modified",
        }
    }

    /// Returns `true` if `self` and `other` represent the same sort column.
    #[must_use]
    pub const fn is_same(self, other: Self) -> bool {
        match (self, other) {
            (Self::Name, Self::Name)
            | (Self::Size, Self::Size)
            | (Self::Modified, Self::Modified) => true,
            (Self::Name, Self::Size | Self::Modified)
            | (Self::Size, Self::Name | Self::Modified)
            | (Self::Modified, Self::Name | Self::Size) => false,
        }
    }
}

/// Direction for per-pane entry sorting.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum SortDirection {
    #[default]
    Ascending,
    Descending,
}

impl SortDirection {
    /// Reverses the sort direction.
    #[must_use]
    pub const fn reversed(self) -> Self {
        match self {
            Self::Ascending => Self::Descending,
            Self::Descending => Self::Ascending,
        }
    }

    /// Compact column-header indicator matching zeropane's minimal chrome.
    #[must_use]
    pub const fn indicator(self) -> &'static str {
        match self {
            Self::Ascending => "^",
            Self::Descending => "v",
        }
    }
}

/// Complete per-pane sort configuration.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct SortSpec {
    pub column: SortColumn,
    pub direction: SortDirection,
}

impl SortSpec {
    /// Constructs a sort specification for `column` and `direction`.
    #[must_use]
    pub const fn new(column: SortColumn, direction: SortDirection) -> Self {
        Self { column, direction }
    }

    /// Applies a click or shortcut for `column`: reverses direction if already active,
    /// otherwise switches to `column` with its intuitive default direction.
    #[must_use]
    pub const fn toggled(self, column: SortColumn) -> Self {
        if self.column.is_same(column) {
            Self {
                column,
                direction: self.direction.reversed(),
            }
        } else {
            Self {
                column,
                direction: column.default_direction(),
            }
        }
    }
}

/// Classification of a directory entry shown in a file pane.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EntryKind {
    /// Synthetic parent directory navigation row (`..`).
    Parent,
    /// Regular directory that can be navigated into.
    Directory,
    /// macOS application bundle (`.app` directory) launched natively rather than entered.
    AppBundle,
    /// Regular file or symlink to a non-directory target.
    File,
}

impl EntryKind {
    /// Sort group: `Parent` first, then regular `Directory`, then files and `.app` bundles.
    const fn sort_group(self) -> u8 {
        match self {
            Self::Parent => 0,
            Self::Directory => 1,
            Self::AppBundle | Self::File => 2,
        }
    }
}

/// A single row in a pane's directory listing with pre-formatted display metadata.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DirEntry {
    /// Display name (without trailing slash; UI decorates directories).
    pub name: String,
    /// Full entry location (local filesystem path or remote SSH path).
    pub path: Location,
    /// Entry classification.
    pub kind: EntryKind,
    /// Whether this entry is a symbolic link (captured without extra `STAT` round trips on SSH).
    pub is_symlink: bool,
    /// Optional POSIX mode bits (`st_mode` / SFTP permissions) when available.
    pub mode: Option<u32>,
    /// Byte size for regular files, or on-demand calculated logical size for directories / `.app` bundles.
    pub size_bytes: Option<u64>,
    /// Whether `size_bytes` came from a partial directory scan that skipped unreadable subdirectories.
    pub size_partial: bool,
    /// Pre-formatted size label (e.g., `2.6 KB`, `~1.2 GB`, `--`).
    pub size_label: String,
    /// Raw modification timestamp used for accurate `Date Modified` sorting.
    pub modified_at: Option<SystemTime>,
    /// Pre-formatted modification timestamp label (e.g., `2m ago`, `2026-12-13`).
    pub modified_label: String,
    /// Cached POSIX device ID (`st_dev`) captured off the UI thread for zero-I/O volume checks.
    pub dev_id: Option<u64>,
}

impl DirEntry {
    /// Builds a synthetic `..` parent row pointing to `parent_path`.
    #[must_use]
    pub fn parent_row(parent_path: impl Into<Location>) -> Self {
        Self {
            name: "..".to_owned(),
            path: parent_path.into(),
            kind: EntryKind::Parent,
            is_symlink: false,
            mode: None,
            size_bytes: None,
            size_partial: false,
            size_label: String::new(),
            modified_at: None,
            modified_label: String::new(),
            dev_id: None,
        }
    }

    /// Builds a display entry from raw metadata (useful for both live FS reads and deterministic scenes).
    #[must_use]
    pub fn from_parts(
        name: String,
        path: impl Into<Location>,
        kind: EntryKind,
        size_bytes: Option<u64>,
        modified_label: String,
    ) -> Self {
        let effective_size = match kind {
            EntryKind::File => size_bytes,
            EntryKind::Parent | EntryKind::Directory | EntryKind::AppBundle => None,
        };
        let size_label = format_size(kind, effective_size);
        Self {
            name,
            path: path.into(),
            kind,
            is_symlink: false,
            mode: None,
            size_bytes: effective_size,
            size_partial: false,
            size_label,
            modified_at: None,
            modified_label,
            dev_id: None,
        }
    }

    /// Borrows this entry's local filesystem path when backed by [`Location::Local`].
    #[must_use]
    pub fn as_local_path(&self) -> Option<&Path> {
        self.path.as_local_path()
    }

    /// Returns `true` when this entry lives on a remote filesystem.
    #[must_use]
    pub const fn is_remote(&self) -> bool {
        self.path.is_remote()
    }

    /// Returns `true` when this entry lives inside a read-only virtual `.zip` archive.
    #[must_use]
    pub const fn is_zip(&self) -> bool {
        self.path.is_zip()
    }

    /// Returns this entry's absolute POSIX path string (local or remote) for plain-text copying.
    #[must_use]
    pub fn posix_path_string(&self) -> String {
        self.path.posix_path_string()
    }

    /// Marks whether this entry is a symbolic link.
    #[must_use]
    pub const fn with_symlink(mut self, is_symlink: bool) -> Self {
        self.is_symlink = is_symlink;
        self
    }

    /// Attaches optional POSIX mode/permission bits.
    #[must_use]
    pub const fn with_mode(mut self, mode: Option<u32>) -> Self {
        self.mode = mode;
        self
    }

    /// Applies an on-demand calculated logical size to a directory or `.app` bundle entry.
    pub fn apply_calculated_size(&mut self, bytes: u64, partial: bool) {
        if matches!(self.kind, EntryKind::Directory | EntryKind::AppBundle) {
            self.size_bytes = Some(bytes);
            self.size_partial = partial;
            self.size_label = format_calculated_size(bytes, partial);
        }
    }

    /// Builder helper attaching a calculated directory or `.app` bundle size (useful for tests).
    #[cfg(test)]
    #[must_use]
    pub fn with_calculated_size(mut self, bytes: u64, partial: bool) -> Self {
        self.apply_calculated_size(bytes, partial);
        self
    }

    /// Attaches a raw modification timestamp for `Date Modified` sorting.
    #[must_use]
    pub const fn with_modified_at(mut self, modified_at: Option<SystemTime>) -> Self {
        self.modified_at = modified_at;
        self
    }

    /// Attaches a cached filesystem device ID (`st_dev`) for volume comparisons.
    #[must_use]
    pub const fn with_dev_id(mut self, dev_id: Option<u64>) -> Self {
        self.dev_id = dev_id;
        self
    }
}

/// Directory listing result bundled with cached volume device IDs, canonical path, and truncation flag.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DirListing {
    pub entries: Vec<DirEntry>,
    pub dev_id: Option<u64>,
    pub parent_dev_id: Option<u64>,
    pub canonical_cwd: Option<PathBuf>,
    /// `true` when a bounded remote directory listing stopped at the safety entry cap.
    pub truncated: bool,
}

/// Returns `true` for Unix dotfiles (names starting with `.`), excluding the synthetic `..` row.
#[must_use]
pub fn is_hidden_entry(entry: &DirEntry) -> bool {
    entry.kind != EntryKind::Parent && entry.name.starts_with('.')
}

/// Sorts `entries` in place according to `spec`, keeping `..` first, regular directories grouped
/// before files and `.app` bundles, and breaking ties deterministically by `Name` ascending.
pub fn sort_entries(entries: &mut [DirEntry], spec: SortSpec) {
    entries.sort_by(|a, b| compare_entries_with_spec(a, b, spec));
}

fn compare_entries_with_spec(a: &DirEntry, b: &DirEntry, spec: SortSpec) -> Ordering {
    let group_ord = a.kind.sort_group().cmp(&b.kind.sort_group());
    if group_ord != Ordering::Equal {
        return group_ord;
    }

    let directed = match spec.column {
        SortColumn::Name => {
            let ord = compare_names_case_insensitive(&a.name, &b.name);
            return match spec.direction {
                SortDirection::Ascending => ord,
                SortDirection::Descending => ord.reverse(),
            };
        }
        SortColumn::Size => match (a.size_bytes, b.size_bytes) {
            (Some(sa), Some(sb)) => match spec.direction {
                SortDirection::Ascending => sa.cmp(&sb),
                SortDirection::Descending => sb.cmp(&sa),
            },
            // Always place entries with known sizes ahead of uncalculated (`--`) entries.
            (Some(_), None) => Ordering::Less,
            (None, Some(_)) => Ordering::Greater,
            (None, None) => Ordering::Equal,
        },
        SortColumn::Modified => match (a.modified_at, b.modified_at) {
            (Some(ma), Some(mb)) => match spec.direction {
                SortDirection::Ascending => ma.cmp(&mb),
                SortDirection::Descending => mb.cmp(&ma),
            },
            // Always place entries with known timestamps ahead of missing (`--`) timestamps.
            (Some(_), None) => Ordering::Less,
            (None, Some(_)) => Ordering::Greater,
            (None, None) => Ordering::Equal,
        },
    };
    if directed != Ordering::Equal {
        return directed;
    }

    compare_names_case_insensitive(&a.name, &b.name)
}

/// Case-insensitive name comparison with zero heap allocations for both ASCII and Unicode strings.
#[must_use]
pub(crate) fn compare_names_case_insensitive(a: &str, b: &str) -> Ordering {
    let ci = if a.is_ascii() && b.is_ascii() {
        a.bytes()
            .map(|byte| byte.to_ascii_lowercase())
            .cmp(b.bytes().map(|byte| byte.to_ascii_lowercase()))
    } else {
        a.chars()
            .flat_map(char::to_lowercase)
            .cmp(b.chars().flat_map(char::to_lowercase))
    };
    ci.then_with(|| a.cmp(b))
}

/// Returns a human-readable display name for `path`: its final path component, or the full
/// lossy path string when `path` has no file name (such as `/`).
#[must_use]
pub(crate) fn entry_display_name(path: &Path) -> String {
    path.file_name().map_or_else(
        || path.display().to_string(),
        |name| name.to_string_lossy().into_owned(),
    )
}

/// Returns the user's home directory from `HOME`, if set and non-empty.
#[must_use]
pub fn home_dir() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
}

/// Picks a valid initial directory on startup: `$HOME`, falling back to `/` if unavailable.
#[must_use]
pub fn default_start_dir() -> PathBuf {
    if let Some(home) = home_dir()
        && home.is_dir()
    {
        return home;
    }
    PathBuf::from("/")
}

/// Abbreviates `path` with a leading `~` when it resides under `home`.
#[must_use]
pub fn abbreviate_home(path: &Path, home: Option<&Path>) -> String {
    if let Some(home_path) = home {
        if path == home_path {
            return "~".to_owned();
        }
        if let Ok(relative) = path.strip_prefix(home_path) {
            return format!("~/{}", relative.display());
        }
    }
    path.display().to_string()
}

/// Returns a concise title for the directory (its final component, or `/` for filesystem root).
#[must_use]
pub fn dir_title(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "/".to_owned())
}

/// Classifies an entry using its directory flag and filename (detecting macOS `.app` bundles).
#[must_use]
pub fn classify_entry(name: &str, is_dir: bool) -> EntryKind {
    if is_dir {
        if is_app_bundle_name(name) {
            EntryKind::AppBundle
        } else {
            EntryKind::Directory
        }
    } else {
        EntryKind::File
    }
}

/// Classifies a remote entry: remote `.app` folders are always regular directories rather than
/// launchable local macOS application bundles.
#[must_use]
pub const fn classify_remote_entry(is_dir: bool) -> EntryKind {
    if is_dir {
        EntryKind::Directory
    } else {
        EntryKind::File
    }
}

/// Formats POSIX mode/permission bits into a concise human-readable string (e.g., `rwxr-xr-x (0755)`).
#[must_use]
pub fn format_posix_permissions(mode: u32) -> String {
    let perms = mode & 0o7777;
    let mut rwx = String::with_capacity(9);
    let flags = [
        (0o400, 'r'),
        (0o200, 'w'),
        (0o100, 'x'),
        (0o040, 'r'),
        (0o020, 'w'),
        (0o010, 'x'),
        (0o004, 'r'),
        (0o002, 'w'),
        (0o001, 'x'),
    ];
    for (bit, ch) in flags {
        rwx.push(if perms & bit != 0 { ch } else { '-' });
    }
    format!("{rwx} ({:04o})", perms & 0o777)
}

/// Returns true if `name` ends with `.app` (case-insensitive) and has a non-empty stem.
#[must_use]
pub fn is_app_bundle_name(name: &str) -> bool {
    let bytes = name.as_bytes();
    bytes.len() > 4
        && bytes
            .last_chunk::<4>()
            .is_some_and(|suffix| suffix.eq_ignore_ascii_case(b".app"))
}

/// Resolved destination for keyboard direct path navigation (`⇧⌘G` / `⌘L`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum JumpTarget {
    /// Navigate directly into this directory.
    Directory(PathBuf),
    /// Navigate into `dir` and select `entry_name` (for regular files and macOS `.app` bundles).
    SelectInParent { dir: PathBuf, entry_name: String },
}

/// Resolves a user-entered path string against `cwd` and `home_dir`.
///
/// Trims surrounding whitespace, expands `~` / `~/...`, resolves relative paths against `cwd`,
/// normalizes `.` and `..` segments lexically, and classifies existing targets into directories
/// or parent-selection targets (for regular files and `.app` bundles).
pub fn resolve_jump_path(
    raw: &str,
    cwd: &Path,
    home_dir: Option<&Path>,
) -> Result<JumpTarget, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("Enter a path".to_owned());
    }

    let expanded = if trimmed == "~" {
        home_dir
            .map(Path::to_path_buf)
            .ok_or_else(|| "Home directory is unavailable".to_owned())?
    } else if let Some(rest) = trimmed.strip_prefix("~/") {
        home_dir
            .map(|home| home.join(rest.trim_start_matches('/')))
            .ok_or_else(|| "Home directory is unavailable".to_owned())?
    } else {
        let candidate = Path::new(trimmed);
        if candidate.is_absolute() {
            candidate.to_path_buf()
        } else {
            cwd.join(candidate)
        }
    };

    let resolved = normalize_lexical(&expanded);
    let metadata = fs::metadata(&resolved)
        .or_else(|_| fs::symlink_metadata(&resolved))
        .map_err(|err| match err.kind() {
            std::io::ErrorKind::NotFound => format!("Path not found: {}", resolved.display()),
            std::io::ErrorKind::PermissionDenied => {
                format!("Permission denied: {}", resolved.display())
            }
            _ => format!("Cannot open {}: {err}", resolved.display()),
        })?;

    let entry_name = resolved
        .file_name()
        .map(|name| name.to_string_lossy().into_owned());
    let is_app = metadata.is_dir() && entry_name.as_deref().is_some_and(is_app_bundle_name);

    if metadata.is_dir() && !is_app {
        Ok(JumpTarget::Directory(resolved))
    } else {
        let dir = resolved
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from("/"));
        let name =
            entry_name.ok_or_else(|| format!("Cannot select path: {}", resolved.display()))?;
        Ok(JumpTarget::SelectInParent {
            dir,
            entry_name: name,
        })
    }
}

/// Lexically normalizes `.` and `..` components without touching the filesystem.
fn normalize_lexical(path: &Path) -> PathBuf {
    let mut parts: Vec<Component<'_>> = Vec::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                if matches!(parts.last(), Some(Component::Normal(_))) {
                    parts.pop();
                }
            }
            Component::RootDir | Component::Normal(_) | Component::Prefix(_) => {
                parts.push(component);
            }
        }
    }
    if parts.is_empty() {
        PathBuf::from("/")
    } else {
        parts.iter().collect()
    }
}

/// Reads and sorts entries for `dir` along with cached directory/parent device IDs off the UI thread.
///
/// Includes a leading `..` row whenever `dir` has a parent directory. Broken symlinks and
/// entries whose metadata cannot be followed fall back gracefully instead of failing the whole
/// listing.
pub fn read_directory_listing(dir: &Path, now: SystemTime) -> Result<DirListing, String> {
    let read_dir = fs::read_dir(dir).map_err(|err| format_io_error(dir, &err))?;
    let (dev_id, parent_dev_id) = read_dir_dev_ids(dir);
    let canonical_cwd = fs::canonicalize(dir).ok();

    let mut entries: Vec<DirEntry> = Vec::new();
    if let Some(parent) = dir.parent() {
        entries.push(DirEntry::parent_row(parent.to_path_buf()).with_dev_id(parent_dev_id));
    }

    for item in read_dir {
        let Ok(raw) = item else {
            continue;
        };
        let path = raw.path();
        let name = raw.file_name().to_string_lossy().into_owned();
        let is_symlink = raw.file_type().ok().is_some_and(|ft| ft.is_symlink());

        // Follow symlinks first so symlinked folders navigate cleanly; fall back to symlink
        // metadata so broken symlinks remain visible without failing the directory read.
        let metadata = fs::metadata(&path)
            .or_else(|_| fs::symlink_metadata(&path))
            .ok();
        let is_dir = metadata.as_ref().is_some_and(fs::Metadata::is_dir);
        let kind = classify_entry(&name, is_dir);
        let size_bytes = if kind == EntryKind::File {
            metadata.as_ref().map(fs::Metadata::len)
        } else {
            None
        };
        let modified = metadata.as_ref().and_then(|meta| meta.modified().ok());
        let modified_label = format_modified(modified, now);
        // Symlink entries reside on `dir`'s own filesystem volume (matching `device_id`), not on
        // the symlink target's volume.
        let entry_dev_id = if is_symlink {
            dev_id.or_else(|| fs::symlink_metadata(&path).ok().map(|m| m.dev()))
        } else {
            metadata.as_ref().map(MetadataExt::dev)
        };
        let mode = metadata.as_ref().map(MetadataExt::mode);
        let entry = DirEntry::from_parts(name, path, kind, size_bytes, modified_label)
            .with_symlink(is_symlink)
            .with_mode(mode)
            .with_modified_at(modified)
            .with_dev_id(entry_dev_id);
        entries.push(entry);
    }

    sort_entries(&mut entries, SortSpec::default());
    Ok(DirListing {
        entries,
        dev_id,
        parent_dev_id,
        canonical_cwd,
        truncated: false,
    })
}

/// Reads the POSIX device ID (`st_dev`) for `path` off the UI thread.
///
/// Uses `symlink_metadata` first so symlinks report the volume where the link entry itself lives,
/// falling back to `metadata` and finally `path.parent()` if needed.
#[must_use]
pub fn device_id(path: &Path) -> Option<u64> {
    fs::symlink_metadata(path)
        .or_else(|_| fs::metadata(path))
        .ok()
        .map(|meta| meta.dev())
        .or_else(|| {
            path.parent()
                .and_then(|parent| fs::metadata(parent).ok().map(|meta| meta.dev()))
        })
}

/// Reads the POSIX device IDs (`st_dev`) for `dir` and its parent directory off the UI thread.
#[must_use]
fn read_dir_dev_ids(dir: &Path) -> (Option<u64>, Option<u64>) {
    let dev_id = fs::metadata(dir).ok().map(|meta| meta.dev());
    let parent_dev_id = dir
        .parent()
        .and_then(|parent| fs::metadata(parent).ok().map(|meta| meta.dev()));
    (dev_id, parent_dev_id)
}

/// Reads and sorts entries for `dir` off the UI thread.
#[cfg(test)]
pub fn read_directory_entries(dir: &Path, now: SystemTime) -> Result<Vec<DirEntry>, String> {
    read_directory_listing(dir, now).map(|listing| listing.entries)
}

/// Formats an entry's size using macOS Finder-style decimal SI units (`B`, `KB`, `MB`, `GB`, `TB`).
#[must_use]
pub fn format_size(kind: EntryKind, size_bytes: Option<u64>) -> String {
    match kind {
        EntryKind::Parent => String::new(),
        EntryKind::Directory | EntryKind::AppBundle => "--".to_owned(),
        EntryKind::File => match size_bytes {
            Some(bytes) => format_bytes(bytes),
            None => "--".to_owned(),
        },
    }
}

/// Formats an on-demand calculated directory or `.app` bundle size, prefixing `~` when unreadable
/// subdirectories were skipped.
#[must_use]
pub fn format_calculated_size(bytes: u64, partial: bool) -> String {
    if partial {
        format!("~{}", format_bytes(bytes))
    } else {
        format_bytes(bytes)
    }
}

/// Formats a raw byte count into concise human-readable SI units.
#[must_use]
pub fn format_bytes(bytes: u64) -> String {
    const KB: f64 = 1_000.0;
    const MB: f64 = 1_000_000.0;
    const GB: f64 = 1_000_000_000.0;
    const TB: f64 = 1_000_000_000_000.0;

    if bytes < 1_000 {
        format!("{bytes} B")
    } else if bytes < 999_950 {
        format!("{:.1} KB", bytes as f64 / KB)
    } else if bytes < 999_950_000 {
        format!("{:.1} MB", bytes as f64 / MB)
    } else if bytes < 999_950_000_000 {
        format!("{:.1} GB", bytes as f64 / GB)
    } else {
        format!("{:.1} TB", bytes as f64 / TB)
    }
}

/// Formats a modification timestamp relative to `now` (`just now`, `2m ago`, `3h ago`, `4d ago`)
/// or as `YYYY-MM-DD` (UTC) for timestamps older than 7 days or in the future.
#[must_use]
pub fn format_modified(modified: Option<SystemTime>, now: SystemTime) -> String {
    let Some(ts) = modified else {
        return "--".to_owned();
    };

    if let Ok(elapsed) = now.duration_since(ts) {
        let secs = elapsed.as_secs();
        if secs < 60 {
            return "just now".to_owned();
        }
        if secs < 3_600 {
            return format!("{}m ago", secs / 60);
        }
        if secs < 86_400 {
            return format!("{}h ago", secs / 3_600);
        }
        if secs < 7 * 86_400 {
            return format!("{}d ago", secs / 86_400);
        }
    }

    format_utc_date(ts)
}

/// Formats a `SystemTime` as `YYYY-MM-DD` in UTC without external date crates.
fn format_utc_date(ts: SystemTime) -> String {
    let days_since_epoch = match ts.duration_since(UNIX_EPOCH) {
        Ok(dur) => (dur.as_secs() / 86_400) as i64,
        Err(err) => {
            let secs = err.duration().as_secs();
            -(secs.div_ceil(86_400) as i64)
        }
    };
    let (year, month, day) = civil_from_days(days_since_epoch);
    format!("{year:04}-{month:02}-{day:02}")
}

/// Converts days since 1970-01-01 to proleptic Gregorian `(year, month, day)`.
///
/// Based on Howard Hinnant's civil-from-days algorithm.
const fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = y + if m <= 2 { 1 } else { 0 };
    (year, m as u32, d as u32)
}

fn format_io_error(dir: &Path, err: &std::io::Error) -> String {
    match err.kind() {
        std::io::ErrorKind::PermissionDenied => {
            format!("Permission denied: {}", dir.display())
        }
        std::io::ErrorKind::NotFound => format!("Directory not found: {}", dir.display()),
        _ => format!("Cannot open {}: {err}", dir.display()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::TestDir;
    use std::time::Duration;

    #[test]
    fn abbreviate_home_replaces_prefix_with_tilde() {
        let home = Path::new("/Users/demo");
        assert_eq!(abbreviate_home(Path::new("/Users/demo"), Some(home)), "~");
        assert_eq!(
            abbreviate_home(Path::new("/Users/demo/Projects/zeropane"), Some(home)),
            "~/Projects/zeropane"
        );
        assert_eq!(
            abbreviate_home(Path::new("/Applications"), Some(home)),
            "/Applications"
        );
        assert_eq!(
            abbreviate_home(Path::new("/Users/demo/Documents"), None),
            "/Users/demo/Documents"
        );
    }

    #[test]
    fn classify_entry_detects_macos_app_bundles() {
        assert_eq!(classify_entry("Safari.app", true), EntryKind::AppBundle);
        assert_eq!(classify_entry("Notes.APP", true), EntryKind::AppBundle);
        assert_eq!(classify_entry(".app", true), EntryKind::Directory);
        assert_eq!(classify_entry("src", true), EntryKind::Directory);
        assert_eq!(classify_entry("notes.app", false), EntryKind::File);
        assert_eq!(classify_entry("main.rs", false), EntryKind::File);
    }

    #[test]
    fn is_app_bundle_name_handles_multibyte_names() {
        // Multi-byte UTF-8 names where byte offset `len - 4` falls mid-character must not panic.
        assert!(!is_app_bundle_name("会社関連ドキュメント"));
        assert!(!is_app_bundle_name("ドキュメント"));
        // NFD decomposed form (macOS APFS/HFS+ style combining dakuten).
        assert!(!is_app_bundle_name("ト\u{3099}キュメント"));
        // 4-byte emoji + Japanese characters.
        assert!(!is_app_bundle_name("📁フォルダ"));
        assert!(!is_app_bundle_name("あ"));
        assert!(!is_app_bundle_name(""));
        assert!(!is_app_bundle_name(".app"));
        assert!(is_app_bundle_name("アプリ.app"));
        assert!(is_app_bundle_name("アプリ.APP"));
    }

    #[test]
    fn read_directory_handles_multibyte_folder_and_app_names() {
        let dir = TestDir::new("fs-multibyte");
        fs::create_dir(dir.join("会社関連ドキュメント")).expect("create jp dir");
        fs::create_dir(dir.join("アプリ.app")).expect("create jp app bundle");
        fs::write(dir.join("議事録.md"), b"# notes").expect("write jp file");

        let entries = read_directory_entries(&dir, SystemTime::now()).expect("read dir");
        let dir_entry = entries
            .iter()
            .find(|e| e.name == "会社関連ドキュメント")
            .expect("jp folder present");
        assert_eq!(dir_entry.kind, EntryKind::Directory);

        let app_entry = entries
            .iter()
            .find(|e| e.name == "アプリ.app")
            .expect("jp app present");
        assert_eq!(app_entry.kind, EntryKind::AppBundle);

        let file_entry = entries
            .iter()
            .find(|e| e.name == "議事録.md")
            .expect("jp file present");
        assert_eq!(file_entry.kind, EntryKind::File);
    }

    #[test]
    fn read_directory_sorts_parent_then_dirs_then_files_case_insensitively() {
        let dir = TestDir::new("fs-sort");
        fs::create_dir(dir.join("zeta")).expect("create zeta dir");
        fs::create_dir(dir.join("Alpha")).expect("create Alpha dir");
        fs::create_dir(dir.join("Calculator.app")).expect("create app bundle dir");
        fs::write(dir.join("README.md"), b"hello").expect("write README");
        fs::write(dir.join("apple.txt"), b"a").expect("write apple");

        let entries = read_directory_entries(&dir, SystemTime::now()).expect("read dir");
        let names: Vec<&str> = entries.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(
            names,
            vec![
                "..",
                "Alpha",
                "zeta",
                "apple.txt",
                "Calculator.app",
                "README.md"
            ]
        );
        assert_eq!(entries[0].kind, EntryKind::Parent);
        assert_eq!(entries[1].kind, EntryKind::Directory);
        assert_eq!(entries[4].kind, EntryKind::AppBundle);
        assert_eq!(entries[4].size_label, "--");
        assert_eq!(entries[5].kind, EntryKind::File);
    }

    #[test]
    fn read_directory_handles_broken_symlink_gracefully() {
        let dir = TestDir::new("fs-broken-link");
        fs::write(dir.join("ok.txt"), b"123").expect("write ok.txt");
        #[cfg(unix)]
        std::os::unix::fs::symlink(dir.join("does-not-exist"), dir.join("broken.link"))
            .expect("create broken symlink");

        let entries = read_directory_entries(&dir, SystemTime::now()).expect("read dir");
        let names: Vec<&str> = entries.iter().map(|e| e.name.as_str()).collect();
        assert!(names.contains(&"ok.txt"));
        assert!(names.contains(&"broken.link"));
    }

    #[test]
    fn read_directory_returns_error_for_missing_path() {
        let missing = Path::new("/nonexistent/zeropane-path-should-not-exist");
        let err = read_directory_entries(missing, SystemTime::now()).expect_err("expected error");
        assert!(err.contains("Directory not found"));
    }

    #[test]
    fn format_size_and_bytes_cover_edge_cases() {
        assert_eq!(format_size(EntryKind::Parent, None), "");
        assert_eq!(format_size(EntryKind::Directory, Some(4096)), "--");
        assert_eq!(format_size(EntryKind::AppBundle, Some(4096)), "--");
        assert_eq!(format_size(EntryKind::File, None), "--");
        assert_eq!(format_bytes(0), "0 B");
        assert_eq!(format_bytes(342), "342 B");
        assert_eq!(format_bytes(999), "999 B");
        assert_eq!(format_bytes(1_000), "1.0 KB");
        assert_eq!(format_bytes(2_600), "2.6 KB");
        assert_eq!(format_bytes(1_450_000), "1.4 MB");
        assert_eq!(format_bytes(2_500_000_000), "2.5 GB");
        assert_eq!(format_bytes(3_000_000_000_000), "3.0 TB");
    }

    #[test]
    fn format_modified_formats_relative_and_calendar_dates() {
        // 2026-12-13 00:00:00 UTC = 20_800 days since 1970-01-01
        let now = UNIX_EPOCH + Duration::from_secs(20_800 * 86_400 + 3_600);
        assert_eq!(format_modified(None, now), "--");
        assert_eq!(
            format_modified(Some(now - Duration::from_secs(15)), now),
            "just now"
        );
        assert_eq!(
            format_modified(Some(now - Duration::from_secs(125)), now),
            "2m ago"
        );
        assert_eq!(
            format_modified(Some(now - Duration::from_secs(7_200)), now),
            "2h ago"
        );
        assert_eq!(
            format_modified(Some(now - Duration::from_secs(3 * 86_400)), now),
            "3d ago"
        );
        // 10 days before 2026-12-13 -> 2026-12-03
        assert_eq!(
            format_modified(Some(now - Duration::from_secs(10 * 86_400)), now),
            "2026-12-03"
        );
        // Epoch date check
        assert_eq!(format_modified(Some(UNIX_EPOCH), now), "1970-01-01");
    }

    #[test]
    fn resolve_jump_path_handles_absolute_tilde_relative_files_apps_and_errors() {
        let root = TestDir::new("fs-jump");
        let sub = root.join("projects").join("zeropane");
        let sibling = root.join("docs");
        let app_bundle = root.join("Tool.app");
        let readme = sub.join("README.md");
        fs::create_dir_all(&sub).expect("create sub");
        fs::create_dir_all(&sibling).expect("create sibling");
        fs::create_dir_all(&app_bundle).expect("create app bundle");
        fs::write(&readme, b"hello").expect("write readme");

        // Absolute directory with surrounding whitespace.
        assert_eq!(
            resolve_jump_path(&format!("  {}  ", sub.display()), &root, Some(&root)),
            Ok(JumpTarget::Directory(sub.clone()))
        );

        // Exact tilde and tilde subpath expansion.
        assert_eq!(
            resolve_jump_path("~", &sub, Some(&root)),
            Ok(JumpTarget::Directory(root.to_path_buf()))
        );
        assert_eq!(
            resolve_jump_path("~/docs/", &sub, Some(&root)),
            Ok(JumpTarget::Directory(sibling.clone()))
        );

        // Relative path with ".." normalization.
        assert_eq!(
            resolve_jump_path("../../docs", &sub, Some(&root)),
            Ok(JumpTarget::Directory(sibling))
        );

        // Regular file resolves to parent directory + entry name.
        assert_eq!(
            resolve_jump_path("README.md", &sub, Some(&root)),
            Ok(JumpTarget::SelectInParent {
                dir: sub.clone(),
                entry_name: "README.md".to_owned(),
            })
        );

        // macOS .app bundle resolves to parent directory + bundle name rather than entering it.
        assert_eq!(
            resolve_jump_path("~/Tool.app/", &sub, Some(&root)),
            Ok(JumpTarget::SelectInParent {
                dir: root.to_path_buf(),
                entry_name: "Tool.app".to_owned(),
            })
        );

        // Empty and missing paths return clear errors.
        assert_eq!(
            resolve_jump_path("   ", &sub, Some(&root)),
            Err("Enter a path".to_owned())
        );
        let missing = resolve_jump_path("~/does-not-exist", &sub, Some(&root))
            .expect_err("expected missing error");
        assert!(missing.contains("Path not found"));

        // Tilde without home returns a clear error.
        let no_home = resolve_jump_path("~", &sub, None).expect_err("expected home error");
        assert!(no_home.contains("Home directory is unavailable"));
    }

    #[test]
    fn is_hidden_entry_matches_dotfiles_and_excludes_parent_row() {
        assert!(!is_hidden_entry(&DirEntry::parent_row(PathBuf::from("/"))));
        assert!(is_hidden_entry(&DirEntry::from_parts(
            ".gitignore".to_owned(),
            PathBuf::from("/work/.gitignore"),
            EntryKind::File,
            Some(12),
            "1m ago".to_owned(),
        )));
        assert!(is_hidden_entry(&DirEntry::from_parts(
            ".git".to_owned(),
            PathBuf::from("/work/.git"),
            EntryKind::Directory,
            None,
            "1m ago".to_owned(),
        )));
        assert!(!is_hidden_entry(&DirEntry::from_parts(
            "README.md".to_owned(),
            PathBuf::from("/work/README.md"),
            EntryKind::File,
            Some(12),
            "1m ago".to_owned(),
        )));
    }

    #[test]
    fn sort_entries_orders_name_size_and_modified_keeping_parent_and_dirs_first() {
        let t1 = UNIX_EPOCH + Duration::from_secs(1_000);
        let t2 = UNIX_EPOCH + Duration::from_secs(2_000);
        let t3 = UNIX_EPOCH + Duration::from_secs(3_000);

        let mut entries = vec![
            DirEntry::from_parts(
                "small.txt".to_owned(),
                PathBuf::from("/w/small.txt"),
                EntryKind::File,
                Some(10),
                "old".to_owned(),
            )
            .with_modified_at(Some(t1)),
            DirEntry::from_parts(
                "zeta".to_owned(),
                PathBuf::from("/w/zeta"),
                EntryKind::Directory,
                None,
                "mid".to_owned(),
            )
            .with_modified_at(Some(t2)),
            DirEntry::parent_row(PathBuf::from("/")),
            DirEntry::from_parts(
                "Alpha".to_owned(),
                PathBuf::from("/w/Alpha"),
                EntryKind::Directory,
                None,
                "new".to_owned(),
            )
            .with_modified_at(Some(t3)),
            DirEntry::from_parts(
                "big.bin".to_owned(),
                PathBuf::from("/w/big.bin"),
                EntryKind::File,
                Some(5_000),
                "mid".to_owned(),
            )
            .with_modified_at(Some(t2)),
            DirEntry::from_parts(
                "Notes.app".to_owned(),
                PathBuf::from("/w/Notes.app"),
                EntryKind::AppBundle,
                None,
                "new".to_owned(),
            )
            .with_modified_at(Some(t3)),
        ];

        // Name descending: ".." stays first, dirs reversed, files reversed.
        sort_entries(
            &mut entries,
            SortSpec::new(SortColumn::Name, SortDirection::Descending),
        );
        let names: Vec<&str> = entries.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(
            names,
            vec!["..", "zeta", "Alpha", "small.txt", "Notes.app", "big.bin"]
        );

        // Size descending: dirs tie-break by Name ascending; largest file first, None last.
        sort_entries(
            &mut entries,
            SortSpec::new(SortColumn::Size, SortDirection::Descending),
        );
        let names: Vec<&str> = entries.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(
            names,
            vec!["..", "Alpha", "zeta", "big.bin", "small.txt", "Notes.app"]
        );

        // Size ascending: smallest known size first, uncalculated (`None`) last within each group.
        sort_entries(
            &mut entries,
            SortSpec::new(SortColumn::Size, SortDirection::Ascending),
        );
        let names: Vec<&str> = entries.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(
            names,
            vec!["..", "Alpha", "zeta", "small.txt", "big.bin", "Notes.app"]
        );

        // Modified descending: newest directories first, newest files/apps first.
        sort_entries(
            &mut entries,
            SortSpec::new(SortColumn::Modified, SortDirection::Descending),
        );
        let names: Vec<&str> = entries.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(
            names,
            vec!["..", "Alpha", "zeta", "Notes.app", "big.bin", "small.txt"]
        );

        // Modified ascending: oldest first within each group.
        sort_entries(
            &mut entries,
            SortSpec::new(SortColumn::Modified, SortDirection::Ascending),
        );
        let names: Vec<&str> = entries.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(
            names,
            vec!["..", "zeta", "Alpha", "small.txt", "big.bin", "Notes.app"]
        );
    }

    #[test]
    fn sort_spec_toggled_switches_default_direction_or_reverses() {
        let name_asc = SortSpec::default();
        assert_eq!(
            name_asc.toggled(SortColumn::Name),
            SortSpec::new(SortColumn::Name, SortDirection::Descending)
        );
        let size_desc = name_asc.toggled(SortColumn::Size);
        assert_eq!(
            size_desc,
            SortSpec::new(SortColumn::Size, SortDirection::Descending)
        );
        assert_eq!(
            size_desc.toggled(SortColumn::Size),
            SortSpec::new(SortColumn::Size, SortDirection::Ascending)
        );
        assert_eq!(
            size_desc.toggled(SortColumn::Modified),
            SortSpec::new(SortColumn::Modified, SortDirection::Descending)
        );
        assert_eq!(
            size_desc.toggled(SortColumn::Name),
            SortSpec::new(SortColumn::Name, SortDirection::Ascending)
        );
    }

    #[test]
    fn read_directory_listing_populates_device_ids_for_dir_parent_and_entries() {
        let dir = TestDir::new("fs-dev-id");
        let sub = dir.join("sub");
        fs::create_dir_all(&sub).expect("create temp dir");
        fs::write(dir.join("note.txt"), b"hi").expect("write note");

        let listing = read_directory_listing(&dir, SystemTime::now()).expect("read listing");
        let expected_dev = fs::metadata(&dir).expect("dir meta").dev();
        let expected_parent_dev = fs::metadata(dir.parent().expect("parent"))
            .expect("parent meta")
            .dev();

        assert_eq!(listing.dev_id, Some(expected_dev));
        assert_eq!(listing.parent_dev_id, Some(expected_parent_dev));

        let parent_row = listing
            .entries
            .iter()
            .find(|e| e.kind == EntryKind::Parent)
            .expect("parent row");
        assert_eq!(parent_row.dev_id, Some(expected_parent_dev));

        let sub_row = listing
            .entries
            .iter()
            .find(|e| e.name == "sub")
            .expect("sub dir row");
        assert_eq!(sub_row.dev_id, Some(expected_dev));

        let file_row = listing
            .entries
            .iter()
            .find(|e| e.name == "note.txt")
            .expect("file row");
        assert_eq!(file_row.dev_id, Some(expected_dev));

        // Synthetic entries default to `None` unless explicitly tagged.
        let synthetic = DirEntry::from_parts(
            "virtual.txt".to_owned(),
            PathBuf::from("/virtual/virtual.txt"),
            EntryKind::File,
            Some(10),
            "just now".to_owned(),
        );
        assert_eq!(synthetic.dev_id, None);
        assert_eq!(synthetic.with_dev_id(Some(42)).dev_id, Some(42));
    }

    #[test]
    fn calculated_dir_sizes_format_and_sort_ahead_of_uncalculated_entries() {
        assert_eq!(format_calculated_size(4_800_000_000, false), "4.8 GB");
        assert_eq!(format_calculated_size(1_200_000_000, true), "~1.2 GB");

        let mut entries = vec![
            DirEntry::parent_row(PathBuf::from("/")),
            DirEntry::from_parts(
                "unknown_a".to_owned(),
                PathBuf::from("/w/unknown_a"),
                EntryKind::Directory,
                None,
                "1m ago".to_owned(),
            ),
            DirEntry::from_parts(
                "small_dir".to_owned(),
                PathBuf::from("/w/small_dir"),
                EntryKind::Directory,
                None,
                "1m ago".to_owned(),
            )
            .with_calculated_size(2_000, false),
            DirEntry::from_parts(
                "big_dir".to_owned(),
                PathBuf::from("/w/big_dir"),
                EntryKind::Directory,
                None,
                "1m ago".to_owned(),
            )
            .with_calculated_size(50_000, true),
            DirEntry::from_parts(
                "unknown_b".to_owned(),
                PathBuf::from("/w/unknown_b"),
                EntryKind::Directory,
                None,
                "1m ago".to_owned(),
            ),
            DirEntry::from_parts(
                "Calc.app".to_owned(),
                PathBuf::from("/w/Calc.app"),
                EntryKind::AppBundle,
                None,
                "1m ago".to_owned(),
            )
            .with_calculated_size(8_000, false),
            DirEntry::from_parts(
                "Uncalc.app".to_owned(),
                PathBuf::from("/w/Uncalc.app"),
                EntryKind::AppBundle,
                None,
                "1m ago".to_owned(),
            ),
            DirEntry::from_parts(
                "file.bin".to_owned(),
                PathBuf::from("/w/file.bin"),
                EntryKind::File,
                Some(3_000),
                "1m ago".to_owned(),
            ),
        ];

        assert_eq!(entries[3].size_label, "~50.0 KB");
        assert!(entries[3].size_partial);
        assert_eq!(entries[5].size_label, "8.0 KB");
        assert!(!entries[5].size_partial);

        // Size descending: calculated dirs largest first, then uncalculated dirs by name;
        // files + calculated apps largest first, then uncalculated apps last.
        sort_entries(
            &mut entries,
            SortSpec::new(SortColumn::Size, SortDirection::Descending),
        );
        let names: Vec<&str> = entries.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(
            names,
            vec![
                "..",
                "big_dir",
                "small_dir",
                "unknown_a",
                "unknown_b",
                "Calc.app",
                "file.bin",
                "Uncalc.app",
            ]
        );

        // Size ascending: calculated dirs smallest first, uncalculated dirs STILL last;
        // files + calculated apps smallest first, uncalculated apps STILL last.
        sort_entries(
            &mut entries,
            SortSpec::new(SortColumn::Size, SortDirection::Ascending),
        );
        let names: Vec<&str> = entries.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(
            names,
            vec![
                "..",
                "small_dir",
                "big_dir",
                "unknown_a",
                "unknown_b",
                "file.bin",
                "Calc.app",
                "Uncalc.app",
            ]
        );
    }

    #[test]
    fn format_bytes_and_tilde_double_slash_and_modified_none_last_handle_edges() {
        // Rounding boundary promotes cleanly instead of printing "1000.0 KB".
        assert_eq!(format_bytes(999_949), "999.9 KB");
        assert_eq!(format_bytes(999_950), "1.0 MB");
        assert_eq!(format_bytes(999_949_999), "999.9 MB");
        assert_eq!(format_bytes(999_950_000), "1.0 GB");

        // `~//docs` must stay inside `$HOME` rather than escaping to `/docs`.
        let home = TestDir::new("fs-tilde-escape");
        let docs = home.join("docs");
        fs::create_dir_all(&docs).expect("create docs");
        assert_eq!(
            resolve_jump_path("~//docs", home.path(), Some(home.path())),
            Ok(JumpTarget::Directory(docs))
        );

        // Missing modification timestamps stay last in both ascending and descending sorts.
        let t1 = UNIX_EPOCH + Duration::from_secs(1_000);
        let t2 = UNIX_EPOCH + Duration::from_secs(2_000);
        let mut entries = vec![
            DirEntry::from_parts(
                "no_time.txt".to_owned(),
                PathBuf::from("/w/no_time.txt"),
                EntryKind::File,
                Some(1),
                "--".to_owned(),
            ),
            DirEntry::from_parts(
                "older.txt".to_owned(),
                PathBuf::from("/w/older.txt"),
                EntryKind::File,
                Some(1),
                "old".to_owned(),
            )
            .with_modified_at(Some(t1)),
            DirEntry::from_parts(
                "newer.txt".to_owned(),
                PathBuf::from("/w/newer.txt"),
                EntryKind::File,
                Some(1),
                "new".to_owned(),
            )
            .with_modified_at(Some(t2)),
        ];
        sort_entries(
            &mut entries,
            SortSpec::new(SortColumn::Modified, SortDirection::Ascending),
        );
        assert_eq!(
            entries.iter().map(|e| e.name.as_str()).collect::<Vec<_>>(),
            vec!["older.txt", "newer.txt", "no_time.txt"]
        );
        sort_entries(
            &mut entries,
            SortSpec::new(SortColumn::Modified, SortDirection::Descending),
        );
        assert_eq!(
            entries.iter().map(|e| e.name.as_str()).collect::<Vec<_>>(),
            vec!["newer.txt", "older.txt", "no_time.txt"]
        );
    }

    #[test]
    fn remote_entry_classification_and_permissions_formatting() {
        assert_eq!(classify_remote_entry(true), EntryKind::Directory);
        assert_eq!(classify_remote_entry(false), EntryKind::File);
        assert_eq!(format_posix_permissions(0o100644), "rw-r--r-- (0644)");
        assert_eq!(format_posix_permissions(0o040755), "rwxr-xr-x (0755)");

        let remote_app = DirEntry::from_parts(
            "Remote.app".to_owned(),
            Location::ssh(
                crate::location::SshTarget::new("prod-web"),
                "/opt/Remote.app",
            ),
            classify_remote_entry(true),
            None,
            "1m ago".to_owned(),
        )
        .with_symlink(true)
        .with_mode(Some(0o040755));
        assert_eq!(remote_app.kind, EntryKind::Directory);
        assert!(remote_app.is_remote());
        assert!(remote_app.is_symlink);
        assert_eq!(remote_app.mode, Some(0o040755));
        assert_eq!(remote_app.as_local_path(), None);
        assert_eq!(remote_app.posix_path_string(), "/opt/Remote.app");
    }
}
