//! Pure-Rust SFTP v3 binary packet framing, directory browsing, write primitives, OpenSSH
//! extensions (`posix-rename@openssh.com`, `copy-data`), and bounded in-flight pipelined
//! streaming.
//!
//! Speaks OpenSSH's SFTP v3 protocol over any `Read` + `Write` byte stream (such as the stdio
//! pipes of `/usr/bin/ssh -s sftp` in production or an in-memory mock stream in unit tests) with
//! zero external dependencies and `#![deny(unsafe_code)]`.

use std::collections::VecDeque;
use std::io::{self, Read, Write};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::fs::{self, DirEntry, DirListing, SortSpec};
use crate::location::{RemotePath, is_safe_entry_name};

/// Hard allocation ceiling on incoming SFTP packet lengths (16 MiB).
pub const MAX_SFTP_PACKET_BYTES: u32 = 16 * 1024 * 1024;

/// Maximum number of entries read from a single remote directory before stopping safely.
pub const MAX_REMOTE_DIR_ENTRIES: usize = 20_000;

/// SFTP protocol version negotiated with the server.
pub const SFTP_PROTOCOL_VERSION: u32 = 3;

/// Chunk size for bounded in-flight pipelined `SSH_FXP_READ` / `SSH_FXP_WRITE` transfers (32 KiB).
pub const SFTP_PIPELINE_CHUNK_SIZE: usize = 32 * 1024;

/// Maximum concurrent in-flight `READ` / `WRITE` requests per SFTP stream (12 × 32 KiB = 384 KiB).
pub const SFTP_PIPELINE_WINDOW: usize = 12;

/// Slice size per server-side `copy-data` request (16 MiB) so progress and cancellation stay responsive.
pub const SFTP_COPY_DATA_CHUNK_BYTES: u64 = 16 * 1024 * 1024;

/// OpenSSH extension name for atomic POSIX overwrite rename.
pub const EXT_POSIX_RENAME: &str = "posix-rename@openssh.com";

/// OpenSSH extension name for server-side file-to-file data copy.
pub const EXT_COPY_DATA: &str = "copy-data";

// SFTP v3 packet type identifiers.
pub const SSH_FXP_INIT: u8 = 1;
pub const SSH_FXP_VERSION: u8 = 2;
pub const SSH_FXP_OPEN: u8 = 3;
pub const SSH_FXP_CLOSE: u8 = 4;
pub const SSH_FXP_READ: u8 = 5;
pub const SSH_FXP_WRITE: u8 = 6;
pub const SSH_FXP_LSTAT: u8 = 7;
pub const SSH_FXP_FSTAT: u8 = 8;
pub const SSH_FXP_SETSTAT: u8 = 9;
pub const SSH_FXP_OPENDIR: u8 = 11;
pub const SSH_FXP_READDIR: u8 = 12;
pub const SSH_FXP_REMOVE: u8 = 13;
pub const SSH_FXP_MKDIR: u8 = 14;
pub const SSH_FXP_RMDIR: u8 = 15;
pub const SSH_FXP_REALPATH: u8 = 16;
pub const SSH_FXP_STAT: u8 = 17;
pub const SSH_FXP_RENAME: u8 = 18;
pub const SSH_FXP_READLINK: u8 = 19;
pub const SSH_FXP_SYMLINK: u8 = 20;
pub const SSH_FXP_STATUS: u8 = 101;
pub const SSH_FXP_HANDLE: u8 = 102;
pub const SSH_FXP_DATA: u8 = 103;
pub const SSH_FXP_NAME: u8 = 104;
pub const SSH_FXP_ATTRS: u8 = 105;
pub const SSH_FXP_EXTENDED: u8 = 200;

// SFTP v3 OPEN pflags.
pub const SSH_FXF_READ: u32 = 0x0000_0001;
pub const SSH_FXF_WRITE: u32 = 0x0000_0002;
pub const SSH_FXF_CREAT: u32 = 0x0000_0008;
#[cfg(test)]
pub const SSH_FXF_TRUNC: u32 = 0x0000_0010;
pub const SSH_FXF_EXCL: u32 = 0x0000_0020;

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

/// Maximum escaped characters preserved when formatting an invalid server entry name.
const MAX_INVALID_ENTRY_NAME_CHARS: usize = 80;

/// Escapes and truncates an untrusted server entry name so control characters cannot corrupt
/// status-bar output.
pub(crate) fn format_invalid_entry_name(name: &str) -> String {
    let mut escaped = String::with_capacity(name.len().min(MAX_INVALID_ENTRY_NAME_CHARS) + 2);
    escaped.push('"');
    let mut written = 0usize;
    let mut truncated = false;
    let mut char_buf = String::with_capacity(12);
    for ch in name.chars() {
        char_buf.clear();
        for esc in ch.escape_debug() {
            // Match `str`'s Debug formatting by leaving single quotes unescaped.
            if ch == '\'' && esc == '\\' {
                continue;
            }
            char_buf.push(esc);
        }
        let char_len = char_buf.chars().count();
        if written + char_len > MAX_INVALID_ENTRY_NAME_CHARS {
            truncated = true;
            break;
        }
        escaped.push_str(&char_buf);
        written += char_len;
    }
    if truncated {
        escaped.push_str("...");
    }
    escaped.push('"');
    escaped
}

/// Errors returned by SFTP v3 operations.
#[derive(Debug)]
pub enum SftpError {
    /// Underlying stream I/O failure (EOF, broken pipe, disconnect).
    Io(io::Error),
    /// Framing violation, unexpected response type, or oversized packet.
    Protocol(String),
    /// Server-reported SFTP status error (session remains healthy).
    Status { code: u32, message: String },
    /// Server returned an unsafe directory entry name (escaped, truncated; session remains healthy).
    InvalidEntryName(String),
    /// Operation was cancelled cooperatively between SFTP batches (session remains synchronized).
    Cancelled,
}

impl SftpError {
    /// Builds an [`SftpError::InvalidEntryName`] containing an escaped, truncated representation
    /// of `name`.
    #[must_use]
    pub fn invalid_entry_name(name: &str) -> Self {
        Self::InvalidEntryName(format_invalid_entry_name(name))
    }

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
            Self::InvalidEntryName(name) => {
                format!("Server returned an invalid entry name: {name}")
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

    /// Returns `true` when POSIX mode bits indicate a special non-regular entry (FIFO, socket,
    /// block/char device) that cannot be safely copied over SFTP.
    #[must_use]
    pub const fn is_special_file(&self) -> bool {
        match self.permissions {
            Some(mode) => {
                let kind = mode & S_IFMT;
                kind != 0 && kind != S_IFREG && kind != S_IFDIR && kind != S_IFLNK
            }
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

/// Server-advertised SFTP extensions parsed during the `SSH_FXP_VERSION` handshake.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SftpExtensions {
    pub posix_rename: bool,
    pub copy_data: bool,
}

/// Bounded prefix read result returned by [`SftpClient::read_file_prefix`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RemotePrefixRead {
    /// Bytes read from offset 0 (at most `max_bytes`, or empty when `strict_max_size` rejected an
    /// oversized file).
    pub bytes: Vec<u8>,
    /// Total file size in bytes learned from `SSH_FXP_FSTAT` when reported by the server.
    pub total_size: Option<u64>,
    /// `true` when the remote file exceeded `max_bytes` (either detected via `FSTAT` strict
    /// pre-check or by observing byte `max_bytes + 1` during reading).
    pub truncated: bool,
}

/// Stateful SFTP v3 client operating over paired `Read` and `Write` streams.
pub struct SftpClient<R, W> {
    reader: R,
    writer: W,
    next_request_id: u32,
    extensions: SftpExtensions,
    #[cfg(test)]
    server_version: u32,
}

impl<R: Read, W: Write> SftpClient<R, W> {
    /// Performs the SFTP v3 `INIT` / `VERSION` handshake on `(reader, writer)`, caching
    /// server-advertised OpenSSH extension support (`posix-rename@openssh.com`, `copy-data`).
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
        let mut extensions = SftpExtensions::default();
        while dec.remaining() > 0 {
            let ext_name = dec.read_string_lossy()?;
            let ext_data = dec.read_bytes()?;
            if ext_name == EXT_POSIX_RENAME && ext_data.as_slice() == b"1" {
                extensions.posix_rename = true;
            } else if ext_name == EXT_COPY_DATA && ext_data.as_slice() == b"1" {
                extensions.copy_data = true;
            }
        }

        Ok(Self {
            reader,
            writer,
            next_request_id: 1,
            extensions,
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

    /// Returns parsed server extension capabilities advertised during `SSH_FXP_VERSION`.
    #[cfg(test)]
    #[must_use]
    pub const fn extensions(&self) -> SftpExtensions {
        self.extensions
    }

    /// Returns `true` when the server advertised `posix-rename@openssh.com` v1.
    #[must_use]
    pub const fn supports_posix_rename(&self) -> bool {
        self.extensions.posix_rename
    }

    /// Returns `true` when the server advertised `copy-data` v1.
    #[must_use]
    pub const fn supports_copy_data(&self) -> bool {
        self.extensions.copy_data
    }

    fn alloc_id(&mut self) -> u32 {
        let id = self.next_request_id;
        self.next_request_id = self.next_request_id.wrapping_add(1).max(1);
        id
    }

    fn read_response(&mut self, expected_id: u32) -> Result<(u8, Vec<u8>), SftpError> {
        let (pkt_type, body) = read_packet(&mut self.reader)?;
        let mut dec = PacketDecoder::new(&body);
        let resp_id = dec.read_u32()?;
        ensure_matching_id(expected_id, resp_id)?;
        Ok((pkt_type, body))
    }

    /// Resolves `path` canonically on the server via `SSH_FXP_REALPATH` (used for `.` remote home).
    pub fn realpath(&mut self, path: &str) -> Result<String, SftpError> {
        let req_id = self.alloc_id();
        let mut payload = Vec::with_capacity(8 + path.len());
        push_u32(&mut payload, req_id);
        push_str(&mut payload, path);
        write_packet(&mut self.writer, SSH_FXP_REALPATH, &payload)?;

        let (pkt_type, body) = self.read_response(req_id)?;
        let mut dec = PacketDecoder::new(&body[4..]);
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
    pub fn lstat(&mut self, path: &str) -> Result<SftpAttrs, SftpError> {
        self.stat_impl(SSH_FXP_LSTAT, path)
    }

    /// Queries metadata for an already-open file handle (`SSH_FXP_FSTAT`).
    pub fn fstat(&mut self, handle: &[u8]) -> Result<SftpAttrs, SftpError> {
        let req_id = self.alloc_id();
        let mut payload = Vec::with_capacity(8 + handle.len());
        push_u32(&mut payload, req_id);
        push_bytes(&mut payload, handle);
        write_packet(&mut self.writer, SSH_FXP_FSTAT, &payload)?;

        let (pkt_type, body) = self.read_response(req_id)?;
        let mut dec = PacketDecoder::new(&body[4..]);
        match pkt_type {
            SSH_FXP_ATTRS => decode_attrs(&mut dec),
            SSH_FXP_STATUS => Err(decode_status(&mut dec)?),
            other => Err(SftpError::Protocol(format!(
                "unexpected response {other} to FSTAT"
            ))),
        }
    }

    /// Creates a remote directory (`SSH_FXP_MKDIR`) with optional POSIX permission bits.
    pub fn mkdir(&mut self, path: &str, permissions: Option<u32>) -> Result<(), SftpError> {
        let req_id = self.alloc_id();
        let attrs = SftpAttrs {
            size: None,
            permissions: permissions.map(|mode| mode & 0o7777),
            mtime: None,
        };
        let mut payload = Vec::with_capacity(16 + path.len());
        push_u32(&mut payload, req_id);
        push_str(&mut payload, path);
        encode_attrs(&mut payload, &attrs);
        write_packet(&mut self.writer, SSH_FXP_MKDIR, &payload)?;
        self.expect_ok_status(req_id, "MKDIR")
    }

    /// Removes a remote file or symbolic link without dereferencing (`SSH_FXP_REMOVE`).
    pub fn remove(&mut self, path: &str) -> Result<(), SftpError> {
        let req_id = self.alloc_id();
        let mut payload = Vec::with_capacity(8 + path.len());
        push_u32(&mut payload, req_id);
        push_str(&mut payload, path);
        write_packet(&mut self.writer, SSH_FXP_REMOVE, &payload)?;
        self.expect_ok_status(req_id, "REMOVE")
    }

    /// Removes an empty remote directory (`SSH_FXP_RMDIR`).
    pub fn rmdir(&mut self, path: &str) -> Result<(), SftpError> {
        let req_id = self.alloc_id();
        let mut payload = Vec::with_capacity(8 + path.len());
        push_u32(&mut payload, req_id);
        push_str(&mut payload, path);
        write_packet(&mut self.writer, SSH_FXP_RMDIR, &payload)?;
        self.expect_ok_status(req_id, "RMDIR")
    }

    /// Renames `oldpath` to `newpath` via standard SFTP v3 `SSH_FXP_RENAME`.
    pub fn rename(&mut self, oldpath: &str, newpath: &str) -> Result<(), SftpError> {
        let req_id = self.alloc_id();
        let mut payload = Vec::with_capacity(12 + oldpath.len() + newpath.len());
        push_u32(&mut payload, req_id);
        push_str(&mut payload, oldpath);
        push_str(&mut payload, newpath);
        write_packet(&mut self.writer, SSH_FXP_RENAME, &payload)?;
        self.expect_ok_status(req_id, "RENAME")
    }

    /// Renames `oldpath` to `newpath` using OpenSSH's atomic overwrite `posix-rename@openssh.com`
    /// extension (`SSH_FXP_EXTENDED`).
    pub fn posix_rename(&mut self, oldpath: &str, newpath: &str) -> Result<(), SftpError> {
        let req_id = self.alloc_id();
        let mut payload =
            Vec::with_capacity(16 + EXT_POSIX_RENAME.len() + oldpath.len() + newpath.len());
        push_u32(&mut payload, req_id);
        push_str(&mut payload, EXT_POSIX_RENAME);
        push_str(&mut payload, oldpath);
        push_str(&mut payload, newpath);
        write_packet(&mut self.writer, SSH_FXP_EXTENDED, &payload)?;
        self.expect_ok_status(req_id, "POSIX_RENAME")
    }

    /// Sets attributes (`permissions` and/or `mtime`) on `path` via `SSH_FXP_SETSTAT`.
    pub fn setstat(&mut self, path: &str, attrs: SftpAttrs) -> Result<(), SftpError> {
        let req_id = self.alloc_id();
        let mut payload = Vec::with_capacity(24 + path.len());
        push_u32(&mut payload, req_id);
        push_str(&mut payload, path);
        encode_attrs(&mut payload, &attrs);
        write_packet(&mut self.writer, SSH_FXP_SETSTAT, &payload)?;
        self.expect_ok_status(req_id, "SETSTAT")
    }

    /// Reads the target path of a remote symbolic link (`SSH_FXP_READLINK`).
    pub fn readlink(&mut self, path: &str) -> Result<String, SftpError> {
        let req_id = self.alloc_id();
        let mut payload = Vec::with_capacity(8 + path.len());
        push_u32(&mut payload, req_id);
        push_str(&mut payload, path);
        write_packet(&mut self.writer, SSH_FXP_READLINK, &payload)?;

        let (pkt_type, body) = self.read_response(req_id)?;
        let mut dec = PacketDecoder::new(&body[4..]);
        match pkt_type {
            SSH_FXP_NAME => {
                let entries = decode_name_entries(&mut dec)?;
                entries
                    .into_iter()
                    .next()
                    .map(|entry| entry.filename)
                    .ok_or_else(|| SftpError::Protocol("empty READLINK response".to_owned()))
            }
            SSH_FXP_STATUS => Err(decode_status(&mut dec)?),
            other => Err(SftpError::Protocol(format!(
                "unexpected response {other} to READLINK"
            ))),
        }
    }

    /// Creates a remote symbolic link at `linkpath` pointing to `targetpath` (`SSH_FXP_SYMLINK`).
    ///
    /// Uses OpenSSH's de-facto standard `(targetpath, linkpath)` argument order, matching OpenSSH
    /// `sftp-server` and modern Unix SFTP servers.
    pub fn symlink(&mut self, targetpath: &str, linkpath: &str) -> Result<(), SftpError> {
        let req_id = self.alloc_id();
        let mut payload = Vec::with_capacity(12 + targetpath.len() + linkpath.len());
        push_u32(&mut payload, req_id);
        push_str(&mut payload, targetpath);
        push_str(&mut payload, linkpath);
        write_packet(&mut self.writer, SSH_FXP_SYMLINK, &payload)?;
        self.expect_ok_status(req_id, "SYMLINK")
    }

    /// Opens a remote file handle (`SSH_FXP_OPEN`).
    pub fn open(
        &mut self,
        path: &str,
        pflags: u32,
        attrs: SftpAttrs,
    ) -> Result<Vec<u8>, SftpError> {
        let req_id = self.alloc_id();
        let mut payload = Vec::with_capacity(28 + path.len());
        push_u32(&mut payload, req_id);
        push_str(&mut payload, path);
        push_u32(&mut payload, pflags);
        encode_attrs(&mut payload, &attrs);
        write_packet(&mut self.writer, SSH_FXP_OPEN, &payload)?;

        let (pkt_type, body) = self.read_response(req_id)?;
        let mut dec = PacketDecoder::new(&body[4..]);
        match pkt_type {
            SSH_FXP_HANDLE => dec.read_bytes(),
            SSH_FXP_STATUS => Err(decode_status(&mut dec)?),
            other => Err(SftpError::Protocol(format!(
                "unexpected response {other} to OPEN"
            ))),
        }
    }

    /// Closes an open file or directory handle (`SSH_FXP_CLOSE`).
    pub fn close(&mut self, handle: &[u8]) -> Result<(), SftpError> {
        let req_id = self.alloc_id();
        let mut payload = Vec::with_capacity(8 + handle.len());
        push_u32(&mut payload, req_id);
        push_bytes(&mut payload, handle);
        write_packet(&mut self.writer, SSH_FXP_CLOSE, &payload)?;
        self.expect_ok_status(req_id, "CLOSE")
    }

    /// Sends a single OpenSSH `copy-data` extended request between two open handles on the same
    /// SFTP server.
    pub fn copy_data_chunk(
        &mut self,
        read_handle: &[u8],
        read_offset: u64,
        length: u64,
        write_handle: &[u8],
        write_offset: u64,
    ) -> Result<(), SftpError> {
        let req_id = self.alloc_id();
        let mut payload =
            Vec::with_capacity(40 + EXT_COPY_DATA.len() + read_handle.len() + write_handle.len());
        push_u32(&mut payload, req_id);
        push_str(&mut payload, EXT_COPY_DATA);
        push_bytes(&mut payload, read_handle);
        push_u64(&mut payload, read_offset);
        push_u64(&mut payload, length);
        push_bytes(&mut payload, write_handle);
        push_u64(&mut payload, write_offset);
        write_packet(&mut self.writer, SSH_FXP_EXTENDED, &payload)?;
        self.expect_ok_status(req_id, "COPY_DATA")
    }

    /// Copies a remote file on the same SFTP session, opening `target.src_path` and
    /// `target.dst_path` once.
    ///
    /// Queries `FSTAT` on the open source handle for authoritative size, attempts server-side
    /// `copy-data` when supported and size is known, and falls back transparently to pipelined
    /// streaming across the **same already-open handles** when `copy-data` is absent, size is
    /// unknown, or the server rejects the first `copy-data` chunk with `SSH_FX_OP_UNSUPPORTED`.
    /// This guarantees `SSH_FXF_EXCL` destinations succeed cleanly on fallback and prevents
    /// 0-byte truncation when `LSTAT` omitted file size.
    pub fn copy_file_same_session(
        &mut self,
        target: &SftpCopyTarget<'_>,
        is_cancelled: &dyn Fn() -> bool,
        on_progress: &mut dyn FnMut(u64),
    ) -> Result<u64, SftpError> {
        if is_cancelled() {
            return Err(SftpError::Cancelled);
        }

        let read_handle = self.open(target.src_path, SSH_FXF_READ, SftpAttrs::default())?;
        let authoritative_size = match self.fstat(&read_handle) {
            Ok(attrs) => attrs.size.or(target.known_size),
            Err(err) if err.is_transport_error() => return Err(err),
            Err(_) => target.known_size,
        };

        let write_handle = match self.open(target.dst_path, target.dst_pflags, target.dst_attrs) {
            Ok(h) => h,
            Err(err) => {
                if !err.is_transport_error()
                    && let Err(close_err) = self.close(&read_handle)
                    && close_err.is_transport_error()
                {
                    return Err(close_err);
                }
                return Err(err);
            }
        };

        let copy_res = match (self.supports_copy_data(), authoritative_size) {
            (true, Some(total_bytes)) => match self.copy_handles_via_copy_data(
                &read_handle,
                &write_handle,
                total_bytes,
                is_cancelled,
                on_progress,
            ) {
                Ok(Some(copied)) => Ok(copied),
                Ok(None) => self.copy_handles_via_stream(
                    &read_handle,
                    &write_handle,
                    is_cancelled,
                    on_progress,
                ),
                Err(err) => Err(err),
            },
            _ => {
                self.copy_handles_via_stream(&read_handle, &write_handle, is_cancelled, on_progress)
            }
        };

        let (copied, mut final_err) = match copy_res {
            Ok(n) => (n, None),
            Err(err) => (0, Some(err)),
        };

        if !final_err
            .as_ref()
            .is_some_and(SftpError::is_transport_error)
        {
            let write_close = self.close(&write_handle);
            merge_cleanup_err(&mut final_err, write_close);
        }
        if !final_err
            .as_ref()
            .is_some_and(SftpError::is_transport_error)
        {
            let read_close = self.close(&read_handle);
            merge_cleanup_err(&mut final_err, read_close);
        }

        if let Some(err) = final_err {
            Err(err)
        } else {
            Ok(copied)
        }
    }

    fn copy_handles_via_copy_data(
        &mut self,
        read_handle: &[u8],
        write_handle: &[u8],
        total_bytes: u64,
        is_cancelled: &dyn Fn() -> bool,
        on_progress: &mut dyn FnMut(u64),
    ) -> Result<Option<u64>, SftpError> {
        let mut offset = 0u64;
        while offset < total_bytes {
            if is_cancelled() {
                return Err(SftpError::Cancelled);
            }
            let chunk = (total_bytes - offset).min(SFTP_COPY_DATA_CHUNK_BYTES);
            match self.copy_data_chunk(read_handle, offset, chunk, write_handle, offset) {
                Ok(()) => {
                    offset += chunk;
                    on_progress(chunk);
                }
                Err(SftpError::Status {
                    code: SSH_FX_OP_UNSUPPORTED,
                    ..
                }) if offset == 0 => {
                    return Ok(None);
                }
                Err(err) => return Err(err),
            }
        }
        Ok(Some(offset))
    }

    fn copy_handles_via_stream(
        &mut self,
        read_handle: &[u8],
        write_handle: &[u8],
        is_cancelled: &dyn Fn() -> bool,
        on_progress: &mut dyn FnMut(u64),
    ) -> Result<u64, SftpError> {
        const BATCH_REQUESTS: usize = 8;
        let mut read_offset = 0u64;
        let mut write_offset = 0u64;
        let mut chunk_size = SFTP_PIPELINE_CHUNK_SIZE;
        let mut eof = false;
        let mut batch_buf: Vec<u8> = Vec::with_capacity(BATCH_REQUESTS * SFTP_PIPELINE_CHUNK_SIZE);

        while !eof {
            if is_cancelled() {
                return Err(SftpError::Cancelled);
            }
            batch_buf.clear();

            // 1. Issue up to `BATCH_REQUESTS` pipelined READs from `read_handle`.
            let mut in_flight: VecDeque<(u32, u64, usize)> =
                VecDeque::with_capacity(BATCH_REQUESTS);
            let mut next_off = read_offset;
            for _ in 0..BATCH_REQUESTS {
                let req_id = self.alloc_id();
                self.send_read_buffered(req_id, read_handle, next_off, chunk_size as u32)?;
                in_flight.push_back((req_id, next_off, chunk_size));
                next_off += chunk_size as u64;
            }
            self.writer.flush()?;

            let mut read_err: Option<SftpError> = None;
            let mut short_read_hit = false;
            while let Some((expected_id, req_off, req_len)) = in_flight.pop_front() {
                let (pkt_type, body) = match self.read_response(expected_id) {
                    Ok(pkt) => pkt,
                    Err(err) => {
                        read_err = Some(err);
                        break;
                    }
                };
                let mut dec = PacketDecoder::new(&body[4..]);
                match pkt_type {
                    SSH_FXP_DATA => match dec.read_bytes() {
                        Ok(data) if data.len() > req_len => {
                            read_err = Some(SftpError::Protocol(format!(
                                "READ response length {} exceeded requested {req_len}",
                                data.len()
                            )));
                            break;
                        }
                        Ok(data) if data.is_empty() => {
                            eof = true;
                            break;
                        }
                        Ok(data) => {
                            batch_buf.extend_from_slice(&data);
                            read_offset = req_off + data.len() as u64;
                            if data.len() < req_len {
                                short_read_hit = true;
                                if data.len() < chunk_size {
                                    chunk_size = data.len().clamp(1024, SFTP_PIPELINE_CHUNK_SIZE);
                                }
                                break;
                            }
                        }
                        Err(err) => {
                            read_err = Some(err);
                            break;
                        }
                    },
                    SSH_FXP_STATUS => match decode_status(&mut dec) {
                        Ok(SftpError::Status {
                            code: SSH_FX_EOF, ..
                        }) => {
                            eof = true;
                            break;
                        }
                        Ok(status_err) => {
                            read_err = Some(status_err);
                            break;
                        }
                        Err(err) => {
                            read_err = Some(err);
                            break;
                        }
                    },
                    other => {
                        read_err = Some(SftpError::Protocol(format!(
                            "unexpected response {other} to READ"
                        )));
                        break;
                    }
                }
            }

            if !read_err.as_ref().is_some_and(SftpError::is_transport_error)
                && !in_flight.is_empty()
            {
                let drain_res = self.drain_read_responses(&mut in_flight);
                merge_cleanup_err(&mut read_err, drain_res);
            }
            if let Some(err) = read_err {
                return Err(err);
            }
            if batch_buf.is_empty() {
                if short_read_hit {
                    continue;
                }
                break;
            }

            // 2. Write the collected batch to `write_handle` using pipelined WRITE packets.
            let mut write_in_flight: VecDeque<(u32, u64)> = VecDeque::with_capacity(BATCH_REQUESTS);
            let mut write_err: Option<SftpError> = None;
            for slice in batch_buf.chunks(SFTP_PIPELINE_CHUNK_SIZE) {
                if is_cancelled() {
                    write_err = Some(SftpError::Cancelled);
                    break;
                }
                let req_id = self.alloc_id();
                if let Err(err) =
                    self.send_write_buffered(req_id, write_handle, write_offset, slice)
                {
                    write_err = Some(err);
                    break;
                }
                let len = slice.len() as u64;
                write_in_flight.push_back((req_id, len));
                write_offset += len;
            }
            if !write_err
                .as_ref()
                .is_some_and(SftpError::is_transport_error)
                && !write_in_flight.is_empty()
            {
                if let Err(err) = self.writer.flush() {
                    write_err = Some(SftpError::Io(err));
                } else {
                    while let Some((expected_id, chunk_len)) = write_in_flight.pop_front() {
                        match self.expect_ok_status(expected_id, "WRITE") {
                            Ok(()) => {
                                if write_err.is_none() {
                                    on_progress(chunk_len);
                                }
                            }
                            Err(err) => {
                                let broken = err.is_transport_error();
                                merge_cleanup_err(&mut write_err, Err(err));
                                if broken {
                                    break;
                                }
                            }
                        }
                    }
                }
            }
            if let Some(err) = write_err {
                return Err(err);
            }
        }

        Ok(write_offset)
    }

    /// Reads an open remote file handle from offset 0 to EOF using bounded in-flight pipelining
    /// ([`SFTP_PIPELINE_CHUNK_SIZE`] × [`SFTP_PIPELINE_WINDOW`]).
    ///
    /// Handles mid-file short reads cleanly by draining ahead-of-offset responses, probing the
    /// remaining tail, and adapting chunk size if the server enforces a smaller maximum read size.
    /// Always drains remaining in-flight responses before returning on EOF, error, or cooperative
    /// cancel so the SFTP stream stays synchronized for `SSH_FXP_CLOSE`.
    pub fn read_file_pipelined(
        &mut self,
        handle: &[u8],
        known_size: Option<u64>,
        is_cancelled: &dyn Fn() -> bool,
        on_chunk: &mut dyn FnMut(&[u8]) -> Result<(), SftpError>,
    ) -> Result<u64, SftpError> {
        self.read_pipelined_bounded(handle, known_size, None, is_cancelled, on_chunk)
    }

    /// Unified bounded/unbounded pipelined reader shared by [`Self::read_file_pipelined`] and
    /// [`Self::read_file_prefix`].
    ///
    /// Rejects oversized `SSH_FXP_DATA` chunks (`data.len() > req_len`) and breaks immediately on
    /// `SSH_FX_EOF` or empty `SSH_FXP_DATA` so in-flight higher-offset responses are drained
    /// cleanly without emitting post-EOF data.
    fn read_pipelined_bounded(
        &mut self,
        handle: &[u8],
        known_size: Option<u64>,
        max_bytes: Option<u64>,
        is_cancelled: &dyn Fn() -> bool,
        on_chunk: &mut dyn FnMut(&[u8]) -> Result<(), SftpError>,
    ) -> Result<u64, SftpError> {
        let mut chunk_size = SFTP_PIPELINE_CHUNK_SIZE;
        let mut next_read_offset = 0u64;
        let mut total_read = 0u64;
        let mut in_flight: VecDeque<(u32, u64, usize)> =
            VecDeque::with_capacity(SFTP_PIPELINE_WINDOW);
        let mut transport_broken = false;
        let mut first_err: Option<SftpError> = None;

        'outer: loop {
            let within_cap = max_bytes.is_none_or(|cap| next_read_offset < cap);
            if within_cap {
                let wanted_end = match (known_size, max_bytes) {
                    (Some(sz), Some(cap)) if sz < cap => Some(sz.max(1)),
                    (_, Some(cap)) => Some(cap),
                    (Some(sz), None) => Some(sz),
                    (None, None) => None,
                };
                let target_window = match wanted_end {
                    Some(end) if end > next_read_offset => {
                        let remaining = end - next_read_offset;
                        let needed = remaining.div_ceil(chunk_size as u64);
                        usize::try_from(needed)
                            .unwrap_or(SFTP_PIPELINE_WINDOW)
                            .clamp(1, SFTP_PIPELINE_WINDOW)
                    }
                    Some(_) => 1,
                    None => SFTP_PIPELINE_WINDOW,
                };

                let mut sent_any = false;
                while in_flight.len() < target_window
                    && max_bytes.is_none_or(|cap| next_read_offset < cap)
                {
                    if is_cancelled() {
                        first_err = Some(SftpError::Cancelled);
                        break;
                    }
                    let req_len_u64 = match max_bytes {
                        Some(cap) => (cap - next_read_offset).min(chunk_size as u64),
                        None => chunk_size as u64,
                    };
                    let req_len = u32::try_from(req_len_u64).unwrap_or(chunk_size as u32);
                    let req_id = self.alloc_id();
                    if let Err(err) =
                        self.send_read_buffered(req_id, handle, next_read_offset, req_len)
                    {
                        transport_broken = true;
                        first_err = Some(err);
                        break;
                    }
                    in_flight.push_back((req_id, next_read_offset, req_len as usize));
                    next_read_offset += req_len_u64;
                    sent_any = true;
                }
                if sent_any
                    && !transport_broken
                    && let Err(err) = self.writer.flush()
                {
                    transport_broken = true;
                    first_err = Some(SftpError::Io(err));
                }
                if first_err.is_some() {
                    break 'outer;
                }
            }

            let Some((expected_id, req_offset, req_len)) = in_flight.pop_front() else {
                break;
            };

            let (pkt_type, body) = match self.read_response(expected_id) {
                Ok(pkt) => pkt,
                Err(err) => {
                    transport_broken = true;
                    first_err = Some(err);
                    break;
                }
            };
            let mut dec = PacketDecoder::new(&body[4..]);

            match pkt_type {
                SSH_FXP_DATA => {
                    let data = match dec.read_bytes() {
                        Ok(chunk) => chunk,
                        Err(err) => {
                            transport_broken = true;
                            first_err = Some(err);
                            break;
                        }
                    };
                    if data.len() > req_len {
                        transport_broken = true;
                        first_err = Some(SftpError::Protocol(format!(
                            "READ response length {} exceeded requested {req_len}",
                            data.len()
                        )));
                        break;
                    }
                    if data.is_empty() {
                        // Immediate break: drain remaining higher-offset in-flight packets without
                        // emitting post-EOF data if the remote file grew concurrently.
                        break 'outer;
                    }
                    let take = match max_bytes {
                        Some(cap) => {
                            let rem = usize::try_from(cap.saturating_sub(total_read))
                                .unwrap_or(usize::MAX);
                            data.len().min(rem)
                        }
                        None => data.len(),
                    };
                    if let Err(err) = on_chunk(&data[..take]) {
                        first_err = Some(err);
                        break;
                    }
                    total_read += take as u64;
                    if max_bytes.is_some_and(|cap| total_read >= cap) {
                        break 'outer;
                    }

                    if data.len() < req_len {
                        // Short read: drain ahead-of-offset in-flight requests so the wire stays
                        // ordered, then issue one synchronous probe at the exact tail offset.
                        if let Err(err) = self.drain_read_responses(&mut in_flight) {
                            transport_broken = err.is_transport_error();
                            first_err = Some(err);
                            break;
                        }
                        if is_cancelled() {
                            first_err = Some(SftpError::Cancelled);
                            break;
                        }
                        let tail_offset = req_offset + data.len() as u64;
                        let probe_len_u64 = match max_bytes {
                            Some(cap) => {
                                cap.saturating_sub(total_read).min(chunk_size as u64).max(1)
                            }
                            None => chunk_size as u64,
                        };
                        let probe_len = u32::try_from(probe_len_u64).unwrap_or(chunk_size as u32);
                        match self.read_single_chunk(handle, tail_offset, probe_len) {
                            Ok(Some(tail)) if !tail.is_empty() => {
                                let take_tail = match max_bytes {
                                    Some(cap) => {
                                        let rem = usize::try_from(cap.saturating_sub(total_read))
                                            .unwrap_or(usize::MAX);
                                        tail.len().min(rem)
                                    }
                                    None => tail.len(),
                                };
                                if let Err(err) = on_chunk(&tail[..take_tail]) {
                                    first_err = Some(err);
                                    break;
                                }
                                total_read += take_tail as u64;
                                next_read_offset = tail_offset + tail.len() as u64;
                                if max_bytes.is_some_and(|cap| total_read >= cap) {
                                    break 'outer;
                                }
                                if tail.len() < probe_len as usize {
                                    chunk_size = tail.len().clamp(1024, SFTP_PIPELINE_CHUNK_SIZE);
                                }
                            }
                            Ok(_) => {
                                break 'outer;
                            }
                            Err(err) => {
                                transport_broken = err.is_transport_error();
                                first_err = Some(err);
                                break;
                            }
                        }
                    }
                }
                SSH_FXP_STATUS => match decode_status(&mut dec) {
                    Ok(SftpError::Status {
                        code: SSH_FX_EOF, ..
                    }) => {
                        break 'outer;
                    }
                    Ok(status_err) => {
                        first_err = Some(status_err);
                        break;
                    }
                    Err(proto_err) => {
                        transport_broken = true;
                        first_err = Some(proto_err);
                        break;
                    }
                },
                other => {
                    transport_broken = true;
                    first_err = Some(SftpError::Protocol(format!(
                        "unexpected response {other} to READ"
                    )));
                    break;
                }
            }
        }

        if !transport_broken && !in_flight.is_empty() {
            let drain_res = self.drain_read_responses(&mut in_flight);
            merge_cleanup_err(&mut first_err, drain_res);
        }

        if let Some(err) = first_err {
            Err(err)
        } else {
            Ok(total_read)
        }
    }

    /// Reads at most `max_bytes` from `path` over SFTP (`OPEN` → best-effort `FSTAT` → bounded
    /// pipelined `READ` stopping at `max_bytes + 1` or cancellation → `CLOSE`).
    ///
    /// When `strict_max_size` is `true` and `FSTAT` reports a size larger than `max_bytes`, the
    /// handle is closed immediately with zero `SSH_FXP_READ` requests and an empty, `truncated:
    /// true` [`RemotePrefixRead`] is returned. If the file exceeds `max_bytes` during streaming
    /// (for example when `FSTAT` omitted size or the file grew mid-read), reading stops at
    /// `max_bytes + 1` bytes, in-flight responses are drained, `SSH_FXP_CLOSE` is sent, and
    /// `bytes` is cleared (when `strict_max_size`) or truncated to `max_bytes`.
    pub fn read_file_prefix(
        &mut self,
        path: &str,
        max_bytes: usize,
        strict_max_size: bool,
        is_cancelled: &dyn Fn() -> bool,
    ) -> Result<RemotePrefixRead, SftpError> {
        if is_cancelled() {
            return Err(SftpError::Cancelled);
        }

        let handle = self.open(path, SSH_FXF_READ, SftpAttrs::default())?;

        // Best-effort FSTAT to learn total file size and enforce strict pre-check without reading.
        let total_size = match self.fstat(&handle) {
            Ok(attrs) => attrs.size,
            Err(err) if err.is_transport_error() => return Err(err),
            Err(_) => None,
        };

        if strict_max_size && total_size.is_some_and(|sz| sz > max_bytes as u64) {
            if let Err(close_err) = self.close(&handle)
                && close_err.is_transport_error()
            {
                return Err(close_err);
            }
            return Ok(RemotePrefixRead {
                bytes: Vec::new(),
                total_size,
                truncated: true,
            });
        }

        let target_cap = max_bytes.saturating_add(1);
        let initial_cap = total_size
            .and_then(|sz| usize::try_from(sz).ok())
            .map_or(target_cap.min(64 * 1024), |sz| sz.min(target_cap));
        let mut bytes = Vec::with_capacity(initial_cap);

        let mut first_err = self
            .read_pipelined_bounded(
                &handle,
                total_size,
                Some(target_cap as u64),
                is_cancelled,
                &mut |chunk| {
                    bytes.extend_from_slice(chunk);
                    Ok(())
                },
            )
            .err();

        if !first_err
            .as_ref()
            .is_some_and(SftpError::is_transport_error)
        {
            let close_res = self.close(&handle);
            merge_cleanup_err(&mut first_err, close_res);
        }

        if let Some(err) = first_err {
            return Err(err);
        }

        let truncated = bytes.len() > max_bytes;
        if truncated {
            if strict_max_size {
                bytes.clear();
            } else {
                bytes.truncate(max_bytes);
            }
        }
        Ok(RemotePrefixRead {
            bytes,
            total_size,
            truncated,
        })
    }

    /// Streams all bytes from `source` into an open remote file handle using bounded in-flight
    /// pipelined `SSH_FXP_WRITE` requests, draining all in-flight responses cleanly on EOF, error,
    /// or cancel so the stream stays synchronized for `SSH_FXP_CLOSE`.
    pub fn write_stream_pipelined<S: Read>(
        &mut self,
        handle: &[u8],
        source: &mut S,
        is_cancelled: &dyn Fn() -> bool,
        on_progress: &mut dyn FnMut(u64),
    ) -> Result<u64, SftpError> {
        let mut session = SftpWriteState::new(handle.to_vec());
        let mut buf = vec![0u8; SFTP_PIPELINE_CHUNK_SIZE];

        loop {
            if is_cancelled() {
                self.write_state_abort(&mut session)?;
                return Err(SftpError::Cancelled);
            }
            // Coalesce short source reads (e.g. Deflate streams) up to one full SFTP chunk before
            // emitting a packet so network framing overhead stays minimal.
            let mut filled = 0usize;
            while filled < buf.len() {
                match source.read(&mut buf[filled..]) {
                    Ok(0) => break,
                    Ok(n) => {
                        filled += n;
                        if is_cancelled() {
                            break;
                        }
                    }
                    Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
                    Err(err) => {
                        self.write_state_abort(&mut session)?;
                        return Err(SftpError::Status {
                            code: SSH_FX_FAILURE,
                            message: format!("Failed to read local source: {err}"),
                        });
                    }
                }
            }
            if filled == 0 {
                break;
            }
            if is_cancelled() {
                self.write_state_abort(&mut session)?;
                return Err(SftpError::Cancelled);
            }
            if let Err(err) =
                self.write_state_chunk(&mut session, &buf[..filled], is_cancelled, on_progress)
            {
                let drain_res = self.write_state_abort(&mut session);
                if let Err(transport_err) = drain_res
                    && transport_err.is_transport_error()
                {
                    return Err(transport_err);
                }
                return Err(err);
            }
        }

        self.write_state_finish(&mut session, on_progress)
    }

    /// Enqueues `data` into an owned [`SftpWriteState`] pipelined write session.
    pub fn write_state_chunk(
        &mut self,
        state: &mut SftpWriteState,
        data: &[u8],
        is_cancelled: &dyn Fn() -> bool,
        on_progress: &mut dyn FnMut(u64),
    ) -> Result<(), SftpError> {
        for slice in data.chunks(SFTP_PIPELINE_CHUNK_SIZE) {
            if is_cancelled() {
                return Err(SftpError::Cancelled);
            }
            if state.in_flight.len() >= SFTP_PIPELINE_WINDOW {
                if let Err(err) = self.writer.flush() {
                    state.transport_broken = true;
                    return Err(SftpError::Io(err));
                }
                self.write_state_drain_one(state, on_progress)?;
            }
            let req_id = self.alloc_id();
            if let Err(err) = self.send_write_buffered(req_id, &state.handle, state.offset, slice) {
                state.transport_broken = true;
                return Err(err);
            }
            let len = slice.len() as u64;
            state.in_flight.push_back((req_id, len));
            state.offset += len;
        }
        Ok(())
    }

    /// Flushes and drains all remaining in-flight `WRITE` responses for `state`.
    pub fn write_state_finish(
        &mut self,
        state: &mut SftpWriteState,
        on_progress: &mut dyn FnMut(u64),
    ) -> Result<u64, SftpError> {
        if state.transport_broken {
            return Err(SftpError::Protocol(
                "cannot finish SFTP write on broken transport".to_owned(),
            ));
        }
        if !state.in_flight.is_empty()
            && let Err(err) = self.writer.flush()
        {
            state.transport_broken = true;
            return Err(SftpError::Io(err));
        }

        let mut first_err: Option<SftpError> = None;
        while !state.in_flight.is_empty() {
            match self.write_state_drain_one(state, on_progress) {
                Ok(()) => {}
                Err(err) => {
                    let broken = err.is_transport_error();
                    if first_err.is_none() || broken {
                        first_err = Some(err);
                    }
                    if broken {
                        break;
                    }
                }
            }
        }
        if let Some(err) = first_err {
            Err(err)
        } else {
            Ok(state.written_bytes)
        }
    }

    /// Drains any outstanding in-flight `WRITE` responses for `state` after an error or cancel.
    pub fn write_state_abort(&mut self, state: &mut SftpWriteState) -> Result<(), SftpError> {
        if state.transport_broken || state.in_flight.is_empty() {
            state.in_flight.clear();
            return Ok(());
        }
        if let Err(err) = self.writer.flush() {
            state.transport_broken = true;
            state.in_flight.clear();
            return Err(SftpError::Io(err));
        }
        while let Some((expected_id, _)) = state.in_flight.pop_front() {
            let (pkt_type, body) = match read_packet(&mut self.reader) {
                Ok(pkt) => pkt,
                Err(err) => {
                    state.transport_broken = true;
                    state.in_flight.clear();
                    return Err(err);
                }
            };
            let mut dec = PacketDecoder::new(&body);
            let resp_id = match dec.read_u32() {
                Ok(id) => id,
                Err(err) => {
                    state.transport_broken = true;
                    state.in_flight.clear();
                    return Err(err);
                }
            };
            if let Err(err) = ensure_matching_id(expected_id, resp_id) {
                state.transport_broken = true;
                state.in_flight.clear();
                return Err(err);
            }
            if pkt_type != SSH_FXP_STATUS {
                state.transport_broken = true;
                state.in_flight.clear();
                return Err(SftpError::Protocol(format!(
                    "unexpected response {pkt_type} while draining WRITE"
                )));
            }
            if let Err(err) = decode_status(&mut dec) {
                state.transport_broken = true;
                state.in_flight.clear();
                return Err(err);
            }
        }
        Ok(())
    }

    fn write_state_drain_one(
        &mut self,
        state: &mut SftpWriteState,
        on_progress: &mut dyn FnMut(u64),
    ) -> Result<(), SftpError> {
        let Some((expected_id, chunk_len)) = state.in_flight.pop_front() else {
            return Ok(());
        };
        let (pkt_type, body) = match read_packet(&mut self.reader) {
            Ok(pkt) => pkt,
            Err(err) => {
                state.transport_broken = true;
                return Err(err);
            }
        };
        let mut dec = PacketDecoder::new(&body);
        let resp_id = match dec.read_u32() {
            Ok(id) => id,
            Err(err) => {
                state.transport_broken = true;
                return Err(err);
            }
        };
        if let Err(err) = ensure_matching_id(expected_id, resp_id) {
            state.transport_broken = true;
            return Err(err);
        }
        match pkt_type {
            SSH_FXP_STATUS => match decode_status(&mut dec) {
                Ok(SftpError::Status {
                    code: SSH_FX_OK, ..
                }) => {
                    state.written_bytes += chunk_len;
                    on_progress(chunk_len);
                    Ok(())
                }
                Ok(status_err) => Err(status_err),
                Err(proto_err) => {
                    state.transport_broken = true;
                    Err(proto_err)
                }
            },
            other => {
                state.transport_broken = true;
                Err(SftpError::Protocol(format!(
                    "unexpected response {other} to WRITE"
                )))
            }
        }
    }

    fn send_read_buffered(
        &mut self,
        req_id: u32,
        handle: &[u8],
        offset: u64,
        len: u32,
    ) -> Result<(), SftpError> {
        let mut payload = Vec::with_capacity(20 + handle.len());
        push_u32(&mut payload, req_id);
        push_bytes(&mut payload, handle);
        push_u64(&mut payload, offset);
        push_u32(&mut payload, len);
        write_packet_buffered(&mut self.writer, SSH_FXP_READ, &payload)
    }

    fn send_write_buffered(
        &mut self,
        req_id: u32,
        handle: &[u8],
        offset: u64,
        data: &[u8],
    ) -> Result<(), SftpError> {
        let mut payload = Vec::with_capacity(20 + handle.len() + data.len());
        push_u32(&mut payload, req_id);
        push_bytes(&mut payload, handle);
        push_u64(&mut payload, offset);
        push_bytes(&mut payload, data);
        write_packet_buffered(&mut self.writer, SSH_FXP_WRITE, &payload)
    }

    fn read_single_chunk(
        &mut self,
        handle: &[u8],
        offset: u64,
        len: u32,
    ) -> Result<Option<Vec<u8>>, SftpError> {
        let req_id = self.alloc_id();
        self.send_read_buffered(req_id, handle, offset, len)?;
        self.writer.flush()?;

        let (pkt_type, body) = self.read_response(req_id)?;
        let mut dec = PacketDecoder::new(&body[4..]);
        match pkt_type {
            SSH_FXP_DATA => {
                let data = dec.read_bytes()?;
                if data.len() > len as usize {
                    return Err(SftpError::Protocol(format!(
                        "READ response length {} exceeded requested {len}",
                        data.len()
                    )));
                }
                Ok(Some(data))
            }
            SSH_FXP_STATUS => match decode_status(&mut dec)? {
                SftpError::Status {
                    code: SSH_FX_EOF, ..
                } => Ok(None),
                other => Err(other),
            },
            other => Err(SftpError::Protocol(format!(
                "unexpected response {other} to READ"
            ))),
        }
    }

    fn drain_read_responses(
        &mut self,
        in_flight: &mut VecDeque<(u32, u64, usize)>,
    ) -> Result<(), SftpError> {
        if in_flight.is_empty() {
            return Ok(());
        }
        self.writer.flush()?;
        while let Some((expected_id, _, _)) = in_flight.pop_front() {
            let (pkt_type, body) = self.read_response(expected_id)?;
            let mut dec = PacketDecoder::new(&body[4..]);
            match pkt_type {
                SSH_FXP_DATA => {
                    dec.skip_bytes()?;
                }
                SSH_FXP_STATUS => {
                    let _ = decode_status(&mut dec)?;
                }
                other => {
                    return Err(SftpError::Protocol(format!(
                        "unexpected response {other} while draining READ"
                    )));
                }
            }
        }
        Ok(())
    }

    fn expect_ok_status(&mut self, req_id: u32, op_name: &str) -> Result<(), SftpError> {
        let (pkt_type, body) = self.read_response(req_id)?;
        let mut dec = PacketDecoder::new(&body[4..]);
        match pkt_type {
            SSH_FXP_STATUS => match decode_status(&mut dec)? {
                SftpError::Status {
                    code: SSH_FX_OK, ..
                } => Ok(()),
                other => Err(other),
            },
            other => Err(SftpError::Protocol(format!(
                "unexpected response {other} to {op_name}"
            ))),
        }
    }

    fn stat_impl(&mut self, packet_type: u8, path: &str) -> Result<SftpAttrs, SftpError> {
        let req_id = self.alloc_id();
        let mut payload = Vec::with_capacity(8 + path.len());
        push_u32(&mut payload, req_id);
        push_str(&mut payload, path);
        write_packet(&mut self.writer, packet_type, &payload)?;

        let (pkt_type, body) = self.read_response(req_id)?;
        let mut dec = PacketDecoder::new(&body[4..]);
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
                Ok(Some(batch)) if batch.is_empty() => break,
                Ok(Some(batch)) => {
                    for item in batch {
                        if item.filename == "." || item.filename == ".." {
                            continue;
                        }
                        if !is_safe_entry_name(&item.filename) {
                            read_err = Some(SftpError::invalid_entry_name(&item.filename));
                            break;
                        }
                        if entries.len() >= max_entries {
                            truncated = true;
                            break;
                        }
                        entries.push(item);
                    }
                    if read_err.is_some() || truncated {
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

        // Only attempt CLOSE when the transport is still healthy; always escalate transport
        // errors from CLOSE so the session manager evicts a broken/desynchronized session.
        let transport_broken = read_err.as_ref().is_some_and(SftpError::is_transport_error);
        if !transport_broken
            && let Err(close_err) = self.close(&handle)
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

        let (pkt_type, body) = self.read_response(req_id)?;
        let mut dec = PacketDecoder::new(&body[4..]);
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

        let (pkt_type, body) = self.read_response(req_id)?;
        let mut dec = PacketDecoder::new(&body[4..]);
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
}

fn merge_cleanup_err(primary: &mut Option<SftpError>, cleanup: Result<(), SftpError>) {
    if let Err(err) = cleanup
        && (primary.is_none() || err.is_transport_error())
    {
        *primary = Some(err);
    }
}

/// Parameters describing a same-session SFTP file copy.
#[derive(Clone, Copy, Debug)]
pub struct SftpCopyTarget<'a> {
    pub src_path: &'a str,
    pub dst_path: &'a str,
    pub known_size: Option<u64>,
    pub dst_pflags: u32,
    pub dst_attrs: SftpAttrs,
}

/// Owned pipelined write session state for an open remote SFTP file handle.
///
/// Tracks the file handle, current write offset, and bounded in-flight `SSH_FXP_WRITE` queue
/// without borrowing the [`SftpClient`], enabling clean cross-host pipelined streaming across
/// two distinct SSH sessions.
pub struct SftpWriteState {
    pub handle: Vec<u8>,
    offset: u64,
    written_bytes: u64,
    in_flight: VecDeque<(u32, u64)>,
    transport_broken: bool,
}

impl SftpWriteState {
    /// Creates a new pipelined write state starting at offset 0 for `handle`.
    #[must_use]
    pub fn new(handle: Vec<u8>) -> Self {
        Self {
            handle,
            offset: 0,
            written_bytes: 0,
            in_flight: VecDeque::with_capacity(SFTP_PIPELINE_WINDOW),
            transport_broken: false,
        }
    }

    /// Returns `true` if a transport/protocol error broke the underlying SFTP stream.
    #[must_use]
    pub const fn is_transport_broken(&self) -> bool {
        self.transport_broken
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

/// Encodes a single SFTP binary packet without flushing `writer` (used for pipelined batches).
fn write_packet_buffered<W: Write>(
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
    Ok(())
}

/// Encodes and flushes a single SFTP binary packet (`[u32 len][u8 type][payload]`).
pub fn write_packet<W: Write>(
    writer: &mut W,
    packet_type: u8,
    payload: &[u8],
) -> Result<(), SftpError> {
    write_packet_buffered(writer, packet_type, payload)?;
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

pub fn push_u64(buf: &mut Vec<u8>, value: u64) {
    buf.extend_from_slice(&value.to_be_bytes());
}

/// Encodes SFTP v3 `ATTRS` fields (`size`, `permissions`, `mtime`).
pub fn encode_attrs(buf: &mut Vec<u8>, attrs: &SftpAttrs) {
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

    fn skip_bytes(&mut self) -> Result<(), SftpError> {
        let len = self.read_u32()? as usize;
        let _ = self.take(len)?;
        Ok(())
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
        dec.skip_bytes()?;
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
            dec.skip_bytes()?;
            dec.skip_bytes()?;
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
    use std::collections::{HashMap, VecDeque};
    use std::io::Cursor;
    use std::sync::{Arc, Mutex};

    type MockStatOutcome = Result<SftpAttrs, (u32, String)>;

    /// Recorded operation observed by the mock SFTP server for exact wire-format assertions.
    #[derive(Clone, Debug, PartialEq, Eq)]
    enum RecordedOp {
        Mkdir(String, SftpAttrs),
        Remove(String),
        Rmdir(String),
        Rename(String, String),
        PosixRename(String, String),
        Setstat(String, SftpAttrs),
        Readlink(String),
        Symlink {
            first_arg: String,
            second_arg: String,
        },
        CopyData {
            read_offset: u64,
            length: u64,
            write_offset: u64,
        },
    }

    /// Synchronous in-memory mock SFTP v3 server stream for deterministic protocol round-trip tests.
    struct MockSftpServer {
        in_buf: Vec<u8>,
        out_queue: Arc<Mutex<VecDeque<u8>>>,
        dir_batches: Vec<Vec<SftpRawEntry>>,
        raw_name_batches: Vec<Vec<(Vec<u8>, SftpAttrs)>>,
        batch_cursor: usize,
        readdir_count: Arc<Mutex<usize>>,
        closed_handles: Arc<Mutex<Vec<Vec<u8>>>>,
        stat_responses: Vec<(String, MockStatOutcome)>,
        version_extensions: Vec<(String, Vec<u8>)>,
        recorded_ops: Arc<Mutex<Vec<RecordedOp>>>,
        files: Arc<Mutex<HashMap<String, Vec<u8>>>>,
        open_handles: HashMap<Vec<u8>, String>,
        next_handle_id: u32,
        readlink_responses: HashMap<String, String>,
        max_read_chunk: Option<usize>,
        oversize_read_extra_bytes: usize,
        reject_copy_data_unsupported: bool,
        fail_write_after_offset: Option<u64>,
        fstat_unsupported: bool,
        read_request_count: Arc<Mutex<usize>>,
        max_read_offset_seen: Arc<Mutex<u64>>,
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
                raw_name_batches: Vec::new(),
                batch_cursor: 0,
                readdir_count: Arc::new(Mutex::new(0)),
                closed_handles: Arc::clone(&closed_handles),
                stat_responses: Vec::new(),
                version_extensions: Vec::new(),
                recorded_ops: Arc::new(Mutex::new(Vec::new())),
                files: Arc::new(Mutex::new(HashMap::new())),
                open_handles: HashMap::new(),
                next_handle_id: 1,
                readlink_responses: HashMap::new(),
                max_read_chunk: None,
                oversize_read_extra_bytes: 0,
                reject_copy_data_unsupported: false,
                fail_write_after_offset: None,
                fstat_unsupported: false,
                read_request_count: Arc::new(Mutex::new(0)),
                max_read_offset_seen: Arc::new(Mutex::new(0)),
            };
            (server, reader, closed_handles)
        }

        fn enqueue_packet(&self, pkt_type: u8, payload: &[u8]) {
            let mut framed = Vec::new();
            write_packet(&mut framed, pkt_type, payload).expect("frame mock packet");
            self.out_queue.lock().expect("lock queue").extend(framed);
        }

        fn enqueue_status(&self, id: u32, code: u32, msg: &str) {
            let mut resp = Vec::new();
            push_u32(&mut resp, id);
            push_u32(&mut resp, code);
            push_str(&mut resp, msg);
            push_str(&mut resp, "");
            self.enqueue_packet(SSH_FXP_STATUS, &resp);
        }

        fn alloc_handle(&mut self, path: String) -> Vec<u8> {
            let id = self.next_handle_id;
            self.next_handle_id += 1;
            let handle = format!("h{id}").into_bytes();
            self.open_handles.insert(handle.clone(), path);
            handle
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
                    for (name, data) in &self.version_extensions {
                        push_str(&mut resp, name);
                        push_bytes(&mut resp, data);
                    }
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
                SSH_FXP_OPEN => {
                    let id = dec.read_u32().expect("id");
                    let path = dec.read_string_lossy().expect("path");
                    let pflags = dec.read_u32().expect("pflags");
                    let _attrs = decode_attrs(&mut dec).expect("attrs");
                    {
                        let mut files = self.files.lock().expect("lock files");
                        if pflags & SSH_FXF_CREAT != 0 {
                            if pflags & SSH_FXF_EXCL != 0 && files.contains_key(&path) {
                                self.enqueue_status(id, SSH_FX_FAILURE, "File exists");
                                return;
                            }
                            if pflags & SSH_FXF_TRUNC != 0 || !files.contains_key(&path) {
                                files.insert(path.clone(), Vec::new());
                            }
                        } else if !files.contains_key(&path) {
                            self.enqueue_status(id, SSH_FX_NO_SUCH_FILE, "No such file");
                            return;
                        }
                    }
                    let handle = self.alloc_handle(path);
                    let mut resp = Vec::new();
                    push_u32(&mut resp, id);
                    push_bytes(&mut resp, &handle);
                    self.enqueue_packet(SSH_FXP_HANDLE, &resp);
                }
                SSH_FXP_READ => {
                    let id = dec.read_u32().expect("id");
                    let handle = dec.read_bytes().expect("handle");
                    let offset = dec.read_u64().expect("offset") as usize;
                    let req_len = dec.read_u32().expect("len") as usize;
                    *self.read_request_count.lock().expect("read count") += 1;
                    {
                        let mut max_off = self.max_read_offset_seen.lock().expect("max off");
                        *max_off = (*max_off).max((offset + req_len) as u64);
                    }
                    let Some(path) = self.open_handles.get(&handle) else {
                        self.enqueue_status(id, SSH_FX_FAILURE, "Bad handle");
                        return;
                    };
                    let files = self.files.lock().expect("lock files");
                    let Some(content) = files.get(path) else {
                        self.enqueue_status(id, SSH_FX_NO_SUCH_FILE, "Missing");
                        return;
                    };
                    if offset >= content.len() {
                        self.enqueue_status(id, SSH_FX_EOF, "EOF");
                        return;
                    }
                    let cap = self.max_read_chunk.unwrap_or(req_len).min(req_len);
                    let end = (offset + cap).min(content.len());
                    let mut chunk = content[offset..end].to_vec();
                    if self.oversize_read_extra_bytes > 0 {
                        chunk.resize(req_len + self.oversize_read_extra_bytes, b'Z');
                    }
                    let mut resp = Vec::new();
                    push_u32(&mut resp, id);
                    push_bytes(&mut resp, &chunk);
                    self.enqueue_packet(SSH_FXP_DATA, &resp);
                }
                SSH_FXP_WRITE => {
                    let id = dec.read_u32().expect("id");
                    let handle = dec.read_bytes().expect("handle");
                    let offset = dec.read_u64().expect("offset");
                    let data = dec.read_bytes().expect("data");
                    if self
                        .fail_write_after_offset
                        .is_some_and(|limit| offset >= limit)
                    {
                        self.enqueue_status(id, SSH_FX_FAILURE, "No space left on device");
                        return;
                    }
                    let Some(path) = self.open_handles.get(&handle).cloned() else {
                        self.enqueue_status(id, SSH_FX_FAILURE, "Bad handle");
                        return;
                    };
                    let mut files = self.files.lock().expect("lock files");
                    let entry = files.entry(path).or_default();
                    let start = offset as usize;
                    let end = start + data.len();
                    if entry.len() < end {
                        entry.resize(end, 0);
                    }
                    entry[start..end].copy_from_slice(&data);
                    self.enqueue_status(id, SSH_FX_OK, "OK");
                }
                SSH_FXP_OPENDIR => {
                    let id = dec.read_u32().expect("id");
                    let path = dec.read_string_lossy().expect("path");
                    if path == "/root/secret" {
                        self.enqueue_status(id, SSH_FX_PERMISSION_DENIED, "Permission denied");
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
                    *self.readdir_count.lock().expect("readdir count") += 1;
                    if !self.raw_name_batches.is_empty() {
                        if self.batch_cursor < self.raw_name_batches.len() {
                            let batch = &self.raw_name_batches[self.batch_cursor];
                            self.batch_cursor += 1;
                            let mut resp = Vec::new();
                            push_u32(&mut resp, id);
                            push_u32(&mut resp, batch.len() as u32);
                            for (name, attrs) in batch {
                                push_bytes(&mut resp, name);
                                push_str(&mut resp, "");
                                encode_attrs(&mut resp, attrs);
                            }
                            self.enqueue_packet(SSH_FXP_NAME, &resp);
                        } else {
                            self.enqueue_status(id, SSH_FX_EOF, "EOF");
                        }
                    } else if self.batch_cursor < self.dir_batches.len() {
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
                        self.enqueue_status(id, SSH_FX_EOF, "EOF");
                    }
                }
                SSH_FXP_CLOSE => {
                    let id = dec.read_u32().expect("id");
                    let handle = dec.read_bytes().expect("handle");
                    self.open_handles.remove(&handle);
                    self.closed_handles
                        .lock()
                        .expect("lock closed")
                        .push(handle);
                    self.enqueue_status(id, SSH_FX_OK, "OK");
                }
                SSH_FXP_MKDIR => {
                    let id = dec.read_u32().expect("id");
                    let path = dec.read_string_lossy().expect("path");
                    let attrs = decode_attrs(&mut dec).expect("attrs");
                    self.recorded_ops
                        .lock()
                        .expect("ops")
                        .push(RecordedOp::Mkdir(path, attrs));
                    self.enqueue_status(id, SSH_FX_OK, "OK");
                }
                SSH_FXP_REMOVE => {
                    let id = dec.read_u32().expect("id");
                    let path = dec.read_string_lossy().expect("path");
                    self.recorded_ops
                        .lock()
                        .expect("ops")
                        .push(RecordedOp::Remove(path));
                    self.enqueue_status(id, SSH_FX_OK, "OK");
                }
                SSH_FXP_RMDIR => {
                    let id = dec.read_u32().expect("id");
                    let path = dec.read_string_lossy().expect("path");
                    self.recorded_ops
                        .lock()
                        .expect("ops")
                        .push(RecordedOp::Rmdir(path));
                    self.enqueue_status(id, SSH_FX_OK, "OK");
                }
                SSH_FXP_RENAME => {
                    let id = dec.read_u32().expect("id");
                    let old = dec.read_string_lossy().expect("old");
                    let new = dec.read_string_lossy().expect("new");
                    self.recorded_ops
                        .lock()
                        .expect("ops")
                        .push(RecordedOp::Rename(old, new));
                    self.enqueue_status(id, SSH_FX_OK, "OK");
                }
                SSH_FXP_SETSTAT => {
                    let id = dec.read_u32().expect("id");
                    let path = dec.read_string_lossy().expect("path");
                    let attrs = decode_attrs(&mut dec).expect("attrs");
                    self.recorded_ops
                        .lock()
                        .expect("ops")
                        .push(RecordedOp::Setstat(path, attrs));
                    self.enqueue_status(id, SSH_FX_OK, "OK");
                }
                SSH_FXP_READLINK => {
                    let id = dec.read_u32().expect("id");
                    let path = dec.read_string_lossy().expect("path");
                    self.recorded_ops
                        .lock()
                        .expect("ops")
                        .push(RecordedOp::Readlink(path.clone()));
                    if let Some(target) = self.readlink_responses.get(&path) {
                        let mut resp = Vec::new();
                        push_u32(&mut resp, id);
                        push_u32(&mut resp, 1);
                        push_str(&mut resp, target);
                        push_str(&mut resp, "");
                        push_u32(&mut resp, 0);
                        self.enqueue_packet(SSH_FXP_NAME, &resp);
                    } else {
                        self.enqueue_status(id, SSH_FX_NO_SUCH_FILE, "No such symlink");
                    }
                }
                SSH_FXP_SYMLINK => {
                    let id = dec.read_u32().expect("id");
                    let first_arg = dec.read_string_lossy().expect("first");
                    let second_arg = dec.read_string_lossy().expect("second");
                    self.recorded_ops
                        .lock()
                        .expect("ops")
                        .push(RecordedOp::Symlink {
                            first_arg,
                            second_arg,
                        });
                    self.enqueue_status(id, SSH_FX_OK, "OK");
                }
                SSH_FXP_EXTENDED => {
                    let id = dec.read_u32().expect("id");
                    let ext = dec.read_string_lossy().expect("ext");
                    match ext.as_str() {
                        EXT_POSIX_RENAME => {
                            let old = dec.read_string_lossy().expect("old");
                            let new = dec.read_string_lossy().expect("new");
                            self.recorded_ops
                                .lock()
                                .expect("ops")
                                .push(RecordedOp::PosixRename(old, new));
                            self.enqueue_status(id, SSH_FX_OK, "OK");
                        }
                        EXT_COPY_DATA => {
                            let read_handle = dec.read_bytes().expect("read_handle");
                            let read_offset = dec.read_u64().expect("read_offset");
                            let length = dec.read_u64().expect("length");
                            let write_handle = dec.read_bytes().expect("write_handle");
                            let write_offset = dec.read_u64().expect("write_offset");
                            self.recorded_ops
                                .lock()
                                .expect("ops")
                                .push(RecordedOp::CopyData {
                                    read_offset,
                                    length,
                                    write_offset,
                                });
                            if self.reject_copy_data_unsupported {
                                self.enqueue_status(id, SSH_FX_OP_UNSUPPORTED, "Unsupported");
                                return;
                            }
                            let Some(src_path) = self.open_handles.get(&read_handle).cloned()
                            else {
                                self.enqueue_status(id, SSH_FX_FAILURE, "Bad read handle");
                                return;
                            };
                            let Some(dst_path) = self.open_handles.get(&write_handle).cloned()
                            else {
                                self.enqueue_status(id, SSH_FX_FAILURE, "Bad write handle");
                                return;
                            };
                            let mut files = self.files.lock().expect("lock files");
                            let Some(src_bytes) = files.get(&src_path).cloned() else {
                                self.enqueue_status(id, SSH_FX_NO_SUCH_FILE, "Missing src");
                                return;
                            };
                            let r_start = read_offset as usize;
                            let r_end = (r_start + length as usize).min(src_bytes.len());
                            let slice = &src_bytes[r_start..r_end];
                            let dst = files.entry(dst_path).or_default();
                            let w_start = write_offset as usize;
                            let w_end = w_start + slice.len();
                            if dst.len() < w_end {
                                dst.resize(w_end, 0);
                            }
                            dst[w_start..w_end].copy_from_slice(slice);
                            self.enqueue_status(id, SSH_FX_OK, "OK");
                        }
                        other => {
                            self.enqueue_status(
                                id,
                                SSH_FX_OP_UNSUPPORTED,
                                &format!("Unknown extension {other}"),
                            );
                        }
                    }
                }
                SSH_FXP_FSTAT => {
                    let id = dec.read_u32().expect("id");
                    let handle = dec.read_bytes().expect("handle");
                    if self.fstat_unsupported {
                        self.enqueue_status(id, SSH_FX_OP_UNSUPPORTED, "FSTAT unsupported");
                        return;
                    }
                    let Some(path) = self.open_handles.get(&handle) else {
                        self.enqueue_status(id, SSH_FX_FAILURE, "Bad handle");
                        return;
                    };
                    let files = self.files.lock().expect("lock files");
                    let Some(content) = files.get(path) else {
                        self.enqueue_status(id, SSH_FX_NO_SUCH_FILE, "Missing");
                        return;
                    };
                    let mut resp = Vec::new();
                    push_u32(&mut resp, id);
                    encode_attrs(
                        &mut resp,
                        &SftpAttrs {
                            size: Some(content.len() as u64),
                            permissions: Some(S_IFREG | 0o644),
                            mtime: Some(1_700_000_000),
                        },
                    );
                    self.enqueue_packet(SSH_FXP_ATTRS, &resp);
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
                                self.enqueue_status(id, *code, msg);
                            }
                        }
                    } else {
                        self.enqueue_status(id, SSH_FX_NO_SUCH_FILE, "No such file");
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

    #[test]
    fn version_handshake_parses_advertised_extensions_and_plain_v3() {
        // Plain v3 without extension pairs.
        let (plain_server, plain_reader, _) = MockSftpServer::new(vec![]);
        let plain = SftpClient::connect(plain_reader, plain_server).expect("plain handshake");
        assert!(!plain.supports_posix_rename());
        assert!(!plain.supports_copy_data());
        assert_eq!(plain.extensions(), SftpExtensions::default());

        // OpenSSH server advertising posix-rename, copy-data, and extra extensions.
        let (mut ext_server, ext_reader, _) = MockSftpServer::new(vec![]);
        ext_server.version_extensions = vec![
            (EXT_POSIX_RENAME.to_owned(), b"1".to_vec()),
            ("statvfs@openssh.com".to_owned(), b"2".to_vec()),
            (EXT_COPY_DATA.to_owned(), b"1".to_vec()),
        ];
        let ext = SftpClient::connect(ext_reader, ext_server).expect("ext handshake");
        assert!(ext.supports_posix_rename());
        assert!(ext.supports_copy_data());

        // Unsupported extension versions are ignored.
        let (mut v2_server, v2_reader, _) = MockSftpServer::new(vec![]);
        v2_server.version_extensions = vec![
            (EXT_POSIX_RENAME.to_owned(), b"2".to_vec()),
            (EXT_COPY_DATA.to_owned(), b"9".to_vec()),
        ];
        let v2 = SftpClient::connect(v2_reader, v2_server).expect("v2 handshake");
        assert!(!v2.supports_posix_rename());
        assert!(!v2.supports_copy_data());
    }

    #[test]
    fn namespace_and_metadata_packets_encode_and_decode_cleanly() {
        let (mut server, reader, _) = MockSftpServer::new(vec![]);
        server.readlink_responses.insert(
            "/var/www/current".to_owned(),
            "/var/www/releases/42".to_owned(),
        );
        let recorded = Arc::clone(&server.recorded_ops);

        let mut client = SftpClient::connect(reader, server).expect("handshake");
        client.mkdir("/tmp/newdir", Some(0o755)).expect("mkdir");
        client.remove("/tmp/old.txt").expect("remove");
        client.rmdir("/tmp/empty").expect("rmdir");
        client.rename("/tmp/a", "/tmp/b").expect("rename");
        client
            .posix_rename("/tmp/stage", "/tmp/target")
            .expect("posix_rename");
        client
            .setstat(
                "/tmp/target",
                SftpAttrs {
                    size: None,
                    permissions: Some(0o640),
                    mtime: Some(1_700_000_123),
                },
            )
            .expect("setstat");
        assert_eq!(
            client.readlink("/var/www/current").expect("readlink"),
            "/var/www/releases/42"
        );
        // OpenSSH SSH_FXP_SYMLINK expects (targetpath, linkpath) order on the wire.
        client
            .symlink("/var/www/releases/42", "/var/www/next")
            .expect("symlink");

        let ops = recorded.lock().expect("ops");
        assert_eq!(
            ops.as_slice(),
            &[
                RecordedOp::Mkdir(
                    "/tmp/newdir".to_owned(),
                    SftpAttrs {
                        size: None,
                        permissions: Some(0o755),
                        mtime: None,
                    },
                ),
                RecordedOp::Remove("/tmp/old.txt".to_owned()),
                RecordedOp::Rmdir("/tmp/empty".to_owned()),
                RecordedOp::Rename("/tmp/a".to_owned(), "/tmp/b".to_owned()),
                RecordedOp::PosixRename("/tmp/stage".to_owned(), "/tmp/target".to_owned()),
                RecordedOp::Setstat(
                    "/tmp/target".to_owned(),
                    SftpAttrs {
                        size: None,
                        permissions: Some(0o640),
                        mtime: Some(1_700_000_123),
                    },
                ),
                RecordedOp::Readlink("/var/www/current".to_owned()),
                RecordedOp::Symlink {
                    first_arg: "/var/www/releases/42".to_owned(),
                    second_arg: "/var/www/next".to_owned(),
                },
            ]
        );
    }

    #[test]
    fn copy_data_succeeds_when_supported_and_signals_fallback_when_unsupported() {
        let payload: Vec<u8> = (0..100_000).map(|i| (i % 251) as u8).collect();
        let (mut server, reader, closed) = MockSftpServer::new(vec![]);
        server.version_extensions = vec![(EXT_COPY_DATA.to_owned(), b"1".to_vec())];
        let files = Arc::clone(&server.files);
        files
            .lock()
            .expect("files")
            .insert("/src.bin".to_owned(), payload.clone());

        let mut client = SftpClient::connect(reader, server).expect("handshake");
        let mut reported = 0u64;
        let copied = client
            .copy_file_same_session(
                &SftpCopyTarget {
                    src_path: "/src.bin",
                    dst_path: "/dst.bin",
                    known_size: Some(payload.len() as u64),
                    dst_pflags: SSH_FXF_WRITE | SSH_FXF_CREAT | SSH_FXF_EXCL,
                    dst_attrs: SftpAttrs::default(),
                },
                &|| false,
                &mut |delta| reported += delta,
            )
            .expect("copy_data");
        assert_eq!(copied, payload.len() as u64);
        assert_eq!(reported, payload.len() as u64);
        assert_eq!(files.lock().expect("files").get("/dst.bin"), Some(&payload));
        assert_eq!(closed.lock().expect("closed").len(), 2);

        // Server advertising copy-data but rejecting it with SSH_FX_OP_UNSUPPORTED transparently
        // falls back to pipelined streaming across the SAME already-open SSH_FXF_EXCL handles.
        let (mut fb_server, fb_reader, fb_closed) = MockSftpServer::new(vec![]);
        fb_server.version_extensions = vec![(EXT_COPY_DATA.to_owned(), b"1".to_vec())];
        fb_server.reject_copy_data_unsupported = true;
        let fb_files = Arc::clone(&fb_server.files);
        fb_files
            .lock()
            .expect("files")
            .insert("/src.bin".to_owned(), vec![1, 2, 3, 4]);
        let mut fb_client = SftpClient::connect(fb_reader, fb_server).expect("handshake");
        let mut fb_reported = 0u64;
        let fallback_copied = fb_client
            .copy_file_same_session(
                &SftpCopyTarget {
                    src_path: "/src.bin",
                    dst_path: "/dst.bin",
                    known_size: None,
                    dst_pflags: SSH_FXF_WRITE | SSH_FXF_CREAT | SSH_FXF_EXCL,
                    dst_attrs: SftpAttrs::default(),
                },
                &|| false,
                &mut |delta| fb_reported += delta,
            )
            .expect("fallback stream copy over SSH_FXF_EXCL");
        assert_eq!(fallback_copied, 4);
        assert_eq!(fb_reported, 4);
        assert_eq!(
            fb_files.lock().expect("files").get("/dst.bin"),
            Some(&vec![1, 2, 3, 4])
        );
        assert_eq!(fb_closed.lock().expect("closed").len(), 2);
        assert_eq!(
            fb_client.realpath(".").expect("session reusable"),
            "/home/deploy"
        );
    }

    #[test]
    fn pipelined_read_handles_multi_window_short_reads_and_mid_stream_cancel() {
        // 450 KiB (> 12 * 32 KiB pipeline window) with non-chunk-aligned tail.
        let expected: Vec<u8> = (0..450_123).map(|i| ((i * 31) % 256) as u8).collect();
        let (mut server, reader, closed) = MockSftpServer::new(vec![]);
        server
            .files
            .lock()
            .expect("files")
            .insert("/big.bin".to_owned(), expected.clone());
        // Simulate a server enforcing a 10_000-byte maximum read response (mid-file short reads).
        server.max_read_chunk = Some(10_000);

        let mut client = SftpClient::connect(reader, server).expect("handshake");
        let handle = client
            .open("/big.bin", SSH_FXF_READ, SftpAttrs::default())
            .expect("open");
        let mut received = Vec::with_capacity(expected.len());
        let total = client
            .read_file_pipelined(
                &handle,
                Some(expected.len() as u64),
                &|| false,
                &mut |chunk| {
                    received.extend_from_slice(chunk);
                    Ok(())
                },
            )
            .expect("pipelined read");
        client.close(&handle).expect("close");
        assert_eq!(total, expected.len() as u64);
        assert_eq!(received, expected);

        // Cancel partway through a pipelined read; remaining in-flight packets must drain cleanly
        // so close() and subsequent realpath() stay completely synchronized.
        let handle2 = client
            .open("/big.bin", SSH_FXF_READ, SftpAttrs::default())
            .expect("open2");
        let chunks_seen = std::sync::atomic::AtomicUsize::new(0);
        let cancel_err = client
            .read_file_pipelined(
                &handle2,
                None,
                &|| chunks_seen.load(std::sync::atomic::Ordering::SeqCst) >= 3,
                &mut |_| {
                    chunks_seen.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    Ok(())
                },
            )
            .expect_err("cancelled read");
        assert!(matches!(cancel_err, SftpError::Cancelled));
        client.close(&handle2).expect("close after cancel");
        assert_eq!(closed.lock().expect("closed").len(), 2);
        assert_eq!(
            client
                .realpath(".")
                .expect("stream synchronized after cancel"),
            "/home/deploy"
        );
    }

    #[test]
    fn pipelined_write_handles_multi_window_cancel_and_status_error_without_desync() {
        let payload: Vec<u8> = (0..460_000).map(|i| ((i * 17) % 256) as u8).collect();
        let (server, reader, closed) = MockSftpServer::new(vec![]);
        let files = Arc::clone(&server.files);

        let mut client = SftpClient::connect(reader, server).expect("handshake");
        let handle = client
            .open(
                "/uploaded.bin",
                SSH_FXF_WRITE | SSH_FXF_CREAT | SSH_FXF_TRUNC,
                SftpAttrs::default(),
            )
            .expect("open write");
        let mut progress = 0u64;
        let written = client
            .write_stream_pipelined(
                &handle,
                &mut Cursor::new(&payload),
                &|| false,
                &mut |delta| progress += delta,
            )
            .expect("pipelined write");
        client.close(&handle).expect("close write");
        assert_eq!(written, payload.len() as u64);
        assert_eq!(progress, payload.len() as u64);
        assert_eq!(
            files.lock().expect("files").get("/uploaded.bin"),
            Some(&payload)
        );

        // Cancel mid-write: in-flight responses must drain cleanly so close + realpath succeed.
        let handle2 = client
            .open(
                "/cancelled.bin",
                SSH_FXF_WRITE | SSH_FXF_CREAT | SSH_FXF_TRUNC,
                SftpAttrs::default(),
            )
            .expect("open cancel write");
        let checks = std::sync::atomic::AtomicUsize::new(0);
        let cancel_err = client
            .write_stream_pipelined(
                &handle2,
                &mut Cursor::new(&payload),
                &|| checks.fetch_add(1, std::sync::atomic::Ordering::SeqCst) >= 8,
                &mut |_| {},
            )
            .expect_err("cancelled write");
        assert!(matches!(cancel_err, SftpError::Cancelled));
        client.close(&handle2).expect("close after write cancel");
        assert_eq!(closed.lock().expect("closed").len(), 2);
        assert_eq!(
            client
                .realpath(".")
                .expect("stream synchronized after write cancel"),
            "/home/deploy"
        );

        // Mid-pipeline server write failure (e.g., ENOSPC) drains remaining in-flight responses
        // cleanly and leaves the session healthy for close + subsequent commands.
        let (mut fail_server, fail_reader, _) = MockSftpServer::new(vec![]);
        fail_server.fail_write_after_offset = Some((SFTP_PIPELINE_CHUNK_SIZE * 4) as u64);
        let mut fail_client = SftpClient::connect(fail_reader, fail_server).expect("handshake");
        let h_fail = fail_client
            .open(
                "/full.bin",
                SSH_FXF_WRITE | SSH_FXF_CREAT | SSH_FXF_TRUNC,
                SftpAttrs::default(),
            )
            .expect("open fail");
        let err = fail_client
            .write_stream_pipelined(&h_fail, &mut Cursor::new(&payload), &|| false, &mut |_| {})
            .expect_err("write failure");
        assert!(!err.is_transport_error());
        assert_eq!(err.display_message(), "No space left on device");
        fail_client
            .close(&h_fail)
            .expect("close after write failure");
        assert_eq!(
            fail_client
                .realpath(".")
                .expect("stream synchronized after write error"),
            "/home/deploy"
        );
    }

    #[test]
    fn read_file_prefix_handles_exact_fit_truncation_strict_precheck_short_reads_and_cancel() {
        let (server, reader, closed) = MockSftpServer::new(vec![]);
        let read_count = Arc::clone(&server.read_request_count);
        let max_off = Arc::clone(&server.max_read_offset_seen);
        let small = b"hello remote preview\n".to_vec();
        let exact: Vec<u8> = (0..1024).map(|i| (i % 251) as u8).collect();
        let large: Vec<u8> = (0..600_000).map(|i| ((i * 13) % 251) as u8).collect();
        {
            let mut files = server.files.lock().expect("files");
            files.insert("/small.txt".to_owned(), small.clone());
            files.insert("/exact.txt".to_owned(), exact.clone());
            files.insert("/large.log".to_owned(), large.clone());
            files.insert("/empty.txt".to_owned(), Vec::new());
        }

        let mut client = SftpClient::connect(reader, server).expect("handshake");

        // 1. Empty file and small file read completely with `truncated == false`.
        let empty_res = client
            .read_file_prefix("/empty.txt", 1024, false, &|| false)
            .expect("empty prefix");
        assert!(empty_res.bytes.is_empty());
        assert_eq!(empty_res.total_size, Some(0));
        assert!(!empty_res.truncated);

        let small_res = client
            .read_file_prefix("/small.txt", 1024, false, &|| false)
            .expect("small prefix");
        assert_eq!(small_res.bytes, small);
        assert_eq!(small_res.total_size, Some(small.len() as u64));
        assert!(!small_res.truncated);

        // 2. Exact-fit file (`len == max_bytes`) is not truncated.
        let exact_res = client
            .read_file_prefix("/exact.txt", exact.len(), false, &|| false)
            .expect("exact prefix");
        assert_eq!(exact_res.bytes, exact);
        assert_eq!(exact_res.total_size, Some(exact.len() as u64));
        assert!(!exact_res.truncated);

        // 3. Large file stops early near `max_bytes + 1` without downloading the rest.
        *max_off.lock().expect("max off") = 0;
        let max_bytes = 64 * 1024;
        let trunc_res = client
            .read_file_prefix("/large.log", max_bytes, false, &|| false)
            .expect("truncated prefix");
        assert!(trunc_res.truncated);
        assert_eq!(trunc_res.total_size, Some(large.len() as u64));
        assert_eq!(trunc_res.bytes.len(), max_bytes);
        assert_eq!(trunc_res.bytes, large[..max_bytes]);
        assert!(
            *max_off.lock().expect("max off") <= (max_bytes + 1) as u64,
            "prefix read must never request bytes past max_bytes + 1"
        );

        // 4. Strict max-size pre-check closes immediately with zero READ RPCs.
        *read_count.lock().expect("read count") = 0;
        let strict_res = client
            .read_file_prefix("/large.log", 200_000, true, &|| false)
            .expect("strict precheck");
        assert!(strict_res.truncated);
        assert!(strict_res.bytes.is_empty());
        assert_eq!(strict_res.total_size, Some(large.len() as u64));
        assert_eq!(
            *read_count.lock().expect("read count"),
            0,
            "strict oversized FSTAT pre-check must transfer zero payload bytes"
        );

        // 5. Cooperative cancel mid-read drains cleanly and keeps session synchronized.
        let checks = std::sync::atomic::AtomicUsize::new(0);
        let cancel_err = client
            .read_file_prefix("/large.log", 256 * 1024, false, &|| {
                checks.fetch_add(1, std::sync::atomic::Ordering::SeqCst) >= 3
            })
            .expect_err("cancelled prefix");
        assert!(matches!(cancel_err, SftpError::Cancelled));
        assert_eq!(
            client
                .realpath(".")
                .expect("stream synchronized after prefix cancel"),
            "/home/deploy"
        );
        assert_eq!(closed.lock().expect("closed").len(), 6);

        // 6. When FSTAT is unsupported and server enforces short reads, strict max-size still
        //    caps reads at `max_bytes + 1` and returns empty truncated output.
        let (mut no_fstat_server, no_fstat_reader, no_fstat_closed) = MockSftpServer::new(vec![]);
        no_fstat_server.fstat_unsupported = true;
        no_fstat_server.max_read_chunk = Some(4096);
        no_fstat_server
            .files
            .lock()
            .expect("files")
            .insert("/photo.png".to_owned(), vec![0xAB; 50_000]);
        let mut no_fstat_client =
            SftpClient::connect(no_fstat_reader, no_fstat_server).expect("handshake");
        let capped = no_fstat_client
            .read_file_prefix("/photo.png", 16_384, true, &|| false)
            .expect("strict read without fstat");
        assert!(capped.truncated);
        assert!(capped.bytes.is_empty());
        assert_eq!(capped.total_size, None);
        assert_eq!(no_fstat_closed.lock().expect("closed").len(), 1);
        assert_eq!(
            no_fstat_client
                .realpath(".")
                .expect("stream synchronized without fstat"),
            "/home/deploy"
        );
    }

    #[test]
    fn read_file_prefix_propagates_transport_error_on_eof_stream() {
        // Server that closes immediately after VERSION handshake triggers transport I/O error.
        let mut init_resp = Vec::new();
        let mut ver_body = Vec::new();
        push_u32(&mut ver_body, 3);
        write_packet(&mut init_resp, SSH_FXP_VERSION, &ver_body).expect("frame version");

        let mut client =
            SftpClient::connect(Cursor::new(init_resp), Vec::<u8>::new()).expect("handshake");
        let err = client
            .read_file_prefix("/dropped.txt", 1024, false, &|| false)
            .expect_err("transport error");
        assert!(err.is_transport_error());
    }

    #[test]
    fn sftp_readdir_rejects_invalid_entry_names_without_transport_error_and_closes_handle() {
        let invalid_names: &[&[u8]] = &[b"/abs", b"a/../../x", b"sub/file", b"bad\0name", b""];
        let file_attrs = SftpAttrs {
            size: Some(12),
            permissions: Some(S_IFREG | 0o644),
            mtime: Some(1_700_000_000),
        };

        for bad_name in invalid_names {
            let (mut server, reader, closed_handles) = MockSftpServer::new(vec![]);
            let readdir_count = Arc::clone(&server.readdir_count);
            server.raw_name_batches = vec![
                vec![
                    (b".".to_vec(), file_attrs),
                    (b"..".to_vec(), file_attrs),
                    (b"ok.txt".to_vec(), file_attrs),
                    (bad_name.to_vec(), file_attrs),
                ],
                vec![(b"after.txt".to_vec(), file_attrs)],
            ];

            let mut client = SftpClient::connect(reader, server).expect("handshake");
            let err = client
                .read_dir("/untrusted", MAX_REMOTE_DIR_ENTRIES, &|| false)
                .expect_err("invalid entry name must fail");
            assert!(matches!(err, SftpError::InvalidEntryName(_)));
            assert!(!err.is_transport_error());
            assert!(
                err.display_message()
                    .starts_with("Server returned an invalid entry name: ")
            );
            assert!(!err.display_message().contains('\0'));
            assert_eq!(closed_handles.lock().expect("closed").len(), 1);
            assert_eq!(*readdir_count.lock().expect("readdir count"), 1);
            assert_eq!(
                client.realpath(".").expect("session remains synchronized"),
                "/home/deploy"
            );
        }

        // Long names are escaped and truncated so error output stays concise.
        let long_name = format!("{}/tail", "x".repeat(200));
        let formatted = format_invalid_entry_name(&long_name);
        assert!(formatted.ends_with("...\""));
        assert!(formatted.chars().count() <= MAX_INVALID_ENTRY_NAME_CHARS + 5);
        assert_eq!(format_invalid_entry_name("a\0b"), "\"a\\0b\"");
        assert_eq!(format_invalid_entry_name("it's/bad"), "\"it's/bad\"");
    }

    #[test]
    fn sftp_readdir_accepts_unusual_legitimate_and_non_utf8_names() {
        let file_attrs = SftpAttrs {
            size: Some(4),
            permissions: Some(S_IFREG | 0o644),
            mtime: Some(1_700_000_000),
        };
        let (mut server, reader, closed_handles) = MockSftpServer::new(vec![]);
        server.raw_name_batches = vec![vec![
            (b".".to_vec(), file_attrs),
            (b"..".to_vec(), file_attrs),
            (b" a ".to_vec(), file_attrs),
            (b"...".to_vec(), file_attrs),
            (b".config".to_vec(), file_attrs),
            (b"a\\b".to_vec(), file_attrs),
            (b"\xff.txt".to_vec(), file_attrs),
        ]];

        let mut client = SftpClient::connect(reader, server).expect("handshake");
        let (entries, truncated) = client
            .read_dir("/unusual", MAX_REMOTE_DIR_ENTRIES, &|| false)
            .expect("unusual legitimate names must list");
        assert!(!truncated);
        assert_eq!(closed_handles.lock().expect("closed").len(), 1);
        let names: Vec<&str> = entries.iter().map(|e| e.filename.as_str()).collect();
        assert_eq!(names, vec![" a ", "...", ".config", "a\\b", "\u{FFFD}.txt"]);
    }

    #[test]
    fn sftp_rejects_oversized_data_packet_from_server() {
        let (mut server, reader, closed_handles) = MockSftpServer::new(vec![]);
        server
            .files
            .lock()
            .expect("files")
            .insert("/remote/small.bin".to_owned(), b"hello".to_vec());
        server.oversize_read_extra_bytes = 16;

        let mut client = SftpClient::connect(reader, server).expect("handshake");
        let err = client
            .read_file_prefix("/remote/small.bin", 128, false, &|| false)
            .expect_err("server DATA packet larger than requested length must fail");
        assert!(
            matches!(err, SftpError::Protocol(ref msg) if msg.contains("exceeded requested")),
            "expected protocol error for oversized DATA packet, got {err:?}"
        );
        assert!(
            err.is_transport_error(),
            "oversized DATA packet must poison the session so the manager evicts it"
        );
        assert_eq!(closed_handles.lock().expect("closed").len(), 0);
    }

    #[test]
    fn sftp_copy_file_same_session_handles_unknown_size_and_copy_data_fallback_under_excl() {
        let payload = vec![0x5Au8; 96 * 1024 + 137];

        // 1. fstat resolves unknown size, server rejects copy-data with OP_UNSUPPORTED,
        // and fallback streams over the already-open SSH_FXF_EXCL destination handle.
        let (mut server, reader, closed_handles) = MockSftpServer::new(vec![]);
        server.version_extensions = vec![("copy-data".to_owned(), b"1".to_vec())];
        server.reject_copy_data_unsupported = true;
        let files = Arc::clone(&server.files);
        let ops = Arc::clone(&server.recorded_ops);
        files
            .lock()
            .expect("files")
            .insert("/remote/src.bin".to_owned(), payload.clone());

        let mut client = SftpClient::connect(reader, server).expect("handshake");
        let mut progress_bytes = 0u64;
        let copied = client
            .copy_file_same_session(
                &SftpCopyTarget {
                    src_path: "/remote/src.bin",
                    dst_path: "/remote/dst.bin",
                    known_size: None,
                    dst_pflags: SSH_FXF_WRITE | SSH_FXF_CREAT | SSH_FXF_EXCL,
                    dst_attrs: SftpAttrs {
                        size: None,
                        permissions: Some(0o644),
                        mtime: Some(1_700_000_000),
                    },
                },
                &|| false,
                &mut |delta| progress_bytes += delta,
            )
            .expect("fallback copy must succeed even with SSH_FXF_EXCL and copy-data rejection");

        assert_eq!(copied, payload.len() as u64);
        assert_eq!(progress_bytes, payload.len() as u64);
        assert!(
            ops.lock()
                .expect("ops")
                .iter()
                .any(|op| matches!(op, RecordedOp::CopyData { .. })),
            "expected copy-data attempt before stream fallback"
        );
        assert_eq!(
            files.lock().expect("files").get("/remote/dst.bin"),
            Some(&payload)
        );
        assert_eq!(closed_handles.lock().expect("closed").len(), 2);

        // 2. When both known_size and fstat are unavailable, streaming still copies the full payload.
        let (mut server2, reader2, closed_handles2) = MockSftpServer::new(vec![]);
        server2.version_extensions = vec![("copy-data".to_owned(), b"1".to_vec())];
        server2.fstat_unsupported = true;
        let files2 = Arc::clone(&server2.files);
        files2
            .lock()
            .expect("files2")
            .insert("/remote/src.bin".to_owned(), payload.clone());

        let mut client2 = SftpClient::connect(reader2, server2).expect("handshake 2");
        let mut progress_bytes2 = 0u64;
        let copied2 = client2
            .copy_file_same_session(
                &SftpCopyTarget {
                    src_path: "/remote/src.bin",
                    dst_path: "/remote/dst2.bin",
                    known_size: None,
                    dst_pflags: SSH_FXF_WRITE | SSH_FXF_CREAT | SSH_FXF_EXCL,
                    dst_attrs: SftpAttrs::default(),
                },
                &|| false,
                &mut |delta| progress_bytes2 += delta,
            )
            .expect("stream copy must handle unknown size when fstat is unsupported");

        assert_eq!(copied2, payload.len() as u64);
        assert_eq!(progress_bytes2, payload.len() as u64);
        assert_eq!(
            files2.lock().expect("files2").get("/remote/dst2.bin"),
            Some(&payload)
        );
        assert_eq!(closed_handles2.lock().expect("closed2").len(), 2);
    }
}
