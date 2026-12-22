//! macOS terminal application catalog, on-demand discovery, and `/usr/bin/open` launching.
//!
//! Discovery is intentionally lazy: startup never scans application directories. Installed
//! terminals from [`KnownTerminal::ALL`] are scanned on demand only when the user opens the
//! `zeropane > Terminal App…` picker, while launching resolves only the single configured
//! application on a background worker thread.

use std::borrow::Cow;
use std::ffi::OsString;
use std::fmt;
use std::path::{Path, PathBuf};
use std::process::Command;

/// Curated macOS terminal applications supported out of the box.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum KnownTerminal {
    #[default]
    Terminal,
    ITerm2,
    Ghostty,
    Warp,
    WezTerm,
    Kitty,
    Alacritty,
    Rio,
    Hyper,
    Tabby,
}

impl KnownTerminal {
    /// Curated catalog in picker display order (macOS built-in Terminal first).
    pub const ALL: [Self; 10] = [
        Self::Terminal,
        Self::ITerm2,
        Self::Ghostty,
        Self::Warp,
        Self::WezTerm,
        Self::Kitty,
        Self::Alacritty,
        Self::Rio,
        Self::Hyper,
        Self::Tabby,
    ];

    /// Stable lowercase identifier persisted in `state.conf`.
    #[must_use]
    pub const fn id(self) -> &'static str {
        match self {
            Self::Terminal => "terminal",
            Self::ITerm2 => "iterm2",
            Self::Ghostty => "ghostty",
            Self::Warp => "warp",
            Self::WezTerm => "wezterm",
            Self::Kitty => "kitty",
            Self::Alacritty => "alacritty",
            Self::Rio => "rio",
            Self::Hyper => "hyper",
            Self::Tabby => "tabby",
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
            Self::Terminal => "Terminal",
            Self::ITerm2 => "iTerm2",
            Self::Ghostty => "Ghostty",
            Self::Warp => "Warp",
            Self::WezTerm => "WezTerm",
            Self::Kitty => "kitty",
            Self::Alacritty => "Alacritty",
            Self::Rio => "Rio",
            Self::Hyper => "Hyper",
            Self::Tabby => "Tabby",
        }
    }

    /// macOS `.app` bundle directory name on disk.
    #[must_use]
    pub const fn bundle_name(self) -> &'static str {
        match self {
            Self::Terminal => "Terminal.app",
            Self::ITerm2 => "iTerm.app",
            Self::Ghostty => "Ghostty.app",
            Self::Warp => "Warp.app",
            Self::WezTerm => "WezTerm.app",
            Self::Kitty => "kitty.app",
            Self::Alacritty => "Alacritty.app",
            Self::Rio => "Rio.app",
            Self::Hyper => "Hyper.app",
            Self::Tabby => "Tabby.app",
        }
    }

    /// Launch argument strategy required by this terminal under `/usr/bin/open`.
    #[must_use]
    pub const fn launch_strategy(self) -> LaunchStrategy {
        match self {
            Self::Alacritty => LaunchStrategy::AlacrittyWorkingDirectory,
            Self::Terminal
            | Self::ITerm2
            | Self::Ghostty
            | Self::Warp
            | Self::WezTerm
            | Self::Kitty
            | Self::Rio
            | Self::Hyper
            | Self::Tabby => LaunchStrategy::OpenDirectoryArg,
        }
    }
}

/// Persisted user preference selecting which macOS terminal application opens directories.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TerminalPreference {
    Known(KnownTerminal),
    Custom(PathBuf),
}

impl Default for TerminalPreference {
    fn default() -> Self {
        Self::Known(KnownTerminal::Terminal)
    }
}

impl TerminalPreference {
    /// Human-readable application name (e.g., `"Terminal"`, `"Ghostty"`, or custom bundle stem).
    #[must_use]
    pub fn display_name(&self) -> Cow<'_, str> {
        match self {
            Self::Known(kind) => Cow::Borrowed(kind.display_name()),
            Self::Custom(path) => path
                .file_stem()
                .and_then(|s| s.to_str())
                .filter(|s| !s.is_empty())
                .map_or(Cow::Borrowed("Terminal"), Cow::Borrowed),
        }
    }

    /// Dynamic menu title reflecting the configured terminal (e.g., `"Open in Terminal"`).
    #[must_use]
    pub fn open_menu_title(&self) -> String {
        format!("Open in {}", self.display_name())
    }

    /// Serializes this preference to the raw token stored for `terminal_app=` in `state.conf`.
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

    /// Parses a raw (already unescaped) `terminal_app=` value from `state.conf`.
    #[must_use]
    pub fn from_config_value(raw: &str) -> Option<Self> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return None;
        }
        if let Some(kind) = KnownTerminal::from_id(trimmed) {
            return Some(Self::Known(kind));
        }
        let path = PathBuf::from(trimmed);
        if path.is_absolute() && is_app_bundle_path(&path) {
            return Some(Self::Custom(path));
        }
        None
    }
}

/// Standard macOS application roots inspected during on-demand terminal scanning and lookup.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SearchRoots {
    /// Directories checked first for macOS built-in utilities (`Terminal.app`).
    pub system_utilities: Vec<PathBuf>,
    /// Directories checked for user and system-wide `.app` bundles.
    pub applications: Vec<PathBuf>,
}

impl SearchRoots {
    /// Builds standard macOS application search roots for `home_dir`.
    #[must_use]
    pub fn macos_default(home_dir: Option<&Path>) -> Self {
        let mut applications = vec![PathBuf::from("/Applications")];
        if let Some(home) = home_dir {
            applications.push(home.join("Applications"));
        }
        Self {
            system_utilities: vec![
                PathBuf::from("/System/Applications/Utilities"),
                PathBuf::from("/Applications/Utilities"),
            ],
            applications,
        }
    }
}

/// Entry presented inside the on-demand Terminal App picker popover.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TerminalOption {
    pub preference: TerminalPreference,
    pub display_name: String,
    pub app_path: Option<PathBuf>,
    pub available: bool,
    pub is_default: bool,
}

/// How `/usr/bin/open` passes a target working directory to the terminal application.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LaunchStrategy {
    /// Standard macOS bundle open: `open -a <app_path> <dir>`.
    OpenDirectoryArg,
    /// Alacritty requires an explicit working-directory flag:
    /// `open -a <app_path> --args --working-directory <dir>`.
    AlacrittyWorkingDirectory,
}

/// Errors produced when resolving or launching a macOS terminal application.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TerminalLaunchError {
    AppNotFound {
        display_name: String,
    },
    DirNotFound {
        dir: PathBuf,
    },
    LaunchFailed {
        display_name: String,
        detail: String,
    },
}

impl fmt::Display for TerminalLaunchError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::AppNotFound { display_name } => write!(
                f,
                "Could not open {display_name} (app not found) — change in zeropane > Terminal App…"
            ),
            Self::DirNotFound { .. } => f.write_str("Could not open terminal: folder not found"),
            Self::LaunchFailed {
                display_name,
                detail,
            } => write!(f, "Could not open {display_name}: {detail}"),
        }
    }
}

impl std::error::Error for TerminalLaunchError {}

/// Returns `true` when `path` syntactically names a macOS `.app` bundle with a non-empty stem.
#[must_use]
pub fn is_app_bundle_path(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("app"))
        && path
            .file_stem()
            .and_then(|stem| stem.to_str())
            .is_some_and(|stem| !stem.is_empty())
}

/// Returns `true` when `path` is an existing macOS `.app` bundle directory on disk.
#[must_use]
pub fn is_existing_app_bundle(path: &Path) -> bool {
    is_app_bundle_path(path) && path.is_dir()
}

/// Resolves a curated terminal inside `roots` (2–3 `stat` calls, no directory scans).
#[must_use]
pub fn resolve_known_in_roots(kind: KnownTerminal, roots: &SearchRoots) -> Option<PathBuf> {
    let bundle = kind.bundle_name();
    if kind == KnownTerminal::Terminal {
        for dir in &roots.system_utilities {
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

/// Resolves any [`TerminalPreference`] to its existing `.app` bundle path on disk.
#[must_use]
pub fn resolve_preference_in_roots(
    pref: &TerminalPreference,
    roots: &SearchRoots,
) -> Option<PathBuf> {
    match pref {
        TerminalPreference::Known(kind) => resolve_known_in_roots(*kind, roots),
        TerminalPreference::Custom(path) => is_existing_app_bundle(path).then(|| path.clone()),
    }
}

/// Scans standard macOS application directories for installed terminals from [`KnownTerminal::ALL`].
///
/// Always includes the currently configured `current` preference (marking `available: false` if
/// missing on disk) so the user can see what is configured and switch away cleanly.
#[must_use]
pub fn scan_installed_terminals(
    current: &TerminalPreference,
    home_dir: Option<&Path>,
) -> Vec<TerminalOption> {
    let roots = SearchRoots::macos_default(home_dir);
    scan_installed_terminals_in_roots(current, &roots)
}

/// Deterministic root-injected version of [`scan_installed_terminals`] for unit testing.
#[must_use]
pub fn scan_installed_terminals_in_roots(
    current: &TerminalPreference,
    roots: &SearchRoots,
) -> Vec<TerminalOption> {
    let mut items = Vec::with_capacity(KnownTerminal::ALL.len() + 1);

    for kind in KnownTerminal::ALL {
        let pref = TerminalPreference::Known(kind);
        let found = resolve_known_in_roots(kind, roots);
        let is_current = current == &pref;
        if found.is_some() || is_current {
            items.push(TerminalOption {
                preference: pref,
                display_name: kind.display_name().to_owned(),
                available: found.is_some(),
                app_path: found,
                is_default: kind == KnownTerminal::Terminal,
            });
        }
    }

    if let TerminalPreference::Custom(path) = current {
        let available = is_existing_app_bundle(path);
        items.push(TerminalOption {
            preference: TerminalPreference::Custom(path.clone()),
            display_name: current.display_name().into_owned(),
            app_path: available.then(|| path.clone()),
            available,
            is_default: false,
        });
    }

    items
}

/// Validates a path picked via `Choose Other…` (`NSOpenPanel`) and normalizes standard-location
/// curated terminals back to [`TerminalPreference::Known`].
pub fn normalize_selected_app(
    path: &Path,
    home_dir: Option<&Path>,
) -> Result<TerminalPreference, String> {
    let roots = SearchRoots::macos_default(home_dir);
    normalize_selected_app_in_roots(path, &roots)
}

/// Deterministic root-injected version of [`normalize_selected_app`] for unit testing.
pub fn normalize_selected_app_in_roots(
    path: &Path,
    roots: &SearchRoots,
) -> Result<TerminalPreference, String> {
    if !is_existing_app_bundle(path) {
        return Err("Selected item is not a macOS .app bundle".to_owned());
    }

    let picked_canon = path.canonicalize().ok();
    for kind in KnownTerminal::ALL {
        if let Some(known_path) = resolve_known_in_roots(kind, roots) {
            if known_path == path {
                return Ok(TerminalPreference::Known(kind));
            }
            if let (Some(a), Some(b)) = (picked_canon.as_ref(), known_path.canonicalize().ok())
                && a == &b
            {
                return Ok(TerminalPreference::Known(kind));
            }
        }
    }

    Ok(TerminalPreference::Custom(path.to_path_buf()))
}

/// Resolves the `/usr/bin/open` launch strategy for `pref` and its resolved `app_path`.
#[must_use]
pub fn launch_strategy_for(pref: &TerminalPreference, app_path: &Path) -> LaunchStrategy {
    match pref {
        TerminalPreference::Known(kind) => kind.launch_strategy(),
        TerminalPreference::Custom(_) => {
            if app_path
                .file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| {
                    name.eq_ignore_ascii_case(KnownTerminal::Alacritty.bundle_name())
                })
            {
                LaunchStrategy::AlacrittyWorkingDirectory
            } else {
                LaunchStrategy::OpenDirectoryArg
            }
        }
    }
}

/// Constructs raw `OsString` arguments for `/usr/bin/open` without shell interpolation.
#[must_use]
pub fn build_open_args(app_path: &Path, dir: &Path, strategy: LaunchStrategy) -> Vec<OsString> {
    match strategy {
        LaunchStrategy::OpenDirectoryArg => vec![
            OsString::from("-a"),
            app_path.as_os_str().to_os_string(),
            dir.as_os_str().to_os_string(),
        ],
        LaunchStrategy::AlacrittyWorkingDirectory => vec![
            OsString::from("-a"),
            app_path.as_os_str().to_os_string(),
            OsString::from("--args"),
            OsString::from("--working-directory"),
            dir.as_os_str().to_os_string(),
        ],
    }
}

/// Launches `pref` targeting `dir` via `/usr/bin/open`. Intended to run off the UI thread.
pub fn launch_in_terminal(
    pref: &TerminalPreference,
    dir: &Path,
    home_dir: Option<&Path>,
) -> Result<(), TerminalLaunchError> {
    let roots = SearchRoots::macos_default(home_dir);
    launch_in_terminal_with_roots(pref, dir, &roots)
}

/// Deterministic root-injected version of [`launch_in_terminal`] for unit testing.
pub fn launch_in_terminal_with_roots(
    pref: &TerminalPreference,
    dir: &Path,
    roots: &SearchRoots,
) -> Result<(), TerminalLaunchError> {
    if !dir.is_dir() {
        return Err(TerminalLaunchError::DirNotFound {
            dir: dir.to_path_buf(),
        });
    }

    let display_name = pref.display_name().into_owned();
    let Some(app_path) = resolve_preference_in_roots(pref, roots) else {
        return Err(TerminalLaunchError::AppNotFound { display_name });
    };

    let strategy = launch_strategy_for(pref, &app_path);
    let args = build_open_args(&app_path, dir, strategy);

    let output = Command::new("/usr/bin/open")
        .args(&args)
        .output()
        .map_err(|err| TerminalLaunchError::LaunchFailed {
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
        Err(TerminalLaunchError::LaunchFailed {
            display_name,
            detail,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{SystemTime, UNIX_EPOCH};

    static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

    fn temp_root(tag: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "zeropane-terminal-{tag}-{}-{nanos}-{seq}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).expect("create temp root");
        dir
    }

    fn make_bundle(parent: &Path, name: &str) -> PathBuf {
        let bundle = parent.join(name);
        fs::create_dir_all(&bundle).expect("create fake .app bundle");
        bundle
    }

    #[test]
    fn known_terminal_ids_display_names_and_config_round_trip() {
        assert_eq!(KnownTerminal::ALL.len(), 10);
        for kind in KnownTerminal::ALL {
            let pref = TerminalPreference::Known(kind);
            let token = pref.to_config_value().expect("known config value");
            assert_eq!(
                TerminalPreference::from_config_value(&token),
                Some(pref.clone())
            );
            assert_eq!(
                TerminalPreference::from_config_value(&token.to_uppercase()),
                Some(pref.clone())
            );
            assert_eq!(
                pref.open_menu_title(),
                format!("Open in {}", kind.display_name())
            );
        }

        assert_eq!(
            TerminalPreference::default(),
            TerminalPreference::Known(KnownTerminal::Terminal)
        );
        assert_eq!(
            TerminalPreference::default().open_menu_title(),
            "Open in Terminal"
        );
    }

    #[test]
    fn custom_app_config_parsing_validates_absolute_app_bundles() {
        let custom = TerminalPreference::Custom(PathBuf::from("/Applications/My Term.app"));
        assert_eq!(custom.display_name(), "My Term");
        assert_eq!(custom.open_menu_title(), "Open in My Term");
        let token = custom.to_config_value().expect("custom config value");
        assert_eq!(TerminalPreference::from_config_value(&token), Some(custom));

        // Reject relative paths, empty tokens, non-.app paths, and bare `.app`.
        assert_eq!(TerminalPreference::from_config_value(""), None);
        assert_eq!(TerminalPreference::from_config_value("   "), None);
        assert_eq!(TerminalPreference::from_config_value("unknown-term"), None);
        assert_eq!(TerminalPreference::from_config_value("Relative.app"), None);
        assert_eq!(
            TerminalPreference::from_config_value("/Applications/NotAnApp"),
            None
        );
        assert_eq!(
            TerminalPreference::from_config_value("/Applications/.app"),
            None
        );
    }

    #[test]
    fn scan_installed_terminals_detects_catalog_apps_and_marks_missing_configured_app() {
        let root = temp_root("scan");
        let sys_utils = root.join("SystemUtilities");
        let sys_apps = root.join("Applications");
        let user_apps = root.join("UserApplications");
        fs::create_dir_all(&sys_utils).expect("sys utils");
        fs::create_dir_all(&sys_apps).expect("sys apps");
        fs::create_dir_all(&user_apps).expect("user apps");

        let terminal_app = make_bundle(&sys_utils, "Terminal.app");
        let ghostty_app = make_bundle(&sys_apps, "Ghostty.app");
        let iterm_app = make_bundle(&user_apps, "iTerm.app");

        let roots = SearchRoots {
            system_utilities: vec![sys_utils],
            applications: vec![sys_apps, user_apps],
        };

        // Installed catalog terminals appear in deterministic catalog order.
        let found = scan_installed_terminals_in_roots(&TerminalPreference::default(), &roots);
        assert_eq!(found.len(), 3);
        assert_eq!(
            found[0].preference,
            TerminalPreference::Known(KnownTerminal::Terminal)
        );
        assert_eq!(found[0].app_path.as_deref(), Some(terminal_app.as_path()));
        assert!(found[0].available && found[0].is_default);
        assert_eq!(
            found[1].preference,
            TerminalPreference::Known(KnownTerminal::ITerm2)
        );
        assert_eq!(found[1].app_path.as_deref(), Some(iterm_app.as_path()));
        assert!(found[1].available && !found[1].is_default);
        assert_eq!(
            found[2].preference,
            TerminalPreference::Known(KnownTerminal::Ghostty)
        );
        assert_eq!(found[2].app_path.as_deref(), Some(ghostty_app.as_path()));
        assert!(found[2].available);

        // Missing configured known terminal stays visible with `available == false`.
        let missing_known = TerminalPreference::Known(KnownTerminal::Warp);
        let with_missing = scan_installed_terminals_in_roots(&missing_known, &roots);
        let warp = with_missing
            .iter()
            .find(|item| item.preference == missing_known)
            .expect("missing configured Warp should appear in picker");
        assert!(!warp.available);
        assert!(warp.app_path.is_none());

        // Missing configured custom terminal also stays visible with `available == false`.
        let missing_custom = TerminalPreference::Custom(root.join("Gone.app"));
        let with_custom = scan_installed_terminals_in_roots(&missing_custom, &roots);
        let custom_opt = with_custom
            .iter()
            .find(|item| item.preference == missing_custom)
            .expect("missing custom app should appear in picker");
        assert!(!custom_opt.available);
        assert_eq!(custom_opt.display_name, "Gone");

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn normalize_selected_app_normalizes_known_apps_and_rejects_non_app_paths() {
        let root = temp_root("normalize");
        let sys_utils = root.join("SystemUtilities");
        let sys_apps = root.join("Applications");
        let other_dir = root.join("Other");
        fs::create_dir_all(&sys_utils).expect("sys utils");
        fs::create_dir_all(&sys_apps).expect("sys apps");
        fs::create_dir_all(&other_dir).expect("other dir");

        let ghostty = make_bundle(&sys_apps, "Ghostty.app");
        let custom = make_bundle(&other_dir, "WaveTerm.app");
        let plain_file = other_dir.join("notes.txt");
        fs::write(&plain_file, "hello").expect("write file");
        let plain_dir = other_dir.join("RegularFolder");
        fs::create_dir_all(&plain_dir).expect("regular dir");

        let roots = SearchRoots {
            system_utilities: vec![sys_utils],
            applications: vec![sys_apps],
        };

        assert_eq!(
            normalize_selected_app_in_roots(&ghostty, &roots),
            Ok(TerminalPreference::Known(KnownTerminal::Ghostty))
        );
        assert_eq!(
            normalize_selected_app_in_roots(&custom, &roots),
            Ok(TerminalPreference::Custom(custom))
        );
        assert!(normalize_selected_app_in_roots(&plain_file, &roots).is_err());
        assert!(normalize_selected_app_in_roots(&plain_dir, &roots).is_err());
        assert!(normalize_selected_app_in_roots(&other_dir.join("Missing.app"), &roots).is_err());

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn build_open_args_handles_standard_alacritty_custom_and_special_paths() {
        let dir = Path::new("/Users/demo/Projects/My Repo (日本語) -v");

        let ghostty_path = Path::new("/Applications/Ghostty.app");
        let ghostty_pref = TerminalPreference::Known(KnownTerminal::Ghostty);
        let ghostty_args = build_open_args(
            ghostty_path,
            dir,
            launch_strategy_for(&ghostty_pref, ghostty_path),
        );
        assert_eq!(
            ghostty_args,
            vec![
                OsString::from("-a"),
                OsString::from("/Applications/Ghostty.app"),
                OsString::from("/Users/demo/Projects/My Repo (日本語) -v"),
            ]
        );

        let alacritty_path = Path::new("/Applications/Alacritty.app");
        let alacritty_pref = TerminalPreference::Known(KnownTerminal::Alacritty);
        let alacritty_args = build_open_args(
            alacritty_path,
            dir,
            launch_strategy_for(&alacritty_pref, alacritty_path),
        );
        assert_eq!(
            alacritty_args,
            vec![
                OsString::from("-a"),
                OsString::from("/Applications/Alacritty.app"),
                OsString::from("--args"),
                OsString::from("--working-directory"),
                OsString::from("/Users/demo/Projects/My Repo (日本語) -v"),
            ]
        );

        // Custom-located Alacritty.app also receives `--working-directory`.
        let custom_alacritty_path = Path::new("/Users/demo/Tools/Alacritty.app");
        let custom_alacritty = TerminalPreference::Custom(custom_alacritty_path.to_path_buf());
        assert_eq!(
            launch_strategy_for(&custom_alacritty, custom_alacritty_path),
            LaunchStrategy::AlacrittyWorkingDirectory
        );

        // Other custom `.app` bundles use standard `open -a <app> <dir>`.
        let custom_term_path = Path::new("/Users/demo/Tools/CustomTerm.app");
        let custom_term = TerminalPreference::Custom(custom_term_path.to_path_buf());
        assert_eq!(
            launch_strategy_for(&custom_term, custom_term_path),
            LaunchStrategy::OpenDirectoryArg
        );
    }

    #[test]
    fn launch_in_terminal_reports_explicit_errors_without_fallback_or_spawning() {
        let root = temp_root("launch-err");
        let work_dir = root.join("workspace");
        fs::create_dir_all(&work_dir).expect("workspace dir");
        let empty_roots = SearchRoots {
            system_utilities: vec![root.join("NoSysUtils")],
            applications: vec![root.join("NoApps")],
        };

        // Missing configured terminal reports explicit AppNotFound error without falling back.
        let err = launch_in_terminal_with_roots(
            &TerminalPreference::Known(KnownTerminal::Ghostty),
            &work_dir,
            &empty_roots,
        )
        .expect_err("missing app must error");
        assert_eq!(
            err,
            TerminalLaunchError::AppNotFound {
                display_name: "Ghostty".to_owned()
            }
        );
        assert!(err.to_string().contains("Ghostty"));
        assert!(err.to_string().contains("Terminal App"));

        // Missing target directory reports DirNotFound before even looking up apps.
        let dir_err = launch_in_terminal_with_roots(
            &TerminalPreference::default(),
            &root.join("does-not-exist"),
            &empty_roots,
        )
        .expect_err("missing dir must error");
        assert_eq!(
            dir_err,
            TerminalLaunchError::DirNotFound {
                dir: root.join("does-not-exist")
            }
        );

        let _ = fs::remove_dir_all(&root);
    }
}
