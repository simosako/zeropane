//! Non-blocking macOS file operations: recursive copy, cross-volume move, staged overwrite,
//! unique sibling naming, and native `NSFileManager` Trash deletion.

use std::ffi::OsStr;
use std::fs;
use std::io;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::fs::{self as zp_fs, EntryKind};
use crate::macos_clone::{self, CloneAttempt};

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(1);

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

/// A single queued copy or move operation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TransferItem {
    pub src: PathBuf,
    pub dst_dir: PathBuf,
}

/// Metadata describing a destination naming conflict presented in the inline confirmation banner.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConflictInfo {
    pub kind: TransferKind,
    pub src: PathBuf,
    pub dst_dir: PathBuf,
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

/// Outcome returned from an off-thread file operation worker.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OpOutcome {
    /// Copy or move completed cleanly from `src` to `dst`.
    Transferred {
        kind: TransferKind,
        src: PathBuf,
        dst: PathBuf,
    },
    /// Entry was moved to the macOS Trash cleanly.
    Trashed { path: PathBuf },
    /// Multiple entries were moved to the macOS Trash in a single off-thread batch.
    TrashedBatch {
        trashed: Vec<PathBuf>,
        errors: Vec<String>,
    },
    /// Entry was renamed cleanly from `old_path` to `new_path`.
    Renamed {
        old_path: PathBuf,
        new_path: PathBuf,
    },
    /// New directory was created cleanly at `path`.
    CreatedFolder { path: PathBuf },
    /// Operation was a safe no-op with a concise user-facing message.
    NoOp(String),
    /// Destination conflict detected (or appeared concurrently before write).
    Conflict(ConflictInfo),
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
                src: src.to_path_buf(),
                dst_dir: dst_dir.to_path_buf(),
                target_name,
                allow_overwrite: false,
            }),
        };
    }

    let target_path = dst_dir.join(file_name_os);
    if fs::symlink_metadata(&target_path).is_ok() {
        return TransferPlan::Conflict(ConflictInfo {
            kind,
            src: src.to_path_buf(),
            dst_dir: dst_dir.to_path_buf(),
            target_name,
            allow_overwrite: true,
        });
    }

    TransferPlan::Ready { dst: target_path }
}

/// Computes a unique macOS-style sibling path inside `dst_dir` (e.g., `main 2.rs`, `MyApp 2.app`).
#[must_use]
pub fn unique_sibling_path(dst_dir: &Path, name: &str, is_dir: bool) -> PathBuf {
    let (stem, suffix) = split_name_for_duplicate(name, is_dir);
    for counter in 2u32.. {
        let candidate_name = format!("{stem} {counter}{suffix}");
        let candidate = dst_dir.join(candidate_name);
        if fs::symlink_metadata(&candidate).is_err() {
            return candidate;
        }
    }
    dst_dir.join(format!("{name} copy"))
}

/// Splits `name` into `(stem, suffix)` preserving file extensions and macOS `.app` suffixes.
#[must_use]
pub fn split_name_for_duplicate(name: &str, is_dir: bool) -> (&str, &str) {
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
        EntryKind::AppBundle => {
            if zp_fs::is_app_bundle_name(name) {
                name.len() - 4
            } else {
                name.len()
            }
        }
        EntryKind::File => {
            if let Some(dot_idx) = name.rfind('.')
                && dot_idx > 0
                && dot_idx + 1 < name.len()
            {
                dot_idx
            } else {
                name.len()
            }
        }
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

/// Validates a candidate filename for inline renaming, returning the trimmed name on success.
pub fn validate_rename_name(raw: &str) -> Result<&str, String> {
    validate_entry_name(raw)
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

/// Returns `true` when an entry with `name` already exists inside `parent_dir`.
#[must_use]
pub fn folder_name_exists(parent_dir: &Path, name: &str) -> bool {
    fs::symlink_metadata(parent_dir.join(name)).is_ok()
}

/// Creates a new directory `raw_name` inside `parent_dir` off the UI thread.
#[must_use]
pub fn execute_create_folder(parent_dir: &Path, raw_name: &str) -> OpOutcome {
    let trimmed = match validate_entry_name(raw_name) {
        Ok(name) => name,
        Err(msg) => return OpOutcome::Error(msg),
    };

    if folder_name_exists(parent_dir, trimmed) {
        return OpOutcome::Error(format!("\"{trimmed}\" already exists"));
    }

    let target = parent_dir.join(trimmed);
    match fs::create_dir(&target) {
        Ok(()) => OpOutcome::CreatedFolder { path: target },
        Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {
            OpOutcome::Error(format!("\"{trimmed}\" already exists"))
        }
        Err(err) => OpOutcome::Error(format!(
            "Could not create \"{trimmed}\": {}",
            concise_io_error(&err)
        )),
    }
}

/// Returns `true` when renaming `src` to `new_name` in its parent directory would collide with a
/// distinct existing entry.
///
/// Compares `(dev, ino)` so macOS APFS case-only renames (e.g., `readme.md` to `README.md`) refer
/// to the same inode and are allowed without a false collision.
#[must_use]
pub fn rename_would_collide(src: &Path, new_name: &str) -> bool {
    let Ok(src_meta) = fs::symlink_metadata(src) else {
        return false;
    };
    let Some(parent) = src.parent() else {
        return false;
    };
    let dst = parent.join(new_name);
    let Ok(dst_meta) = fs::symlink_metadata(&dst) else {
        return false;
    };
    (src_meta.dev(), src_meta.ino()) != (dst_meta.dev(), dst_meta.ino())
}

/// Executes an in-place rename of `src` to `new_name` within the same parent directory.
#[must_use]
pub fn execute_rename(src: &Path, new_name: &str) -> OpOutcome {
    let trimmed = match validate_rename_name(new_name) {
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
    if let Ok(dst_meta) = fs::symlink_metadata(&dst)
        && (src_meta.dev(), src_meta.ino()) != (dst_meta.dev(), dst_meta.ino())
    {
        return OpOutcome::Error(format!("\"{trimmed}\" already exists"));
    }

    match fs::rename(src, &dst) {
        Ok(()) => OpOutcome::Renamed {
            old_path: src.to_path_buf(),
            new_path: dst,
        },
        Err(err) => OpOutcome::Error(format!(
            "Could not rename {}: {}",
            entry_display_name(src),
            concise_io_error(&err)
        )),
    }
}

/// Executes a copy or move transfer off the UI thread, honoring optional conflict resolution.
#[must_use]
pub fn execute_transfer(
    kind: TransferKind,
    src: &Path,
    dst_dir: &Path,
    resolution: Option<ConflictResolution>,
) -> OpOutcome {
    match plan_transfer(kind, src, dst_dir) {
        TransferPlan::Invalid(msg) => OpOutcome::Error(msg),
        TransferPlan::NoOp(msg) => OpOutcome::NoOp(msg),
        TransferPlan::Ready { dst } => perform_fresh_transfer(kind, src, &dst),
        TransferPlan::Conflict(info) => match resolution {
            None => OpOutcome::Conflict(info),
            Some(ConflictResolution::KeepBoth) => {
                let is_dir = fs::symlink_metadata(src).is_ok_and(|meta| meta.is_dir());
                let unique_dst = unique_sibling_path(dst_dir, &info.target_name, is_dir);
                perform_fresh_transfer(kind, src, &unique_dst)
            }
            Some(ConflictResolution::Overwrite) => {
                if !info.allow_overwrite {
                    return OpOutcome::Error(format!(
                        "Cannot overwrite \"{}\" with itself",
                        info.target_name
                    ));
                }
                let target = dst_dir.join(&info.target_name);
                perform_overwrite_transfer(kind, src, dst_dir, &target)
            }
        },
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
    let mut ctx = trash::TrashContext::default();
    #[cfg(target_os = "macos")]
    {
        use trash::macos::{DeleteMethod, TrashContextExtMacos};
        // Call NSFileManager::trashItemAtURL directly instead of AppleScript/Finder
        // so Trash works reliably in unsigned builds without TCC Automation prompts.
        ctx.set_delete_method(DeleteMethod::NsFileManager);
    }
    ctx
}

fn perform_fresh_transfer(kind: TransferKind, src: &Path, dst: &Path) -> OpOutcome {
    let result = match kind {
        TransferKind::Copy => copy_entry_recursive(src, dst).inspect_err(|err| {
            // Never remove a pre-existing destination if a concurrent writer created `dst` first.
            if err.kind() != io::ErrorKind::AlreadyExists {
                let _ = remove_entry(dst);
            }
        }),
        TransferKind::Move => move_entry(src, dst),
    };

    match result {
        Ok(()) => OpOutcome::Transferred {
            kind,
            src: src.to_path_buf(),
            dst: dst.to_path_buf(),
        },
        Err(err) => OpOutcome::Error(format!(
            "Could not {} {}: {}",
            kind.infinitive(),
            entry_display_name(src),
            concise_io_error(&err)
        )),
    }
}

/// Replaces an existing `target` in `dst_dir` using staged copy + backup swap so a mid-transfer
/// failure never destroys the prior destination.
fn perform_overwrite_transfer(
    kind: TransferKind,
    src: &Path,
    dst_dir: &Path,
    target: &Path,
) -> OpOutcome {
    let backup = unique_temp_path(dst_dir, ".zeropane-backup");

    let result = match kind {
        TransferKind::Copy => {
            let stage = unique_temp_path(dst_dir, ".zeropane-stage");
            if let Err(err) = copy_entry_recursive(src, &stage) {
                let _ = remove_entry(&stage);
                Err(err)
            } else {
                swap_into_target(&stage, target, &backup).inspect_err(|_| {
                    let _ = remove_entry(&stage);
                })
            }
        }
        TransferKind::Move => {
            if let Err(err) = fs::rename(target, &backup) {
                Err(err)
            } else {
                match move_entry(src, target) {
                    Ok(()) => {
                        let _ = remove_entry(&backup);
                        Ok(())
                    }
                    Err(err) => {
                        let _ = remove_entry(target);
                        let _ = fs::rename(&backup, target);
                        Err(err)
                    }
                }
            }
        }
    };

    match result {
        Ok(()) => OpOutcome::Transferred {
            kind,
            src: src.to_path_buf(),
            dst: target.to_path_buf(),
        },
        Err(err) => OpOutcome::Error(format!(
            "Could not overwrite {}: {}",
            entry_display_name(target),
            concise_io_error(&err)
        )),
    }
}

fn swap_into_target(stage: &Path, target: &Path, backup: &Path) -> io::Result<()> {
    fs::rename(target, backup)?;
    match fs::rename(stage, target) {
        Ok(()) => {
            let _ = remove_entry(backup);
            Ok(())
        }
        Err(err) => {
            let _ = fs::rename(backup, target);
            Err(err)
        }
    }
}

/// Moves `src` to `dst` using fast atomic `rename` first, falling back to recursive copy + remove
/// when moving across volumes (`EXDEV`).
fn move_entry(src: &Path, dst: &Path) -> io::Result<()> {
    match fs::rename(src, dst) {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == io::ErrorKind::CrossesDevices => {
            copy_entry_recursive(src, dst).inspect_err(|copy_err| {
                if copy_err.kind() != io::ErrorKind::AlreadyExists {
                    let _ = remove_entry(dst);
                }
            })?;
            remove_entry(src)
        }
        Err(err) => Err(err),
    }
}

/// Per-operation state threaded through recursive copies to avoid repeated failing `clonefile(2)`
/// syscalls on cross-volume or non-APFS destinations.
struct CopyContext {
    dst_dev: Option<u64>,
    clone_supported: bool,
}

impl CopyContext {
    fn for_destination(dst: &Path) -> Self {
        let parent = dst
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        let dst_dev = fs::metadata(parent).ok().map(|meta| meta.dev());
        Self {
            dst_dev,
            clone_supported: true,
        }
    }

    fn should_try_clone(&self, src_dev: u64) -> bool {
        self.clone_supported && self.dst_dev == Some(src_dev)
    }
}

/// Copies a file, symlink, directory, or `.app` bundle recursively, using macOS APFS
/// Copy-on-Write `clonefile(2)` for same-volume regular files and falling back transparently to
/// standard copying across volumes or on non-APFS filesystems.
fn copy_entry_recursive(src: &Path, dst: &Path) -> io::Result<()> {
    let mut ctx = CopyContext::for_destination(dst);
    copy_entry_recursive_with(src, dst, &mut ctx, &mut macos_clone::try_clone_file)
}

fn copy_entry_recursive_with<F>(
    src: &Path,
    dst: &Path,
    ctx: &mut CopyContext,
    cloner: &mut F,
) -> io::Result<()>
where
    F: FnMut(&Path, &Path) -> io::Result<CloneAttempt>,
{
    let meta = fs::symlink_metadata(src)?;
    let file_type = meta.file_type();

    if file_type.is_symlink() {
        let link_target = fs::read_link(src)?;
        std::os::unix::fs::symlink(link_target, dst)?;
        return Ok(());
    }

    if file_type.is_dir() {
        fs::create_dir(dst)?;
        for entry_res in fs::read_dir(src)? {
            let entry = entry_res?;
            let child_src = entry.path();
            let child_dst = dst.join(entry.file_name());
            copy_entry_recursive_with(&child_src, &child_dst, ctx, cloner)?;
        }
        // Apply original directory permissions after populating children so read-only folders copy.
        let _ = fs::set_permissions(dst, meta.permissions());
        return Ok(());
    }

    copy_regular_file_with(src, dst, &meta, ctx, cloner)
}

fn copy_regular_file_with<F>(
    src: &Path,
    dst: &Path,
    src_meta: &fs::Metadata,
    ctx: &mut CopyContext,
    cloner: &mut F,
) -> io::Result<()>
where
    F: FnMut(&Path, &Path) -> io::Result<CloneAttempt>,
{
    if src_meta.is_file() && ctx.should_try_clone(src_meta.dev()) {
        match cloner(src, dst)? {
            CloneAttempt::Cloned => return Ok(()),
            CloneAttempt::Unsupported => {
                // Remember non-support for remaining entries in this recursive copy operation.
                ctx.clone_supported = false;
            }
            CloneAttempt::CrossDevice => {
                // Fall back for this file only; other subtrees may still share the APFS volume.
            }
        }
    }

    fs::copy(src, dst)?;
    let _ = fs::set_permissions(dst, src_meta.permissions());
    Ok(())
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

fn unique_temp_path(dir: &Path, prefix: &str) -> PathBuf {
    let pid = std::process::id();
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    for _ in 0..1_000 {
        let seq = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let candidate = dir.join(format!("{prefix}-{pid}-{nanos}-{seq}"));
        if fs::symlink_metadata(&candidate).is_err() {
            return candidate;
        }
    }
    dir.join(format!("{prefix}-{pid}-fallback"))
}

fn entry_display_name(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string())
}

fn concise_io_error(err: &io::Error) -> String {
    match err.kind() {
        io::ErrorKind::NotFound => "not found".to_owned(),
        io::ErrorKind::PermissionDenied => "permission denied".to_owned(),
        io::ErrorKind::AlreadyExists => "already exists".to_owned(),
        _ => err.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn temp_dir(tag: &str) -> PathBuf {
        let seq = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let dir = std::env::temp_dir().join(format!(
            "zeropane-ops-{tag}-{}-{nanos}-{seq}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).expect("create temp test dir");
        dir
    }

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
    fn copy_and_move_files_and_preserve_permissions() {
        let root = temp_dir("file-ops");
        let left = root.join("left");
        let right = root.join("right");
        fs::create_dir_all(&left).expect("create left");
        fs::create_dir_all(&right).expect("create right");

        let src = left.join("script.sh");
        fs::write(&src, b"#!/bin/sh\necho hi\n").expect("write script");
        fs::set_permissions(&src, fs::Permissions::from_mode(0o755)).expect("chmod 755");

        let copy_out = execute_transfer(TransferKind::Copy, &src, &right, None);
        assert_eq!(
            copy_out,
            OpOutcome::Transferred {
                kind: TransferKind::Copy,
                src: src.clone(),
                dst: right.join("script.sh"),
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
        let move_out = execute_transfer(TransferKind::Move, &movable, &right, None);
        assert_eq!(
            move_out,
            OpOutcome::Transferred {
                kind: TransferKind::Move,
                src: movable.clone(),
                dst: right.join("notes.md"),
            }
        );
        assert!(!movable.exists());
        assert_eq!(
            fs::read(right.join("notes.md")).expect("read moved"),
            b"hello"
        );

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn copy_app_bundle_preserves_nested_directories_and_symlinks() {
        let root = temp_dir("app-bundle");
        let left = root.join("left");
        let right = root.join("right");
        let bundle = left.join("Demo.app");
        let versions_a = bundle.join("Contents/Frameworks/A");
        fs::create_dir_all(&versions_a).expect("create bundle tree");
        fs::create_dir_all(&right).expect("create right");
        fs::write(versions_a.join("bin"), b"binary").expect("write bin");
        std::os::unix::fs::symlink("A", bundle.join("Contents/Frameworks/Current"))
            .expect("create relative symlink");

        let out = execute_transfer(TransferKind::Copy, &bundle, &right, None);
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
            &right,
            Some(ConflictResolution::KeepBoth),
        );
        assert_eq!(
            dup_out,
            OpOutcome::Transferred {
                kind: TransferKind::Copy,
                src: bundle,
                dst: right.join("Demo 2.app"),
            }
        );
        assert!(right.join("Demo 2.app/Contents/Frameworks/A/bin").exists());

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn conflicts_handle_keep_both_overwrite_same_dir_and_self_descendant_guard() {
        let root = temp_dir("conflicts");
        let left = root.join("left");
        let right = root.join("right");
        fs::create_dir_all(&left).expect("create left");
        fs::create_dir_all(&right).expect("create right");

        let src = left.join("README.md");
        let dst = right.join("README.md");
        fs::write(&src, b"new version").expect("write src");
        fs::write(&dst, b"old version").expect("write dst");

        // 1. Unresolved conflict returns ConflictInfo with allow_overwrite = true
        let plan = plan_transfer(TransferKind::Copy, &src, &right);
        assert_eq!(
            plan,
            TransferPlan::Conflict(ConflictInfo {
                kind: TransferKind::Copy,
                src: src.clone(),
                dst_dir: right.clone(),
                target_name: "README.md".to_owned(),
                allow_overwrite: true,
            })
        );

        // 2. KeepBoth creates README 2.md without touching existing README.md
        let keep_out = execute_transfer(
            TransferKind::Copy,
            &src,
            &right,
            Some(ConflictResolution::KeepBoth),
        );
        assert_eq!(
            keep_out,
            OpOutcome::Transferred {
                kind: TransferKind::Copy,
                src: src.clone(),
                dst: right.join("README 2.md"),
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
            &right,
            Some(ConflictResolution::Overwrite),
        );
        assert_eq!(
            overwrite_out,
            OpOutcome::Transferred {
                kind: TransferKind::Copy,
                src: src.clone(),
                dst: dst.clone(),
            }
        );
        assert_eq!(fs::read(&dst).expect("read overwritten"), b"new version");

        // 4. Same-dir copy disallows self-overwrite, while same-dir move is NoOp
        let same_copy = plan_transfer(TransferKind::Copy, &src, &left);
        assert_eq!(
            same_copy,
            TransferPlan::Conflict(ConflictInfo {
                kind: TransferKind::Copy,
                src: src.clone(),
                dst_dir: left.clone(),
                target_name: "README.md".to_owned(),
                allow_overwrite: false,
            })
        );
        assert!(matches!(
            execute_transfer(
                TransferKind::Copy,
                &src,
                &left,
                Some(ConflictResolution::Overwrite)
            ),
            OpOutcome::Error(_)
        ));
        assert!(matches!(
            plan_transfer(TransferKind::Move, &src, &left),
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

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn trash_entry_reports_missing_path_cleanly() {
        let missing = Path::new("/nonexistent/zeropane-trash-missing-item");
        let outcome = trash_entry(missing);
        assert!(matches!(outcome, OpOutcome::Error(msg) if msg.contains("not found")));
    }

    #[test]
    fn trash_entries_aggregates_successes_and_per_item_errors_without_aborting() {
        let root = temp_dir("trash-batch");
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
        let batch = vec![file_a.clone(), missing.clone(), file_b.clone()];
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

        let _ = fs::remove_dir_all(&root);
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
    }

    #[test]
    fn validate_rename_name_rejects_invalid_and_trims_valid_names() {
        assert_eq!(validate_rename_name("  report.md  "), Ok("report.md"));
        assert!(validate_rename_name("").is_err());
        assert!(validate_rename_name("   ").is_err());
        assert!(validate_rename_name(".").is_err());
        assert!(validate_rename_name("..").is_err());
        assert!(validate_rename_name("a/b").is_err());
        assert!(validate_rename_name("bad\0name").is_err());
    }

    #[test]
    fn execute_rename_supports_valid_noop_collision_and_case_only_rename() {
        let root = temp_dir("rename");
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
                old_path: file_a.clone(),
                new_path: upper.clone(),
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
                old_path: upper,
                new_path: renamed.clone(),
            }
        );
        assert_eq!(fs::read(&renamed).expect("read renamed"), b"alpha");

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn default_new_folder_name_increments_mac_style_suffix() {
        let root = temp_dir("default-folder");
        assert_eq!(default_new_folder_name(&root), "untitled folder");

        fs::create_dir(root.join("untitled folder")).expect("create base");
        assert_eq!(default_new_folder_name(&root), "untitled folder 2");

        fs::create_dir(root.join("untitled folder 2")).expect("create 2");
        assert_eq!(default_new_folder_name(&root), "untitled folder 3");

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn execute_create_folder_validates_rejects_collisions_and_creates_directory() {
        let root = temp_dir("create-folder");
        fs::write(root.join("existing.txt"), b"x").expect("write existing");

        assert!(matches!(
            execute_create_folder(&root, "   "),
            OpOutcome::Error(msg) if msg.contains("empty")
        ));
        assert!(matches!(
            execute_create_folder(&root, "."),
            OpOutcome::Error(msg) if msg.contains("Invalid")
        ));
        assert!(matches!(
            execute_create_folder(&root, ".."),
            OpOutcome::Error(msg) if msg.contains("Invalid")
        ));
        assert!(matches!(
            execute_create_folder(&root, "nested/dir"),
            OpOutcome::Error(msg) if msg.contains('/')
        ));
        assert!(matches!(
            execute_create_folder(&root, "bad\0dir"),
            OpOutcome::Error(msg) if msg.contains("NUL")
        ));
        assert!(matches!(
            execute_create_folder(&root, "existing.txt"),
            OpOutcome::Error(msg) if msg.contains("already exists")
        ));

        let created = root.join("assets");
        assert_eq!(
            execute_create_folder(&root, "  assets  "),
            OpOutcome::CreatedFolder {
                path: created.clone()
            }
        );
        assert!(created.is_dir());

        // Dotfile folder is also valid to create.
        let dot_dir = root.join(".config");
        assert_eq!(
            execute_create_folder(&root, ".config"),
            OpOutcome::CreatedFolder {
                path: dot_dir.clone()
            }
        );
        assert!(dot_dir.is_dir());

        // Creating the same folder a second time reports a collision without overwriting.
        assert!(matches!(
            execute_create_folder(&root, "assets"),
            OpOutcome::Error(msg) if msg.contains("already exists")
        ));

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn copy_entry_recursive_uses_cloner_for_same_device_files_and_preserves_read_only_dirs() {
        let root = temp_dir("clone-dispatch");
        let src_dir = root.join("src");
        let ro_sub = src_dir.join("readonly");
        fs::create_dir_all(&ro_sub).expect("create readonly dir");
        fs::write(src_dir.join("a.txt"), b"alpha").expect("write a");
        fs::write(ro_sub.join("b.txt"), b"beta").expect("write b");
        std::os::unix::fs::symlink("a.txt", src_dir.join("link.txt")).expect("create symlink");
        fs::set_permissions(&ro_sub, fs::Permissions::from_mode(0o555)).expect("chmod ro dir");

        let dst_dir = root.join("dst");
        let mut ctx = CopyContext::for_destination(&dst_dir);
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

        // Restore write permissions on read-only directories so cleanup succeeds cleanly.
        let _ = fs::set_permissions(&ro_sub, fs::Permissions::from_mode(0o755));
        let _ = fs::set_permissions(dst_dir.join("readonly"), fs::Permissions::from_mode(0o755));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn copy_entry_recursive_disables_cloning_for_remaining_files_after_unsupported() {
        let root = temp_dir("clone-unsupported");
        let src_dir = root.join("src");
        fs::create_dir_all(&src_dir).expect("create src");
        fs::write(src_dir.join("one.txt"), b"111").expect("write one");
        fs::write(src_dir.join("two.txt"), b"222").expect("write two");
        fs::write(src_dir.join("three.txt"), b"333").expect("write three");

        let dst_dir = root.join("dst");
        let mut ctx = CopyContext::for_destination(&dst_dir);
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

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn copy_entry_recursive_falls_back_per_file_on_cross_device_and_skips_mismatched_dev() {
        let root = temp_dir("clone-xdev");
        let src_dir = root.join("src");
        fs::create_dir_all(&src_dir).expect("create src");
        fs::write(src_dir.join("one.txt"), b"one").expect("write one");
        fs::write(src_dir.join("two.txt"), b"two").expect("write two");

        // 1. CrossDevice falls back for that file without permanently disabling clone_supported.
        let dst_xdev = root.join("dst-xdev");
        let mut ctx_xdev = CopyContext::for_destination(&dst_xdev);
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
        let mut ctx_other = CopyContext {
            dst_dev: Some(src_dev.wrapping_add(1)),
            clone_supported: true,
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

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn copy_entry_recursive_propagates_hard_clone_errors_without_falling_back() {
        let root = temp_dir("clone-hard-err");
        let src = root.join("src.txt");
        let dst = root.join("dst.txt");
        fs::write(&src, b"incoming").expect("write src");
        fs::write(&dst, b"existing").expect("write dst");

        let mut ctx = CopyContext::for_destination(&dst);
        let err = copy_entry_recursive_with(&src, &dst, &mut ctx, &mut |_src, _dst| {
            Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "destination already exists",
            ))
        })
        .expect_err("hard AlreadyExists error must propagate");

        assert_eq!(err.kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(
            fs::read(&dst).expect("existing dst preserved"),
            b"existing",
            "fallback fs::copy must NOT overwrite destination after a hard clone error"
        );

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn perform_fresh_transfer_preserves_existing_destination_on_already_exists() {
        let root = temp_dir("fresh-already-exists");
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

        let _ = fs::remove_dir_all(&root);
    }
}
