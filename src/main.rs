#![deny(unsafe_code)]

mod app;
mod archive;
mod branding;
mod dir_size;
mod editor;
mod finder;
mod fs;
mod location;
mod macos_app;
mod macos_clone;
mod macos_ql_thumb;
mod menu;
mod ops;
mod pane;
mod preview;
mod remote_ops;
#[cfg(any(test, feature = "devtools"))]
mod scenes;
mod ssh;
mod state_store;
mod terminal;
#[cfg(test)]
mod test_support;
mod theme;
mod ui;
mod watcher;
mod zip_extract;
mod zip_fs;
mod zip_index;

use std::time::Duration;

use rune::{App, AppSpec, ColorScheme, MacWindowOptions};

use crate::app::AppState;

const DEFAULT_WINDOW_SIZE: (f32, f32) = (1200.0, 760.0);
const QUIT_CLEANUP_TIMEOUT: Duration = Duration::from_secs(2);

#[cfg(feature = "devtools")]
fn is_headless_cli_run() -> bool {
    if rune::tooling::flags().is_empty() {
        return false;
    }
    has_headless_cli_flag(std::env::args().skip(1))
}

#[cfg(not(feature = "devtools"))]
const fn is_headless_cli_run() -> bool {
    false
}

#[cfg(any(test, feature = "devtools"))]
fn has_headless_cli_flag<I, S>(args: I) -> bool
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    args.into_iter()
        .take_while(|arg| arg.as_ref() != "--")
        .any(|arg| {
            let arg = arg.as_ref();
            let flag = arg.split_once('=').map_or(arg, |(f, _)| f);
            matches!(
                flag,
                "--snap"
                    | "--tree"
                    | "--script"
                    | "--scene"
                    | "--list-scenes"
                    | "--list-keys"
                    | "--help"
                    | "-h"
            )
        })
}

fn fallback_state() -> AppState {
    AppState::new(fs::default_start_dir(), fs::home_dir(), None)
}

fn main() {
    rune::prewarm_gpu();
    rune::set_app_id("dev.zeropane.app");
    let _ = branding::install_app_icon();

    let headless = is_headless_cli_run();
    let home_dir = fs::home_dir();
    let persistence_path = if headless {
        None
    } else {
        state_store::default_state_path(home_dir.as_deref())
    };
    let persisted = persistence_path
        .as_deref()
        .map(state_store::load_from_path)
        .unwrap_or_default();
    let initial_window_size = persisted.window_size.map_or(DEFAULT_WINDOW_SIZE, |(w, h)| {
        #[expect(
            clippy::cast_precision_loss,
            reason = "persisted window sizes are clamped to <= 4096 px, exact in f32"
        )]
        (w as f32, h as f32)
    });

    let spec = AppSpec::<AppState> {
        setup: Some(AppState::setup),
        poll: Some(AppState::poll),
        #[cfg(feature = "devtools")]
        scenes: scenes::SCENES,
        ..AppSpec::new("zeropane", initial_window_size, fallback_state, ui::view)
    };

    let mut app = App::new(spec)
        .color_scheme(ColorScheme::Dark)
        .frame_latency(1)
        .macos_window(MacWindowOptions::default())
        .standard_menus();

    if !headless {
        app = app.keep_running().release_gpu_when_closed();
    }

    for item in menu::build_native_menu_items(
        home_dir.as_deref(),
        &persisted.bookmarks,
        &persisted.terminal_app,
        persisted.editor_app.as_ref(),
    ) {
        app = app.menu_item(item);
    }

    let app = app
        .on_key_capture(AppState::on_key_capture)
        .on_modifiers(AppState::update_modifiers)
        .on_file_drag(AppState::handle_window_file_drag)
        .on_window_geometry(|state, geometry, _| state.record_window_geometry(geometry))
        .on_reopen(AppState::handle_window_reopen)
        .on_close(|state, _| {
            state.handle_window_close();
        })
        .on_quit(|state, _| {
            state.handle_app_quit();
        })
        .on_quit_cleanup(QUIT_CLEANUP_TIMEOUT, |state, cleanup, _| {
            state.handle_quit_cleanup(cleanup);
        });

    let handle = app.handle();
    let ready_handle = handle.clone();

    app.init(move || {
        AppState::from_persisted(
            fs::default_start_dir(),
            home_dir,
            Some(handle),
            persisted,
            persistence_path,
        )
    })
    .on_ready(move |_| {
        ready_handle.update(|state, tx| {
            state.start_initial_loads();
            tx.instant();
        });
    })
    .run();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn headless_cli_flags_match_known_devtools_flags() {
        assert!(has_headless_cli_flag(["--snap", "/tmp/out.png"]));
        assert!(has_headless_cli_flag(["--snap=/tmp/out.png"]));
        assert!(has_headless_cli_flag(["--tree", "/tmp/tree.json"]));
        assert!(has_headless_cli_flag(["--script", "test.rune"]));
        assert!(has_headless_cli_flag(["--scene", "default"]));
        assert!(has_headless_cli_flag(["--scene=default"]));
        assert!(has_headless_cli_flag(["--list-scenes"]));
        assert!(has_headless_cli_flag(["--list-keys"]));
        assert!(has_headless_cli_flag(["--help"]));
        assert!(has_headless_cli_flag(["-h"]));
    }

    #[test]
    fn headless_cli_flags_ignore_regular_args_and_post_separator_args() {
        assert!(!has_headless_cli_flag([] as [&str; 0]));
        assert!(!has_headless_cli_flag(["/Users/demo/Documents"]));
        assert!(!has_headless_cli_flag(["--unknown-flag"]));
        assert!(!has_headless_cli_flag(["--", "--help"]));
        assert!(!has_headless_cli_flag(["--", "--snap=/tmp/out.png"]));
    }

    #[cfg(not(feature = "devtools"))]
    #[test]
    fn headless_cli_run_is_always_false_without_devtools_feature() {
        assert!(!is_headless_cli_run());
    }
}
