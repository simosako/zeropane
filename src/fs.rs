//! Filesystem enumeration, macOS `.app` bundle detection, and metadata formatting.

use std::fs;
use std::path::{Component, Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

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
    /// Full filesystem path.
    pub path: PathBuf,
    /// Entry classification.
    pub kind: EntryKind,
    /// Byte size for regular files (`None` for directories, `.app` bundles, and `..`).
    pub size_bytes: Option<u64>,
    /// Pre-formatted size label (e.g., `2.6 KB`, `--`).
    pub size_label: String,
    /// Pre-formatted modification timestamp label (e.g., `2m ago`, `2026-12-13`).
    pub modified_label: String,
}

impl DirEntry {
    /// Builds a synthetic `..` parent row pointing to `parent_path`.
    #[must_use]
    pub fn parent_row(parent_path: PathBuf) -> Self {
        Self {
            name: "..".to_owned(),
            path: parent_path,
            kind: EntryKind::Parent,
            size_bytes: None,
            size_label: String::new(),
            modified_label: String::new(),
        }
    }

    /// Builds a display entry from raw metadata (useful for both live FS reads and deterministic scenes).
    #[must_use]
    pub fn from_parts(
        name: String,
        path: PathBuf,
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
            path,
            kind,
            size_bytes: effective_size,
            size_label,
            modified_label,
        }
    }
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

/// Returns true if `name` ends with `.app` (case-insensitive) and has a non-empty stem.
#[must_use]
pub fn is_app_bundle_name(name: &str) -> bool {
    name.len() > 4 && name[name.len() - 4..].eq_ignore_ascii_case(".app")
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
            .map(|home| home.join(rest))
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
    let metadata = fs::metadata(&resolved).map_err(|err| match err.kind() {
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

/// Reads and sorts entries for `dir` off the UI thread.
///
/// Includes a leading `..` row whenever `dir` has a parent directory. Broken symlinks and
/// entries whose metadata cannot be followed fall back gracefully instead of failing the whole
/// listing.
pub fn read_directory_entries(dir: &Path, now: SystemTime) -> Result<Vec<DirEntry>, String> {
    let read_dir = fs::read_dir(dir).map_err(|err| format_io_error(dir, &err))?;

    let mut keyed_entries: Vec<(u8, String, DirEntry)> = Vec::new();

    for item in read_dir {
        let Ok(raw) = item else {
            continue;
        };
        let path = raw.path();
        let name = raw.file_name().to_string_lossy().into_owned();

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
        let sort_key = name.to_lowercase();
        let entry = DirEntry::from_parts(name, path, kind, size_bytes, modified_label);
        keyed_entries.push((kind.sort_group(), sort_key, entry));
    }

    keyed_entries.sort_by(|(group_a, key_a, entry_a), (group_b, key_b, entry_b)| {
        group_a
            .cmp(group_b)
            .then_with(|| key_a.cmp(key_b))
            .then_with(|| entry_a.name.cmp(&entry_b.name))
    });

    let mut entries = Vec::with_capacity(keyed_entries.len() + usize::from(dir.parent().is_some()));
    if let Some(parent) = dir.parent() {
        entries.push(DirEntry::parent_row(parent.to_path_buf()));
    }
    entries.extend(keyed_entries.into_iter().map(|(_, _, entry)| entry));
    Ok(entries)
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

/// Formats a raw byte count into concise human-readable SI units.
#[must_use]
pub fn format_bytes(bytes: u64) -> String {
    const KB: f64 = 1_000.0;
    const MB: f64 = 1_000_000.0;
    const GB: f64 = 1_000_000_000.0;
    const TB: f64 = 1_000_000_000_000.0;

    if bytes < 1_000 {
        format!("{bytes} B")
    } else if (bytes as f64) < MB {
        format!("{:.1} KB", bytes as f64 / KB)
    } else if (bytes as f64) < GB {
        format!("{:.1} MB", bytes as f64 / MB)
    } else if (bytes as f64) < TB {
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

/// Compares two directory entries using the standard directories-first, case-insensitive ordering.
#[cfg(test)]
fn compare_entries(a: &DirEntry, b: &DirEntry) -> std::cmp::Ordering {
    a.kind
        .sort_group()
        .cmp(&b.kind.sort_group())
        .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
        .then_with(|| a.name.cmp(&b.name))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cmp::Ordering;
    use std::time::Duration;

    fn temp_test_dir(tag: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let dir = std::env::temp_dir().join(format!(
            "zeropane-fs-test-{tag}-{}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).expect("create temp test dir");
        dir
    }

    #[test]
    fn abbreviate_home_replaces_prefix_with_tilde() {
        let home = Path::new("/Users/sim");
        assert_eq!(abbreviate_home(Path::new("/Users/sim"), Some(home)), "~");
        assert_eq!(
            abbreviate_home(Path::new("/Users/sim/Projects/zeropane"), Some(home)),
            "~/Projects/zeropane"
        );
        assert_eq!(
            abbreviate_home(Path::new("/Applications"), Some(home)),
            "/Applications"
        );
        assert_eq!(
            abbreviate_home(Path::new("/Users/sim/Documents"), None),
            "/Users/sim/Documents"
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
    fn read_directory_sorts_parent_then_dirs_then_files_case_insensitively() {
        let dir = temp_test_dir("sort");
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
        assert!(
            entries
                .windows(2)
                .all(|w| compare_entries(&w[0], &w[1]) != Ordering::Greater)
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn read_directory_handles_broken_symlink_gracefully() {
        let dir = temp_test_dir("broken-link");
        fs::write(dir.join("ok.txt"), b"123").expect("write ok.txt");
        #[cfg(unix)]
        std::os::unix::fs::symlink(dir.join("does-not-exist"), dir.join("broken.link"))
            .expect("create broken symlink");

        let entries = read_directory_entries(&dir, SystemTime::now()).expect("read dir");
        let names: Vec<&str> = entries.iter().map(|e| e.name.as_str()).collect();
        assert!(names.contains(&"ok.txt"));
        assert!(names.contains(&"broken.link"));

        let _ = fs::remove_dir_all(&dir);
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
        let root = temp_test_dir("jump");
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
            Ok(JumpTarget::Directory(root.clone()))
        );
        assert_eq!(
            resolve_jump_path("~/docs/", &sub, Some(&root)),
            Ok(JumpTarget::Directory(sibling.clone()))
        );

        // Relative path with ".." normalization.
        assert_eq!(
            resolve_jump_path("../../docs", &sub, Some(&root)),
            Ok(JumpTarget::Directory(sibling.clone()))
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
                dir: root.clone(),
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

        let _ = fs::remove_dir_all(&root);
    }
}
