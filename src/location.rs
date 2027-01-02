//! Generic pane and entry location abstraction (`Local`, `Ssh`, and read-only virtual `Zip`
//! archives), POSIX path normalization, and `ssh://` URI parsing.

use std::path::{Path, PathBuf};

use crate::fs;

/// Remote SSH connection target parsed from a host alias or `ssh://` URI.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct SshTarget {
    /// `~/.ssh/config` host alias, hostname, or IP address.
    pub host: String,
    /// Optional username override (`-l <user>`).
    pub user: Option<String>,
    /// Optional TCP port override (`-p <port>`).
    pub port: Option<u16>,
}

impl SshTarget {
    /// Creates an SSH target for a host alias or hostname without user/port overrides.
    #[must_use]
    pub fn new(host: impl Into<String>) -> Self {
        Self {
            host: host.into(),
            user: None,
            port: None,
        }
    }

    /// Returns a copy with an optional username override.
    #[cfg(test)]
    #[must_use]
    pub fn with_user(mut self, user: Option<String>) -> Self {
        self.user = user;
        self
    }

    /// Returns a copy with an optional port override.
    #[cfg(test)]
    #[must_use]
    pub const fn with_port(mut self, port: Option<u16>) -> Self {
        self.port = port;
        self
    }

    /// Formats the URI authority `[user@]host[:port]`, bracketing raw IPv6 literals.
    #[must_use]
    pub fn authority(&self) -> String {
        let mut out = String::new();
        if let Some(user) = &self.user {
            out.push_str(user);
            out.push('@');
        }
        if self.host.contains(':') && !self.host.starts_with('[') {
            out.push('[');
            out.push_str(&self.host);
            out.push(']');
        } else {
            out.push_str(&self.host);
        }
        if let Some(port) = self.port {
            out.push(':');
            out.push_str(&port.to_string());
        }
        out
    }

    /// Concise display label used in pane badges and status notices.
    #[must_use]
    pub fn display_label(&self) -> String {
        self.authority()
    }
}

/// Normalized absolute POSIX path on a remote SSH server.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct RemotePath {
    pub target: SshTarget,
    /// Normalized POSIX path, always starting with `'/'`.
    pub path: String,
}

impl RemotePath {
    /// Constructs a normalized remote path on `target`.
    #[must_use]
    pub fn new(target: SshTarget, path: impl AsRef<str>) -> Self {
        Self {
            target,
            path: normalize_posix_path(path.as_ref()),
        }
    }

    /// Returns the parent directory on the same SSH target, or `None` at `'/'`.
    #[must_use]
    pub fn parent(&self) -> Option<Self> {
        posix_parent(&self.path).map(|parent| Self {
            target: self.target.clone(),
            path: parent,
        })
    }

    /// Joins `child` onto this remote path and normalizes the result.
    #[must_use]
    pub fn join(&self, child: &str) -> Self {
        Self {
            target: self.target.clone(),
            path: posix_join(&self.path, child),
        }
    }

    /// Returns the final path component, or `None` for root `'/'`.
    #[must_use]
    pub fn file_name(&self) -> Option<&str> {
        posix_file_name(&self.path)
    }

    /// Returns the final entry name, or `"/"` when pointing at root.
    #[must_use]
    pub fn display_name(&self) -> &str {
        self.file_name().unwrap_or("/")
    }

    /// Returns `true` when `self` equals `ancestor` or is a POSIX path descendant of `ancestor`
    /// on the exact same [`SshTarget`] (respecting segment boundaries so `/var/log2` does not
    /// match `/var/log`).
    #[must_use]
    pub fn is_same_or_descendant_of(&self, ancestor: &Self) -> bool {
        if self.target != ancestor.target {
            return false;
        }
        if self.path == ancestor.path {
            return true;
        }
        if ancestor.path == "/" {
            return true;
        }
        self.path
            .strip_prefix(&ancestor.path)
            .is_some_and(|rest| rest.starts_with('/'))
    }

    /// Rewrites `self` by replacing a matching `old_prefix` with `new_prefix` (for example when
    /// an ancestor directory is renamed or moved). Returns `None` if `self` is not equal to or
    /// inside `old_prefix`.
    #[must_use]
    pub fn rewrite_prefix(&self, old_prefix: &Self, new_prefix: &Self) -> Option<Self> {
        if !self.is_same_or_descendant_of(old_prefix) {
            return None;
        }
        if self.path == old_prefix.path {
            return Some(new_prefix.clone());
        }
        let suffix = if old_prefix.path == "/" {
            self.path.trim_start_matches('/')
        } else {
            &self.path[old_prefix.path.len() + 1..]
        };
        Some(new_prefix.join(suffix))
    }

    /// Formats this location as a canonical `ssh://[user@]host[:port]/path` URI.
    #[must_use]
    pub fn to_uri(&self) -> String {
        format!("ssh://{}{}", self.target.authority(), self.path)
    }

    /// Concise folder title shown on line 1 of the Bookmarks popover (`<host> (/)` for `/`).
    #[must_use]
    pub fn bookmark_title(&self) -> String {
        match self.file_name() {
            Some(name) => name.to_owned(),
            None => format!("{} (/)", self.target.display_label()),
        }
    }

    /// Compact `<host>:<path>` subtitle shown on line 2 of the Bookmarks popover (omits `ssh://`).
    #[must_use]
    pub fn bookmark_subtitle(&self) -> String {
        format!("{}:{}", self.target.display_label(), self.path)
    }

    /// Default macOS Dock right-click menu title (`<folder> (SSH: <host>)`, or `<host> (/)` for `/`).
    #[must_use]
    pub fn dock_bookmark_label(&self) -> String {
        match self.file_name() {
            Some(name) => format!("{name} (SSH: {})", self.target.display_label()),
            None => format!("{} (/)", self.target.display_label()),
        }
    }

    /// Disambiguated macOS Dock right-click menu title when two entries collide (`SSH: <host>:<path>`).
    #[must_use]
    pub fn dock_bookmark_disambiguated_label(&self) -> String {
        format!("SSH: {}:{}", self.target.display_label(), self.path)
    }
}

/// Normalized virtual path inside a local `.zip` archive.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ZipPath {
    /// Absolute local filesystem path to the enclosing `.zip` file.
    pub archive: PathBuf,
    /// Normalized archive-internal POSIX path without leading or trailing `'/'`
    /// (`""` represents the archive root; `"src/ui"` represents `/src/ui`).
    pub inner_path: String,
}

impl ZipPath {
    /// Constructs a [`ZipPath`] pointing at the root of `archive`.
    #[must_use]
    pub fn root(archive: impl Into<PathBuf>) -> Self {
        Self {
            archive: archive.into(),
            inner_path: String::new(),
        }
    }

    /// Constructs a normalized [`ZipPath`] inside `archive`.
    #[must_use]
    pub fn new(archive: impl Into<PathBuf>, inner_path: impl AsRef<str>) -> Self {
        Self {
            archive: archive.into(),
            inner_path: normalize_zip_inner_path(inner_path.as_ref()),
        }
    }

    /// Returns `true` when pointing at the archive root (`""`).
    #[must_use]
    pub fn is_root(&self) -> bool {
        self.inner_path.is_empty()
    }

    /// Returns the display filename of the enclosing `.zip` archive.
    #[must_use]
    pub fn archive_name(&self) -> String {
        fs::entry_display_name(&self.archive)
    }

    /// Returns the enclosing local directory containing the `.zip` archive file.
    #[must_use]
    pub fn archive_parent_dir(&self) -> PathBuf {
        self.archive
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("/"))
            .to_path_buf()
    }

    /// Returns the parent [`Location`]:
    /// - At archive root (`""`): returns `Location::Local` of the enclosing local directory.
    /// - In a nested subdirectory (`"src/ui"`): returns `Location::Zip` for `"src"`.
    /// - In a top-level subdirectory (`"src"`): returns `Location::Zip` at archive root (`""`).
    #[must_use]
    pub fn parent_location(&self) -> Location {
        if self.inner_path.is_empty() {
            return Location::Local(self.archive_parent_dir());
        }
        match self.inner_path.rfind('/') {
            Some(idx) => Location::Zip(Self {
                archive: self.archive.clone(),
                inner_path: self.inner_path[..idx].to_owned(),
            }),
            None => Location::Zip(Self::root(self.archive.clone())),
        }
    }

    /// Returns the final segment of `inner_path`, or `None` at archive root.
    #[must_use]
    pub fn inner_file_name(&self) -> Option<&str> {
        if self.inner_path.is_empty() {
            return None;
        }
        match self.inner_path.rfind('/') {
            Some(idx) => Some(&self.inner_path[idx + 1..]),
            None => Some(self.inner_path.as_str()),
        }
    }

    /// Returns the entry name that should be re-selected in the parent directory when ascending
    /// out of `self` (the archive filename at archive root, or the subdirectory name otherwise).
    #[must_use]
    pub fn exit_selection_name(&self) -> Option<String> {
        if let Some(name) = self.inner_file_name() {
            return Some(name.to_owned());
        }
        self.archive
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
    }

    /// Joins `child` onto this virtual archive path and normalizes the result.
    ///
    /// A leading `'/'` replaces `inner_path` relative to the archive root.
    #[cfg(any(test, feature = "devtools"))]
    #[must_use]
    pub fn join(&self, child: &str) -> Self {
        let normalized_child = child.replace('\\', "/");
        if normalized_child.starts_with('/') {
            return Self::new(self.archive.clone(), normalized_child);
        }
        if self.inner_path.is_empty() {
            Self::new(self.archive.clone(), normalized_child)
        } else {
            Self::new(
                self.archive.clone(),
                format!("{}/{normalized_child}", self.inner_path),
            )
        }
    }

    /// Resolves a relative path against `self`, returning `Location::Local` when `..` ascends
    /// past the archive root into the enclosing local filesystem.
    #[must_use]
    pub fn resolve_relative(&self, rel: &str) -> Location {
        let normalized = rel.replace('\\', "/");
        if normalized.starts_with('/') {
            return Location::Zip(Self::new(self.archive.clone(), normalized));
        }

        let mut parts: Vec<&str> = if self.inner_path.is_empty() {
            Vec::new()
        } else {
            self.inner_path.split('/').collect()
        };
        let mut escaped_to_local: Option<PathBuf> = None;

        for segment in normalized.split('/') {
            match segment {
                "" | "." => {}
                ".." => {
                    if let Some(local) = escaped_to_local.as_mut() {
                        if let Some(parent) = local.parent() {
                            *local = parent.to_path_buf();
                        }
                    } else if parts.pop().is_none() {
                        escaped_to_local = Some(self.archive_parent_dir());
                    }
                }
                other => {
                    if let Some(local) = escaped_to_local.as_mut() {
                        local.push(other);
                    } else {
                        parts.push(other);
                    }
                }
            }
        }

        if let Some(local) = escaped_to_local {
            Location::Local(local)
        } else {
            Location::Zip(Self {
                archive: self.archive.clone(),
                inner_path: parts.join("/"),
            })
        }
    }

    /// Formats the plain-text POSIX path string (`<archive>` at root, `<archive>/<inner_path>`
    /// inside subdirectories) used by `Copy Path` and inline path jump prefill.
    #[must_use]
    pub fn posix_path_string(&self) -> String {
        if self.inner_path.is_empty() {
            self.archive.display().to_string()
        } else {
            format!("{}/{}", self.archive.display(), self.inner_path)
        }
    }

    /// Formats the archive-internal path shown next to the `[ZIP]` pane header badge (`/` or
    /// `/<inner_path>`).
    #[must_use]
    pub fn header_path_label(&self) -> String {
        if self.inner_path.is_empty() {
            "/".to_owned()
        } else {
            format!("/{}", self.inner_path)
        }
    }

    /// Formats the archive-relative display location (`<archive.zip>` or `<archive.zip>/<inner>`).
    #[must_use]
    pub fn archive_relative_label(&self) -> String {
        let name = self.archive_name();
        if self.inner_path.is_empty() {
            name
        } else {
            format!("{name}/{}", self.inner_path)
        }
    }

    /// Returns `true` when `self` equals `ancestor` or is a descendant of `ancestor` within the
    /// exact same `.zip` archive (respecting `/` segment boundaries).
    #[must_use]
    pub fn is_same_or_descendant_of(&self, ancestor: &Self) -> bool {
        if self.archive != ancestor.archive {
            return false;
        }
        if self.inner_path == ancestor.inner_path {
            return true;
        }
        if ancestor.inner_path.is_empty() {
            return true;
        }
        self.inner_path
            .strip_prefix(&ancestor.inner_path)
            .is_some_and(|rest| rest.starts_with('/'))
    }
}

/// Normalizes an archive-internal path without leading or trailing `'/'` (`""` for archive root).
#[must_use]
pub fn normalize_zip_inner_path(raw: &str) -> String {
    let mut parts: Vec<&str> = Vec::new();
    for segment in raw.split(['/', '\\']) {
        match segment {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            other => parts.push(other),
        }
    }
    parts.join("/")
}

/// Generic pane/entry location supporting local macOS paths, remote SSH/SFTP paths, and
/// read-only virtual `.zip` archive paths.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Location {
    Local(PathBuf),
    Ssh(RemotePath),
    Zip(ZipPath),
}

impl Location {
    /// Wraps a local filesystem path.
    #[cfg(any(test, feature = "devtools"))]
    #[must_use]
    pub fn local(path: impl Into<PathBuf>) -> Self {
        Self::Local(path.into())
    }

    /// Wraps a remote SSH target and POSIX path (normalized automatically).
    #[cfg(any(test, feature = "devtools"))]
    #[must_use]
    pub fn ssh(target: SshTarget, path: impl AsRef<str>) -> Self {
        Self::Ssh(RemotePath::new(target, path))
    }

    /// Wraps the root directory of a local `.zip` archive.
    #[must_use]
    pub fn zip_root(archive: impl Into<PathBuf>) -> Self {
        Self::Zip(ZipPath::root(archive))
    }

    /// Wraps a normalized virtual path inside a local `.zip` archive.
    #[cfg(test)]
    #[must_use]
    pub fn zip(archive: impl Into<PathBuf>, inner_path: impl AsRef<str>) -> Self {
        Self::Zip(ZipPath::new(archive, inner_path))
    }

    /// Returns `true` when this location points to the local macOS filesystem.
    #[must_use]
    pub const fn is_local(&self) -> bool {
        matches!(self, Self::Local(_))
    }

    /// Returns `true` when this location points to a remote SSH server.
    #[must_use]
    pub const fn is_remote(&self) -> bool {
        matches!(self, Self::Ssh(_))
    }

    /// Returns `true` when this location points inside a virtual `.zip` archive.
    #[must_use]
    pub const fn is_zip(&self) -> bool {
        matches!(self, Self::Zip(_))
    }

    /// Borrows the underlying local [`Path`] when `self` is [`Location::Local`].
    #[must_use]
    pub fn as_local_path(&self) -> Option<&Path> {
        match self {
            Self::Local(path) => Some(path.as_path()),
            Self::Ssh(_) | Self::Zip(_) => None,
        }
    }

    /// Borrows the underlying [`RemotePath`] when `self` is [`Location::Ssh`].
    #[must_use]
    pub const fn as_ssh(&self) -> Option<&RemotePath> {
        match self {
            Self::Ssh(remote) => Some(remote),
            Self::Local(_) | Self::Zip(_) => None,
        }
    }

    /// Borrows the underlying [`ZipPath`] when `self` is [`Location::Zip`].
    #[must_use]
    pub const fn as_zip(&self) -> Option<&ZipPath> {
        match self {
            Self::Zip(zip) => Some(zip),
            Self::Local(_) | Self::Ssh(_) => None,
        }
    }

    /// Borrows the enclosing local `.zip` archive path when `self` is [`Location::Zip`].
    #[must_use]
    pub fn zip_archive_path(&self) -> Option<&Path> {
        match self {
            Self::Zip(zip) => Some(zip.archive.as_path()),
            Self::Local(_) | Self::Ssh(_) => None,
        }
    }

    /// Borrows the remote [`SshTarget`] when `self` is [`Location::Ssh`].
    #[must_use]
    pub const fn ssh_target(&self) -> Option<&SshTarget> {
        match self {
            Self::Ssh(remote) => Some(&remote.target),
            Self::Local(_) | Self::Zip(_) => None,
        }
    }

    /// Returns the parent directory location, or `None` when already at filesystem root.
    #[must_use]
    pub fn parent(&self) -> Option<Self> {
        match self {
            Self::Local(path) => path
                .parent()
                .map(|parent| Self::Local(parent.to_path_buf())),
            Self::Ssh(remote) => remote.parent().map(Self::Ssh),
            Self::Zip(zip) => Some(zip.parent_location()),
        }
    }

    /// Joins a child entry name or relative path onto this location.
    #[cfg(test)]
    #[must_use]
    pub fn join(&self, child: &str) -> Self {
        match self {
            Self::Local(path) => Self::Local(path.join(child)),
            Self::Ssh(remote) => Self::Ssh(remote.join(child)),
            Self::Zip(zip) => Self::Zip(zip.join(child)),
        }
    }

    /// Returns the final entry name (e.g., `"src"`), or `None` for root `'/'`.
    #[must_use]
    pub fn file_name(&self) -> Option<String> {
        match self {
            Self::Local(path) => path
                .file_name()
                .map(|name| name.to_string_lossy().into_owned()),
            Self::Ssh(remote) => remote.file_name().map(str::to_owned),
            Self::Zip(zip) => zip.exit_selection_name(),
        }
    }

    /// Returns the final entry name, falling back to the full POSIX path for roots.
    #[must_use]
    pub fn display_name(&self) -> String {
        self.file_name().unwrap_or_else(|| self.posix_path_string())
    }

    /// Returns `true` when `self` equals `ancestor` or is a descendant of `ancestor` on the same
    /// filesystem/host boundary.
    #[must_use]
    pub fn is_same_or_descendant_of(&self, ancestor: &Self) -> bool {
        match (self, ancestor) {
            (Self::Local(path), Self::Local(anc)) => path == anc || path.starts_with(anc),
            (Self::Ssh(remote), Self::Ssh(anc)) => remote.is_same_or_descendant_of(anc),
            (Self::Zip(zip), Self::Zip(anc)) => zip.is_same_or_descendant_of(anc),
            (Self::Zip(zip), Self::Local(anc)) => {
                zip.archive == *anc || zip.archive.starts_with(anc)
            }
            _ => false,
        }
    }

    /// Rewrites `self` by replacing a matching `old_prefix` with `new_prefix`.
    #[must_use]
    pub fn rewrite_prefix(&self, old_prefix: &Self, new_prefix: &Self) -> Option<Self> {
        match (self, old_prefix, new_prefix) {
            (Self::Local(path), Self::Local(old), Self::Local(new)) => {
                let rel = path.strip_prefix(old).ok()?;
                if rel.as_os_str().is_empty() {
                    Some(Self::Local(new.clone()))
                } else {
                    Some(Self::Local(new.join(rel)))
                }
            }
            (Self::Ssh(remote), Self::Ssh(old), Self::Ssh(new)) => {
                remote.rewrite_prefix(old, new).map(Self::Ssh)
            }
            (Self::Zip(zip), Self::Local(old), Self::Local(new)) => {
                let rel = zip.archive.strip_prefix(old).ok()?;
                let archive = if rel.as_os_str().is_empty() {
                    new.clone()
                } else {
                    new.join(rel)
                };
                Some(Self::Zip(ZipPath {
                    archive,
                    inner_path: zip.inner_path.clone(),
                }))
            }
            _ => None,
        }
    }

    /// Returns the plain-text absolute POSIX path string used by `Copy Path` (`⌥⌘C`).
    #[must_use]
    pub fn posix_path_string(&self) -> String {
        match self {
            Self::Local(path) => path.display().to_string(),
            Self::Ssh(remote) => remote.path.clone(),
            Self::Zip(zip) => zip.posix_path_string(),
        }
    }

    /// Returns the string prefilled into the inline path editor (`⇧⌘G` / `⌘L`).
    #[must_use]
    pub fn to_editor_string(&self) -> String {
        match self {
            Self::Local(path) => path.display().to_string(),
            Self::Ssh(remote) => remote.to_uri(),
            Self::Zip(zip) => zip.posix_path_string(),
        }
    }

    /// Returns the pane header path text (`~`-abbreviated for local, POSIX path for remote,
    /// `/` or `/<inner_path>` for virtual `.zip` archives).
    #[must_use]
    pub fn header_path_label(&self, home_dir: Option<&Path>) -> String {
        match self {
            Self::Local(path) => fs::abbreviate_home(path, home_dir),
            Self::Ssh(remote) => remote.path.clone(),
            Self::Zip(zip) => zip.header_path_label(),
        }
    }

    /// Concise folder title shown on line 1 of the Bookmarks popover and in bookmark status notices.
    #[must_use]
    pub fn bookmark_title(&self) -> String {
        match self {
            Self::Local(path) => fs::dir_title(path),
            Self::Ssh(remote) => remote.bookmark_title(),
            Self::Zip(zip) => zip
                .inner_file_name()
                .map_or_else(|| zip.archive_name(), str::to_owned),
        }
    }

    /// Compact subtitle shown on line 2 of the Bookmarks popover (`~/...` for local, `<host>:<path>` for remote).
    #[must_use]
    pub fn bookmark_subtitle(&self, home_dir: Option<&Path>) -> String {
        match self {
            Self::Local(path) => fs::abbreviate_home(path, home_dir),
            Self::Ssh(remote) => remote.bookmark_subtitle(),
            Self::Zip(zip) => zip.archive_relative_label(),
        }
    }

    /// Default macOS Dock right-click menu label for this bookmark location.
    #[must_use]
    pub fn dock_bookmark_label(&self) -> String {
        match self {
            Self::Local(path) => fs::dir_title(path),
            Self::Ssh(remote) => remote.dock_bookmark_label(),
            Self::Zip(zip) => zip.archive_relative_label(),
        }
    }

    /// Disambiguated macOS Dock right-click menu label when two bookmarks share the same default label.
    #[must_use]
    pub fn dock_bookmark_disambiguated_label(&self, home_dir: Option<&Path>) -> String {
        match self {
            Self::Local(path) => fs::abbreviate_home(path, home_dir),
            Self::Ssh(remote) => remote.dock_bookmark_disambiguated_label(),
            Self::Zip(zip) => zip.posix_path_string(),
        }
    }
}

impl From<PathBuf> for Location {
    fn from(path: PathBuf) -> Self {
        Self::Local(path)
    }
}

impl From<RemotePath> for Location {
    fn from(remote: RemotePath) -> Self {
        Self::Ssh(remote)
    }
}

impl From<ZipPath> for Location {
    fn from(zip: ZipPath) -> Self {
        Self::Zip(zip)
    }
}

impl PartialEq<PathBuf> for Location {
    fn eq(&self, other: &PathBuf) -> bool {
        self.as_local_path() == Some(other.as_path())
    }
}

impl PartialEq<Path> for Location {
    fn eq(&self, other: &Path) -> bool {
        self.as_local_path() == Some(other)
    }
}

impl PartialEq<&Path> for Location {
    fn eq(&self, other: &&Path) -> bool {
        self.as_local_path() == Some(*other)
    }
}

/// Remote path specification parsed from an SSH URI or target before remote-home expansion.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RemotePathSpec {
    /// Default remote home directory (`ssh://host` or `ssh://host/~`).
    Home,
    /// Path relative to the remote user's home directory (`ssh://host/~/projects`).
    HomeRelative(String),
    /// Explicit absolute POSIX path (`ssh://host/var/log` or `ssh://host/`).
    Absolute(String),
}

impl RemotePathSpec {
    /// Resolves this path specification using the session's cached `remote_home` directory.
    #[must_use]
    pub fn resolve(&self, remote_home: &str) -> String {
        match self {
            Self::Home => normalize_posix_path(remote_home),
            Self::HomeRelative(subpath) => posix_join(remote_home, subpath),
            Self::Absolute(path) => normalize_posix_path(path),
        }
    }
}

/// Parsed SSH target and remote path specification before connecting.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParsedSshLocation {
    pub target: SshTarget,
    pub path: RemotePathSpec,
}

impl ParsedSshLocation {
    /// Converts into a concrete [`RemotePath`] using `remote_home` for `Home` / `HomeRelative`.
    #[cfg(test)]
    #[must_use]
    pub fn into_remote_path(self, remote_home: &str) -> RemotePath {
        let resolved = self.path.resolve(remote_home);
        RemotePath::new(self.target, resolved)
    }
}

/// Normalizes a POSIX path lexically, always returning an absolute path starting with `'/'`.
///
/// Repeated slashes are collapsed, `.` segments are removed, `..` pops the previous segment
/// (clamping at `'/'`), and trailing slashes are stripped except for root `'/'`.
#[must_use]
pub fn normalize_posix_path(raw: &str) -> String {
    let mut parts: Vec<&str> = Vec::new();
    for segment in raw.split('/') {
        match segment {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            other => parts.push(other),
        }
    }
    if parts.is_empty() {
        "/".to_owned()
    } else {
        let mut out = String::with_capacity(raw.len().max(1));
        for part in parts {
            out.push('/');
            out.push_str(part);
        }
        out
    }
}

/// Returns the parent directory of a POSIX path, or `None` when `path` normalizes to `'/'`.
#[must_use]
pub fn posix_parent(path: &str) -> Option<String> {
    let normalized = normalize_posix_path(path);
    if normalized == "/" {
        return None;
    }
    match normalized.rfind('/') {
        Some(0) | None => Some("/".to_owned()),
        Some(idx) => Some(normalized[..idx].to_owned()),
    }
}

/// Joins `child` onto `base` as POSIX paths and normalizes the result.
///
/// If `child` starts with `'/'`, it replaces `base`.
#[must_use]
pub fn posix_join(base: &str, child: &str) -> String {
    if child.starts_with('/') {
        return normalize_posix_path(child);
    }
    let mut combined = String::with_capacity(base.len() + child.len() + 2);
    combined.push_str(base);
    if !combined.ends_with('/') {
        combined.push('/');
    }
    combined.push_str(child);
    normalize_posix_path(&combined)
}

/// Returns the final component of a POSIX path, or `None` for `'/'`.
#[must_use]
pub fn posix_file_name(path: &str) -> Option<&str> {
    let trimmed = path.trim_end_matches('/');
    if trimmed.is_empty() {
        return None;
    }
    match trimmed.rfind('/') {
        Some(idx) => {
            let name = &trimmed[idx + 1..];
            (!name.is_empty()).then_some(name)
        }
        None => Some(trimmed),
    }
}

/// Returns `true` when `name` is a single safe POSIX directory entry name.
///
/// Rejects empty strings, `.`, `..`, and any name containing `/` or `\0`.
/// Does not trim whitespace and does not reject backslashes or UTF-8 replacement characters.
#[must_use]
pub fn is_safe_entry_name(name: &str) -> bool {
    !name.is_empty() && name != "." && name != ".." && !name.contains(['/', '\0'])
}

/// Returns `true` if `raw` begins with the `ssh://` scheme (case-insensitive).
#[must_use]
pub fn is_ssh_uri(raw: &str) -> bool {
    let trimmed = raw.trim();
    trimmed
        .get(..6)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("ssh://"))
}

fn parse_remote_path_spec(path_part: Option<&str>) -> RemotePathSpec {
    match path_part {
        None | Some("/~") | Some("/~/") => RemotePathSpec::Home,
        Some(p) if p.starts_with("/~/") => {
            let suffix = p.trim_start_matches("/~/").trim_start_matches('/');
            if suffix.is_empty() {
                RemotePathSpec::Home
            } else {
                RemotePathSpec::HomeRelative(suffix.to_owned())
            }
        }
        Some(p) => RemotePathSpec::Absolute(normalize_posix_path(p)),
    }
}

/// Parses an `ssh://[user@]host[:port][/path]` URI into an [`SshTarget`] and [`RemotePathSpec`]
/// without trimming trailing whitespace from the path component (used for exact persisted bookmarks).
pub(crate) fn parse_ssh_uri_exact(raw: &str) -> Result<ParsedSshLocation, String> {
    let Some(rest) = raw.strip_prefix("ssh://") else {
        return Err("SSH URI must start with ssh://".to_owned());
    };
    if rest.is_empty() {
        return Err("Enter an SSH host after ssh://".to_owned());
    }

    let (authority, path_part) = match rest.find('/') {
        Some(idx) => (&rest[..idx], Some(&rest[idx..])),
        None => (rest, None),
    };

    let target = parse_ssh_authority(authority)?;
    let path = parse_remote_path_spec(path_part);

    Ok(ParsedSshLocation { target, path })
}

/// Parses an `ssh://[user@]host[:port][/path]` URI into an [`SshTarget`] and [`RemotePathSpec`].
///
/// Supports:
/// - `ssh://prod-web` -> remote home directory
/// - `ssh://prod-web/` -> remote root `/`
/// - `ssh://prod-web/~` -> remote home directory
/// - `ssh://prod-web/~/projects` -> `<remote_home>/projects`
/// - `ssh://deploy@10.0.1.5:2222/var/log` -> explicit user, port, and absolute path
/// - `ssh://[::1]:2222/tmp` -> bracketed IPv6 literal
pub fn parse_ssh_uri(raw: &str) -> Result<ParsedSshLocation, String> {
    let trimmed = raw.trim();
    if !is_ssh_uri(trimmed) {
        return Err("SSH URI must start with ssh://".to_owned());
    }
    parse_ssh_uri_exact(trimmed)
}

/// Parses either a full `ssh://...` URI or a bare `[user@]host[:port]` target entered in the
/// Connect to Server popover.
pub fn parse_connect_target(raw: &str) -> Result<ParsedSshLocation, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("Enter an SSH host or ssh:// URI".to_owned());
    }
    if is_ssh_uri(trimmed) {
        return parse_ssh_uri(trimmed);
    }
    if trimmed.contains("://") {
        return Err("Only ssh:// URLs are supported".to_owned());
    }
    if let Some((authority, path_part)) = trimmed.split_once('/') {
        let target = parse_ssh_authority(authority)?;
        let full_path = format!("/{path_part}");
        let path = parse_remote_path_spec(Some(&full_path));
        return Ok(ParsedSshLocation { target, path });
    }
    let target = parse_ssh_authority(trimmed)?;
    Ok(ParsedSshLocation {
        target,
        path: RemotePathSpec::Home,
    })
}

/// Parses an `[user@]host[:port]` authority string with strict validation against control
/// characters, whitespace, and leading-dash option injection.
pub fn parse_ssh_authority(authority: &str) -> Result<SshTarget, String> {
    if authority.is_empty() {
        return Err("SSH host cannot be empty".to_owned());
    }
    if authority
        .chars()
        .any(|c| c.is_whitespace() || c.is_control())
    {
        return Err("SSH host cannot contain whitespace or control characters".to_owned());
    }

    let (user, host_port) = match authority.rsplit_once('@') {
        Some((u, hp)) => {
            if u.is_empty() {
                return Err("SSH username before '@' cannot be empty".to_owned());
            }
            if u.starts_with('-') {
                return Err("SSH username cannot start with '-'".to_owned());
            }
            (Some(u.to_owned()), hp)
        }
        None => (None, authority),
    };

    if host_port.is_empty() {
        return Err("SSH host cannot be empty".to_owned());
    }

    let (host, port) = if let Some(rest) = host_port.strip_prefix('[') {
        let close = rest
            .find(']')
            .ok_or_else(|| "Unclosed '[' in IPv6 host".to_owned())?;
        let ipv6 = &rest[..close];
        if ipv6.is_empty() {
            return Err("SSH host cannot be empty".to_owned());
        }
        let after = &rest[close + 1..];
        let port = if after.is_empty() {
            None
        } else if let Some(port_str) = after.strip_prefix(':') {
            Some(parse_port(port_str)?)
        } else {
            return Err(format!("Invalid host authority: {authority}"));
        };
        (ipv6.to_owned(), port)
    } else {
        match host_port.rsplit_once(':') {
            Some((h, port_str)) if !h.contains(':') => {
                if h.is_empty() {
                    return Err("SSH host cannot be empty".to_owned());
                }
                (h.to_owned(), Some(parse_port(port_str)?))
            }
            _ => (host_port.to_owned(), None),
        }
    };

    if host.starts_with('-') {
        return Err("SSH host cannot start with '-'".to_owned());
    }

    Ok(SshTarget { host, user, port })
}

fn parse_port(raw: &str) -> Result<u16, String> {
    if raw.is_empty() {
        return Err("SSH port cannot be empty".to_owned());
    }
    let port: u16 = raw
        .parse()
        .map_err(|_| format!("Invalid SSH port: {raw}"))?;
    if port == 0 {
        return Err("SSH port must be between 1 and 65535".to_owned());
    }
    Ok(port)
}

/// Strips a `file://` URI prefix (if present) into a local path string, handling `file://localhost/...`.
#[must_use]
pub fn strip_file_uri(raw: &str) -> Option<&str> {
    let trimmed = raw.trim();
    if !trimmed
        .get(..7)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("file://"))
    {
        return None;
    }
    let rest = &trimmed[7..];
    if let Some(after_local) = rest
        .strip_prefix("localhost")
        .filter(|s| s.starts_with('/'))
    {
        Some(after_local)
    } else if rest.starts_with('/') {
        Some(rest)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_posix_path_handles_slashes_dots_and_root() {
        assert_eq!(normalize_posix_path(""), "/");
        assert_eq!(normalize_posix_path("/"), "/");
        assert_eq!(normalize_posix_path("///"), "/");
        assert_eq!(normalize_posix_path("/var//log/"), "/var/log");
        assert_eq!(normalize_posix_path("var/log/./nginx/.."), "/var/log");
        assert_eq!(normalize_posix_path("/../../etc/hosts"), "/etc/hosts");
        assert_eq!(normalize_posix_path("/a/b/.."), "/a");
        assert_eq!(normalize_posix_path("/a/.."), "/");
    }

    #[test]
    fn posix_parent_and_join_work_at_root_and_nested_paths() {
        assert_eq!(posix_parent("/"), None);
        assert_eq!(posix_parent("///"), None);
        assert_eq!(posix_parent("/var"), Some("/".to_owned()));
        assert_eq!(posix_parent("/var/log/nginx"), Some("/var/log".to_owned()));

        assert_eq!(posix_join("/", "var"), "/var");
        assert_eq!(posix_join("/var/log", "syslog"), "/var/log/syslog");
        assert_eq!(posix_join("/var/log", "../tmp/a"), "/var/tmp/a");
        assert_eq!(posix_join("/var/log", "/etc/ssh"), "/etc/ssh");
    }

    #[test]
    fn posix_file_name_extracts_final_segment() {
        assert_eq!(posix_file_name("/"), None);
        assert_eq!(posix_file_name("/var/log"), Some("log"));
        assert_eq!(posix_file_name("/var/log/"), Some("log"));
        assert_eq!(posix_file_name("README.md"), Some("README.md"));
    }

    #[test]
    fn is_safe_entry_name_rejects_traversal_and_accepts_unusual_valid_names() {
        assert!(!is_safe_entry_name(""));
        assert!(!is_safe_entry_name("."));
        assert!(!is_safe_entry_name(".."));
        assert!(!is_safe_entry_name("/"));
        assert!(!is_safe_entry_name("/abs"));
        assert!(!is_safe_entry_name("a/b"));
        assert!(!is_safe_entry_name("../x"));
        assert!(!is_safe_entry_name("a/../../x"));
        assert!(!is_safe_entry_name("a\0b"));
        assert!(!is_safe_entry_name("\0"));

        assert!(is_safe_entry_name(" a "));
        assert!(is_safe_entry_name("..."));
        assert!(is_safe_entry_name(".config"));
        assert!(is_safe_entry_name("a\\b"));
        assert!(is_safe_entry_name("\u{FFFD}.txt"));
    }

    #[test]
    fn parse_ssh_uri_supports_aliases_user_port_home_and_ipv6() {
        let simple = parse_ssh_uri("ssh://prod-web").expect("parse simple alias");
        assert_eq!(simple.target, SshTarget::new("prod-web"));
        assert_eq!(simple.path, RemotePathSpec::Home);
        assert_eq!(simple.path.resolve("/home/deploy"), "/home/deploy");

        let root = parse_ssh_uri("ssh://prod-web/").expect("parse root");
        assert_eq!(root.path, RemotePathSpec::Absolute("/".to_owned()));

        let home_tilde = parse_ssh_uri("ssh://prod-web/~").expect("parse /~");
        assert_eq!(home_tilde.path, RemotePathSpec::Home);

        let home_rel = parse_ssh_uri("ssh://deploy@host.example:2222/~/projects/app")
            .expect("parse home-relative URI");
        assert_eq!(
            home_rel.target,
            SshTarget::new("host.example")
                .with_user(Some("deploy".to_owned()))
                .with_port(Some(2222))
        );
        assert_eq!(
            home_rel.path,
            RemotePathSpec::HomeRelative("projects/app".to_owned())
        );
        assert_eq!(
            home_rel.path.resolve("/home/deploy"),
            "/home/deploy/projects/app"
        );

        let ipv6 = parse_ssh_uri("ssh://admin@[::1]:2200/var/log/").expect("parse ipv6");
        assert_eq!(ipv6.target.host, "::1");
        assert_eq!(ipv6.target.user.as_deref(), Some("admin"));
        assert_eq!(ipv6.target.port, Some(2200));
        assert_eq!(ipv6.path, RemotePathSpec::Absolute("/var/log".to_owned()));
        assert_eq!(
            ipv6.into_remote_path("/root").to_uri(),
            "ssh://admin@[::1]:2200/var/log"
        );
    }

    #[test]
    fn parse_ssh_uri_rejects_invalid_inputs() {
        assert!(parse_ssh_uri("http://prod-web").is_err());
        assert!(parse_ssh_uri("ssh://").is_err());
        assert!(parse_ssh_uri("ssh://@host").is_err());
        assert!(parse_ssh_uri("ssh://user@").is_err());
        assert!(parse_ssh_uri("ssh://-oProxyCommand=evil").is_err());
        assert!(parse_ssh_uri("ssh://-user@host").is_err());
        assert!(parse_ssh_uri("ssh://host:0/tmp").is_err());
        assert!(parse_ssh_uri("ssh://host:abc/tmp").is_err());
        assert!(parse_ssh_uri("ssh://host with space/tmp").is_err());
        assert!(parse_ssh_uri("ssh://[::1/tmp").is_err());
    }

    #[test]
    fn parse_connect_target_accepts_bare_host_and_ssh_uri() {
        let bare = parse_connect_target("staging").expect("bare alias");
        assert_eq!(bare.target, SshTarget::new("staging"));
        assert_eq!(bare.path, RemotePathSpec::Home);

        let with_user_port = parse_connect_target("ops@10.0.1.5:2222").expect("user@host:port");
        assert_eq!(with_user_port.target.user.as_deref(), Some("ops"));
        assert_eq!(with_user_port.target.host, "10.0.1.5");
        assert_eq!(with_user_port.target.port, Some(2222));

        let with_path = parse_connect_target("prod-web/var/log").expect("host/path");
        assert_eq!(with_path.target, SshTarget::new("prod-web"));
        assert_eq!(
            with_path.path,
            RemotePathSpec::Absolute("/var/log".to_owned())
        );

        assert!(parse_connect_target("").is_err());
        assert!(parse_connect_target("ftp://host").is_err());
    }

    #[test]
    fn location_helpers_format_local_and_ssh_consistently() {
        let local = Location::local("/Users/demo/Projects");
        assert!(local.is_local());
        assert!(!local.is_remote());
        assert_eq!(
            local.as_local_path(),
            Some(Path::new("/Users/demo/Projects"))
        );
        assert_eq!(local.posix_path_string(), "/Users/demo/Projects");
        assert_eq!(
            local.header_path_label(Some(Path::new("/Users/demo"))),
            "~/Projects"
        );
        assert_eq!(local.parent(), Some(Location::local("/Users/demo")));

        let remote = Location::ssh(SshTarget::new("prod-web"), "/var/log/");
        assert!(!remote.is_local());
        assert!(remote.is_remote());
        assert_eq!(remote.as_local_path(), None);
        assert_eq!(remote.posix_path_string(), "/var/log");
        assert_eq!(remote.to_editor_string(), "ssh://prod-web/var/log");
        assert_eq!(
            remote.header_path_label(Some(Path::new("/Users/demo"))),
            "/var/log"
        );
        assert_eq!(
            remote.parent(),
            Some(Location::ssh(SshTarget::new("prod-web"), "/var"))
        );
        assert_eq!(
            remote.join("syslog"),
            Location::ssh(SshTarget::new("prod-web"), "/var/log/syslog")
        );
    }

    #[test]
    fn strip_file_uri_handles_standard_macos_file_urls() {
        assert_eq!(strip_file_uri("file:///Users/demo"), Some("/Users/demo"));
        assert_eq!(
            strip_file_uri("file://localhost/tmp/test"),
            Some("/tmp/test")
        );
        assert_eq!(strip_file_uri("/Users/demo"), None);
        assert_eq!(strip_file_uri("ssh://prod-web/tmp"), None);
    }

    #[test]
    fn remote_and_location_prefix_matching_and_rewriting_respect_boundaries() {
        let host_a = SshTarget::new("prod-web");
        let host_b = SshTarget::new("staging");

        let root = RemotePath::new(host_a.clone(), "/");
        let log_dir = RemotePath::new(host_a.clone(), "/var/log");
        let log_child = RemotePath::new(host_a.clone(), "/var/log/nginx/access.log");
        let log_sibling = RemotePath::new(host_a.clone(), "/var/log2/app.log");
        let other_host = RemotePath::new(host_b, "/var/log/nginx");

        // Same-or-descendant checks.
        assert!(log_dir.is_same_or_descendant_of(&log_dir));
        assert!(log_child.is_same_or_descendant_of(&log_dir));
        assert!(log_dir.is_same_or_descendant_of(&root));
        assert!(root.is_same_or_descendant_of(&root));
        assert!(!log_sibling.is_same_or_descendant_of(&log_dir));
        assert!(!other_host.is_same_or_descendant_of(&log_dir));

        // Prefix rewriting on directory rename.
        let renamed_log = RemotePath::new(host_a.clone(), "/var/logs");
        assert_eq!(
            log_dir.rewrite_prefix(&log_dir, &renamed_log),
            Some(renamed_log.clone())
        );
        assert_eq!(
            log_child.rewrite_prefix(&log_dir, &renamed_log),
            Some(RemotePath::new(
                host_a.clone(),
                "/var/logs/nginx/access.log"
            ))
        );
        assert_eq!(log_sibling.rewrite_prefix(&log_dir, &renamed_log), None);
        assert_eq!(other_host.rewrite_prefix(&log_dir, &renamed_log), None);
        assert_eq!(
            log_dir.rewrite_prefix(&root, &RemotePath::new(host_a.clone(), "/mnt")),
            Some(RemotePath::new(host_a.clone(), "/mnt/var/log"))
        );

        // Display names.
        assert_eq!(root.display_name(), "/");
        assert_eq!(log_dir.display_name(), "log");
        assert_eq!(Location::Ssh(root).display_name(), "/");
        assert_eq!(Location::local("/tmp/alpha").display_name(), "alpha");

        // Location-level prefix helpers across local and remote.
        let local_dir = Location::local("/tmp/a");
        let local_child = Location::local("/tmp/a/b/c.txt");
        let local_sibling = Location::local("/tmp/a2/c.txt");
        let local_new = Location::local("/tmp/renamed");
        assert!(local_child.is_same_or_descendant_of(&local_dir));
        assert!(!local_sibling.is_same_or_descendant_of(&local_dir));
        assert!(!local_child.is_same_or_descendant_of(&Location::Ssh(log_dir.clone())));
        assert_eq!(
            local_child.rewrite_prefix(&local_dir, &local_new),
            Some(Location::local("/tmp/renamed/b/c.txt"))
        );
        assert_eq!(local_sibling.rewrite_prefix(&local_dir, &local_new), None);
    }

    #[test]
    fn bookmark_and_dock_label_helpers_format_local_and_remote_locations() {
        let home = Path::new("/Users/demo");
        let local = Location::local("/Users/demo/Projects/zeropane");
        assert_eq!(local.bookmark_title(), "zeropane");
        assert_eq!(local.bookmark_subtitle(Some(home)), "~/Projects/zeropane");
        assert_eq!(local.dock_bookmark_label(), "zeropane");
        assert_eq!(
            local.dock_bookmark_disambiguated_label(Some(home)),
            "~/Projects/zeropane"
        );

        let host = SshTarget::new("prod-web.us-east-1.internal")
            .with_user(Some("deploy".to_owned()))
            .with_port(Some(2222));
        let remote_dir = Location::ssh(host.clone(), "/var/www/app");
        assert_eq!(remote_dir.bookmark_title(), "app");
        assert_eq!(
            remote_dir.bookmark_subtitle(Some(home)),
            "deploy@prod-web.us-east-1.internal:2222:/var/www/app"
        );
        assert_eq!(
            remote_dir.dock_bookmark_label(),
            "app (SSH: deploy@prod-web.us-east-1.internal:2222)"
        );
        assert_eq!(
            remote_dir.dock_bookmark_disambiguated_label(Some(home)),
            "SSH: deploy@prod-web.us-east-1.internal:2222:/var/www/app"
        );

        let remote_root = Location::ssh(SshTarget::new("gc-ts"), "/");
        assert_eq!(remote_root.bookmark_title(), "gc-ts (/)");
        assert_eq!(remote_root.bookmark_subtitle(Some(home)), "gc-ts:/");
        assert_eq!(remote_root.dock_bookmark_label(), "gc-ts (/)");
        assert_eq!(
            remote_root.dock_bookmark_disambiguated_label(Some(home)),
            "SSH: gc-ts:/"
        );
    }

    #[test]
    fn zip_path_handles_root_nested_subdirs_parent_ascent_and_formatting() {
        let archive = PathBuf::from("/Users/demo/Downloads/release.zip");
        let root = ZipPath::root(&archive);
        assert!(root.is_root());
        assert_eq!(root.inner_path, "");
        assert_eq!(root.archive_name(), "release.zip");
        assert_eq!(root.inner_file_name(), None);
        assert_eq!(root.exit_selection_name().as_deref(), Some("release.zip"));
        assert_eq!(
            root.parent_location(),
            Location::local("/Users/demo/Downloads")
        );
        assert_eq!(
            root.posix_path_string(),
            "/Users/demo/Downloads/release.zip"
        );
        assert_eq!(root.header_path_label(), "/");
        assert_eq!(root.archive_relative_label(), "release.zip");

        // Normalization of leading/trailing slashes, backslashes, and `.` / `..`.
        let sub = ZipPath::new(&archive, "/src\\ui/./components/../");
        assert!(!sub.is_root());
        assert_eq!(sub.inner_path, "src/ui");
        assert_eq!(sub.inner_file_name(), Some("ui"));
        assert_eq!(sub.exit_selection_name().as_deref(), Some("ui"));
        assert_eq!(sub.parent_location(), Location::zip(&archive, "src"));
        assert_eq!(
            ZipPath::new(&archive, "src").parent_location(),
            Location::zip_root(&archive)
        );
        assert_eq!(
            sub.posix_path_string(),
            "/Users/demo/Downloads/release.zip/src/ui"
        );
        assert_eq!(sub.header_path_label(), "/src/ui");
        assert_eq!(sub.archive_relative_label(), "release.zip/src/ui");

        // Relative resolution inside archive and escaping past root to enclosing local directory.
        assert_eq!(
            sub.resolve_relative("icons"),
            Location::zip(&archive, "src/ui/icons")
        );
        assert_eq!(
            sub.resolve_relative("../app"),
            Location::zip(&archive, "src/app")
        );
        assert_eq!(sub.resolve_relative("../.."), Location::zip_root(&archive));
        assert_eq!(
            sub.resolve_relative("../../.."),
            Location::local("/Users/demo/Downloads")
        );
        assert_eq!(
            root.resolve_relative(".."),
            Location::local("/Users/demo/Downloads")
        );
        assert_eq!(
            root.resolve_relative("../other"),
            Location::local("/Users/demo/Downloads/other")
        );
        assert_eq!(
            root.resolve_relative("../../Documents"),
            Location::local("/Users/demo/Documents")
        );
        assert_eq!(
            sub.resolve_relative("/docs"),
            Location::zip(&archive, "docs")
        );

        // Location::Zip helpers and ancestor/descendant boundary checks.
        let loc_root = Location::zip_root(&archive);
        let loc_sub = Location::zip(&archive, "src/ui");
        let loc_child = loc_sub.join("pane.rs");
        let loc_sibling = Location::zip(&archive, "src/ui2");
        let other_archive = Location::zip("/Users/demo/Downloads/other.zip", "src/ui");

        assert!(loc_sub.is_zip());
        assert!(!loc_sub.is_local());
        assert!(!loc_sub.is_remote());
        assert_eq!(loc_sub.as_local_path(), None);
        assert_eq!(loc_sub.as_ssh(), None);
        assert_eq!(loc_sub.as_zip(), Some(&sub));
        assert_eq!(loc_sub.zip_archive_path(), Some(archive.as_path()));
        assert_eq!(
            loc_root.parent(),
            Some(Location::local("/Users/demo/Downloads"))
        );
        assert_eq!(loc_root.file_name().as_deref(), Some("release.zip"));
        assert_eq!(loc_sub.file_name().as_deref(), Some("ui"));
        assert_eq!(
            loc_sub.to_editor_string(),
            "/Users/demo/Downloads/release.zip/src/ui"
        );
        assert_eq!(
            loc_sub.header_path_label(Some(Path::new("/Users/demo"))),
            "/src/ui"
        );
        assert_eq!(
            loc_root.header_path_label(Some(Path::new("/Users/demo"))),
            "/"
        );

        assert!(loc_child.is_same_or_descendant_of(&loc_sub));
        assert!(loc_sub.is_same_or_descendant_of(&loc_root));
        assert!(!loc_sibling.is_same_or_descendant_of(&loc_sub));
        assert!(!other_archive.is_same_or_descendant_of(&loc_sub));
        assert!(loc_sub.is_same_or_descendant_of(&Location::local(&archive)));
        assert!(loc_sub.is_same_or_descendant_of(&Location::local("/Users/demo/Downloads")));
        assert!(!loc_sub.is_same_or_descendant_of(&Location::local("/Users/demo/Documents")));
    }
}
