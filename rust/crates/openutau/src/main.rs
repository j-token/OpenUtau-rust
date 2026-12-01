mod document;
mod file_dialog;
mod i18n;
mod icons;
mod piano_roll_icons;
mod playback;
mod render_status;
mod smooth;
mod state;
mod theme;
mod tracks_edit;
mod views;
mod wave;

use std::path::Path;

use gpui::{px, size, App, AppContext, Application, WindowOptions};
use openutau_core::ustx::UProject;

use views::main_window::MainWindow;

/// Opens the project given on the command line, like the original.
fn initial_project() -> Option<UProject> {
    let path = std::env::args().nth(1)?;
    match document::read_project(Path::new(&path)) {
        Ok(project) => Some(project),
        Err(e) => {
            log::error!("Failed to open {path}: {e:#}");
            None
        }
    }
}

fn main() {
    Application::new().with_assets(icons::Assets).run(|cx: &mut App| {
        let project = initial_project();
        let options = WindowOptions {
            window_bounds: Some(MainWindow::initial_bounds(cx)),
            window_min_size: Some(size(px(300.0), px(200.0))),
            ..Default::default()
        };
        cx.open_window(options, |window, cx| cx.new(|cx| MainWindow::new(project, window, cx)))
            .expect("failed to open the main window");
        cx.activate(true);
    });
}
