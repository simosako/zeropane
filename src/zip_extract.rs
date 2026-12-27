//! Bounded pure-Rust streaming ZIP payload decompression, integrity verification, and safe
//! selective extraction.
//!
//! Seeks directly to each entry's Local File Header using Central Directory offsets indexed by
//! [`crate::zip_fs`], decompresses `Store` (`0`) and `Deflate` (`8`) payloads in bounded memory via
//! `rune-deflate`, verifies exact decompressed lengths and IEEE 802.3 CRC-32 checksums, and
//! enforces strict output caps and symlink traversal safety.

use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::os::unix::fs::{PermissionsExt, symlink as unix_symlink};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use rune_deflate::{Crc32, Decoder, DeflateError, Format};

use crate::location::{Location, RemotePath, ZipPath};
use crate::ops::{
    self, ConflictInfo, ConflictResolution, OpOutcome, TransferControl, TransferKind,
    TransferProgress,
};
use crate::remote_ops;
use crate::ssh::session::{RemoteFsBackend, RemoteFsError};
use crate::ssh::sftp::SftpAttrs;
use crate::zip_fs::{self, ZipArchiveIndex, ZipIndexCache, ZipSubtreePlan, ZipVirtualNode};
use crate::zip_index;

/// ZIP Local File Header signature (`PK\x03\x04`).
pub(crate) const ZIP_LOCAL_HEADER_SIG: u32 = 0x0403_4b50;

const ZIP_LOCAL_HEADER_LEN: usize = 30;

/// Streaming read buffer size (`16 KiB`) providing prompt cooperative cancellation checks.
const STREAM_CHUNK_SIZE: usize = 16 * 1024;

/// Streaming extraction copy buffer size (`64 KiB`).
const EXTRACT_CHUNK_SIZE: usize = 64 * 1024;

/// Maximum uncompressed byte size for automatic in-memory Quick Look image previews (`4 MiB`).
pub(crate) const ZIP_IMAGE_PREVIEW_MAX_BYTES: u64 = 4 * 1024 * 1024;

/// Maximum decompressed byte size for archived symbolic link targets (`4 KiB`).
pub(crate) const MAX_SYMLINK_TARGET_BYTES: usize = 4 * 1024;

/// Extra output headroom above `max_bytes` when inflating a bounded prefix so a single RFC 1951
/// stored block (`<= 65535` bytes) or LZ77 back-reference straddling the prefix boundary does not
/// abort prematurely before the caller collects `max_bytes + 1` bytes.
const PREFIX_INFLATE_HEADROOM: usize = 65_536;

/// Errors returned while validating or streaming a `.zip` entry payload.
#[derive(Debug)]
pub(crate) enum ZipPayloadError {
    Encrypted,
    UnsupportedMethod(u16),
    InvalidHeader(&'static str),
    SizeMismatch { expected: u64, actual: u64 },
    SizeLimitExceeded { limit: u64 },
    CrcMismatch { expected: u32, actual: u32 },
    InvalidSymlinkTarget(String),
    Cancelled,
    Io(io::Error),
}

impl From<io::Error> for ZipPayloadError {
    fn from(err: io::Error) -> Self {
        Self::Io(err)
    }
}

impl fmt::Display for ZipPayloadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Encrypted => {
                f.write_str("Encrypted ZIP entries are not supported (no password decryption)")
            }
            Self::UnsupportedMethod(method) => {
                let name = zip_index::compression_method_name(*method);
                write!(f, "Unsupported ZIP compression method: {name}")
            }
            Self::InvalidHeader(reason) => f.write_str(reason),
            Self::SizeMismatch { expected, actual } => write!(
                f,
                "ZIP entry size mismatch (expected {expected} bytes, got {actual})"
            ),
            Self::SizeLimitExceeded { limit } => {
                write!(
                    f,
                    "ZIP entry exceeded decompressed size limit ({limit} bytes)"
                )
            }
            Self::CrcMismatch { expected, actual } => write!(
                f,
                "ZIP integrity check failed (CRC-32 mismatch: expected {expected:#010x}, got {actual:#010x})"
            ),
            Self::InvalidSymlinkTarget(reason) => write!(f, "Unsafe ZIP symbolic link: {reason}"),
            Self::Cancelled => f.write_str("Operation cancelled"),
            Self::Io(err) => write!(f, "{err}"),
        }
    }
}

/// Result of a bounded prefix read from a `.zip` entry (used by Quick Look text/rich previews).
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct ZipPrefixRead {
    pub bytes: Vec<u8>,
    pub truncated: bool,
}

/// Streaming reader over a single `Store` or `Deflate` `.zip` entry payload.
pub(crate) enum ZipEntryStream<'a> {
    Store(io::Take<&'a mut File>),
    Deflate(Box<Decoder<io::Take<&'a mut File>>>),
}

impl Read for ZipEntryStream<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match self {
            Self::Store(reader) => reader.read(buf),
            Self::Deflate(decoder) => decoder.read(buf),
        }
    }
}

/// Validates the Local File Header for `node` and returns a bounded streaming reader positioned at
/// the entry's compressed payload.
pub(crate) fn open_entry_stream<'a>(
    file: &'a mut File,
    file_len: u64,
    node: &ZipVirtualNode,
    max_output_bytes: usize,
) -> Result<ZipEntryStream<'a>, ZipPayloadError> {
    if node.encrypted {
        return Err(ZipPayloadError::Encrypted);
    }
    if !matches!(node.compression_method, 0 | 8) {
        return Err(ZipPayloadError::UnsupportedMethod(node.compression_method));
    }

    let hdr_end = node
        .local_header_offset
        .checked_add(ZIP_LOCAL_HEADER_LEN as u64)
        .ok_or(ZipPayloadError::InvalidHeader(
            "ZIP local file header offset overflow",
        ))?;
    if hdr_end > file_len {
        return Err(ZipPayloadError::InvalidHeader(
            "ZIP local file header exceeds archive bounds",
        ));
    }

    file.seek(SeekFrom::Start(node.local_header_offset))?;
    let mut hdr = [0u8; ZIP_LOCAL_HEADER_LEN];
    file.read_exact(&mut hdr)?;

    let sig = u32::from_le_bytes([hdr[0], hdr[1], hdr[2], hdr[3]]);
    if sig != ZIP_LOCAL_HEADER_SIG {
        return Err(ZipPayloadError::InvalidHeader(
            "Invalid ZIP local file header signature",
        ));
    }

    let local_flags = u16::from_le_bytes([hdr[6], hdr[7]]);
    if (local_flags & 0x0001) != 0 || (local_flags & 0x0040) != 0 {
        return Err(ZipPayloadError::Encrypted);
    }

    let local_name_len = u64::from(u16::from_le_bytes([hdr[26], hdr[27]]));
    let local_extra_len = u64::from(u16::from_le_bytes([hdr[28], hdr[29]]));
    let payload_start = hdr_end
        .checked_add(local_name_len)
        .and_then(|v| v.checked_add(local_extra_len))
        .ok_or(ZipPayloadError::InvalidHeader(
            "ZIP payload offset overflow",
        ))?;
    let payload_end =
        payload_start
            .checked_add(node.compressed_size)
            .ok_or(ZipPayloadError::InvalidHeader(
                "ZIP payload length overflow",
            ))?;
    if payload_end > file_len {
        return Err(ZipPayloadError::InvalidHeader(
            "ZIP entry payload exceeds archive bounds",
        ));
    }

    file.seek(SeekFrom::Start(payload_start))?;

    match node.compression_method {
        0 => {
            if node.compressed_size != node.uncompressed_size {
                return Err(ZipPayloadError::InvalidHeader(
                    "Stored ZIP entry compressed and uncompressed sizes differ",
                ));
            }
            if node.uncompressed_size > max_output_bytes as u64 {
                return Err(ZipPayloadError::SizeLimitExceeded {
                    limit: max_output_bytes as u64,
                });
            }
            Ok(ZipEntryStream::Store(
                Read::by_ref(file).take(node.compressed_size),
            ))
        }
        8 => Ok(ZipEntryStream::Deflate(Box::new(Decoder::with_limit(
            Read::by_ref(file).take(node.compressed_size),
            Format::Raw,
            max_output_bytes,
        )))),
        other => Err(ZipPayloadError::UnsupportedMethod(other)),
    }
}

/// Streaming reader adapter that enforces exact Central Directory uncompressed length and IEEE
/// 802.3 CRC-32 checksum verification as bytes are consumed.
pub(crate) struct CrcCheckedZipReader<'a> {
    inner: ZipEntryStream<'a>,
    expected_size: u64,
    expected_crc: u32,
    bytes_read: u64,
    crc: Crc32,
    verified: bool,
}

impl<'a> CrcCheckedZipReader<'a> {
    pub(crate) fn open(
        file: &'a mut File,
        file_len: u64,
        node: &ZipVirtualNode,
    ) -> Result<Self, ZipPayloadError> {
        let max_output = usize::try_from(node.uncompressed_size).map_err(|_| {
            ZipPayloadError::SizeLimitExceeded {
                limit: usize::MAX as u64,
            }
        })?;
        let inner = open_entry_stream(file, file_len, node, max_output)?;
        Ok(Self {
            inner,
            expected_size: node.uncompressed_size,
            expected_crc: node.crc32,
            bytes_read: 0,
            crc: Crc32::new(),
            verified: false,
        })
    }

    pub(crate) fn verify_complete(&self) -> Result<(), ZipPayloadError> {
        if self.bytes_read != self.expected_size {
            return Err(ZipPayloadError::SizeMismatch {
                expected: self.expected_size,
                actual: self.bytes_read,
            });
        }
        let actual_crc = self.crc.checksum();
        if actual_crc != self.expected_crc {
            return Err(ZipPayloadError::CrcMismatch {
                expected: self.expected_crc,
                actual: actual_crc,
            });
        }
        Ok(())
    }
}

impl Read for CrcCheckedZipReader<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        match self.inner.read(buf) {
            Ok(0) => {
                if !self.verified {
                    self.verify_complete().map_err(|err| {
                        io::Error::new(io::ErrorKind::InvalidData, err.to_string())
                    })?;
                    self.verified = true;
                }
                Ok(0)
            }
            Ok(n) => {
                self.bytes_read = self.bytes_read.saturating_add(n as u64);
                if self.bytes_read > self.expected_size {
                    let err = ZipPayloadError::SizeLimitExceeded {
                        limit: self.expected_size,
                    };
                    return Err(io::Error::new(io::ErrorKind::InvalidData, err.to_string()));
                }
                self.crc.update(&buf[..n]);
                Ok(n)
            }
            Err(err) => {
                if is_output_limit_exceeded(&err) {
                    let limit_err = ZipPayloadError::SizeLimitExceeded {
                        limit: self.expected_size,
                    };
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        limit_err.to_string(),
                    ));
                }
                Err(err)
            }
        }
    }
}

/// Reads at most `max_bytes` decompressed bytes from `node`, stopping early as soon as
/// `max_bytes + 1` bytes are produced without inflating the remainder of larger entries.
///
/// When the full entry fits within `max_bytes`, verifies both exact uncompressed length and
/// IEEE 802.3 CRC-32 checksum.
pub(crate) fn read_entry_prefix(
    file: &mut File,
    file_len: u64,
    node: &ZipVirtualNode,
    max_bytes: usize,
    is_cancelled: &dyn Fn() -> bool,
) -> Result<ZipPrefixRead, ZipPayloadError> {
    if is_cancelled() {
        return Err(ZipPayloadError::Cancelled);
    }

    let target_len = max_bytes.saturating_add(1);
    let inflate_limit = match node.compression_method {
        // Store never inflates beyond `compressed_size`; pass the full declared size so
        // `open_entry_stream` accepts entries larger than `max_bytes`, then stop reading at
        // `target_len`.
        0 => usize::try_from(node.uncompressed_size).unwrap_or(usize::MAX),
        _ => target_len.saturating_add(PREFIX_INFLATE_HEADROOM),
    };
    let mut stream = open_entry_stream(file, file_len, node, inflate_limit)?;

    let mut out = Vec::with_capacity(
        usize::try_from(node.uncompressed_size)
            .unwrap_or(target_len)
            .min(target_len),
    );
    let mut crc = Crc32::new();
    let mut chunk = [0u8; STREAM_CHUNK_SIZE];

    while out.len() < target_len {
        if is_cancelled() {
            return Err(ZipPayloadError::Cancelled);
        }
        let want = (target_len - out.len()).min(chunk.len());
        match stream.read(&mut chunk[..want]) {
            Ok(0) => break,
            Ok(n) => {
                out.extend_from_slice(&chunk[..n]);
                crc.update(&chunk[..n]);
            }
            Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
            Err(err) if is_output_limit_exceeded(&err) => {
                out.truncate(max_bytes);
                return Ok(ZipPrefixRead {
                    bytes: out,
                    truncated: true,
                });
            }
            Err(err) => return Err(ZipPayloadError::Io(err)),
        }
    }

    if out.len() > max_bytes {
        out.truncate(max_bytes);
        return Ok(ZipPrefixRead {
            bytes: out,
            truncated: true,
        });
    }

    let actual_len = out.len() as u64;
    if actual_len != node.uncompressed_size {
        return Err(ZipPayloadError::SizeMismatch {
            expected: node.uncompressed_size,
            actual: actual_len,
        });
    }
    let actual_crc = crc.checksum();
    if actual_crc != node.crc32 {
        return Err(ZipPayloadError::CrcMismatch {
            expected: node.crc32,
            actual: actual_crc,
        });
    }

    Ok(ZipPrefixRead {
        bytes: out,
        truncated: false,
    })
}

/// Decompresses the full payload of `node` into memory strictly bounded by `max_bytes`, verifying
/// exact uncompressed length and IEEE 802.3 CRC-32 checksum with cooperative cancellation.
pub(crate) fn read_entry_bytes_bounded(
    file: &mut File,
    file_len: u64,
    node: &ZipVirtualNode,
    max_bytes: u64,
    is_cancelled: &dyn Fn() -> bool,
) -> Result<Vec<u8>, ZipPayloadError> {
    if is_cancelled() {
        return Err(ZipPayloadError::Cancelled);
    }
    if node.encrypted {
        return Err(ZipPayloadError::Encrypted);
    }
    if !matches!(node.compression_method, 0 | 8) {
        return Err(ZipPayloadError::UnsupportedMethod(node.compression_method));
    }
    if node.uncompressed_size > max_bytes {
        return Err(ZipPayloadError::SizeLimitExceeded { limit: max_bytes });
    }

    let cap = usize::try_from(node.uncompressed_size)
        .map_err(|_| ZipPayloadError::SizeLimitExceeded { limit: max_bytes })?;
    let mut stream = open_entry_stream(file, file_len, node, cap)?;
    let mut out = Vec::with_capacity(cap);
    let mut crc = Crc32::new();
    let mut chunk = [0u8; STREAM_CHUNK_SIZE];

    loop {
        if is_cancelled() {
            return Err(ZipPayloadError::Cancelled);
        }
        match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => {
                if (out.len() as u64).saturating_add(n as u64) > node.uncompressed_size {
                    return Err(ZipPayloadError::SizeLimitExceeded {
                        limit: node.uncompressed_size,
                    });
                }
                out.extend_from_slice(&chunk[..n]);
                crc.update(&chunk[..n]);
            }
            Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
            Err(err) if is_output_limit_exceeded(&err) => {
                return Err(ZipPayloadError::SizeLimitExceeded {
                    limit: node.uncompressed_size,
                });
            }
            Err(err) => return Err(ZipPayloadError::Io(err)),
        }
    }

    let actual_len = out.len() as u64;
    if actual_len != node.uncompressed_size {
        return Err(ZipPayloadError::SizeMismatch {
            expected: node.uncompressed_size,
            actual: actual_len,
        });
    }
    let actual_crc = crc.checksum();
    if actual_crc != node.crc32 {
        return Err(ZipPayloadError::CrcMismatch {
            expected: node.crc32,
            actual: actual_crc,
        });
    }

    Ok(out)
}

/// Decompresses and validates an archived symbolic link target payload (`<= 4 KiB`, valid UTF-8,
/// non-empty, no NUL bytes).
pub(crate) fn read_symlink_target(
    file: &mut File,
    file_len: u64,
    node: &ZipVirtualNode,
    is_cancelled: &dyn Fn() -> bool,
) -> Result<String, ZipPayloadError> {
    let bytes = read_entry_bytes_bounded(
        file,
        file_len,
        node,
        MAX_SYMLINK_TARGET_BYTES as u64,
        is_cancelled,
    )?;
    if bytes.is_empty() {
        return Err(ZipPayloadError::InvalidSymlinkTarget(
            "empty symlink target".to_owned(),
        ));
    }
    if bytes.contains(&0) {
        return Err(ZipPayloadError::InvalidSymlinkTarget(
            "symlink target contains NUL byte".to_owned(),
        ));
    }
    String::from_utf8(bytes).map_err(|_| {
        ZipPayloadError::InvalidSymlinkTarget("symlink target is not valid UTF-8".to_owned())
    })
}

/// Returns `true` when `target` is a safe relative symbolic link whose lexical traversal from the
/// parent directory of `rel_entry_path` never escapes the extracted root directory.
///
/// Rejects empty targets, NUL bytes, absolute targets (starting with `/`), and any `..` traversal
/// climbing above the extracted root (`depth < 0`).
#[must_use]
pub(crate) fn is_safe_relative_symlink(rel_entry_path: &str, target: &str) -> bool {
    if target.is_empty() || target.contains('\0') || target.starts_with('/') {
        return false;
    }

    let mut depth: usize = rel_entry_path.rsplit_once('/').map_or(0, |(parent, _)| {
        parent
            .split('/')
            .filter(|seg| !seg.is_empty() && *seg != ".")
            .count()
    });

    for component in target.split('/') {
        match component {
            "" | "." => {}
            ".." => {
                if depth == 0 {
                    return false;
                }
                depth -= 1;
            }
            _ => {
                depth = depth.saturating_add(1);
            }
        }
    }

    true
}

fn is_output_limit_exceeded(err: &io::Error) -> bool {
    err.get_ref()
        .and_then(|inner| inner.downcast_ref::<DeflateError>())
        .is_some_and(|e| matches!(e, DeflateError::OutputLimitExceeded { .. }))
}

/// Masks archived POSIX permission bits to safe `0o777` values (stripping setuid, setgid, and
/// sticky bits), falling back to `0o644` when unset.
#[must_use]
fn safe_file_mode(unix_mode: Option<u32>) -> u32 {
    unix_mode.map_or(0o644, |m| m & 0o777)
}

/// Masks archived POSIX directory permission bits to safe `0o777` values, falling back to `0o755`.
#[must_use]
fn safe_dir_mode(unix_mode: Option<u32>) -> u32 {
    unix_mode.map_or(0o755, |m| m & 0o777)
}

fn system_time_to_unix_u32(ts: Option<SystemTime>) -> Option<u32> {
    ts.and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .and_then(|d| u32::try_from(d.as_secs()).ok())
}

/// Loads a fresh [`ZipArchiveIndex`], opens the archive file, and verifies its `(len, mtime)`
/// fingerprint matches the open handle (retrying once if modified concurrently).
fn open_validated_archive(
    zip_cache: &Mutex<ZipIndexCache>,
    archive: &Path,
) -> Result<(Arc<ZipArchiveIndex>, File, u64), String> {
    for attempt in 0..2 {
        let index = zip_fs::load_or_get_archive_index(zip_cache, archive)?;
        let file = File::open(archive).map_err(|err| {
            format!(
                "Cannot open {}: {}",
                crate::fs::entry_display_name(archive),
                ops::concise_io_error(&err)
            )
        })?;
        let meta = file.metadata().map_err(|err| {
            format!(
                "Cannot stat {}: {}",
                crate::fs::entry_display_name(archive),
                ops::concise_io_error(&err)
            )
        })?;
        let len = meta.len();
        let modified = meta.modified().ok();
        if len == index.fingerprint.len && modified == index.fingerprint.modified {
            return Ok((index, file, len));
        }
        if let Ok(mut guard) = zip_cache.lock() {
            guard.invalidate_archive(archive);
        }
        if attempt == 1 {
            return Err("ZIP archive changed on disk during extraction".to_owned());
        }
    }
    Err("ZIP archive changed on disk during extraction".to_owned())
}

enum ExtractFailure {
    Cancelled,
    DestinationAlreadyExists(String),
    Message(String),
}

impl From<ZipPayloadError> for ExtractFailure {
    fn from(err: ZipPayloadError) -> Self {
        match err {
            ZipPayloadError::Cancelled => Self::Cancelled,
            other => Self::Message(other.to_string()),
        }
    }
}

impl From<RemoteFsError> for ExtractFailure {
    fn from(err: RemoteFsError) -> Self {
        match err {
            RemoteFsError::Cancelled => Self::Cancelled,
            RemoteFsError::Message(msg) => Self::Message(msg),
        }
    }
}

/// Selectively extracts a single file, symbolic link, or virtual folder subtree from a local
/// `.zip` archive directly into a local directory off the UI thread.
#[must_use]
pub(crate) fn extract_zip_to_local(
    zip_cache: &Mutex<ZipIndexCache>,
    zip_src: &ZipPath,
    dst_dir: &Path,
    resolution: Option<ConflictResolution>,
    control: &TransferControl,
    on_progress: &mut dyn FnMut(&TransferProgress),
) -> OpOutcome {
    if control.is_cancelled() {
        return OpOutcome::Cancelled;
    }

    let (index, mut archive_file, file_len) =
        match open_validated_archive(zip_cache, &zip_src.archive) {
            Ok(v) => v,
            Err(err) => return OpOutcome::Error(err),
        };

    let Some(plan) = index.collect_subtree(&zip_src.inner_path) else {
        return OpOutcome::Error(format!(
            "Entry not found in ZIP archive: {}",
            zip_src.archive_relative_label()
        ));
    };

    let target_name = match ops::validate_entry_name(&plan.root.name) {
        Ok(name) => name.to_owned(),
        Err(msg) => return OpOutcome::Error(msg),
    };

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
                "Cannot access destination {}: {}",
                crate::fs::entry_display_name(dst_dir),
                ops::concise_io_error(&err)
            ));
        }
    }

    let target = dst_dir.join(&target_name);
    let existing = match fs::symlink_metadata(&target) {
        Ok(_) => true,
        Err(err) if err.kind() == io::ErrorKind::NotFound => false,
        Err(err) => {
            return OpOutcome::Error(format!(
                "Cannot inspect destination \"{}\": {}",
                target_name,
                ops::concise_io_error(&err)
            ));
        }
    };

    let (final_dst, overwritten) = match (existing, resolution) {
        (false, _) => (target, false),
        (true, None) => {
            return OpOutcome::Conflict(ConflictInfo {
                kind: TransferKind::Copy,
                src: Location::Zip(zip_src.clone()),
                dst_dir: Location::Local(dst_dir.to_path_buf()),
                target_name,
                allow_overwrite: true,
            });
        }
        (true, Some(ConflictResolution::KeepBoth)) => (
            ops::unique_sibling_path(dst_dir, &target_name, plan.root.is_dir),
            false,
        ),
        (true, Some(ConflictResolution::Overwrite)) => (target, true),
    };

    let mut progress = TransferProgress {
        bytes_done: 0,
        bytes_total: Some(plan.total_uncompressed_bytes),
        files_done: 0,
        current_entry_name: Some(target_name.clone()),
    };
    on_progress(&progress);

    let result = if overwritten {
        let stage = ops::unique_temp_path(dst_dir, ".zeropane-stage");
        let backup = ops::unique_temp_path(dst_dir, ".zeropane-backup");
        let stage_res = extract_subtree_to_local_path(
            &mut archive_file,
            file_len,
            &plan,
            &stage,
            control,
            &mut progress,
            on_progress,
        );
        match stage_res {
            Ok(()) if control.is_cancelled() => {
                let _ = ops::remove_partial_entry(&stage);
                Err(ExtractFailure::Cancelled)
            }
            Ok(()) => {
                ops::replace_with_backup(&final_dst, &backup, || fs::rename(&stage, &final_dst))
                    .inspect_err(|_| {
                        let _ = ops::remove_partial_entry(&stage);
                    })
                    .map_err(|err| ExtractFailure::Message(ops::concise_io_error(&err)))
            }
            Err(err) => {
                let _ = ops::remove_partial_entry(&stage);
                Err(err)
            }
        }
    } else {
        extract_subtree_to_local_path(
            &mut archive_file,
            file_len,
            &plan,
            &final_dst,
            control,
            &mut progress,
            on_progress,
        )
        .inspect_err(|err| {
            if !matches!(err, ExtractFailure::DestinationAlreadyExists(_)) {
                let _ = ops::remove_partial_entry(&final_dst);
            }
        })
    };

    match result {
        Ok(()) => OpOutcome::Transferred {
            kind: TransferKind::Copy,
            src: Location::Zip(zip_src.clone()),
            dst: Location::Local(final_dst),
            overwritten,
        },
        Err(ExtractFailure::Cancelled) => OpOutcome::Cancelled,
        Err(ExtractFailure::DestinationAlreadyExists(msg) | ExtractFailure::Message(msg)) => {
            OpOutcome::Error(format!("Could not copy \"{target_name}\": {msg}"))
        }
    }
}

fn extract_subtree_to_local_path(
    archive_file: &mut File,
    file_len: u64,
    plan: &ZipSubtreePlan,
    dst_root: &Path,
    control: &TransferControl,
    progress: &mut TransferProgress,
    on_progress: &mut dyn FnMut(&TransferProgress),
) -> Result<(), ExtractFailure> {
    if control.is_cancelled() {
        return Err(ExtractFailure::Cancelled);
    }

    if !plan.root.is_dir {
        if plan.root.is_symlink {
            return extract_local_symlink(
                archive_file,
                file_len,
                &plan.root,
                "",
                dst_root,
                true,
                control,
                progress,
                on_progress,
            );
        }
        return extract_local_file(
            archive_file,
            file_len,
            &plan.root,
            dst_root,
            true,
            control,
            progress,
            on_progress,
        );
    }

    fs::create_dir(dst_root).map_err(|err| map_local_create_err(err, true))?;
    let _ = fs::set_permissions(
        dst_root,
        fs::Permissions::from_mode(safe_dir_mode(plan.root.unix_mode) | 0o700),
    );
    let mut dir_fixups: Vec<(PathBuf, Option<u32>, Option<SystemTime>)> = vec![(
        dst_root.to_path_buf(),
        plan.root.unix_mode,
        plan.root.modified,
    )];

    for entry in &plan.descendants {
        if control.is_cancelled() {
            return Err(ExtractFailure::Cancelled);
        }
        let entry_dst = dst_root.join(&entry.rel_path);
        // Defense in depth: verify the immediate parent is a real directory, never a symlink.
        if let Some(parent) = entry_dst.parent() {
            let parent_meta = fs::symlink_metadata(parent)
                .map_err(|err| ExtractFailure::Message(ops::concise_io_error(&err)))?;
            if !parent_meta.file_type().is_dir() {
                return Err(ExtractFailure::Message(format!(
                    "Refusing to extract through non-directory parent for \"{}\"",
                    entry.rel_path
                )));
            }
        }

        if entry.node.is_dir {
            fs::create_dir(&entry_dst).map_err(|err| map_local_create_err(err, false))?;
            let _ = fs::set_permissions(
                &entry_dst,
                fs::Permissions::from_mode(safe_dir_mode(entry.node.unix_mode) | 0o700),
            );
            dir_fixups.push((entry_dst, entry.node.unix_mode, entry.node.modified));
        } else if entry.node.is_symlink {
            extract_local_symlink(
                archive_file,
                file_len,
                &entry.node,
                &entry.rel_path,
                &entry_dst,
                false,
                control,
                progress,
                on_progress,
            )?;
        } else {
            extract_local_file(
                archive_file,
                file_len,
                &entry.node,
                &entry_dst,
                false,
                control,
                progress,
                on_progress,
            )?;
        }
    }

    // Apply directory permissions and best-effort mtime bottom-up so read-only directories do not
    // prevent populating descendants.
    for (dir_path, unix_mode, modified) in dir_fixups.into_iter().rev() {
        if let Some(mtime) = modified
            && let Ok(dir_file) = File::open(&dir_path)
        {
            let _ = dir_file.set_modified(mtime);
        }
        let _ = fs::set_permissions(
            &dir_path,
            fs::Permissions::from_mode(safe_dir_mode(unix_mode)),
        );
    }

    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn extract_local_file(
    archive_file: &mut File,
    file_len: u64,
    node: &ZipVirtualNode,
    dst: &Path,
    is_top_level: bool,
    control: &TransferControl,
    progress: &mut TransferProgress,
    on_progress: &mut dyn FnMut(&TransferProgress),
) -> Result<(), ExtractFailure> {
    if control.is_cancelled() {
        return Err(ExtractFailure::Cancelled);
    }
    progress.current_entry_name = Some(node.name.clone());

    let mut reader = CrcCheckedZipReader::open(archive_file, file_len, node)?;
    let mut writer = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(dst)
        .map_err(|err| map_local_create_err(err, is_top_level))?;

    let mut buf = [0u8; EXTRACT_CHUNK_SIZE];
    loop {
        if control.is_cancelled() {
            return Err(ExtractFailure::Cancelled);
        }
        let n = match reader.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
            Err(err) => return Err(ExtractFailure::Message(err.to_string())),
        };
        if control.is_cancelled() {
            return Err(ExtractFailure::Cancelled);
        }
        writer
            .write_all(&buf[..n])
            .map_err(|err| ExtractFailure::Message(ops::concise_io_error(&err)))?;
        progress.bytes_done = progress.bytes_done.saturating_add(n as u64);
        on_progress(progress);
    }

    if let Some(mtime) = node.modified {
        let _ = writer.set_modified(mtime);
    }
    drop(writer);
    let _ = fs::set_permissions(
        dst,
        fs::Permissions::from_mode(safe_file_mode(node.unix_mode)),
    );
    progress.files_done = progress.files_done.saturating_add(1);
    on_progress(progress);
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn extract_local_symlink(
    archive_file: &mut File,
    file_len: u64,
    node: &ZipVirtualNode,
    rel_entry_path: &str,
    dst: &Path,
    is_top_level: bool,
    control: &TransferControl,
    progress: &mut TransferProgress,
    on_progress: &mut dyn FnMut(&TransferProgress),
) -> Result<(), ExtractFailure> {
    if control.is_cancelled() {
        return Err(ExtractFailure::Cancelled);
    }
    progress.current_entry_name = Some(node.name.clone());
    let target = read_symlink_target(archive_file, file_len, node, &|| control.is_cancelled())?;
    if !is_safe_relative_symlink(rel_entry_path, &target) {
        return Err(ExtractFailure::Message(format!(
            "Unsafe ZIP symbolic link \"{}\" -> \"{target}\" escapes extraction folder",
            node.name
        )));
    }
    unix_symlink(&target, dst).map_err(|err| map_local_create_err(err, is_top_level))?;
    progress.bytes_done = progress.bytes_done.saturating_add(node.uncompressed_size);
    progress.files_done = progress.files_done.saturating_add(1);
    on_progress(progress);
    Ok(())
}

fn map_local_create_err(err: io::Error, is_top_level: bool) -> ExtractFailure {
    if is_top_level && err.kind() == io::ErrorKind::AlreadyExists {
        ExtractFailure::DestinationAlreadyExists(ops::concise_io_error(&err))
    } else {
        ExtractFailure::Message(ops::concise_io_error(&err))
    }
}

/// Selectively extracts a single file, symbolic link, or virtual folder subtree from a local
/// `.zip` archive directly to a remote SSH destination over SFTP with zero temporary local files.
#[must_use]
pub(crate) fn extract_zip_to_remote(
    backend: &dyn RemoteFsBackend,
    zip_cache: &Mutex<ZipIndexCache>,
    zip_src: &ZipPath,
    dst_dir: &RemotePath,
    resolution: Option<ConflictResolution>,
    control: &TransferControl,
    on_progress: &mut dyn FnMut(&TransferProgress),
) -> OpOutcome {
    if control.is_cancelled() {
        return OpOutcome::Cancelled;
    }

    let (index, mut archive_file, file_len) =
        match open_validated_archive(zip_cache, &zip_src.archive) {
            Ok(v) => v,
            Err(err) => return OpOutcome::Error(err),
        };

    let Some(plan) = index.collect_subtree(&zip_src.inner_path) else {
        return OpOutcome::Error(format!(
            "Entry not found in ZIP archive: {}",
            zip_src.archive_relative_label()
        ));
    };

    let target_name = match ops::validate_entry_name(&plan.root.name) {
        Ok(name) => name.to_owned(),
        Err(msg) => return OpOutcome::Error(msg),
    };

    if let Err(err) = remote_ops::ensure_remote_dir_exists(backend, dst_dir) {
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
                kind: TransferKind::Copy,
                src: Location::Zip(zip_src.clone()),
                dst_dir: Location::Ssh(dst_dir.clone()),
                target_name,
                allow_overwrite: true,
            });
        }
        (Some(_), Some(ConflictResolution::KeepBoth)) => {
            match remote_ops::unique_remote_sibling(
                backend,
                dst_dir,
                &target_name,
                plan.root.is_dir,
            ) {
                Ok(sibling) => (sibling, false),
                Err(err) => return OpOutcome::Error(err),
            }
        }
        (Some(_), Some(ConflictResolution::Overwrite)) => (target, true),
    };

    let mut progress = TransferProgress {
        bytes_done: 0,
        bytes_total: Some(plan.total_uncompressed_bytes),
        files_done: 0,
        current_entry_name: Some(target_name.clone()),
    };
    on_progress(&progress);

    let result = if overwritten {
        let stage = remote_ops::make_remote_stage_path(dst_dir, &target_name);
        let stage_res = extract_subtree_to_remote_path(
            backend,
            &mut archive_file,
            file_len,
            &plan,
            &stage,
            control,
            &mut progress,
            on_progress,
        );
        match stage_res {
            Ok(()) if control.is_cancelled() => {
                remote_ops::remove_remote_tree_best_effort(backend, &stage);
                Err(ExtractFailure::Cancelled)
            }
            Ok(()) => remote_ops::swap_remote_stage_into_target(
                backend,
                &stage,
                &final_dst,
                plan.root.is_dir,
            )
            .inspect_err(|_| remote_ops::remove_remote_tree_best_effort(backend, &stage))
            .map_err(ExtractFailure::Message),
            Err(err) => {
                remote_ops::remove_remote_tree_best_effort(backend, &stage);
                Err(err)
            }
        }
    } else {
        extract_subtree_to_remote_path(
            backend,
            &mut archive_file,
            file_len,
            &plan,
            &final_dst,
            control,
            &mut progress,
            on_progress,
        )
        .inspect_err(|_| remote_ops::remove_remote_tree_best_effort(backend, &final_dst))
    };

    match result {
        Ok(()) => OpOutcome::Transferred {
            kind: TransferKind::Copy,
            src: Location::Zip(zip_src.clone()),
            dst: Location::Ssh(final_dst),
            overwritten,
        },
        Err(ExtractFailure::Cancelled) => OpOutcome::Cancelled,
        Err(ExtractFailure::DestinationAlreadyExists(msg) | ExtractFailure::Message(msg)) => {
            OpOutcome::Error(format!("Could not copy \"{target_name}\": {msg}"))
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn extract_subtree_to_remote_path(
    backend: &dyn RemoteFsBackend,
    archive_file: &mut File,
    file_len: u64,
    plan: &ZipSubtreePlan,
    dst_root: &RemotePath,
    control: &TransferControl,
    progress: &mut TransferProgress,
    on_progress: &mut dyn FnMut(&TransferProgress),
) -> Result<(), ExtractFailure> {
    if control.is_cancelled() {
        return Err(ExtractFailure::Cancelled);
    }

    if !plan.root.is_dir {
        if plan.root.is_symlink {
            return extract_remote_symlink(
                backend,
                archive_file,
                file_len,
                &plan.root,
                "",
                dst_root,
                control,
                progress,
                on_progress,
            );
        }
        return extract_remote_file(
            backend,
            archive_file,
            file_len,
            &plan.root,
            dst_root,
            control,
            progress,
            on_progress,
        );
    }

    backend
        .mkdir(dst_root, Some(safe_dir_mode(plan.root.unix_mode) | 0o700))
        .map_err(ExtractFailure::Message)?;
    let mut dir_fixups: Vec<(RemotePath, Option<u32>, Option<SystemTime>)> =
        vec![(dst_root.clone(), plan.root.unix_mode, plan.root.modified)];

    for entry in &plan.descendants {
        if control.is_cancelled() {
            return Err(ExtractFailure::Cancelled);
        }
        let mut entry_dst = dst_root.clone();
        for seg in entry.rel_path.split('/') {
            entry_dst = entry_dst.join(seg);
        }

        if entry.node.is_dir {
            backend
                .mkdir(
                    &entry_dst,
                    Some(safe_dir_mode(entry.node.unix_mode) | 0o700),
                )
                .map_err(ExtractFailure::Message)?;
            dir_fixups.push((entry_dst, entry.node.unix_mode, entry.node.modified));
        } else if entry.node.is_symlink {
            extract_remote_symlink(
                backend,
                archive_file,
                file_len,
                &entry.node,
                &entry.rel_path,
                &entry_dst,
                control,
                progress,
                on_progress,
            )?;
        } else {
            extract_remote_file(
                backend,
                archive_file,
                file_len,
                &entry.node,
                &entry_dst,
                control,
                progress,
                on_progress,
            )?;
        }
    }

    for (dir_path, unix_mode, modified) in dir_fixups.into_iter().rev() {
        let dir_meta = SftpAttrs {
            size: None,
            permissions: Some(safe_dir_mode(unix_mode)),
            mtime: system_time_to_unix_u32(modified),
        };
        backend
            .setstat_best_effort(&dir_path, dir_meta)
            .map_err(ExtractFailure::Message)?;
    }

    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn extract_remote_file(
    backend: &dyn RemoteFsBackend,
    archive_file: &mut File,
    file_len: u64,
    node: &ZipVirtualNode,
    dst: &RemotePath,
    control: &TransferControl,
    progress: &mut TransferProgress,
    on_progress: &mut dyn FnMut(&TransferProgress),
) -> Result<(), ExtractFailure> {
    if control.is_cancelled() {
        return Err(ExtractFailure::Cancelled);
    }
    progress.current_entry_name = Some(node.name.clone());

    let mut reader = CrcCheckedZipReader::open(archive_file, file_len, node)?;
    let attrs = SftpAttrs {
        size: None,
        permissions: Some(safe_file_mode(node.unix_mode)),
        mtime: system_time_to_unix_u32(node.modified),
    };
    let mut chunk_cb = |delta: u64| {
        progress.bytes_done = progress.bytes_done.saturating_add(delta);
        on_progress(progress);
    };
    backend.upload_reader(
        &mut reader,
        dst,
        attrs,
        true,
        &|| control.is_cancelled(),
        &mut chunk_cb,
    )?;
    progress.files_done = progress.files_done.saturating_add(1);
    on_progress(progress);
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn extract_remote_symlink(
    backend: &dyn RemoteFsBackend,
    archive_file: &mut File,
    file_len: u64,
    node: &ZipVirtualNode,
    rel_entry_path: &str,
    dst: &RemotePath,
    control: &TransferControl,
    progress: &mut TransferProgress,
    on_progress: &mut dyn FnMut(&TransferProgress),
) -> Result<(), ExtractFailure> {
    if control.is_cancelled() {
        return Err(ExtractFailure::Cancelled);
    }
    progress.current_entry_name = Some(node.name.clone());
    let target = read_symlink_target(archive_file, file_len, node, &|| control.is_cancelled())?;
    if !is_safe_relative_symlink(rel_entry_path, &target) {
        return Err(ExtractFailure::Message(format!(
            "Unsafe ZIP symbolic link \"{}\" -> \"{target}\" escapes extraction folder",
            node.name
        )));
    }
    backend
        .symlink(&target, dst)
        .map_err(ExtractFailure::Message)?;
    progress.bytes_done = progress.bytes_done.saturating_add(node.uncompressed_size);
    progress.files_done = progress.files_done.saturating_add(1);
    on_progress(progress);
    Ok(())
}

#[cfg(test)]
pub(crate) mod test_helpers {
    use std::fs::File;
    use std::io::Write;
    use std::path::Path;

    use rune_deflate::{compress_raw, crc32};

    use crate::zip_extract::ZIP_LOCAL_HEADER_SIG;
    use crate::zip_index::{ZIP_CD_HEADER_SIG, ZIP_EOCD_SIG};

    pub(crate) struct ZipBuilderEntry<'a> {
        pub name: &'a str,
        pub payload: Vec<u8>,
        pub method: u16,
        pub flags: u16,
        pub unix_mode: Option<u32>,
        pub crc_override: Option<u32>,
        pub uncompressed_override: Option<u32>,
        pub compressed_override: Option<Vec<u8>>,
        pub mtime_unix: Option<i32>,
    }

    impl<'a> ZipBuilderEntry<'a> {
        pub(crate) fn stored(name: &'a str, payload: &[u8]) -> Self {
            Self {
                name,
                payload: payload.to_vec(),
                method: 0,
                flags: 0,
                unix_mode: Some(0o100_644),
                crc_override: None,
                uncompressed_override: None,
                compressed_override: None,
                mtime_unix: None,
            }
        }

        pub(crate) fn deflated(name: &'a str, payload: &[u8]) -> Self {
            Self {
                name,
                payload: payload.to_vec(),
                method: 8,
                flags: 0,
                unix_mode: Some(0o100_644),
                crc_override: None,
                uncompressed_override: None,
                compressed_override: None,
                mtime_unix: None,
            }
        }

        pub(crate) fn dir(name: &'a str) -> Self {
            Self {
                name,
                payload: Vec::new(),
                method: 0,
                flags: 0,
                unix_mode: Some(0o040_755),
                crc_override: None,
                uncompressed_override: None,
                compressed_override: None,
                mtime_unix: None,
            }
        }

        pub(crate) fn symlink(name: &'a str, target: &str) -> Self {
            Self {
                name,
                payload: target.as_bytes().to_vec(),
                method: 0,
                flags: 0,
                unix_mode: Some(0o120_777),
                crc_override: None,
                uncompressed_override: None,
                compressed_override: None,
                mtime_unix: None,
            }
        }
    }

    pub(crate) fn write_real_zip(path: &Path, entries: &[ZipBuilderEntry<'_>]) {
        let mut buf = Vec::new();
        let mut cd_records = Vec::new();

        for entry in entries {
            let local_offset = buf.len() as u32;
            let name_bytes = entry.name.as_bytes();
            let crc = entry.crc_override.unwrap_or_else(|| crc32(&entry.payload));
            let compressed = if let Some(ref raw) = entry.compressed_override {
                raw.clone()
            } else if entry.method == 8 {
                compress_raw(&entry.payload, 6)
            } else {
                entry.payload.clone()
            };
            let comp_size = compressed.len() as u32;
            let uncomp_size = entry
                .uncompressed_override
                .unwrap_or(entry.payload.len() as u32);

            let mut extra = Vec::new();
            if let Some(ts) = entry.mtime_unix {
                extra.extend_from_slice(&0x5455u16.to_le_bytes());
                extra.extend_from_slice(&5u16.to_le_bytes());
                extra.push(0x01);
                extra.extend_from_slice(&ts.to_le_bytes());
            }

            // Local File Header
            buf.extend_from_slice(&ZIP_LOCAL_HEADER_SIG.to_le_bytes());
            buf.extend_from_slice(&20u16.to_le_bytes()); // version needed
            buf.extend_from_slice(&entry.flags.to_le_bytes());
            buf.extend_from_slice(&entry.method.to_le_bytes());
            buf.extend_from_slice(&0u16.to_le_bytes()); // dos time
            buf.extend_from_slice(&0u16.to_le_bytes()); // dos date
            buf.extend_from_slice(&crc.to_le_bytes());
            buf.extend_from_slice(&comp_size.to_le_bytes());
            buf.extend_from_slice(&uncomp_size.to_le_bytes());
            buf.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
            buf.extend_from_slice(&(extra.len() as u16).to_le_bytes());
            buf.extend_from_slice(name_bytes);
            buf.extend_from_slice(&extra);
            buf.extend_from_slice(&compressed);

            // Central Directory Header
            let external_attrs = entry.unix_mode.map_or(0, |m| m << 16);
            let version_made_by = if entry.unix_mode.is_some() {
                (3u16 << 8) | 20
            } else {
                20
            };
            cd_records.extend_from_slice(&ZIP_CD_HEADER_SIG.to_le_bytes());
            cd_records.extend_from_slice(&version_made_by.to_le_bytes());
            cd_records.extend_from_slice(&20u16.to_le_bytes());
            cd_records.extend_from_slice(&entry.flags.to_le_bytes());
            cd_records.extend_from_slice(&entry.method.to_le_bytes());
            cd_records.extend_from_slice(&0u16.to_le_bytes());
            cd_records.extend_from_slice(&0u16.to_le_bytes());
            cd_records.extend_from_slice(&crc.to_le_bytes());
            cd_records.extend_from_slice(&comp_size.to_le_bytes());
            cd_records.extend_from_slice(&uncomp_size.to_le_bytes());
            cd_records.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
            cd_records.extend_from_slice(&(extra.len() as u16).to_le_bytes());
            cd_records.extend_from_slice(&0u16.to_le_bytes()); // comment len
            cd_records.extend_from_slice(&0u16.to_le_bytes()); // disk start
            cd_records.extend_from_slice(&0u16.to_le_bytes()); // internal attrs
            cd_records.extend_from_slice(&external_attrs.to_le_bytes());
            cd_records.extend_from_slice(&local_offset.to_le_bytes());
            cd_records.extend_from_slice(name_bytes);
            cd_records.extend_from_slice(&extra);
        }

        let cd_offset = buf.len() as u32;
        let cd_size = cd_records.len() as u32;
        buf.extend_from_slice(&cd_records);

        // End of Central Directory
        buf.extend_from_slice(&ZIP_EOCD_SIG.to_le_bytes());
        buf.extend_from_slice(&0u16.to_le_bytes());
        buf.extend_from_slice(&0u16.to_le_bytes());
        buf.extend_from_slice(&(entries.len() as u16).to_le_bytes());
        buf.extend_from_slice(&(entries.len() as u16).to_le_bytes());
        buf.extend_from_slice(&cd_size.to_le_bytes());
        buf.extend_from_slice(&cd_offset.to_le_bytes());
        buf.extend_from_slice(&0u16.to_le_bytes());

        File::create(path)
            .expect("create zip")
            .write_all(&buf)
            .expect("write zip");
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicBool, Ordering};

    use super::test_helpers::{ZipBuilderEntry, write_real_zip};
    use super::*;
    use crate::test_support::TestDir;
    use crate::zip_fs::{ZipIndexCache, load_or_get_archive_index};

    #[test]
    fn reads_stored_and_deflated_entries_with_crc_verification() {
        let dir = TestDir::new("zip-extract-basic");
        let zip_path = dir.path().join("sample.zip");
        let stored_data = b"Hello stored ZIP world!";
        let deflated_data = "fn main() { println!(\"hello\"); }\n".repeat(200);

        write_real_zip(
            &zip_path,
            &[
                ZipBuilderEntry::stored("stored.txt", stored_data),
                ZipBuilderEntry::deflated("src/main.rs", deflated_data.as_bytes()),
            ],
        );

        let cache = Mutex::new(ZipIndexCache::default());
        let idx = load_or_get_archive_index(&cache, &zip_path).expect("index");
        let mut file = File::open(&zip_path).expect("open zip");
        let file_len = file.metadata().expect("meta").len();

        let stored_node = idx.lookup_node("stored.txt").expect("stored node");
        let out = read_entry_bytes_bounded(&mut file, file_len, stored_node, 1024, &|| false)
            .expect("read stored");
        assert_eq!(out, stored_data);

        let deflated_node = idx.lookup_node("src/main.rs").expect("deflated node");
        let out =
            read_entry_bytes_bounded(&mut file, file_len, deflated_node, 64 * 1024, &|| false)
                .expect("read deflated");
        assert_eq!(out, deflated_data.as_bytes());
    }

    #[test]
    fn prefix_read_stops_early_and_flags_truncation_without_inflating_full_entry() {
        let dir = TestDir::new("zip-extract-prefix");
        let zip_path = dir.path().join("large.zip");
        // Highly compressible 512 KiB payload.
        let big_payload = "0123456789abcdef\n".repeat(32_000);
        let small_payload = b"short text\n";

        write_real_zip(
            &zip_path,
            &[
                ZipBuilderEntry::deflated("big.log", big_payload.as_bytes()),
                ZipBuilderEntry::stored("big_stored.log", big_payload.as_bytes()),
                ZipBuilderEntry::deflated("small.txt", small_payload),
            ],
        );

        let cache = Mutex::new(ZipIndexCache::default());
        let idx = load_or_get_archive_index(&cache, &zip_path).expect("index");
        let mut file = File::open(&zip_path).expect("open");
        let file_len = file.metadata().expect("meta").len();

        let big_node = idx.lookup_node("big.log").expect("big");
        let prefix = read_entry_prefix(&mut file, file_len, big_node, 256 * 1024, &|| false)
            .expect("prefix deflate");
        assert!(prefix.truncated);
        assert_eq!(prefix.bytes.len(), 256 * 1024);
        assert_eq!(prefix.bytes, big_payload.as_bytes()[..256 * 1024]);

        let big_stored_node = idx.lookup_node("big_stored.log").expect("big stored");
        let prefix_stored =
            read_entry_prefix(&mut file, file_len, big_stored_node, 256 * 1024, &|| false)
                .expect("prefix stored");
        assert!(prefix_stored.truncated);
        assert_eq!(prefix_stored.bytes.len(), 256 * 1024);
        assert_eq!(prefix_stored.bytes, big_payload.as_bytes()[..256 * 1024]);

        let small_node = idx.lookup_node("small.txt").expect("small");
        let prefix_small =
            read_entry_prefix(&mut file, file_len, small_node, 256 * 1024, &|| false)
                .expect("prefix small");
        assert!(!prefix_small.truncated);
        assert_eq!(prefix_small.bytes, small_payload);
    }

    #[test]
    fn detects_crc_mismatch_and_zip_bomb_output_limit_enforcement() {
        let dir = TestDir::new("zip-extract-integrity");
        let zip_path = dir.path().join("bad.zip");

        let mut bad_crc = ZipBuilderEntry::deflated("corrupt.txt", b"hello world");
        bad_crc.crc_override = Some(0x1234_5678);

        // Lying header: claims uncompressed_size = 64 bytes, actual compressed payload expands to 64 KiB.
        let bomb_payload = vec![b'A'; 64 * 1024];
        let mut bomb = ZipBuilderEntry::deflated("bomb.txt", &bomb_payload);
        bomb.uncompressed_override = Some(64);

        write_real_zip(&zip_path, &[bad_crc, bomb]);

        let cache = Mutex::new(ZipIndexCache::default());
        let idx = load_or_get_archive_index(&cache, &zip_path).expect("index");
        let mut file = File::open(&zip_path).expect("open");
        let file_len = file.metadata().expect("meta").len();

        let corrupt_node = idx.lookup_node("corrupt.txt").expect("corrupt");
        let err = read_entry_bytes_bounded(&mut file, file_len, corrupt_node, 1024, &|| false)
            .expect_err("expected CRC mismatch");
        assert!(matches!(err, ZipPayloadError::CrcMismatch { .. }), "{err}");

        let bomb_node = idx.lookup_node("bomb.txt").expect("bomb");
        let err = read_entry_bytes_bounded(&mut file, file_len, bomb_node, 1024 * 1024, &|| false)
            .expect_err("expected zip bomb size limit");
        assert!(
            matches!(err, ZipPayloadError::SizeLimitExceeded { limit: 64 }),
            "{err}"
        );
    }

    #[test]
    fn rejects_encrypted_unsupported_methods_and_oversized_reads_cleanly() {
        let dir = TestDir::new("zip-extract-reject");
        let zip_path = dir.path().join("unsupported.zip");

        let mut enc = ZipBuilderEntry::deflated("secret.txt", b"top secret");
        enc.flags = 0x0001;

        let mut zstd = ZipBuilderEntry::stored("data.zst", b"fake zstd bytes");
        zstd.method = 93; // Zstd

        let oversized = ZipBuilderEntry::deflated("huge.png", &vec![0u8; 4096]);

        write_real_zip(&zip_path, &[enc, zstd, oversized]);

        let cache = Mutex::new(ZipIndexCache::default());
        let idx = load_or_get_archive_index(&cache, &zip_path).expect("index");
        let mut file = File::open(&zip_path).expect("open");
        let file_len = file.metadata().expect("meta").len();

        let enc_node = idx.lookup_node("secret.txt").expect("enc");
        let err = read_entry_bytes_bounded(&mut file, file_len, enc_node, 1024, &|| false)
            .expect_err("encrypted");
        assert!(matches!(err, ZipPayloadError::Encrypted));

        let zstd_node = idx.lookup_node("data.zst").expect("zstd");
        let err = read_entry_bytes_bounded(&mut file, file_len, zstd_node, 1024, &|| false)
            .expect_err("zstd");
        assert!(matches!(err, ZipPayloadError::UnsupportedMethod(93)));
        assert!(err.to_string().contains("Zstd"));

        let oversized_node = idx.lookup_node("huge.png").expect("huge");
        let err = read_entry_bytes_bounded(&mut file, file_len, oversized_node, 1024, &|| false)
            .expect_err("oversized");
        assert!(matches!(
            err,
            ZipPayloadError::SizeLimitExceeded { limit: 1024 }
        ));

        // Cooperative cancellation stops before reading.
        let cancelled = AtomicBool::new(true);
        let err = read_entry_prefix(&mut file, file_len, oversized_node, 512, &|| {
            cancelled.load(Ordering::Relaxed)
        })
        .expect_err("cancelled");
        assert!(matches!(err, ZipPayloadError::Cancelled));
    }

    #[test]
    fn validates_safe_and_escaping_relative_symlinks() {
        // Safe intra-tree relative symlinks.
        assert!(is_safe_relative_symlink("link", "target.txt"));
        assert!(is_safe_relative_symlink("sub/link", "../README.md"));
        assert!(is_safe_relative_symlink("a/b/link", "../../c/d.txt"));
        assert!(is_safe_relative_symlink("a/b/link", "./sibling"));
        assert!(is_safe_relative_symlink("", "sibling.txt"));

        // Unsafe / escaping symlinks.
        assert!(!is_safe_relative_symlink("link", "/etc/passwd"));
        assert!(!is_safe_relative_symlink("link", "../outside.txt"));
        assert!(!is_safe_relative_symlink("sub/link", "../../outside.txt"));
        assert!(!is_safe_relative_symlink(
            "a/b/link",
            "../c/../../../escape"
        ));
        assert!(!is_safe_relative_symlink("", "../escape.txt"));
        assert!(!is_safe_relative_symlink("link", ""));
        assert!(!is_safe_relative_symlink("link", "bad\0target"));
    }

    #[test]
    fn extract_zip_to_local_handles_files_folders_perms_mtime_symlinks_conflicts_and_cancel() {
        use std::os::unix::fs::PermissionsExt;
        use std::time::{Duration, UNIX_EPOCH};

        let dir = TestDir::new("zip-extract-local");
        let archive = dir.path().join("release.zip");
        let out_dir = dir.path().join("out");
        fs::create_dir(&out_dir).expect("mkdir out");

        let mut script = ZipBuilderEntry::deflated("pkg/bin/run.sh", b"#!/bin/sh\necho ok\n");
        // Setuid + executable bits: setuid (`0o4000`) must be stripped, `0o755` preserved.
        script.unix_mode = Some(0o104_755);
        script.mtime_unix = Some(1_700_000_000);

        // Read-only nested directory (`0o555`) must be populated before restricting permissions.
        let mut ro_dir = ZipBuilderEntry::dir("pkg/readonly/");
        ro_dir.unix_mode = Some(0o040_555);
        let ro_file = ZipBuilderEntry::deflated("pkg/readonly/note.txt", b"immutable");

        let safe_link = ZipBuilderEntry::symlink("pkg/bin/latest", "../readonly/note.txt");
        let escape_link = ZipBuilderEntry::symlink("evil/escape", "../../etc/passwd");
        let big_payload = vec![b'Z'; 256 * 1024];
        let big_file = ZipBuilderEntry::deflated("big.bin", &big_payload);

        write_real_zip(
            &archive,
            &[
                ZipBuilderEntry::dir("pkg/"),
                ZipBuilderEntry::dir("pkg/bin/"),
                script,
                ro_dir,
                ro_file,
                safe_link,
                ZipBuilderEntry::dir("evil/"),
                escape_link,
                big_file,
            ],
        );

        let cache = Mutex::new(ZipIndexCache::default());
        let control = TransferControl::new();

        // 1. Recursive virtual folder extraction with determinate progress, safe mode, mtime, and safe symlink.
        let mut last_progress = TransferProgress::default();
        let out = extract_zip_to_local(
            &cache,
            &ZipPath::new(&archive, "pkg"),
            &out_dir,
            None,
            &control,
            &mut |p| last_progress = p.clone(),
        );
        assert_eq!(
            out,
            OpOutcome::Transferred {
                kind: TransferKind::Copy,
                src: Location::zip(&archive, "pkg"),
                dst: Location::Local(out_dir.join("pkg")),
                overwritten: false,
            }
        );
        assert_eq!(last_progress.bytes_total, Some(last_progress.bytes_done));
        assert!(last_progress.bytes_done > 0);

        let run_sh = out_dir.join("pkg/bin/run.sh");
        assert_eq!(
            fs::read(&run_sh).expect("read run.sh"),
            b"#!/bin/sh\necho ok\n"
        );
        let mode = fs::metadata(&run_sh).expect("meta").permissions().mode() & 0o7777;
        assert_eq!(mode, 0o755, "setuid bit must be stripped");
        let mtime = fs::metadata(&run_sh)
            .expect("meta")
            .modified()
            .expect("mtime");
        assert_eq!(mtime, UNIX_EPOCH + Duration::from_secs(1_700_000_000));

        assert_eq!(
            fs::read(out_dir.join("pkg/readonly/note.txt")).expect("read ro"),
            b"immutable"
        );
        let ro_mode = fs::metadata(out_dir.join("pkg/readonly"))
            .expect("ro meta")
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(ro_mode, 0o555);
        assert_eq!(
            fs::read_link(out_dir.join("pkg/bin/latest")).expect("readlink"),
            Path::new("../readonly/note.txt")
        );

        // Make readonly dir writable again so TestDir Drop cleans up cleanly.
        let _ = fs::set_permissions(
            out_dir.join("pkg/readonly"),
            fs::Permissions::from_mode(0o755),
        );

        // 2. Escaping symlink is rejected safely and leaves no partial folder behind.
        let evil_out = extract_zip_to_local(
            &cache,
            &ZipPath::new(&archive, "evil"),
            &out_dir,
            None,
            &control,
            &mut |_| {},
        );
        assert!(
            matches!(evil_out, OpOutcome::Error(ref msg) if msg.contains("Unsafe ZIP symbolic link")),
            "expected unsafe symlink error, got {evil_out:?}"
        );
        assert!(!out_dir.join("evil").exists());

        // 3. Conflict handling: None -> Conflict, KeepBoth -> unique sibling, Overwrite -> backup swap.
        let existing_file = out_dir.join("big.bin");
        fs::write(&existing_file, b"keep-me-on-cancel").expect("seed existing");

        let conflict = extract_zip_to_local(
            &cache,
            &ZipPath::new(&archive, "big.bin"),
            &out_dir,
            None,
            &control,
            &mut |_| {},
        );
        assert!(matches!(
            conflict,
            OpOutcome::Conflict(ConflictInfo {
                kind: TransferKind::Copy,
                allow_overwrite: true,
                ..
            })
        ));

        let keep = extract_zip_to_local(
            &cache,
            &ZipPath::new(&archive, "big.bin"),
            &out_dir,
            Some(ConflictResolution::KeepBoth),
            &control,
            &mut |_| {},
        );
        assert_eq!(
            keep,
            OpOutcome::Transferred {
                kind: TransferKind::Copy,
                src: Location::zip(&archive, "big.bin"),
                dst: Location::Local(out_dir.join("big 2.bin")),
                overwritten: false,
            }
        );
        assert_eq!(
            fs::read(out_dir.join("big 2.bin")).expect("big 2"),
            big_payload
        );
        assert_eq!(
            fs::read(&existing_file).expect("orig"),
            b"keep-me-on-cancel"
        );

        // 4. Mid-stream cancellation during Overwrite preserves pre-existing target and cleans stage!
        let cancel_ctrl = TransferControl::new();
        let ctrl_clone = cancel_ctrl.clone();
        let cancelled = extract_zip_to_local(
            &cache,
            &ZipPath::new(&archive, "big.bin"),
            &out_dir,
            Some(ConflictResolution::Overwrite),
            &cancel_ctrl,
            &mut |p| {
                if p.bytes_done > 0 {
                    ctrl_clone.cancel();
                }
            },
        );
        assert_eq!(cancelled, OpOutcome::Cancelled);
        assert_eq!(
            fs::read(&existing_file).expect("preserved"),
            b"keep-me-on-cancel"
        );
        let leftovers: Vec<_> = fs::read_dir(&out_dir)
            .expect("readdir")
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().contains(".zeropane-"))
            .collect();
        assert!(
            leftovers.is_empty(),
            "leftover staging files: {leftovers:?}"
        );

        // 5. Completing Overwrite swaps in the new extracted payload cleanly.
        let overwritten = extract_zip_to_local(
            &cache,
            &ZipPath::new(&archive, "big.bin"),
            &out_dir,
            Some(ConflictResolution::Overwrite),
            &control,
            &mut |_| {},
        );
        assert_eq!(
            overwritten,
            OpOutcome::Transferred {
                kind: TransferKind::Copy,
                src: Location::zip(&archive, "big.bin"),
                dst: Location::Local(existing_file.clone()),
                overwritten: true,
            }
        );
        assert_eq!(fs::read(&existing_file).expect("overwritten"), big_payload);
    }
}
