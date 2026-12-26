//! Finder-compatible macOS `.zip` compression and extraction via `/usr/bin/ditto`.
//!
//! All operations execute off the UI thread using hidden same-directory staging, atomic final
//! publishing with non-destructive macOS-style sibling naming, and cooperative cancellation via
//! `TransferControl` (terminating the child `ditto` process promptly and removing staging trees).

use std::ffi::OsStr;
use std::fs;
use std::io::{self, BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;
use std::time::Duration;

use crate::fs::{DirEntry, EntryKind};
use crate::ops::{self, OpOutcome, TransferControl, TransferError, TransferProgress};
use crate::preview;

const DITTO_BIN: &str = "/usr/bin/ditto";

/// Poll interval while supervising an active child process so `TransferControl` cancellation
/// terminates `/usr/bin/ditto` promptly without any idle timers after completion.
const CHILD_POLL_INTERVAL: Duration = Duration::from_millis(30);

/// Upper bound on non-progress error bytes retained from `/usr/bin/ditto` stderr.
const MAX_ERROR_STDERR_BYTES: usize = 16 * 1024;

/// RAII cleanup guard ensuring temporary staging files or directories are always removed on
/// error, cancellation, or early return unless explicitly disarmed after publishing.
struct TempPathGuard {
    path: Option<PathBuf>,
}

impl TempPathGuard {
    fn new(path: PathBuf) -> Self {
        Self { path: Some(path) }
    }

    fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    fn disarm(&mut self) {
        self.path = None;
    }
}

impl Drop for TempPathGuard {
    fn drop(&mut self) {
        if let Some(path) = self.path.take() {
            let _ = ops::remove_partial_entry(&path);
        }
    }
}

#[derive(Debug)]
enum ArchiveExecError {
    Cancelled,
    Io(io::Error),
    DittoFailed(String),
}

impl From<io::Error> for ArchiveExecError {
    fn from(err: io::Error) -> Self {
        Self::Io(err)
    }
}

impl From<TransferError> for ArchiveExecError {
    fn from(err: TransferError) -> Self {
        match err {
            TransferError::Cancelled => Self::Cancelled,
            TransferError::Io(io_err) => Self::Io(io_err),
        }
    }
}

/// Returns `true` when `name` has a non-empty stem followed by a case-insensitive `.zip` suffix.
#[must_use]
pub fn is_zip_name(name: &str) -> bool {
    name.len() > 4 && name.as_bytes()[name.len() - 4..].eq_ignore_ascii_case(b".zip")
}

/// Returns `true` when `entry` is a regular file with a `.zip` extension.
#[must_use]
pub fn is_zip_entry(entry: &DirEntry) -> bool {
    entry.kind == EntryKind::File && is_zip_name(&entry.name)
}

/// Computes the Finder-compatible default archive filename for compressing `sources`.
///
/// - Single regular file or `.app` bundle: `<stem>.zip` (preserving full name for extensionless
///   dotfiles such as `.env` -> `.env.zip`).
/// - Single directory: `<name>.zip`.
/// - Multiple entries: `Archive.zip`.
#[must_use]
pub fn default_compress_name(sources: &[PathBuf]) -> String {
    if let [single] = sources
        && let Some(raw_name) = single.file_name()
    {
        let name = raw_name.to_string_lossy();
        let is_dir = fs::symlink_metadata(single).is_ok_and(|meta| meta.is_dir());
        let (stem, _) = ops::split_name_for_duplicate(&name, is_dir);
        if !stem.is_empty() {
            return format!("{stem}.zip");
        }
    }
    "Archive.zip".to_owned()
}

/// Computes the wrapper folder name used when extracting a `.zip` archive with multiple top-level
/// entries by stripping the case-insensitive `.zip` extension.
#[must_use]
pub fn default_extract_folder_name(archive_name: &str) -> String {
    if is_zip_name(archive_name) {
        let stem = &archive_name[..archive_name.len() - 4];
        if !stem.is_empty() {
            return stem.to_owned();
        }
    }
    format!("{archive_name} extracted")
}

/// Fast bounded check returning `true` when `path` is a readable ZIP archive whose Central
/// Directory marks one or more entries as encrypted.
#[cfg(test)]
#[must_use]
pub fn is_encrypted_zip(path: &Path) -> bool {
    preview::inspect_zip_precheck(path).is_some_and(|info| info.has_encrypted)
}

/// Compresses one or more entries into a Finder-compatible `.zip` archive in `dst_dir` off the
/// UI thread, honoring cooperative cancellation via `control` and cleaning up all staging files.
#[cfg(test)]
#[must_use]
pub fn compress_entries_with_control(
    sources: &[PathBuf],
    dst_dir: &Path,
    control: &TransferControl,
) -> OpOutcome {
    compress_entries_with_progress(sources, dst_dir, control, |_| {})
}

/// Compresses one or more entries into a Finder-compatible `.zip` archive in `dst_dir` off the
/// UI thread, streaming byte and file progress from `/usr/bin/ditto -V` (backed by a bounded
/// pre-scan for determinate percentages when within bounds) while honoring `control`.
#[must_use]
pub fn compress_entries_with_progress(
    sources: &[PathBuf],
    dst_dir: &Path,
    control: &TransferControl,
    mut on_progress: impl FnMut(&TransferProgress),
) -> OpOutcome {
    if sources.is_empty() {
        return OpOutcome::Error("No items selected to compress".to_owned());
    }
    if control.is_cancelled() {
        return OpOutcome::Cancelled;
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

    for src in sources {
        if let Err(err) = fs::symlink_metadata(src) {
            return OpOutcome::Error(format!(
                "Cannot compress \"{}\": {}",
                display_name(src),
                ops::concise_io_error(&err)
            ));
        }
    }

    let bytes_total = match ops::prescan_entries_total_bytes(sources, control) {
        Ok(total) => total.filter(|&b| b > 0),
        Err(TransferError::Cancelled) => return OpOutcome::Cancelled,
        Err(TransferError::Io(_)) => None,
    };

    let preferred_name = default_compress_name(sources);
    let stage_zip_path = ops::unique_temp_path(dst_dir, ".zeropane-zip").with_extension("zip");
    let mut stage_zip_guard = TempPathGuard::new(stage_zip_path.clone());

    let single_meta = fs::symlink_metadata(&sources[0]).ok();
    let needs_stage_dir = sources.len() > 1
        || single_meta
            .as_ref()
            .is_some_and(|meta| meta.file_type().is_symlink());

    let compress_result = if needs_stage_dir {
        compress_via_stage_dir(
            sources,
            dst_dir,
            &stage_zip_path,
            bytes_total,
            control,
            &mut on_progress,
        )
    } else if single_meta.as_ref().is_some_and(fs::Metadata::is_dir) {
        // `--keepParent` embeds the directory or `.app` bundle's own name at the archive root.
        run_ditto_cancellable(
            &[
                OsStr::new("-V"),
                OsStr::new("-c"),
                OsStr::new("-k"),
                OsStr::new("--sequesterRsrc"),
                OsStr::new("--keepParent"),
                sources[0].as_os_str(),
                stage_zip_path.as_os_str(),
            ],
            bytes_total,
            control,
            &mut on_progress,
        )
    } else {
        // Regular files must omit `--keepParent` so ditto puts the file itself at the archive root
        // rather than embedding its enclosing parent folder name.
        run_ditto_cancellable(
            &[
                OsStr::new("-V"),
                OsStr::new("-c"),
                OsStr::new("-k"),
                OsStr::new("--sequesterRsrc"),
                sources[0].as_os_str(),
                stage_zip_path.as_os_str(),
            ],
            bytes_total,
            control,
            &mut on_progress,
        )
    };

    if let Err(err) = compress_result {
        return map_exec_error("compress", &preferred_name, err);
    }

    if control.is_cancelled() {
        return OpOutcome::Cancelled;
    }

    match publish_staged_entry(&stage_zip_path, dst_dir, &preferred_name, false) {
        Ok(output_path) => {
            stage_zip_guard.disarm();
            OpOutcome::Archived {
                output_path,
                item_count: sources.len(),
            }
        }
        Err(err) => OpOutcome::Error(format!(
            "Could not save \"{preferred_name}\": {}",
            ops::concise_io_error(&err)
        )),
    }
}

fn compress_via_stage_dir(
    sources: &[PathBuf],
    dst_dir: &Path,
    stage_zip_path: &Path,
    bytes_total: Option<u64>,
    control: &TransferControl,
    on_progress: &mut dyn FnMut(&TransferProgress),
) -> Result<(), ArchiveExecError> {
    let stage_dir_path = ops::unique_temp_path(dst_dir, ".zeropane-zip-stage");
    fs::create_dir(&stage_dir_path)?;
    let _stage_dir_guard = TempPathGuard::new(stage_dir_path.clone());

    for src in sources {
        if control.is_cancelled() {
            return Err(ArchiveExecError::Cancelled);
        }
        let Some(file_name) = src.file_name() else {
            return Err(ArchiveExecError::DittoFailed(
                "Cannot compress filesystem root".to_owned(),
            ));
        };
        let staged_child = stage_dir_path.join(file_name);
        ops::copy_entry_for_staging(src, &staged_child, control)?;
    }

    run_ditto_cancellable(
        &[
            OsStr::new("-V"),
            OsStr::new("-c"),
            OsStr::new("-k"),
            OsStr::new("--sequesterRsrc"),
            stage_dir_path.as_os_str(),
            stage_zip_path.as_os_str(),
        ],
        bytes_total,
        control,
        on_progress,
    )
}

/// Extracts `archive_path` into its parent directory off the UI thread using `/usr/bin/ditto`,
/// hidden same-directory staging, Archive Utility-style smart unwrapping, non-destructive sibling
/// naming, and cooperative `TransferControl` cancellation.
#[cfg(test)]
#[must_use]
pub fn extract_archive_with_control(archive_path: &Path, control: &TransferControl) -> OpOutcome {
    extract_archive_with_progress(archive_path, control, |_| {})
}

/// Extracts `archive_path` into its parent directory off the UI thread, streaming byte and file
/// progress from `/usr/bin/ditto -V` against the ZIP Central Directory's uncompressed total.
#[must_use]
pub fn extract_archive_with_progress(
    archive_path: &Path,
    control: &TransferControl,
    mut on_progress: impl FnMut(&TransferProgress),
) -> OpOutcome {
    let archive_name = display_name(archive_path);
    if control.is_cancelled() {
        return OpOutcome::Cancelled;
    }

    match fs::metadata(archive_path) {
        Ok(meta) if meta.is_file() => {}
        Ok(_) => {
            return OpOutcome::Error(format!(
                "Cannot extract \"{archive_name}\": not a regular file"
            ));
        }
        Err(err) => {
            return OpOutcome::Error(format!(
                "Cannot extract \"{archive_name}\": {}",
                ops::concise_io_error(&err)
            ));
        }
    }

    let Some(parent_dir) = archive_path.parent() else {
        return OpOutcome::Error(format!(
            "Cannot extract \"{archive_name}\": missing parent directory"
        ));
    };

    let mut bytes_total = None;
    if let Some(precheck) = preview::inspect_zip_precheck(archive_path) {
        if precheck.has_encrypted {
            return OpOutcome::Error(format!(
                "Cannot extract \"{archive_name}\": password-protected .zip archives are not supported"
            ));
        }
        if precheck.is_empty {
            return OpOutcome::NoOp(format!("\"{archive_name}\" is empty"));
        }
        bytes_total = precheck.total_uncompressed;
    }

    let stage_dir_path = ops::unique_temp_path(parent_dir, ".zeropane-extract-stage");
    if let Err(err) = fs::create_dir(&stage_dir_path) {
        return OpOutcome::Error(format!(
            "Could not extract \"{archive_name}\": {}",
            ops::concise_io_error(&err)
        ));
    }
    let mut stage_dir_guard = TempPathGuard::new(stage_dir_path.clone());

    let extract_result = run_ditto_cancellable(
        &[
            OsStr::new("-V"),
            OsStr::new("-x"),
            OsStr::new("-k"),
            archive_path.as_os_str(),
            stage_dir_path.as_os_str(),
        ],
        bytes_total,
        control,
        &mut on_progress,
    );

    if let Err(err) = extract_result {
        return map_exec_error("extract", &archive_name, err);
    }

    if control.is_cancelled() {
        return OpOutcome::Cancelled;
    }

    let top_entries = match collect_extracted_top_entries(&stage_dir_path) {
        Ok(entries) => entries,
        Err(err) => {
            return OpOutcome::Error(format!(
                "Could not inspect extracted \"{archive_name}\": {}",
                ops::concise_io_error(&err)
            ));
        }
    };

    match top_entries.as_slice() {
        [] => OpOutcome::NoOp(format!("\"{archive_name}\" is empty")),
        [only_entry] => {
            let entry_name = display_name(only_entry);
            let is_dir = fs::symlink_metadata(only_entry).is_ok_and(|meta| meta.is_dir());
            match publish_staged_entry(only_entry, parent_dir, &entry_name, is_dir) {
                Ok(output_path) => OpOutcome::Extracted {
                    output_path,
                    archive_name,
                },
                Err(err) => OpOutcome::Error(format!(
                    "Could not extract \"{archive_name}\": {}",
                    ops::concise_io_error(&err)
                )),
            }
        }
        _ => {
            let folder_name = default_extract_folder_name(&archive_name);
            let Some(stage_path) = stage_dir_guard.path().map(Path::to_path_buf) else {
                return OpOutcome::Error(format!(
                    "Could not extract \"{archive_name}\": staging folder unavailable"
                ));
            };
            match publish_staged_entry(&stage_path, parent_dir, &folder_name, true) {
                Ok(output_path) => {
                    stage_dir_guard.disarm();
                    OpOutcome::Extracted {
                        output_path,
                        archive_name,
                    }
                }
                Err(err) => OpOutcome::Error(format!(
                    "Could not extract \"{archive_name}\": {}",
                    ops::concise_io_error(&err)
                )),
            }
        }
    }
}

/// Lists top-level extracted entries inside `stage_dir`, stripping any leftover `__MACOSX`
/// resource folder so Archive Utility-style single-item unwrapping stays accurate.
fn collect_extracted_top_entries(stage_dir: &Path) -> io::Result<Vec<PathBuf>> {
    let mut entries = Vec::new();
    for entry_res in fs::read_dir(stage_dir)? {
        let entry = entry_res?;
        if entry.file_name() == OsStr::new("__MACOSX") {
            let _ = ops::remove_partial_entry(&entry.path());
            continue;
        }
        entries.push(entry.path());
    }
    Ok(entries)
}

/// Moves `staged` into `dst_dir` under `preferred_name` (or the next unused macOS-style sibling
/// name on collision) without overwriting any pre-existing entry.
fn publish_staged_entry(
    staged: &Path,
    dst_dir: &Path,
    preferred_name: &str,
    is_dir: bool,
) -> io::Result<PathBuf> {
    let staged_is_symlink = fs::symlink_metadata(staged).is_ok_and(|m| m.file_type().is_symlink());
    let mut candidate = dst_dir.join(preferred_name);

    for _ in 0..1_000 {
        if fs::symlink_metadata(&candidate).is_ok() {
            candidate = ops::unique_sibling_path(dst_dir, preferred_name, is_dir);
        }

        if !is_dir && !staged_is_symlink {
            match fs::hard_link(staged, &candidate) {
                Ok(()) => {
                    let _ = fs::remove_file(staged);
                    return Ok(candidate);
                }
                Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {
                    candidate = ops::unique_sibling_path(dst_dir, preferred_name, is_dir);
                    continue;
                }
                Err(_) => {
                    // Fall back to rename on filesystems that do not support hard links (e.g. exFAT).
                    if fs::symlink_metadata(&candidate).is_ok() {
                        candidate = ops::unique_sibling_path(dst_dir, preferred_name, is_dir);
                        continue;
                    }
                    fs::rename(staged, &candidate)?;
                    return Ok(candidate);
                }
            }
        }

        match fs::rename(staged, &candidate) {
            Ok(()) => return Ok(candidate),
            Err(err)
                if matches!(
                    err.kind(),
                    io::ErrorKind::AlreadyExists | io::ErrorKind::DirectoryNotEmpty
                ) =>
            {
                candidate = ops::unique_sibling_path(dst_dir, preferred_name, is_dir);
            }
            Err(err) => return Err(err),
        }
    }

    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "could not allocate unique destination name",
    ))
}

#[derive(Debug, PartialEq, Eq)]
enum DittoVerboseLine {
    Bytes { bytes: u64, is_macosx: bool },
    Linked,
    ProgressNoise,
    Error(String),
}

fn is_macosx_entry_path(path: &str) -> bool {
    let trimmed = path.trim().trim_start_matches("./");
    trimmed == "__MACOSX" || trimmed.starts_with("__MACOSX/")
}

/// Classifies a single stderr line emitted by `/usr/bin/ditto -V`, separating live byte/file
/// progress metrics from genuine error diagnostics.
fn parse_ditto_verbose_line(raw: &str) -> DittoVerboseLine {
    let line = raw.trim();
    if line.is_empty()
        || line.starts_with(">>> ")
        || line.starts_with("copying ")
        || line.starts_with("creating ")
    {
        return DittoVerboseLine::ProgressNoise;
    }
    if line.starts_with("linked ") {
        return DittoVerboseLine::Linked;
    }
    if let Some((num_part, path_part)) = line.split_once(" bytes for ")
        && let Ok(bytes) = num_part.trim().parse::<u64>()
    {
        return DittoVerboseLine::Bytes {
            bytes,
            is_macosx: is_macosx_entry_path(path_part),
        };
    }
    DittoVerboseLine::Error(line.to_owned())
}

fn run_ditto_cancellable(
    args: &[&OsStr],
    bytes_total: Option<u64>,
    control: &TransferControl,
    on_progress: &mut dyn FnMut(&TransferProgress),
) -> Result<(), ArchiveExecError> {
    run_command_cancellable(
        Path::new(DITTO_BIN),
        args,
        bytes_total,
        control,
        on_progress,
    )
}

fn run_command_cancellable(
    program: &Path,
    args: &[&OsStr],
    bytes_total: Option<u64>,
    control: &TransferControl,
    on_progress: &mut dyn FnMut(&TransferProgress),
) -> Result<(), ArchiveExecError> {
    if control.is_cancelled() {
        return Err(ArchiveExecError::Cancelled);
    }

    let mut child = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()?;

    let bytes_counter = Arc::new(AtomicU64::new(0));
    let files_counter = Arc::new(AtomicU64::new(0));
    let stderr_bytes_counter = Arc::clone(&bytes_counter);
    let stderr_files_counter = Arc::clone(&files_counter);

    let stderr_handle = child.stderr.take().map(|stderr| {
        thread::spawn(move || {
            let mut reader = BufReader::new(stderr);
            let mut line_buf = Vec::with_capacity(256);
            let mut error_buf = String::new();
            loop {
                line_buf.clear();
                match reader.read_until(b'\n', &mut line_buf) {
                    Ok(0) | Err(_) => break,
                    Ok(_) => {
                        let text = String::from_utf8_lossy(&line_buf);
                        match parse_ditto_verbose_line(&text) {
                            DittoVerboseLine::Bytes { bytes, is_macosx } => {
                                stderr_bytes_counter.fetch_add(bytes, Ordering::Relaxed);
                                if !is_macosx {
                                    stderr_files_counter.fetch_add(1, Ordering::Relaxed);
                                }
                            }
                            DittoVerboseLine::Linked => {
                                stderr_files_counter.fetch_add(1, Ordering::Relaxed);
                            }
                            DittoVerboseLine::ProgressNoise => {}
                            DittoVerboseLine::Error(err_line) => {
                                if error_buf.len() < MAX_ERROR_STDERR_BYTES {
                                    if !error_buf.is_empty() {
                                        error_buf.push('\n');
                                    }
                                    error_buf.push_str(&err_line);
                                }
                            }
                        }
                    }
                }
            }
            error_buf
        })
    });

    let mut last_bytes = u64::MAX;
    let mut last_files = u64::MAX;
    if bytes_total.is_some() {
        on_progress(&TransferProgress {
            bytes_done: 0,
            bytes_total,
            files_done: 0,
            current_entry_name: None,
        });
        last_bytes = 0;
        last_files = 0;
    }

    loop {
        if control.is_cancelled() {
            let _ = child.kill();
            let _ = child.wait();
            if let Some(handle) = stderr_handle {
                let _ = handle.join();
            }
            return Err(ArchiveExecError::Cancelled);
        }

        let cur_bytes = bytes_counter.load(Ordering::Relaxed);
        let cur_files = files_counter.load(Ordering::Relaxed);
        if cur_bytes != last_bytes || cur_files != last_files {
            last_bytes = cur_bytes;
            last_files = cur_files;
            on_progress(&TransferProgress {
                bytes_done: cur_bytes,
                bytes_total,
                files_done: cur_files,
                current_entry_name: None,
            });
        }

        match child.try_wait() {
            Ok(Some(status)) => {
                let error_text = stderr_handle
                    .and_then(|handle| handle.join().ok())
                    .unwrap_or_default();
                if control.is_cancelled() {
                    return Err(ArchiveExecError::Cancelled);
                }
                if status.success() {
                    return Ok(());
                }
                return Err(ArchiveExecError::DittoFailed(format_command_stderr(
                    &error_text,
                    status,
                )));
            }
            Ok(None) => {
                thread::sleep(CHILD_POLL_INTERVAL);
            }
            Err(err) => {
                let _ = child.kill();
                let _ = child.wait();
                if let Some(handle) = stderr_handle {
                    let _ = handle.join();
                }
                return Err(ArchiveExecError::Io(err));
            }
        }
    }
}

fn format_command_stderr(error_text: &str, status: ExitStatus) -> String {
    let first_line = error_text
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("");
    let cleaned = first_line
        .strip_prefix("ditto:")
        .map(str::trim)
        .unwrap_or(first_line);
    if !cleaned.is_empty() {
        return cleaned.to_owned();
    }
    match status.code() {
        Some(code) => format!("ditto exited with status {code}"),
        None => "ditto terminated unexpectedly".to_owned(),
    }
}

fn map_exec_error(verb: &str, target_name: &str, err: ArchiveExecError) -> OpOutcome {
    match err {
        ArchiveExecError::Cancelled => OpOutcome::Cancelled,
        ArchiveExecError::Io(io_err) => OpOutcome::Error(format!(
            "Could not {verb} \"{target_name}\": {}",
            ops::concise_io_error(&io_err)
        )),
        ArchiveExecError::DittoFailed(detail) => {
            if detail.to_ascii_lowercase().contains("password") {
                OpOutcome::Error(format!(
                    "Cannot {verb} \"{target_name}\": password-protected .zip archives are not supported"
                ))
            } else {
                OpOutcome::Error(format!("Could not {verb} \"{target_name}\": {detail}"))
            }
        }
    }
}

fn display_name(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    use crate::test_support::TestDir;

    /// Builds a minimal valid ZIP file containing the specified raw entries (Stored method, no
    /// compression) with optional encryption flag for deterministic unit testing.
    fn build_synthetic_zip(entries: &[(&str, &[u8], bool)]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut cd = Vec::new();

        for &(name, data, encrypted) in entries {
            let local_offset = out.len() as u32;
            let flags: u16 = if encrypted { 0x0001 } else { 0x0000 };
            let name_bytes = name.as_bytes();
            let crc = crc32_ieee(data);
            let size = data.len() as u32;

            // Local file header
            out.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
            out.extend_from_slice(&20u16.to_le_bytes()); // version needed
            out.extend_from_slice(&flags.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes()); // method: store
            out.extend_from_slice(&0u16.to_le_bytes()); // mod time
            out.extend_from_slice(&0u16.to_le_bytes()); // mod date
            out.extend_from_slice(&crc.to_le_bytes());
            out.extend_from_slice(&size.to_le_bytes());
            out.extend_from_slice(&size.to_le_bytes());
            out.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes()); // extra len
            out.extend_from_slice(name_bytes);
            out.extend_from_slice(data);

            // Central directory header
            cd.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
            cd.extend_from_slice(&0x031eu16.to_le_bytes()); // Unix
            cd.extend_from_slice(&20u16.to_le_bytes());
            cd.extend_from_slice(&flags.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&crc.to_le_bytes());
            cd.extend_from_slice(&size.to_le_bytes());
            cd.extend_from_slice(&size.to_le_bytes());
            cd.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            let ext_attrs: u32 = if name.ends_with('/') {
                0o040_755 << 16
            } else {
                0o100_644 << 16
            };
            cd.extend_from_slice(&ext_attrs.to_le_bytes());
            cd.extend_from_slice(&local_offset.to_le_bytes());
            cd.extend_from_slice(name_bytes);
        }

        let cd_offset = out.len() as u32;
        let cd_size = cd.len() as u32;
        out.extend_from_slice(&cd);

        // End of Central Directory
        let count = entries.len() as u16;
        out.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&count.to_le_bytes());
        out.extend_from_slice(&count.to_le_bytes());
        out.extend_from_slice(&cd_size.to_le_bytes());
        out.extend_from_slice(&cd_offset.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out
    }

    fn crc32_ieee(bytes: &[u8]) -> u32 {
        let mut crc = 0xffff_ffffu32;
        for &byte in bytes {
            crc ^= u32::from(byte);
            for _ in 0..8 {
                let mask = (crc & 1).wrapping_neg();
                crc = (crc >> 1) ^ (0xedb8_8320 & mask);
            }
        }
        !crc
    }

    #[test]
    fn zip_name_detection_and_default_naming_match_finder() {
        assert!(is_zip_name("release.zip"));
        assert!(is_zip_name("ARCHIVE.ZIP"));
        assert!(is_zip_name(".hidden.zip"));
        assert!(!is_zip_name(".zip"));
        assert!(!is_zip_name("zip"));
        assert!(!is_zip_name("notes.tar.gz"));

        assert_eq!(default_extract_folder_name("release.zip"), "release");
        assert_eq!(default_extract_folder_name("TOOLS.ZIP"), "TOOLS");
        assert_eq!(
            default_extract_folder_name("archive.tar.zip"),
            "archive.tar"
        );

        let dir = TestDir::new("archive-naming");
        let file = dir.path().join("notes.md");
        let dotfile = dir.path().join(".env");
        let folder = dir.path().join("src.v2");
        let app = dir.path().join("MyApp.app");
        fs::write(&file, b"hi").expect("write file");
        fs::write(&dotfile, b"KEY=1").expect("write dotfile");
        fs::create_dir(&folder).expect("create folder");
        fs::create_dir(&app).expect("create app");

        assert_eq!(
            default_compress_name(std::slice::from_ref(&file)),
            "notes.zip"
        );
        assert_eq!(default_compress_name(&[dotfile]), ".env.zip");
        assert_eq!(
            default_compress_name(std::slice::from_ref(&folder)),
            "src.v2.zip"
        );
        assert_eq!(default_compress_name(&[app]), "MyApp.zip");
        assert_eq!(default_compress_name(&[file, folder]), "Archive.zip");
    }

    #[test]
    fn encrypted_zip_precheck_detects_encrypted_entries() {
        let dir = TestDir::new("archive-encrypted-check");
        let plain_zip = dir.path().join("plain.zip");
        let enc_zip = dir.path().join("secret.zip");
        fs::write(
            &plain_zip,
            build_synthetic_zip(&[("a.txt", b"hello", false)]),
        )
        .expect("write plain");
        fs::write(&enc_zip, build_synthetic_zip(&[("a.txt", b"hello", true)]))
            .expect("write encrypted");

        assert!(!is_encrypted_zip(&plain_zip));
        assert!(is_encrypted_zip(&enc_zip));

        let control = TransferControl::new();
        let outcome = extract_archive_with_control(&enc_zip, &control);
        match outcome {
            OpOutcome::Error(msg) => assert!(
                msg.contains("password-protected"),
                "expected password-protected notice, got: {msg}"
            ),
            other => panic!("expected encrypted zip error, got {other:?}"),
        }
    }

    #[test]
    fn compress_single_file_directory_app_and_collision_auto_renames() {
        let dir = TestDir::new("archive-compress-single");
        let file = dir.path().join("notes.md");
        fs::write(&file, b"hello zeropane").expect("write notes");
        let folder = dir.path().join("project");
        fs::create_dir(&folder).expect("create folder");
        fs::write(folder.join("main.rs"), b"fn main() {}").expect("write main.rs");
        let app = dir.path().join("Demo.app");
        fs::create_dir_all(app.join("Contents")).expect("create app");
        fs::write(app.join("Contents/Info.plist"), b"<plist/>").expect("write plist");

        let control = TransferControl::new();
        let first =
            compress_entries_with_control(std::slice::from_ref(&file), dir.path(), &control);
        assert_eq!(
            first,
            OpOutcome::Archived {
                output_path: dir.path().join("notes.zip"),
                item_count: 1,
            }
        );
        assert!(dir.path().join("notes.zip").is_file());

        // Compressing again auto-renames to `notes 2.zip` without overwriting `notes.zip`.
        let second = compress_entries_with_control(&[file], dir.path(), &control);
        assert_eq!(
            second,
            OpOutcome::Archived {
                output_path: dir.path().join("notes 2.zip"),
                item_count: 1,
            }
        );

        let folder_zip = compress_entries_with_control(&[folder], dir.path(), &control);
        assert_eq!(
            folder_zip,
            OpOutcome::Archived {
                output_path: dir.path().join("project.zip"),
                item_count: 1,
            }
        );

        let app_zip = compress_entries_with_control(&[app], dir.path(), &control);
        assert_eq!(
            app_zip,
            OpOutcome::Archived {
                output_path: dir.path().join("Demo.zip"),
                item_count: 1,
            }
        );
    }

    #[test]
    fn compress_multi_selection_creates_archive_zip_and_extracts_wrapped_folder() {
        let dir = TestDir::new("archive-compress-multi");
        let a = dir.path().join("alpha.txt");
        let b = dir.path().join("beta");
        fs::write(&a, b"alpha body").expect("write alpha");
        fs::create_dir(&b).expect("create beta");
        fs::write(b.join("inside.txt"), b"beta body").expect("write inside");

        let control = TransferControl::new();
        let archived = compress_entries_with_control(&[a, b], dir.path(), &control);
        let archive_path = match archived {
            OpOutcome::Archived {
                output_path,
                item_count,
            } => {
                assert_eq!(item_count, 2);
                assert_eq!(output_path, dir.path().join("Archive.zip"));
                output_path
            }
            other => panic!("expected Archived outcome, got {other:?}"),
        };

        // Extracting a multi-root Archive.zip wraps its contents into `Archive/`.
        let extracted = extract_archive_with_control(&archive_path, &control);
        let out_dir = match extracted {
            OpOutcome::Extracted {
                output_path,
                archive_name,
            } => {
                assert_eq!(archive_name, "Archive.zip");
                assert_eq!(output_path, dir.path().join("Archive"));
                output_path
            }
            other => panic!("expected Extracted outcome, got {other:?}"),
        };
        assert_eq!(
            fs::read(out_dir.join("alpha.txt")).expect("read alpha"),
            b"alpha body"
        );
        assert_eq!(
            fs::read(out_dir.join("beta/inside.txt")).expect("read beta/inside"),
            b"beta body"
        );

        // Extracting a second time auto-renames to `Archive 2/`.
        let extracted_again = extract_archive_with_control(&archive_path, &control);
        assert_eq!(
            extracted_again,
            OpOutcome::Extracted {
                output_path: dir.path().join("Archive 2"),
                archive_name: "Archive.zip".to_owned(),
            }
        );

        // No hidden temporary staging files or directories remain.
        for entry in fs::read_dir(dir.path()).expect("read dir") {
            let name = entry
                .expect("entry")
                .file_name()
                .to_string_lossy()
                .into_owned();
            assert!(
                !name.starts_with(".zeropane-"),
                "temp staging artifact leaked: {name}"
            );
        }
    }

    #[test]
    fn extract_single_root_unwraps_directly_and_handles_collisions() {
        let dir = TestDir::new("archive-extract-single");
        let src_dir = dir.path().join("bundle");
        fs::create_dir(&src_dir).expect("create bundle");
        fs::write(src_dir.join("readme.txt"), b"single folder").expect("write readme");

        let control = TransferControl::new();
        let archived =
            compress_entries_with_control(std::slice::from_ref(&src_dir), dir.path(), &control);
        let zip_path = match archived {
            OpOutcome::Archived { output_path, .. } => output_path,
            other => panic!("expected Archived, got {other:?}"),
        };

        // `bundle` already exists, so single-root unwrap must auto-rename to `bundle 2` without
        // creating nested `bundle 2/bundle`.
        let extracted = extract_archive_with_control(&zip_path, &control);
        assert_eq!(
            extracted,
            OpOutcome::Extracted {
                output_path: dir.path().join("bundle 2"),
                archive_name: "bundle.zip".to_owned(),
            }
        );
        assert_eq!(
            fs::read(dir.path().join("bundle 2/readme.txt")).expect("read unwrapped"),
            b"single folder"
        );
        assert!(!dir.path().join("bundle 2/bundle").exists());

        // Single-file archive unwraps directly to the file (and auto-renames on collision).
        let single_zip = dir.path().join("solo.zip");
        fs::write(
            &single_zip,
            build_synthetic_zip(&[("report.txt", b"ok", false)]),
        )
        .expect("write solo.zip");
        let first_file = extract_archive_with_control(&single_zip, &control);
        assert_eq!(
            first_file,
            OpOutcome::Extracted {
                output_path: dir.path().join("report.txt"),
                archive_name: "solo.zip".to_owned(),
            }
        );
        let second_file = extract_archive_with_control(&single_zip, &control);
        assert_eq!(
            second_file,
            OpOutcome::Extracted {
                output_path: dir.path().join("report 2.txt"),
                archive_name: "solo.zip".to_owned(),
            }
        );
    }

    #[test]
    fn extract_empty_and_corrupt_zips_fail_cleanly_without_artifacts() {
        let dir = TestDir::new("archive-edge-cases");
        let empty_zip = dir.path().join("empty.zip");
        let corrupt_zip = dir.path().join("corrupt.zip");
        fs::write(&empty_zip, build_synthetic_zip(&[])).expect("write empty");
        fs::write(&corrupt_zip, b"not a zip archive at all").expect("write corrupt");

        let control = TransferControl::new();
        assert_eq!(
            extract_archive_with_control(&empty_zip, &control),
            OpOutcome::NoOp("\"empty.zip\" is empty".to_owned())
        );

        match extract_archive_with_control(&corrupt_zip, &control) {
            OpOutcome::Error(msg) => assert!(msg.contains("Could not extract \"corrupt.zip\"")),
            other => panic!("expected Error for corrupt zip, got {other:?}"),
        }

        for entry in fs::read_dir(dir.path()).expect("read dir") {
            let name = entry
                .expect("entry")
                .file_name()
                .to_string_lossy()
                .into_owned();
            assert!(!name.starts_with(".zeropane-"), "staging leaked: {name}");
        }
    }

    #[test]
    fn pre_cancelled_and_mid_process_cancellation_clean_up_promptly() {
        let dir = TestDir::new("archive-cancel");
        let file = dir.path().join("doc.txt");
        fs::write(&file, b"content").expect("write doc");

        let pre_cancelled = TransferControl::new();
        pre_cancelled.cancel();
        assert_eq!(
            compress_entries_with_control(&[file], dir.path(), &pre_cancelled),
            OpOutcome::Cancelled
        );
        assert!(!dir.path().join("doc.zip").exists());

        // Mid-process cancellation kills the child promptly via `run_command_cancellable`.
        let mid_control = TransferControl::new();
        let trigger = mid_control.clone();
        let handle = thread::spawn(move || {
            thread::sleep(Duration::from_millis(60));
            trigger.cancel();
        });
        let started = std::time::Instant::now();
        let res = run_command_cancellable(
            Path::new("/bin/sleep"),
            &[OsStr::new("5")],
            None,
            &mid_control,
            &mut |_| {},
        );
        let elapsed = started.elapsed();
        handle.join().expect("join trigger");
        assert!(matches!(res, Err(ArchiveExecError::Cancelled)));
        assert!(
            elapsed < Duration::from_secs(2),
            "expected prompt kill on cancel, took {elapsed:?}"
        );

        // TempPathGuard removes read-only nested staging trees cleanly on drop.
        let ro_stage = dir.path().join(".zeropane-extract-stage-ro");
        let nested = ro_stage.join("locked");
        fs::create_dir_all(&nested).expect("create nested");
        fs::write(nested.join("inner.txt"), b"x").expect("write inner");
        fs::set_permissions(&nested, fs::Permissions::from_mode(0o555)).expect("chmod 555");
        {
            let _guard = TempPathGuard::new(ro_stage.clone());
        }
        assert!(!ro_stage.exists());
    }

    #[test]
    fn parse_ditto_verbose_line_separates_progress_from_real_errors() {
        assert_eq!(
            parse_ditto_verbose_line(">>> Copying /tmp/src "),
            DittoVerboseLine::ProgressNoise
        );
        assert_eq!(
            parse_ditto_verbose_line("copying file ./src/a.txt ... "),
            DittoVerboseLine::ProgressNoise
        );
        assert_eq!(
            parse_ditto_verbose_line("copying symlink ./link ... "),
            DittoVerboseLine::ProgressNoise
        );
        assert_eq!(
            parse_ditto_verbose_line("linked ./link"),
            DittoVerboseLine::Linked
        );
        assert_eq!(
            parse_ditto_verbose_line("65536 bytes for ./src/sub/b.bin"),
            DittoVerboseLine::Bytes {
                bytes: 65536,
                is_macosx: false,
            }
        );
        assert_eq!(
            parse_ditto_verbose_line("163 bytes for __MACOSX/src/._a.txt__"),
            DittoVerboseLine::Bytes {
                bytes: 163,
                is_macosx: true,
            }
        );
        assert_eq!(
            parse_ditto_verbose_line("ditto: Couldn't read PKZip signature"),
            DittoVerboseLine::Error("ditto: Couldn't read PKZip signature".to_owned())
        );
    }

    #[test]
    fn compress_and_extract_emit_determinate_byte_and_file_progress() {
        let dir = TestDir::new("archive-live-progress");
        let folder = dir.path().join("pkg");
        fs::create_dir(&folder).expect("create pkg");
        fs::write(folder.join("one.bin"), vec![b'a'; 16_384]).expect("write one");
        fs::write(folder.join("two.bin"), vec![b'b'; 32_768]).expect("write two");

        let control = TransferControl::new();
        let mut compress_snaps = Vec::new();
        let archived = compress_entries_with_progress(
            std::slice::from_ref(&folder),
            dir.path(),
            &control,
            |snap| compress_snaps.push(snap.clone()),
        );
        let zip_path = match archived {
            OpOutcome::Archived { output_path, .. } => output_path,
            other => panic!("expected Archived, got {other:?}"),
        };
        assert!(
            compress_snaps
                .iter()
                .any(|s| s.bytes_total == Some(16_384 + 32_768)),
            "expected determinate pre-scan total in compress progress snapshots: {compress_snaps:?}"
        );

        let mut extract_snaps = Vec::new();
        let extracted = extract_archive_with_progress(&zip_path, &control, |snap| {
            extract_snaps.push(snap.clone());
        });
        assert!(matches!(extracted, OpOutcome::Extracted { .. }));
        assert!(
            extract_snaps
                .iter()
                .any(|s| s.bytes_total.is_some_and(|t| t >= 16_384 + 32_768)),
            "expected determinate Central Directory byte total in extract progress: {extract_snaps:?}"
        );
    }
}
