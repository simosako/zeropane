//! Read-only virtual `.zip` filesystem tree builder and bounded 2-slot archive index cache.
//!
//! Built on [`crate::zip_index`], this module inspects only Central Directory records under strict
//! byte and entry caps with zero payload decompression, normalizes paths safely against directory
//! traversal, synthesizes missing intermediate directories, and serves [`crate::fs::DirListing`]
//! results off the UI thread.

use std::collections::HashMap;
use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::SystemTime;

use crate::fs::{DirEntry, DirListing, EntryKind, SortSpec, format_modified, sort_entries};
use crate::location::{Location, ZipPath};
use crate::zip_index::{
    ZipIndexEntry, ZipIndexSummary, ZipReadError, read_zip_central_directory_ordered,
};

/// Maximum Central Directory bytes inspected for virtual `.zip` browsing (16 MiB).
pub(crate) const VIRTUAL_CD_MAX_BYTES: usize = 16 * 1024 * 1024;

/// Maximum Central Directory entries indexed for virtual `.zip` browsing.
pub(crate) const VIRTUAL_MAX_ENTRIES: usize = 100_000;

/// Maximum path nesting depth allowed for a single normalized `.zip` entry path.
///
/// Prevents quadratic `O(depth^2)` memory amplification from a single crafted 64 KiB path full of
/// nested single-character directories.
const MAX_ZIP_PATH_DEPTH: usize = 256;

/// Maximum normalized UTF-8 byte length allowed for a single `.zip` entry path.
const MAX_ZIP_PATH_BYTES: usize = 4_096;

/// Maximum total virtual directory buckets synthesized inside a single [`ZipArchiveIndex`].
const MAX_SYNTHESIZED_DIRS: usize = 100_000;

/// Maximum number of active `.zip` archive indexes retained in memory simultaneously (one per pane).
const MAX_CACHED_ARCHIVES: usize = 2;

/// File metadata fingerprint used to validate cached `.zip` indexes against on-disk changes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ZipArchiveFingerprint {
    pub archive: PathBuf,
    pub len: u64,
    pub modified: Option<SystemTime>,
}

/// Captures `(archive_path, file_len, mtime)` for a local `.zip` archive file.
pub(crate) fn stat_archive_fingerprint(archive: &Path) -> Result<ZipArchiveFingerprint, String> {
    let meta = fs::metadata(archive).map_err(|err| format_archive_io_error(archive, &err))?;
    if !meta.is_file() {
        return Err(format!("Not a regular ZIP archive: {}", archive.display()));
    }
    Ok(ZipArchiveFingerprint {
        archive: archive.to_path_buf(),
        len: meta.len(),
        modified: meta.modified().ok(),
    })
}

/// Normalized virtual entry stored in [`ZipArchiveIndex`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ZipVirtualNode {
    pub name: String,
    pub inner_path: String,
    pub is_dir: bool,
    pub uncompressed_size: u64,
    pub compressed_size: u64,
    pub compression_method: u16,
    pub crc32: u32,
    pub local_header_offset: u64,
    pub encrypted: bool,
    pub modified: Option<SystemTime>,
    pub unix_mode: Option<u32>,
    pub is_symlink: bool,
}

/// Safely normalizes a raw ZIP Central Directory entry path into a slash-separated archive-relative
/// path without leading or trailing `'/'`.
///
/// - Converts `\` separators to `/`.
/// - Strips leading `/` and `./` prefixes as well as redundant slashes and trailing `/`.
/// - Rejects any path containing NUL bytes (`\0`) or any `..` traversal segment.
/// - Returns `None` for empty/root-only paths (such as `""`, `"/"`, or `"./"`).
#[must_use]
pub(crate) fn normalize_zip_entry_path(raw: &str) -> Option<String> {
    if raw.contains('\0') {
        return None;
    }

    let mut segments: Vec<&str> = Vec::new();
    let mut byte_len = 0usize;
    for segment in raw.split(['/', '\\']) {
        match segment {
            "" | "." => {}
            ".." => return None,
            other => {
                if segments.len() >= MAX_ZIP_PATH_DEPTH {
                    return None;
                }
                if !segments.is_empty() {
                    byte_len = byte_len.saturating_add(1);
                }
                byte_len = byte_len.saturating_add(other.len());
                if byte_len > MAX_ZIP_PATH_BYTES {
                    return None;
                }
                segments.push(other);
            }
        }
    }

    if segments.is_empty() {
        return None;
    }

    Some(segments.join("/"))
}

/// A single descendant entry inside a collected virtual `.zip` subtree, with its path relative to
/// the extracted root.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ZipSubtreeEntry {
    pub rel_path: String,
    pub node: ZipVirtualNode,
}

/// Deterministic extraction plan for a single file, symbolic link, or virtual directory subtree.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ZipSubtreePlan {
    pub root: ZipVirtualNode,
    /// Depth-first ordered descendants of `root` (empty for non-directories or empty folders).
    pub descendants: Vec<ZipSubtreeEntry>,
    /// Exact sum of `uncompressed_size` across all non-directory entries in the subtree.
    pub total_uncompressed_bytes: u64,
}

/// Indexed read-only virtual directory tree for a single `.zip` archive.
#[derive(Clone, Debug)]
pub(crate) struct ZipArchiveIndex {
    pub fingerprint: ZipArchiveFingerprint,
    /// Normalized directory `inner_path` (`""` for root) -> child nodes sorted by `name`.
    dirs: HashMap<String, Vec<ZipVirtualNode>>,
    pub truncated: bool,
    #[cfg(test)]
    pub has_encrypted: bool,
}

impl ZipArchiveIndex {
    /// Builds a virtual directory tree from a parsed Central Directory summary.
    #[must_use]
    pub(crate) fn from_summary(
        fingerprint: ZipArchiveFingerprint,
        summary: ZipIndexSummary,
    ) -> Self {
        let mut dir_maps: HashMap<String, HashMap<String, ZipVirtualNode>> = HashMap::new();
        dir_maps.insert(String::new(), HashMap::new());
        let mut truncated = summary.truncated;

        for entry in summary.entries {
            if !insert_entry(&mut dir_maps, entry) {
                truncated = true;
            }
        }

        let mut dirs = HashMap::with_capacity(dir_maps.len());
        for (dir_path, children_map) in dir_maps {
            let mut children: Vec<ZipVirtualNode> = children_map.into_values().collect();
            children.sort_by(|a, b| a.name.cmp(&b.name));
            dirs.insert(dir_path, children);
        }

        Self {
            fingerprint,
            dirs,
            truncated,
            #[cfg(test)]
            has_encrypted: summary.has_encrypted,
        }
    }

    /// Returns `true` when `inner_path` (`""` for root) exists as a virtual directory in this
    /// archive.
    #[must_use]
    pub(crate) fn directory_exists(&self, inner_path: &str) -> bool {
        self.dirs.contains_key(inner_path)
    }

    /// Looks up a single virtual node by its normalized `inner_path` in `O(log k)` time.
    #[must_use]
    pub(crate) fn lookup_node(&self, inner_path: &str) -> Option<&ZipVirtualNode> {
        if inner_path.is_empty() {
            return None;
        }
        let (parent, name) = match inner_path.rsplit_once('/') {
            Some((p, n)) => (p, n),
            None => ("", inner_path),
        };
        let children = self.dirs.get(parent)?;
        let idx = children
            .binary_search_by(|node| node.name.as_str().cmp(name))
            .ok()?;
        children.get(idx)
    }

    /// Returns the direct child count of virtual directory `inner_path`, if it exists.
    #[must_use]
    pub(crate) fn direct_child_count(&self, inner_path: &str) -> Option<usize> {
        self.dirs.get(inner_path).map(Vec::len)
    }

    /// Collects a deterministic depth-first extraction plan for a file, symbolic link, or virtual
    /// folder at `inner_path`, along with the exact total uncompressed byte count.
    #[must_use]
    pub(crate) fn collect_subtree(&self, inner_path: &str) -> Option<ZipSubtreePlan> {
        let root = self.lookup_node(inner_path)?.clone();
        if !root.is_dir {
            let total_uncompressed_bytes = root.uncompressed_size;
            return Some(ZipSubtreePlan {
                root,
                descendants: Vec::new(),
                total_uncompressed_bytes,
            });
        }

        let mut descendants = Vec::new();
        let mut total_uncompressed_bytes = 0u64;
        // Iterative pre-order DFS to avoid call-stack overflow on deeply nested archives.
        let mut stack: Vec<(&str, String, usize)> = vec![(&root.inner_path, String::new(), 0)];
        while let Some(frame) = stack.last_mut() {
            let Some(children) = self.dirs.get(frame.0) else {
                stack.pop();
                continue;
            };
            let Some(child) = children.get(frame.2) else {
                stack.pop();
                continue;
            };
            frame.2 += 1;

            let rel_path = if frame.1.is_empty() {
                child.name.clone()
            } else {
                format!("{}/{}", frame.1, child.name)
            };
            if !child.is_dir {
                total_uncompressed_bytes =
                    total_uncompressed_bytes.saturating_add(child.uncompressed_size);
            }
            let is_dir = child.is_dir;
            let child_inner_path = child.inner_path.as_str();
            descendants.push(ZipSubtreeEntry {
                rel_path: rel_path.clone(),
                node: child.clone(),
            });
            if is_dir {
                stack.push((child_inner_path, rel_path, 0));
            }
        }
        Some(ZipSubtreePlan {
            root,
            descendants,
            total_uncompressed_bytes,
        })
    }

    /// Generates a sorted [`DirListing`] for `zip_path` (`inner_path == ""` for archive root).
    pub(crate) fn list_directory(
        &self,
        zip_path: &ZipPath,
        now: SystemTime,
    ) -> Result<DirListing, String> {
        let Some(children) = self.dirs.get(&zip_path.inner_path) else {
            return Err(format!(
                "Folder not found in archive: {}",
                zip_path.header_path_label()
            ));
        };

        let mut entries = Vec::with_capacity(children.len() + 1);
        entries.push(DirEntry::parent_row(zip_path.parent_location()));

        for node in children {
            let kind = if node.is_dir {
                EntryKind::Directory
            } else {
                EntryKind::File
            };
            let size_bytes = (!node.is_dir).then_some(node.uncompressed_size);
            let modified_label = format_modified(node.modified, now);
            let child_loc = Location::Zip(ZipPath {
                archive: zip_path.archive.clone(),
                inner_path: node.inner_path.clone(),
            });
            let entry = DirEntry::from_parts(
                node.name.clone(),
                child_loc,
                kind,
                size_bytes,
                modified_label,
            )
            .with_symlink(node.is_symlink)
            .with_mode(node.unix_mode)
            .with_modified_at(node.modified);
            entries.push(entry);
        }

        sort_entries(&mut entries, SortSpec::default());
        Ok(DirListing {
            entries,
            dev_id: None,
            parent_dev_id: None,
            canonical_cwd: None,
            truncated: self.truncated,
        })
    }
}

/// Inserts `entry` into `dir_maps`. Returns `false` if the synthesized directory cap was hit and
/// the entry had to be truncated.
fn insert_entry(
    dir_maps: &mut HashMap<String, HashMap<String, ZipVirtualNode>>,
    entry: ZipIndexEntry,
) -> bool {
    let Some(norm_path) = normalize_zip_entry_path(&entry.path) else {
        return true;
    };

    let segments: Vec<&str> = norm_path.split('/').collect();
    if segments.is_empty() {
        return true;
    }

    // Synthesize any missing intermediate virtual directories along the ancestor chain.
    let mut parent_path = String::new();
    for &seg in &segments[..segments.len() - 1] {
        let child_path = if parent_path.is_empty() {
            seg.to_owned()
        } else {
            format!("{parent_path}/{seg}")
        };
        if !dir_maps.contains_key(&child_path) {
            if dir_maps.len() >= MAX_SYNTHESIZED_DIRS {
                return false;
            }
            dir_maps.insert(child_path.clone(), HashMap::new());
        }
        let parent_children = dir_maps.entry(parent_path.clone()).or_default();
        match parent_children.get_mut(seg) {
            Some(existing) if existing.is_dir => {}
            Some(existing) => {
                // Promote a conflicting file node to a directory so its descendants remain accessible.
                existing.is_dir = true;
                existing.is_symlink = false;
                existing.uncompressed_size = 0;
                existing.compressed_size = 0;
                existing.compression_method = 0;
                existing.crc32 = 0;
                existing.local_header_offset = 0;
                existing.encrypted = false;
            }
            None => {
                parent_children.insert(
                    seg.to_owned(),
                    ZipVirtualNode {
                        name: seg.to_owned(),
                        inner_path: child_path.clone(),
                        is_dir: true,
                        uncompressed_size: 0,
                        compressed_size: 0,
                        compression_method: 0,
                        crc32: 0,
                        local_header_offset: 0,
                        encrypted: false,
                        modified: None,
                        unix_mode: None,
                        is_symlink: false,
                    },
                );
            }
        }
        parent_path = child_path;
    }

    let leaf_name = segments[segments.len() - 1];
    if entry.is_dir {
        if !dir_maps.contains_key(&norm_path) {
            if dir_maps.len() >= MAX_SYNTHESIZED_DIRS {
                return false;
            }
            dir_maps.insert(norm_path.clone(), HashMap::new());
        }
        let parent_children = dir_maps.entry(parent_path).or_default();
        parent_children.insert(
            leaf_name.to_owned(),
            ZipVirtualNode {
                name: leaf_name.to_owned(),
                inner_path: norm_path,
                is_dir: true,
                uncompressed_size: 0,
                compressed_size: 0,
                compression_method: 0,
                crc32: 0,
                local_header_offset: 0,
                encrypted: entry.encrypted,
                modified: entry.modified,
                unix_mode: entry.unix_mode,
                is_symlink: false,
            },
        );
    } else {
        // If a directory already exists at `norm_path`, keep the directory so descendants stay reachable.
        let already_dir = dir_maps.contains_key(&norm_path)
            || dir_maps
                .get(&parent_path)
                .and_then(|children| children.get(leaf_name))
                .is_some_and(|node| node.is_dir);
        if already_dir {
            return true;
        }
        let parent_children = dir_maps.entry(parent_path).or_default();
        // Last Central Directory entry wins for duplicate files (matching `unzip`/`ditto`).
        parent_children.insert(
            leaf_name.to_owned(),
            ZipVirtualNode {
                name: leaf_name.to_owned(),
                inner_path: norm_path,
                is_dir: false,
                uncompressed_size: entry.uncompressed_size,
                compressed_size: entry.compressed_size,
                compression_method: entry.compression_method,
                crc32: entry.crc32,
                local_header_offset: entry.local_header_offset,
                encrypted: entry.encrypted,
                modified: entry.modified,
                unix_mode: entry.unix_mode,
                is_symlink: entry.is_symlink,
            },
        );
    }
    true
}

/// Bounded 2-slot cache of parsed [`ZipArchiveIndex`] values keyed by archive path, length, and
/// modification timestamp.
#[derive(Default, Debug)]
pub(crate) struct ZipIndexCache {
    /// Ordered from least-recently-used (`0`) to most-recently-used (`len - 1`).
    entries: Vec<Arc<ZipArchiveIndex>>,
}

impl ZipIndexCache {
    /// Returns a cached index if `fingerprint` matches `(archive, len, modified)` exactly.
    pub(crate) fn get_if_fresh(
        &mut self,
        fingerprint: &ZipArchiveFingerprint,
    ) -> Option<Arc<ZipArchiveIndex>> {
        let pos = self
            .entries
            .iter()
            .position(|entry| entry.fingerprint == *fingerprint)?;
        let item = self.entries.remove(pos);
        self.entries.push(Arc::clone(&item));
        Some(item)
    }

    /// Returns a cached index for `archive` without touching disk (used for instant metadata lookups).
    #[must_use]
    pub(crate) fn get_by_archive(&self, archive: &Path) -> Option<Arc<ZipArchiveIndex>> {
        self.entries
            .iter()
            .rev()
            .find(|entry| entry.fingerprint.archive == archive)
            .cloned()
    }

    /// Inserts or replaces an archive index, enforcing the 2-archive memory cap.
    pub(crate) fn insert(&mut self, index: Arc<ZipArchiveIndex>) {
        self.entries
            .retain(|existing| existing.fingerprint.archive != index.fingerprint.archive);
        while self.entries.len() >= MAX_CACHED_ARCHIVES {
            self.entries.remove(0);
        }
        self.entries.push(index);
    }

    /// Evicts any cached index for `archive`.
    pub(crate) fn invalidate_archive(&mut self, archive: &Path) -> bool {
        let before = self.entries.len();
        self.entries
            .retain(|existing| existing.fingerprint.archive != archive);
        self.entries.len() != before
    }

    /// Retains only cached archive indexes referenced by `keep`, evicting all others immediately.
    pub(crate) fn retain_archives(&mut self, keep: &[&Path]) {
        self.entries.retain(|existing| {
            keep.iter()
                .any(|&path| existing.fingerprint.archive == path)
        });
    }

    /// Drops all cached archive indexes immediately (used on standby `⌘W` and quit `⌘Q`).
    pub(crate) fn clear(&mut self) {
        self.entries.clear();
    }

    /// Number of currently cached archive indexes.
    #[cfg(test)]
    #[must_use]
    pub(crate) fn len(&self) -> usize {
        self.entries.len()
    }
}

/// Result of a quiet FSEvents-triggered revalidation of an open `.zip` pane.
#[derive(Debug)]
pub(crate) enum ZipQuietRefresh {
    /// Archive `(len, mtime)` is identical to the cached index; skip re-parse and UI redraw.
    Unchanged,
    /// Archive changed (or cache missed) and was re-indexed, or failed/disappeared on disk.
    Reloaded(Result<DirListing, String>),
}

enum ResolvedArchiveIndex {
    CacheHit(Arc<ZipArchiveIndex>),
    Parsed(Arc<ZipArchiveIndex>),
}

fn resolve_cached_archive_index(
    cache: &Mutex<ZipIndexCache>,
    archive: &Path,
    max_entries: usize,
    max_cd_bytes: usize,
) -> Result<ResolvedArchiveIndex, String> {
    let fingerprint = match stat_archive_fingerprint(archive) {
        Ok(fp) => fp,
        Err(err) => {
            cache
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .invalidate_archive(archive);
            return Err(err);
        }
    };

    if let Some(cached) = cache
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .get_if_fresh(&fingerprint)
    {
        return Ok(ResolvedArchiveIndex::CacheHit(cached));
    }

    let parsed = match parse_archive_index_with_limits(archive, max_entries, max_cd_bytes) {
        Ok(index) => Arc::new(index),
        Err(err) => {
            cache
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .invalidate_archive(archive);
            return Err(err);
        }
    };

    cache
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .insert(Arc::clone(&parsed));
    Ok(ResolvedArchiveIndex::Parsed(parsed))
}

/// Loads (or reuses a fresh cached) [`ZipArchiveIndex`] for `archive` off the UI thread.
pub(crate) fn load_or_get_archive_index(
    cache: &Mutex<ZipIndexCache>,
    archive: &Path,
) -> Result<Arc<ZipArchiveIndex>, String> {
    load_or_get_archive_index_with_limits(cache, archive, VIRTUAL_MAX_ENTRIES, VIRTUAL_CD_MAX_BYTES)
}

pub(crate) fn load_or_get_archive_index_with_limits(
    cache: &Mutex<ZipIndexCache>,
    archive: &Path,
    max_entries: usize,
    max_cd_bytes: usize,
) -> Result<Arc<ZipArchiveIndex>, String> {
    match resolve_cached_archive_index(cache, archive, max_entries, max_cd_bytes)? {
        ResolvedArchiveIndex::CacheHit(index) | ResolvedArchiveIndex::Parsed(index) => Ok(index),
    }
}

/// Lists `zip_path` off the UI thread using `cache`, parsing the Central Directory only on cache
/// miss or when the archive's `(len, mtime)` fingerprint changes.
pub(crate) fn read_zip_directory_listing(
    cache: &Mutex<ZipIndexCache>,
    zip_path: &ZipPath,
    now: SystemTime,
) -> Result<DirListing, String> {
    let index = load_or_get_archive_index(cache, &zip_path.archive)?;
    index.list_directory(zip_path, now)
}

/// Revalidates an open `.zip` pane after an FSEvents notification on the archive's parent folder.
///
/// Returns [`ZipQuietRefresh::Unchanged`] when the archive's `(len, mtime)` matches the cached
/// index so unrelated sibling file changes cause zero re-parsing and zero UI redraws.
pub(crate) fn revalidate_zip_directory_quiet(
    cache: &Mutex<ZipIndexCache>,
    zip_path: &ZipPath,
    now: SystemTime,
) -> ZipQuietRefresh {
    match resolve_cached_archive_index(
        cache,
        &zip_path.archive,
        VIRTUAL_MAX_ENTRIES,
        VIRTUAL_CD_MAX_BYTES,
    ) {
        Ok(ResolvedArchiveIndex::CacheHit(_)) => ZipQuietRefresh::Unchanged,
        Ok(ResolvedArchiveIndex::Parsed(parsed)) => {
            ZipQuietRefresh::Reloaded(parsed.list_directory(zip_path, now))
        }
        Err(err) => ZipQuietRefresh::Reloaded(Err(err)),
    }
}

fn parse_archive_index_with_limits(
    archive: &Path,
    max_entries: usize,
    max_cd_bytes: usize,
) -> Result<ZipArchiveIndex, String> {
    let mut file = File::open(archive).map_err(|err| format_archive_io_error(archive, &err))?;
    // Derive the cached fingerprint from the opened file descriptor to avoid stat/open TOCTOU.
    let meta = file
        .metadata()
        .map_err(|err| format_archive_io_error(archive, &err))?;
    if !meta.is_file() {
        return Err(format!("Not a regular ZIP archive: {}", archive.display()));
    }
    let fingerprint = ZipArchiveFingerprint {
        archive: archive.to_path_buf(),
        len: meta.len(),
        modified: meta.modified().ok(),
    };
    let summary = read_zip_central_directory_ordered(&mut file, max_entries, max_cd_bytes)
        .map_err(|err| format_zip_read_error(archive, err))?;
    Ok(ZipArchiveIndex::from_summary(fingerprint, summary))
}

fn format_archive_io_error(archive: &Path, err: &std::io::Error) -> String {
    let name = crate::fs::entry_display_name(archive);
    match err.kind() {
        std::io::ErrorKind::NotFound => format!("Archive not found: {name}"),
        std::io::ErrorKind::PermissionDenied => format!("Permission denied: {name}"),
        _ => format!("Cannot open {name}: {err}"),
    }
}

fn format_zip_read_error(archive: &Path, err: ZipReadError) -> String {
    let name = crate::fs::entry_display_name(archive);
    match err {
        ZipReadError::Io(io_err) => format_archive_io_error(archive, &io_err),
        ZipReadError::Invalid(reason) => format!("Cannot browse {name}: {reason}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::TestDir;
    use crate::zip_index::{ZIP_CD_HEADER_SIG, ZIP_EOCD_SIG};
    use std::io::Write;
    use std::time::Duration;

    struct RawEntry<'a> {
        name: &'a str,
        uncompressed_size: u32,
        compressed_size: u32,
        flags: u16,
        host_os: u8,
        external_attrs: u32,
    }

    impl<'a> RawEntry<'a> {
        fn file(name: &'a str, size: u32) -> Self {
            Self {
                name,
                uncompressed_size: size,
                compressed_size: size / 2,
                flags: 0,
                host_os: 3,
                external_attrs: (0o100_644u32) << 16,
            }
        }

        fn dir(name: &'a str) -> Self {
            Self {
                name,
                uncompressed_size: 0,
                compressed_size: 0,
                flags: 0,
                host_os: 3,
                external_attrs: (0o040_755u32) << 16,
            }
        }

        fn symlink(name: &'a str) -> Self {
            Self {
                name,
                uncompressed_size: 12,
                compressed_size: 12,
                flags: 0,
                host_os: 19,
                external_attrs: (0o120_777u32) << 16,
            }
        }
    }

    fn write_test_zip(path: &Path, entries: &[RawEntry<'_>]) {
        let mut buf = Vec::new();
        let cd_offset = 0u32;
        for entry in entries {
            let name_bytes = entry.name.as_bytes();
            buf.extend_from_slice(&ZIP_CD_HEADER_SIG.to_le_bytes());
            buf.extend_from_slice(&((u16::from(entry.host_os) << 8) | 20).to_le_bytes());
            buf.extend_from_slice(&20u16.to_le_bytes());
            buf.extend_from_slice(&entry.flags.to_le_bytes());
            buf.extend_from_slice(&8u16.to_le_bytes()); // Deflate
            buf.extend_from_slice(&0u16.to_le_bytes()); // dos time
            buf.extend_from_slice(&0u16.to_le_bytes()); // dos date
            buf.extend_from_slice(&0u32.to_le_bytes()); // crc32
            buf.extend_from_slice(&entry.compressed_size.to_le_bytes());
            buf.extend_from_slice(&entry.uncompressed_size.to_le_bytes());
            buf.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
            buf.extend_from_slice(&0u16.to_le_bytes()); // extra
            buf.extend_from_slice(&0u16.to_le_bytes()); // comment
            buf.extend_from_slice(&0u16.to_le_bytes()); // disk start
            buf.extend_from_slice(&0u16.to_le_bytes()); // internal attrs
            buf.extend_from_slice(&entry.external_attrs.to_le_bytes());
            buf.extend_from_slice(&0u32.to_le_bytes()); // local offset
            buf.extend_from_slice(name_bytes);
        }
        let cd_size = buf.len() as u32;
        buf.extend_from_slice(&ZIP_EOCD_SIG.to_le_bytes());
        buf.extend_from_slice(&0u16.to_le_bytes());
        buf.extend_from_slice(&0u16.to_le_bytes());
        buf.extend_from_slice(&(entries.len() as u16).to_le_bytes());
        buf.extend_from_slice(&(entries.len() as u16).to_le_bytes());
        buf.extend_from_slice(&cd_size.to_le_bytes());
        buf.extend_from_slice(&cd_offset.to_le_bytes());
        buf.extend_from_slice(&0u16.to_le_bytes());

        File::create(path)
            .expect("create test zip")
            .write_all(&buf)
            .expect("write test zip");
    }

    #[test]
    fn normalize_zip_entry_path_sanitizes_separators_prefixes_and_rejects_traversal_and_nul() {
        assert_eq!(
            normalize_zip_entry_path("a\\b\\file.txt"),
            Some("a/b/file.txt".to_owned())
        );
        assert_eq!(
            normalize_zip_entry_path("././src//ui/pane.rs"),
            Some("src/ui/pane.rs".to_owned())
        );
        assert_eq!(
            normalize_zip_entry_path("/leading/slash/dir/"),
            Some("leading/slash/dir".to_owned())
        );
        assert_eq!(normalize_zip_entry_path(""), None);
        assert_eq!(normalize_zip_entry_path("/"), None);
        assert_eq!(normalize_zip_entry_path("./"), None);
        assert_eq!(normalize_zip_entry_path("../escape.txt"), None);
        assert_eq!(normalize_zip_entry_path("a/../../escape.txt"), None);
        assert_eq!(normalize_zip_entry_path("a\\..\\b.txt"), None);
        assert_eq!(normalize_zip_entry_path("bad\0name.txt"), None);
    }

    #[test]
    fn synthesizes_missing_intermediate_dirs_excludes_traversal_and_handles_duplicates_symlinks_and_macosx()
     {
        let dir = TestDir::new("zip-fs-tree");
        let zip_path = dir.path().join("project.zip");
        write_test_zip(
            &zip_path,
            &[
                RawEntry::file("a\\b\\deep.txt", 100),
                RawEntry::file("./a/b/deep.txt", 250), // duplicate: last entry wins
                RawEntry::file("../evil.txt", 99),     // traversal: rejected
                RawEntry::file("good\0evil.txt", 50),  // NUL byte: rejected
                RawEntry::symlink("a/link"),
                RawEntry::file("__MACOSX/._deep.txt", 42),
                RawEntry::dir("App.app/"), // `.app` inside ZIP is a regular virtual directory
                RawEntry::file("App.app/Info.plist", 80),
            ],
        );

        let cache = Mutex::new(ZipIndexCache::default());
        let now = SystemTime::now();

        let root_listing =
            read_zip_directory_listing(&cache, &ZipPath::root(&zip_path), now).expect("root");
        let root_names: Vec<&str> = root_listing
            .entries
            .iter()
            .map(|e| e.name.as_str())
            .collect();
        assert_eq!(root_names, vec!["..", "__MACOSX", "a", "App.app"]);
        assert_eq!(root_listing.entries[0].kind, EntryKind::Parent);
        assert_eq!(
            root_listing.entries[0].path,
            Location::Local(dir.path().to_path_buf())
        );
        // `.app` inside ZIP is a virtual directory, not a launchable macOS AppBundle.
        assert_eq!(root_listing.entries[3].kind, EntryKind::Directory);

        let a_listing =
            read_zip_directory_listing(&cache, &ZipPath::new(&zip_path, "a"), now).expect("a/");
        assert_eq!(
            a_listing
                .entries
                .iter()
                .map(|e| (e.name.as_str(), e.kind, e.is_symlink))
                .collect::<Vec<_>>(),
            vec![
                ("..", EntryKind::Parent, false),
                ("b", EntryKind::Directory, false),
                ("link", EntryKind::File, true),
            ]
        );

        let b_listing =
            read_zip_directory_listing(&cache, &ZipPath::new(&zip_path, "a/b"), now).expect("a/b/");
        assert_eq!(b_listing.entries.len(), 2);
        assert_eq!(b_listing.entries[1].name, "deep.txt");
        // Duplicate file: second CD entry (250 bytes) won.
        assert_eq!(b_listing.entries[1].size_bytes, Some(250));

        // `__MACOSX` remains browseable.
        let macosx_listing =
            read_zip_directory_listing(&cache, &ZipPath::new(&zip_path, "__MACOSX"), now)
                .expect("__MACOSX/");
        assert_eq!(macosx_listing.entries.len(), 2);
        assert_eq!(macosx_listing.entries[1].name, "._deep.txt");
    }

    #[test]
    fn handles_empty_and_encrypted_archives_without_prompting() {
        let dir = TestDir::new("zip-fs-empty-enc");
        let empty_zip = dir.path().join("empty.zip");
        write_test_zip(&empty_zip, &[]);

        let cache = Mutex::new(ZipIndexCache::default());
        let now = SystemTime::now();
        let empty_listing =
            read_zip_directory_listing(&cache, &ZipPath::root(&empty_zip), now).expect("empty");
        assert_eq!(empty_listing.entries.len(), 1);
        assert_eq!(empty_listing.entries[0].kind, EntryKind::Parent);

        let enc_zip = dir.path().join("secret.zip");
        let mut enc_entry = RawEntry::file("vault/key.txt", 64);
        enc_entry.flags = 0x0001; // encrypted
        write_test_zip(&enc_zip, &[enc_entry]);

        let idx = load_or_get_archive_index(&cache, &enc_zip).expect("encrypted index");
        assert!(idx.has_encrypted);
        let node = idx.lookup_node("vault/key.txt").expect("vault/key.txt");
        assert!(node.encrypted);
    }

    #[test]
    fn enforces_entry_and_cd_byte_caps_with_truncation_flag() {
        let dir = TestDir::new("zip-fs-caps");
        let zip_path = dir.path().join("many.zip");
        write_test_zip(
            &zip_path,
            &[
                RawEntry::file("f1.txt", 10),
                RawEntry::file("f2.txt", 20),
                RawEntry::file("f3.txt", 30),
                RawEntry::file("f4.txt", 40),
            ],
        );

        let cache = Mutex::new(ZipIndexCache::default());
        let idx = load_or_get_archive_index_with_limits(&cache, &zip_path, 2, VIRTUAL_CD_MAX_BYTES)
            .expect("entry cap");
        assert!(idx.truncated);
        assert_eq!(idx.direct_child_count(""), Some(2));

        let cache_cd = Mutex::new(ZipIndexCache::default());
        let idx_cd =
            load_or_get_archive_index_with_limits(&cache_cd, &zip_path, 100, 60).expect("cd cap");
        assert!(idx_cd.truncated);
        assert!(idx_cd.direct_child_count("").unwrap_or(0) < 4);
    }

    #[test]
    fn cache_bounds_to_two_archives_and_invalidates_on_fingerprint_change_or_deletion() {
        let dir = TestDir::new("zip-fs-cache");
        let a = dir.path().join("a.zip");
        let b = dir.path().join("b.zip");
        let c = dir.path().join("c.zip");
        write_test_zip(&a, &[RawEntry::file("one.txt", 10)]);
        write_test_zip(&b, &[RawEntry::file("two.txt", 20)]);
        write_test_zip(&c, &[RawEntry::file("three.txt", 30)]);

        let cache = Mutex::new(ZipIndexCache::default());
        let idx_a1 = load_or_get_archive_index(&cache, &a).expect("load a");
        let idx_a2 = load_or_get_archive_index(&cache, &a).expect("cache hit a");
        assert!(Arc::ptr_eq(&idx_a1, &idx_a2));

        let _idx_b = load_or_get_archive_index(&cache, &b).expect("load b");
        assert_eq!(cache.lock().expect("lock").len(), 2);

        // Loading a 3rd archive evicts LRU (`a`).
        let _idx_c = load_or_get_archive_index(&cache, &c).expect("load c");
        assert_eq!(cache.lock().expect("lock").len(), 2);
        assert!(cache.lock().expect("lock").get_by_archive(&a).is_none());
        assert!(cache.lock().expect("lock").get_by_archive(&b).is_some());
        assert!(cache.lock().expect("lock").get_by_archive(&c).is_some());

        // Quiet revalidation returns Unchanged when archive fingerprint is untouched.
        let now = SystemTime::now();
        assert!(matches!(
            revalidate_zip_directory_quiet(&cache, &ZipPath::root(&c), now),
            ZipQuietRefresh::Unchanged
        ));

        // Modifying `c.zip` (different length) invalidates the cache and reloads.
        write_test_zip(
            &c,
            &[
                RawEntry::file("three.txt", 30),
                RawEntry::file("four.txt", 40),
            ],
        );
        match revalidate_zip_directory_quiet(&cache, &ZipPath::root(&c), now) {
            ZipQuietRefresh::Reloaded(Ok(listing)) => {
                assert_eq!(listing.entries.len(), 3); // `..`, `four.txt`, `three.txt`
            }
            other => panic!("expected Reloaded(Ok), got {other:?}"),
        }

        // Deleting `c.zip` evicts the cache and returns an error.
        fs::remove_file(&c).expect("delete c.zip");
        match revalidate_zip_directory_quiet(&cache, &ZipPath::root(&c), now) {
            ZipQuietRefresh::Reloaded(Err(msg)) => {
                assert!(msg.contains("not found"), "unexpected error: {msg}");
            }
            other => panic!("expected Reloaded(Err), got {other:?}"),
        }
        assert!(cache.lock().expect("lock").get_by_archive(&c).is_none());

        // Explicit retain and clear.
        let _ = load_or_get_archive_index(&cache, &a).expect("reload a");
        cache.lock().expect("lock").retain_archives(&[a.as_path()]);
        assert_eq!(cache.lock().expect("lock").len(), 1);
        cache.lock().expect("lock").clear();
        assert_eq!(cache.lock().expect("lock").len(), 0);
        let _ = Duration::from_secs(0);
    }

    #[test]
    fn collect_subtree_handles_files_nested_folders_empty_folders_and_missing_paths() {
        let dir = TestDir::new("zip-fs-subtree");
        let zip_path = dir.path().join("tree.zip");
        write_test_zip(
            &zip_path,
            &[
                RawEntry::file("top.txt", 120),
                RawEntry::dir("empty/"),
                RawEntry::file("pkg/README.md", 50),
                RawEntry::file("pkg/src/main.rs", 300),
                RawEntry::file("pkg/src/lib.rs", 200),
                RawEntry::dir("pkg/assets/"),
                RawEntry::symlink("pkg/current"),
            ],
        );

        let cache = Mutex::new(ZipIndexCache::default());
        let idx = load_or_get_archive_index(&cache, &zip_path).expect("load tree.zip");

        // Missing and root paths return None.
        assert!(idx.collect_subtree("").is_none());
        assert!(idx.collect_subtree("missing/path").is_none());

        // Single file returns empty descendants and its own uncompressed size.
        let file_plan = idx.collect_subtree("top.txt").expect("top.txt plan");
        assert_eq!(file_plan.root.name, "top.txt");
        assert!(!file_plan.root.is_dir);
        assert!(file_plan.descendants.is_empty());
        assert_eq!(file_plan.total_uncompressed_bytes, 120);

        // Empty virtual folder returns zero descendants and zero bytes.
        let empty_plan = idx.collect_subtree("empty").expect("empty plan");
        assert!(empty_plan.root.is_dir);
        assert!(empty_plan.descendants.is_empty());
        assert_eq!(empty_plan.total_uncompressed_bytes, 0);

        // Nested virtual folder returns depth-first deterministic descendants and exact total bytes.
        let pkg_plan = idx.collect_subtree("pkg").expect("pkg plan");
        assert!(pkg_plan.root.is_dir);
        let rels: Vec<(&str, bool, bool)> = pkg_plan
            .descendants
            .iter()
            .map(|e| (e.rel_path.as_str(), e.node.is_dir, e.node.is_symlink))
            .collect();
        assert_eq!(
            rels,
            vec![
                ("README.md", false, false),
                ("assets", true, false),
                ("current", false, true),
                ("src", true, false),
                ("src/lib.rs", false, false),
                ("src/main.rs", false, false),
            ]
        );
        // 50 (README.md) + 12 (symlink current) + 200 (lib.rs) + 300 (main.rs) = 562
        assert_eq!(pkg_plan.total_uncompressed_bytes, 562);
    }

    #[test]
    fn normalize_zip_entry_path_rejects_excessive_depth_and_byte_length() {
        let max_ok_depth = vec!["a"; MAX_ZIP_PATH_DEPTH].join("/");
        assert!(
            normalize_zip_entry_path(&max_ok_depth).is_some(),
            "path at exact MAX_ZIP_PATH_DEPTH should be accepted"
        );

        let too_deep = vec!["a"; MAX_ZIP_PATH_DEPTH + 1].join("/");
        assert!(
            normalize_zip_entry_path(&too_deep).is_none(),
            "path exceeding MAX_ZIP_PATH_DEPTH must be rejected"
        );

        let too_long = "x".repeat(MAX_ZIP_PATH_BYTES + 1);
        assert!(
            normalize_zip_entry_path(&too_long).is_none(),
            "path exceeding MAX_ZIP_PATH_BYTES must be rejected"
        );
    }
}
