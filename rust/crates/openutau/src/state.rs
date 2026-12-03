//! View models of the main window: the parts of `MainWindowViewModel`, `TracksViewModel`
//! and `PlaybackViewModel` that read the document.

use openutau_core::ustx::{PartId, UPart, UProject};
use openutau_core::util::music_math;
use openutau_doc::DocManager;

use crate::document::{has_range_selection, project_saved};

pub mod view_constants {
    pub const TICK_WIDTH_MAX: f64 = 256.0 / 480.0;
    pub const TICK_WIDTH_MIN: f64 = 4.0 / 480.0;
    pub const TICK_WIDTH_DEFAULT: f64 = 24.0 / 480.0;
    pub const MIN_TICKLINE_WIDTH: f64 = 12.0;
    pub const TRACK_HEIGHT_MAX: f64 = 144.0;
    pub const TRACK_HEIGHT_MIN: f64 = 44.0;
    pub const TRACK_HEIGHT_DEFAULT: f64 = 104.0;
    pub const TRACK_HEIGHT_DELTA: f64 = 20.0;
    pub const PIANO_ROLL_MIN_TICKLINE_WIDTH: f64 = 12.0;
    pub const RESIZE_MARGIN: f64 = 8.0;
}
use view_constants as vc;

pub fn app_version() -> String {
    let mut parts = env!("CARGO_PKG_VERSION").split('.').collect::<Vec<_>>();
    parts.resize(4, "0");
    format!("OpenUtau v{}", parts.join("."))
}

/// `MainWindowViewModel.Title`.
pub fn window_title(doc: &DocManager) -> String {
    if !project_saved(doc) {
        return app_version();
    }
    let modified = if doc.changes_saved() { "" } else { "*" };
    format!("{modified}{} [{}]", app_version(), doc.project().file_path)
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Size {
    pub width: f64,
    pub height: f64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Point {
    pub x: f64,
    pub y: f64,
}

impl Point {
    pub fn new(x: f64, y: f64) -> Self {
        Point { x, y }
    }
}

pub struct TracksViewModel {
    pub bounds: Size,
    pub tick_width: f64,
    pub track_height: f64,
    pub tick_offset: f64,
    pub track_offset: f64,
    pub snap_div: i32,
    pub snap_unit: i32,
    pub play_pos_x: f64,
    pub play_pos_highlight_x: f64,
    pub play_pos_highlight_width: f64,
    pub play_pos_waiting_rendering: bool,
    pub selected_parts: Vec<PartId>,
    temp_selected_parts: Vec<PartId>,
    pub selected_tracks: Vec<usize>,
}

impl TracksViewModel {
    pub fn new(doc: &DocManager) -> Self {
        let mut vm = TracksViewModel {
            bounds: Size::default(),
            tick_width: 0.0,
            track_height: vc::TRACK_HEIGHT_DEFAULT,
            tick_offset: 0.0,
            track_offset: 0.0,
            snap_div: 4,
            snap_unit: 480,
            play_pos_x: 0.0,
            play_pos_highlight_x: 0.0,
            play_pos_highlight_width: 0.0,
            play_pos_waiting_rendering: false,
            selected_parts: Vec::new(),
            temp_selected_parts: Vec::new(),
            selected_tracks: Vec::new(),
        };
        vm.set_tick_width(doc, vc::TICK_WIDTH_DEFAULT);
        vm
    }

    pub fn tick_count(&self, project: &UProject) -> i32 {
        project.time_axis.bar_beat_to_tick_pos(32, 0).max(project.end_tick() + 23040)
    }

    pub fn track_count(&self, project: &UProject) -> usize {
        20.max(project.tracks.len() + 1)
    }

    pub fn viewport_ticks(&self) -> f64 {
        self.bounds.width / self.tick_width
    }

    pub fn viewport_tracks(&self) -> f64 {
        self.bounds.height / self.track_height
    }

    pub fn small_change_x(&self) -> f64 {
        self.viewport_ticks() / 8.0
    }

    pub fn small_change_y(&self) -> f64 {
        self.viewport_tracks() / 8.0
    }

    pub fn h_scroll_bar_max(&self, project: &UProject) -> f64 {
        (self.tick_count(project) as f64 - self.viewport_ticks()).max(0.0)
    }

    pub fn v_scroll_bar_max(&self, project: &UProject) -> f64 {
        (self.track_count(project) as f64 - self.viewport_tracks()).max(0.0)
    }

    /// The parts canvas was laid out: Avalonia's `Bounds` binding, which re-zooms by 0.
    pub fn set_bounds(&mut self, doc: &DocManager, bounds: Size) {
        if self.bounds == bounds {
            return;
        }
        self.bounds = bounds;
        self.on_x_zoomed(doc, Point::default(), 0.0);
        self.on_y_zoomed(doc, 0.0);
    }

    fn set_tick_width(&mut self, doc: &DocManager, tick_width: f64) {
        if self.tick_width == tick_width {
            return;
        }
        self.tick_width = tick_width;
        self.update_snap_div(doc.project());
        self.set_play_pos(doc, doc.play_pos_tick, false);
    }

    pub fn set_tick_offset(&mut self, doc: &DocManager, tick_offset: f64) {
        if self.tick_offset == tick_offset {
            return;
        }
        self.tick_offset = tick_offset;
        self.set_play_pos(doc, doc.play_pos_tick, false);
    }

    pub fn set_track_offset(&mut self, track_offset: f64) {
        self.track_offset = track_offset;
    }

    fn update_snap_div(&mut self, project: &UProject) {
        let (_, div) = music_math::get_snap_unit(
            project.resolution(),
            vc::PIANO_ROLL_MIN_TICKLINE_WIDTH / self.tick_width,
            false,
        );
        self.snap_div = div;
        let mut snap_unit = project.resolution() * 4 / self.snap_div;
        while snap_unit as f64 * self.tick_width < vc::MIN_TICKLINE_WIDTH {
            snap_unit *= 2;
        }
        self.snap_unit = snap_unit;
    }

    /// `position` is the zoom anchor as a fraction of the view size.
    pub fn on_x_zoomed(&mut self, doc: &DocManager, position: Point, delta: f64) {
        let recenter = !(self.tick_offset == 0.0 && position.x < 0.1);
        let center = self.tick_offset + position.x * self.viewport_ticks();
        let tick_width = (self.tick_width * (1.0 + delta * 2.0)).clamp(vc::TICK_WIDTH_MIN, vc::TICK_WIDTH_MAX);
        let tick_width = tick_width.max(self.bounds.width / self.tick_count(doc.project()) as f64);
        self.set_tick_width(doc, tick_width);
        let tick_offset = if recenter {
            center - position.x * self.viewport_ticks()
        } else {
            self.tick_offset
        };
        let max = self.h_scroll_bar_max(doc.project());
        self.set_tick_offset(doc, clamp(tick_offset, 0.0, max));
    }

    pub fn on_y_zoomed(&mut self, doc: &DocManager, delta: f64) {
        let sign = if delta > 0.0 {
            1.0
        } else if delta < 0.0 {
            -1.0
        } else {
            0.0
        };
        self.set_track_height(doc, self.track_height + sign * vc::TRACK_HEIGHT_DELTA);
    }

    pub fn set_track_height(&mut self, doc: &DocManager, track_height: f64) {
        let track_height = track_height.clamp(vc::TRACK_HEIGHT_MIN, vc::TRACK_HEIGHT_MAX);
        let track_height = track_height.max(self.track_count(doc.project()) as f64);
        self.track_height = track_height;
        let max = self.v_scroll_bar_max(doc.project());
        self.track_offset = clamp(self.track_offset, 0.0, max);
    }

    pub fn point_to_tick(&self, point: Point) -> i32 {
        (point.x / self.tick_width + self.tick_offset) as i32
    }

    pub fn point_to_track_no(&self, point: Point) -> i32 {
        (point.y / self.track_height + self.track_offset) as i32
    }

    pub fn tick_track_to_point(&self, tick: i32, track_no: i32) -> Point {
        Point::new(
            (tick as f64 - self.tick_offset) * self.tick_width,
            (track_no as f64 - self.track_offset) * self.track_height,
        )
    }

    pub fn tick_to_line_tick(&self, project: &UProject, tick: i32) -> (i32, i32) {
        if tick < 0 || self.snap_unit <= 0 {
            return (0, 0);
        }
        let min_line_tick = vc::MIN_TICKLINE_WIDTH / self.tick_width;
        let time_axis = &project.time_axis;
        let time_sig = time_axis.time_signature_at_tick(tick);
        let (bar, _, _) = time_axis.tick_pos_to_bar_beat(tick);
        let bar_tick = time_axis.bar_beat_to_tick_pos(bar, 0);
        let next_bar_tick = time_axis.bar_beat_to_tick_pos(bar + 1, 0);
        let ticks_per_beat = project.resolution() * 4 * time_sig.beat_per_bar / time_sig.beat_unit;
        let ticks_per_line = ticks_per_line(ticks_per_beat, self.snap_unit, min_line_tick, next_bar_tick - bar_tick);
        let left = bar_tick + (tick - bar_tick) / ticks_per_line * ticks_per_line;
        (left, left + ticks_per_line)
    }

    pub fn point_to_line_tick(&self, project: &UProject, point: Point) -> (i32, i32) {
        self.tick_to_line_tick(project, self.point_to_tick(point))
    }

    pub fn set_play_pos(&mut self, doc: &DocManager, tick: i32, waiting_rendering: bool) {
        self.play_pos_waiting_rendering = waiting_rendering;
        if waiting_rendering {
            return;
        }
        self.play_pos_x = self.tick_track_to_point(tick, 0).x;
        self.update_highlight(doc);
    }

    pub fn update_highlight(&mut self, doc: &DocManager) {
        let (left, right) = if has_range_selection(doc) {
            (doc.range_start_tick, doc.range_end_tick)
        } else {
            let tick = (self.play_pos_x / self.tick_width + self.tick_offset) as i32;
            self.tick_to_line_tick(doc.project(), tick)
        };
        self.play_pos_highlight_x = self.tick_track_to_point(left, 0).x;
        self.play_pos_highlight_width = (right - left) as f64 * self.tick_width;
    }

    pub fn is_part_selected(&self, id: PartId) -> bool {
        self.selected_parts.contains(&id) || self.temp_selected_parts.contains(&id)
    }

    pub fn deselect_parts(&mut self) {
        self.selected_parts.clear();
        self.temp_selected_parts.clear();
    }

    pub fn select_part(&mut self, id: PartId) {
        self.temp_selected_parts.clear();
        self.selected_parts.push(id);
    }

    pub fn select_all_parts(&mut self, project: &UProject) {
        self.deselect_parts();
        self.selected_parts.extend(project.parts.iter().map(UPart::id));
    }

    pub fn temp_select_parts(&mut self, project: &UProject, x0: i32, x1: i32, y0: i32, y1: i32) {
        self.temp_selected_parts = project
            .parts
            .iter()
            .filter(|part| {
                let track_no = part.track_no() as i32;
                part.end() > x0 && part.position() < x1 && track_no >= y0 && track_no < y1
            })
            .map(UPart::id)
            .collect();
    }

    pub fn commit_temp_select_parts(&mut self) {
        for id in self.temp_selected_parts.drain(..) {
            if !self.selected_parts.contains(&id) {
                self.selected_parts.push(id);
            }
        }
    }

    pub fn select_track(&mut self, track_no: usize) {
        if self.selected_tracks == [track_no] {
            return;
        }
        self.selected_tracks = vec![track_no];
    }

    pub fn toggle_select_track(&mut self, track_no: usize) {
        if let Some(i) = self.selected_tracks.iter().position(|&t| t == track_no) {
            self.selected_tracks.remove(i);
        } else {
            self.selected_tracks.push(track_no);
        }
    }

    pub fn select_tracks_until(&mut self, project: &UProject, track_no: usize) {
        let Some(&first) = self.selected_tracks.iter().min() else {
            self.select_track(track_no);
            return;
        };
        let (start, end) = if first > track_no { (track_no, first) } else { (first, track_no) };
        self.selected_tracks = (0..project.tracks.len()).filter(|t| (start..=end).contains(t)).collect();
    }
}

/// The spacing of tick lines inside a bar, shared by `TickBackground` and `TickToLineTick`.
pub fn ticks_per_line(ticks_per_beat: i32, snap_unit: i32, min_line_tick: f64, ticks_per_bar: i32) -> i32 {
    if ticks_per_beat < snap_unit {
        ticks_per_beat
    } else if ticks_per_beat % snap_unit != 0 {
        if ticks_per_beat as f64 > min_line_tick {
            ticks_per_beat
        } else {
            ticks_per_bar
        }
    } else {
        snap_unit
    }
}

/// `Math.Clamp`, which returns `min` when `max < min` instead of panicking.
pub fn clamp(value: f64, min: f64, max: f64) -> f64 {
    if max < min {
        return min;
    }
    value.max(min).min(max)
}

pub struct PlaybackState {
    pub is_playing: bool,
    pub loop_playback: bool,
    pub metronome: bool,
}

impl PlaybackState {
    pub fn show_play_pos_highlight(&self, doc: &DocManager) -> bool {
        !self.is_playing || has_range_selection(doc)
    }
}

/// `PlaybackViewModel.PlayPosTime` as `mm\:ss\.fff`.
pub fn play_pos_time_text(doc: &DocManager) -> String {
    let ms = doc.project().time_axis.tick_pos_to_ms_pos(doc.play_pos_tick as f64) as i64;
    let minutes = (ms / 60_000) % 60;
    let seconds = (ms / 1000) % 60;
    format!("{minutes:02}:{seconds:02}.{:03}", ms % 1000)
}

/// `{0:#0.00}` of a BPM.
pub fn bpm_text(bpm: f64) -> String {
    format!("{bpm:.2}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::document::TrackMixCommand;
    use openutau_core::format::ustx;

    fn doc() -> DocManager {
        let mut doc = DocManager::new();
        doc.load_project(ustx::create());
        doc
    }

    #[test]
    fn default_zoom_draws_eighth_lines_12_pixels_apart() {
        let doc = doc();
        let mut vm = TracksViewModel::new(&doc);

        vm.set_bounds(&doc, Size { width: 876.0, height: 576.0 });

        assert_eq!(vm.tick_width, 24.0 / 480.0);
        assert_eq!(vm.snap_unit, 240);
        assert_eq!(vm.track_height, 104.0);
    }

    #[test]
    fn zooming_in_is_limited_to_the_maximum_tick_width() {
        let doc = doc();
        let mut vm = TracksViewModel::new(&doc);
        vm.set_bounds(&doc, Size { width: 876.0, height: 576.0 });

        for _ in 0..50 {
            vm.on_x_zoomed(&doc, Point::new(0.5, 0.0), 0.1);
        }

        assert_eq!(vm.tick_width, 256.0 / 480.0);
    }

    #[test]
    fn track_height_steps_by_twenty_within_limits() {
        let doc = doc();
        let mut vm = TracksViewModel::new(&doc);
        vm.set_bounds(&doc, Size { width: 876.0, height: 576.0 });

        vm.on_y_zoomed(&doc, 1.0);
        vm.on_y_zoomed(&doc, 1.0);

        assert_eq!(vm.track_height, 144.0);
    }

    #[test]
    fn unsaved_project_title_is_the_version_only() {
        let doc = doc();

        assert_eq!(window_title(&doc), app_version());
    }

    #[test]
    fn modified_saved_project_title_has_a_star_and_the_path() {
        let mut doc = doc();
        doc.project_mut().file_path = "C:\\a.ustx".into();
        doc.project_mut().saved = true;
        doc.start_undo_group(None, false);
        let mute = TrackMixCommand::toggle_mute(doc.project(), 0);
        doc.execute(Box::new(mute));
        doc.end_undo_group();

        assert_eq!(window_title(&doc), format!("*{} [C:\\a.ustx]", app_version()));
    }

    #[test]
    fn play_pos_time_is_minutes_seconds_millis() {
        let mut doc = doc();
        doc.play_pos_tick = 480 * 2 * 61;

        assert_eq!(play_pos_time_text(&doc), "01:01.000");
    }
}
