use std::sync::Arc;

use crate::ustx::{UTempo, UTimeSignature};

const DEFAULT_BPM: f64 = 120.0;
const DEFAULT_BEAT_PER_BAR: i32 = 4;
const DEFAULT_BEAT_UNIT: i32 = 4;

#[derive(Clone, Debug)]
struct TimeSigSegment {
    bar_pos: i32,
    bar_end: i32,
    tick_pos: i32,
    tick_end: i32,
    beat_per_bar: i32,
    beat_unit: i32,
    ticks_per_bar: i32,
    ticks_per_beat: i32,
}

#[derive(Clone, Debug)]
struct TempoSegment {
    tick_pos: i32,
    tick_end: i32,
    bpm: f64,
    beat_per_bar: i32,
    beat_unit: i32,
    ms_pos: f64,
    ms_end: f64,
    ms_per_tick: f64,
    ticks_per_ms: f64,
}

impl TempoSegment {
    fn ticks(&self) -> i32 {
        self.tick_end.wrapping_sub(self.tick_pos)
    }
}

/// Converts between ticks, milliseconds and bar/beat positions.
/// Segments are immutable after a build, so clones share them.
#[derive(Clone, Debug)]
pub struct TimeAxis {
    time_sig_segments: Arc<Vec<TimeSigSegment>>,
    tempo_segments: Arc<Vec<TempoSegment>>,
    pub timestamp: i64,
}

impl Default for TimeAxis {
    fn default() -> Self {
        let mut axis = TimeAxis {
            time_sig_segments: Arc::new(Vec::new()),
            tempo_segments: Arc::new(Vec::new()),
            timestamp: 0,
        };
        axis.build_segments(480, &[UTimeSignature::new(0, 4, 4)], &[UTempo::new(0, 120.0)]);
        axis
    }
}

fn is_valid_bpm(bpm: f64) -> bool {
    bpm.is_finite() && bpm > 0.0
}

impl TimeAxis {
    pub fn build_segments(&mut self, resolution: i32, time_signatures: &[UTimeSignature], tempos: &[UTempo]) {
        self.timestamp = crate::util::now_file_time_utc();
        let mut sig_segments: Vec<TimeSigSegment> = Vec::with_capacity(time_signatures.len().max(1));
        for (i, timesig) in time_signatures.iter().enumerate() {
            let pos_tick = match sig_segments.last() {
                Some(last) if i > 0 => {
                    let last_bar_pos = time_signatures[i - 1].bar_position;
                    last.tick_pos + last.ticks_per_bar * (timesig.bar_position - last_bar_pos)
                }
                _ => 0,
            };
            let beat_per_bar = if timesig.beat_per_bar > 0 { timesig.beat_per_bar } else { DEFAULT_BEAT_PER_BAR };
            let beat_unit = if timesig.beat_unit > 0 { timesig.beat_unit } else { DEFAULT_BEAT_UNIT };
            sig_segments.push(TimeSigSegment {
                bar_pos: timesig.bar_position,
                bar_end: i32::MAX,
                tick_pos: pos_tick,
                tick_end: i32::MAX,
                beat_per_bar,
                beat_unit,
                ticks_per_bar: resolution * 4 * beat_per_bar / beat_unit,
                ticks_per_beat: resolution * 4 / beat_unit,
            });
        }
        if sig_segments.is_empty() {
            sig_segments.push(TimeSigSegment {
                bar_pos: 0,
                bar_end: i32::MAX,
                tick_pos: 0,
                tick_end: i32::MAX,
                beat_per_bar: DEFAULT_BEAT_PER_BAR,
                beat_unit: DEFAULT_BEAT_UNIT,
                ticks_per_bar: resolution * 4 * DEFAULT_BEAT_PER_BAR / DEFAULT_BEAT_UNIT,
                ticks_per_beat: resolution * 4 / DEFAULT_BEAT_UNIT,
            });
        }
        for i in 0..sig_segments.len() - 1 {
            sig_segments[i].bar_end = sig_segments[i + 1].bar_pos;
            sig_segments[i].tick_end = sig_segments[i + 1].tick_pos;
        }

        let mut tempo_segments: Vec<TempoSegment> = sig_segments
            .iter()
            .map(|sig| TempoSegment {
                tick_pos: sig.tick_pos,
                tick_end: i32::MAX,
                bpm: 0.0,
                beat_per_bar: sig.beat_per_bar,
                beat_unit: sig.beat_unit,
                ms_pos: 0.0,
                ms_end: f64::MAX,
                ms_per_tick: 0.0,
                ticks_per_ms: 0.0,
            })
            .collect();
        for tempo in tempos {
            match tempo_segments.iter().position(|seg| seg.tick_pos >= tempo.position) {
                None => {
                    let last = tempo_segments.last().unwrap();
                    let segment = TempoSegment {
                        tick_pos: tempo.position,
                        bpm: tempo.bpm,
                        beat_per_bar: last.beat_per_bar,
                        beat_unit: last.beat_unit,
                        ..last.clone()
                    };
                    tempo_segments.push(segment);
                }
                Some(index) if tempo_segments[index].tick_pos == tempo.position => {
                    tempo_segments[index].bpm = tempo.bpm;
                }
                Some(index) => {
                    let previous = &tempo_segments[index.saturating_sub(1)];
                    let segment = TempoSegment {
                        tick_pos: tempo.position,
                        bpm: tempo.bpm,
                        beat_per_bar: previous.beat_per_bar,
                        beat_unit: previous.beat_unit,
                        ..previous.clone()
                    };
                    tempo_segments.insert(index, segment);
                }
            }
        }
        if !is_valid_bpm(tempo_segments[0].bpm) {
            tempo_segments[0].bpm = DEFAULT_BPM;
        }
        for i in 0..tempo_segments.len() - 1 {
            if !is_valid_bpm(tempo_segments[i + 1].bpm) {
                tempo_segments[i + 1].bpm = tempo_segments[i].bpm;
            }
            tempo_segments[i].tick_end = tempo_segments[i + 1].tick_pos;
        }
        for i in 0..tempo_segments.len() {
            let bpm = tempo_segments[i].bpm;
            tempo_segments[i].ms_per_tick = 60.0 * 1000.0 / (bpm * resolution as f64);
            tempo_segments[i].ticks_per_ms = bpm * resolution as f64 / (60.0 * 1000.0);
            tempo_segments[i].ms_end = f64::MAX;
            if i > 0 {
                let previous = &tempo_segments[i - 1];
                let ms_pos = previous.ms_pos + previous.ticks() as f64 * previous.ms_per_tick;
                tempo_segments[i].ms_pos = ms_pos;
                tempo_segments[i - 1].ms_end = ms_pos;
            } else {
                tempo_segments[i].ms_pos = 0.0;
            }
        }
        self.time_sig_segments = Arc::new(sig_segments);
        self.tempo_segments = Arc::new(tempo_segments);
    }

    fn tempo_segment_at_tick(&self, tick: f64) -> &TempoSegment {
        if !tick.is_nan() {
            for segment in self.tempo_segments.iter() {
                if segment.tick_pos as f64 == tick || segment.tick_end as f64 > tick {
                    return segment;
                }
            }
        }
        self.tempo_segments.last().unwrap()
    }

    fn tempo_segment_at_ms(&self, ms: f64) -> &TempoSegment {
        if !ms.is_nan() {
            for segment in self.tempo_segments.iter() {
                if segment.ms_pos == ms || segment.ms_end > ms {
                    return segment;
                }
            }
        }
        self.tempo_segments.last().unwrap()
    }

    fn time_sig_segment_at_tick(&self, tick: i32) -> &TimeSigSegment {
        self.time_sig_segments
            .iter()
            .find(|s| s.tick_pos == tick || s.tick_end > tick)
            .unwrap_or_else(|| self.time_sig_segments.last().unwrap())
    }

    fn time_sig_segment_at_bar(&self, bar: i32) -> &TimeSigSegment {
        self.time_sig_segments
            .iter()
            .find(|s| s.bar_pos == bar || s.bar_end > bar)
            .unwrap_or_else(|| self.time_sig_segments.last().unwrap())
    }

    pub fn get_bpm_at_tick(&self, tick: i32) -> f64 {
        self.tempo_segment_at_tick(tick as f64).bpm
    }

    pub fn tick_pos_to_ms_pos(&self, tick: f64) -> f64 {
        let segment = self.tempo_segment_at_tick(tick);
        segment.ms_pos + segment.ms_per_tick * (tick - segment.tick_pos as f64)
    }

    pub fn ms_pos_to_non_exact_tick_pos(&self, ms: f64) -> f64 {
        let segment = self.tempo_segment_at_ms(ms);
        segment.tick_pos as f64 + (ms - segment.ms_pos) * segment.ticks_per_ms
    }

    pub fn ms_pos_to_tick_pos(&self, ms: f64) -> i32 {
        let segment = self.tempo_segment_at_ms(ms);
        let tick_pos = segment.tick_pos as f64 + (ms - segment.ms_pos) * segment.ticks_per_ms;
        if !tick_pos.is_finite() {
            return segment.tick_pos;
        }
        tick_pos.clamp(i32::MIN as f64, i32::MAX as f64).round_ties_even() as i32
    }

    pub fn ticks_between_ms_pos(&self, ms_pos: f64, ms_end: f64) -> i32 {
        self.ms_pos_to_tick_pos(ms_end) - self.ms_pos_to_tick_pos(ms_pos)
    }

    pub fn ms_between_tick_pos(&self, tick_pos: f64, tick_end: f64) -> f64 {
        self.tick_pos_to_ms_pos(tick_end) - self.tick_pos_to_ms_pos(tick_pos)
    }

    pub fn ms_to_tick_at(&self, offset_ms: f64, ref_tick_pos: i32) -> i32 {
        let ref_ms = self.tick_pos_to_ms_pos(ref_tick_pos as f64);
        self.ticks_between_ms_pos(ref_ms, ref_ms + offset_ms)
    }

    /// Returns `(bar, beat, remaining_ticks)`.
    pub fn tick_pos_to_bar_beat(&self, tick: i32) -> (i32, i32, i32) {
        let segment = self.time_sig_segment_at_tick(tick);
        let bar = segment.bar_pos + (tick - segment.tick_pos) / segment.ticks_per_bar;
        let tick_in_bar = tick - segment.tick_pos - segment.ticks_per_bar * (bar - segment.bar_pos);
        let beat = tick_in_bar / segment.ticks_per_beat;
        let remaining = tick_in_bar - beat * segment.ticks_per_beat;
        (bar, beat, remaining)
    }

    pub fn bar_beat_to_tick_pos(&self, bar: i32, beat: i32) -> i32 {
        let segment = self.time_sig_segment_at_bar(bar);
        segment.tick_pos + segment.ticks_per_bar * (bar - segment.bar_pos) + segment.ticks_per_beat * beat
    }

    pub fn next_bar_beat(&self, bar: i32, beat: i32) -> (i32, i32) {
        let segment = self.time_sig_segment_at_bar(bar);
        if beat + 1 >= segment.beat_per_bar {
            (bar + 1, 0)
        } else {
            (bar, beat + 1)
        }
    }

    pub fn tempos_between_ticks(&self, start: i32, end: i32) -> Vec<UTempo> {
        let mut list: Vec<UTempo> = self
            .tempo_segments
            .iter()
            .filter(|t| start < t.tick_end && t.tick_pos < end)
            .map(|t| UTempo::new(t.tick_pos, t.bpm))
            .collect();
        if list.is_empty() {
            let segment = self.tempo_segment_at_tick(start as f64);
            list.push(UTempo::new(start, segment.bpm));
        }
        list
    }

    pub fn time_signature_at_tick(&self, tick: i32) -> UTimeSignature {
        let s = self.time_sig_segment_at_tick(tick);
        UTimeSignature::new(s.bar_pos, s.beat_per_bar, s.beat_unit)
    }

    pub fn time_signature_at_bar(&self, bar: i32) -> UTimeSignature {
        let s = self.time_sig_segment_at_bar(bar);
        UTimeSignature::new(s.bar_pos, s.beat_per_bar, s.beat_unit)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn axis(sigs: &[UTimeSignature], tempos: &[UTempo]) -> TimeAxis {
        let mut axis = TimeAxis::default();
        axis.build_segments(480, sigs, tempos);
        axis
    }

    #[test]
    fn tempo_change_shifts_later_ms_positions() {
        let axis = axis(&[UTimeSignature::new(0, 4, 4)], &[UTempo::new(0, 120.0), UTempo::new(1920, 60.0)]);

        assert!((axis.tick_pos_to_ms_pos(1920.0) - 2000.0).abs() < 1e-9);
        assert!((axis.tick_pos_to_ms_pos(2400.0) - 3000.0).abs() < 1e-9);
        assert_eq!(axis.ms_pos_to_tick_pos(3000.0), 2400);
    }

    #[test]
    fn bar_beat_follows_time_signature_change() {
        let axis = axis(&[UTimeSignature::new(0, 4, 4), UTimeSignature::new(2, 3, 4)], &[UTempo::new(0, 120.0)]);

        assert_eq!(axis.bar_beat_to_tick_pos(3, 0), 3840 + 1440);
        assert_eq!(axis.tick_pos_to_bar_beat(3840 + 1440 + 480 + 10), (3, 1, 10));
    }

    #[test]
    fn invalid_bpm_falls_back_to_default() {
        let axis = axis(&[UTimeSignature::new(0, 4, 4)], &[UTempo::new(0, 0.0)]);

        assert_eq!(axis.get_bpm_at_tick(0), 120.0);
    }
}
