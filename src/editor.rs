//! macOS external editor catalog, on-demand discovery, and `/usr/bin/open` launching.
//!
//! Discovery is intentionally lazy: startup never scans application directories. Installed
//! editors from [`KnownEditor::ALL`] are scanned on demand only when the user opens the
//! `zeropane > Editor App…` picker (or triggers `F4` while unconfigured), while launching
//! resolves only the single configured application on a background worker thread.

use std::ffi::OsString;
use std::fmt;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::fs as zfs;

/// Maximum number of paths passed to a single external editor launch invocation.
pub const MAX_EDITOR_OPEN_BATCH: usize = 100;

/// Curated macOS GUI editor applications supported out of the box.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum KnownEditor {
    VsCode,
    Cursor,
    Zed,
    SublimeText,
    BBEdit,
    CotEditor,
    Nova,
    Xcode,
    Windsurf,
    TextEdit,
}

impl KnownEditor {
    /// Curated catalog in picker display order.
    pub const ALL: [Self; 10] = [
        Self::VsCode,
        Self::Cursor,
        Self::Zed,
        Self::SublimeText,
        Self::BBEdit,
        Self::CotEditor,
        Self::Nova,
        Self::Xcode,
        Self::Windsurf,
        Self::TextEdit,
    ];

    /// Stable lowercase identifier persisted in `state.conf`.
    ///
    /// Plain lowercase identifiers keep namespaces such as `cli:<id>` reserved for future
    /// terminal-based CLI editor support.
    #[must_use]
    pub const fn id(self) -> &'static str {
        match self {
            Self::VsCode => "vscode",
            Self::Cursor => "cursor",
            Self::Zed => "zed",
            Self::SublimeText => "sublime-text",
            Self::BBEdit => "bbedit",
            Self::CotEditor => "coteditor",
            Self::Nova => "nova",
            Self::Xcode => "xcode",
            Self::Windsurf => "windsurf",
            Self::TextEdit => "textedit",
        }
    }

    /// Parses a persisted catalog ID (ASCII case-insensitive).
    #[must_use]
    pub fn from_id(raw: &str) -> Option<Self> {
        let trimmed = raw.trim();
        Self::ALL
            .into_iter()
            .find(|kind| kind.id().eq_ignore_ascii_case(trimmed))
    }

    /// User-facing application name shown in menus and status notices.
    #[must_use]
    pub const fn display_name(self) -> &'static str {
        match self {
            Self::VsCode => "Visual Studio Code",
            Self::Cursor => "Cursor",
            Self::Zed => "Zed",
            Self::SublimeText => "Sublime Text",
            Self::BBEdit => "BBEdit",
            Self::CotEditor => "CotEditor",
            Self::Nova => "Nova",
            Self::Xcode => "Xcode",
            Self::Windsurf => "Windsurf",
            Self::TextEdit => "TextEdit",
        }
    }

    /// macOS `.app` bundle directory name on disk.
    #[must_use]
    pub const fn bundle_name(self) -> &'static str {
        match self {
            Self::VsCode => "Visual Studio Code.app",
            Self::Cursor => "Cursor.app",
            Self::Zed => "Zed.app",
            Self::SublimeText => "Sublime Text.app",
            Self::BBEdit => "BBEdit.app",
            Self::CotEditor => "CotEditor.app",
            Self::Nova => "Nova.app",
            Self::Xcode => "Xcode.app",
            Self::Windsurf => "Windsurf.app",
            Self::TextEdit => "TextEdit.app",
        }
    }
}

/// Persisted user preference selecting which macOS GUI editor application opens files and folders.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EditorPreference {
    Known(KnownEditor),
    Custom(PathBuf),
}

impl EditorPreference {
    /// Human-readable application name (e.g., `"Visual Studio Code"`, `"Zed"`, or custom bundle stem).
    #[must_use]
    pub fn display_name(&self) -> &str {
        match self {
            Self::Known(kind) => kind.display_name(),
            Self::Custom(path) => path
                .file_stem()
                .and_then(|s| s.to_str())
                .filter(|s| !s.is_empty())
                .unwrap_or("Editor"),
        }
    }

    /// Dynamic menu title reflecting this configured editor (e.g., `"Open in Zed"`).
    #[must_use]
    pub fn open_menu_title(&self) -> String {
        format!("Open in {}", self.display_name())
    }

    /// Dynamic batch menu title reflecting this configured editor (e.g., `"Open 3 Items in Zed"`).
    #[must_use]
    pub fn open_items_menu_title(&self, count: usize) -> String {
        format!("Open {count} Items in {}", self.display_name())
    }

    /// Serializes this preference to the raw token stored for `editor_app=` in `state.conf`.
    #[must_use]
    pub fn to_config_value(&self) -> Option<String> {
        match self {
            Self::Known(kind) => Some(kind.id().to_owned()),
            Self::Custom(path) => path
                .to_str()
                .filter(|s| !s.is_empty() && is_app_bundle_path(path))
                .map(ToOwned::to_owned),
        }
    }

    /// Parses a raw (already unescaped) `editor_app=` value from `state.conf`.
    #[must_use]
    pub fn from_config_value(raw: &str) -> Option<Self> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return None;
        }
        if let Some(kind) = KnownEditor::from_id(trimmed) {
            return Some(Self::Known(kind));
        }
        let path = PathBuf::from(trimmed);
        if path.is_absolute() && is_app_bundle_path(&path) {
            return Some(Self::Custom(path));
        }
        None
    }
}

/// Returns the dynamic single-item or directory menu title for an optional editor preference.
#[must_use]
pub fn open_menu_title(pref: Option<&EditorPreference>) -> String {
    match pref {
        Some(editor) => editor.open_menu_title(),
        None => "Open in Editor…".to_owned(),
    }
}

/// Returns the dynamic multi-selection menu title for an optional editor preference.
#[must_use]
pub fn open_items_menu_title(pref: Option<&EditorPreference>, count: usize) -> String {
    match pref {
        Some(editor) => editor.open_items_menu_title(count),
        None => format!("Open {count} Items in Editor…"),
    }
}

/// Standard macOS application roots inspected during on-demand editor scanning and lookup.
#[derive(Clone, Debug, PartialEq, Eq)]
struct SearchRoots {
    /// Directories checked first for macOS built-in apps (`TextEdit.app`).
    system_applications: Vec<PathBuf>,
    /// Directories checked for user and system-wide `.app` bundles.
    applications: Vec<PathBuf>,
}

impl SearchRoots {
    /// Builds standard macOS application search roots for `home_dir`.
    #[must_use]
    fn macos_default(home_dir: Option<&Path>) -> Self {
        let mut applications = vec![PathBuf::from("/Applications")];
        if let Some(home) = home_dir {
            applications.push(home.join("Applications"));
        }
        Self {
            system_applications: vec![PathBuf::from("/System/Applications")],
            applications,
        }
    }
}

/// Entry presented inside the on-demand Editor App picker popover.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EditorOption {
    pub preference: EditorPreference,
    pub display_name: String,
    pub app_path: Option<PathBuf>,
    pub available: bool,
}

/// Errors produced when resolving or launching a macOS editor application.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EditorLaunchError {
    NoTargets,
    AppNotFound {
        display_name: String,
    },
    TargetNotFound {
        path: PathBuf,
    },
    LaunchFailed {
        display_name: String,
        detail: String,
    },
}

impl fmt::Display for EditorLaunchError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoTargets => write!(f, "Select a file or folder to open in editor"),
            Self::AppNotFound { display_name } => write!(
                f,
                "Could not open {display_name} (app not found) — change in zeropane > Editor App…"
            ),
            Self::TargetNotFound { path } => write!(
                f,
                "Could not open in editor: item not found ({})",
                path.display()
            ),
            Self::LaunchFailed {
                display_name,
                detail,
            } => write!(f, "Could not open {display_name}: {detail}"),
        }
    }
}

impl std::error::Error for EditorLaunchError {}

/// Returns `true` when `path` syntactically names a macOS `.app` bundle with a non-empty stem.
#[must_use]
fn is_app_bundle_path(path: &Path) -> bool {
    path.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(zfs::is_app_bundle_name)
}

/// Returns `true` when `path` is an existing macOS `.app` bundle directory on disk.
#[must_use]
fn is_existing_app_bundle(path: &Path) -> bool {
    is_app_bundle_path(path) && path.is_dir()
}

/// Resolves a curated editor inside `roots` (2–3 `stat` calls, no directory scans).
#[must_use]
fn resolve_known_in_roots(kind: KnownEditor, roots: &SearchRoots) -> Option<PathBuf> {
    let bundle = kind.bundle_name();
    if kind == KnownEditor::TextEdit {
        for dir in &roots.system_applications {
            let candidate = dir.join(bundle);
            if candidate.is_dir() {
                return Some(candidate);
            }
        }
    }
    for dir in &roots.applications {
        let candidate = dir.join(bundle);
        if candidate.is_dir() {
            return Some(candidate);
        }
    }
    None
}

/// Resolves any [`EditorPreference`] to its existing `.app` bundle path on disk.
#[must_use]
fn resolve_preference_in_roots(pref: &EditorPreference, roots: &SearchRoots) -> Option<PathBuf> {
    match pref {
        EditorPreference::Known(kind) => resolve_known_in_roots(*kind, roots),
        EditorPreference::Custom(path) => is_existing_app_bundle(path).then(|| path.clone()),
    }
}

/// Scans standard macOS application directories for installed editors from [`KnownEditor::ALL`].
///
/// Always includes the currently configured `current` preference when `Some` (marking
/// `available: false` if missing on disk) so the user can see what is configured and switch away
/// cleanly.
#[must_use]
pub fn scan_installed_editors(
    current: Option<&EditorPreference>,
    home_dir: Option<&Path>,
) -> Vec<EditorOption> {
    let roots = SearchRoots::macos_default(home_dir);
    scan_installed_editors_in_roots(current, &roots)
}

/// Deterministic root-injected version of [`scan_installed_editors`] for unit testing.
#[must_use]
fn scan_installed_editors_in_roots(
    current: Option<&EditorPreference>,
    roots: &SearchRoots,
) -> Vec<EditorOption> {
    let mut items = Vec::with_capacity(KnownEditor::ALL.len() + 1);

    for kind in KnownEditor::ALL {
        let pref = EditorPreference::Known(kind);
        let found = resolve_known_in_roots(kind, roots);
        let is_current = current == Some(&pref);
        if found.is_some() || is_current {
            items.push(EditorOption {
                preference: pref,
                display_name: kind.display_name().to_owned(),
                available: found.is_some(),
                app_path: found,
            });
        }
    }

    if let Some(EditorPreference::Custom(path)) = current {
        let available = is_existing_app_bundle(path);
        let display_name = EditorPreference::Custom(path.clone())
            .display_name()
            .to_owned();
        items.push(EditorOption {
            preference: EditorPreference::Custom(path.clone()),
            display_name,
            app_path: available.then(|| path.clone()),
            available,
        });
    }

    items
}

/// Validates a path picked via `Choose Other…` (`NSOpenPanel`) and normalizes standard-location
/// curated editors back to [`EditorPreference::Known`].
pub fn normalize_selected_app(
    path: &Path,
    home_dir: Option<&Path>,
) -> Result<EditorPreference, String> {
    let roots = SearchRoots::macos_default(home_dir);
    normalize_selected_app_in_roots(path, &roots)
}

/// Deterministic root-injected version of [`normalize_selected_app`] for unit testing.
fn normalize_selected_app_in_roots(
    path: &Path,
    roots: &SearchRoots,
) -> Result<EditorPreference, String> {
    if !is_existing_app_bundle(path) {
        return Err("Selected item is not a macOS .app bundle".to_owned());
    }

    let picked_canon = path.canonicalize().ok();
    for kind in KnownEditor::ALL {
        if let Some(known_path) = resolve_known_in_roots(kind, roots) {
            if known_path == path {
                return Ok(EditorPreference::Known(kind));
            }
            if let (Some(a), Some(b)) = (picked_canon.as_ref(), known_path.canonicalize().ok())
                && a == &b
            {
                return Ok(EditorPreference::Known(kind));
            }
        }
    }

    Ok(EditorPreference::Custom(path.to_path_buf()))
}

/// Constructs raw `OsString` arguments for `/usr/bin/open` without shell interpolation.
#[must_use]
fn build_open_args(app_path: &Path, paths: &[PathBuf]) -> Vec<OsString> {
    let mut args = Vec::with_capacity(2 + paths.len());
    args.push(OsString::from("-a"));
    args.push(app_path.as_os_str().to_os_string());
    for path in paths {
        args.push(path.as_os_str().to_os_string());
    }
    args
}

/// Launches `pref` targeting `paths` via `/usr/bin/open`. Intended to run off the UI thread.
pub fn launch_in_editor(
    pref: &EditorPreference,
    paths: &[PathBuf],
    home_dir: Option<&Path>,
) -> Result<(), EditorLaunchError> {
    let roots = SearchRoots::macos_default(home_dir);
    launch_in_editor_with_roots(pref, paths, &roots)
}

/// Deterministic root-injected version of [`launch_in_editor`] for unit testing.
fn launch_in_editor_with_roots(
    pref: &EditorPreference,
    paths: &[PathBuf],
    roots: &SearchRoots,
) -> Result<(), EditorLaunchError> {
    if paths.is_empty() {
        return Err(EditorLaunchError::NoTargets);
    }

    for path in paths {
        if !path.exists() {
            return Err(EditorLaunchError::TargetNotFound { path: path.clone() });
        }
    }

    let display_name = pref.display_name().to_owned();
    let Some(app_path) = resolve_preference_in_roots(pref, roots) else {
        return Err(EditorLaunchError::AppNotFound { display_name });
    };

    let args = build_open_args(&app_path, paths);

    let output = Command::new("/usr/bin/open")
        .args(&args)
        .output()
        .map_err(|err| EditorLaunchError::LaunchFailed {
            display_name: display_name.clone(),
            detail: err.to_string(),
        })?;

    if output.status.success() {
        Ok(())
    } else {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let detail = stderr
            .lines()
            .map(str::trim)
            .find(|line| !line.is_empty())
            .map_or_else(
                || format!("exit status {}", output.status),
                ToOwned::to_owned,
            );
        Err(EditorLaunchError::LaunchFailed {
            display_name,
            detail,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::TestDir;
    use std::fs;

    fn make_bundle(parent: &Path, name: &str) -> PathBuf {
        let bundle = parent.join(name);
        fs::create_dir_all(&bundle).expect("create fake .app bundle");
        bundle
    }

    #[test]
    fn known_editor_ids_display_names_and_config_round_trip() {
        assert_eq!(KnownEditor::ALL.len(), 10);
        for kind in KnownEditor::ALL {
            let pref = EditorPreference::Known(kind);
            let token = pref.to_config_value().expect("known config value");
            assert_eq!(
                EditorPreference::from_config_value(&token),
                Some(pref.clone())
            );
            assert_eq!(
                EditorPreference::from_config_value(&token.to_uppercase()),
                Some(pref.clone())
            );
            assert_eq!(
                pref.open_menu_title(),
                format!("Open in {}", kind.display_name())
            );
            assert_eq!(
                open_menu_title(Some(&pref)),
                format!("Open in {}", kind.display_name())
            );
            assert_eq!(
                open_items_menu_title(Some(&pref), 3),
                format!("Open 3 Items in {}", kind.display_name())
            );
        }

        assert_eq!(open_menu_title(None), "Open in Editor…");
        assert_eq!(open_items_menu_title(None, 2), "Open 2 Items in Editor…");
    }

    #[test]
    fn custom_app_config_parsing_validates_absolute_app_bundles_and_rejects_invalid_tokens() {
        let custom = EditorPreference::Custom(PathBuf::from(
            "/Applications/Visual Studio Code - Insiders.app",
        ));
        assert_eq!(custom.display_name(), "Visual Studio Code - Insiders");
        assert_eq!(
            custom.open_menu_title(),
            "Open in Visual Studio Code - Insiders"
        );
        let token = custom.to_config_value().expect("custom config value");
        assert_eq!(EditorPreference::from_config_value(&token), Some(custom));

        // Reject empty tokens, unknown IDs, future CLI namespaces, relative paths, non-.app paths, and bare `.app`.
        assert_eq!(EditorPreference::from_config_value(""), None);
        assert_eq!(EditorPreference::from_config_value("   "), None);
        assert_eq!(EditorPreference::from_config_value("unknown-editor"), None);
        assert_eq!(EditorPreference::from_config_value("cli:nvim"), None);
        assert_eq!(EditorPreference::from_config_value("Relative.app"), None);
        assert_eq!(
            EditorPreference::from_config_value("/Applications/NotAnApp"),
            None
        );
        assert_eq!(
            EditorPreference::from_config_value("/Applications/.app"),
            None
        );
    }

    #[test]
    fn scan_installed_editors_detects_catalog_apps_in_order_and_marks_missing_configured_app() {
        let root = TestDir::new("editor-scan");
        let sys_apps = root.join("SystemApplications");
        let apps = root.join("Applications");
        let user_apps = root.join("UserApplications");
        fs::create_dir_all(&sys_apps).expect("sys apps");
        fs::create_dir_all(&apps).expect("apps");
        fs::create_dir_all(&user_apps).expect("user apps");

        let textedit_app = make_bundle(&sys_apps, "TextEdit.app");
        let zed_app = make_bundle(&apps, "Zed.app");
        let vscode_app = make_bundle(&user_apps, "Visual Studio Code.app");

        let roots = SearchRoots {
            system_applications: vec![sys_apps],
            applications: vec![apps, user_apps],
        };

        // Unconfigured scan lists installed editors in deterministic catalog order.
        let found = scan_installed_editors_in_roots(None, &roots);
        assert_eq!(found.len(), 3);
        assert_eq!(
            found[0].preference,
            EditorPreference::Known(KnownEditor::VsCode)
        );
        assert_eq!(found[0].app_path.as_deref(), Some(vscode_app.as_path()));
        assert!(found[0].available);
        assert_eq!(
            found[1].preference,
            EditorPreference::Known(KnownEditor::Zed)
        );
        assert_eq!(found[1].app_path.as_deref(), Some(zed_app.as_path()));
        assert!(found[1].available);
        assert_eq!(
            found[2].preference,
            EditorPreference::Known(KnownEditor::TextEdit)
        );
        assert_eq!(found[2].app_path.as_deref(), Some(textedit_app.as_path()));
        assert!(found[2].available);

        // Missing configured known editor stays visible with `available == false`.
        let missing_known = EditorPreference::Known(KnownEditor::Cursor);
        let with_missing = scan_installed_editors_in_roots(Some(&missing_known), &roots);
        let cursor = with_missing
            .iter()
            .find(|item| item.preference == missing_known)
            .expect("missing configured Cursor should appear in picker");
        assert!(!cursor.available);
        assert!(cursor.app_path.is_none());

        // Missing configured custom editor also stays visible with `available == false`.
        let missing_custom = EditorPreference::Custom(root.join("GoneEditor.app"));
        let with_custom = scan_installed_editors_in_roots(Some(&missing_custom), &roots);
        let custom_opt = with_custom
            .iter()
            .find(|item| item.preference == missing_custom)
            .expect("missing custom app should appear in picker");
        assert!(!custom_opt.available);
        assert_eq!(custom_opt.display_name, "GoneEditor");
    }

    #[test]
    fn normalize_selected_app_normalizes_known_apps_and_rejects_non_app_paths() {
        let root = TestDir::new("editor-normalize");
        let sys_apps = root.join("SystemApplications");
        let apps = root.join("Applications");
        let other_dir = root.join("Other");
        fs::create_dir_all(&sys_apps).expect("sys apps");
        fs::create_dir_all(&apps).expect("apps");
        fs::create_dir_all(&other_dir).expect("other dir");

        let zed = make_bundle(&apps, "Zed.app");
        let textedit = make_bundle(&sys_apps, "TextEdit.app");
        let custom = make_bundle(&other_dir, "Lapce.app");
        let plain_file = other_dir.join("notes.md");
        fs::write(&plain_file, "hello").expect("write file");
        let plain_dir = other_dir.join("RegularFolder");
        fs::create_dir_all(&plain_dir).expect("regular dir");

        let roots = SearchRoots {
            system_applications: vec![sys_apps],
            applications: vec![apps],
        };

        assert_eq!(
            normalize_selected_app_in_roots(&zed, &roots),
            Ok(EditorPreference::Known(KnownEditor::Zed))
        );
        assert_eq!(
            normalize_selected_app_in_roots(&textedit, &roots),
            Ok(EditorPreference::Known(KnownEditor::TextEdit))
        );
        assert_eq!(
            normalize_selected_app_in_roots(&custom, &roots),
            Ok(EditorPreference::Custom(custom))
        );
        assert!(normalize_selected_app_in_roots(&plain_file, &roots).is_err());
        assert!(normalize_selected_app_in_roots(&plain_dir, &roots).is_err());
        assert!(normalize_selected_app_in_roots(&other_dir.join("Missing.app"), &roots).is_err());
    }

    #[test]
    fn build_open_args_preserves_special_characters_and_multiple_paths_without_shell_escaping() {
        let app_path = Path::new("/Applications/Visual Studio Code.app");
        let paths = vec![
            PathBuf::from("/Users/demo/Projects/My Repo (日本語)/notes.md"),
            PathBuf::from("/Users/demo/Projects/-weird-flag/a 'b' \"c\" $HOME.txt"),
            PathBuf::from("/Users/demo/Projects/src"),
        ];

        let args = build_open_args(app_path, &paths);
        assert_eq!(
            args,
            vec![
                OsString::from("-a"),
                OsString::from("/Applications/Visual Studio Code.app"),
                OsString::from("/Users/demo/Projects/My Repo (日本語)/notes.md"),
                OsString::from("/Users/demo/Projects/-weird-flag/a 'b' \"c\" $HOME.txt"),
                OsString::from("/Users/demo/Projects/src"),
            ]
        );
    }

    #[test]
    fn launch_in_editor_reports_explicit_errors_without_fallback_or_spawning() {
        let root = TestDir::new("editor-launch-err");
        let file = root.join("notes.md");
        fs::write(&file, "hello").expect("write file");
        let empty_roots = SearchRoots {
            system_applications: vec![root.join("NoSysApps")],
            applications: vec![root.join("NoApps")],
        };

        // Empty targets report NoTargets immediately.
        let empty_err = launch_in_editor_with_roots(
            &EditorPreference::Known(KnownEditor::Zed),
            &[],
            &empty_roots,
        )
        .expect_err("empty targets must error");
        assert_eq!(empty_err, EditorLaunchError::NoTargets);

        // Missing configured editor reports AppNotFound without falling back.
        let app_err = launch_in_editor_with_roots(
            &EditorPreference::Known(KnownEditor::Zed),
            std::slice::from_ref(&file),
            &empty_roots,
        )
        .expect_err("missing app must error");
        assert_eq!(
            app_err,
            EditorLaunchError::AppNotFound {
                display_name: "Zed".to_owned()
            }
        );
        assert!(app_err.to_string().contains("Zed"));
        assert!(app_err.to_string().contains("Editor App"));

        // Missing target path reports TargetNotFound before looking up apps.
        let missing_path = root.join("does-not-exist.md");
        let target_err = launch_in_editor_with_roots(
            &EditorPreference::Known(KnownEditor::Zed),
            std::slice::from_ref(&missing_path),
            &empty_roots,
        )
        .expect_err("missing target must error");
        assert_eq!(
            target_err,
            EditorLaunchError::TargetNotFound { path: missing_path }
        );
    }
}
