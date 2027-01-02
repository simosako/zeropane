//! Bounded pure-Rust ZIP / ZIP64 Central Directory parser shared by archive operations,
//! Quick Look previews, and future read-only virtual `.zip` browsing.
//!
//! Performs zero payload decompression and enforces strict byte and entry bounds so malformed or
//! huge archives remain fast and low-memory.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::fs::compare_names_case_insensitive;

pub(crate) const ZIP_EOCD_SIG: u32 = 0x0605_4b50;
pub(crate) const ZIP64_LOCATOR_SIG: u32 = 0x0706_4b50;
pub(crate) const ZIP64_EOCD_SIG: u32 = 0x0606_4b50;
pub(crate) const ZIP_CD_HEADER_SIG: u32 = 0x0201_4b50;
pub(crate) const ZIP64_EXTRA_ID: u16 = 0x0001;
pub(crate) const ZIP_EXTENDED_TIMESTAMP_EXTRA_ID: u16 = 0x5455;

const ZIP_EOCD_MIN_LEN: usize = 22;
const ZIP_MAX_COMMENT_LEN: usize = 65_535;
const ZIP64_LOCATOR_LEN: usize = 20;
const ZIP64_EOCD_MIN_LEN: usize = 56;
const ZIP_CD_HEADER_LEN: usize = 46;

/// Maximum Central Directory bytes inspected by bounded precheck and preview reads (4 MiB).
pub(crate) const DEFAULT_CD_MAX_BYTES: usize = 4 * 1024 * 1024;

/// Returns `true` when `name` has a non-empty stem followed by a case-insensitive `.zip` suffix.
#[must_use]
pub fn is_zip_name(name: &str) -> bool {
    let bytes = name.as_bytes();
    bytes.len() > 4
        && bytes
            .last_chunk::<4>()
            .is_some_and(|suffix| suffix.eq_ignore_ascii_case(b".zip"))
}

#[derive(Debug)]
pub(crate) enum ZipReadError {
    Io(std::io::Error),
    Invalid(&'static str),
}

impl From<std::io::Error> for ZipReadError {
    fn from(err: std::io::Error) -> Self {
        Self::Io(err)
    }
}

/// Human-readable label for a ZIP compression method code.
#[must_use]
pub(crate) fn compression_method_name(method: u16) -> String {
    match method {
        0 => "Store".to_owned(),
        8 => "Deflate".to_owned(),
        9 => "Deflate64".to_owned(),
        12 => "BZip2".to_owned(),
        14 => "LZMA".to_owned(),
        93 => "Zstd".to_owned(),
        95 => "XZ".to_owned(),
        99 => "AES Encrypted".to_owned(),
        other => format!("Method {other}"),
    }
}

/// Summary metadata for a single Central Directory entry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ZipIndexEntry {
    pub path: String,
    pub is_dir: bool,
    pub uncompressed_size: u64,
    pub compressed_size: u64,
    pub encrypted: bool,
    pub compression_method: u16,
    pub crc32: u32,
    /// Absolute byte offset of the Local File Header within the archive file (including any
    /// prepended SFX stub delta).
    pub local_header_offset: u64,
    /// Modification timestamp decoded from ZIP Extended Timestamp (`0x5455`) when present,
    /// falling back to the MS-DOS date/time fields in the Central Directory header.
    pub modified: Option<SystemTime>,
    /// POSIX `st_mode` bits extracted from Unix/macOS `external_attrs` when available.
    pub unix_mode: Option<u32>,
    /// `true` when `unix_mode` identifies a POSIX symbolic link (`0o120_000`).
    pub is_symlink: bool,
}

/// Bounded Central Directory listing result.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ZipIndexSummary {
    pub entries: Vec<ZipIndexEntry>,
    pub total_entries: u64,
    pub total_uncompressed: u64,
    pub total_compressed: u64,
    pub has_encrypted: bool,
    pub truncated: bool,
    pub cd_capped: bool,
    /// Offset delta applied when an SFX stub precedes the ZIP payload (`0` for standard `.zip`).
    #[cfg(test)]
    pub sfx_delta: u64,
}

/// Lightweight metadata extracted from a `.zip` Central Directory without decompressing payloads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ZipPrecheck {
    pub is_empty: bool,
    pub has_encrypted: bool,
    /// Exact total uncompressed bytes across all Central Directory entries when not capped.
    pub total_uncompressed: Option<u64>,
}

struct ZipCentralDirectorySpec {
    total_entries: u64,
    cd_size: u64,
    cd_offset: u64,
    cd_end_bound: u64,
}

/// Fast single-pass bounded check inspecting a `.zip` archive's Central Directory to detect empty
/// or password-protected archives and obtain uncompressed byte totals before spawning `ditto`.
#[must_use]
pub(crate) fn inspect_zip_precheck(path: &Path) -> Option<ZipPrecheck> {
    let mut file = File::open(path).ok()?;
    let summary = read_zip_central_directory_ordered(&mut file, 0, DEFAULT_CD_MAX_BYTES).ok()?;
    Some(ZipPrecheck {
        is_empty: summary.total_entries == 0,
        has_encrypted: summary.has_encrypted,
        total_uncompressed: (!summary.cd_capped && summary.total_uncompressed > 0)
            .then_some(summary.total_uncompressed),
    })
}

/// Reads a `.zip` / ZIP64 Central Directory from `file` under strict `max_entries` and
/// `max_cd_bytes` bounds, returning entries sorted case-insensitively by raw archive path.
pub(crate) fn read_zip_central_directory_with_limits(
    file: &mut File,
    max_entries: usize,
    max_cd_bytes: usize,
) -> Result<ZipIndexSummary, ZipReadError> {
    let mut summary = read_zip_central_directory_ordered(file, max_entries, max_cd_bytes)?;
    summary
        .entries
        .sort_by(|a, b| compare_names_case_insensitive(&a.path, &b.path));
    Ok(summary)
}

/// Reads a `.zip` / ZIP64 Central Directory from `file` under strict `max_entries` and
/// `max_cd_bytes` bounds, preserving the archive's original Central Directory entry order so
/// virtual filesystem builders can apply deterministic last-entry-wins semantics.
pub(crate) fn read_zip_central_directory_ordered(
    file: &mut File,
    max_entries: usize,
    max_cd_bytes: usize,
) -> Result<ZipIndexSummary, ZipReadError> {
    let file_len = file.metadata()?.len();
    let spec = locate_zip_central_directory(file, file_len)?;
    read_zip_central_directory_from_spec(file, &spec, max_entries, max_cd_bytes)
}

fn read_zip_central_directory_from_spec(
    file: &mut File,
    spec: &ZipCentralDirectorySpec,
    max_entries: usize,
    max_cd_bytes: usize,
) -> Result<ZipIndexSummary, ZipReadError> {
    if spec.total_entries == 0 {
        return Ok(ZipIndexSummary {
            entries: Vec::new(),
            total_entries: 0,
            total_uncompressed: 0,
            total_compressed: 0,
            has_encrypted: false,
            truncated: false,
            cd_capped: false,
            #[cfg(test)]
            sfx_delta: 0,
        });
    }

    if spec.cd_size > spec.cd_end_bound {
        return Err(ZipReadError::Invalid(
            "ZIP Central Directory exceeds archive size",
        ));
    }

    let cd_capped = spec.cd_size > max_cd_bytes as u64;
    let read_len = spec.cd_size.min(max_cd_bytes as u64) as usize;
    let (cd_buf, sfx_delta) = read_central_directory_bytes(file, spec, read_len)?;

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
        let compression_method = read_u16_le(&cd_buf, cursor + 10)
            .ok_or(ZipReadError::Invalid("Truncated ZIP header"))?;
        let dos_time = read_u16_le(&cd_buf, cursor + 12)
            .ok_or(ZipReadError::Invalid("Truncated ZIP header"))?;
        let dos_date = read_u16_le(&cd_buf, cursor + 14)
            .ok_or(ZipReadError::Invalid("Truncated ZIP header"))?;
        let crc32 = read_u32_le(&cd_buf, cursor + 16)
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
        let local_header_offset_u32 = read_u32_le(&cd_buf, cursor + 42)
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

        let extra_slice = &cd_buf[extra_start..comment_start];
        let (uncompressed_size, compressed_size, raw_local_offset) = if uncomp_u32 == u32::MAX
            || comp_u32 == u32::MAX
            || local_header_offset_u32 == u32::MAX
        {
            resolve_zip64_entry_fields(extra_slice, uncomp_u32, comp_u32, local_header_offset_u32)?
        } else {
            (
                u64::from(uncomp_u32),
                u64::from(comp_u32),
                u64::from(local_header_offset_u32),
            )
        };
        let local_header_offset = raw_local_offset
            .checked_add(sfx_delta)
            .ok_or(ZipReadError::Invalid("ZIP local header offset overflow"))?;

        let encrypted = (flags & 0x0001) != 0 || (flags & 0x0040) != 0;
        total_uncompressed = total_uncompressed.saturating_add(uncompressed_size);
        total_compressed = total_compressed.saturating_add(compressed_size);
        has_encrypted |= encrypted;

        if entries.len() < max_entries {
            let path = String::from_utf8_lossy(&cd_buf[name_start..extra_start]).into_owned();
            let host_os = version_made_by >> 8;
            let unix_mode = if matches!(host_os, 3 | 19) {
                let raw_mode = external_attrs >> 16;
                (raw_mode != 0).then_some(raw_mode)
            } else {
                None
            };
            let is_symlink = unix_mode.is_some_and(|mode| (mode & 0o170_000) == 0o120_000);
            let is_unix_dir = unix_mode.is_some_and(|mode| (mode & 0o170_000) == 0o040_000);
            let is_dos_dir = matches!(host_os, 0 | 10 | 14) && (external_attrs & 0x10) != 0;
            let is_dir = !is_symlink
                && (path.ends_with('/') || path.ends_with('\\') || is_unix_dir || is_dos_dir);
            let modified = parse_extended_timestamp_mtime(extra_slice)
                .or_else(|| dos_datetime_to_system_time(dos_date, dos_time));
            entries.push(ZipIndexEntry {
                path,
                is_dir,
                uncompressed_size,
                compressed_size,
                encrypted,
                compression_method,
                crc32,
                local_header_offset,
                modified,
                unix_mode,
                is_symlink,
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

    Ok(ZipIndexSummary {
        entries,
        total_entries: spec.total_entries,
        total_uncompressed,
        total_compressed,
        has_encrypted,
        truncated,
        cd_capped,
        #[cfg(test)]
        sfx_delta,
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
) -> Result<(Vec<u8>, u64), ZipReadError> {
    let mut buf = vec![0u8; read_len];

    // Verify the entire declared Central Directory fits within `cd_end_bound`, even when
    // `read_len` is capped below `spec.cd_size`.
    if spec
        .cd_offset
        .checked_add(spec.cd_size)
        .is_some_and(|end| end <= spec.cd_end_bound)
    {
        file.seek(SeekFrom::Start(spec.cd_offset))?;
        file.read_exact(&mut buf)?;
        if read_u32_le(&buf, 0) == Some(ZIP_CD_HEADER_SIG) {
            return Ok((buf, 0));
        }
    }

    // Handle prepended SFX stubs where `cd_offset` is relative to archive start rather than 0.
    let Some(sfx_offset) = spec.cd_end_bound.checked_sub(spec.cd_size) else {
        return Err(ZipReadError::Invalid(
            "Invalid ZIP Central Directory offset",
        ));
    };
    if sfx_offset > spec.cd_offset
        && sfx_offset
            .checked_add(read_len as u64)
            .is_some_and(|end| end <= spec.cd_end_bound)
    {
        file.seek(SeekFrom::Start(sfx_offset))?;
        file.read_exact(&mut buf)?;
        if read_u32_le(&buf, 0) == Some(ZIP_CD_HEADER_SIG) {
            return Ok((buf, sfx_offset - spec.cd_offset));
        }
    }

    Err(ZipReadError::Invalid(
        "Invalid ZIP Central Directory header",
    ))
}

fn resolve_zip64_entry_fields(
    extra: &[u8],
    uncomp_u32: u32,
    comp_u32: u32,
    local_offset_u32: u32,
) -> Result<(u64, u64, u64), ZipReadError> {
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
                let val = read_u64_le(block, off)
                    .ok_or(ZipReadError::Invalid("Truncated ZIP64 extra field"))?;
                off += 8;
                val
            } else {
                u64::from(comp_u32)
            };
            let local_offset = if local_offset_u32 == u32::MAX {
                read_u64_le(block, off)
                    .ok_or(ZipReadError::Invalid("Truncated ZIP64 extra field"))?
            } else {
                u64::from(local_offset_u32)
            };
            return Ok((uncompressed, compressed, local_offset));
        }

        pos = data_end;
    }

    Err(ZipReadError::Invalid("Missing ZIP64 extra field"))
}

/// Parses the Info-ZIP Extended Timestamp (`0x5455`) extra field modification time, if present.
fn parse_extended_timestamp_mtime(extra: &[u8]) -> Option<SystemTime> {
    let mut pos = 0usize;
    while pos.saturating_add(4) <= extra.len() {
        let header_id = read_u16_le(extra, pos)?;
        let data_size = usize::from(read_u16_le(extra, pos + 2)?);
        let data_start = pos + 4;
        let data_end = data_start.checked_add(data_size)?;
        if data_end > extra.len() {
            return None;
        }

        if header_id == ZIP_EXTENDED_TIMESTAMP_EXTRA_ID {
            let block = &extra[data_start..data_end];
            let flags = *block.first()?;
            if (flags & 0x01) != 0 && block.len() >= 5 {
                let raw = i32::from_le_bytes(block[1..5].try_into().ok()?);
                return if raw >= 0 {
                    UNIX_EPOCH.checked_add(Duration::from_secs(raw as u64))
                } else {
                    UNIX_EPOCH.checked_sub(Duration::from_secs(u64::from(raw.unsigned_abs())))
                };
            }
            return None;
        }

        pos = data_end;
    }
    None
}

/// Converts MS-DOS packed date/time fields into a UTC [`SystemTime`], returning `None` when
/// unset or out of range.
fn dos_datetime_to_system_time(dos_date: u16, dos_time: u16) -> Option<SystemTime> {
    if dos_date == 0 && dos_time == 0 {
        return None;
    }
    let year = 1980 + i64::from((dos_date >> 9) & 0x7f);
    let month = u32::from((dos_date >> 5) & 0x0f);
    let day = u32::from(dos_date & 0x1f);
    let hour = u64::from((dos_time >> 11) & 0x1f);
    let minute = u64::from((dos_time >> 5) & 0x3f);
    let second = u64::from(dos_time & 0x1f) * 2;

    if !(1..=12).contains(&month)
        || day == 0
        || day > days_in_month(year, month)
        || hour >= 24
        || minute >= 60
        || second >= 60
    {
        return None;
    }

    let days = days_from_civil(year, month, day);
    if days < 0 {
        return None;
    }
    let total_secs = (days as u64)
        .checked_mul(86_400)?
        .checked_add(hour * 3_600 + minute * 60 + second)?;
    UNIX_EPOCH.checked_add(Duration::from_secs(total_secs))
}

const fn is_leap_year(year: i64) -> bool {
    (year % 4 == 0 && year % 100 != 0) || (year % 400 == 0)
}

const fn days_in_month(year: i64, month: u32) -> u32 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            if is_leap_year(year) {
                29
            } else {
                28
            }
        }
        _ => 0,
    }
}

/// Inverse of Howard Hinnant's `civil_from_days`: converts `(year, month, day)` to days since
/// 1970-01-01.
const fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let y = year - if month <= 2 { 1 } else { 0 };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = (y - era * 400) as u64;
    let m = month as u64;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + (day as u64) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + (doe as i64) - 719_468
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::TestDir;
    use std::io::Write;

    #[derive(Clone)]
    struct SyntheticCdEntry<'a> {
        name: &'a str,
        host_os: u8,
        flags: u16,
        compression_method: u16,
        dos_time: u16,
        dos_date: u16,
        crc32: u32,
        compressed_size: u64,
        uncompressed_size: u64,
        local_header_offset: u64,
        external_attrs: u32,
        extra: Vec<u8>,
        force_zip64_extra: bool,
    }

    impl<'a> SyntheticCdEntry<'a> {
        fn file(name: &'a str) -> Self {
            Self {
                name,
                host_os: 3, // Unix
                flags: 0,
                compression_method: 8,
                dos_time: (14 << 11) | (30 << 5) | (20 / 2), // 14:30:20
                dos_date: ((2025 - 1980) << 9) | (6 << 5) | 15, // 2025-06-15
                crc32: 0xdead_beef,
                compressed_size: 42,
                uncompressed_size: 128,
                local_header_offset: 64,
                external_attrs: (0o100_644u32) << 16,
                extra: Vec::new(),
                force_zip64_extra: false,
            }
        }
    }

    fn build_synthetic_zip(
        entries: &[SyntheticCdEntry<'_>],
        sfx_prefix: &[u8],
        use_zip64_eocd: bool,
    ) -> Vec<u8> {
        let mut buf = Vec::new();
        buf.extend_from_slice(sfx_prefix);

        let cd_offset = buf.len() as u64 - sfx_prefix.len() as u64;
        let cd_start_abs = buf.len();

        for entry in entries {
            let mut extra = entry.extra.clone();
            let need_uncomp64 =
                entry.force_zip64_extra || entry.uncompressed_size >= u64::from(u32::MAX);
            let need_comp64 =
                entry.force_zip64_extra || entry.compressed_size >= u64::from(u32::MAX);
            let need_off64 =
                entry.force_zip64_extra || entry.local_header_offset >= u64::from(u32::MAX);
            if need_uncomp64 || need_comp64 || need_off64 {
                let mut z64 = Vec::new();
                if need_uncomp64 {
                    z64.extend_from_slice(&entry.uncompressed_size.to_le_bytes());
                }
                if need_comp64 {
                    z64.extend_from_slice(&entry.compressed_size.to_le_bytes());
                }
                if need_off64 {
                    z64.extend_from_slice(&entry.local_header_offset.to_le_bytes());
                }
                extra.extend_from_slice(&ZIP64_EXTRA_ID.to_le_bytes());
                extra.extend_from_slice(&(z64.len() as u16).to_le_bytes());
                extra.extend_from_slice(&z64);
            }

            let uncomp_u32 = if need_uncomp64 {
                u32::MAX
            } else {
                entry.uncompressed_size as u32
            };
            let comp_u32 = if need_comp64 {
                u32::MAX
            } else {
                entry.compressed_size as u32
            };
            let off_u32 = if need_off64 {
                u32::MAX
            } else {
                entry.local_header_offset as u32
            };

            let name_bytes = entry.name.as_bytes();
            buf.extend_from_slice(&ZIP_CD_HEADER_SIG.to_le_bytes());
            buf.extend_from_slice(&((u16::from(entry.host_os) << 8) | 20).to_le_bytes());
            buf.extend_from_slice(&20u16.to_le_bytes());
            buf.extend_from_slice(&entry.flags.to_le_bytes());
            buf.extend_from_slice(&entry.compression_method.to_le_bytes());
            buf.extend_from_slice(&entry.dos_time.to_le_bytes());
            buf.extend_from_slice(&entry.dos_date.to_le_bytes());
            buf.extend_from_slice(&entry.crc32.to_le_bytes());
            buf.extend_from_slice(&comp_u32.to_le_bytes());
            buf.extend_from_slice(&uncomp_u32.to_le_bytes());
            buf.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
            buf.extend_from_slice(&(extra.len() as u16).to_le_bytes());
            buf.extend_from_slice(&0u16.to_le_bytes()); // comment len
            buf.extend_from_slice(&0u16.to_le_bytes()); // disk start
            buf.extend_from_slice(&0u16.to_le_bytes()); // internal attrs
            buf.extend_from_slice(&entry.external_attrs.to_le_bytes());
            buf.extend_from_slice(&off_u32.to_le_bytes());
            buf.extend_from_slice(name_bytes);
            buf.extend_from_slice(&extra);
        }

        let cd_size = (buf.len() - cd_start_abs) as u64;
        if use_zip64_eocd {
            let zip64_eocd_offset = buf.len() as u64;
            buf.extend_from_slice(&ZIP64_EOCD_SIG.to_le_bytes());
            buf.extend_from_slice(&44u64.to_le_bytes());
            buf.extend_from_slice(&45u16.to_le_bytes());
            buf.extend_from_slice(&45u16.to_le_bytes());
            buf.extend_from_slice(&0u32.to_le_bytes()); // disk
            buf.extend_from_slice(&0u32.to_le_bytes()); // cd start disk
            buf.extend_from_slice(&(entries.len() as u64).to_le_bytes());
            buf.extend_from_slice(&(entries.len() as u64).to_le_bytes());
            buf.extend_from_slice(&cd_size.to_le_bytes());
            buf.extend_from_slice(&(cd_start_abs as u64).to_le_bytes());

            // ZIP64 EOCD Locator
            buf.extend_from_slice(&ZIP64_LOCATOR_SIG.to_le_bytes());
            buf.extend_from_slice(&0u32.to_le_bytes());
            buf.extend_from_slice(&zip64_eocd_offset.to_le_bytes());
            buf.extend_from_slice(&1u32.to_le_bytes());

            // Classic EOCD with ZIP64 sentinels
            buf.extend_from_slice(&ZIP_EOCD_SIG.to_le_bytes());
            buf.extend_from_slice(&0u16.to_le_bytes());
            buf.extend_from_slice(&0u16.to_le_bytes());
            buf.extend_from_slice(&u16::MAX.to_le_bytes());
            buf.extend_from_slice(&u16::MAX.to_le_bytes());
            buf.extend_from_slice(&u32::MAX.to_le_bytes());
            buf.extend_from_slice(&u32::MAX.to_le_bytes());
            buf.extend_from_slice(&0u16.to_le_bytes());
        } else {
            buf.extend_from_slice(&ZIP_EOCD_SIG.to_le_bytes());
            buf.extend_from_slice(&0u16.to_le_bytes());
            buf.extend_from_slice(&0u16.to_le_bytes());
            buf.extend_from_slice(&(entries.len() as u16).to_le_bytes());
            buf.extend_from_slice(&(entries.len() as u16).to_le_bytes());
            buf.extend_from_slice(&(cd_size as u32).to_le_bytes());
            buf.extend_from_slice(&(cd_offset as u32).to_le_bytes());
            buf.extend_from_slice(&0u16.to_le_bytes());
        }

        buf
    }

    fn make_extended_timestamp_extra(unix_secs: i32) -> Vec<u8> {
        let mut extra = Vec::new();
        extra.extend_from_slice(&ZIP_EXTENDED_TIMESTAMP_EXTRA_ID.to_le_bytes());
        extra.extend_from_slice(&5u16.to_le_bytes());
        extra.push(0x01); // mtime flag
        extra.extend_from_slice(&unix_secs.to_le_bytes());
        extra
    }

    #[test]
    fn parses_standard_zip_metadata_dos_and_extended_timestamps_and_symlinks() {
        let dir = TestDir::new("zip-index-std");
        let zip_path = dir.path().join("sample.zip");

        let mut file_dos = SyntheticCdEntry::file("docs/readme.txt");
        file_dos.compression_method = 8;
        file_dos.crc32 = 0x1234_5678;
        file_dos.local_header_offset = 100;

        let mut file_ext_ts = SyntheticCdEntry::file("bin/tool");
        file_ext_ts.compression_method = 0;
        file_ext_ts.crc32 = 0xabcd_ef01;
        file_ext_ts.local_header_offset = 512;
        file_ext_ts.external_attrs = (0o100_755u32) << 16;
        file_ext_ts.extra = make_extended_timestamp_extra(1_700_000_000);

        let mut symlink = SyntheticCdEntry::file("bin/current");
        symlink.host_os = 19; // macOS
        symlink.external_attrs = (0o120_777u32) << 16;
        symlink.local_header_offset = 900;

        let data = build_synthetic_zip(&[file_dos, file_ext_ts, symlink], &[], false);
        File::create(&zip_path)
            .expect("create zip")
            .write_all(&data)
            .expect("write zip");

        let mut f = File::open(&zip_path).expect("open zip");
        let summary = read_zip_central_directory_ordered(&mut f, 100, DEFAULT_CD_MAX_BYTES)
            .expect("parse standard zip");

        assert_eq!(summary.sfx_delta, 0);
        assert_eq!(summary.entries.len(), 3);

        let e0 = &summary.entries[0];
        assert_eq!(e0.path, "docs/readme.txt");
        assert_eq!(e0.compression_method, 8);
        assert_eq!(e0.crc32, 0x1234_5678);
        assert_eq!(e0.local_header_offset, 100);
        assert_eq!(e0.unix_mode, Some(0o100_644));
        assert!(!e0.is_symlink);
        assert!(!e0.is_dir);
        let expected_dos = UNIX_EPOCH
            + Duration::from_secs(
                (days_from_civil(2025, 6, 15) as u64) * 86_400 + 14 * 3_600 + 30 * 60 + 20,
            );
        assert_eq!(e0.modified, Some(expected_dos));

        let e1 = &summary.entries[1];
        assert_eq!(e1.path, "bin/tool");
        assert_eq!(e1.compression_method, 0);
        assert_eq!(e1.crc32, 0xabcd_ef01);
        assert_eq!(e1.local_header_offset, 512);
        assert_eq!(e1.unix_mode, Some(0o100_755));
        assert_eq!(
            e1.modified,
            Some(UNIX_EPOCH + Duration::from_secs(1_700_000_000))
        );

        let e2 = &summary.entries[2];
        assert_eq!(e2.path, "bin/current");
        assert!(e2.is_symlink);
        assert!(!e2.is_dir);
        assert_eq!(e2.unix_mode, Some(0o120_777));
        assert_eq!(e2.local_header_offset, 900);
    }

    #[test]
    fn parses_zip64_local_header_offset_and_sizes() {
        let dir = TestDir::new("zip-index-zip64");
        let zip_path = dir.path().join("huge.zip");

        let mut big = SyntheticCdEntry::file("large.bin");
        big.uncompressed_size = 5_000_000_000;
        big.compressed_size = 4_500_000_000;
        big.local_header_offset = 6_000_000_123;
        big.force_zip64_extra = true;

        let data = build_synthetic_zip(&[big], &[], true);
        File::create(&zip_path)
            .expect("create zip64")
            .write_all(&data)
            .expect("write zip64");

        let mut f = File::open(&zip_path).expect("open zip64");
        let summary = read_zip_central_directory_with_limits(&mut f, 100, DEFAULT_CD_MAX_BYTES)
            .expect("parse zip64");

        assert_eq!(summary.entries.len(), 1);
        let entry = &summary.entries[0];
        assert_eq!(entry.uncompressed_size, 5_000_000_000);
        assert_eq!(entry.compressed_size, 4_500_000_000);
        assert_eq!(entry.local_header_offset, 6_000_000_123);
    }

    #[test]
    fn parses_sfx_stub_delta_into_local_header_offset() {
        let dir = TestDir::new("zip-index-sfx");
        let zip_path = dir.path().join("installer.zip");

        let mut entry = SyntheticCdEntry::file("payload.dat");
        entry.local_header_offset = 128;

        let sfx_stub = vec![0x90u8; 256];
        let data = build_synthetic_zip(&[entry], &sfx_stub, false);
        File::create(&zip_path)
            .expect("create sfx zip")
            .write_all(&data)
            .expect("write sfx zip");

        let mut f = File::open(&zip_path).expect("open sfx zip");
        let summary = read_zip_central_directory_ordered(&mut f, 100, DEFAULT_CD_MAX_BYTES)
            .expect("parse sfx zip");

        assert_eq!(summary.sfx_delta, 256);
        assert_eq!(summary.entries.len(), 1);
        assert_eq!(summary.entries[0].local_header_offset, 128 + 256);
    }

    #[test]
    fn compression_method_name_covers_common_and_unknown_methods() {
        assert_eq!(compression_method_name(0), "Store");
        assert_eq!(compression_method_name(8), "Deflate");
        assert_eq!(compression_method_name(93), "Zstd");
        assert_eq!(compression_method_name(99), "AES Encrypted");
        assert_eq!(compression_method_name(77), "Method 77");
    }
}
