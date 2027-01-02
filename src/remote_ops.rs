//! Off-UI-thread remote SSH/SFTP file mutations and location-generic cross-pane transfers.
//!
//! Dispatches `(Local, Local)` transfers directly to [`crate::ops`] (preserving APFS
//! `clonefile(2)` and atomic `renamex_np`), while handling remote rename, remote folder creation,
//! recursive permanent remote deletion, Local ↔ Remote upload/download, same-host remote
//! rename/`copy-data`/stream, and cross-host bounded-memory streaming cleanly against
//! [`RemoteFsBackend`].

use std::fs::{self, File};
use std::os::unix::fs::{FileTypeExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, UNIX_EPOCH};

use crate::fs::{DirEntry, entry_display_name};
use crate::location::{Location, RemotePath, is_safe_entry_name};
use crate::ops::{
    self, ConflictInfo, ConflictResolution, OpOutcome, TransferControl, TransferError,
    TransferKind, TransferProgress,
};
use crate::ssh::session::{RemoteFsBackend, RemoteFsError, RemoteStatKind};
use crate::ssh::sftp::{SftpAttrs, SftpError};
use crate::zip_extract;
use crate::zip_fs::ZipIndexCache;

static REMOTE_STAGE_COUNTER: AtomicU64 = AtomicU64::new(1);

/// Computes a unique macOS Finder-style default new-folder name (`"untitled folder"`,
/// `"untitled folder 2"`, ...) from an already-loaded remote directory listing without extra
/// SFTP round trips on the UI thread.
#[must_use]
pub fn default_new_remote_folder_name(entries: &[DirEntry]) -> String {
    const BASE: &str = "untitled folder";
    if !remote_name_exists_in_listing(entries, BASE) {
        return BASE.to_owned();
    }
    for counter in 2u32.. {
        let candidate = format!("{BASE} {counter}");
        if !remote_name_exists_in_listing(entries, &candidate) {
            return candidate;
        }
    }
    format!("{BASE} copy")
}

/// Returns `true` when an entry with exact name `name` is present in `entries`.
#[must_use]
pub fn remote_name_exists_in_listing(entries: &[DirEntry], name: &str) -> bool {
    entries.iter().any(|entry| entry.name == name)
}

/// Executes an off-thread remote in-place rename (`F2`) with pre-flight `LSTAT` collision check.
#[must_use]
pub fn execute_remote_rename(
    backend: &dyn RemoteFsBackend,
    old: &RemotePath,
    new_name: &str,
) -> OpOutcome {
    let trimmed = match ops::validate_entry_name(new_name) {
        Ok(name) => name,
        Err(msg) => return OpOutcome::Error(msg),
    };

    let (Some(parent), Some(current_name)) = (old.parent(), old.file_name()) else {
        return OpOutcome::Error("Cannot rename remote filesystem root".to_owned());
    };
    if current_name == trimmed {
        return OpOutcome::NoOp("Name unchanged".to_owned());
    }

    let new_path = parent.join(trimmed);
    match backend.lstat(&new_path) {
        Ok(Some(_)) => return OpOutcome::Error(format!("\"{trimmed}\" already exists")),
        Ok(None) => {}
        Err(err) => return OpOutcome::Error(err),
    }

    match backend.rename(old, &new_path, false) {
        Ok(()) => OpOutcome::Renamed {
            old_path: Location::Ssh(old.clone()),
            new_path: Location::Ssh(new_path),
        },
        Err(err) => OpOutcome::Error(format!(
            "Could not rename \"{}\": {err}",
            old.display_name()
        )),
    }
}

/// Executes an off-thread remote folder creation (`F7` / `⇧⌘N`) with pre-flight `LSTAT` check.
#[must_use]
pub fn execute_remote_create_folder(
    backend: &dyn RemoteFsBackend,
    parent: &RemotePath,
    raw_name: &str,
) -> OpOutcome {
    let trimmed = match ops::validate_entry_name(raw_name) {
        Ok(name) => name,
        Err(msg) => return OpOutcome::Error(msg),
    };

    let target = parent.join(trimmed);
    match backend.lstat(&target) {
        Ok(Some(_)) => return OpOutcome::Error(format!("\"{trimmed}\" already exists")),
        Ok(None) => {}
        Err(err) => return OpOutcome::Error(err),
    }

    match backend.mkdir(&target, Some(0o755)) {
        Ok(()) => OpOutcome::CreatedFolder {
            path: Location::Ssh(target),
        },
        Err(err) => OpOutcome::Error(format!("Could not create \"{trimmed}\": {err}")),
    }
}

/// Executes an off-thread remote empty file creation (`⌥⌘N` / `⇧F4`) with pre-flight `LSTAT`
/// check and exclusive zero-byte SFTP upload (`SSH_FXF_CREAT | SSH_FXF_EXCL`).
#[must_use]
pub fn execute_remote_create_file(
    backend: &dyn RemoteFsBackend,
    parent: &RemotePath,
    raw_name: &str,
) -> OpOutcome {
    let trimmed = match ops::validate_entry_name(raw_name) {
        Ok(name) => name,
        Err(msg) => return OpOutcome::Error(msg),
    };

    let target = parent.join(trimmed);
    match backend.lstat(&target) {
        Ok(Some(_)) => return OpOutcome::Error(format!("\"{trimmed}\" already exists")),
        Ok(None) => {}
        Err(err) => return OpOutcome::Error(err),
    }

    let mut empty = std::io::empty();
    let attrs = SftpAttrs {
        size: None,
        permissions: Some(0o644),
        mtime: None,
    };
    match backend.upload_reader(&mut empty, &target, attrs, &|| false, &mut |_| {}) {
        Ok(_) => OpOutcome::CreatedFile {
            path: Location::Ssh(target),
        },
        Err(RemoteFsError::Cancelled) => OpOutcome::Cancelled,
        Err(RemoteFsError::Message(err)) => {
            OpOutcome::Error(format!("Could not create \"{trimmed}\": {err}"))
        }
    }
}

/// Permanently deletes one or more remote files, symlinks, or non-empty directories off the UI
/// thread with post-order traversal, non-dereferencing symlink deletion, live item progress, and
/// cooperative `Escape` cancellation.
#[must_use]
pub fn delete_remote_entries_with_progress<F>(
    backend: &dyn RemoteFsBackend,
    targets: &[RemotePath],
    control: &TransferControl,
    mut on_progress: F,
) -> OpOutcome
where
    F: FnMut(&TransferProgress),
{
    if targets.is_empty() {
        return OpOutcome::NoOp("No item selected".to_owned());
    }
    if control.is_cancelled() {
        return OpOutcome::Cancelled;
    }

    let mut progress = TransferProgress {
        bytes_done: 0,
        bytes_total: None,
        files_done: 0,
        current_entry_name: Some(targets[0].display_name().to_owned()),
    };
    on_progress(&progress);

    if targets.len() == 1 {
        return match delete_remote_tree(
            backend,
            &targets[0],
            control,
            &mut progress,
            &mut on_progress,
        ) {
            Ok(()) => OpOutcome::DeletedRemote {
                path: targets[0].clone(),
            },
            Err(RemoteFsError::Cancelled) => OpOutcome::Cancelled,
            Err(RemoteFsError::Message(err)) => OpOutcome::Error(format!(
                "Could not delete \"{}\": {err}",
                targets[0].display_name()
            )),
        };
    }

    let mut deleted = Vec::with_capacity(targets.len());
    let mut errors = Vec::new();
    for target in targets {
        if control.is_cancelled() {
            return OpOutcome::Cancelled;
        }
        match delete_remote_tree(backend, target, control, &mut progress, &mut on_progress) {
            Ok(()) => deleted.push(target.clone()),
            Err(RemoteFsError::Cancelled) => return OpOutcome::Cancelled,
            Err(RemoteFsError::Message(err)) => {
                errors.push(format!(
                    "Could not delete \"{}\": {err}",
                    target.display_name()
                ));
            }
        }
    }

    OpOutcome::DeletedRemoteBatch { deleted, errors }
}

fn delete_remote_tree(
    backend: &dyn RemoteFsBackend,
    root: &RemotePath,
    control: &TransferControl,
    progress: &mut TransferProgress,
    on_progress: &mut dyn FnMut(&TransferProgress),
) -> Result<(), RemoteFsError> {
    if control.is_cancelled() {
        return Err(RemoteFsError::Cancelled);
    }
    if root.path == "/" {
        return Err(RemoteFsError::Message(
            "Cannot delete remote filesystem root".to_owned(),
        ));
    }

    let Some(attrs) = backend.lstat(root).map_err(RemoteFsError::Message)? else {
        return Err(RemoteFsError::Message("not found".to_owned()));
    };

    // Never follow symlinks: remove the link entry itself directly.
    if attrs.is_symlink() || !attrs.is_dir() {
        backend.remove_file(root).map_err(RemoteFsError::Message)?;
        progress.files_done = progress.files_done.saturating_add(1);
        progress.current_entry_name = Some(root.display_name().to_owned());
        on_progress(progress);
        return Ok(());
    }

    // Iterative post-order traversal: remove children before `rmdir` on parent.
    let mut stack: Vec<(RemotePath, bool)> = vec![(root.clone(), false)];
    while let Some((dir, visited)) = stack.pop() {
        if control.is_cancelled() {
            return Err(RemoteFsError::Cancelled);
        }
        if visited {
            backend.rmdir(&dir).map_err(RemoteFsError::Message)?;
            progress.files_done = progress.files_done.saturating_add(1);
            progress.current_entry_name = Some(dir.display_name().to_owned());
            on_progress(progress);
            continue;
        }

        stack.push((dir.clone(), true));
        let entries = backend.read_dir_raw(&dir, &|| control.is_cancelled())?;
        for raw in entries {
            if control.is_cancelled() {
                return Err(RemoteFsError::Cancelled);
            }
            if raw.filename == "." || raw.filename == ".." {
                continue;
            }
            if !is_safe_entry_name(&raw.filename) {
                return Err(RemoteFsError::Message(
                    SftpError::invalid_entry_name(&raw.filename).display_message(),
                ));
            }
            let child = dir.join(&raw.filename);
            if !raw.is_symlink() && raw.is_dir() {
                stack.push((child, false));
            } else {
                backend
                    .remove_file(&child)
                    .map_err(RemoteFsError::Message)?;
                progress.files_done = progress.files_done.saturating_add(1);
                progress.current_entry_name = Some(raw.filename);
                on_progress(progress);
            }
        }
    }

    Ok(())
}

/// Best-effort recursive removal of a temporary remote staging or incomplete transfer artifact.
pub(crate) fn remove_remote_tree_best_effort(backend: &dyn RemoteFsBackend, target: &RemotePath) {
    let never_cancel = TransferControl::new();
    let mut dummy_progress = TransferProgress::default();
    let _ = delete_remote_tree(
        backend,
        target,
        &never_cancel,
        &mut dummy_progress,
        &mut |_| {},
    );
}

/// Executes a copy or move transfer across any combination of local, remote SSH, and read-only
/// virtual `.zip` source locations.
#[expect(
    clippy::too_many_arguments,
    reason = "public transfer dispatch boundary across local/remote/zip backends"
)]
#[must_use]
pub fn execute_location_transfer_with_progress<F>(
    backend: &dyn RemoteFsBackend,
    zip_cache: &Mutex<ZipIndexCache>,
    kind: TransferKind,
    src: &Location,
    dst_dir: &Location,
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

    match (src, dst_dir) {
        (Location::Local(src_path), Location::Local(dst_path)) => {
            ops::execute_transfer_with_progress(
                kind,
                src_path,
                dst_path,
                resolution,
                control,
                on_progress,
            )
        }
        (Location::Local(src_path), Location::Ssh(dst_remote_dir)) => execute_upload(
            backend,
            kind,
            src_path,
            dst_remote_dir,
            resolution,
            control,
            &mut on_progress,
        ),
        (Location::Ssh(src_remote), Location::Local(dst_local_dir)) => execute_download(
            backend,
            kind,
            src_remote,
            dst_local_dir,
            resolution,
            control,
            &mut on_progress,
        ),
        (Location::Ssh(src_remote), Location::Ssh(dst_remote_dir)) => execute_remote_to_remote(
            backend,
            kind,
            src_remote,
            dst_remote_dir,
            resolution,
            control,
            &mut on_progress,
        ),
        (Location::Zip(zip_src), Location::Local(dst_local_dir)) if kind == TransferKind::Copy => {
            zip_extract::extract_zip_to_local(
                zip_cache,
                zip_src,
                dst_local_dir,
                resolution,
                control,
                &mut on_progress,
            )
        }
        (Location::Zip(zip_src), Location::Ssh(dst_remote_dir)) if kind == TransferKind::Copy => {
            zip_extract::extract_zip_to_remote(
                backend,
                zip_cache,
                zip_src,
                dst_remote_dir,
                resolution,
                control,
                &mut on_progress,
            )
        }
        (Location::Zip(_), _) | (_, Location::Zip(_)) => {
            OpOutcome::Error("ZIP archives are read-only".to_owned())
        }
    }
}

fn execute_upload(
    backend: &dyn RemoteFsBackend,
    kind: TransferKind,
    src: &Path,
    dst_dir: &RemotePath,
    resolution: Option<ConflictResolution>,
    control: &TransferControl,
    on_progress: &mut dyn FnMut(&TransferProgress),
) -> OpOutcome {
    let src_meta = match fs::symlink_metadata(src) {
        Ok(meta) => meta,
        Err(err) => {
            return OpOutcome::Error(format!(
                "Cannot {} {}: {}",
                kind.infinitive(),
                entry_display_name(src),
                ops::concise_io_error(&err)
            ));
        }
    };
    if is_local_special_file(&src_meta) {
        return OpOutcome::Error(format!(
            "Cannot {} special file \"{}\"",
            kind.infinitive(),
            entry_display_name(src)
        ));
    }

    let Some(target_name) = src.file_name().map(|n| n.to_string_lossy().into_owned()) else {
        return OpOutcome::Error(format!("Cannot {} filesystem root", kind.infinitive()));
    };

    if let Err(err) = ensure_remote_dir_exists(backend, dst_dir) {
        return OpOutcome::Error(err);
    }

    let target = dst_dir.join(&target_name);
    let existing = match backend.lstat(&target) {
        Ok(attrs) => attrs,
        Err(err) => return OpOutcome::Error(err),
    };

    let (final_dst, overwritten) = match (existing, resolution) {
        (None, _) => (target, false),
        (Some(_), None) => {
            return OpOutcome::Conflict(ConflictInfo {
                kind,
                src: Location::Local(src.to_path_buf()),
                dst_dir: Location::Ssh(dst_dir.clone()),
                target_name,
                allow_overwrite: true,
            });
        }
        (Some(_), Some(ConflictResolution::KeepBoth)) => {
            let is_dir = !src_meta.file_type().is_symlink() && src_meta.is_dir();
            match unique_remote_sibling(backend, dst_dir, &target_name, is_dir, control) {
                Ok(sibling) => (sibling, false),
                Err(err) => return map_transfer_error(kind, &target_name, err),
            }
        }
        (Some(_), Some(ConflictResolution::Overwrite)) => (target, true),
    };

    // Bounded local pre-scan yields determinate percentage progress for uploads.
    let bytes_total = match ops::prescan_total_bytes(src, control) {
        Ok(total) => total,
        Err(TransferError::Cancelled) => return OpOutcome::Cancelled,
        Err(TransferError::Io(err) | TransferError::DestinationAlreadyExists(err)) => {
            return OpOutcome::Error(format!(
                "Cannot {} {}: {}",
                kind.infinitive(),
                entry_display_name(src),
                ops::concise_io_error(&err)
            ));
        }
    };

    let mut progress = TransferProgress {
        bytes_done: 0,
        bytes_total,
        files_done: 0,
        current_entry_name: Some(target_name.clone()),
    };
    on_progress(&progress);

    let stage_is_dir = !src_meta.file_type().is_symlink() && src_meta.is_dir();
    let upload_res = run_remote_staged_or_fresh(
        backend,
        dst_dir,
        &final_dst,
        &target_name,
        overwritten,
        stage_is_dir,
        control,
        |target_dst, created_root| {
            upload_entry_iterative(
                backend,
                src,
                target_dst,
                control,
                &mut progress,
                on_progress,
                created_root,
            )
        },
    );

    if let Err(err) = upload_res {
        return map_transfer_error(kind, &target_name, err);
    }

    if kind == TransferKind::Move {
        if control.is_cancelled() {
            if !overwritten {
                remove_remote_tree_best_effort(backend, &final_dst);
            }
            return OpOutcome::Cancelled;
        }
        if let Err(err) = ops::remove_partial_entry(src) {
            return OpOutcome::Error(format!(
                "Uploaded \"{target_name}\" but could not remove local source: {}",
                ops::concise_io_error(&err)
            ));
        }
    }

    OpOutcome::Transferred {
        kind,
        src: Location::Local(src.to_path_buf()),
        dst: Location::Ssh(final_dst),
        overwritten,
    }
}

/// Runs a remote transfer either into a fresh temporary staging path (followed by atomic/backup
/// swap on `overwritten == true`) or directly into `final_dst` (`overwritten == false`).
///
/// Tracks `created_root` so failed fresh transfers only clean up `final_dst` if this operation
/// actually created it, never deleting a pre-existing entry on TOCTOU `AlreadyExists` collisions.
#[expect(
    clippy::too_many_arguments,
    reason = "shared staging harness parameterized by remote destination and transfer closure"
)]
pub(crate) fn run_remote_staged_or_fresh<E, F>(
    backend: &dyn RemoteFsBackend,
    dst_dir: &RemotePath,
    final_dst: &RemotePath,
    target_name: &str,
    overwritten: bool,
    stage_is_dir: bool,
    control: &TransferControl,
    mut run: F,
) -> Result<(), E>
where
    E: From<RemoteFsError>,
    F: FnMut(&RemotePath, &mut bool) -> Result<(), E>,
{
    let mut created_root = false;
    if overwritten {
        let stage = make_remote_stage_path(dst_dir, target_name);
        let stage_res = run(&stage, &mut created_root);
        match stage_res {
            Ok(()) if control.is_cancelled() => {
                if created_root {
                    remove_remote_tree_best_effort(backend, &stage);
                }
                Err(RemoteFsError::Cancelled.into())
            }
            Ok(()) => swap_remote_stage_into_target(backend, &stage, final_dst, stage_is_dir)
                .inspect_err(|_| remove_remote_tree_best_effort(backend, &stage))
                .map_err(|msg| RemoteFsError::Message(msg).into()),
            Err(err) => {
                if created_root {
                    remove_remote_tree_best_effort(backend, &stage);
                }
                Err(err)
            }
        }
    } else {
        let res = run(final_dst, &mut created_root);
        if res.is_err() && created_root {
            remove_remote_tree_best_effort(backend, final_dst);
        }
        res
    }
}

fn upload_entry_iterative(
    backend: &dyn RemoteFsBackend,
    local_root: &Path,
    remote_root: &RemotePath,
    control: &TransferControl,
    progress: &mut TransferProgress,
    on_progress: &mut dyn FnMut(&TransferProgress),
    created_root: &mut bool,
) -> Result<(), RemoteFsError> {
    enum UploadTask {
        Visit {
            local_src: PathBuf,
            remote_dst: RemotePath,
            is_top_level: bool,
        },
        FinishDir {
            remote_dst: RemotePath,
            attrs: SftpAttrs,
        },
    }

    let mut stack = vec![UploadTask::Visit {
        local_src: local_root.to_path_buf(),
        remote_dst: remote_root.clone(),
        is_top_level: true,
    }];

    while let Some(task) = stack.pop() {
        if control.is_cancelled() {
            return Err(RemoteFsError::Cancelled);
        }
        match task {
            UploadTask::FinishDir { remote_dst, attrs } => {
                backend
                    .setstat_best_effort(&remote_dst, attrs)
                    .map_err(RemoteFsError::Message)?;
            }
            UploadTask::Visit {
                local_src,
                remote_dst,
                is_top_level,
            } => {
                let meta = fs::symlink_metadata(&local_src)
                    .map_err(|err| RemoteFsError::Message(ops::concise_io_error(&err)))?;
                let file_type = meta.file_type();

                if file_type.is_symlink() {
                    let link_target = fs::read_link(&local_src)
                        .map_err(|err| RemoteFsError::Message(ops::concise_io_error(&err)))?;
                    let target_str = link_target.to_string_lossy();
                    backend
                        .symlink(&target_str, &remote_dst)
                        .map_err(RemoteFsError::Message)?;
                    if is_top_level {
                        *created_root = true;
                    }
                    progress.files_done = progress.files_done.saturating_add(1);
                    progress.current_entry_name = Some(entry_display_name(&local_src));
                    on_progress(progress);
                } else if is_local_special_file(&meta) {
                    return Err(RemoteFsError::Message(format!(
                        "cannot copy special file \"{}\"",
                        entry_display_name(&local_src)
                    )));
                } else if file_type.is_dir() {
                    let orig_mode = meta.permissions().mode() & 0o7777;
                    backend
                        .mkdir(&remote_dst, Some(orig_mode | 0o700))
                        .map_err(RemoteFsError::Message)?;
                    if is_top_level {
                        *created_root = true;
                    }
                    let dir_attrs = local_meta_to_sftp_attrs(&meta);
                    stack.push(UploadTask::FinishDir {
                        remote_dst: remote_dst.clone(),
                        attrs: dir_attrs,
                    });
                    let entries = fs::read_dir(&local_src)
                        .map_err(|err| RemoteFsError::Message(ops::concise_io_error(&err)))?;
                    let mut children = Vec::new();
                    for entry_res in entries {
                        if control.is_cancelled() {
                            return Err(RemoteFsError::Cancelled);
                        }
                        let entry = entry_res
                            .map_err(|err| RemoteFsError::Message(ops::concise_io_error(&err)))?;
                        let child_name = entry.file_name().to_string_lossy().into_owned();
                        children.push((entry.path(), remote_dst.join(&child_name)));
                    }
                    for (child_src, child_dst) in children.into_iter().rev() {
                        stack.push(UploadTask::Visit {
                            local_src: child_src,
                            remote_dst: child_dst,
                            is_top_level: false,
                        });
                    }
                } else {
                    let entry_name = entry_display_name(&local_src);
                    progress.current_entry_name = Some(entry_name);
                    let attrs = local_meta_to_sftp_attrs(&meta);
                    let mut wrote_any = false;
                    let mut chunk_cb = |delta: u64| {
                        wrote_any = true;
                        progress.bytes_done = progress.bytes_done.saturating_add(delta);
                        on_progress(progress);
                    };
                    let res = backend.upload_file(
                        &local_src,
                        &remote_dst,
                        attrs,
                        &|| control.is_cancelled(),
                        &mut chunk_cb,
                    );
                    if is_top_level && (res.is_ok() || wrote_any) {
                        *created_root = true;
                    }
                    res?;
                    progress.files_done = progress.files_done.saturating_add(1);
                    on_progress(progress);
                }
            }
        }
    }

    Ok(())
}

fn execute_download(
    backend: &dyn RemoteFsBackend,
    kind: TransferKind,
    src: &RemotePath,
    dst_dir: &Path,
    resolution: Option<ConflictResolution>,
    control: &TransferControl,
    on_progress: &mut dyn FnMut(&TransferProgress),
) -> OpOutcome {
    let Some(target_name) = src.file_name().map(str::to_owned) else {
        return OpOutcome::Error(format!(
            "Cannot {} remote filesystem root",
            kind.infinitive()
        ));
    };

    let src_attrs = match backend.lstat(src) {
        Ok(Some(attrs)) => attrs,
        Ok(None) => {
            return OpOutcome::Error(format!(
                "Cannot {} \"{target_name}\": not found",
                kind.infinitive()
            ));
        }
        Err(err) => return OpOutcome::Error(err),
    };
    if src_attrs.is_special_file() {
        return OpOutcome::Error(format!(
            "Cannot {} special file \"{target_name}\"",
            kind.infinitive()
        ));
    }

    match fs::metadata(dst_dir) {
        Ok(meta) if meta.is_dir() => {}
        Ok(_) => {
            return OpOutcome::Error(format!(
                "Destination is not a directory: {}",
                dst_dir.display()
            ));
        }
        Err(err) => {
            return OpOutcome::Error(format!(
                "Destination unavailable: {}",
                ops::concise_io_error(&err)
            ));
        }
    }

    let target = dst_dir.join(&target_name);
    let exists_locally = fs::symlink_metadata(&target).is_ok();
    let is_dir = !src_attrs.is_symlink() && src_attrs.is_dir();

    let (final_dst, overwritten) = match (exists_locally, resolution) {
        (false, _) => (target, false),
        (true, None) => {
            return OpOutcome::Conflict(ConflictInfo {
                kind,
                src: Location::Ssh(src.clone()),
                dst_dir: Location::Local(dst_dir.to_path_buf()),
                target_name,
                allow_overwrite: true,
            });
        }
        (true, Some(ConflictResolution::KeepBoth)) => (
            ops::unique_sibling_path(dst_dir, &target_name, is_dir),
            false,
        ),
        (true, Some(ConflictResolution::Overwrite)) => (target, true),
    };

    // Exact `%` progress for single remote regular file; stream immediately without recursive
    // pre-scan for remote directories.
    let bytes_total = if !src_attrs.is_symlink() && !src_attrs.is_dir() {
        src_attrs.size
    } else {
        None
    };
    let mut progress = TransferProgress {
        bytes_done: 0,
        bytes_total,
        files_done: 0,
        current_entry_name: Some(target_name.clone()),
    };
    on_progress(&progress);

    let mut created_root = false;
    let download_res = if overwritten {
        let mut stage = ops::TempPathGuard::new(ops::unique_temp_path(dst_dir, ".zeropane-stage"));
        let backup = ops::unique_temp_path(dst_dir, ".zeropane-backup");
        match download_entry_iterative(
            backend,
            src,
            RemoteNodeKind::from_attrs(src_attrs),
            src_attrs,
            stage.path(),
            control,
            &mut progress,
            on_progress,
            &mut created_root,
        ) {
            Ok(()) if control.is_cancelled() => Err(RemoteFsError::Cancelled),
            Ok(()) => ops::replace_with_backup(&final_dst, &backup, || {
                fs::rename(stage.path(), &final_dst)
            })
            .inspect(|()| stage.disarm())
            .map_err(|err| RemoteFsError::Message(ops::concise_io_error(&err))),
            Err(err) => Err(err),
        }
    } else {
        let res = download_entry_iterative(
            backend,
            src,
            RemoteNodeKind::from_attrs(src_attrs),
            src_attrs,
            &final_dst,
            control,
            &mut progress,
            on_progress,
            &mut created_root,
        );
        if res.is_err() && created_root {
            let _ = ops::remove_partial_entry(&final_dst);
        }
        res
    };

    if let Err(err) = download_res {
        return map_transfer_error(kind, &target_name, err);
    }

    if kind == TransferKind::Move {
        if control.is_cancelled() {
            if !overwritten {
                let _ = ops::remove_partial_entry(&final_dst);
            }
            return OpOutcome::Cancelled;
        }
        let mut del_progress = TransferProgress::default();
        if let Err(err) = delete_remote_tree(backend, src, control, &mut del_progress, &mut |_| {})
        {
            return match err {
                RemoteFsError::Cancelled => OpOutcome::Cancelled,
                RemoteFsError::Message(msg) => OpOutcome::Error(format!(
                    "Downloaded \"{target_name}\" but could not remove remote source: {msg}"
                )),
            };
        }
    }

    OpOutcome::Transferred {
        kind,
        src: Location::Ssh(src.clone()),
        dst: Location::Local(final_dst),
        overwritten,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RemoteNodeKind {
    Symlink,
    Special,
    Directory,
    File,
}

impl RemoteNodeKind {
    const fn from_attrs(attrs: SftpAttrs) -> Self {
        if attrs.is_symlink() {
            Self::Symlink
        } else if attrs.is_special_file() {
            Self::Special
        } else if attrs.is_dir() {
            Self::Directory
        } else {
            Self::File
        }
    }

    fn from_raw_entry(raw: &crate::ssh::sftp::SftpRawEntry) -> Self {
        if raw.is_symlink() {
            Self::Symlink
        } else if raw.attrs.is_special_file() {
            Self::Special
        } else if raw.is_dir() {
            Self::Directory
        } else {
            Self::File
        }
    }
}

#[expect(
    clippy::too_many_arguments,
    reason = "iterative remote-to-local walker mirrors transfer progress context"
)]
fn download_entry_iterative(
    backend: &dyn RemoteFsBackend,
    remote_root: &RemotePath,
    root_kind: RemoteNodeKind,
    root_attrs: SftpAttrs,
    local_root: &Path,
    control: &TransferControl,
    progress: &mut TransferProgress,
    on_progress: &mut dyn FnMut(&TransferProgress),
    created_root: &mut bool,
) -> Result<(), RemoteFsError> {
    enum DownloadTask {
        Visit {
            remote_src: RemotePath,
            kind: RemoteNodeKind,
            attrs: SftpAttrs,
            local_dst: PathBuf,
            is_top_level: bool,
        },
        FinishDir {
            local_dst: PathBuf,
            attrs: SftpAttrs,
        },
    }

    let mut stack = vec![DownloadTask::Visit {
        remote_src: remote_root.clone(),
        kind: root_kind,
        attrs: root_attrs,
        local_dst: local_root.to_path_buf(),
        is_top_level: true,
    }];

    while let Some(task) = stack.pop() {
        if control.is_cancelled() {
            return Err(RemoteFsError::Cancelled);
        }
        match task {
            DownloadTask::FinishDir { local_dst, attrs } => {
                apply_local_attrs_best_effort(&local_dst, attrs, true);
            }
            DownloadTask::Visit {
                remote_src,
                kind,
                attrs,
                local_dst,
                is_top_level,
            } => match kind {
                RemoteNodeKind::Symlink => {
                    let link_target = backend
                        .readlink(&remote_src)
                        .map_err(RemoteFsError::Message)?;
                    std::os::unix::fs::symlink(&link_target, &local_dst)
                        .map_err(|err| RemoteFsError::Message(ops::concise_io_error(&err)))?;
                    if is_top_level {
                        *created_root = true;
                    }
                    progress.files_done = progress.files_done.saturating_add(1);
                    progress.current_entry_name = Some(remote_src.display_name().to_owned());
                    on_progress(progress);
                }
                RemoteNodeKind::Special => {
                    return Err(RemoteFsError::Message(format!(
                        "cannot copy special file \"{}\"",
                        remote_src.display_name()
                    )));
                }
                RemoteNodeKind::Directory => {
                    fs::create_dir(&local_dst)
                        .map_err(|err| RemoteFsError::Message(ops::concise_io_error(&err)))?;
                    if is_top_level {
                        *created_root = true;
                    }
                    stack.push(DownloadTask::FinishDir {
                        local_dst: local_dst.clone(),
                        attrs,
                    });
                    let entries = backend.read_dir_raw(&remote_src, &|| control.is_cancelled())?;
                    for raw in entries.into_iter().rev() {
                        if control.is_cancelled() {
                            return Err(RemoteFsError::Cancelled);
                        }
                        if raw.filename == "." || raw.filename == ".." {
                            continue;
                        }
                        if !is_safe_entry_name(&raw.filename) {
                            return Err(RemoteFsError::Message(
                                SftpError::invalid_entry_name(&raw.filename).display_message(),
                            ));
                        }
                        let child_kind = RemoteNodeKind::from_raw_entry(&raw);
                        let child_src = remote_src.join(&raw.filename);
                        let child_dst = local_dst.join(&raw.filename);
                        stack.push(DownloadTask::Visit {
                            remote_src: child_src,
                            kind: child_kind,
                            attrs: raw.attrs,
                            local_dst: child_dst,
                            is_top_level: false,
                        });
                    }
                }
                RemoteNodeKind::File => {
                    progress.current_entry_name = Some(remote_src.display_name().to_owned());
                    let mut wrote_any = false;
                    let mut chunk_cb = |delta: u64| {
                        wrote_any = true;
                        progress.bytes_done = progress.bytes_done.saturating_add(delta);
                        on_progress(progress);
                    };
                    let res = backend.download_file(
                        &remote_src,
                        &local_dst,
                        attrs.size,
                        attrs.mtime,
                        &|| control.is_cancelled(),
                        &mut chunk_cb,
                    );
                    if is_top_level && (res.is_ok() || wrote_any) {
                        *created_root = true;
                    } else if is_top_level
                        && let Err(RemoteFsError::Message(ref msg)) = res
                        && !msg.starts_with("Failed to create ")
                    {
                        // File was created exclusively by `download_file` before the read failed.
                        *created_root = true;
                    }
                    res?;
                    apply_local_attrs_best_effort(&local_dst, attrs, false);
                    progress.files_done = progress.files_done.saturating_add(1);
                    on_progress(progress);
                }
            },
        }
    }

    Ok(())
}

fn execute_remote_to_remote(
    backend: &dyn RemoteFsBackend,
    kind: TransferKind,
    src: &RemotePath,
    dst_dir: &RemotePath,
    resolution: Option<ConflictResolution>,
    control: &TransferControl,
    on_progress: &mut dyn FnMut(&TransferProgress),
) -> OpOutcome {
    let Some(target_name) = src.file_name().map(str::to_owned) else {
        return OpOutcome::Error(format!(
            "Cannot {} remote filesystem root",
            kind.infinitive()
        ));
    };

    let src_attrs = match backend.lstat(src) {
        Ok(Some(attrs)) => attrs,
        Ok(None) => {
            return OpOutcome::Error(format!(
                "Cannot {} \"{target_name}\": not found",
                kind.infinitive()
            ));
        }
        Err(err) => return OpOutcome::Error(err),
    };
    if src_attrs.is_special_file() {
        return OpOutcome::Error(format!(
            "Cannot {} special file \"{target_name}\"",
            kind.infinitive()
        ));
    }

    if let Err(err) = ensure_remote_dir_exists(backend, dst_dir) {
        return OpOutcome::Error(err);
    }

    let same_host = src.target == dst_dir.target;
    let src_is_dir = !src_attrs.is_symlink() && src_attrs.is_dir();

    // Refuse moving or copying a directory into itself or any of its descendants on the same host.
    if same_host && src_is_dir && dst_dir.is_same_or_descendant_of(src) {
        return OpOutcome::Error(format!(
            "Cannot {} \"{target_name}\" into itself",
            kind.infinitive()
        ));
    }

    // Same-host, same-parent directory handling.
    let same_dir = same_host && src.parent().as_ref() == Some(dst_dir);
    if same_dir {
        match kind {
            TransferKind::Move => {
                return OpOutcome::NoOp(format!("\"{target_name}\" is already in this folder"));
            }
            TransferKind::Copy => match resolution {
                None => {
                    return OpOutcome::Conflict(ConflictInfo {
                        kind,
                        src: Location::Ssh(src.clone()),
                        dst_dir: Location::Ssh(dst_dir.clone()),
                        target_name,
                        allow_overwrite: false,
                    });
                }
                Some(ConflictResolution::Overwrite) => {
                    return OpOutcome::Error(format!(
                        "Cannot overwrite \"{target_name}\" with itself"
                    ));
                }
                Some(ConflictResolution::KeepBoth) => {}
            },
        }
    }

    let target = dst_dir.join(&target_name);
    let existing = if same_dir {
        Some(src_attrs)
    } else {
        match backend.lstat(&target) {
            Ok(attrs) => attrs,
            Err(err) => return OpOutcome::Error(err),
        }
    };

    let (final_dst, overwritten) = match (existing, resolution) {
        (None, _) => (target, false),
        (Some(_), None) => {
            return OpOutcome::Conflict(ConflictInfo {
                kind,
                src: Location::Ssh(src.clone()),
                dst_dir: Location::Ssh(dst_dir.clone()),
                target_name,
                allow_overwrite: !same_dir,
            });
        }
        (Some(_), Some(ConflictResolution::KeepBoth)) => {
            match unique_remote_sibling(backend, dst_dir, &target_name, src_is_dir, control) {
                Ok(sibling) => (sibling, false),
                Err(err) => return map_transfer_error(kind, &target_name, err),
            }
        }
        (Some(_), Some(ConflictResolution::Overwrite)) => (target, true),
    };

    // Fast path: same-host Move executes server-side via SFTP rename with zero network bytes.
    if same_host && kind == TransferKind::Move {
        let move_res = if overwritten {
            swap_remote_stage_into_target(backend, src, &final_dst, src_is_dir)
        } else {
            backend.rename(src, &final_dst, false)
        };
        return match move_res {
            Ok(()) => OpOutcome::Transferred {
                kind,
                src: Location::Ssh(src.clone()),
                dst: Location::Ssh(final_dst),
                overwritten,
            },
            Err(err) => OpOutcome::Error(format!("Could not move \"{target_name}\": {err}")),
        };
    }

    // Same-host Copy or Cross-host Copy/Move: exact `%` for single regular file, live bytes +
    // file count without recursive pre-scan for directories.
    let bytes_total = if !src_attrs.is_symlink() && !src_attrs.is_dir() {
        src_attrs.size
    } else {
        None
    };
    let mut progress = TransferProgress {
        bytes_done: 0,
        bytes_total,
        files_done: 0,
        current_entry_name: Some(target_name.clone()),
    };
    on_progress(&progress);

    let copy_res = run_remote_staged_or_fresh(
        backend,
        dst_dir,
        &final_dst,
        &target_name,
        overwritten,
        src_is_dir,
        control,
        |target_dst, created_root| {
            copy_remote_entry_iterative(
                backend,
                src,
                RemoteNodeKind::from_attrs(src_attrs),
                src_attrs,
                target_dst,
                same_host,
                control,
                &mut progress,
                on_progress,
                created_root,
            )
        },
    );

    if let Err(err) = copy_res {
        return map_transfer_error(kind, &target_name, err);
    }

    // Cross-host Move removes source on Host A only after Host B copy succeeds 100%.
    if !same_host && kind == TransferKind::Move {
        if control.is_cancelled() {
            if !overwritten {
                remove_remote_tree_best_effort(backend, &final_dst);
            }
            return OpOutcome::Cancelled;
        }
        let mut del_progress = TransferProgress::default();
        if let Err(err) = delete_remote_tree(backend, src, control, &mut del_progress, &mut |_| {})
        {
            return match err {
                RemoteFsError::Cancelled => OpOutcome::Cancelled,
                RemoteFsError::Message(msg) => OpOutcome::Error(format!(
                    "Copied \"{target_name}\" but could not remove source: {msg}"
                )),
            };
        }
    }

    OpOutcome::Transferred {
        kind,
        src: Location::Ssh(src.clone()),
        dst: Location::Ssh(final_dst),
        overwritten,
    }
}

#[expect(
    clippy::too_many_arguments,
    reason = "iterative remote-to-remote walker mirrors transfer progress context"
)]
fn copy_remote_entry_iterative(
    backend: &dyn RemoteFsBackend,
    src_root: &RemotePath,
    root_kind: RemoteNodeKind,
    root_attrs: SftpAttrs,
    dst_root: &RemotePath,
    same_host: bool,
    control: &TransferControl,
    progress: &mut TransferProgress,
    on_progress: &mut dyn FnMut(&TransferProgress),
    created_root: &mut bool,
) -> Result<(), RemoteFsError> {
    enum RemoteCopyTask {
        Visit {
            src: RemotePath,
            kind: RemoteNodeKind,
            attrs: SftpAttrs,
            dst: RemotePath,
            is_top_level: bool,
        },
        FinishDir {
            dst: RemotePath,
            attrs: SftpAttrs,
        },
    }

    let mut stack = vec![RemoteCopyTask::Visit {
        src: src_root.clone(),
        kind: root_kind,
        attrs: root_attrs,
        dst: dst_root.clone(),
        is_top_level: true,
    }];

    while let Some(task) = stack.pop() {
        if control.is_cancelled() {
            return Err(RemoteFsError::Cancelled);
        }
        match task {
            RemoteCopyTask::FinishDir { dst, attrs } => {
                backend
                    .setstat_best_effort(&dst, attrs)
                    .map_err(RemoteFsError::Message)?;
            }
            RemoteCopyTask::Visit {
                src,
                kind,
                attrs,
                dst,
                is_top_level,
            } => match kind {
                RemoteNodeKind::Symlink => {
                    let link_target = backend.readlink(&src).map_err(RemoteFsError::Message)?;
                    backend
                        .symlink(&link_target, &dst)
                        .map_err(RemoteFsError::Message)?;
                    if is_top_level {
                        *created_root = true;
                    }
                    progress.files_done = progress.files_done.saturating_add(1);
                    progress.current_entry_name = Some(src.display_name().to_owned());
                    on_progress(progress);
                }
                RemoteNodeKind::Special => {
                    return Err(RemoteFsError::Message(format!(
                        "cannot copy special file \"{}\"",
                        src.display_name()
                    )));
                }
                RemoteNodeKind::Directory => {
                    let orig_mode = attrs.permissions.map(|m| m & 0o7777);
                    backend
                        .mkdir(&dst, orig_mode.map(|m| m | 0o700))
                        .map_err(RemoteFsError::Message)?;
                    if is_top_level {
                        *created_root = true;
                    }
                    let dir_meta = SftpAttrs {
                        size: None,
                        permissions: orig_mode,
                        mtime: attrs.mtime,
                    };
                    stack.push(RemoteCopyTask::FinishDir {
                        dst: dst.clone(),
                        attrs: dir_meta,
                    });
                    let entries = backend.read_dir_raw(&src, &|| control.is_cancelled())?;
                    for raw in entries.into_iter().rev() {
                        if control.is_cancelled() {
                            return Err(RemoteFsError::Cancelled);
                        }
                        if raw.filename == "." || raw.filename == ".." {
                            continue;
                        }
                        if !is_safe_entry_name(&raw.filename) {
                            return Err(RemoteFsError::Message(
                                SftpError::invalid_entry_name(&raw.filename).display_message(),
                            ));
                        }
                        let child_kind = RemoteNodeKind::from_raw_entry(&raw);
                        let child_src = src.join(&raw.filename);
                        let child_dst = dst.join(&raw.filename);
                        stack.push(RemoteCopyTask::Visit {
                            src: child_src,
                            kind: child_kind,
                            attrs: raw.attrs,
                            dst: child_dst,
                            is_top_level: false,
                        });
                    }
                }
                RemoteNodeKind::File => {
                    progress.current_entry_name = Some(src.display_name().to_owned());
                    let dst_attrs = SftpAttrs {
                        size: None,
                        permissions: attrs.permissions.map(|m| m & 0o7777),
                        mtime: attrs.mtime,
                    };
                    let mut wrote_any = false;
                    let mut chunk_cb = |delta: u64| {
                        wrote_any = true;
                        progress.bytes_done = progress.bytes_done.saturating_add(delta);
                        on_progress(progress);
                    };
                    let res = if same_host {
                        backend.copy_remote_file_same_host(
                            &src,
                            &dst,
                            attrs.size,
                            dst_attrs,
                            &|| control.is_cancelled(),
                            &mut chunk_cb,
                        )
                    } else {
                        backend.copy_remote_file_cross_host(
                            &src,
                            &dst,
                            attrs.size,
                            dst_attrs,
                            &|| control.is_cancelled(),
                            &mut chunk_cb,
                        )
                    };
                    if is_top_level && (res.is_ok() || wrote_any) {
                        *created_root = true;
                    }
                    res?;
                    progress.files_done = progress.files_done.saturating_add(1);
                    on_progress(progress);
                }
            },
        }
    }

    Ok(())
}

/// Replaces an existing remote `target` with `stage` safely.
///
/// Uses atomic `backend.rename(stage, target, true)` (leveraging `posix-rename@openssh.com` when
/// supported) for file/symlink-to-file/symlink replacements, and a rollback-safe backup-swap +
/// recursive backup cleanup whenever either side is a directory.
pub(crate) fn swap_remote_stage_into_target(
    backend: &dyn RemoteFsBackend,
    stage: &RemotePath,
    target: &RemotePath,
    stage_is_dir: bool,
) -> Result<(), String> {
    let existing = backend.lstat(target)?;
    let Some(existing_attrs) = existing else {
        return backend.rename(stage, target, false);
    };
    let target_is_dir = !existing_attrs.is_symlink() && existing_attrs.is_dir();

    if !target_is_dir && !stage_is_dir {
        return backend.rename(stage, target, true);
    }

    let parent = target
        .parent()
        .unwrap_or_else(|| RemotePath::new(target.target.clone(), "/"));
    let backup = make_remote_temp_path(&parent, ".zeropane-backup", target.display_name());
    backend.rename(target, &backup, false)?;
    match backend.rename(stage, target, false) {
        Ok(()) => {
            remove_remote_tree_best_effort(backend, &backup);
            Ok(())
        }
        Err(err) => {
            if matches!(backend.lstat(target), Ok(None)) {
                let _ = backend.rename(&backup, target, false);
            }
            Err(err)
        }
    }
}

pub(crate) fn ensure_remote_dir_exists(
    backend: &dyn RemoteFsBackend,
    dst_dir: &RemotePath,
) -> Result<(), String> {
    match backend.stat_follow(dst_dir)? {
        RemoteStatKind::Directory => Ok(()),
        _ => Err(format!("Destination is not a directory: {}", dst_dir.path)),
    }
}

pub(crate) fn unique_remote_sibling(
    backend: &dyn RemoteFsBackend,
    dst_dir: &RemotePath,
    name: &str,
    is_dir: bool,
    control: &TransferControl,
) -> Result<RemotePath, RemoteFsError> {
    let (stem, suffix) = ops::split_name_for_duplicate(name, is_dir);
    for counter in 2u32..10_000 {
        if control.is_cancelled() {
            return Err(RemoteFsError::Cancelled);
        }
        let candidate = dst_dir.join(&format!("{stem} {counter}{suffix}"));
        if backend
            .lstat(&candidate)
            .map_err(RemoteFsError::Message)?
            .is_none()
        {
            return Ok(candidate);
        }
    }
    Err(RemoteFsError::Message(format!(
        "Could not find a unique destination name for \"{name}\""
    )))
}

pub(crate) fn make_remote_stage_path(dst_dir: &RemotePath, name: &str) -> RemotePath {
    make_remote_temp_path(dst_dir, ".zeropane-stage", name)
}

fn make_remote_temp_path(dst_dir: &RemotePath, prefix: &str, name: &str) -> RemotePath {
    let pid = std::process::id();
    let seq = REMOTE_STAGE_COUNTER.fetch_add(1, Ordering::Relaxed);
    let safe_name: String = name
        .chars()
        .map(|c| if c == '/' || c == '\0' { '_' } else { c })
        .take(48)
        .collect();
    dst_dir.join(&format!("{prefix}-{pid}-{seq}-{safe_name}"))
}

fn is_local_special_file(meta: &fs::Metadata) -> bool {
    let ft = meta.file_type();
    ft.is_fifo() || ft.is_socket() || ft.is_block_device() || ft.is_char_device()
}

fn local_meta_to_sftp_attrs(meta: &fs::Metadata) -> SftpAttrs {
    let mode = meta.permissions().mode() & 0o7777;
    let mtime = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .and_then(|d| u32::try_from(d.as_secs()).ok());
    SftpAttrs {
        size: None,
        permissions: Some(mode),
        mtime,
    }
}

fn apply_local_attrs_best_effort(local_path: &Path, attrs: SftpAttrs, is_dir: bool) {
    // File mtime is applied directly on the open descriptor inside `download_file`; directories
    // receive their mtime after children finish populating, before applying restrictive modes.
    if is_dir
        && let Some(mtime_secs) = attrs.mtime
        && let Ok(dir_file) = File::open(local_path)
    {
        let _ = dir_file.set_modified(UNIX_EPOCH + Duration::from_secs(u64::from(mtime_secs)));
    }
    if let Some(mode) = attrs.permissions {
        // Strip setuid/setgid/sticky bits from untrusted remote servers.
        let perms = fs::Permissions::from_mode(mode & 0o777);
        let _ = fs::set_permissions(local_path, perms);
    }
}

fn map_transfer_error(kind: TransferKind, name: &str, err: RemoteFsError) -> OpOutcome {
    match err {
        RemoteFsError::Cancelled => OpOutcome::Cancelled,
        RemoteFsError::Message(msg) => {
            OpOutcome::Error(format!("Could not {} \"{name}\": {msg}", kind.infinitive()))
        }
    }
}

#[cfg(test)]
pub(crate) mod test_virtual_fs {
    use std::collections::{BTreeMap, HashMap, HashSet};
    use std::fs::OpenOptions;
    use std::io::{Read, Write};
    use std::path::Path;
    use std::sync::{Arc, Mutex};
    use std::time::SystemTime;

    use crate::fs::DirListing;
    use crate::location::{ParsedSshLocation, RemotePath, SshTarget, normalize_posix_path};
    use crate::ssh::session::{RemoteFsBackend, RemoteFsError, RemoteStatKind};
    use crate::ssh::sftp::{SftpAttrs, SftpRawEntry, build_remote_dir_listing};

    #[derive(Clone, Debug)]
    pub(crate) enum VirtualNode {
        Dir {
            mode: u32,
            mtime: Option<u32>,
        },
        File {
            data: Vec<u8>,
            mode: u32,
            mtime: Option<u32>,
        },
        Symlink {
            target: String,
        },
        Fifo,
    }

    impl VirtualNode {
        fn to_attrs(&self) -> SftpAttrs {
            match self {
                Self::Dir { mode, mtime } => SftpAttrs {
                    size: Some(4096),
                    permissions: Some(0o040_000 | (mode & 0o7777)),
                    mtime: *mtime,
                },
                Self::File { data, mode, mtime } => SftpAttrs {
                    size: Some(data.len() as u64),
                    permissions: Some(0o100_000 | (mode & 0o7777)),
                    mtime: *mtime,
                },
                Self::Symlink { target } => SftpAttrs {
                    size: Some(target.len() as u64),
                    permissions: Some(0o120_777),
                    mtime: None,
                },
                Self::Fifo => SftpAttrs {
                    size: Some(0),
                    permissions: Some(0o010_644),
                    mtime: None,
                },
            }
        }
    }

    #[derive(Default)]
    struct HostTree {
        home: String,
        nodes: BTreeMap<String, VirtualNode>,
    }

    impl HostTree {
        fn new(home: &str) -> Self {
            let mut nodes = BTreeMap::new();
            nodes.insert(
                "/".to_owned(),
                VirtualNode::Dir {
                    mode: 0o755,
                    mtime: None,
                },
            );
            let mut tree = Self {
                home: normalize_posix_path(home),
                nodes,
            };
            tree.ensure_dir_all(home);
            tree
        }

        fn ensure_dir_all(&mut self, path: &str) {
            let norm = normalize_posix_path(path);
            let mut cur = String::new();
            for part in norm.split('/').filter(|s| !s.is_empty()) {
                cur.push('/');
                cur.push_str(part);
                self.nodes.entry(cur.clone()).or_insert(VirtualNode::Dir {
                    mode: 0o755,
                    mtime: Some(1_700_000_000),
                });
            }
        }

        fn children_of(&self, dir: &str) -> Vec<(String, VirtualNode)> {
            let norm = normalize_posix_path(dir);
            let prefix = if norm == "/" {
                "/".to_owned()
            } else {
                format!("{norm}/")
            };
            let mut out = Vec::new();
            for (path, node) in &self.nodes {
                if let Some(rest) = path.strip_prefix(&prefix)
                    && !rest.is_empty()
                    && !rest.contains('/')
                {
                    out.push((rest.to_owned(), node.clone()));
                }
            }
            out
        }
    }

    #[derive(Default)]
    struct Inner {
        hosts: HashMap<SshTarget, HostTree>,
        active: HashSet<SshTarget>,
        fail_upload_path_contains: Option<String>,
        fail_download_path_contains: Option<String>,
        fail_copy_path_contains: Option<String>,
        cancel_after_chunks: Option<(usize, Arc<std::sync::atomic::AtomicBool>)>,
        chunks_processed: usize,
        same_host_copy_calls: usize,
        cross_host_copy_calls: usize,
        rename_calls: usize,
        prefix_read_calls: Vec<RemotePath>,
        raw_dir_overrides: HashMap<RemotePath, Vec<SftpRawEntry>>,
        readlink_overrides: HashMap<RemotePath, String>,
    }

    /// Fully functional in-memory multi-host remote filesystem implementing [`RemoteFsBackend`]
    /// for deterministic remote file-operation integration tests without spawning `/usr/bin/ssh`.
    #[derive(Clone, Default)]
    pub(crate) struct VirtualRemoteFs {
        inner: Arc<Mutex<Inner>>,
    }

    impl VirtualRemoteFs {
        pub(crate) fn new() -> Self {
            Self::default()
        }

        pub(crate) fn add_host(&self, target: SshTarget, home: &str) {
            let mut guard = self.inner.lock().expect("lock vfs");
            guard.hosts.insert(target, HostTree::new(home));
        }

        pub(crate) fn put_dir(&self, remote: &RemotePath) {
            let mut guard = self.inner.lock().expect("lock vfs");
            let tree = guard
                .hosts
                .entry(remote.target.clone())
                .or_insert_with(|| HostTree::new("/home/deploy"));
            tree.ensure_dir_all(&remote.path);
        }

        pub(crate) fn put_dir_with_meta(&self, remote: &RemotePath, mode: u32, mtime: Option<u32>) {
            let mut guard = self.inner.lock().expect("lock vfs");
            let tree = guard
                .hosts
                .entry(remote.target.clone())
                .or_insert_with(|| HostTree::new("/home/deploy"));
            if let Some(parent) = remote.parent() {
                tree.ensure_dir_all(&parent.path);
            }
            tree.nodes
                .insert(remote.path.clone(), VirtualNode::Dir { mode, mtime });
        }

        pub(crate) fn put_file(
            &self,
            remote: &RemotePath,
            data: &[u8],
            mode: u32,
            mtime: Option<u32>,
        ) {
            let mut guard = self.inner.lock().expect("lock vfs");
            let tree = guard
                .hosts
                .entry(remote.target.clone())
                .or_insert_with(|| HostTree::new("/home/deploy"));
            if let Some(parent) = remote.parent() {
                tree.ensure_dir_all(&parent.path);
            }
            tree.nodes.insert(
                remote.path.clone(),
                VirtualNode::File {
                    data: data.to_vec(),
                    mode,
                    mtime,
                },
            );
        }

        pub(crate) fn put_symlink(&self, remote: &RemotePath, link_target: &str) {
            let mut guard = self.inner.lock().expect("lock vfs");
            let tree = guard
                .hosts
                .entry(remote.target.clone())
                .or_insert_with(|| HostTree::new("/home/deploy"));
            if let Some(parent) = remote.parent() {
                tree.ensure_dir_all(&parent.path);
            }
            tree.nodes.insert(
                remote.path.clone(),
                VirtualNode::Symlink {
                    target: link_target.to_owned(),
                },
            );
        }

        pub(crate) fn put_fifo(&self, remote: &RemotePath) {
            let mut guard = self.inner.lock().expect("lock vfs");
            let tree = guard
                .hosts
                .entry(remote.target.clone())
                .or_insert_with(|| HostTree::new("/home/deploy"));
            if let Some(parent) = remote.parent() {
                tree.ensure_dir_all(&parent.path);
            }
            tree.nodes.insert(remote.path.clone(), VirtualNode::Fifo);
        }

        pub(crate) fn read_file(&self, remote: &RemotePath) -> Option<Vec<u8>> {
            let guard = self.inner.lock().expect("lock vfs");
            match guard.hosts.get(&remote.target)?.nodes.get(&remote.path)? {
                VirtualNode::File { data, .. } => Some(data.clone()),
                _ => None,
            }
        }

        pub(crate) fn node_exists(&self, remote: &RemotePath) -> bool {
            let guard = self.inner.lock().expect("lock vfs");
            guard
                .hosts
                .get(&remote.target)
                .is_some_and(|tree| tree.nodes.contains_key(&remote.path))
        }

        pub(crate) fn read_symlink(&self, remote: &RemotePath) -> Option<String> {
            let guard = self.inner.lock().expect("lock vfs");
            match guard.hosts.get(&remote.target)?.nodes.get(&remote.path)? {
                VirtualNode::Symlink { target } => Some(target.clone()),
                _ => None,
            }
        }

        pub(crate) fn list_paths(&self, target: &SshTarget) -> Vec<String> {
            let guard = self.inner.lock().expect("lock vfs");
            guard
                .hosts
                .get(target)
                .map(|tree| tree.nodes.keys().cloned().collect())
                .unwrap_or_default()
        }

        pub(crate) fn set_fail_upload_contains(&self, pattern: Option<&str>) {
            self.inner
                .lock()
                .expect("lock vfs")
                .fail_upload_path_contains = pattern.map(str::to_owned);
        }

        pub(crate) fn set_fail_copy_contains(&self, pattern: Option<&str>) {
            self.inner.lock().expect("lock vfs").fail_copy_path_contains =
                pattern.map(str::to_owned);
        }

        pub(crate) fn set_cancel_after_chunks(
            &self,
            limit: usize,
            flag: Arc<std::sync::atomic::AtomicBool>,
        ) {
            let mut guard = self.inner.lock().expect("lock vfs");
            guard.chunks_processed = 0;
            guard.cancel_after_chunks = Some((limit, flag));
        }

        pub(crate) fn same_host_copy_calls(&self) -> usize {
            self.inner.lock().expect("lock vfs").same_host_copy_calls
        }

        pub(crate) fn cross_host_copy_calls(&self) -> usize {
            self.inner.lock().expect("lock vfs").cross_host_copy_calls
        }

        pub(crate) fn rename_calls(&self) -> usize {
            self.inner.lock().expect("lock vfs").rename_calls
        }

        pub(crate) fn prefix_read_calls(&self) -> Vec<RemotePath> {
            self.inner
                .lock()
                .expect("lock vfs")
                .prefix_read_calls
                .clone()
        }

        pub(crate) fn set_raw_dir_override(&self, dir: &RemotePath, entries: Vec<SftpRawEntry>) {
            self.inner
                .lock()
                .expect("lock vfs")
                .raw_dir_overrides
                .insert(dir.clone(), entries);
        }

        pub(crate) fn set_readlink_override(&self, link: &RemotePath, target: &str) {
            self.inner
                .lock()
                .expect("lock vfs")
                .readlink_overrides
                .insert(link.clone(), target.to_owned());
        }
    }

    impl RemoteFsBackend for VirtualRemoteFs {
        fn list_parsed(
            &self,
            parsed: &ParsedSshLocation,
            now: SystemTime,
            is_cancelled: &(dyn Fn() -> bool + Send + Sync),
        ) -> Result<(RemotePath, DirListing), String> {
            let home = {
                let guard = self.inner.lock().expect("lock vfs");
                guard
                    .hosts
                    .get(&parsed.target)
                    .map(|t| t.home.clone())
                    .ok_or_else(|| format!("Unknown host {}", parsed.target.display_label()))?
            };
            let remote = parsed.clone().into_remote_path(&home);
            let listing = self.list_dir(&remote, now, is_cancelled)?;
            Ok((remote, listing))
        }

        fn list_dir(
            &self,
            remote: &RemotePath,
            now: SystemTime,
            is_cancelled: &(dyn Fn() -> bool + Send + Sync),
        ) -> Result<DirListing, String> {
            let raw = self
                .read_dir_raw(remote, is_cancelled)
                .map_err(RemoteFsError::into_message)?;
            Ok(build_remote_dir_listing(remote, raw, false, now))
        }

        fn stat_follow(&self, remote: &RemotePath) -> Result<RemoteStatKind, String> {
            let guard = self.inner.lock().expect("lock vfs");
            let tree = guard
                .hosts
                .get(&remote.target)
                .ok_or_else(|| "Host not found".to_owned())?;
            let mut cur = remote.path.clone();
            for _ in 0..8 {
                match tree.nodes.get(&cur) {
                    Some(VirtualNode::Symlink { target }) => {
                        if target.starts_with('/') {
                            cur = normalize_posix_path(target);
                        } else {
                            let parent = RemotePath::new(remote.target.clone(), &cur)
                                .parent()
                                .map_or_else(|| "/".to_owned(), |p| p.path);
                            cur = crate::location::posix_join(&parent, target);
                        }
                    }
                    Some(node) => return Ok(RemoteStatKind::from_attrs(node.to_attrs())),
                    None => return Err("No such file or directory".to_owned()),
                }
            }
            Err("Too many levels of symbolic links".to_owned())
        }

        fn lstat(&self, remote: &RemotePath) -> Result<Option<SftpAttrs>, String> {
            let guard = self.inner.lock().expect("lock vfs");
            let tree = guard
                .hosts
                .get(&remote.target)
                .ok_or_else(|| "Host not found".to_owned())?;
            Ok(tree.nodes.get(&remote.path).map(VirtualNode::to_attrs))
        }

        fn read_dir_raw(
            &self,
            remote: &RemotePath,
            is_cancelled: &(dyn Fn() -> bool + Send + Sync),
        ) -> Result<Vec<SftpRawEntry>, RemoteFsError> {
            if is_cancelled() {
                return Err(RemoteFsError::Cancelled);
            }
            let mut guard = self.inner.lock().expect("lock vfs");
            guard.active.insert(remote.target.clone());
            if let Some(overridden) = guard.raw_dir_overrides.get(remote) {
                return Ok(overridden.clone());
            }
            let tree = guard
                .hosts
                .get(&remote.target)
                .ok_or_else(|| RemoteFsError::Message("Host not found".to_owned()))?;
            match tree.nodes.get(&remote.path) {
                Some(VirtualNode::Dir { .. }) => {}
                Some(_) => {
                    return Err(RemoteFsError::Message("Not a directory".to_owned()));
                }
                None => {
                    return Err(RemoteFsError::Message(
                        "No such file or directory".to_owned(),
                    ));
                }
            }
            let children = tree.children_of(&remote.path);
            Ok(children
                .into_iter()
                .map(|(name, node)| SftpRawEntry {
                    filename: name,
                    longname: String::new(),
                    attrs: node.to_attrs(),
                })
                .collect())
        }

        fn mkdir(&self, remote: &RemotePath, permissions: Option<u32>) -> Result<(), String> {
            let mut guard = self.inner.lock().expect("lock vfs");
            let tree = guard
                .hosts
                .get_mut(&remote.target)
                .ok_or_else(|| "Host not found".to_owned())?;
            if tree.nodes.contains_key(&remote.path) {
                return Err("File exists".to_owned());
            }
            if let Some(parent) = remote.parent()
                && !matches!(tree.nodes.get(&parent.path), Some(VirtualNode::Dir { .. }))
            {
                return Err("No such parent directory".to_owned());
            }
            tree.nodes.insert(
                remote.path.clone(),
                VirtualNode::Dir {
                    mode: permissions.unwrap_or(0o755) & 0o7777,
                    mtime: Some(1_700_000_000),
                },
            );
            Ok(())
        }

        fn remove_file(&self, remote: &RemotePath) -> Result<(), String> {
            let mut guard = self.inner.lock().expect("lock vfs");
            let tree = guard
                .hosts
                .get_mut(&remote.target)
                .ok_or_else(|| "Host not found".to_owned())?;
            match tree.nodes.get(&remote.path) {
                Some(VirtualNode::Dir { .. }) => Err("Is a directory".to_owned()),
                Some(_) => {
                    tree.nodes.remove(&remote.path);
                    Ok(())
                }
                None => Err("No such file".to_owned()),
            }
        }

        fn rmdir(&self, remote: &RemotePath) -> Result<(), String> {
            let mut guard = self.inner.lock().expect("lock vfs");
            let tree = guard
                .hosts
                .get_mut(&remote.target)
                .ok_or_else(|| "Host not found".to_owned())?;
            if !matches!(tree.nodes.get(&remote.path), Some(VirtualNode::Dir { .. })) {
                return Err("Not a directory".to_owned());
            }
            if !tree.children_of(&remote.path).is_empty() {
                return Err("Directory not empty".to_owned());
            }
            tree.nodes.remove(&remote.path);
            Ok(())
        }

        fn rename(
            &self,
            old: &RemotePath,
            new: &RemotePath,
            overwrite: bool,
        ) -> Result<(), String> {
            if old.target != new.target {
                return Err("Cross-host rename unsupported".to_owned());
            }
            let mut guard = self.inner.lock().expect("lock vfs");
            guard.rename_calls += 1;
            let tree = guard
                .hosts
                .get_mut(&old.target)
                .ok_or_else(|| "Host not found".to_owned())?;
            if !tree.nodes.contains_key(&old.path) {
                return Err("No such file".to_owned());
            }
            if tree.nodes.contains_key(&new.path) && !overwrite {
                return Err("Destination exists".to_owned());
            }
            if overwrite {
                tree.nodes.remove(&new.path);
            }
            let prefix = format!("{}/", old.path);
            let matching_keys: Vec<String> = tree
                .nodes
                .keys()
                .filter(|k| *k == &old.path || k.starts_with(&prefix))
                .cloned()
                .collect();
            let mut moved = Vec::with_capacity(matching_keys.len());
            for key in matching_keys {
                if let Some(node) = tree.nodes.remove(&key) {
                    let new_key = if key == old.path {
                        new.path.clone()
                    } else {
                        format!("{}{}", new.path, &key[old.path.len()..])
                    };
                    moved.push((new_key, node));
                }
            }
            for (k, v) in moved {
                tree.nodes.insert(k, v);
            }
            Ok(())
        }

        fn setstat_best_effort(&self, remote: &RemotePath, attrs: SftpAttrs) -> Result<(), String> {
            let mut guard = self.inner.lock().expect("lock vfs");
            if let Some(tree) = guard.hosts.get_mut(&remote.target)
                && let Some(node) = tree.nodes.get_mut(&remote.path)
            {
                match node {
                    VirtualNode::Dir { mode, mtime } | VirtualNode::File { mode, mtime, .. } => {
                        if let Some(p) = attrs.permissions {
                            *mode = p & 0o7777;
                        }
                        if let Some(m) = attrs.mtime {
                            *mtime = Some(m);
                        }
                    }
                    VirtualNode::Symlink { .. } | VirtualNode::Fifo => {}
                }
            }
            Ok(())
        }

        fn readlink(&self, remote: &RemotePath) -> Result<String, String> {
            let guard = self.inner.lock().expect("lock vfs");
            if let Some(overridden) = guard.readlink_overrides.get(remote) {
                return Ok(overridden.clone());
            }
            let tree = guard
                .hosts
                .get(&remote.target)
                .ok_or_else(|| "Host not found".to_owned())?;
            match tree.nodes.get(&remote.path) {
                Some(VirtualNode::Symlink { target }) => Ok(target.clone()),
                _ => Err("Not a symlink".to_owned()),
            }
        }

        fn symlink(&self, target_path: &str, link: &RemotePath) -> Result<(), String> {
            let mut guard = self.inner.lock().expect("lock vfs");
            let tree = guard
                .hosts
                .get_mut(&link.target)
                .ok_or_else(|| "Host not found".to_owned())?;
            tree.nodes.insert(
                link.path.clone(),
                VirtualNode::Symlink {
                    target: target_path.to_owned(),
                },
            );
            Ok(())
        }

        fn upload_reader(
            &self,
            reader: &mut dyn Read,
            remote_dst: &RemotePath,
            attrs: SftpAttrs,
            is_cancelled: &(dyn Fn() -> bool + Send + Sync),
            on_progress: &mut dyn FnMut(u64),
        ) -> Result<u64, RemoteFsError> {
            if is_cancelled() {
                return Err(RemoteFsError::Cancelled);
            }
            {
                let guard = self.inner.lock().expect("lock vfs");
                if let Some(pat) = &guard.fail_upload_path_contains
                    && remote_dst.path.contains(pat)
                {
                    return Err(RemoteFsError::Message(
                        "Simulated upload I/O error".to_owned(),
                    ));
                }
                if guard
                    .hosts
                    .get(&remote_dst.target)
                    .is_some_and(|t| t.nodes.contains_key(&remote_dst.path))
                {
                    return Err(RemoteFsError::Message("File exists".to_owned()));
                }
            }
            let mut out = Vec::new();
            let mut buf = [0u8; 4096];
            loop {
                if is_cancelled() {
                    // Persist partial data to simulate partial remote artifact needing cleanup!
                    let mut guard = self.inner.lock().expect("lock vfs");
                    if let Some(tree) = guard.hosts.get_mut(&remote_dst.target) {
                        tree.nodes.insert(
                            remote_dst.path.clone(),
                            VirtualNode::File {
                                data: out,
                                mode: 0o644,
                                mtime: None,
                            },
                        );
                    }
                    return Err(RemoteFsError::Cancelled);
                }
                let n = reader
                    .read(&mut buf)
                    .map_err(|err| RemoteFsError::Message(err.to_string()))?;
                if n == 0 {
                    break;
                }
                out.extend_from_slice(&buf[..n]);
                on_progress(n as u64);
                let mut guard = self.inner.lock().expect("lock vfs");
                guard.chunks_processed += 1;
                if let Some((limit, ref flag)) = guard.cancel_after_chunks
                    && guard.chunks_processed >= limit
                {
                    flag.store(true, std::sync::atomic::Ordering::SeqCst);
                }
            }
            let total = out.len() as u64;
            let mut guard = self.inner.lock().expect("lock vfs");
            let tree = guard
                .hosts
                .get_mut(&remote_dst.target)
                .ok_or_else(|| RemoteFsError::Message("Host not found".to_owned()))?;
            tree.nodes.insert(
                remote_dst.path.clone(),
                VirtualNode::File {
                    data: out,
                    mode: attrs.permissions.unwrap_or(0o644) & 0o7777,
                    mtime: attrs.mtime,
                },
            );
            Ok(total)
        }

        fn download_file(
            &self,
            remote_src: &RemotePath,
            local_dst: &Path,
            _known_size: Option<u64>,
            local_mtime: Option<u32>,
            is_cancelled: &(dyn Fn() -> bool + Send + Sync),
            on_progress: &mut dyn FnMut(u64),
        ) -> Result<u64, RemoteFsError> {
            if is_cancelled() {
                return Err(RemoteFsError::Cancelled);
            }
            let data = {
                let guard = self.inner.lock().expect("lock vfs");
                if let Some(pat) = &guard.fail_download_path_contains
                    && remote_src.path.contains(pat)
                {
                    return Err(RemoteFsError::Message(
                        "Simulated download error".to_owned(),
                    ));
                }
                let tree = guard
                    .hosts
                    .get(&remote_src.target)
                    .ok_or_else(|| RemoteFsError::Message("Host not found".to_owned()))?;
                match tree.nodes.get(&remote_src.path) {
                    Some(VirtualNode::File { data, .. }) => data.clone(),
                    _ => {
                        return Err(RemoteFsError::Message("No such file".to_owned()));
                    }
                }
            };
            let mut file = OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(local_dst)
                .map_err(|err| RemoteFsError::Message(err.to_string()))?;
            for chunk in data.chunks(4096) {
                if is_cancelled() {
                    return Err(RemoteFsError::Cancelled);
                }
                file.write_all(chunk)
                    .map_err(|err| RemoteFsError::Message(err.to_string()))?;
                on_progress(chunk.len() as u64);
                let mut guard = self.inner.lock().expect("lock vfs");
                guard.chunks_processed += 1;
                if let Some((limit, ref flag)) = guard.cancel_after_chunks
                    && guard.chunks_processed >= limit
                {
                    flag.store(true, std::sync::atomic::Ordering::SeqCst);
                }
            }
            if let Some(mtime_secs) = local_mtime {
                let _ = file.set_modified(
                    std::time::UNIX_EPOCH + std::time::Duration::from_secs(u64::from(mtime_secs)),
                );
            }
            Ok(data.len() as u64)
        }

        fn read_file_prefix(
            &self,
            remote_src: &RemotePath,
            max_bytes: usize,
            strict_max_size: bool,
            is_cancelled: &(dyn Fn() -> bool + Send + Sync),
        ) -> Result<crate::ssh::sftp::RemotePrefixRead, RemoteFsError> {
            if is_cancelled() {
                return Err(RemoteFsError::Cancelled);
            }
            let data = {
                let mut guard = self.inner.lock().expect("lock vfs");
                guard.active.insert(remote_src.target.clone());
                guard.prefix_read_calls.push(remote_src.clone());
                if let Some(pat) = &guard.fail_download_path_contains
                    && remote_src.path.contains(pat)
                {
                    return Err(RemoteFsError::Message(
                        "Simulated remote read error".to_owned(),
                    ));
                }
                let tree = guard
                    .hosts
                    .get(&remote_src.target)
                    .ok_or_else(|| RemoteFsError::Message("Host not found".to_owned()))?;
                // Follow symlinks just like SFTP OPEN does on POSIX servers.
                let mut cur = remote_src.path.clone();
                let mut resolved_data = None;
                for _ in 0..8 {
                    match tree.nodes.get(&cur) {
                        Some(VirtualNode::Symlink { target }) => {
                            if target.starts_with('/') {
                                cur = normalize_posix_path(target);
                            } else {
                                let parent = RemotePath::new(remote_src.target.clone(), &cur)
                                    .parent()
                                    .map_or_else(|| "/".to_owned(), |p| p.path);
                                cur = crate::location::posix_join(&parent, target);
                            }
                        }
                        Some(VirtualNode::File { data, .. }) => {
                            resolved_data = Some(data.clone());
                            break;
                        }
                        Some(VirtualNode::Dir { .. }) => {
                            return Err(RemoteFsError::Message("Is a directory".to_owned()));
                        }
                        Some(VirtualNode::Fifo) => {
                            return Err(RemoteFsError::Message(
                                "Unsupported special file".to_owned(),
                            ));
                        }
                        None => {
                            return Err(RemoteFsError::Message(
                                "No such file or directory".to_owned(),
                            ));
                        }
                    }
                }
                resolved_data.ok_or_else(|| {
                    RemoteFsError::Message("Too many levels of symbolic links".to_owned())
                })?
            };

            if is_cancelled() {
                return Err(RemoteFsError::Cancelled);
            }

            let total_size = Some(data.len() as u64);
            let truncated = data.len() > max_bytes;
            let bytes = if truncated {
                if strict_max_size {
                    Vec::new()
                } else {
                    data[..max_bytes].to_vec()
                }
            } else {
                data
            };
            Ok(crate::ssh::sftp::RemotePrefixRead {
                bytes,
                total_size,
                truncated,
            })
        }

        fn copy_remote_file_same_host(
            &self,
            src: &RemotePath,
            dst: &RemotePath,
            _known_size: Option<u64>,
            dst_attrs: SftpAttrs,
            is_cancelled: &(dyn Fn() -> bool + Send + Sync),
            on_progress: &mut dyn FnMut(u64),
        ) -> Result<u64, RemoteFsError> {
            self.copy_remote_inner(src, dst, dst_attrs, true, is_cancelled, on_progress)
        }

        fn copy_remote_file_cross_host(
            &self,
            src: &RemotePath,
            dst: &RemotePath,
            _known_size: Option<u64>,
            dst_attrs: SftpAttrs,
            is_cancelled: &(dyn Fn() -> bool + Send + Sync),
            on_progress: &mut dyn FnMut(u64),
        ) -> Result<u64, RemoteFsError> {
            self.copy_remote_inner(src, dst, dst_attrs, false, is_cancelled, on_progress)
        }

        fn active_targets(&self) -> Vec<SshTarget> {
            let mut out: Vec<SshTarget> = self
                .inner
                .lock()
                .expect("lock vfs")
                .active
                .iter()
                .cloned()
                .collect();
            out.sort_by_key(SshTarget::authority);
            out
        }

        fn disconnect(&self, target: &SshTarget) -> bool {
            self.inner.lock().expect("lock vfs").active.remove(target)
        }

        fn disconnect_all(&self) {
            self.inner.lock().expect("lock vfs").active.clear();
        }
    }

    impl VirtualRemoteFs {
        fn copy_remote_inner(
            &self,
            src: &RemotePath,
            dst: &RemotePath,
            dst_attrs: SftpAttrs,
            same_host: bool,
            is_cancelled: &(dyn Fn() -> bool + Send + Sync),
            on_progress: &mut dyn FnMut(u64),
        ) -> Result<u64, RemoteFsError> {
            if is_cancelled() {
                return Err(RemoteFsError::Cancelled);
            }
            let data = {
                let mut guard = self.inner.lock().expect("lock vfs");
                if same_host {
                    guard.same_host_copy_calls += 1;
                } else {
                    guard.cross_host_copy_calls += 1;
                }
                if let Some(pat) = &guard.fail_copy_path_contains
                    && (dst.path.contains(pat) || src.path.contains(pat))
                {
                    return Err(RemoteFsError::Message(
                        "Simulated remote copy error".to_owned(),
                    ));
                }
                if guard
                    .hosts
                    .get(&dst.target)
                    .is_some_and(|t| t.nodes.contains_key(&dst.path))
                {
                    return Err(RemoteFsError::Message("File exists".to_owned()));
                }
                let tree = guard
                    .hosts
                    .get(&src.target)
                    .ok_or_else(|| RemoteFsError::Message("Source host not found".to_owned()))?;
                match tree.nodes.get(&src.path) {
                    Some(VirtualNode::File { data, .. }) => data.clone(),
                    _ => return Err(RemoteFsError::Message("No such file".to_owned())),
                }
            };

            let mut out = Vec::with_capacity(data.len());
            for chunk in data.chunks(4096) {
                if is_cancelled() {
                    let mut guard = self.inner.lock().expect("lock vfs");
                    if let Some(tree) = guard.hosts.get_mut(&dst.target) {
                        tree.nodes.insert(
                            dst.path.clone(),
                            VirtualNode::File {
                                data: out,
                                mode: 0o644,
                                mtime: None,
                            },
                        );
                    }
                    return Err(RemoteFsError::Cancelled);
                }
                out.extend_from_slice(chunk);
                on_progress(chunk.len() as u64);
                let mut guard = self.inner.lock().expect("lock vfs");
                guard.chunks_processed += 1;
                if let Some((limit, ref flag)) = guard.cancel_after_chunks
                    && guard.chunks_processed >= limit
                {
                    flag.store(true, std::sync::atomic::Ordering::SeqCst);
                }
            }

            let len = out.len() as u64;
            let mut guard = self.inner.lock().expect("lock vfs");
            let tree = guard
                .hosts
                .get_mut(&dst.target)
                .ok_or_else(|| RemoteFsError::Message("Destination host not found".to_owned()))?;
            if tree.nodes.contains_key(&dst.path) {
                return Err(RemoteFsError::Message("File exists".to_owned()));
            }
            tree.nodes.insert(
                dst.path.clone(),
                VirtualNode::File {
                    data: out,
                    mode: dst_attrs.permissions.unwrap_or(0o644) & 0o7777,
                    mtime: dst_attrs.mtime,
                },
            );
            Ok(len)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::test_virtual_fs::VirtualRemoteFs;
    use super::*;
    use crate::location::SshTarget;
    use crate::test_support::TestDir;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};

    #[test]
    fn remote_rename_and_create_folder_validate_and_detect_collisions() {
        let vfs = VirtualRemoteFs::new();
        let host = SshTarget::new("prod");
        vfs.add_host(host.clone(), "/home/deploy");
        let base = RemotePath::new(host.clone(), "/home/deploy");
        vfs.put_file(&base.join("old.txt"), b"hello", 0o644, None);
        vfs.put_file(&base.join("taken.txt"), b"busy", 0o644, None);

        // Collision & invalid names rejected.
        assert!(matches!(
            execute_remote_rename(&vfs, &base.join("old.txt"), "taken.txt"),
            OpOutcome::Error(msg) if msg.contains("already exists")
        ));
        assert!(matches!(
            execute_remote_rename(&vfs, &base.join("old.txt"), "a/b"),
            OpOutcome::Error(_)
        ));
        assert!(matches!(
            execute_remote_rename(&vfs, &base.join("old.txt"), "old.txt"),
            OpOutcome::NoOp(_)
        ));

        // Valid rename moves file cleanly.
        assert_eq!(
            execute_remote_rename(&vfs, &base.join("old.txt"), "renamed.txt"),
            OpOutcome::Renamed {
                old_path: Location::Ssh(base.join("old.txt")),
                new_path: Location::Ssh(base.join("renamed.txt")),
            }
        );
        assert!(!vfs.node_exists(&base.join("old.txt")));
        assert_eq!(
            vfs.read_file(&base.join("renamed.txt")).as_deref(),
            Some(b"hello".as_slice())
        );

        // Create folder checks collisions and succeeds.
        assert_eq!(
            execute_remote_create_folder(&vfs, &base, "releases"),
            OpOutcome::CreatedFolder {
                path: Location::Ssh(base.join("releases")),
            }
        );
        assert!(matches!(
            execute_remote_create_folder(&vfs, &base, "releases"),
            OpOutcome::Error(msg) if msg.contains("already exists")
        ));

        // Create file validates names, rejects collisions (including symlinks/dirs), creates 0-byte
        // file exclusively, and propagates SFTP upload failures cleanly.
        assert!(matches!(
            execute_remote_create_file(&vfs, &base, "   "),
            OpOutcome::Error(msg) if msg.contains("empty")
        ));
        assert!(matches!(
            execute_remote_create_file(&vfs, &base, "sub/file.txt"),
            OpOutcome::Error(_)
        ));
        assert!(matches!(
            execute_remote_create_file(&vfs, &base, "releases"),
            OpOutcome::Error(msg) if msg.contains("already exists")
        ));
        vfs.put_symlink(&base.join("dangling"), "/nonexistent");
        assert!(matches!(
            execute_remote_create_file(&vfs, &base, "dangling"),
            OpOutcome::Error(msg) if msg.contains("already exists")
        ));

        assert_eq!(
            execute_remote_create_file(&vfs, &base, "  .env  "),
            OpOutcome::CreatedFile {
                path: Location::Ssh(base.join(".env")),
            }
        );
        assert_eq!(
            vfs.read_file(&base.join(".env")).as_deref(),
            Some(b"".as_slice())
        );
        assert!(matches!(
            execute_remote_create_file(&vfs, &base, ".env"),
            OpOutcome::Error(msg) if msg.contains("already exists")
        ));

        // SFTP upload failure propagation.
        vfs.set_fail_upload_contains(Some("blocked.conf"));
        assert!(matches!(
            execute_remote_create_file(&vfs, &base, "blocked.conf"),
            OpOutcome::Error(msg) if msg.contains("Could not create \"blocked.conf\"")
                && msg.contains("Simulated upload I/O error")
        ));
        assert!(!vfs.node_exists(&base.join("blocked.conf")));
    }

    #[test]
    fn remote_recursive_delete_preserves_symlink_targets_and_supports_cancel() {
        let vfs = VirtualRemoteFs::new();
        let host = SshTarget::new("prod");
        vfs.add_host(host.clone(), "/home/deploy");
        let base = RemotePath::new(host.clone(), "/home/deploy");

        // Real directory that a symlink points to — MUST stay intact when deleting the symlink!
        vfs.put_file(&base.join("real_target/keep.txt"), b"precious", 0o644, None);
        vfs.put_symlink(&base.join("dir_link"), "/home/deploy/real_target");
        vfs.put_symlink(&base.join("broken_link"), "/nonexistent");

        // Nested directory tree to delete recursively.
        vfs.put_file(&base.join("tree/a.txt"), b"1", 0o644, None);
        vfs.put_file(&base.join("tree/sub/b.txt"), b"2", 0o644, None);
        vfs.put_symlink(&base.join("tree/sub/link_out"), "/home/deploy/real_target");

        let control = TransferControl::new();
        let mut max_files_done = 0u64;
        let out = delete_remote_entries_with_progress(
            &vfs,
            &[
                base.join("dir_link"),
                base.join("broken_link"),
                base.join("tree"),
            ],
            &control,
            |p| max_files_done = max_files_done.max(p.files_done),
        );
        match out {
            OpOutcome::DeletedRemoteBatch { deleted, errors } => {
                assert_eq!(deleted.len(), 3);
                assert!(errors.is_empty());
            }
            other => panic!("expected DeletedRemoteBatch, got {other:?}"),
        }
        assert!(max_files_done >= 5);
        assert!(!vfs.node_exists(&base.join("dir_link")));
        assert!(!vfs.node_exists(&base.join("broken_link")));
        assert!(!vfs.node_exists(&base.join("tree")));
        // Symlink target directory and its file MUST be completely untouched!
        assert_eq!(
            vfs.read_file(&base.join("real_target/keep.txt")).as_deref(),
            Some(b"precious".as_slice())
        );

        // Pre-cancelled delete stops cleanly without touching remaining files.
        let cancelled = TransferControl::new();
        cancelled.cancel();
        let res = delete_remote_entries_with_progress(
            &vfs,
            &[base.join("real_target")],
            &cancelled,
            |_| {},
        );
        assert_eq!(res, OpOutcome::Cancelled);
        assert!(vfs.node_exists(&base.join("real_target/keep.txt")));
    }

    #[test]
    fn upload_supports_prescan_symlinks_staged_overwrite_cancel_cleanup_and_move() {
        let local = TestDir::new("remote_upload");
        let payload = vec![b'X'; 20_000];
        fs::write(local.join("doc.bin"), &payload).expect("write doc.bin");
        fs::create_dir_all(local.join("folder/nested")).expect("mkdir");
        fs::write(local.join("folder/nested/a.txt"), b"alpha").expect("write a");
        std::os::unix::fs::symlink("../outside", local.join("folder/sym")).expect("symlink");

        let vfs = VirtualRemoteFs::new();
        let zip_cache = Mutex::new(ZipIndexCache::default());
        let host = SshTarget::new("prod");
        vfs.add_host(host.clone(), "/home/deploy");
        let dst = RemotePath::new(host.clone(), "/home/deploy");

        // 1. Fresh directory upload preserves nested files + symlink + determinate prescan total.
        let control = TransferControl::new();
        let mut saw_total = None;
        let out = execute_location_transfer_with_progress(
            &vfs,
            &zip_cache,
            TransferKind::Copy,
            &Location::Local(local.join("folder")),
            &Location::Ssh(dst.clone()),
            None,
            &control,
            |p| {
                if p.bytes_total.is_some() {
                    saw_total = p.bytes_total;
                }
            },
        );
        assert!(matches!(
            out,
            OpOutcome::Transferred {
                overwritten: false,
                ..
            }
        ));
        assert_eq!(saw_total, Some(5));
        assert_eq!(
            vfs.read_file(&dst.join("folder/nested/a.txt")).as_deref(),
            Some(b"alpha".as_slice())
        );
        assert_eq!(
            vfs.read_symlink(&dst.join("folder/sym")).as_deref(),
            Some("../outside")
        );

        // 2. Existing remote file triggers conflict; staged Overwrite failure leaves original intact!
        vfs.put_file(&dst.join("doc.bin"), b"original-content", 0o644, None);
        let conflict = execute_location_transfer_with_progress(
            &vfs,
            &zip_cache,
            TransferKind::Copy,
            &Location::Local(local.join("doc.bin")),
            &Location::Ssh(dst.clone()),
            None,
            &control,
            |_| {},
        );
        assert!(matches!(
            conflict,
            OpOutcome::Conflict(ConflictInfo {
                allow_overwrite: true,
                ..
            })
        ));

        vfs.set_fail_upload_contains(Some(".zeropane-stage"));
        let failed = execute_location_transfer_with_progress(
            &vfs,
            &zip_cache,
            TransferKind::Copy,
            &Location::Local(local.join("doc.bin")),
            &Location::Ssh(dst.clone()),
            Some(ConflictResolution::Overwrite),
            &control,
            |_| {},
        );
        assert!(matches!(failed, OpOutcome::Error(_)));
        assert_eq!(
            vfs.read_file(&dst.join("doc.bin")).as_deref(),
            Some(b"original-content".as_slice())
        );
        // No leftover `.zeropane-stage` artifact!
        assert!(
            !vfs.list_paths(&host)
                .iter()
                .any(|p| p.contains(".zeropane-stage"))
        );

        // 3. KeepBoth creates unique remote sibling `"doc 2.bin"`.
        vfs.set_fail_upload_contains(None);
        let keep = execute_location_transfer_with_progress(
            &vfs,
            &zip_cache,
            TransferKind::Copy,
            &Location::Local(local.join("doc.bin")),
            &Location::Ssh(dst.clone()),
            Some(ConflictResolution::KeepBoth),
            &control,
            |_| {},
        );
        assert_eq!(
            keep,
            OpOutcome::Transferred {
                kind: TransferKind::Copy,
                src: Location::Local(local.join("doc.bin")),
                dst: Location::Ssh(dst.join("doc 2.bin")),
                overwritten: false,
            }
        );

        // 4. Fresh Move cancelled mid-upload cleans up remote partial file AND preserves local source!
        fs::write(local.join("moveme.bin"), &payload).expect("write moveme");
        let cancel_flag = Arc::new(AtomicBool::new(false));
        let cancel_ctrl = TransferControl::new();
        let ctrl_clone = cancel_ctrl.clone();
        vfs.set_cancel_after_chunks(2, Arc::clone(&cancel_flag));
        let cancelled = execute_location_transfer_with_progress(
            &vfs,
            &zip_cache,
            TransferKind::Move,
            &Location::Local(local.join("moveme.bin")),
            &Location::Ssh(dst.clone()),
            None,
            &cancel_ctrl,
            |_| {
                if cancel_flag.load(Ordering::SeqCst) {
                    ctrl_clone.cancel();
                }
            },
        );
        assert_eq!(cancelled, OpOutcome::Cancelled);
        assert!(local.join("moveme.bin").exists());
        assert!(!vfs.node_exists(&dst.join("moveme.bin")));

        // 5. Completing Move removes local source only after 100% upload.
        vfs.set_cancel_after_chunks(10_000, Arc::new(AtomicBool::new(false)));
        let moved = execute_location_transfer_with_progress(
            &vfs,
            &zip_cache,
            TransferKind::Move,
            &Location::Local(local.join("moveme.bin")),
            &Location::Ssh(dst.clone()),
            None,
            &TransferControl::new(),
            |_| {},
        );
        assert!(matches!(
            moved,
            OpOutcome::Transferred {
                kind: TransferKind::Move,
                ..
            }
        ));
        assert!(!local.join("moveme.bin").exists());
        assert_eq!(vfs.read_file(&dst.join("moveme.bin")), Some(payload));
    }

    #[test]
    fn download_and_remote_to_remote_handle_symlinks_fifo_same_host_and_cross_host() {
        let local = TestDir::new("remote_download");
        let vfs = VirtualRemoteFs::new();
        let zip_cache = Mutex::new(ZipIndexCache::default());
        let host_a = SshTarget::new("alpha");
        let host_b = SshTarget::new("beta");
        vfs.add_host(host_a.clone(), "/data");
        vfs.add_host(host_b.clone(), "/backup");

        let dir_a = RemotePath::new(host_a.clone(), "/data");
        let dir_a2 = RemotePath::new(host_a.clone(), "/data/archive");
        let dir_b = RemotePath::new(host_b.clone(), "/backup");
        vfs.put_dir(&dir_a2);
        vfs.put_file(
            &dir_a.join("report.txt"),
            b"hello-remote",
            0o640,
            Some(1_700_000_000),
        );
        vfs.put_file(&dir_a.join("pkg/sub.txt"), b"subdata", 0o644, None);
        vfs.put_symlink(&dir_a.join("pkg/sym"), "../report.txt");
        vfs.put_fifo(&dir_a.join("pipe.fifo"));

        let control = TransferControl::new();

        // 1. Special remote FIFO is safely refused without hanging.
        let fifo_err = execute_location_transfer_with_progress(
            &vfs,
            &zip_cache,
            TransferKind::Copy,
            &Location::Ssh(dir_a.join("pipe.fifo")),
            &Location::Local(local.path().to_path_buf()),
            None,
            &control,
            |_| {},
        );
        assert!(matches!(fifo_err, OpOutcome::Error(msg) if msg.contains("special file")));

        // 2. Single remote file download reports exact bytes_total; directory download streams
        // without recursive pre-scan (`bytes_total == None`).
        let mut file_total = None;
        let dl_file = execute_location_transfer_with_progress(
            &vfs,
            &zip_cache,
            TransferKind::Copy,
            &Location::Ssh(dir_a.join("report.txt")),
            &Location::Local(local.path().to_path_buf()),
            None,
            &control,
            |p| file_total = p.bytes_total,
        );
        assert!(matches!(dl_file, OpOutcome::Transferred { .. }));
        assert_eq!(file_total, Some(12));
        assert_eq!(
            fs::read(local.join("report.txt")).expect("read downloaded"),
            b"hello-remote"
        );

        let mut dir_total_ever_some = false;
        let dl_dir = execute_location_transfer_with_progress(
            &vfs,
            &zip_cache,
            TransferKind::Copy,
            &Location::Ssh(dir_a.join("pkg")),
            &Location::Local(local.path().to_path_buf()),
            None,
            &control,
            |p| {
                if p.bytes_total.is_some() {
                    dir_total_ever_some = true;
                }
            },
        );
        assert!(matches!(dl_dir, OpOutcome::Transferred { .. }));
        assert!(!dir_total_ever_some);
        assert_eq!(
            fs::read_link(local.join("pkg/sym")).expect("read downloaded symlink"),
            Path::new("../report.txt")
        );

        // 3. Same-host Move uses fast server-side rename; same-parent Move is NoOp; same-parent
        // Copy returns Conflict with `allow_overwrite: false` and KeepBoth creates sibling.
        let noop = execute_location_transfer_with_progress(
            &vfs,
            &zip_cache,
            TransferKind::Move,
            &Location::Ssh(dir_a.join("report.txt")),
            &Location::Ssh(dir_a.clone()),
            None,
            &control,
            |_| {},
        );
        assert!(matches!(noop, OpOutcome::NoOp(_)));

        let same_copy_conflict = execute_location_transfer_with_progress(
            &vfs,
            &zip_cache,
            TransferKind::Copy,
            &Location::Ssh(dir_a.join("report.txt")),
            &Location::Ssh(dir_a.clone()),
            None,
            &control,
            |_| {},
        );
        assert!(matches!(
            same_copy_conflict,
            OpOutcome::Conflict(ConflictInfo {
                allow_overwrite: false,
                ..
            })
        ));

        let same_copy = execute_location_transfer_with_progress(
            &vfs,
            &zip_cache,
            TransferKind::Copy,
            &Location::Ssh(dir_a.join("report.txt")),
            &Location::Ssh(dir_a.clone()),
            Some(ConflictResolution::KeepBoth),
            &control,
            |_| {},
        );
        assert_eq!(
            same_copy,
            OpOutcome::Transferred {
                kind: TransferKind::Copy,
                src: Location::Ssh(dir_a.join("report.txt")),
                dst: Location::Ssh(dir_a.join("report 2.txt")),
                overwritten: false,
            }
        );
        assert_eq!(vfs.same_host_copy_calls(), 1);

        let renames_before = vfs.rename_calls();
        let same_move = execute_location_transfer_with_progress(
            &vfs,
            &zip_cache,
            TransferKind::Move,
            &Location::Ssh(dir_a.join("report 2.txt")),
            &Location::Ssh(dir_a2.clone()),
            None,
            &control,
            |_| {},
        );
        assert!(matches!(same_move, OpOutcome::Transferred { .. }));
        assert_eq!(vfs.rename_calls(), renames_before + 1);
        assert!(vfs.node_exists(&dir_a2.join("report 2.txt")));
        assert!(!vfs.node_exists(&dir_a.join("report 2.txt")));

        // 4. Cross-host Move streams directly from alpha to beta and removes alpha source only on
        // 100% success (and preserves alpha source on failure).
        vfs.set_fail_copy_contains(Some("sub.txt"));
        let failed_cross = execute_location_transfer_with_progress(
            &vfs,
            &zip_cache,
            TransferKind::Move,
            &Location::Ssh(dir_a.join("pkg")),
            &Location::Ssh(dir_b.clone()),
            None,
            &control,
            |_| {},
        );
        assert!(matches!(failed_cross, OpOutcome::Error(_)));
        assert!(vfs.node_exists(&dir_a.join("pkg/sub.txt")));
        assert!(!vfs.node_exists(&dir_b.join("pkg")));

        vfs.set_fail_copy_contains(None);
        let ok_cross = execute_location_transfer_with_progress(
            &vfs,
            &zip_cache,
            TransferKind::Move,
            &Location::Ssh(dir_a.join("pkg")),
            &Location::Ssh(dir_b.clone()),
            None,
            &control,
            |_| {},
        );
        assert!(matches!(ok_cross, OpOutcome::Transferred { .. }));
        assert!(vfs.cross_host_copy_calls() >= 1);
        assert!(!vfs.node_exists(&dir_a.join("pkg")));
        assert_eq!(
            vfs.read_file(&dir_b.join("pkg/sub.txt")).as_deref(),
            Some(b"subdata".as_slice())
        );
        assert_eq!(
            vfs.read_symlink(&dir_b.join("pkg/sym")).as_deref(),
            Some("../report.txt")
        );
    }

    #[test]
    fn virtual_remote_fs_read_file_prefix_supports_truncation_strict_cap_symlinks_and_cancel() {
        let vfs = VirtualRemoteFs::new();
        let host = SshTarget::new("preview");
        vfs.add_host(host.clone(), "/home/deploy");
        let file = RemotePath::new(host.clone(), "/home/deploy/readme.md");
        let link = RemotePath::new(host.clone(), "/home/deploy/current.md");
        vfs.put_file(&file, b"# Title\n0123456789", 0o644, Some(1_700_000_000));
        vfs.put_symlink(&link, "readme.md");

        let full = vfs
            .read_file_prefix(&link, 64, false, &|| false)
            .expect("read through symlink");
        assert_eq!(full.bytes, b"# Title\n0123456789");
        assert_eq!(full.total_size, Some(18));
        assert!(!full.truncated);

        let trunc = vfs
            .read_file_prefix(&file, 7, false, &|| false)
            .expect("truncated prefix");
        assert_eq!(trunc.bytes, b"# Title");
        assert_eq!(trunc.total_size, Some(18));
        assert!(trunc.truncated);

        let strict = vfs
            .read_file_prefix(&file, 7, true, &|| false)
            .expect("strict cap");
        assert!(strict.bytes.is_empty());
        assert_eq!(strict.total_size, Some(18));
        assert!(strict.truncated);

        let cancelled = vfs
            .read_file_prefix(&file, 64, false, &|| true)
            .expect_err("cancelled");
        assert_eq!(cancelled, RemoteFsError::Cancelled);
        assert_eq!(vfs.prefix_read_calls().len(), 3);
    }

    #[test]
    fn zip_to_local_and_remote_dispatch_streams_with_conflicts_cancel_and_read_only_guards() {
        use crate::zip_extract::test_helpers::{ZipBuilderEntry, write_real_zip};

        let dir = TestDir::new("remote_zip_extract");
        let archive = dir.path().join("deploy.zip");
        let big = vec![b'R'; 32_768];
        let mut bad_crc = ZipBuilderEntry::deflated("corrupt.bin", b"bad");
        bad_crc.crc_override = Some(0xdead_beef);

        write_real_zip(
            &archive,
            &[
                ZipBuilderEntry::dir("site/"),
                ZipBuilderEntry::deflated("site/index.html", b"<h1>Hi</h1>"),
                ZipBuilderEntry::symlink("site/home.html", "index.html"),
                ZipBuilderEntry::deflated("big.dat", &big),
                bad_crc,
            ],
        );

        let vfs = VirtualRemoteFs::new();
        let host = SshTarget::new("prod-web");
        vfs.add_host(host.clone(), "/srv/www");
        let remote_dst = RemotePath::new(host.clone(), "/srv/www");
        let zip_cache = Mutex::new(ZipIndexCache::default());
        let control = TransferControl::new();

        // 1. Move FROM `.zip` and Copy INTO `.zip` are strictly refused.
        let refused_move = execute_location_transfer_with_progress(
            &vfs,
            &zip_cache,
            TransferKind::Move,
            &Location::zip(&archive, "site/index.html"),
            &Location::Ssh(remote_dst.clone()),
            None,
            &control,
            |_| {},
        );
        assert!(matches!(refused_move, OpOutcome::Error(msg) if msg.contains("read-only")));

        let refused_dst = execute_location_transfer_with_progress(
            &vfs,
            &zip_cache,
            TransferKind::Copy,
            &Location::Local(dir.path().to_path_buf()),
            &Location::zip_root(&archive),
            None,
            &control,
            |_| {},
        );
        assert!(matches!(refused_dst, OpOutcome::Error(msg) if msg.contains("read-only")));

        // 2. Copy virtual folder from `.zip` directly to remote SSH over SFTP (`upload_reader`).
        let mut saw_total = None;
        let out = execute_location_transfer_with_progress(
            &vfs,
            &zip_cache,
            TransferKind::Copy,
            &Location::zip(&archive, "site"),
            &Location::Ssh(remote_dst.clone()),
            None,
            &control,
            |p| saw_total = p.bytes_total,
        );
        assert_eq!(
            out,
            OpOutcome::Transferred {
                kind: TransferKind::Copy,
                src: Location::zip(&archive, "site"),
                dst: Location::Ssh(remote_dst.join("site")),
                overwritten: false,
            }
        );
        assert!(saw_total.is_some_and(|n| n > 0));
        assert_eq!(
            vfs.read_file(&remote_dst.join("site/index.html"))
                .as_deref(),
            Some(b"<h1>Hi</h1>".as_slice())
        );
        assert_eq!(
            vfs.read_symlink(&remote_dst.join("site/home.html"))
                .as_deref(),
            Some("index.html")
        );

        // 3. Conflict on remote destination supports KeepBoth and staged Overwrite.
        vfs.put_file(&remote_dst.join("big.dat"), b"old-remote", 0o644, None);
        let conflict = execute_location_transfer_with_progress(
            &vfs,
            &zip_cache,
            TransferKind::Copy,
            &Location::zip(&archive, "big.dat"),
            &Location::Ssh(remote_dst.clone()),
            None,
            &control,
            |_| {},
        );
        assert!(matches!(
            conflict,
            OpOutcome::Conflict(ConflictInfo {
                allow_overwrite: true,
                ..
            })
        ));

        let keep = execute_location_transfer_with_progress(
            &vfs,
            &zip_cache,
            TransferKind::Copy,
            &Location::zip(&archive, "big.dat"),
            &Location::Ssh(remote_dst.clone()),
            Some(ConflictResolution::KeepBoth),
            &control,
            |_| {},
        );
        assert_eq!(
            keep,
            OpOutcome::Transferred {
                kind: TransferKind::Copy,
                src: Location::zip(&archive, "big.dat"),
                dst: Location::Ssh(remote_dst.join("big 2.dat")),
                overwritten: false,
            }
        );
        assert_eq!(
            vfs.read_file(&remote_dst.join("big 2.dat")),
            Some(big.clone())
        );

        // 4. Mid-stream cancellation during remote Overwrite cleans up stage and keeps old target.
        let cancel_flag = Arc::new(AtomicBool::new(false));
        let cancel_ctrl = TransferControl::new();
        let ctrl_clone = cancel_ctrl.clone();
        vfs.set_cancel_after_chunks(2, Arc::clone(&cancel_flag));
        let cancelled = execute_location_transfer_with_progress(
            &vfs,
            &zip_cache,
            TransferKind::Copy,
            &Location::zip(&archive, "big.dat"),
            &Location::Ssh(remote_dst.clone()),
            Some(ConflictResolution::Overwrite),
            &cancel_ctrl,
            |_| {
                if cancel_flag.load(Ordering::SeqCst) {
                    ctrl_clone.cancel();
                }
            },
        );
        assert_eq!(cancelled, OpOutcome::Cancelled);
        assert_eq!(
            vfs.read_file(&remote_dst.join("big.dat")).as_deref(),
            Some(b"old-remote".as_slice())
        );
        assert!(
            !vfs.list_paths(&host)
                .iter()
                .any(|p| p.contains(".zeropane-stage"))
        );

        // 5. Completing remote Overwrite succeeds; corrupt CRC entry fails and leaves no partial file.
        vfs.set_cancel_after_chunks(10_000, Arc::new(AtomicBool::new(false)));
        let overwritten = execute_location_transfer_with_progress(
            &vfs,
            &zip_cache,
            TransferKind::Copy,
            &Location::zip(&archive, "big.dat"),
            &Location::Ssh(remote_dst.clone()),
            Some(ConflictResolution::Overwrite),
            &control,
            |_| {},
        );
        assert!(matches!(
            overwritten,
            OpOutcome::Transferred {
                overwritten: true,
                ..
            }
        ));
        assert_eq!(vfs.read_file(&remote_dst.join("big.dat")), Some(big));

        let corrupt = execute_location_transfer_with_progress(
            &vfs,
            &zip_cache,
            TransferKind::Copy,
            &Location::zip(&archive, "corrupt.bin"),
            &Location::Ssh(remote_dst.clone()),
            None,
            &control,
            |_| {},
        );
        assert!(matches!(corrupt, OpOutcome::Error(msg) if msg.contains("CRC-32")));
        assert!(!vfs.node_exists(&remote_dst.join("corrupt.bin")));
    }

    #[test]
    fn recursive_remote_ops_reject_traversal_and_absolute_entry_names() {
        use crate::ssh::sftp::SftpRawEntry;

        let bad_names = ["../outside.txt", "/abs/path", "a/b"];
        for bad_name in bad_names {
            let root = TestDir::new("remote_bad_name");
            let dst = root.join("dst");
            fs::create_dir(&dst).expect("create dst");
            fs::write(root.join("sibling.txt"), b"untouched").expect("write sibling");

            let vfs = VirtualRemoteFs::new();
            let zip_cache = Mutex::new(ZipIndexCache::default());
            let host_a = SshTarget::new("alpha");
            let host_b = SshTarget::new("beta");
            vfs.add_host(host_a.clone(), "/src");
            vfs.add_host(host_b.clone(), "/dst");

            let src_root = RemotePath::new(host_a.clone(), "/src");
            let folder = src_root.join("folder");
            let dst_remote = RemotePath::new(host_b.clone(), "/dst");
            vfs.put_dir(&folder);
            vfs.put_file(&src_root.join("outside.txt"), b"secret", 0o644, None);
            vfs.put_file(
                &RemotePath::new(host_a.clone(), "/abs/path"),
                b"abs",
                0o644,
                None,
            );
            vfs.put_file(&folder.join("a/b"), b"nested", 0o644, None);
            vfs.put_file(&folder.join("keep.txt"), b"source", 0o644, None);
            vfs.set_raw_dir_override(
                &folder,
                vec![SftpRawEntry {
                    filename: bad_name.to_owned(),
                    longname: String::new(),
                    attrs: SftpAttrs {
                        size: Some(6),
                        permissions: Some(0o100_644),
                        mtime: None,
                    },
                }],
            );

            let control = TransferControl::new();

            // 1. Download (Move) fails, writes nothing outside dst, cleans up partial dst, and
            //    keeps remote source entries intact.
            let dl = execute_location_transfer_with_progress(
                &vfs,
                &zip_cache,
                TransferKind::Move,
                &Location::Ssh(folder.clone()),
                &Location::Local(dst.clone()),
                None,
                &control,
                |_| {},
            );
            assert!(
                matches!(&dl, OpOutcome::Error(msg) if msg.contains("Server returned an invalid entry name:")),
                "unexpected download outcome for {bad_name}: {dl:?}"
            );
            assert!(!root.join("outside.txt").exists());
            assert!(!dst.join("folder").exists());
            assert_eq!(
                fs::read(root.join("sibling.txt")).expect("read sibling"),
                b"untouched"
            );
            assert!(vfs.node_exists(&folder.join("keep.txt")));

            // 2. Remote-to-remote copy creates no entry outside chosen destination directory.
            let beta_before = vfs.list_paths(&host_b);
            let r2r = execute_location_transfer_with_progress(
                &vfs,
                &zip_cache,
                TransferKind::Copy,
                &Location::Ssh(folder.clone()),
                &Location::Ssh(dst_remote),
                None,
                &control,
                |_| {},
            );
            assert!(
                matches!(&r2r, OpOutcome::Error(msg) if msg.contains("Server returned an invalid entry name:")),
                "unexpected remote copy outcome for {bad_name}: {r2r:?}"
            );
            assert_eq!(vfs.list_paths(&host_b), beta_before);

            // 3. Recursive delete stops and removes nothing outside the selected folder.
            let del = delete_remote_entries_with_progress(
                &vfs,
                std::slice::from_ref(&folder),
                &control,
                |_| {},
            );
            assert!(
                matches!(&del, OpOutcome::Error(msg) if msg.contains("Server returned an invalid entry name:")),
                "unexpected delete outcome for {bad_name}: {del:?}"
            );
            assert!(vfs.node_exists(&src_root.join("outside.txt")));
            assert!(vfs.node_exists(&RemotePath::new(host_a.clone(), "/abs/path")));
            assert!(vfs.node_exists(&folder.join("a/b")));
            assert!(vfs.node_exists(&folder.join("keep.txt")));
        }
    }

    #[test]
    fn duplicate_symlink_then_file_name_fails_without_writing_through_target() {
        use crate::ssh::sftp::SftpRawEntry;

        let root = TestDir::new("remote_dup_symlink");
        let dst = root.join("dst");
        fs::create_dir(&dst).expect("create dst");
        let victim = root.join("victim.txt");
        fs::write(&victim, b"precious").expect("write victim");

        let vfs = VirtualRemoteFs::new();
        let zip_cache = Mutex::new(ZipIndexCache::default());
        let host_a = SshTarget::new("alpha");
        let host_b = SshTarget::new("beta");
        vfs.add_host(host_a.clone(), "/src");
        vfs.add_host(host_b.clone(), "/dst");

        let folder = RemotePath::new(host_a.clone(), "/src/folder");
        let remote_x = folder.join("x");
        vfs.put_file(&remote_x, b"OVERWRITTEN", 0o644, None);
        vfs.set_raw_dir_override(
            &folder,
            vec![
                SftpRawEntry {
                    filename: "x".to_owned(),
                    longname: String::new(),
                    attrs: SftpAttrs {
                        size: Some(8),
                        permissions: Some(0o120_777),
                        mtime: None,
                    },
                },
                SftpRawEntry {
                    filename: "x".to_owned(),
                    longname: String::new(),
                    attrs: SftpAttrs {
                        size: Some(11),
                        permissions: Some(0o100_644),
                        mtime: None,
                    },
                },
            ],
        );

        let control = TransferControl::new();

        // 1. Download: planted symlink points at local victim.txt; second entry `x` must fail
        //    with exclusive creation error and leave victim.txt intact.
        vfs.set_readlink_override(&remote_x, &victim.to_string_lossy());
        let dl = execute_location_transfer_with_progress(
            &vfs,
            &zip_cache,
            TransferKind::Copy,
            &Location::Ssh(folder.clone()),
            &Location::Local(dst.clone()),
            None,
            &control,
            |_| {},
        );
        assert!(
            matches!(&dl, OpOutcome::Error(msg) if msg.contains("File exists")),
            "unexpected outcome: {dl:?}"
        );
        assert_eq!(fs::read(&victim).expect("read victim"), b"precious");
        assert!(!dst.join("folder").exists());

        // 2. Remote-to-remote copy: planted symlink points at /dst/victim.txt on beta; second
        //    entry `x` must fail with exclusive creation error and leave victim.txt intact.
        let remote_victim = RemotePath::new(host_b.clone(), "/dst/victim.txt");
        vfs.put_file(&remote_victim, b"precious", 0o644, None);
        vfs.set_readlink_override(&remote_x, "/dst/victim.txt");
        let r2r = execute_location_transfer_with_progress(
            &vfs,
            &zip_cache,
            TransferKind::Copy,
            &Location::Ssh(folder),
            &Location::Ssh(RemotePath::new(host_b.clone(), "/dst")),
            None,
            &control,
            |_| {},
        );
        assert!(
            matches!(&r2r, OpOutcome::Error(msg) if msg.contains("File exists")),
            "unexpected remote copy outcome: {r2r:?}"
        );
        assert_eq!(
            vfs.read_file(&remote_victim).as_deref(),
            Some(b"precious".as_slice())
        );
        assert!(!vfs.node_exists(&RemotePath::new(host_b, "/dst/folder")));
    }

    #[test]
    fn overwrite_download_and_remote_copy_replace_destination_via_staging() {
        let local = TestDir::new("remote_overwrite_stage");
        fs::write(local.join("doc.txt"), b"old-local").expect("write old local");

        let vfs = VirtualRemoteFs::new();
        let zip_cache = Mutex::new(ZipIndexCache::default());
        let host_a = SshTarget::new("alpha");
        let host_b = SshTarget::new("beta");
        vfs.add_host(host_a.clone(), "/src");
        vfs.add_host(host_b.clone(), "/dst");

        let src_doc = RemotePath::new(host_a, "/src/doc.txt");
        let dst_dir = RemotePath::new(host_b.clone(), "/dst");
        let dst_doc = dst_dir.join("doc.txt");
        vfs.put_file(&src_doc, b"new-remote", 0o644, None);
        vfs.put_file(&dst_doc, b"old-remote", 0o644, None);

        let control = TransferControl::new();
        let dl = execute_location_transfer_with_progress(
            &vfs,
            &zip_cache,
            TransferKind::Copy,
            &Location::Ssh(src_doc.clone()),
            &Location::Local(local.path().to_path_buf()),
            Some(ConflictResolution::Overwrite),
            &control,
            |_| {},
        );
        assert_eq!(
            dl,
            OpOutcome::Transferred {
                kind: TransferKind::Copy,
                src: Location::Ssh(src_doc.clone()),
                dst: Location::Local(local.join("doc.txt")),
                overwritten: true,
            }
        );
        assert_eq!(
            fs::read(local.join("doc.txt")).expect("read replaced local"),
            b"new-remote"
        );

        let r2r = execute_location_transfer_with_progress(
            &vfs,
            &zip_cache,
            TransferKind::Copy,
            &Location::Ssh(src_doc.clone()),
            &Location::Ssh(dst_dir),
            Some(ConflictResolution::Overwrite),
            &control,
            |_| {},
        );
        assert_eq!(
            r2r,
            OpOutcome::Transferred {
                kind: TransferKind::Copy,
                src: Location::Ssh(src_doc),
                dst: Location::Ssh(dst_doc.clone()),
                overwritten: true,
            }
        );
        assert_eq!(
            vfs.read_file(&dst_doc).as_deref(),
            Some(b"new-remote".as_slice())
        );
        assert!(
            !vfs.list_paths(&host_b)
                .iter()
                .any(|p| p.contains(".zeropane-stage"))
        );
    }

    #[test]
    fn download_strips_special_permission_bits_and_preserves_dir_mtime() {
        use std::os::unix::fs::PermissionsExt;

        let local = TestDir::new("remote-ops-strip-suid");
        let vfs = VirtualRemoteFs::new();
        let zip_cache = Mutex::new(ZipIndexCache::default());
        let host = SshTarget::new("alpha");
        vfs.add_host(host.clone(), "/src");

        let remote_dir = RemotePath::new(host.clone(), "/src/bundle");
        let remote_bin = remote_dir.join("tool");
        let target_mtime_secs: u32 = 1_700_000_000;
        vfs.put_dir_with_meta(&remote_dir, 0o2755, Some(target_mtime_secs));
        vfs.put_file(
            &remote_bin,
            b"#!/bin/sh\necho hi\n",
            0o4755,
            Some(target_mtime_secs),
        );

        let control = TransferControl::new();
        let outcome = execute_location_transfer_with_progress(
            &vfs,
            &zip_cache,
            TransferKind::Copy,
            &Location::Ssh(remote_dir),
            &Location::Local(local.path().to_path_buf()),
            None,
            &control,
            |_| {},
        );
        assert!(
            matches!(outcome, OpOutcome::Transferred { .. }),
            "{outcome:?}"
        );

        let downloaded_dir = local.join("bundle");
        let downloaded_bin = downloaded_dir.join("tool");

        let bin_mode = fs::metadata(&downloaded_bin)
            .expect("stat downloaded tool")
            .permissions()
            .mode()
            & 0o7777;
        assert_eq!(
            bin_mode, 0o755,
            "setuid/setgid/sticky bits must be stripped on downloaded files"
        );

        let dir_meta = fs::metadata(&downloaded_dir).expect("stat downloaded dir");
        assert_eq!(
            dir_meta.permissions().mode() & 0o7000,
            0,
            "special bits must be stripped on downloaded directories"
        );
        let dir_mtime = dir_meta
            .modified()
            .expect("dir mtime")
            .duration_since(std::time::UNIX_EPOCH)
            .expect("since epoch")
            .as_secs();
        assert!(
            dir_mtime.abs_diff(u64::from(target_mtime_secs)) <= 2,
            "downloaded directory mtime should be preserved after children are populated"
        );
    }
}
