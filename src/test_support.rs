//! Shared RAII test fixtures and synthetic file builders for unit tests.

use std::fs;
use std::ops::Deref;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::app::AppState;
use crate::fs as zfs;
use crate::pane::{PaneSide, PaneState};

static NEXT_TEMP_ID: AtomicU64 = AtomicU64::new(0);

/// RAII temporary directory that automatically deletes itself on drop, even if a test panics.
pub struct TestDir {
    path: PathBuf,
}

impl TestDir {
    /// Creates a unique empty temporary directory under the system temp dir.
    pub fn new(tag: &str) -> Self {
        let dir = Self::unique_path(tag);
        fs::create_dir_all(&dir).expect("create temp test dir");
        Self { path: dir }
    }

    /// Reserves a unique temporary directory path without creating it yet.
    pub fn uncreated(tag: &str) -> Self {
        Self {
            path: Self::unique_path(tag),
        }
    }

    /// Returns the path of the temporary directory.
    pub fn path(&self) -> &Path {
        &self.path
    }

    fn unique_path(tag: &str) -> PathBuf {
        let seq = NEXT_TEMP_ID.fetch_add(1, Ordering::Relaxed);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        std::env::temp_dir().join(format!(
            "zeropane-{tag}-{}-{nanos}-{seq}",
            std::process::id()
        ))
    }
}

impl Deref for TestDir {
    type Target = Path;

    fn deref(&self) -> &Self::Target {
        &self.path
    }
}

impl AsRef<Path> for TestDir {
    fn as_ref(&self) -> &Path {
        &self.path
    }
}

impl Drop for TestDir {
    fn drop(&mut self) {
        if fs::remove_dir_all(&self.path).is_err() && self.path.exists() {
            make_writable_recursive(&self.path);
            let _ = fs::remove_dir_all(&self.path);
        }
    }
}

fn make_writable_recursive(path: &Path) {
    use std::os::unix::fs::PermissionsExt;
    if let Ok(meta) = fs::symlink_metadata(path)
        && meta.file_type().is_dir()
    {
        let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o755));
        if let Ok(entries) = fs::read_dir(path) {
            for entry in entries.flatten() {
                make_writable_recursive(&entry.path());
            }
        }
    }
}

/// RAII dual-pane workspace fixture containing `left/` and `right/` directories.
pub struct TestWorkspace {
    root: TestDir,
    pub left: PathBuf,
    pub right: PathBuf,
}

impl TestWorkspace {
    pub fn new(tag: &str) -> Self {
        let root = TestDir::new(tag);
        let left = root.join("left");
        let right = root.join("right");
        fs::create_dir_all(&left).expect("create left dir");
        fs::create_dir_all(&right).expect("create right dir");
        Self { root, left, right }
    }

    pub fn root(&self) -> &Path {
        self.root.path()
    }
}

impl Deref for TestWorkspace {
    type Target = Path;

    fn deref(&self) -> &Self::Target {
        self.root.path()
    }
}

/// Polls `pred` with short 2 ms sleeps (avoiding 100% CPU busy-spinning) and panics with `desc`
/// if `timeout` elapses before `pred` returns `true`.
pub fn wait_until(timeout: Duration, desc: &str, mut pred: impl FnMut() -> bool) {
    let deadline = Instant::now() + timeout;
    while !pred() {
        assert!(Instant::now() < deadline, "timed out waiting for {desc}");
        std::thread::sleep(Duration::from_millis(2));
    }
}

/// Waits for an asynchronously decoded `rune::Image` to settle (either ready or error).
pub fn wait_for_image_settled(image: &rune::Image) {
    let _ = image.wait();
    wait_until(Duration::from_secs(2), "image decode to settle", || {
        image.is_ready() || image.error().is_some()
    });
}

/// Waits for an asynchronously decoded `rune::Image` to finish decoding and asserts readiness.
pub fn wait_for_image_ready(image: &rune::Image) {
    wait_for_image_settled(image);
    assert!(
        image.is_ready(),
        "image failed to become ready: {:?}",
        image.error()
    );
}

/// Creates a fake macOS `.app` bundle directory under `parent` for deterministic app-catalog tests.
pub fn make_bundle(parent: &Path, name: &str) -> PathBuf {
    let bundle = parent.join(name);
    fs::create_dir_all(&bundle).expect("create fake .app bundle");
    bundle
}

/// Constructs an `AppState` backed by two real temporary directories with populated `dev_id`s.
pub fn real_dir_state(left_dir: &Path, right_dir: &Path) -> AppState {
    let left_listing = zfs::read_directory_listing(left_dir, SystemTime::now()).expect("read left");
    let right_listing =
        zfs::read_directory_listing(right_dir, SystemTime::now()).expect("read right");
    let left_sel = usize::from(left_listing.entries.len() > 1);
    let right_sel = usize::from(right_listing.entries.len() > 1);
    let mut left_pane =
        PaneState::with_entries(left_dir.to_path_buf(), left_listing.entries, left_sel);
    left_pane.dev_id = left_listing.dev_id;
    left_pane.parent_dev_id = left_listing.parent_dev_id;
    left_pane.canonical_cwd = left_listing.canonical_cwd;
    let mut right_pane =
        PaneState::with_entries(right_dir.to_path_buf(), right_listing.entries, right_sel);
    right_pane.dev_id = right_listing.dev_id;
    right_pane.parent_dev_id = right_listing.parent_dev_id;
    right_pane.canonical_cwd = right_listing.canonical_cwd;
    AppState::with_panes(left_pane, right_pane, PaneSide::Left, None)
}

/// Generates a minimal, valid multi-page PDF document with `page_count` pages for preview tests.
pub fn build_test_pdf(page_count: usize) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(b"%PDF-1.4\n");

    let mut offsets: Vec<usize> = vec![0];
    let mut push_obj = |body: &str| {
        offsets.push(out.len());
        let id = offsets.len() - 1;
        out.extend_from_slice(format!("{id} 0 obj\n{body}\nendobj\n").as_bytes());
    };

    push_obj("<< /Type /Catalog /Pages 2 0 R >>");
    let kids = (0..page_count)
        .map(|idx| format!("{} 0 R", 3 + idx))
        .collect::<Vec<_>>()
        .join(" ");
    push_obj(&format!(
        "<< /Type /Pages /Kids [{kids}] /Count {page_count} >>"
    ));

    for idx in 0..page_count {
        let (w, h) = if idx % 2 == 0 { (200, 300) } else { (300, 200) };
        push_obj(&format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {w} {h}] >>"
        ));
    }

    let xref_offset = out.len();
    out.extend_from_slice(format!("xref\n0 {}\n", offsets.len()).as_bytes());
    out.extend_from_slice(b"0000000000 65535 f \n");
    for offset in offsets.iter().skip(1) {
        out.extend_from_slice(format!("{offset:010} 00000 n \n").as_bytes());
    }
    out.extend_from_slice(
        format!(
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref_offset}\n%%EOF\n",
            offsets.len()
        )
        .as_bytes(),
    );
    out
}
