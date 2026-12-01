//! `MainWindowViewModel.RemapTimeAxis`: after the tempo map changes, parts and notes move so
//! they keep their place in time. Expression curves and phoneme timing are not remapped,
//! as in the original.

use openutau_core::util::time_axis::TimeAxis;
use openutau_doc::commands::{MoveNoteCommand, MovePartCommand, ResizeNoteCommand, ResizeVoicePartCommand};
use openutau_doc::{DocManager, UCommand};

fn remap_tick(tick: i32, old: &TimeAxis, new: &TimeAxis) -> i32 {
    new.ms_pos_to_tick_pos(old.tick_pos_to_ms_pos(tick as f64))
}

/// Runs the commands that move every part and note from `old` to the project's current axis.
pub fn remap_time_axis(doc: &mut DocManager, old: &TimeAxis) {
    let new = doc.project().time_axis.clone();
    let part_ids: Vec<_> = doc.project().parts.iter().map(|part| part.id()).collect();
    for part_id in part_ids {
        let Some(part) = doc.project().part(part_id).cloned() else {
            continue;
        };
        let old_start = part.position();
        let new_start = remap_tick(old_start, old, &new);
        if new_start != old_start {
            let command = MovePartCommand::new(doc.project(), part_id, new_start, part.track_no());
            doc.execute(Box::new(command));
        }
        let Some(voice) = part.as_voice() else {
            continue;
        };
        let old_duration = part.duration();
        let new_duration = remap_tick(old_start + voice.duration, old, &new) - new_start;
        if new_duration != old_duration {
            doc.execute(Box::new(ResizeVoicePartCommand::new(part_id, new_duration - old_duration, false)));
        }
        let mut note_commands: Vec<Box<dyn UCommand>> = Vec::new();
        for note in &voice.notes {
            let new_note_start = remap_tick(note.position + old_start, old, &new);
            let new_note_end = remap_tick(note.end() + old_start, old, &new);
            let delta_position = (new_note_start - new_start) - note.position;
            if delta_position != 0 {
                note_commands.push(Box::new(MoveNoteCommand::new(doc.project(), part_id, vec![note.id], delta_position, 0)));
            }
            let delta_duration = (new_note_end - new_note_start) - note.duration;
            if delta_duration != 0 {
                note_commands.push(Box::new(ResizeNoteCommand::new(doc.project(), part_id, vec![note.id], delta_duration)));
            }
        }
        for command in note_commands {
            doc.execute(command);
        }
    }
}
