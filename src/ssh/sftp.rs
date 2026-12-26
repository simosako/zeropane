//! Pure-Rust SFTP v3 binary packet framing and read-only directory operations.
//!
//! Speaks OpenSSH's SFTP v3 protocol over any `Read` + `Write` byte stream (such as the stdio
//! pipes of `/usr/bin/ssh -s sftp` in production or an in-memory mock stream in unit tests) with
//! zero external dependencies and `#![deny(unsafe_code)]`.

use std::io::{self, Read, Write};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::fs::{self, DirEntry, DirListing, SortSpec};
use crate::location::RemotePath;

/// Hard allocation ceiling on incoming SFTP packet lengths (16 MiB).
pub const MAX_SFTP_PACKET_BYTES: u32 = 16 * 1024 * 1024;

/// Maximum number of entries read from a single remote directory before stopping safely.
pub const MAX_REMOTE_DIR_ENTRIES: usize = 20_000;

/// SFTP protocol version negotiated with the server.
pub const SFTP_PROTOCOL_VERSION: u32 = 3;

// SFTP v3 packet type identifiers.
pub const SSH_FXP_INIT: u8 = 1;
pub const SSH_FXP_VERSION: u8 = 2;
pub const SSH_FXP_CLOSE: u8 = 4;
#[cfg(test)]
pub const SSH_FXP_LSTAT: u8 = 7;
pub const SSH_FXP_OPENDIR: u8 = 11;
pub const SSH_FXP_READDIR: u8 = 12;
pub const SSH_FXP_REALPATH: u8 = 16;
pub const SSH_FXP_STAT: u8 = 17;
pub const SSH_FXP_STATUS: u8 = 101;
pub const SSH_FXP_HANDLE: u8 = 102;
pub const SSH_FXP_NAME: u8 = 104;
pub const SSH_FXP_ATTRS: u8 = 105;

// SFTP v3 status codes.
pub const SSH_FX_OK: u32 = 0;
pub const SSH_FX_EOF: u32 = 1;
pub const SSH_FX_NO_SUCH_FILE: u32 = 2;
pub const SSH_FX_PERMISSION_DENIED: u32 = 3;
pub const SSH_FX_FAILURE: u32 = 4;
pub const SSH_FX_BAD_MESSAGE: u32 = 5;
pub const SSH_FX_NO_CONNECTION: u32 = 6;
pub const SSH_FX_CONNECTION_LOST: u32 = 7;
pub const SSH_FX_OP_UNSUPPORTED: u32 = 8;

// SFTP v3 ATTRS bit flags.
pub const SSH_FILEXFER_ATTR_SIZE: u32 = 0x0000_0001;
pub const SSH_FILEXFER_ATTR_UIDGID: u32 = 0x0000_0002;
pub const SSH_FILEXFER_ATTR_PERMISSIONS: u32 = 0x0000_0004;
pub const SSH_FILEXFER_ATTR_ACMODTIME: u32 = 0x0000_0008;
pub const SSH_FILEXFER_ATTR_EXTENDED: u32 = 0x8000_0000;

// POSIX file mode type bits (`S_IFMT`).
const S_IFMT: u32 = 0o170_000;
const S_IFDIR: u32 = 0o040_000;
const S_IFREG: u32 = 0o100_000;
const S_IFLNK: u32 = 0o120_000;

/// Errors returned by SFTP v3 operations.
#[derive(Debug)]
pub enum SftpError {
    /// Underlying stream I/O failure (EOF, broken pipe, disconnect).
    Io(io::Error),
    /// Framing violation, unexpected response type, or oversized packet.
    Protocol(String),
    /// Server-reported SFTP status error (session remains healthy).
    Status { code: u32, message: String },
    /// Operation was cancelled cooperatively between SFTP batches (session remains synchronized).
    Cancelled,
}

impl SftpError {
    /// Returns `true` if the underlying SFTP transport is broken or desynchronized and the cached
    /// session must be evicted.
    #[must_use]
    pub const fn is_transport_error(&self) -> bool {
        matches!(self, Self::Io(_) | Self::Protocol(_))
    }

    /// Formats a concise user-facing error string.
    #[must_use]
    pub fn display_message(&self) -> String {
        match self {
            Self::Io(err) => format!("SSH connection lost: {err}"),
            Self::Protocol(msg) => format!("SFTP protocol error: {msg}"),
            Self::Status { code, message } => {
                if !message.trim().is_empty() {
                    message.trim().to_owned()
                } else {
                    status_code_label(*code).to_owned()
                }
            }
            Self::Cancelled => "Cancelled".to_owned(),
        }
    }
}

impl From<io::Error> for SftpError {
    fn from(err: io::Error) -> Self {
        Self::Io(err)
    }
}

/// Maps standard SFTP v3 status codes to concise fallback labels.
#[must_use]
pub const fn status_code_label(code: u32) -> &'static str {
    match code {
        SSH_FX_OK => "OK",
        SSH_FX_EOF => "End of file",
        SSH_FX_NO_SUCH_FILE => "No such file or directory",
        SSH_FX_PERMISSION_DENIED => "Permission denied",
        SSH_FX_FAILURE => "Remote operation failed",
        SSH_FX_BAD_MESSAGE => "Invalid SFTP message",
        SSH_FX_NO_CONNECTION => "No SSH connection",
        SSH_FX_CONNECTION_LOST => "SSH connection lost",
        SSH_FX_OP_UNSUPPORTED => "Unsupported SFTP operation",
        _ => "SFTP error",
    }
}

/// Decoded SFTP v3 `ATTRS` record.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SftpAttrs {
    pub size: Option<u64>,
    pub permissions: Option<u32>,
    pub mtime: Option<u32>,
}

impl SftpAttrs {
    /// Returns `true` when POSIX mode bits indicate a directory (`S_IFDIR`).
    #[must_use]
    pub const fn is_dir(&self) -> bool {
        match self.permissions {
            Some(mode) => (mode & S_IFMT) == S_IFDIR,
            None => false,
        }
    }

    /// Returns `true` when POSIX mode bits indicate a symbolic link (`S_IFLNK`).
    #[must_use]
    pub const fn is_symlink(&self) -> bool {
        match self.permissions {
            Some(mode) => (mode & S_IFMT) == S_IFLNK,
            None => false,
        }
    }

    /// Returns `true` when POSIX mode bits indicate a regular file (`S_IFREG`).
    #[must_use]
    pub const fn is_regular_file(&self) -> bool {
        match self.permissions {
            Some(mode) => (mode & S_IFMT) == S_IFREG,
            None => false,
        }
    }

    /// Converts the SFTP `mtime` Unix timestamp into a [`SystemTime`].
    #[must_use]
    pub fn modified_system_time(&self) -> Option<SystemTime> {
        self.mtime
            .map(|secs| UNIX_EPOCH + Duration::from_secs(u64::from(secs)))
    }
}

/// A single raw entry decoded from an `SSH_FXP_NAME` response.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SftpRawEntry {
    pub filename: String,
    pub longname: String,
    pub attrs: SftpAttrs,
}

impl SftpRawEntry {
    /// Classifies whether this raw entry is a directory (preferring POSIX mode bits, falling back
    /// to `longname`'s leading `'d'` if permissions were omitted).
    #[must_use]
    pub fn is_dir(&self) -> bool {
        if self.attrs.permissions.is_some() {
            self.attrs.is_dir()
        } else {
            self.longname.starts_with('d')
        }
    }

    /// Classifies whether this raw entry is a symbolic link (preferring POSIX mode bits, falling
    /// back to `longname`'s leading `'l'` if permissions were omitted).
    #[must_use]
    pub fn is_symlink(&self) -> bool {
        if self.attrs.permissions.is_some() {
            self.attrs.is_symlink()
        } else {
            self.longname.starts_with('l')
        }
    }
}

/// Stateful SFTP v3 client operating over paired `Read` and `Write` streams.
pub struct SftpClient<R, W> {
    reader: R,
    writer: W,
    next_request_id: u32,
    #[cfg(test)]
    server_version: u32,
}

impl<R: Read, W: Write> SftpClient<R, W> {
    /// Performs the SFTP v3 `INIT` / `VERSION` handshake on `(reader, writer)`.
    pub fn connect(mut reader: R, mut writer: W) -> Result<Self, SftpError> {
        let mut init_payload = Vec::with_capacity(4);
        push_u32(&mut init_payload, SFTP_PROTOCOL_VERSION);
        write_packet(&mut writer, SSH_FXP_INIT, &init_payload)?;

        let (pkt_type, body) = read_packet(&mut reader)?;
        if pkt_type != SSH_FXP_VERSION {
            return Err(SftpError::Protocol(format!(
                "expected SSH_FXP_VERSION ({SSH_FXP_VERSION}), got packet type {pkt_type}"
            )));
        }
        let mut dec = PacketDecoder::new(&body);
        let _server_version = dec.read_u32()?;

        Ok(Self {
            reader,
            writer,
            next_request_id: 1,
            #[cfg(test)]
            server_version: _server_version,
        })
    }

    /// Returns the server's advertised SFTP protocol version.
    #[cfg(test)]
    #[must_use]
    pub const fn server_version(&self) -> u32 {
        self.server_version
    }

    fn alloc_id(&mut self) -> u32 {
        let id = self.next_request_id;
        self.next_request_id = self.next_request_id.wrapping_add(1).max(1);
        id
    }

    /// Resolves `path` canonically on the server via `SSH_FXP_REALPATH` (used for `.` remote home).
    pub fn realpath(&mut self, path: &str) -> Result<String, SftpError> {
        let req_id = self.alloc_id();
        let mut payload = Vec::with_capacity(8 + path.len());
        push_u32(&mut payload, req_id);
        push_str(&mut payload, path);
        write_packet(&mut self.writer, SSH_FXP_REALPATH, &payload)?;

        let (pkt_type, body) = read_packet(&mut self.reader)?;
        let mut dec = PacketDecoder::new(&body);
        let resp_id = dec.read_u32()?;
        ensure_matching_id(req_id, resp_id)?;

        match pkt_type {
            SSH_FXP_NAME => {
                let entries = decode_name_entries(&mut dec)?;
                entries
                    .into_iter()
                    .next()
                    .map(|entry| entry.filename)
                    .ok_or_else(|| SftpError::Protocol("empty REALPATH response".to_owned()))
            }
            SSH_FXP_STATUS => Err(decode_status(&mut dec)?),
            other => Err(SftpError::Protocol(format!(
                "unexpected response {other} to REALPATH"
            ))),
        }
    }

    /// Queries metadata for `path`, following symbolic links (`SSH_FXP_STAT`).
    pub fn stat(&mut self, path: &str) -> Result<SftpAttrs, SftpError> {
        self.stat_impl(SSH_FXP_STAT, path)
    }

    /// Queries metadata for `path` without following symbolic links (`SSH_FXP_LSTAT`).
    #[cfg(test)]
    pub fn lstat(&mut self, path: &str) -> Result<SftpAttrs, SftpError> {
        self.stat_impl(SSH_FXP_LSTAT, path)
    }

    fn stat_impl(&mut self, packet_type: u8, path: &str) -> Result<SftpAttrs, SftpError> {
        let req_id = self.alloc_id();
        let mut payload = Vec::with_capacity(8 + path.len());
        push_u32(&mut payload, req_id);
        push_str(&mut payload, path);
        write_packet(&mut self.writer, packet_type, &payload)?;

        let (pkt_type, body) = read_packet(&mut self.reader)?;
        let mut dec = PacketDecoder::new(&body);
        let resp_id = dec.read_u32()?;
        ensure_matching_id(req_id, resp_id)?;

        match pkt_type {
            SSH_FXP_ATTRS => decode_attrs(&mut dec),
            SSH_FXP_STATUS => Err(decode_status(&mut dec)?),
            other => Err(SftpError::Protocol(format!(
                "unexpected response {other} to STAT"
            ))),
        }
    }

    /// Reads entries in `path` via `OPENDIR` + `READDIR` + `CLOSE`, stopping safely at
    /// `max_entries` and checking `is_cancelled` between batches.
    ///
    /// Always sends `SSH_FXP_CLOSE` for the opened handle on completion, truncation, or
    /// cancellation so the SFTP stream stays synchronized and the server leaks zero handles.
    pub fn read_dir(
        &mut self,
        path: &str,
        max_entries: usize,
        is_cancelled: &dyn Fn() -> bool,
    ) -> Result<(Vec<SftpRawEntry>, bool), SftpError> {
        if is_cancelled() {
            return Err(SftpError::Cancelled);
        }

        let handle = self.opendir(path)?;
        let mut entries = Vec::new();
        let mut truncated = false;
        let mut read_err: Option<SftpError> = None;

        loop {
            if is_cancelled() {
                read_err = Some(SftpError::Cancelled);
                break;
            }
            match self.readdir_batch(&handle) {
                Ok(Some(batch)) => {
                    for item in batch {
                        if item.filename == "." || item.filename == ".." {
                            continue;
                        }
                        if entries.len() >= max_entries {
                            truncated = true;
                            break;
                        }
                        entries.push(item);
                    }
                    if truncated {
                        break;
                    }
                }
                Ok(None) => break,
                Err(err) => {
                    read_err = Some(err);
                    break;
                }
            }
        }

        // Only attempt CLOSE when the transport is still healthy; ignore secondary close errors
        // if an earlier read error occurred, but propagate transport errors on close.
        let transport_broken = read_err.as_ref().is_some_and(SftpError::is_transport_error);
        if !transport_broken
            && let Err(close_err) = self.close_handle(&handle)
            && read_err.is_none()
            && close_err.is_transport_error()
        {
            return Err(close_err);
        }

        if let Some(err) = read_err {
            return Err(err);
        }
        Ok((entries, truncated))
    }

    fn opendir(&mut self, path: &str) -> Result<Vec<u8>, SftpError> {
        let req_id = self.alloc_id();
        let mut payload = Vec::with_capacity(8 + path.len());
        push_u32(&mut payload, req_id);
        push_str(&mut payload, path);
        write_packet(&mut self.writer, SSH_FXP_OPENDIR, &payload)?;

        let (pkt_type, body) = read_packet(&mut self.reader)?;
        let mut dec = PacketDecoder::new(&body);
        let resp_id = dec.read_u32()?;
        ensure_matching_id(req_id, resp_id)?;

        match pkt_type {
            SSH_FXP_HANDLE => dec.read_bytes(),
            SSH_FXP_STATUS => Err(decode_status(&mut dec)?),
            other => Err(SftpError::Protocol(format!(
                "unexpected response {other} to OPENDIR"
            ))),
        }
    }

    fn readdir_batch(&mut self, handle: &[u8]) -> Result<Option<Vec<SftpRawEntry>>, SftpError> {
        let req_id = self.alloc_id();
        let mut payload = Vec::with_capacity(8 + handle.len());
        push_u32(&mut payload, req_id);
        push_bytes(&mut payload, handle);
        write_packet(&mut self.writer, SSH_FXP_READDIR, &payload)?;

        let (pkt_type, body) = read_packet(&mut self.reader)?;
        let mut dec = PacketDecoder::new(&body);
        let resp_id = dec.read_u32()?;
        ensure_matching_id(req_id, resp_id)?;

        match pkt_type {
            SSH_FXP_NAME => Ok(Some(decode_name_entries(&mut dec)?)),
            SSH_FXP_STATUS => {
                let err = decode_status(&mut dec)?;
                match err {
                    SftpError::Status {
                        code: SSH_FX_EOF, ..
                    } => Ok(None),
                    other => Err(other),
                }
            }
            other => Err(SftpError::Protocol(format!(
                "unexpected response {other} to READDIR"
            ))),
        }
    }

    fn close_handle(&mut self, handle: &[u8]) -> Result<(), SftpError> {
        let req_id = self.alloc_id();
        let mut payload = Vec::with_capacity(8 + handle.len());
        push_u32(&mut payload, req_id);
        push_bytes(&mut payload, handle);
        write_packet(&mut self.writer, SSH_FXP_CLOSE, &payload)?;

        let (pkt_type, body) = read_packet(&mut self.reader)?;
        let mut dec = PacketDecoder::new(&body);
        let resp_id = dec.read_u32()?;
        ensure_matching_id(req_id, resp_id)?;

        match pkt_type {
            SSH_FXP_STATUS => {
                let err = decode_status(&mut dec)?;
                match err {
                    SftpError::Status {
                        code: SSH_FX_OK, ..
                    } => Ok(()),
                    other => Err(other),
                }
            }
            other => Err(SftpError::Protocol(format!(
                "unexpected response {other} to CLOSE"
            ))),
        }
    }
}

/// Converts raw SFTP `READDIR` entries into a sorted zeropane [`DirListing`] with zero extra
/// `STAT` round trips.
///
/// Remote `.app` folders are classified as regular directories (never local macOS `.app` bundles),
/// and remote symlinks retain `is_symlink = true` for on-demand resolution when activated.
#[must_use]
pub fn build_remote_dir_listing(
    remote_dir: &RemotePath,
    raw_entries: Vec<SftpRawEntry>,
    truncated: bool,
    now: SystemTime,
) -> DirListing {
    let mut entries = Vec::with_capacity(raw_entries.len() + 1);
    if let Some(parent) = remote_dir.parent() {
        entries.push(DirEntry::parent_row(parent));
    }

    for raw in raw_entries {
        let is_symlink = raw.is_symlink();
        let is_dir = !is_symlink && raw.is_dir();
        let kind = fs::classify_remote_entry(is_dir);
        let size_bytes = if kind == fs::EntryKind::File {
            raw.attrs.size
        } else {
            None
        };
        let modified = raw.attrs.modified_system_time();
        let modified_label = fs::format_modified(modified, now);
        let child_location = remote_dir.join(&raw.filename);

        let entry = DirEntry::from_parts(
            raw.filename,
            child_location,
            kind,
            size_bytes,
            modified_label,
        )
        .with_symlink(is_symlink)
        .with_mode(raw.attrs.permissions)
        .with_modified_at(modified);
        entries.push(entry);
    }

    fs::sort_entries(&mut entries, SortSpec::default());
    DirListing {
        entries,
        dev_id: None,
        parent_dev_id: None,
        canonical_cwd: None,
        truncated,
    }
}

/// Encodes and flushes a single SFTP binary packet (`[u32 len][u8 type][payload]`).
pub fn write_packet<W: Write>(
    writer: &mut W,
    packet_type: u8,
    payload: &[u8],
) -> Result<(), SftpError> {
    let total_len = payload
        .len()
        .checked_add(1)
        .and_then(|n| u32::try_from(n).ok())
        .ok_or_else(|| SftpError::Protocol("outgoing SFTP packet exceeds u32 length".to_owned()))?;
    if total_len > MAX_SFTP_PACKET_BYTES {
        return Err(SftpError::Protocol(format!(
            "outgoing SFTP packet length {total_len} exceeds limit"
        )));
    }
    let mut header = [0u8; 5];
    header[..4].copy_from_slice(&total_len.to_be_bytes());
    header[4] = packet_type;
    writer.write_all(&header)?;
    writer.write_all(payload)?;
    writer.flush()?;
    Ok(())
}

/// Reads a single SFTP binary packet, enforcing [`MAX_SFTP_PACKET_BYTES`] before allocating.
pub fn read_packet<R: Read>(reader: &mut R) -> Result<(u8, Vec<u8>), SftpError> {
    let mut len_buf = [0u8; 4];
    reader.read_exact(&mut len_buf)?;
    let packet_len = u32::from_be_bytes(len_buf);
    if packet_len == 0 {
        return Err(SftpError::Protocol("zero-length SFTP packet".to_owned()));
    }
    if packet_len > MAX_SFTP_PACKET_BYTES {
        return Err(SftpError::Protocol(format!(
            "SFTP packet length {packet_len} exceeds {MAX_SFTP_PACKET_BYTES}-byte safety limit"
        )));
    }

    let mut type_buf = [0u8; 1];
    reader.read_exact(&mut type_buf)?;
    let body_len = (packet_len - 1) as usize;
    let mut body = vec![0u8; body_len];
    reader.read_exact(&mut body)?;
    Ok((type_buf[0], body))
}

fn ensure_matching_id(expected: u32, actual: u32) -> Result<(), SftpError> {
    if expected != actual {
        return Err(SftpError::Protocol(format!(
            "SFTP request ID mismatch (expected {expected}, got {actual})"
        )));
    }
    Ok(())
}

pub fn push_u32(buf: &mut Vec<u8>, value: u32) {
    buf.extend_from_slice(&value.to_be_bytes());
}

#[cfg(test)]
pub fn push_u64(buf: &mut Vec<u8>, value: u64) {
    buf.extend_from_slice(&value.to_be_bytes());
}

pub fn push_bytes(buf: &mut Vec<u8>, bytes: &[u8]) {
    let len = u32::try_from(bytes.len()).unwrap_or(u32::MAX);
    push_u32(buf, len);
    buf.extend_from_slice(&bytes[..len as usize]);
}

pub fn push_str(buf: &mut Vec<u8>, s: &str) {
    push_bytes(buf, s.as_bytes());
}

struct PacketDecoder<'a> {
    data: &'a [u8],
    offset: usize,
}

impl<'a> PacketDecoder<'a> {
    const fn new(data: &'a [u8]) -> Self {
        Self { data, offset: 0 }
    }

    fn remaining(&self) -> usize {
        self.data.len().saturating_sub(self.offset)
    }

    fn take(&mut self, len: usize) -> Result<&'a [u8], SftpError> {
        if self.remaining() < len {
            return Err(SftpError::Protocol("truncated SFTP packet body".to_owned()));
        }
        let slice = &self.data[self.offset..self.offset + len];
        self.offset += len;
        Ok(slice)
    }

    fn read_u32(&mut self) -> Result<u32, SftpError> {
        let bytes = self.take(4)?;
        Ok(u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
    }

    fn read_u64(&mut self) -> Result<u64, SftpError> {
        let bytes = self.take(8)?;
        Ok(u64::from_be_bytes([
            bytes[0], bytes[1], bytes[2], bytes[3], bytes[4], bytes[5], bytes[6], bytes[7],
        ]))
    }

    fn read_bytes(&mut self) -> Result<Vec<u8>, SftpError> {
        let len = self.read_u32()? as usize;
        Ok(self.take(len)?.to_vec())
    }

    fn read_string_lossy(&mut self) -> Result<String, SftpError> {
        let len = self.read_u32()? as usize;
        let raw = self.take(len)?;
        Ok(String::from_utf8_lossy(raw).into_owned())
    }
}

fn decode_status(dec: &mut PacketDecoder<'_>) -> Result<SftpError, SftpError> {
    let code = dec.read_u32()?;
    // SFTP v3 servers normally include error message + language tag, though older implementations
    // may omit trailing strings.
    let message = if dec.remaining() >= 4 {
        dec.read_string_lossy()?
    } else {
        String::new()
    };
    if dec.remaining() >= 4 {
        let _lang = dec.read_string_lossy()?;
    }
    Ok(SftpError::Status { code, message })
}

fn decode_attrs(dec: &mut PacketDecoder<'_>) -> Result<SftpAttrs, SftpError> {
    let flags = dec.read_u32()?;
    let mut attrs = SftpAttrs::default();

    if flags & SSH_FILEXFER_ATTR_SIZE != 0 {
        attrs.size = Some(dec.read_u64()?);
    }
    if flags & SSH_FILEXFER_ATTR_UIDGID != 0 {
        let _uid = dec.read_u32()?;
        let _gid = dec.read_u32()?;
    }
    if flags & SSH_FILEXFER_ATTR_PERMISSIONS != 0 {
        attrs.permissions = Some(dec.read_u32()?);
    }
    if flags & SSH_FILEXFER_ATTR_ACMODTIME != 0 {
        let _atime = dec.read_u32()?;
        attrs.mtime = Some(dec.read_u32()?);
    }
    if flags & SSH_FILEXFER_ATTR_EXTENDED != 0 {
        let count = dec.read_u32()?;
        for _ in 0..count {
            let _ext_type = dec.read_string_lossy()?;
            let _ext_data = dec.read_bytes()?;
        }
    }

    Ok(attrs)
}

fn decode_name_entries(dec: &mut PacketDecoder<'_>) -> Result<Vec<SftpRawEntry>, SftpError> {
    let count = dec.read_u32()? as usize;
    // Guard against bogus counts claiming more entries than bytes remain in the packet.
    if count > dec.remaining() / 8 {
        return Err(SftpError::Protocol(format!(
            "implausible SSH_FXP_NAME entry count: {count}"
        )));
    }
    let mut entries = Vec::with_capacity(count);
    for _ in 0..count {
        let filename = dec.read_string_lossy()?;
        let longname = dec.read_string_lossy()?;
        let attrs = decode_attrs(dec)?;
        entries.push(SftpRawEntry {
            filename,
            longname,
            attrs,
        });
    }
    Ok(entries)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::location::SshTarget;
    use std::collections::VecDeque;
    use std::io::Cursor;
    use std::sync::{Arc, Mutex};

    type MockStatOutcome = Result<SftpAttrs, (u32, String)>;

    /// Synchronous in-memory mock SFTP v3 server stream for deterministic protocol round-trip tests.
    struct MockSftpServer {
        in_buf: Vec<u8>,
        out_queue: Arc<Mutex<VecDeque<u8>>>,
        dir_batches: Vec<Vec<SftpRawEntry>>,
        batch_cursor: usize,
        closed_handles: Arc<Mutex<Vec<Vec<u8>>>>,
        stat_responses: Vec<(String, MockStatOutcome)>,
    }

    impl MockSftpServer {
        fn new(
            dir_batches: Vec<Vec<SftpRawEntry>>,
        ) -> (Self, MockServerReader, Arc<Mutex<Vec<Vec<u8>>>>) {
            let out_queue = Arc::new(Mutex::new(VecDeque::new()));
            let closed_handles = Arc::new(Mutex::new(Vec::new()));
            let reader = MockServerReader {
                queue: Arc::clone(&out_queue),
            };
            let server = Self {
                in_buf: Vec::new(),
                out_queue,
                dir_batches,
                batch_cursor: 0,
                closed_handles: Arc::clone(&closed_handles),
                stat_responses: Vec::new(),
            };
            (server, reader, closed_handles)
        }

        fn enqueue_packet(&self, pkt_type: u8, payload: &[u8]) {
            let mut framed = Vec::new();
            write_packet(&mut framed, pkt_type, payload).expect("frame mock packet");
            self.out_queue.lock().expect("lock queue").extend(framed);
        }

        fn process_available(&mut self) {
            while self.in_buf.len() >= 4 {
                let len = u32::from_be_bytes([
                    self.in_buf[0],
                    self.in_buf[1],
                    self.in_buf[2],
                    self.in_buf[3],
                ]) as usize;
                if self.in_buf.len() < 4 + len {
                    break;
                }
                let pkt_type = self.in_buf[4];
                let body = self.in_buf[5..4 + len].to_vec();
                self.in_buf.drain(..4 + len);
                self.handle_packet(pkt_type, &body);
            }
        }

        fn handle_packet(&mut self, pkt_type: u8, body: &[u8]) {
            let mut dec = PacketDecoder::new(body);
            match pkt_type {
                SSH_FXP_INIT => {
                    let _ver = dec.read_u32().expect("client ver");
                    let mut resp = Vec::new();
                    push_u32(&mut resp, 3);
                    self.enqueue_packet(SSH_FXP_VERSION, &resp);
                }
                SSH_FXP_REALPATH => {
                    let id = dec.read_u32().expect("id");
                    let _path = dec.read_string_lossy().expect("path");
                    let mut resp = Vec::new();
                    push_u32(&mut resp, id);
                    push_u32(&mut resp, 1);
                    push_str(&mut resp, "/home/deploy");
                    push_str(&mut resp, "drwxr-xr-x 1 deploy deploy 4096 /home/deploy");
                    push_u32(&mut resp, 0);
                    self.enqueue_packet(SSH_FXP_NAME, &resp);
                }
                SSH_FXP_OPENDIR => {
                    let id = dec.read_u32().expect("id");
                    let path = dec.read_string_lossy().expect("path");
                    if path == "/root/secret" {
                        let mut resp = Vec::new();
                        push_u32(&mut resp, id);
                        push_u32(&mut resp, SSH_FX_PERMISSION_DENIED);
                        push_str(&mut resp, "Permission denied");
                        push_str(&mut resp, "");
                        self.enqueue_packet(SSH_FXP_STATUS, &resp);
                        return;
                    }
                    self.batch_cursor = 0;
                    let mut resp = Vec::new();
                    push_u32(&mut resp, id);
                    push_bytes(&mut resp, b"h1");
                    self.enqueue_packet(SSH_FXP_HANDLE, &resp);
                }
                SSH_FXP_READDIR => {
                    let id = dec.read_u32().expect("id");
                    let _handle = dec.read_bytes().expect("handle");
                    if self.batch_cursor < self.dir_batches.len() {
                        let batch = &self.dir_batches[self.batch_cursor];
                        self.batch_cursor += 1;
                        let mut resp = Vec::new();
                        push_u32(&mut resp, id);
                        push_u32(&mut resp, batch.len() as u32);
                        for item in batch {
                            push_str(&mut resp, &item.filename);
                            push_str(&mut resp, &item.longname);
                            encode_attrs(&mut resp, &item.attrs);
                        }
                        self.enqueue_packet(SSH_FXP_NAME, &resp);
                    } else {
                        let mut resp = Vec::new();
                        push_u32(&mut resp, id);
                        push_u32(&mut resp, SSH_FX_EOF);
                        push_str(&mut resp, "EOF");
                        push_str(&mut resp, "");
                        self.enqueue_packet(SSH_FXP_STATUS, &resp);
                    }
                }
                SSH_FXP_CLOSE => {
                    let id = dec.read_u32().expect("id");
                    let handle = dec.read_bytes().expect("handle");
                    self.closed_handles
                        .lock()
                        .expect("lock closed")
                        .push(handle);
                    let mut resp = Vec::new();
                    push_u32(&mut resp, id);
                    push_u32(&mut resp, SSH_FX_OK);
                    push_str(&mut resp, "OK");
                    push_str(&mut resp, "");
                    self.enqueue_packet(SSH_FXP_STATUS, &resp);
                }
                SSH_FXP_STAT | SSH_FXP_LSTAT => {
                    let id = dec.read_u32().expect("id");
                    let path = dec.read_string_lossy().expect("path");
                    if let Some((_, outcome)) = self.stat_responses.iter().find(|(p, _)| p == &path)
                    {
                        match outcome {
                            Ok(attrs) => {
                                let mut resp = Vec::new();
                                push_u32(&mut resp, id);
                                encode_attrs(&mut resp, attrs);
                                self.enqueue_packet(SSH_FXP_ATTRS, &resp);
                            }
                            Err((code, msg)) => {
                                let mut resp = Vec::new();
                                push_u32(&mut resp, id);
                                push_u32(&mut resp, *code);
                                push_str(&mut resp, msg);
                                push_str(&mut resp, "");
                                self.enqueue_packet(SSH_FXP_STATUS, &resp);
                            }
                        }
                    } else {
                        let mut resp = Vec::new();
                        push_u32(&mut resp, id);
                        push_u32(&mut resp, SSH_FX_NO_SUCH_FILE);
                        push_str(&mut resp, "No such file");
                        push_str(&mut resp, "");
                        self.enqueue_packet(SSH_FXP_STATUS, &resp);
                    }
                }
                other => panic!("unexpected mock packet type {other}"),
            }
        }
    }

    impl Write for MockSftpServer {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            self.in_buf.extend_from_slice(buf);
            self.process_available();
            Ok(buf.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            self.process_available();
            Ok(())
        }
    }

    struct MockServerReader {
        queue: Arc<Mutex<VecDeque<u8>>>,
    }

    impl Read for MockServerReader {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            let mut q = self.queue.lock().expect("lock queue");
            let n = buf.len().min(q.len());
            for slot in &mut buf[..n] {
                *slot = q.pop_front().expect("byte available");
            }
            Ok(n)
        }
    }

    fn encode_attrs(buf: &mut Vec<u8>, attrs: &SftpAttrs) {
        let mut flags = 0u32;
        if attrs.size.is_some() {
            flags |= SSH_FILEXFER_ATTR_SIZE;
        }
        if attrs.permissions.is_some() {
            flags |= SSH_FILEXFER_ATTR_PERMISSIONS;
        }
        if attrs.mtime.is_some() {
            flags |= SSH_FILEXFER_ATTR_ACMODTIME;
        }
        push_u32(buf, flags);
        if let Some(size) = attrs.size {
            push_u64(buf, size);
        }
        if let Some(mode) = attrs.permissions {
            push_u32(buf, mode);
        }
        if let Some(mtime) = attrs.mtime {
            push_u32(buf, mtime);
            push_u32(buf, mtime);
        }
    }

    fn raw_entry(name: &str, mode: u32, size: u64, mtime: u32) -> SftpRawEntry {
        SftpRawEntry {
            filename: name.to_owned(),
            longname: String::new(),
            attrs: SftpAttrs {
                size: Some(size),
                permissions: Some(mode),
                mtime: Some(mtime),
            },
        }
    }

    #[test]
    fn sftp_roundtrip_handles_handshake_realpath_readdir_stat_and_errors() {
        let batch1 = vec![
            raw_entry(".", S_IFDIR | 0o755, 4096, 1_700_000_000),
            raw_entry("..", S_IFDIR | 0o755, 4096, 1_700_000_000),
            raw_entry("Remote.app", S_IFDIR | 0o755, 4096, 1_700_000_000),
            raw_entry("current", S_IFLNK | 0o777, 12, 1_700_000_010),
        ];
        let batch2 = vec![raw_entry("syslog", S_IFREG | 0o644, 2048, 1_700_000_020)];
        let (mut server, reader, closed_handles) = MockSftpServer::new(vec![batch1, batch2]);
        server.stat_responses.push((
            "/var/log/current".to_owned(),
            Ok(SftpAttrs {
                size: Some(4096),
                permissions: Some(S_IFDIR | 0o755),
                mtime: Some(1_700_000_010),
            }),
        ));

        let mut client = SftpClient::connect(reader, server).expect("handshake");
        assert_eq!(client.server_version(), 3);
        assert_eq!(client.realpath(".").expect("realpath"), "/home/deploy");

        let (entries, truncated) = client
            .read_dir("/var/log", MAX_REMOTE_DIR_ENTRIES, &|| false)
            .expect("readdir");
        assert!(!truncated);
        assert_eq!(entries.len(), 3);
        assert_eq!(closed_handles.lock().expect("closed").len(), 1);

        let remote_dir = RemotePath::new(SshTarget::new("prod-web"), "/var/log");
        let listing = build_remote_dir_listing(
            &remote_dir,
            entries,
            truncated,
            UNIX_EPOCH + Duration::from_secs(1_700_000_100),
        );
        assert!(!listing.truncated);
        assert_eq!(listing.entries[0].name, "..");
        assert_eq!(listing.entries[1].name, "Remote.app");
        assert_eq!(listing.entries[1].kind, fs::EntryKind::Directory);
        assert_eq!(listing.entries[2].name, "current");
        assert!(listing.entries[2].is_symlink);
        assert_eq!(listing.entries[2].kind, fs::EntryKind::File);
        assert_eq!(listing.entries[3].name, "syslog");
        assert_eq!(listing.entries[3].size_bytes, Some(2048));

        // STAT follows symlink cleanly; LSTAT on missing path returns non-transport Status error.
        let stat_attrs = client.stat("/var/log/current").expect("stat symlink");
        assert!(stat_attrs.is_dir());
        let lstat_err = client.lstat("/var/log/missing").expect_err("missing lstat");
        assert!(!lstat_err.is_transport_error());

        // Permission denied is a non-transport Status error leaving session usable.
        let denied = client
            .read_dir("/root/secret", MAX_REMOTE_DIR_ENTRIES, &|| false)
            .expect_err("permission denied");
        assert!(!denied.is_transport_error());
        assert_eq!(denied.display_message(), "Permission denied");
    }

    #[test]
    fn sftp_readdir_enforces_entry_cap_and_cancellation_while_closing_handle() {
        let batch1 = vec![
            raw_entry("a.txt", S_IFREG | 0o644, 10, 100),
            raw_entry("b.txt", S_IFREG | 0o644, 20, 100),
        ];
        let batch2 = vec![raw_entry("c.txt", S_IFREG | 0o644, 30, 100)];
        let (server, reader, closed_handles) = MockSftpServer::new(vec![batch1, batch2]);

        let mut client = SftpClient::connect(reader, server).expect("handshake");
        let (entries, truncated) = client.read_dir("/many", 2, &|| false).expect("capped read");
        assert!(truncated);
        assert_eq!(entries.len(), 2);
        assert_eq!(closed_handles.lock().expect("closed").len(), 1);

        // Cooperative cancellation between batches still sends SSH_FXP_CLOSE cleanly.
        let calls = std::sync::atomic::AtomicUsize::new(0);
        let cancel_err = client
            .read_dir("/many", 100, &|| {
                calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst) >= 2
            })
            .expect_err("cancelled");
        assert!(matches!(cancel_err, SftpError::Cancelled));
        assert_eq!(closed_handles.lock().expect("closed").len(), 2);
    }

    #[test]
    fn read_packet_rejects_zero_and_oversized_lengths_without_allocating() {
        let zero = 0u32.to_be_bytes();
        let mut cursor = Cursor::new(zero);
        let err = read_packet(&mut cursor).expect_err("zero len rejected");
        assert!(err.is_transport_error());

        let huge = (MAX_SFTP_PACKET_BYTES + 1).to_be_bytes();
        let mut cursor = Cursor::new(huge);
        let err = read_packet(&mut cursor).expect_err("oversized len rejected");
        assert!(err.is_transport_error());
    }
}
