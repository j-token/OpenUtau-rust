#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod custom_theme;
mod document;
mod file_dialog;
mod i18n;
mod icons;
mod logging;
mod part_pitch;
mod piano_roll_icons;
mod playback;
mod pointer_leave;
mod render_status;
mod smooth;
mod state;
mod theme;
mod tracks_edit;
mod views;
mod vlabeler;
mod wave;
mod window_layout;

use std::path::PathBuf;

use gpui::{px, size, App, AppContext, Application, WindowOptions};
use openutau_core::ustx::UProject;

use views::main_window::MainWindow;

/// Opens the project given on the command line, like the original.
fn initial_project() -> Option<UProject> {
    let path = std::env::args().nth(1)?;
    match document::read_project(&[PathBuf::from(&path)]) {
        Ok(project) => Some(project),
        Err(e) => {
            log::error!("Failed to open {path}: {e:#}");
            None
        }
    }
}

/// `SplashWindow.Start`: the singers, phonemizers and the command line project load off the UI
/// thread behind the splash, then the main window replaces it.
fn main() {
    logging::init();
    openutau_core::util::path_manager::PathManager::inst().copy_csharp_settings();
    logging::apply_preferences();
    Application::new().with_assets(icons::Assets).run(|cx: &mut App| {
        let path_manager = openutau_core::util::path_manager::PathManager::inst();
        openutau_core::util::note_presets::load(&path_manager.note_presets_file_path());
        let splash = views::splash::open(cx);
        cx.activate(true);
        let initialized = cx.background_executor().spawn(async {
            log::info!("Initializing OpenUtau.");
            document::register_phonemizers_and_singers();
            log::info!("Initialized OpenUtau.");
            initial_project()
        });
        cx.spawn(async move |cx| {
            let project = initialized.await;
            let _ = cx.update(|cx| {
                open_main_window(project, cx);
                if let Some(splash) = splash {
                    let _ = splash.update(cx, |_, window, _| window.remove_window());
                }
            });
        })
        .detach();
    });
}

fn open_main_window(project: Option<UProject>, cx: &mut App) {
    let options = WindowOptions {
        window_bounds: Some(MainWindow::initial_bounds(cx)),
        window_min_size: Some(size(px(300.0), px(200.0))),
        ..Default::default()
    };
    cx.open_window(options, |window, cx| {
        pointer_leave::end_hovers_when_pointer_leaves(window);
        cx.new(|cx| MainWindow::new(project, window, cx))
    })
        .expect("failed to open the main window");
}
