//! Non-blocking macOS file operations: recursive copy, cross-volume move, staged overwrite,
//! unique sibling naming, and native `NSFileManager` Trash deletion.

use std::ffi::OsStr;
use std::fs;
use std::io::{self, Read, Write};
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::fs::{self as zp_fs, EntryKind, entry_display_name};
use crate::location::{Location, RemotePath};
use crate::macos_clone::{self, CloneAttempt, RenameExclAttempt};

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(1);

/// Chunk size for cross-volume / non-APFS fallback byte copies (`256 KiB`).
const COPY_CHUNK_SIZE: usize = 256 * 1024;

/// Maximum filesystem entries inspected during a directory pre-scan before falling back to
/// indeterminate progress.
const MAX_PRESCAN_ENTRIES: usize = 50_000;

/// Maximum wall-clock time spent pre-scanning a directory before falling back to indeterminate
/// progress.
const MAX_PRESCAN_DURATION: Duration = Duration::from_millis(400);

/// Cooperative cancellation token shared between the UI thread and background transfer workers.
#[derive(Clone, Debug, Default)]
pub struct TransferControl {
    cancel: Arc<AtomicBool>,
}

impl TransferControl {
    /// Creates a fresh, non-cancelled transfer control token.
    #[must_use]
    pub fn new() -> Self {
        Self {
            cancel: Arc::new(AtomicBool::new(false)),
        }
    }

    /// Requests cooperative cancellation at the next safe boundary.
    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Release);
    }

    /// Returns `true` once cancellation has been requested.
    #[must_use]
    pub fn is_cancelled(&self) -> bool {
        self.cancel.load(Ordering::Acquire)
    }
}

/// Live byte and item progress reported by a running background transfer worker.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TransferProgress {
    pub bytes_done: u64,
    pub bytes_total: Option<u64>,
    pub files_done: u64,
    pub current_entry_name: Option<String>,
}

/// Internal transfer failure distinguishing cooperative user cancellation, top-level destination
/// collisions (which must never remove the pre-existing destination), and OS I/O errors.
#[derive(Debug)]
pub(crate) enum TransferError {
    Cancelled,
    DestinationAlreadyExists(io::Error),
    Io(io::Error),
}

impl From<io::Error> for TransferError {
    fn from(err: io::Error) -> Self {
        Self::Io(err)
    }
}

impl TransferError {
    fn is_destination_already_exists(&self) -> bool {
        matches!(self, Self::DestinationAlreadyExists(_))
    }

    fn into_io_error(self) -> Option<io::Error> {
        match self {
            Self::Cancelled => None,
            Self::DestinationAlreadyExists(err) | Self::Io(err) => Some(err),
        }
    }
}

/// Whether a transfer copies or moves the source entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TransferKind {
    Copy,
    Move,
}

impl TransferKind {
    /// Progressive verb for busy status notices (e.g., `"Copying"`).
    #[must_use]
    pub const fn progressive(self) -> &'static str {
        match self {
            Self::Copy => "Copying",
            Self::Move => "Moving",
        }
    }

    /// Past-tense verb for completion notices (e.g., `"Copied"`).
    #[must_use]
    pub const fn past_tense(self) -> &'static str {
        match self {
            Self::Copy => "Copied",
            Self::Move => "Moved",
        }
    }

    /// Lowercase infinitive verb for error messages (e.g., `"copy"`).
    #[must_use]
    pub const fn infinitive(self) -> &'static str {
        match self {
            Self::Copy => "copy",
            Self::Move => "move",
        }
    }
}

/// User choice when a destination path already exists.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConflictResolution {
    /// Auto-rename the incoming entry using a unique macOS-style sibling name.
    KeepBoth,
    /// Replace the existing destination entry cleanly via backup-swap staging.
    Overwrite,
}

/// A single queued copy or move operation over local or remote SSH locations.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TransferItem {
    pub src: Location,
    pub dst_dir: Location,
}

/// Metadata describing a destination naming conflict presented in the inline confirmation banner.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConflictInfo {
    pub kind: TransferKind,
    pub src: Location,
    pub dst_dir: Location,
    pub target_name: String,
    /// `false` when copying an item into its own parent directory (self-overwrite is forbidden).
    pub allow_overwrite: bool,
}

/// Result of pre-flight validation before running a copy or move.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TransferPlan {
    /// Destination path is free and safe to write directly.
    Ready { dst: PathBuf },
    /// An entry already exists at the destination path; user resolution is required.
    Conflict(ConflictInfo),
    /// Operation is a safe no-op (e.g., moving an entry into its current directory).
    NoOp(String),
    /// Operation is invalid and must be refused (e.g., missing source or copying into itself).
    Invalid(String),
}

/// A completed non-overwritten move pairing original source and actual destination paths.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MoveRecord {
    pub src: PathBuf,
    pub dst: PathBuf,
}

/// Maximum visible character count for an item name embedded in an `Edit -> Undo` / `Redo` title.
const MAX_MENU_ENTRY_NAME_CHARS: usize = 40;

/// Truncates `name` to at most `max_chars` Unicode scalar values, appending `…` when truncated.
fn truncate_menu_name(name: &str, max_chars: usize) -> String {
    if max_chars == 0 {
        return String::new();
    }
    let mut chars = name.chars();
    let mut prefix: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        prefix.pop();
        prefix.push('…');
    }
    prefix
}

/// Reversible file operation recorded in the in-memory undo/redo history stacks.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UndoEntry {
    /// One or more non-overwritten move transfers in forward execution order.
    Move(Vec<MoveRecord>),
    /// An in-place rename from `old_path` to `new_path`.
    Rename {
        old_path: PathBuf,
        new_path: PathBuf,
    },
    /// A newly created directory at `path`.
    CreateFolder { path: PathBuf },
    /// A newly created empty regular file at `path`.
    CreateFile { path: PathBuf },
}

impl UndoEntry {
    /// Formats a Finder-style native macOS `Edit -> Undo` / `Edit -> Redo` menu item title
    /// (for example, `Undo Move "notes.md"`, `Undo Move 3 items`, `Undo Rename "report.md"`,
    /// or `Undo New Folder "Archive"`).
    #[must_use]
    pub fn menu_title(&self, direction: UndoDirection) -> String {
        let verb = match direction {
            UndoDirection::Undo => "Undo",
            UndoDirection::Redo => "Redo",
        };
        match self {
            Self::Move(items) => match items.as_slice() {
                [] => verb.to_owned(),
                [only] => {
                    let name = truncate_menu_name(
                        &entry_display_name(&only.dst),
                        MAX_MENU_ENTRY_NAME_CHARS,
                    );
                    format!("{verb} Move \"{name}\"")
                }
                many => format!("{verb} Move {} items", many.len()),
            },
            Self::Rename { new_path, .. } => {
                let name =
                    truncate_menu_name(&entry_display_name(new_path), MAX_MENU_ENTRY_NAME_CHARS);
                format!("{verb} Rename \"{name}\"")
            }
            Self::CreateFolder { path } => {
                let name = truncate_menu_name(&entry_display_name(path), MAX_MENU_ENTRY_NAME_CHARS);
                format!("{verb} New Folder \"{name}\"")
            }
            Self::CreateFile { path } => {
                let name = truncate_menu_name(&entry_display_name(path), MAX_MENU_ENTRY_NAME_CHARS);
                format!("{verb} New File \"{name}\"")
            }
        }
    }
}

/// Direction in which a history entry is applied.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UndoDirection {
    Undo,
    Redo,
}

impl UndoDirection {
    /// Progressive verb for busy status notices (`"Undoing"` / `"Redoing"`).
    #[must_use]
    pub const fn progressive(self) -> &'static str {
        match self {
            Self::Undo => "Undoing",
            Self::Redo => "Redoing",
        }
    }

    /// Past-tense verb for completion notices (`"Undid"` / `"Redid"`).
    #[must_use]
    pub const fn past_tense(self) -> &'static str {
        match self {
            Self::Undo => "Undid",
            Self::Redo => "Redid",
        }
    }

    /// Lowercase infinitive verb for error messages (`"undo"` / `"redo"`).
    #[must_use]
    pub const fn infinitive(self) -> &'static str {
        match self {
            Self::Undo => "undo",
            Self::Redo => "redo",
        }
    }
}

/// Classification of an undo/redo failure determining stack retention.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HistoryFailureKind {
    /// Blocker can be resolved by the user (e.g., destination collision or non-empty folder).
    Retryable,
    /// Entry is permanently stale (e.g., source or required parent directory no longer exists).
    Unrecoverable,
}

/// A single failure encountered while executing an undo/redo history entry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HistoryFailure {
    pub kind: HistoryFailureKind,
    pub message: String,
}

impl HistoryFailure {
    fn from_io(err: &io::Error, message: String) -> Self {
        Self {
            kind: if err.kind() == io::ErrorKind::NotFound {
                HistoryFailureKind::Unrecoverable
            } else {
                HistoryFailureKind::Retryable
            },
            message,
        }
    }
}

/// Outcome returned from an off-thread undo or redo execution.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HistoryOutcome {
    /// Move undo/redo result with successfully moved items in forward order and any item failures.
    Moved {
        moved: Vec<MoveRecord>,
        failures: Vec<HistoryFailure>,
    },
    /// Rename undo/redo completed cleanly from `from` to `to`.
    Renamed { from: PathBuf, to: PathBuf },
    /// Empty folder was removed (Undo of `CreateFolder`).
    RemovedFolder { path: PathBuf },
    /// Folder was recreated (Redo of `CreateFolder`).
    RecreatedFolder { path: PathBuf },
    /// Empty regular file was removed (Undo of `CreateFile`).
    RemovedFile { path: PathBuf },
    /// Empty regular file was recreated (Redo of `CreateFile`).
    RecreatedFile { path: PathBuf },
    /// Single-item history operation failed without mutating the filesystem.
    Failed(HistoryFailure),
}

/// Outcome returned from an off-thread file operation worker.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OpOutcome {
    /// Copy or move completed cleanly from `src` to `dst`.
    Transferred {
        kind: TransferKind,
        src: Location,
        dst: Location,
        /// `true` when this transfer replaced a pre-existing destination via `Overwrite`.
        overwritten: bool,
    },
    /// Entry was moved to the macOS Trash cleanly.
    Trashed { path: PathBuf },
    /// Multiple entries were moved to the macOS Trash in a single off-thread batch.
    TrashedBatch {
        trashed: Vec<PathBuf>,
        errors: Vec<String>,
    },
    /// Single remote entry was permanently deleted over SFTP.
    DeletedRemote { path: RemotePath },
    /// Multiple remote entries were permanently deleted over SFTP in a single batch.
    DeletedRemoteBatch {
        deleted: Vec<RemotePath>,
        errors: Vec<String>,
    },
    /// Entry was renamed cleanly from `old_path` to `new_path`.
    Renamed {
        old_path: Location,
        new_path: Location,
    },
    /// New directory was created cleanly at `path`.
    CreatedFolder { path: Location },
    /// New empty regular file was created cleanly at `path`.
    CreatedFile { path: Location },
    /// One or more entries were compressed into a `.zip` archive at `output_path`.
    Archived {
        output_path: PathBuf,
        item_count: usize,
    },
    /// A `.zip` archive was extracted cleanly to `output_path`.
    Extracted {
        output_path: PathBuf,
        archive_name: String,
    },
    /// Operation was a safe no-op with a concise user-facing message.
    NoOp(String),
    /// Destination conflict detected (or appeared concurrently before write).
    Conflict(ConflictInfo),
    /// Operation was cooperatively cancelled by the user and cleaned up safely.
    Cancelled,
    /// Operation failed with a concise user-facing error message.
    Error(String),
}

/// Validates a copy or move transfer without mutating the filesystem.
#[must_use]
pub fn plan_transfer(kind: TransferKind, src: &Path, dst_dir: &Path) -> TransferPlan {
    let src_meta = match fs::symlink_metadata(src) {
        Ok(meta) => meta,
        Err(err) => {
            return TransferPlan::Invalid(format!(
                "Cannot {} {}: {}",
                kind.infinitive(),
                entry_display_name(src),
                concise_io_error(&err)
            ));
        }
    };

    let Some(file_name_os) = src.file_name() else {
        return TransferPlan::Invalid(format!("Cannot {} filesystem root", kind.infinitive()));
    };
    let target_name = file_name_os.to_string_lossy().into_owned();

    match fs::metadata(dst_dir) {
        Ok(meta) if meta.is_dir() => {}
        Ok(_) => {
            return TransferPlan::Invalid(format!(
                "Destination is not a directory: {}",
                dst_dir.display()
            ));
        }
        Err(err) => {
            return TransferPlan::Invalid(format!(
                "Destination unavailable: {}",
                concise_io_error(&err)
            ));
        }
    }

    let canon_dst_dir = fs::canonicalize(dst_dir).unwrap_or_else(|_| dst_dir.to_path_buf());
    let canon_src_parent = src
        .parent()
        .and_then(|parent| fs::canonicalize(parent).ok());

    // Refuse copying or moving a real directory into itself or any of its descendants.
    if src_meta.is_dir() {
        let canon_src = fs::canonicalize(src).unwrap_or_else(|_| src.to_path_buf());
        if canon_dst_dir == canon_src || canon_dst_dir.starts_with(&canon_src) {
            return TransferPlan::Invalid(format!(
                "Cannot {} \"{target_name}\" into itself",
                kind.infinitive()
            ));
        }
    }

    let same_dir = canon_src_parent.as_deref() == Some(canon_dst_dir.as_path());
    if same_dir {
        return match kind {
            TransferKind::Move => {
                TransferPlan::NoOp(format!("\"{target_name}\" is already in this folder"))
            }
            TransferKind::Copy => TransferPlan::Conflict(ConflictInfo {
                kind,
                src: Location::Local(src.to_path_buf()),
                dst_dir: Location::Local(dst_dir.to_path_buf()),
                target_name,
                allow_overwrite: false,
            }),
        };
    }

    let target_path = dst_dir.join(file_name_os);
    if fs::symlink_metadata(&target_path).is_ok() {
        return TransferPlan::Conflict(ConflictInfo {
            kind,
            src: Location::Local(src.to_path_buf()),
            dst_dir: Location::Local(dst_dir.to_path_buf()),
            target_name,
            allow_overwrite: true,
        });
    }

    TransferPlan::Ready { dst: target_path }
}

/// Computes a unique macOS-style sibling path inside `dst_dir` (e.g., `main 2.rs`, `MyApp 2.app`).
#[must_use]
pub fn unique_sibling_path(dst_dir: &Path, name: &str, is_dir: bool) -> PathBuf {
    const MAX_SIBLING_ATTEMPTS: u32 = 10_000;
    let (stem, suffix) = split_name_for_duplicate(name, is_dir);
    for counter in 2u32..=MAX_SIBLING_ATTEMPTS {
        let candidate_name = format!("{stem} {counter}{suffix}");
        let candidate = dst_dir.join(candidate_name);
        match fs::symlink_metadata(&candidate) {
            Err(err) if err.kind() == io::ErrorKind::NotFound => return candidate,
            Ok(_) => continue,
            Err(_) => return candidate,
        }
    }
    dst_dir.join(format!("{name} copy"))
}

/// Splits `name` into `(stem, suffix)` preserving file extensions and macOS `.app` suffixes.
#[must_use]
pub(crate) fn split_name_for_duplicate(name: &str, is_dir: bool) -> (&str, &str) {
    if is_dir {
        if zp_fs::is_app_bundle_name(name) {
            let split_at = name.len() - 4;
            return (&name[..split_at], &name[split_at..]);
        }
        return (name, "");
    }

    if let Some(dot_idx) = name.rfind('.')
        && dot_idx > 0
        && dot_idx + 1 < name.len()
    {
        return (&name[..dot_idx], &name[dot_idx..]);
    }
    (name, "")
}

/// Computes the byte offset where Finder-style initial rename selection should end.
///
/// Selects the base name before the extension for regular files and `.app` bundles, and selects
/// the full name for regular directories and extensionless dotfiles (such as `.gitignore`).
#[must_use]
pub fn rename_selection_end(name: &str, kind: EntryKind) -> usize {
    match kind {
        EntryKind::Parent | EntryKind::Directory => name.len(),
        EntryKind::AppBundle => split_name_for_duplicate(name, true).0.len(),
        EntryKind::File => split_name_for_duplicate(name, false).0.len(),
    }
}

/// Validates a candidate entry name (used by inline rename and new folder creation),
/// returning the trimmed name on success.
pub fn validate_entry_name(raw: &str) -> Result<&str, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("Name cannot be empty".to_owned());
    }
    if trimmed == "." || trimmed == ".." {
        return Err(format!("Invalid name \"{trimmed}\""));
    }
    if trimmed.contains('/') || trimmed.contains('\0') {
        return Err("Name cannot contain '/' or NUL".to_owned());
    }
    Ok(trimmed)
}

/// Computes a unique macOS Finder-style default new-folder name inside `parent_dir`
/// (`"untitled folder"`, `"untitled folder 2"`, ...).
#[must_use]
pub fn default_new_folder_name(parent_dir: &Path) -> String {
    const BASE: &str = "untitled folder";
    if fs::symlink_metadata(parent_dir.join(BASE)).is_err() {
        return BASE.to_owned();
    }
    unique_sibling_path(parent_dir, BASE, true)
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| BASE.to_owned())
}

/// Returns `true` when an entry (file, directory, or symlink including dangling symlinks)
/// with `name` already exists inside `parent_dir`.
#[must_use]
pub fn entry_name_exists(parent_dir: &Path, name: &str) -> bool {
    fs::symlink_metadata(parent_dir.join(name)).is_ok()
}

/// Creates a new 0-byte regular file `raw_name` atomically inside `parent_dir` off the UI thread.
#[must_use]
pub fn execute_create_file(parent_dir: &Path, raw_name: &str) -> OpOutcome {
    let trimmed = match validate_entry_name(raw_name) {
        Ok(name) => name,
        Err(msg) => return OpOutcome::Error(msg),
    };

    let target = parent_dir.join(trimmed);
    if fs::symlink_metadata(&target).is_ok() {
        return OpOutcome::Error(format!("\"{trimmed}\" already exists"));
    }

    match fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&target)
    {
        Ok(_) => OpOutcome::CreatedFile {
            path: Location::Local(target),
        },
        Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {
            OpOutcome::Error(format!("\"{trimmed}\" already exists"))
        }
        Err(err) => OpOutcome::Error(format!(
            "Could not create \"{trimmed}\": {}",
            concise_io_error(&err)
        )),
    }
}

/// Creates a new directory `raw_name` inside `parent_dir` off the UI thread.
#[must_use]
pub fn execute_create_folder(parent_dir: &Path, raw_name: &str) -> OpOutcome {
    let trimmed = match validate_entry_name(raw_name) {
        Ok(name) => name,
        Err(msg) => return OpOutcome::Error(msg),
    };

    let target = parent_dir.join(trimmed);
    match fs::create_dir(&target) {
        Ok(()) => OpOutcome::CreatedFolder {
            path: Location::Local(target),
        },
        Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {
            OpOutcome::Error(format!("\"{trimmed}\" already exists"))
        }
        Err(err) => OpOutcome::Error(format!(
            "Could not create \"{trimmed}\": {}",
            concise_io_error(&err)
        )),
    }
}

/// Returns `true` when `src` and `dst` are in the same parent directory, share the same `(dev, ino)`,
/// and differ only in character case (macOS APFS case-insensitive rename).
///
/// Distinct hard links to the same inode (`a.txt` and `b.txt`) have different case-folded names and
/// therefore return `false`, preventing POSIX `rename(2)` from silently succeeding as a no-op.
fn is_case_only_same_inode_rename(src: &Path, src_meta: &fs::Metadata, dst: &Path) -> bool {
    let (Some(src_parent), Some(dst_parent), Some(src_name), Some(dst_name)) =
        (src.parent(), dst.parent(), src.file_name(), dst.file_name())
    else {
        return false;
    };
    if src_parent != dst_parent {
        return false;
    }
    let same_name_ci = match (src_name.to_str(), dst_name.to_str()) {
        (Some(a), Some(b)) => a.to_lowercase() == b.to_lowercase(),
        _ => false,
    };
    if !same_name_ci {
        return false;
    }
    let Ok(dst_meta) = fs::symlink_metadata(dst) else {
        return false;
    };
    (src_meta.dev(), src_meta.ino()) == (dst_meta.dev(), dst_meta.ino())
}

fn is_distinct_existing_entry(src: &Path, src_meta: &fs::Metadata, dst: &Path) -> bool {
    if fs::symlink_metadata(dst).is_err() {
        return false;
    }
    !is_case_only_same_inode_rename(src, src_meta, dst)
}

/// Atomically renames `src` to `dst` without overwriting a distinct existing entry.
///
/// Uses Darwin's `renamex_np(RENAME_EXCL)` when supported and falls back to `fs::rename` only on
/// filesystems returning `ENOTSUP`/`EOPNOTSUPP`/`ENOSYS` (such as exFAT).
pub(crate) fn rename_exclusive_or_fallback(src: &Path, dst: &Path) -> io::Result<()> {
    match macos_clone::try_rename_excl(src, dst)? {
        RenameExclAttempt::Renamed => Ok(()),
        RenameExclAttempt::Unsupported => {
            if fs::symlink_metadata(dst).is_ok() {
                return Err(io::Error::new(
                    io::ErrorKind::AlreadyExists,
                    "destination already exists",
                ));
            }
            fs::rename(src, dst)
        }
    }
}

/// Renames `src` to `dst` in-place, allowing macOS APFS case-only renames on the same inode while
/// using atomic `RENAME_EXCL` whenever `dst` is not a case-only alias of `src`.
fn rename_in_place_safe(src_meta: &fs::Metadata, src: &Path, dst: &Path) -> io::Result<()> {
    if is_case_only_same_inode_rename(src, src_meta, dst) {
        fs::rename(src, dst)
    } else {
        rename_exclusive_or_fallback(src, dst)
    }
}

/// Returns `true` when renaming `src` to `new_name` in its parent directory would collide with a
/// distinct existing entry (including a separate hard link to the same inode).
///
/// Compares `(dev, ino)` and case-folded names so macOS APFS case-only renames (e.g., `readme.md`
/// to `README.md`) are allowed without a false collision.
#[must_use]
pub fn rename_would_collide(src: &Path, new_name: &str) -> bool {
    let Ok(src_meta) = fs::symlink_metadata(src) else {
        return false;
    };
    let Some(parent) = src.parent() else {
        return false;
    };
    is_distinct_existing_entry(src, &src_meta, &parent.join(new_name))
}

/// Executes an in-place rename of `src` to `new_name` within the same parent directory.
#[must_use]
pub fn execute_rename(src: &Path, new_name: &str) -> OpOutcome {
    let trimmed = match validate_entry_name(new_name) {
        Ok(name) => name,
        Err(msg) => return OpOutcome::Error(msg),
    };

    let src_meta = match fs::symlink_metadata(src) {
        Ok(meta) => meta,
        Err(err) => {
            return OpOutcome::Error(format!(
                "Cannot rename {}: {}",
                entry_display_name(src),
                concise_io_error(&err)
            ));
        }
    };

    let (Some(parent), Some(current_name)) = (src.parent(), src.file_name()) else {
        return OpOutcome::Error("Cannot rename filesystem root".to_owned());
    };

    if current_name == OsStr::new(trimmed) {
        return OpOutcome::NoOp("Name unchanged".to_owned());
    }

    let dst = parent.join(trimmed);
    if is_distinct_existing_entry(src, &src_meta, &dst) {
        return OpOutcome::Error(format!("\"{trimmed}\" already exists"));
    }

    match rename_in_place_safe(&src_meta, src, &dst) {
        Ok(()) => OpOutcome::Renamed {
            old_path: Location::Local(src.to_path_buf()),
            new_path: Location::Local(dst),
        },
        Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {
            OpOutcome::Error(format!("\"{trimmed}\" already exists"))
        }
        Err(err) => OpOutcome::Error(format!(
            "Could not rename {}: {}",
            entry_display_name(src),
            concise_io_error(&err)
        )),
    }
}

/// Executes a copy or move transfer off the UI thread, honoring optional conflict resolution.
#[cfg(test)]
#[must_use]
pub fn execute_transfer(
    kind: TransferKind,
    src: &Path,
    dst_dir: &Path,
    resolution: Option<ConflictResolution>,
) -> OpOutcome {
    let control = TransferControl::new();
    execute_transfer_with_progress(kind, src, dst_dir, resolution, &control, |_| {})
}

/// Executes a copy or move transfer off the UI thread with cooperative cancellation and live
/// byte/item progress callbacks, honoring optional conflict resolution.
#[must_use]
pub fn execute_transfer_with_progress<F>(
    kind: TransferKind,
    src: &Path,
    dst_dir: &Path,
    resolution: Option<ConflictResolution>,
    control: &TransferControl,
    mut on_progress: F,
) -> OpOutcome
where
    F: FnMut(&TransferProgress),
{
    if control.is_cancelled() {
        return OpOutcome::Cancelled;
    }

    match plan_transfer(kind, src, dst_dir) {
        TransferPlan::Invalid(msg) => OpOutcome::Error(msg),
        TransferPlan::NoOp(msg) => OpOutcome::NoOp(msg),
        TransferPlan::Ready { dst } => {
            perform_fresh_transfer_with(kind, src, &dst, control, &mut on_progress)
        }
        TransferPlan::Conflict(info) => match resolution {
            None => OpOutcome::Conflict(info),
            Some(ConflictResolution::KeepBoth) => {
                let is_dir = fs::symlink_metadata(src).is_ok_and(|meta| meta.is_dir());
                let unique_dst = unique_sibling_path(dst_dir, &info.target_name, is_dir);
                perform_fresh_transfer_with(kind, src, &unique_dst, control, &mut on_progress)
            }
            Some(ConflictResolution::Overwrite) => {
                if !info.allow_overwrite {
                    return OpOutcome::Error(format!(
                        "Cannot overwrite \"{}\" with itself",
                        info.target_name
                    ));
                }
                let target = dst_dir.join(&info.target_name);
                perform_overwrite_transfer_with(
                    kind,
                    src,
                    dst_dir,
                    &target,
                    control,
                    &mut on_progress,
                )
            }
        },
    }
}

/// Executes a recorded undo or redo history entry off the UI thread with strict non-destructive
/// safety guards (no overwrites, no auto-renaming, no missing-parent creation, and no recursive
/// directory deletion).
#[must_use]
pub fn execute_history_entry(direction: UndoDirection, entry: &UndoEntry) -> HistoryOutcome {
    match entry {
        UndoEntry::Move(records) => execute_history_moves(direction, records),
        UndoEntry::Rename { old_path, new_path } => {
            let (from, to) = match direction {
                UndoDirection::Undo => (new_path.as_path(), old_path.as_path()),
                UndoDirection::Redo => (old_path.as_path(), new_path.as_path()),
            };
            execute_history_rename(direction, from, to)
        }
        UndoEntry::CreateFolder { path } => match direction {
            UndoDirection::Undo => execute_undo_create_folder(path),
            UndoDirection::Redo => execute_redo_create_folder(path),
        },
        UndoEntry::CreateFile { path } => match direction {
            UndoDirection::Undo => execute_undo_create_file(path),
            UndoDirection::Redo => execute_redo_create_file(path),
        },
    }
}

fn execute_history_moves(direction: UndoDirection, records: &[MoveRecord]) -> HistoryOutcome {
    let mut moved = Vec::with_capacity(records.len());
    let mut failures = Vec::new();

    match direction {
        UndoDirection::Undo => {
            for record in records.iter().rev() {
                match execute_history_move_step(direction, &record.dst, &record.src) {
                    Ok(()) => moved.push(record.clone()),
                    Err(failure) => failures.push(failure),
                }
            }
            // Restore forward execution order so `moved` can be pushed directly onto `redo_stack`.
            moved.reverse();
        }
        UndoDirection::Redo => {
            for record in records {
                match execute_history_move_step(direction, &record.src, &record.dst) {
                    Ok(()) => moved.push(record.clone()),
                    Err(failure) => failures.push(failure),
                }
            }
        }
    }

    HistoryOutcome::Moved { moved, failures }
}

fn execute_history_move_step(
    direction: UndoDirection,
    from: &Path,
    to: &Path,
) -> Result<(), HistoryFailure> {
    let verb = direction.infinitive();
    let from_name = entry_display_name(from);
    let from_meta = fs::symlink_metadata(from).map_err(|err| {
        HistoryFailure::from_io(
            &err,
            format!(
                "Cannot {verb} move of \"{from_name}\": {}",
                concise_io_error(&err)
            ),
        )
    })?;

    let parent = to.parent().ok_or_else(|| HistoryFailure {
        kind: HistoryFailureKind::Unrecoverable,
        message: format!("Cannot {verb} move of \"{from_name}\": parent folder unavailable"),
    })?;
    verify_target_parent_dir(parent, verb, "move", &from_name)?;

    if from_meta.file_type().is_dir() {
        let canon_from = fs::canonicalize(from).unwrap_or_else(|_| from.to_path_buf());
        let canon_parent = fs::canonicalize(parent).unwrap_or_else(|_| parent.to_path_buf());
        if canon_parent == canon_from || canon_parent.starts_with(&canon_from) {
            return Err(HistoryFailure {
                kind: HistoryFailureKind::Unrecoverable,
                message: format!("Cannot {verb} move of \"{from_name}\" into itself"),
            });
        }
    }

    if is_distinct_existing_entry(from, &from_meta, to) {
        return Err(HistoryFailure {
            kind: HistoryFailureKind::Retryable,
            message: format!("\"{}\" already exists", entry_display_name(to)),
        });
    }

    move_entry(from, to).map_err(|err| {
        if err.kind() == io::ErrorKind::AlreadyExists {
            HistoryFailure {
                kind: HistoryFailureKind::Retryable,
                message: format!("\"{}\" already exists", entry_display_name(to)),
            }
        } else {
            HistoryFailure::from_io(
                &err,
                format!(
                    "Cannot {verb} move of \"{from_name}\": {}",
                    concise_io_error(&err)
                ),
            )
        }
    })
}

fn execute_history_rename(direction: UndoDirection, from: &Path, to: &Path) -> HistoryOutcome {
    let verb = direction.infinitive();
    let from_name = entry_display_name(from);
    let from_meta = match fs::symlink_metadata(from) {
        Ok(meta) => meta,
        Err(err) => {
            return HistoryOutcome::Failed(HistoryFailure::from_io(
                &err,
                format!(
                    "Cannot {verb} rename of \"{from_name}\": {}",
                    concise_io_error(&err)
                ),
            ));
        }
    };

    let Some(parent) = to.parent() else {
        return HistoryOutcome::Failed(HistoryFailure {
            kind: HistoryFailureKind::Unrecoverable,
            message: format!("Cannot {verb} rename of \"{from_name}\": parent folder unavailable"),
        });
    };
    if let Err(failure) = verify_target_parent_dir(parent, verb, "rename", &from_name) {
        return HistoryOutcome::Failed(failure);
    }

    if is_distinct_existing_entry(from, &from_meta, to) {
        return HistoryOutcome::Failed(HistoryFailure {
            kind: HistoryFailureKind::Retryable,
            message: format!("\"{}\" already exists", entry_display_name(to)),
        });
    }

    match rename_in_place_safe(&from_meta, from, to) {
        Ok(()) => HistoryOutcome::Renamed {
            from: from.to_path_buf(),
            to: to.to_path_buf(),
        },
        Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {
            HistoryOutcome::Failed(HistoryFailure {
                kind: HistoryFailureKind::Retryable,
                message: format!("\"{}\" already exists", entry_display_name(to)),
            })
        }
        Err(err) => HistoryOutcome::Failed(HistoryFailure::from_io(
            &err,
            format!(
                "Cannot {verb} rename of \"{from_name}\": {}",
                concise_io_error(&err)
            ),
        )),
    }
}

fn execute_undo_create_folder(path: &Path) -> HistoryOutcome {
    let name = entry_display_name(path);
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_dir() => {}
        Ok(_) => {
            return HistoryOutcome::Failed(HistoryFailure {
                kind: HistoryFailureKind::Unrecoverable,
                message: format!("Cannot undo new folder \"{name}\": no longer a folder"),
            });
        }
        Err(err) => {
            return HistoryOutcome::Failed(HistoryFailure::from_io(
                &err,
                format!(
                    "Cannot undo new folder \"{name}\": {}",
                    concise_io_error(&err)
                ),
            ));
        }
    }

    match fs::remove_dir(path) {
        Ok(()) => HistoryOutcome::RemovedFolder {
            path: path.to_path_buf(),
        },
        Err(err)
            if matches!(
                err.kind(),
                io::ErrorKind::DirectoryNotEmpty | io::ErrorKind::AlreadyExists
            ) =>
        {
            HistoryOutcome::Failed(HistoryFailure {
                kind: HistoryFailureKind::Retryable,
                message: format!("Cannot undo new folder \"{name}\": folder is not empty"),
            })
        }
        Err(err) => HistoryOutcome::Failed(HistoryFailure::from_io(
            &err,
            format!(
                "Cannot undo new folder \"{name}\": {}",
                concise_io_error(&err)
            ),
        )),
    }
}

fn execute_redo_create_folder(path: &Path) -> HistoryOutcome {
    let name = entry_display_name(path);
    let Some(parent) = path.parent() else {
        return HistoryOutcome::Failed(HistoryFailure {
            kind: HistoryFailureKind::Unrecoverable,
            message: format!("Cannot redo new folder \"{name}\": parent folder unavailable"),
        });
    };
    if let Err(failure) = verify_target_parent_dir(parent, "redo", "new folder", &name) {
        return HistoryOutcome::Failed(failure);
    }

    if fs::symlink_metadata(path).is_ok() {
        return HistoryOutcome::Failed(HistoryFailure {
            kind: HistoryFailureKind::Retryable,
            message: format!("\"{name}\" already exists"),
        });
    }

    match fs::create_dir(path) {
        Ok(()) => HistoryOutcome::RecreatedFolder {
            path: path.to_path_buf(),
        },
        Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {
            HistoryOutcome::Failed(HistoryFailure {
                kind: HistoryFailureKind::Retryable,
                message: format!("\"{name}\" already exists"),
            })
        }
        Err(err) => HistoryOutcome::Failed(HistoryFailure::from_io(
            &err,
            format!(
                "Cannot redo new folder \"{name}\": {}",
                concise_io_error(&err)
            ),
        )),
    }
}

fn execute_undo_create_file(path: &Path) -> HistoryOutcome {
    let name = entry_display_name(path);
    match fs::symlink_metadata(path) {
        Ok(meta) if !meta.file_type().is_file() => {
            return HistoryOutcome::Failed(HistoryFailure {
                kind: HistoryFailureKind::Retryable,
                message: format!("Cannot undo: \"{name}\" is no longer a regular file"),
            });
        }
        Ok(meta) if meta.len() > 0 => {
            return HistoryOutcome::Failed(HistoryFailure {
                kind: HistoryFailureKind::Retryable,
                message: format!("Cannot undo: \"{name}\" is not empty"),
            });
        }
        Ok(_) => {}
        Err(err) => {
            return HistoryOutcome::Failed(HistoryFailure::from_io(
                &err,
                format!(
                    "Cannot undo new file \"{name}\": {}",
                    concise_io_error(&err)
                ),
            ));
        }
    }

    match fs::remove_file(path) {
        Ok(()) => HistoryOutcome::RemovedFile {
            path: path.to_path_buf(),
        },
        Err(err) => HistoryOutcome::Failed(HistoryFailure::from_io(
            &err,
            format!(
                "Cannot undo new file \"{name}\": {}",
                concise_io_error(&err)
            ),
        )),
    }
}

fn execute_redo_create_file(path: &Path) -> HistoryOutcome {
    let name = entry_display_name(path);
    let Some(parent) = path.parent() else {
        return HistoryOutcome::Failed(HistoryFailure {
            kind: HistoryFailureKind::Unrecoverable,
            message: format!("Cannot redo new file \"{name}\": parent folder unavailable"),
        });
    };
    if let Err(failure) = verify_target_parent_dir(parent, "redo", "new file", &name) {
        return HistoryOutcome::Failed(failure);
    }

    if fs::symlink_metadata(path).is_ok() {
        return HistoryOutcome::Failed(HistoryFailure {
            kind: HistoryFailureKind::Retryable,
            message: format!("\"{name}\" already exists"),
        });
    }

    match fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
    {
        Ok(_) => HistoryOutcome::RecreatedFile {
            path: path.to_path_buf(),
        },
        Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {
            HistoryOutcome::Failed(HistoryFailure {
                kind: HistoryFailureKind::Retryable,
                message: format!("\"{name}\" already exists"),
            })
        }
        Err(err) => HistoryOutcome::Failed(HistoryFailure::from_io(
            &err,
            format!(
                "Cannot redo new file \"{name}\": {}",
                concise_io_error(&err)
            ),
        )),
    }
}

fn verify_target_parent_dir(
    parent: &Path,
    verb: &str,
    noun: &str,
    item_name: &str,
) -> Result<(), HistoryFailure> {
    match fs::metadata(parent) {
        Ok(meta) if meta.is_dir() => Ok(()),
        Ok(_) => Err(HistoryFailure {
            kind: HistoryFailureKind::Unrecoverable,
            message: format!(
                "Cannot {verb} {noun} \"{item_name}\": parent folder is not a directory"
            ),
        }),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Err(HistoryFailure {
            kind: HistoryFailureKind::Unrecoverable,
            message: format!(
                "Cannot {verb} {noun} \"{item_name}\": parent folder no longer exists"
            ),
        }),
        Err(err) => Err(HistoryFailure {
            kind: HistoryFailureKind::Retryable,
            message: format!(
                "Cannot {verb} {noun} \"{item_name}\": {}",
                concise_io_error(&err)
            ),
        }),
    }
}

/// Moves `path` to the macOS Trash via `NSFileManager` (`DeleteMethod::NsFileManager`).
#[must_use]
pub fn trash_entry(path: &Path) -> OpOutcome {
    if let Err(err) = fs::symlink_metadata(path) {
        return OpOutcome::Error(format!(
            "Cannot trash {}: {}",
            entry_display_name(path),
            concise_io_error(&err)
        ));
    }

    let ctx = build_trash_context();
    match ctx.delete(path) {
        Ok(()) => OpOutcome::Trashed {
            path: path.to_path_buf(),
        },
        Err(err) => OpOutcome::Error(format!(
            "Could not move {} to Trash: {err}",
            entry_display_name(path)
        )),
    }
}

/// Moves multiple entries to the macOS Trash sequentially off the UI thread, aggregating per-item
/// errors without aborting remaining items.
#[must_use]
pub fn trash_entries(paths: &[PathBuf]) -> OpOutcome {
    let ctx = build_trash_context();
    trash_entries_with(paths, |path| {
        ctx.delete(path).map_err(|err| err.to_string())
    })
}

fn trash_entries_with(
    paths: &[PathBuf],
    mut delete_fn: impl FnMut(&Path) -> Result<(), String>,
) -> OpOutcome {
    let mut trashed = Vec::with_capacity(paths.len());
    let mut errors = Vec::new();

    for path in paths {
        if let Err(err) = fs::symlink_metadata(path) {
            errors.push(format!(
                "Cannot trash {}: {}",
                entry_display_name(path),
                concise_io_error(&err)
            ));
            continue;
        }
        match delete_fn(path) {
            Ok(()) => trashed.push(path.clone()),
            Err(err) => errors.push(format!(
                "Could not move {} to Trash: {err}",
                entry_display_name(path)
            )),
        }
    }

    OpOutcome::TrashedBatch { trashed, errors }
}

fn build_trash_context() -> trash::TrashContext {
    use trash::macos::{DeleteMethod, TrashContextExtMacos};

    let mut ctx = trash::TrashContext::default();
    // Call NSFileManager::trashItemAtURL directly instead of AppleScript/Finder
    // so Trash works reliably in unsigned builds without TCC Automation prompts.
    ctx.set_delete_method(DeleteMethod::NsFileManager);
    ctx
}

#[cfg(test)]
fn perform_fresh_transfer(kind: TransferKind, src: &Path, dst: &Path) -> OpOutcome {
    let control = TransferControl::new();
    perform_fresh_transfer_with(kind, src, dst, &control, &mut |_| {})
}

fn perform_fresh_transfer_with(
    kind: TransferKind,
    src: &Path,
    dst: &Path,
    control: &TransferControl,
    on_progress: &mut dyn FnMut(&TransferProgress),
) -> OpOutcome {
    if control.is_cancelled() {
        return OpOutcome::Cancelled;
    }

    let result = match kind {
        TransferKind::Copy => copy_entry_with_prescan(
            src,
            dst,
            control,
            on_progress,
            &mut macos_clone::try_clone_file,
        )
        .inspect_err(|err| {
            // Never remove a pre-existing destination if a concurrent writer created `dst` first.
            if !err.is_destination_already_exists() {
                let _ = remove_partial_entry(dst);
            }
        }),
        TransferKind::Move => move_entry_with(src, dst, control, on_progress),
    };

    match result {
        Ok(()) => OpOutcome::Transferred {
            kind,
            src: Location::Local(src.to_path_buf()),
            dst: Location::Local(dst.to_path_buf()),
            overwritten: false,
        },
        Err(TransferError::Cancelled) => OpOutcome::Cancelled,
        Err(TransferError::DestinationAlreadyExists(err) | TransferError::Io(err)) => {
            OpOutcome::Error(format!(
                "Could not {} {}: {}",
                kind.infinitive(),
                entry_display_name(src),
                concise_io_error(&err)
            ))
        }
    }
}

/// Replaces an existing `target` in `dst_dir` using staged copy + backup swap so a mid-transfer
/// failure or cancellation never destroys the prior destination or source.
fn perform_overwrite_transfer_with(
    kind: TransferKind,
    src: &Path,
    dst_dir: &Path,
    target: &Path,
    control: &TransferControl,
    on_progress: &mut dyn FnMut(&TransferProgress),
) -> OpOutcome {
    if control.is_cancelled() {
        return OpOutcome::Cancelled;
    }

    let result = match kind {
        TransferKind::Copy => perform_staged_copy_overwrite_with(
            src,
            dst_dir,
            target,
            control,
            on_progress,
            &mut macos_clone::try_clone_file,
        ),
        TransferKind::Move => {
            if same_device(src, dst_dir) {
                let backup = unique_temp_path(dst_dir, ".zeropane-backup");
                match replace_with_backup(target, &backup, || fs::rename(src, target)) {
                    Ok(()) => Ok(()),
                    Err(err) if err.kind() == io::ErrorKind::CrossesDevices => {
                        perform_staged_move_overwrite_with(
                            src,
                            dst_dir,
                            target,
                            control,
                            on_progress,
                            &mut macos_clone::try_clone_file,
                        )
                    }
                    Err(err) => Err(TransferError::Io(err)),
                }
            } else {
                perform_staged_move_overwrite_with(
                    src,
                    dst_dir,
                    target,
                    control,
                    on_progress,
                    &mut macos_clone::try_clone_file,
                )
            }
        }
    };

    match result {
        Ok(()) => OpOutcome::Transferred {
            kind,
            src: Location::Local(src.to_path_buf()),
            dst: Location::Local(target.to_path_buf()),
            overwritten: true,
        },
        Err(TransferError::Cancelled) => OpOutcome::Cancelled,
        Err(TransferError::DestinationAlreadyExists(err) | TransferError::Io(err)) => {
            OpOutcome::Error(format!(
                "Could not overwrite {}: {}",
                entry_display_name(target),
                concise_io_error(&err)
            ))
        }
    }
}

fn perform_staged_copy_overwrite_with<F>(
    src: &Path,
    dst_dir: &Path,
    target: &Path,
    control: &TransferControl,
    on_progress: &mut dyn FnMut(&TransferProgress),
    cloner: &mut F,
) -> Result<(), TransferError>
where
    F: FnMut(&Path, &Path) -> io::Result<CloneAttempt>,
{
    let mut stage = TempPathGuard::new(unique_temp_path(dst_dir, ".zeropane-stage"));
    let backup = unique_temp_path(dst_dir, ".zeropane-backup");
    copy_entry_with_prescan(src, stage.path(), control, on_progress, cloner)?;
    if control.is_cancelled() {
        return Err(TransferError::Cancelled);
    }
    replace_with_backup(target, &backup, || fs::rename(stage.path(), target))
        .map_err(TransferError::Io)?;
    stage.disarm();
    Ok(())
}

fn perform_staged_move_overwrite_with<F>(
    src: &Path,
    dst_dir: &Path,
    target: &Path,
    control: &TransferControl,
    on_progress: &mut dyn FnMut(&TransferProgress),
    cloner: &mut F,
) -> Result<(), TransferError>
where
    F: FnMut(&Path, &Path) -> io::Result<CloneAttempt>,
{
    perform_staged_copy_overwrite_with(src, dst_dir, target, control, on_progress, cloner)?;
    remove_partial_entry(src).map_err(TransferError::Io)
}

fn same_device(src: &Path, dst_dir: &Path) -> bool {
    let Ok(src_meta) = fs::symlink_metadata(src) else {
        return false;
    };
    let Ok(dst_meta) = fs::metadata(dst_dir) else {
        return false;
    };
    src_meta.dev() == dst_meta.dev()
}

pub(crate) fn replace_with_backup(
    target: &Path,
    backup: &Path,
    install: impl FnOnce() -> io::Result<()>,
) -> io::Result<()> {
    fs::rename(target, backup)?;
    match install() {
        Ok(()) => {
            let _ = remove_partial_entry(backup);
            Ok(())
        }
        Err(err) => {
            // Only restore `backup` when `target` is absent; never blindly unlink a concurrently
            // created entry at `target`.
            if fs::symlink_metadata(target).is_err() {
                let _ = fs::rename(backup, target);
            }
            Err(err)
        }
    }
}

/// Moves `src` to `dst` using fast atomic non-overwriting `renamex_np(RENAME_EXCL)` first,
/// falling back to recursive copy + remove when moving across volumes (`EXDEV`).
fn move_entry(src: &Path, dst: &Path) -> io::Result<()> {
    let control = TransferControl::new();
    match move_entry_with(src, dst, &control, &mut |_| {}) {
        Ok(()) => Ok(()),
        Err(err) => Err(err
            .into_io_error()
            .unwrap_or_else(|| io::Error::new(io::ErrorKind::Interrupted, "cancelled"))),
    }
}

fn move_entry_with(
    src: &Path,
    dst: &Path,
    control: &TransferControl,
    on_progress: &mut dyn FnMut(&TransferProgress),
) -> Result<(), TransferError> {
    if control.is_cancelled() {
        return Err(TransferError::Cancelled);
    }
    match rename_exclusive_or_fallback(src, dst) {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == io::ErrorKind::CrossesDevices => move_entry_cross_device_with(
            src,
            dst,
            control,
            on_progress,
            &mut macos_clone::try_clone_file,
        ),
        Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {
            Err(TransferError::DestinationAlreadyExists(err))
        }
        Err(err) => Err(TransferError::Io(err)),
    }
}

fn move_entry_cross_device_with<F>(
    src: &Path,
    dst: &Path,
    control: &TransferControl,
    on_progress: &mut dyn FnMut(&TransferProgress),
    cloner: &mut F,
) -> Result<(), TransferError>
where
    F: FnMut(&Path, &Path) -> io::Result<CloneAttempt>,
{
    copy_entry_with_prescan(src, dst, control, on_progress, cloner).inspect_err(|copy_err| {
        if !copy_err.is_destination_already_exists() {
            let _ = remove_partial_entry(dst);
        }
    })?;
    if control.is_cancelled() {
        let _ = remove_partial_entry(dst);
        return Err(TransferError::Cancelled);
    }
    remove_partial_entry(src).map_err(TransferError::Io)
}

/// Estimates total regular-file bytes to copy under `src` using a bounded, cancellable iterative
/// walk, returning `Ok(None)` when the tree exceeds entry or duration caps.
pub(crate) fn prescan_total_bytes(
    src: &Path,
    control: &TransferControl,
) -> Result<Option<u64>, TransferError> {
    prescan_total_bytes_with_limits(src, control, MAX_PRESCAN_ENTRIES, MAX_PRESCAN_DURATION)
}

fn prescan_total_bytes_with_limits(
    src: &Path,
    control: &TransferControl,
    max_entries: usize,
    max_duration: Duration,
) -> Result<Option<u64>, TransferError> {
    if control.is_cancelled() {
        return Err(TransferError::Cancelled);
    }
    // Preserve direct `Io` error propagation when the single source path itself is unreadable.
    let meta = fs::symlink_metadata(src)?;
    let file_type = meta.file_type();
    if file_type.is_file() {
        return Ok(Some(meta.len()));
    }
    if !file_type.is_dir() {
        return Ok(Some(0));
    }
    prescan_paths_with_limits(
        std::slice::from_ref(&src),
        control,
        max_entries,
        max_duration,
    )
}

fn prescan_paths_with_limits<P: AsRef<Path>>(
    sources: &[P],
    control: &TransferControl,
    max_entries: usize,
    max_duration: Duration,
) -> Result<Option<u64>, TransferError> {
    let started = Instant::now();
    let mut entries_seen = 0usize;
    let mut total_bytes = 0u64;
    let mut stack: Vec<PathBuf> = Vec::new();

    for src in sources {
        if control.is_cancelled() {
            return Err(TransferError::Cancelled);
        }
        let src_path = src.as_ref();
        let Ok(meta) = fs::symlink_metadata(src_path) else {
            return Ok(None);
        };
        let file_type = meta.file_type();
        if file_type.is_symlink() {
            continue;
        }
        if file_type.is_file() {
            total_bytes = total_bytes.saturating_add(meta.len());
        } else if file_type.is_dir() {
            stack.push(src_path.to_path_buf());
        }
    }

    while let Some(dir) = stack.pop() {
        if control.is_cancelled() {
            return Err(TransferError::Cancelled);
        }
        if started.elapsed() >= max_duration {
            return Ok(None);
        }
        let Ok(read_dir) = fs::read_dir(&dir) else {
            return Ok(None);
        };
        for entry_res in read_dir {
            if control.is_cancelled() {
                return Err(TransferError::Cancelled);
            }
            entries_seen += 1;
            if entries_seen > max_entries {
                return Ok(None);
            }
            if entries_seen.is_multiple_of(256) && started.elapsed() >= max_duration {
                return Ok(None);
            }
            let Ok(entry) = entry_res else {
                return Ok(None);
            };
            let Ok(child_meta) = entry.metadata() else {
                return Ok(None);
            };
            let child_type = child_meta.file_type();
            if child_type.is_dir() {
                stack.push(entry.path());
            } else if child_type.is_file() {
                total_bytes = total_bytes.saturating_add(child_meta.len());
            }
        }
    }

    Ok(Some(total_bytes))
}

/// Per-operation state threaded through recursive copies to avoid repeated failing `clonefile(2)`
/// syscalls, reuse a single chunk buffer, check cooperative cancellation, and report progress.
struct CopyContext<'a> {
    dst_dev: Option<u64>,
    clone_supported: bool,
    control: &'a TransferControl,
    progress: TransferProgress,
    chunk_buf: Option<Vec<u8>>,
    on_progress: &'a mut dyn FnMut(&TransferProgress),
}

impl<'a> CopyContext<'a> {
    fn for_destination(
        dst: &Path,
        bytes_total: Option<u64>,
        control: &'a TransferControl,
        on_progress: &'a mut dyn FnMut(&TransferProgress),
    ) -> Self {
        let parent = dst
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        let dst_dev = fs::metadata(parent).ok().map(|meta| meta.dev());
        Self {
            dst_dev,
            clone_supported: true,
            control,
            progress: TransferProgress {
                bytes_done: 0,
                bytes_total,
                files_done: 0,
                current_entry_name: None,
            },
            chunk_buf: None,
            on_progress,
        }
    }

    fn should_try_clone(&self, src_dev: u64) -> bool {
        self.clone_supported && self.dst_dev == Some(src_dev)
    }

    fn check_cancelled(&self) -> Result<(), TransferError> {
        if self.control.is_cancelled() {
            Err(TransferError::Cancelled)
        } else {
            Ok(())
        }
    }

    fn emit_progress(&mut self) {
        (self.on_progress)(&self.progress);
    }

    fn chunk_buf_mut(&mut self) -> &mut [u8] {
        self.chunk_buf
            .get_or_insert_with(|| vec![0u8; COPY_CHUNK_SIZE])
            .as_mut_slice()
    }
}

fn copy_entry_with_prescan<F>(
    src: &Path,
    dst: &Path,
    control: &TransferControl,
    on_progress: &mut dyn FnMut(&TransferProgress),
    cloner: &mut F,
) -> Result<(), TransferError>
where
    F: FnMut(&Path, &Path) -> io::Result<CloneAttempt>,
{
    if control.is_cancelled() {
        return Err(TransferError::Cancelled);
    }
    let bytes_total = prescan_total_bytes(src, control)?;
    let mut ctx = CopyContext::for_destination(dst, bytes_total, control, on_progress);
    ctx.progress.current_entry_name = Some(entry_display_name(src));
    ctx.emit_progress();
    copy_entry_recursive_with(src, dst, &mut ctx, cloner)
}

fn map_dst_create_error(err: io::Error, is_top_level: bool) -> TransferError {
    if is_top_level && err.kind() == io::ErrorKind::AlreadyExists {
        TransferError::DestinationAlreadyExists(err)
    } else {
        TransferError::Io(err)
    }
}

fn copy_entry_recursive_with<F>(
    src: &Path,
    dst: &Path,
    ctx: &mut CopyContext<'_>,
    cloner: &mut F,
) -> Result<(), TransferError>
where
    F: FnMut(&Path, &Path) -> io::Result<CloneAttempt>,
{
    copy_entry_recursive_inner(src, dst, true, ctx, cloner)
}

fn copy_entry_recursive_inner<F>(
    src: &Path,
    dst: &Path,
    is_top_level: bool,
    ctx: &mut CopyContext<'_>,
    cloner: &mut F,
) -> Result<(), TransferError>
where
    F: FnMut(&Path, &Path) -> io::Result<CloneAttempt>,
{
    ctx.check_cancelled()?;
    let meta = fs::symlink_metadata(src)?;
    let file_type = meta.file_type();

    if file_type.is_symlink() {
        let link_target = fs::read_link(src)?;
        std::os::unix::fs::symlink(link_target, dst)
            .map_err(|err| map_dst_create_error(err, is_top_level))?;
        ctx.progress.current_entry_name = Some(entry_display_name(src));
        ctx.progress.files_done = ctx.progress.files_done.saturating_add(1);
        ctx.emit_progress();
        return Ok(());
    }

    if file_type.is_dir() {
        fs::create_dir(dst).map_err(|err| map_dst_create_error(err, is_top_level))?;
        for entry_res in fs::read_dir(src)? {
            ctx.check_cancelled()?;
            let entry = entry_res?;
            let child_src = entry.path();
            let child_dst = dst.join(entry.file_name());
            copy_entry_recursive_inner(&child_src, &child_dst, false, ctx, cloner)?;
        }
        // Apply original directory permissions after populating children so read-only folders copy.
        let _ = fs::set_permissions(dst, meta.permissions());
        return Ok(());
    }

    if !file_type.is_file() {
        return Err(TransferError::Io(io::Error::new(
            io::ErrorKind::Unsupported,
            "cannot copy special file",
        )));
    }

    copy_regular_file_with(src, dst, is_top_level, &meta, ctx, cloner)
}

fn copy_regular_file_with<F>(
    src: &Path,
    dst: &Path,
    is_top_level: bool,
    src_meta: &fs::Metadata,
    ctx: &mut CopyContext<'_>,
    cloner: &mut F,
) -> Result<(), TransferError>
where
    F: FnMut(&Path, &Path) -> io::Result<CloneAttempt>,
{
    ctx.check_cancelled()?;
    ctx.progress.current_entry_name = Some(entry_display_name(src));

    if src_meta.is_file() && ctx.should_try_clone(src_meta.dev()) {
        match cloner(src, dst).map_err(|err| map_dst_create_error(err, is_top_level))? {
            CloneAttempt::Cloned => {
                ctx.progress.bytes_done = ctx.progress.bytes_done.saturating_add(src_meta.len());
                ctx.progress.files_done = ctx.progress.files_done.saturating_add(1);
                ctx.emit_progress();
                return Ok(());
            }
            CloneAttempt::Unsupported => {
                // Remember non-support for remaining entries in this recursive copy operation.
                ctx.clone_supported = false;
            }
            CloneAttempt::CrossDevice => {
                // Fall back for this file only; other subtrees may still share the APFS volume.
            }
        }
    }

    let mut reader = fs::File::open(src)?;
    let mut writer = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(dst)
        .map_err(|err| map_dst_create_error(err, is_top_level))?;

    loop {
        ctx.check_cancelled()?;
        let read_len = {
            let buf = ctx.chunk_buf_mut();
            match reader.read(buf) {
                Ok(0) => break,
                Ok(n) => n,
                Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
                Err(err) => return Err(TransferError::Io(err)),
            }
        };
        ctx.check_cancelled()?;
        {
            let buf = ctx.chunk_buf_mut();
            writer.write_all(&buf[..read_len])?;
        }
        ctx.progress.bytes_done = ctx.progress.bytes_done.saturating_add(read_len as u64);
        ctx.emit_progress();
    }

    if let Ok(mtime) = src_meta.modified() {
        let _ = writer.set_modified(mtime);
    }
    drop(writer);
    let _ = fs::set_permissions(dst, src_meta.permissions());
    ctx.progress.files_done = ctx.progress.files_done.saturating_add(1);
    ctx.emit_progress();
    Ok(())
}

/// Copies `src` into a temporary staging destination `dst` using APFS `clonefile(2)` when
/// available (falling back to chunked copying on non-APFS volumes) while respecting `control`.
pub(crate) fn copy_entry_for_staging(
    src: &Path,
    dst: &Path,
    control: &TransferControl,
) -> Result<(), TransferError> {
    let mut noop_progress = |_progress: &TransferProgress| {};
    let mut ctx = CopyContext::for_destination(dst, None, control, &mut noop_progress);
    copy_entry_recursive_with(src, dst, &mut ctx, &mut macos_clone::try_clone_file)
}

/// Bounded, cancellable byte pre-scan across one or more filesystem entries sharing the
/// `MAX_PRESCAN_ENTRIES` / `MAX_PRESCAN_DURATION` budget (returns `Ok(None)` when exceeded).
pub(crate) fn prescan_entries_total_bytes(
    sources: &[PathBuf],
    control: &TransferControl,
) -> Result<Option<u64>, TransferError> {
    prescan_paths_with_limits(sources, control, MAX_PRESCAN_ENTRIES, MAX_PRESCAN_DURATION)
}

/// Removes a partial destination artifact created by an aborted transfer, relaxing read-only
/// directory permissions if needed so nested `0o555` subdirectories never leak on cancel.
pub(crate) fn remove_partial_entry(path: &Path) -> io::Result<()> {
    match remove_entry(path) {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == io::ErrorKind::PermissionDenied => {
            make_tree_writable_for_cleanup(path);
            remove_entry(path)
        }
        Err(err) => Err(err),
    }
}

fn make_tree_writable_for_cleanup(path: &Path) {
    let mut stack = vec![path.to_path_buf()];
    while let Some(cur) = stack.pop() {
        let Ok(meta) = fs::symlink_metadata(&cur) else {
            continue;
        };
        if meta.file_type().is_symlink() {
            continue;
        }
        if meta.file_type().is_dir() {
            let mode = meta.permissions().mode();
            let _ = fs::set_permissions(&cur, fs::Permissions::from_mode(mode | 0o700));
            if let Ok(read_dir) = fs::read_dir(&cur) {
                for entry in read_dir.flatten() {
                    stack.push(entry.path());
                }
            }
        }
    }
}

/// Removes a file, symlink, or directory without following top-level symlinks.
fn remove_entry(path: &Path) -> io::Result<()> {
    let meta = match fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(err) => return Err(err),
    };
    if meta.file_type().is_dir() {
        fs::remove_dir_all(path)
    } else {
        fs::remove_file(path)
    }
}

/// RAII cleanup guard ensuring temporary staging files or directories are always removed on
/// error, cancellation, or early return unless explicitly disarmed after publishing.
pub(crate) struct TempPathGuard {
    path: PathBuf,
    armed: bool,
}

impl TempPathGuard {
    #[must_use]
    pub(crate) fn new(path: PathBuf) -> Self {
        Self { path, armed: true }
    }

    #[must_use]
    pub(crate) fn path(&self) -> &Path {
        &self.path
    }

    pub(crate) fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for TempPathGuard {
    fn drop(&mut self) {
        if self.armed {
            let _ = remove_partial_entry(&self.path);
        }
    }
}

pub(crate) fn unique_temp_path(dir: &Path, prefix: &str) -> PathBuf {
    unique_temp_path_with_suffix(dir, prefix, "")
}

pub(crate) fn unique_temp_path_with_suffix(dir: &Path, prefix: &str, suffix: &str) -> PathBuf {
    let pid = std::process::id();
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    for _ in 0..1_000 {
        let seq = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let candidate = dir.join(format!("{prefix}-{pid}-{nanos}-{seq}{suffix}"));
        if fs::symlink_metadata(&candidate).is_err() {
            return candidate;
        }
    }
    dir.join(format!("{prefix}-{pid}-fallback{suffix}"))
}

pub(crate) fn concise_io_error(err: &io::Error) -> String {
    match err.kind() {
        io::ErrorKind::NotFound => "not found".to_owned(),
        io::ErrorKind::PermissionDenied => "permission denied".to_owned(),
        io::ErrorKind::AlreadyExists => "already exists".to_owned(),
        io::ErrorKind::DirectoryNotEmpty => "folder is not empty".to_owned(),
        _ => err.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{TestDir, TestWorkspace};

    #[test]
    fn split_name_preserves_extensions_dotfiles_and_app_bundles() {
        assert_eq!(split_name_for_duplicate("main.rs", false), ("main", ".rs"));
        assert_eq!(
            split_name_for_duplicate("archive.tar.gz", false),
            ("archive.tar", ".gz")
        );
        assert_eq!(
            split_name_for_duplicate(".gitignore", false),
            (".gitignore", "")
        );
        assert_eq!(split_name_for_duplicate("README", false), ("README", ""));
        assert_eq!(split_name_for_duplicate("src", true), ("src", ""));
        assert_eq!(
            split_name_for_duplicate("MyApp.app", true),
            ("MyApp", ".app")
        );
        assert_eq!(
            split_name_for_duplicate("Notes.APP", true),
            ("Notes", ".APP")
        );
        assert_eq!(
            split_name_for_duplicate("会社関連ドキュメント", true),
            ("会社関連ドキュメント", "")
        );
        assert_eq!(
            split_name_for_duplicate("アプリ.app", true),
            ("アプリ", ".app")
        );
    }

    #[test]
    fn copy_and_move_files_and_preserve_permissions() {
        let ws = TestWorkspace::new("ops-file-ops");
        let (left, right) = (&ws.left, &ws.right);

        let src = left.join("script.sh");
        fs::write(&src, b"#!/bin/sh\necho hi\n").expect("write script");
        fs::set_permissions(&src, fs::Permissions::from_mode(0o755)).expect("chmod 755");

        let copy_out = execute_transfer(TransferKind::Copy, &src, right, None);
        assert_eq!(
            copy_out,
            OpOutcome::Transferred {
                kind: TransferKind::Copy,
                src: Location::Local(src.clone()),
                dst: Location::Local(right.join("script.sh")),
                overwritten: false,
            }
        );
        assert!(src.exists());
        assert_eq!(
            fs::read(right.join("script.sh")).expect("read copied"),
            b"#!/bin/sh\necho hi\n"
        );
        let copied_mode = fs::metadata(right.join("script.sh"))
            .expect("copied meta")
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(copied_mode, 0o755);

        // Move another file
        let movable = left.join("notes.md");
        fs::write(&movable, b"hello").expect("write notes");
        let move_out = execute_transfer(TransferKind::Move, &movable, right, None);
        assert_eq!(
            move_out,
            OpOutcome::Transferred {
                kind: TransferKind::Move,
                src: Location::Local(movable.clone()),
                dst: Location::Local(right.join("notes.md")),
                overwritten: false,
            }
        );
        assert!(!movable.exists());
        assert_eq!(
            fs::read(right.join("notes.md")).expect("read moved"),
            b"hello"
        );
    }

    #[test]
    fn copy_app_bundle_preserves_nested_directories_and_symlinks() {
        let ws = TestWorkspace::new("ops-app-bundle");
        let (left, right) = (&ws.left, &ws.right);
        let bundle = left.join("Demo.app");
        let versions_a = bundle.join("Contents/Frameworks/A");
        fs::create_dir_all(&versions_a).expect("create bundle tree");
        fs::write(versions_a.join("bin"), b"binary").expect("write bin");
        std::os::unix::fs::symlink("A", bundle.join("Contents/Frameworks/Current"))
            .expect("create relative symlink");

        let out = execute_transfer(TransferKind::Copy, &bundle, right, None);
        assert!(matches!(out, OpOutcome::Transferred { .. }));

        let copied_bundle = right.join("Demo.app");
        let copied_link = copied_bundle.join("Contents/Frameworks/Current");
        assert!(
            fs::symlink_metadata(&copied_link)
                .expect("link meta")
                .file_type()
                .is_symlink()
        );
        assert_eq!(
            fs::read_link(&copied_link).expect("read link"),
            PathBuf::from("A")
        );
        assert_eq!(
            fs::read(copied_bundle.join("Contents/Frameworks/A/bin")).expect("read bin"),
            b"binary"
        );

        // KeepBoth on .app bundle creates "Demo 2.app"
        let dup_out = execute_transfer(
            TransferKind::Copy,
            &bundle,
            right,
            Some(ConflictResolution::KeepBoth),
        );
        assert_eq!(
            dup_out,
            OpOutcome::Transferred {
                kind: TransferKind::Copy,
                src: Location::Local(bundle),
                dst: Location::Local(right.join("Demo 2.app")),
                overwritten: false,
            }
        );
        assert!(right.join("Demo 2.app/Contents/Frameworks/A/bin").exists());
    }

    #[test]
    fn conflicts_handle_keep_both_overwrite_same_dir_and_self_descendant_guard() {
        let ws = TestWorkspace::new("ops-conflicts");
        let (left, right) = (&ws.left, &ws.right);

        let src = left.join("README.md");
        let dst = right.join("README.md");
        fs::write(&src, b"new version").expect("write src");
        fs::write(&dst, b"old version").expect("write dst");

        // 1. Unresolved conflict returns ConflictInfo with allow_overwrite = true
        let plan = plan_transfer(TransferKind::Copy, &src, right);
        assert_eq!(
            plan,
            TransferPlan::Conflict(ConflictInfo {
                kind: TransferKind::Copy,
                src: Location::Local(src.clone()),
                dst_dir: Location::Local(right.clone()),
                target_name: "README.md".to_owned(),
                allow_overwrite: true,
            })
        );

        // 2. KeepBoth creates README 2.md without touching existing README.md
        let keep_out = execute_transfer(
            TransferKind::Copy,
            &src,
            right,
            Some(ConflictResolution::KeepBoth),
        );
        assert_eq!(
            keep_out,
            OpOutcome::Transferred {
                kind: TransferKind::Copy,
                src: Location::Local(src.clone()),
                dst: Location::Local(right.join("README 2.md")),
                overwritten: false,
            }
        );
        assert_eq!(fs::read(&dst).expect("read old"), b"old version");
        assert_eq!(
            fs::read(right.join("README 2.md")).expect("read kept"),
            b"new version"
        );

        // 3. Overwrite replaces existing README.md cleanly
        let overwrite_out = execute_transfer(
            TransferKind::Copy,
            &src,
            right,
            Some(ConflictResolution::Overwrite),
        );
        assert_eq!(
            overwrite_out,
            OpOutcome::Transferred {
                kind: TransferKind::Copy,
                src: Location::Local(src.clone()),
                dst: Location::Local(dst.clone()),
                overwritten: true,
            }
        );
        assert_eq!(fs::read(&dst).expect("read overwritten"), b"new version");

        // 4. Same-dir copy disallows self-overwrite, while same-dir move is NoOp
        let same_copy = plan_transfer(TransferKind::Copy, &src, left);
        assert_eq!(
            same_copy,
            TransferPlan::Conflict(ConflictInfo {
                kind: TransferKind::Copy,
                src: Location::Local(src.clone()),
                dst_dir: Location::Local(left.clone()),
                target_name: "README.md".to_owned(),
                allow_overwrite: false,
            })
        );
        assert!(matches!(
            execute_transfer(
                TransferKind::Copy,
                &src,
                left,
                Some(ConflictResolution::Overwrite)
            ),
            OpOutcome::Error(_)
        ));
        assert!(matches!(
            plan_transfer(TransferKind::Move, &src, left),
            TransferPlan::NoOp(_)
        ));

        // 5. Copying a folder into itself or a descendant is rejected
        let parent_dir = left.join("folder");
        let child_dir = parent_dir.join("sub");
        fs::create_dir_all(&child_dir).expect("create nested dir");
        assert!(matches!(
            plan_transfer(TransferKind::Copy, &parent_dir, &parent_dir),
            TransferPlan::Invalid(_)
        ));
        assert!(matches!(
            plan_transfer(TransferKind::Move, &parent_dir, &child_dir),
            TransferPlan::Invalid(_)
        ));
    }

    #[test]
    fn trash_entry_reports_missing_path_cleanly() {
        let missing = Path::new("/nonexistent/zeropane-trash-missing-item");
        let outcome = trash_entry(missing);
        assert!(matches!(outcome, OpOutcome::Error(msg) if msg.contains("not found")));
    }

    #[test]
    fn trash_entries_aggregates_successes_and_per_item_errors_without_aborting() {
        let root = TestDir::new("ops-trash-batch");
        let file_a = root.join("alpha.txt");
        let file_b = root.join("beta.txt");
        let missing = root.join("missing.txt");
        fs::write(&file_a, b"a").expect("write alpha");
        fs::write(&file_b, b"b").expect("write beta");

        // Exercise real missing-path preflight via public API without touching user Trash.
        let missing_only = trash_entries(std::slice::from_ref(&missing));
        assert!(matches!(
            missing_only,
            OpOutcome::TrashedBatch { ref trashed, ref errors }
                if trashed.is_empty() && errors.len() == 1 && errors[0].contains("missing.txt")
        ));

        // Exercise mixed success, missing-path, and delete-error aggregation in order.
        let batch = vec![file_a.clone(), missing, file_b.clone()];
        let outcome = trash_entries_with(&batch, |path| {
            if path == file_b {
                Err("permission denied".to_owned())
            } else {
                Ok(())
            }
        });
        assert_eq!(
            outcome,
            OpOutcome::TrashedBatch {
                trashed: vec![file_a],
                errors: vec![
                    "Cannot trash missing.txt: not found".to_owned(),
                    "Could not move beta.txt to Trash: permission denied".to_owned(),
                ],
            }
        );
    }

    #[test]
    fn rename_selection_end_matches_finder_rules() {
        assert_eq!(rename_selection_end("README.md", EntryKind::File), 6);
        assert_eq!(rename_selection_end("archive.tar.gz", EntryKind::File), 11);
        assert_eq!(rename_selection_end(".gitignore", EntryKind::File), 10);
        assert_eq!(rename_selection_end(".env.local", EntryKind::File), 4);
        assert_eq!(rename_selection_end("Makefile", EntryKind::File), 8);
        assert_eq!(rename_selection_end("Notes.app", EntryKind::AppBundle), 5);
        assert_eq!(rename_selection_end("v1.2.3", EntryKind::Directory), 6);
        assert_eq!(rename_selection_end("src", EntryKind::Directory), 3);
        assert_eq!(
            rename_selection_end("会社関連ドキュメント", EntryKind::Directory),
            "会社関連ドキュメント".len()
        );
        assert_eq!(
            rename_selection_end("アプリ.app", EntryKind::AppBundle),
            "アプリ".len()
        );
    }

    #[test]
    fn validate_entry_name_rejects_invalid_and_trims_valid_names() {
        assert_eq!(validate_entry_name("  report.md  "), Ok("report.md"));
        assert!(validate_entry_name("").is_err());
        assert!(validate_entry_name("   ").is_err());
        assert!(validate_entry_name(".").is_err());
        assert!(validate_entry_name("..").is_err());
        assert!(validate_entry_name("a/b").is_err());
        assert!(validate_entry_name("bad\0name").is_err());
    }

    #[test]
    fn execute_rename_supports_valid_noop_collision_and_case_only_rename() {
        let root = TestDir::new("ops-rename");
        let file_a = root.join("readme.md");
        let file_b = root.join("other.md");
        fs::write(&file_a, b"alpha").expect("write readme");
        fs::write(&file_b, b"beta").expect("write other");

        // Unchanged name returns NoOp without mutating.
        assert!(matches!(
            execute_rename(&file_a, "readme.md"),
            OpOutcome::NoOp(_)
        ));

        // Collision with distinct entry is rejected without overwriting.
        assert!(rename_would_collide(&file_a, "other.md"));
        assert!(matches!(
            execute_rename(&file_a, "other.md"),
            OpOutcome::Error(msg) if msg.contains("already exists")
        ));
        assert_eq!(fs::read(&file_b).expect("read other"), b"beta");

        // Case-only rename succeeds on macOS APFS without false collision.
        assert!(!rename_would_collide(&file_a, "README.md"));
        let upper = root.join("README.md");
        assert_eq!(
            execute_rename(&file_a, "README.md"),
            OpOutcome::Renamed {
                old_path: Location::Local(file_a.clone()),
                new_path: Location::Local(upper.clone()),
            }
        );
        let entries: Vec<String> = fs::read_dir(&root)
            .expect("read dir")
            .filter_map(|e| e.ok().map(|e| e.file_name().to_string_lossy().into_owned()))
            .collect();
        assert!(entries.iter().any(|name| name == "README.md"));

        // Normal rename to a new unused name succeeds.
        let renamed = root.join("GUIDE.md");
        assert_eq!(
            execute_rename(&upper, "GUIDE.md"),
            OpOutcome::Renamed {
                old_path: Location::Local(upper),
                new_path: Location::Local(renamed.clone()),
            }
        );
        assert_eq!(fs::read(&renamed).expect("read renamed"), b"alpha");
    }

    #[test]
    fn default_new_folder_name_increments_mac_style_suffix() {
        let root = TestDir::new("ops-default-folder");
        assert_eq!(default_new_folder_name(&root), "untitled folder");

        fs::create_dir(root.join("untitled folder")).expect("create base");
        assert_eq!(default_new_folder_name(&root), "untitled folder 2");

        fs::create_dir(root.join("untitled folder 2")).expect("create 2");
        assert_eq!(default_new_folder_name(&root), "untitled folder 3");
    }

    #[test]
    fn execute_create_folder_validates_rejects_collisions_and_creates_directory() {
        let root = TestDir::new("ops-create-folder");
        fs::write(root.join("existing.txt"), b"x").expect("write existing");

        // Propagates entry-name validation errors (full matrix covered by validate_* unit test).
        assert!(matches!(
            execute_create_folder(&root, "nested/dir"),
            OpOutcome::Error(msg) if msg.contains('/')
        ));
        assert!(matches!(
            execute_create_folder(&root, "existing.txt"),
            OpOutcome::Error(msg) if msg.contains("already exists")
        ));

        let created = root.join("assets");
        assert_eq!(
            execute_create_folder(&root, "  assets  "),
            OpOutcome::CreatedFolder {
                path: Location::Local(created.clone())
            }
        );
        assert!(created.is_dir());

        // Dotfile folder is also valid to create.
        let dot_dir = root.join(".config");
        assert_eq!(
            execute_create_folder(&root, ".config"),
            OpOutcome::CreatedFolder {
                path: Location::Local(dot_dir.clone())
            }
        );
        assert!(dot_dir.is_dir());

        // Creating the same folder a second time reports a collision without overwriting.
        assert!(matches!(
            execute_create_folder(&root, "assets"),
            OpOutcome::Error(msg) if msg.contains("already exists")
        ));
    }

    #[test]
    fn copy_entry_recursive_uses_cloner_for_same_device_files_and_preserves_read_only_dirs() {
        let root = TestDir::new("ops-clone-dispatch");
        let src_dir = root.join("src");
        let ro_sub = src_dir.join("readonly");
        fs::create_dir_all(&ro_sub).expect("create readonly dir");
        fs::write(src_dir.join("a.txt"), b"alpha").expect("write a");
        fs::write(ro_sub.join("b.txt"), b"beta").expect("write b");
        std::os::unix::fs::symlink("a.txt", src_dir.join("link.txt")).expect("create symlink");
        fs::set_permissions(&ro_sub, fs::Permissions::from_mode(0o555)).expect("chmod ro dir");

        let dst_dir = root.join("dst");
        let control = TransferControl::new();
        let mut noop = |_: &TransferProgress| {};
        let mut ctx = CopyContext::for_destination(&dst_dir, None, &control, &mut noop);
        let mut clone_calls = 0usize;
        copy_entry_recursive_with(&src_dir, &dst_dir, &mut ctx, &mut |src, dst| {
            clone_calls += 1;
            macos_clone::try_clone_file(src, dst)
        })
        .expect("copy directory tree");

        assert_eq!(
            clone_calls, 2,
            "cloner must be invoked once per regular file, never for directories or symlinks"
        );
        assert_eq!(fs::read(dst_dir.join("a.txt")).expect("read a"), b"alpha");
        assert_eq!(
            fs::read(dst_dir.join("readonly/b.txt")).expect("read b"),
            b"beta"
        );
        assert!(
            fs::symlink_metadata(dst_dir.join("link.txt"))
                .expect("lstat link")
                .file_type()
                .is_symlink()
        );
        assert_eq!(
            fs::metadata(dst_dir.join("readonly"))
                .expect("stat copied ro dir")
                .permissions()
                .mode()
                & 0o777,
            0o555
        );
    }

    #[test]
    fn copy_entry_recursive_disables_cloning_for_remaining_files_after_unsupported() {
        let root = TestDir::new("ops-clone-unsupported");
        let src_dir = root.join("src");
        fs::create_dir_all(&src_dir).expect("create src");
        fs::write(src_dir.join("one.txt"), b"111").expect("write one");
        fs::write(src_dir.join("two.txt"), b"222").expect("write two");
        fs::write(src_dir.join("three.txt"), b"333").expect("write three");

        let dst_dir = root.join("dst");
        let control = TransferControl::new();
        let mut noop = |_: &TransferProgress| {};
        let mut ctx = CopyContext::for_destination(&dst_dir, None, &control, &mut noop);
        let mut clone_calls = 0usize;
        copy_entry_recursive_with(&src_dir, &dst_dir, &mut ctx, &mut |_src, _dst| {
            clone_calls += 1;
            Ok(CloneAttempt::Unsupported)
        })
        .expect("fallback copy should succeed");

        assert_eq!(
            clone_calls, 1,
            "Unsupported must disable further clone attempts for the rest of the recursive copy"
        );
        assert!(!ctx.clone_supported);
        assert_eq!(fs::read(dst_dir.join("one.txt")).expect("read one"), b"111");
        assert_eq!(fs::read(dst_dir.join("two.txt")).expect("read two"), b"222");
        assert_eq!(
            fs::read(dst_dir.join("three.txt")).expect("read three"),
            b"333"
        );
    }

    #[test]
    fn copy_entry_recursive_falls_back_per_file_on_cross_device_and_skips_mismatched_dev() {
        let root = TestDir::new("ops-clone-xdev");
        let src_dir = root.join("src");
        fs::create_dir_all(&src_dir).expect("create src");
        fs::write(src_dir.join("one.txt"), b"one").expect("write one");
        fs::write(src_dir.join("two.txt"), b"two").expect("write two");

        // 1. CrossDevice falls back for that file without permanently disabling clone_supported.
        let dst_xdev = root.join("dst-xdev");
        let control = TransferControl::new();
        let mut noop = |_: &TransferProgress| {};
        let mut ctx_xdev = CopyContext::for_destination(&dst_xdev, None, &control, &mut noop);
        let mut xdev_calls = 0usize;
        copy_entry_recursive_with(&src_dir, &dst_xdev, &mut ctx_xdev, &mut |_src, _dst| {
            xdev_calls += 1;
            Ok(CloneAttempt::CrossDevice)
        })
        .expect("xdev fallback copy should succeed");
        assert_eq!(xdev_calls, 2);
        assert!(ctx_xdev.clone_supported);
        assert_eq!(
            fs::read(dst_xdev.join("one.txt")).expect("read one"),
            b"one"
        );
        assert_eq!(
            fs::read(dst_xdev.join("two.txt")).expect("read two"),
            b"two"
        );

        // 2. When dst_dev differs from src_dev, cloner is skipped entirely (zero syscalls).
        let dst_other_dev = root.join("dst-other-dev");
        let src_dev = fs::symlink_metadata(src_dir.join("one.txt"))
            .expect("stat src")
            .dev();
        let mut noop_other = |_: &TransferProgress| {};
        let mut ctx_other = CopyContext {
            dst_dev: Some(src_dev.wrapping_add(1)),
            clone_supported: true,
            control: &control,
            progress: TransferProgress::default(),
            chunk_buf: None,
            on_progress: &mut noop_other,
        };
        let mut skipped_calls = 0usize;
        copy_entry_recursive_with(
            &src_dir,
            &dst_other_dev,
            &mut ctx_other,
            &mut |_src, _dst| {
                skipped_calls += 1;
                Ok(CloneAttempt::Cloned)
            },
        )
        .expect("cross-volume fallback copy should succeed");
        assert_eq!(skipped_calls, 0);
        assert_eq!(
            fs::read(dst_other_dev.join("one.txt")).expect("read one"),
            b"one"
        );
        assert_eq!(
            fs::read(dst_other_dev.join("two.txt")).expect("read two"),
            b"two"
        );
    }

    #[test]
    fn copy_entry_recursive_propagates_hard_clone_errors_without_falling_back() {
        let root = TestDir::new("ops-clone-hard-err");
        let src = root.join("src.txt");
        let dst = root.join("dst.txt");
        fs::write(&src, b"incoming").expect("write src");
        fs::write(&dst, b"existing").expect("write dst");

        let control = TransferControl::new();
        let mut noop = |_: &TransferProgress| {};
        let mut ctx = CopyContext::for_destination(&dst, None, &control, &mut noop);
        let err = copy_entry_recursive_with(&src, &dst, &mut ctx, &mut |_src, _dst| {
            Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "destination already exists",
            ))
        })
        .expect_err("hard AlreadyExists error must propagate");

        assert!(err.is_destination_already_exists());
        assert_eq!(
            fs::read(&dst).expect("existing dst preserved"),
            b"existing",
            "fallback fs::copy must NOT overwrite destination after a hard clone error"
        );
    }

    #[test]
    fn perform_fresh_transfer_preserves_existing_destination_on_already_exists() {
        let root = TestDir::new("ops-fresh-already-exists");
        let src_dir = root.join("src-folder");
        let dst_dir = root.join("dst-folder");
        fs::create_dir_all(&src_dir).expect("create src dir");
        fs::create_dir_all(&dst_dir).expect("create existing dst dir");
        fs::write(src_dir.join("new.txt"), b"incoming").expect("write src child");
        fs::write(dst_dir.join("keep.txt"), b"important").expect("write existing dst child");

        let outcome = perform_fresh_transfer(TransferKind::Copy, &src_dir, &dst_dir);
        assert!(
            matches!(outcome, OpOutcome::Error(_)),
            "fresh transfer into pre-existing destination must fail with error"
        );
        assert_eq!(
            fs::read(dst_dir.join("keep.txt")).expect("existing dst preserved"),
            b"important",
            "cleanup on AlreadyExists must never delete pre-existing destination"
        );
    }

    #[test]
    fn execute_history_entry_undoes_and_redoes_single_and_keep_both_moves() {
        let ws = TestWorkspace::new("ops-history-move");
        let src = ws.left.join("report.txt");
        let existing = ws.right.join("report.txt");
        fs::write(&src, b"moved payload").expect("write src");
        fs::write(&existing, b"existing dst").expect("write existing");

        let moved_out = execute_transfer(
            TransferKind::Move,
            &src,
            &ws.right,
            Some(ConflictResolution::KeepBoth),
        );
        let kept_dst = ws.right.join("report 2.txt");
        assert_eq!(
            moved_out,
            OpOutcome::Transferred {
                kind: TransferKind::Move,
                src: Location::Local(src.clone()),
                dst: Location::Local(kept_dst.clone()),
                overwritten: false,
            }
        );

        let entry = UndoEntry::Move(vec![MoveRecord {
            src: src.clone(),
            dst: kept_dst.clone(),
        }]);

        // Undo moves `report 2.txt` back to original `report.txt` without touching existing dst.
        assert_eq!(
            execute_history_entry(UndoDirection::Undo, &entry),
            HistoryOutcome::Moved {
                moved: vec![MoveRecord {
                    src: src.clone(),
                    dst: kept_dst.clone(),
                }],
                failures: Vec::new(),
            }
        );
        assert_eq!(fs::read(&src).expect("restored src"), b"moved payload");
        assert!(!kept_dst.exists());
        assert_eq!(
            fs::read(&existing).expect("existing intact"),
            b"existing dst"
        );

        // Redo moves it back to `report 2.txt`.
        assert_eq!(
            execute_history_entry(UndoDirection::Redo, &entry),
            HistoryOutcome::Moved {
                moved: vec![MoveRecord {
                    src: src.clone(),
                    dst: kept_dst.clone(),
                }],
                failures: Vec::new(),
            }
        );
        assert!(!src.exists());
        assert_eq!(fs::read(&kept_dst).expect("redone dst"), b"moved payload");
    }

    #[test]
    fn execute_history_entry_undoes_batch_move_in_reverse_order_and_handles_partial_failures() {
        let ws = TestWorkspace::new("ops-history-batch");
        let a_src = ws.left.join("a.txt");
        let b_src = ws.left.join("b.txt");
        let c_src = ws.left.join("c.txt");
        let a_dst = ws.right.join("a.txt");
        let b_dst = ws.right.join("b.txt");
        let c_dst = ws.right.join("c.txt");

        fs::write(&a_dst, b"alpha").expect("write a_dst");
        fs::write(&b_dst, b"beta").expect("write b_dst");
        // c_dst is intentionally missing (externally deleted -> Unrecoverable)
        // a_src is occupied by a collision (Retryable)
        fs::write(&a_src, b"blocker").expect("write blocker");

        let entry = UndoEntry::Move(vec![
            MoveRecord {
                src: a_src.clone(),
                dst: a_dst.clone(),
            },
            MoveRecord {
                src: b_src.clone(),
                dst: b_dst.clone(),
            },
            MoveRecord {
                src: c_src.clone(),
                dst: c_dst.clone(),
            },
        ]);

        let out = execute_history_entry(UndoDirection::Undo, &entry);
        match out {
            HistoryOutcome::Moved { moved, failures } => {
                assert_eq!(
                    moved,
                    vec![MoveRecord {
                        src: b_src.clone(),
                        dst: b_dst.clone(),
                    }]
                );
                assert_eq!(failures.len(), 2);
                // Reverse iteration hits c (Unrecoverable) first, then a (Retryable).
                assert_eq!(failures[0].kind, HistoryFailureKind::Unrecoverable);
                assert_eq!(failures[1].kind, HistoryFailureKind::Retryable);
            }
            other => panic!("expected partial Moved outcome, got {other:?}"),
        }

        assert_eq!(fs::read(&b_src).expect("b restored"), b"beta");
        assert!(!b_dst.exists());
        assert_eq!(fs::read(&a_src).expect("blocker preserved"), b"blocker");
        assert_eq!(fs::read(&a_dst).expect("a_dst preserved"), b"alpha");
    }

    #[test]
    fn execute_history_entry_handles_rename_case_only_and_collision_and_missing_parent() {
        let root = TestDir::new("ops-history-rename");
        let lower = root.join("readme.md");
        let upper = root.join("README.md");
        fs::write(&lower, b"doc").expect("write lower");

        // Case-only rename on macOS APFS: Undo and Redo must succeed without false collision.
        assert!(matches!(
            execute_rename(&lower, "README.md"),
            OpOutcome::Renamed { .. }
        ));
        let case_entry = UndoEntry::Rename {
            old_path: lower.clone(),
            new_path: upper.clone(),
        };
        assert_eq!(
            execute_history_entry(UndoDirection::Undo, &case_entry),
            HistoryOutcome::Renamed {
                from: upper.clone(),
                to: lower.clone(),
            }
        );
        assert_eq!(
            execute_history_entry(UndoDirection::Redo, &case_entry),
            HistoryOutcome::Renamed {
                from: lower.clone(),
                to: upper.clone(),
            }
        );

        // Collision on rename undo is Retryable and never overwrites.
        let renamed = root.join("guide.md");
        assert!(matches!(
            execute_rename(&upper, "guide.md"),
            OpOutcome::Renamed { .. }
        ));
        fs::write(&upper, b"collision").expect("create collision");
        let rename_entry = UndoEntry::Rename {
            old_path: upper.clone(),
            new_path: renamed.clone(),
        };
        assert!(matches!(
            execute_history_entry(UndoDirection::Undo, &rename_entry),
            HistoryOutcome::Failed(HistoryFailure {
                kind: HistoryFailureKind::Retryable,
                ref message,
            }) if message.contains("already exists")
        ));
        assert_eq!(fs::read(&upper).expect("collision intact"), b"collision");
        assert_eq!(fs::read(&renamed).expect("renamed intact"), b"doc");

        // Missing source on rename undo is Unrecoverable.
        fs::remove_file(&renamed).expect("delete renamed");
        assert!(matches!(
            execute_history_entry(UndoDirection::Undo, &rename_entry),
            HistoryOutcome::Failed(HistoryFailure {
                kind: HistoryFailureKind::Unrecoverable,
                ..
            })
        ));
    }

    #[test]
    fn execute_history_entry_handles_create_folder_empty_non_empty_collision_and_missing_parent() {
        let root = TestDir::new("ops-history-folder");
        let sub = root.join("parent");
        fs::create_dir(&sub).expect("create parent");
        let folder = sub.join("drafts");
        assert!(matches!(
            execute_create_folder(&sub, "drafts"),
            OpOutcome::CreatedFolder { .. }
        ));
        let entry = UndoEntry::CreateFolder {
            path: folder.clone(),
        };

        // Non-empty folder refuses removal as Retryable and keeps contents intact.
        let child = folder.join("keep.txt");
        fs::write(&child, b"important").expect("write child");
        assert!(matches!(
            execute_history_entry(UndoDirection::Undo, &entry),
            HistoryOutcome::Failed(HistoryFailure {
                kind: HistoryFailureKind::Retryable,
                ref message,
            }) if message.contains("not empty")
        ));
        assert!(child.exists());

        // Once emptied, Undo removes the folder cleanly.
        fs::remove_file(&child).expect("remove child");
        assert_eq!(
            execute_history_entry(UndoDirection::Undo, &entry),
            HistoryOutcome::RemovedFolder {
                path: folder.clone(),
            }
        );
        assert!(!folder.exists());

        // Collision on Redo is Retryable.
        fs::write(&folder, b"file in the way").expect("create colliding file");
        assert!(matches!(
            execute_history_entry(UndoDirection::Redo, &entry),
            HistoryOutcome::Failed(HistoryFailure {
                kind: HistoryFailureKind::Retryable,
                ref message,
            }) if message.contains("already exists")
        ));
        fs::remove_file(&folder).expect("clear collision");

        // Redo recreates the folder cleanly.
        assert_eq!(
            execute_history_entry(UndoDirection::Redo, &entry),
            HistoryOutcome::RecreatedFolder {
                path: folder.clone(),
            }
        );
        assert!(folder.is_dir());

        // Missing parent on Redo is Unrecoverable.
        fs::remove_dir_all(&sub).expect("remove parent");
        assert!(matches!(
            execute_history_entry(UndoDirection::Redo, &entry),
            HistoryOutcome::Failed(HistoryFailure {
                kind: HistoryFailureKind::Unrecoverable,
                ref message,
            }) if message.contains("parent folder")
        ));

        // Missing folder on Undo is Unrecoverable.
        assert!(matches!(
            execute_history_entry(UndoDirection::Undo, &entry),
            HistoryOutcome::Failed(HistoryFailure {
                kind: HistoryFailureKind::Unrecoverable,
                ..
            })
        ));
    }

    #[test]
    fn execute_create_file_validates_rejects_collisions_including_dangling_symlink_and_creates_empty_file()
     {
        let root = TestDir::new("ops-create-file");
        let existing_file = root.join("existing.txt");
        fs::write(&existing_file, b"keep").expect("write existing");
        let existing_dir = root.join("folder");
        fs::create_dir(&existing_dir).expect("create dir");
        let dangling = root.join("dangling.link");
        std::os::unix::fs::symlink(root.join("missing-target"), &dangling)
            .expect("create dangling symlink");

        assert!(entry_name_exists(&root, "existing.txt"));
        assert!(entry_name_exists(&root, "folder"));
        assert!(entry_name_exists(&root, "dangling.link"));
        assert!(!entry_name_exists(&root, "notes.md"));

        assert!(matches!(
            execute_create_file(&root, "   "),
            OpOutcome::Error(ref msg) if msg.contains("empty")
        ));
        assert!(matches!(
            execute_create_file(&root, "nested/file.txt"),
            OpOutcome::Error(_)
        ));
        assert!(matches!(
            execute_create_file(&root, "existing.txt"),
            OpOutcome::Error(ref msg) if msg.contains("already exists")
        ));
        assert!(matches!(
            execute_create_file(&root, "folder"),
            OpOutcome::Error(ref msg) if msg.contains("already exists")
        ));
        assert!(matches!(
            execute_create_file(&root, "dangling.link"),
            OpOutcome::Error(ref msg) if msg.contains("already exists")
        ));
        assert_eq!(fs::read(&existing_file).expect("read existing"), b"keep");

        assert_eq!(
            execute_create_file(&root, "  notes.md  "),
            OpOutcome::CreatedFile {
                path: Location::Local(root.join("notes.md")),
            }
        );
        let meta = fs::symlink_metadata(root.join("notes.md")).expect("notes.md metadata");
        assert!(meta.file_type().is_file());
        assert_eq!(meta.len(), 0);

        assert_eq!(
            execute_create_file(&root, ".env"),
            OpOutcome::CreatedFile {
                path: Location::Local(root.join(".env")),
            }
        );
        assert_eq!(
            fs::symlink_metadata(root.join(".env"))
                .expect(".env meta")
                .len(),
            0
        );
    }

    #[test]
    fn execute_history_entry_handles_create_file_empty_modified_replaced_collision_and_missing() {
        let root = TestDir::new("ops-history-file");
        let sub = root.join("parent");
        fs::create_dir(&sub).expect("create parent");
        let file = sub.join("notes.md");
        assert!(matches!(
            execute_create_file(&sub, "notes.md"),
            OpOutcome::CreatedFile { .. }
        ));
        let entry = UndoEntry::CreateFile { path: file.clone() };

        // Non-empty file refuses Undo as Retryable and preserves user content.
        fs::write(&file, b"user edits").expect("write edits");
        assert!(matches!(
            execute_history_entry(UndoDirection::Undo, &entry),
            HistoryOutcome::Failed(HistoryFailure {
                kind: HistoryFailureKind::Retryable,
                ref message,
            }) if message.contains("not empty")
        ));
        assert_eq!(fs::read(&file).expect("preserve edits"), b"user edits");

        // Replaced with a directory (non-regular entry) refuses Undo as Retryable.
        fs::remove_file(&file).expect("remove file");
        fs::create_dir(&file).expect("replace with dir");
        assert!(matches!(
            execute_history_entry(UndoDirection::Undo, &entry),
            HistoryOutcome::Failed(HistoryFailure {
                kind: HistoryFailureKind::Retryable,
                ref message,
            }) if message.contains("regular file")
        ));
        assert!(file.is_dir());

        // Replaced with a symlink also refuses Undo as Retryable.
        fs::remove_dir(&file).expect("remove dir");
        std::os::unix::fs::symlink(sub.join("target"), &file).expect("replace with symlink");
        assert!(matches!(
            execute_history_entry(UndoDirection::Undo, &entry),
            HistoryOutcome::Failed(HistoryFailure {
                kind: HistoryFailureKind::Retryable,
                ref message,
            }) if message.contains("regular file")
        ));
        fs::remove_file(&file).expect("remove symlink");

        // Recreate as 0-byte regular file -> Undo removes it cleanly.
        assert!(matches!(
            execute_create_file(&sub, "notes.md"),
            OpOutcome::CreatedFile { .. }
        ));
        assert_eq!(
            execute_history_entry(UndoDirection::Undo, &entry),
            HistoryOutcome::RemovedFile { path: file.clone() }
        );
        assert!(fs::symlink_metadata(&file).is_err());

        // Collision on Redo is Retryable.
        fs::write(&file, b"existing").expect("create collision");
        assert!(matches!(
            execute_history_entry(UndoDirection::Redo, &entry),
            HistoryOutcome::Failed(HistoryFailure {
                kind: HistoryFailureKind::Retryable,
                ref message,
            }) if message.contains("already exists")
        ));
        fs::remove_file(&file).expect("clear collision");

        // Redo recreates the 0-byte file cleanly.
        assert_eq!(
            execute_history_entry(UndoDirection::Redo, &entry),
            HistoryOutcome::RecreatedFile { path: file.clone() }
        );
        let recreated_meta = fs::symlink_metadata(&file).expect("recreated meta");
        assert!(recreated_meta.file_type().is_file());
        assert_eq!(recreated_meta.len(), 0);

        // Missing file on Undo is Unrecoverable.
        fs::remove_file(&file).expect("externally delete file");
        assert!(matches!(
            execute_history_entry(UndoDirection::Undo, &entry),
            HistoryOutcome::Failed(HistoryFailure {
                kind: HistoryFailureKind::Unrecoverable,
                ..
            })
        ));

        // Missing parent on Redo is Unrecoverable.
        fs::remove_dir_all(&sub).expect("remove parent");
        assert!(matches!(
            execute_history_entry(UndoDirection::Redo, &entry),
            HistoryOutcome::Failed(HistoryFailure {
                kind: HistoryFailureKind::Unrecoverable,
                ref message,
            }) if message.contains("parent folder")
        ));
    }

    #[test]
    fn undo_entry_menu_title_formats_finder_style_labels_and_truncates_long_names() {
        let single_move = UndoEntry::Move(vec![MoveRecord {
            src: PathBuf::from("/left/notes.md"),
            dst: PathBuf::from("/right/notes.md"),
        }]);
        assert_eq!(
            single_move.menu_title(UndoDirection::Undo),
            "Undo Move \"notes.md\""
        );
        assert_eq!(
            single_move.menu_title(UndoDirection::Redo),
            "Redo Move \"notes.md\""
        );

        let batch_move = UndoEntry::Move(vec![
            MoveRecord {
                src: PathBuf::from("/left/a.txt"),
                dst: PathBuf::from("/right/a.txt"),
            },
            MoveRecord {
                src: PathBuf::from("/left/b.txt"),
                dst: PathBuf::from("/right/b.txt"),
            },
            MoveRecord {
                src: PathBuf::from("/left/c.txt"),
                dst: PathBuf::from("/right/c.txt"),
            },
        ]);
        assert_eq!(
            batch_move.menu_title(UndoDirection::Undo),
            "Undo Move 3 items"
        );
        assert_eq!(
            batch_move.menu_title(UndoDirection::Redo),
            "Redo Move 3 items"
        );

        let rename = UndoEntry::Rename {
            old_path: PathBuf::from("/left/old.rs"),
            new_path: PathBuf::from("/left/new.rs"),
        };
        assert_eq!(
            rename.menu_title(UndoDirection::Undo),
            "Undo Rename \"new.rs\""
        );
        assert_eq!(
            rename.menu_title(UndoDirection::Redo),
            "Redo Rename \"new.rs\""
        );

        let folder = UndoEntry::CreateFolder {
            path: PathBuf::from("/left/Archive"),
        };
        assert_eq!(
            folder.menu_title(UndoDirection::Undo),
            "Undo New Folder \"Archive\""
        );
        assert_eq!(
            folder.menu_title(UndoDirection::Redo),
            "Redo New Folder \"Archive\""
        );

        let file = UndoEntry::CreateFile {
            path: PathBuf::from("/left/notes.md"),
        };
        assert_eq!(
            file.menu_title(UndoDirection::Undo),
            "Undo New File \"notes.md\""
        );
        assert_eq!(
            file.menu_title(UndoDirection::Redo),
            "Redo New File \"notes.md\""
        );

        // Long multibyte names truncate cleanly on character boundaries.
        let long_name = "あ".repeat(50);
        let long_folder = UndoEntry::CreateFolder {
            path: PathBuf::from(format!("/left/{long_name}")),
        };
        let title = long_folder.menu_title(UndoDirection::Undo);
        assert!(title.starts_with("Undo New Folder \""));
        assert!(title.ends_with("…\""));
        let inner = title
            .strip_prefix("Undo New Folder \"")
            .and_then(|s| s.strip_suffix('"'))
            .expect("quoted inner name");
        assert_eq!(inner.chars().count(), MAX_MENU_ENTRY_NAME_CHARS);
    }

    #[test]
    fn chunked_fallback_copy_reports_monotonic_byte_progress_and_preserves_permissions() {
        let root = TestDir::new("ops-chunked-progress");
        let src = root.join("big.bin");
        let dst = root.join("big-copy.bin");
        let payload: Vec<u8> = (0..(COPY_CHUNK_SIZE * 2 + 1234))
            .map(|i| (i % 251) as u8)
            .collect();
        fs::write(&src, &payload).expect("write payload");
        fs::set_permissions(&src, fs::Permissions::from_mode(0o750)).expect("chmod 750");

        let control = TransferControl::new();
        let mut snapshots = Vec::new();
        let mut on_progress = |p: &TransferProgress| snapshots.push(p.clone());
        copy_entry_with_prescan(&src, &dst, &control, &mut on_progress, &mut |_, _| {
            Ok(CloneAttempt::Unsupported)
        })
        .expect("chunked fallback copy should succeed");

        assert!(
            snapshots.len() >= 4,
            "expected initial + multi-chunk + completion progress snapshots, got {}",
            snapshots.len()
        );
        let expected_total = payload.len() as u64;
        assert!(
            snapshots
                .iter()
                .all(|p| p.bytes_total == Some(expected_total))
        );
        for pair in snapshots.windows(2) {
            assert!(pair[0].bytes_done <= pair[1].bytes_done);
        }
        let last = snapshots.last().expect("final progress snapshot");
        assert_eq!(last.bytes_done, expected_total);
        assert_eq!(last.files_done, 1);
        assert_eq!(fs::read(&dst).expect("read copied"), payload);
        assert_eq!(
            fs::metadata(&dst)
                .expect("copied meta")
                .permissions()
                .mode()
                & 0o777,
            0o750
        );
    }

    #[test]
    fn apfs_clone_directory_copy_accounts_bytes_and_files_progress() {
        let root = TestDir::new("ops-apfs-clone-progress");
        let src_dir = root.join("src");
        let sub = src_dir.join("nested");
        fs::create_dir_all(&sub).expect("create src tree");
        fs::write(src_dir.join("a.bin"), vec![1u8; 1024]).expect("write a");
        fs::write(sub.join("b.bin"), vec![2u8; 2048]).expect("write b");

        let dst_dir = root.join("dst");
        let control = TransferControl::new();
        let mut snapshots = Vec::new();
        let mut on_progress = |p: &TransferProgress| snapshots.push(p.clone());
        let mut clone_calls = 0usize;
        copy_entry_with_prescan(
            &src_dir,
            &dst_dir,
            &control,
            &mut on_progress,
            &mut |src, dst| {
                clone_calls += 1;
                macos_clone::try_clone_file(src, dst)
            },
        )
        .expect("APFS clone copy should succeed");

        assert_eq!(clone_calls, 2);
        let last = snapshots.last().expect("final snapshot");
        assert_eq!(last.bytes_total, Some(3072));
        assert_eq!(last.bytes_done, 3072);
        assert_eq!(last.files_done, 2);
    }

    #[test]
    fn prescan_total_bytes_respects_entry_count_duration_and_cancellation_limits() {
        let root = TestDir::new("ops-prescan-limits");
        let dir = root.join("tree");
        let nested = dir.join("nested");
        fs::create_dir_all(&nested).expect("create tree");
        fs::write(dir.join("a.bin"), vec![0u8; 100]).expect("write a");
        fs::write(dir.join("b.bin"), vec![0u8; 250]).expect("write b");
        fs::write(nested.join("c.bin"), vec![0u8; 400]).expect("write c");

        let control = TransferControl::new();
        assert_eq!(
            prescan_total_bytes_with_limits(&dir, &control, 100, Duration::from_secs(5))
                .expect("normal prescan"),
            Some(750)
        );
        assert_eq!(
            prescan_total_bytes_with_limits(&dir, &control, 2, Duration::from_secs(5))
                .expect("entry-capped prescan"),
            None
        );
        assert_eq!(
            prescan_total_bytes_with_limits(&dir, &control, 100, Duration::ZERO)
                .expect("duration-capped prescan"),
            None
        );

        control.cancel();
        assert!(matches!(
            prescan_total_bytes_with_limits(&dir, &control, 100, Duration::from_secs(5)),
            Err(TransferError::Cancelled)
        ));
    }

    #[test]
    fn cancel_fresh_copy_removes_partial_file_and_partial_directory_preserving_source() {
        let root = TestDir::new("ops-cancel-fresh-copy");

        // 1. Mid-chunk cancel on a single regular file cleans up partial dst and keeps src.
        let src_file = root.join("movie.bin");
        let dst_file = root.join("movie-copy.bin");
        let payload = vec![7u8; COPY_CHUNK_SIZE * 2 + 512];
        fs::write(&src_file, &payload).expect("write movie");

        let file_control = TransferControl::new();
        let file_cancel_ref = file_control.clone();
        let mut on_file_progress = move |p: &TransferProgress| {
            if p.bytes_done > 0 {
                file_cancel_ref.cancel();
            }
        };
        let file_err = copy_entry_with_prescan(
            &src_file,
            &dst_file,
            &file_control,
            &mut on_file_progress,
            &mut |_, _| Ok(CloneAttempt::Unsupported),
        )
        .inspect_err(|err| {
            if !err.is_destination_already_exists() {
                let _ = remove_partial_entry(&dst_file);
            }
        });
        assert!(matches!(file_err, Err(TransferError::Cancelled)));
        assert!(!dst_file.exists(), "partial copied file must be cleaned up");
        assert_eq!(fs::read(&src_file).expect("src intact"), payload);

        // 2. Mid-tree cancel on a directory (including a read-only nested dir) cleans up cleanly.
        let src_dir = root.join("bundle");
        let ro_sub = src_dir.join("ro_sub");
        fs::create_dir_all(&ro_sub).expect("create ro_sub");
        fs::write(ro_sub.join("one.bin"), b"one").expect("write one");
        fs::write(src_dir.join("two.bin"), b"two").expect("write two");
        fs::write(src_dir.join("three.bin"), b"three").expect("write three");
        fs::set_permissions(&ro_sub, fs::Permissions::from_mode(0o555)).expect("chmod 555");

        let dst_dir = root.join("bundle-copy");
        let dir_control = TransferControl::new();
        let dir_cancel_ref = dir_control.clone();
        let outcome = perform_fresh_transfer_with(
            TransferKind::Copy,
            &src_dir,
            &dst_dir,
            &dir_control,
            &mut move |p| {
                if p.files_done >= 1 {
                    dir_cancel_ref.cancel();
                }
            },
        );
        assert_eq!(outcome, OpOutcome::Cancelled);
        assert!(
            !dst_dir.exists(),
            "partial destination tree (including read-only subdir) must be removed on cancel"
        );
        assert!(src_dir.join("ro_sub/one.bin").exists());
        assert!(src_dir.join("two.bin").exists());
    }

    #[test]
    fn cancel_cross_volume_move_preserves_source_and_cleans_destination() {
        let root = TestDir::new("ops-cancel-xdev-move");
        let payload = vec![9u8; COPY_CHUNK_SIZE * 2 + 256];

        // 1. Cancel mid-copy: destination is removed, source stays untouched.
        let src_a = root.join("a.bin");
        let dst_a = root.join("a-dst.bin");
        fs::write(&src_a, &payload).expect("write a");
        let control_a = TransferControl::new();
        let cancel_a = control_a.clone();
        let mut on_a = move |p: &TransferProgress| {
            if p.bytes_done > 0 {
                cancel_a.cancel();
            }
        };
        let err_a =
            move_entry_cross_device_with(&src_a, &dst_a, &control_a, &mut on_a, &mut |_, _| {
                Ok(CloneAttempt::Unsupported)
            });
        assert!(matches!(err_a, Err(TransferError::Cancelled)));
        assert!(!dst_a.exists());
        assert_eq!(fs::read(&src_a).expect("src_a intact"), payload);

        // 2. Cancel right as copy finishes (before remove_entry(src)): dst removed, src untouched.
        let src_b = root.join("b.bin");
        let dst_b = root.join("b-dst.bin");
        fs::write(&src_b, b"precious").expect("write b");
        let control_b = TransferControl::new();
        let cancel_b = control_b.clone();
        let mut on_b = move |p: &TransferProgress| {
            if p.files_done >= 1 {
                cancel_b.cancel();
            }
        };
        let err_b =
            move_entry_cross_device_with(&src_b, &dst_b, &control_b, &mut on_b, &mut |_, _| {
                Ok(CloneAttempt::Unsupported)
            });
        assert!(matches!(err_b, Err(TransferError::Cancelled)));
        assert!(!dst_b.exists());
        assert_eq!(fs::read(&src_b).expect("src_b intact"), b"precious");
    }

    #[test]
    fn cancel_staged_overwrite_preserves_existing_target_and_source_without_temp_leaks() {
        let root = TestDir::new("ops-cancel-overwrite");
        let dst_dir = root.join("dst");
        fs::create_dir(&dst_dir).expect("create dst dir");
        let target = dst_dir.join("archive.bin");
        fs::write(&target, b"existing target data").expect("write existing target");

        let src = root.join("archive.bin");
        let payload = vec![5u8; COPY_CHUNK_SIZE * 2 + 100];
        fs::write(&src, &payload).expect("write src");

        // 1. Staged Copy Overwrite cancelled mid-copy leaves target and src intact with no temp files.
        let copy_control = TransferControl::new();
        let copy_cancel = copy_control.clone();
        let mut on_copy = move |p: &TransferProgress| {
            if p.bytes_done > 0 {
                copy_cancel.cancel();
            }
        };
        let copy_res = perform_staged_copy_overwrite_with(
            &src,
            &dst_dir,
            &target,
            &copy_control,
            &mut on_copy,
            &mut |_, _| Ok(CloneAttempt::Unsupported),
        );
        assert!(matches!(copy_res, Err(TransferError::Cancelled)));
        assert_eq!(
            fs::read(&target).expect("target intact after copy cancel"),
            b"existing target data"
        );
        assert_eq!(fs::read(&src).expect("src intact"), payload);

        // 2. Staged Move Overwrite cancelled after copy completes (before swap) leaves both intact.
        let move_control = TransferControl::new();
        let move_cancel = move_control.clone();
        let mut on_move = move |p: &TransferProgress| {
            if p.files_done >= 1 {
                move_cancel.cancel();
            }
        };
        let move_res = perform_staged_move_overwrite_with(
            &src,
            &dst_dir,
            &target,
            &move_control,
            &mut on_move,
            &mut |_, _| Ok(CloneAttempt::Unsupported),
        );
        assert!(matches!(move_res, Err(TransferError::Cancelled)));
        assert_eq!(
            fs::read(&target).expect("target intact after move cancel"),
            b"existing target data"
        );
        assert_eq!(fs::read(&src).expect("src intact"), payload);

        let leftover_temps: Vec<String> = fs::read_dir(&dst_dir)
            .expect("read dst_dir")
            .filter_map(|e| e.ok().map(|e| e.file_name().to_string_lossy().into_owned()))
            .filter(|name| name.starts_with(".zeropane-"))
            .collect();
        assert!(
            leftover_temps.is_empty(),
            "staged cancel must not leave temp artifacts: {leftover_temps:?}"
        );
    }

    #[test]
    fn replace_with_backup_cleans_readonly_backup_and_preserves_concurrent_target() {
        let root = TestDir::new("ops-backup-safety");

        // 1. Overwriting a directory containing 0o555 subdirs cleans up the backup completely.
        let target_ro = root.join("target-ro");
        let ro_sub = target_ro.join("locked");
        fs::create_dir_all(&ro_sub).expect("create ro_sub");
        fs::write(ro_sub.join("old.txt"), b"old").expect("write old");
        fs::set_permissions(&ro_sub, fs::Permissions::from_mode(0o555)).expect("chmod 555");

        let incoming = root.join("incoming");
        fs::create_dir_all(&incoming).expect("create incoming");
        fs::write(incoming.join("new.txt"), b"new").expect("write new");

        let backup = unique_temp_path(root.path(), ".zeropane-backup");
        replace_with_backup(&target_ro, &backup, || fs::rename(&incoming, &target_ro))
            .expect("replace ro dir");
        assert!(target_ro.join("new.txt").is_file());
        assert!(!backup.exists(), "0o555 backup directory must not leak");

        // 2. On failed install where a concurrent entry appeared at `target`, rollback never
        //    blindly unlinks the concurrent entry.
        let target = root.join("race-target.txt");
        let backup2 = unique_temp_path(root.path(), ".zeropane-backup");
        fs::write(&target, b"original").expect("write target");
        let err = replace_with_backup(&target, &backup2, || {
            fs::write(&target, b"concurrent-writer").expect("simulate concurrent create");
            Err(io::Error::new(io::ErrorKind::AlreadyExists, "race"))
        })
        .expect_err("install error must propagate");
        assert_eq!(err.kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(
            fs::read(&target).expect("concurrent entry preserved"),
            b"concurrent-writer"
        );
    }

    #[test]
    fn fallback_copy_preserves_modification_timestamp() {
        let root = TestDir::new("ops-fallback-mtime");
        let src = root.join("src.bin");
        let dst = root.join("dst.bin");
        let target_mtime = UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        {
            let f = fs::File::create(&src).expect("create src");
            f.set_modified(target_mtime).expect("set src mtime");
        }

        let control = TransferControl::new();
        let mut noop = |_: &TransferProgress| {};
        copy_entry_with_prescan(&src, &dst, &control, &mut noop, &mut |_, _| {
            Ok(CloneAttempt::Unsupported)
        })
        .expect("fallback copy succeeds");

        let dst_mtime = fs::metadata(&dst)
            .expect("stat dst")
            .modified()
            .expect("dst mtime");
        let delta = dst_mtime
            .duration_since(target_mtime)
            .or_else(|e| Ok::<Duration, ()>(e.duration()))
            .expect("delta");
        assert!(
            delta <= Duration::from_secs(2),
            "expected preserved mtime within 2s, got delta {delta:?}"
        );
    }

    #[test]
    fn temp_path_guard_cleans_on_drop_and_preserves_when_disarmed() {
        let root = TestDir::new("ops-temp-path-guard");

        let dropped_file = root.join(".zeropane-stage-drop");
        fs::write(&dropped_file, b"temp").expect("write dropped file");
        {
            let guard = TempPathGuard::new(dropped_file.clone());
            assert_eq!(guard.path(), dropped_file.as_path());
        }
        assert!(
            !dropped_file.exists(),
            "armed TempPathGuard must remove file on drop"
        );

        let kept_file = root.join(".zeropane-stage-keep");
        fs::write(&kept_file, b"published").expect("write kept file");
        {
            let mut guard = TempPathGuard::new(kept_file.clone());
            guard.disarm();
        }
        assert!(
            kept_file.exists(),
            "disarmed TempPathGuard must preserve path on drop"
        );
    }

    #[test]
    fn hardlink_rename_collides_instead_of_silent_noop() {
        let root = TestDir::new("ops-hardlink-rename");
        let a = root.join("a.txt");
        let b = root.join("b.txt");
        fs::write(&a, b"shared-content").expect("write a.txt");
        fs::hard_link(&a, &b).expect("create hard link b.txt");

        assert!(
            rename_would_collide(&a, "b.txt"),
            "distinct hard link sharing an inode must still be detected as a collision"
        );

        let outcome = execute_rename(&a, "b.txt");
        assert!(
            matches!(outcome, OpOutcome::Error(ref msg) if msg.contains("already exists")),
            "expected collision error, got {outcome:?}"
        );
        assert!(a.exists(), "source link must remain intact");
        assert!(b.exists(), "target link must remain intact");
    }
}
