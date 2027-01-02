//! Quick Look `.zip` archive preview adapter built on the shared [`crate::zip_index`] parser.

use std::fs::File;
use std::path::Path;
use std::time::SystemTime;

use crate::fs::EntryKind;
use crate::zip_index::{self, ZipReadError};

use super::{
    ARCHIVE_CD_MAX_BYTES, ARCHIVE_PREVIEW_MAX_ENTRIES, ArchiveEntry, ArchivePreview,
    PreviewOutcome, PreviewPayload, format_read_error, load_metadata_outcome,
};

#[cfg(test)]
pub(super) use crate::zip_index::{
    ZIP_CD_HEADER_SIG, ZIP_EOCD_SIG, ZIP64_EOCD_SIG, ZIP64_EXTRA_ID, ZIP64_LOCATOR_SIG,
};

/// Inspects a `.zip` file off-thread by reading only its Central Directory under strict bounds.
#[must_use]
pub(super) fn load_zip_preview(
    path: &Path,
    kind_label: &'static str,
    home_dir: Option<&Path>,
    now: SystemTime,
) -> PreviewOutcome {
    if super::is_non_regular_special_file(path) {
        return load_metadata_outcome(
            path,
            EntryKind::File,
            "Special file",
            home_dir,
            now,
            Some("Special files (pipes, sockets, or devices) cannot be previewed.".to_owned()),
            false,
        );
    }

    let mut file = match File::open(path) {
        Ok(file) => file,
        Err(err) => {
            return PreviewOutcome::error(path, kind_label, None, format_read_error(path, &err));
        }
    };

    let file_size = file.metadata().ok().map(|m| m.len());

    match read_zip_central_directory_with_limits(
        &mut file,
        ARCHIVE_PREVIEW_MAX_ENTRIES,
        ARCHIVE_CD_MAX_BYTES,
    ) {
        Ok(archive) => PreviewOutcome::new(
            path,
            kind_label,
            file_size,
            PreviewPayload::Archive(archive),
        ),
        Err(ZipReadError::Invalid(reason)) => load_metadata_outcome(
            path,
            EntryKind::File,
            kind_label,
            home_dir,
            now,
            Some(format!("Unable to inspect ZIP archive: {reason}.")),
            false,
        ),
        Err(ZipReadError::Io(err)) => {
            PreviewOutcome::error(path, kind_label, file_size, format_read_error(path, &err))
        }
    }
}

pub(super) fn read_zip_central_directory_with_limits(
    file: &mut File,
    max_entries: usize,
    max_cd_bytes: usize,
) -> Result<ArchivePreview, ZipReadError> {
    let summary =
        zip_index::read_zip_central_directory_with_limits(file, max_entries, max_cd_bytes)?;
    let entries = summary
        .entries
        .into_iter()
        .map(|entry| ArchiveEntry {
            path: entry.path,
            is_dir: entry.is_dir,
            uncompressed_size: entry.uncompressed_size,
            compressed_size: entry.compressed_size,
            encrypted: entry.encrypted,
        })
        .collect();
    Ok(ArchivePreview {
        entries,
        total_entries: summary.total_entries,
        total_uncompressed: summary.total_uncompressed,
        total_compressed: summary.total_compressed,
        has_encrypted: summary.has_encrypted,
        truncated: summary.truncated,
    })
}
