//! Bounded pure-Rust ZIP / ZIP64 Central Directory parser shared by archive operations,
//! Quick Look previews, and future read-only virtual `.zip` browsing.
//!
//! Performs zero payload decompression and enforces strict byte and entry bounds so malformed or
//! huge archives remain fast and low-memory.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

use crate::fs::compare_names_case_insensitive;

pub(crate) const ZIP_EOCD_SIG: u32 = 0x0605_4b50;
pub(crate) const ZIP64_LOCATOR_SIG: u32 = 0x0706_4b50;
pub(crate) const ZIP64_EOCD_SIG: u32 = 0x0606_4b50;
pub(crate) const ZIP_CD_HEADER_SIG: u32 = 0x0201_4b50;
pub(crate) const ZIP64_EXTRA_ID: u16 = 0x0001;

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

/// Summary metadata for a single Central Directory entry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ZipIndexEntry {
    pub path: String,
    pub is_dir: bool,
    pub uncompressed_size: u64,
    pub compressed_size: u64,
    pub encrypted: bool,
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
    #[allow(dead_code)]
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
    let summary =
        read_zip_central_directory_with_limits(&mut file, 0, DEFAULT_CD_MAX_BYTES).ok()?;
    Some(ZipPrecheck {
        is_empty: summary.total_entries == 0,
        has_encrypted: summary.has_encrypted,
        total_uncompressed: (!summary.cd_capped && summary.total_uncompressed > 0)
            .then_some(summary.total_uncompressed),
    })
}

/// Reads a `.zip` / ZIP64 Central Directory from `file` under strict `max_entries` and
/// `max_cd_bytes` bounds.
pub(crate) fn read_zip_central_directory_with_limits(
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
            let is_dos_dir = matches!(host_os, 0 | 10 | 14) && (external_attrs & 0x10) != 0;
            let is_dir = path.ends_with('/') || path.ends_with('\\') || is_unix_dir || is_dos_dir;
            entries.push(ZipIndexEntry {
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

    entries.sort_by(|a, b| compare_names_case_insensitive(&a.path, &b.path));

    Ok(ZipIndexSummary {
        entries,
        total_entries: spec.total_entries,
        total_uncompressed,
        total_compressed,
        has_encrypted,
        truncated,
        cd_capped,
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
