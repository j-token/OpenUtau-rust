//! The piano roll's `PhonemeCanvas`: the phonemes of the open part and of the other parts on
//! its track, along the bottom of the notes canvas.

use gpui::Rgba;
use openutau_core::ustx::{NoteId, PartId, UPhoneme, UProject, UVoicePart};

use openutau_core::util::preferences;

use crate::theme::{line_height, Theme};
use crate::views::paint::{Layer, Rect};
use crate::views::piano_roll::NotesViewModel;

const PHONEME_CANVAS_HEIGHT: f64 = 60.0;
const ENVELOPE_TOP: f64 = 35.5;
const ENVELOPE_HEIGHT: f64 = 24.0;
pub const TEXT_SIZE: f32 = 12.0;
/// `ViewConstants.PianoRollTickWidthShowDetails`.
const TICK_WIDTH_SHOW_DETAILS: f64 = 64.0 / 480.0;
/// `NotesCanvas.OtherPartOpacity`.
const OTHER_PART_OPACITY: f32 = 0.6;

/// Measures text of the phoneme font: the text and whether it is bold.
pub type Measure<'a> = dyn Fn(&str, bool) -> f32 + 'a;

/// `HitTestAlias`: the index of the open part's phoneme whose text box is at a point relative to
/// the phoneme band.
pub fn hit_alias(vm: &NotesViewModel, project: &UProject, part: &UVoicePart, (x, y): (f64, f64), measure: &Measure) -> Option<usize> {
    let left_tick = vm.tick_offset - 480.0;
    let right_tick = left_tick + vm.viewport_ticks() + 480.0;
    let view = PartView::new(vm, project, part, 0, 1.0);
    view.aliases(left_tick, right_tick, measure).into_iter().enumerate().find_map(|(index, alias)| {
        let alias = alias?;
        let (top, left) = (alias.y + 1.5, alias.x - 2.0);
        (left <= x && x < left + alias.width && top <= y && y < top + alias.height).then_some(index)
    })
}

/// The part of a phoneme `HitTestPhoneme` found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PhonemeHandle {
    Preutter,
    AttackTime,
    ReleaseTime,
    /// The handle of the next phoneme's overlap, drawn at this phoneme's end.
    Overlap,
    Position,
    /// The phoneme's span, away from its handles.
    Body,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PhonemeHit {
    /// The phoneme's position in the part's phonemes.
    pub index: usize,
    pub handle: PhonemeHandle,
}

/// `HitTestPhoneme`, at a point relative to the phoneme band.
pub fn hit_phoneme(vm: &NotesViewModel, project: &UProject, part: &UVoicePart, (x, y): (f64, f64)) -> Option<PhonemeHit> {
    let left_tick = vm.tick_offset - 480.0;
    let right_tick = left_tick + vm.viewport_ticks() + 480.0;
    let view = PartView::new(vm, project, part, 0, 1.0);
    let editable = |phoneme: &UPhoneme| {
        phoneme.parent.and_then(|index| part.notes.get(index)).is_some_and(|note| !note.error && !note.overlap_error)
    };
    let in_view = |phoneme: &UPhoneme| {
        let left_bound = (project.time_axis.ms_pos_to_tick_pos(phoneme.position_ms - phoneme.preutter) - part.position) as f64;
        let right_bound = phoneme.end() as f64;
        left_bound < right_tick && right_bound > left_tick && editable(phoneme)
    };
    let within = |(px, py): (f64, f64)| (px - x).abs() < 3.0 && (py - y).abs() < 3.0;
    let handle_point = |phoneme: &UPhoneme, data: usize, lift: f64| {
        let (ms, value) = phoneme.envelope.data[data];
        (view.x_at_ms(phoneme.position_ms + ms as f64), PHONEME_CANVAS_HEIGHT - value as f64 * 0.24 - lift)
    };
    let hit = |index: usize, handle: PhonemeHandle| Some(PhonemeHit { index, handle });

    if supports_envelope(project, part) {
        for (index, phoneme) in part.phonemes.iter().enumerate().filter(|(_, p)| in_view(p)) {
            if within(handle_point(phoneme, 0, 1.0)) {
                return hit(index, PhonemeHandle::Preutter);
            }
            if within(handle_point(phoneme, 1, 0.0)) {
                return hit(index, PhonemeHandle::AttackTime);
            }
            if within(handle_point(phoneme, 3, 0.0)) {
                return hit(index, PhonemeHandle::ReleaseTime);
            }
            let next_is_adjacent = phoneme.next.and_then(|next| part.phonemes.get(next)).is_some_and(|next| next.position == phoneme.end());
            if next_is_adjacent && within(handle_point(phoneme, 4, 1.0)) {
                return hit(index, PhonemeHandle::Overlap);
            }
        }
    }
    for (index, phoneme) in part.phonemes.iter().enumerate().filter(|(_, p)| in_view(p)) {
        if (view.x(phoneme.position as f64) - x).abs() < 3.0 {
            return hit(index, PhonemeHandle::Position);
        }
    }
    for (index, phoneme) in part.phonemes.iter().enumerate().filter(|(_, p)| editable(p)) {
        let left = view.x_at_ms(phoneme.position_ms - phoneme.preutter + phoneme.overlap / 2.0);
        let right = view.x_at_ms(phoneme.end_ms - phoneme.tail_intrude + phoneme.tail_overlap / 2.0);
        if left <= x && x <= right && y >= 36.0 {
            return hit(index, PhonemeHandle::Body);
        }
    }
    None
}

/// `HitTestOtherPartPhoneme`: the other part of the track whose phonemes are at a point
/// relative to the phoneme band, or the one under it where the open part is not.
pub fn hit_other_part_phoneme(vm: &NotesViewModel, project: &UProject, part: &UVoicePart, point: (f64, f64)) -> Option<PartId> {
    if hit_phoneme(vm, project, part, point).is_some() {
        return None;
    }
    let tick = crate::views::note_edit::point_to_tick(vm, point.0) + part.position;
    // Parts later in the project are drawn on top in the parts panel, so they come first.
    let others: Vec<&UVoicePart> =
        project.parts.iter().rev().filter_map(|p| p.as_voice()).filter(|p| p.track_no == part.track_no && p.id != part.id).collect();
    let phonemes_hit = others.iter().find(|other| {
        other.phonemes.iter().any(|phoneme| other.position + phoneme.position <= tick && tick <= other.position + phoneme.end())
    });
    if let Some(other) = phonemes_hit {
        return Some(other.id);
    }
    if part.position <= tick && tick < part.end() {
        return None;
    }
    others.iter().find(|other| other.position <= tick && tick < other.end()).map(|other| other.id)
}

fn supports_envelope(project: &UProject, part: &UVoicePart) -> bool {
    project
        .tracks
        .get(part.track_no)
        .and_then(openutau_render::renderers::renderer_for)
        .is_none_or(|renderer| renderer.supports_phoneme_envelope())
}

/// `PhonemeCanvas.Render`, into `area`, the 60 px band at the bottom of the notes canvas.
/// `mouseover` is the open part's phoneme under the pointer.
#[allow(clippy::too_many_arguments)]
pub fn paint_phonemes(
    layer: &mut Layer,
    vm: &NotesViewModel,
    project: &UProject,
    part: &UVoicePart,
    selection: &[NoteId],
    mouseover: Option<usize>,
    theme: &Theme,
    area: Rect,
    measure: &Measure,
) {
    layer.rect(area, theme.background_semi);
    let left_tick = vm.tick_offset - 480.0;
    let right_tick = vm.tick_offset + area.w as f64 / vm.tick_width + 480.0;
    for other in project.parts.iter().filter_map(|p| p.as_voice()) {
        if other.track_no != part.track_no || other.id == part.id {
            continue;
        }
        let offset = other.position - part.position;
        if (other.duration + offset) as f64 <= left_tick || right_tick <= offset as f64 {
            continue;
        }
        let view = PartView::new(vm, project, other, offset, OTHER_PART_OPACITY);
        view.paint(layer, selection, None, theme, area, (left_tick - offset as f64, right_tick - offset as f64), measure);
    }
    let view = PartView::new(vm, project, part, 0, 1.0);
    view.paint(layer, selection, mouseover, theme, area, (left_tick, right_tick), measure);
}

/// One part's phonemes, `offset` ticks after the open part, at an opacity.
struct PartView<'a> {
    vm: &'a NotesViewModel,
    project: &'a UProject,
    part: &'a UVoicePart,
    offset: i32,
    opacity: f32,
    /// The DiffSinger language code `DiffSingerLangCodeHide` takes off the aliases.
    hidden_lang_code: Option<&'static str>,
}

impl<'a> PartView<'a> {
    fn new(vm: &'a NotesViewModel, project: &'a UProject, part: &'a UVoicePart, offset: i32, opacity: f32) -> Self {
        let hidden_lang_code = preferences::get()
            .diff_singer_lang_code_hide
            .then(|| project.tracks.get(part.track_no))
            .flatten()
            .and_then(|track| openutau_diffsinger::phonemizer::lang_code(&track.phonemizer_id));
        PartView { vm, project, part, offset, opacity, hidden_lang_code }
    }

    fn alias_text<'p>(&self, phoneme: &'p UPhoneme) -> &'p str {
        let text = if phoneme.phoneme_mapped.is_empty() { &phoneme.phoneme } else { &phoneme.phoneme_mapped };
        self.hidden_lang_code.and_then(|code| text.strip_prefix(code)?.strip_prefix('/')).unwrap_or(text)
    }

    /// The x of a tick of this part, relative to the canvas.
    fn x(&self, tick: f64) -> f64 {
        self.vm.tick_tone_to_point(tick + self.offset as f64, 0.0).0
    }

    /// The x of a song time in ms.
    fn x_at_ms(&self, ms: f64) -> f64 {
        self.x((self.project.time_axis.ms_pos_to_tick_pos(ms) - self.part.position) as f64)
    }

    fn color(&self, color: Rgba) -> Rgba {
        Rgba { a: color.a * self.opacity, ..color }
    }

    fn visible(&self, phoneme: &UPhoneme, (left_tick, right_tick): (f64, f64)) -> bool {
        let part = self.part;
        let parent = phoneme.parent.and_then(|index| part.notes.get(index));
        let left_bound = (self.project.time_axis.ms_pos_to_tick_pos(phoneme.position_ms - phoneme.preutter) - part.position) as f64;
        let right_bound = phoneme.end() as f64;
        left_bound <= right_tick && right_bound >= left_tick && !parent.is_some_and(|note| note.overlap_error)
    }

    /// The text box of each phoneme, `None` where none is drawn. The rows alternate along the
    /// boxes that are drawn, so drawing and hit testing go through this one pass.
    fn aliases(&self, left_tick: f64, right_tick: f64, measure: &Measure) -> Vec<Option<Alias>> {
        let mut raise_text = false;
        let mut last_text_end_x = f64::NEG_INFINITY;
        self.part
            .phonemes
            .iter()
            .map(|phoneme| {
                if !self.visible(phoneme, (left_tick, right_tick)) || self.vm.tick_width <= TICK_WIDTH_SHOW_DETAILS {
                    return None;
                }
                let text = self.alias_text(phoneme);
                if text.is_empty() {
                    return None;
                }
                let bold = phoneme.phoneme != phoneme.raw_phoneme;
                Some(alias_position(self.x(phoneme.position as f64), measure(text, bold), &mut last_text_end_x, &mut raise_text))
            })
            .collect()
    }

    #[allow(clippy::too_many_arguments)]
    fn paint(
        &self,
        layer: &mut Layer,
        selection: &[NoteId],
        mouseover: Option<usize>,
        theme: &Theme,
        area: Rect,
        ticks: (f64, f64),
        measure: &Measure,
    ) {
        let part = self.part;
        let supports_envelope = supports_envelope(self.project, part);
        let (ox, oy) = (area.x as f64, area.y as f64);
        let aliases = self.aliases(ticks.0, ticks.1, measure);
        for (index, (phoneme, alias)) in part.phonemes.iter().zip(aliases).enumerate() {
            if !self.visible(phoneme, ticks) {
                continue;
            }
            let parent = phoneme.parent.and_then(|index| part.notes.get(index));
            let selected = parent.is_some_and(|note| selection.contains(&note.id));
            let pen = self.color(if selected { theme.accent2 } else { theme.accent1 });
            let brush = self.color(if selected { theme.accent2_semi } else { theme.accent1_semi });
            let x = self.x(phoneme.position as f64).round() + 0.5;
            if !phoneme.error {
                if supports_envelope {
                    self.envelope(layer, phoneme, theme, (ox, oy), pen, brush);
                } else {
                    let right = self.x(phoneme.end() as f64).round() + 0.5;
                    let rect = Rect::new((ox + x - 0.5) as f32, (oy + ENVELOPE_TOP - 0.5) as f32, (right - x + 1.0) as f32, (ENVELOPE_HEIGHT + 2.0) as f32);
                    layer.bordered(rect, brush, 0.0, 1.0, pen);
                }
            }

            let position_width = if phoneme.raw_position != phoneme.position { 3.0 } else { 1.0 };
            let rect = Rect::new((ox + x - position_width / 2.0) as f32, (oy + ENVELOPE_TOP) as f32, position_width as f32, ENVELOPE_HEIGHT as f32);
            layer.rect(rect, self.color(theme.accent2));

            let Some(alias) = alias else {
                continue;
            };
            let text = self.alias_text(phoneme);
            let bold = phoneme.phoneme != phoneme.raw_phoneme;
            // `AccentPen1Thickness2` under the pointer, else `ErrorPen` or `NeutralAccentPenSemi`.
            let (border, thickness) = if mouseover == Some(index) {
                (theme.accent1, 2.0)
            } else if phoneme.error {
                (gpui::rgb(0xFF0000), 1.0)
            } else {
                (theme.neutral_accent_semi, 1.0)
            };
            let box_rect = Rect::new((ox + alias.x) as f32, (oy + alias.y + 1.5) as f32, alias.width as f32, alias.height as f32);
            layer.bordered(box_rect, self.color(theme.background), 4.0, thickness, self.color(border));
            let (text_x, text_y) = ((ox + alias.x + 2.0) as f32, (oy + alias.y) as f32);
            if bold {
                layer.bold_text(text_x, text_y, text.to_string(), TEXT_SIZE, self.color(theme.foreground));
            } else {
                layer.text(text_x, text_y, text.to_string(), TEXT_SIZE, self.color(theme.foreground));
            }
        }
    }

    /// The filled envelope and its handles: preutter, attack, release and the next phoneme's
    /// overlap, filled where they were moved.
    fn envelope(&self, layer: &mut Layer, phoneme: &UPhoneme, theme: &Theme, (ox, oy): (f64, f64), pen: Rgba, brush: Rgba) {
        let points: Vec<(f64, f64)> = phoneme
            .envelope
            .data
            .iter()
            .map(|&(ms, value)| (self.x_at_ms(phoneme.position_ms + ms as f64), ENVELOPE_TOP + (1.0 - value as f64 / 100.0) * ENVELOPE_HEIGHT))
            .collect();
        let canvas = |&(x, y): &(f64, f64)| ((ox + x) as f32, (oy + y) as f32);
        layer.ops.push(crate::views::paint::DrawOp::Polygon { points: points.iter().map(canvas).collect(), color: brush });
        let mut outline: Vec<(f32, f32)> = points.iter().map(canvas).collect();
        outline.push(outline[0]);
        layer.polyline(outline, 1.0, pen);

        let background = self.color(theme.background);
        let handle = |layer: &mut Layer, (x, y): (f64, f64), moved: bool| {
            let rect = Rect::new((ox + x - 2.5) as f32, (oy + y - 2.5) as f32, 5.0, 5.0);
            layer.bordered(rect, if moved { pen } else { background }, 2.5, 1.0, pen);
        };
        handle(layer, (points[0].0, points[0].1 - 1.0), phoneme.preutter_delta.is_some());
        handle(layer, points[1], phoneme.attack_time_delta.is_some());
        handle(layer, points[3], phoneme.release_time_delta.is_some());
        if let Some(next) = phoneme.next.and_then(|index| self.part.phonemes.get(index)).filter(|next| next.adjacent) {
            handle(layer, (points[4].0, points[4].1 - 1.0), next.overlap_delta.is_some());
        }
    }
}

/// Where `PhonemeUIRender.AliasPosition` puts a phoneme's text box.
#[derive(Debug, PartialEq)]
struct Alias {
    x: f64,
    y: f64,
    width: f64,
    height: f64,
}

/// A text box starting before the previous one ends alternates between the upper and the lower
/// row.
fn alias_position(x: f64, text_width: f32, last_text_end_x: &mut f64, raise_text: &mut bool) -> Alias {
    *raise_text = x < *last_text_end_x && !*raise_text;
    let y = if *raise_text { 2.0 } else { 18.0 };
    let width = text_width as f64 + 4.0;
    *last_text_end_x = x + width;
    Alias { x, y, width, height: line_height(TEXT_SIZE) as f64 - 2.0 }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overlapping_aliases_alternate_rows_and_a_clear_one_drops_back_down() {
        let (mut last_end, mut raise) = (f64::NEG_INFINITY, false);

        let first = alias_position(0.0, 20.0, &mut last_end, &mut raise);
        let second = alias_position(10.0, 20.0, &mut last_end, &mut raise);
        let third = alias_position(20.0, 20.0, &mut last_end, &mut raise);
        let fourth = alias_position(100.0, 20.0, &mut last_end, &mut raise);

        assert_eq!((first.y, second.y, third.y, fourth.y), (18.0, 2.0, 18.0, 18.0));
    }
}
