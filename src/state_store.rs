//! Lightweight, zero-dependency atomic persistence for bookmarks and session preferences.
//!
//! Stores a human-readable line-oriented `version=1` file at
//! `~/Library/Application Support/zeropane/state.conf`. All writes go to a unique sibling
//! temporary file before atomically replacing the target via `std::fs::rename`.

use std::fmt::Write as _;
use std::fs::{self, OpenOptions};
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use crate::editor::EditorPreference;
use crate::fs::{SortColumn, SortDirection, SortSpec};
use crate::location::{
    Location, ParsedSshLocation, RemotePath, RemotePathSpec, parse_ssh_uri_exact,
};
use crate::ops;
use crate::terminal::TerminalPreference;

/// Maximum number of user bookmarks persisted and managed in memory.
pub const MAX_BOOKMARKS: usize = 64;

/// Minimum clamped logical window size restored from persisted state.
const MIN_WINDOW_SIZE: (u32, u32) = (640, 420);

/// Maximum clamped logical window size restored from persisted state.
const MAX_WINDOW_SIZE: (u32, u32) = (4096, 2560);

const FORMAT_VERSION: u32 = 1;

/// Lightweight persistent workspace state saved across launches.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PersistedState {
    pub show_hidden: bool,
    pub preview_wrap: bool,
    pub terminal_app: TerminalPreference,
    pub editor_app: Option<EditorPreference>,
    pub left_dir: Option<PathBuf>,
    pub right_dir: Option<PathBuf>,
    pub left_sort: SortSpec,
    pub right_sort: SortSpec,
    pub window_size: Option<(u32, u32)>,
    pub bookmarks: Vec<Location>,
}

impl Default for PersistedState {
    fn default() -> Self {
        Self {
            show_hidden: true,
            preview_wrap: true,
            terminal_app: TerminalPreference::default(),
            editor_app: None,
            left_dir: None,
            right_dir: None,
            left_sort: SortSpec::default(),
            right_sort: SortSpec::default(),
            window_size: None,
            bookmarks: Vec::new(),
        }
    }
}

/// Returns the default macOS Application Support path for zeropane's state file.
#[must_use]
pub fn default_state_path(home_dir: Option<&Path>) -> Option<PathBuf> {
    home_dir.map(|home| {
        home.join("Library")
            .join("Application Support")
            .join("zeropane")
            .join("state.conf")
    })
}

/// Clamps a logical window size to sane desktop bounds.
#[must_use]
pub fn clamp_window_size(width: u32, height: u32) -> (u32, u32) {
    (
        width.clamp(MIN_WINDOW_SIZE.0, MAX_WINDOW_SIZE.0),
        height.clamp(MIN_WINDOW_SIZE.1, MAX_WINDOW_SIZE.1),
    )
}

/// Loads persisted state from `path`, falling back cleanly to defaults when missing or unreadable.
#[must_use]
pub fn load_from_path(path: &Path) -> PersistedState {
    match fs::read_to_string(path) {
        Ok(contents) => parse_state(&contents),
        Err(err) if err.kind() == io::ErrorKind::NotFound => PersistedState::default(),
        Err(err) => {
            eprintln!(
                "zeropane: failed to read state file '{}': {err}",
                path.display()
            );
            PersistedState::default()
        }
    }
}

/// Serializes and writes `state` atomically to `path` via a unique sibling temp file and rename.
pub fn save_to_path(path: &Path, state: &PersistedState) -> io::Result<()> {
    let parent = path
        .parent()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "state path has no parent"))?;
    fs::create_dir_all(parent)?;

    let serialized = serialize_state(state);
    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("state.conf");
    let temp_prefix = format!("{file_name}.tmp");

    for _ in 0..8 {
        let mut temp_guard = ops::TempPathGuard::new(ops::unique_temp_path(parent, &temp_prefix));
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(temp_guard.path())
        {
            Ok(mut file) => {
                file.write_all(serialized.as_bytes())?;
                file.sync_all()?;
                drop(file);
                fs::rename(temp_guard.path(), path)?;
                temp_guard.disarm();
                return Ok(());
            }
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(err) => return Err(err),
        }
    }

    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "could not allocate unique temporary state file",
    ))
}

/// Serialized, coalescing off-thread writer for `state.conf`.
///
/// Spawns a single on-demand worker thread only while writes are pending so idle memory,
/// thread count, and CPU usage remain zero. Rapid updates overwrite the single pending slot so
/// out-of-order writes can never clobber newer state, and shutdown hooks can register
/// completion callbacks via [`Self::when_idle`] without blocking the UI thread.
#[derive(Clone, Default)]
pub struct AsyncStateWriter {
    inner: Arc<Mutex<AsyncWriterInner>>,
}

#[derive(Default)]
struct AsyncWriterInner {
    pending: Option<(PathBuf, PersistedState)>,
    running: bool,
    waiters: Vec<Box<dyn FnOnce() + Send>>,
}

impl AsyncStateWriter {
    /// Queues `state` to be written atomically to `path` on an on-demand background thread.
    pub fn enqueue(&self, path: PathBuf, state: PersistedState) {
        let should_spawn = {
            let mut guard = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
            guard.pending = Some((path, state));
            if guard.running {
                false
            } else {
                guard.running = true;
                true
            }
        };

        if !should_spawn {
            return;
        }

        let worker_inner = Arc::clone(&self.inner);
        let spawned = std::thread::Builder::new()
            .name("zeropane-state-save".to_owned())
            .spawn(move || drain_async_writes(worker_inner));

        if spawned.is_err() {
            // Fallback when the OS refuses a new thread: drain on the caller thread so state is
            // not lost and any registered shutdown waiters still complete.
            drain_async_writes(Arc::clone(&self.inner));
        }
    }

    /// Runs `on_idle` immediately if no background save is in flight, or once the active
    /// background save worker finishes draining all queued snapshots.
    pub fn when_idle<F>(&self, on_idle: F)
    where
        F: FnOnce() + Send + 'static,
    {
        let immediate = {
            let mut guard = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
            if guard.running || guard.pending.is_some() {
                guard.waiters.push(Box::new(on_idle));
                None
            } else {
                Some(on_idle)
            }
        };

        if let Some(callback) = immediate {
            callback();
        }
    }
}

struct WorkerCleanupGuard<'a> {
    inner: &'a Mutex<AsyncWriterInner>,
    finished_cleanly: bool,
}

impl Drop for WorkerCleanupGuard<'_> {
    fn drop(&mut self) {
        if self.finished_cleanly {
            return;
        }
        let waiters = {
            let mut guard = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
            guard.running = false;
            std::mem::take(&mut guard.waiters)
        };
        for waiter in waiters {
            waiter();
        }
    }
}

fn drain_async_writes(inner: Arc<Mutex<AsyncWriterInner>>) {
    let mut cleanup = WorkerCleanupGuard {
        inner: &inner,
        finished_cleanly: false,
    };

    loop {
        let next = {
            let mut guard = inner.lock().unwrap_or_else(PoisonError::into_inner);
            match guard.pending.take() {
                Some(item) => item,
                None => {
                    guard.running = false;
                    cleanup.finished_cleanly = true;
                    let waiters = std::mem::take(&mut guard.waiters);
                    drop(guard);
                    for waiter in waiters {
                        waiter();
                    }
                    return;
                }
            }
        };
        if let Err(err) = save_to_path(&next.0, &next.1) {
            eprintln!(
                "zeropane: failed to save state file '{}': {err}",
                next.0.display()
            );
        }
    }
}

/// Serializes `state` into zeropane's human-readable line-oriented `version=1` format.
#[must_use]
fn serialize_state(state: &PersistedState) -> String {
    let mut out = String::with_capacity(256);
    out.push_str("# zeropane state v1\n");
    let _ = writeln!(out, "version={FORMAT_VERSION}");
    let _ = writeln!(out, "show_hidden={}", state.show_hidden);
    let _ = writeln!(out, "preview_wrap={}", state.preview_wrap);
    if let Some(raw) = state.terminal_app.to_config_value() {
        let _ = writeln!(out, "terminal_app={}", escape_value(&raw));
    }
    if let Some(editor) = &state.editor_app
        && let Some(raw) = editor.to_config_value()
    {
        let _ = writeln!(out, "editor_app={}", escape_value(&raw));
    }
    if let Some((w, h)) = state.window_size {
        let (cw, ch) = clamp_window_size(w, h);
        let _ = writeln!(out, "window_size={cw}x{ch}");
    }
    if let Some(dir) = &state.left_dir
        && let Some(raw) = dir.to_str()
    {
        let _ = writeln!(out, "left_dir={}", escape_value(raw));
    }
    if let Some(dir) = &state.right_dir
        && let Some(raw) = dir.to_str()
    {
        let _ = writeln!(out, "right_dir={}", escape_value(raw));
    }
    let _ = writeln!(out, "left_sort={}", format_sort(state.left_sort));
    let _ = writeln!(out, "right_sort={}", format_sort(state.right_sort));

    let mut written = 0usize;
    for bookmark in &state.bookmarks {
        if written >= MAX_BOOKMARKS {
            break;
        }
        let serialized = match bookmark {
            Location::Local(path) => path.to_str().map(str::to_owned),
            Location::Ssh(remote) => Some(remote.to_uri()),
            // Virtual `.zip` interior locations are never persisted as bookmarks.
            Location::Zip(_) => None,
        };
        if let Some(raw) = serialized
            && !raw.is_empty()
        {
            let _ = writeln!(out, "bookmark={}", escape_value(&raw));
            written += 1;
        }
    }

    out
}

/// Parses `contents` into a `PersistedState`, skipping unknown keys and malformed lines safely.
#[must_use]
fn parse_state(contents: &str) -> PersistedState {
    let mut state = PersistedState::default();

    for raw_line in contents.lines() {
        let trimmed_start = raw_line.trim_start();
        if trimmed_start.is_empty() || trimmed_start.starts_with('#') {
            continue;
        }
        let Some((key, raw_value)) = trimmed_start.split_once('=') else {
            continue;
        };
        let key = key.trim();
        let value = raw_value.trim();

        match key {
            "version" => {
                // Keep parsing forward-compatibly even if future versions add extra keys.
                let _ = value.parse::<u32>();
            }
            "show_hidden" => {
                if let Ok(parsed) = value.parse::<bool>() {
                    state.show_hidden = parsed;
                }
            }
            "preview_wrap" => {
                if let Ok(parsed) = value.parse::<bool>() {
                    state.preview_wrap = parsed;
                }
            }
            "terminal_app" => {
                if let Some(unescaped) = unescape_value(raw_value)
                    && let Some(pref) = TerminalPreference::from_config_value(&unescaped)
                {
                    state.terminal_app = pref;
                }
            }
            "editor_app" => {
                if let Some(unescaped) = unescape_value(raw_value)
                    && let Some(pref) = EditorPreference::from_config_value(&unescaped)
                {
                    state.editor_app = Some(pref);
                }
            }
            "window_size" => {
                if let Some((w, h)) = parse_window_size(value) {
                    state.window_size = Some(clamp_window_size(w, h));
                }
            }
            "left_dir" => {
                if let Some(path) = parse_non_empty_path(raw_value) {
                    state.left_dir = Some(path);
                }
            }
            "right_dir" => {
                if let Some(path) = parse_non_empty_path(raw_value) {
                    state.right_dir = Some(path);
                }
            }
            "left_sort" => {
                if let Some(sort) = parse_sort(value) {
                    state.left_sort = sort;
                }
            }
            "right_sort" => {
                if let Some(sort) = parse_sort(value) {
                    state.right_sort = sort;
                }
            }
            "bookmark" => {
                if state.bookmarks.len() < MAX_BOOKMARKS
                    && let Some(location) = parse_bookmark_location(raw_value)
                    && !state.bookmarks.iter().any(|existing| existing == &location)
                {
                    state.bookmarks.push(location);
                }
            }
            _ => {}
        }
    }

    state
}

fn format_sort(spec: SortSpec) -> &'static str {
    match (spec.column, spec.direction) {
        (SortColumn::Name, SortDirection::Ascending) => "name:asc",
        (SortColumn::Name, SortDirection::Descending) => "name:desc",
        (SortColumn::Size, SortDirection::Ascending) => "size:asc",
        (SortColumn::Size, SortDirection::Descending) => "size:desc",
        (SortColumn::Modified, SortDirection::Ascending) => "modified:asc",
        (SortColumn::Modified, SortDirection::Descending) => "modified:desc",
    }
}

fn parse_sort(raw: &str) -> Option<SortSpec> {
    match raw {
        "name:asc" => Some(SortSpec::new(SortColumn::Name, SortDirection::Ascending)),
        "name:desc" => Some(SortSpec::new(SortColumn::Name, SortDirection::Descending)),
        "size:asc" => Some(SortSpec::new(SortColumn::Size, SortDirection::Ascending)),
        "size:desc" => Some(SortSpec::new(SortColumn::Size, SortDirection::Descending)),
        "modified:asc" => Some(SortSpec::new(
            SortColumn::Modified,
            SortDirection::Ascending,
        )),
        "modified:desc" => Some(SortSpec::new(
            SortColumn::Modified,
            SortDirection::Descending,
        )),
        _ => None,
    }
}

fn parse_window_size(raw: &str) -> Option<(u32, u32)> {
    let (w_str, h_str) = raw.split_once('x')?;
    let w = w_str.trim().parse::<u32>().ok()?;
    let h = h_str.trim().parse::<u32>().ok()?;
    if w == 0 || h == 0 {
        return None;
    }
    Some((w, h))
}

fn parse_non_empty_path(raw: &str) -> Option<PathBuf> {
    let unescaped = unescape_value(raw)?;
    if unescaped.is_empty() {
        return None;
    }
    let path = PathBuf::from(unescaped);
    path.is_absolute().then_some(path)
}

/// Parses a persisted `bookmark=` value into either a local absolute directory path or an explicit
/// `ssh://[user@]host[:port]/path` remote directory location.
///
/// Malformed `ssh://` URIs, relative local paths, and unexpanded home-only `ssh://host` targets
/// are ignored safely so startup never crashes or issues automatic SSH lookups.
fn parse_bookmark_location(raw: &str) -> Option<Location> {
    let unescaped = unescape_value(raw)?;
    if unescaped.is_empty() {
        return None;
    }
    if unescaped.starts_with("ssh://") {
        let ParsedSshLocation { target, path } = parse_ssh_uri_exact(&unescaped).ok()?;
        let RemotePathSpec::Absolute(normalized) = path else {
            return None;
        };
        return Some(Location::Ssh(RemotePath::new(target, normalized)));
    }
    let path = PathBuf::from(unescaped);
    path.is_absolute().then_some(Location::Local(path))
}

fn escape_value(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            _ => out.push(ch),
        }
    }
    out
}

fn unescape_value(raw: &str) -> Option<String> {
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.chars();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            match chars.next()? {
                '\\' => out.push('\\'),
                'n' => out.push('\n'),
                'r' => out.push('\r'),
                other => {
                    out.push('\\');
                    out.push(other);
                }
            }
        } else {
            out.push(ch);
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::Ordering;

    use super::*;
    use crate::test_support::TestDir;

    #[test]
    fn default_state_path_uses_macos_application_support() {
        assert_eq!(
            default_state_path(Some(Path::new("/Users/demo"))),
            Some(PathBuf::from(
                "/Users/demo/Library/Application Support/zeropane/state.conf"
            ))
        );
        assert_eq!(default_state_path(None), None);
    }

    #[test]
    fn round_trip_preserves_unicode_special_chars_sort_and_bookmarks() {
        use crate::editor::KnownEditor;
        use crate::terminal::KnownTerminal;

        let original = PersistedState {
            show_hidden: false,
            preview_wrap: false,
            terminal_app: TerminalPreference::Known(KnownTerminal::Ghostty),
            editor_app: Some(EditorPreference::Known(KnownEditor::Zed)),
            left_dir: Some(PathBuf::from("/Users/demo/ドキュメント/Work Space")),
            right_dir: Some(PathBuf::from("/Users/demo/dir\\with\\slash\nline")),
            left_sort: SortSpec::new(SortColumn::Modified, SortDirection::Descending),
            right_sort: SortSpec::new(SortColumn::Size, SortDirection::Ascending),
            window_size: Some((1440, 900)),
            bookmarks: vec![
                Location::local("/Users/demo/Projects/zeropane"),
                Location::local("/Users/demo/日本語 フォルダ"),
                Location::ssh(
                    crate::location::SshTarget::new("prod-web")
                        .with_user(Some("deploy".to_owned()))
                        .with_port(Some(2222)),
                    "/var/www/app",
                ),
                Location::ssh(crate::location::SshTarget::new("gc-ts"), "/"),
            ],
        };

        let serialized = serialize_state(&original);
        assert!(serialized.contains("editor_app=zed\n"));
        assert!(serialized.contains("bookmark=ssh://deploy@prod-web:2222/var/www/app\n"));
        assert!(serialized.contains("bookmark=ssh://gc-ts/\n"));
        let parsed = parse_state(&serialized);
        assert_eq!(parsed, original);

        // When unconfigured (`editor_app: None`), `editor_app=` is omitted from `state.conf`.
        let default_serialized = serialize_state(&PersistedState::default());
        assert!(!default_serialized.contains("editor_app="));

        // Custom `.app` paths with spaces and Unicode also round-trip cleanly.
        let custom = PersistedState {
            terminal_app: TerminalPreference::Custom(PathBuf::from(
                "/Users/demo/アプリ/My Terminal.app",
            )),
            editor_app: Some(EditorPreference::Custom(PathBuf::from(
                "/Users/demo/アプリ/My Editor.app",
            ))),
            left_dir: Some(PathBuf::from("/Users/demo/Trailing Space ")),
            bookmarks: vec![
                Location::local("/Users/demo/Folder With Trailing Space "),
                Location::ssh(
                    crate::location::SshTarget::new("gc-ts"),
                    "/home/sim/Work Space ",
                ),
            ],
            ..original
        };
        assert_eq!(parse_state(&serialize_state(&custom)), custom);

        // Relative paths and malformed/unexpanded ssh:// bookmark URIs are rejected safely, and
        // `left_dir`/`right_dir` remain strictly local-only.
        let malformed = parse_state(
            "\
left_dir=relative/dir
right_dir=ssh://prod-web/var/log
bookmark=rel/bm
bookmark=ssh://
bookmark=ssh://-bad-host/var/log
bookmark=ssh://prod-web
bookmark=ssh://prod-web/~
bookmark=ssh://prod-web/~/sub
bookmark=ssh://prod-web:99999/var/log
bookmark=ssh://prod-web/var/log/../log/
bookmark=ssh://prod-web/var/log
",
        );
        assert_eq!(malformed.left_dir, None);
        assert_eq!(malformed.right_dir, None);
        assert_eq!(
            malformed.bookmarks,
            vec![Location::ssh(
                crate::location::SshTarget::new("prod-web"),
                "/var/log"
            )]
        );
    }

    #[test]
    fn parse_state_dedups_caps_clamps_and_recovers_from_corrupt_lines() {
        let mut raw = String::from(
            "\
# comment line
not_a_key_value_line
version=99
unknown_key=ignore_me
show_hidden=invalid_bool
show_hidden=false
preview_wrap=invalid_bool
terminal_app=not-a-valid-terminal
editor_app=cli:nvim
editor_app=not-a-valid-editor
editor_app=Relative.app
window_size=100x99999
left_dir=/Users/demo/Projects
right_dir=
left_sort=bad:sort
right_sort=size:desc
bookmark=/Users/demo/A
bookmark=/Users/demo/A
bookmark=/Users/demo/B
",
        );
        for i in 0..80 {
            let _ = writeln!(raw, "bookmark=/Users/demo/extra-{i}");
        }

        let parsed = parse_state(&raw);
        assert!(!parsed.show_hidden);
        assert!(parsed.preview_wrap);
        assert_eq!(parsed.terminal_app, TerminalPreference::default());
        assert_eq!(parsed.editor_app, None);
        assert_eq!(parsed.window_size, Some((640, 2560)));
        assert_eq!(parsed.left_dir, Some(PathBuf::from("/Users/demo/Projects")));
        assert_eq!(parsed.right_dir, None);
        assert_eq!(parsed.left_sort, SortSpec::default());
        assert_eq!(
            parsed.right_sort,
            SortSpec::new(SortColumn::Size, SortDirection::Descending)
        );
        assert_eq!(parsed.bookmarks.len(), MAX_BOOKMARKS);
        assert_eq!(parsed.bookmarks[0], Location::local("/Users/demo/A"));
        assert_eq!(parsed.bookmarks[1], Location::local("/Users/demo/B"));
    }

    #[test]
    fn atomic_save_and_load_round_trip_and_leaves_no_temp_files() {
        let dir = TestDir::uncreated("state-atomic");
        let path = dir.join("nested").join("state.conf");

        // Missing file loads defaults cleanly.
        assert_eq!(load_from_path(&path), PersistedState::default());

        let first = PersistedState {
            show_hidden: false,
            preview_wrap: false,
            terminal_app: TerminalPreference::Custom(PathBuf::from(
                "/Applications/Custom Term.app",
            )),
            editor_app: Some(EditorPreference::Custom(PathBuf::from(
                "/Applications/Custom Editor.app",
            ))),
            left_dir: Some(PathBuf::from("/tmp")),
            right_dir: Some(PathBuf::from("/Applications")),
            left_sort: SortSpec::new(SortColumn::Name, SortDirection::Descending),
            right_sort: SortSpec::new(SortColumn::Modified, SortDirection::Descending),
            window_size: Some((1360, 820)),
            bookmarks: vec![Location::local("/Users/demo/Projects")],
        };
        save_to_path(&path, &first).expect("save first state");
        assert_eq!(load_from_path(&path), first);

        // Second atomic overwrite replaces cleanly without leaving `.tmp.` files behind.
        let mut second = first;
        second.show_hidden = true;
        second.bookmarks.push(Location::local("/Volumes"));
        save_to_path(&path, &second).expect("save second state");
        assert_eq!(load_from_path(&path), second);

        let entries: Vec<String> = fs::read_dir(path.parent().expect("parent"))
            .expect("read parent")
            .filter_map(Result::ok)
            .filter_map(|e| e.file_name().into_string().ok())
            .collect();
        assert_eq!(entries, vec!["state.conf"]);
    }

    #[test]
    fn async_state_writer_when_idle_fires_immediately_when_no_work_is_pending() {
        let writer = AsyncStateWriter::default();
        let fired = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let flag = Arc::clone(&fired);
        writer.when_idle(move || {
            flag.store(true, Ordering::SeqCst);
        });
        assert!(fired.load(Ordering::SeqCst));
    }

    #[test]
    fn async_state_writer_persists_latest_snapshot_and_notifies_when_idle() {
        let dir = TestDir::uncreated("state-async");
        let path = dir.join("nested").join("state.conf");
        let writer = AsyncStateWriter::default();

        let first = PersistedState {
            show_hidden: false,
            window_size: Some((1000, 700)),
            ..PersistedState::default()
        };
        let latest = PersistedState {
            show_hidden: true,
            preview_wrap: false,
            window_size: Some((1440, 900)),
            bookmarks: vec![Location::local("/Users/demo/Projects")],
            ..PersistedState::default()
        };

        writer.enqueue(path.clone(), first);
        writer.enqueue(path.clone(), latest.clone());

        let (tx, rx) = std::sync::mpsc::channel();
        writer.when_idle(move || {
            let _ = tx.send(());
        });
        rx.recv_timeout(std::time::Duration::from_secs(5))
            .expect("async writer should finish and notify waiters");

        assert_eq!(load_from_path(&path), latest);
    }
}
