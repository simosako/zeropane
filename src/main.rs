#![forbid(unsafe_code)]

mod app;
mod fs;
mod pane;
mod theme;
mod ui;

use std::path::PathBuf;

use rune::{App, AppSpec, ColorScheme, MacWindowOptions, MenuItem, Shortcut, Tx};

use crate::app::AppState;
use crate::fs::{DirEntry, EntryKind};
use crate::pane::{PaneSide, PaneState};

const DEFAULT_WINDOW_SIZE: (f32, f32) = (1200.0, 760.0);

fn with_shortcut<S: 'static>(item: MenuItem<S>, accel: &str) -> MenuItem<S> {
    match accel.parse::<Shortcut>() {
        Ok(shortcut) => item.key_equivalent(shortcut),
        Err(_) => item,
    }
}

fn native_menu_items() -> Vec<MenuItem<AppState>> {
    // Preserve standard macOS shortcuts (⌘Q, ⌘W, ⌘M, ⌘H, About) via native menu equivalents.
    vec![
        with_shortcut(
            MenuItem::new("Close Window", |_: &mut AppState, tx: &mut Tx| {
                tx.close_window();
            })
            .id("file-close")
            .menu("File"),
            "mod+w",
        ),
        with_shortcut(
            MenuItem::new("Minimize", |_: &mut AppState, tx: &mut Tx| tx.minimize())
                .id("window-minimize")
                .menu("Window"),
            "mod+m",
        ),
        with_shortcut(
            MenuItem::new("Quit zeropane", |_: &mut AppState, tx: &mut Tx| tx.quit())
                .id("app-quit"),
            "mod+q",
        ),
    ]
}

fn demo_left_pane() -> PaneState {
    let base = PathBuf::from("/Users/sim/Projects/zeropane");
    PaneState::with_entries(
        base.clone(),
        vec![
            DirEntry::parent_row(PathBuf::from("/Users/sim/Projects")),
            DirEntry::from_parts(
                "assets".to_owned(),
                base.join("assets"),
                EntryKind::Directory,
                None,
                "2m ago".to_owned(),
            ),
            DirEntry::from_parts(
                "design".to_owned(),
                base.join("design"),
                EntryKind::Directory,
                None,
                "5m ago".to_owned(),
            ),
            DirEntry::from_parts(
                "src".to_owned(),
                base.join("src"),
                EntryKind::Directory,
                None,
                "2m ago".to_owned(),
            ),
            DirEntry::from_parts(
                "app.rs".to_owned(),
                base.join("app.rs"),
                EntryKind::File,
                Some(5_100),
                "2m ago".to_owned(),
            ),
            DirEntry::from_parts(
                "Cargo.lock".to_owned(),
                base.join("Cargo.lock"),
                EntryKind::File,
                Some(4_100),
                "2m ago".to_owned(),
            ),
            DirEntry::from_parts(
                "Cargo.toml".to_owned(),
                base.join("Cargo.toml"),
                EntryKind::File,
                Some(342),
                "2m ago".to_owned(),
            ),
            DirEntry::from_parts(
                "LICENSE".to_owned(),
                base.join("LICENSE"),
                EntryKind::File,
                Some(1_100),
                "2m ago".to_owned(),
            ),
            DirEntry::from_parts(
                "main.rs".to_owned(),
                base.join("main.rs"),
                EntryKind::File,
                Some(2_600),
                "2m ago".to_owned(),
            ),
            DirEntry::from_parts(
                "README.md".to_owned(),
                base.join("README.md"),
                EntryKind::File,
                Some(1_800),
                "2m ago".to_owned(),
            ),
            DirEntry::from_parts(
                "ui.rs".to_owned(),
                base.join("ui.rs"),
                EntryKind::File,
                Some(6_400),
                "2m ago".to_owned(),
            ),
        ],
        8,
    )
}

fn demo_right_pane() -> PaneState {
    let base = PathBuf::from("/Users/sim/Applications");
    PaneState::with_entries(
        base.clone(),
        vec![
            DirEntry::parent_row(PathBuf::from("/Users/sim")),
            DirEntry::from_parts(
                "Utilities".to_owned(),
                base.join("Utilities"),
                EntryKind::Directory,
                None,
                "3d ago".to_owned(),
            ),
            DirEntry::from_parts(
                "Ghostty.app".to_owned(),
                base.join("Ghostty.app"),
                EntryKind::AppBundle,
                None,
                "2h ago".to_owned(),
            ),
            DirEntry::from_parts(
                "Safari.app".to_owned(),
                base.join("Safari.app"),
                EntryKind::AppBundle,
                None,
                "1d ago".to_owned(),
            ),
            DirEntry::from_parts(
                "ReleaseNotes.md".to_owned(),
                base.join("ReleaseNotes.md"),
                EntryKind::File,
                Some(12_400),
                "14m ago".to_owned(),
            ),
            DirEntry::from_parts(
                "zeropane.dmg".to_owned(),
                base.join("zeropane.dmg"),
                EntryKind::File,
                Some(4_800_000),
                "2026-12-10".to_owned(),
            ),
        ],
        2,
    )
}

fn apply_demo_scene(state: &mut AppState, active: PaneSide) {
    state.home_dir = Some(PathBuf::from("/Users/sim"));
    state.left = demo_left_pane();
    state.right = demo_right_pane();
    state.active = active;
    state.status_notice = None;
}

fn scene_default(state: &mut AppState) {
    apply_demo_scene(state, PaneSide::Left);
}

fn scene_right_active(state: &mut AppState) {
    apply_demo_scene(state, PaneSide::Right);
}

fn scene_error(state: &mut AppState) {
    apply_demo_scene(state, PaneSide::Right);
    let generation = state
        .right
        .begin_navigation(PathBuf::from("/Users/sim/Library/Protected"), None);
    state.apply_load_result(
        PaneSide::Right,
        generation,
        Err("Permission denied: /Users/sim/Library/Protected".to_owned()),
    );
}

fn fallback_state() -> AppState {
    AppState::new(fs::default_start_dir(), fs::home_dir(), None)
}

fn main() {
    rune::prewarm_gpu();
    rune::set_app_id("dev.zeropane.app");

    let spec = AppSpec::<AppState> {
        scenes: &[
            ("default", scene_default),
            ("right-active", scene_right_active),
            ("error", scene_error),
        ],
        ..AppSpec::new("zeropane", DEFAULT_WINDOW_SIZE, fallback_state, ui::view)
    };

    let base = App::new(spec)
        .color_scheme(ColorScheme::Dark)
        .frame_latency(1)
        .macos_window(MacWindowOptions::default())
        .on_key_capture(AppState::on_key_capture);

    let app = native_menu_items().into_iter().fold(base, App::menu_item);
    let handle = app.handle();
    let ready_handle = handle.clone();

    app.init(move || AppState::new(fs::default_start_dir(), fs::home_dir(), Some(handle)))
        .on_ready(move |_| {
            ready_handle.update(|state, tx| {
                state.start_initial_loads();
                tx.instant();
            });
        })
        .run();
}
